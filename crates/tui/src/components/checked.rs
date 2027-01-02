//! The Checked block of the PR view (#672, doc 68 bet 3): what the host
//! says was checked on the head, and what was not. Facts only, from
//! `gic_core::checked`: no score, no ranking of people. A fact gic did
//! not read says not known, with why. The fold (`b`) has the whole block;
//! else the view shows only what it adds to the facts above it (`adds`,
//! NEX-449).

use gic_core::checked::{Checked, Fact, On, Reviewer, Since, Why};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::pr_detail::label;
use super::status::{ViewAge, count};
use super::text::{author, author_cell, clean, width};
use crate::theme::Theme;

/// Owners named by login before the rest are counted.
const OWNERS_SHOWN: usize = 3;

/// Reviewers the block lists; the rest are counted (REVIEWS lists all).
const REVIEWERS_SHOWN: usize = 10;

/// Cells of a short commit ID.
const SHORT: usize = 7;

/// Cells a reviewer's name takes at most: the rows fit the facts column.
const WHO_W: usize = 14;

/// Names a list says before the rest are counted.
const NAMES_SHOWN: usize = 4;

/// The block's rows: a heading, then Review, CI, Tests, Owners and Base.
/// `head` is the head the view shows now: facts read for another one say
/// not known. No rows while no read filled `checked` (the cache read
/// always does), as the Path block. Rows are not wrapped: the PR view
/// hangs them.
pub fn block(
    checked: Option<&Checked>,
    head: Option<&str>,
    me: Option<&str>,
    age: &ViewAge,
    t: &Theme,
) -> Vec<Line<'static>> {
    let Some(checked) = checked else {
        return Vec::new();
    };
    let short = |h: &str| h.chars().take(SHORT).collect::<String>();
    let mut out = vec![Line::raw("")];
    let title = match head {
        Some(h) => format!(" CHECKED ON {}", short(h)),
        None => " CHECKED ON THE HEAD".to_owned(),
    };
    out.push(Line::styled(title, t.head()));
    let c = match head {
        Some(_) if checked.head.as_deref() == head => checked,
        Some(_) if checked.head.is_some() => return with_none(out, Why::OldRead, t),
        Some(_) => return with_none(out, Why::NotRead, t),
        None => return with_none(out, Why::NotRead, t),
    };
    out.extend(reviews(&c.reviews, me, t));
    out.extend(checks(&c.checks, t));
    out.push(labelled("Tests", tests(&c.tests, t), t));
    out.extend(match &c.owners {
        Fact::NotKnown(why) => vec![labelled("Owners", not_known(*why, t), t)],
        Fact::Known(o) => under("Owners", owners(o, true, age, t), t),
    });
    out.push(labelled("Base", base(&c.base, age, t), t));
    out
}

