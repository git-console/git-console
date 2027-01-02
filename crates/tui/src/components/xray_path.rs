//! `:xray path` and `T` on a file (NEX-234): one path of a repo, in
//! foldable sections (founder, 2026-10-27): open PRs that touch it, PRs
//! merged on it, its owners and recent hands, and files that change
//! with it. Each section heading says how whole it is and how old.
//! Enter opens a PR, folds a heading, or opens the path view of a file
//! that changes with it.

use std::sync::Arc;

use crossterm::event::KeyCode;
use gic_core::cache::PrSummary;
use gic_core::complete::Values;
use gic_core::grammar::PrTarget;
use gic_core::landed::{Placement, Release, RevertLink};
use gic_core::session::{Command, Update};
use gic_core::web::Page;
use gic_core::xray::path::{Ask, FolderRule, PathKind, State, Verdict, View};
use gic_proto::{AuthorKind, Mergeable};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::filter_line::{self, FilterLine};
use super::landed::{TITLE_MIN, share_title};
use super::rows::{Gone, Kind, Rows};
use super::status::{Fresh, Message, NOT_KNOWN, count as plural};
use super::text::{clean, filled, fit, fit_middle, tagged, width, wrap_line};
use super::{Component, Ctx, Fact};
use crate::action::{Action, Goal};
use crate::event::AppEvent;
use crate::format::{AGO_W, ago};
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::{PrAt, Subject};
use crate::theme::Icons;

pub const NAME: &str = "path";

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
        label: "open, or fold a section",
        priority: 1,
        group: Group::Navigate,
        short: "open",
    },
    Entry {
        keys: &[Key::char('{'), Key::char('}')],
        hint: "{/}",
        label: "previous/next section",
        priority: 3,
        group: Group::Navigate,
        short: "sections",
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
        label: "sync",
        priority: 2,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 4,
        group: Group::Act,
        short: "browser",
    },
    crate::keys::COPY,
    // NEX-289: an open or merged PR's diff and checks, as in the list.
    crate::keys::DIFF,
    crate::keys::CHECKS,
    // NEX-349: as `m` in activity and landed: older data, here a longer
    // window of merged PRs.
    Entry {
        keys: &[Key::char('m')],
        hint: "m",
        label: "older: a longer window of merges",
        priority: 3,
        group: Group::View,
        short: "older",
    },
    // NEX-389: the list's `/`, one literal text as the diff's: a path
    // holds `-` and `/`. Every section shows its matches, folded or not.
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
    crate::keys::ROW_XRAY,
];

const MOVE: usize = 0;
const OPEN: usize = 1;
const SECTION: usize = 2;
const ENDS: usize = 3;
const PAGE: usize = 4;
const READ: usize = 5;
const BROWSE: usize = 6;
const DIFF: usize = 8;
const CHECKS: usize = 9;
const OLDER: usize = 10;
const FILTER: usize = 11;
const CLEAR: usize = 12;
const XRAY: usize = 13;

/// `d`, `C` and `T` on a row with a PR (`Component::row_verbs`).
const VERBS: &[(usize, Goal)] = &[
    (DIFF, Goal::Diff),
    (CHECKS, Goal::Checks),
    (XRAY, Goal::Xray),
];

/// The author's cells in a PR row at most.
const AUTHOR_CELLS: usize = 18;
/// A PR row's cells before its number: the indent, the mark, a space.
const LEAD: usize = 5;

/// The widest value of each column of the PR rows, measured when the
/// rows change (`build`), never in `render` (NEX-288).
#[derive(Debug, Clone, Copy, Default)]
struct Widest {
    number: usize,
    facts: usize,
    author: usize,
    /// A folder's rules: the line, and the pattern of the first rules
    /// and of all.
    rule_line: usize,
    pattern_first: usize,
    pattern: usize,
}

/// The cells of each column of a PR row (NEX-349): open and merged PRs
/// share one grid, so titles, facts and authors each start in one
/// column. The title takes the rest; 0: not shown.
#[derive(Debug, Clone, Copy)]
struct Columns {
    title: usize,
    author: usize,
}

impl Columns {
    /// The author gives way first to keep the title `TITLE_MIN`, as
    /// landed's extra columns; the facts never do. From `ROOMY` the
    /// title stops at `TITLE_CAP` and the row ends sooner (NEX-283).
    fn new(cols: usize, w: Widest) -> Self {
        let fixed = LEAD + w.number + 2 + 2 + w.facts + 2 + AGO_W;
        let mut c = Self {
            title: 0,
            author: w.author.min(AUTHOR_CELLS),
        };
        if cols.saturating_sub(fixed + c.author + 2) < TITLE_MIN {
            c.author = 0;
        }
        let gap = if c.author > 0 { 2 } else { 0 };
        let mut title = cols.saturating_sub(fixed + c.author + gap);
        share_title(cols, &mut title, &mut []);
        c.title = title;
        c
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sec {
    Open,
    Merged,
    Owners,
    Hands,
    Co,
}

const SECTIONS: [Sec; 5] = [Sec::Open, Sec::Merged, Sec::Owners, Sec::Hands, Sec::Co];

/// The rules of a folder shown before Enter on the row after them
/// (founder, 2027-01-02).
const RULES_SHOWN: usize = 5;

/// How the owners row reads.
#[derive(Debug, Clone, Copy)]
enum Tone {
    Body,
    Muted,
    Warn,
}

/// A chosen row by what it shows (`PathView::pick_of`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pick {
    Head(Sec),
    Pr(gic_proto::PrId),
    Merged(u64),
    Co(String),
    /// A rule by its line.
    Rule(usize),
    MoreRules,
}

/// One row of the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Head(Sec),
    Open(usize),
    NotKnown(usize),
    Merged(usize),
    /// Merged PRs whose cut file list may hold the path.
    Cut,
    Owners,
    /// How a folder's rules decide.
    RulesNote,
    /// A rule that can decide for files in the folder.
    Rule(usize),
    /// Enter shows all the folder's rules, or the first ones again.
    MoreRules,
    Hand(usize),
    Co(usize),
    /// Nothing in a section, and why.
    Empty(Sec),
    /// The filter hides this many rows of a section (NEX-389).
    Hidden(usize),
    Blank,
}

