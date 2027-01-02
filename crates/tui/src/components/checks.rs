//! Checks as the PR view and the CI view show them (NEX-26, NEX-31): the
//! counts line, the notes that qualify it, and one check's mark and words.
//! Only the newest run of each check counts (NEX-89); unknown stays unknown.

use std::collections::HashMap;

use gic_core::cache::{CheckRecord, PrDetailView as Detail, PrDetailsView, PrSummary};
use gic_core::checks::{Outcome, raw};
use gic_core::run_again::{Fit, ForCheck, RunAgain, for_check};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::text::{GLUE, clean, fit, fit_middle, line_width, width};
use crate::format::ago;
use crate::theme::Theme;

/// The newest run of each check, worst first, then by name; and how many
/// replaced runs were left out.
pub(crate) fn newest_sorted(d: &Detail) -> (Vec<(Outcome, &CheckRecord)>, usize) {
    gic_core::checks::worst_first(&d.checks, d.events_known)
}

/// For each of `checks`, whether it must pass before the PR can merge
/// (#676), by the rule `gic ci` has (`agent::required_of`). `None`: not
/// known, never "not required".
pub(crate) fn required(
    pr: &PrSummary,
    d: &Detail,
    checks: &[(Outcome, &CheckRecord)],
) -> Vec<Option<bool>> {
    let of = gic_core::agent::required_of(pr, d);
    checks
        .iter()
        .map(|(_, c)| of(c).map(|(is, _)| is))
        .collect()
}

/// What a row says after a check's own facts (#676): `required` when it
/// must pass before the merge, and `attempt 2` for a run that ran again.
/// A first attempt and a check that is not required say nothing; so does
/// one whose state is not known (`required_unknown` counts those).
pub(crate) fn notes(required: Option<bool>, c: &CheckRecord) -> String {
    let attempt = c.attempt.filter(|n| *n > 1).map(|n| format!("attempt {n}"));
    [
        (required == Some(true)).then(|| "required".to_owned()),
        attempt,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// `   required: not known for 3 of 14 checks`, when gic cannot say it
/// for each check (#676): no mark on a row is then not "not required".
pub(crate) fn required_unknown(required: &[Option<bool>], t: &Theme) -> Option<Line<'static>> {
    let unknown = required.iter().filter(|r| r.is_none()).count();
    (unknown > 0).then(|| {
        let text = if unknown == required.len() {
            "   required: not known".to_owned()
        } else {
            format!(
                "   required: not known for {unknown} of {} checks",
                required.len()
            )
        };
        Line::styled(text, t.muted)
    })
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Workflows that wait for a maintainer's approval, read for the PR row's
/// head (NEX-89).
fn waiting(row: Option<&PrDetailsView>) -> u64 {
    row.and_then(|x| x.waiting).unwrap_or(0)
}

/// The word of a count (founder, 2026-12-10): what the checks did. A row
/// says the state its check has (`Outcome::word`).
fn counted(o: Outcome) -> &'static str {
    match o {
        Outcome::Failed => "failed",
        Outcome::Passed => "passed",
        o => o.word(),
    }
}

/// ` CHECKS 2 failed (1 required), 1 running · 14 passed · … · as of 3m
/// ago`: first the checks that need a look (`Outcome::needs_look`), each
/// count in its tone, then the rest, muted.
/// `age` is when they were read, for a view that does not say it.
/// `required` is `required()` of `checks`. The failed count says how
/// many of them block the merge (#676) only when gic knows it: for each
/// failed check, or for at least one that is required. `none`: what it says
/// without a check (`no_checks`).
pub(crate) fn summary_line(
    checks: &[(Outcome, &CheckRecord)],
    required: &[Option<bool>],
    replaced: usize,
    row: Option<&PrDetailsView>,
    age: Option<String>,
    none: &'static str,
    t: &Theme,
) -> Line<'static> {
    let mut look: Vec<Span<'static>> = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    for o in [
        Outcome::Failed,
        Outcome::Running,
        Outcome::Waiting,
        Outcome::Pending,
        Outcome::Unknown,
        Outcome::Cancelled,
        Outcome::Passed,
        Outcome::Skipped,
    ] {
        let n = checks.iter().filter(|(x, _)| *x == o).count();
        if n == 0 {
            continue;
        }
        let text = format!("{n} {}", counted(o));
        if !o.needs_look() {
            rest.push(text);
            continue;
        }
        if !look.is_empty() {
            look.push(Span::raw(", "));
        }
        look.push(Span::styled(text, mark(o, t).1));
        if o == Outcome::Failed {
            look.push(Span::raw(failing_required(checks, required)));
        }
    }
    let waiting = waiting(row);
    let notes = [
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
    ];
    // A section head in muted capitals (NEX-259).
    let mut spans = vec![Span::styled(" CHECKS ", t.head())];
    if checks.is_empty() {
        spans.push(Span::raw(none));
    } else if look.is_empty() {
        spans.push(Span::styled(rest.join(" · "), t.muted));
    } else {
        spans.extend(look);
        spans.extend(
            rest.iter()
                .map(|text| Span::styled(format!(" · {text}"), t.muted)),
        );
    }
    spans.extend(
        notes
            .into_iter()
            .flatten()
            .map(|n| Span::raw(format!(" · {n}"))),
    );
    spans.extend(age.map(|own| Span::styled(format!(" · {own}"), t.muted)));
    Line::from(spans)
}