/// One row for a block gic knows nothing of yet, for `why`.
fn with_none(mut out: Vec<Line<'static>>, why: Why, t: &Theme) -> Vec<Line<'static>> {
    out.push(labelled("", not_known(why, t), t));
    out
}

/// What the facts above the Checked rows say already.
#[derive(Debug, Clone, Copy, Default)]
pub struct Said {
    /// Merge names the required checks that never reported.
    pub missing: bool,
    /// The Base line shows, with its drift.
    pub base: bool,
}

/// "Nothing that landed touches your files" is said by no row, so its age
/// has no place: past this gic says that it does not know. The session
/// reads the base again only when the user asks.
const BASE_OLD_MS: i64 = 3_600_000;

/// What the block adds to the facts above it (NEX-449), under one label:
/// approvals and change requests that are not for the head, or by an
/// account GitHub does not count; a required check that failed and then
/// passed; that no test file changed; the code owners. What the view does
/// not know and no other fact says is one row. No rows when nothing adds,
/// and none for another head than the view's: Merge and Size say then that
/// they are not read for this one, and CI shows its state with no counts.
pub fn adds(
    checked: Option<&Checked>,
    head: Option<&str>,
    me: Option<&str>,
    said: Said,
    age: &ViewAge,
    t: &Theme,
) -> Vec<Line<'static>> {
    let Some(c) = checked.filter(|c| head.is_some() && c.head.as_deref() == head) else {
        return Vec::new();
    };
    let mut rows: Rows = Vec::new();
    // What is not known here, with why.
    let mut unknown: Vec<String> = Vec::new();
    let mut not = |what: &str, why: Why| match why {
        // The facts above say these: not read for this head, or only the
        // first files read. A CODEOWNERS that nobody asked for is on most
        // PRs: only the whole block says it.
        Why::OwnersNotRead | Why::NotRead | Why::OldRead | Why::FilesNotRead | Why::NotOpen => {}
        why => unknown.push(format!("{what} ({})", why.words())),
    };
    match &c.reviews {
        Fact::Known(r) => rows.extend(reviews_add(r, me, t)),
        Fact::NotKnown(why) => not("who approved the head", *why),
    }
    match &c.checks {
        Fact::Known(x) => {
            if !said.missing && !x.missing.is_empty() {
                let words = format!("required checks never reported: {}", names(&x.missing));
                rows.push(vec![Span::styled(words, t.alert)]);
            }
            rows.extend(passed_after_failing(x, t));
        }
        Fact::NotKnown(why) => not("required checks", *why),
    }
    match &c.tests {
        // Size counts the test files that changed.
        Fact::Known(x) if x.test_files == 0 => rows.push(tests(&c.tests, t)),
        // Size says that only the first files are read.
        _ => {}
    }
    match &c.owners {
        Fact::Known(o) if !o.owners.is_empty() || o.error_lines > 0 => {
            rows.extend(owners(o, false, age, t));
        }
        Fact::Known(_) | Fact::NotKnown(Why::Cut) => {}
        Fact::NotKnown(why) => not("owners", *why),
    }
    if let Fact::Known(x) = &c.checks
        && x.attempt_not_known > 0
    {
        let runs = count(x.attempt_not_known, "required run", "required runs");
        unknown.push(format!("the attempt of {runs}"));
    }
    match &c.base {
        _ if said.base => {}
        Fact::NotKnown(Why::NotOpen) => {}
        Fact::NotKnown(why) => unknown.push(format!("what landed since ({})", why.words())),
        Fact::Known(b) if b.behind > 0 && b.touching.is_none() => {
            unknown.push("whether what landed since changed its files".to_owned());
        }
        Fact::Known(b) if b.behind > 0 && !b.all_read => {
            unknown.push("some of what landed since (not all read)".to_owned());
        }
        Fact::Known(_) => {}
    }
    if let Fact::Known(b) = &c.base
        && !said.base
        && let Some(old) = age.past(b.read_at_ms, BASE_OLD_MS)
    {
        unknown.push(format!("what landed in the last {old}"));
    }
    if !unknown.is_empty() {
        rows.push(vec![
            Span::styled(t.icons.unknown, t.muted),
            Span::styled(format!(" not known: {}", unknown.join(" · ")), t.muted),
        ]);
    }
    under("Checked", rows, t)
}

/// The reviews that say more than the Review line and REVIEWS: an
/// approval or a change request on another commit than the head, or by an
/// account without write access. Then who did approve the head.
fn reviews_add(r: &gic_core::checked::Reviews, me: Option<&str>, t: &Theme) -> Rows {
    let opinion = |x: &&Reviewer| matches!(x.state.as_str(), "APPROVED" | "CHANGES_REQUESTED");
    let other: Vec<&Reviewer> = (r.rows.iter())
        .filter(opinion)
        .filter(|x| x.on != On::Head || x.writer == Some(false))
        .collect();
    let mut rows = reviewer_rows(&other, me, t);
    let h = r.on_head;
    let not_sure = h.kind_not_known + h.write_not_known + h.commit_not_known > 0;
    if not_sure || other.iter().any(|x| x.approved()) {
        rows.push(approvals(h, t));
    }
    if r.cut {
        rows.push(cut_reviews(t));
    }
    rows
}

/// Rows of a fact, without their label.
type Rows = Vec<Vec<Span<'static>>>;

/// `rows` under one label, which leads the first.
fn under(name: &str, rows: Rows, t: &Theme) -> Vec<Line<'static>> {
    (rows.into_iter().enumerate())
        .map(|(i, spans)| labelled(if i == 0 { name } else { "" }, spans, t))
        .collect()
}

fn labelled(name: &str, spans: Vec<Span<'static>>, t: &Theme) -> Line<'static> {
    let mut all = vec![label(name, t)];
    all.extend(spans);
    Line::from(all)
}

fn not_known(why: Why, t: &Theme) -> Vec<Span<'static>> {
    vec![
        Span::styled(t.icons.unknown, t.muted),
        Span::styled(format!(" not known ({})", why.words()), t.muted),
    ]
}

