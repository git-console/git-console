//! One PR (NEX-11): what the list knows at once, the body when it loads.
//! Every value shows its age; unknown review or CI reads "unknown".

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::cache::{CheckRecord, PrDetailView as Detail, PrSummary, ThreadRecord};
use ngt_core::checks::{Outcome, outcome, raw};
use ngt_core::session::{Command, Update};
use ngt_proto::{CiState, PrState, ReviewDecision};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use super::text::{clean, clean_code};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, Key};

const KEYS: &[Entry] = &[
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "scroll",
        priority: 1,
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 2,
    },
];

pub struct PrDetailView {
    pr: PrSummary,
    /// `None` until the body loads.
    body: Option<String>,
    /// Checks, reviews and threads as stored; `None` until fetched once.
    detail: Option<Detail>,
    /// The last detail fetch failed; the stored detail stays with its age.
    detail_error: Option<String>,
    /// The session found no such PR in the account's cache.
    missing: bool,
    scroll: u16,
    /// The last scroll offset that still shows content, from the last draw.
    max_scroll: std::cell::Cell<u16>,
}

impl PrDetailView {
    pub fn new(pr: PrSummary) -> Self {
        Self {
            pr,
            body: None,
            detail: None,
            detail_error: None,
            missing: false,
            scroll: 0,
            max_scroll: std::cell::Cell::new(u16::MAX),
        }
    }
}

fn ci_word(ci: Option<CiState>) -> &'static str {
    match ci {
        None => "no checks",
        Some(CiState::Success) => "passing",
        Some(CiState::Failure) => "failing",
        Some(CiState::Error) => "error",
        Some(CiState::Pending) => "pending",
        Some(CiState::Expected) => "expected",
    }
}

fn review_word(r: Option<ReviewDecision>) -> &'static str {
    match r {
        None => "no review required",
        Some(ReviewDecision::Approved) => "approved",
        Some(ReviewDecision::ChangesRequested) => "changes requested",
        Some(ReviewDecision::ReviewRequired) => "review required",
    }
}