/// A PR's known CI in one fact (NEX-449), as the PR view and the preview
/// say it: `✗ 1 failing · 4 passing`. The counts of `outcomes` (the checks
/// of `detail`, for this state) say the state when they hold its word;
/// else the word comes first: `✗ failing · 2 cancelled`. A list the host
/// cut says so. With when it was seen: the older of the state's read and
/// the counts'.
pub(crate) fn ci_spans(
    state: Option<gic_proto::CiState>,
    row: &PrDetailsView,
    detail: Option<&Detail>,
    outcomes: &[Outcome],
    t: &Theme,
) -> (Vec<Span<'static>>, i64) {
    let (glyph, style) = t.ci(Some(state));
    let word = super::pr_detail::row_ci_word(state, row.runs);
    let mut said: Vec<(&str, String)> = [
        Outcome::Failed,
        Outcome::Running,
        Outcome::Waiting,
        Outcome::Pending,
        Outcome::Unknown,
        Outcome::Cancelled,
        Outcome::Passed,
        Outcome::Skipped,
    ]
    .into_iter()
    .filter_map(|o| {
        let n = outcomes.iter().filter(|x| **x == o).count();
        (n > 0).then(|| (o.word(), format!("{n} {}", o.word())))
    })
    .collect();
    // The state first, so the row reads the same without colour.
    let first = match said.iter().position(|(w, _)| *w == word) {
        Some(at) => said.remove(at).1,
        None => word.to_owned(),
    };
    let mut spans = vec![Span::styled(glyph, style), Span::raw(format!(" {first}"))];
    // A row breaks between counts, and the next starts with the dot.
    let part = |text: String| format!(" ·{GLUE}{}", text.replace(' ', GLUE));
    let rest = said.into_iter().map(|(_, text)| part(text));
    spans.extend(rest.map(|text| Span::styled(text, t.muted)));
    let Some(d) = detail else {
        return (spans, row.ci_at_ms);
    };
    if d.checks_total > d.checks.len() as u64 {
        let cut = format!("showing {} of {}", d.checks.len(), d.checks_total);
        spans.push(Span::styled(part(cut), t.warn));
    }
    let at_ms = match outcomes.is_empty() {
        true => row.ci_at_ms,
        false => row.ci_at_ms.min(d.checks_at_ms),
    };
    (spans, at_ms)
}

/// ` (1 required)` after the failed count (#676). `(none required)` only
/// when each failing check is known not to be; with some not known, they
/// are counted, and with none known to be required nothing is said.
fn failing_required(checks: &[(Outcome, &CheckRecord)], required: &[Option<bool>]) -> String {
    let failing = || {
        checks
            .iter()
            .zip(required)
            .filter(|((o, _), _)| *o == Outcome::Failed)
            .map(|(_, r)| *r)
    };
    let is = failing().filter(|r| *r == Some(true)).count();
    let unknown = failing().filter(Option::is_none).count();
    match (is, unknown) {
        // No required state at all (an older read): as before.
        _ if failing().count() == 0 || required.len() != checks.len() => String::new(),
        (0, 0) => " (none required)".to_owned(),
        (0, _) => String::new(),
        (is, 0) => format!(" ({is} required)"),
        (is, unknown) => format!(" ({is} required, {unknown} not known)"),
    }
}

/// GitHub counts checks and gives this token none of them (#1067): a
/// fine-grained token may not read them in a private repo.
pub(crate) fn withheld(d: &Detail) -> bool {
    d.checks.is_empty() && d.checks_total > 0
}

/// What a detail without a check says. No checks on an old head may be
/// expired history (NEX-75).
pub(crate) fn no_checks(d: &Detail, row: Option<&PrDetailsView>, now: i64) -> &'static str {
    let expired = row.is_none_or(|x| x.retention.may_have_expired(x.head_at_ms, now));
    match (waiting(row) > 0, expired) {
        _ if withheld(d) => "not known (this token may not read them)",
        (false, true) => "not known (CI history may have expired)",
        (false, false) => "none",
        (true, _) => "none started",
    }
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

