//! A PR's checks, grouped by workflow (NEX-31): `C` in the list and the
//! PR view, or `:ci owner/repo#123`. The newest run of each check, worst
//! first; each with its state, how long it took and when. The data is the
//! PR's detail snapshot; it stays fresh while the view is open, like the
//! PR view's. While a check needs a look, the checks of a group that
//! passed are one row (founder, 2026-12-10); `b` opens and closes it.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crossterm::event::KeyCode;
use gic_core::cache::{CheckKind, CheckMedian, CheckRecord, PrDetailView as Detail, PrSummary};
use gic_core::changes::{Change, CheckId};
use gic_core::checks::Outcome;
use gic_core::complete::Values;
use gic_core::landed::{Ci, LandedRow, PrLanding};
use gic_core::session::{Command, Update};
use gic_core::web::Page;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::checks;
use super::filter_line::{self, FilterLine};
use super::form;
use super::rows::{Gone, Kind, Rows};
use super::status::{Fresh, Message, NOT_KNOWN};
use super::text::{clean, filled, fit, right, width, wrap_indented};
use super::{Component, Ctx, Fact};
use crate::action::Action;
use crate::event::AppEvent;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;

pub const NAME: &str = "CI";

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
        keys: &[Key::plain(KeyCode::Enter), Key::char('l')],
        hint: "enter",
        label: "log",
        priority: 1,
        group: Group::GoTo,
        short: "log",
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
        label: "first/last",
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
    Entry {
        keys: &[Key::char('R')],
        hint: "R",
        label: "re-run failed jobs",
        priority: 2,
        group: Group::Act,
        short: "re-run",
    },
    // NEX-389: the list's `/`, one literal text as the diff's: a check's
    // name holds `/`, `:` and `(`. Before `R` in a narrow footer, as k9s
    // puts `/` first (NEX-400).
    Entry {
        keys: &[Key::char('/')],
        hint: "/",
        label: "filter",
        priority: 1,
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
    crate::keys::COPY,
    // NEX-271 (founder 2026-11-01): into the PR itself.
    Entry {
        keys: &[Key::char('p')],
        hint: "p",
        label: "the PR",
        priority: 3,
        group: Group::GoTo,
        short: "PR",
    },
    // Founder, 2026-12-10: the fold key of the PR view and the issue view.
    Entry {
        keys: &[Key::char('b')],
        hint: "b",
        label: "all checks, or folded",
        priority: 3,
        group: Group::View,
        short: "fold",
    },
    // The checks of a merged PR are of its own head: what failed after
    // the merge is on the branch it landed on.
    Entry {
        keys: &[Key::char('C')],
        hint: "C",
        label: "checks after the merge",
        priority: 2,
        group: Group::GoTo,
        short: "after merge",
    },
];

const MOVE: usize = 0;
const LOG: usize = 1;
const PAGE: usize = 2;
const ENDS: usize = 3;
const SYNC: usize = 4;
const BROWSE: usize = 5;
const RERUN: usize = 6;
const FILTER: usize = 7;
const CLEAR: usize = 8;
const PR: usize = 10;
const FOLD: usize = 11;
const MERGED: usize = 12;

/// A row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    /// A group's title.
    Group(String),
    /// A check: its index in `checks`.
    Check(usize),
    /// The checks of a group that passed, as one row: their indexes.
    Passed(Range<usize>),
    /// A blank line before `Gone`.
    Blank,
    /// The checks of this head that the newest read no longer holds.
    Gone,
}

impl Row {
    fn kind(&self) -> Kind {
        match self {
            Self::Group(_) => Kind::Head,
            Self::Check(_) | Self::Passed(_) => Kind::Item,
            Self::Blank | Self::Gone => Kind::Text,
        }
    }
}

/// What the cursor is on, across reads and folds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum On {
    /// A check, also while a fold hides it.
    Check(CheckId),
    /// The fold of a group, by the group's title.
    Passed(String),
}

pub struct CiView {
    pr: PrSummary,
    detail: Option<Detail>,
    /// Where a merged PR landed, with its CI there.
    landing: Option<PrLanding>,
    /// The newest run of each check with its outcome, in row order.
    checks: Vec<(Outcome, CheckRecord)>,
    /// Per check in `checks`: how long it ran, or has run by the read
    /// (a running one grows only when data arrives), and its median when
    /// it passes (NEX-263). Only a check with a median has a bar; a
    /// skipped one has no median (founder, 2026-12-10). `scale` is the
    /// longest time or median of a check with a bar, 0 with none.
    times: Vec<(Option<i64>, Option<CheckMedian>)>,
    scale: i64,
    /// By a workflow group's title: what its runs on the default branch
    /// say about running it again (#669), at three lengths, the longest
    /// first. Only a group with a failing check and an answer.
    run_again: std::collections::HashMap<String, [String; 3]>,
    /// Per check in `checks`: whether it must pass before the merge
    /// (#676, `checks::required`). `None`: not known.
    required: Vec<Option<bool>>,
    /// While checks run (#669, `checks::last_words`): what the PR waits
    /// on, at three lengths. Built when the checks arrive.
    last: Option<[String; 3]>,
    /// The widest name with its notes, 60 cells at most: measured when
    /// the checks arrive, never per frame.
    names: usize,
    replaced: usize,
    rows: Vec<Row>,
    /// The chosen row and the scroll (NEX-441).
    list: Rows<On>,
    /// What `b` chose for this view; `None`: `folded` says.
    fold: Option<bool>,
    /// A group has two or more checks that passed: `b` has work.
    foldable: bool,
    error: Option<String>,
    /// The first read on its way (NEX-255).
    wait: super::status::Wait,
    missing: bool,
    /// What the last key did, for the header (NEX-157).
    note: Option<Message>,
    /// The PR's detail read runs now (NEX-157).
    reading: bool,
    /// The user's time zone, for the log's times.
    tz: TimeZone,
    /// The `/` filter (NEX-389): the checks whose name, workflow or
    /// state holds the text, under their workflow's title.
    query: Option<filter_line::Literal>,
    /// The checks shown of all.
    passing: (usize, usize),
    /// Per check in `checks`: its group's title, and what `/` reads.
    groups: Vec<String>,
    searched: Vec<filter_line::Searched>,
    /// Checks a new read changed, not chosen yet, and their tints
    /// (NEX-409: the list's change marks, NEX-255), by the check, never
    /// by the row.
    marks: std::collections::HashSet<CheckId>,
    tints: std::collections::HashMap<CheckId, (Change, Cell<Option<i64>>)>,
    /// The last read changed more checks than `TINTS_AT_MOST`.
    burst: bool,
    /// Every check read since the view opened, with its latest outcome
    /// (`changes::checks`): a check that comes back is not new.
    seen: std::collections::HashMap<CheckId, Outcome>,
    /// The checks read for one head since the view opened, and what they
    /// were read with: the head, and whether the runs carry their event
    /// (without it, the same check has another ID).
    /// With each, whether no check of that read had an app: a read from
    /// before gic read apps (NEX-396).
    held: HashMap<CheckId, bool>,
    held_for: Option<(String, bool)>,
    /// Of `held`, those the newest whole read of that head does not hold,
    /// by name.
    gone: Vec<CheckId>,
}