impl Row {
    /// The cursor stops on a section's heading too: Enter folds it.
    fn kind(self) -> Kind {
        match self {
            Self::Head(_)
            | Self::Open(_)
            | Self::NotKnown(_)
            | Self::Merged(_)
            | Self::Co(_)
            | Self::Rule(_)
            | Self::MoreRules => Kind::Item,
            _ => Kind::Text,
        }
    }

    /// The row is a PR: open, or merged on the path.
    fn pr(self) -> bool {
        matches!(self, Self::Open(_) | Self::NotKnown(_) | Self::Merged(_))
    }
}

pub struct PathView {
    ask: Ask,
    /// The viewer's login, once the account is known (NEX-441).
    me: Option<String>,
    view: Option<Arc<View>>,
    error: Option<String>,
    /// The first read on its way (NEX-255).
    wait: super::status::Wait,
    reading: bool,
    folded: [bool; 5],
    /// All the rules of a folder show, not only the first.
    all_rules: bool,
    rows: Vec<Row>,
    /// The chosen row and the scroll (NEX-441).
    list: Rows<Pick>,
    note: Option<Message>,
    widest: Widest,
    /// The `/` filter (NEX-389), and the rows that pass it of all.
    query: Option<filter_line::Literal>,
    passing: (usize, usize),
    /// Per section: its rows and the texts `/` reads of each (`prepare`).
    searched: Vec<Vec<(Row, filter_line::Searched)>>,
}

impl PathView {
    pub fn new(ask: Ask) -> Self {
        Self {
            ask,
            me: None,
            view: None,
            error: None,
            wait: super::status::Wait::default(),
            reading: false,
            folded: [false; 5],
            all_rules: false,
            rows: Vec::new(),
            list: Rows::default(),
            note: None,
            widest: Widest::default(),
            query: None,
            passing: (0, 0),
            searched: Vec::new(),
        }
    }

    /// A filter with text applies: every section shows its matches,
    /// folded or not, as the diff's files pane shows a folded file.
    fn filtering(&self) -> bool {
        self.query.as_ref().is_some_and(|q| !q.applied().is_empty())
    }

    /// The texts row `row` shows, cleaned, for the filter: numbers,
    /// titles, people and paths.
    fn texts(v: &View, row: Row) -> Vec<String> {
        // The login, also where the row says "you".
        let author = |a: Option<&str>| super::text::author(a, AuthorKind::Unknown, None);
        let pr = |p: &PrSummary| {
            vec![
                format!("#{}", p.pr_ref.number),
                clean(&p.title),
                author(p.author_login.as_deref()),
            ]
        };
        match row {
            Row::Open(i) => pr(&v.open.prs[i].pr),
            Row::NotKnown(i) => pr(&v.open.not_known[i].pr),
            Row::Merged(i) => {
                let r = &v.merged.rows[i];
                vec![
                    format!("#{}", r.pr.number),
                    clean(&r.pr.title),
                    author(r.pr.author.as_deref()),
                ]
            }
            Row::Owners => vec![Self::owners_text(&v.owners).0],
            Row::Rule(i) => Self::rules(v).get(i).map_or_else(Vec::new, |r| {
                let owners = r.owners.iter().map(|o| clean(o));
                std::iter::once(clean(&r.pattern)).chain(owners).collect()
            }),
            Row::Hand(i) => vec![clean(&v.hands[i].login)],
            Row::Co(i) => vec![clean(&v.co_change.rows[i].path)],
            _ => Vec::new(),
        }
    }

    /// A folder's rules.
    fn rules(v: &View) -> &[FolderRule] {
        match &v.owners {
            Verdict::Folder { rules, .. } => rules,
            _ => &[],
        }
    }

