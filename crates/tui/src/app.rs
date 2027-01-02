//! App state: the drill stack of views and the quit flag.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use std::collections::{BTreeMap, HashMap};

use gic_core::complete::Context;
use gic_core::config::ThemeName;
use gic_core::grammar::{self, BarOutcome, PrCommand, PrTarget};
use gic_core::history;
use gic_core::review::{self, Write, WriteContext, WriteKind, WriteTarget};
use gic_core::session::{Command, CopyWhat, Section, Update};
use gic_core::xray::pair::Named;
use gic_proto::PrId;
use tokio::sync::mpsc;

use crate::action::{Action, Goal};
use crate::components::command_bar::{self, BarEvent, CommandBar, Palette};
use crate::components::goto::{self, GoTo};
use crate::components::landed::ROOMY;
use crate::components::popup::{Choice, Filter, Look, Memories, PRS_KEPT, Step, centred, skip_to};
use crate::components::pr_detail::PrDetailView;
use crate::components::pr_list::PrListView;
use crate::components::scope_picker::{Pick, ScopePicker};
use crate::components::status::{MESSAGE_MS, Message, RedBadge, Tone};
use crate::components::text::{clean, fit, fit_middle, line_width, span_width, wrap};
use crate::components::{Component, Crumb, Ctx, Fact};
use crate::event::AppEvent;
use crate::keys::{self, Entry, Group, HELP_ONLY, Hint, Key};
use crate::theme::Theme;

/// Keys that work in every view (NEX-44). The index is the action in
/// `run_global`.
const GLOBAL: &[Entry] = &[
    Entry {
        keys: &[Key::plain(KeyCode::Esc)],
        hint: "esc",
        label: "back",
        priority: 0,
        group: Group::Navigate,
        short: "back",
    },
    Entry {
        keys: &[Key::char('?')],
        hint: "?",
        label: "all keys",
        priority: 0,
        group: Group::GoTo,
        short: "all keys",
    },
    // Founder, 2026-11-02 (NEX-278): `q` goes back in a view above the
    // list and quits only at the list; Ctrl-C quits from anywhere.
    Entry {
        keys: &[Key::char('q')],
        hint: "q",
        label: "quit",
        priority: 0,
        group: Group::Navigate,
        short: "quit",
    },
    // Raw mode turns Ctrl-C and Ctrl-Z into keys; they are ours to handle.
    Entry {
        keys: &[Key::ctrl('c')],
        hint: "ctrl-c",
        label: "quit, or cancel what you type",
        priority: HELP_ONLY,
        group: Group::View,
        short: "quit",
    },
    Entry {
        keys: &[Key::ctrl('z')],
        hint: "ctrl-z",
        label: "suspend (fg to return)",
        priority: HELP_ONLY,
        group: Group::View,
        short: "suspend",
    },
    Entry {
        keys: &[Key::char(':')],
        hint: ":",
        label: "command",
        priority: 1,
        group: Group::GoTo,
        short: "command",
    },
    keys::GO_BACK,
    Entry {
        keys: &[Key::char(']')],
        hint: "]",
        label: "forward",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "forward",
    },
    Entry {
        keys: &[Key::char('-')],
        hint: "-",
        label: "last view",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "last view",
    },
    // Shift opens a view; lowercase acts on the chosen item (founder,
    // 2026-10-04, NEX-158).
    Entry {
        keys: &[Key::char('A')],
        hint: "A",
        label: "activity",
        priority: 6,
        group: Group::GoTo,
        short: "activity",
    },
    Entry {
        keys: &[Key::char('L')],
        hint: "L",
        label: "landed",
        priority: 6,
        group: Group::GoTo,
        short: "landed",
    },
    // NEX-253: as k9s's Ctrl-E. Not Ctrl-H: legacy terminals send it as
    // Backspace.
    Entry {
        keys: &[Key::ctrl('e')],
        hint: "ctrl-e",
        label: "keys by group, on or off",
        priority: 9,
        group: Group::View,
        short: "header",
    },
    // NEX-321: the scope every view applies. Last, as Ctrl-E: it takes
    // only cells the view's keys leave free; the line under rows that
    // the scope hides names it.
    Entry {
        keys: &[Key::char('S')],
        hint: "S",
        label: "scope",
        priority: 9,
        group: Group::GoTo,
        short: "scope",
    },
    // NEX-422 (founder, 2026-11-16): issues in their own view, as
    // activity and landed. Last, as `S`: it takes only cells the view's
    // keys and the others leave free, so no footer or grid loses a key it
    // showed before; `?` and the palette always list it.
    Entry {
        keys: &[Key::char('I')],
        hint: "I",
        label: "issues",
        priority: 9,
        group: Group::GoTo,
        short: "issues",
    },
    // NEX-441 (founder, 2026-11-24): where the thing under the cursor
    // leads. Last, as `S` and `I`.
    Entry {
        keys: &[Key::char('.')],
        hint: ".",
        label: "go to",
        priority: 9,
        group: Group::GoTo,
        short: "go to",
    },
    // NEX-441 (founder, 2026-11-24): the places that had no key. The
    // queue comes first of the places (NEX-450): it says what to do next.
    // The CI board comes after the row verbs, whose cells it never takes.
    Entry {
        keys: &[Key::char('Q')],
        hint: "Q",
        label: "queue",
        priority: 2,
        group: Group::GoTo,
        short: "queue",
    },
    Entry {
        keys: &[Key::char('M')],
        hint: "M",
        label: "CI board",
        priority: 11,
        group: Group::GoTo,
        short: "CI board",
    },
    // NEX-438: tab 3 of `:next`, once the session sent what is followed.
    Entry {
        keys: &[Key::char('F')],
        hint: "F",
        label: "following",
        priority: 12,
        group: Group::GoTo,
        short: "following",
    },
    // NEX-438: on any row that names a stored PR or an issue. Mine are
    // followed by themselves: `*` mutes one, and unmutes it.
    Entry {
        keys: &[Key::char('*')],
        hint: "*",
        label: "follow or mute",
        priority: 12,
        group: Group::Act,
        short: "follow",
    },
];

/// The places on the top line, in the palette's order (NEX-441): the PR
/// list, which has no key (Esc goes there), then each with its key.
const PLACES: [(Option<usize>, &str); 6] = [
    (None, "PRs"),
    (Some(NEXT), "queue"),
    (Some(ISSUES), "issues"),
    (Some(LANDED), "landed"),
    (Some(BOARD), "CI"),
    (Some(ACTIVITY), "activity"),
];

/// Esc at the queue that gic starts with (NEX-453): the user was not on
/// the list before, so "back" would say nothing.
const TO_THE_LIST: Entry = Entry {
    keys: &[Key::plain(KeyCode::Esc)],
    hint: "esc",
    label: "PR list",
    priority: 0,
    group: Group::Navigate,
    short: "PR list",
};

/// What the top line shows of `PLACES`: the one on screen, and which.
#[derive(Debug, Clone, Copy)]
struct PlaceBar {
    on: usize,
    /// Its key does something else here, so it is named too: `Q` in the
    /// Following tab that `F` opened.
    keyed: bool,
    shown: [bool; PLACES.len()],
}

/// The palette's key of the PR list, which has no key of its own (Esc goes
/// there step by step): no terminal sends it.
const HOME: KeyEvent = KeyEvent::new(KeyCode::F(35), crossterm::event::KeyModifiers::NONE);

/// What `A` opens: the activity of my world, default window.
fn activity_filter() -> gic_core::events::Filter {
    gic_core::events::Filter {
        repo: None,
        actor: None,
        kinds: Vec::new(),
        since: gic_core::events::Since::Ago(gic_core::events::DEFAULT_SINCE),
        limit: gic_core::events::FEED_LIMIT,
    }
}

/// What `L` opens: what landed in my world, default window.
fn landed_filter() -> gic_core::landed::Filter {
    gic_core::landed::Filter {
        repo: None,
        since: gic_core::events::Since::Ago(gic_core::landed::DEFAULT_SINCE),
        limit: gic_core::landed::FEED_LIMIT,
    }
}

/// A key of the entry is a printable character without modifiers: an
/// input takes it while the user types, and its hint would mislead.
fn has_letter(e: &Entry) -> bool {
    e.keys
        .iter()
        .any(|k| matches!(k.code, KeyCode::Char(_)) && k.mods.is_empty())
}

/// From this width the header has room for the account and the whole
/// breadcrumb (NEX-55).
const WIDE_HEADER: u16 = 120;
/// The freshness line's room at the right end of the header (NEX-157):
/// enough for `updating · just now` (short words) when narrow. Wide, the
/// room follows the state, never the words (NEX-231): `STATUS_USUAL`
/// for every line that is not a failure (synced, updating, connecting,
/// STALE, not read yet), `STATUS_WIDE` for a failure and its reason. So
/// only a read that fails or works again can move a key.
const STATUS_NARROW: usize = 21;
/// ` connecting · data from 12mo ago` is 32 cells, the longest usual
/// line; the room keeps two more free before it, as between keys.
const STATUS_USUAL: usize = 34;
const STATUS_WIDE: usize = 40;
/// Less room than this, and the header shows no freshness.
const STATUS_MIN: usize = 10;
/// At most this many rows of a write's text in its confirmation (NEX-123).
const BODY_ROWS: usize = 8;

const BACK: usize = 0;
const HELP: usize = 1;
const QUIT: usize = 2;
const SUSPEND: usize = 4;
const COMMAND: usize = 5;
const BACK_KEY: usize = 6;
const FORWARD: usize = 7;
const LAST: usize = 8;
const ACTIVITY: usize = 9;
const LANDED: usize = 10;
const HEADER: usize = 11;
const SCOPE: usize = 12;
const ISSUES: usize = 13;
const GOTO: usize = 14;
const NEXT: usize = 15;
const BOARD: usize = 16;
const FOLLOWING: usize = 17;
const FOLLOW: usize = 18;

/// `*` by what it will do (NEX-438): follow, unfollow, mute, unmute.
/// One width for the four (review of #863): the footer's keys after `*`
/// do not move with the cursor (NEX-280).
static FOLLOW_AS: [Entry; 4] = [
    follow_as("follow  "),
    follow_as("unfollow"),
    follow_as("mute    "),
    follow_as("unmute  "),
];

const fn follow_as(label: &'static str) -> Entry {
    Entry {
        keys: GLOBAL[FOLLOW].keys,
        hint: GLOBAL[FOLLOW].hint,
        label,
        priority: GLOBAL[FOLLOW].priority,
        group: GLOBAL[FOLLOW].group,
        short: label,
    }
}

/// The line that says where to begin, in the first starts of an account
/// (NEX-452).
#[derive(Default)]
struct StartLine {
    /// The account's choices let it show; `None` until they come.
    of_account: Option<bool>,
    /// A frame showed it.
    drawn: std::cell::Cell<bool>,
    /// The session knows that this start showed it.
    counted: bool,
    /// The user opened the queue or the help, maybe before the choices came.
    found: bool,
}

/// The rows a view needs before the line that says where to begin takes
/// one (NEX-452).
const START_ROWS: u16 = 12;
/// The header is one line, and the hints go to a footer line. Ctrl-E
/// turns on the large one, a context block and a grid of hints by group
/// (NEX-253, k9s; NEX-450). It draws from this size only.
const LARGE_HEADER: (u16, u16) = (120, 35);
/// The large header: its top line, a blank, the grid's heading and its
/// rows, and a blank before the view.
const GRID_ROWS: usize = 4;
const LARGE_ROWS: u16 = 4 + GRID_ROWS as u16;
/// The context block's width in the large header.
const CONTEXT_W: usize = 30;
/// The context block's label column.
const FACT_LABEL_W: usize = 9;
/// Blank cells between a fact's value and the first key (NEX-251), as
/// between two columns of keys (`grid_fits`): with one, the key read as a
/// word of the value (`1 snoozed enter open`).
const FACT_GAP: usize = 2;
/// Its width from `ROOMY` columns (NEX-283): an account or a fact of 27
/// cells shows whole. The key columns then share the rest equally: 32
/// each at 200 columns, so each one can still hold two sub-columns.
const CONTEXT_ROOMY: usize = 38;
/// The grid's columns at 120 cells (NEX-293): NAVIGATE, ACT, VIEW, GO
/// TO, then MORE for keys their own group has no room for. They fill
/// what the context block leaves (120 - 2 - `CONTEXT_W`). NAVIGATE is the
/// widest: it holds the mode keys (`esc clear filter`) and the long keys
/// (`tab/1-9`, `enter`). A wider terminal shares its extra cells equally,
/// so a heading moves only when the terminal's width changes.
const GRID_COLUMNS: [usize; 5] = [22, 16, 17, 16, 17];
/// The grid's last column: keys their own group has no room for.
const MORE: &str = "MORE";
/// A column at least twice this wide can hold two sub-columns of keys.
const GRID_SUB: usize = 16;

/// A key in the large header's grid: its entry, how it is offered, and
/// the label that fits its column (NEX-253).
type GridKey = (&'static Entry, Hint, &'static str);

/// A sub-column of the grid: its width, its key width, and its rows (an
/// empty row keeps back, quit and help on the bottom rows).
type GridSub = (usize, usize, Vec<Option<GridKey>>);

/// A grid cell `sub` cells wide holds a key column `key_w` wide, a space,
/// `label`, and two cells before the next column (NEX-253).
fn grid_fits(key_w: usize, label: &str, sub: usize) -> bool {
    key_w + 1 + label.chars().count() + 2 <= sub
}

/// A write on its way (NEX-37). One at a time; each step waits for the
/// one before, so nothing is sent that the user did not confirm.
enum Flow {
    /// `Prepare` sent; waiting for what the write depends on. The dialog
    /// opens at once from what the view shows; `y` waits for the answer
    /// (NEX-154). `true`: `y` was pressed too early, and the dialog says so.
    /// An approve names the PR's Viewed marks that wait, from its first
    /// frame on (`App::marks_with`).
    Preparing(
        WriteTarget,
        WriteKind,
        bool,
        Option<Box<gic_core::viewed::Plan>>,
    ),
    /// The prepare refused the write, failed, or found new commits: the
    /// dialog says why. Nothing can be sent from it.
    Stopped(WriteTarget, WriteKind, String),
    /// The editor is open for the text.
    Editing(Box<Write>),
    /// Choosing whom to ask again for a review.
    Picking(Box<Write>, Choice),
    /// Asking; the default is No. `y` sends what the last frame showed
    /// (`App::question`): the write, with its marks or alone.
    Confirming(Box<Write>, Option<Box<gic_core::viewed::Plan>>),
    /// Sent; waiting for the host. The marks go out after it, only once
    /// the host has it.
    Sending(WriteTarget, WriteKind, Option<Box<gic_core::viewed::Plan>>),
    /// A re-run of failed jobs (NEX-31, ADR 0024): waiting for the run,
    /// asking (default No), then sent. The dialog opens at once with the
    /// PR's ref; `true`: `y` was pressed too early (NEX-169).
    PreparingRerun(PrId, String, bool),
    ConfirmingRerun(Box<gic_core::rerun::RerunPlan>),
    /// Sent; the PR's ref names it in the outcome (NEX-200).
    SendingRerun(PrId, String),
    /// The Viewed marks of a diff that left (NEX-297): waiting for the
    /// PR's head, asking (default No), then sent. `true`: `y` was pressed
    /// too early.
    PreparingViewed(Box<gic_core::viewed::Plan>, bool),
    ConfirmingViewed(Box<gic_core::viewed::Plan>),
    SendingViewed(Box<gic_core::viewed::Plan>, Option<Approved>),
    /// The approve is done: the head of the marks asked with it is read
    /// again. No dialog: `y` was for both.
    CheckingMarks(Box<gic_core::viewed::Plan>, Approved),
    /// What was not marked and why, file by file: a title and lines.
    ViewedReport(String, Vec<String>),
}

/// A review write from the `:` bar (NEX-45). The bar finds the PR and
/// opens it; the PR's node ID then starts the same dialog as the keys.
/// `--body` and the login fill in what the dialog would ask.
#[derive(Debug, Clone)]
struct BarWrite {
    target: PrTarget,
    /// The PR, once found.
    pr: Option<PrId>,
    kind: WriteKind,
    thread: Option<String>,
    login: Option<String>,
    body: Option<String>,
    /// `Prepare` went out: later updates of the PR start nothing.
    sent: bool,
}

/// A kept text, per PR, write, and thread or lines: a failed or cancelled
/// write never loses what was typed.
type DraftKey = (PrId, WriteKind, Option<String>);

fn draft_key(target: &WriteTarget, kind: WriteKind) -> DraftKey {
    let on = target.thread.clone();
    let on = on.or_else(|| target.place.as_ref().map(review::Place::key));
    (target.pr.clone(), kind, on)
}

/// The `y` menu (NEX-158): what to copy of the item `o` opens. The URL
/// comes first, so a first `y` then Enter copies it, as `y` alone did
/// before. Then it opens on the row last copied in that kind of view
/// (NEX-246).
struct CopyMenu {
    page: gic_core::web::Page,
    /// What each row copies, its name, and the text it copies.
    items: Vec<(CopyWhat, &'static str, String)>,
    choice: Choice,
}

/// Kinds of view whose help and copy menu rows the app keeps (NEX-246):
/// more than there are.
const VIEW_KINDS_KEPT: usize = 32;

/// The copy menu's title: its keys (NEX-73).
const COPY_TITLE: &str = "copy";
/// The keys on its bottom border (NEX-259).
const COPY_KEYS: &[(&str, &str)] = &[
    ("j/k", "move"),
    ("g/G", "ends"),
    ("enter", "copy"),
    ("esc/q", "close"),
];

/// What `:theme` sets (founder, 2026-11-05): `[ui] theme`, `background`
/// and `transparent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ThemeLook {
    theme: ThemeName,
    mode: gic_core::config::Background,
    transparent: bool,
}

impl ThemeLook {
    /// The keys of `self` that differ from `before`: what a save writes.
    fn changed_from(self, before: Self) -> gic_core::config::ThemeSettings {
        fn differs<T: PartialEq>(now: T, before: T) -> Option<T> {
            (now != before).then_some(now)
        }
        gic_core::config::ThemeSettings {
            theme: differs(self.theme, before.theme),
            background: differs(self.mode, before.mode),
            transparent: differs(self.transparent, before.transparent),
        }
    }
}

/// `2 Viewed marks wait`.
fn marks_wait(n: u64) -> String {
    let wait = if n == 1 { "waits" } else { "wait" };
    let marks = crate::components::status::count(n, "Viewed mark", "Viewed marks");
    format!("{marks} {wait}")
}

/// A write the host has, while its Viewed marks follow.
struct Approved {
    /// `done: approve o/r#7`.
    done: String,
    /// Fetching the PR again failed: why (NEX-105).
    stale: Option<String>,
}

impl Approved {
    /// What was done, `also`, and whether the PR below is fresh: only
    /// when it was fetched again.
    fn message(&self, also: &str) -> Message {
        let done = &self.done;
        match &self.stale {
            None => Message::success(format!("{done}{also}; the PR below is fresh")),
            Some(why) => Message::failure(format!(
                "{done}{also}; fetching the PR again failed ({why}): \
                 the PR below is from before the write"
            )),
        }
    }

    fn stale_line(&self) -> Option<String> {
        let why = self.stale.as_ref()?;
        Some(format!(
            "Fetching the PR again failed ({why}): the PR below is from before the write."
        ))
    }
}

/// `:theme` (NEX-256): one row per theme family, previewed while the
/// cursor moves; `h`/`l` pick a family's depth, `b` the mode and `t` the
/// background (founder, 2026-11-05).
struct ThemePicker {
    /// What Esc puts back.
    before: ThemeLook,
    /// A row of `ThemeName::FAMILIES`.
    choice: Choice,
    /// Each row's theme: its last chosen depth, else the configured one.
    picks: [ThemeName; ThemeName::FAMILIES.len()],
}

/// The theme picker's title.
const THEME_TITLE: &str = "theme";
/// The keys on its bottom border (NEX-259); `h/l` only on a row with
/// depths. `g/G` gives way first where the border is short.
const THEME_KEYS: &[(&str, &str)] = &[
    ("j/k", "theme"),
    ("g/G", "ends"),
    ("h/l", "depth"),
    ("b", "mode"),
    ("t", "background"),
    ("enter", "keep"),
    ("esc/q", "restore"),
];

/// A row of choices with the chosen one marked: `‹hard› medium  soft `.
/// Each takes the same cells chosen or not, so nothing moves.
fn chips(t: &Theme, names: &[&str], chosen: usize) -> Vec<Span<'static>> {
    let [open, close] = t.icons.chosen;
    let mut out = Vec::new();
    for (i, name) in names.iter().enumerate() {
        if i == chosen {
            out.push(Span::styled(open, t.accent));
            out.push(Span::styled((*name).to_owned(), t.body));
            out.push(Span::styled(close, t.accent));
        } else {
            out.push(Span::styled(format!(" {name} "), t.muted));
        }
    }
    out
}

/// One row of the help: an entry of the top view's table or the global one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    View(usize),
    Global(usize),
    /// A line of the symbol legend (NEX-55); Enter does nothing.
    Symbol(usize),
}

/// What each glyph and mark means, from the active icon set (NEX-55). The
/// difference between "none" and "unknown" is the tool's accuracy promise,
/// so the legend says it in words.
fn symbols(t: &Theme) -> Vec<(String, &'static str)> {
    let i = &t.icons;
    vec![
        (i.ok.into(), "passing, or approved"),
        (i.bad.into(), "failing, or changes requested"),
        (i.error.into(), "CI error"),
        (i.pending.into(), "running, or new since you looked"),
        (i.expected.into(), "expected, or review required"),
        // NEX-151: GitHub's decision is empty, but reviewers approved. In
        // Issues' FIX, where `✓` is a merge (NEX-422).
        (i.approved.into(), "approved, no decision (FIX: not merged)"),
        // NEX-248: GitHub's approved, from bots alone.
        (
            format!("{}{}", i.ok, i.by_bots),
            "approved, but every approval is a bot's",
        ),
        (i.none.into(), "none: the host reported none"),
        // CI history the host may have deleted is unknown too (NEX-75).
        (
            i.unknown.into(),
            "unknown: not known, or CI history expired",
        ),
        // NEX-160: never a mark for "no conflicts".
        (i.conflict.into(), "conflicts with the base branch"),
        // NEX-156: GitHub's Viewed marks, as the diff's files pane draws
        // them, faint or warn (NEX-285).
        (i.viewed.into(), "viewed on GitHub (diff files pane)"),
        (i.viewed.into(), "in warning colour: changed since viewed"),
        // NEX-385: the PR view's Journey line names its stages.
        ("Journey".into(), "ready, first review, approved, queued"),
        (
            "Journey".into(),
            "merged, CI on the default branch, release",
        ),
        ("+5h".into(), "Journey: the wait since the stage before"),
        (
            format!("{}{}{}", i.ok, i.not_yet, i.expected),
            "Journey: merged, release not yet",
        ),
        // NEX-438, NEX-251: the four cells of a change's path in a list.
        ("PATH".into(), "PR, merge, CI on main, release"),
        (
            {
                let p = i.path();
                format!("{}{}{}{}", p.done, p.now, p.off, p.later)
            },
            "PATH: done, now, off track, later",
        ),
        // NEX-258: the diff's seen marks, on this machine only.
        (
            format!("{} {} {}", i.ok, i.partly, i.expected),
            "diff tree: all, some or none of a file's hunks seen",
        ),
        // NEX-242: as GitHub's banner for hidden or bidirectional text.
        (i.hidden.into(), "code hides characters (diff, threads)"),
        // NEX-387 (founder 2026-11-15): the PR view's `B` list. Two
        // rows: one does not fit the help's column.
        (i.mark.into(), "touch your files: same files as yours"),
        (i.mark.into(), "touch your files: not a conflict check"),
        ("C R  M".into(), "list columns: CI, Review, conflicts"),
        (format!("+12 {}3", i.minus), "lines added and removed"),
        // NEX-268.
        (
            format!("{} {}", i.up, i.down),
            "comments went up, down (CMT)",
        ),
        // NEX-258: the diff's overview rail at the right edge.
        (
            format!("{}{}+{}{}", i.rail_here, i.pending, i.minus, i.rail_both),
            "diff rail: you are here, a thread, added, removed, both",
        ),
        ("[draft]".into(), "a draft PR"),
        ("[conflict]".into(), "conflicts with the base branch"),
        ("[re-review]".into(), "new commits since your review"),
        // #672 (doc 68 bet 3): `:next`'s tags; `/approval:old|bot`.
        ("[approval old]".into(), "no approval is of the head"),
        ("[bot approval only]".into(), "only bots approved the head"),
        ("[merged]".into(), "merged; [closed]: closed"),
        (format!("v1.2{}", i.pre), "a pre-release (in :landed)"),
        // NEX-441 (doc 73 section 5): a column's mark; a line of text
        // says `name (bot)`.
        (BOT_MARK.into(), "bot, after its name; (bot) in a line"),
        ("(unknown)".into(), "the author: GitHub gave no account"),
        // NEX-438: before a title; `*` follows or mutes.
        (i.star.into(), "followed"),
    ]
}

/// The legend's hint for a bot's mark: `text::BOT` without its space.
const BOT_MARK: &str = "b";

pub struct App {
    /// The root view is at index 0 and is never popped.
    stack: Vec<Box<dyn Component>>,
    /// Views that `Back` left, the next one for `]` last. Opening a new
    /// view clears it, as in a browser.
    forward: Vec<Box<dyn Component>>,
    /// The last move went back (`-` or Esc): the next `-` goes forward
    /// again, so `-` switches between the last two views (NEX-257).
    last_went_back: bool,
    /// The views above the list that the last top-level view replaced,
    /// lowest first (NEX-278): `-` right after it brings them back.
    left: Vec<Box<dyn Component>>,
    /// `-` swaps the views above the list with `left`: the last move was
    /// a top-level view or such a swap.
    swap: bool,
    /// `keys::I_GOES` was said: once a session (NEX-441).
    told_i: bool,
    /// What is followed, by row, once the session sent the whole set
    /// (NEX-438): each row's star. Built at each `Followed`, never in a
    /// frame.
    follows: Option<crate::components::follow::Follows>,
    /// Top-level views that left the stack, the newest last, at most
    /// `KEPT_TOPS`: opened again, they come back with their place, tab
    /// and filter (NEX-278).
    tops: Vec<Box<dyn Component>>,
    theme: Theme,
    quit: bool,
    /// Ctrl-Z was pressed; the main loop owns the terminal and acts on it.
    suspend: bool,
    /// `login@host` once the session knows it.
    account: Option<String>,
    /// Accounts of its host on this machine (`Update::AccountsOnHost`).
    accounts: usize,
    /// Why the session cannot reach the account, while it cannot: over
    /// every view (#774).
    blocked: Option<crate::components::form::Blocked>,
    /// The last session's account, when this session shows another one.
    previous_account: Option<String>,
    commands: mpsc::Sender<Command>,
    /// The row the last preview read was for.
    preview_read: Option<crate::components::preview::Key>,
    /// The feed on screen the session was last told of (NEX-337);
    /// outer `None`: not told yet.
    feed_told: Option<Option<gic_core::events::OnScreen>>,
    /// The new row whose preview the session has not answered yet (#412):
    /// the answer ends what the key did, so it draws as input does.
    awaited: Option<crate::components::preview::Key>,
    /// The PR whose view a key opened and the session has not answered
    /// yet (#787): its stored body ends what the key did too.
    opening: Option<gic_proto::PrId>,
    /// One of those answers came: `take_answered`.
    answered: bool,
    /// The time frames show. The main loop sets it before each draw and
    /// each key.
    now_ms: i64,
    /// When a key last told the session that the user is here.
    active_sent_ms: Option<i64>,
    /// The `?` overlay: a filter over every key that works now.
    help: Option<Filter>,
    /// The user asked for the grid of keys on large terminals (Ctrl-E,
    /// NEX-253, NEX-450), saved per account.
    large_header: bool,
    /// The line of the list that says where to begin (NEX-452).
    start_line: StartLine,
    /// What gic shows first (`[ui] start`, NEX-453).
    start: gic_core::config::Start,
    /// The start queue was asked for as the account came. The session
    /// sends the section it stored next, before it takes that ask.
    section_comes: bool,
    /// The terminal's size at the last frame: Ctrl-E says when the large
    /// header does not fit.
    size: std::cell::Cell<(u16, u16)>,
    /// The `y` menu, while it is open.
    copy: Option<CopyMenu>,
    /// `:theme` (NEX-256), over the view without dimming it.
    theme_picker: Option<ThemePicker>,
    /// The config's named scopes (NEX-321).
    scopes: Vec<gic_core::scope::Scope>,
    /// The scope every view applies, as the session sent it.
    scope: gic_core::scope::Active,
    /// `S` or `:scope` alone, while it is open.
    scope_picker: Option<crate::components::scope_picker::ScopePicker>,
    /// Go to (`.`, NEX-441), and the entry last chosen per kind of view.
    goto: Option<GoTo>,
    goto_last: std::collections::HashMap<&'static str, goto::Last>,
    /// The mode turned to `auto` before the terminal was asked: the run
    /// loop asks it (`take_ask_colours`).
    ask_colours: bool,
    /// The terminal may be asked for its colours
    /// (`terminal::may_ask_background`): else auto never hears an answer.
    may_ask: bool,
    /// What the config file holds, as far as gic knows: Enter and
    /// `:theme <word>` write what differs from it. It changes only when a
    /// write succeeds, so a failed one can be tried again (review of
    /// #422). `None` until the first `:theme`: then it is what shows.
    saved_look: Option<ThemeLook>,
    /// Each theme family's depth last kept with Enter in `:theme`, for
    /// the rest of the run (review of #422).
    theme_picks: Option<[ThemeName; ThemeName::FAMILIES.len()]>,
    /// The row each popup the app owns last had chosen (NEX-246): the
    /// help's and the copy menu's per kind of view (their rows are the
    /// same in each view of a kind), the reviewer per PR. The diff's
    /// files pane per PR, shared with each diff.
    help_memory: Memories<&'static str, Row>,
    copy_memory: Memories<&'static str, &'static str>,
    reviewer_memory: Memories<PrId, String>,
    file_picks: crate::components::diff::FilePicks,
    /// Viewed marks not sent yet, per PR (NEX-297).
    waiting_marks: crate::components::diff::WaitingMarks,
    /// PRs whose diff left with marks, to ask about one after another, and
    /// when the open question was asked (NEX-297).
    marks_asks: std::collections::VecDeque<gic_proto::PrId>,
    marks_asked_ms: i64,
    /// The question on screen as a frame drew it: a write with its marks,
    /// or alone; a re-run and the marks' own question are alone. `None`: no
    /// frame showed all of it yet, and `y` sends nothing.
    question: std::cell::Cell<Option<bool>>,
    /// The `f` picker's last choice per kind of view (NEX-270), shared
    /// with each view of that kind, so one opened again finds it.
    facet_memory: std::collections::HashMap<&'static str, crate::components::facets::Shared>,
    /// The issues view's tabs (NEX-422), as the session got them.
    issue_tabs: Vec<gic_core::issues::Tab>,
    bar: Option<CommandBar>,
    /// Every section, in the session's order.
    sections: Vec<Section>,
    section_titles: Vec<String>,
    aliases: BTreeMap<String, String>,
    /// This account's command-bar history, newest first.
    history: Vec<String>,
    /// What the bar completes values from, as the session read it
    /// (NEX-159).
    values: std::sync::Arc<gic_core::complete::Values>,
    /// What is followed (NEX-438); `None` until the session sent it.
    followed: Option<std::sync::Arc<gic_core::followed::FollowedView>>,
    /// `:xray path` completion (NEX-352): the repo whose paths the bar
    /// asked for since it opened, and the answer for it.
    paths_asked: Option<String>,
    paths: Option<std::sync::Arc<gic_core::complete::RepoPaths>>,
    /// The account's view choices, as the session last sent them: a view
    /// opened later gets them too (NEX-177).
    prefs: Option<gic_core::prefs::Prefs>,
    /// `p`'s choice for the preview pane and the terminal's size: one
    /// that every view with a pane shares (founder, 2026-11-05).
    pane: crate::components::preview::Shared,
    flow: Option<Flow>,
    /// The PR a view asked to open (Enter in `:landed`), and which of
    /// its views (`d` opens the diff, NEX-289), until it is found or
    /// fails. A newer ask replaces it.
    finding: Option<(PrTarget, Goal)>,
    /// The PR that `:ci` looks up: when found, its CI view opens instead
    /// of the PR view (NEX-31).
    ci_target: Option<PrTarget>,
    /// The PR `:xray pr` looks up: its tree opens when it is found
    /// (NEX-33).
    xray_target: Option<PrTarget>,
    /// `:xray compare` (NEX-345): the two versions its tree compares
    /// once it opens.
    xray_compare: Option<(Named, Named)>,
    /// `:ci rerun`: say how to re-run once the checks open.
    ci_rerun_hint: bool,
    /// A review write from the bar, until its dialog opens (NEX-45).
    bar_write: Option<BarWrite>,
    /// How the merge on its way goes, for the message after it (NEX-167).
    merge_sent: Option<review::MergeHow>,
    /// The text the editor should start with, when the main loop should
    /// open it.
    edit: Option<String>,
    /// The editor's text goes to the view on top (`Action::Edit`), not to
    /// a review write's flow.
    view_edit: bool,
    /// Text the main loop sends to the terminal's clipboard (OSC 52)
    /// before the next frame (NEX-84).
    clipboard: Option<String>,
    /// The refs the last frame drew as links (NEX-84).
    links: crate::components::Links,
    /// Where the last frame drew the selected row, and whether the
    /// cursor goes there (NEX-85).
    selection: std::cell::Cell<Option<Rect>>,
    cursor: gic_core::config::Cursor,
    /// Alerts the main loop sends to the terminal before the next frame
    /// (NEX-132), in order: two can come before one frame (NEX-134).
    alerts: std::collections::VecDeque<String>,
    /// The default branches red now, for the top line (NEX-292).
    red_badge: Option<RedBadge>,
    /// What is off track, beside it (NEX-438, `count_off_track`).
    off_track: Option<gic_core::followed::OffTrack>,
    /// The badge's pulse (NEX-268): it waits for its first frame, so a
    /// late frame still shows all of it.
    pulse_waits: std::cell::Cell<bool>,
    /// When that first frame was drawn.
    pulse_ms: std::cell::Cell<Option<i64>>,
    drafts: HashMap<DraftKey, String>,
    /// Local times in views (ADR 0020); UTC until `set_time_zone`.
    tz: jiff::tz::TimeZone,
    /// Search query numbers, unique across search views (NEX-149).
    queries: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// Writes are off (NEX-82). The provider refuses them too; this says
    /// so before a dialog opens.
    read_only: bool,
    /// `gic demo` (ADR 0038): the header says "demo data" on every
    /// screen, writes are off, and no editor starts.
    demo: bool,
    /// The header's message and when it goes (NEX-157); a failure
    /// stays until the next key.
    /// The message, when it goes, and when it was said: a `✓` flashes
    /// from then (NEX-255).
    message: Option<(Message, Option<i64>, i64)>,
    /// What the user did while the session was too busy to take it
    /// (`r`, a copy, a sort, focus), to send in order (NEX-145).
    kept: std::cell::RefCell<std::collections::VecDeque<Command>>,
    /// The `LeftPr` commands the session took (NEX-315); with those
    /// still kept, what a new PR view counts as sent before it opened.
    left_taken: std::cell::Cell<u64>,
    /// The session did not take a read, so a view may wait for an answer
    /// that never comes. `resend` asks again for what is on top now.
    unsent: std::cell::Cell<bool>,
    /// The session did not take a colour request: `resend` asks again.
    colour_unsent: std::cell::Cell<bool>,
    /// The session did not take a command since `resend` last sent all:
    /// the log says it once.
    busy: std::cell::Cell<bool>,
}

/// What `send` does with a command the session did not take (NEX-145).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sent {
    /// Something the user did, or the session must know: sent later, in
    /// order.
    Kept,
    /// A read for a view: `resend` asks again for the view on top.
    Read,
    /// Syntax colour: `resend` asks again for the colours alone; reading
    /// the diff again would move it to its file's start.
    Colour,
    /// The user is here, or the PRs to read ahead: a newer one comes.
    Hint,
}

impl Sent {
    fn of(cmd: &Command) -> Self {
        match cmd {
            Command::Active | Command::Prefetch(_) => Self::Hint,
            Command::Colour { .. } => Self::Colour,
            // The list shows this section from now on, whatever opens
            // over it before the session takes it.
            Command::Show(_)
            | Command::Refresh
            | Command::Resync(_)
            | Command::Focus(_)
            | Command::Remember(_)
            | Command::HideDrafts(_)
            | Command::DiffWrap(_)
            | Command::DiffOrder { .. }
            | Command::LargeHeader(_)
            | Command::StartLine { .. }
            | Command::HidePreview(_)
            | Command::HideDiffFiles(_)
            | Command::DiffHideSpace(_)
            | Command::Sort { .. }
            | Command::Looked { .. }
            | Command::SyncEvents
            | Command::ReadRepo(_)
            | Command::SyncSections
            | Command::SyncBoard
            | Command::Snooze { .. }
            | Command::Browse(_)
            | Command::Copy { .. }
            | Command::CopyText(_)
            | Command::SaveTheme(_)
            | Command::DiffLeft(_)
            | Command::LineLeft(_)
            | Command::SeenHunks { .. }
            // The PR view's visit (NEX-315): never lost, also on quit.
            | Command::LeftPr { .. }
            | Command::XrayLeft(_)
            | Command::CompareLeft(_)
            // Sent once per file the user moved to (NEX-370).
            | Command::CompareDiffAt { .. }
            // A commit's files the user unfolded (NEX-33): the view
            // waits for them, and `reopen` would not ask again.
            | Command::CommitFiles { .. }
            | Command::Context { .. }
            // The line's card waits for it (NEX-234 part 2).
            | Command::LineOrigin(_)
            // Enter on a run (NEX-290): the view waits for its jobs.
            | Command::RunJobs { .. }
            | Command::Next { sync: true }
            // NEX-422: `r` in the issues view, and its leave.
            | Command::IssueTab { sync: true, .. }
            | Command::IssuesLeft
            // NEX-423: `r` in the issue view, its visit and its leave.
            | Command::OpenIssue { refresh: true, .. }
            | Command::LeftIssue { .. }
            | Command::IssueLeft { .. }
            // NEX-424: the user's triage decisions and the send.
            | Command::TriageStage { .. }
            | Command::TriageUnstage { .. }
            | Command::TriageSnooze { .. }
            | Command::TriageAsked(_)
            | Command::TriageReplies
            | Command::TriagePrepare { .. }
            | Command::TriageSend { .. }
            // Sent only when it changes (NEX-337).
            | Command::FeedOnScreen(_) => Self::Kept,
            // A versions diff (NEX-233) is its view's read: the view asks
            // again through `reopen` when it is lost.
            Command::CompareDiff { .. } => Self::Read,
            _ => Self::Read,
        }
    }
}

/// A key tells the session "the user is here" at most this often: enough
/// for its 5-minute idle timer, cheap for the command queue.
const ACTIVE_EVERY_MS: i64 = 10_000;

/// Top-level views kept after they leave the stack (NEX-278).
const KEPT_TOPS: usize = 8;