/// `a, b, c and 2 more`.
fn names(list: &[String]) -> String {
    let shown: Vec<String> = list.iter().take(NAMES_SHOWN).map(|n| clean(n)).collect();
    match list.len().saturating_sub(NAMES_SHOWN) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

/// A state as words.
fn state_words(state: &str) -> String {
    match state {
        "APPROVED" => "approved".into(),
        "CHANGES_REQUESTED" => "wants changes".into(),
        "COMMENTED" => "commented".into(),
        "DISMISSED" => "dismissed".into(),
        other => clean(other).to_lowercase().replace('_', " "),
    }
}

/// The commit a review was on, as the version column says it, and
/// what came since.
fn on_spans(r: &Reviewer, t: &Theme) -> Vec<Span<'static>> {
    match &r.on {
        On::Head => vec![Span::styled("head", t.good)],
        On::Older { commit, since } => {
            let short: String = commit.chars().take(SHORT).collect();
            let since = match since {
                Since::Commits(1) => "1 commit since".to_owned(),
                Since::Commits(n) => format!("{n} commits since"),
                Since::Gone => "not in the PR now".to_owned(),
                Since::NotKnown => "since not known".to_owned(),
            };
            vec![
                Span::styled(short, t.notable),
                Span::styled(format!("  {since}"), t.muted),
            ]
        }
        On::NoCommit => vec![Span::styled("GitHub names no commit", t.muted)],
        On::NotKnown => vec![
            Span::styled(t.icons.unknown, t.muted),
            Span::styled(" commit not known", t.muted),
        ],
    }
}

fn reviews(
    f: &Fact<gic_core::checked::Reviews>,
    me: Option<&str>,
    t: &Theme,
) -> Vec<Line<'static>> {
    let r = match f {
        Fact::NotKnown(why) => return vec![labelled("Review", not_known(*why, t), t)],
        Fact::Known(r) => r,
    };
    let mut out = reviewer_rows(&r.rows.iter().collect::<Vec<_>>(), me, t);
    if r.rows.is_empty() {
        out.push(vec![Span::styled("no review", t.notable)]);
    }
    out.push(approvals(r.on_head, t));
    if r.cut {
        out.push(cut_reviews(t));
    }
    under("Review", out, t)
}

/// A row for each reviewer, at most `REVIEWERS_SHOWN`, the rest counted.
fn reviewer_rows(all: &[&Reviewer], me: Option<&str>, t: &Theme) -> Rows {
    let mut out = Vec::new();
    // A bot's cell is its name and a muted ` b` (`author_cell`).
    let shown = &all[..all.len().min(REVIEWERS_SHOWN)];
    let who_w = (shown.iter())
        .map(|x| match (&x.login, x.kind) {
            (Some(l), gic_proto::AuthorKind::Bot) => width(&clean(l)) + super::text::BOT.len(),
            _ => width(&author(x.login.as_deref(), x.kind, me)),
        })
        .max()
        .unwrap_or(0)
        .min(WHO_W);
    let state_w = (shown.iter())
        .map(|x| width(&state_words(&x.state)))
        .max()
        .unwrap_or(0);
    for x in shown {
        let [who, bot] = author_cell(x.login.as_deref(), x.kind, me, who_w, t);
        let state = state_words(&x.state);
        let tone = match x.state.as_str() {
            "APPROVED" => t.body,
            "CHANGES_REQUESTED" => t.alert,
            _ => t.muted,
        };
        let mut spans = vec![
            who,
            bot,
            Span::raw("  "),
            Span::styled(format!("{state:<state_w$}"), tone),
            Span::raw("  "),
        ];
        spans.extend(on_spans(x, t));
        // GitHub does not count an opinion of an account that cannot
        // write to the repo.
        if x.writer == Some(false) {
            spans.push(Span::styled(" · no write access", t.muted));
        }
        out.push(spans);
    }
    let more = all.len().saturating_sub(REVIEWERS_SHOWN);
    if more > 0 {
        let more = format!(
            "+{} · REVIEWS lists all",
            count(more as u64, "more reviewer", "more reviewers")
        );
        out.push(vec![Span::styled(more, t.muted)]);
    }
    out
}

