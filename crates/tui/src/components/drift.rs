//! Base drift in the PR view (NEX-387, doc 59 part c): its parts of the
//! Base row (NEX-411), and the `B` list of the PRs merged into the base since the
//! PR's merge base, those that touch the PR's files first.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gic_core::complete::Values;
use gic_core::drift::{Drift, DriftPr, Moved, NotKnown, Touch};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::Ctx;
use super::filter_line::{self, FilterLine, Literal, Searched, literal};
use super::popup::{Choice, backdrop, centred, skip_to, with_cursor};
use super::status::ViewAge;
use super::text::{author, author_cell, clean, fit, fit_middle, width};
use crate::action::{Action, Goal};
use crate::format::ago;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::theme::Theme;

/// The list's rows at most on screen, and its widest box.
/// The list's name in the `?` help (#843).
pub const NAME: &str = "Base moved";

/// The list's keys (#843, doc 73 rule 7: one meaning per key): while it
/// is open, the only source for `?` and the header; `List::key` acts on
/// each. Every other key is the app's (review of #843): `?` its help.
pub const KEYS: &[Entry] = &[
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
        label: "open PR",
        priority: 1,
        group: Group::Navigate,
        short: "open PR",
    },
    Entry {
        keys: &[Key::char('d')],
        hint: "d",
        label: "diff",
        priority: 2,
        group: Group::GoTo,
        short: "diff",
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
        label: "clear the filter, else close",
        priority: 3,
        group: Group::Navigate,
        short: "close",
    },
    Entry {
        keys: &[Key::char('q')],
        hint: "q",
        label: "close",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "close",
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "first / last",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[Key::plain(KeyCode::PageDown), Key::plain(KeyCode::PageUp)],
        hint: "pgdn/pgup",
        label: "page",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "page",
    },
];

const MAX_ROWS: usize = 20;
const MAX_WIDTH: u16 = 110;
/// Cells of the author column, and of the touched file at most.
const AUTHOR_W: usize = 14;
const FILE_W: usize = 32;

/// `n` and the noun, plural when not 1.
fn count(n: u64, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// Words for a failed read's error code.
fn failure(code: &str) -> String {
    match code {
        "rate_limited" => "rate limited".into(),
        "auth" => "token refused".into(),
        "network" => "no connection".into(),
        "not_found" => "branch or head not found".into(),
        "host" => "GitHub error".into(),
        other => clean(other),
    }
}

/// Why the PRs since the merge base are not known.
fn not_known(why: NotKnown) -> &'static str {
    match why {
        NotKnown::NotDefaultBranch => "PRs not known (base is not the default branch)",
        NotKnown::Old => "PRs not known (merge base older than 30 days)",
        NotKnown::NotChecked => "PRs not checked yet",
    }
}