    /// A step of the `/` filter (NEX-389): the cursor stays on its row
    /// while it shows.
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        match step {
            filter_line::Step::Changed => self.build(Gone::First),
            filter_line::Step::Cleared => self.clear(),
            filter_line::Step::Move(code) => self.move_by(code),
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    /// No filter: the folds apply again, except the one that would hide
    /// the chosen row, so the cursor stays on it.
    fn clear(&mut self) {
        let sec = match self.chosen_row() {
            Some(Row::Open(_) | Row::NotKnown(_)) => Some(Sec::Open),
            Some(Row::Merged(_)) => Some(Sec::Merged),
            Some(Row::Co(_)) => Some(Sec::Co),
            Some(Row::Rule(i)) => {
                self.all_rules |= i >= RULES_SHOWN;
                Some(Sec::Owners)
            }
            _ => None,
        };
        if let Some(sec) = sec {
            self.folded[Self::sec_index(sec)] = false;
        }
        self.query = None;
        self.build(Gone::Place);
    }

    /// `j`, `k`, the ends and the pages.
    fn move_by(&mut self, code: KeyCode) {
        let at = self
            .list
            .moved(code, self.rows.len(), |i| self.rows[i].kind());
        self.go(at);
    }

    /// The cursor on row `at`.
    fn go(&mut self, at: Option<usize>) {
        let key = at.and_then(|i| self.pick_of(self.rows[i]));
        self.list.put(at, key);
    }

    fn read(&self, refresh: bool) -> Command {
        Command::XrayPath {
            ask: self.ask.clone(),
            refresh,
        }
    }

    fn sec_index(s: Sec) -> usize {
        SECTIONS.iter().position(|x| *x == s).unwrap_or(0)
    }

    fn chosen_row(&self) -> Option<Row> {
        let row = self.rows.get(self.list.at()).copied();
        row.filter(|r| r.kind() == Kind::Item)
    }

    fn chosen(&self) -> Option<&PrSummary> {
        let v = self.view.as_ref()?;
        match self.chosen_row()? {
            Row::Open(i) => Some(&v.open.prs[i].pr),
            Row::NotKnown(i) => Some(&v.open.not_known[i].pr),
            _ => None,
        }
    }

    /// Open the chosen row's PR, its diff or its checks (Enter, `d`,
    /// `C`): an open PR from its row, a merged one found by number, as
    /// landed finds it.
    fn open_pr(&mut self, goal: Goal) -> Action {
        if let Some(pr) = self.chosen() {
            return goal.open(Box::new(pr.clone()));
        }
        let Some(Row::Merged(i)) = self.chosen_row() else {
            return Action::Consumed;
        };
        let Some(number) = self
            .view
            .as_ref()
            .and_then(|v| v.merged.rows.get(i))
            .map(|r| r.pr.number)
        else {
            return Action::Consumed;
        };
        let target = PrTarget::Ref {
            host: None,
            full_name: self.ask.repo.clone(),
            number,
        };
        Action::Find(target, goal)
    }

    /// Lay out the rows; keep the cursor on the same row kind and place.
    /// What the chosen row shows, by identity: a new read can add rows
    /// above it, and Enter must still act on the same PR or file.
    fn pick_of(&self, row: Row) -> Option<Pick> {
        let v = self.view.as_ref()?;
        Some(match row {
            Row::Head(sec) => Pick::Head(sec),
            Row::Open(i) => Pick::Pr(v.open.prs.get(i)?.pr.id.clone()),
            Row::NotKnown(i) => Pick::Pr(v.open.not_known.get(i)?.pr.id.clone()),
            Row::Merged(i) => Pick::Merged(v.merged.rows.get(i)?.pr.number),
            Row::Co(i) => Pick::Co(v.co_change.rows.get(i)?.path.clone()),
            Row::Rule(i) => Pick::Rule(Self::rules(v).get(i)?.line),
            Row::MoreRules => Pick::MoreRules,
            _ => return None,
        })
    }

    /// The row shows `pick`.
    fn is(&self, row: Row, pick: &Pick) -> bool {
        let Some(v) = self.view.as_ref() else {
            return false;
        };
        match (row, pick) {
            (Row::Head(sec), Pick::Head(p)) => sec == *p,
            (Row::Open(i), Pick::Pr(id)) => v.open.prs[i].pr.id == *id,
            (Row::NotKnown(i), Pick::Pr(id)) => v.open.not_known[i].pr.id == *id,
            (Row::Merged(i), Pick::Merged(n)) => v.merged.rows[i].pr.number == *n,
            (Row::Co(i), Pick::Co(path)) => v.co_change.rows[i].path == *path,
            (Row::Rule(i), Pick::Rule(line)) => Self::rules(v)[i].line == *line,
            (Row::MoreRules, Pick::MoreRules) => true,
            _ => false,
        }
    }

    /// What a new view gives every layout: each section's rows with the
    /// texts `/` reads, and the columns' widest values. Made once per
    /// view, never on a key (review of #557).
    fn prepare(&mut self) {
        let Some(v) = self.view.clone() else {
            return;
        };
        self.searched = SECTIONS
            .iter()
            .map(|sec| {
                let rows: Vec<Row> = match sec {
                    Sec::Open => (0..v.open.prs.len())
                        .map(Row::Open)
                        .chain((0..v.open.not_known.len()).map(Row::NotKnown))
                        .collect(),
                    Sec::Merged => (0..v.merged.rows.len()).map(Row::Merged).collect(),
                    Sec::Owners if !Self::rules(&v).is_empty() => {
                        (0..Self::rules(&v).len()).map(Row::Rule).collect()
                    }
                    Sec::Owners => vec![Row::Owners],
                    Sec::Hands => (0..v.hands.len()).map(Row::Hand).collect(),
                    Sec::Co => (0..v.co_change.rows.len()).map(Row::Co).collect(),
                };
                rows.into_iter()
                    .map(|r| (r, filter_line::Searched::new(Self::texts(&v, r))))
                    .collect()
            })
            .collect();
        self.widest = Self::widest(&v, self.me.as_deref());
    }

    /// Lay out the rows; the cursor keeps its row while it shows, else
    /// `gone` says: the first match is a row, never a section's heading.
    fn build(&mut self, gone: Gone) {
        self.rows.clear();
        let Some(v) = self.view.clone() else {
            return;
        };
        let filtering = self.filtering();
        let (mut shown, mut all) = (0, 0);
        for (n, sec) in SECTIONS.iter().enumerate() {
            if n > 0 {
                self.rows.push(Row::Blank);
            }
            self.rows.push(Row::Head(*sec));
            if self.folded[n] && !filtering {
                continue;
            }
            let rows = self.searched.get(n).map_or(&[][..], Vec::as_slice);
            let total = rows.len();
            // What says how a folder's rules decide stays said.
            let rules = *sec == Sec::Owners && !Self::rules(&v).is_empty();
            if rules {
                self.rows.push(Row::RulesNote);
            }
            let start = self.rows.len();
            let q = filter_line::literal(self.query.as_ref());
            self.rows.extend(
                rows.iter()
                    .filter(|(_, t)| t.passes(q.as_ref()))
                    .map(|(r, _)| *r),
            );
            let kept = self.rows.len() - start;
            (shown, all) = (shown + kept, all + total);
            if rules && !filtering && kept > RULES_SHOWN {
                if !self.all_rules {
                    self.rows.truncate(start + RULES_SHOWN);
                }
                self.rows.push(Row::MoreRules);
            }
            // Merged PRs whose cut file list may hold the path stay said.
            let cut = *sec == Sec::Merged && !v.merged.cut.is_empty();
            if kept == 0 && total > 0 {
                self.rows.push(Row::Hidden(total));
            } else if total == 0 && !cut {
                self.rows.push(Row::Empty(*sec));
            }
            if cut {
                self.rows.push(Row::Cut);
            }
        }
        self.passing = (shown, all);
        let matched = |i: usize| match self.rows[i] {
            Row::Head(_) if gone == Gone::First && shown > 0 => Kind::Head,
            r => r.kind(),
        };
        let at = self.list.placed(gone, self.rows.len(), matched, |pick| {
            self.rows.iter().position(|r| self.is(*r, pick))
        });
        self.go(at);
    }

    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out = vec![Line::from(vec![
            Span::styled(format!(" {} ", clean(&self.ask.repo)), t.body),
            Span::styled(clean(&self.ask.path), t.title),
        ])];
        if let Some(v) = &self.view {
            let branch = v
                .merged
                .branch
                .as_deref()
                .map_or_else(|| "the default branch".to_owned(), clean);
            let kind = match v.kind.map(|(k, _)| k) {
                Some(PathKind::File) => format!("a file on {branch}"),
                Some(PathKind::Folder) => format!("a folder on {branch}"),
                Some(PathKind::Missing) => format!("not on {branch} now: deleted or renamed?"),
                Some(PathKind::Other) => format!("a submodule or link on {branch}"),
                None => "not read on the default branch".to_owned(),
            };
            let style = if matches!(v.kind, Some((PathKind::Missing, _)) | None) {
                t.warn
            } else {
                t.muted
            };
            out.push(Line::styled(
                format!(" {kind} · renames are not followed"),
                style,
            ));
        } else if self.error.is_none() {
            out.push(super::form::waiting(&self.wait, "the path", ctx));
        }
        if let Some(e) = &self.error {
            out.push(super::form::failed(e, t));
        }
        out
    }