/// GitHub cut the list of reviews.
fn cut_reviews(t: &Theme) -> Vec<Span<'static>> {
    vec![Span::styled(
        "GitHub listed only part of the reviews: more may exist",
        t.muted,
    )]
}

/// Who approved the head, people apart from bots: a bot's approval is
/// never a person's.
fn approvals(h: gic_core::checked::OnHead, t: &Theme) -> Vec<Span<'static>> {
    let mut said = match (h.people, h.bots) {
        (0, 0) => vec![Span::styled("no approval of the head", t.notable)],
        (0, b) => vec![Span::styled(
            format!("no person approved the head; {}", count(b, "bot", "bots")),
            t.notable,
        )],
        (p, 0) => vec![Span::raw(format!(
            "{} approved the head",
            count(p, "person", "people")
        ))],
        (p, b) => vec![Span::raw(format!(
            "{} and {} approved the head",
            count(p, "person", "people"),
            count(b, "bot", "bots")
        ))],
    };
    if h.kind_not_known > 0 {
        said.push(Span::styled(
            format!(" · {} by an account of a kind not known", h.kind_not_known),
            t.muted,
        ));
    }
    if h.without_write > 0 {
        said.push(Span::styled(
            format!(
                " · {} without write access",
                count(h.without_write, "approval", "approvals")
            ),
            t.muted,
        ));
    }
    if h.write_not_known > 0 {
        said.push(Span::styled(
            format!(
                " · {} whose write access is not known",
                count(h.write_not_known, "approval", "approvals")
            ),
            t.muted,
        ));
    }
    if h.commit_not_known > 0 {
        said.push(Span::styled(
            format!(
                " · {} whose commit is not known",
                count(h.commit_not_known, "approval", "approvals")
            ),
            t.muted,
        ));
    }
    said
}

fn checks(f: &Fact<gic_core::checked::Checks>, t: &Theme) -> Vec<Line<'static>> {
    let c = match f {
        Fact::NotKnown(why) => {
            let mut spans = vec![Span::styled("required checks ", t.muted)];
            spans.extend(not_known(*why, t));
            return vec![labelled("CI", spans, t)];
        }
        Fact::Known(c) => c,
    };
    let total = c.required.len();
    if total == 0 {
        return vec![labelled("CI", vec![Span::raw("no required checks")], t)];
    }
    let ran = total - c.missing.len();
    let mut first = vec![Span::raw(format!(
        "{ran} of {} reported",
        count(total as u64, "required check", "required checks")
    ))];
    if !c.missing.is_empty() {
        first.push(Span::styled(
            format!(" · never reported: {}", names(&c.missing)),
            t.alert,
        ));
    }
    let mut out = vec![first];
    out.extend(passed_after_failing(c, t));
    // Every job of a run shares its attempt: of these gic knows only
    // that their run ran again, never that they failed first.
    if !c.run_ran_again.is_empty() {
        let jobs: Vec<String> = (c.run_ran_again.iter())
            .map(|(name, attempt)| format!("{} (attempt {attempt})", clean(name)))
            .collect();
        out.push(vec![Span::styled(
            format!("their run ran again: {}", names(&jobs)),
            t.muted,
        )]);
    }
    if c.attempt_not_known > 0 {
        out.push(vec![Span::styled(
            format!(
                "attempt not known for {}",
                count(c.attempt_not_known, "required run", "required runs")
            ),
            t.muted,
        )]);
    }
    under("CI", out, t)
}

/// The required checks that failed on the head and then passed when they
/// ran again, a row each.
fn passed_after_failing(c: &gic_core::checked::Checks, t: &Theme) -> Rows {
    let mut out: Rows = (c.passed_after_failing.iter().take(NAMES_SHOWN))
        .map(|(name, attempt)| {
            vec![Span::styled(
                format!("{} failed, then passed on attempt {attempt}", clean(name)),
                t.notable,
            )]
        })
        .collect();
    let more = c.passed_after_failing.len().saturating_sub(NAMES_SHOWN);
    if more > 0 {
        let more = format!("+{more} more passed after failing");
        out.push(vec![Span::styled(more, t.notable)]);
    }
    out
}