impl PrDetailView {
    /// Checks, reviews and threads. Every part says how old it is; a list
    /// the host cut says so; unknown states stay unknown.
    fn detail_lines(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let mut out = Vec::new();
        if let Some(e) = &self.detail_error {
            out.push(Line::styled(
                format!(" {} detail sync failed: {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        let Some(d) = &self.detail else {
            if self.detail_error.is_none() && !self.missing {
                out.push(Line::styled(" Loading checks and review threads…", t.dim));
            }
            return out;
        };
        let cut = |shown: usize, total: u64, what: &str| {
            (total > shown as u64)
                .then(|| Line::styled(format!("   showing {shown} of {total} {what}"), t.warn))
        };

        // Checks: the ones that need attention one per line, the rest counted.
        let mut checks: Vec<(Outcome, &CheckRecord)> =
            d.checks.iter().map(|c| (outcome(c), c)).collect();
        checks.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        let count = |o: Outcome| checks.iter().filter(|(x, _)| *x == o).count();
        let summary: Vec<String> = [
            Outcome::Failed,
            Outcome::Running,
            Outcome::Unknown,
            Outcome::Cancelled,
            Outcome::Passed,
            Outcome::Skipped,
        ]
        .into_iter()
        .filter(|o| count(*o) > 0)
        .map(|o| format!("{} {}", count(o), o.word()))
        .collect();
        out.push(Line::from(vec![
            Span::styled(" Checks ", t.title),
            Span::raw(if summary.is_empty() {
                "none".to_owned()
            } else {
                summary.join(", ")
            }),
            Span::styled(format!(" · as of {}", ago(now, d.fetched_at_ms)), t.dim),
        ]));
        for (o, c) in checks
            .iter()
            .filter(|(o, _)| matches!(o, Outcome::Failed | Outcome::Running | Outcome::Unknown))
        {
            let (glyph, style) = match o {
                Outcome::Failed => (t.icons.bad, t.alert),
                Outcome::Running => (t.icons.pending, t.warn),
                _ => (t.icons.unknown, t.dim),
            };
            let word = match o {
                Outcome::Unknown => format!("unknown ({})", clean(&raw(c))),
                o => o.word().to_owned(),
            };
            let workflow = c
                .workflow
                .as_deref()
                .map_or(String::new(), |w| format!(" ({})", clean(w)));
            let when = match (o, c.completed_at_ms, c.started_at_ms) {
                (Outcome::Running, _, Some(at)) => format!(", started {}", ago(now, at)),
                (_, Some(at), _) | (_, None, Some(at)) => format!(" {}", ago(now, at)),
                _ => String::new(),
            };
            out.push(Line::from(vec![
                Span::raw("   "),
                Span::styled(glyph, style),
                Span::raw(format!(" {}{workflow} {word}{when}", clean(&c.name))),
            ]));
        }
        out.extend(cut(d.checks.len(), d.checks_total, "checks"));

        // Reviews: each reviewer's latest, then who is still asked.
        let mut review: Vec<String> = d
            .reviews
            .iter()
            .map(|r| {
                let who = r
                    .author_login
                    .as_deref()
                    .map_or("a deleted user".into(), clean);
                let state = clean(&r.state).to_lowercase().replace('_', " ");
                match r.submitted_at_ms {
                    Some(at) => format!("{who} {state} {}", ago(now, at)),
                    None => format!("{who} {state}"),
                }
            })
            .collect();
        if !d.requested_reviewers.is_empty() {
            let names: Vec<String> = d.requested_reviewers.iter().map(|n| clean(n)).collect();
            review.push(format!("requested: {}", names.join(", ")));
        }
        out.push(Line::from(vec![
            Span::styled(" Reviews ", t.title),
            Span::raw(if review.is_empty() {
                "none".to_owned()
            } else {
                review.join(" · ")
            }),
        ]));
        out.extend(cut(
            d.requested_reviewers.len(),
            d.requested_total,
            "requested reviewers",
        ));

        // Threads: open ones in full with their code, resolved ones in a line.
        let open = d.threads.iter().filter(|t| !t.is_resolved).count();
        out.push(Line::from(vec![
            Span::styled(" Threads ", t.title),
            Span::raw(format!("{open} open of {}", d.threads.len())),
        ]));
        let mut threads: Vec<&ThreadRecord> = d.threads.iter().collect();
        threads.sort_by_key(|th| th.is_resolved);
        for th in threads {
            let line = th
                .line
                .or(th.original_line)
                .map_or(String::new(), |l| format!(":{l}"));
            let outdated = if th.is_outdated { " (outdated)" } else { "" };
            if th.is_resolved {
                out.push(Line::styled(
                    format!(
                        "   {} {}{line}{outdated} resolved",
                        t.icons.ok,
                        clean(&th.path)
                    ),
                    t.dim,
                ));
                continue;
            }
            out.push(Line::from(vec![
                Span::raw("   "),
                Span::styled(t.icons.pending, t.warn),
                Span::raw(format!(" {}{line}{outdated}", clean(&th.path))),
            ]));
            // The last lines of the hunk: the code the thread is about.
            if let Some(first) = th.comments.first() {
                let hunk: Vec<&str> = first.diff_hunk.lines().collect();
                for code in &hunk[hunk.len().saturating_sub(CODE_LINES)..] {
                    out.push(Line::styled(format!("     {}", clean_code(code)), t.dim));
                }
            }
            for c in &th.comments {
                let who = c
                    .author_login
                    .as_deref()
                    .map_or("a deleted user".into(), clean);
                let text = c.body.lines().next().unwrap_or_default();
                out.push(Line::raw(format!(
                    "     {who} · {}: {}",
                    ago(now, c.created_at_ms),
                    clean(text)
                )));
            }
            out.extend(cut(th.comments.len(), th.comments_total, "comments"));
        }
        out.extend(cut(d.threads.len(), d.threads_total, "threads"));
        out
    }
}

/// Lines of code shown above an open thread.
const CODE_LINES: usize = 3;

impl Component for PrDetailView {
    fn name(&self) -> &'static str {
        "Pull request"
    }

    fn crumb(&self) -> Option<String> {
        Some(self.pr.pr_ref.to_string())
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::Open(self.pr.id.clone()))
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        match index {
            0 if matches!(key.code, KeyCode::Char('k') | KeyCode::Up) => {
                self.scroll = self.scroll.saturating_sub(1);
            }
            0 => self.scroll = self.scroll.saturating_add(1).min(self.max_scroll.get()),
            // Sync the list and fetch this PR's detail now.
            1 => return Action::Send(Command::Refresh),
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Pr(view) if view.summary.id == self.pr.id => {
                self.pr = view.summary.clone();
                self.body = Some(view.body.clone());
                // A newer snapshot clears an old failure; the same one does not.
                if view.detail.as_ref().map(|d| d.fetched_at_ms)
                    != self.detail.as_ref().map(|d| d.fetched_at_ms)
                {
                    self.detail_error = None;
                }
                self.detail = view.detail.clone();
                self.missing = false;
            }
            Update::DetailFailed { id, message, .. } if *id == self.pr.id => {
                self.detail_error = Some(message.clone());
            }
            Update::PrMissing(id) if *id == self.pr.id => self.missing = true,
            // A fresher list row for this PR replaces the fields (not the body).
            Update::Section(v) => {
                if let Some(fresh) = v.prs.iter().find(|p| p.id == self.pr.id) {
                    self.pr = fresh.clone();
                }
            }
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let p = &self.pr;
        let state = match (p.state, p.is_draft) {
            (PrState::Open, true) => "open, draft",
            (PrState::Open, false) => "open",
            (PrState::Closed, _) => "closed",
            (PrState::Merged, _) => "merged",
        };
        let author = match (&p.author_login, p.author_is_bot) {
            (None, _) => "a deleted user".to_owned(),
            (Some(a), true) => format!("{a} (bot)"),
            (Some(a), false) => a.clone(),
        };
        let mut lines = vec![
            Line::styled(format!(" {}", clean(&p.title)), t.title),
            Line::raw(format!(" {} · {state} · by {}", p.pr_ref, clean(&author))),
            Line::raw(""),
        ];
        match &p.details {
            None => {
                let (g, s) = t.review(None);
                lines.push(Line::from(vec![
                    Span::raw(" Review "),
                    Span::styled(g, s),
                    Span::raw(" unknown"),
                ]));
                let (g, s) = t.ci(None);
                lines.push(Line::from(vec![
                    Span::raw(" CI     "),
                    Span::styled(g, s),
                    Span::raw(" unknown"),
                ]));
            }
            Some(d) => {
                let when = format!(" (as of {})", ago(now, d.fetched_at_ms));
                let (g, s) = t.review(Some(d.review_decision));
                lines.push(Line::from(vec![
                    Span::raw(" Review "),
                    Span::styled(g, s),
                    Span::raw(format!(" {}{when}", review_word(d.review_decision))),
                ]));
                let (g, s) = t.ci(Some(d.ci_state));
                lines.push(Line::from(vec![
                    Span::raw(" CI     "),
                    Span::styled(g, s),
                    Span::raw(format!(" {}{when}", ci_word(d.ci_state))),
                ]));
            }
        }
        if !p.labels.is_empty() {
            let names: Vec<String> = p.labels.iter().map(|l| clean(&l.name)).collect();
            lines.push(Line::raw(format!(" Labels {}", names.join(", "))));
        }
        lines.push(Line::styled(
            format!(
                " Updated {} · opened {} · {} comments · data from {}",
                ago(now, p.updated_at_ms),
                ago(now, p.created_at_ms),
                p.comments_count,
                ago(now, p.fetched_at_ms)
            ),
            t.dim,
        ));
        let rule = Line::styled(
            format!(
                " {}",
                t.icons
                    .rule
                    .repeat(usize::from(area.width).saturating_sub(2))
            ),
            t.dim,
        );
        lines.push(rule.clone());
        lines.extend(self.detail_lines(ctx));
        lines.push(rule);
        match &self.body {
            None if self.missing => lines.push(Line::styled(
                " This PR is not in this account's cache. Go back and press r to sync.",
                t.alert,
            )),
            None => lines.push(Line::styled(" Loading the description…", t.dim)),
            Some(b) if b.trim().is_empty() => lines.push(Line::styled(" No description.", t.dim)),
            Some(b) => {
                // Keep line breaks; drop every other control character.
                for l in b.lines() {
                    lines.push(Line::raw(format!(" {}", clean(l))));
                }
            }
        }
        // Rows after wrapping, so `j` stops where the content ends.
        let cols = usize::from(area.width.max(1));
        let rows: usize = lines.iter().map(|l| l.width().max(1).div_ceil(cols)).sum();
        let max = u16::try_from(rows.saturating_sub(usize::from(area.height))).unwrap_or(u16::MAX);
        self.max_scroll.set(max);
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.scroll.min(max), 0)),
            area,
        );
    }
}