/// The view shows one PR: the PR view, its checks, its diff, its x-ray or
/// a compare of its versions. The session keeps the PR of the highest
/// such view on the stack fresh, and with no such view, none. The one
/// list for Back and `resend`: a job log, runs and the path view show no
/// one PR. A diff shows a PR too: `Close` would drop its colours
/// (NEX-149).
fn shows_a_pr(view: &dyn Component) -> bool {
    [
        crate::components::pr_detail::NAME,
        crate::components::ci::NAME,
        crate::components::diff::NAME,
        crate::components::xray::NAME,
        crate::components::compare::NAME,
    ]
    .contains(&view.name())
}

impl App {
    /// `sections` in the order the session got them; the first is shown.
    pub fn new(theme: Theme, sections: Vec<Section>, commands: mpsc::Sender<Command>) -> Self {
        let section_titles = sections.iter().map(|s| s.title.clone()).collect();
        let pane = crate::components::preview::Shared::default();
        let mut list = PrListView::new(sections.clone());
        list.share_preview(&pane);
        Self {
            stack: vec![Box::new(list)],
            pane,
            forward: Vec::new(),
            last_went_back: false,
            left: Vec::new(),
            swap: false,
            told_i: false,
            follows: None,
            tops: Vec::new(),
            theme,
            quit: false,
            suspend: false,
            account: None,
            accounts: 1,
            blocked: None,
            previous_account: None,
            commands,
            preview_read: None,
            feed_told: None,
            awaited: None,
            opening: None,
            answered: false,
            now_ms: 0,
            active_sent_ms: None,
            help: None,
            copy: None,
            theme_picker: None,
            scopes: Vec::new(),
            scope: gic_core::scope::Active::Off,
            scope_picker: None,
            goto: None,
            goto_last: std::collections::HashMap::new(),
            ask_colours: false,
            may_ask: true,
            saved_look: None,
            theme_picks: None,
            help_memory: Memories::new(VIEW_KINDS_KEPT),
            copy_memory: Memories::new(VIEW_KINDS_KEPT),
            reviewer_memory: Memories::new(PRS_KEPT),
            file_picks: crate::components::diff::file_picks(),
            waiting_marks: crate::components::diff::WaitingMarks::default(),
            marks_asks: std::collections::VecDeque::new(),
            marks_asked_ms: 0,
            question: std::cell::Cell::new(None),
            facet_memory: std::collections::HashMap::new(),
            issue_tabs: gic_core::issues::Tab::defaults(),
            bar: None,
            sections,
            section_titles,
            aliases: BTreeMap::new(),
            history: Vec::new(),
            values: std::sync::Arc::default(),
            followed: None,
            paths_asked: None,
            paths: None,
            prefs: None,
            flow: None,
            finding: None,
            ci_target: None,
            xray_target: None,
            xray_compare: None,
            ci_rerun_hint: false,
            bar_write: None,
            merge_sent: None,
            edit: None,
            view_edit: false,
            clipboard: None,
            links: crate::components::Links::default(),
            selection: std::cell::Cell::new(None),
            large_header: false,
            start_line: StartLine::default(),
            start: gic_core::config::Start::Prs,
            section_comes: false,
            size: std::cell::Cell::new((0, 0)),
            cursor: gic_core::config::Cursor::default(),
            alerts: std::collections::VecDeque::new(),
            red_badge: None,
            off_track: None,
            pulse_waits: Default::default(),
            pulse_ms: Default::default(),
            drafts: HashMap::new(),
            tz: jiff::tz::TimeZone::UTC,
            queries: Default::default(),
            kept: Default::default(),
            left_taken: Default::default(),
            unsent: Default::default(),
            colour_unsent: Default::default(),
            busy: Default::default(),
            read_only: false,
            demo: false,
            message: None,
        }
    }

    /// Read-only mode (NEX-82): a write key says so and sends nothing.
    /// The demo stays read-only whatever is asked here.
    pub fn set_read_only(&mut self, on: bool) {
        self.read_only = on || self.demo;
    }

    /// `gic demo` (ADR 0038): demo data on screen. It turns read-only
    /// mode on, and nothing turns it off again.
    pub fn set_demo(&mut self, on: bool) {
        self.demo = on;
        self.read_only |= on;
    }

    /// `[ui] start` (NEX-453): the view gic opens with. The queue lies
    /// over the list, so Esc goes to the list.
    pub fn set_start(&mut self, start: gic_core::config::Start) {
        self.start = start;
        self.open_start();
    }

    /// What a new view needs of the app: what came before it, and what
    /// the views share.
    fn lend(&mut self, view: &mut dyn Component) {
        // The values that came before it, for its `/` popup
        // (NEX-179), and the account's view choices (NEX-177).
        view.update(&Update::Values(self.values.clone()));
        if let Some(prefs) = &self.prefs {
            view.update(&Update::Prefs(prefs.clone()));
        }
        self.tell_account(view);
        view.update(&Update::Scope(self.scope.clone()));
        if let Some(followed) = &self.followed {
            view.update(&Update::Followed(followed.clone()));
        }
        view.share_file_picks(&self.file_picks);
        view.share_viewed(&self.waiting_marks, self.read_only);
        view.share_preview(&self.pane);
        let facets = self.facet_memory.entry(view.name()).or_default();
        view.share_facet_memory(facets);
    }

    /// Put the start view over the list alone. It sends no read: an
    /// account that comes asks for every view above the list.
    fn open_start(&mut self) {
        if self.start == gic_core::config::Start::Queue
            && self.stack.len() == 1
            && let Action::Top(mut view) = self.next_view()
        {
            self.lend(view.as_mut());
            self.stack.push(view);
        }
    }

    /// The views that stay under a top-level view: the list, and the
    /// queue over it when gic starts there. So Esc goes back to where the
    /// user was.
    fn base(&self) -> usize {
        1 + usize::from(
            self.start == gic_core::config::Start::Queue
                && (self.stack.get(1)).is_some_and(|v| {
                    v.view_key().as_deref() == Some(crate::components::next::VIEW_KEY)
                }),
        )
    }

    /// Following, as `F` opens it over the start queue, is the queue once
    /// the user chooses a tab: it takes the place of the one under it, so
    /// no view is open twice.
    fn join_queues(&mut self) {
        let queue = Some(crate::components::next::VIEW_KEY.to_owned());
        if self.base() == 2 && self.stack.get(2).is_some_and(|v| v.view_key() == queue) {
            self.stack.remove(1);
            self.swap &= !self.left.is_empty();
        }
    }

    /// The view gic starts with is on screen: `q` quits here too.
    fn at_start(&self) -> bool {
        self.base() == 2 && self.stack.len() == 2
    }

    /// `ev` holds the rows of the view on screen: the first frame waits
    /// for them, at most `FIRST_FRAME_WAIT`.
    pub fn brings_rows(&self, ev: &AppEvent) -> bool {
        match self.at_start() {
            true => matches!(ev, Update::Next { .. } | Update::NextFailed { .. }),
            false => matches!(ev, Update::Section(_)),
        }
    }

    /// What a write key says when writes are off.
    fn no_write(&self) -> String {
        crate::components::status::no_write(self.demo)
    }

    /// The terminal's background, once known (NEX-61): its kind, and
    /// its colour when the terminal said it (NEX-252). Views read the
    /// theme at each frame.
    pub fn set_background(
        &mut self,
        background: Option<crate::theme::Background>,
        colours: Option<crate::theme::Colours>,
    ) {
        self.theme.set_background(background, colours);
    }

    /// The tones come from the terminal's colours (NEX-252).
    pub fn toned(&self) -> bool {
        self.theme.toned()
    }

    /// A built-in theme draws (NEX-256).
    pub fn painted(&self) -> bool {
        self.theme.painted()
    }

    /// Change the theme (NEX-256): views read it at the next frame.
    pub fn set_look(&mut self, name: gic_core::config::ThemeName) {
        self.theme.set_look(name);
    }

    /// `[ui] background` (NEX-61): `auto` takes the terminal's answer
    /// (`set_background`); `dark` and `light` say the kind.
    pub fn set_mode(&mut self, mode: gic_core::config::Background) {
        self.theme.set_mode(mode);
    }

    /// The mode turned to `auto` in a run that has not asked the terminal
    /// yet: the run loop asks it now, where it may (founder, 2026-11-05).
    /// The answer comes as `set_background`.
    /// Whether the terminal may be asked for its colours at all.
    pub fn set_may_ask(&mut self, may: bool) {
        self.may_ask = may;
    }

    pub fn take_ask_colours(&mut self) -> bool {
        std::mem::take(&mut self.ask_colours)
    }

    /// The run loop asked the terminal for its colours: no answer yet.
    pub fn colours_asked(&mut self) {
        if self.theme.heard() == crate::theme::Heard::NotAsked {
            self.theme.set_background(None, None);
        }
    }

    /// The theme, the mode and the background in use.
    fn look(&self) -> ThemeLook {
        ThemeLook {
            theme: self.theme.look_name(),
            mode: self.theme.mode(),
            transparent: self.theme.transparent(),
        }
    }

    /// Draw with `look` from the next frame on.
    fn show_look(&mut self, look: ThemeLook) {
        self.theme.set_look(look.theme);
        self.theme.set_transparent(look.transparent);
        if look.mode != self.theme.mode() {
            self.theme.set_mode(look.mode);
            let auto = look.mode == gic_core::config::Background::Auto;
            self.ask_colours = auto && self.theme.heard() == crate::theme::Heard::NotAsked;
        }
    }

    /// What the config file holds: what shows, until `:theme` changes
    /// it the first time.
    fn note_saved_look(&mut self) -> ThemeLook {
        *self.saved_look.get_or_insert(self.look())
    }

    /// Keep what `:theme` shows now: write the keys that differ from what
    /// the file holds, in one write; nothing when none does.
    fn keep_look(&mut self) {
        let saved = self.note_saved_look();
        let changed = self.look().changed_from(saved);
        if changed.is_empty() {
            self.say(Message::info("theme: nothing changed, nothing to save"));
        } else {
            self.send(Command::SaveTheme(changed));
        }
    }

    /// The styles and the facts they come from.
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// The theme the config or the picker chose (NEX-256).
    pub fn look_name(&self) -> gic_core::config::ThemeName {
        self.theme.look_name()
    }

    pub fn background(&self) -> Option<crate::theme::Background> {
        self.theme.background()
    }

    /// `[ui] cursor` (NEX-85).
    pub fn set_cursor(&mut self, cursor: gic_core::config::Cursor) {
        self.cursor = cursor;
    }

    /// The user's time zone, loaded by the main loop off the render path.
    pub fn set_time_zone(&mut self, tz: jiff::tz::TimeZone) {
        self.tz = tz;
    }

    /// `[aliases]` from the config, checked there.
    /// The config's aliases, over the built-in `resync` (`sync --full`,
    /// NEX-92) and `overlap` (`pr overlap`, NEX-173): a user's alias of
    /// that name wins.
    pub fn set_aliases(&mut self, mut aliases: BTreeMap<String, String>) {
        aliases
            .entry("resync".into())
            .or_insert_with(|| "sync --full".into());
        // `:overlap` (NEX-173): the map is a top-level view.
        aliases
            .entry("overlap".into())
            .or_insert_with(|| "pr overlap".into());
        self.aliases = aliases;
    }

    /// When the view on top, a message or the badge next needs a frame for
    /// motion (NEX-255); `None`: nothing moves.
    pub fn next_frame_ms(&self) -> Option<i64> {
        let flash = self
            .message()
            .filter(|m| m.tone == Tone::Success)
            .and(self.message.as_ref())
            .and_then(|(_, _, said)| {
                crate::fx::confirm(*said, self.now_ms, None, &self.theme).next_ms
            });
        let view = self.top().next_frame_ms(self.now_ms, &self.theme);
        let pulse = self
            .pulse_ms
            .get()
            .and_then(|at| crate::fx::pulse(at, self.now_ms, &self.theme).next_ms);
        flash.into_iter().chain(view).chain(pulse).min()
    }

    /// What is off track of what is followed in the scope (#670), for the
    /// top line: counted here, when it is read or the scope changes,
    /// never in a frame. Nothing off track, or not known: nothing.
    fn count_off_track(&mut self) {
        let scope = self.scope.scope();
        let off = (self.followed.as_ref()).and_then(|v| v.off_track(scope));
        self.off_track = off.filter(|o| o.count > 0);
    }

    /// The red badge, or none: then nothing pulses.
    fn set_badge(&mut self, badge: Option<RedBadge>) {
        if badge.is_none() {
            self.pulse_waits.set(false);
            self.pulse_ms.set(None);
        }
        self.red_badge = badge;
    }

    pub fn set_now(&mut self, now_ms: i64) {
        self.now_ms = now_ms;
    }