fn tests(f: &Fact<gic_core::checked::Tests>, t: &Theme) -> Vec<Span<'static>> {
    match f {
        Fact::NotKnown(why) => not_known(*why, t),
        Fact::Known(x) if x.test_files == 0 => {
            vec![Span::styled("no test file changed", t.notable)]
        }
        Fact::Known(x) => vec![Span::raw(format!(
            "{} of {} changed",
            count(x.test_files, "test file", "test files"),
            count(x.files, "file", "files")
        ))],
    }
}

/// Who owns the files. `whole`: also how many files have no owner.
fn owners(o: &gic_core::checked::Owners, whole: bool, view: &ViewAge, t: &Theme) -> Rows {
    let age = view.within(o.read_at_ms, t);
    if !o.file {
        let mut spans = vec![Span::styled("the base has no CODEOWNERS file", t.muted)];
        spans.extend(age);
        return vec![spans];
    }
    let mut out = Vec::new();
    for x in o.owners.iter().take(OWNERS_SHOWN) {
        let mut spans = vec![Span::raw(format!(
            "{} owns {}",
            clean(&x.name),
            count(x.files, "file", "files")
        ))];
        let (said, tone): (&str, Style) = match x.approved_head {
            Some(true) => (" · approved the head", t.good),
            Some(false) => (" · did not approve the head", t.notable),
            None => ("", t.muted),
        };
        if !said.is_empty() {
            spans.push(Span::styled(said, tone));
        }
        if out.is_empty() {
            spans.extend(age.clone());
        }
        out.push(spans);
    }
    let more = o.owners.len().saturating_sub(OWNERS_SHOWN);
    let mut rest = Vec::new();
    if more > 0 {
        rest.push(count(more as u64, "more owner", "more owners"));
    }
    if whole && o.without_owner > 0 {
        rest.push(format!(
            "{} without an owner",
            count(o.without_owner, "file", "files")
        ));
    }
    if o.error_lines > 0 {
        rest.push(format!(
            "{} with errors left out, as GitHub does",
            count(o.error_lines, "CODEOWNERS line", "CODEOWNERS lines")
        ));
    }
    if !rest.is_empty() {
        let first = out.is_empty();
        let mut spans = vec![Span::styled(rest.join(" · "), t.muted)];
        if first {
            spans.extend(age);
        }
        out.push(spans);
    }
    out
}

