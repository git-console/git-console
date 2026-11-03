//! The PR list's preview pane (NEX-254): the selected PR's state and the
//! start of its description, beside the list on wide terminals, as in
//! gh-dash. The keys stay on the list.
//!
//! Its facts come from the list's row, so the pane and the row never
//! disagree; the description, the checks and the merge state come from
//! one cache read (`Command::Preview`), never from the host. Until that
//! read answers, the facts of the row show and the description says it
//! is being read. Unknown stays unknown, and every part says how old it is.

use ngt_core::cache::{PrDetailView as Detail, PrSummary, PrView};
use ngt_core::checks::Outcome;
use ngt_core::ci::CiNow;
use ngt_core::merge::Verdict;
use ngt_core::review::ReviewNow;
use ngt_core::session::Update;
use ngt_proto::{PrId, PrState};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::Ctx;
use super::checks;
use super::pr_detail::{by_kind, ci_word, no_decision, review_word};
use super::status::{Wait, count};
use super::text::{clean, wrap_line};
use crate::event::AppEvent;
use crate::format::ago;

/// Cells of the label before each fact (`Review  `).
const LABEL: usize = 8;
/// Failing and running checks named under the CI line; the rest are
/// counted.
const CHECKS_SHOWN: usize = 3;
/// Rows of the description the pane holds; Enter opens the rest.
const BODY_ROWS: usize = 200;

type Rows = Rc<Vec<Line<'static>>>;

/// What the last cache read said about one PR.
enum Read {
    Stored(Box<PrView>),
    /// Not in this account's cache.
    Missing,
    /// The cache could not read it: why.
    Failed(String),
}

#[derive(Default)]
pub struct Preview {
    /// The last answer, and the PR it is for.
    read: Option<(PrId, Read)>,
    /// The first row on screen.
    scroll: Cell<u16>,
    /// The last scroll that still shows content, from the last draw.
    max_scroll: Cell<u16>,
    /// The description's rows for a PR and a width: wrapping a long body
    /// on every frame costs more than the frame budget (NEX-55).
    body: RefCell<Option<(PrId, usize, u32, Rows)>>,
    /// The selected PR's read on its way, and the PR (NEX-255): each row
    /// the cursor reaches starts its own wait, so `j` held down shows
    /// no label.
    wait: Wait,
    waiting: RefCell<Option<PrId>>,
}

impl Preview {
    /// Take the session's answer to `Command::Preview`.
    pub fn update(&mut self, event: &AppEvent) {
        let (id, read) = match event {
            Update::Preview { id, pr } => (
                id,
                match pr {
                    Some(pr) => Read::Stored(pr.clone()),
                    None => Read::Missing,
                },
            ),
            Update::PreviewFailed { id, message } => (id, Read::Failed(message.clone())),
            _ => return,
        };
        self.read = Some((id.clone(), read));
        self.body.replace(None);
    }

    /// The stored detail of PR `id`, when its read is the last answer
    /// (the palette's merge note, NEX-257).
    pub fn detail_of(&self, id: &PrId) -> Option<&ngt_core::cache::PrDetailView> {
        match &self.read {
            Some((read_id, Read::Stored(pr))) if read_id == id => pr.detail.as_ref(),
            _ => None,
        }
    }

    /// Forget every answer: another account's PRs are on screen.
    pub fn clear(&mut self) {
        self.read = None;
        self.body.replace(None);
        self.scroll.set(0);
    }

    /// Another PR is selected: its preview starts at the top.
    pub fn to_top(&self) {
        self.scroll.set(0);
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

    /// The wait label's next step, while `id`'s read is on its way.
    pub fn next_frame_ms(&self, id: &PrId, now_ms: i64) -> Option<i64> {
        (self.stored(id).is_none() && self.waiting.borrow().as_ref() == Some(id))
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten()
    }

    fn stored(&self, id: &PrId) -> Option<&Read> {
        self.read.as_ref().filter(|(i, _)| i == id).map(|(_, r)| r)
    }

    /// Draw the preview of `row` in `area`.
    pub fn render(&self, frame: &mut Frame, area: Rect, row: &PrSummary, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width);
        let lines = self.lines(row, ctx, cols);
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

    /// Every row of the preview at `cols`.
    fn lines(&self, row: &PrSummary, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let read = self.stored(&row.id);
        let view = match read {
            Some(Read::Stored(v)) => Some(v.as_ref()),
            _ => None,
        };
        let detail = view.and_then(|v| v.detail.as_ref());
        let mut out = Vec::new();

        // The title is the one element in focus: bold (NEX-252).
        let title = Line::styled(clean(&row.title), t.title.add_modifier(Modifier::BOLD));
        out.extend(padded(&title, cols));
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
                ago(now, row.created_at_ms)
            ),
            t.muted,
        );
        out.extend(padded(&meta, cols));
        out.push(Line::raw(""));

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
        out.extend(self.description(row, read, ctx, cols));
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
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out = Vec::new();
        // The section head in faint capitals, as the PR view's (NEX-285);
        // `more`: what follows it, muted.
        let head = |more: &str| {
            const HEAD: &str = "DESCRIPTION";
            let used = 4 + HEAD.len() + super::text::width(more);
            Line::from(vec![
                Span::styled(format!(" {} ", t.icons.rule.repeat(2)), t.rule),
                Span::styled(HEAD, t.faint),
                Span::styled(more.to_owned(), t.muted),
                Span::styled(
                    format!(" {}", t.icons.rule.repeat(cols.saturating_sub(used + 1))),
                    t.rule,
                ),
            ])
        };
        let view = match read {
            None => {
                if self.waiting.borrow().as_ref() != Some(&row.id) {
                    self.wait.end();
                    self.waiting.replace(Some(row.id.clone()));
                }
                out.push(head(""));
                out.push(Line::styled(
                    self.wait
                        .label("the description", t.icons.ellipsis, ctx.now_ms),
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
            Some(Read::Failed(why)) => {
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

/// `line` wrapped at `cols`, each row one cell in from the edge.
fn padded(line: &Line<'_>, cols: usize) -> Vec<Line<'static>> {
    wrap_line(line, cols.saturating_sub(1))
        .into_iter()
        .map(|mut row| {
            row.spans.insert(0, Span::raw(" "));
            row
        })
        .collect()
}

/// `label` in its column, then `value`, wrapped under the value.
fn fact(
    label: &str,
    value: Vec<Span<'static>>,
    cols: usize,
    t: &crate::theme::Theme,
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