/// More changed checks than this at once: no tints, a count (doc 39 §10).
const TINTS_AT_MOST: usize = 8;

/// The fixed columns of a check row: its state, duration and when.
const WORD: usize = 10;
const DUR: usize = 8;
const WHEN: usize = 16;
/// `pull_request_target`, the longest common event, fits.
const EVENT: usize = 19;
/// A name keeps this much before its notes (`checks::notes`) are cut.
const NAME_MIN: usize = 12;

/// The widths of a check row's columns for one width of screen.
#[derive(Debug, Clone, Copy)]
struct Columns {
    name: usize,
    bars: bool,
    event: usize,
}

/// From this width, a check's time shows as a bar against its median
/// (NEX-263); `BAR_W` cells of bar, `MEDIAN_W` of "median 4m 12s".
const BARS_FROM: usize = 110;
const BAR_W: usize = 20;
const MEDIAN_W: usize = 16;

/// How long a check ran: `42s`, `4m 12s`, `1h 03m`.
fn took(ms: i64) -> String {
    let s = ms.max(0) / 1_000;
    match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3_600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3_600, (s % 3_600) / 60),
    }
}

/// The group a check belongs to: its workflow, else other checks or
/// commit statuses.
fn group(c: &CheckRecord) -> String {
    match (c.kind, c.workflow.as_deref()) {
        // gic's own heads in muted capitals, as the other views' (NEX-259);
        // a workflow keeps its name as GitHub has it.
        (CheckKind::Status, _) => "COMMIT STATUSES".into(),
        (CheckKind::Run, Some(w)) => clean(w),
        (CheckKind::Run, None) => "OTHER CHECKS".into(),
    }
}

/// The check run's database ID from its key (`run:<id>`); `None` for a
/// commit status.
fn check_run(c: &CheckRecord) -> Option<u64> {
    c.key.strip_prefix("run:")?.parse().ok()
}

/// A GitHub Actions job: a check run with a workflow. Only it has a log
/// here, and a run to re-run.
fn has_log(c: &CheckRecord) -> bool {
    c.workflow.is_some() && check_run(c).is_some()
}

impl CiView {
    pub fn new(pr: PrSummary, tz: TimeZone) -> Self {
        Self {
            pr,
            detail: None,
            landing: None,
            checks: Vec::new(),
            times: Vec::new(),
            scale: 0,
            run_again: std::collections::HashMap::new(),
            required: Vec::new(),
            last: None,
            names: 0,
            replaced: 0,
            rows: Vec::new(),
            list: Rows::default(),
            error: None,
            wait: super::status::Wait::default(),
            missing: false,
            note: None,
            reading: false,
            tz,
            query: None,
            passing: (0, 0),
            groups: Vec::new(),
            searched: Vec::new(),
            marks: std::collections::HashSet::new(),
            tints: std::collections::HashMap::new(),
            burst: false,
            seen: std::collections::HashMap::new(),
            fold: None,
            foldable: false,
            held: HashMap::new(),
            held_for: None,
            gone: Vec::new(),
        }
    }

    /// The passing checks of a group are one row: as `b` left them, else
    /// while a check needs a look. When none does, a list of folds alone
    /// says nothing that the CHECKS line does not.
    fn folded(&self) -> bool {
        self.fold
            .unwrap_or_else(|| self.checks.iter().any(|(o, _)| o.needs_look()))
    }

    /// Where the passing checks of one group that start at `i` end; `i`
    /// when check `i` did not pass. They are next to each other: each
    /// group's checks are sorted by outcome.
    fn passed_to(&self, i: usize) -> usize {
        (i..self.checks.len())
            .find(|&n| self.checks[n].0 != Outcome::Passed || self.groups[n] != self.groups[i])
            .unwrap_or(self.checks.len())
    }

    /// The checks of this head that the newest read no longer holds
    /// (founder, 2026-12-10). Only two reads of one known head compare,
    /// and only a whole read can say that a check is gone: a cut one can
    /// only bring checks back. A failed read never comes here.
    fn note_gone(&mut self) {
        let Some(d) = &self.detail else {
            return;
        };
        let read_for = d.head_sha.clone().map(|head| (head, d.events_known));
        let whole = d.checks.len() as u64 >= d.checks_total;
        let listed: HashSet<CheckId> = self
            .checks
            .iter()
            .map(|(_, c)| gic_core::changes::check_id(c))
            .collect();
        let no_apps = listed.iter().all(|k| k.4.is_none());
        if read_for.is_none() || read_for != self.held_for {
            self.gone.clear();
            self.held = listed.into_iter().map(|k| (k, no_apps)).collect();
            self.held_for = read_for;
            return;
        }
        // A check from a read without apps is the same check with its app.
        // In a read with apps, no app is an app gic cannot see: another
        // check than one of the same name with an app.
        let bare: HashSet<CheckId> = listed.iter().map(gic_core::changes::without_app).collect();
        let held = &self.held;
        let here =
            |k: &CheckId| listed.contains(k) || (held.get(k) == Some(&true) && bare.contains(k));
        if whole {
            self.gone = held.keys().filter(|k| !here(k)).cloned().collect();
            self.gone
                .sort_by(|a, b| (&a.1, &a.2, &a.3).cmp(&(&b.1, &b.2, &b.3)));
        } else {
            self.gone.retain(|k| !here(k));
        }
        // A check whose app came is held once, as listed now.
        let replaced: Vec<CheckId> = (held.keys())
            .filter(|k| !listed.contains(*k) && here(k))
            .cloned()
            .collect();
        for k in &replaced {
            self.held.remove(k);
        }
        self.held.extend(listed.into_iter().map(|k| (k, no_apps)));
    }