    /// The words after a heading: how whole, how old.
    fn state_words(state: State, read: Option<i64>, ctx: &Ctx<'_>) -> (String, bool) {
        let age = read.map_or(String::new(), |at| {
            format!(" · read {}", ago(ctx.now_ms, at))
        });
        match state {
            State::Complete => (age, false),
            State::NotRead => (" · not read: r syncs it".to_owned(), true),
            State::Partial => (format!("{age} · not whole"), true),
            State::Cut => (format!("{age} · cut"), true),
            State::Unknown => (format!("{age} · unknown"), true),
        }
    }

    fn head(&self, sec: Sec, v: &View, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        // While `/` filters, every section shows its matches: open.
        let fold = if self.folded[Self::sec_index(sec)] && !self.filtering() {
            t.icons.folded
        } else {
            t.icons.unfolded
        };
        let (title, detail, (words, warn)) = match sec {
            Sec::Open => (
                "Open PRs on it",
                format!(
                    "{} of {} in your sections and :next's searches{}",
                    v.open.prs.len(),
                    plural(v.open.looked_at as u64, "open PR", "open PRs"),
                    if v.open.not_known.is_empty() {
                        String::new()
                    } else {
                        format!(", {} not known", v.open.not_known.len())
                    }
                ),
                Self::state_words(v.open.state, v.open.read_at_ms, ctx),
            ),
            Sec::Merged => (
                "Merged PRs on it",
                format!(
                    "{} · last {}",
                    v.merged.rows.len(),
                    gic_core::xray::path::since_text(v.ask.since_ms)
                ),
                Self::state_words(v.merged.state, v.merged.read_at_ms, ctx),
            ),
            Sec::Owners => (
                "Owners",
                "CODEOWNERS".to_owned(),
                Self::state_words(v.owners.state(), v.owners_at_ms, ctx),
            ),
            Sec::Hands => (
                "Recent hands",
                format!(
                    "who wrote and reviewed those PRs{}",
                    if v.reviews_cut > 0 {
                        format!(", {} reviews not listed", v.reviews_cut)
                    } else {
                        String::new()
                    }
                ),
                Self::state_words(v.merged.state, v.merged.read_at_ms, ctx),
            ),
            // NEX-349: plain words. A file shows once this many of the
            // merged PRs changed it too; the PRs counted, and those left
            // out for their size.
            Sec::Co => (
                "Files that change with it",
                format!(
                    "needs {}; {} read in {}{}{}",
                    plural(gic_core::xray::path::MIN_CO_CHANGE as u64, "PR", "PRs"),
                    v.co_change.base,
                    gic_core::xray::path::since_text(v.ask.since_ms),
                    if v.co_change.big > 0 {
                        format!(
                            ", {} over {} files left out",
                            v.co_change.big,
                            gic_core::xray::path::MAX_PR_FILES
                        )
                    } else {
                        String::new()
                    },
                    if v.co_change.total > v.co_change.rows.len() {
                        format!(
                            ", first {} of {}",
                            v.co_change.rows.len(),
                            v.co_change.total
                        )
                    } else {
                        String::new()
                    }
                ),
                Self::state_words(v.merged.state, v.merged.read_at_ms, ctx),
            ),
        };
        Line::from(vec![
            Span::styled(format!(" {fold} {title}"), t.body),
            Span::styled(format!("  {detail}"), t.muted),
            Span::styled(words, if warn { t.warn } else { t.muted }),
        ])
    }

    /// An open PR's facts: its CI and review in the PR view's words,
    /// never GitHub's (NEX-259).
    fn open_facts(pr: &PrSummary, now_ms: i64) -> String {
        let d = pr.details.as_ref();
        let ci = match d.map(|d| (d.ci(now_ms), d.runs)) {
            Some((gic_core::ci::CiNow::Known(Some(c)), runs)) => {
                format!("CI {}", super::pr_detail::row_ci_word(Some(c), runs))
            }
            Some((gic_core::ci::CiNow::Known(None), _)) => "no CI".to_owned(),
            _ => "CI not known".to_owned(),
        };
        let review = match d.map(|d| d.review_now()) {
            Some(gic_core::review::ReviewNow::Decision(r)) => match r {
                gic_proto::ReviewDecision::Approved => "approved",
                gic_proto::ReviewDecision::ChangesRequested => "changes requested",
                gic_proto::ReviewDecision::ReviewRequired => "review required",
            },
            _ => "review unknown",
        };
        format!("{ci} · {review}")
    }

    /// Why an open PR's files are not known: it may touch the path.
    fn not_known_facts(n: &gic_core::xray::path::OpenNotKnown) -> String {
        let why = match n.why {
            gic_core::overlap::Why::NotRead => "files not read".to_owned(),
            gic_core::overlap::Why::Cut { listed, total } => {
                format!("{listed} of {total} files read")
            }
            gic_core::overlap::Why::NoBase => "base not known".to_owned(),
        };
        format!("{why}: may touch it")
    }

