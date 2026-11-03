//! Checks as the PR view and the CI view show them (NEX-26, NEX-31): the
//! counts line, the notes that qualify it, and one check's mark and words.
//! Only the newest run of each check counts (NEX-89); unknown stays unknown.

use ngt_core::cache::{CheckRecord, PrDetailView as Detail, PrDetailsView};
use ngt_core::checks::{Outcome, outcome, raw};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::text::clean;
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