    /// What a new read of the checks changed (NEX-409), by
    /// `changes::checks`: nothing before a check was seen.
    fn note_changes(&mut self) {
        let now: Vec<(Outcome, &CheckRecord)> = self.checks.iter().map(|(o, c)| (*o, c)).collect();
        let changed = gic_core::changes::checks(&mut self.seen, &now);
        let listed: std::collections::HashSet<CheckId> = self
            .checks
            .iter()
            .map(|(_, c)| gic_core::changes::check_id(c))
            .collect();
        self.marks.retain(|k| listed.contains(k));
        self.tints.retain(|k, _| listed.contains(k));
        let tinted = changed.len() <= TINTS_AT_MOST;
        self.burst = !tinted || (self.burst && !self.marks.is_empty());
        for (id, change) in changed {
            if tinted {
                self.tints.insert(id.clone(), (change, Cell::new(None)));
            }
            self.marks.insert(id);
        }
        self.chosen_is_seen();
    }

    /// The chosen check is seen, or each check of the chosen fold: its
    /// mark goes; its tint fades on (NEX-255).
    fn chosen_is_seen(&mut self) {
        if !self.marks.is_empty() {
            let seen = match self.rows.get(self.list.at()) {
                Some(Row::Check(i)) => *i..*i + 1,
                Some(Row::Passed(of)) => of.clone(),
                _ => 0..0,
            };
            for (_, c) in &self.checks[seen] {
                self.marks.remove(&gic_core::changes::check_id(c));
            }
        }
        if self.marks.is_empty() {
            self.burst = false;
        }
    }

    /// Check `id` has a change's mark: until the cursor was on it, and
    /// where the theme shows no colour for the rest of the visit, beside
    /// what was tinted (founder, 2026-12-10).
    fn marked(&self, id: &CheckId, t: &crate::theme::Theme) -> bool {
        self.marks.contains(id) || (t.marks_changes() && self.tints.contains_key(id))
    }

    /// A check's tint now, from the first frame that draws it.
    fn tint_now(
        &self,
        id: &CheckId,
        under: Option<ratatui::style::Color>,
        ctx: &Ctx<'_>,
    ) -> Option<ratatui::style::Color> {
        let (change, since) = self.tints.get(id)?;
        let start = since.get().unwrap_or_else(|| {
            since.set(Some(ctx.now_ms));
            ctx.now_ms
        });
        crate::fx::tint(*change, start, ctx.now_ms, under, ctx.theme).colour
    }

    /// Group the newest checks by workflow; a group with a worse check
    /// comes first. Keeps the cursor on the same check if it is still
    /// there.
    fn build(&mut self) {
        let Some(d) = &self.detail else {
            return;
        };
        let (sorted, replaced) = checks::newest_sorted(d);
        self.replaced = replaced;
        let mut groups: Vec<(String, Vec<(Outcome, CheckRecord)>)> = Vec::new();
        for (o, c) in sorted {
            let name = group(c);
            match groups.iter_mut().find(|(g, _)| *g == name) {
                Some((_, list)) => list.push((o, c.clone())),
                None => groups.push((name, vec![(o, c.clone())])),
            }
        }
        // The checks came worst first, so each group's first is its worst.
        groups.sort_by(|a, b| a.1[0].0.cmp(&b.1[0].0).then_with(|| a.0.cmp(&b.0)));
        self.checks.clear();
        self.groups.clear();
        self.searched.clear();
        for (name, list) in groups {
            for (o, c) in list {
                // What `/` reads (NEX-389): the name, the workflow and the
                // state, as the rows show them.
                self.searched.push(filter_line::Searched::new(vec![
                    clean(&c.name),
                    name.clone(),
                    checks::word(o, &c),
                ]));
                self.groups.push(name.clone());
                self.checks.push((o, c));
            }
        }
        let listed: Vec<(Outcome, &CheckRecord)> =
            self.checks.iter().map(|(o, c)| (*o, c)).collect();
        self.required = checks::required(&self.pr, d, &listed);
        self.last = checks::last_words(&listed, d, self.pr.details.as_ref());
        self.run_again = checks::run_again_words(&listed, &d.run_again)
            .into_iter()
            .map(|(workflow, words)| (clean(&workflow), words))
            .collect();
        self.names = listed
            .iter()
            .zip(&self.required)
            .map(|((_, c), required)| {
                let notes = checks::notes(*required, c);
                let notes = if notes.is_empty() {
                    0
                } else {
                    width(&notes) + 3
                };
                width(&clean(&c.name)) + notes
            })
            .max()
            .unwrap_or(0)
            .min(60);
        // NEX-263: each check's time and median, by its key.
        let medians: std::collections::HashMap<&str, CheckMedian> = d
            .checks
            .iter()
            .zip(&d.check_medians)
            .filter_map(|(c, m)| Some((c.key.as_str(), (*m)?)))
            .collect();
        self.times = self
            .checks
            .iter()
            .map(|(o, c)| {
                // A commit status has no run to time.
                let ran = match (c.kind, c.started_at_ms, c.completed_at_ms) {
                    (CheckKind::Status, ..) => None,
                    (_, Some(a), Some(b)) => Some(b - a),
                    (_, Some(a), None) => Some(d.checks_at_ms - a),
                    _ => None,
                }
                .filter(|ms| *ms >= 0);
                let median = medians.get(c.key.as_str()).copied();
                (ran, median.filter(|_| *o != Outcome::Skipped))
            })
            .collect();
        self.scale = self
            .times
            .iter()
            .filter_map(|(ran, m)| m.map(|m| m.ms.max(ran.unwrap_or(0))))
            .max()
            .unwrap_or(0);
        self.foldable = (0..self.checks.len()).any(|i| self.passed_to(i) > i + 1);
        self.note_gone();
        self.refilter(Gone::Place);
    }