    /// A merged PR's facts from landed (landed's words, never core's,
    /// NEX-285), and whether it was reverted.
    fn merged_facts(
        r: &gic_core::xray::path::MergedRow,
        now_ms: i64,
        icons: &Icons,
    ) -> (String, bool) {
        let mut facts = Vec::new();
        match &r.landed {
            Some(l) => {
                facts.push(format!("CI {}", super::landed::ci_word(l.ci_at(now_ms))));
                let by = super::landed::revert_words("reverted by", &l.reverted_by);
                facts.extend(super::landed::placement_facts(
                    &l.placement(),
                    by,
                    icons,
                    |p| match p {
                        Placement::Release(Release::NotYet) => "not released".into(),
                        p => super::landed::placement_text(p, 40, icons),
                    },
                ));
            }
            None => facts.push("CI not known".into()),
        }
        // A known revert, also one that may be undone.
        let reverted = r
            .landed
            .as_ref()
            .is_some_and(|l| matches!(l.reverted_by, RevertLink::Commit { .. }));
        (facts.join(" · "), reverted)
    }

    /// The PR rows' widest values. The facts' words can change with the
    /// clock (CI that waits too long); a row whose facts grew since
    /// gives way in its title.
    fn widest(v: &View, me: Option<&str>) -> Widest {
        let now = v.read_at_ms;
        let author = |login: Option<&str>, kind| super::columns::author_width(login, kind, me);
        let icons = Icons::for_set(gic_core::config::IconSet::Unicode);
        let mut w = Widest::default();
        let mut take = |number: u64, facts: String, author: usize| {
            w.number = w.number.max(format!("#{number}").len());
            w.facts = w.facts.max(width(&facts));
            w.author = w.author.max(author);
        };
        for o in &v.open.prs {
            take(
                o.pr.pr_ref.number,
                Self::open_facts(&o.pr, now),
                author(o.pr.author_login.as_deref(), o.pr.author_kind),
            );
        }
        for n in &v.open.not_known {
            take(
                n.pr.pr_ref.number,
                Self::not_known_facts(n),
                author(n.pr.author_login.as_deref(), n.pr.author_kind),
            );
        }
        for r in &v.merged.rows {
            take(
                r.pr.number,
                // A pre-release's longer ascii mark gives way in the title.
                Self::merged_facts(r, now, &icons).0,
                author(r.pr.author.as_deref(), r.pr.author_kind),
            );
        }
        for (i, r) in Self::rules(v).iter().enumerate() {
            w.rule_line = w.rule_line.max(format!(":{}", r.line).len());
            w.pattern = w.pattern.max(width(&clean(&r.pattern)));
            if i < RULES_SHOWN {
                w.pattern_first = w.pattern;
            }
        }
        w
    }

    /// One PR row in the grid: the mark, the number, the title, the
    /// facts, the author and the age.
    #[allow(clippy::too_many_arguments)]
    fn pr_row(
        &self,
        mark: Span<'static>,
        number: u64,
        // gic's own tag, and the title.
        (tag, title): (&str, &str),
        facts: (String, Style),
        author: (Option<&str>, AuthorKind),
        age: String,
        cols: usize,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let t = ctx.theme;
        let ell = t.icons.ellipsis;
        let w = self.widest;
        let c = Columns::new(cols, w);
        let facts_w = width(&facts.0).max(w.facts);
        let title_w = c.title.saturating_sub(facts_w - w.facts);
        let mut spans = vec![
            Span::raw("   "),
            mark,
            Span::raw(" "),
            Span::styled(fit(&format!("#{number}"), w.number, ell), t.body),
            Span::raw("  "),
        ];
        let title = fit(&format!("{tag}{title}"), title_w, ell);
        spans.extend(tagged(&title, tag, t.tag(t.muted), Style::default()));
        let said = format!("  {}", fit(&facts.0, facts_w, ell));
        spans.push(Span::styled(said, facts.1));
        if c.author > 0 {
            spans.push(Span::raw("  "));
            let (login, kind) = author;
            spans.extend(super::text::author_cell(login, kind, ctx.me, c.author, t));
        }
        spans.push(Span::styled(format!("  {age}"), t.muted));
        Line::from(spans)
    }

    fn open_line(
        &self,
        pr: &PrSummary,
        note: Option<String>,
        cols: usize,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let t = ctx.theme;
        let (mark, style) = match pr.details.as_ref().and_then(|d| d.mergeable) {
            Some((Mergeable::Conflicting, _)) => (t.icons.conflict, t.alert),
            Some((Mergeable::Mergeable, _)) => (" ", t.muted),
            Some((Mergeable::Unknown, _)) | None => (t.icons.unknown, t.muted),
        };
        let facts = note.unwrap_or_else(|| Self::open_facts(pr, ctx.now_ms));
        let draft = if pr.is_draft { "[draft] " } else { "" };
        self.pr_row(
            Span::styled(mark, style),
            pr.pr_ref.number,
            (draft, &clean(&pr.title)),
            (facts, t.muted),
            (pr.author_login.as_deref(), pr.author_kind),
            ago(ctx.now_ms, pr.updated_at_ms),
            cols,
            ctx,
        )
    }

