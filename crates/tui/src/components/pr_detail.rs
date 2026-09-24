//! One PR (NEX-11): what the list knows at once, the body when it loads.
//! Every value shows its age; unknown review or CI reads "unknown".

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::cache::PrSummary;
use ngt_core::session::Update;
use ngt_proto::{CiState, PrState, ReviewDecision};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use super::text::clean;
use super::{Binding, Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;

const BINDINGS: [Binding; 1] = [Binding {
    key: "j/k",
    label: "scroll",
}];

pub struct PrDetailView {
    pr: PrSummary,
    /// `None` until the body loads.
    body: Option<String>,
    /// The session found no such PR in the account's cache.
    missing: bool,
    scroll: u16,
}

impl PrDetailView {
    pub fn new(pr: PrSummary) -> Self {
        Self {
            pr,
            body: None,
            missing: false,
            scroll: 0,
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

impl Component for PrDetailView {
    fn handle_key(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.scroll = self.scroll.saturating_add(1),
            KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
            _ => return Action::None,
        }
        Action::None
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Pr(view) if view.summary.id == self.pr.id => {
                self.pr = view.summary.clone();
                self.body = Some(view.body.clone());
                self.missing = false;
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
        lines.push(Line::styled(
            format!(
                " {}",
                t.icons
                    .rule
                    .repeat(usize::from(area.width).saturating_sub(2))
            ),
            t.dim,
        ));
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
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0)),
            area,
        );
    }

    fn keybindings(&self) -> &[Binding] {
        &BINDINGS
    }
}