    /// The rows: each group's title, then its checks that pass the `/`
    /// filter; a group with none goes. The filter hides rows only: the
    /// counts and facts stay on every check. It looks into the folds: with
    /// a text, nothing folds. The cursor keeps its check while it shows,
    /// on its fold while it does not, else `gone` says.
    fn refilter(&mut self, gone: Gone) {
        let q = filter_line::literal(self.query.as_ref());
        let fold = q.is_none() && self.folded();
        self.rows.clear();
        let mut shown = 0;
        let mut last: Option<&String> = None;
        let mut i = 0;
        while i < self.checks.len() {
            if !self.searched[i].passes(q.as_ref()) {
                i += 1;
                continue;
            }
            let group = &self.groups[i];
            if last != Some(group) {
                self.rows.push(Row::Group(group.clone()));
                last = Some(group);
            }
            // One passing check needs no fold: its own row says more.
            let end = if fold { self.passed_to(i) } else { i };
            let next = end.max(i + 1);
            self.rows.push(if next > i + 1 {
                Row::Passed(i..next)
            } else {
                Row::Check(i)
            });
            shown += next - i;
            i = next;
        }
        self.passing = (shown, self.checks.len());
        if !self.gone.is_empty() && (shown > 0 || self.checks.is_empty()) {
            if shown > 0 {
                self.rows.push(Row::Blank);
            }
            self.rows.push(Row::Gone);
        }
        let at = self.list.placed(
            gone,
            self.rows.len(),
            |i| self.rows[i].kind(),
            |on| self.row_of(on),
        );
        self.go(at);
    }

    /// The row that holds what the cursor was on: a check's own row, or
    /// the fold it is in; a group's fold, or the first check it showed.
    /// When none of them passes now, the group's first row: the row in its
    /// place can be another workflow's, and `R` would act there.
    fn row_of(&self, on: &On) -> Option<usize> {
        let k = match on {
            On::Check(k) => k,
            On::Passed(group) => {
                let mut first = None;
                for (at, r) in self.rows.iter().enumerate() {
                    let i = match r {
                        Row::Check(i) => *i,
                        Row::Passed(of) => of.start,
                        Row::Group(_) | Row::Blank | Row::Gone => continue,
                    };
                    if self.groups[i] != *group {
                        continue;
                    }
                    if self.checks[i].0 == Outcome::Passed {
                        return Some(at);
                    }
                    first = first.or(Some(at));
                }
                return first;
            }
        };
        // By what makes it the same check: a re-run's key differs.
        let same = (k.0, k.1.as_str(), k.2.as_deref(), k.3.as_deref(), k.4);
        let holds = |passes: &dyn Fn(&CheckRecord) -> bool| {
            self.rows.iter().position(|r| match r {
                Row::Check(i) => passes(&self.checks[*i].1),
                Row::Passed(of) => self.checks[of.clone()].iter().any(|(_, c)| passes(c)),
                Row::Group(_) | Row::Blank | Row::Gone => false,
            })
        };
        holds(&|c| gic_core::checks::same(c) == same).or_else(|| {
            // A check chosen before gic read apps has none (NEX-396).
            k.4.is_none()
                .then(|| {
                    holds(&|c| {
                        gic_core::changes::without_app(&gic_core::changes::check_id(c)) == *k
                    })
                })
                .flatten()
        })
    }

    /// The cursor on row `at`: its check is seen. On a fold that took the
    /// chosen check in, that check stays chosen: the fold gives it back.
    fn go(&mut self, at: Option<usize>) {
        let key = at.and_then(|at| match self.rows.get(at)? {
            Row::Check(i) => Some(On::Check(gic_core::changes::check_id(&self.checks[*i].1))),
            Row::Passed(of) => {
                let kept = self
                    .list
                    .key()
                    .filter(|on| matches!(on, On::Check(_)) && self.row_of(on) == Some(at));
                Some(
                    kept.cloned()
                        .unwrap_or_else(|| On::Passed(self.groups[of.start].clone())),
                )
            }
            Row::Group(_) | Row::Blank | Row::Gone => None,
        });
        self.list.put(at, key);
        self.chosen_is_seen();
    }

    /// `j`, `k`, the ends and the pages.
    fn move_by(&mut self, code: KeyCode) {
        let at = self
            .list
            .moved(code, self.rows.len(), |i| self.rows[i].kind());
        self.go(at);
    }

    /// A job of `c`'s workflow did not pass, as stored: one may be there
    /// to re-run. A job still running or not known counts; only passed
    /// and skipped jobs do not (NEX-280).
    fn failed_in(&self, c: &CheckRecord) -> bool {
        self.checks.iter().any(|(o, other)| {
            other.kind == CheckKind::Run
                && other.workflow == c.workflow
                && !matches!(o, Outcome::Passed | Outcome::Skipped)
        })
    }