/// The base as the Base line's drift says it: merged branches' commits
/// counted when GitHub counted them, and the read's age.
fn base(f: &Fact<gic_core::checked::Base>, age: &ViewAge, t: &Theme) -> Vec<Span<'static>> {
    let b = match f {
        Fact::NotKnown(why) => return not_known(*why, t),
        Fact::Known(b) => b,
    };
    let too = if b.first_parent {
        ""
    } else {
        ", merged branches' commits too"
    };
    let mut spans = vec![Span::raw(format!(
        "{} behind {}{too}",
        count(b.behind, "commit", "commits"),
        clean(&b.name)
    ))];
    spans.extend(age.within(b.read_at_ms, t));
    let some = if b.all_read { "" } else { " (of those read)" };
    // "No PR" only when each file list is whole: a cut one may hold them.
    let may = b.may_touch.unwrap_or(0);
    match b.touching {
        Some(0) if may == 0 => spans.push(Span::styled(
            format!(" · no PR that landed since changed its files{some}"),
            t.muted,
        )),
        Some(0) => spans.push(Span::styled(
            format!(
                " · {} that landed since may have changed its files{some}",
                count(may, "PR", "PRs")
            ),
            t.notable,
        )),
        Some(n) => {
            let more = match may {
                0 => String::new(),
                may => format!(", {may} more may have"),
            };
            spans.push(Span::styled(
                format!(
                    " · {} that landed since changed its files{more}{some}",
                    count(n, "PR", "PRs")
                ),
                t.notable,
            ));
        }
        None => spans.push(Span::styled(
            " · PRs that changed its files not known",
            t.muted,
        )),
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_core::checked::{Base, Checks, OnHead, Owner, Owners, Reviews, Tests};
    use gic_core::config::IconSet;
    use gic_proto::AuthorKind::{Bot, User};

    /// The time every block is drawn at.
    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn reviewer(who: &str, kind: gic_proto::AuthorKind, state: &str, on: On) -> Reviewer {
        Reviewer {
            login: Some(who.into()),
            kind,
            state: state.into(),
            at_ms: Some(1),
            on,
            writer: matches!(state, "APPROVED" | "CHANGES_REQUESTED").then_some(true),
        }
    }

    fn older(c: char, since: Since) -> On {
        On::Older {
            commit: oid(c),
            since,
        }
    }

    /// The mockup's PR (doc 68, bet 3): an approval of an older commit, a
    /// bot's of the head, a change request whose commit a force push took
    /// out, a dismissed approval; a required check that never reported
    /// and one that passed on a run again.
    fn mockup() -> Checked {
        Checked {
            head: Some(oid('f')),
            reviews: Fact::Known(Reviews {
                rows: vec![
                    reviewer("lena", User, "APPROVED", older('b', Since::Commits(3))),
                    reviewer("copilot-pull-request-reviewer", Bot, "APPROVED", On::Head),
                    reviewer("akira", User, "CHANGES_REQUESTED", older('9', Since::Gone)),
                    reviewer("mo", User, "DISMISSED", older('a', Since::NotKnown)),
                    Reviewer {
                        writer: Some(false),
                        ..reviewer("drive-by", User, "APPROVED", On::Head)
                    },
                ],
                cut: false,
                on_head: OnHead {
                    bots: 1,
                    without_write: 1,
                    ..OnHead::default()
                },
            }),
            checks: Fact::Known(Checks {
                required: ["build", "docs-check", "e2e"].map(String::from).to_vec(),
                missing: vec!["docs-check".into()],
                passed_after_failing: vec![("e2e".into(), 2)],
                run_ran_again: vec![("build".into(), 2)],
                attempt_not_known: 0,
            }),
            tests: Fact::Known(Tests {
                test_files: 0,
                files: 9,
            }),
            owners: Fact::Known(Owners {
                file: true,
                owners: vec![
                    Owner {
                        name: "@acme/payments".into(),
                        files: 3,
                        approved_head: None,
                    },
                    Owner {
                        name: "@lena".into(),
                        files: 2,
                        approved_head: Some(false),
                    },
                ],
                without_owner: 4,
                error_lines: 1,
                read_at_ms: NOW - 3 * DAY,
            }),
            base: Fact::Known(Base {
                name: "main".into(),
                behind: 197,
                first_parent: true,
                read_at_ms: NOW - 2 * 60_000,
                touching: Some(1),
                may_touch: Some(0),
                all_read: true,
            }),
        }
    }

    /// Each case of the issue: the mockup, a bot's approval alone, no
    /// approval, a cut read, and a block gic has not read.
    fn cases() -> Vec<(&'static str, Option<Checked>)> {
        let mut bot = mockup();
        bot.reviews = Fact::Known(Reviews {
            rows: vec![reviewer(
                "copilot-pull-request-reviewer",
                Bot,
                "APPROVED",
                On::Head,
            )],
            cut: false,
            on_head: OnHead {
                bots: 1,
                ..OnHead::default()
            },
        });
        let mut none = mockup();
        none.reviews = Fact::Known(Reviews {
            rows: vec![],
            cut: false,
            on_head: OnHead::default(),
        });
        none.checks = Fact::Known(Checks {
            required: vec![],
            missing: vec![],
            passed_after_failing: vec![],
            run_ran_again: vec![],
            attempt_not_known: 0,
        });
        none.owners = Fact::Known(Owners {
            file: false,
            owners: vec![],
            without_owner: 9,
            error_lines: 0,
            read_at_ms: NOW - 3 * DAY,
        });
        let mut cut = mockup();
        cut.reviews = Fact::Known(Reviews {
            rows: vec![
                reviewer("lena", User, "APPROVED", On::Head),
                reviewer("old", User, "APPROVED", On::NotKnown),
            ],
            cut: true,
            on_head: OnHead {
                people: 1,
                commit_not_known: 1,
                ..OnHead::default()
            },
        });
        cut.checks = Fact::NotKnown(Why::Cut);
        cut.tests = Fact::NotKnown(Why::Cut);
        cut.owners = Fact::NotKnown(Why::OwnersNotRead);
        cut.base = Fact::NotKnown(Why::BaseNotRead);
        vec![
            ("mockup", Some(mockup())),
            ("bot only", Some(bot)),
            ("no approval", Some(none)),
            ("cut read", Some(cut)),
            ("an older head", {
                let mut c = mockup();
                c.head = Some(oid('e'));
                Some(c)
            }),
            ("no head", {
                let mut c = mockup();
                c.head = None;
                Some(c)
            }),
        ]
    }

    fn text(lines: &[Line<'_>]) -> String {
        lines
            .iter()
            .map(|l| {
                let s: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
                s.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A view read just now.
    fn view_age() -> ViewAge {
        ViewAge::new(NOW, NOW)
    }

    fn table(set: IconSet) -> String {
        let t = Theme::new(set, false);
        let head = oid('f');
        cases()
            .into_iter()
            .map(|(name, c)| {
                format!(
                    "{name}:{}",
                    text(&block(c.as_ref(), Some(&head), None, &view_age(), &t))
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    #[test]
    fn every_case_unicode() {
        insta::assert_snapshot!(table(IconSet::Unicode));
    }

    #[test]
    fn every_case_ascii() {
        insta::assert_snapshot!(table(IconSet::Ascii));
    }

    /// At most `REVIEWERS_SHOWN` reviewers; the rest are counted.
    #[test]
    fn many_reviewers_are_counted() {
        let t = Theme::new(IconSet::Unicode, false);
        let mut c = mockup();
        c.reviews = Fact::Known(Reviews {
            rows: (0..12)
                .map(|i| reviewer(&format!("r{i}"), User, "COMMENTED", On::Head))
                .collect(),
            cut: false,
            on_head: OnHead::default(),
        });
        let said = text(&block(Some(&c), Some(&oid('f')), None, &view_age(), &t));
        assert_eq!(said.matches("commented").count(), REVIEWERS_SHOWN, "{said}");
        assert!(
            said.contains("+2 more reviewers · REVIEWS lists all"),
            "{said}"
        );
    }

    /// Review of #850: the Base row says what the Base line says: GitHub's
    /// count holds merged branches' commits, and the read has an age.
    #[test]
    fn the_base_keeps_the_base_lines_words() {
        let t = Theme::new(IconSet::Unicode, false);
        let mut c = mockup();
        if let Fact::Known(b) = &mut c.base {
            b.first_parent = false;
        }
        let said = text(&block(Some(&c), Some(&oid('f')), None, &view_age(), &t));
        assert!(
            said.contains("197 commits behind main, merged branches' commits too (as of 2m ago)"),
            "{said}"
        );
    }

    /// "No PR" only when each PR that landed since has a whole file list.
    #[test]
    fn a_pr_that_may_touch_the_files_is_counted() {
        let t = Theme::new(IconSet::Unicode, false);
        let said = |touching, may| {
            let mut c = mockup();
            if let Fact::Known(b) = &mut c.base {
                (b.touching, b.may_touch) = (Some(touching), Some(may));
            }
            let all = text(&block(Some(&c), Some(&oid('f')), None, &view_age(), &t));
            all.lines()
                .last()
                .unwrap()
                .split(") · ")
                .nth(1)
                .unwrap()
                .to_owned()
        };
        assert_eq!(said(0, 0), "no PR that landed since changed its files");
        assert_eq!(
            said(0, 1),
            "1 PR that landed since may have changed its files"
        );
        assert_eq!(
            said(2, 1),
            "2 PRs that landed since changed its files, 1 more may have"
        );
    }

    /// Facts read for another head say not known, never this head's.
    #[test]
    fn facts_of_another_head_are_not_known() {
        let t = Theme::new(IconSet::Unicode, false);
        let other = oid('e');
        let said = text(&block(Some(&mockup()), Some(&other), None, &view_age(), &t));
        assert!(
            said.contains("not known (read for an older head)"),
            "{said}"
        );
        assert!(!said.contains("lena"), "{said}");
        let said = text(&block(Some(&mockup()), None, None, &view_age(), &t));
        assert!(said.contains("CHECKED ON THE HEAD"), "{said}");
        assert!(said.contains("not known (not read yet)"), "{said}");
        // No read filled it yet: no block, as the Path block.
        assert!(block(None, Some(&other), None, &view_age(), &t).is_empty());
        // Outside the fold: nothing of another head.
        for head in [Some(other.as_str()), None] {
            let rows = adds(
                Some(&mockup()),
                head,
                None,
                Said::default(),
                &view_age(),
                &t,
            );
            assert!(rows.is_empty(), "{}", text(&rows));
        }
    }
}
