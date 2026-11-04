//! Checks as the PR view and the CI view show them (NEX-26, NEX-31): the
//! counts line, the notes that qualify it, and one check's mark and words.
//! Only the newest run of each check counts (NEX-89); unknown stays unknown.

use std::collections::HashMap;

use ngt_core::cache::{CheckRecord, PrDetailView as Detail, PrDetailsView};
use ngt_core::checks::{Outcome, outcome, raw};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::text::{clean, fit, fit_middle, width};
use crate::format::ago;
use crate::theme::Theme;

/// The newest run of each check, worst first, then by name; and how many
/// replaced runs were left out.
pub(crate) fn newest_sorted(d: &Detail) -> (Vec<(Outcome, &CheckRecord)>, usize) {
    let (newest, replaced) = ngt_core::checks::newest(&d.checks, d.events_known);
    let mut checks: Vec<(Outcome, &CheckRecord)> =
        newest.into_iter().map(|c| (outcome(c), c)).collect();
    checks.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    (checks, replaced)
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Workflows that wait for a maintainer's approval, read for the PR row's
/// head (NEX-89).
fn waiting(row: Option<&PrDetailsView>) -> u64 {
    row.and_then(|x| x.waiting).unwrap_or(0)
}

/// ` Checks 2 failing, 14 passing · … · as of 3m ago`.
pub(crate) fn summary_line(
    checks: &[(Outcome, &CheckRecord)],
    replaced: usize,
    d: &Detail,
    row: Option<&PrDetailsView>,
    now: i64,
    t: &Theme,
) -> Line<'static> {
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
    let waiting = waiting(row);
    let notes: String = [
        (replaced > 0).then(|| {
            plural(
                replaced as u64,
                "replaced run not counted",
                "replaced runs not counted",
            )
        }),
        (waiting > 0).then(|| {
            plural(
                waiting,
                "workflow waits for approval",
                "workflows wait for approval",
            )
        }),
    ]
    .into_iter()
    .flatten()
    .map(|n| format!(" · {n}"))
    .collect();
    // No checks on an old head may be expired history (NEX-75).
    let expired = row.is_none_or(|x| x.retention.may_have_expired(x.head_at_ms, now));
    Line::from(vec![
        // A section head in faint capitals (NEX-259).
        Span::styled(" CHECKS ", t.faint),
        Span::raw(match (summary.is_empty(), waiting > 0, expired) {
            (true, false, true) => "not known (CI history may have expired)".to_owned(),
            (true, false, false) => "none".to_owned(),
            (true, true, _) => "none started".to_owned(),
            (false, _, _) => summary.join(", "),
        }),
        Span::raw(notes),
        Span::styled(format!(" · as of {}", ago(now, d.checks_at_ms)), t.muted),
    ])
}

/// Whether the counts of `n` checks are known (NEX-291), as
/// `summary_line` says it: no check on a head whose CI history may have
/// expired, and no workflow waiting, is not known.
pub(crate) fn counts_known(n: usize, row: Option<&PrDetailsView>, now: i64) -> bool {
    n > 0
        || waiting(row) > 0
        || row.is_some_and(|x| !x.retention.may_have_expired(x.head_at_ms, now))
}

/// The PR row can be newer than the checks (NEX-53): say whose they are.
pub(crate) fn head_note(
    d: &Detail,
    row: Option<&PrDetailsView>,
    t: &Theme,
) -> Option<Line<'static>> {
    let head = row.and_then(|x| x.head_sha.as_deref())?;
    let snap = d.head_sha.as_deref()?;
    (snap != head).then(|| {
        let short = |s: &str| s.chars().take(7).collect::<String>();
        Line::styled(
            format!(
                "   these checks are for commit {}; the PR's head is {} now",
                short(snap),
                short(head)
            ),
            t.warn,
        )
    })
}

/// Workflows that wait for approval, as their own line.
pub(crate) fn waiting_note(row: Option<&PrDetailsView>, t: &Theme) -> Option<Line<'static>> {
    let waiting = waiting(row);
    (waiting > 0).then(|| {
        Line::from(vec![
            Span::raw("   "),
            Span::styled(t.icons.expected, t.pending),
            Span::raw(format!(
                " {} by a maintainer",
                plural(
                    waiting,
                    "workflow waits for approval",
                    "workflows wait for approval"
                )
            )),
        ])
    })
}

/// `showing 100 of 140 checks` when the host cut the list.
pub(crate) fn cut_note(shown: usize, total: u64, what: &str, t: &Theme) -> Option<Line<'static>> {
    (total > shown as u64)
        .then(|| Line::styled(format!("   showing {shown} of {total} {what}"), t.warn))
}

/// A check's mark.
pub(crate) fn mark(o: Outcome, t: &Theme) -> (&'static str, Style) {
    match o {
        Outcome::Failed => (t.icons.bad, t.alert),
        Outcome::Running => (t.icons.pending, t.pending),
        Outcome::Passed => (t.icons.ok, t.good),
        Outcome::Cancelled | Outcome::Skipped => (t.icons.none, t.muted),
        Outcome::Unknown => (t.icons.unknown, t.muted),
    }
}