    /// A step of the `/` filter (NEX-389): the cursor stays on its check
    /// while it shows.
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        match step {
            filter_line::Step::Changed => self.refilter(Gone::First),
            filter_line::Step::Cleared => {
                self.query = None;
                self.refilter(Gone::Place);
            }
            filter_line::Step::Move(code) => self.move_by(code),
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    /// The check the cursor is on.
    fn chosen(&self) -> Option<&CheckRecord> {
        self.check_at(self.list.at())
    }

    fn check_at(&self, row: usize) -> Option<&CheckRecord> {
        match self.rows.get(row)? {
            Row::Check(i) => self.checks.get(*i).map(|(_, c)| c),
            Row::Group(_) | Row::Passed(_) | Row::Blank | Row::Gone => None,
        }
    }

    /// The cursor is on a check or on a fold.
    fn on_item(&self) -> bool {
        let row = self.rows.get(self.list.at());
        row.is_some_and(|r| r.kind() == Kind::Item)
    }

    /// The header: the PR, and what the checks' state is and how old.
    /// `cols`: its width.
    fn header(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out = vec![Line::from(vec![
            Span::styled(format!(" {} ", self.pr.pr_ref), t.body),
            Span::styled(clean(&self.pr.title), t.title),
        ])];
        // The header says it failed; here is why.
        if let Some(e) = &self.error {
            out.push(super::form::failed(&format!("detail sync failed: {e}"), t));
        }
        let Some(d) = &self.detail else {
            // As the PR view says it (review of #862).
            if self.missing {
                let back = ("esc", "goes back, where r syncs");
                out.extend(super::form::missing(
                    "Not in this account's cache",
                    back,
                    cols,
                    t,
                ));
            } else if self.error.is_none() {
                out.push(super::form::waiting(&self.wait, "the checks", ctx));
            }
            return out;
        };
        let row = self.pr.details.as_ref();
        let shown: Vec<(Outcome, &CheckRecord)> =
            self.checks.iter().map(|(o, c)| (*o, c)).collect();
        let age = format!("as of {}", crate::format::ago(ctx.now_ms, d.checks_at_ms));
        let mut summary = checks::summary_line(
            &shown,
            &self.required,
            self.replaced,
            row,
            Some(age),
            checks::no_checks(d, row, ctx.now_ms),
            t,
        );
        // Before how old the read is: its last span.
        if !self.gone.is_empty() {
            let gone = super::status::count(self.gone.len() as u64, "check", "checks");
            let at = summary.spans.len().saturating_sub(1);
            summary.spans.splice(
                at..at,
                [
                    Span::styled(" · ", t.muted),
                    Span::styled(format!("{gone} gone"), t.warn),
                ],
            );
        }
        // NEX-409: a read changed too many checks to tint them.
        if self.burst && !self.marks.is_empty() {
            summary.push_span(Span::styled(
                format!(" · {} {} new", t.icons.mark, self.marks.len()),
                t.new,
            ));
        }
        // Wrapped as the PR view's: the age keeps the word before it
        // (NEX-251).
        out.extend(super::pr_detail::hang(summary, cols));
        out.extend(checks::head_note(d, row, t));
        out.extend(checks::waiting_note(row, t));
        out.extend(self.red_after_merge(ctx));
        // #669: what the running checks wait on.
        if let Some(words) = &self.last {
            out.push(checks::last_line(words, cols, t));
        }
        out.extend(checks::cut_note(
            d.checks.len(),
            d.checks_total,
            "checks",
            t,
        ));
        // #676: a row with no `required` is then not "not required".
        out.extend(checks::required_unknown(&self.required, t));
        out
    }

    /// The commit this PR landed as, its newest: its runs are not among
    /// these checks.
    fn landed(&self) -> Option<&LandedRow> {
        let commits = &self.landing.as_ref()?.commits;
        commits.first().filter(|c| !c.oid.is_empty())
    }

    /// CI failed on the branch after the merge: the checks here are of the
    /// PR's head, and can all have passed.
    fn red_after_merge(&self, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let t = ctx.theme;
        let row = self.landed().filter(|r| r.ci_at(ctx.now_ms) == Ci::Fail)?;
        let branch = self.landing.as_ref()?.branch.as_deref();
        let on = branch.map_or_else(|| "the default branch".to_owned(), clean);
        let names: Vec<String> = row.failed.iter().map(|n| clean(n)).collect();
        let names = match names.is_empty() {
            true => String::new(),
            false => format!(" ({})", names.join(", ")),
        };
        let mut line = Line::from(vec![
            Span::raw(" "),
            Span::styled(t.icons.bad, t.alert),
            Span::styled(format!(" CI failed on {on} after the merge{names}"), t.body),
        ]);
        if !self.typing() {
            line.push_span(Span::styled(" · ", t.muted));
            line.push_span(Span::styled("C", t.key));
            line.push_span(Span::styled(" opens those runs", t.muted));
        }
        Some(line)
    }

    /// A workflow group's title, faint, and after it what its runs on the
    /// default branch say about running it again (#669): the longest of
    /// its three lengths that fits `cols`, else the shortest cut.
    fn group_line(&self, name: &str, cols: usize, t: &crate::theme::Theme) -> Line<'static> {
        let head = format!("  {name}");
        let Some(words) = self.run_again.get(name) else {
            return Line::styled(head, t.head());
        };
        let room = cols.saturating_sub(width(&head) + 2);
        let text = words
            .iter()
            .find(|w| width(w) <= room)
            .cloned()
            .unwrap_or_else(|| fit(&words[2], room, t.icons.ellipsis));
        Line::from(vec![
            Span::styled(head, t.head()),
            Span::styled(format!("  {text}"), t.muted),
        ])
    }

    /// The columns for `cols` cells: the name's width, the bars (from
    /// `BARS_FROM`, when a check has a median), and the event's width (0:
    /// no room).
    fn columns(cols: usize, names: usize, medians: bool) -> Columns {
        let bars = medians && cols >= BARS_FROM;
        let fixed =
            4 + 1 + WORD + 1 + DUR + 2 + WHEN + if bars { 2 + BAR_W + 2 + MEDIAN_W } else { 0 };
        let event = if cols >= fixed + 30 + 2 + EVENT {
            EVENT
        } else {
            0
        };
        let room = cols.saturating_sub(fixed + event + usize::from(event > 0) * 2);
        Columns {
            name: names.min(room).max(8),
            bars,
            event,
        }
    }

    /// The column heads, faint, over the rows' columns (NEX-259).
    fn heads(c: Columns, t: &crate::theme::Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let mut text = format!(
            "    {} {} {}",
            fit("NAME", c.name, ell),
            fit("STATE", WORD, ell),
            right("TIME", DUR, ell)
        );
        if c.bars {
            text.push_str(&format!(
                "  {}  {}",
                fit("AGAINST THE MEDIAN", BAR_W, ell),
                fit("", MEDIAN_W, ell)
            ));
        }
        text.push_str(&format!("  {}", fit("WHEN", WHEN, ell)));
        if c.event > 0 {
            text.push_str(&format!("  {}", fit("EVENT", c.event, ell)));
        }
        Line::styled(text.trim_end().to_owned(), t.faint)
    }