/// Base drift's parts of the Base row (NEX-411, founder 2026-11-15:
/// one row, shown only when it matters), each after the conflicts part:
/// `moved 12 PRs · 2 touch your files, 1 not sure · 3 not checked yet ·
/// B`. A base that did not move adds nothing, unless its last read
/// failed. The drift says its own age by the rule of every fact
/// (`ViewAge`).
pub fn parts(drift: &Drift, age: &ViewAge, ctx: &Ctx<'_>) -> Vec<Vec<Span<'static>>> {
    let t = ctx.theme;
    let m = match drift {
        Drift::NotRead { failed: None } => {
            return vec![vec![
                Span::styled(t.icons.unknown, t.muted),
                Span::styled(" base moved: not read yet", t.muted),
            ]];
        }
        Drift::NotRead { failed: Some(f) } => {
            return vec![vec![
                Span::styled(t.icons.unknown, t.muted),
                // When it failed, as after an earlier read (NEX-411).
                Span::styled(
                    format!(
                        " base moved: not known (read failed {}: {})",
                        ago(ctx.now_ms, f.at_ms),
                        failure(&f.code)
                    ),
                    t.warn,
                ),
            ]];
        }
        Drift::Read(m) => m,
    };
    if m.commits == 0 && m.failed.is_none() {
        return Vec::new();
    }
    let as_of = age.within(m.read_at_ms, t);
    let mut parts = Vec::new();
    let mut first = if m.commits == 0 {
        vec![Span::raw("not moved since your merge base")]
    } else {
        let words = match m.prs.total.filter(|n| *n > 0) {
            Some(n) => count(n, "PR"),
            None if m.first_parent => count(m.commits, "commit"),
            None => format!(
                "{}, merged branches' commits too",
                count(m.commits, "commit")
            ),
        };
        vec![Span::raw(format!("moved {words}"))]
    };
    first.extend(as_of);
    parts.push(first);
    if m.commits > 0 {
        prs_parts(m, t, &mut parts);
    }
    if let Some(f) = &m.failed {
        parts.push(vec![Span::styled(
            format!(
                "last read failed {} ({})",
                ago(ctx.now_ms, f.at_ms),
                failure(&f.code)
            ),
            t.warn,
        )]);
    }
    // Only the PRs' read failed (NEX-410): the commits are fresh.
    if let Some(f) = &m.prs_failed {
        parts.push(vec![Span::styled(
            format!(
                "PRs: last read failed {} ({})",
                ago(ctx.now_ms, f.at_ms),
                failure(&f.code)
            ),
            t.warn,
        )]);
    }
    parts
}

/// Whether the Base row has something to act on when it is folded
/// (NEX-449): a PR that landed since touches the PR's files, or may, or a
/// read failed, so what is known can miss one.
pub fn matters(drift: &Drift) -> bool {
    match drift {
        Drift::NotRead { failed } => failed.is_some(),
        Drift::Read(m) => {
            m.failed.is_some()
                || m.prs_failed.is_some()
                || m.prs.touching().next().is_some()
                || m.prs.may_touch().next().is_some()
        }
    }
}

/// The PRs' parts: why they are not known, which touch the PR's files,
/// which are not checked yet, and the key to list them.
fn prs_parts(m: &Moved, t: &Theme, parts: &mut Vec<Vec<Span<'static>>>) {
    let p = &m.prs;
    if let Some(why) = p.not_known {
        parts.push(vec![Span::styled(not_known(why), t.muted)]);
    }
    if p.not_known.is_none() || !p.checked.is_empty() {
        if !p.own_files {
            parts.push(vec![Span::styled("your file list not read yet", t.muted)]);
        } else {
            let touching = p.touching().count();
            let may = p.may_touch().count();
            // "None" only of what was read (review of #580).
            let words = match touching {
                0 if may == 0 && p.complete => "none touch your files".to_owned(),
                0 if may == 0 => format!("none of {} checked touch your files", p.checked.len()),
                0 => "none known to touch your files".to_owned(),
                1 => "1 touches your files".to_owned(),
                n => format!("{n} touch your files"),
            };
            let mut part = vec![Span::styled(
                words,
                if touching > 0 { t.warn } else { t.body },
            )];
            if may > 0 {
                part.push(Span::styled(format!(", {may} not sure"), t.muted));
            }
            parts.push(part);
        }
    }
    if let Some(n) = p.not_checked().filter(|n| *n > 0) {
        parts.push(vec![Span::styled(format!("{n} not checked yet"), t.muted)]);
    }
    if !p.checked.is_empty() {
        parts.push(vec![Span::styled("B", t.key)]);
    }
}

/// `B`: the list is open, its chosen row, and its `/` filter.
#[derive(Default)]
pub struct List {
    /// The chosen row of `shown`.
    pub choice: Choice,
    /// The `/` filter (NEX-411, as the checks' of NEX-389): the PRs whose
    /// number, author, title or shared files hold the text.
    query: Option<Literal>,
    /// What `/` reads of each PR, made when the filter opens or the PRs
    /// change: a key only compares.
    searched: Vec<Searched>,
    /// The PRs that pass the filter, as indexes into the PRs. `None`: no
    /// filter, so every PR.
    shown: Option<Vec<usize>>,
}

/// What a key did in the list.
pub enum Step {
    Open,
    /// It closed.
    Closed,
    /// Open this PR's view or its diff.
    Go(u64, Goal),
}

impl List {
    /// The list open on PR `at` of `prs`.
    pub fn at(at: usize) -> Self {
        Self {
            choice: Choice::at(at),
            ..Self::default()
        }
    }

    /// The rows on screen: how many pass the filter.
    fn rows(&self, prs: &[DriftPr]) -> usize {
        self.shown.as_ref().map_or(prs.len(), Vec::len)
    }

    /// The PR at row `row` of the list, as an index into `prs`.
    fn pr_at(&self, row: usize) -> usize {
        self.shown.as_ref().map_or(row, |s| s[row])
    }

    /// The chosen PR, as an index into `prs`.
    pub fn chosen(&self, prs: &[DriftPr]) -> Option<usize> {
        self.choice.of(self.rows(prs)).map(|row| self.pr_at(row))
    }

    /// The filter takes the keys: typed letters go to it.
    pub fn typing(&self) -> bool {
        self.query.as_ref().is_some_and(FilterLine::editing)
    }

    pub fn typing_hints(&self) -> Option<&'static [crate::keys::Entry]> {
        self.query
            .as_ref()
            .filter(|q| q.editing())
            .map(FilterLine::typing_hints)
    }

    /// The PRs changed (a new read sorts them again): the filter reads
    /// them again, and the list stays on PR `keep` while it shows.
    pub fn refresh(&mut self, prs: &[DriftPr], keep: Option<u64>) {
        if self.query.is_some() {
            self.searched = prs.iter().map(searched).collect();
        }
        self.refilter(prs, keep);
    }

    /// The rows that pass the filter; the choice stays on PR `keep`, or
    /// goes to the first row.
    fn refilter(&mut self, prs: &[DriftPr], keep: Option<u64>) {
        let q = literal(self.query.as_ref());
        self.shown = q.as_ref().map(|q| {
            (0..prs.len())
                .filter(|i| self.searched.get(*i).is_some_and(|s| s.passes(Some(q))))
                .collect()
        });
        let at = keep
            .and_then(|n| (0..self.rows(prs)).position(|row| prs[self.pr_at(row)].number == n))
            .unwrap_or(0);
        self.choice = Choice::at(at);
    }

    /// A step of the filter: the list stays on its PR while it shows.
    fn filter_step(&mut self, step: filter_line::Step, prs: &[DriftPr]) {
        let keep = self.chosen(prs).map(|i| prs[i].number);
        match step {
            filter_line::Step::Changed => self.refilter(prs, keep),
            filter_line::Step::Cleared => {
                self.query = None;
                self.refilter(prs, keep);
            }
            filter_line::Step::Move(KeyCode::Up) => self.choice.up(),
            filter_line::Step::Move(_) => self.choice.down(self.rows(prs)),
            filter_line::Step::Kept => {}
        }
    }

    /// The list's keys: it takes every key. Enter opens the PR, `d` its
    /// diff, `/` filters; Esc clears the filter, else closes, as `q`.
    pub fn key(&mut self, key: &KeyEvent, prs: &[DriftPr]) -> Step {
        if let Some(q) = self.query.as_mut().filter(|q| q.editing()) {
            let step = q.key(*key, &Values::default());
            self.filter_step(step, prs);
            return Step::Open;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let chosen = self.chosen(prs).map(|i| prs[i].number);
        if self.choice.key(key, self.rows(prs)) {
            return Step::Open;
        }
        match key.code {
            KeyCode::Esc if self.query.is_some() => {
                self.filter_step(filter_line::Step::Cleared, prs);
                Step::Open
            }
            KeyCode::Esc => Step::Closed,
            KeyCode::Char('q') if !ctrl => Step::Closed,
            KeyCode::Char('/') if !ctrl => {
                if self.query.is_none() {
                    self.searched = prs.iter().map(searched).collect();
                }
                self.query.get_or_insert_with(FilterLine::new).edit();
                Step::Open
            }
            KeyCode::Enter => chosen.map_or(Step::Open, |n| Step::Go(n, Goal::Pr)),
            KeyCode::Char('d') if !ctrl => chosen.map_or(Step::Open, |n| Step::Go(n, Goal::Diff)),
            _ => Step::Open,
        }
    }

    /// Pasted text while the filter takes the keys.
    pub fn paste(&mut self, text: &str, prs: &[DriftPr]) {
        if let Some(q) = self.query.as_mut().filter(|q| q.editing()) {
            let step = q.paste(text);
            self.filter_step(step, prs);
        }
    }

    /// Draw the list over the PR view: only the rows on screen are built,
    /// so a list at the store's limit costs what a short one does.
    pub fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, m: &Moved) {
        let t = ctx.theme;
        let ell = t.icons.ellipsis;
        let prs = &m.prs.checked;
        let mut foot: Vec<String> = Vec::new();
        if let Some(n) = m.prs.not_checked().filter(|n| *n > 0) {
            foot.push(format!("{n} not checked yet"));
        } else if m.prs.not_known.is_some() {
            foot.push("more not checked yet".into());
        }
        if let Some(n) = m.without_pr.filter(|n| *n > 0) {
            foot.push(format!("{} without a PR", count(n, "commit")));
        }
        if m.prs.may_touch().next().is_some() {
            foot.push(format!("{} not sure: a file list is cut", t.icons.unknown));
        }
        let filter = self.query.as_ref().filter(|q| q.shown());
        let shown = self.rows(prs);
        let width = area.width.saturating_sub(4).min(MAX_WIDTH);
        let rows = shown.clamp(1, MAX_ROWS);
        let extra = usize::from(!foot.is_empty()) + usize::from(filter.is_some());
        let height = u16::try_from(rows + extra + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = centred(area, width, height);
        let list_rows = usize::from(height.saturating_sub(2)).saturating_sub(extra);
        let inner = usize::from(width.saturating_sub(2));
        let chosen = self.choice.of(shown);
        let skip = skip_to(chosen.unwrap_or(0), list_rows);
        let mut lines: Vec<Line<'static>> = (skip..shown)
            .take(list_rows)
            .map(|row| {
                let line = self::row(&prs[self.pr_at(row)], inner, ctx);
                if Some(row) == chosen {
                    with_cursor(line, t).style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        if let (Some(q), 0) = (filter, shown) {
            let line = super::form::no_match("PR", q.text(), "", &[], t);
            lines.push(super::status::fit_line(line, inner, ell));
        }
        lines.resize(list_rows, Line::raw(""));
        if !foot.is_empty() {
            // Cut with the ellipsis, never mid-word (NEX-411).
            lines.push(Line::styled(
                fit(&format!(" {ell} {}", foot.join(" · ")), inner, ell),
                t.muted,
            ));
        }
        let title = fit(&title(m, ctx), inner.saturating_sub(2), ell)
            .trim_end()
            .to_owned();
        backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(
                &title,
                &[
                    ("j/k", "move"),
                    ("enter", "open"),
                    ("d", "diff"),
                    ("/", "filter"),
                    ("esc", "close"),
                ],
            )),
            rect,
        );
        // The filter's row at the bottom, as the checks' (NEX-389): what
        // it hides is counted.
        if let Some(q) = filter {
            let row = Rect {
                x: rect.x + 1,
                y: rect.bottom().saturating_sub(2),
                width: rect.width.saturating_sub(2),
                height: 1,
            };
            q.render_row(frame, row, t, &Values::default(), (shown, prs.len()));
        }
    }
}

/// What `/` reads of a PR, as its row shows it: the number, the author,
/// the title and the shared files.
fn searched(p: &DriftPr) -> Searched {
    let mut texts = vec![
        format!("#{}", p.number),
        author(p.author.as_deref(), p.author_kind, None),
        clean(&p.title),
    ];
    if let Touch::Yes(files) = &p.touch {
        texts.extend(files.iter().map(|f| clean(f)));
    }
    Searched::new(texts)
}

/// The list's title (NEX-411): the counts first, so they show at 80
/// columns; then what the commit count counts, and the merge base.
fn title(m: &Moved, ctx: &Ctx<'_>) -> String {
    let mut parts = Vec::new();
    if let Some(n) = m.prs.total {
        parts.push(count(n, "PR"));
    }
    if m.prs.own_files {
        let n = m.prs.touching().count();
        parts.push(if n == 1 {
            "1 touches your files".to_owned()
        } else {
            format!("{n} touch your files")
        });
    }
    // The count says what it counts (review of #580).
    parts.push(if m.first_parent {
        format!(
            "{} (GitHub: {})",
            count(m.commits, "commit"),
            m.host_commits
        )
    } else {
        format!(
            "{}, merged branches' commits too",
            count(m.commits, "commit")
        )
    });
    let mb: String = m.merge_base_oid.chars().take(7).collect();
    parts.push(match m.merge_base_at_ms {
        Some(at) => format!("since {mb}, {}", ago(ctx.now_ms, at)),
        None => format!("since {mb}"),
    });
    parts.join(" · ")
}

/// One PR: the mark when it touches the PR's files (`?` when it may),
/// its number, when it merged, who wrote it, its title, and the first
/// file of the PR's it changed.
fn row(p: &DriftPr, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
    let t = ctx.theme;
    let ell = t.icons.ellipsis;
    let (mark, style) = match &p.touch {
        Touch::Yes(_) => (t.icons.mark, t.warn),
        Touch::Maybe => (t.icons.unknown, t.muted),
        Touch::No | Touch::NotKnown => (" ", t.body),
    };
    let file = match &p.touch {
        Touch::Yes(files) => files.first().map_or(String::new(), |f| {
            let more = files.len() - 1;
            let more = if more > 0 {
                format!(" +{more}")
            } else {
                String::new()
            };
            format!("{}{more}", fit_middle(f, FILE_W - width(&more), ell))
        }),
        _ => String::new(),
    };
    let head = format!(
        " {mark} #{:<6} {:>8}  ",
        p.number,
        ago(ctx.now_ms, p.merged_at_ms),
    );
    let room = cols
        .saturating_sub(width(&head) + AUTHOR_W + 1)
        .saturating_sub(if file.is_empty() { 0 } else { width(&file) + 2 });
    let mut spans = vec![Span::styled(head, style)];
    // As the PR list and the Journey line (NEX-411).
    spans.extend(author_cell(
        p.author.as_deref(),
        p.author_kind,
        ctx.me,
        AUTHOR_W,
        t,
    ));
    spans.push(Span::raw(" "));
    spans.push(Span::styled(fit(&p.title, room, ell), t.body));
    if !file.is_empty() {
        spans.push(Span::styled(format!("  {file}"), t.muted));
    }
    Line::from(spans)
}

/// The action for a PR of the list, found by its number: it merged, so
/// the cache may not hold it.
pub fn open(full_name: &str, number: u64, goal: Goal) -> Action {
    Action::Find(
        gic_core::grammar::PrTarget::Ref {
            host: None,
            full_name: full_name.to_owned(),
            number,
        },
        goal,
    )
}