/// While checks run (#669): the running check that usually ends last and
/// its time against its passing runs (`time_left::last`), at three
/// lengths, the longest first. `None`: no check runs, or gic has no
/// number (too few runs, a check it cannot time, a missing read): no line.
pub(crate) fn last_words(
    checks: &[(Outcome, &CheckRecord)],
    d: &Detail,
    row: Option<&PrDetailsView>,
) -> Option<[String; 3]> {
    use gic_core::time_left::{Fit, Last, last};
    let head = row.and_then(|x| x.head_sha.as_deref());
    let Last::Known(c, u) = last(d, checks, head, row.and_then(|x| x.waiting))? else {
        return None;
    };
    let name = clean(&c.name);
    Some(
        [Fit::Whole, Fit::NoSource, Fit::CountOnly]
            .map(|fit| format!("   ends last: {name}, {}", u.words(fit))),
    )
}

/// `last_words` at the longest that fits `cols`; the shortest wraps.
pub(crate) fn last_line(words: &[String; 3], cols: usize, t: &Theme) -> Line<'static> {
    let text = words.iter().find(|w| width(w) <= cols).unwrap_or(&words[2]);
    Line::styled(text.clone(), t.muted)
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
        // As landed (#870): one glyph for CI that has not finished; the
        // word says which (#876).
        Outcome::Running | Outcome::Waiting | Outcome::Pending => (t.icons.pending, t.pending),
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

/// When: `started 2m ago` while it runs (or a commit status is
/// pending: when it was posted), else when it ended or started. A run
/// that waits has not started (#876): no time.
pub(crate) fn when(o: Outcome, c: &CheckRecord, now: i64) -> String {
    match (o, c.completed_at_ms, c.started_at_ms) {
        (Outcome::Waiting, None, _) => String::new(),
        (Outcome::Running | Outcome::Pending, _, Some(at)) => format!("started {}", ago(now, at)),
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
///
/// Under the first failing check of a workflow, what its runs on the
/// default branch say about running it again (#669, `run_again`), from
/// the detail read: no line when gic cannot say it.
pub(crate) fn rows(
    checks: &[(Outcome, &CheckRecord)],
    required: &[Option<bool>],
    run_again: &[(String, RunAgain)],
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
    let mut said: Vec<&str> = Vec::new();
    checks
        .iter()
        .zip(&names)
        .enumerate()
        .flat_map(|(i, ((o, c), name))| {
            let note = notes(required.get(i).copied().flatten(), c);
            let mut out = row(*o, c, name, &note, w, now, t);
            let whole = clean(&c.name);
            if seen[name.as_str()] > 1 && width(&whole) > w.name {
                out.push(Line::styled(format!("     {whole}"), t.muted));
            }
            if let ForCheck::Answer(a) = for_check(*o, c, run_again)
                && let Some(workflow) = c.workflow.as_deref()
                && !said.contains(&workflow)
            {
                said.push(workflow);
                if let Some(words) = a.words(Fit::Whole) {
                    out.push(Line::styled(
                        format!("     {} {words}", clean(workflow)),
                        t.muted,
                    ));
                }
            }
            out
        })
        .collect()
}

/// What a workflow's runs on the default branch say about running it
/// again (#669), at three lengths, the longest first: for each failing
/// workflow of `checks` that has an answer, by its name as GitHub has it.
pub(crate) fn run_again_words(
    checks: &[(Outcome, &CheckRecord)],
    run_again: &[(String, RunAgain)],
) -> HashMap<String, [String; 3]> {
    let mut out = HashMap::new();
    for (o, c) in checks {
        if let (ForCheck::Answer(a), Some(workflow)) =
            (for_check(*o, c, run_again), c.workflow.as_deref())
            && let (Some(whole), Some(no_source), Some(count)) = (
                a.words(Fit::Whole),
                a.words(Fit::NoSource),
                a.words(Fit::CountOnly),
            )
        {
            out.insert(workflow.to_owned(), [whole, no_source, count]);
        }
    }
    out
}

/// One check as a row of columns (NEX-294): its mark, `name`, state in
/// its tone, workflow faint and when, muted. A state gic does not know
/// says what the host sent after the row, so the columns stay in place;
/// on a second row under the name when the row has no room for it.
/// `note` (`notes`: required, the attempt) comes after the row the same
/// way (#676).
fn row(
    o: Outcome,
    c: &CheckRecord,
    name: &str,
    note: &str,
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
    let sent = (o == Outcome::Unknown).then(|| format!("({})", clean(&raw(c))));
    let after: Vec<&str> = [sent.as_deref(), (!note.is_empty()).then_some(note)]
        .into_iter()
        .flatten()
        .collect();
    if after.is_empty() {
        return vec![row];
    }
    let after = after.join(" · ");
    if line_width(&row) + 2 + width(&after) <= w.cols {
        row.push_span(Span::styled(format!("  {after}"), t.muted));
        return vec![row];
    }
    vec![row, Line::styled(format!("     {after}"), t.muted)]
}
