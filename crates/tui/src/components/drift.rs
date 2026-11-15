//! Base drift in the PR view (NEX-387, doc 59 part c): the Base fact's
//! second row, and the `B` list of the PRs merged into the base since the
//! PR's merge base, those that touch the PR's files first.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ngt_core::drift::{Drift, DriftPr, Moved, NotKnown, Touch};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::Ctx;
use super::popup::{Choice, backdrop, centred, skip_to, with_cursor};
use super::text::{clean, fit, fit_middle, width};
use crate::action::{Action, Goal};
use crate::format::ago;
use crate::theme::Theme;

/// The list's rows at most on screen, and its widest box.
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

/// The Base fact's second row (doc 59): what moved since the merge base.
/// `conflicts_at`: when the first row's conflict state was read; the row
/// says its own age when it is older.
pub fn line(drift: &Drift, conflicts_at: Option<i64>, ctx: &Ctx<'_>) -> Line<'static> {
    let t = ctx.theme;
    let m = match drift {
        Drift::NotRead { failed: None } => {
            return Line::from(vec![
                Span::styled(t.icons.unknown, t.muted),
                Span::styled(" base moved: not read yet", t.muted),
            ]);
        }
        Drift::NotRead { failed: Some(f) } => {
            return Line::from(vec![
                Span::styled(t.icons.unknown, t.muted),
                Span::styled(
                    format!(" base moved: not known (read failed: {})", failure(&f.code)),
                    t.warn,
                ),
            ]);
        }
        Drift::Read(m) => m,
    };
    let mut spans = Vec::new();
    if m.commits == 0 {
        spans.push(Span::raw("not moved since your merge base"));
    } else {
        let commits = count(m.commits, "commit");
        let merges = if m.first_parent {
            ""
        } else {
            ", merged branches' commits too"
        };
        match m.prs.total {
            Some(n) => spans.push(Span::raw(format!(
                "moved {commits}, {} since your merge base{merges}",
                count(n, "PR")
            ))),
            None => spans.push(Span::raw(format!(
                "moved {commits} since your merge base{merges}"
            ))),
        }
        prs_part(m, t, &mut spans);
    }
    if let Some(f) = &m.failed {
        spans.push(Span::styled(
            format!(
                " · last read failed {} ({})",
                ago(ctx.now_ms, f.at_ms),
                failure(&f.code)
            ),
            t.warn,
        ));
    }
    // Only the PRs' read failed (NEX-410): the commits are fresh.
    if let Some(f) = &m.prs_failed {
        spans.push(Span::styled(
            format!(
                " · PRs: last read failed {} ({})",
                ago(ctx.now_ms, f.at_ms),
                failure(&f.code)
            ),
            t.warn,
        ));
    }
    if conflicts_at.is_none_or(|at| m.read_at_ms + 60_000 < at) {
        spans.push(Span::styled(
            format!(" (as of {})", ago(ctx.now_ms, m.read_at_ms)),
            t.muted,
        ));
    }
    Line::from(spans)
}

/// The PRs' part of the row: why they are not known, which touch the
/// PR's files, which are not checked yet, and the key to list them.
fn prs_part(m: &Moved, t: &Theme, spans: &mut Vec<Span<'static>>) {
    let p = &m.prs;
    if let Some(why) = p.not_known {
        spans.push(Span::styled(format!(" · {}", not_known(why)), t.muted));
    }
    if p.not_known.is_none() || !p.checked.is_empty() {
        if !p.own_files {
            spans.push(Span::styled(" · your file list not read yet", t.muted));
        } else {
            let touching = p.touching().count();
            let may = p.may_touch().count();
            // "None" only of what was read (review of #580).
            let words = match touching {
                0 if may == 0 && p.complete => " · none touch your files".to_owned(),
                0 if may == 0 => format!(" · none of {} checked touch your files", p.checked.len()),
                0 => " · none known to touch your files".to_owned(),
                n => format!(" · {n} touch your files"),
            };
            spans.push(Span::styled(
                words,
                if touching > 0 { t.warn } else { t.body },
            ));
            if may > 0 {
                spans.push(Span::styled(format!(", {may} not sure"), t.muted));
            }
        }
    }
    if let Some(n) = p.not_checked().filter(|n| *n > 0) {
        spans.push(Span::styled(format!(" · {n} not checked yet"), t.muted));
    }
    if !p.checked.is_empty() {
        spans.push(Span::styled(" · ", t.muted));
        spans.push(Span::styled("B", t.key));
        spans.push(Span::styled(" list", t.muted));
    }
}

/// `B`: the list is open, and its chosen row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct List {
    pub choice: Choice,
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
    /// The list's keys: it takes every key. Enter opens the PR, `d` its
    /// diff, Esc and `q` close.
    pub fn key(&mut self, key: &KeyEvent, prs: &[DriftPr]) -> Step {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let chosen = self.choice.of(prs.len()).map(|i| prs[i].number);
        if self.choice.key(key, prs.len()) {
            return Step::Open;
        }
        match key.code {
            KeyCode::Esc => Step::Closed,
            KeyCode::Char('q') if !ctrl => Step::Closed,
            KeyCode::Enter => chosen.map_or(Step::Open, |n| Step::Go(n, Goal::Pr)),
            KeyCode::Char('d') if !ctrl => chosen.map_or(Step::Open, |n| Step::Go(n, Goal::Diff)),
            _ => Step::Open,
        }
    }

    /// Draw the list over the PR view: only the rows on screen are built,
    /// so a list at the store's limit costs what a short one does.
    pub fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, m: &Moved) {
        let t = ctx.theme;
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
        let width = area.width.saturating_sub(4).min(MAX_WIDTH);
        let rows = prs.len().min(MAX_ROWS);
        let extra = usize::from(!foot.is_empty());
        let height = u16::try_from(rows + extra + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = centred(area, width, height);
        let list_rows = usize::from(height.saturating_sub(2)).saturating_sub(extra);
        let inner = usize::from(width.saturating_sub(2));
        let chosen = self.choice.of(prs.len());
        let skip = skip_to(chosen.unwrap_or(0), list_rows);
        let mut lines: Vec<Line<'static>> = prs
            .iter()
            .enumerate()
            .skip(skip)
            .take(list_rows)
            .map(|(i, p)| {
                let row = row(p, inner, ctx);
                if Some(i) == chosen {
                    with_cursor(row, t).style(t.selected)
                } else {
                    row
                }
            })
            .collect();
        if !foot.is_empty() {
            lines.push(Line::styled(
                format!(" {} {}", t.icons.ellipsis, foot.join(" · ")),
                t.muted,
            ));
        }
        let title = fit(&title(m, ctx), inner.saturating_sub(2), t.icons.ellipsis)
            .trim_end()
            .to_owned();
        backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(
                &title,
                &[
                    ("j/k", "move"),
                    ("g/G", "ends"),
                    ("enter", "open"),
                    ("d", "diff"),
                    ("esc", "close"),
                ],
            )),
            rect,
        );
    }
}