    /// The owners row's words and tone: also what `/` reads of it.
    fn owners_text(owners: &Verdict) -> (String, Tone) {
        let place = |p: &str| clean(p);
        match owners {
            Verdict::Rule {
                place: p,
                line,
                pattern,
                owners,
            } => (
                format!(
                    "{}:{line}  {}  owners: {}",
                    place(p),
                    clean(pattern),
                    if owners.is_empty() {
                        "none (the rule leaves it without one)".to_owned()
                    } else {
                        owners
                            .iter()
                            .map(|o| clean(o))
                            .collect::<Vec<_>>()
                            .join(" ")
                    }
                ),
                Tone::Body,
            ),
            Verdict::NoRule { place: p } => (
                format!("no owner: no rule in {} matches", place(p)),
                Tone::Muted,
            ),
            Verdict::NoFile => (
                "no owner: the repo has no CODEOWNERS file".into(),
                Tone::Muted,
            ),
            Verdict::Errors { place: p, lines } => (
                format!(
                    "unknown: GitHub reports errors in {} (line {})",
                    place(p),
                    lines
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Tone::Warn,
            ),
            Verdict::ErrorsNotRead { place: p } => (
                format!("unknown: GitHub gave no error list for {}", place(p)),
                Tone::Warn,
            ),
            Verdict::Skipped { place: p, lines } => (
                format!(
                    "unknown: gic cannot read line {} of {} as GitHub does",
                    lines
                        .iter()
                        .map(usize::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                    place(p)
                ),
                Tone::Warn,
            ),
            Verdict::Unreadable { place: p, why } => (
                format!("unknown: {} is {}", place(p), why.replace('_', " ")),
                Tone::Warn,
            ),
            Verdict::Folder {
                place: p, rules, ..
            } => (
                match rules.first() {
                    None => format!("no owner: no rule in {} matches a file here", place(p)),
                    Some(r) if r.every && rules.len() == 1 => {
                        "this rule decides every file here".into()
                    }
                    Some(r) if r.every => {
                        "a file here can match a later rule: the last match wins".into()
                    }
                    Some(_) => "the last match wins: a file that matches none has no owner".into(),
                },
                Tone::Muted,
            ),
            Verdict::NotAFile { kind, .. } => (
                match kind {
                    PathKind::Missing => {
                        "unknown: the path is not on the default branch now".into()
                    }
                    _ => "unknown: the path is a submodule or a link".into(),
                },
                Tone::Warn,
            ),
            Verdict::NotRead => ("not read: r syncs it".into(), Tone::Warn),
        }
    }

    fn line(&self, row: Row, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let Some(v) = &self.view else {
            return Line::default();
        };
        match row {
            Row::Head(sec) => self.head(sec, v, ctx),
            Row::Blank => Line::default(),
            Row::Open(i) => self.open_line(&v.open.prs[i].pr, None, cols, ctx),
            Row::NotKnown(i) => {
                let n = &v.open.not_known[i];
                let mut line = self.open_line(&n.pr, Some(Self::not_known_facts(n)), cols, ctx);
                line.spans[1] = Span::styled(t.icons.unknown, t.warn);
                line
            }
            Row::Merged(i) => {
                let r = &v.merged.rows[i];
                let (facts, reverted) = Self::merged_facts(r, ctx.now_ms, &t.icons);
                self.pr_row(
                    Span::raw(" "),
                    r.pr.number,
                    ("", &clean(&r.pr.title)),
                    (facts, if reverted { t.warn } else { t.muted }),
                    // As the list shows it (NEX-259, NEX-311).
                    (r.pr.author.as_deref(), r.pr.author_kind),
                    ago(ctx.now_ms, r.pr.merged_at_ms),
                    cols,
                    ctx,
                )
            }
            Row::Cut => Line::styled(
                format!(
                    "     {} with more than {} files may touch it too",
                    plural(v.merged.cut.len() as u64, "PR", "PRs"),
                    gic_core::xray::path::FILES_LISTED
                ),
                t.warn,
            ),
            Row::Owners | Row::RulesNote => {
                let (text, tone) = Self::owners_text(&v.owners);
                let style = match tone {
                    Tone::Body => t.body,
                    Tone::Muted => t.muted,
                    Tone::Warn => t.warn,
                };
                Line::styled(fit(&format!("     {text}"), cols, t.icons.ellipsis), style)
            }
            Row::Rule(i) => {
                let r = &Self::rules(v)[i];
                let w = self.widest;
                let owners: Vec<String> = r.owners.iter().map(|o| clean(o)).collect();
                // Half of the row at most: the owners are the answer.
                let pattern = if self.all_rules || self.filtering() {
                    w.pattern
                } else {
                    w.pattern_first
                };
                let pattern = pattern.min((cols / 2).saturating_sub(LEAD + w.rule_line + 2));
                let text = fit_middle(&clean(&r.pattern), pattern, t.icons.ellipsis);
                let gap = pattern.saturating_sub(width(&text)) + 2;
                let left = cols.saturating_sub(LEAD + w.rule_line + 2 + pattern + 2);
                let (owners, style) = if owners.is_empty() {
                    ("no owner".to_owned(), t.muted)
                } else {
                    (owners.join(" "), t.body)
                };
                let line = format!(":{}", r.line);
                Line::from(vec![
                    Span::raw(" ".repeat(LEAD)),
                    Span::styled(format!("{line:<0$}  ", w.rule_line), t.muted),
                    Span::styled(text, t.body),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(fit(&owners, left, t.icons.ellipsis), style),
                ])
            }
            Row::MoreRules => {
                let all = Self::rules(v).len();
                let total = match &v.owners {
                    Verdict::Folder { total, .. } => *total,
                    _ => all,
                };
                let words = if !self.all_rules {
                    let more = plural((total - RULES_SHOWN) as u64, "more rule", "more rules");
                    format!("{more}: enter shows them")
                } else if total > all {
                    format!("first {all} of {total} rules: enter shows {RULES_SHOWN}")
                } else {
                    format!("all {total} rules: enter shows the first {RULES_SHOWN}")
                };
                Line::styled(format!("     {words}"), t.muted)
            }
            Row::Hand(i) => {
                let h = &v.hands[i];
                let mut parts = Vec::new();
                if !h.wrote.is_empty() {
                    let w: Vec<String> = h
                        .wrote
                        .iter()
                        .map(|(n, at)| format!("#{n} {}", ago(ctx.now_ms, *at)))
                        .collect();
                    parts.push(format!("wrote {}", w.join(", ")));
                }
                if !h.reviewed.is_empty() {
                    let w: Vec<String> = h
                        .reviewed
                        .iter()
                        .map(|(n, state, at)| {
                            format!(
                                "#{n} {}{}",
                                clean(state).to_ascii_lowercase().replace('_', " "),
                                at.map_or(String::new(), |at| format!(" {}", ago(ctx.now_ms, at)))
                            )
                        })
                        .collect();
                    parts.push(format!("reviewed {}", w.join(", ")));
                }
                let [mut name, bot] =
                    super::text::author_cell(Some(&h.login), h.kind, ctx.me, AUTHOR_CELLS, t);
                name.style = t.body;
                Line::from(vec![
                    Span::raw("     "),
                    name,
                    bot,
                    Span::raw("  "),
                    Span::styled(
                        fit(
                            &parts.join(" · "),
                            cols.saturating_sub(7 + AUTHOR_CELLS),
                            t.icons.ellipsis,
                        ),
                        t.muted,
                    ),
                ])
            }
            Row::Co(i) => {
                let r = &v.co_change.rows[i];
                let count = format!("{:>3} of {:<3}", r.prs.len(), v.co_change.base);
                Line::from(vec![
                    Span::raw("     "),
                    Span::styled(count.clone(), t.body),
                    Span::raw("  "),
                    Span::raw(fit_middle(
                        &clean(&r.path),
                        cols.saturating_sub(7 + count.len()).max(8),
                        t.icons.ellipsis,
                    )),
                ])
            }
            Row::Hidden(n) => Line::styled(
                format!(
                    "     {} hidden by the filter",
                    plural(n as u64, "row", "rows")
                ),
                t.muted,
            ),
            Row::Empty(sec) => {
                let words = match sec {
                    Sec::Open if v.open.looked_at == 0 => {
                        "no open PR of this repo in your sections"
                    }
                    Sec::Open => "no open PR whose files are known touches it",
                    Sec::Merged | Sec::Hands | Sec::Co if v.merged.state == State::NotRead => {
                        "not read: r syncs the merged PRs"
                    }
                    Sec::Merged => "no merged PR touched it in the window",
                    Sec::Hands => "no merged PR on it, so no hands",
                    Sec::Co => "no file changed with it often enough",
                    Sec::Owners => "",
                };
                Line::styled(format!("     {words}"), t.muted)
            }
        }
    }

    /// The path view of a file that changes with this path.
    fn co_view(&self, i: usize) -> Option<Action> {
        let v = self.view.as_ref()?;
        let row = v.co_change.rows.get(i)?;
        let ask = Ask {
            repo: self.ask.repo.clone(),
            path: row.path.clone(),
            since_ms: self.ask.since_ms,
        };
        Some(Action::Push(Box::new(Self::new(ask))))
    }
}

impl Component for PathView {
    fn has_authors(&self) -> bool {
        true
    }

    fn name(&self) -> &'static str {
        NAME
    }

    /// The wait label's next step, while the first read is on its way
    /// (NEX-255).
    fn next_frame_ms(&self, now_ms: i64, _theme: &crate::theme::Theme) -> Option<i64> {
        (self.view.is_none() && self.error.is_none())
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten()
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("path").with(clean(&self.ask.path)))
    }