    /// The checks of a group that passed, as one row (founder,
    /// 2026-12-10). `hint`: the first such row names the key.
    fn passed_line(
        n: usize,
        hint: bool,
        lead: Span<'static>,
        t: &crate::theme::Theme,
    ) -> Line<'static> {
        let hint = if hint { " · b shows them" } else { "" };
        Line::from(vec![
            lead,
            Span::raw(" "),
            Span::styled(t.icons.ok, t.good),
            Span::styled(format!(" {n} passed{hint}"), t.muted),
        ])
    }

    /// The names of the checks that are gone, on one row of `cols` cells;
    /// those that do not fit are counted. A name that two checks of the
    /// head have comes with its workflow, as the CI board writes it.
    fn gone_line(&self, cols: usize, t: &crate::theme::Theme) -> Line<'static> {
        let named = |k: &CheckId| {
            let name = clean(&k.1);
            match k.2.as_deref() {
                Some(w) if self.held.keys().filter(|h| h.1 == k.1).count() > 1 => {
                    format!("{name} · {}", clean(w))
                }
                _ => name,
            }
        };
        let mut text = "  gone since you opened this: ".to_owned();
        for (i, k) in self.gone.iter().enumerate() {
            let left = self.gone.len() - i;
            let name = format!("{}{}", if i > 0 { ", " } else { "" }, named(k));
            let more = format!(", +{left} more");
            // Room for the count of the names after it.
            let after = if left > 1 { width(&more) } else { 0 };
            if i > 0 && width(&text) + width(&name) + after > cols {
                text.push_str(&more);
                break;
            }
            text.push_str(&name);
        }
        if width(&text) > cols {
            text = fit(&text, cols, t.icons.ellipsis);
        }
        Line::styled(text, t.warn)
    }

    /// `c`: the columns (`columns`). From `BARS_FROM` columns, after the
    /// duration: a bar of the time against `scale` and the check's median
    /// (NEX-263); no bar with no median, and neither for a skipped check
    /// (founder, 2026-12-10), whose name and time are muted too.
    /// `lead`: the first cell, the cursor or a change's mark.
    /// `required`: `checks::required` of the check; with the attempt it
    /// comes after the name, in the name's column (#676).
    #[allow(clippy::too_many_arguments)]
    fn check_line(
        o: Outcome,
        c: &CheckRecord,
        required: Option<bool>,
        time: (Option<i64>, Option<CheckMedian>),
        scale: i64,
        cols: Columns,
        lead: Span<'static>,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let t = ctx.theme;
        let ell = t.icons.ellipsis;
        let (glyph, style) = checks::mark(o, t);
        let word = checks::word(o, c);
        // A running run: its time up to the read, as its bar (NEX-285).
        // A commit status has no run to time: its start is its latest
        // post, which a new "pending" resets. Blank when a start is not
        // known or comes after the end (clock skew): never a guess.
        let dur = match (c.kind, c.started_at_ms, c.completed_at_ms) {
            (_, Some(a), Some(b)) if b >= a => took(b - a),
            (CheckKind::Run, Some(_), None) if o == Outcome::Running => {
                time.0.map_or_else(String::new, took)
            }
            _ => String::new(),
        };
        let when = checks::when(o, c, ctx.now_ms);
        let event = c.event.as_deref().map(clean).unwrap_or_default();
        // "› ✗ " then name, state, duration, when, and the event if room:
        // the cursor in the first cell, as in the list (NEX-288).
        let (bars, event_w, name_w) = (cols.bars, cols.event, cols.name);
        // The name keeps `NAME_MIN` cells; the notes get the rest, cut.
        let notes = checks::notes(required, c);
        let notes_w = if notes.is_empty() {
            0
        } else {
            (width(&notes) + 3).min(name_w.saturating_sub(NAME_MIN))
        };
        let text = if o == Outcome::Skipped {
            t.muted
        } else {
            ratatui::style::Style::new()
        };
        let mut spans = vec![
            lead,
            Span::styled(" ", t.accent),
            Span::styled(glyph, style),
            Span::raw(" "),
            Span::styled(fit(&clean(&c.name), name_w - notes_w, ell), text),
        ];
        if notes_w > 0 {
            spans.push(Span::styled(
                fit(&format!(" · {notes}"), notes_w, ell),
                t.muted,
            ));
        }
        spans.extend([
            Span::raw(" "),
            Span::styled(fit(&word, WORD, ell), style),
            Span::raw(" "),
            Span::styled(right(&dur, DUR, ell), text),
        ]);
        if bars {
            let fill = t.icons.bars.last().copied().unwrap_or("#");
            let cells = match time.0.filter(|_| time.1.is_some()) {
                Some(ms) if ms > 0 && scale > 0 => {
                    let n = (ms as f64 / scale as f64 * BAR_W as f64).ceil() as usize;
                    n.clamp(1, BAR_W)
                }
                _ => 0,
            };
            let median = match time.1 {
                Some(m) => format!("median {}", took(m.ms)),
                None if c.kind == CheckKind::Run && o != Outcome::Skipped => {
                    "median not known".to_owned()
                }
                None => String::new(),
            };
            spans.push(Span::raw("  "));
            spans.push(Span::styled(fill.repeat(cells), style));
            spans.push(Span::raw(" ".repeat(BAR_W - cells)));
            spans.push(Span::raw("  "));
            spans.push(Span::styled(fit(&median, MEDIAN_W, ell), t.muted));
        }
        spans.push(Span::raw("  "));
        spans.push(Span::styled(fit(&when, WHEN, ell), t.muted));
        if event_w > 0 {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(fit(&event, event_w, ell), t.muted));
        }
        Line::from(spans)
    }
}