/// A check's state in words; an unknown one says what the host sent.
pub(crate) fn word(o: Outcome, c: &CheckRecord) -> String {
    match o {
        Outcome::Unknown => format!("not known ({})", clean(&raw(c))),
        o => o.word().to_owned(),
    }
}

/// When: `started 2m ago` while it runs, else when it ended or started.
pub(crate) fn when(o: Outcome, c: &CheckRecord, now: i64) -> String {
    match (o, c.completed_at_ms, c.started_at_ms) {
        (Outcome::Running, _, Some(at)) => format!("started {}", ago(now, at)),
        (_, Some(at), _) | (_, None, Some(at)) => ago(now, at),
        _ => String::new(),
    }
}

/// The columns of the PR view's check rows (NEX-294): name, state,
/// workflow, when. Each is as wide as its widest value in `rows`. When a
/// row does not fit `cols`, the name gets shorter first, then the
/// workflow column is removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowWidths {
    name: usize,
    state: usize,
    /// 0: no row has a workflow, or there is no room for one.
    workflow: usize,
    when: usize,
    /// The row's room.
    cols: usize,
}

/// A workflow's cells at most, so that the name keeps its room.
const WORKFLOW_MAX: usize = 20;
/// The name keeps this much before the workflow column goes.
const NAME_MIN: usize = 16;

/// `rows`' columns for `cols` cells. Measured once per build of the
/// rows, never per frame.
fn row_widths(rows: &[(Outcome, &CheckRecord)], now: i64, cols: usize) -> RowWidths {
    let widest = |f: &dyn Fn(Outcome, &CheckRecord) -> usize| {
        rows.iter().map(|(o, c)| f(*o, c)).max().unwrap_or(0)
    };
    let name = widest(&|_, c| width(&clean(&c.name)));
    let state = widest(&|o, _| width(o.word()));
    let when = widest(&|o, c| width(&when(o, c, now)));
    let workflow = widest(&|_, c| c.workflow.as_deref().map_or(0, |w| width(&clean(w))));
    let mut workflow = workflow.min(WORKFLOW_MAX);
    // "   ✗ " before the name, two cells between columns, one at the end.
    let fixed = 5 + 2 + state + 2 + when + 1;
    let room = |workflow: usize| {
        let gap = if workflow > 0 { 2 } else { 0 };
        cols.saturating_sub(fixed + gap + workflow)
    };
    if workflow > 0 && room(workflow) < name.min(NAME_MIN) {
        workflow = 0;
    }
    RowWidths {
        name: name.min(room(workflow)).max(4),
        state,
        workflow,
        when,
        cols,
    }
}

/// `checks` as rows of columns for `cols` cells (NEX-294). A name that
/// does not fit is cut in the middle: a matrix job's name differs at its
/// end, and the start says what it is. Rows whose cut names still read
/// the same show the whole name under them, so two checks never look
/// like one.
pub(crate) fn rows(
    checks: &[(Outcome, &CheckRecord)],
    now: i64,
    cols: usize,
    t: &Theme,
) -> Vec<Line<'static>> {
    let w = row_widths(checks, now, cols);
    let ell = t.icons.ellipsis;
    let names: Vec<String> = checks
        .iter()
        .map(|(_, c)| fit(&fit_middle(&c.name, w.name, ell), w.name, ell))
        .collect();
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for name in &names {
        *seen.entry(name).or_default() += 1;
    }
    checks
        .iter()
        .zip(&names)
        .flat_map(|((o, c), name)| {
            let mut out = row(*o, c, name, w, now, t);
            let whole = clean(&c.name);
            if seen[name.as_str()] > 1 && width(&whole) > w.name {
                out.push(Line::styled(format!("     {whole}"), t.muted));
            }
            out
        })
        .collect()
}

/// One check as a row of columns (NEX-294): its mark, `name`, state in
/// its tone, workflow faint and when, muted. A state ngt does not know
/// says what the host sent after the row, so the columns stay in place;
/// on a second row under the name when the row has no room for it.
fn row(
    o: Outcome,
    c: &CheckRecord,
    name: &str,
    w: RowWidths,
    now: i64,
    t: &Theme,
) -> Vec<Line<'static>> {
    let ell = t.icons.ellipsis;
    let (glyph, style) = mark(o, t);
    let mut spans = vec![
        Span::raw("   "),
        Span::styled(glyph, style),
        Span::raw(" "),
        Span::styled(name.to_owned(), t.body),
        Span::raw("  "),
        Span::styled(fit(o.word(), w.state, ell), style),
    ];
    if w.workflow > 0 {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(
            fit(c.workflow.as_deref().unwrap_or_default(), w.workflow, ell),
            t.faint,
        ));
    }
    spans.push(Span::raw("  "));
    spans.push(Span::styled(fit(&when(o, c, now), w.when, ell), t.muted));
    let mut row = Line::from(spans);
    if o != Outcome::Unknown {
        return vec![row];
    }
    let sent = format!("({})", clean(&raw(c)));
    if row.width() + 2 + width(&sent) <= w.cols {
        row.push_span(Span::styled(format!("  {sent}"), t.muted));
        return vec![row];
    }
    vec![row, Line::styled(format!("     {sent}"), t.muted)]
}