    /// NEX-291: what the path is on the default branch, the open PRs
    /// that touch it and the PRs merged on it in the window. A section
    /// not read is not known; open PRs whose files are not known are `?`.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let Some(v) = &self.view else {
            return ["path", "open", "merged"]
                .map(|l| Fact::new(l, NOT_KNOWN))
                .to_vec();
        };
        let path = match v.kind.map(|(k, _)| k) {
            Some(PathKind::File) => "file".to_owned(),
            Some(PathKind::Folder) => "folder".to_owned(),
            Some(PathKind::Missing) => v
                .merged
                .branch
                .as_deref()
                .map_or_else(|| "not found".to_owned(), |b| format!("not on {b}")),
            Some(PathKind::Other) => "submodule or link".to_owned(),
            None => NOT_KNOWN.to_owned(),
        };
        let open = match v.open.state {
            State::NotRead => NOT_KNOWN.to_owned(),
            _ if v.open.not_known.is_empty() => plural(v.open.prs.len() as u64, "PR", "PRs"),
            _ => format!(
                "{}, {} ?",
                plural(v.open.prs.len() as u64, "PR", "PRs"),
                v.open.not_known.len()
            ),
        };
        // As the section's head says how whole it is.
        let whole = match v.merged.state {
            State::Partial => ", not whole",
            State::Cut => ", cut",
            State::Unknown => ", ?",
            State::Complete | State::NotRead => "",
        };
        let merged = match v.merged.state {
            State::NotRead => NOT_KNOWN.to_owned(),
            _ => format!(
                "{} in {}{whole}",
                v.merged.rows.len(),
                gic_core::xray::path::since_text(v.ask.since_ms)
            ),
        };
        vec![
            Fact::new("path", clean(&path)),
            Fact::new("open", open),
            Fact::new("merged", merged),
        ]
    }

    fn view_key(&self) -> Option<String> {
        Some(format!(
            "xray path {} {} {}",
            self.ask.repo, self.ask.path, self.ask.since_ms
        ))
    }

    fn chosen_pr(&self) -> Option<&PrSummary> {
        self.chosen()
    }

    fn reopen(&self) -> Option<Command> {
        Some(self.read(false))
    }

    fn subject(&self) -> Subject<'_> {
        let repo = self.ask.repo.as_str();
        let row = |v: &'_ View, i: usize| v.merged.rows.get(i).map(|r| r.pr.number);
        match (self.chosen_row(), &self.view) {
            (Some(Row::Merged(i)), Some(v)) => Subject {
                pr: row(v, i).map(|number| PrAt::Number(repo, number)),
                ..Subject::default()
            },
            (Some(Row::Co(i)), Some(v)) => Subject {
                path: v.co_change.rows.get(i).map(|r| (repo, r.path.as_str())),
                ..Subject::default()
            },
            _ => self.chosen().map_or_else(Subject::default, Subject::of_pr),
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
            READ => true,
            BROWSE => self.chosen_row().is_some_and(Row::pr),
            OLDER => self.ask.since_ms < gic_core::xray::path::MAX_SINCE_MS,
            FILTER => self.view.is_some(),
            CLEAR => self.query.is_some(),
            // While `/` filters, the folds wait (NEX-389).
            OPEN if self.filtering() => {
                !matches!(self.chosen_row(), None | Some(Row::Head(_) | Row::Rule(_)))
            }
            // A rule has nothing to open: it is on its row.
            OPEN => !matches!(self.chosen_row(), None | Some(Row::Rule(_))),
            _ => self.chosen_row().is_some(),
        }
    }

    /// `m` at the longest window says so.
    fn answers(&self, index: usize) -> bool {
        index == OLDER
    }

    /// `o`, `d` and `C` keep their cells on a heading or a file while a
    /// PR's row is shown (NEX-289): else the keys after `o` move.
    fn reserved(&self, index: usize) -> bool {
        match index {
            BROWSE | DIFF | CHECKS | XRAY => self.rows.iter().any(|r| r.pr()),
            OPEN => {
                (self.rows.iter()).any(|r| matches!(r, Row::Rule(_)))
                    || self.filtering()
                        && self
                            .rows
                            .iter()
                            .any(|r| r.kind() == Kind::Item && !matches!(r, Row::Head(_)))
            }
            _ => false,
        }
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

    fn take_message(&mut self) -> Option<Message> {
        self.note.take()
    }

    fn waiting(&self) -> bool {
        self.reading
    }

    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let v = self.view.as_ref();
        // As old as its oldest section read from the host.
        let at_ms = v.and_then(|v| match (v.owners_at_ms, v.merged.read_at_ms) {
            (Some(a), Some(b)) => Some(a.min(b)),
            _ => None,
        });
        Fresh {
            at_ms,
            reading: self.reading,
            connecting: false,
            failed: self.error.as_ref().map(|_| super::status::READ_FAILED),
            stale_after_ms: gic_core::xray::path::FRESH_MS,
            ended_ms: None,
            no_age: None,
            no_age_short: None,
        }
        .line(ctx)
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        match (index, key.code) {
            (MOVE | ENDS | PAGE, code) => self.move_by(code),
            (SECTION, code) => {
                let head = |i: &usize| matches!(self.rows[*i], Row::Head(_));
                let here = self.list.at();
                let to = if code == KeyCode::Char('{') {
                    Some((0..here).rev().find(head).unwrap_or(0))
                } else {
                    (here + 1..self.rows.len()).find(head)
                };
                if let Some(to) = to {
                    self.go(Some(to));
                }
            }
            (OPEN, _) => match self.chosen_row() {
                Some(Row::Head(sec)) => {
                    let i = Self::sec_index(sec);
                    self.folded[i] = !self.folded[i];
                    self.build(Gone::Place);
                }
                Some(Row::Open(_) | Row::NotKnown(_)) => {
                    return self
                        .chosen()
                        .map_or(Action::Consumed, |p| Action::Open(Box::new(p.clone())));
                }
                Some(Row::Merged(_)) => return self.open_pr(Goal::Pr),
                Some(Row::Co(i)) => return self.co_view(i).unwrap_or(Action::Consumed),
                Some(Row::MoreRules) => {
                    // The cursor goes on with the first rule that was not
                    // shown, and back to this row.
                    let at = self.list.at();
                    self.all_rules = !self.all_rules;
                    self.build(Gone::Place);
                    if self.all_rules {
                        self.go(Some(at));
                    }
                }
                _ => {}
            },
            (READ, _) => return Action::Send(self.read(true)),
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => self.clear(),
            // Twice the window, up to the longest (NEX-349). The rows
            // shown keep their own window, in their heading, until the
            // answer comes; the session reads from the host what the
            // cache lacks.
            (OLDER, _) => {
                let most = gic_core::xray::path::MAX_SINCE_MS;
                if self.ask.since_ms >= most {
                    self.note = Some(Message::info(format!(
                        "{} is the longest window",
                        gic_core::xray::path::since_text(most)
                    )));
                    return Action::Consumed;
                }
                self.ask.since_ms = (self.ask.since_ms * 2).min(most);
                self.reading = true;
                self.note = Some(Message::info(format!(
                    "reading merged PRs of the last {}",
                    gic_core::xray::path::since_text(self.ask.since_ms)
                )));
                return Action::Send(self.read(false));
            }
            (BROWSE, _) => {
                let number = match self.chosen_row() {
                    Some(Row::Merged(i)) => self.view.as_ref().map(|v| v.merged.rows[i].pr.number),
                    _ => self.chosen().map(|p| p.pr_ref.number),
                };
                return number.map_or(Action::Consumed, |number| {
                    Action::Send(Command::Browse(Page::Pr {
                        repo: self.ask.repo.clone(),
                        number,
                        files: false,
                    }))
                });
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Account { label, .. } => {
                self.me = Some(super::text::login_of(label).to_owned());
            }
            Update::XrayPath { view, reading } if view.ask == self.ask => {
                self.view = Some(Arc::clone(view));
                self.prepare();
                self.reading = *reading;
                if !*reading {
                    self.error = None;
                }
                self.build(Gone::Place);
            }
            Update::XrayPathFailed { ask, message } if *ask == self.ask => {
                self.error = Some(message.clone());
                self.reading = false;
            }
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width.max(1));
        let head: Vec<Line<'static>> = self
            .header(ctx)
            .iter()
            .flat_map(|l| wrap_line(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        let t = ctx.theme;
        // The filter's row at the bottom, as the lists' (NEX-159): what it
        // hides is always counted.
        let body = match &self.query {
            Some(q) if q.shown() && self.view.is_some() => {
                let [body, row] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                q.render_row(frame, row, t, &Values::default(), self.passing);
                body
            }
            _ => body,
        };
        let height = usize::from(body.height);
        let window = self
            .list
            .window(height, self.rows.len(), |i| self.rows[i].kind(), |_| 1);
        let top_row = window.start;
        let chosen = self.chosen_row().map(|_| self.list.at());
        let lines: Vec<Line<'static>> = window
            .map(|i| {
                let line = self.line(self.rows[i], cols, ctx);
                if Some(i) == chosen {
                    filled(line, cols).style(t.selected)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    /// Review of #557: the texts `/` reads are made when the view comes,
    /// never on a key.
    #[test]
    fn a_filter_key_makes_no_search_texts() {
        let ask = Ask::new("org/repo", "src/a.rs", None).unwrap();
        let view = gic_core::xray::path::build(&ask, &gic_core::xray::path::Stored::default(), 0);
        let mut p = PathView::new(ask);
        p.update(&Update::XrayPath {
            view: Arc::new(view),
            reading: false,
        });
        let made = filter_line::made();
        assert!(made > 0, "the view's texts");
        for c in ['/', 'o', 'w'] {
            p.handle_key(KeyEvent::from(KeyCode::Char(c)));
        }
        p.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(filter_line::made(), made, "a key made texts");
    }
}