impl Component for CiView {
    fn name(&self) -> &'static str {
        NAME
    }

    /// The wait label's next step, while the first read is on its way
    /// (NEX-255), and a tint's next step (NEX-409).
    fn next_frame_ms(&self, now_ms: i64, t: &crate::theme::Theme) -> Option<i64> {
        let wait = (self.detail.is_none() && self.error.is_none() && !self.missing)
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten();
        self.tints
            .values()
            .filter_map(|(change, since)| {
                crate::fx::tint(*change, since.get()?, now_ms, None, t).next_ms
            })
            .chain(wait)
            .min()
    }

    fn take_message(&mut self) -> Option<Message> {
        self.note.take()
    }

    /// How fresh the checks are: the PR's detail read (NEX-157).
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        Fresh {
            at_ms: self.detail.as_ref().map(|d| d.fetched_at_ms),
            reading: self.reading,
            connecting: false,
            failed: self.error.as_ref().map(|_| super::status::SYNC_FAILED),
            stale_after_ms: super::pr_list::STALE_AFTER_MS,
            ended_ms: None,
            no_age: None,
            no_age_short: None,
        }
        .line(ctx)
    }

    fn available(&self, index: usize) -> bool {
        match index {
            BROWSE => self.pr.id.number > 0,
            // No check yet (they load, or the PR has none), or none the
            // filter shows: nothing to move to (NEX-280).
            MOVE | PAGE | ENDS => self.passing.0 > 0,
            FILTER => !self.checks.is_empty(),
            CLEAR => self.query.is_some(),
            // `/` opens the folds while it has a text.
            MERGED => self.landed().is_some(),
            FOLD => self.foldable && self.query.as_ref().is_none_or(|q| q.applied().is_empty()),
            LOG => self.chosen().is_some_and(has_log),
            // A GitHub Actions job names the run to re-run; a run whose
            // jobs all passed has nothing to re-run (NEX-280).
            RERUN => self
                .chosen()
                .is_some_and(|c| has_log(c) && self.failed_in(c)),
            _ => true,
        }
    }

    /// `enter` on another check says it has no log here, and on a fold
    /// which key opens it; `R` on a run whose jobs all passed asks GitHub,
    /// which says nothing failed.
    fn answers(&self, index: usize) -> bool {
        match index {
            LOG => self.on_item(),
            RERUN => self.chosen().is_some_and(has_log),
            _ => false,
        }
    }

    /// Enter and `R` keep their cells on a check they cannot use while
    /// another check can: a job with a log, a job that did not pass.
    /// With none, they drop out.
    fn reserved(&self, index: usize) -> bool {
        let any = |f: &dyn Fn(&(Outcome, CheckRecord)) -> bool| self.checks.iter().any(f);
        self.on_item()
            && match index {
                LOG => any(&|(_, c)| has_log(c)),
                RERUN => {
                    any(&|(o, c)| has_log(c) && !matches!(o, Outcome::Passed | Outcome::Skipped))
                }
                _ => false,
            }
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::of_pr("checks", &self.pr.id))
    }

    /// NEX-291: how many checks, and how many fail and run now: the
    /// newest run of each, as the counts line says them.
    fn facts(&self, ctx: &Ctx<'_>) -> Vec<Fact> {
        let row = self.pr.details.as_ref();
        let Some(d) = self
            .detail
            .as_ref()
            .filter(|d| !checks::withheld(d))
            .filter(|_| checks::counts_known(self.checks.len(), row, ctx.now_ms))
        else {
            return ["checks", "failing", "running"]
                .map(|l| Fact::new(l, NOT_KNOWN))
                .to_vec();
        };
        let n = self.checks.len();
        let count = |o: Outcome| self.checks.iter().filter(|(x, _)| *x == o).count();
        // The host cut the list: more checks than these.
        let all = if d.checks_total > d.checks.len() as u64 {
            format!("{n}, more not read")
        } else {
            n.to_string()
        };
        // As `checks::head_note`: the checks are for an older commit than
        // the PR's head now. Every count is that commit's.
        let old = checks::head_note(d, row, ctx.theme).is_some();
        let mut facts = vec![
            // The header names the older head and a cut list.
            Fact::new("checks", all).old_head(old).rest_on_screen(),
            Fact::new("failing", count(Outcome::Failed).to_string()),
            Fact::new("running", count(Outcome::Running).to_string()),
        ];
        for f in &mut facts {
            f.warn = old;
        }
        facts
    }

    /// Opening the view asks for the PR's detail and keeps it fresh.
    fn reopen(&self) -> Option<Command> {
        Some(Command::Open(self.pr.id.clone()))
    }

    /// Back after a leave (`]`, `-`) is a new visit: what was gone or
    /// changed in the one before is not marked in this one.
    fn revived(&mut self, _left: u64) {
        self.tints.clear();
        self.marks.clear();
        self.burst = false;
        self.gone.clear();
        self.held.clear();
        self.held_for = None;
        self.refilter(Gone::Place);
    }

    /// As the PR view: its PR's updates reach it while hidden.
    fn on_back(&self) -> Option<Command> {
        None
    }

    fn chosen_pr(&self) -> Option<&gic_core::cache::PrSummary> {
        Some(&self.pr)
    }

    fn subject(&self) -> Subject<'_> {
        Subject {
            detail: self.detail.as_ref(),
            landing: self.landing.as_ref(),
            ..Subject::of_pr(&self.pr)
        }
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
                let step = q.key(key, &Values::default());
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

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        match (index, key.code) {
            (PR, _) => return Action::Open(Box::new(self.pr.clone())),
            (MOVE | ENDS | PAGE, code) => self.move_by(code),
            (SYNC, _) => return Action::Send(Command::Refresh),
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (FOLD, _) => {
                self.fold = Some(!self.folded());
                self.refilter(Gone::Place);
            }
            (MERGED, _) => {
                if let Some(row) = self.landed() {
                    let runs = super::landed::runs_of(row, self.tz.clone());
                    return Action::Push(Box::new(runs));
                }
            }
            (CLEAR, _) => {
                self.query = None;
                self.refilter(Gone::Place);
            }
            // The run the chosen job belongs to; the app asks before sending.
            (RERUN, _) => {
                if let Some(job_id) = self.chosen().and_then(check_run) {
                    return Action::Send(Command::PrepareRerun {
                        pr: self.pr.id.clone(),
                        job_id,
                    });
                }
            }
            // Only a GitHub Actions job has a log here: a check run with a
            // workflow.
            (LOG, _) => {
                let Some(c) = self.chosen() else {
                    if self.on_item() {
                        self.note = Some(Message::info("b shows the checks that passed"));
                    }
                    return Action::Consumed;
                };
                match (c.workflow.is_some(), check_run(c)) {
                    (true, Some(job_id)) => {
                        return Action::Push(Box::new(super::log::LogView::new(
                            self.pr.pr_ref.full_name.clone(),
                            self.pr.pr_ref.number,
                            job_id,
                            c.clone(),
                            self.tz.clone(),
                        )));
                    }
                    _ => {
                        self.note = Some(Message::info(
                            "only GitHub Actions jobs have a log here; o opens this check",
                        ));
                    }
                }
            }
            // The PR's Checks tab, on the chosen check run if it is one.
            (BROWSE, _) => {
                return Action::Send(Command::Browse(Page::Checks {
                    repo: self.pr.pr_ref.full_name.clone(),
                    number: self.pr.id.number,
                    check_run: self.chosen().and_then(check_run),
                }));
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Pr(view) if view.summary.id == self.pr.id => {
                self.pr = view.summary.clone();
                self.detail.clone_from(&view.detail);
                self.landing.clone_from(&view.landing);
                self.error = None;
                self.missing = false;
                self.build();
                self.note_changes();
            }
            Update::DetailFailed { id, message, .. } if *id == self.pr.id => {
                self.error = Some(message.clone());
            }
            Update::PrMissing(id) if *id == self.pr.id => self.missing = true,
            Update::Reading(r) => self.reading = r.pr.as_ref() == Some(&self.pr.id),
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        // Long notes wrap; nothing in the header is cut.
        let cols = usize::from(area.width.max(1));
        // A long line goes on under its own indent (NEX-259).
        let head: Vec<Line<'static>> = self
            .header(ctx, cols)
            .iter()
            .flat_map(|l| wrap_indented(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        if self.detail.is_none() {
            return;
        }
        let t = ctx.theme;
        // The filter's row at the bottom, as the lists' (NEX-159): what it
        // hides is always counted.
        let body = match &self.query {
            Some(q) if q.shown() => {
                let [body, row] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                q.render_row(frame, row, t, &Values::default(), self.passing);
                body
            }
            _ => body,
        };
        if self.rows.is_empty() {
            let line = match &self.query {
                Some(q) if !self.checks.is_empty() => form::no_match("check", q.text(), "", &[], t),
                _ => form::says("No checks to list", &[("r", "syncs the PR")], t),
            };
            form::draw(frame, body, vec![line]);
            return;
        }
        let cols = usize::from(body.width);
        let medians = self.times.iter().any(|(_, m)| m.is_some());
        let c = Self::columns(cols, self.names, medians);
        // No heads over the line that names what is gone alone.
        let body = if self.passing.0 > 0 {
            let [heads, body] =
                Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
            frame.render_widget(crate::components::text::Row(Self::heads(c, t)), heads);
            body
        } else {
            body
        };
        let height = usize::from(body.height);
        // A row's check by what makes it the same check, only while a
        // change is marked or tinted.
        let changed = !self.marks.is_empty() || !self.tints.is_empty();
        // The cursor in the first cell, as in the list; else the mark of a
        // change (NEX-409).
        let lead = |chosen: bool, marked: bool| {
            if chosen {
                Span::styled(t.icons.cursor, t.accent)
            } else if marked {
                Span::styled(t.icons.mark, t.new)
            } else {
                Span::styled(" ", t.accent)
            }
        };
        // While `/` takes the keys, `b` is a letter: no fold names it.
        let first_fold = (self.rows.iter())
            .position(|r| matches!(r, Row::Passed(_)))
            .filter(|_| !self.typing());
        let window = self
            .list
            .window(height, self.rows.len(), |i| self.rows[i].kind(), |_| 1);
        let top_row = window.start;
        let lines: Vec<Line> = window
            .map(|at| (at, &self.rows[at]))
            .map(|(at, row)| match row {
                // Over the glyphs, as landed's day heads (NEX-288).
                Row::Group(name) => self.group_line(name, cols, t),
                Row::Blank => Line::raw(""),
                Row::Gone => self.gone_line(cols, t),
                Row::Passed(of) => {
                    let chosen = at == self.list.at();
                    let marked = changed
                        && self.checks[of.clone()]
                            .iter()
                            .any(|(_, c)| self.marked(&gic_core::changes::check_id(c), t));
                    let lead = lead(chosen, marked);
                    let line = Self::passed_line(of.len(), first_fold == Some(at), lead, t);
                    if chosen {
                        ctx.select_row(body, at - top_row);
                        filled(line, cols).style(t.selected)
                    } else {
                        line
                    }
                }
                Row::Check(i) => {
                    let (o, check) = &self.checks[*i];
                    let time = self.times.get(*i).copied().unwrap_or((None, None));
                    let chosen = at == self.list.at();
                    let id = changed.then(|| gic_core::changes::check_id(check));
                    let lead = lead(chosen, id.as_ref().is_some_and(|id| self.marked(id, t)));
                    let required = self.required.get(*i).copied().flatten();
                    let line =
                        Self::check_line(*o, check, required, time, self.scale, c, lead, ctx);
                    let (line, under) = if chosen {
                        ctx.select_row(body, at - top_row);
                        (filled(line, cols).style(t.selected), t.selected.bg)
                    } else {
                        (line, None)
                    };
                    match id.and_then(|id| self.tint_now(&id, under, ctx)) {
                        // The tint covers the row too, as the list's.
                        Some(colour) => {
                            let line = filled(line, cols);
                            let style = line.style.bg(colour);
                            line.style(style)
                        }
                        None => line,
                    }
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}

#[cfg(test)]
mod tests {
    use super::took;

    #[test]
    fn a_duration_reads_short() {
        assert_eq!(took(42_000), "42s");
        assert_eq!(took(252_000), "4m 12s");
        assert_eq!(took(3_780_000), "1h 03m");
        assert_eq!(took(-5), "0s");
    }
}