/// The list's title: the base, the merge base and its age, the counts.
fn title(m: &Moved, ctx: &Ctx<'_>) -> String {
    let mb: String = m.merge_base_oid.chars().take(7).collect();
    let since = m
        .merge_base_at_ms
        .map_or(String::new(), |at| format!(" ({})", ago(ctx.now_ms, at)));
    // The count says what it counts (review of #580).
    let commits = if m.first_parent {
        format!(
            "{} on {} (GitHub: {} behind)",
            count(m.commits, "commit"),
            clean(&m.base),
            m.host_commits
        )
    } else {
        format!(
            "{}, merged branches' commits too",
            count(m.commits, "commit")
        )
    };
    let mut parts = vec![
        format!("Base moved: {} since {mb}{since}", clean(&m.base)),
        commits,
    ];
    if let Some(n) = m.prs.total {
        parts.push(count(n, "PR"));
    }
    if m.prs.own_files {
        let n = m.prs.touching().count();
        parts.push(format!("{n} touch your files"));
    }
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
    let author = match (&p.author, p.author_kind) {
        (Some(a), ngt_proto::AuthorKind::Bot) => format!("bot {}", clean(a)),
        (Some(a), _) => clean(a),
        (None, _) => "unknown".into(),
    };
    let head = format!(
        " {mark} #{:<6} {:>8}  {}",
        p.number,
        ago(ctx.now_ms, p.merged_at_ms),
        fit(&author, AUTHOR_W, ell)
    );
    let room = cols
        .saturating_sub(width(&head) + 1)
        .saturating_sub(if file.is_empty() { 0 } else { width(&file) + 2 });
    let mut spans = vec![
        Span::styled(head, style),
        Span::raw(" "),
        Span::styled(fit(&p.title, room, ell), t.body),
    ];
    if !file.is_empty() {
        spans.push(Span::styled(format!("  {file}"), t.muted));
    }
    Line::from(spans)
}

/// The action for a PR of the list, found by its number: it merged, so
/// the cache may not hold it.
pub fn open(full_name: &str, number: u64, goal: Goal) -> Action {
    Action::Find(
        ngt_core::grammar::PrTarget::Ref {
            host: None,
            full_name: full_name.to_owned(),
            number,
        },
        goal,
    )
}