    /// The name of the view on top, for the slow-frame log.
    pub fn view_name(&self) -> &'static str {
        self.top().name()
    }

    /// An update answered the preview read of a new row (#412) or the
    /// first read of an opened PR view (#787): the main loop draws it at
    /// once, as a key's frame, not within the frame limit. Measured: that
    /// limit was 8 of the 10 ms from a key to the selected PR's preview.
    pub fn take_answered(&mut self) -> bool {
        std::mem::take(&mut self.answered)
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// True once after Ctrl-Z: the main loop suspends the terminal.
    pub fn take_suspend(&mut self) -> bool {
        std::mem::take(&mut self.suspend)
    }

    /// The number of views on the drill stack, 1 on the root view.
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// The top view gets the key first. Keys it does not use fall through to
    /// the keys that work in every view.
    pub fn handle_key(&mut self, key: KeyEvent) {
        self.take_key(key);
        self.join_queues();
        self.next_marks_ask();
        if self.help.is_some() || self.top().name() == crate::components::next::NAME {
            self.start_line.found = true;
        }
        self.count_start();
    }

    /// Tell the session once that this start showed the line that says
    /// where to begin, and once that the user needs it no more (NEX-452).
    fn count_start(&mut self) {
        if self.start_line.of_account != Some(true) {
            return;
        }
        if self.start_line.found {
            self.start_line.of_account = Some(false);
            self.send(Command::StartLine { found: true });
        } else if self.start_line.drawn.get() && !self.start_line.counted {
            self.start_line.counted = true;
            self.send(Command::StartLine { found: false });
        }
    }

    fn take_key(&mut self, key: KeyEvent) {
        if self
            .active_sent_ms
            .is_none_or(|at| self.now_ms - at >= ACTIVE_EVERY_MS)
        {
            self.active_sent_ms = Some(self.now_ms);
            self.send(Command::Active);
        }
        // A key ends the message: one message, about the last key. A write
        // dialog takes every key, and it may say the same: the message
        // stays under it.
        if !self.dialog_open() {
            self.message = None;
        }
        self.key(key);
        self.take_view_messages();
    }

    fn key(&mut self, key: KeyEvent) {
        // A write dialog is drawn on top, so it takes keys first, also
        // when it opened over the help or the bar (NEX-138).
        if self.dialog_open() {
            return self.dialog_key(key);
        }
        if self.help.is_some() {
            return self.help_key(key);
        }
        if self.bar.is_some() {
            return self.bar_key(key);
        }
        if self.copy.is_some() {
            return self.copy_key(key);
        }
        if self.theme_picker.is_some() {
            return self.theme_key(key);
        }
        if self.scope_picker.is_some() {
            return self.scope_key(key);
        }
        if self.goto.is_some() {
            return self.goto_key(key);
        }
        let retry = self.retries(&key) && !self.top().typing();
        let action = match self.top_mut().handle_key(key) {
            Action::None => match keys::find(GLOBAL, &key) {
                Some(i) if self.global_available(i) => self.run_global(i),
                _ => {
                    let no_room = self.top_mut().no_room(&key);
                    if let Some(m) = no_room.or_else(|| self.not_followable(&key)) {
                        self.say(m);
                    }
                    Action::None
                }
            },
            action => action,
        };
        if retry && !matches!(action, Action::Send(Command::Refresh)) {
            self.send(Command::Refresh);
        }
        self.tell_stopped();
        // What the key said, before a view it opens covers its view
        // (`i`'s move, NEX-441).
        if matches!(
            action,
            Action::Push(_) | Action::OpenIssue(..) | Action::Find(..)
        ) {
            self.take_view_messages();
        }
        self.handle_action(action);
        self.ask_colour();
    }

    /// Not connected: `r` connects again in every view, whatever the view
    /// does with it (#774).
    fn retries(&self, key: &KeyEvent) -> bool {
        self.blocked.is_some() && key.code == KeyCode::Char('r') && key.modifiers.is_empty()
    }

    /// Send the top view's preview read, the PRs it would open next, when
    /// they changed (NEX-94), the diff's search (NEX-296) and the whole
    /// compare's file to read next (NEX-370). The main loop asks after
    /// each frame, so a burst of keys sends one command, not one per key.
    /// The preview goes first: landed and activity leave the pane's PR out
    /// of the prefetch, and the session keeps a prefetch of it only once
    /// it knows the pane shows it (review of #550).
    pub fn ask_prefetch(&mut self) {
        let feed = self.top().feed_on_screen();
        if self.feed_told.as_ref() != Some(&feed) {
            self.feed_told = Some(feed.clone());
            self.send(Command::FeedOnScreen(feed));
        }
        if let Some(cmd) = self.top_mut().wants_preview() {
            // A new row: its answer is awaited. The same row read again
            // (a sync changed it) keeps the frame limit.
            let key = crate::components::preview::Key::of_read(&cmd);
            if key != self.preview_read {
                self.awaited.clone_from(&key);
            }
            self.preview_read = key;
            self.send(cmd);
        }
        if let Some(cmd) = self.top_mut().wants_prefetch() {
            self.send(cmd);
        }
        if let Some(cmd) = self.top_mut().wants_search() {
            self.send(cmd);
        }
        if let Some(cmd) = self.top_mut().wants_read_next() {
            self.send(cmd);
        }
    }

    /// Tell the session what the views stopped waiting for (NEX-234).
    fn tell_stopped(&mut self) {
        let stopped: Vec<Command> = (self.stack.iter_mut())
            .filter_map(|view| view.stopped())
            .collect();
        for cmd in stopped {
            self.send(cmd);
        }
    }

    /// Send the top view's syntax colour request, if it has one (NEX-72).
    fn ask_colour(&mut self) {
        if self.theme.syntax
            && let Some(cmd) = self.top_mut().wants_colour()
        {
            self.send(cmd);
        }
    }

    /// Whether the help is open.
    pub fn help_open(&self) -> bool {
        self.help.is_some()
    }

    /// Draw the frame as the terminal gets it: refs are links (NEX-84).
    /// Snapshots use `render`, which has no escapes in its cells.
    pub fn render_linked(&self, frame: &mut Frame) {
        self.render(frame);
        crate::terminal::link(frame.buffer_mut(), &self.links());
    }

    /// The account's host, once the session knows the account.
    fn host(&self) -> Option<gic_proto::Host> {
        self.account
            .as_deref()
            .and_then(|a| a.rsplit_once('@'))
            .and_then(|(_, h)| gic_proto::Host::parse(h).ok())
    }

    /// The refs the last frame drew, each with its URL (NEX-84). The host
    /// is the account's; without an account, none. None in the demo
    /// either: its pages do not exist, and a link would lead to whoever
    /// takes the demo's names on the host.
    pub fn links(&self) -> Vec<(Rect, String, String)> {
        let Some(host) = self.host().filter(|_| !self.demo) else {
            self.links.take();
            return Vec::new();
        };
        self.links
            .take()
            .into_iter()
            .filter_map(|l| Some((l.area, l.label, gic_core::web::url(&l.page, &host)?)))
            .collect()
    }

    /// The next alert for the terminal, once each (NEX-132).
    pub fn take_alert(&mut self) -> Option<String> {
        self.alerts.pop_front()
    }

    /// Text for the terminal's clipboard, once (NEX-84).
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// The editor text the main loop should open, once. Never in the
    /// demo: an editor is a child process, and finding it can run gh.
    pub fn take_edit(&mut self) -> Option<String> {
        self.edit.take().filter(|_| !self.demo)
    }

    /// The editor closed: check the text, keep it as a draft, then ask.
    pub fn edited(&mut self, text: std::result::Result<String, String>) {
        if std::mem::take(&mut self.view_edit) {
            let action = self.top_mut().edited(text);
            return self.handle_action(action);
        }
        let Some(Flow::Editing(mut w)) = self.flow.take() else {
            return;
        };
        let text = match text {
            Ok(text) => text,
            Err(e) => return self.notify(e, true),
        };
        self.drafts
            .insert(draft_key(&w.target, w.kind), text.clone());
        match review::check_body(&text) {
            Ok(body) => {
                w.body = Some(body.text);
                w.spaces_replaced = body.spaces_replaced;
                self.confirm(w, None);
            }
            Err(e) => self.notify(e, true),
        }
    }

    /// The Viewed marks the open question is about (NEX-297).
    pub fn marks_asked(&self) -> Option<&gic_core::viewed::Plan> {
        match &self.flow {
            Some(Flow::PreparingViewed(plan, _) | Flow::ConfirmingViewed(plan)) => Some(plan),
            _ => None,
        }
    }

    /// Whether a write dialog (reviewer choice or confirmation) is open.
    pub fn dialog_open(&self) -> bool {
        matches!(
            self.flow,
            Some(
                Flow::Preparing(..)
                    | Flow::Stopped(..)
                    | Flow::Picking(..)
                    | Flow::Confirming(..)
                    | Flow::PreparingRerun(..)
                    | Flow::ConfirmingRerun(_)
                    | Flow::PreparingViewed(..)
                    | Flow::ConfirmingViewed(_)
                    | Flow::ViewedReport(..)
            )
        )
    }

    /// A message about a write: red when `bad`, else dim. A write that
    /// went through says so with `say(Message::success(..))`.
    fn notify(&mut self, text: String, bad: bool) {
        self.say(if bad {
            Message::failure(text)
        } else {
            Message::info(text)
        });
    }

    /// Show `message` in the header (NEX-157), in place of the one
    /// before. It goes at the next key, or after `MESSAGE_MS` unless it
    /// reports a failure.
    fn say(&mut self, message: Message) {
        if message.text == keys::I_GOES && std::mem::replace(&mut self.told_i, true) {
            return;
        }
        let until = (message.tone != Tone::Failure).then_some(self.now_ms + MESSAGE_MS);
        self.message = Some((message, until, self.now_ms));
    }

    /// The message the header shows now, if any.
    fn message(&self) -> Option<&Message> {
        self.message
            .as_ref()
            .filter(|(_, until, _)| until.is_none_or(|u| self.now_ms < u))
            .map(|(m, ..)| m)
    }

    /// When the message on screen goes: the main loop draws a frame then
    /// (NEX-157). `None` when none shows or it stays until a key.
    pub fn message_until_ms(&self) -> Option<i64> {
        self.message
            .as_ref()
            .and_then(|(_, until, _)| *until)
            .filter(|u| self.now_ms < *u)
    }

    /// Move the top view's message to the header. Views below the
    /// top are not on screen: what they would say is dropped.
    fn take_view_messages(&mut self) {
        // Only the view on top speaks. A view below keeps its message for
        // when it is on top again: the list's "… is no longer in this
        // list" after Back from the PR view (NEX-202).
        if let Some(m) = self.stack.last_mut().and_then(|v| v.take_message()) {
            self.say(m);
        }
    }

    /// The PR of a bar write arrived (NEX-45): check the thread, then
    /// prepare the write as its key would. A thread write waits for the
    /// PR's threads.
    fn bar_prepare(&mut self, view: &gic_core::cache::PrView) {
        let Some(bw) = self.bar_write.clone() else {
            return;
        };
        if let Some(thread) = &bw.thread {
            let Some(detail) = &view.detail else {
                return; // not read yet: the next update has it
            };
            if !detail.threads.iter().any(|t| t.node_id == *thread) {
                self.bar_write = None;
                return self.notify(
                    format!(
                        "no review thread {} on this PR; nothing was sent",
                        clean(thread)
                    ),
                    true,
                );
            }
        }
        let target = WriteTarget {
            pr: view.summary.id.clone(),
            pr_ref: view.summary.pr_ref.clone(),
            node_id: view.node_id.clone(),
            thread: bw.thread.clone(),
            place: None,
            seen_head: view
                .summary
                .details
                .as_ref()
                .and_then(|d| d.head_sha.clone()),
        };
        // Kept until `Prepared`, for the text and the reviewer.
        self.handle_action(Action::Send(Command::Prepare {
            target,
            kind: bw.kind,
        }));
        if matches!(&self.flow, Some(Flow::Preparing(t, ..)) if t.pr == view.summary.id) {
            self.bar_write = Some(BarWrite { sent: true, ..bw });
        } else {
            self.bar_write = None;
        }
    }

    /// A bar write's context arrived: fill in `--body` and the login,
    /// then ask as the keys do. What the bar did not give, the dialog asks.
    fn bar_advance(
        &mut self,
        mut w: Box<Write>,
        bw: BarWrite,
        marks: Option<Box<gic_core::viewed::Plan>>,
    ) {
        if let Some(text) = &bw.body {
            match review::check_body(text) {
                Ok(body) => {
                    w.body = Some(body.text);
                    w.spaces_replaced = body.spaces_replaced;
                }
                Err(why) => return self.notify(why, true),
            }
        }
        if let Some(login) = &bw.login {
            match w
                .context
                .askable()
                .find(|r| r.login.eq_ignore_ascii_case(login))
            {
                Some(r) => w.reviewer = Some(r.clone()),
                None => {
                    let read = w.context.reviewers.len() + w.context.candidates.len();
                    let cut = if w.context.candidates_more > 0 {
                        format!(
                            " (gic read {read} of them here; in a shell, gic pr request-review \
                             looks the login up)"
                        )
                    } else {
                        String::new()
                    };
                    return self.notify(
                        format!(
                            "{} is not a past reviewer nor someone this repo can assign{cut}; \
                             nothing was sent",
                            clean(login)
                        ),
                        true,
                    );
                }
            }
        }
        if w.body.is_some() || w.reviewer.is_some() {
            self.confirm(w, marks);
        } else {
            self.advance(w, marks);
        }
    }

    /// A write's context arrived: the text, the reviewer, then the question.
    fn advance(&mut self, mut w: Box<Write>, marks: Option<Box<gic_core::viewed::Plan>>) {
        if w.kind.needs_body() && self.demo {
            // No editor in the demo: it is a child process.
            w.body = Some(gic_core::demo::EXAMPLE_TEXT.to_owned());
            self.confirm(w, marks);
        } else if w.kind.needs_body() {
            self.edit = Some(
                self.drafts
                    .get(&draft_key(&w.target, w.kind))
                    .cloned()
                    .unwrap_or_default(),
            );
            self.flow = Some(Flow::Editing(w));
        } else if w.kind == WriteKind::RequestReview {
            // The reviewer last chosen for this PR (NEX-246), by node ID;
            // one no longer offered gives the first row, never another
            // person in its place.
            let at = self
                .reviewer_memory
                .find_key(&w.target.pr, w.context.askable().map(|r| r.id.as_str()))
                .unwrap_or(0);
            self.flow = Some(Flow::Picking(w, Choice::at(at)));
        } else {
            self.confirm(w, marks);
        }
    }

    /// Ask about a write whose text and reviewer are known.
    fn confirm(&mut self, w: Box<Write>, marks: Option<Box<gic_core::viewed::Plan>>) {
        self.question.set(None);
        self.flow = Some(Flow::Confirming(w, marks));
    }

    /// The Viewed marks an approve's dialog names (doc 73): those of its
    /// PR that wait, for the head the user saw. They stay as they are now
    /// until the answer (`gic_core::viewed::goes_with` may take them out).
    fn path_reviewers_text(&self, said: &review::PathReviewers) -> String {
        use review::PathReviewers;
        const UNKNOWN: &str = "who reviewed its files before: not known";
        match said {
            PathReviewers::NoHistory => {
                format!("{UNKNOWN}; no merged PRs of this repo are stored (:xray path reads them)")
            }
            PathReviewers::NoFiles => format!("{UNKNOWN}; its files are not stored"),
            PathReviewers::Unreadable(why) => format!("{UNKNOWN}; {}", clean(why)),
            PathReviewers::Known {
                from_ms,
                files,
                files_total,
                people,
                left_out,
            } => {
                let since = jiff::Timestamp::from_millisecond(*from_ms).map_or_else(
                    |_| "a time not known".to_owned(),
                    |t| {
                        t.to_zoned_datetime(self.tz.clone())
                            .strftime("%-d %b %Y")
                            .to_string()
                    },
                );
                let cut = if files < files_total {
                    format!(" (its first {files} of {files_total} files)")
                } else {
                    String::new()
                };
                match (people.is_empty(), *left_out) {
                    (true, 0) => {
                        format!("no stored review of its files in PRs merged since {since}{cut}")
                    }
                    (true, n) => format!(
                        "{n} reviewed its files in stored PRs merged since {since}{cut}; \
                         none of them can be asked here"
                    ),
                    (false, 0) => {
                        format!("reviewed its files: in stored PRs merged since {since}{cut}")
                    }
                    (false, n) => format!(
                        "reviewed its files: in stored PRs merged since {since}{cut}; \
                         {n} more who cannot be asked here"
                    ),
                }
            }
        }
    }

    fn marks_with(
        &self,
        target: &WriteTarget,
        kind: WriteKind,
    ) -> Option<Box<gic_core::viewed::Plan>> {
        if kind != WriteKind::Approve || self.read_only {
            return None;
        }
        let waiting = self.waiting_marks.borrow();
        let m = waiting.get(&target.pr)?;
        (!m.sending
            && !m.marks.is_empty()
            && Some(&m.head_oid) == target.seen_head.as_ref()
            && m.node_id == target.node_id)
            .then(|| Box::new(m.plan(&target.pr)))
    }

    /// How many marks of `plan` still wait as they are in it.
    fn marks_kept(&self, plan: &gic_core::viewed::Plan) -> u64 {
        let waiting = self.waiting_marks.borrow();
        let w = waiting
            .get(&plan.pr)
            .filter(|w| w.head_oid == plan.head_oid);
        w.map_or(0, |w| {
            let kept = |m: &&gic_core::viewed::Mark| w.marks.get(&m.path) == Some(&m.viewed);
            plan.marks.iter().filter(kept).count() as u64
        })
    }

    /// Keys in the reviewer choice and the confirmation. Only `y` sends;
    /// Enter, `n`, `q` and Esc cancel. The hints name each key (NEX-73).
    fn dialog_key(&mut self, key: KeyEvent) {
        let plain = !key.modifiers.intersects(
            crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::ALT,
        );
        match self.flow.take() {
            // The dialog is open, but the head is not checked yet: `y`
            // sends nothing (NEX-154).
            Some(Flow::Preparing(target, kind, early, marks)) => match key.code {
                KeyCode::Char('y' | 'Y') if plain => {
                    self.flow = Some(Flow::Preparing(target, kind, true, marks));
                }
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc | KeyCode::Enter => {
                    self.bar_write = None;
                    self.cancelled(marks.as_deref());
                }
                KeyCode::Char('c') if !plain => {
                    self.bar_write = None;
                    self.cancelled(marks.as_deref());
                }
                _ => self.flow = Some(Flow::Preparing(target, kind, early, marks)),
            },
            Some(Flow::Stopped(target, kind, why)) => match key.code {
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc | KeyCode::Enter => {}
                KeyCode::Char('c') if !plain => {}
                _ => self.flow = Some(Flow::Stopped(target, kind, why)),
            },
            Some(Flow::Picking(mut w, mut choice)) => {
                let n = w.context.askable().count();
                if matches!(key.code, KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q'))
                    && let Some(i) = choice.of(n)
                    && let Some(r) = w.context.askable().nth(i)
                {
                    self.reviewer_memory
                        .keep(w.target.pr.clone(), r.id.clone(), i);
                }
                match key.code {
                    _ if choice.key(&key, n) => self.flow = Some(Flow::Picking(w, choice)),
                    KeyCode::Enter => {
                        w.reviewer = choice
                            .of(n)
                            .and_then(|i| w.context.askable().nth(i).cloned());
                        self.confirm(w, None);
                    }
                    KeyCode::Esc | KeyCode::Char('q') => self.cancelled(None),
                    _ => self.flow = Some(Flow::Picking(w, choice)),
                }
            }
            // Open, but the run is not read yet: `y` sends nothing
            // (NEX-169).
            Some(Flow::PreparingRerun(pr, pr_ref, early)) => match key.code {
                KeyCode::Char('y' | 'Y') if plain => {
                    self.flow = Some(Flow::PreparingRerun(pr, pr_ref, true));
                }
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc | KeyCode::Enter => {
                    self.notify("cancelled; nothing was sent".into(), false);
                }
                KeyCode::Char('c') if !plain => {
                    self.notify("cancelled; nothing was sent".into(), false);
                }
                _ => self.flow = Some(Flow::PreparingRerun(pr, pr_ref, early)),
            },
            // The head is not checked yet: `y` sends nothing (NEX-154).
            Some(Flow::PreparingViewed(plan, early)) => match key.code {
                KeyCode::Char('y' | 'Y') if plain => {
                    self.flow = Some(Flow::PreparingViewed(plan, true));
                }
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc | KeyCode::Enter => {
                    self.keep_marks(plan.marks.len());
                }
                KeyCode::Char('c') if !plain => self.keep_marks(plan.marks.len()),
                _ => self.flow = Some(Flow::PreparingViewed(plan, early)),
            },
            // No frame showed the question, as in `Confirming` below.
            Some(flow @ (Flow::ConfirmingViewed(_) | Flow::ConfirmingRerun(_)))
                if plain
                    && matches!(key.code, KeyCode::Char('y' | 'Y'))
                    && self.question.get().is_none() =>
            {
                self.flow = Some(flow);
            }
            Some(Flow::ConfirmingViewed(plan)) => match key.code {
                KeyCode::Char('y' | 'Y') if plain => {
                    self.notify(
                        format!("sending: Viewed marks{}", self.theme.icons.ellipsis),
                        false,
                    );
                    let pr = plan.pr.clone();
                    self.marks_sending(&pr, true);
                    self.flow = Some(Flow::SendingViewed(plan.clone(), None));
                    self.send_write(Command::SendViewed(plan));
                    // The session did not take it.
                    if self.flow.is_none() {
                        self.marks_sending(&pr, false);
                    }
                }
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc | KeyCode::Enter => {
                    self.keep_marks(plan.marks.len());
                }
                KeyCode::Char('c') if !plain => self.keep_marks(plan.marks.len()),
                _ => self.flow = Some(Flow::ConfirmingViewed(plan)),
            },
            Some(Flow::ViewedReport(title, lines)) => match key.code {
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc | KeyCode::Enter => {}
                KeyCode::Char('c') if !plain => {}
                _ => self.flow = Some(Flow::ViewedReport(title, lines)),
            },
            Some(Flow::ConfirmingRerun(plan)) => match key.code {
                KeyCode::Char('y' | 'Y') if plain => {
                    self.notify(
                        format!("sending: re-run failed jobs{}", self.theme.icons.ellipsis),
                        false,
                    );
                    self.flow = Some(Flow::SendingRerun(plan.pr.clone(), plan.pr_ref.to_string()));
                    self.send_write(Command::Rerun(plan));
                }
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc | KeyCode::Enter => {
                    self.notify("cancelled; nothing was sent".into(), false);
                }
                KeyCode::Char('c') if !plain => {
                    self.notify("cancelled; nothing was sent".into(), false);
                }
                _ => self.flow = Some(Flow::ConfirmingRerun(plan)),
            },
            Some(Flow::Confirming(w, marks)) => match key.code {
                // No frame showed the question: an update is not drawn at
                // once, a key comes at once.
                KeyCode::Char('y' | 'Y') if plain && self.question.get().is_none() => {
                    self.flow = Some(Flow::Confirming(w, marks));
                }
                // The demo ends here: no write leaves the app.
                KeyCode::Char('y' | 'Y') if plain && self.demo => {
                    self.notify(self.no_write(), false);
                }
                KeyCode::Char('y' | 'Y') if plain => {
                    let marks = marks.filter(|_| self.question.get() == Some(true));
                    self.notify(
                        format!(
                            "sending: {} {}{}",
                            w.kind.verb(),
                            w.target.pr_ref,
                            self.theme.icons.ellipsis
                        ),
                        false,
                    );
                    self.merge_sent = (w.kind == WriteKind::Merge)
                        .then(|| review::merge_how(&w.context).ok())
                        .flatten();
                    let pr = marks.as_ref().map(|plan| plan.pr.clone());
                    if let Some(pr) = &pr {
                        self.marks_sending(pr, true);
                    }
                    self.flow = Some(Flow::Sending(w.target.clone(), w.kind, marks));
                    self.send_write(Command::Write(w));
                    // The session did not take it.
                    if let Some(pr) = pr.filter(|_| self.flow.is_none()) {
                        self.marks_sending(&pr, false);
                    }
                }
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc | KeyCode::Enter => {
                    self.cancelled(marks.as_deref());
                }
                KeyCode::Char('c') if !plain => self.cancelled(marks.as_deref()),
                _ => self.flow = Some(Flow::Confirming(w, marks)),
            },
            other => self.flow = other,
        }
    }

    /// A write's context arrived for the dialog that waits for it. The
    /// write is for the head the user saw, or for none (NEX-154): new
    /// commits since then send nothing.
    fn prepared(&mut self, target: &WriteTarget, kind: WriteKind, context: &WriteContext) {
        if let Some(seen) = &target.seen_head
            && *seen != context.head_oid
        {
            let short = |oid: &str| oid.chars().take(12).collect::<String>();
            let why = format!(
                "The PR has new commits since you looked: its head was {}, now {}. \
                 Nothing was sent: press r to read the PR again, look at what changed, \
                 then try again.",
                short(seen),
                short(&context.head_oid)
            );
            self.bar_write = None;
            self.notify(why.clone(), true);
            self.flow = Some(Flow::Stopped(target.clone(), kind, why));
            return;
        }
        let marks = match self.flow.take() {
            Some(Flow::Preparing(.., marks)) => marks,
            _ => None,
        };
        let marks = marks.filter(|plan| gic_core::viewed::goes_with(plan, context));
        let w = Box::new(Write {
            target: target.clone(),
            kind,
            context: context.clone(),
            body: None,
            spaces_replaced: 0,
            reviewer: None,
        });
        match self.bar_write.take() {
            Some(bw) if bw.pr.as_ref() == Some(&target.pr) && bw.kind == kind => {
                self.bar_advance(w, bw, marks);
            }
            other => {
                self.bar_write = other;
                self.advance(w, marks);
            }
        }
    }

    /// The title of a write's question.
    fn asks(&self) -> &'static str {
        if self.demo {
            "confirm · demo data: nothing is sent"
        } else {
            "confirm · nothing is sent without y"
        }
    }

    fn cancelled(&mut self, marks: Option<&gic_core::viewed::Plan>) {
        let wait = match marks.map_or(0, |plan| self.marks_kept(plan)) {
            0 => String::new(),
            n => format!(" · {} here", marks_wait(n)),
        };
        self.notify(format!("cancelled; nothing was sent{wait}"), false);
    }

    /// Whether the command bar is open.
    pub fn bar_open(&self) -> bool {
        self.bar.is_some()
    }

    /// The chosen PR as the bar completes it: `owner/name#123` and its
    /// title (NEX-159).
    fn bar_chosen(&self) -> Option<(String, String)> {
        self.top().chosen_pr().map(|p| {
            (
                format!("{}#{}", p.pr_ref.full_name, p.pr_ref.number),
                p.title.clone(),
            )
        })
    }

    fn bar_key(&mut self, key: KeyEvent) {
        let chosen = self.bar_chosen();
        let actions = self.palette_actions();
        let view = self.top().name();
        let Some(bar) = self.bar.as_mut() else {
            return;
        };
        let ctx = Context {
            aliases: &self.aliases,
            sections: &self.section_titles,
            history: &self.history,
            values: &self.values,
            chosen: chosen.as_ref().map(|(r, t)| (r.as_str(), t.as_str())),
            scopes: &self.scopes,
            paths: self.paths.as_deref(),
        };
        let values = std::sync::Arc::clone(&self.values);
        let palette = Palette {
            view,
            actions: &actions,
            prs: &values.prs,
            repos: &values.repos,
        };
        match bar.handle_key_in(key, ctx, palette) {
            BarEvent::None => self.ask_paths(),
            BarEvent::Close => self.bar = None,
            BarEvent::Run(line) => self.run_line(&line),
            // A palette action: as if the key were pressed with no bar.
            BarEvent::Key(key) if key == HOME => {
                self.bar = None;
                self.close_to_root();
            }
            BarEvent::Key(key) => {
                self.bar = None;
                self.handle_key(key);
            }
            // `@repo` (founder, 2026-11-01): the list, filtered to it.
            BarEvent::Repo(repo) => {
                self.bar = None;
                self.close_to_root();
                let action = self.stack[0].filter_to(&format!("repo:{repo}"));
                self.handle_action(action);
            }
        }
    }

    /// Ask the session for the paths of the repo the bar's word needs
    /// (NEX-352), once per repo while the bar is open. An answer for
    /// another repo is dropped (`Update::RepoPaths`).
    fn ask_paths(&mut self) {
        let Some(bar) = &self.bar else {
            return;
        };
        // Only `xray path` completes paths, and completion reads the
        // words as typed: a line without `path` needs no second
        // completion on this key.
        if !bar.value().split_whitespace().any(|w| w == "path") {
            return;
        }
        let ctx = Context {
            aliases: &self.aliases,
            sections: &self.section_titles,
            history: &self.history,
            values: &self.values,
            chosen: None,
            scopes: &self.scopes,
            paths: self.paths.as_deref(),
        };
        let Some(repo) = bar.completion(ctx).paths_of else {
            return;
        };
        if self.paths_asked.as_ref() != Some(&repo) {
            self.paths_asked = Some(repo.clone());
            self.paths = None;
            self.send(Command::RepoPaths { repo });
        }
    }

    /// The palette's actions (NEX-257): the keys of the view on top and
    /// the global ones that would work once the bar closes, from the same
    /// tables the header and `?` read. Keys that only move or scroll are
    /// left out, and so are the bar itself, Ctrl-C, Ctrl-Z and `[` (Esc
    /// is back too).
    fn palette_actions(&self) -> Vec<command_bar::Action> {
        let top = self.top();
        let action = |global: bool, note: Option<crate::components::ActionNote>| {
            move |(label, hint, key): (String, String, KeyEvent)| command_bar::Action {
                label,
                hint,
                key,
                global,
                row: false,
                note: note.clone(),
            }
        };
        let mut out: Vec<command_bar::Action> = top
            .keymap()
            .iter()
            .enumerate()
            .filter(|(i, e)| !keys::moves(e) && keys::available(top, *i))
            .flat_map(|(i, e)| {
                keys::palette_parts(e)
                    .into_iter()
                    .map(action(false, top.note(i)))
            })
            .collect();
        if self.global_usable(GOTO) {
            let go_to = keys::palette_parts(&GLOBAL[GOTO]).into_iter();
            out.extend(go_to.map(|part| command_bar::Action {
                row: true,
                ..action(false, None)(part)
            }));
        }
        // `[` is back too: offered where Esc means something else (a
        // feed's filter, review of #330).
        let back = if self.global_usable(BACK) {
            BACK
        } else {
            BACK_KEY
        };
        // The places first, in one order (founder, 2026-11-24), each with
        // what its view holds.
        if self.stack.len() > 1 {
            let hint = if self.stack.len() == 2 && back == BACK {
                "esc"
            } else {
                ""
            };
            let label = "pull requests".to_owned();
            let note = self.place_note(None);
            out.push(action(true, note)((label, hint.to_owned(), HOME)));
        }
        for i in [
            NEXT, FOLLOWING, ISSUES, LANDED, BOARD, ACTIVITY, SCOPE, back, FORWARD, LAST, HEADER,
            HELP, QUIT,
        ] {
            if self.q_goes_back(i) {
                // `q` goes back here: "quit" runs Ctrl-C, which quits from
                // every view (NEX-278).
                out.push(action(true, None)((
                    GLOBAL[QUIT].label.to_owned(),
                    "ctrl-c".to_owned(),
                    KeyEvent::new(KeyCode::Char('c'), crossterm::event::KeyModifiers::CONTROL),
                )));
            } else if self.global_usable(i) && !self.opens_the_top(i) {
                let note = match i {
                    FOLLOWING => self.followed_note(),
                    _ => self.place_key(i).and_then(|k| self.place_note(Some(&k))),
                };
                out.extend(
                    keys::palette_parts(&GLOBAL[i])
                        .into_iter()
                        .map(action(true, note)),
                );
            }
        }
        out
    }

    /// Run one bar line: an alias expands first; `q` and `quit` are the
    /// TUI's own; the rest is the shared grammar.
    fn run_line(&mut self, line: &str) {
        let expanded = grammar::expand_alias(line, &self.aliases);
        match expanded.trim() {
            "" => {
                self.bar = None;
                return;
            }
            "q" | "quit" => {
                self.leave();
                return;
            }
            "scope" => {
                self.bar = None;
                self.open_scope_picker();
                return;
            }
            // `:scope work`, `:scope off`, `:scope org:acme` (NEX-321).
            said if said.split_whitespace().next() == Some("scope") => {
                let arg = said.trim_start_matches("scope").trim();
                let known = self.known_repos();
                match gic_core::scope::choose(arg, &self.scopes, &known) {
                    Ok(choice) => {
                        self.bar = None;
                        self.use_scope(match choice {
                            gic_core::scope::Choice::Off => Pick::Off,
                            gic_core::scope::Choice::On(s) => Pick::On(s),
                        });
                        self.remember(line);
                    }
                    Err(message) => {
                        if let Some(bar) = self.bar.as_mut() {
                            bar.show_error(message);
                        }
                    }
                }
                return;
            }
            "theme" => {
                self.bar = None;
                self.note_saved_look();
                let before = self.look();
                let row = ThemeName::FAMILIES.map(|f| f == before.theme.family());
                let kept = self.theme_picks.unwrap_or(ThemeName::FAMILIES);
                let picks = std::array::from_fn(|i| {
                    if ThemeName::FAMILIES[i] == before.theme.family() {
                        before.theme
                    } else {
                        kept[i]
                    }
                });
                self.theme_picker = Some(ThemePicker {
                    before,
                    choice: Choice::at(row.iter().position(|r| *r).unwrap_or(0)),
                    picks,
                });
                return;
            }
            // `:theme dark`, `:theme cendre-soft` (founder, 2026-11-05):
            // shown and saved at once.
            said if said.split_whitespace().next() == Some("theme") => {
                let words: Vec<&str> = said.split_whitespace().skip(1).collect();
                let word = match words[..] {
                    [word] => gic_core::config::ThemeWord::parse(word),
                    _ => gic_core::config::ThemeWord::parse(&words.join(" ")),
                };
                match word {
                    Ok(word) => {
                        self.bar = None;
                        self.note_saved_look();
                        let before = self.look();
                        let after = match word {
                            gic_core::config::ThemeWord::Mode(mode) => ThemeLook { mode, ..before },
                            gic_core::config::ThemeWord::Theme(theme) => {
                                ThemeLook { theme, ..before }
                            }
                        };
                        self.show_look(after);
                        self.keep_look();
                        self.remember(line);
                    }
                    Err(message) => {
                        if let Some(bar) = self.bar.as_mut() {
                            bar.show_error(message);
                        }
                    }
                }
                return;
            }
            _ => {}
        }
        // A left-out <PR> is the selected one (NEX-153).
        let selected = self.top().chosen_pr().map(|p| p.id.to_string());
        let result = match grammar::parse_bar_in(&expanded, selected.as_deref()) {
            Ok(BarOutcome::Run(cmd)) => self.run_command(cmd),
            Ok(BarOutcome::Help(text)) => {
                if let Some(bar) = self.bar.as_mut() {
                    bar.show_help(text);
                }
                return;
            }
            // `pr` alone: the popup lists its subcommands.
            Ok(BarOutcome::Choose(line)) => {
                if let Some(bar) = self.bar.as_mut() {
                    bar.set_line(&line);
                }
                return;
            }
            Err(e) => Err(e.to_string()),
        };
        match result {
            Ok(()) => self.remember(line),
            Err(message) => {
                if let Some(bar) = self.bar.as_mut() {
                    bar.show_error(message);
                }
            }
        }
    }

    /// Save a line that ran, here at once and in the account's file.
    fn remember(&mut self, line: &str) {
        let line = line.trim().to_owned();
        self.history.retain(|l| *l != line);
        self.history.insert(0, line.clone());
        self.history.truncate(history::MAX_LINES);
        self.send(Command::Remember(line));
    }

    /// Run a parsed command. The bar closes, except while `pr show` looks
    /// up a PR. An error leaves the bar open with the message.
    fn run_command(&mut self, cmd: grammar::Command) -> Result<(), String> {
        match cmd {
            grammar::Command::Sync(args) => {
                self.bar = None;
                self.send(if args.full {
                    Command::Resync(args.repo)
                } else {
                    Command::Refresh
                });
            }
            grammar::Command::Activity(args) => {
                if args.filter.is_some() {
                    return Err("--filter is for the shell: press / in the view".into());
                }
                let filter = gic_core::events::Filter::from_args(&args)?;
                self.bar = None;
                let action = self.activity_view(filter);
                self.handle_action(action);
            }
            grammar::Command::Landed(args) => {
                if args.filter.is_some() {
                    return Err("--filter is for the shell: press / in the view".into());
                }
                let filter = gic_core::landed::Filter::from_args(&args)?;
                self.bar = None;
                let action = self.landed_view(filter);
                self.handle_action(action);
            }
            grammar::Command::Issues => {
                self.bar = None;
                let action = self.issues_view();
                self.handle_action(action);
            }
            grammar::Command::Doctor(args) => {
                self.bar = None;
                // A top-level view, as `:next` (NEX-158). It has no view
                // key: each `:doctor` is a new run. Opened, the view asks
                // the session to run it (`reopen`).
                self.handle_action(Action::Top(Box::new(
                    crate::components::doctor::DoctorView::new(args),
                )));
            }
            grammar::Command::Schema(_) => {
                return Err("schema runs in a shell: gic schema".into());
            }
            grammar::Command::Watch(_) => {
                return Err("watch runs in a shell: gic watch pr <PR> --until <state>".into());
            }
            grammar::Command::Skill(_) => {
                return Err("skill runs in a shell: gic skill install".into());
            }
            grammar::Command::Config(_) => {
                return Err("config runs in a shell: gic config example".into());
            }
            grammar::Command::Stats(_) => {
                return Err("stats runs in a shell: gic stats forget".into());
            }
            grammar::Command::Mcp(_) => {
                return Err("mcp runs in a shell: an MCP client starts gic mcp".into());
            }
            grammar::Command::Demo => {
                return Err("demo runs in a shell: gic demo".into());
            }
            grammar::Command::Completions(_) => {
                return Err("completions runs in a shell: gic completions zsh".into());
            }
            grammar::Command::AgentContext(_) => {
                return Err("agent-context runs in a shell: gic agent-context <PR>".into());
            }
            // NEX-440 (founder, 2026-12-05): `:shipped --since 7d` opens
            // the Shipped tab of `:next` with that window. Text to share and
            // the filters run in a shell; the tab's `/` filters.
            grammar::Command::Shipped(args) => {
                if args.format.is_some()
                    || args.receipt
                    || args.public
                    || args.repo.is_some()
                    || args.head_prefix.is_some()
                    || args.label.is_some()
                {
                    return Err(
                        "shipped's text and filters run in a shell: gic shipped --format md; \
                                the tab filters with /"
                            .into(),
                    );
                }
                self.bar = None;
                self.handle_action(self.next_view());
                if let Some(c) = self.top_mut().show_shipped(args.since) {
                    self.send(c);
                }
                return Ok(());
            }
            grammar::Command::Status(_) => {
                return Err("status runs in a shell: gic status --line".into());
            }
            // NEX-423: `:issue <ref>` opens the issue view; the rest runs
            // in a shell.
            grammar::Command::Issue(
                grammar::IssueCommand::Show(grammar::IssueShowArgs { issue, .. })
                | grammar::IssueCommand::Status(grammar::IssueArgs { issue }),
            ) => {
                let target = grammar::IssueTarget::parse(&issue).map_err(|e| e.to_string())?;
                self.bar = None;
                self.handle_action(Action::OpenIssue(Box::new(target), None));
            }
            grammar::Command::Issue(_) => {
                return Err("issue runs in a shell: gic issue list|comment|label|…".into());
            }
            grammar::Command::Next(_) => {
                self.bar = None;
                // Opened, the view asks for the queue (`reopen`).
                self.handle_action(self.next_view());
                return Ok(());
            }
            grammar::Command::Pr(
                p @ (PrCommand::Approve(_)
                | PrCommand::RequestChanges(_)
                | PrCommand::Comment(_)
                | PrCommand::Reply(_)
                | PrCommand::Resolve(_)
                | PrCommand::Unresolve(_)
                | PrCommand::Ready(_)
                | PrCommand::Draft(_)
                | PrCommand::RequestReview(_)
                | PrCommand::Merge(_)
                | PrCommand::Close(_)
                | PrCommand::Reopen(_)),
            ) => {
                let Some(call) = p.write() else {
                    return Ok(());
                };
                // The demo shows the dialog; its `y` sends nothing.
                if self.read_only && !self.demo {
                    return Err(self.no_write());
                }
                if call.confirm.is_some() {
                    return Err("--confirm is for the shell; here the dialog asks".into());
                }
                if call.text.body_file.is_some() {
                    return Err(
                        "--body-file is for the shell; use --body, or leave it out to write \
                         in your editor"
                            .into(),
                    );
                }
                if call.place.is_some() {
                    return Err("--path is for the shell; here open the diff (d), put the \
                                line cursor on the line (J), then c"
                        .into());
                }
                let target = self.bar_target(&call.pr)?;
                if let Some(bar) = self.bar.as_mut() {
                    bar.finding(target.clone());
                }
                self.ci_target = None;
                self.xray_target = None;
                self.bar_write = Some(BarWrite {
                    target: target.clone(),
                    pr: None,
                    kind: call.kind,
                    thread: call.thread,
                    login: call.login,
                    body: call.text.body,
                    sent: false,
                });
                self.send(Command::Find(target));
            }
            grammar::Command::Pr(PrCommand::List(args)) => {
                if args.head_prefix.is_some() {
                    return Err("--head-prefix is for the shell: gic pr list --head-prefix".into());
                }
                let index =
                    if let Some(title) = &args.section {
                        let found = Section::named(&self.sections, title);
                        Some(found.ok_or_else(|| {
                            format!(
                                "no section `{title}`; sections: {}",
                                self.section_titles.join(", ")
                            )
                        })?)
                    } else if args.needs_review {
                        let key = Section::review_queue().key;
                        Some(self.sections.iter().position(|s| s.key == key).ok_or(
                            "no section lists your review requests; add one to the config",
                        )?)
                    } else if args.mine {
                        // NEX-236: the section with `:next`'s query for my PRs.
                        let key = gic_core::next::Source::Mine.section().key;
                        Some(
                            self.sections
                                .iter()
                                .position(|s| s.key == key)
                                .ok_or("no section lists your open PRs; add one to the config")?,
                        )
                    } else {
                        None
                    };
                self.bar = None;
                self.close_to_root();
                if let Some(i) = index {
                    let action = self.stack[0].show_section(i);
                    self.handle_action(action);
                }
            }
            grammar::Command::Pr(PrCommand::Overlap(args)) => {
                self.bar = None;
                // Opened, the view asks for the map (`reopen`).
                self.handle_action(Action::Top(Box::new(
                    crate::components::overlap::OverlapView::new(args.repo),
                )));
                return Ok(());
            }
            // `pr status` in the TUI is the PR view: its Merge line says
            // why the PR waits (NEX-101).
            // `pr threads`: the PR view lists its threads.
            grammar::Command::Pr(PrCommand::Threads(grammar::PrThreadsArgs { pr, .. })) => {
                let target = self.bar_target(&pr)?;
                if let Some(bar) = self.bar.as_mut() {
                    bar.finding(target.clone());
                }
                self.ci_target = None;
                self.xray_target = None;
                self.send(Command::Find(target));
            }
            grammar::Command::Pr(
                PrCommand::Show(grammar::PrShowTextArgs { pr, .. })
                | PrCommand::Status(grammar::PrShowArgs { pr }),
            ) => {
                let target = self.bar_target(&pr)?;
                if let Some(bar) = self.bar.as_mut() {
                    bar.finding(target.clone());
                }
                self.ci_target = None;
                self.xray_target = None;
                self.send(Command::Find(target));
            }
            // NEX-234: a path of a repo, a top-level view.
            grammar::Command::Xray(grammar::XrayCommand::Path(args)) => {
                let ask =
                    gic_core::xray::path::Ask::new(&args.repo, &args.path, args.since.as_deref())
                        .map_err(|e| e.to_string())?;
                self.bar = None;
                // Opened, the view asks for the path (`reopen`).
                self.handle_action(Action::Top(Box::new(
                    crate::components::xray_path::PathView::new(ask),
                )));
                return Ok(());
            }
            // NEX-33: the tree opens when the PR is found.
            grammar::Command::Xray(grammar::XrayCommand::Pr(args)) => {
                let target = self.bar_target(&args.pr)?;
                if let Some(bar) = self.bar.as_mut() {
                    bar.finding(target.clone());
                }
                self.ci_target = None;
                self.xray_target = Some(target.clone());
                self.xray_compare = None;
                self.send(Command::Find(target));
            }
            // NEX-345: the tree opens when the PR is found, and the two
            // versions compared over it when its commits are read.
            grammar::Command::Xray(grammar::XrayCommand::Compare(args)) => {
                if args.all {
                    return Err("--all is for the shell; here l shows the folded files".into());
                }
                let a = Named::parse(&args.a).map_err(|e| e.to_string())?;
                let b = Named::parse(&args.b).map_err(|e| e.to_string())?;
                let target = self.bar_target(&args.pr)?;
                if let Some(bar) = self.bar.as_mut() {
                    bar.finding(target.clone());
                }
                self.ci_target = None;
                self.xray_target = Some(target.clone());
                self.xray_compare = Some((a, b));
                self.send(Command::Find(target));
            }
            grammar::Command::Search(args) => {
                self.bar = None;
                // Opened, the view asks for its query (`reopen`).
                self.handle_action(Action::Top(Box::new(
                    crate::components::search::SearchView::new(
                        &args.query(),
                        self.tz.clone(),
                        self.queries.clone(),
                    ),
                )));
                return Ok(());
            }
            grammar::Command::Ci(args) => {
                if args.needs_look {
                    return Err("--needs-look is for the shell: gic ci <PR> --needs-look".into());
                }
                // `ci rerun` in the TUI opens the checks: `R` re-runs one
                // run there, after asking (ADR 0024).
                let (pr, rerun) = match (&args.action, &args.pr) {
                    (Some(grammar::CiAction::Rerun(r)), _) => (&r.pr, true),
                    // The checks view shows the failed jobs; `l` opens a log.
                    (Some(grammar::CiAction::Failures(f)), _) => (&f.pr, false),
                    (None, Some(pr)) => (pr, false),
                    // The section's failing and running PRs (NEX-31).
                    (None, None) => {
                        self.bar = None;
                        self.handle_action(self.ci_board_view());
                        return Ok(());
                    }
                };
                self.ci_rerun_hint = rerun;
                let target = self.bar_target(pr)?;
                if let Some(bar) = self.bar.as_mut() {
                    bar.finding(target.clone());
                }
                self.ci_target = Some(target.clone());
                self.xray_target = None;
                self.send(Command::Find(target));
            }
        }
        Ok(())
    }

    /// A bar command's PR: a bare number is in the selected row's repo
    /// (NEX-153).
    fn bar_target(&self, text: &str) -> Result<PrTarget, String> {
        let repo = self.top().chosen_pr().map(|p| p.pr_ref.full_name.clone());
        PrTarget::parse_in(text, repo.as_deref()).map_err(|e| e.to_string())
    }

    /// The activity feed with `filter`, a top-level view; opening it asks
    /// the session for it.
    fn activity_view(&self, filter: gic_core::events::Filter) -> Action {
        Action::Top(Box::new(crate::components::activity::ActivityView::new(
            filter,
            self.tz.clone(),
        )))
    }

    /// `:next`, as `Q` and the bar open it.
    fn next_view(&self) -> Action {
        Action::Top(Box::new(
            crate::components::next::NextView::new()
                .with_viewer(self.account.as_deref())
                .with_zone(self.tz.clone()),
        ))
    }

    /// The CI board, as `M` and the bar open it.
    fn ci_board_view(&self) -> Action {
        Action::Top(Box::new(crate::components::ci_board::CiBoardView::new(
            self.tz.clone(),
        )))
    }

    /// The issues view, a top-level view (NEX-422).
    fn issues_view(&self) -> Action {
        Action::Top(Box::new(
            crate::components::issues::IssuesView::new(self.issue_tabs.clone())
                .with_read_only(self.read_only)
                .with_demo(self.demo)
                .with_account(self.account.as_deref()),
        ))
    }

    /// The issue tabs of the config, in its order (NEX-422).
    pub fn set_issue_tabs(&mut self, tabs: Vec<gic_core::issues::Tab>) {
        if !tabs.is_empty() {
            self.issue_tabs = tabs;
        }
    }

    /// What landed, with `filter`, a top-level view.
    fn landed_view(&self, filter: gic_core::landed::Filter) -> Action {
        Action::Top(Box::new(crate::components::landed::LandedView::new(
            filter,
            self.tz.clone(),
        )))
    }

    /// Close every view above the list; `]` brings them back in order.
    fn close_to_root(&mut self) {
        self.pop_to(1, None);
    }

    /// Close the views above the first `len`; `]` brings them back in
    /// order. A view that leaves tells the session (`on_leave`), except a
    /// view named `staying`: another view of its kind replaces it, so the
    /// user stays there (NEX-158). The session stops a PR's refresh when
    /// no PR is on screen any more.
    /// Returns whether the view that comes back was asked to read again.
    fn pop_to(&mut self, len: usize, staying: Option<&str>) -> bool {
        self.swap = false;
        if self.stack.len() <= len.max(1) {
            return false;
        }
        let popped = self.take_above(len, staying);
        let read = self.came_back_to(&popped);
        self.forward.extend(popped);
        read
    }

    /// Take the views above the first `len` off the stack, the top one
    /// first. Each saves and tells the session it leaves, except a view
    /// named `staying`.
    fn take_above(&mut self, len: usize, staying: Option<&str>) -> Vec<Box<dyn Component>> {
        let mut popped = Vec::new();
        if self.stack.len() <= len.max(1) {
            return popped;
        }
        // The view that asked for a PR leaves: its answer must not open
        // the PR over another view (NEX-145).
        self.finding = None;
        while self.stack.len() > len.max(1) {
            let view = self.stack.pop().expect("more than one view");
            if let Some(cmd) = view.saves() {
                self.send(cmd);
            }
            if staying != Some(view.name())
                && let Some(cmd) = view.on_leave()
            {
                self.send(cmd);
            }
            popped.push(view);
        }
        self.ask_marks(&popped);
        popped
    }

    /// Diffs with Viewed marks that wait left (NEX-297): each is asked
    /// about, one after another.
    fn ask_marks(&mut self, left: &[Box<dyn Component>]) {
        // Read-only mode (NEX-82): `V` marked nothing.
        if self.read_only {
            return;
        }
        for id in left.iter().filter_map(|v| v.marks_to_send()) {
            // On their way: what stays after the answer waits for the next
            // leave. With an approve that can still fail, they are asked
            // about when it did.
            let sending = |w: &crate::components::diff::Waiting| w.sending;
            let on_the_way = self.waiting_marks.borrow().get(&id).is_some_and(sending);
            let approving = matches!(&self.flow, Some(Flow::Sending(t, _, Some(_))) if t.pr == id);
            if (!on_the_way || approving) && !self.marks_asks.contains(&id) {
                self.marks_asks.push_back(id);
            }
        }
    }

    /// Ask about the next diff that left with marks, once no other write
    /// or text is on its way. The dialog opens at once; the PR's head is
    /// read meanwhile.
    fn next_marks_ask(&mut self) {
        // `:pr approve` in the diff opens the PR view and reads the PR:
        // its own question comes first, and an approve's has the marks.
        let write = (self.bar_write.as_ref())
            .filter(|w| !w.sent)
            .and_then(|w| w.pr.as_ref());
        if write.is_some() && self.top().chosen_pr().map(|pr| &pr.id) == write {
            return;
        }
        // One dialog at a time: the view under it has one open, or types.
        if self.top().typing() {
            return;
        }
        while self.flow.is_none() && self.edit.is_none() {
            let Some(id) = self.marks_asks.pop_front() else {
                return;
            };
            // Its diff is open again: its next leave asks.
            let open = self
                .stack
                .iter()
                .any(|v| v.marks_to_send().as_ref() == Some(&id));
            let plan = self
                .waiting_marks
                .borrow()
                .get(&id)
                .filter(|w| !open && !w.sending && !w.marks.is_empty())
                .map(|w| Box::new(w.plan(&id)));
            if let Some(plan) = plan {
                self.marks_asked_ms = self.now_ms;
                self.question.set(None);
                self.flow = Some(Flow::PreparingViewed(plan.clone(), false));
                self.send_write(Command::PrepareViewed(plan));
            }
        }
    }

    /// The PR got new commits while the question is open: the marks are
    /// for the files the user read, so nothing is sent.
    fn marks_moved(&mut self, event: &AppEvent) {
        let with = match &self.flow {
            Some(Flow::Preparing(.., marks) | Flow::Confirming(_, marks)) => marks.as_deref(),
            _ => None,
        };
        let (Some(plan), head) = (
            self.marks_asked().or(with),
            match event {
                Update::Diff {
                    id,
                    diff,
                    current: true,
                } => Some((id, diff.diff.head_oid.as_str())),
                // Only a read that started after the question: the stored
                // one can be older than the diff.
                Update::Pr(view) => view
                    .detail
                    .as_ref()
                    .filter(|d| d.fetched_at_ms > self.marks_asked_ms)
                    .and_then(|d| Some((&view.summary.id, d.head_sha.as_deref()?))),
                _ => None,
            },
        ) else {
            return;
        };
        if let Some((id, head)) = head
            && *id == plan.pr
            && head != plan.head_oid
        {
            // An approve names its own commit: only the marks go.
            if with.is_some() {
                if let Some(Flow::Preparing(.., marks) | Flow::Confirming(_, marks)) =
                    &mut self.flow
                {
                    *marks = None;
                }
                self.question.set(None);
                return self.notify(
                    "the PR has new commits: its Viewed marks are not part of this approve".into(),
                    true,
                );
            }
            self.flow = Some(Flow::ViewedReport(
                format!("No Viewed mark was sent ({})", plan.pr_ref),
                vec![gic_core::viewed::moved(plan, head)],
            ));
        }
    }

    /// The marks of `pr` are on their way, or their answer came.
    fn marks_sending(&mut self, pr: &gic_proto::PrId, on: bool) {
        if let Some(w) = self.waiting_marks.borrow_mut().get_mut(pr) {
            w.sending = on;
        }
    }

    /// `n` in the dialog: the marks wait for the next time.
    fn keep_marks(&mut self, n: usize) {
        let marks = crate::components::status::count(n as u64, "Viewed mark", "Viewed marks");
        self.notify(
            format!("{marks} kept here; nothing was sent · the diff's next leave asks again"),
            false,
        );
    }

    /// Viewed marks were sent (NEX-297): what is done or refused no longer
    /// waits; what was not sent, or is not known, does.
    fn marks_sent(
        &mut self,
        plan: &gic_core::viewed::Plan,
        sent: &gic_core::viewed::Sent,
        refresh_failed: Option<&str>,
        approved: Option<Approved>,
    ) {
        use gic_core::viewed::Outcome;
        {
            let mut waiting = self.waiting_marks.borrow_mut();
            if let Some(w) = waiting
                .get_mut(&plan.pr)
                .filter(|w| w.head_oid == plan.head_oid)
            {
                w.sending = false;
                for (mark, outcome) in &sent.files {
                    let settled = matches!(outcome, Outcome::Done | Outcome::Failed(_));
                    if settled && w.marks.get(&mark.path) == Some(&mark.viewed) {
                        w.marks.remove(&mark.path);
                    }
                }
                if w.marks.is_empty() {
                    waiting.remove(&plan.pr);
                }
            }
        }
        let all = sent.files.len();
        let done = sent.done();
        let files = crate::components::status::count(all as u64, "file", "files");
        // By why, with the first files of each: the dialog stays short.
        const WHYS: usize = 5;
        const NAMES: usize = 5;
        let problems = sent.problems();
        let mut lines: Vec<String> = Vec::new();
        for (why, paths) in problems.iter().take(WHYS) {
            if let [path] = paths[..] {
                lines.push(format!("{}: {why}", clean(path)));
                continue;
            }
            lines.push(format!("{} files: {why}", paths.len()));
            let mut names: Vec<String> = paths.iter().take(NAMES).map(|p| clean(p)).collect();
            if paths.len() > NAMES {
                names.push(format!("and {} more", paths.len() - NAMES));
            }
            lines.push(format!("  {}", names.join(", ")));
        }
        if problems.len() > WHYS {
            let rest: usize = problems[WHYS..].iter().map(|(_, p)| p.len()).sum();
            let files = crate::components::status::count(rest as u64, "file", "files");
            lines.push(format!("{files} more, for other reasons"));
        }
        if let Some(head) = &sent.moved_to {
            let short: String = head.chars().take(7).collect();
            lines.push(format!(
                "The PR got new commits while the marks were sent (now {short}): the files \
                 marked can differ from those you read."
            ));
        }
        if let Some(why) = refresh_failed {
            lines.push(format!(
                "Reading the marks again failed ({why}): those on screen are from before."
            ));
        }
        // Left meanwhile: what was not sent waits for the next leave.
        if approved.is_some() {
            self.marks_asks.retain(|pr| *pr != plan.pr);
        }
        if lines.is_empty() {
            return match approved {
                Some(a) => self.say(a.message(&format!("; Viewed marks sent for {files}"))),
                None => self.say(Message::success(format!(
                    "Viewed marks sent for {files} ({})",
                    plan.pr_ref
                ))),
            };
        }
        let set = format!("Viewed marks set on {done} of {files}");
        let title = match &approved {
            Some(a) => format!("{} · {set}", a.done),
            None => format!("{set} of {}", plan.pr_ref),
        };
        lines.extend(approved.and_then(|a| a.stale_line()));
        self.message = None;
        self.flow = Some(Flow::ViewedReport(title, lines));
    }

    /// No mark of `plan` was sent: why. They wait for the diff's next
    /// leave.
    fn marks_not_sent(
        &mut self,
        plan: &gic_core::viewed::Plan,
        why: String,
        approved: Option<Approved>,
    ) {
        self.marks_sending(&plan.pr, false);
        let mut lines = vec![why];
        let title = match approved {
            Some(a) => {
                self.marks_asks.retain(|pr| *pr != plan.pr);
                lines.extend(a.stale_line());
                format!("{} · no Viewed mark was sent", a.done)
            }
            None => format!("No Viewed mark was sent ({})", plan.pr_ref),
        };
        self.message = None;
        self.flow = Some(Flow::ViewedReport(title, lines));
    }

    /// The host has the approve: the marks asked with it are prepared, as
    /// any marks are, and sent with no second question.
    fn marks_after(&mut self, plan: Box<gic_core::viewed::Plan>, approved: Approved) {
        self.notify(
            format!(
                "{}; sending: Viewed marks{}",
                approved.done, self.theme.icons.ellipsis
            ),
            false,
        );
        match self.offer(Command::PrepareViewed(plan.clone())) {
            Ok(()) => self.flow = Some(Flow::CheckingMarks(plan, approved)),
            Err(why) => self.marks_not_sent(&plan, why.to_owned(), Some(approved)),
        }
    }

    /// The PR the session keeps fresh, and the read that keeps it so: the
    /// PR of the highest view that shows one (`shows_a_pr`). With an
    /// x-ray of that PR on the stack, the x-ray's read: it opens the PR
    /// and its head follow-up, which an `Open` of another PR dropped.
    /// None: no PR stays fresh. Back and `resend` both use it.
    fn kept_pr(&self) -> Option<(gic_proto::PrId, Command)> {
        let id = self
            .stack
            .iter()
            .rev()
            .find(|v| shows_a_pr(v.as_ref()))?
            .chosen_pr()?
            .id
            .clone();
        let read = self
            .stack
            .iter()
            .filter(|v| v.name() == crate::components::xray::NAME)
            .filter(|v| v.chosen_pr().is_some_and(|p| p.id == id))
            .find_map(|v| v.reopen())
            .unwrap_or_else(|| Command::Open(id.clone()));
        Some((id, read))
    }

    /// The view now on top is back after the views in `left` left it.
    /// Returns whether it was asked to read again.
    fn came_back_to(&mut self, left: &[Box<dyn Component>]) -> bool {
        let open = self.pr_after(left);
        self.top_mut().came_back();
        // The cache may have changed while the view was hidden: its
        // section, or the feed's events and sync state (NEX-144).
        // A view that reads both (the CI board) asks once. Else the
        // view's own read, from the cache (`Component::on_back`).
        let section = self.top().on_section_changed();
        let events = self
            .top()
            .on_events_changed()
            .filter(|e| Some(e) != section.as_ref());
        let back = (section.is_none() && events.is_none())
            .then(|| self.top().on_back())
            .flatten();
        // The x-ray's read that keeps its PR fresh reads it too.
        let read = section.is_some()
            || events.is_some()
            || back.is_some()
            || (open.is_some() && open == self.top().reopen());
        for cmd in open.into_iter().chain(section).chain(events).chain(back) {
            self.send(cmd);
        }
        read
    }

    /// Which PR the session keeps fresh after the views in `left` left:
    /// what to tell it, if anything.
    fn pr_after(&self, left: &[Box<dyn Component>]) -> Option<Command> {
        let left_prs: Vec<_> = left
            .iter()
            .filter(|v| shows_a_pr(v.as_ref()))
            .filter_map(|v| v.chosen_pr())
            .map(|p| &p.id)
            .collect();
        // Back on the list, or out of a PR to views that show none: stop
        // its refresh. Out of another PR: the kept PR again (a path view
        // over a diff). Out of views of the kept PR only, nothing: the
        // session still keeps it fresh (`Open` of the same PR and
        // `OpenDiff` keep the x-ray's head follow-up).
        match self.kept_pr() {
            None => (self.stack.len() == 1 || !left_prs.is_empty()).then_some(Command::Close),
            Some((id, read)) => left_prs.iter().any(|p| **p != id).then_some(read),
        }
    }

    /// Open a top-level view (NEX-158, k9s): it replaces every view above
    /// the list, so the breadcrumb starts with it. The same view open
    /// already: back to it, and read it again; never a second one.
    ///
    /// The views it replaces wait in `left`, so `-` brings them back. A
    /// top-level view opened before comes back as the user left it, its
    /// place, tab and filter, and reads again (NEX-278).
    fn open_top(&mut self, view: Box<dyn Component>) {
        let key = view.view_key();
        let base = self.base();
        let open = (1..=base)
            .find(|&i| key.is_some() && self.stack.get(i).and_then(|v| v.view_key()) == key);
        if let Some(at) = open {
            // One read: Back may already have asked for it. The view alone
            // is a refresh: `-` still goes to the views it replaced.
            let swap = self.swap && self.stack.len() == at + 1;
            if !self.pop_to(at + 1, None)
                && let Some(cmd) = self.top().reopen()
            {
                self.send(cmd);
            }
            self.swap = swap;
            return;
        }
        let ahead = self.forward.len();
        self.make_room(base, view.name());
        let mut trail = self.forward.split_off(ahead);
        trail.reverse();
        let mut old = std::mem::replace(&mut self.left, trail);
        // A view Esc left waits in `forward`: look there too.
        self.clear_forward();
        let before = match &key {
            Some(k) if old.first().and_then(|v| v.view_key()).as_ref() == Some(k) => {
                Some(old.remove(0))
            }
            Some(k) => self
                .tops
                .iter()
                .position(|v| v.view_key().as_ref() == Some(k))
                .map(|i| self.tops.remove(i)),
            None => None,
        };
        self.keep_tops(old);
        match before {
            Some(view) => self.revive(view),
            None => self.handle_action(Action::Push(view)),
        }
        self.swap = true;
    }

    /// The views above the first `base` leave for the top-level view
    /// `next`. The start queue stays under it: it reads again when the user
    /// comes back to it, not now.
    fn make_room(&mut self, base: usize, next: &str) {
        if base == 1 {
            self.pop_to(1, Some(next));
            return;
        }
        let popped = self.take_above(base, Some(next));
        if let Some(cmd) = self.pr_after(&popped) {
            self.send(cmd);
        }
        self.forward.extend(popped);
    }

    /// `-` after a top-level view: the views above the list and `left`
    /// change places, so `-` `-` switches between the two (NEX-278).
    fn swap_left(&mut self) {
        let mut popped = self.take_above(self.base(), None);
        let back = std::mem::take(&mut self.left);
        if back.is_empty() {
            self.came_back_to(&popped);
        } else {
            if popped.iter().any(|v| shows_a_pr(v.as_ref())) {
                self.send(Command::Close);
            }
            for view in back {
                self.revive(view);
            }
        }
        popped.reverse();
        self.left = popped;
        self.swap = true;
    }

    /// The account, for a view that was not on the stack when it came:
    /// it says "you" (NEX-441).
    fn tell_account(&self, view: &mut dyn Component) {
        if let Some(label) = &self.account {
            view.update(&Update::Account {
                label: label.clone(),
                previous: None,
            });
        }
    }

    /// A view back on the stack (`]`, or `-` after a top-level view). Its
    /// data may be old: it asks for it again, and shows what it had, with
    /// its age, until the answer comes.
    fn revive(&mut self, mut view: Box<dyn Component>) {
        view.revived(self.left_sent());
        if let Some(cmd) = view.reopen() {
            self.send(cmd);
        }
        // What it asked while hidden may have been dropped (NEX-169): a
        // diff's colour jobs, when it left.
        view.came_back();
        view.update(&Update::Values(self.values.clone()));
        if let Some(prefs) = &self.prefs {
            view.update(&Update::Prefs(prefs.clone()));
        }
        self.tell_account(view.as_mut());
        view.update(&Update::Scope(self.scope.clone()));
        if let Some(followed) = &self.followed {
            view.update(&Update::Followed(followed.clone()));
        }
        // A diff opened from the list keeps its PR fresh, as `d` did; the
        // PR view under a diff does that itself (NEX-278).
        let opens = (view.name() == crate::components::diff::NAME
            && !self
                .stack
                .iter()
                .any(|v| v.name() == crate::components::pr_detail::NAME))
        .then(|| view.chosen_pr().map(|p| p.id.clone()))
        .flatten();
        if let Some(id) = opens {
            self.send(Command::Open(id));
        }
        self.stack.push(view);
    }

    /// Views that leave for good: the top-level ones among them wait in
    /// `tops`, so the next open finds them as the user left them.
    fn keep_tops(&mut self, views: Vec<Box<dyn Component>>) {
        for view in views {
            if let Some(key) = view.view_key() {
                self.tops.retain(|v| v.view_key().as_ref() != Some(&key));
                self.tops.push(view);
            }
        }
        let over = self.tops.len().saturating_sub(KEPT_TOPS);
        self.tops.drain(..over);
    }

    /// A new view opens: `]` has nothing ahead any more, as in a browser.
    fn clear_forward(&mut self) {
        let ahead = std::mem::take(&mut self.forward);
        self.keep_tops(ahead);
    }

    /// Quit. Each view on the stack leaves first: the activity feed saves
    /// where the user looked (NEX-158).
    fn leave(&mut self) {
        self.leave_views();
        self.quit = true;
    }

    /// Each view on the stack leaves: it saves its local state (NEX-258)
    /// and tells the session (NEX-158). Also when gic ends on a signal or
    /// a quit from outside the keys, so nothing a view holds is lost.
    pub fn leave_views(&mut self) {
        for view in &self.stack {
            if let Some(cmd) = view.saves() {
                self.send(cmd);
            }
            if let Some(cmd) = view.on_leave() {
                self.send(cmd);
            }
        }
    }

    /// The copy menu for `page`, from what can be copied of it; `None`
    /// when nothing can.
    fn copy_menu(
        &self,
        page: gic_core::web::Page,
        chosen: Option<crate::action::ChosenPr>,
    ) -> Option<CopyMenu> {
        let host = self.host();
        let mut wants = vec![
            (CopyWhat::Url, "URL"),
            (CopyWhat::Number, "number"),
            (CopyWhat::Label, "ref"),
            (CopyWhat::Checkout, "checkout"),
        ];
        if let Some(pr) = chosen {
            if let Some(branch) = pr.branch {
                wants.push((CopyWhat::Branch(branch), "branch"));
            }
            wants.push((CopyWhat::Title(pr.title), "title"));
        }
        // Last: the rows above keep their places.
        let account = self.account.clone().filter(|_| self.accounts > 1);
        wants.push((CopyWhat::AgentContext(account), "agent context"));
        // Only where the page is a place in a diff.
        wants.push((CopyWhat::Place, "this line"));
        // NEX-440: what the view builds to share, after every PR row.
        let domain = host.as_ref().map_or("github.com", |h| h.domain());
        if let Some((name, text)) = self.top().shared_text(domain) {
            wants.push((CopyWhat::Text(text), name));
        }
        let items: Vec<(CopyWhat, &'static str, String)> = wants
            .into_iter()
            .filter_map(|(what, name)| {
                let text = gic_core::web::copy_text(&page, &what, host.as_ref())?;
                Some((what, name, text))
            })
            .collect();
        // The row last copied in this kind of view (NEX-246); one not
        // offered here gives the URL, never another row in its place.
        let at = self
            .copy_memory
            .find_key(&self.top().name(), items.iter().map(|(_, name, _)| *name))
            .unwrap_or(0);
        (!items.is_empty()).then(|| CopyMenu {
            page,
            items,
            choice: Choice::at(at),
        })
    }

    /// Keys in the copy menu; its title names each one (NEX-73).
    fn copy_key(&mut self, key: KeyEvent) {
        let Some(mut menu) = self.copy.take() else {
            return;
        };
        let ctrl = key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL);
        let n = menu.items.len();
        // Only a copy is kept: Esc after a look changes nothing.
        if key.code == KeyCode::Enter
            && let Some(i) = menu.choice.of(n)
        {
            let scope = self.top().name();
            self.copy_memory.keep(scope, menu.items[i].1, i);
        }
        match key.code {
            _ if menu.choice.key(&key, n) => {}
            KeyCode::Enter => {
                if let Some(i) = menu.choice.of(n) {
                    let what = menu.items.swap_remove(i).0;
                    self.send(Command::Copy {
                        page: menu.page,
                        what,
                    });
                }
                return;
            }
            KeyCode::Esc => return,
            KeyCode::Char('q') if !ctrl => return,
            KeyCode::Char('c') if ctrl => return,
            _ => {}
        }
        self.copy = Some(menu);
    }

    /// `:theme` (NEX-256): j/k show the next family at once, h/l its
    /// depth, b the next mode, t the other background (founder,
    /// 2026-11-05). Enter keeps them and writes what changed to the
    /// config; Esc puts all three back.
    /// The config's named scopes (NEX-321), for `S` and `:scope`.
    pub fn set_scopes(&mut self, scopes: Vec<gic_core::scope::Scope>) {
        self.scopes = scopes;
    }

    /// The top line's scope badge (NEX-321): `scope work`, in warn
    /// `outside scope work` while the view shows what the user asked for
    /// outside it, in alert `scope work?` when the saved scope cannot
    /// apply.
    fn scope_badge(&self) -> Option<(String, ratatui::style::Style)> {
        use gic_core::scope::Active;
        match &self.scope {
            Active::Off => None,
            Active::On(s) if self.shows_outside(s) => Some((
                format!("outside scope {}", clean(s.label())),
                self.theme.warn,
            )),
            Active::On(s) => Some((format!("scope {}", clean(s.label())), self.theme.accent)),
            Active::Broken { label, .. } => {
                Some((format!("scope {}?", clean(label)), self.theme.alert))
            }
        }
    }

    /// The views on screen show what the user asked for outside `scope`
    /// (NEX-321): from the top down to the list or the top-level view
    /// they opened from, a view that says so, or a PR view, diff or
    /// checks of a PR outside it (a PR opened by number).
    fn shows_outside(&self, scope: &gic_core::scope::Scope) -> bool {
        for (i, view) in self.stack.iter().enumerate().rev() {
            let base = i == 0 || view.top_level();
            if view.outside_scope(scope)
                || (!base && view.chosen_pr().is_some_and(|p| !scope.holds_pr(p)))
            {
                return true;
            }
            if base {
                return false;
            }
        }
        false
    }

    /// The repos the cache and the view on top know, by name: what a
    /// typed scope completes from and is checked against (NEX-321).
    fn known_repos(&self) -> Vec<String> {
        let mut known = self.values.repos.clone();
        if let Some(tally) = self.top().scope_tally() {
            known.extend(tally.repos().map(str::to_owned));
        }
        known.sort_unstable_by_key(|r| r.to_lowercase());
        known.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        known
    }

    /// `.` (NEX-441): where the thing under the cursor leads.
    fn open_goto(&mut self) {
        let top = self.top();
        let view = top.name();
        let viewer = self.account.as_deref().and_then(|a| a.rsplit_once('@'));
        let viewer = viewer.map(|(login, _)| login);
        self.goto = GoTo::open(&top.subject(), view, viewer, self.goto_last.get(view));
    }

    fn goto_key(&mut self, key: KeyEvent) {
        let Some(mut picker) = self.goto.take() else {
            return;
        };
        let view = self.top().name();
        match picker.key(key, self.now_ms, &self.tz, &self.queries) {
            goto::Did::Open => self.goto = Some(picker),
            goto::Did::Closed(last) => {
                if let Some(last) = last {
                    self.goto_last.insert(view, last);
                }
            }
            goto::Did::Chosen(last, action) => {
                self.goto_last.insert(view, last);
                self.handle_action(*action);
            }
        }
    }

    fn open_scope_picker(&mut self) {
        let top = self.top();
        let here = top.chosen_pr().map(|p| p.pr_ref.full_name.clone());
        let recent = self
            .prefs
            .as_ref()
            .map(|p| p.recent_scopes.clone())
            .unwrap_or_default();
        self.scope_picker = Some(ScopePicker::open(
            &self.scopes,
            &recent,
            &self.scope,
            top.scope_tally(),
            &self.known_repos(),
            &self.values,
            here.as_deref(),
        ));
    }

    fn scope_key(&mut self, key: KeyEvent) {
        let Some(mut picker) = self.scope_picker.take() else {
            return;
        };
        let mut close = false;
        let pick = picker.key(key, &mut close);
        if !close {
            self.scope_picker = Some(picker);
        }
        if let Some(pick) = pick {
            self.use_scope(pick);
        }
    }

    /// Apply a scope at once in every view, and have the session save
    /// it for the account (NEX-321).
    fn use_scope(&mut self, pick: Pick) {
        let (active, saved) = match pick {
            Pick::Off => {
                // Say how to undo it: a scope turned off is one `S` away.
                if let Some(was) = self.scope.scope() {
                    self.say(Message::info(format!(
                        "scope {} off: every view shows all · S brings it back",
                        clean(was.label())
                    )));
                }
                (gic_core::scope::Active::Off, None)
            }
            Pick::On(scope) => {
                let saved = scope.saved();
                // The session keeps it among the recent too; so does the
                // copy here, so `S` lists it at once.
                if let (gic_core::scope::Saved::Typed(filter), Some(prefs)) =
                    (&saved, self.prefs.as_mut())
                {
                    gic_core::scope::remember(&mut prefs.recent_scopes, filter);
                }
                (
                    gic_core::scope::Active::On(std::sync::Arc::new(scope)),
                    Some(saved),
                )
            }
        };
        self.send(Command::Scope(saved));
        self.update(&Update::Scope(active));
    }

    fn theme_key(&mut self, key: KeyEvent) {
        let Some(mut picker) = self.theme_picker.take() else {
            return;
        };
        let ctrl = key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL);
        let n = ThemeName::FAMILIES.len();
        let was = picker.choice.get();
        let row = picker.choice.of(n).unwrap_or(0);
        let mut look = self.look();
        match key.code {
            _ if picker.choice.key(&key, n) => {}
            KeyCode::Enter => {
                self.theme_picks = Some(picker.picks);
                self.keep_look();
                return;
            }
            KeyCode::Esc => {
                self.show_look(picker.before);
                return;
            }
            KeyCode::Char('q') if !ctrl => {
                self.show_look(picker.before);
                return;
            }
            KeyCode::Char('c') if ctrl => {
                self.show_look(picker.before);
                return;
            }
            KeyCode::Char('h' | 'l') | KeyCode::Left | KeyCode::Right if !ctrl => {
                let depths = picker.picks[row].depths();
                if let Some(at) = depths.iter().position(|d| *d == picker.picks[row]) {
                    let next = match key.code {
                        KeyCode::Char('h') | KeyCode::Left => at.saturating_sub(1),
                        _ => (at + 1).min(depths.len() - 1),
                    };
                    picker.picks[row] = depths[next];
                    look.theme = depths[next];
                }
            }
            KeyCode::Char('b') if !ctrl => {
                let modes = gic_core::config::Background::ALL;
                let at = modes.iter().position(|m| *m == look.mode).unwrap_or(0);
                look.mode = modes[(at + 1) % modes.len()];
            }
            KeyCode::Char('t') if !ctrl => look.transparent = !look.transparent,
            _ => {}
        }
        if picker.choice.get() != was {
            look.theme = picker.picks[picker.choice.of(n).unwrap_or(0)];
        }
        // Rows built with the old styles are built again: only on a change.
        if look != self.look() {
            self.show_look(look);
        }
        self.theme_picker = Some(picker);
    }

    /// The user types: the bar, a write dialog, the copy menu or a view's
    /// input takes printable keys (NEX-73).
    fn typing(&self) -> bool {
        self.covered() || self.top().typing()
    }

    /// The bar, a dialog or a menu of the app is over the view.
    fn covered(&self) -> bool {
        self.bar.is_some()
            || self.dialog_open()
            || self.copy.is_some()
            || self.theme_picker.is_some()
            || self.scope_picker.is_some()
            || self.goto.is_some()
    }

    fn global_available(&self, index: usize) -> bool {
        // While the user types (the bar, a dialog, a filter), printable keys
        // go to the input: a global letter key does nothing (NEX-73).
        // Esc belongs to the input then too (it clears or closes it).
        // Inputs and menus keep Ctrl-E too: "go to the end" (NEX-253).
        if self.typing() && (has_letter(&GLOBAL[index]) || index == BACK || index == HEADER) {
            return false;
        }
        self.global_usable(index)
    }

    /// Global entry `index` works once nothing takes typed keys: what
    /// `global_available` asks besides typing (the palette, NEX-257).
    fn global_usable(&self, index: usize) -> bool {
        // The view runs this key itself now (Esc clears a feed's filter,
        // NEX-159): the header must not say the global action.
        if keys::shadowed(self.top(), &GLOBAL[index]) {
            return false;
        }
        match index {
            BACK | BACK_KEY => self.stack.len() > 1,
            FORWARD => !self.forward.is_empty(),
            LAST => self.swap || self.stack.len() > 1 || !self.forward.is_empty(),
            GOTO => goto::leads(&self.top().subject(), self.top().name()),
            FOLLOWING => self.followed.is_some(),
            FOLLOW => self.follow_target().is_some(),
            _ => true,
        }
    }

    /// Global entry `index` opens the view on top: `A` in the activity
    /// feed, `L` in landed. The key still reads the view again; the header
    /// leaves its hint out (NEX-231).
    fn opens_the_top(&self, index: usize) -> bool {
        if index == FOLLOWING {
            return self.top().shows_followed();
        }
        let key = self.place_key(index);
        key.is_some() && self.top().view_key() == key
    }

    /// `4+ off track (2h ago)`, and whether its facts are old: then with
    /// their age.
    fn off_track_words(&self) -> Option<(String, bool)> {
        let off = self.off_track?;
        let floor = if off.floor { "+" } else { "" };
        let count = format!("{}{floor} off track", off.count);
        Some(match off.old_at(self.now_ms) {
            Some(at) => (
                format!("{count} ({})", crate::format::ago(self.now_ms, at)),
                true,
            ),
            None => (count, false),
        })
    }

    /// The place on screen, by its index in `PLACES`: the PR list, or a
    /// place opened straight over it or over the start view, as its key
    /// opens it. Following is a tab of the queue. A view with a filter of
    /// its own (`:landed --repo x`) is not the place.
    fn place(&self) -> Option<usize> {
        let opens = |i| self.opens_the_top(i) || (i == NEXT && self.opens_the_top(FOLLOWING));
        match self.stack.len() {
            1 => Some(0),
            n if n == 2 || n == self.base() + 1 => {
                PLACES.iter().position(|(i, _)| i.is_some_and(opens))
            }
            _ => None,
        }
    }

    /// What the views know of the app, in a frame `width` wide.
    fn ctx(&self, width: u16) -> Ctx<'_> {
        Ctx {
            theme: &self.theme,
            now_ms: self.now_ms,
            me: self
                .account
                .as_deref()
                .map(crate::components::text::login_of),
            account: self.account.as_deref().filter(|_| width < WIDE_HEADER),
            narrow: width < WIDE_HEADER,
            links: &self.links,
            blocked: self.blocked.as_ref(),
            selection: &self.selection,
            follows: self.follows.as_ref(),
        }
    }

    /// The freshness's room in the top line: by state, never by its words
    /// (NEX-231). A failure line is the one in `alert` (`status::Fresh`).
    fn status_room(&self, status: &Line<'_>, width: u16) -> usize {
        let failed = (status.spans.iter()).any(|s| s.style == self.theme.alert);
        match (width >= WIDE_HEADER, failed) {
            (false, _) => STATUS_NARROW,
            (true, false) => STATUS_USUAL,
            (true, true) => STATUS_WIDE,
        }
    }

    /// The key that opens what is off track, which does nothing where it
    /// is open.
    fn off_track_key(&self) -> &'static str {
        match self.opens_the_top(FOLLOWING) {
            true => "",
            false => GLOBAL[FOLLOWING].hint,
        }
    }

    /// Whether the account's name tells accounts apart. The only one on
    /// github.com needs none beside the places (NEX-462). Another host
    /// always says so: `accounts` counts one host.
    fn names_account(&self) -> bool {
        let other_host = |account: &str| !account.ends_with("@github.com");
        self.accounts > 1 || self.account.as_deref().is_some_and(other_host)
    }

    /// What the top line shows of the places (NEX-450). They take only
    /// what the rest of the line leaves: the freshness, the scope, the
    /// account, the red branch and what is off track come first. Then the
    /// PR list, the queue and the place on screen, or none; then the
    /// others in their order while each fits whole. `None`: not on a
    /// place, or no room for the first.
    fn places_on(&self) -> Option<PlaceBar> {
        let on = self.place()?;
        let (width, rows) = self.size.get();
        let cells = crate::components::text::width;
        let mut used = cells(" gic ");
        if self.demo {
            used += cells(gic_core::demo::MARK) + 1;
        }
        used += (self.scope_badge()).map_or(0, |(text, _)| cells(&text) + 3);
        // As the header shows it: `· now ` and `(was old) `.
        let large = self.large_header(Rect::new(0, 0, width, rows));
        if let Some(now) = &self.account {
            if let Some(was) = &self.previous_account {
                used += cells(now) + cells(was) + 10;
            } else if width >= WIDE_HEADER && !large && self.names_account() {
                used += cells(now) + 3;
            }
        }
        used += self.status_room(&self.top().status(&self.ctx(width)), width);
        if let Some(badge) = &self.red_badge {
            // The joint and the gap.
            used += (badge.forms(self.now_ms, &self.theme).iter())
                .map(|form| cells(form) + 3)
                .find(|red| used + red <= width.into())?;
        }
        if let Some((text, _)) = self.off_track_words() {
            let key = self.off_track_key();
            let key = cells(key) + usize::from(!key.is_empty());
            // The joint and the gap. It shows whole or not at all, so
            // with no room it takes none.
            let off = key + cells(&text) + 3;
            if used + off <= width.into() {
                used += off;
            }
        }
        let fits = |bar: PlaceBar| {
            let places: usize = self.place_spans(bar).iter().map(span_width).sum();
            used + places <= width.into()
        };
        let mut bar = PlaceBar {
            on,
            keyed: self.opens_the_top(FOLLOWING) && !self.opens_the_top(NEXT),
            shown: std::array::from_fn(|n| n < 2 || n == on),
        };
        if !fits(bar) {
            return None;
        }
        for n in 2..PLACES.len() {
            let mut more = bar;
            more.shown[n] = true;
            if !fits(more) {
                break;
            }
            bar = more;
        }
        Some(bar)
    }

    /// A letter key on the top line. Under an input, a dialog or the help
    /// the letters go there: then its cells are blank, and nothing moves.
    fn top_line_key(&self, key: &'static str) -> Span<'static> {
        match self.typing() || self.help.is_some() {
            true => Span::raw(" ".repeat(crate::components::text::width(key))),
            false => Span::styled(key, self.theme.key),
        }
    }

    /// The places with their keys, the one on screen marked as a tab is.
    fn place_spans(&self, bar: PlaceBar) -> Vec<Span<'static>> {
        let t = &self.theme;
        let mut spans = Vec::new();
        for (n, (global, name)) in PLACES.iter().enumerate() {
            if !bar.shown[n] {
                continue;
            }
            spans.push(Span::raw(if n == 0 { " " } else { "  " }));
            let on = n == bar.on;
            if let Some(i) = global.filter(|_| !on || bar.keyed) {
                spans.push(self.top_line_key(GLOBAL[i].hint));
                spans.push(Span::raw(" "));
            }
            if on && t.has_colour() {
                let style = t.body.add_modifier(ratatui::style::Modifier::UNDERLINED);
                spans.push(Span::styled(*name, style));
            } else if on {
                spans.push(Span::styled(format!("[{name}]"), t.body));
            } else {
                spans.push(Span::styled(*name, t.muted));
            }
        }
        spans
    }

    /// The `view_key` of the place global entry `index` opens.
    fn place_key(&self, index: usize) -> Option<String> {
        Some(match index {
            ACTIVITY => crate::components::activity::view_key(&activity_filter()),
            LANDED => crate::components::landed::view_key(&landed_filter()),
            ISSUES => crate::components::issues::view_key(),
            NEXT => crate::components::next::VIEW_KEY.to_owned(),
            BOARD => crate::components::ci_board::VIEW_KEY.to_owned(),
            _ => return None,
        })
    }

    /// What the place with this `view_key` (the PR list with `None`) holds,
    /// when its view is open or kept: no read.
    fn place_note(&self, key: Option<&str>) -> Option<crate::components::ActionNote> {
        let view = match key {
            None => self.stack.first(),
            Some(_) => (self.stack.iter())
                // Leaving Activity is looking at it: its count is over.
                .chain((self.left.iter().chain(&self.tops)).filter(|v| v.name() != "Activity"))
                .find(|v| v.view_key().as_deref() == key),
        }?;
        Some(crate::components::ActionNote {
            text: view.place_note(self.now_ms, &self.scope)?,
            tone: crate::components::NoteTone::Plain,
        })
    }

    /// What the Following tab holds, from what the session sent.
    fn followed_note(&self) -> Option<crate::components::ActionNote> {
        let view = self.followed.as_ref()?;
        Some(crate::components::ActionNote {
            text: crate::components::following::note(view, self.now_ms, &self.scope)?,
            tone: crate::components::NoteTone::Plain,
        })
    }

    /// What `*` acts on (NEX-438): the change of the view's row, which a
    /// Following row names also when its PR or issue is not stored; else
    /// the issue under the cursor, else its stored PR, else the PR a row
    /// names by repo and number (Activity, landed, a commit in search) when
    /// the whole set holds it (#889). `None`: none, what is followed is not
    /// known yet, or a PR by number the set does not hold: its ID is not
    /// known, and `*` makes no guess.
    fn follow_target(&self) -> Option<gic_core::follows::Key> {
        use crate::subject::PrAt;
        use gic_core::follows::Key;
        self.followed.as_ref()?;
        if let Some(key) = self.top().follow_key() {
            return Some(key);
        }
        let subject = self.top().subject();
        match (subject.issue, subject.pr) {
            (Some(i), _) => Some(Key::Issue(i.id.clone())),
            (None, Some(PrAt::Row(pr))) => Some(Key::Pr(pr.id.clone())),
            (None, Some(PrAt::Number(repo, number))) => {
                let id = self.follows.as_ref()?.id_of(repo, number)?;
                Some(Key::Pr(id.clone()))
            }
            (None, None) => None,
        }
    }

    /// `*` on a row that names its PR by number only, and the set does not
    /// hold it: the PR itself has the key.
    fn not_followable(&self, key: &KeyEvent) -> Option<Message> {
        self.followed.as_ref()?;
        if keys::find(GLOBAL, key) != Some(FOLLOW) || self.typing() {
            return None;
        }
        match self.top().subject().pr {
            Some(crate::subject::PrAt::Number(_, n)) => Some(Message::info(format!(
                "open #{n} first: * follows it there"
            ))),
            _ => None,
        }
    }

    /// `*`: the session decides against the follow file what it does
    /// (`follows::toggle`), and `FollowChanged` says it. While the follow
    /// file cannot be read, it is refused: a toggle then would act on no
    /// choices (review of #857, 3).
    fn follow(&mut self) -> Action {
        let Some(key) = self.follow_target() else {
            return Action::None;
        };
        if let Some(problem) = self.followed.as_ref().and_then(|f| f.problem.clone()) {
            self.say(Message::failure(format!("cannot follow: {problem}")));
            return Action::Consumed;
        }
        Action::Send(Command::Follow { key })
    }

    /// What `*` did, as the session saved it: `#7 followed`, `#4812 muted`.
    fn followed_said(
        key: &gic_core::follows::Key,
        how: Option<gic_core::follows::How>,
        mine: bool,
    ) -> String {
        use gic_core::follows::{How, Key};
        let n = match key {
            Key::Pr(id) => id.number,
            Key::Issue(id) => id.number,
        };
        let did = match (how, mine) {
            (Some(How::Mute), _) => "muted",
            (Some(How::Follow), _) => "followed",
            (None, true) => "followed again",
            (None, false) => "no longer followed",
        };
        format!("#{n} {did}")
    }

    /// `F`: the Following tab, on the issue or the PR under the cursor, or
    /// its fix, when it is followed. It is a place of its own: `Q` opens
    /// the queue as the user left it.
    fn open_followed(&mut self) {
        // On the tab the cursor stays.
        if self.top().shows_followed() {
            return;
        }
        let subject = self.top().subject();
        let issue = (subject.issue).map(|i| (i.record.repo.full_name.clone(), i.record.number));
        let pr = (subject.pr).map(|pr| (pr.repo().to_owned(), pr.number()));
        let at: Vec<(String, u64)> = issue.into_iter().chain(pr).collect();
        let next = crate::components::next::NextView::new()
            .with_viewer(self.account.as_deref())
            .with_zone(self.tz.clone())
            .for_followed();
        self.handle_action(Action::Top(Box::new(next)));
        self.top_mut().show_followed(&at);
    }

    /// Global entry `index` is `q` above the list and the start view,
    /// where it goes back (NEX-278): the header leaves it out (it shows
    /// `esc back`), the palette's "quit" runs Ctrl-C, and the help says
    /// "back".
    fn q_goes_back(&self, index: usize) -> bool {
        index == QUIT && self.stack.len() > 1 && !self.at_start()
    }

    /// What global entry `index` does here, for the help.
    fn global_label(&self, index: usize) -> &'static str {
        if self.q_goes_back(index) {
            match self.start {
                gic_core::config::Start::Queue => "back, as esc (quit at the queue or the list)",
                gic_core::config::Start::Prs => "back, as esc (quit at the list)",
            }
        } else if index == BACK && self.at_start() {
            TO_THE_LIST.label
        } else if index == FOLLOW {
            self.follow_entry().label
        } else {
            GLOBAL[index].label
        }
    }

    /// `*` as it will act on the change under the cursor (NEX-438), by the
    /// rule core decides it by (`follows::after_toggle`): follow, unfollow,
    /// mute or unmute. While the set or the change is not known, the
    /// general entry.
    fn follow_entry(&self) -> &'static Entry {
        use gic_core::follows::{How, Key, after_toggle};
        use gic_core::standing::Follow;
        let general = &GLOBAL[FOLLOW];
        let (Some(follows), Some(key)) = (self.follows.as_ref(), self.follow_target()) else {
            return general;
        };
        let (how, mine) = match &key {
            Key::Pr(id) => {
                let how = follows.how(id);
                // Core's rule (#865): mine is followed by itself while open
                // or 30 days after its end. The whole set says it: mine
                // there is auto or muted, and mine past its end is not in
                // it, or chosen. A PR it does not list yet (a sync before
                // its pass) is mine when open and by me. Whose it is must
                // be known (#897): with no author, or no account, core
                // cannot tell, and `*` names no action.
                let mine = match how {
                    Some(Follow::Auto | Follow::Muted) => true,
                    Some(Follow::Chosen) => false,
                    None => {
                        let row = match self.top().subject().pr {
                            Some(crate::subject::PrAt::Row(pr)) if pr.id == *id => Some(pr),
                            _ => None,
                        };
                        let me = (self.account.as_deref()).map(crate::components::text::login_of);
                        match (row, row.and_then(|pr| pr.author_login.as_deref()), me) {
                            (Some(pr), Some(author), Some(me)) => {
                                pr.state == gic_proto::PrState::Open
                                    && author.eq_ignore_ascii_case(me)
                            }
                            _ => return general,
                        }
                    }
                };
                (how, mine)
            }
            Key::Issue(id) => (follows.issues.get(id).map(|f| f.follow), false),
        };
        let now = match how {
            Some(Follow::Chosen) => Some(How::Follow),
            Some(Follow::Muted) => Some(How::Mute),
            Some(Follow::Auto) | None => None,
        };
        match (after_toggle(mine, now), mine) {
            (Some(How::Follow), _) => &FOLLOW_AS[0],
            (None, false) => &FOLLOW_AS[1],
            (Some(How::Mute), _) => &FOLLOW_AS[2],
            (None, true) => &FOLLOW_AS[3],
        }
    }

    fn run_global(&mut self, index: usize) -> Action {
        match index {
            BACK | BACK_KEY => Action::Back,
            // As Esc: the view's own Esc first, such as clearing a filter.
            QUIT if self.q_goes_back(QUIT) => {
                if keys::shadowed(self.top(), &GLOBAL[BACK]) {
                    self.top_mut().handle_key(KeyEvent::from(KeyCode::Esc))
                } else {
                    Action::Back
                }
            }
            FORWARD => Action::Forward,
            // After a top-level view: back to the views it replaced.
            LAST if self.swap => {
                self.swap_left();
                Action::Consumed
            }
            // Toggle between the last two views: Back and Forward note
            // which way the last move went.
            LAST if self.last_went_back && !self.forward.is_empty() => Action::Forward,
            LAST if self.stack.len() > 1 => Action::Back,
            LAST => Action::Forward,
            ACTIVITY => self.activity_view(activity_filter()),
            LANDED => self.landed_view(landed_filter()),
            ISSUES => self.issues_view(),
            GOTO => {
                self.open_goto();
                Action::Consumed
            }
            NEXT => self.next_view(),
            FOLLOWING => {
                self.open_followed();
                Action::Consumed
            }
            FOLLOW => self.follow(),
            BOARD => self.ci_board_view(),
            HELP => {
                // The row last chosen in this kind of view (NEX-246).
                let at = self
                    .help_memory
                    .find(&self.top().name(), self.help_rows(""))
                    .unwrap_or(0);
                self.help = Some(Filter::at(Choice::at(at)));
                Action::Consumed
            }
            COMMAND => {
                self.bar = Some(CommandBar::new());
                // Paths are read again for each bar: a sync may have
                // stored more (NEX-352).
                self.paths_asked = None;
                self.paths = None;
                Action::Consumed
            }
            SCOPE => {
                self.open_scope_picker();
                Action::Consumed
            }
            SUSPEND => Action::Suspend,
            HEADER => {
                self.large_header = !self.large_header;
                self.send(Command::LargeHeader(self.large_header));
                let (w, h) = self.size.get();
                let fits = w >= LARGE_HEADER.0 && h >= LARGE_HEADER.1;
                self.say(Message::info(match (self.large_header, fits) {
                    (true, true) => "the keys by group; ctrl-e hides them".to_owned(),
                    (true, false) => format!(
                        "the keys by group show from {}x{}; this terminal is {w}x{h}",
                        LARGE_HEADER.0, LARGE_HEADER.1
                    ),
                    (false, _) => "one line of keys; ? lists all".to_owned(),
                }));
                Action::Consumed
            }
            _ => Action::Quit,
        }
    }

    /// Every key that works now, filtered by the help's text: the top
    /// view's first, then the global ones.
    fn help_rows(&self, query: &str) -> Vec<Row> {
        let query = query.to_lowercase();
        let hit = |e: &Entry| {
            query.is_empty()
                || format!("{} {}", e.hint, e.label)
                    .to_lowercase()
                    .contains(&query)
        };
        let top = self.top();
        // By purpose, as the header's grid (NEX-257); table order inside.
        let mut own: Vec<(usize, usize)> = top
            .keymap()
            .iter()
            .enumerate()
            .filter(|(i, e)| keys::available(top, *i) && hit(e))
            .map(|(i, e)| {
                (
                    keys::Group::ALL
                        .iter()
                        .position(|g| *g == e.group)
                        .unwrap_or(0),
                    i,
                )
            })
            .collect();
        own.sort_unstable();
        let own = own.into_iter().map(|(_, i)| Row::View(i));
        let global = GLOBAL
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                let named = query.is_empty()
                    || format!("{} {}", e.hint, self.global_label(*i))
                        .to_lowercase()
                        .contains(&query);
                self.global_available(*i) && *i != HELP && named && !keys::shadowed(top, e)
            })
            .map(|(i, _)| Row::Global(i));
        let legend = symbols(&self.theme);
        let named = |(g, m): &(String, &str)| {
            query.is_empty() || format!("{g} {m}").to_lowercase().contains(&query)
        };
        // A view with an author column says what its bots' mark is
        // under its own keys (NEX-441), not in the long legend.
        let bot = top
            .has_authors()
            .then(|| legend.iter().position(|(g, _)| g == BOT_MARK))
            .flatten();
        let mark = bot.filter(|i| named(&legend[*i])).map(Row::Symbol);
        let symbols = legend
            .iter()
            .enumerate()
            .filter(|(i, s)| Some(*i) != bot && named(s))
            .map(|(i, _)| Row::Symbol(i));
        own.chain(mark).chain(global).chain(symbols).collect()
    }

    /// Keys while the help is open: typing filters, Up/Down choose, Enter
    /// runs the chosen action, Esc clears the text, then closes.
    fn help_key(&mut self, key: KeyEvent) {
        let Some(mut help) = self.help.take() else {
            return;
        };
        // Esc clears typed text first, on the same key (NEX-257); the
        // next Esc closes. Ctrl-C closes at once.
        if key.code == KeyCode::Esc && !help.query().is_empty() {
            let chosen = self.help_rows(help.query()).get(help.chosen()).copied();
            help.clear();
            let rows = self.help_rows("");
            help.select(
                chosen
                    .and_then(|c| rows.iter().position(|r| *r == c))
                    .unwrap_or(0),
            );
            self.help = Some(help);
            return;
        }
        let step = help.key(key, |q| self.help_rows(q).len());
        if let Step::Closed(row) | Step::Chosen(row) = step
            && let Some(chosen) = row.and_then(|r| self.help_rows(help.query()).get(r).copied())
            && let Some(at) = self.help_rows("").iter().position(|r| *r == chosen)
        {
            let scope = self.top().name();
            self.help_memory.keep(scope, chosen, at);
        }
        match step {
            Step::Open => self.help = Some(help),
            Step::Closed(_) => {}
            Step::Chosen(row) => {
                let rows = self.help_rows(help.query());
                let action = match row.and_then(|r| rows.get(r)) {
                    // Through the registry, as a key: the shared copy
                    // entry runs the view's `o` (NEX-133).
                    Some(Row::View(i)) => {
                        let key = keys::event_of(&self.top().keymap()[*i]);
                        if self.retries(&key) {
                            self.send(Command::Refresh);
                        }
                        keys::dispatch(self.top_mut(), key)
                    }
                    Some(Row::Global(i)) => self.run_global(*i),
                    Some(Row::Symbol(_)) | None => Action::None,
                };
                self.handle_action(action);
            }
        }
    }

    /// Pasted text goes to the bar or the help if one is open, else to
    /// the top view (an input, if it has one). A write dialog takes no
    /// text, and nothing under it gets the paste (NEX-138).
    pub fn handle_paste(&mut self, text: &str) {
        if self.dialog_open() {
            return;
        }
        if let Some(bar) = self.bar.as_mut() {
            bar.paste(text);
            self.ask_paths();
            return;
        }
        // The copy menu and the theme picker take no text either.
        if self.copy.is_some() || self.theme_picker.is_some() {
            return;
        }
        if let Some(picker) = self.scope_picker.as_mut() {
            picker.paste(text);
            return;
        }
        if let Some(picker) = self.goto.as_mut() {
            picker.paste(text);
            return;
        }
        if let Some(help) = self.help.as_mut() {
            help.paste(text);
            return;
        }
        let action = self.top_mut().handle_paste(text);
        self.handle_action(action);
    }

    /// What a read that came now opens. Never over a dialog, a popup or an
    /// input: the keys the user types would go to the new view. It is
    /// dropped then, and the header says so.
    fn open_late(&mut self, action: Action) {
        let opens = matches!(
            action,
            Action::Open(_) | Action::Diff(_) | Action::Ci(_) | Action::Push(_)
        );
        if opens && (self.typing() || self.help.is_some()) {
            self.say(Message::info(
                "not opened while you type: press its key again",
            ));
            return;
        }
        self.handle_action(action);
    }

    pub fn handle_action(&mut self, action: Action) {
        // A view opened since a view asked for a PR: the answer must not
        // open over it (NEX-289). `Update::Found` takes `finding` before
        // it opens the PR.
        if matches!(
            action,
            Action::Open(_) | Action::Diff(_) | Action::Ci(_) | Action::Push(_)
        ) {
            self.finding = None;
        }
        match action {
            Action::None | Action::Consumed => {}
            Action::Quit => self.leave(),
            Action::Top(view) => self.open_top(view),
            // The demo's pages do not exist: no URL of one on screen,
            // and none in the clipboard.
            Action::CopyMenu(..) if self.demo => {
                self.notify(gic_core::demo::NOT_HELD.into(), true);
            }
            Action::CopyMenu(page, chosen) => match self.copy_menu(*page, chosen) {
                Some(menu) => self.copy = Some(menu),
                None => self.say(Message::info("nothing to copy: the item has no page")),
            },
            Action::Push(mut view) => {
                self.swap = false;
                self.clear_forward();
                if let Some(cmd) = view.reopen() {
                    self.send(cmd);
                }
                self.lend(view.as_mut());
                self.stack.push(view);
            }
            // Esc counts too: `-` then goes to the view it left (NEX-278).
            Action::Back => {
                self.last_went_back = true;
                self.pop_to(self.stack.len() - 1, None);
            }
            Action::Forward => {
                self.last_went_back = false;
                self.swap = false;
                if let Some(view) = self.forward.pop() {
                    self.revive(view);
                }
            }
            // Its checks, opened from that PR's view: back to it, not a
            // second one (NEX-271). From any other view the PR opens on
            // top, so Esc comes back to it.
            Action::Open(pr)
                if self.top().name() == crate::components::ci::NAME
                    && self.stack.len() >= 2
                    && self.stack[self.stack.len() - 2].name()
                        == crate::components::pr_detail::NAME
                    && self.stack[self.stack.len() - 2]
                        .chosen_pr()
                        .is_some_and(|p| p.id == pr.id) =>
            {
                self.pop_to(self.stack.len() - 1, None);
            }
            Action::Open(pr) => {
                self.swap = false;
                self.clear_forward();
                let id = pr.id.clone();
                self.stack.push(Box::new(
                    PrDetailView::new(*pr)
                        .with_viewer(self.account.as_deref())
                        .with_zone(self.tz.clone())
                        .after_left(self.left_sent()),
                ));
                self.opening = Some(id.clone());
                self.send(Command::Open(id));
            }
            Action::Write(_, _) if self.read_only && !self.demo => {
                self.notify(self.no_write(), true);
            }
            // The PR opens, and its arrival starts the dialog, as the
            // `:` bar's write does (NEX-167).
            Action::Write(pr, kind) => {
                if self.flow.is_some() {
                    return self.notify(
                        "another write is still on its way; nothing was sent".into(),
                        true,
                    );
                }
                self.bar_write = Some(BarWrite {
                    target: PrTarget::Id(pr.id.clone()),
                    pr: Some(pr.id.clone()),
                    kind,
                    thread: None,
                    login: None,
                    body: None,
                    sent: false,
                });
                self.handle_action(Action::Open(pr));
            }
            Action::Send(Command::Prepare { .. }) if self.read_only && !self.demo => {
                self.notify(self.no_write(), true);
            }
            Action::Send(Command::TriagePrepare { .. } | Command::TriageSend { .. })
                if self.read_only =>
            {
                self.notify(self.no_write(), true);
            }
            Action::Edit(_) if self.demo => {
                self.notify(self.no_write(), true);
            }
            Action::Edit(text) => {
                if self.flow.is_some() || self.edit.is_some() {
                    return self.notify(
                        "another text is still being written; nothing was staged".into(),
                        true,
                    );
                }
                self.edit = Some(text);
                self.view_edit = true;
            }
            Action::Send(Command::PrepareRerun { .. }) if self.read_only => {
                self.notify(self.no_write(), true);
            }
            Action::Send(Command::Prepare { target, kind }) => {
                if self.flow.is_some() {
                    return self.notify(
                        "another write is still on its way; nothing was sent".into(),
                        true,
                    );
                }
                let marks = self.marks_with(&target, kind);
                if marks.is_some() {
                    self.marks_asked_ms = self.now_ms;
                }
                self.flow = Some(Flow::Preparing(target.clone(), kind, false, marks));
                self.send_write(Command::Prepare { target, kind });
            }
            Action::Ci(pr) => {
                self.swap = false;
                self.clear_forward();
                let view = crate::components::ci::CiView::new(*pr, self.tz.clone());
                if let Some(cmd) = view.reopen() {
                    self.send(cmd);
                }
                self.stack.push(Box::new(view));
            }
            // The PR's detail too: it brings the thread marks, and stays
            // fresh while the diff is open (NEX-158).
            Action::Diff(pr) => {
                self.swap = false;
                self.clear_forward();
                self.send(Command::Open(pr.id.clone()));
                let mut view =
                    crate::components::diff::DiffView::new(*pr, &[], std::sync::Arc::default())
                        .with_viewer(
                            (self.account.as_deref()).map(crate::components::text::login_of),
                        );
                if let Some(cmd) = view.reopen() {
                    self.send(cmd);
                }
                if let Some(prefs) = &self.prefs {
                    view.update(&Update::Prefs(prefs.clone()));
                }
                view.share_file_picks(&self.file_picks);
                view.share_viewed(&self.waiting_marks, self.read_only);
                self.stack.push(Box::new(view));
            }
            Action::Send(Command::PrepareRerun { pr, job_id }) => {
                if self.flow.is_some() {
                    return self.notify(
                        "another write is still on its way; nothing was sent".into(),
                        true,
                    );
                }
                // The dialog opens at once, as for review writes
                // (NEX-169); the view on top is the PR's CI.
                let pr_ref = self
                    .top()
                    .chosen_pr()
                    .filter(|p| p.id == pr)
                    .map_or_else(|| "this PR".to_owned(), |p| p.pr_ref.to_string());
                self.flow = Some(Flow::PreparingRerun(pr.clone(), pr_ref, false));
                let cmd = Command::PrepareRerun {
                    pr: pr.clone(),
                    job_id,
                };
                self.send_write(cmd);
            }
            Action::Find(target, goal) => {
                // Every row that names its PR by number (NEX-289): what
                // opens, and below why it did not.
                if let PrTarget::Ref { number, .. } = &target {
                    self.say(Message::info(goal.opening(*number)));
                }
                self.finding = Some((target.clone(), goal));
                self.send(Command::Find(target));
            }
            // NEX-423: the issue view, as `Open` builds the PR view.
            Action::OpenIssue(target, row) => {
                let view = crate::components::issue::IssueView::new(*target, row.map(|r| *r))
                    .with_viewer(self.account.as_deref())
                    .after_left(self.left_sent())
                    .with_read_only(self.read_only)
                    .with_demo(self.demo);
                self.handle_action(Action::Push(Box::new(view)));
            }
            Action::Send(cmd) => {
                // A view choice that the next view of its kind starts with
                // (review of #368): the session saves it, and the app's
                // copy hands it on. Before, a new diff forgot `t` and `w`
                // until a restart.
                if let Some(p) = self.prefs.as_mut() {
                    match &cmd {
                        Command::HideDiffFiles(hide) => p.hide_diff_files = *hide,
                        Command::DiffHideSpace(hide) => p.diff_hide_space = *hide,
                        Command::DiffWrap(wrap) => p.diff_no_wrap = !*wrap,
                        Command::HidePreview(hide) => p.hide_preview = *hide,
                        _ => {}
                    }
                }
                self.send(cmd);
            }
            Action::Suspend => self.suspend = true,
        }
    }

    /// The terminal gained or lost focus. The session polls slower while
    /// the terminal is unfocused and syncs old data when focus returns.
    pub fn focus(&mut self, on: bool) {
        self.send(Command::Focus(on));
    }

    /// Commands never block the UI. The session's queue fills while the
    /// session waits on the cache, which runs one job at a time: a long
    /// sync write holds it (NEX-145). Then nothing is lost: what the user
    /// did waits in `kept`, and a read sets `unsent`; `resend` sends them
    /// when the session takes commands again.
    fn send(&self, cmd: Command) {
        let what = Sent::of(&cmd);
        // Behind the commands still waiting, so they go in order: a read
        // must not reach the session before what the user did first (the
        // feed's look before the feed).
        if !self.kept.borrow().is_empty() {
            return self.missed(what, cmd);
        }
        let left = matches!(cmd, Command::LeftPr { .. } | Command::LeftIssue { .. });
        let Err(e) = self.commands.try_send(cmd) else {
            if left {
                self.left_taken.set(self.left_taken.get() + 1);
            }
            return;
        };
        if !self.busy.replace(true) {
            tracing::warn!("session did not take a command: {e}");
        }
        if let mpsc::error::TrySendError::Full(cmd) = e {
            self.missed(what, cmd);
        }
    }

    /// The `LeftPr` commands sent (NEX-315): those the session took and
    /// those kept for it. Kept ones go before any later `Open`, so the
    /// session counts them all before it answers that open.
    fn left_sent(&self) -> u64 {
        let kept = self.kept.borrow();
        let waiting = kept
            .iter()
            .filter(|c| matches!(c, Command::LeftPr { .. } | Command::LeftIssue { .. }))
            .count();
        self.left_taken.get() + waiting as u64
    }

    /// `cmd` waits for `resend`: kept, or asked again for the top view.
    fn missed(&self, what: Sent, cmd: Command) {
        match what {
            Sent::Kept => self.keep(cmd),
            Sent::Read => self.unsent.set(true),
            Sent::Colour => self.colour_unsent.set(true),
            // A hint; the next key or frame sends a newer one.
            Sent::Hint => {}
        }
    }

    /// Keep `cmd` for `resend`. The newest of a setting wins, and the
    /// same command twice is sent once.
    fn keep(&self, cmd: Command) {
        let mut kept = self.kept.borrow_mut();
        kept.retain(|k| {
            k != &cmd
                && !matches!(
                    (k, &cmd),
                    (Command::Focus(_), Command::Focus(_))
                        | (Command::HideDrafts(_), Command::HideDrafts(_))
                        | (Command::DiffWrap(_), Command::DiffWrap(_))
                        | (Command::DiffOrder { .. }, Command::DiffOrder { .. })
                        | (Command::LargeHeader(_), Command::LargeHeader(_))
                        | (Command::HidePreview(_), Command::HidePreview(_))
                        | (Command::HideDiffFiles(_), Command::HideDiffFiles(_))
                        | (Command::DiffHideSpace(_), Command::DiffHideSpace(_))
                        | (Command::Show(_), Command::Show(_))
                )
                && !matches!(
                    (k, &cmd),
                    (Command::Sort { section: a, .. }, Command::Sort { section: b, .. }) if a == b
                )
        });
        kept.push_back(cmd);
    }

    /// Send what the session did not take, now that it may take it
    /// (NEX-145): the kept commands in order, then the reads the top view
    /// needs now. The newest view wins: an older view's read is never sent
    /// again. The main loop calls it after each frame; returns whether
    /// something still waits.
    pub fn resend(&mut self) -> bool {
        let waits = self.send_again();
        if !waits {
            self.busy.set(false);
        }
        waits
    }

    fn send_again(&mut self) -> bool {
        loop {
            let Some(cmd) = self.kept.borrow_mut().pop_front() else {
                break;
            };
            let left = matches!(cmd, Command::LeftPr { .. } | Command::LeftIssue { .. });
            match self.commands.try_send(cmd) {
                Ok(()) if left => self.left_taken.set(self.left_taken.get() + 1),
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(cmd)) => {
                    self.kept.borrow_mut().push_front(cmd);
                    return true;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    self.kept.borrow_mut().clear();
                    self.unsent.set(false);
                    self.colour_unsent.set(false);
                    return false;
                }
            }
        }
        if self.colour_unsent.replace(false) && !self.unsent.get() {
            // Colours it asked for may never come: it asks again.
            self.top_mut().came_back();
            self.ask_colour();
        }
        if !self.unsent.replace(false) {
            return self.colour_unsent.get();
        }
        // As on Back (`kept_pr`): no PR on screen, the session must not
        // keep one fresh. Else a dropped read may have been another PR's
        // `Open`: the kept PR again. The diff's PR brings its thread marks
        // (`Action::Diff`).
        let mut reads = vec![self.kept_pr().map_or(Command::Close, |(_, read)| read)];
        let top = self.top();
        reads.extend(top.reopen().filter(|r| !reads.contains(r)));
        // A PR the bar or a view waits for.
        if let Some(target) = self
            .bar
            .as_ref()
            .and_then(CommandBar::waits_for)
            .or(self.finding.as_ref().map(|(t, _)| t))
        {
            reads.push(Command::Find(target.clone()));
        }
        // Colours it asked for may never come: it asks again.
        self.top_mut().came_back();
        for cmd in reads {
            self.send(cmd);
        }
        self.colour_unsent.set(false);
        self.ask_colour();
        self.unsent.get() || self.colour_unsent.get()
    }

    /// Quit: send what the user did that a busy session never took
    /// (NEX-145), waiting at most `within`.
    pub async fn hand_over(&self, within: std::time::Duration) {
        let kept = self.kept.take();
        let commands = self.commands.clone();
        let sent = tokio::time::timeout(within, async move {
            for cmd in kept {
                if commands.send(cmd).await.is_err() {
                    break;
                }
            }
        });
        if sent.await.is_err() {
            tracing::warn!("the session did not take what the user did before quitting");
        }
    }

    /// `send` for a write step, and why the session did not take it.
    fn offer(&self, cmd: Command) -> Result<(), &'static str> {
        self.commands.try_send(cmd).map_err(|e| {
            tracing::warn!("session did not take a command: {e}");
            match e {
                mpsc::error::TrySendError::Full(_) => "gic is busy",
                mpsc::error::TrySendError::Closed(_) => "the session has stopped",
            }
        })
    }

    /// A step of a write that the session must answer (NEX-105). If it
    /// never gets the command, no answer comes: end the flow and say that
    /// nothing was sent, so the next write is not refused.
    fn send_write(&mut self, cmd: Command) {
        if let Err(why) = self.offer(cmd) {
            self.flow = None;
            self.notify(format!("{why}; nothing was sent, try again"), true);
        }
    }

    /// Give a worker result to every view on the stack.
    pub fn update(&mut self, event: &AppEvent) {
        self.marks_moved(event);
        self.take_update(event);
        self.next_marks_ask();
        self.count_start();
    }

    fn take_update(&mut self, event: &AppEvent) {
        let scope_changed = matches!(event, Update::Scope(s) if *s != self.scope);
        let waited = (self.stack.len(), self.top().waiting());
        if self.awaited.is_some()
            && crate::components::preview::Key::of_answer(event) == self.awaited
        {
            self.awaited = None;
            self.answered = true;
        }
        if let Update::Pr(pr) = event
            && self.opening.as_ref() == Some(&pr.summary.id)
        {
            self.opening = None;
            // Its view left, or another covers it: that key's work ended.
            self.answered |= self.top().name() == crate::components::pr_detail::NAME;
        }
        if let Update::Account { label, previous } = event {
            // Another account: close every view of the old one.
            if self.account.as_ref().is_some_and(|a| a != label) {
                // Views of the old account must never come back with `]`
                // or `-`, nor open again; nor may its writes or drafts
                // continue.
                self.forward.clear();
                self.left.clear();
                self.tops.clear();
                self.swap = false;
                self.flow = None;
                self.edit = None;
                self.drafts.clear();
                self.bar_write = None;
                self.blocked = None;
                // The bar, the help and the copy menu belong to the old
                // account's views; so do its PRs and repos in the palette.
                self.bar = None;
                self.values = std::sync::Arc::default();
                self.followed = None;
                // Its stars too: the new account's set comes on its own
                // (review of #863).
                self.follows = None;
                self.off_track = None;
                self.set_badge(None);
                self.help = None;
                self.copy = None;
                if let Some(picker) = self.theme_picker.take() {
                    self.show_look(picker.before);
                }
                // The new account's choices say whether it shows.
                self.start_line = StartLine::default();
                // The new account's scope comes after its prefs.
                self.scope = gic_core::scope::Active::Off;
                self.scope_picker = None;
                self.goto = None;
                self.goto_last.clear();
                // What their popups last chose (NEX-246).
                self.help_memory.clear();
                self.copy_memory.clear();
                self.reviewer_memory.clear();
                self.file_picks.borrow_mut().clear();
                self.waiting_marks.borrow_mut().clear();
                self.marks_asks.clear();
                self.facet_memory.clear();
                // What the old account's views asked for.
                self.kept.borrow_mut().clear();
                self.unsent.set(false);
                self.colour_unsent.set(false);
                if self.stack.len() > 1 {
                    self.stack.truncate(1);
                    self.send(Command::Close);
                }
                self.open_start();
                if self.at_start()
                    && let Some(cmd) = self.top().reopen()
                {
                    self.section_comes = true;
                    self.send(cmd);
                }
            }
            // Its count comes after what it shows.
            if self.account.as_ref() != Some(label) {
                self.accounts = 1;
            }
            // Views opened before it got no answer: there was no cache to
            // read (#774).
            if self.account.is_none() {
                let asks: Vec<Command> = (self.stack.iter().skip(1))
                    .filter(|v| !v.local())
                    .filter_map(|v| v.reopen())
                    .collect();
                self.section_comes = self.at_start();
                for cmd in asks {
                    self.send(cmd);
                }
            }
            self.account = Some(label.clone());
            self.previous_account = previous.clone();
        }
        if matches!(event, Update::EventsChanged)
            && let Some(cmd) = self.top().on_events_changed()
        {
            self.send(cmd);
        }
        // The views under it read again on Back (`on_back`).
        if scope_changed && let Some(cmd) = self.top().on_scope_changed() {
            self.send(cmd);
        }
        if matches!(event, Update::Section(_))
            // Only a later section can hold more than the queue reads now.
            && !(std::mem::take(&mut self.section_comes) && self.at_start())
            && let Some(cmd) = self.top().on_section_changed()
        {
            self.send(cmd);
        }
        if matches!(event, Update::Next { .. })
            && let Some(cmd) = self.top().on_next_changed()
        {
            self.send(cmd);
        }
        // The palette's RECENT PRS: a PR just opened goes first at once
        // (the session's values follow at its next read).
        if let Update::Pr(view) = event {
            let s = &view.summary;
            let r = format!("{}#{}", s.pr_ref.full_name, s.pr_ref.number);
            if self.values.prs.first().is_none_or(|(x, _)| *x != r) {
                let values = std::sync::Arc::make_mut(&mut self.values);
                values.prs.retain(|(x, _)| *x != r);
                values.prs.insert(0, (r, s.title.clone()));
            }
        }
        match event {
            Update::Pr(view)
                if self
                    .bar_write
                    .as_ref()
                    .is_some_and(|w| !w.sent && w.pr.as_ref() == Some(&view.summary.id)) =>
            {
                self.bar_prepare(view);
            }
            Update::Prepared {
                target,
                kind,
                context,
            } if matches!(&self.flow, Some(Flow::Preparing(t, k, ..)) if t == target && k == kind) =>
            {
                self.prepared(target, *kind, context);
            }
            Update::Written {
                target,
                kind,
                refresh_failed,
            } if matches!(&self.flow, Some(Flow::Sending(t, k, _)) if t == target && k == kind) => {
                let marks = match self.flow.take() {
                    Some(Flow::Sending(_, _, marks)) => marks,
                    _ => None,
                };
                self.drafts.remove(&draft_key(target, *kind));
                // A merge says how it went (NEX-167): queued and
                // auto-merge are not merged yet. Each names its PR: the
                // verbs take it as their object (NEX-200).
                let pr = &target.pr_ref;
                let done = match self.merge_sent.take().filter(|_| *kind == WriteKind::Merge) {
                    Some(review::MergeHow::Queue) => format!("added {pr} to the merge queue"),
                    Some(review::MergeHow::Auto(_)) => format!(
                        "auto-merge is on for {pr}: GitHub merges it when its required checks pass"
                    ),
                    Some(review::MergeHow::Now(_)) => format!("merged {pr}"),
                    None => format!("done: {} {pr}", kind.verb()),
                };
                let approved = Approved {
                    done,
                    stale: refresh_failed.clone(),
                };
                match marks {
                    Some(plan) => self.marks_after(plan, approved),
                    None => self.say(approved.message("")),
                }
            }
            Update::WriteFailed {
                target,
                kind,
                message,
                unknown,
                refresh_failed,
            } if matches!(&self.flow, Some(Flow::Preparing(t, k, ..) | Flow::Sending(t, k, _)) if t == target && k == kind) =>
            {
                // A refused or failed prepare: its dialog says why.
                let preparing = matches!(&self.flow, Some(Flow::Preparing(..)));
                let marks = match self.flow.take() {
                    Some(Flow::Sending(_, _, marks)) => marks,
                    _ => None,
                };
                self.bar_write = None;
                let text = match (unknown, refresh_failed) {
                    (false, _) => message.clone(),
                    (true, None) => format!(
                        "{message}. The answer did not arrive: GitHub may have applied it. \
                         The PR below was fetched again; check it before you try again"
                    ),
                    (true, Some(why)) => format!(
                        "{message}. The answer did not arrive: GitHub may have applied it. \
                         Fetching the PR again failed too ({why}): check the PR on GitHub \
                         before you try again"
                    ),
                };
                // The host may not have the approve: its marks wait. Left
                // meanwhile: their own question comes now.
                let kept = marks.map_or(0, |plan| {
                    self.marks_sending(&plan.pr, false);
                    if *unknown {
                        self.marks_asks.retain(|pr| *pr != plan.pr);
                    } else if self.marks_asks.contains(&plan.pr) {
                        return 0;
                    }
                    self.marks_kept(&plan)
                });
                let said = match (kept, unknown) {
                    (0, _) => text.clone(),
                    // A narrow header cuts the end: what may have happened
                    // first, then the marks.
                    (n, true) => {
                        format!(
                            "GitHub may have applied it · {} here · {text}",
                            marks_wait(n)
                        )
                    }
                    (n, false) => {
                        format!(
                            "{text} · {} here: the diff asks when it leaves",
                            marks_wait(n)
                        )
                    }
                };
                // The header names the PR (NEX-200), after the reason: a
                // narrow header cuts the end. The dialog's heading names it.
                self.notify(format!("{said} ({})", target.pr_ref), true);
                if preparing {
                    self.flow = Some(Flow::Stopped(
                        target.clone(),
                        *kind,
                        format!("{text}; nothing was sent"),
                    ));
                }
            }
            Update::ViewedPrepared(plan) if matches!(&self.flow, Some(Flow::PreparingViewed(p, _)) if p == plan) =>
            {
                self.flow = Some(Flow::ConfirmingViewed(plan.clone()));
            }
            Update::ViewedPrepared(plan) if matches!(&self.flow, Some(Flow::CheckingMarks(p, _)) if p == plan) => {
                if let Some(Flow::CheckingMarks(plan, approved)) = self.flow.take() {
                    match self.offer(Command::SendViewed(plan.clone())) {
                        Ok(()) => self.flow = Some(Flow::SendingViewed(plan, Some(approved))),
                        Err(why) => self.marks_not_sent(&plan, why.to_owned(), Some(approved)),
                    }
                }
            }
            Update::ViewedRefused { pr, message } if matches!(&self.flow, Some(Flow::PreparingViewed(p, _) | Flow::SendingViewed(p, _) | Flow::CheckingMarks(p, _)) if p.pr == *pr) =>
            {
                let asked = match self.flow.take() {
                    Some(Flow::PreparingViewed(p, _)) => Some((p, None)),
                    Some(Flow::SendingViewed(p, approved)) => Some((p, approved)),
                    Some(Flow::CheckingMarks(p, approved)) => Some((p, Some(approved))),
                    _ => None,
                };
                if let Some((plan, approved)) = asked {
                    self.marks_not_sent(&plan, message.clone(), approved);
                }
            }
            Update::ViewedSent {
                pr,
                sent,
                refresh_failed,
            } if matches!(&self.flow, Some(Flow::SendingViewed(p, _)) if p.pr == *pr) => {
                if let Some(Flow::SendingViewed(plan, approved)) = self.flow.take() {
                    self.marks_sent(&plan, sent, refresh_failed.as_deref(), approved);
                }
            }
            Update::RerunPrepared(plan) if matches!(&self.flow, Some(Flow::PreparingRerun(pr, ..)) if *pr == plan.pr) =>
            {
                self.question.set(None);
                self.flow = Some(Flow::ConfirmingRerun(plan.clone()));
            }
            Update::RerunRefused { pr, message } if matches!(&self.flow, Some(Flow::PreparingRerun(p, ..) | Flow::SendingRerun(p, _)) if p == pr) =>
            {
                let pr_ref = match self.flow.take() {
                    Some(Flow::PreparingRerun(_, r, _) | Flow::SendingRerun(_, r)) => r,
                    _ => String::new(),
                };
                self.notify(format!("{message} ({pr_ref}); nothing was sent"), true);
            }
            Update::Rerun {
                pr,
                outcome,
                refresh_failed,
            } if matches!(&self.flow, Some(Flow::SendingRerun(p, _)) if p == pr) => {
                use gic_core::rerun::RerunOutcome;
                let pr_ref = match self.flow.take() {
                    Some(Flow::SendingRerun(_, r)) => r,
                    _ => String::new(),
                };
                // "Fresh" only when the PR was fetched again (NEX-105).
                let checks = match refresh_failed {
                    None => "the checks below are fresh".to_owned(),
                    Some(why) => format!(
                        "fetching the PR again failed ({why}): the checks below are from before"
                    ),
                };
                let (text, bad) = match outcome {
                    RerunOutcome::Started { attempt } => (
                        format!("re-run started (attempt {attempt}); {checks}"),
                        false,
                    ),
                    RerunOutcome::Accepted => (
                        format!(
                            "re-run accepted; GitHub does not show the new attempt yet; {checks}"
                        ),
                        false,
                    ),
                    RerunOutcome::Unknown(why) => (
                        // What is known first: a narrow header cuts the end.
                        format!(
                            "{why}; {checks}; check the run on GitHub before you try again \
                             ({pr_ref})"
                        ),
                        true,
                    ),
                    RerunOutcome::Failed(why) => (format!("re-run failed ({pr_ref}): {why}"), true),
                    RerunOutcome::NotSent(why) => {
                        (format!("re-run not sent ({pr_ref}): {why}"), true)
                    }
                };
                self.say(if bad {
                    Message::failure(text)
                } else {
                    Message::success(text)
                });
            }
            Update::History(lines) => self.history.clone_from(lines),
            Update::Values(values) => self.values = values.clone(),
            Update::Followed(view) => {
                self.follows = crate::components::follow::Follows::of(view);
                self.followed = Some(view.clone());
                self.count_off_track();
            }
            // Only the answer for the repo asked last (NEX-352).
            Update::RepoPaths(paths) => {
                if self.paths_asked.as_ref() == Some(&paths.repo) {
                    self.paths = Some(paths.clone());
                }
            }
            Update::AccountsOnHost(n) => self.accounts = *n,
            // Over every view while it holds (#774); a new connect or
            // sync ends it. A failed read of the cache is the list's alone.
            Update::Blocked { .. } => {
                let blocked = crate::components::form::Blocked::of(event);
                if let Some(blocked) = blocked.filter(|b| !b.is_read()) {
                    self.blocked = Some(blocked);
                }
            }
            Update::Syncing(true) => self.blocked = None,
            Update::Reading(r) if r.connecting => self.blocked = None,
            Update::Prefs(prefs) => {
                self.large_header = prefs.large_header;
                // Also when the choices come again: one start counts once.
                (self.start_line.of_account).get_or_insert(prefs.start_line());
                self.pane.set_hidden(prefs.hide_preview);
                self.prefs = Some(prefs.clone());
            }
            Update::Scope(scope) => {
                if let gic_core::scope::Active::Broken { label, why } = scope {
                    self.say(Message::failure(format!(
                        "scope {label}: {why}; every view shows all it reads; S chooses another"
                    )));
                }
                self.scope = scope.clone();
                self.count_off_track();
            }
            // What `o` did (NEX-70): the view on top asked.
            // Never over a failure: why a read failed matters more. The
            // line after quit still says it (NEX-191).
            Update::NewVersion { text } => {
                if self.message().is_none_or(|m| m.tone != Tone::Failure) {
                    self.say(Message::info(text.clone()));
                }
            }
            // NEX-245: a typo in the config shows where the user looks.
            // Both stay until a key: the sections note is said once
            // only, and 5 s at start can pass unseen (review of #605).
            Update::ConfigNotice { text, warning } => {
                let message = if *warning {
                    Message::failure(text.clone())
                } else {
                    Message::info(text.clone())
                };
                self.message = Some((message, None, self.now_ms));
            }
            // NEX-431: the lists are empty until the next read; say why.
            // It stays until a key, as the config notes do, but never
            // over a failure.
            Update::CacheRebuilt(why) => {
                if self.message().is_none_or(|m| m.tone != Tone::Failure) {
                    self.message = Some((Message::info(why.words()), None, self.now_ms));
                }
            }
            Update::Browsing { url } => self.say(Message::info(format!("opening {url}"))),
            Update::BrowseFailed { message } => self.say(Message::failure(message.clone())),
            // What `y` and `Y` did (NEX-84). OSC 52 has no answer: say
            // only that the text went to the terminal.
            Update::Copied { text, how } => {
                // A text of many lines (the doctor report) is named, not
                // shown (NEX-153).
                let what = match text.lines().count() {
                    0 | 1 => text.clone(),
                    n => format!("{n} lines"),
                };
                let words = match how {
                    gic_core::clip::Copied::Tool(_) => format!("copied {what}"),
                    gic_core::clip::Copied::Tmux => format!("copied {what} to the tmux buffer"),
                    gic_core::clip::Copied::Terminal => {
                        self.clipboard = Some(text.clone());
                        format!("sent {what} to the terminal's clipboard")
                    }
                };
                self.say(Message::success(words));
            }
            Update::CopyFailed { message } => self.say(Message::failure(message.clone())),
            Update::ThemeSaved { saved, path } => {
                if let Some(look) = self.saved_look.as_mut() {
                    look.theme = saved.theme.unwrap_or(look.theme);
                    look.mode = saved.background.unwrap_or(look.mode);
                    look.transparent = saved.transparent.unwrap_or(look.transparent);
                }
                self.say(Message::success(format!(
                    "{} saved to {}",
                    saved.words(),
                    home_short(path)
                )));
            }
            // The demo shows the theme and keeps none: no failure.
            Update::ThemeNotSaved { .. } if self.demo => {
                self.say(Message::info("theme changed · the demo saves nothing"));
            }
            Update::ThemeNotSaved { message } | Update::NotSaved { message } => {
                self.say(Message::failure(message.clone()));
            }
            Update::FollowChanged { key, how, mine } => {
                self.say(Message::info(Self::followed_said(key, *how, *mine)));
            }
            // The session sends it only while the user is away (NEX-132).
            Update::Alert { text } => self.alerts.push_back(text.clone()),
            Update::RedMains(red) => self.set_badge(RedBadge::of(red)),
            Update::MainTurnedRed => self.pulse_waits.set(true),
            Update::Found { target, pr } => {
                if self.bar.as_ref().and_then(CommandBar::waits_for) == Some(target) {
                    self.bar = None;
                    self.close_to_root();
                    if self.xray_target.take().as_ref() == Some(target) {
                        let mut view = crate::components::xray::XrayView::new((**pr).clone(), None);
                        if let Some((a, b)) = self.xray_compare.take() {
                            view = view.comparing(a, b);
                        }
                        self.handle_action(Action::Push(Box::new(view)));
                    } else if self.ci_target.take().as_ref() == Some(target) {
                        self.handle_action(Action::Ci(pr.clone()));
                        if std::mem::take(&mut self.ci_rerun_hint) {
                            self.say(Message::info(
                                "press R on a failed job to re-run the failed jobs of its run",
                            ));
                        }
                    } else {
                        if let Some(w) = self.bar_write.as_mut().filter(|w| w.target == *target) {
                            w.pr = Some(pr.id.clone());
                        }
                        self.handle_action(Action::Open(pr.clone()));
                    }
                } else if let Some((_, goal)) = self.finding.take_if(|(t, _)| t == target) {
                    // A view asked (Enter or `d` in `:landed`): open it
                    // on top, so Esc goes back there. "opening #n" is no
                    // longer true then.
                    self.message.take_if(|(m, _, _)| m.tone == Tone::Info);
                    self.open_late(goal.open(pr.clone()));
                }
            }
            Update::FindFailed {
                target, message, ..
            } => {
                if let Some(bar) = self.bar.as_mut().filter(|b| b.waits_for() == Some(target)) {
                    bar.show_error(message.clone());
                }
                if self.ci_target.as_ref() == Some(target) {
                    self.ci_target = None;
                }
                if self.xray_target.as_ref() == Some(target) {
                    self.xray_target = None;
                    self.xray_compare = None;
                }
                if self.bar_write.as_ref().is_some_and(|w| w.target == *target) {
                    self.bar_write = None;
                }
                if self.finding.take_if(|(t, _)| t == target).is_some() {
                    self.say(Message::failure(message.clone()));
                }
            }
            _ => {}
        }
        for view in &mut self.stack {
            view.update(event);
        }
        self.tell_stopped();
        // A read the view on top waited for came (NEX-290), or failed.
        // Its note ("reading the jobs of Tests") is no longer true: it
        // goes, but a failure or a success stays (NEX-391).
        let wait_ended = waited == (self.stack.len(), true) && !self.top().waiting();
        let action = self.top_mut().take_action();
        if wait_ended || action.is_some() {
            self.message.take_if(|(m, _, _)| m.tone == Tone::Info);
        }
        if let Some(action) = action {
            self.open_late(action);
        }
        self.take_view_messages();
        self.ask_colour();
    }

    pub fn render(&self, frame: &mut Frame) {
        self.render_views(frame);
        // A built-in theme's background and text colour (NEX-256).
        self.theme.paint(frame.buffer_mut());
    }

    fn render_views(&self, frame: &mut Frame) {
        let area = frame.area();
        self.size.set((area.width, area.height));
        // Before the header: it asks the views which keys work (`p`).
        self.pane.set_size((area.width, area.height));
        let large = self.large_header(area);
        let (header, body, below) = if large {
            let [header, body] =
                Layout::vertical([Constraint::Length(LARGE_ROWS), Constraint::Fill(1)]).areas(area);
            (header, body, None)
        } else {
            // A tall terminal has room for a blank row under the top line.
            let top = 1 + u16::from(area.height >= LARGE_HEADER.1);
            let [header, body, footer] = Layout::vertical([
                Constraint::Length(top),
                Constraint::Fill(1),
                Constraint::Length(1),
            ])
            .areas(area);
            (header, body, Some(footer))
        };
        self.links.take();
        self.selection.set(None);
        let ctx = self.ctx(frame.area().width);
        // Messages and freshness are in the header (NEX-157): a message
        // never moves the view's rows.
        let hints = self.hints();
        let [top_line, grid] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(header);
        self.render_header(frame, top_line, &ctx, large);
        match below {
            Some(footer) => self.render_footer(frame, footer, &hints),
            None => self.render_grid(frame, grid, &hints, &ctx),
        }
        // Why nothing is read, over every view (#774).
        let body = match ctx.blocked.filter(|_| !self.top().local()) {
            Some(blocked) => {
                let rows = !self.top().subject().is_empty();
                let lines = blocked.lines(rows, body, ctx.theme);
                let [top, body] = Layout::vertical([
                    Constraint::Length(u16::try_from(lines.len()).unwrap_or(u16::MAX)),
                    Constraint::Fill(1),
                ])
                .areas(body);
                for (line, row) in lines.into_iter().zip(top.rows()) {
                    frame.render_widget(crate::components::text::Row(line), row);
                }
                body
            }
            None => body,
        };
        // Where to begin, on the first view alone (NEX-452).
        let begin = self.start == gic_core::config::Start::Prs
            && self.start_line.of_account == Some(true)
            && self.stack.len() == 1
            && ctx.blocked.is_none()
            && body.height >= START_ROWS;
        let [body, row] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(u16::from(begin))])
                .areas(body);
        if begin {
            self.start_line.drawn.set(true);
            frame.render_widget(self.start_row(), row);
        }
        self.top().render(frame, body, &ctx);
        self.top().render_over(frame, body, &ctx);
        // An overlay covers the view's refs: no links under it.
        if self.bar.is_some()
            || self.help.is_some()
            || self.flow.is_some()
            || self.copy.is_some()
            || self.theme_picker.is_some()
            || self.scope_picker.is_some()
            || self.goto.is_some()
        {
            self.links.take();
        }
        if let Some(bar) = &self.bar {
            // The bar takes the footer's line: it shows its own keys.
            let body = below.map_or(body, |footer| body.union(footer));
            let chosen = self.bar_chosen();
            let ctx = Context {
                aliases: &self.aliases,
                sections: &self.section_titles,
                history: &self.history,
                values: &self.values,
                chosen: chosen.as_ref().map(|(r, t)| (r.as_str(), t.as_str())),
                scopes: &self.scopes,
                paths: self.paths.as_deref(),
            };
            let actions = self.palette_actions();
            let palette = Palette {
                view: self.top().name(),
                actions: &actions,
                prs: &self.values.prs,
                repos: &self.values.repos,
            };
            bar.render_in(frame, body, &self.theme, ctx, palette);
        }
        if let Some(help) = &self.help {
            self.render_help(frame, body, help);
        }
        if let Some(menu) = &self.copy {
            self.render_copy(frame, body, menu);
        }
        if let Some(picker) = &self.theme_picker {
            self.render_theme_picker(frame, body, picker);
        }
        if let Some(picker) = &self.scope_picker {
            picker.render(frame, body, &self.theme);
        }
        if let Some(picker) = &self.goto {
            picker.render(frame, body, &self.theme, self.now_ms);
        }
        // A dialog covers the view's selection; the reviewer picker has
        // its own.
        if self.dialog_open() {
            self.selection.set(None);
        }
        self.render_dialog(frame, body);
        // What covers the view covers its dialog: nothing of it is armed.
        if self.covered() {
            self.top().disarm();
        }
        self.place_cursor(frame);
    }

    /// The line that says where to begin (NEX-452).
    fn start_row(&self) -> crate::components::text::Row<'static> {
        let t = &self.theme;
        crate::components::text::Row(Line::from(vec![
            Span::raw(" "),
            Span::styled(GLOBAL[NEXT].hint, t.accent),
            Span::styled(" shows what needs you, with reasons", t.body),
            Span::styled(" · ", t.faint),
            Span::styled(GLOBAL[HELP].hint, t.accent),
            Span::styled(" lists all keys", t.body),
        ]))
    }

    /// With `[ui] cursor = "selection"`, the cursor goes to the start of
    /// the selected row, so screen readers and magnifiers follow it
    /// (NEX-85). An input (the bar, the help's filter, a view's filter)
    /// keeps the cursor it set.
    fn place_cursor(&self, frame: &mut Frame) {
        let inputs = self.bar.is_some()
            || self.help.is_some()
            || self.scope_picker.is_some()
            || self.goto.is_some()
            || self.top().has_input();
        if self.cursor != gic_core::config::Cursor::Selection || inputs {
            return;
        }
        if let Some(at) = self.selection.get() {
            frame.set_cursor_position(at.as_position());
        }
    }

    /// The Viewed marks' question, who sends them, and the files (NEX-297).
    /// A path takes one row, cut: a long one hides no other file. `free`:
    /// the rows of the box; as many files as fit, and how many more.
    fn marks_lines(
        &self,
        plan: &gic_core::viewed::Plan,
        room: usize,
        free: usize,
    ) -> Vec<Line<'static>> {
        let t = &self.theme;
        let all = plan.marks.len();
        let most = all.min(gic_core::viewed::SHOWN);
        let of = |shown: usize| {
            let mut lines = self.marks_head(plan, room);
            lines.extend(self.marks_files(plan, shown, room, " "));
            if shown < all {
                lines.push(Line::styled(format!(" and {} more", all - shown), t.muted));
            }
            lines.push(Line::styled(" Only you see Viewed marks.", t.muted));
            lines
        };
        let shown = (1..=most).rev().find(|n| of(*n).len() <= free);
        of(shown.unwrap_or(1))
    }

    /// The question, who sends it, and the PR with its commit.
    fn marks_head(&self, plan: &gic_core::viewed::Plan, room: usize) -> Vec<Line<'static>> {
        let t = &self.theme;
        let mut lines = Vec::new();
        for (i, l) in gic_core::viewed::describe(plan).iter().enumerate() {
            let style = if i == 0 { t.body } else { t.muted };
            lines.extend(
                wrap(&clean(l), room)
                    .into_iter()
                    .map(|part| Line::styled(format!(" {part}"), style)),
            );
            if i == 0
                && let Some(account) = &self.account
            {
                lines.extend(self.as_rows(account, room));
            }
        }
        lines
    }

    /// The first `shown` files, one row each.
    fn marks_files(
        &self,
        plan: &gic_core::viewed::Plan,
        shown: usize,
        room: usize,
        indent: &str,
    ) -> Vec<Line<'static>> {
        let t = &self.theme;
        let of = |m: &gic_core::viewed::Mark| {
            let off = if m.viewed { "" } else { " (not Viewed)" };
            let path = fit_middle(
                &clean(&m.path),
                room.saturating_sub(indent.len() - 1 + off.len()),
                t.icons.ellipsis,
            );
            Line::styled(format!("{indent}{path}{off}"), t.muted)
        };
        plan.marks.iter().take(shown).map(of).collect()
    }

    /// Who sends it, wrapped: every row of a question is counted.
    fn as_rows(&self, account: &str, room: usize) -> Vec<Line<'static>> {
        wrap(&format!("as {}", clean(account)), room)
            .into_iter()
            .map(|part| Line::styled(format!(" {part}"), self.theme.muted))
            .collect()
    }

    /// The marks in an approve's question: what else `y` sends, after the
    /// `title` rows, and the files in the rows its text leaves. All of it shows,
    /// with the keys, or none of it does: then the question is the
    /// approve's alone (NEX-123: no unseen text goes out).
    fn draw_marks(
        &self,
        lines: &mut Vec<Line<'static>>,
        title: usize,
        plan: &gic_core::viewed::Plan,
        area: Rect,
        keys: &[(&str, &str)],
    ) -> bool {
        let t = &self.theme;
        let width = usize::from(area.width.saturating_sub(4).min(72));
        let room = width.saturating_sub(4);
        // As `Theme::popup` draws them: ` y send · n cancel `.
        let keys_w = keys
            .iter()
            .map(|(k, does)| crate::components::text::width(k) + 1 + does.len() + 3)
            .sum::<usize>()
            - 1;
        let what = wrap(&gic_core::viewed::also(plan), room);
        let free = usize::from(area.height)
            .checked_sub(2 + lines.len() + what.len())
            .filter(|_| keys_w <= width.saturating_sub(2));
        let all = plan.marks.len();
        // Each file takes one row, and the rest of them one.
        let fits = |free: usize| {
            (1..=all.min(gic_core::viewed::SHOWN))
                .rev()
                .find(|n| n + usize::from(*n < all) <= free)
        };
        let Some(shown) = free.and_then(fits) else {
            return false;
        };
        let what = what.into_iter();
        lines.splice(
            title..title,
            what.map(|part| Line::styled(format!(" {part}"), t.body)),
        );
        lines.extend(self.marks_files(plan, shown, room, "   "));
        if shown < all {
            lines.push(Line::styled(
                format!("   and {} more", all - shown),
                t.muted,
            ));
        }
        true
    }

    /// The reviewer choice or the confirmation of a write, over the view.
    fn render_dialog(&self, frame: &mut Frame, area: Rect) {
        let t = &self.theme;
        // A login's room in the box: its border and a leading space.
        let login_room = usize::from(area.width.saturating_sub(4).min(72)).saturating_sub(3);
        // The chosen reviewer's row in the box (NEX-85).
        let mut chosen_row = None;
        // A question `y` answers, and whether the marks go with it.
        let mut asks = None;
        // Inside the border, one space each side.
        let room = usize::from(area.width.saturating_sub(4).min(72)).saturating_sub(4);
        // The keys go on the bottom border (NEX-259, founder 2026-11-02).
        let (title, keys, lines): (&str, &[(&str, &str)], Vec<Line<'static>>) = match &self.flow {
            // Opened at once, from what the view shows (NEX-154).
            Some(Flow::Preparing(target, kind, early, marks)) => {
                let short = |oid: &str| oid.chars().take(12).collect::<String>();
                let mut lines = self.write_heading(target, *kind, room);
                let title = format!("{} {}", kind.verb(), target.pr_ref);
                let title = wrap(&clean(&title), room).len();
                lines.push(Line::raw(match &target.seen_head {
                    Some(head) => format!(" head commit {}", short(head)),
                    None => " head commit not known yet".to_owned(),
                }));
                lines.push(if *early {
                    Line::styled(
                        " y waits until the head is checked; nothing was sent",
                        t.warn,
                    )
                } else if *kind == WriteKind::Merge {
                    // A merge reads the PR's merge line again (NEX-167).
                    Line::styled(
                        format!(
                            " checking the head and the merge line on GitHub{}",
                            t.icons.ellipsis
                        ),
                        t.muted,
                    )
                } else {
                    Line::styled(
                        format!(" checking the head on GitHub{}", t.icons.ellipsis),
                        t.muted,
                    )
                });
                let both: &[(&str, &str)] = &[
                    ("y", "send both, once checked"),
                    ("n/q/esc/enter", "cancel both"),
                ];
                let with = marks
                    .as_ref()
                    .is_some_and(|plan| self.draw_marks(&mut lines, title, plan, area, both));
                let keys = if with {
                    both
                } else {
                    &[("y", "send, once checked"), ("n/q/esc/enter", "cancel")]
                };
                (self.asks(), keys, lines)
            }
            Some(Flow::Stopped(target, kind, why)) => {
                let mut lines = self.write_heading(target, *kind, room);
                lines.extend(
                    wrap(&clean(why), room)
                        .into_iter()
                        .map(|part| Line::styled(format!(" {part}"), t.warn)),
                );
                ("nothing was sent", &[("n/q/esc/enter", "close")], lines)
            }
            // The chosen reviewer stays in view (NEX-135): one row per
            // login, cut to the box (NEX-138).
            Some(Flow::Picking(w, choice)) => {
                // What the stored history says comes first (#676): a long
                // list never hides it.
                let head: Vec<Line<'static>> = w
                    .context
                    .path_reviewers
                    .as_ref()
                    .map(|said| {
                        wrap(&self.path_reviewers_text(said), room)
                            .into_iter()
                            .map(|part| Line::styled(format!(" {}", part.trim_start()), t.muted))
                            .collect()
                    })
                    .unwrap_or_default();
                let free = usize::from(area.height.saturating_sub(2)).saturating_sub(head.len());
                let skip = skip_to(choice.get(), free);
                chosen_row = choice.get().checked_sub(skip).map(|r| r + head.len());
                // Past reviewers first, marked; then the people who
                // reviewed the PR's files in stored merged PRs, with the
                // count (#676); then others the repo can assign (NEX-167).
                // A cut list says so in its last row.
                let past = w.context.reviewers.len();
                let mut rows = head;
                rows.extend(w.context.askable().enumerate().skip(skip).map(|(i, r)| {
                    let mark = match (i < past, w.context.path_files(r)) {
                        (true, None) => " (reviewed)".to_owned(),
                        (true, Some(n)) => format!(" (reviewed, and {n} of its files)"),
                        (false, Some(n)) => format!(" (reviewed {n} of its files)"),
                        (false, None) => String::new(),
                    };
                    let room = login_room.saturating_sub(mark.len());
                    let login = fit(&clean(&r.login), room, t.icons.ellipsis);
                    let mut spans = vec![Span::raw(format!(" {}", login.trim_end()))];
                    if !mark.is_empty() {
                        spans.push(Span::styled(mark, t.muted));
                    }
                    let row = Line::from(spans);
                    if i == choice.get() {
                        crate::components::popup::with_cursor(row, t).style(t.selected)
                    } else {
                        row
                    }
                }));
                if w.context.candidates_more > 0 {
                    rows.push(Line::styled(
                        format!(
                            " {} {} more; :pr request-review takes a login",
                            t.icons.ellipsis, w.context.candidates_more
                        ),
                        t.muted,
                    ));
                }
                (
                    "request a review from",
                    &[
                        ("j/k", "move"),
                        ("g/G", "ends"),
                        ("enter", "pick"),
                        ("esc/q", "cancel"),
                    ],
                    rows,
                )
            }
            // Opened at once, with the files to mark (NEX-297).
            Some(Flow::PreparingViewed(plan, early)) => {
                let free = usize::from(area.height.saturating_sub(2));
                // One row for the check.
                let mut lines = self.marks_lines(plan, room, free.saturating_sub(1));
                lines.push(if *early {
                    Line::styled(
                        " y waits until the head is checked; nothing was sent",
                        t.warn,
                    )
                } else {
                    Line::styled(
                        format!(" checking the head on GitHub{}", t.icons.ellipsis),
                        t.muted,
                    )
                });
                (
                    "confirm · nothing is sent without y",
                    &[("y", "yes, once checked"), ("n/q/esc/enter", "keep local")],
                    lines,
                )
            }
            Some(Flow::ConfirmingViewed(plan)) => {
                asks = Some(false);
                (
                    "confirm · nothing is sent without y",
                    &[("y", "yes"), ("n/q/esc/enter", "keep local")],
                    self.marks_lines(plan, room, usize::from(area.height.saturating_sub(2))),
                )
            }
            Some(Flow::ViewedReport(title, lines)) => {
                let mut rows: Vec<Line<'static>> = wrap(&clean(title), room)
                    .into_iter()
                    .map(|part| Line::styled(format!(" {part}"), t.body))
                    .collect();
                // The box shows what fits: a small screen counts the rest.
                let fits = usize::from(area.height)
                    .saturating_sub(rows.len() + 3)
                    .max(1);
                let all: Vec<String> = lines.iter().flat_map(|l| wrap(&clean(l), room)).collect();
                let shown = if all.len() <= fits {
                    all.len()
                } else {
                    fits - 1
                };
                rows.extend(
                    all[..shown]
                        .iter()
                        .map(|l| Line::styled(format!(" {l}"), t.warn)),
                );
                if all.len() > shown {
                    rows.push(Line::styled(
                        format!(" {} {} more lines", t.icons.ellipsis, all.len() - shown),
                        t.muted,
                    ));
                }
                ("viewed marks", &[("n/q/esc/enter", "close")], rows)
            }
            // Opened at once (NEX-169): the run is read in the user lane.
            Some(Flow::PreparingRerun(_, pr_ref, early)) => {
                let mut lines: Vec<Line<'static>> = wrap(
                    &format!("Re-run the failed jobs on {}", clean(pr_ref)),
                    room,
                )
                .into_iter()
                .map(|part| Line::styled(format!(" {part}"), t.body))
                .collect();
                if let Some(account) = &self.account {
                    lines.extend(self.as_rows(account, room));
                }
                lines.push(if *early {
                    Line::styled(" y waits until the run is read; nothing was sent", t.warn)
                } else {
                    Line::styled(
                        format!(" reading the run on GitHub{}", t.icons.ellipsis),
                        t.muted,
                    )
                });
                (
                    "confirm · nothing is sent without y",
                    &[("y", "send, once read"), ("n/q/esc/enter", "cancel")],
                    lines,
                )
            }
            Some(Flow::ConfirmingRerun(plan)) => {
                asks = Some(false);
                let room = usize::from(area.width.saturating_sub(4).min(72)).saturating_sub(4);
                let described = gic_core::rerun::describe(plan);
                // The account goes after the whole title, however it wraps.
                let title_rows = described
                    .first()
                    .map_or(1, |l| wrap(&clean(l), room).len().max(1));
                let mut lines: Vec<Line<'static>> = described
                    .into_iter()
                    .enumerate()
                    .flat_map(|(i, l)| {
                        let style = if i == 0 {
                            t.body
                        } else if l.starts_with("This run is for commit") {
                            t.warn
                        } else {
                            ratatui::style::Style::new()
                        };
                        wrap(&clean(&l), room)
                            .into_iter()
                            .map(move |part| Line::styled(format!(" {part}"), style))
                    })
                    .collect();
                if let Some(account) = &self.account {
                    let rows = self.as_rows(account, room);
                    lines.splice(title_rows..title_rows, rows);
                }
                (
                    "confirm · nothing is sent without y",
                    &[("y", "send"), ("n/q/esc/enter", "cancel")],
                    lines,
                )
            }
            Some(Flow::Confirming(w, marks)) => {
                let described = review::describe(w);
                // The account goes after the whole title, however it wraps.
                let title_rows = described
                    .first()
                    .map_or(1, |l| wrap(&clean(l), room).len().max(1));
                let mut lines: Vec<Line<'static>> = described
                    .into_iter()
                    .enumerate()
                    .flat_map(|(i, l)| {
                        let style = if i == 0 {
                            t.body
                        } else {
                            ratatui::style::Style::new()
                        };
                        wrap(&clean(&l), room)
                            .into_iter()
                            .map(move |part| Line::styled(format!(" {part}"), style))
                    })
                    .collect();
                // Who sends it: a narrow header leaves the account out (NEX-55).
                let mut at = title_rows;
                if let Some(account) = &self.account {
                    let rows = self.as_rows(account, room);
                    let n = rows.len();
                    lines.splice(at..at, rows);
                    at += n;
                }
                lines.splice(at..at, self.thread_lines(&w.target, room));
                // The text it sends, wrapped here: the box counts these
                // rows, so the text never runs out of it unsaid and the keys
                // on its border always show. A small screen gives up text rows
                // first (NEX-123).
                // The rows shown of a text that does not show whole.
                let mut unread = None;
                if let Some(body) = &w.body {
                    let bar = t.icons.border.vertical_left;
                    let rows: Vec<String> = body
                        .lines()
                        .flat_map(|l| wrap(&clean(l), room.saturating_sub(2)))
                        .collect();
                    // Around the text: a blank row and the "more" row; and
                    // the border, with the keys on it.
                    let fits = usize::from(area.height)
                        .saturating_sub(lines.len() + 2 + 2)
                        .min(BODY_ROWS);
                    let shown = if rows.len() <= fits + 1 {
                        rows.len()
                    } else {
                        fits
                    };
                    lines.push(Line::raw(""));
                    for r in &rows[..shown] {
                        lines.push(Line::styled(format!(" {bar} {r}"), t.muted));
                    }
                    if rows.len() > shown {
                        unread = Some(shown);
                        let left = rows.len() - shown;
                        lines.push(Line::styled(
                            format!(
                                " {bar} {} {left} more {} of text",
                                t.icons.ellipsis,
                                if left == 1 { "line" } else { "lines" }
                            ),
                            t.muted,
                        ));
                    }
                }
                let both: &[(&str, &str)] = &[("y", "send both"), ("n/q/esc/enter", "cancel both")];
                // All of the text first: a cut one is the approve's alone.
                let with = marks
                    .as_ref()
                    .filter(|_| unread.is_none())
                    .is_some_and(|plan| self.draw_marks(&mut lines, title_rows, plan, area, both));
                // A text with no row shown is not read at all.
                asks = (unread != Some(0)).then_some(with);
                let keys = if with {
                    both
                } else {
                    &[("y", "send"), ("n/q/esc/enter", "cancel")]
                };
                (self.asks(), keys, lines)
            }
            _ => return,
        };
        let width = area.width.saturating_sub(4).min(72);
        // `y` arms when every row of the question is on the screen.
        let wide = usize::from(width.saturating_sub(2));
        let fits = lines.len() + 2 <= usize::from(area.height)
            && lines.iter().all(|l| line_width(l) <= wide);
        let small = matches!(
            self.flow,
            Some(Flow::Confirming(..) | Flow::ConfirmingRerun(_) | Flow::ConfirmingViewed(_))
        ) && !(fits && asks.is_some());
        self.question.set(asks.filter(|_| !small));
        let (title, keys) = if small {
            const CLOSE: &[(&str, &str)] = &[("n/q/esc/enter", "cancel")];
            const KEEP: &[(&str, &str)] = &[("n/q/esc/enter", "keep local")];
            let close = match self.flow {
                Some(Flow::ConfirmingViewed(_)) => KEEP,
                _ => CLOSE,
            };
            // One row holds both borders: the words go on it.
            const ONE: &[(&str, &str)] = &[("too small:", "enlarge")];
            let keys = if area.height < 2 { ONE } else { close };
            ("too small: enlarge", keys)
        } else {
            (title, keys)
        };
        let height = u16::try_from(lines.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = centred(area, width, height);
        crate::components::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(ratatui::widgets::Wrap { trim: false })
                .block(t.popup(title, keys)),
            rect,
        );
        let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
        if let Some(row) = chosen_row.and_then(|r| u16::try_from(r).ok())
            && row < inner.height
        {
            self.selection.set(Some(Rect {
                y: inner.y + row,
                height: 1,
                ..inner
            }));
        }
    }

    /// `:theme` (NEX-256): a box at the lower right of the view, which
    /// it does not dim, so the theme shows on the real rows. One row per
    /// family (founder, 2026-11-05); each shows its pass, fail, running
    /// and unknown glyphs in that theme's colours, and a family with
    /// depths shows them as chips. The last rows show the mode and the
    /// background, each chosen one marked.
    fn render_theme_picker(&self, frame: &mut Frame, area: Rect, picker: &ThemePicker) {
        let t = &self.theme;
        let kind = t.background().unwrap_or(crate::theme::Background::Dark);
        // A transparent theme waits for the background's kind: until
        // then no theme draws, and the picker shows no theme's colours.
        let waits = t.transparent() && t.background().is_none();
        let shows = t.can_paint() && !waits;
        let rgb = |c: [u8; 3]| Style::new().fg(ratatui::style::Color::Rgb(c[0], c[1], c[2]));
        let row = picker.choice.of(ThemeName::FAMILIES.len()).unwrap_or(0);
        let mut lines: Vec<Line<'static>> = ThemeName::FAMILIES
            .iter()
            .zip(picker.picks)
            .enumerate()
            .map(|(i, (family, pick))| {
                let chosen = i == row;
                let cursor = format!("{} ", if chosen { t.icons.cursor } else { " " });
                let title = if chosen { t.title } else { t.body };
                let mut spans = vec![
                    Span::styled(cursor, t.accent),
                    Span::styled(format!("{:<12}", family.name()), title),
                ];
                let depths = family.depths();
                let middle = if depths.is_empty() {
                    let pair = match family {
                        ThemeName::Primer => "dimmed · light",
                        ThemeName::Kanagawa => "dragon · lotus",
                        ThemeName::Everforest => "dark · light",
                        ThemeName::Catppuccin => "mocha · latte",
                        _ => "your terminal's colours",
                    };
                    vec![Span::styled(pair, t.muted)]
                } else {
                    let names: Vec<&str> = depths.iter().filter_map(|d| d.depth()).collect();
                    let at = depths.iter().position(|d| *d == pick).unwrap_or(0);
                    chips(t, &names, at)
                };
                let used: usize = middle.iter().map(span_width).sum();
                spans.extend(middle);
                spans.push(Span::raw(" ".repeat(24usize.saturating_sub(used))));
                if shows && let Some(s) = crate::themes::scheme(pick, kind) {
                    let i = &t.icons;
                    for (glyph, c) in [
                        (i.ok, s.good),
                        (i.bad, s.alert),
                        (i.pending, s.pending),
                        (i.unknown, s.warn),
                    ] {
                        spans.push(Span::styled(format!("{glyph} "), rgb(c)));
                    }
                }
                let line = Line::from(spans);
                if chosen { line.style(t.selected) } else { line }
            })
            .collect();
        let mut facts = vec![Line::raw("")];
        let why = if !t.has_colour() {
            Some("  NO_COLOR is set: no theme draws")
        } else if !t.can_paint() {
            Some("  needs 24-bit colour (COLORTERM=truecolor)")
        } else {
            None
        };
        if let Some(why) = why {
            facts.push(Line::styled(why, t.warn));
            facts.push(Line::styled(
                "  enter still saves it for a terminal that has it",
                t.muted,
            ));
        }
        let label = |label: &str| Span::styled(format!("  {label:<12}"), t.faint);
        // What auto takes now: the terminal's answer, or what draws
        // until it comes.
        // A terminal that may not be asked never answers (review of
        // #422): say so, not "until".
        let draws_dark = t.look_name() != ThemeName::Terminal && !t.transparent();
        let auto = match t.heard() {
            crate::theme::Heard::Answered(kind) => format!("auto: {} now", kind.name()),
            crate::theme::Heard::NotAsked if !self.may_ask && draws_dark => {
                "auto: dark, this terminal is not asked".to_owned()
            }
            crate::theme::Heard::NotAsked if !self.may_ask => {
                "auto: unknown, this terminal is not asked".to_owned()
            }
            _ if draws_dark => "auto: dark until the terminal answers".to_owned(),
            _ => "auto: unknown until the terminal answers".to_owned(),
        };
        let modes = gic_core::config::Background::ALL;
        let names = modes.map(gic_core::config::Background::name);
        let at = modes.iter().position(|m| *m == t.mode()).unwrap_or(0);
        let mut mode = vec![label("mode")];
        mode.extend(chips(t, &names, at));
        mode.push(Span::styled(format!("  {auto}"), t.muted));
        facts.push(Line::from(mode));
        let mut background = vec![label("background")];
        background.extend(chips(
            t,
            &["theme's", "terminal's"],
            usize::from(t.transparent()),
        ));
        if waits {
            background.push(Span::styled("  draws once the terminal answers", t.muted));
        }
        facts.push(Line::from(background));
        // A short terminal drops the facts first, then scrolls the list.
        let room = usize::from(area.height.saturating_sub(2));
        if lines.len() + facts.len() <= room {
            lines.extend(facts);
        }
        let skip = skip_to(row, room.max(1));
        let lines: Vec<Line<'static>> = lines.into_iter().skip(skip).collect();
        let width = area.width.saturating_sub(2).min(78);
        let height = u16::try_from(lines.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        // Docked at the lower right, one cell in from the edge.
        let rect = Rect {
            x: area.right().saturating_sub(width + 1).max(area.x),
            y: area.bottom().saturating_sub(height).max(area.y),
            width,
            height,
        };
        // `h/l` only where the row has depths; `g/G` gives way first
        // where the border is short.
        let mut keys: Vec<(&str, &str)> = THEME_KEYS
            .iter()
            .copied()
            .filter(|(key, _)| *key != "h/l" || !ThemeName::FAMILIES[row].depths().is_empty())
            .collect();
        let long = |keys: &[(&str, &str)]| {
            let words: usize = keys.iter().map(|(k, d)| k.len() + 1 + d.len()).sum();
            words + 3 * keys.len().saturating_sub(1) + 2
        };
        if long(&keys) > usize::from(width.saturating_sub(2)) {
            keys.retain(|(key, _)| *key != "g/G");
        }
        // No backdrop: the view behind is the preview.
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(THEME_TITLE, &keys)),
            rect,
        );
        // The chosen row, for screen readers (NEX-85).
        let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
        if let Ok(row) = u16::try_from(row.saturating_sub(skip))
            && row < inner.height
        {
            self.selection.set(Some(Rect {
                y: inner.y + row,
                height: 1,
                ..inner
            }));
        }
    }

    /// The copy menu over the view: one row per text, its name first.
    fn render_copy(&self, frame: &mut Frame, area: Rect, menu: &CopyMenu) {
        let t = &self.theme;
        let width = area.width.saturating_sub(4).min(72);
        // Inside the border: a space, the name, a space, the text.
        let name_w = (menu.items.iter()).map(|(_, name, _)| name.len()).max();
        let name_w = name_w.unwrap_or(0).max(9);
        let room = usize::from(width).saturating_sub(2 + 1 + name_w + 1);
        let height = u16::try_from(menu.items.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let skip = skip_to(menu.choice.get(), usize::from(height.saturating_sub(2)));
        let lines: Vec<Line<'static>> = menu
            .items
            .iter()
            .enumerate()
            .skip(skip)
            .map(|(i, (_, name, text))| {
                let row = Line::from(vec![
                    Span::styled(format!(" {name:<name_w$} "), t.key),
                    Span::raw(fit(&clean(text), room, t.icons.ellipsis)),
                ]);
                if i == menu.choice.get() {
                    crate::components::popup::with_cursor(row, t).style(t.selected)
                } else {
                    row
                }
            })
            .collect();
        let rect = centred(area, width, height);
        crate::components::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(COPY_TITLE, COPY_KEYS)),
            rect,
        );
        // The chosen row, for screen readers (NEX-85).
        let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
        if let Some(row) = menu
            .choice
            .get()
            .checked_sub(skip)
            .and_then(|r| u16::try_from(r).ok())
            && row < inner.height
        {
            self.selection.set(Some(Rect {
                y: inner.y + row,
                height: 1,
                ..inner
            }));
        }
    }

    /// The first lines of a write's dialog before its context is read:
    /// the action and the PR, wrapped, and who sends it.
    fn write_heading(
        &self,
        target: &WriteTarget,
        kind: WriteKind,
        room: usize,
    ) -> Vec<Line<'static>> {
        let verb = kind.verb();
        let mut chars = verb.chars();
        let verb: String = chars
            .next()
            .map(|c| c.to_uppercase().chain(chars).collect())
            .unwrap_or_default();
        let mut lines: Vec<Line<'static>> =
            wrap(&clean(&format!("{verb} {}", target.pr_ref)), room)
                .into_iter()
                .map(|part| Line::styled(format!(" {part}"), self.theme.body))
                .collect();
        if let Some(account) = &self.account {
            lines.extend(self.as_rows(account, room));
        }
        lines.extend(self.thread_lines(target, room));
        lines
    }

    /// The thread a thread write acts on, by file and line (NEX-200):
    /// "a thread" alone does not say which. Its ID when no view shows it.
    fn thread_lines(&self, target: &WriteTarget, room: usize) -> Vec<Line<'static>> {
        let Some(id) = target.thread.as_deref() else {
            return Vec::new();
        };
        let words = self
            .stack
            .iter()
            .rev()
            .find_map(|v| v.thread_place(&target.pr, id))
            .map_or_else(
                || format!("thread {}", clean(id)),
                |p| format!("thread at {p}"),
            );
        wrap(&words, room)
            .into_iter()
            .map(|part| Line::raw(format!(" {part}")))
            .collect()
    }

    /// The `?` overlay over the view: a filter line, then the view's keys
    /// and the global ones, grouped.
    fn render_help(&self, frame: &mut Frame, area: Rect, help: &Filter) {
        let t = &self.theme;
        let rows = self.help_rows(help.query());
        let mut lines: Vec<(Line<'static>, Option<usize>)> = Vec::new();
        let mut group = None;
        let legend = symbols(t);
        for (n, row) in rows.iter().enumerate() {
            let (name, hint, label, style) = match row {
                Row::View(i) => {
                    let e = &self.top().keymap()[*i];
                    let name = format!("{} · {}", self.top().name(), e.group.name());
                    (name, e.hint.to_owned(), e.label, t.key)
                }
                Row::Global(i) => (
                    "Everywhere".to_owned(),
                    GLOBAL[*i].hint.to_owned(),
                    self.global_label(*i),
                    t.key,
                ),
                Row::Symbol(i) => (
                    if legend[*i].0 == BOT_MARK && self.top().has_authors() {
                        format!("{} · Symbols", self.top().name())
                    } else {
                        "Symbols".to_owned()
                    },
                    legend[*i].0.clone(),
                    legend[*i].1,
                    t.body,
                ),
            };
            // Heads as the palette's: muted capitals (NEX-257).
            if group.as_deref() != Some(name.as_str()) {
                if group.is_some() {
                    lines.push((Line::raw(""), None));
                }
                lines.push((
                    Line::styled(format!(" {}", name.to_uppercase()), t.head()),
                    None,
                ));
                group = Some(name);
            }
            let line = Line::from(vec![
                Span::styled(format!("   {hint:<10}"), style),
                Span::raw(format!(" {label}")),
            ]);
            lines.push((line, Some(n)));
        }
        let look = Look {
            title: "keys",
            keys: &[
                ("type", "to filter"),
                ("enter", "run"),
                ("esc", "clear, then close"),
            ],
            prefix: " ? ",
            max_width: 60,
            max_rows: usize::MAX,
            empty: " Nothing matches.",
            column: 58,
        };
        help.render(frame, area, t, &look, lines);
    }

    /// The header is one line until the user asks for the grid of keys
    /// (Ctrl-E, NEX-253, NEX-450), which needs a large terminal.
    fn large_header(&self, area: Rect) -> bool {
        self.large_header && area.width >= LARGE_HEADER.0 && area.height >= LARGE_HEADER.1
    }

    /// The header's top line (NEX-55, NEX-157, NEX-253): `gic`, the
    /// account when wide, where the user is, and at the right end the
    /// view's freshness. The keys are in the grid or the footer.
    ///
    /// The freshness sits in a room of fixed width for its usual words, so
    /// a change between them never moves the breadcrumb (NEX-231). A
    /// message takes the breadcrumb's room until the next key; a long one
    /// takes all of it. The red branches' badge sits beside the freshness,
    /// in what those leave (NEX-292): it gives way first.
    fn render_header(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, large: bool) {
        let wide = area.width >= WIDE_HEADER;
        let top = self.top();
        let width = usize::from(area.width);

        let mut spans = vec![Span::styled(" gic ", self.theme.accent)];
        // `gic demo` (ADR 0038): on every screen, before anything that
        // can give way, so no width and no message hides it.
        if self.demo {
            let mark = format!("{} ", gic_core::demo::MARK);
            spans.push(Span::styled(mark, self.theme.warn));
        }
        // The freshness's room comes before the account: every view says
        // how old its data is (NEX-224).
        let line = top.status(ctx);
        let want = self.status_room(&line, area.width);
        let gic = spans.iter().map(span_width).sum::<usize>();
        let reserve = want.min(width.saturating_sub(gic));
        let status = if reserve < STATUS_MIN {
            Line::default()
        } else {
            crate::components::status::fit_line(line, reserve - 1, self.theme.icons.ellipsis)
        };
        let reserve = if line_width(&status) == 0 { 0 } else { reserve };
        // The scope (NEX-321): after `gic`, before the account and the
        // breadcrumb, so a long breadcrumb never hides it. Only the
        // freshness's room comes first.
        if let Some((text, style)) = self.scope_badge() {
            let free = width.saturating_sub(gic + reserve + 2);
            let ell = self.theme.icons.ellipsis;
            let text = if crate::components::text::width(&text) < free {
                Some(text)
            } else {
                (free > 8).then(|| fit(&text, free - 1, ell))
            };
            if let Some(text) = text {
                spans.push(Span::styled("· ", self.theme.muted));
                spans.push(Span::styled(text, style));
                spans.push(Span::raw(" "));
            }
        }
        let gic = spans.iter().map(span_width).sum::<usize>();
        // On a place, all the places stand where the breadcrumb does: a
        // new user sees what there is, and the key to it. A message takes
        // their room, as it takes the breadcrumb's.
        let places = self.places_on();
        // After an account switch the header always says so. The large
        // header has it in its context block. Narrow, it takes the cells
        // the freshness's words leave: the previous account goes first,
        // then the login is cut. The host stays whole: the same login on
        // two hosts must not look the same (review of #453). The only
        // account leaves its room to the places (`names_account`).
        if let Some(account) = &self.account
            && ((wide && !large && (places.is_none() || self.names_account()))
                || self.previous_account.is_some())
        {
            let shown = match line_width(&status) {
                0 => 0,
                w => w + 1,
            };
            let free = width.saturating_sub(gic + shown);
            let now = format!("· {account} ");
            let was = self
                .previous_account
                .as_ref()
                .map(|p| format!("(was {p}) "));
            let cells = crate::components::text::width;
            let ell = self.theme.icons.ellipsis;
            if cells(&now) + was.as_deref().map_or(0, cells) <= free {
                spans.push(Span::styled(now, self.theme.muted));
                spans.extend(was.map(|w| Span::styled(w, self.theme.warn)));
            } else if cells(&now) <= free {
                spans.push(Span::styled(now, self.theme.muted));
            } else if free > 6 {
                let room = free - 3;
                let cut = match account.rsplit_once('@') {
                    // At least two cells of the login and its ellipsis.
                    Some((login, host)) if cells(host) + 3 <= room => {
                        format!("{}@{host}", fit(login, room - cells(host) - 1, ell))
                    }
                    _ => fit_middle(account, room, ell),
                };
                spans.push(Span::styled(format!("· {cut} "), self.theme.muted));
            }
        }
        let used = spans.iter().map(span_width).sum::<usize>();
        let room = width.saturating_sub(used).saturating_sub(reserve);
        // Where the user is, once a view is open on top of the list. A
        // top-level view starts the breadcrumb: it does not depend on the
        // list's section (NEX-158). So does a PR the section does not
        // list, which the bar opened: the PR did not come from there
        // (NEX-349).
        // Over the start view, the place that lies on it starts it.
        let top_level = |i: &usize| self.stack.get(*i).is_some_and(|v| v.top_level());
        let first = (1..=self.base()).rev().find(top_level).unwrap_or_else(|| {
            usize::from(self.stack.get(1).is_some_and(|v| {
                v.chosen_pr()
                    .is_some_and(|p| !self.stack[0].lists_pr(&p.id))
            }))
        });
        let steps: Vec<Crumb> = if self.stack.len() > 1 {
            self.stack[first..]
                .iter()
                .filter_map(|v| v.crumb())
                .collect()
        } else {
            Vec::new()
        };
        // The breadcrumb's forms, longest first (NEX-282, founder
        // 2026-11-03): wide every step, then fewer whole steps from the
        // start, an ellipsis in place of those left out (NEX-349: never a
        // cut word); narrow the last two; then the last step alone. Each
        // form says the PR's number at its first step that shows the PR,
        // so dropping steps never loses it.
        let ell = self.theme.icons.ellipsis;
        let joined = |from: usize| {
            let sep = format!(" {} ", self.theme.icons.crumb);
            let words = Crumb::words(&steps[from.min(steps.len())..]).join(&sep);
            Some(if from > 0 && wide && !words.is_empty() {
                format!("{ell}{sep}{words}")
            } else {
                words
            })
            .filter(|c| !c.is_empty())
        };
        let last = steps.len().saturating_sub(1);
        let mut forms: Vec<Option<String>> = if wide {
            (0..last).map(joined).collect()
        } else {
            vec![joined(steps.len().saturating_sub(2))]
        };
        forms.push(joined(last));
        let cut = |i: usize| wide && i + 1 == forms.len();
        // A form shows whole, or not at all. Wide, the last step alone may
        // be cut in the middle to `free`; one cut to a letter or two tells
        // nothing and is left out.
        let crumb_in = |c: &str, free: usize, may_cut: bool| {
            let text = fit_middle(c, free.saturating_sub(3), ell);
            let kept = text
                .chars()
                .count()
                .saturating_sub(if text == c { 0 } else { 1 });
            (text == c || (may_cut && kept >= 3))
                .then(|| Span::styled(format!("· {text} "), self.theme.body))
        };
        match self.message() {
            Some(m) => {
                let need = span_width(&m.span(ctx, width));
                // The whole breadcrumb, its last part, or none: the first
                // that leaves the message its room (NEX-231).
                let crumb = forms
                    .iter()
                    .enumerate()
                    .filter_map(|(i, c)| crumb_in(c.as_deref()?, room, cut(i)))
                    .find(|c| span_width(c) + need < room);
                // The places stay when the message fits beside them.
                let bar = places
                    .map(|bar| self.place_spans(bar))
                    .filter(|bar| bar.iter().map(span_width).sum::<usize>() + need < room);
                let said: Vec<Span> = bar.unwrap_or_else(|| crumb.into_iter().collect());
                let shown = said.iter().map(span_width).sum::<usize>();
                let free = room.saturating_sub(shown + 1);
                spans.extend(said);
                spans.push(Span::raw(" "));
                let mut span = m.span(ctx, free);
                // A write or a copy went through: a short accent tint
                // (NEX-255).
                if m.tone == Tone::Success
                    && let Some(colour) = self.message.as_ref().and_then(|(_, _, said)| {
                        crate::fx::confirm(*said, self.now_ms, None, &self.theme).colour
                    })
                {
                    span = span.patch_style(ratatui::style::Style::new().bg(colour));
                }
                spans.push(span);
            }
            None if let Some(bar) = places => spans.extend(self.place_spans(bar)),
            // The first form that fits.
            None => spans.extend(
                forms
                    .iter()
                    .enumerate()
                    .find_map(|(i, c)| crumb_in(c.as_deref()?, room, cut(i))),
            ),
        }
        let taken = spans.iter().map(span_width).sum::<usize>();
        frame.render_widget(crate::components::text::Row(Line::from(spans)), area);
        // Right-aligned, one cell from the edge.
        let w = line_width(&status);
        if w > 0 && w < width {
            let at = Rect {
                x: area.x + area.width - (w + 1) as u16,
                width: w as u16,
                ..area
            };
            frame.render_widget(Clear, at);
            frame.render_widget(crate::components::text::Row(status), at);
        }
        // What it names follows the freshness's room, not its words:
        // `updating` moves the badge, and it says the same. The short form
        // takes what is free now, so a long breadcrumb does not hide it.
        let joint = Span::styled(if w > 0 { " ·" } else { "" }, self.theme.muted);
        let beside = taken + span_width(&joint) + 1;
        let whole = width.saturating_sub(beside + reserve.max(1));
        let short = width.saturating_sub(beside + w + 1);
        let badge = self.red_badge.as_ref();
        // A badge with no room now does not pulse later.
        let starts = self.pulse_waits.take();
        // The cells the badge takes, at the right end.
        let mut badged = 0;
        if let Some(mut badge) = badge.and_then(|b| b.span(ctx, whole, short)) {
            if starts {
                self.pulse_ms.set(Some(self.now_ms));
            }
            let pulse = self.pulse_ms.get();
            if let Some(colour) =
                pulse.and_then(|at| crate::fx::pulse(at, self.now_ms, &self.theme).colour)
            {
                // The body colour: alert's does not read on its own tint.
                let body = ratatui::style::Color::Reset;
                badge = badge.patch_style(ratatui::style::Style::new().fg(body).bg(colour));
            }
            let line = Line::from(vec![badge, joint.clone()]);
            let n = line_width(&line);
            let at = Rect {
                x: area.x + area.width - (w + n + 1) as u16,
                width: n as u16,
                ..area
            };
            frame.render_widget(Clear, at);
            frame.render_widget(crate::components::text::Row(line), at);
            badged = n;
        }
        // What is off track (#670) stands before the badge, in what it
        // leaves: whole, with the age of old facts, or not at all. As the
        // badge's, its room does not depend on the freshness's words. A
        // badge that found no room has the first claim on it: then none.
        let hidden = badge.is_some() && badged == 0;
        if let Some((text, old)) = self.off_track_words().filter(|_| !hidden) {
            // Old as the badge's: `warn`, with `alert`'s bold.
            let style = if old {
                self.theme.warn.add_modifier(self.theme.alert.add_modifier)
            } else {
                self.theme.alert
            };
            let joint = match badged {
                0 => joint,
                _ => Span::styled(" ·", self.theme.muted),
            };
            let gap = usize::from(badged > 0);
            let mut line = Line::default();
            let key = self.off_track_key();
            if !key.is_empty() {
                line.push_span(self.top_line_key(key));
                line.push_span(" ");
            }
            line.push_span(Span::styled(text, style));
            line.push_span(joint);
            let n = line_width(&line) + gap;
            if taken + 1 + n + badged + reserve.max(w + 1) <= width {
                let at = Rect {
                    x: area.x + area.width - (w + badged + n + 1) as u16,
                    width: n as u16,
                    ..area
                };
                frame.render_widget(Clear, at);
                frame.render_widget(crate::components::text::Row(line), at);
            }
        }
    }

    /// The key table of the view on top, also keys in the help only: the
    /// contract test compares the views' letters (NEX-441).
    pub fn keymap(&self) -> &'static [Entry] {
        self.top().keymap()
    }

    /// The keys `?` offers now, of the view and of every view, in its
    /// order, as `hints` gives the footer's. Public for the contract
    /// test: each key offered does something (review of #843).
    pub fn help_keys(&self) -> Vec<&'static Entry> {
        (self.help_rows("").into_iter())
            .filter_map(|row| match row {
                Row::View(i) => Some(&self.top().keymap()[i]),
                Row::Global(i) if i == FOLLOW => Some(self.follow_entry()),
                Row::Global(i) => Some(&GLOBAL[i]),
                Row::Symbol(_) => None,
            })
            .collect()
    }

    /// The keys the header offers now (NEX-253), in order: the view's
    /// mode keys (priority 0: clear a filter, leave an input), then the
    /// other keys by priority, then back, quit and help: the footer
    /// always shows those (NEX-44, NEX-73), help last; so does the large
    /// header's grid (NEX-293).
    /// Above the list `q` goes back, so only `esc back` shows (NEX-278).
    /// The bar, a write dialog, the copy menu and the help show their own
    /// keys: then none. While the user types, letter keys go to the input: not
    /// offered. Public for the grid's tests.
    pub fn hints(&self) -> Vec<(&'static Entry, Hint)> {
        if self.bar.is_some()
            || self.dialog_open()
            || self.copy.is_some()
            || self.theme_picker.is_some()
            || self.scope_picker.is_some()
            || self.goto.is_some()
            || self.help.is_some()
        {
            return Vec::new();
        }
        let top = self.top();
        let typing = self.typing();
        // The input's own keys while the user types (NEX-259, founder
        // 2026-11-02); `? all keys` comes back when typing ends.
        if let Some(keys) = top.typing_hints().filter(|_| typing) {
            return keys.iter().map(|e| (e, Hint::Plain)).collect();
        }
        let mut mode = Vec::new();
        let mut main = Vec::new();
        for (i, e) in top.keymap().iter().enumerate() {
            if e.priority == HELP_ONLY || (typing && has_letter(e)) {
                continue;
            }
            // A key the row under the cursor cannot use keeps its cell,
            // blank (NEX-280); one the view cannot use drops out.
            let hint = if keys::available(top, i) {
                Hint::Plain
            } else if keys::reserved(top, i) {
                Hint::Blank
            } else {
                continue;
            };
            if e.priority == 0 && hint == Hint::Plain {
                mode.push((e, Hint::Mode));
            } else if e.priority == 0 {
                mode.push((e, hint));
            } else {
                main.push((e, hint));
            }
        }
        let mut pinned = Vec::new();
        let places = self.places_on();
        for (i, global) in GLOBAL.iter().enumerate() {
            // The top line says these keys already.
            let said = |b: PlaceBar| {
                (PLACES.iter().zip(b.shown)).any(|((p, _), shown)| shown && *p == Some(i))
            };
            if places.is_some_and(said) {
                continue;
            }
            // `*` says what it will do, once that is known (NEX-438).
            let e = if i == FOLLOW {
                self.follow_entry()
            } else if i == BACK && self.at_start() {
                &TO_THE_LIST
            } else {
                global
            };
            // `.` on a row that leads nowhere keeps its cell while the
            // verbs keep theirs (NEX-280): the keys after it do not move.
            if i == GOTO
                && !typing
                && !self.global_available(i)
                && (top.row_verbs().iter()).any(|(verb, _)| keys::reserved(top, *verb))
            {
                main.push((e, Hint::Blank));
                continue;
            }
            if e.priority == HELP_ONLY
                || !self.global_available(i)
                || self.opens_the_top(i)
                || self.q_goes_back(i)
            {
                continue;
            }
            if e.priority == 0 {
                pinned.push((e, Hint::Pinned));
            } else {
                main.push((e, Hint::Plain));
            }
        }
        main.sort_by_key(|(e, _)| e.priority);
        // Back, quit (at the list), then help: help ends the line.
        pinned.sort_by_key(|(e, _)| e.hint == GLOBAL[HELP].hint);
        mode.into_iter().chain(main).chain(pinned).collect()
    }

    /// The footer of the small header (NEX-253): whole hints joined by
    /// `·` (Codex, Zellij). Never a cut hint; the help key always shows.
    fn render_footer(&self, frame: &mut Frame, area: Rect, hints: &[(&'static Entry, Hint)]) {
        let t = &self.theme;
        let room = usize::from(area.width).saturating_sub(2);
        let mut spans = vec![Span::raw(" ")];
        // A blank hint keeps its cells and the separators beside it, all
        // spaces: the `·` goes between two hints next to each other that
        // both show (NEX-280).
        let mut blank_before = false;
        for (n, (i, short)) in keys::fit(hints, room).into_iter().enumerate() {
            let (e, hint) = hints[i];
            let label = if short { e.short } else { e.label };
            let blank = hint == Hint::Blank;
            if n > 0 {
                let sep = if blank || blank_before { "   " } else { " · " };
                spans.push(Span::styled(sep, t.faint));
            }
            blank_before = blank;
            if blank {
                let cells = e.hint.chars().count() + 1 + label.chars().count();
                spans.push(Span::raw(" ".repeat(cells)));
                continue;
            }
            let key = if hint == Hint::Mode { t.accent } else { t.key };
            spans.push(Span::styled(e.hint, key));
            spans.push(Span::styled(format!(" {label}"), t.muted));
        }
        frame.render_widget(crate::components::text::Row(Line::from(spans)), area);
    }

    /// The large header's grid (NEX-253, k9s): a context block, then one
    /// column per group of keys (navigate, act, view, go to) and a last
    /// column, MORE, for the keys their group has no room for (founder,
    /// 2026-11-03, NEX-293): each heading names only its own keys. A
    /// column holds up to `GRID_ROWS` keys by priority, or twice that in
    /// two sub-columns when it is wide enough. Back, quit and help always
    /// show. A key whose label does not fit takes its short label, or
    /// goes to MORE, or is left out: never cut. `?` lists every key.
    fn render_grid(
        &self,
        frame: &mut Frame,
        area: Rect,
        hints: &[(&'static Entry, Hint)],
        ctx: &Ctx<'_>,
    ) {
        let t = &self.theme;
        let width = usize::from(area.width);
        let roomy = width >= ROOMY;
        let ctx_w = if roomy {
            CONTEXT_ROOMY
        } else {
            CONTEXT_W.min(width / 4)
        };
        let mut context: Vec<Fact> = Vec::new();
        if let Some(account) = &self.account {
            context.push(Fact::new("account", account.clone()));
        }
        context.extend(self.top().facts(ctx));
        context.truncate(GRID_ROWS);
        // Each column's width: its share at 120 cells, and an equal part
        // of the cells a wider terminal adds. From `ROOMY` on, an equal
        // part of all the cells.
        let keys_w = width.saturating_sub(2 + ctx_w);
        let (base, extra) = if roomy {
            ([0; GRID_COLUMNS.len()], keys_w)
        } else {
            (
                GRID_COLUMNS,
                keys_w.saturating_sub(GRID_COLUMNS.iter().sum()),
            )
        };
        let n = GRID_COLUMNS.len();
        let cols: Vec<usize> = base
            .iter()
            .enumerate()
            .map(|(i, w)| w + extra / n + usize::from(i < extra % n))
            .collect();
        let label = |e: &Entry, key_w: usize, sub: usize| {
            [e.label, e.short]
                .into_iter()
                .find(|l| grid_fits(key_w, l, sub))
        };
        let key_w = |keys: &[usize]| {
            keys.iter()
                .map(|&i| hints[i].0.hint.chars().count())
                .max()
                .unwrap_or(0)
        };
        // A sub-column of width `sub` can take key `i`: every key there,
        // with the new one, keeps a label at their common key width.
        let fits = |part: &[usize], i: usize, sub: usize| {
            let w = key_w(part).max(key_w(&[i]));
            part.iter()
                .chain([&i])
                .all(|&k| label(hints[k].0, w, sub).is_some())
        };
        // Puts `keys` (indexes into `hints`, by priority) into
        // sub-columns of the given widths: each key in the first one
        // with a free row where it fits. Back, quit and help keep the
        // bottom rows of the last sub-column (they come last in `hints`),
        // so they sit in one place at every width. Returns the
        // sub-columns and the keys left over.
        let place = |subs: &[usize], keys: &[usize]| {
            let mut parts: Vec<Vec<usize>> = vec![Vec::new(); subs.len()];
            let pinned = keys.iter().filter(|&&i| hints[i].1 == Hint::Pinned).count();
            let last = subs.len() - 1;
            let mut over = Vec::new();
            for &i in keys {
                let pin = hints[i].1 == Hint::Pinned;
                let rows = |n: usize| {
                    if pin || n != last {
                        GRID_ROWS
                    } else {
                        GRID_ROWS.saturating_sub(pinned)
                    }
                };
                let free = |&n: &usize| parts[n].len() < rows(n) && fits(&parts[n], i, subs[n]);
                let at = if pin {
                    (0..subs.len()).rev().find(free)
                } else {
                    (0..subs.len()).find(free)
                };
                match at {
                    Some(n) => parts[n].push(i),
                    None => over.push(i),
                }
            }
            (parts, over)
        };
        // One column, or two sub-columns when the column is wide enough
        // and they show every key one column shows, and more. A key's
        // place depends only on `hints`, never on a blank: moving the
        // cursor moves no key (NEX-280).
        let arrange = |col: usize, keys: &[usize]| {
            let one = place(&[col], keys);
            if col < 2 * GRID_SUB {
                return (vec![col], one);
            }
            let subs = [col / 2, col - col / 2];
            let two = place(&subs, keys);
            let shown = |p: &(Vec<Vec<usize>>, Vec<usize>)| p.0.concat();
            let (a, b) = (shown(&one), shown(&two));
            if b.len() > a.len() && a.iter().all(|i| b.contains(i)) {
                (subs.to_vec(), two)
            } else {
                (vec![col], one)
            }
        };
        let mut placed = Vec::new();
        let mut over = Vec::new();
        for (g, col) in Group::ALL.iter().zip(&cols) {
            let keys: Vec<usize> = (0..hints.len())
                .filter(|&i| hints[i].0.group == *g)
                .collect();
            let (subs, (parts, left)) = arrange(*col, &keys);
            over.extend(left);
            placed.push((subs, parts));
        }
        // MORE takes the keys left over by priority, as `hints` orders
        // them; what does not fit there is only in `?`.
        over.sort_unstable();
        let (subs, (parts, _)) = arrange(cols[n - 1], &over);
        let more = parts.iter().any(|p| !p.is_empty());
        placed.push((subs, parts));
        // Then the key width of each sub-column, and each key's label, one
        // per row: back, quit and help on the bottom rows.
        let columns: Vec<Vec<GridSub>> = placed
            .iter()
            .map(|(subs, parts)| {
                subs.iter()
                    .zip(parts)
                    .map(|(&sub, part)| {
                        let key_w = key_w(part);
                        let keys: Vec<GridKey> = part
                            .iter()
                            .filter_map(|&i| {
                                let (e, h) = hints[i];
                                label(e, key_w, sub).map(|l| (e, h, l))
                            })
                            .collect();
                        let pins = keys.iter().filter(|k| k.1 == Hint::Pinned).count();
                        let mut rows: Vec<Option<GridKey>> = keys[..keys.len() - pins]
                            .iter()
                            .copied()
                            .map(Some)
                            .collect();
                        if pins > 0 {
                            rows.resize(GRID_ROWS.saturating_sub(pins).max(rows.len()), None);
                        }
                        rows.extend(keys[keys.len() - pins..].iter().copied().map(Some));
                        (sub, key_w, rows)
                    })
                    .collect()
            })
            .collect();
        let pad = |text: &str, w: usize| format!("{text:<w$}");
        let mut lines = vec![Line::default()];
        let mut heading = vec![Span::raw("  ")];
        heading.push(Span::styled(
            pad(if context.is_empty() { "" } else { "CONTEXT" }, ctx_w),
            t.head(),
        ));
        // No group names over empty columns (an overlay shows its keys);
        // MORE only over keys. An empty column keeps its cells, so no key
        // moves (NEX-280, NEX-394).
        if !hints.is_empty() {
            for ((g, col), (_, parts)) in Group::ALL.iter().zip(&cols).zip(&placed) {
                let name = if parts.iter().any(|p| !p.is_empty()) {
                    g.name()
                } else {
                    ""
                };
                heading.push(Span::styled(pad(name, *col), t.head()));
            }
            if more {
                heading.push(Span::styled(MORE, t.head()));
            }
        }
        lines.push(Line::from(heading));
        for row in 0..GRID_ROWS {
            let mut spans = vec![Span::raw("  ")];
            match context.get(row) {
                Some(fact) => {
                    let value_w = ctx_w.saturating_sub(FACT_LABEL_W + FACT_GAP);
                    let value = fact.fitted(value_w, t.icons.ellipsis);
                    spans.push(Span::styled(pad(fact.label, FACT_LABEL_W), t.muted));
                    spans.push(Span::styled(
                        pad(&value, ctx_w.saturating_sub(FACT_LABEL_W)),
                        if fact.warn { t.warn } else { t.body },
                    ));
                }
                None => spans.push(Span::raw(pad("", ctx_w))),
            }
            for parts in &columns {
                for (sub, key_w, keys) in parts {
                    match keys.get(row).copied().flatten() {
                        // Its cells stay, empty (NEX-280).
                        Some((_, Hint::Blank, _)) | None => spans.push(Span::raw(pad("", *sub))),
                        Some((e, hint, label)) => {
                            spans.push(Span::styled(
                                pad(e.hint, key_w + 1),
                                if hint == Hint::Mode { t.accent } else { t.key },
                            ));
                            spans.push(Span::styled(
                                pad(label, sub.saturating_sub(key_w + 1)),
                                t.muted,
                            ));
                        }
                    }
                }
            }
            lines.push(Line::from(spans));
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn top(&self) -> &dyn Component {
        self.stack
            .last()
            .expect("the root view is never popped")
            .as_ref()
    }

    fn top_mut(&mut self) -> &mut dyn Component {
        self.stack
            .last_mut()
            .expect("the root view is never popped")
            .as_mut()
    }
}

/// `path` with the home folder as `~`, as doctor shows it: a message on
/// screen need not show the user name. Windows sets USERPROFILE.
fn home_short(path: &std::path::Path) -> String {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match home.and_then(|h| path.strip_prefix(h).ok().map(std::path::Path::to_path_buf)) {
        Some(rest) => std::path::Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    /// Review of #863: the four words of `*` take one width, in the
    /// label and the short label, so the footer's keys after it do not
    /// move with the cursor (NEX-280).
    #[test]
    fn star_takes_one_width_whatever_it_says() {
        let width = |s: &str| s.chars().count();
        for e in &super::FOLLOW_AS {
            assert_eq!(
                width(e.label),
                width(super::FOLLOW_AS[1].label),
                "{:?}",
                e.label
            );
            assert_eq!(width(e.short), width(e.label), "{:?}", e.short);
        }
    }

    use super::*;
    use crossterm::event::KeyModifiers;
    use gic_core::config::IconSet;
    use gic_core::session::CopyWhat;

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::from(code));
    }

    /// An app showing one PR, and the receiving end of its commands.
    fn fixture_pr() -> gic_core::cache::PrSummary {
        use gic_proto::{Host, PrId, PrRef, PrState};
        gic_core::cache::PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "o/r".into(),
                number: 7,
            },
            title: "t".into(),
            author_login: None,
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            fetched_at_ms: 0,
            details: None,
            seen_ms: None,
        }
    }

    fn app_with_rx() -> (App, mpsc::Receiver<Command>) {
        use gic_core::cache::{PrSummary, SectionView};
        use gic_proto::{Host, PrId, PrRef, PrState};
        let (tx, rx) = mpsc::channel(8);
        let mut app = App::new(
            Theme::new(IconSet::Unicode, false),
            gic_core::session::Section::defaults(),
            tx,
        );
        let pr = PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "o/r".into(),
                number: 7,
            },
            title: "t".into(),
            author_login: None,
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            fetched_at_ms: 0,
            details: None,
            seen_ms: None,
        };
        app.update(&Update::Section(SectionView {
            key: gic_core::session::Section::review_queue().key,
            sync: None,
            prs: vec![pr],
        }));
        (app, rx)
    }

    /// Every key a test presses on every view: printable characters,
    /// Ctrl-letters and the special keys.
    fn candidates() -> Vec<KeyEvent> {
        let mut keys: Vec<KeyEvent> = (0x20u8..0x7f)
            .map(|b| KeyEvent::from(KeyCode::Char(b as char)))
            .collect();
        keys.extend(('a'..='z').map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)));
        keys.extend(
            [
                KeyCode::Enter,
                KeyCode::Esc,
                KeyCode::Tab,
                KeyCode::BackTab,
                KeyCode::Up,
                KeyCode::Down,
                KeyCode::Left,
                KeyCode::Right,
                KeyCode::Home,
                KeyCode::End,
                KeyCode::PageUp,
                KeyCode::PageDown,
                KeyCode::Backspace,
                KeyCode::Delete,
                KeyCode::F(1),
            ]
            .map(KeyEvent::from),
        );
        // Cmd with the kitty protocol: text inputs take them (NEX-153).
        keys.extend(
            [
                KeyCode::Backspace,
                KeyCode::Delete,
                KeyCode::Left,
                KeyCode::Right,
            ]
            .map(|code| KeyEvent::new(code, KeyModifiers::SUPER)),
        );
        keys
    }

    /// The views in their key-relevant states.
    type Make = Box<dyn Fn() -> Box<dyn Component>>;

    fn views() -> Vec<(&'static str, Make)> {
        fn list(sections: Vec<Section>, filtered: bool) -> Make {
            Box::new(move || {
                let mut view = PrListView::new(sections.clone());
                view.update(&Update::Section(gic_core::cache::SectionView {
                    key: Section::review_queue().key,
                    sync: None,
                    prs: vec![fixture_pr()],
                }));
                if filtered {
                    view.handle_key(KeyEvent::from(KeyCode::Char('/')));
                    view.handle_key(KeyEvent::from(KeyCode::Char('t')));
                    view.handle_key(KeyEvent::from(KeyCode::Enter));
                }
                Box::new(view)
            })
        }
        vec![
            ("list, four sections", list(Section::defaults(), false)),
            (
                "list, one section",
                list(vec![Section::review_queue()], false),
            ),
            ("list, filtered", list(Section::defaults(), true)),
            (
                "pr view",
                Box::new(|| Box::new(PrDetailView::new(fixture_pr())) as Box<dyn Component>),
            ),
            // NEX-73: the other views with tables.
            (
                "diff, empty",
                Box::new(|| Box::new(diff_view(false)) as Box<dyn Component>),
            ),
            (
                "diff, loaded",
                Box::new(|| Box::new(diff_view(true)) as Box<dyn Component>),
            ),
            // NEX-298: the pane has its own table.
            (
                "diff, files pane",
                Box::new(|| {
                    let mut view = diff_view(true);
                    view.handle_key(KeyEvent::from(KeyCode::Tab));
                    Box::new(view) as Box<dyn Component>
                }),
            ),
            (
                "runs, empty",
                Box::new(|| {
                    Box::new(crate::components::runs::RunsView::new(
                        "org/repo".into(),
                        "a".repeat(40),
                        "Fix".into(),
                        jiff::tz::TimeZone::UTC,
                    )) as Box<dyn Component>
                }),
            ),
            (
                "landed, loaded",
                Box::new(|| Box::new(landed_view()) as Box<dyn Component>),
            ),
            // NEX-422.
            (
                "issues, empty",
                Box::new(|| {
                    Box::new(crate::components::issues::IssuesView::new(Vec::new()))
                        as Box<dyn Component>
                }),
            ),
            // NEX-33.
            (
                "tree, empty",
                Box::new(|| {
                    Box::new(crate::components::xray::XrayView::new(fixture_pr(), None))
                        as Box<dyn Component>
                }),
            ),
            (
                "tree, loaded",
                Box::new(|| {
                    let pr = fixture_pr();
                    let mut view = crate::components::xray::XrayView::new(pr.clone(), None);
                    let commit = gic_core::xray::Commit {
                        oid: "a".repeat(40),
                        headline: "Fix".into(),
                        author_name: None,
                        author_login: None,
                        authored_at_ms: None,
                        committed_at_ms: 1,
                        additions: 1,
                        deletions: 1,
                        changed_files: None,
                        facts: None,
                    };
                    view.update(&Update::Xray {
                        id: pr.id,
                        stored: std::sync::Arc::new(gic_core::xray::Stored {
                            left: Default::default(),
                            steps: Default::default(),
                            commits: Some(gic_core::xray::CommitList {
                                head_oid: "a".repeat(40),
                                commits: vec![commit],
                                total: 1,
                                fetched_at_ms: 1,
                                versions: None,
                            }),
                            files: Default::default(),
                            versions: None,
                        }),
                        reading: false,
                        files_of: None,
                    });
                    Box::new(view) as Box<dyn Component>
                }),
            ),
            (
                "ci, loading",
                Box::new(|| Box::new(ci_view(false)) as Box<dyn Component>),
            ),
            (
                "ci, loaded",
                Box::new(|| Box::new(ci_view(true)) as Box<dyn Component>),
            ),
            (
                "search, loaded",
                Box::new(|| {
                    let mut view = crate::components::search::SearchView::new(
                        "token",
                        jiff::tz::TimeZone::UTC,
                        Default::default(),
                    );
                    let _ = view.reopen();
                    view.update(&Update::Searched {
                        seq: 1,
                        found: std::sync::Arc::new(gic_core::search::Found {
                            hits: vec![gic_core::search::Hit {
                                read_at_ms: fixture_pr().fetched_at_ms,
                                pr: fixture_pr(),
                                field: Some(gic_core::search::Field::Title),
                                snippet: gic_core::search::Snippet::default(),
                                words: true,
                                by: None,
                                oid: None,
                            }],
                            total: 1,
                            commits: vec![gic_core::search::CommitHit {
                                pr_author_association: None,
                                repo: "o/r".into(),
                                oid: "a".repeat(40),
                                headline: "Fix the token".into(),
                                snippet: gic_core::search::Snippet::default(),
                                pr: gic_core::landed::PrLink::Pr(1),
                                author: None,
                                pr_author: None,
                                landed_at_ms: 1,
                                words: true,
                            }],
                            commits_total: 1,
                            ..Default::default()
                        }),
                    });
                    view.handle_key(KeyEvent::from(KeyCode::Esc));
                    Box::new(view) as Box<dyn Component>
                }),
            ),
            (
                "next, loaded",
                Box::new(|| {
                    let mut view = crate::components::next::NextView::new();
                    view.update(&Update::Next {
                        shown: std::sync::Arc::new(gic_core::next::Shown {
                            queue: gic_core::next::NextQueue {
                                rows: vec![gic_core::next::NextRow {
                                    gates: Vec::new(),
                                    pr: fixture_pr(),
                                    reasons: vec![gic_core::next::Reason::ReviewRequested],
                                    facts_at_ms: None,
                                    not_seen_since_ms: None,
                                    looked: None,
                                    stale: false,
                                    reply_mark: None,
                                    ask_mark: None,
                                    unsent_mark: None,
                                    off_mark: None,
                                    move_since_ms: None,
                                    standing: None,
                                    approvals: Default::default(),
                                }],
                                unknown: gic_core::next::Unknown::default(),
                                sources: vec![],
                                ..Default::default()
                            },
                            snoozed: vec![],
                            ..Default::default()
                        }),
                        syncing: false,
                        problem: None,
                    });
                    Box::new(view) as Box<dyn Component>
                }),
            ),
            (
                "ci board, reading",
                Box::new(|| {
                    Box::new(crate::components::ci_board::CiBoardView::new(
                        jiff::tz::TimeZone::UTC,
                    )) as Box<dyn Component>
                }),
            ),
            (
                "ci board, loaded",
                Box::new(|| {
                    let mut view =
                        crate::components::ci_board::CiBoardView::new(jiff::tz::TimeZone::UTC);
                    view.update(&Update::CiBoard(std::sync::Arc::new(
                        gic_core::ci::CiBoard {
                            mine: vec![gic_core::ci::BoardRow {
                                pr: fixture_pr(),
                                ci: gic_proto::CiState::Failure,
                                detail: None,
                            }],
                            mine_total: 1,
                            ..Default::default()
                        },
                    )));
                    Box::new(view) as Box<dyn Component>
                }),
            ),
            (
                "log, reading",
                Box::new(|| Box::new(log_view(false)) as Box<dyn Component>),
            ),
            (
                "log, loaded",
                Box::new(|| Box::new(log_view(true)) as Box<dyn Component>),
            ),
            (
                "doctor, running",
                Box::new(|| {
                    Box::new(crate::components::doctor::DoctorView::new(
                        grammar::DoctorArgs {
                            online: false,
                            full: false,
                            verify: false,
                        },
                    )) as Box<dyn Component>
                }),
            ),
            (
                "doctor, loaded",
                Box::new(|| {
                    let args = grammar::DoctorArgs {
                        online: false,
                        full: false,
                        verify: false,
                    };
                    let mut view = crate::components::doctor::DoctorView::new(args.clone());
                    view.update(&Update::Doctor(std::sync::Arc::new(
                        gic_core::doctor::Shown {
                            args,
                            report: doctor_report(),
                            text: "gic 0\n\nChecks\n  ok    gh CLI: gh 2".into(),
                        },
                    )));
                    Box::new(view) as Box<dyn Component>
                }),
            ),
            (
                "activity, empty",
                Box::new(|| {
                    Box::new(crate::components::activity::ActivityView::new(
                        gic_core::events::Filter {
                            limit: gic_core::events::FEED_LIMIT,
                            repo: None,
                            actor: None,
                            kinds: Vec::new(),
                            since: gic_core::events::Since::Ago(gic_core::events::DEFAULT_SINCE),
                        },
                        jiff::tz::TimeZone::UTC,
                    )) as Box<dyn Component>
                }),
            ),
        ]
    }

    fn doctor_report() -> gic_core::doctor::Report {
        let mut report = gic_core::doctor::Report {
            version: "0",
            os: "linux",
            arch: "x86_64",
            paths: gic_core::doctor::Paths::new(
                std::path::Path::new("/c"),
                std::path::Path::new("/k"),
                std::path::Path::new("/s"),
            ),
            config: gic_core::doctor::ConfigState::default(),
            selected_account: None,
            gh_host: None,
            last_account: None,
            gh: gic_core::doctor::Gh::default(),
            hosts: Vec::new(),
            accounts: Vec::new(),
            sections: Vec::new(),
            last_run: None,
            online: false,
            checks: Vec::new(),
            ok: false,
            checked_at_ms: 0,
        };
        gic_core::doctor::evaluate(&mut report, 0);
        report
    }

    fn diff_view(loaded: bool) -> crate::components::diff::DiffView {
        use gic_core::diff::{FileDiff, FileStatus, PrDiff};
        let pr = fixture_pr();
        let mut view =
            crate::components::diff::DiffView::new(pr.clone(), &[], std::sync::Arc::default());
        if loaded {
            view.update(&Update::Diff {
                id: pr.id,
                diff: std::sync::Arc::new(gic_core::diff::rows::DiffRows::new(PrDiff {
                    head_oid: "a".repeat(40),
                    base_oid: "b".repeat(40),
                    base_ref: None,
                    files: ["a.rs", "b.rs"]
                        .iter()
                        .map(|p| FileDiff {
                            path: (*p).into(),
                            previous_path: None,
                            status: FileStatus::Modified,
                            additions: 1,
                            deletions: 1,
                            patch: Some("@@ -1,2 +1,2 @@\n x\n-y\n+z".into()),
                            blob_oid: None,
                        })
                        .collect(),
                    files_total: 2,
                    fetched_at_ms: 0,
                    blob_oids_known: true,
                })),
                current: true,
            });
        }
        view
    }

    fn ci_view(loaded: bool) -> crate::components::ci::CiView {
        use gic_core::cache::{CheckKind, CheckRecord, PrDetailView as Detail, PrView};
        let pr = fixture_pr();
        let mut view = crate::components::ci::CiView::new(pr.clone(), jiff::tz::TimeZone::UTC);
        if loaded {
            let check = |n: u64, name: &str, conclusion: Option<&str>| CheckRecord {
                app_id: None,
                is_required: None,
                key: format!("run:{n}"),
                kind: CheckKind::Run,
                name: name.into(),
                workflow: Some("CI".into()),
                event: Some("pull_request".into()),
                status: Some(
                    if conclusion.is_some() {
                        "COMPLETED"
                    } else {
                        "QUEUED"
                    }
                    .into(),
                ),
                conclusion: conclusion.map(str::to_owned),
                started_at_ms: Some(1),
                completed_at_ms: conclusion.map(|_| 2),
                url: None,
                attempt: None,
                description: None,
            };
            view.update(&Update::Pr(Box::new(PrView {
                drift: None,
                standing: None,
                summary: pr,
                body: String::new(),
                code: Default::default(),
                doc: std::sync::Arc::new(gic_core::markdown::Doc::parse("")),
                node_id: "PR_1".into(),
                since_review: None,
                landing: None,
                detail: Some(Detail {
                    pending_review: None,
                    asks: None,
                    base_oid: None,
                    ci_state: None,
                    life: None,
                    stack_layers: None,
                    fetched_at_ms: 1,
                    pr_updated_at_ms: None,
                    checks_at_ms: 1,
                    head_sha: None,
                    checks: vec![check(1, "build", Some("FAILURE")), check(2, "test", None)],
                    checks_total: 2,
                    check_medians: Vec::new(),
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
                    opinions: None,
                    conversation: None,
                }),
                files: None,
                overlap: None,
                checked: None,
                main_ci_time: None,
                review_wait: None,
            })));
        }
        view
    }

    fn log_view(loaded: bool) -> crate::components::log::LogView {
        use gic_core::cache::{CheckKind, CheckRecord};
        let check = CheckRecord {
            app_id: None,
            is_required: None,
            key: "run:7".into(),
            kind: CheckKind::Run,
            name: "test".into(),
            workflow: Some("CI".into()),
            event: None,
            status: Some("COMPLETED".into()),
            conclusion: Some("FAILURE".into()),
            started_at_ms: None,
            completed_at_ms: None,
            url: None,
            attempt: None,
            description: None,
        };
        let mut view = crate::components::log::LogView::new(
            "o/r".into(),
            1,
            7,
            check,
            jiff::tz::TimeZone::UTC,
        );
        if loaded {
            let text = "a\n##[error]b\nc\n";
            view.update(&Update::JobLog {
                job_id: 7,
                log: std::sync::Arc::new(gic_core::ci_log::LogRows::new(&gic_core::ci::JobLog {
                    bytes: text.as_bytes().to_vec(),
                    total: text.len() as u64,
                    start: 0,
                })),
            });
        }
        view
    }

    fn landed_view() -> crate::components::landed::LandedView {
        use gic_core::landed::{Ci, Feed, LandedRow, PrLink, Release};
        let mut view = crate::components::landed::LandedView::new(
            gic_core::landed::Filter {
                limit: gic_core::landed::FEED_LIMIT,
                repo: None,
                since: gic_core::events::Since::Ago(gic_core::landed::DEFAULT_SINCE),
            },
            jiff::tz::TimeZone::UTC,
        );
        let row = |oid: char, pr: PrLink| LandedRow {
            closes: Vec::new(),
            followed: None,
            reverted_at_ms: None,
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            seq: None,
            rewritten: false,
            released_after_ms: None,
            fetched_at_ms: 0,
            repo: "o/r".into(),
            oid: oid.to_string().repeat(40),
            headline: "h".into(),
            author_login: None,
            landed_at_ms: 1,
            kind: "push".into(),
            actor_login: None,
            position: 0,
            pr,
            ci: Ci::Pass,
            failed: vec![],
            release: Release::Unknown,
            red: vec![],
            reverts: gic_core::landed::RevertLink::None,
            reverts_also: Vec::new(),
            reverted_by: gic_core::landed::RevertLink::None,
            revert: gic_core::landed::RevertState::None,
            retention: gic_core::ci::Retention::default(),
            pr_facts: None,
            size: None,
            ci_on: None,
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec![],
            retry_not_known: false,
            timing: Default::default(),
            failed_checks: Vec::new(),
            stable: None,
        };
        view.update(&Update::Landed(Box::new(Feed {
            rows: vec![row('a', PrLink::Pr(1)), row('b', PrLink::None)],
            total: 2,
            ..Feed::default()
        })));
        view
    }

    /// NEX-44: no key does anything that is not in the view's table, and
    /// every entry that is available does something. So the help and the
    /// hints, built from the tables, list exactly the keys that work; a
    /// key that only says why it cannot act is in the table too, but not
    /// offered (NEX-280).
    #[test]
    fn keys_work_only_through_the_registry() {
        for (name, make) in views() {
            for key in candidates() {
                let mut view = make();
                // What the table says before the key changes the view.
                let listed = keys::find(view.keymap(), &key).filter(|i| keys::runs(&*view, *i));
                let did = !matches!(view.handle_key(key), Action::None);
                assert_eq!(did, listed.is_some(), "{name}: {key:?}");
            }
        }
    }

    /// NEX-253: every key the header can offer has a short label that is
    /// no longer than its label and fits a narrow grid column.
    #[test]
    fn every_hint_has_a_short_label() {
        let filter_line = crate::components::filter_line::TYPING_NEW
            .iter()
            .chain(&crate::components::filter_line::TYPING_REFINE)
            .copied();
        let entries = views()
            .into_iter()
            .flat_map(|(_, make)| make().keymap().to_vec())
            .chain(GLOBAL.iter().copied())
            .chain([keys::COPY])
            .chain(filter_line);
        for e in entries {
            let (label, short) = (e.label.chars().count(), e.short.chars().count());
            assert!(short > 0 && short <= label, "{}: {:?}", e.hint, e.short);
            assert!(short <= 14, "{}: {:?}", e.hint, e.short);
            // NEX-293: alone in its group's column at 120 cells, the
            // key keeps its short label; else it drops out of the grid.
            let group = keys::Group::ALL.iter().position(|g| *g == e.group);
            let col = GRID_COLUMNS[group.expect("a group")];
            assert!(
                e.priority == HELP_ONLY || grid_fits(e.hint.chars().count(), e.short, col),
                "{} {:?} does not fit {col} cells",
                e.hint,
                e.short
            );
        }
        // A fact's label fits the context block's label room.
        let theme = Theme::new(IconSet::Unicode, false);
        let links = crate::components::Links::default();
        let selection = std::cell::Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        for (name, make) in views() {
            for f in make().facts(&ctx) {
                assert!(f.label.chars().count() <= 8, "{name}: {}", f.label);
            }
        }
    }

    fn app() -> App {
        app_with_rx().0
    }

    /// NEX-438: `*` sends the row's change; the session decides what it
    /// does, and the header says what it did (`FollowChanged`). Before the
    /// session said what is followed, `*` does nothing; while the follow
    /// file cannot be read, it is refused and says why (review of #857, 3).
    #[test]
    fn star_sends_the_change_and_says_what_the_session_did() {
        use gic_core::followed::FollowedView;
        use gic_core::follows::{How, Key};
        let (mut app, mut rx) = app_with_rx();
        let id = gic_proto::PrId {
            host: gic_proto::Host::github_com(),
            repo_db_id: 1,
            number: 7,
        };
        let drain = |rx: &mut mpsc::Receiver<Command>| -> Vec<Command> {
            std::iter::from_fn(|| rx.try_recv().ok()).collect()
        };
        let follows = |sent: &[Command]| sent.iter().any(|c| matches!(c, Command::Follow { .. }));
        drain(&mut rx);
        press(&mut app, KeyCode::Char('*'));
        assert!(!follows(&drain(&mut rx)), "not known yet");
        let view = |problem: Option<&str>| FollowedView {
            rows: Vec::new(),
            read_at_ms: Some(0),
            held_out: Some(0),
            problem: problem.map(str::to_owned),
        };
        app.update(&Update::Followed(std::sync::Arc::new(view(Some(
            "cannot read the follow file",
        )))));
        drain(&mut rx);
        press(&mut app, KeyCode::Char('*'));
        assert!(!follows(&drain(&mut rx)), "refused while it cannot be read");
        let said = app.message().map(|m| m.text.clone()).unwrap_or_default();
        assert!(said.contains("cannot read the follow file"), "{said}");
        app.update(&Update::Followed(std::sync::Arc::new(view(None))));
        drain(&mut rx);
        press(&mut app, KeyCode::Char('*'));
        let want = Command::Follow {
            key: Key::Pr(id.clone()),
        };
        assert!(drain(&mut rx).contains(&want));
        let cases = [
            (Some(How::Follow), false, "#7 followed"),
            (None, false, "#7 no longer followed"),
            (Some(How::Mute), true, "#7 muted"),
            (None, true, "#7 followed again"),
        ];
        for (how, mine, said) in cases {
            let key = Key::Pr(id.clone());
            app.update(&Update::FollowChanged { key, how, mine });
            assert_eq!(app.message().map(|m| m.text.as_str()), Some(said));
        }
    }

    /// #865: `*`'s label says what core will do, by core's rule for mine:
    /// my open PR is muted; mine 30 days past its end is not in the set
    /// and is followed; a chosen one is unfollowed; mine in the set is
    /// muted or unmuted. #897: with no author, the general entry.
    #[test]
    fn star_says_what_core_does_by_its_rule_for_mine() {
        use gic_core::cache::SectionView;
        use gic_core::followed::{FollowedRow, FollowedView, What};
        use gic_core::standing::Follow;
        let label = |state: gic_proto::PrState, how: Option<Follow>, author: Option<&str>| {
            let (tx, _rx) = mpsc::channel(8);
            let mut app = App::new(
                Theme::new(IconSet::Unicode, false),
                gic_core::session::Section::defaults(),
                tx,
            );
            app.update(&Update::Account {
                label: "me@github.com".into(),
                previous: None,
            });
            let mut pr = fixture_pr();
            pr.author_login = author.map(str::to_owned);
            pr.state = state;
            let rows = how
                .map(|follow| FollowedRow {
                    what: What::Pr(pr.id.clone(), None),
                    repo: "o/r".into(),
                    follow,
                    past_end: false,
                    standing: None,
                    title: None,
                    waits: None,
                    fix_row: None,
                })
                .into_iter()
                .collect();
            app.update(&Update::Section(SectionView {
                key: gic_core::session::Section::review_queue().key,
                sync: None,
                prs: vec![pr],
            }));
            app.update(&Update::Followed(std::sync::Arc::new(FollowedView {
                rows,
                read_at_ms: Some(0),
                held_out: Some(0),
                problem: None,
            })));
            app.follow_entry().label.trim_end()
        };
        use gic_proto::PrState::{Merged, Open};
        let me = Some("Me");
        assert_eq!(label(Open, None, me), "mute", "open, by me, not listed yet");
        assert_eq!(label(Merged, None, me), "follow", "mine past its end");
        assert_eq!(label(Merged, Some(Follow::Chosen), me), "unfollow");
        assert_eq!(label(Merged, Some(Follow::Auto), me), "mute");
        assert_eq!(label(Open, Some(Follow::Muted), me), "unmute");
        assert_eq!(label(Open, None, Some("octocat")), "follow", "another's");
        // #897: whose it is is not known, so `*` names no action.
        assert_eq!(label(Open, None, None), "follow or mute");
    }

    #[test]
    fn enter_opens_the_pr_and_asks_for_its_body() {
        let (mut app, mut rx) = app_with_rx();
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.depth(), 2);
        assert_eq!(rx.try_recv().ok(), Some(Command::Active));
        let Ok(Command::Open(id)) = rx.try_recv() else {
            panic!("no open command")
        };
        assert_eq!(id.number, 7);
    }

    /// #774: a view opened before the account came got no answer (there
    /// was no cache to read): it asks again when the account comes, once.
    #[test]
    fn views_opened_before_the_account_ask_again() {
        let (mut app, mut rx) = app_with_rx();
        press(&mut app, KeyCode::Char('A'));
        press(&mut app, KeyCode::Char('Q'));
        let drain = |rx: &mut mpsc::Receiver<Command>| -> Vec<Command> {
            std::iter::from_fn(|| rx.try_recv().ok()).collect()
        };
        drain(&mut rx);
        let account = Update::Account {
            label: "me@github.com".into(),
            previous: None,
        };
        app.update(&account);
        let asks = drain(&mut rx);
        assert!(asks.contains(&Command::Next { sync: false }), "{asks:?}");
        app.update(&account);
        assert_eq!(drain(&mut rx), []);
        // Doctor reads this machine: its answer came.
        let (mut app, mut rx) = app_with_rx();
        press(&mut app, KeyCode::Char(':'));
        for c in "doctor".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert!(app.top().local());
        drain(&mut rx);
        app.update(&account);
        assert_eq!(drain(&mut rx), []);
    }

    /// #774: `r` connects again from the help's list too, and only while
    /// the session cannot reach the account; in an input it is a letter.
    #[test]
    fn r_connects_again_only_while_not_connected() {
        let (mut app, mut rx) = app_with_rx();
        press(&mut app, KeyCode::Char('A'));
        let mut refreshes = |app: &mut App, keys: &[KeyCode]| {
            while rx.try_recv().is_ok() {}
            for k in keys {
                press(app, *k);
            }
            let sent = std::iter::from_fn(|| rx.try_recv().ok());
            sent.filter(|c| *c == Command::Refresh).count()
        };
        let r = KeyCode::Char('r');
        let mut from_help = vec![KeyCode::Char('?')];
        from_help.extend("sync".chars().map(KeyCode::Char));
        from_help.push(KeyCode::Enter);
        assert_eq!(refreshes(&mut app, &[r]), 0);
        app.update(&Update::Blocked {
            code: "auth",
            message: "gh is not logged in to github.com".into(),
            remediation: None,
            cache_read: false,
        });
        assert_eq!(refreshes(&mut app, &[r]), 1);
        assert_eq!(refreshes(&mut app, &from_help), 1);
        assert_eq!(refreshes(&mut app, &[KeyCode::Char('/'), r]), 0);
        press(&mut app, KeyCode::Esc);
        app.update(&Update::Syncing(true));
        assert_eq!(refreshes(&mut app, &[r]), 0);
    }

    /// NEX-84: `y` and `Y` copy what `o` opens: `Y` its ref at once; `y`
    /// opens the copy menu (NEX-158), where Enter copies the URL, the
    /// first row. Over OSC 52 the text waits for the main loop, once; a
    /// clipboard tool needs nothing more.
    #[test]
    fn y_and_y_copy_what_o_opens() {
        use gic_core::clip::Copied;
        let (mut app, mut rx) = app_with_rx();
        app.update(&Update::Account {
            label: "me@github.com".into(),
            previous: None,
        });
        let page = gic_core::web::Page::Pr {
            repo: "o/r".into(),
            number: 7,
            files: false,
        };
        for (keys, what) in [
            (&[KeyCode::Char('y'), KeyCode::Enter][..], CopyWhat::Url),
            (&[KeyCode::Char('Y')][..], CopyWhat::Label),
        ] {
            for key in keys {
                press(&mut app, *key);
            }
            let copy = Command::Copy {
                page: page.clone(),
                what,
            };
            assert_eq!(
                sent(&mut rx)
                    .into_iter()
                    .filter(|c| matches!(c, Command::Copy { .. }))
                    .collect::<Vec<_>>(),
                [copy],
                "{keys:?}"
            );
        }
        let copied = |how| Update::Copied {
            text: "o/r#7".into(),
            how,
        };
        app.update(&copied(Copied::Terminal));
        assert_eq!(app.take_clipboard().as_deref(), Some("o/r#7"));
        assert_eq!(app.take_clipboard(), None, "once");
        app.update(&copied(Copied::Tool("pbcopy".into())));
        assert_eq!(app.take_clipboard(), None, "a tool copied it");
    }

    /// NEX-133: choosing the copy row in the `?` help does what `y` does:
    /// it opens the copy menu, where Enter copies the URL (NEX-158).
    #[test]
    fn copy_from_the_help_copies() {
        let (mut app, mut rx) = app_with_rx();
        app.update(&Update::Account {
            label: "me@github.com".into(),
            previous: None,
        });
        press(&mut app, KeyCode::Char('?'));
        for c in "copy".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert!(app.copy.is_some(), "the menu is open");
        press(&mut app, KeyCode::Enter);
        let sent: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                Command::Copy {
                    what: CopyWhat::Url,
                    ..
                }
            )),
            "{sent:?}"
        );
    }

    /// NEX-132: an alert waits for the main loop, once. NEX-134: two
    /// before one frame both go out, in order.
    #[test]
    fn alerts_are_taken_once_each_in_order() {
        let mut app = app();
        for text in [
            "Git Console: CI failed on o/r#7",
            "Git Console: default branch turned red in o/r",
        ] {
            app.update(&Update::Alert { text: text.into() });
        }
        assert_eq!(
            app.take_alert().as_deref(),
            Some("Git Console: CI failed on o/r#7")
        );
        assert_eq!(
            app.take_alert().as_deref(),
            Some("Git Console: default branch turned red in o/r")
        );
        assert_eq!(app.take_alert(), None);
    }

    /// NEX-158: the menu's rows, the URL first; the title only for the
    /// PR `o` opens; nothing the host does not give (no branch name is
    /// stored).
    #[test]
    fn the_copy_menu_offers_what_the_item_has() {
        let (mut app, _rx) = app_with_rx();
        app.update(&Update::Account {
            label: "me@github.com".into(),
            previous: None,
        });
        let rows = |app: &App| -> Vec<(&'static str, String)> {
            app.copy
                .as_ref()
                .expect("open")
                .items
                .iter()
                .map(|(_, name, text)| (*name, text.clone()))
                .collect()
        };
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(
            rows(&app),
            [
                ("URL", "https://github.com/o/r/pull/7".to_owned()),
                ("number", "#7".to_owned()),
                ("ref", "o/r#7".to_owned()),
                ("checkout", "gh pr checkout 7 -R o/r".to_owned()),
                ("title", "t".to_owned()),
                (
                    "agent context",
                    "gic agent-context 'https://github.com/o/r/pull/7'".to_owned(),
                ),
            ]
        );
        press(&mut app, KeyCode::Esc);
        let commit = gic_core::web::Page::Commit {
            repo: "o/r".into(),
            oid: "a".repeat(40),
        };
        app.handle_action(Action::CopyMenu(
            Box::new(commit),
            Some(crate::action::ChosenPr {
                title: "t".into(),
                branch: Some("main".into()),
            }),
        ));
        assert_eq!(
            rows(&app).iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            ["URL", "ref"]
        );
    }

    #[test]
    fn r_asks_for_a_sync() {
        let (mut app, mut rx) = app_with_rx();
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(rx.try_recv().ok(), Some(Command::Active));
        assert_eq!(rx.try_recv().ok(), Some(Command::Refresh));
    }

    #[test]
    fn enter_pushes_and_esc_pops() {
        let mut app = app();
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.depth(), 2);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.depth(), 1);
        assert!(!app.should_quit());
    }

    #[test]
    fn esc_on_the_root_does_nothing() {
        let mut app = app();
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.depth(), 1);
        assert!(!app.should_quit());
    }

    /// An app that starts on the queue, as `[ui] start` says by default.
    fn app_at_the_queue() -> (App, mpsc::Receiver<Command>) {
        let (mut app, mut rx) = app_with_rx();
        while rx.try_recv().is_ok() {}
        app.set_start(gic_core::config::Start::Queue);
        (app, rx)
    }

    fn names(app: &App) -> Vec<&'static str> {
        app.stack.iter().map(|v| v.name()).collect()
    }

    /// NEX-453: `q` quits at the queue that gic starts with, and Esc goes
    /// from it to the list, where `q` quits too.
    #[test]
    fn q_quits_at_the_start_queue_and_esc_goes_to_the_list() {
        use crate::components::next::NAME;
        let (mut app, _rx) = app_at_the_queue();
        assert_eq!(names(&app), ["PR list", NAME]);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit());

        let (mut app, _rx) = app_at_the_queue();
        press(&mut app, KeyCode::Esc);
        assert_eq!(names(&app), ["PR list"]);
        assert!(!app.should_quit());
        press(&mut app, KeyCode::Char('Q'));
        assert_eq!(names(&app), ["PR list", NAME]);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit());
    }

    /// With `start = "prs"` the queue is a view as any other: `q` goes
    /// back from it.
    #[test]
    fn q_goes_back_from_the_queue_when_gic_starts_on_the_list() {
        let (mut app, _rx) = app_with_rx();
        app.set_start(gic_core::config::Start::Prs);
        assert_eq!(names(&app), ["PR list"]);
        press(&mut app, KeyCode::Char('Q'));
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(names(&app), ["PR list"]);
        assert!(!app.should_quit());
    }

    /// Esc goes back to where the user was: a place opened from the start
    /// queue goes back to the queue, one opened from the list to the list.
    #[test]
    fn a_place_goes_back_to_the_view_it_was_opened_from() {
        use crate::components::next::NAME;
        let (mut app, _rx) = app_at_the_queue();
        press(&mut app, KeyCode::Char('L'));
        assert_eq!(names(&app)[..2], ["PR list", NAME]);
        assert_eq!(app.depth(), 3);
        // One place replaces the other.
        press(&mut app, KeyCode::Char('A'));
        assert_eq!(names(&app)[1..], [NAME, "Activity"]);
        // `-` switches between the two, and `Q` is the queue itself.
        press(&mut app, KeyCode::Char('-'));
        assert_eq!(app.depth(), 3);
        assert_ne!(app.top().name(), "Activity");
        press(&mut app, KeyCode::Char('Q'));
        assert_eq!(names(&app), ["PR list", NAME]);
        press(&mut app, KeyCode::Char('L'));
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(names(&app), ["PR list", NAME]);
        assert!(!app.should_quit());

        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('L'));
        assert_eq!(app.depth(), 2);
        press(&mut app, KeyCode::Esc);
        assert_eq!(names(&app), ["PR list"]);
    }

    /// Before the first frame, only the rows of the view gic starts with
    /// ask for a frame: the other view's rows would draw it empty (NEX-111).
    #[allow(clippy::disallowed_methods)]
    #[tokio::test]
    async fn the_first_frame_waits_for_the_start_views_rows() {
        let section = Update::Section(gic_core::cache::SectionView {
            key: String::new(),
            sync: None,
            prs: Vec::new(),
        });
        let failed = Update::NextFailed {
            problem: String::new(),
        };
        let asks = |app: &mut App, ev: &Update| {
            let (_tx, rx) = mpsc::channel(1);
            let mut events =
                crate::event::Events::<crossterm::event::EventStream>::new(None, rx).unwrap();
            crate::frame_after_update(&mut events, app, ev, false);
            events.frame_waits()
        };
        let (mut app, _rx) = app_at_the_queue();
        assert!(!asks(&mut app, &section), "the list is under the queue");
        assert!(asks(&mut app, &failed));
        let (mut app, _rx) = app_with_rx();
        assert!(asks(&mut app, &section));
        assert!(!asks(&mut app, &failed));
    }

    /// `F` opens Following over the start queue. A tab chosen there makes
    /// it the queue: one queue, where `q` quits, and `-` goes back to the
    /// place that `F` replaced.
    #[test]
    fn following_over_the_start_queue_becomes_the_one_queue() {
        use crate::components::next::NAME;
        let (mut app, _rx) = app_at_the_queue();
        let none = gic_core::followed::FollowedView {
            rows: Vec::new(),
            read_at_ms: Some(1),
            held_out: Some(0),
            problem: None,
        };
        app.update(&Update::Followed(std::sync::Arc::new(none)));
        press(&mut app, KeyCode::Char('F'));
        assert_eq!(names(&app), ["PR list", NAME, NAME]);
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(names(&app), ["PR list", NAME]);
        assert!(!app.should_quit(), "q goes back from Following");

        press(&mut app, KeyCode::Char('L'));
        press(&mut app, KeyCode::Char('F'));
        press(&mut app, KeyCode::Char('1'));
        assert_eq!(names(&app), ["PR list", NAME]);
        press(&mut app, KeyCode::Char('-'));
        assert_eq!(app.depth(), 3, "landed is back");
        press(&mut app, KeyCode::Char('q'));
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit());
    }

    /// A place that replaces another over the start queue does not make
    /// the queue read: it is not on screen. A PR that left is closed.
    #[test]
    fn a_switch_of_places_does_not_read_the_hidden_queue() {
        let (mut app, mut rx) = app_at_the_queue();
        press(&mut app, KeyCode::Char('L'));
        app.handle_action(Action::Open(Box::new(fixture_pr())));
        while rx.try_recv().is_ok() {}
        press(&mut app, KeyCode::Char('A'));
        let asks: Vec<Command> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(asks.contains(&Command::Close), "{asks:?}");
        let next = Command::Next { sync: false };
        assert!(!asks.contains(&next), "{asks:?}");
        press(&mut app, KeyCode::Esc);
        let asks: Vec<Command> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(asks.contains(&next), "back on screen: {asks:?}");
    }

    /// The start queue asks for its rows once the account is known, not
    /// before: there is no cache to read then. Another account starts on a
    /// queue of its own.
    #[test]
    fn the_start_queue_reads_when_the_account_comes() {
        let (mut app, mut rx) = app_with_rx();
        app.account = None;
        while rx.try_recv().is_ok() {}
        app.set_start(gic_core::config::Start::Queue);
        assert!(rx.try_recv().is_err(), "nothing to read yet");
        let account = |label: &str| Update::Account {
            label: label.into(),
            previous: None,
        };
        app.update(&account("mo@github.com"));
        assert_eq!(rx.try_recv(), Ok(Command::Next { sync: false }));
        // The stored section comes next: that read holds it already. A
        // section that comes later can bring news.
        let section = Update::Section(gic_core::cache::SectionView {
            key: String::new(),
            sync: None,
            prs: Vec::new(),
        });
        app.update(&section);
        assert!(rx.try_recv().is_err(), "one read at the start");
        app.update(&section);
        assert_eq!(rx.try_recv(), Ok(Command::Next { sync: false }));

        press(&mut app, KeyCode::Char('L'));
        while rx.try_recv().is_ok() {}
        app.update(&account("kim@github.com"));
        assert_eq!(names(&app), ["PR list", crate::components::next::NAME]);
        let asks: Vec<Command> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(asks.contains(&Command::Next { sync: false }), "{asks:?}");
    }

    /// Founder, 2026-11-02 (NEX-278): above the list `q` goes back, as
    /// Esc does; at the list it quits. Ctrl-C quits from anywhere.
    #[test]
    fn q_goes_back_above_the_list_and_quits_at_it() {
        let mut app = app();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(app.depth(), 3);
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.depth(), 2);
        assert!(!app.should_quit());
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.depth(), 1);
        assert!(!app.should_quit());
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit());
        let mut other = super::tests::app();
        press(&mut other, KeyCode::Enter);
        other.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(other.should_quit(), "Ctrl-C quits from a view");
    }

    #[test]
    fn q_with_ctrl_or_alt_does_not_quit() {
        let mut app = app();
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT));
        assert!(!app.should_quit());
    }

    #[test]
    fn ctrl_c_quits() {
        let mut app = app();
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.should_quit());
    }

    #[test]
    fn ctrl_z_asks_to_suspend_once() {
        let mut app = app();
        press(&mut app, KeyCode::Char('z'));
        assert!(!app.take_suspend(), "plain z");
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert!(app.take_suspend());
        assert!(!app.take_suspend(), "taken");
        assert!(!app.should_quit());
    }

    #[test]
    fn plain_c_does_not_quit() {
        let mut app = app();
        press(&mut app, KeyCode::Char('c'));
        assert!(!app.should_quit());
    }

    fn type_line(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    /// Every command sent, without `Active`.
    fn sent(rx: &mut mpsc::Receiver<Command>) -> Vec<Command> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|c| *c != Command::Active)
            .collect()
    }

    fn bar_line(app: &mut App, line: &str) {
        press(app, KeyCode::Char(':'));
        assert!(app.bar_open());
        type_line(app, line);
        press(app, KeyCode::Enter);
    }

    #[test]
    fn a_command_runs_closes_the_bar_and_is_remembered() {
        let (mut app, mut rx) = app_with_rx();
        bar_line(&mut app, "sync");
        assert!(!app.bar_open());
        assert_eq!(
            sent(&mut rx),
            [Command::Refresh, Command::Remember("sync".into())]
        );
        assert_eq!(app.history, ["sync"]);
    }

    /// Acceptance 9: an invalid command shows an error, keeps the text and
    /// is not remembered.
    #[test]
    fn an_invalid_command_keeps_the_bar_open() {
        let (mut app, mut rx) = app_with_rx();
        bar_line(&mut app, "pr lst");
        let bar = app.bar.as_ref().expect("still open");
        assert_eq!(bar.value(), "pr lst");
        assert!(sent(&mut rx).is_empty());
        bar_line_text_is_error(&app);
        // Esc closes the bar only: the app stays.
        press(&mut app, KeyCode::Esc);
        assert!(!app.bar_open() && !app.should_quit());
    }

    fn bar_line_text_is_error(app: &App) {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 10)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
        let screen: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(screen.contains("lst"), "{screen}");
        assert!(screen.contains("unrecognized"), "{screen}");
    }

    #[test]
    fn pr_list_section_switches_from_any_view() {
        let (mut app, mut rx) = app_with_rx();
        press(&mut app, KeyCode::Enter); // open the PR
        assert_eq!(app.depth(), 2);
        sent(&mut rx);
        bar_line(&mut app, "pr list --section involved");
        assert_eq!(app.depth(), 1);
        assert_eq!(
            sent(&mut rx),
            [
                Command::Close,
                Command::Show(3),
                Command::Remember("pr list --section involved".into())
            ]
        );
        bar_line(&mut app, "pr list --section nope");
        assert!(app.bar_open(), "an unknown section is an error");
    }

    #[test]
    fn pr_show_waits_for_the_lookup() {
        let (mut app, mut rx) = app_with_rx();
        bar_line(&mut app, "pr show o/r#7");
        let target = PrTarget::parse("o/r#7").unwrap();
        assert_eq!(
            sent(&mut rx),
            [
                Command::Find(target.clone()),
                Command::Remember("pr show o/r#7".into())
            ]
        );
        assert!(app.bar_open(), "open until the answer");

        // An answer for another lookup changes nothing.
        let other = PrTarget::parse("o/r#8").unwrap();
        app.update(&Update::Found {
            target: other,
            pr: Box::new(fixture_pr()),
        });
        assert_eq!(app.depth(), 1);

        app.update(&Update::FindFailed {
            target: target.clone(),
            code: "not_found",
            message: "Could not resolve".into(),
        });
        assert!(app.bar_open());

        press(&mut app, KeyCode::Enter); // run it again
        sent(&mut rx);
        app.update(&Update::Found {
            target,
            pr: Box::new(fixture_pr()),
        });
        assert!(!app.bar_open());
        assert_eq!(app.depth(), 2);
        assert_eq!(sent(&mut rx), [Command::Open(fixture_pr().id)]);
    }

    /// NEX-31: `:ci` finds the PR like `pr show`, then opens its checks,
    /// not the PR view. A later `pr show` of the same PR opens the PR.
    #[test]
    fn ci_opens_the_checks_of_the_pr_it_finds() {
        let (mut app, mut rx) = app_with_rx();
        bar_line(&mut app, "ci o/r#7");
        let target = PrTarget::parse("o/r#7").unwrap();
        assert_eq!(
            sent(&mut rx),
            [
                Command::Find(target.clone()),
                Command::Remember("ci o/r#7".into())
            ]
        );
        app.update(&Update::Found {
            target: target.clone(),
            pr: Box::new(fixture_pr()),
        });
        assert_eq!(app.depth(), 2);
        assert_eq!(app.top().name(), crate::components::ci::NAME);
        assert_eq!(sent(&mut rx), [Command::Open(fixture_pr().id)]);

        bar_line(&mut app, "pr show o/r#7");
        app.update(&Update::Found {
            target,
            pr: Box::new(fixture_pr()),
        });
        assert_eq!(app.top().name(), crate::components::pr_detail::NAME);
    }

    /// NEX-31: `:ci rerun` opens the PR's checks and says to use `R`
    /// there, which asks before it sends (ADR 0024).
    #[test]
    fn ci_rerun_opens_the_checks_and_points_to_r() {
        let (mut app, mut rx) = app_with_rx();
        bar_line(&mut app, "ci rerun o/r#7");
        let target = PrTarget::parse("o/r#7").unwrap();
        assert_eq!(sent(&mut rx)[0], Command::Find(target.clone()));
        app.update(&Update::Found {
            target,
            pr: Box::new(fixture_pr()),
        });
        assert_eq!(app.top().name(), crate::components::ci::NAME);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 10)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let screen = terminal.backend().to_string();
        assert!(screen.contains("press R on a failed job"), "{screen}");
    }

    /// A lookup answered after Esc does not open anything.
    #[test]
    fn esc_cancels_a_lookup() {
        let (mut app, _rx) = app_with_rx();
        bar_line(&mut app, "pr show o/r#7");
        press(&mut app, KeyCode::Esc);
        app.update(&Update::Found {
            target: PrTarget::parse("o/r#7").unwrap(),
            pr: Box::new(fixture_pr()),
        });
        assert_eq!(app.depth(), 1);
    }

    #[test]
    fn aliases_expand_and_q_quits() {
        let (mut app, mut rx) = app_with_rx();
        app.set_aliases([("s".to_owned(), "sync".to_owned())].into());
        bar_line(&mut app, "s");
        assert_eq!(
            sent(&mut rx),
            [Command::Refresh, Command::Remember("s".into())]
        );
        bar_line(&mut app, "q");
        assert!(app.should_quit());
    }

    /// NEX-92: `:sync --full` and the built-in `:resync` ask the session
    /// to resync my world; `--repo` names one repo. A user's own `resync`
    /// alias wins.
    #[test]
    fn sync_full_and_resync_ask_for_a_resync() {
        let (mut app, mut rx) = app_with_rx();
        app.set_aliases(BTreeMap::new());
        let resyncs = |rx: &mut mpsc::Receiver<Command>| -> Vec<Command> {
            sent(rx)
                .into_iter()
                .filter(|c| matches!(c, Command::Resync(_)))
                .collect()
        };
        bar_line(&mut app, "sync --full");
        assert_eq!(resyncs(&mut rx), [Command::Resync(None)]);
        bar_line(&mut app, "resync");
        assert_eq!(resyncs(&mut rx), [Command::Resync(None)]);
        bar_line(&mut app, "sync --full --repo cli/cli");
        assert_eq!(resyncs(&mut rx), [Command::Resync(Some("cli/cli".into()))]);
        app.set_aliases([("resync".to_owned(), "sync".to_owned())].into());
        bar_line(&mut app, "resync");
        assert!(resyncs(&mut rx).is_empty(), "the user's alias wins");
    }

    /// `pr list --help` shows the grammar's help; `schema` explains where
    /// it runs. Neither is remembered.
    #[test]
    fn help_and_shell_commands_keep_the_bar_open() {
        let (mut app, mut rx) = app_with_rx();
        bar_line(&mut app, "pr list --help");
        assert!(app.bar_open());
        press(&mut app, KeyCode::Esc);
        bar_line(&mut app, "schema");
        assert!(app.bar_open());
        assert!(sent(&mut rx).is_empty());
    }

    /// `:pr list` from the PR view is a way back: `]` returns to the PR.
    #[test]
    fn going_to_the_list_by_command_keeps_forward() {
        let (mut app, mut rx) = app_with_rx();
        press(&mut app, KeyCode::Enter);
        sent(&mut rx);
        bar_line(&mut app, "pr list");
        assert_eq!(app.depth(), 1);
        press(&mut app, KeyCode::Char(']'));
        assert_eq!(app.depth(), 2);
        assert!(sent(&mut rx).contains(&Command::Open(fixture_pr().id)));
    }

    /// NEX-145: an app whose session queue holds 16 commands, as the real
    /// one does, and is full: the session waits on the cache.
    fn busy_app() -> (App, mpsc::Receiver<Command>) {
        let (tx, rx) = mpsc::channel(16);
        let app = App::new(
            Theme::new(IconSet::Unicode, false),
            gic_core::session::Section::defaults(),
            tx,
        );
        while app.commands.try_send(Command::Active).is_ok() {}
        (app, rx)
    }

    fn pr_number(number: u64) -> gic_core::cache::PrSummary {
        let mut pr = fixture_pr();
        pr.id.number = number;
        pr.pr_ref.number = number;
        pr
    }

    /// The session takes commands again: it reads all it holds, then the
    /// app sends what waited. Returns what came after the full queue.
    fn free(app: &mut App, rx: &mut mpsc::Receiver<Command>) -> Vec<Command> {
        let mut got: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        got.retain(|c| *c != Command::Active);
        while app.resend() {
            got.extend(std::iter::from_fn(|| rx.try_recv().ok()));
        }
        got.extend(std::iter::from_fn(|| rx.try_recv().ok()));
        got
    }

    /// NEX-145: Enter on A, Back, Enter on B, Back, Enter on C while the
    /// session is busy. The PR the session reads is C, the one on screen;
    /// A and B are never read.
    #[test]
    fn a_busy_session_still_fills_the_view_on_top() {
        let (mut app, mut rx) = busy_app();
        for n in [1, 2, 3] {
            if n > 1 {
                app.handle_action(Action::Back);
            }
            app.handle_action(Action::Open(Box::new(pr_number(n))));
        }
        let opened: Vec<_> = free(&mut app, &mut rx)
            .into_iter()
            .filter_map(|c| match c {
                Command::Open(id) => Some(id.number),
                _ => None,
            })
            .collect();
        assert_eq!(app.top().chosen_pr().map(|p| p.id.number), Some(3));
        assert_eq!(opened, vec![3]);
    }

    /// NEX-290: Enter on a run while the session is busy: the view waits
    /// for the jobs, and nothing else asks for them again, so the read
    /// is kept, and its answer still opens the log.
    #[test]
    fn a_busy_session_still_reads_a_runs_jobs() {
        use gic_core::landed::{Ci, LandingRuns, WorkflowRun};
        let (mut app, mut rx) = busy_app();
        let oid = "a".repeat(40);
        app.handle_action(Action::Push(Box::new(
            crate::components::runs::RunsView::new(
                "o/r".into(),
                oid.clone(),
                "Fix".into(),
                jiff::tz::TimeZone::UTC,
            ),
        )));
        let _ = free(&mut app, &mut rx);
        app.update(&Update::LandingRuns(std::sync::Arc::new(LandingRuns {
            repo: "o/r".into(),
            oid: oid.clone(),
            runs: vec![WorkflowRun {
                run_id: 42,
                workflow_id: 1,
                name: "Tests".into(),
                event: "push".into(),
                head_sha: oid,
                status: "completed".into(),
                conclusion: Some("failure".into()),
                attempt: 1,
                attempt_given: true,
                created_at_ms: 1,
                started_at_ms: None,
                updated_at_ms: None,
            }],
            replaced: 0,
            ci: Ci::Fail,
            landed_at_ms: Some(1),
            headline: None,
            retention: Default::default(),
            synced_at_ms: Some(1),
            complete: true,
            settled: true,
            sync_failed: false,
            failed_checks: Vec::new(),
            ci_on: None,
            jobs: Vec::new(),
        })));
        while app.commands.try_send(Command::Active).is_ok() {}
        press(&mut app, KeyCode::Enter);
        let asked = free(&mut app, &mut rx);
        assert!(
            asked.contains(&Command::RunJobs {
                repo: "o/r".into(),
                run_id: 42,
                attempt: 1,
                open: true,
            }),
            "{asked:?}"
        );
        let depth = app.depth();
        app.update(&Update::RunJobs {
            repo: "o/r".into(),
            run_id: 42,
            attempt: 1,
            list: gic_core::rerun::JobList::Final,
            jobs: std::sync::Arc::new(vec![gic_core::rerun::JobInfo {
                id: 7,
                name: "test".into(),
                status: "completed".into(),
                conclusion: Some("failure".into()),
                started_at_ms: None,
                completed_at_ms: None,
            }]),
        });
        assert_eq!(app.depth(), depth + 1, "the log opens");
    }

    /// NEX-145: 22 keys typed into search while the session is busy. The
    /// session gets the whole query, under the number the view waits for.
    #[test]
    fn a_busy_session_still_answers_the_newest_search() {
        let (mut app, mut rx) = busy_app();
        app.handle_action(Action::Top(Box::new(
            crate::components::search::SearchView::new("", app.tz.clone(), app.queries.clone()),
        )));
        let typed = "merge queue flake fix!";
        assert_eq!(typed.len(), 22);
        for c in typed.chars() {
            press(&mut app, KeyCode::Char(c));
        }
        let searches: Vec<_> = free(&mut app, &mut rx)
            .into_iter()
            .filter_map(|c| match c {
                Command::Search { seq, query } => Some((seq, query)),
                _ => None,
            })
            .collect();
        let newest = app.queries.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(searches, vec![(newest, typed.to_owned())]);
    }

    /// NEX-145: what the user does while the session is busy waits, in
    /// order, and the newest focus wins.
    #[test]
    fn what_the_user_did_while_the_session_was_busy_goes_in_order() {
        let (mut app, mut rx) = busy_app();
        app.focus(false);
        app.handle_action(Action::Send(Command::Refresh));
        app.focus(true);
        app.handle_action(Action::Send(Command::Refresh));
        let got = free(&mut app, &mut rx);
        let kept: Vec<_> = got
            .iter()
            .filter(|c| matches!(c, Command::Refresh | Command::Focus(_)))
            .collect();
        assert_eq!(kept, [&Command::Focus(true), &Command::Refresh]);
        // A command sent while others wait goes after them.
        let (mut app, mut rx) = busy_app();
        app.handle_action(Action::Send(Command::HideDrafts(true)));
        let _ = rx.try_recv();
        app.handle_action(Action::Send(Command::Refresh));
        let got = free(&mut app, &mut rx);
        let kept: Vec<_> = got
            .iter()
            .filter(|c| matches!(c, Command::Refresh | Command::HideDrafts(_)))
            .collect();
        assert_eq!(kept, [&Command::HideDrafts(true), &Command::Refresh]);
    }

    /// Review of NEX-145: a lost colour request asks for the colours
    /// again, never the diff: reading the diff again would move it to its
    /// file's start.
    #[test]
    fn a_lost_colour_request_never_reads_the_diff_again() {
        let (mut app, mut rx) = busy_app();
        let _ = std::iter::from_fn(|| rx.try_recv().ok()).count();
        app.handle_action(Action::Diff(Box::new(fixture_pr())));
        // The session took the diff's reads; now it is busy again.
        let _ = std::iter::from_fn(|| rx.try_recv().ok()).count();
        while app.commands.try_send(Command::Active).is_ok() {}
        app.send(Command::Colour {
            id: fixture_pr().id,
            paths: vec!["a.rs".into()],
            ahead: vec![],
        });
        let again: Vec<_> = free(&mut app, &mut rx)
            .into_iter()
            .filter(|c| matches!(c, Command::Open(_) | Command::OpenDiff(_)))
            .collect();
        assert_eq!(again, []);
    }

    /// Review of NEX-145: `r` in the doctor view while the session is
    /// busy runs it once the session is free; it never stays "running".
    #[test]
    fn a_doctor_run_the_session_did_not_take_runs_later() {
        let args = grammar::DoctorArgs {
            online: false,
            full: false,
            verify: false,
        };
        let (mut app, mut rx) = busy_app();
        let mut view = crate::components::doctor::DoctorView::new(args.clone());
        view.update(&Update::Doctor(std::sync::Arc::new(
            gic_core::doctor::Shown {
                args: args.clone(),
                report: doctor_report(),
                text: "gic 0".into(),
            },
        )));
        app.stack.push(Box::new(view));
        press(&mut app, KeyCode::Char('r'));
        assert!(free(&mut app, &mut rx).contains(&Command::Doctor(args)));
    }

    /// Back to a doctor view runs no checks: a run's answer reaches the
    /// hidden view, and Back reads only from the cache.
    #[test]
    fn back_to_a_running_doctor_runs_nothing() {
        let (mut app, mut rx) = app_with_rx();
        let args = grammar::DoctorArgs {
            online: false,
            full: false,
            verify: false,
        };
        app.stack
            .push(Box::new(crate::components::doctor::DoctorView::new(args)));
        app.handle_action(Action::Ci(Box::new(fixture_pr())));
        let _ = sent(&mut rx);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.top().name(), crate::components::doctor::NAME);
        assert_eq!(sent(&mut rx), [Command::Close]);
    }

    /// The checks, a job log, the PR, Esc: the checks under the log show
    /// the PR, so the session keeps it fresh (before, Back sent `Close`).
    /// No key opens a PR over a log yet: this guards the rule. The log
    /// reads nothing: its `reopen` fetches the log from the host, and
    /// Back reads only from the cache.
    #[test]
    fn back_to_a_job_log_keeps_the_checks_pr_and_fetches_nothing() {
        let (mut app, mut rx) = app_with_rx();
        app.handle_action(Action::Ci(Box::new(fixture_pr())));
        app.stack.push(Box::new(log_view(true)));
        app.handle_action(Action::Open(Box::new(fixture_pr())));
        let _ = sent(&mut rx);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.top().name(), crate::components::log::NAME);
        assert_eq!(sent(&mut rx), []);
    }

    /// Out of another PR back to an x-ray: the x-ray's read opens its PR
    /// and keeps its head follow-up, so no `Open` goes before it.
    #[test]
    fn back_to_an_xray_opens_its_pr_once() {
        let (mut app, mut rx) = app_with_rx();
        let pr = fixture_pr();
        app.handle_action(Action::Push(Box::new(
            crate::components::xray::XrayView::new(pr.clone(), None),
        )));
        app.handle_action(Action::Open(Box::new(pr_number(2))));
        let _ = sent(&mut rx);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.top().name(), crate::components::xray::NAME);
        assert_eq!(
            sent(&mut rx),
            [Command::Xray {
                id: pr.id,
                refresh: false
            }]
        );
    }

    fn path_view() -> crate::components::xray_path::PathView {
        let ask = gic_core::xray::path::Ask::new("o/r", "src", None).expect("a path");
        crate::components::xray_path::PathView::new(ask)
    }

    fn path_read() -> Command {
        Command::XrayPath {
            ask: gic_core::xray::path::Ask::new("o/r", "src", None).expect("a path"),
            refresh: false,
        }
    }

    /// A PR view or a path view, an x-ray of B, the PR C, Esc: the x-ray's
    /// read keeps B fresh, once, with no `Open` of the view under it.
    /// Esc again, out of B: the PR view under opens its PR again, and the
    /// path view stops the refresh and reads its rows again. (In the app
    /// a path view is the step between an x-ray and another PR: these
    /// stacks check the rule.)
    #[test]
    fn back_over_an_xray_keeps_the_pr_under_it() {
        let under: [(Box<dyn Component>, Vec<Command>); 2] = [
            (
                Box::new(PrDetailView::new(pr_number(1))),
                vec![Command::Open(pr_number(1).id)],
            ),
            (Box::new(path_view()), vec![Command::Close, path_read()]),
        ];
        for (view, after) in under {
            let (mut app, mut rx) = app_with_rx();
            app.handle_action(Action::Push(view));
            app.handle_action(Action::Push(Box::new(
                crate::components::xray::XrayView::new(fixture_pr(), None),
            )));
            app.handle_action(Action::Open(Box::new(pr_number(3))));
            let _ = sent(&mut rx);
            press(&mut app, KeyCode::Esc);
            assert_eq!(app.top().name(), crate::components::xray::NAME);
            assert_eq!(
                sent(&mut rx),
                [Command::Xray {
                    id: fixture_pr().id,
                    refresh: false
                }]
            );
            press(&mut app, KeyCode::Esc);
            let mut expected = vec![Command::XrayLeft(fixture_pr().id)];
            expected.extend(after);
            assert_eq!(sent(&mut rx), expected);
        }
    }

    /// An x-ray of A, its path view, Enter on the PR B, Esc, Esc. The
    /// first Esc keeps A fresh through the x-ray's read (B's `Open`
    /// dropped the x-ray's head follow-up), and the path view reads its
    /// rows again. The second Esc reads nothing: the session keeps A and
    /// its follow-up already.
    #[test]
    fn back_through_a_path_view_to_an_xray() {
        let (mut app, mut rx) = app_with_rx();
        app.handle_action(Action::Push(Box::new(
            crate::components::xray::XrayView::new(fixture_pr(), None),
        )));
        app.handle_action(Action::Push(Box::new(path_view())));
        app.handle_action(Action::Open(Box::new(pr_number(2))));
        let _ = sent(&mut rx);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.top().name(), crate::components::xray_path::NAME);
        let xray = Command::Xray {
            id: fixture_pr().id,
            refresh: false,
        };
        assert_eq!(sent(&mut rx), [xray, path_read()]);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.top().name(), crate::components::xray::NAME);
        assert_eq!(sent(&mut rx), []);
    }

    /// The same Esc while the session's queue is full: `resend` keeps A
    /// fresh as Back does, not only the path view's read. Before, it sent
    /// the path view's read alone, and the session kept B fresh.
    #[test]
    fn resend_after_back_keeps_the_xrays_pr() {
        let (mut app, mut rx) = app_with_rx();
        app.handle_action(Action::Push(Box::new(
            crate::components::xray::XrayView::new(fixture_pr(), None),
        )));
        app.handle_action(Action::Push(Box::new(path_view())));
        app.handle_action(Action::Open(Box::new(pr_number(2))));
        let _ = sent(&mut rx);
        while app.commands.try_send(Command::Active).is_ok() {}
        press(&mut app, KeyCode::Esc);
        let xray = Command::Xray {
            id: fixture_pr().id,
            refresh: false,
        };
        assert_eq!(free(&mut app, &mut rx), [xray, path_read()]);
    }

    /// Review of NEX-145: a section switch the session did not take is
    /// still sent when another view opens over the list first, and a read
    /// never goes before what the user did earlier.
    #[test]
    fn a_lost_section_switch_survives_a_view_on_top() {
        let (mut app, mut rx) = busy_app();
        app.handle_action(Action::Send(Command::Show(2)));
        app.handle_action(Action::Open(Box::new(fixture_pr())));
        let got: Vec<_> = free(&mut app, &mut rx)
            .into_iter()
            .filter(|c| matches!(c, Command::Show(_) | Command::Open(_)))
            .collect();
        assert_eq!(got, [Command::Show(2), Command::Open(fixture_pr().id)]);
        // One place frees: the read still waits behind the kept command.
        let (mut app, mut rx) = busy_app();
        app.handle_action(Action::Send(Command::Refresh));
        let _ = rx.try_recv();
        app.handle_action(Action::Open(Box::new(fixture_pr())));
        let got: Vec<_> = free(&mut app, &mut rx)
            .into_iter()
            .filter(|c| matches!(c, Command::Refresh | Command::Open(_)))
            .collect();
        assert_eq!(got, [Command::Refresh, Command::Open(fixture_pr().id)]);
    }

    /// Review of NEX-145: the view that asked for a PR left; the answer
    /// does not open the PR over another view.
    #[test]
    fn a_found_pr_opens_only_while_the_view_that_asked_is_there() {
        let (mut app, _rx) = app_with_rx();
        app.handle_action(Action::Push(Box::new(
            crate::components::landed::LandedView::new(
                gic_core::landed::Filter {
                    limit: gic_core::landed::FEED_LIMIT,
                    repo: None,
                    since: gic_core::events::Since::Ago(gic_core::landed::DEFAULT_SINCE),
                },
                app.tz.clone(),
            ),
        )));
        let target = PrTarget::parse("o/r#7").unwrap();
        app.handle_action(Action::Find(target.clone(), Goal::Pr));
        app.handle_action(Action::Back);
        app.update(&Update::Found {
            target,
            pr: Box::new(fixture_pr()),
        });
        assert_eq!(app.depth(), 1);
    }

    /// Review of NEX-289: a view asked for a PR, then the user opened
    /// another view (another PR's checks, its diff, a PR, a pushed
    /// view). The late answer does not open over it.
    #[test]
    fn a_found_pr_does_not_open_over_a_view_opened_since() {
        let landed = |app: &App| -> Box<dyn crate::components::Component> {
            Box::new(crate::components::landed::LandedView::new(
                gic_core::landed::Filter {
                    limit: gic_core::landed::FEED_LIMIT,
                    repo: None,
                    since: gic_core::events::Since::Ago(gic_core::landed::DEFAULT_SINCE),
                },
                app.tz.clone(),
            ))
        };
        for i in 0..4 {
            let (mut app, _rx) = app_with_rx();
            app.handle_action(Action::Push(landed(&app)));
            let target = PrTarget::parse("o/r#7").unwrap();
            app.handle_action(Action::Find(target.clone(), Goal::Diff));
            let pr = Box::new(fixture_pr());
            app.handle_action(match i {
                0 => Action::Open(pr),
                1 => Action::Diff(pr),
                2 => Action::Ci(pr),
                _ => Action::Push(landed(&app)),
            });
            let (depth, name) = (app.depth(), app.view_name());
            app.update(&Update::Found {
                target,
                pr: Box::new(fixture_pr()),
            });
            assert_eq!((app.depth(), app.view_name()), (depth, name), "action {i}");
        }
    }

    /// Review of NEX-145: at quit, what the user did goes to the session.
    #[allow(clippy::disallowed_methods)]
    #[tokio::test]
    async fn quitting_hands_over_what_the_user_did() {
        let (app, mut rx) = busy_app();
        app.send(Command::HideDrafts(true));
        let _ = rx.try_recv();
        let drain = tokio::spawn(async move {
            let mut got = Vec::new();
            while let Some(c) = rx.recv().await {
                got.push(c);
            }
            got
        });
        app.hand_over(std::time::Duration::from_secs(5)).await;
        drop(app);
        assert!(drain.await.unwrap().contains(&Command::HideDrafts(true)));
    }
}
