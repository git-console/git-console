//! The records of `gic issue list|show|status` and of the issue writes
//! (NEX-425, `docs/specs/issues.md` "CLI and MCP"). Built from stored
//! data only: a fact gic does not know is `unknown` with a reason field,
//! never `null` or a default.

use gic_proto::{AuthorKind, Host, IssueState};
use serde_json::Value;

use crate::cache::{Cache, StoredIssue, StoredIssueDetail};
use crate::ci::{CiNow, Why};
use crate::grammar::IssueTarget;
use crate::issues::{ClosedBy, Fix, FixPr, IssueRecord, Ship, Tab};
use crate::provider::Provider;
use crate::records::{self as r, Confidentiality, OrUnknown, Trust, Visibility, value};
use crate::text::clean;
use crate::{Error, Result};

/// Host text in `issue list` records.
pub const UNTRUSTED_ISSUE_LIST: &[&str] = &[
    "repo",
    "title",
    "url",
    "author",
    "labels",
    "assignees",
    "fix_pr",
    "ship_pr",
    "release",
];

/// Host text in `issue status` records.
pub const UNTRUSTED_ISSUE_STATUS: &[&str] = &[
    "issue",
    "repo",
    "title",
    "url",
    "status",
    "closed_by_pr",
    "closed_by_commit",
    "closed_by_actor",
    "fix_pr",
    "duplicate_of",
    "pr",
    "author",
    "merge_commit",
    "ship_pr",
    "release",
];

/// Host text in `issue show` records.
pub const UNTRUSTED_ISSUE_SHOW: &[&str] = &[
    "issue",
    "repo",
    "title",
    "url",
    "author",
    "author_association",
    "issue_type",
    "status",
    "fields",
    "labels",
    "assignees",
    "id",
    "text",
    "body",
    "minimized_reason",
];

/// Host text in the issue writes' records. The body is the user's own
/// text, but an agent may have copied it from host text.
pub const UNTRUSTED_ISSUE_WRITE: &[&str] = &[
    "issue",
    "updated_at",
    "body",
    "add",
    "remove",
    "duplicate_of",
    "to",
    "moved_to",
    "lines",
    "skipped",
    "message",
];

/// The most rows `issue list` reads from a tab.
pub const LIST_MAX: usize = 2000;

/// Host text in `issue triage` records.
pub const UNTRUSTED_TRIAGE: &[&str] = &[
    "repo",
    "title",
    "url",
    "reporter",
    "labels",
    "assignees",
    "tags",
    "similar",
    "suggestions",
    "staged",
    "repos.repo",
    "repos.intake_label",
    "repos.needs_info_label",
];

/// Rows `issue triage` prints at most.
pub const TRIAGE_MAX: usize = 1000;

/// The records of `gic issue triage`: `meta`, the queue's rows in lane
/// order (only `repo`'s with `--repo`; the first `limit`), `end`.
pub fn triage_records(
    account: &str,
    q: &crate::triage::Queue,
    repo: Option<&str>,
    limit: Option<usize>,
    now_ms: i64,
    (host, vis): (&Host, &Visibility),
    config: &crate::triage::TriageConfig,
) -> Vec<Value> {
    use crate::records::TriageRecord as T;
    use crate::triage::{FirstReply, Known, Lane, Rule};
    let lane_word = |l: Lane| match l {
        Lane::ReporterReplied => "reporter_replied",
        Lane::New => "new",
        Lane::Questions => "questions",
        Lane::Suggests => "suggests",
        Lane::Staged => "staged",
        Lane::Sending => "sending",
    };
    let rule_word = |r: Rule| match r {
        Rule::New => "new",
        Rule::ReporterReplied => "reporter_replied",
        Rule::Question => "question",
        Rule::Intake => "intake",
        Rule::Reopened => "reopened",
        Rule::MemberUnknown => "member_unknown",
    };
    let kept: Vec<(Lane, &crate::triage::Row)> = q
        .lanes
        .iter()
        .flat_map(|(l, rows)| rows.iter().map(move |r| (*l, r)))
        .filter(|(_, r)| repo.is_none_or(|n| r.issue.record.repo.full_name.eq_ignore_ascii_case(n)))
        .collect();
    let shown = limit.map_or(kept.len(), |n| n.min(kept.len()));
    let rows: Vec<r::TriageRow> = kept[..shown]
        .iter()
        .map(|(lane, row)| {
            let i = &row.issue.record;
            let j = &row.judged;
            let (member_reply, first) = match &j.first_reply {
                FirstReply::Yes { at_ms, .. } => ("yes", Some(*at_ms)),
                FirstReply::No => ("no", None),
                FirstReply::NotKnown => ("unknown", None),
            };
            let waits_from = row.wait_from_ms();
            let facts_current = row.known == Known::Current;
            let unread = row.known == Known::NotRead;
            let (state, state_unknown) = match state_of(&row.issue) {
                // A decision on an issue that moved: its old row is as it
                // was, never open here.
                ("open", ..) if row.known == Known::Left => ("unknown", Some("moved")),
                (state, why, _) => (state, why),
            };
            let wait_level = match waits_from.map(|f| now_ms - f) {
                _ if !facts_current => "unknown",
                None => "none",
                Some(w) if w >= q.alert_ms => "alert",
                Some(w) if w >= q.warn_ms => "warn",
                Some(_) => "ok",
            };
            r::TriageRow {
                id: row.issue.id.to_string(),
                repo: clean(&i.repo.full_name),
                number: i.number,
                title: clean(&i.title),
                url: url(host, &i.repo.full_name, i.number),
                lane: lane_word(*lane),
                rules: j.rules.iter().map(|r| rule_word(*r)).collect(),
                state: if unread { "unknown" } else { state },
                state_unknown: if unread {
                    Some("not_read_again")
                } else {
                    state_unknown
                },
                state_read_at_ms: row.open_at_ms,
                facts_current,
                waiting_since_ms: waits_from,
                wait_level,
                reporter: i.author_login.as_deref().map(clean),
                reporter_kind: kind_word(i.author_kind),
                reporter_association: Some(clean(&i.author_association)),
                last: j.last.map(|(w, _)| w.word()),
                last_at_ms: j.last.map(|(_, at)| at),
                member_reply,
                first_member_reply_at_ms: first,
                comments_member: j.counts.member,
                comments_reporter: j.counts.reporter,
                comments_bot: j.counts.bot,
                comments_other: j.counts.other,
                comments_total: row.facts.comments_total,
                labels: i.labels.iter().map(|l| clean(&l.name)).collect(),
                assignees: i.assignees.iter().map(|a| clean(&a.login)).collect(),
                tags: row.tags.iter().map(|t| clean(&t.words())).collect(),
                similar: row
                    .similar
                    .iter()
                    .map(|s| format!("{}#{}", clean(&s.full_name), s.number))
                    .collect(),
                suggestions: row.facts.suggestions.as_ref().map(|list| {
                    list.iter()
                        .map(|s| clean(&crate::triage::suggestion_words(s)))
                        .collect()
                }),
                staged: row
                    .staged
                    .as_ref()
                    .map(|s| s.writes.iter().map(|w| clean(&w.words())).collect()),
                can_label: row.facts.can.label,
                can_close: row.facts.can.close,
                created_at_ms: i.created_at_ms,
                updated_at_ms: i.updated_at_ms,
                read_at_ms: row.facts_at_ms,
                trust: trust_of(i, vis, staged_repos(row).iter().map(String::as_str)),
            }
        })
        .collect();
    let label = |name: Option<&str>, unknown: bool| match name {
        None if unknown => OrUnknown::UNKNOWN,
        name => OrUnknown::Known(name.map(clean)),
    };
    let label_unknown = |s: &crate::triage::RepoState, unknown: bool| {
        // Labels are counted only once the repo's facts were read.
        let why = if s.labels_total > 0 {
            "more_than_read"
        } else {
            "not_read"
        };
        unknown.then_some(why)
    };
    let looked_at: Vec<&crate::triage::RepoState> = q
        .repos
        .iter()
        .filter(|s| repo.is_none_or(|n| s.full_name.eq_ignore_ascii_case(n)))
        .collect();
    // The meta names every repo and its labels, also one with no row
    // (#645).
    let meta_trust = Trust::strictest(
        rows.iter()
            .map(|r| r.trust)
            .chain(looked_at.iter().map(|s| repo_trust(s.private)))
            // `meta.repo` names it, also when the queue does not look at
            // it; a repo gic does not store is `unknown`, never public.
            .chain(
                repo.filter(|_| looked_at.is_empty())
                    .map(|n| Trust::host_text(vis.of_name_any_case(n))),
            ),
    );
    let (repo_status, repo_hint) = repo
        .map(|n| triage_repo_status(n, &looked_at, config))
        .unzip();
    let repos = looked_at
        .into_iter()
        .map(|s| r::TriageRepoMeta {
            repo: clean(&s.full_name),
            permission: s
                .permission
                .as_deref()
                .map_or_else(|| "unknown".to_owned(), |p| clean(p).to_lowercase()),
            triaged: s.triaged,
            synced_at_ms: s.sync.as_ref().and_then(|x| x.last_synced_at_ms),
            complete: s.sync.as_ref().and_then(|x| x.complete),
            error: s
                .sync
                .as_ref()
                .and_then(|x| x.last_error.as_ref())
                .map(|e| e.code.clone()),
            total: s.sync.as_ref().and_then(|x| x.total),
            intake_label: label(s.intake.as_deref(), s.intake_unknown),
            intake_label_unknown: label_unknown(s, s.intake_unknown),
            needs_info_label: label(s.needs_info.as_deref(), s.needs_info_unknown),
            needs_info_label_unknown: label_unknown(s, s.needs_info_unknown),
        })
        .collect();
    let days = |d: Option<u32>, default: u32| d.unwrap_or(default);
    let mut out = vec![value(T::Meta(Box::new(r::TriageMeta {
        schema: crate::agent::SCHEMA,
        command: "issue triage",
        account: account.to_owned(),
        read_at_ms: now_ms,
        repo: repo.map(clean),
        repo_status,
        repo_hint: repo_hint.flatten(),
        synced_at_ms: q.sync.as_ref().and_then(|s| s.last_synced_at_ms),
        error: q
            .sync
            .as_ref()
            .and_then(|s| s.last_error.as_ref())
            .map(|e| e.code.clone()),
        repos,
        repos_unknown: q.unknown_repos,
        waiting: q.waiting(),
        not_read: q.not_read(),
        staged: q.staged(),
        waiting_on_reporter: q.on_reporter.len(),
        waiting_on_reporter_unknown: q.on_reporter_unknown,
        snoozed: q.snoozed.len(),
        decisions_not_shown: q.decisions_not_shown,
        warn_days: days(config.warn_days, crate::triage::WARN_DAYS),
        alert_days: days(config.alert_days, crate::triage::ALERT_DAYS),
        window_days: days(config.window_days, crate::triage::WINDOW_DAYS),
        untrusted_fields: UNTRUSTED_TRIAGE,
        trust: meta_trust,
    })))];
    let count = rows.len();
    out.extend(rows.into_iter().map(|r| value(T::Issue(Box::new(r)))));
    out.push(value(T::End(r::OneEnd {
        count,
        more: kept.len() > shown,
        next: None,
    })));
    out
}

/// What `issue triage --repo` says of a repo: whether its queue was read,
/// and when not, what to do (as NEX-362 for `activity`). Only `read` with
/// a complete read of the repo means that no row says "nothing waits". `looked_at`: the repo's state, when
/// the queue looks at it.
fn triage_repo_status(
    repo: &str,
    looked_at: &[&crate::triage::RepoState],
    config: &crate::triage::TriageConfig,
) -> (&'static str, Option<String>) {
    let name = clean(repo);
    let Some(s) = looked_at.first() else {
        return if config.skips(repo) {
            (
                "skipped",
                Some(format!(
                    "{name} is under [issues.triage] skip in the config: gic does not read it here"
                )),
            )
        } else if config.repos.iter().any(|r| r.eq_ignore_ascii_case(repo)) {
            (
                "queued",
                Some(format!(
                    "{name} is in [issues.triage] repos but was not read yet, or GitHub did not \
                     find it: check the name, then run again with --sync"
                )),
            )
        } else {
            (
                "not_read",
                Some(format!(
                    "{name} is not among the repos you triage here: gic did not read it. Add it \
                     to [issues.triage] repos in the config, then run again with --sync"
                )),
            )
        };
    };
    match &s.permission {
        Some(_)
            if s.triaged
                && s.sync
                    .as_ref()
                    .is_some_and(|y| y.last_synced_at_ms.is_some()) =>
        {
            ("read", None)
        }
        Some(p) if !s.triaged => (
            "not_triaged",
            Some(format!(
                "gic reads no triage queue of {name}: GitHub gives you `{}` there, the repo is \
                 archived, or its issues are off",
                clean(p).to_lowercase()
            )),
        ),
        None if s.gone => (
            "not_found",
            Some(format!(
                "GitHub did not find {name} for this account at the last sync: it was deleted, \
                 or it is kept from the token"
            )),
        ),
        _ => (
            "queued",
            Some(format!("{name} was not read yet: run again with --sync")),
        ),
    }
}

/// The tab `issue list` names: `--tab` by its title (any case), else the
/// first tab. A title not configured is a usage error that names the
/// titles.
pub fn list_tab(args: &crate::grammar::IssueListArgs, tabs: &[Tab]) -> Result<Tab> {
    let titles = || {
        tabs.iter()
            .map(|t| t.title.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match &args.tab {
        Some(title) => tabs
            .iter()
            .find(|t| t.title.eq_ignore_ascii_case(title.trim()))
            .cloned()
            .ok_or_else(|| {
                Error::Usage(format!(
                    "no issue tab `{}`; tabs: {}",
                    clean(title),
                    titles()
                ))
            }),
        None => tabs
            .first()
            .cloned()
            .ok_or_else(|| Error::Usage("the config has no issue tab".into())),
    }
}

/// The issue's page on the host.
fn url(host: &Host, full_name: &str, number: u64) -> String {
    format!(
        "https://{}/{}/issues/{number}",
        host.domain(),
        clean(full_name)
    )
}

/// The label of the issue's own repo.
fn own_trust(record: &IssueRecord) -> Trust {
    repo_trust(record.repo.is_private)
}

fn repo_trust(private: bool) -> Trust {
    Trust::host_text(if private {
        Confidentiality::Private
    } else {
        Confidentiality::Public
    })
}

/// The label of a record about the issue that also names items of these
/// repos (#621): the strictest of the issue's repo and each of them. A
/// repo gic does not store is `unknown`.
fn trust_of<'a>(
    record: &IssueRecord,
    vis: &Visibility,
    repos: impl IntoIterator<Item = &'a str>,
) -> Trust {
    let own = record.repo.full_name.as_str();
    Trust::strictest([
        own_trust(record),
        vis.host_text(repos.into_iter().filter(|repo| *repo != own)),
    ])
}

/// The repos a triage row's staged writes name: a transfer's target and
/// a duplicate's repo. A duplicate that does not parse as
/// `owner/name#n` stays as typed: no stored repo has that name, so its
/// label is `unknown`.
fn staged_repos(row: &crate::triage::Row) -> Vec<String> {
    use crate::grammar::IssueTarget;
    use crate::triage::Write;
    let writes = row.staged.as_ref().map_or(&[][..], |s| &s.writes[..]);
    writes
        .iter()
        .filter_map(|w| match w {
            Write::Transfer { to } => Some(to.clone()),
            Write::Close {
                duplicate_of: Some(d),
                ..
            } => Some(match IssueTarget::parse(d) {
                Ok(IssueTarget::Ref { full_name, .. }) => full_name,
                _ => d.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn state_word(s: IssueState) -> &'static str {
    match s {
        IssueState::Open => "open",
        IssueState::Closed => "closed",
    }
}

/// The issue's state, why it is `unknown`, and when a read of the state
/// alone said so (#645).
fn state_of(stored: &StoredIssue) -> (&'static str, Option<&'static str>, Option<i64>) {
    use crate::cache::SaidNow;
    let (state, why) = match stored.state_read.map(|s| s.said) {
        Some(SaidNow::Gone) => ("unknown", Some("gone")),
        Some(SaidNow::Left) => ("unknown", Some("not_listed")),
        Some(SaidNow::Closed) | None => (state_word(stored.record.state), None),
    };
    (state, why, stored.state_read.map(|s| s.at_ms))
}

/// GitHub's reason in lower case, or `unknown` with why.
fn state_reason(stored: &StoredIssue) -> (Option<String>, Option<&'static str>) {
    let record = &stored.record;
    if stored.state_read.is_some() {
        return (Some("unknown".into()), Some("not_read"));
    }
    match (record.state_reason, record.state_reason_known) {
        (_, false) => (Some("unknown".into()), Some("not_known_value")),
        (Some(reason), true) => (Some(reason.as_str().to_ascii_lowercase()), None),
        (None, true) => (None, None),
    }
}

/// The issue's status (#676) as `issue show` and `issue status` give
/// it: its name, why it is `unknown`, its category, and why that is
/// `unknown`.
type StatusWords = (
    OrUnknown<Option<String>>,
    Option<&'static str>,
    OrUnknown<Option<&'static str>>,
    Option<&'static str>,
);

fn status_words(stored: &StoredIssue) -> StatusWords {
    match stored.status() {
        None => (
            OrUnknown::UNKNOWN,
            Some("not_read"),
            OrUnknown::UNKNOWN,
            Some("not_read"),
        ),
        Some(None) => (OrUnknown::Known(None), None, OrUnknown::Known(None), None),
        Some(Some(s)) => {
            let name = OrUnknown::Known(Some(clean(&s.name)));
            match s.category() {
                Some(c) => (name, None, OrUnknown::Known(Some(c.as_str())), None),
                None => (name, None, OrUnknown::UNKNOWN, Some("not_known_value")),
            }
        }
    }
}

/// `not_read` when `value` is `unknown`.
fn not_read<T>(value: &OrUnknown<T>) -> Option<&'static str> {
    matches!(value, OrUnknown::Unknown(_)).then_some("not_read")
}

fn kind_word(kind: AuthorKind) -> &'static str {
    kind.as_str()
}

fn pr_ref(pr: &FixPr) -> String {
    format!("{}#{}", clean(&pr.repo.full_name), pr.number)
}

/// The fix of an issue, as the issues view's FIX column
/// (`issues::fix_of`): the state of the PR it shows, `no_linked_pr`, or
/// `unknown` with the reason, and that PR. A PR gic did not read can
/// come first unless one read merged: then the fix is not known.
pub fn fix_of(record: &IssueRecord) -> (&'static str, Option<&'static str>, Option<String>) {
    let (fix, unknown, pr) = fix_with_pr(record);
    (fix, unknown, pr.map(pr_ref))
}

/// `fix_of` with the PR it shows.
fn fix_with_pr(record: &IssueRecord) -> (&'static str, Option<&'static str>, Option<&FixPr>) {
    let fixes = record.fixes.as_ref();
    match (crate::issues::fix_of(fixes), fixes) {
        (Fix::NotRead, _) => ("unknown", Some("not_read"), None),
        (Fix::None, _) => ("no_linked_pr", None, None),
        (Fix::Unread { .. } | Fix::Pr { sure: false, .. }, _) => {
            ("unknown", Some("more_than_read"), None)
        }
        (Fix::Pr { at, state, .. }, Some(f)) => (state.key(), None, f.prs.get(at)),
        (Fix::Pr { .. }, None) => ("unknown", Some("not_read"), None),
    }
}

/// Whether the issue's fix shipped, from the `ship` the cache placed
/// with the issues view's rules (`issues::ship_placed`, NEX-422). An
/// issue closed as not planned or as a duplicate gets no ship claim, as
/// the view shows no tag for it (`Ship::tagged`).
pub fn ship_of(stored: &StoredIssue) -> r::IssueShip {
    let pr = ship_pr(stored);
    let claimed = stored.ship.tagged(stored.standing());
    let mut reverted = None;
    let mut reverted_by_unknown = matches!(stored.ship, Ship::Unknown(_));
    let (ship, unknown, release, prerelease) = match &stored.ship {
        Ship::NoFix => ("no_fix", None, None, None),
        Ship::NotMerged => ("not_merged", None, None, None),
        Ship::In {
            release,
            prerelease,
            reverted_by,
            reverted_unknown,
            only_prereleases,
        } => {
            reverted_by_unknown = *reverted_unknown;
            reverted = reverted_by.clone().map(crate::agent::commit_link);
            (
                // A prerelease is a stop on the way (#927); in a repo of
                // prereleases only, it is the end: released, with
                // `prerelease` true (review of #944).
                match (claimed, *prerelease && !*only_prereleases) {
                    (false, _) => "not_claimed",
                    (true, true) => "prereleased",
                    (true, false) => "released",
                },
                None,
                Some(clean(release)),
                Some(*prerelease),
            )
        }
        Ship::NotReleased if claimed => ("unreleased", None, None, None),
        Ship::NotReleased => ("not_claimed", None, None, None),
        Ship::NoReleases => ("no_releases", None, None, None),
        Ship::Reverted => ("reverted", None, None, None),
        Ship::MergedOpen => ("merged_open", None, None, None),
        Ship::Unknown(why) => ("unknown", Some(why.key()), None, None),
    };
    r::IssueShip {
        ship,
        ship_unknown: unknown,
        ship_pr: pr.map(pr_ref),
        release,
        prerelease,
        reverted_by: reverted,
        reverted_by_unknown,
    }
}

/// The PR whose ship `ship_of` gives.
fn ship_pr(stored: &StoredIssue) -> Option<&FixPr> {
    stored
        .ship_at
        .and_then(|at| stored.record.fixes.as_ref()?.prs.get(at))
}

fn row(stored: &StoredIssue, host: &Host, vis: &Visibility) -> r::IssueRow {
    let i = &stored.record;
    let (reason, reason_unknown) = state_reason(stored);
    let (state, state_unknown, state_read_at_ms) = state_of(stored);
    let (fix, fix_unknown, fix_pr) = fix_with_pr(i);
    // `fix_pr` and `ship_pr` can be PRs of other repos.
    let named = fix_pr.into_iter().chain(ship_pr(stored));
    let trust = trust_of(i, vis, named.map(|p| p.repo.full_name.as_str()));
    let comments = i
        .comments_total
        .map_or(OrUnknown::UNKNOWN, OrUnknown::Known);
    let fixes_total = fixes_total(i);
    r::IssueRow {
        id: stored.id.to_string(),
        repo: clean(&i.repo.full_name),
        number: i.number,
        title: clean(&i.title),
        url: url(host, &i.repo.full_name, i.number),
        state,
        state_unknown,
        state_read_at_ms,
        state_reason: reason,
        state_reason_unknown: reason_unknown,
        author: i.author_login.as_deref().map(clean),
        author_kind: kind_word(i.author_kind),
        author_association: Some(clean(&i.author_association)),
        labels: i.labels.iter().map(|l| clean(&l.name)).collect(),
        labels_total: i.labels_total,
        assignees: i.assignees.iter().map(|a| clean(&a.login)).collect(),
        assignees_total: i.assignees_total,
        comments_unknown: not_read(&comments),
        comments,
        fix,
        fix_unknown,
        fix_pr: fix_pr.map(pr_ref),
        fixes_total_unknown: not_read(&fixes_total),
        fixes_total,
        ship: ship_of(stored),
        moved_to: stored.moved_to.as_ref().map(ToString::to_string),
        created_at_ms: i.created_at_ms,
        updated_at_ms: i.updated_at_ms,
        closed_at_ms: i.closed_at_ms,
        read_at_ms: stored.fetched_at_ms,
        trust,
    }
}

/// The records of `gic issue list`: `meta`, the tab's rows (newest
/// update first; only `repo`'s with `--repo`; the first `limit`), `end`.
pub fn issue_list_records(
    account: &str,
    tab: &Tab,
    repo: Option<&str>,
    view: &crate::cache::IssueTabView,
    limit: Option<usize>,
    now_ms: i64,
    (host, vis): (&Host, &Visibility),
) -> Vec<Value> {
    use crate::records::IssueListRecord as L;
    let kept: Vec<&StoredIssue> = view
        .issues
        .iter()
        .filter(|i| repo.is_none_or(|r| i.record.repo.full_name.eq_ignore_ascii_case(r)))
        .collect();
    let shown = limit.map_or(kept.len(), |n| n.min(kept.len()));
    let rows: Vec<r::IssueRow> = kept[..shown].iter().map(|i| row(i, host, vis)).collect();
    let sync = view.sync.as_ref();
    let mut out = vec![value(L::Meta(r::IssueListMeta {
        schema: crate::agent::SCHEMA,
        command: "issue list",
        account: account.to_owned(),
        read_at_ms: now_ms,
        tab: clean(&tab.title),
        tab_query: clean(&tab.key),
        repo: repo.map(clean),
        synced_at_ms: sync.and_then(|s| s.last_synced_at_ms),
        complete: sync.and_then(|s| s.complete),
        error: sync
            .and_then(|s| s.last_error.as_ref())
            .map(|e| e.code.clone()),
        total: sync.and_then(|s| s.total),
        rows: view.issues.len(),
        untrusted_fields: UNTRUSTED_ISSUE_LIST,
        trust: Trust::strictest(rows.iter().map(|r| r.trust)),
    }))];
    let count = rows.len();
    out.extend(rows.into_iter().map(|r| value(L::Issue(Box::new(r)))));
    out.push(value(L::End(r::OneEnd {
        count,
        more: kept.len() > shown,
        next: None,
    })));
    out
}

/// The issue a command names, as stored: by its stable ID, or by
/// `owner/repo#n`. Not in the cache: `not_found` with the hint to sync.
pub async fn stored(cache: &Cache, target: &IssueTarget) -> Result<StoredIssue> {
    let not_stored = || {
        Error::not_cached("this issue is not in the local cache: add --sync to read it from GitHub")
    };
    let id = match target {
        IssueTarget::Id(id) => {
            crate::issue_writes::locate(cache, target).await?;
            id.clone()
        }
        IssueTarget::Ref { .. } => {
            let (name, number) = crate::issue_writes::locate(cache, target).await?;
            cache
                .find_issue(name, number)
                .await?
                .ok_or_else(not_stored)?
        }
    };
    cache.issue(id).await?.ok_or_else(not_stored)
}

/// `--sync` for `issue show` and `issue status`: read the issue's detail
/// from the host and store it in one transaction. A stored issue is read
/// by its node ID, so a transferred one is found where it lives now and
/// its old row is marked moved; else by repo and number. A stored rate
/// limit holds it; a rate limit it meets holds the account.
pub async fn read_issue<P: Provider>(
    provider: &P,
    cache: &Cache,
    target: &IssueTarget,
    clock: crate::session::Clock,
) -> Result<()> {
    if let Some(e) = crate::events::rate_limit_held(cache, clock).await? {
        return Err(e);
    }
    let (name, number) = crate::issue_writes::locate(cache, target).await?;
    let known = match target {
        IssueTarget::Id(id) => Some(id.clone()),
        IssueTarget::Ref { .. } => cache.find_issue(name.clone(), number).await?,
    };
    let node = match &known {
        Some(id) => cache.issue(id.clone()).await?.map(|s| s.record.node_id),
        None => None,
    };
    let started = clock();
    let read = match &node {
        Some(node) => provider.issue_detail(node).await,
        None => provider.issue_by_number(&name, number).await,
    };
    let detail = match read {
        Ok(d) => d,
        Err(e) => {
            crate::events::hold_rate_limit(cache, &e, clock).await;
            return Err(e);
        }
    };
    cache.record_issue_detail(started, detail, known).await?;
    Ok(())
}

/// After a read of issue `id` (`read_issue`), what it names beyond its
/// row (NEX-423): its sub-issues, blockers and parent, read only when its
/// stored row names some. Returns whether it read. A moved issue reads
/// nothing: its row is the old one. A rate limit it meets holds the
/// account.
pub async fn read_related<P: Provider>(
    provider: &P,
    cache: &Cache,
    id: &gic_proto::IssueId,
    clock: crate::session::Clock,
) -> Result<bool> {
    let Some(stored) = cache.issue(id.clone()).await? else {
        return Ok(false);
    };
    let r = &stored.record;
    let names = r.sub_issues.is_some_and(|s| s.total > 0)
        || matches!(r.parent, Some(Some(_)))
        || r.dependencies.is_some_and(|d| d.blocked_by_total > 0);
    if stored.moved_to.is_some() || !names {
        return Ok(false);
    }
    let started = clock();
    let related = match provider.issue_related(&r.node_id).await {
        Ok(r) => r,
        Err(e) => {
            crate::events::hold_rate_limit(cache, &e, clock).await;
            return Err(e);
        }
    };
    cache
        .record_issue_related(started, id.clone(), related)
        .await?;
    tracing::info!("one issue's links read for the issue view");
    Ok(true)
}

/// GitHub's count of closing PRs, or `unknown` when not read.
fn fixes_total(i: &IssueRecord) -> OrUnknown<u64> {
    i.fixes
        .as_ref()
        .map_or(OrUnknown::UNKNOWN, |f| OrUnknown::Known(f.total))
}

/// The PR's CI, or `unknown` and why.
fn ci_word(pr: &FixPr, now_ms: i64) -> (OrUnknown<&'static str>, Option<&'static str>) {
    match pr.ci_now(now_ms) {
        CiNow::Unknown(Why::NotRead) => (OrUnknown::UNKNOWN, Some("new_value")),
        CiNow::Unknown(why) => (OrUnknown::UNKNOWN, Some(why.code())),
        CiNow::Known(None) => (OrUnknown::Known("none"), None),
        CiNow::Known(Some(c)) => (OrUnknown::Known(c.as_str()), None),
    }
}

/// GitHub's review decision, or `unknown` and why. No decision is not
/// "none": GitHub gives none also where a rule asks for a review
/// (NEX-168).
fn review_word(pr: &FixPr) -> (OrUnknown<&'static str>, Option<&'static str>) {
    match (pr.review_known, pr.review_decision) {
        (false, _) => (OrUnknown::UNKNOWN, Some("new_value")),
        (true, None) => (OrUnknown::UNKNOWN, Some("no_decision")),
        (true, Some(d)) => (OrUnknown::Known(d.as_str()), None),
    }
}

/// The records of `gic issue status`: `meta`, one `status`, `end`.
pub fn issue_status_records(
    account: &str,
    stored: &StoredIssue,
    now_ms: i64,
    host: &Host,
    vis: &Visibility,
) -> Vec<Value> {
    use crate::records::IssueStatusRecord as S;
    let i = &stored.record;
    let (reason, reason_unknown) = state_reason(stored);
    let status = status_words(stored);
    let (state, state_unknown, state_read_at_ms) = state_of(stored);
    let (fix, fix_unknown, fix_pr) = fix_of(i);
    let link = |l: &crate::issues::IssueLink| format!("{}#{}", clean(&l.full_name), l.number);
    let (closed_by, closed_by_unknown, by_pr, by_commit, actor) = match (i.state, &i.closer) {
        (IssueState::Open, _) => (None, None, None, None, None),
        (IssueState::Closed, None) => (Some("unknown"), Some("not_read"), None, None, None),
        (IssueState::Closed, Some(c)) => {
            let actor = c.actor.as_ref().map(|a| clean(&a.login));
            match &c.by {
                ClosedBy::Pr { pr } => (Some("pr"), None, Some(link(pr)), None, actor),
                ClosedBy::Commit { oid } => (Some("commit"), None, None, Some(clean(oid)), actor),
                ClosedBy::NoCloser => (Some("no_closer"), None, None, None, actor),
                ClosedBy::Project => (Some("project"), None, None, None, actor),
                ClosedBy::Unknown => (Some("unknown"), Some("not_given"), None, None, actor),
            }
        }
    };
    let prs = i.fixes.as_ref().map_or(&[][..], |f| &f.prs[..]);
    // Every repo the status names: the closing PR's, each fix PR's (they
    // hold `fix_pr` and `ship_pr`) and the duplicate's (#621).
    let closer_pr = match i.closer.as_ref().map(|c| &c.by) {
        Some(ClosedBy::Pr { pr }) => Some(pr.full_name.as_str()),
        _ => None,
    };
    let duplicate = i.duplicate_of.as_ref().and_then(Option::as_ref);
    let trust = trust_of(
        i,
        vis,
        prs.iter()
            .map(|p| p.repo.full_name.as_str())
            .chain(closer_pr)
            .chain(duplicate.map(|d| d.full_name.as_str())),
    );
    let fixes = prs
        .iter()
        .map(|p| r::IssueFix {
            pr: pr_ref(p),
            author: p.author_login.as_deref().map(clean),
            author_kind: kind_word(p.author_kind),
            state: p.state.as_str(),
            draft: p.is_draft,
            merged_at_ms: p.merged_at_ms,
            merge_commit: p.merge_oid.as_deref().map(clean),
            ci: ci_word(p, now_ms).0,
            ci_unknown: ci_word(p, now_ms).1,
            review: review_word(p).0,
            review_unknown: review_word(p).1,
            trust: trust_of(i, vis, [p.repo.full_name.as_str()]),
        })
        .collect();
    let status = r::IssueStatus {
        id: stored.id.to_string(),
        repo: clean(&i.repo.full_name),
        number: i.number,
        title: clean(&i.title),
        author: i.author_login.as_deref().map(clean),
        author_association: Some(clean(&i.author_association)),
        url: url(host, &i.repo.full_name, i.number),
        state,
        state_unknown,
        state_read_at_ms,
        state_reason: reason,
        state_reason_unknown: reason_unknown,
        status: status.0,
        status_unknown: status.1,
        status_category: status.2,
        status_category_unknown: status.3,
        closed_at_ms: i.closed_at_ms,
        closed_by,
        closed_by_unknown,
        closed_by_pr: by_pr,
        closed_by_commit: by_commit,
        closed_by_actor: actor,
        fix,
        fix_unknown,
        fix_pr,
        fixes_total: fixes_total(i),
        fixes_total_unknown: not_read(&fixes_total(i)),
        ship: ship_of(stored),
        fixes,
        duplicate_of: match &i.duplicate_of {
            None => OrUnknown::UNKNOWN,
            Some(d) => OrUnknown::Known(d.as_ref().map(link)),
        },
        duplicate_of_unknown: i.duplicate_of.is_none().then_some("not_read"),
        moved_to: stored.moved_to.as_ref().map(ToString::to_string),
        updated_at_ms: i.updated_at_ms,
        trust,
    };
    vec![
        value(S::Meta(r::IssueStatusMeta {
            schema: crate::agent::SCHEMA,
            command: "issue status",
            account: account.to_owned(),
            repo_from: None,
            read_at_ms: now_ms,
            issue: format!("{}#{}", clean(&i.repo.full_name), i.number),
            issue_id: stored.id.to_string(),
            synced_at_ms: stored.fetched_at_ms,
            fixes_synced_at_ms: stored.fixes_at_ms,
            untrusted_fields: UNTRUSTED_ISSUE_STATUS,
            trust,
        })),
        value(S::Status(Box::new(status))),
        value(S::End(r::OneEnd {
            count: 1,
            more: false,
            next: None,
        })),
    ]
}

/// The records of `gic issue show`: `meta`, the `issue`, its `body`, the
/// newest `comment`s that fit in `max_bytes` (printed oldest first) and
/// `end`. Hidden text is left out and counted unless `include_hidden`.
pub fn issue_show_records(
    account: &str,
    stored: &StoredIssue,
    detail: Option<&StoredIssueDetail>,
    (max_bytes, include_hidden): (usize, bool),
    now_ms: i64,
    host: &Host,
) -> Vec<Value> {
    use crate::agent::{PR_BODY_MAX, shown_body};
    use crate::records::IssueShowRecord as S;
    use crate::threads::{BODY_MAX, hides_markup};
    let i = &stored.record;
    // The issue, its body and comments name no item of another repo.
    let trust = own_trust(i);
    let (reason, reason_unknown) = state_reason(stored);
    let status = status_words(stored);
    let (state, state_unknown, state_read_at_ms) = state_of(stored);
    let comments_total = detail
        .map(|d| d.comments_total)
        .or(i.comments_total)
        .map_or(OrUnknown::UNKNOWN, OrUnknown::Known);
    let comments = detail.map_or(&[][..], |d| &d.comments[..]);
    let mut out = vec![S::Meta(r::IssueShowMeta {
        schema: crate::agent::SCHEMA,
        command: "issue show",
        account: account.to_owned(),
        repo_from: None,
        read_at_ms: now_ms,
        issue: format!("{}#{}", clean(&i.repo.full_name), i.number),
        issue_id: stored.id.to_string(),
        synced_at_ms: stored.fetched_at_ms,
        detail_synced_at_ms: detail.map(|d| d.fetched_at_ms),
        comments_total_unknown: not_read(&comments_total),
        comments_total: comments_total.clone(),
        comments_stored: comments.len(),
        max_bytes,
        include_hidden,
        untrusted_fields: UNTRUSTED_ISSUE_SHOW,
        trust,
    })];
    out.push(S::Issue(Box::new(r::IssueShowIssue {
        id: stored.id.to_string(),
        repo: clean(&i.repo.full_name),
        number: i.number,
        title: clean(&i.title),
        url: url(host, &i.repo.full_name, i.number),
        state,
        state_unknown,
        state_read_at_ms,
        state_reason: reason,
        state_reason_unknown: reason_unknown,
        status: status.0,
        status_unknown: status.1,
        status_category: status.2,
        status_category_unknown: status.3,
        author: i.author_login.as_deref().map(clean),
        author_kind: kind_word(i.author_kind),
        author_association: clean(&i.author_association),
        issue_type: match &i.issue_type {
            None => OrUnknown::UNKNOWN,
            Some(t) => OrUnknown::Known(t.as_deref().map(clean)),
        },
        issue_type_unknown: i.issue_type.is_none().then_some("not_read"),
        fields: match &i.fields {
            None => OrUnknown::UNKNOWN,
            Some(f) => OrUnknown::Known(
                f.items
                    .iter()
                    .map(|f| r::IssueFieldValue {
                        name: clean(&f.name),
                        kind: match f.kind {
                            crate::issues::FieldKind::Text => "text",
                            crate::issues::FieldKind::Number => "number",
                            crate::issues::FieldKind::Date => "date",
                            crate::issues::FieldKind::SingleSelect => "single_select",
                            crate::issues::FieldKind::MultiSelect => "multi_select",
                        },
                        values: f.values.iter().map(|v| clean(v)).collect(),
                    })
                    .collect(),
            ),
        },
        fields_unknown: i.fields.is_none().then_some("not_read"),
        fields_more: i.fields.as_ref().map(crate::issues::IssueFields::more),
        labels: i.labels.iter().map(|l| clean(&l.name)).collect(),
        assignees: i.assignees.iter().map(|a| clean(&a.login)).collect(),
        created_at_ms: i.created_at_ms,
        updated_at_ms: i.updated_at_ms,
        closed_at_ms: i.closed_at_ms,
        moved_to: stored.moved_to.as_ref().map(ToString::to_string),
        trust,
    })));
    let raw = i.body.as_deref().unwrap_or_default();
    let b = shown_body(raw, PR_BODY_MAX.min(max_bytes), include_hidden);
    let mut bytes = b.text.len();
    let mut cut_any = b.truncated;
    let mut hidden_left_out = b.hidden;
    out.push(S::Body(r::IssueBody {
        text: b.text,
        truncated: b.truncated,
        bytes_total: raw.len(),
        hidden_markup: hides_markup(raw),
        hidden_left_out: b.hidden,
        code_hidden_chars: b.code_hidden,
        trust,
    }));
    let mut shown = Vec::new();
    for c in comments.iter().rev() {
        let b = shown_body(&c.body, BODY_MAX, include_hidden);
        if bytes + b.text.len() > max_bytes {
            break;
        }
        bytes += b.text.len();
        cut_any |= b.truncated;
        hidden_left_out += b.hidden;
        shown.push(S::Comment(r::IssueShowComment {
            id: clean(&c.node_id),
            author: c.author_login.as_deref().map(clean),
            author_kind: kind_word(c.author_kind),
            author_association: clean(&c.author_association),
            created_at_ms: c.created_at_ms,
            minimized: c.is_minimized,
            minimized_reason: c.minimized_reason.as_deref().map(clean),
            body: b.text,
            body_truncated: b.truncated,
            hidden_markup: hides_markup(&c.body),
            hidden_left_out: b.hidden,
            code_hidden_chars: b.code_hidden,
            trust,
        }));
    }
    let comments_left_out = comments.len() - shown.len();
    out.extend(shown.into_iter().rev());
    let not_read_count = match &comments_total {
        OrUnknown::Known(n) => OrUnknown::Known(n.saturating_sub(comments.len() as u64)),
        OrUnknown::Unknown(_) => OrUnknown::UNKNOWN,
    };
    let more_on_host = matches!(not_read_count, OrUnknown::Known(n) if n > 0);
    out.push(S::End(r::IssueShowEnd {
        count: out.len() - 1,
        bytes,
        comments_left_out,
        comments_not_read_unknown: matches!(not_read_count, OrUnknown::Unknown(_))
            .then_some("not_read"),
        comments_not_read: not_read_count,
        hidden_left_out,
        truncated: cut_any || comments_left_out > 0 || more_on_host,
        more: false,
        next: None,
    }));
    out.into_iter().map(value).collect()
}

/// The records of an issue write: `meta`, the `write` with each step,
/// `end`.
pub fn issue_write_records(
    account: &str,
    report: &crate::issue_writes::Report,
    now_ms: i64,
    vis: &Visibility,
) -> Vec<Value> {
    use crate::issue_writes::{Outcome, Step};
    use crate::records::IssueWriteRecord as W;
    let level = |private: bool| {
        if private {
            Confidentiality::Private
        } else {
            Confidentiality::Public
        }
    };
    let p = &report.planned;
    // A duplicate in another repo carries that repo's name (#621).
    let own = report.issue.rsplit_once('#').map_or("", |(name, _)| name);
    let duplicate = p.steps.iter().find_map(|s| match s {
        Step::Close {
            duplicate: Some(d), ..
        } => Some(d.full_name.as_str()),
        _ => None,
    });
    let trust = Trust::strictest(
        std::iter::once(Trust::host_text(level(report.repo_private)))
            .chain(report.to_private.map(|p| Trust::host_text(level(p))))
            .chain([vis.host_text(duplicate.filter(|d| *d != own))]),
    );
    let names = |pick: fn(&Step) -> Option<&Vec<crate::issue_writes::Named>>| {
        p.steps
            .iter()
            .filter_map(pick)
            .flatten()
            .map(|n| clean(&n.name))
            .collect::<Vec<_>>()
    };
    let add = names(|s| match s {
        Step::AddLabels(l) | Step::AddAssignees(l) => Some(l),
        _ => None,
    });
    let remove = names(|s| match s {
        Step::RemoveLabels(l) | Step::RemoveAssignees(l) => Some(l),
        _ => None,
    });
    let (reason, duplicate_of) = p
        .steps
        .iter()
        .find_map(|s| match s {
            Step::Close { reason, duplicate } => Some((
                Some(reason.as_str()),
                duplicate
                    .as_ref()
                    .map(|d| format!("{}#{}", clean(&d.full_name), d.number)),
            )),
            _ => None,
        })
        .unwrap_or((None, None));
    let to = p.steps.iter().find_map(|s| match s {
        Step::Transfer { to } => Some(clean(&to.full_name)),
        _ => None,
    });
    let steps: Vec<r::IssueWriteStep> = p
        .steps
        .iter()
        .zip(&report.outcomes)
        .map(|(s, o)| r::IssueWriteStep {
            mutation: s.mutation(),
            outcome: o.as_ref().map_or("would_send", Outcome::word),
            message: o.as_ref().and_then(|o| o.message()).map(clean),
        })
        .collect();
    let sent = report
        .outcomes
        .iter()
        .filter(|o| matches!(o, Some(Outcome::Sent)))
        .count();
    let outcome = if !report.confirmed() {
        "would_send"
    } else if sent == steps.len() {
        "sent"
    } else if report
        .outcomes
        .iter()
        .any(|o| matches!(o, Some(Outcome::Unknown(_))))
    {
        "unknown"
    } else {
        "partly_sent"
    };
    vec![
        value(W::Meta(r::IssueWriteMeta {
            schema: crate::agent::SCHEMA,
            command: p.kind.command(),
            account: account.to_owned(),
            repo_from: None,
            read_at_ms: now_ms,
            issue: report.issue.clone(),
            issue_id: report.issue_id.to_string(),
            updated_at: clean(&report.updated_at),
            state: state_word(report.state),
            confirm: report.confirmed(),
            plan_id: report.plan_id.clone(),
            sent_before: report.sent_before.map(Into::into),
            untrusted_fields: UNTRUSTED_ISSUE_WRITE,
            trust,
        })),
        value(W::Write(r::IssueWriteRow {
            action: p.kind.action(),
            body: p.body.clone(),
            spaces_replaced: p.spaces_replaced,
            add,
            remove,
            reason,
            duplicate_of,
            moves: to.is_some(),
            to,
            moved_to: report.moved_to.clone(),
            lines: p.lines.clone(),
            skipped: p.skipped.clone(),
            steps,
            outcome,
            trust,
        })),
        // A lost answer may have applied: "sent", so an agent does not
        // plan and send it again (as the review writes, NEX-210).
        value(W::End(r::WriteEnd {
            sent: report
                .outcomes
                .iter()
                .any(|o| matches!(o, Some(Outcome::Sent | Outcome::Unknown(_)))),
        })),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::RepoRecord;
    use crate::issues::{Closer, Fixes, IssueLinkRepo};
    use gic_proto::PrState;

    fn issue(state: IssueState, fixes: Option<Fixes>, closer: Option<ClosedBy>) -> IssueRecord {
        IssueRecord {
            repo: RepoRecord {
                db_id: 1,
                node_id: "R_1".into(),
                full_name: "o/r".into(),
                is_private: false,
            },
            number: 7,
            node_id: "I_7".into(),
            title: "t".into(),
            body: None,
            state,
            state_reason: None,
            state_reason_known: true,
            issue_type: None,
            status: None,
            fields: None,
            author_login: None,
            author_kind: AuthorKind::Unknown,
            author_association: "NONE".into(),
            labels: Vec::new(),
            labels_total: 0,
            assignees: Vec::new(),
            assignees_total: 0,
            comments_total: None,
            thumbs_up: None,
            sub_issues: None,
            dependencies: None,
            parent: None,
            duplicate_of: None,
            created_at_ms: 0,
            updated_at_ms: 0,
            host_updated_at: "2026-11-16T00:00:00Z".into(),
            closed_at_ms: None,
            fixes,
            closer: closer.map(|by| Closer {
                by,
                at_ms: Some(1),
                actor: None,
                reason: None,
            }),
        }
    }

    fn pr(n: u64, state: PrState, merged_at_ms: Option<i64>) -> FixPr {
        FixPr {
            title: None,
            node_id: format!("PR_{n}"),
            repo: IssueLinkRepo {
                db_id: 1,
                full_name: "o/r".into(),
            },
            number: n,
            state,
            is_draft: false,
            created_at_ms: 0,
            merged_at_ms,
            merge_oid: None,
            review_decision: None,
            review_known: true,
            ci_state: None,
            ci_known: true,
            row: None,
            head_oid: None,
            author_login: None,
            author_kind: AuthorKind::User,
        }
    }

    fn stored(record: IssueRecord) -> StoredIssue {
        StoredIssue {
            id: record.id(&Host::github_com()),
            record,
            fetched_at_ms: 1,
            fixes_at_ms: Some(1),
            moved_to: None,
            ship: Ship::NotReleased,
            ship_at: Some(0),
            state_read: None,
        }
    }

    /// The issues (1-based) of `rows` that `line` keeps.
    fn kept<R: crate::filter::Fields>(rows: &[R], line: &str) -> Vec<usize> {
        let f = crate::filter::Query::<R>::parse(line).unwrap();
        (rows.iter().enumerate())
            .filter(|(_, r)| f.matches(r, 10))
            .map(|(i, _)| i + 1)
            .collect()
    }

    /// #671: the issues view takes `is:released`, `is:unreleased` and
    /// `is:bot` as landed and the PR list say them: its `ship:` and
    /// `author-kind:bot`. Not known is on no side; `f` offers the words
    /// they stand for, not them.
    #[test]
    fn issues_take_the_shared_words() {
        use crate::issues::ShipUnknown;
        let closed = |ship: Ship, kind: AuthorKind| {
            let mut i = issue(IssueState::Closed, None, None);
            i.author_kind = kind;
            let mut s = stored(i);
            s.ship = ship;
            s
        };
        let released = Ship::In {
            release: "v1".into(),
            prerelease: false,
            reverted_by: None,
            reverted_unknown: false,
            only_prereleases: false,
        };
        let rows = [
            closed(released, AuthorKind::Bot),
            closed(Ship::NotReleased, AuthorKind::User),
            closed(Ship::Unknown(ShipUnknown::NotRead), AuthorKind::Unknown),
            closed(Ship::NoReleases, AuthorKind::User),
        ];
        assert_eq!(kept(&rows, "is:released"), [1]);
        assert_eq!(kept(&rows, "-is:released"), [2, 4], "3 not known");
        assert_eq!(kept(&rows, "is:unreleased"), [2]);
        assert_eq!(kept(&rows, "-is:unreleased"), [1, 4], "3 not known");
        assert_eq!(kept(&rows, "is:bot"), [1]);
        assert_eq!(kept(&rows, "-is:bot"), [2, 4], "3: kind not known");
        assert_eq!(kept(&rows, "is:closed is:released|unreleased"), [1, 2]);
        for (a, b) in [
            ("is:released", "ship:released"),
            ("-is:released", "-ship:released"),
            ("is:unreleased", "ship:unreleased"),
            ("-is:unreleased", "-ship:unreleased"),
            ("is:bot", "author-kind:bot"),
            ("-is:bot", "-author-kind:bot"),
        ] {
            assert_eq!(kept(&rows, a), kept(&rows, b), "{a} and {b}");
        }
        let facets = crate::filter::Facets::for_rows(&rows, 10);
        for (field, values) in facets.fields() {
            for (value, count) in values {
                let alias = field == "is"
                    && ["bot", "released", "unreleased", "prereleased"].contains(&&**value);
                assert!(!alias, "{field}:{value} is offered");
                let word = crate::filter::facet_word(field, value);
                assert_eq!(kept(&rows, &word).len(), *count, "{word}");
            }
        }
    }

    /// Review of #944: `ship:prereleased` and `is:prereleased` keep only
    /// a fix on the way. In a repo of prereleases only, the prerelease is
    /// the end: released, in the filter and in the JSON, as a PR's
    /// standing ends there (#904). A fix reverted before any stable
    /// release is on no way: neither, as a PR off its path (reverted).
    #[test]
    fn a_prerelease_ships_only_where_it_ends() {
        let closed = |ship: Ship| {
            let mut s = stored(issue(IssueState::Closed, None, None));
            s.ship = ship;
            s
        };
        let pre =
            |reverted_by: Option<(String, crate::landed::PrLink)>, only_prereleases| Ship::In {
                release: "v0.3.0-beta.2".into(),
                prerelease: true,
                reverted_by,
                reverted_unknown: false,
                only_prereleases,
            };
        let by = Some(("f".repeat(40), crate::landed::PrLink::Pr(9)));
        let rows = [
            closed(pre(None, false)),
            closed(pre(None, true)),
            closed(pre(by.clone(), false)),
            closed(pre(by, true)),
        ];
        assert_eq!(kept(&rows, "ship:prereleased"), [1]);
        assert_eq!(kept(&rows, "is:prereleased"), [1]);
        assert_eq!(kept(&rows, "-is:prereleased"), [2, 3, 4]);
        assert_eq!(kept(&rows, "ship:released"), [2, 4]);
        assert_eq!(kept(&rows, "is:released"), [2, 4]);
        assert!(kept(&rows, "ship:unreleased").is_empty());
        let ships: Vec<_> = rows.iter().map(|r| ship_of(r).ship).collect();
        assert_eq!(
            ships,
            ["prereleased", "released", "prereleased", "released"]
        );
        assert!(rows.iter().all(|r| ship_of(r).prerelease == Some(true)));
    }

    /// #671: in `:next`, YOUR ISSUES read `is:bot` as `author-kind:bot`:
    /// an author whose kind GitHub did not give is on no side. Before, it
    /// counted as "not a bot".
    #[test]
    fn next_issue_rows_read_is_bot_as_the_kind() {
        let row = |kind| {
            let mut i = issue(IssueState::Open, None, None);
            i.author_kind = kind;
            crate::next::IssueRow {
                issue: stored(i),
                fixes: Vec::new(),
                asked: None,
                standing: None,
                covered: false,
            }
        };
        let rows = [
            row(AuthorKind::Bot),
            row(AuthorKind::User),
            row(AuthorKind::Unknown),
        ];
        assert_eq!(kept(&rows, "is:bot"), [1]);
        assert_eq!(kept(&rows, "-is:bot"), [2], "3: kind not known");
        assert_eq!(kept(&rows, "-is:bot"), kept(&rows, "-author-kind:bot"));
        // The issues view reads the same issues the same way.
        let issues: Vec<StoredIssue> = rows.iter().map(|r| r.issue.clone()).collect();
        for line in ["is:bot", "-is:bot", "author-kind:bot", "is:open"] {
            assert_eq!(kept(&rows, line), kept(&issues, line), "{line}");
        }
    }

    /// An issue whose state is not known matches neither `is:open` nor
    /// `is:closed`, and no negation of them (review of #655).
    #[test]
    fn a_state_not_known_matches_no_state_filter() {
        use crate::cache::{SaidNow, StateRead};
        let matches = |s: &StoredIssue, f: &str| {
            crate::filter::Query::<StoredIssue>::parse(f)
                .unwrap()
                .matches(s, 10)
        };
        let open = stored(issue(IssueState::Open, None, None));
        for (f, yes) in [
            ("is:open", true),
            ("-is:open", false),
            ("is:closed", false),
            ("-is:closed", true),
        ] {
            assert_eq!(matches(&open, f), yes, "{f}");
        }
        for said in [SaidNow::Gone, SaidNow::Left] {
            let mut s = open.clone();
            s.state_read = Some(StateRead { at_ms: 9, said });
            for state in ["open", "closed", "done", "not-planned", "duplicate"] {
                for f in [format!("is:{state}"), format!("-is:{state}")] {
                    assert!(!matches(&s, &f), "{f}");
                }
            }
        }
    }

    /// `issue list`, `issue status` and `issue show` say what a later read
    /// of the state alone said: closed with no reason known, or unknown
    /// with why; and no ship claim "merged, but open" (review of #655).
    #[test]
    fn records_say_what_a_later_state_read_said() {
        use crate::cache::{SaidNow, StateRead};
        for (said, state, why) in [
            (SaidNow::Closed, "closed", None),
            (SaidNow::Gone, "unknown", Some("gone")),
            (SaidNow::Left, "unknown", Some("not_listed")),
        ] {
            let mut s = stored(issue(IssueState::Open, None, None));
            if said == SaidNow::Closed {
                s.record.state = IssueState::Closed;
                s.record.state_reason_known = false;
            }
            s.state_read = Some(StateRead { at_ms: 9, said });
            let host = Host::github_com();
            let view = crate::cache::IssueTabView {
                sync: None,
                issues: vec![s.clone()],
            };
            let tab = crate::issues::Tab::defaults().remove(0);
            let vis = Visibility::default();
            for r in [
                issue_list_records("me", &tab, None, &view, None, 10, (&host, &vis)),
                issue_status_records("me", &s, 10, &host, &vis),
                issue_show_records("me", &s, None, (1000, false), 10, &host),
            ] {
                let i = &r[1];
                assert_eq!(i["state"], state, "{i}");
                assert_eq!(i["state_unknown"].as_str(), why, "{i}");
                assert_eq!(i["state_read_at_ms"], 9, "{i}");
                assert_eq!(i["state_reason"], "unknown", "{i}");
                assert_eq!(i["state_reason_unknown"], "not_read", "{i}");
            }
        }
        // Else the state is of the row's own read.
        let s = stored(issue(IssueState::Open, None, None));
        let r = issue_status_records("me", &s, 10, &Host::github_com(), &Visibility::default());
        assert_eq!(r[1]["state"], "open");
        assert!(r[1]["state_unknown"].is_null() && r[1]["state_read_at_ms"].is_null());
    }

    fn in_repo(pr: FixPr, db_id: u64, full_name: &str) -> FixPr {
        FixPr {
            repo: IssueLinkRepo {
                db_id,
                full_name: full_name.into(),
            },
            ..pr
        }
    }

    fn trust(c: Confidentiality) -> Value {
        serde_json::to_value(Trust::host_text(c)).unwrap()
    }

    /// The repos gic stores: the issue's own (public), a private one and
    /// a public one. `x/gone` is not stored.
    fn vis() -> Visibility {
        Visibility {
            by_id: [(1, false), (2, true), (3, false)].into(),
            by_name: [
                ("o/r".to_owned(), false),
                ("o/secret".to_owned(), true),
                ("o/lib".to_owned(), false),
            ]
            .into(),
        }
    }

    /// #621: an `issue list` row names its fix PR and its ship PR. A PR of
    /// a private repo makes the public issue's row private, and the meta
    /// too; a PR of a repo gic does not store makes it `unknown`. A PR of
    /// the issue's own repo keeps the issue's label.
    #[test]
    fn a_list_row_takes_the_label_of_each_repo_it_names() {
        use Confidentiality::{Private, Public, Unknown};
        let tab = Tab::new("Assigned", "assignee:@me").unwrap();
        let records = |fix: FixPr| {
            let mut i = issue(
                IssueState::Closed,
                Some(Fixes {
                    total: 1,
                    prs: vec![fix],
                }),
                None,
            );
            i.closed_at_ms = Some(1);
            let view = crate::cache::IssueTabView {
                sync: None,
                issues: vec![stored(i)],
            };
            issue_list_records(
                "me",
                &tab,
                None,
                &view,
                None,
                5,
                (&Host::github_com(), &vis()),
            )
        };
        let merged = || pr(4, PrState::Merged, Some(1));
        for (fix, label) in [
            (merged(), Public),
            (in_repo(merged(), 3, "o/lib"), Public),
            (in_repo(merged(), 2, "o/secret"), Private),
            (in_repo(merged(), 9, "x/gone"), Unknown),
        ] {
            let name = fix.repo.full_name.clone();
            let r = records(fix);
            assert_eq!(r[1]["fix_pr"], format!("{name}#4"));
            assert_eq!(r[1]["ship_pr"], format!("{name}#4"));
            assert_eq!(r[1]["trust"], trust(label), "{name}");
            assert_eq!(r[0]["trust"], trust(label), "{name}");
        }
    }

    /// #621: `issue status` names the closing PR, each fix PR and the
    /// duplicate. The status and the meta take the strictest of them;
    /// each `fixes` entry takes its own PR's repo.
    #[test]
    fn a_status_takes_the_label_of_each_repo_it_names() {
        use Confidentiality::{Private, Public, Unknown};
        let status =
            |i: IssueRecord| issue_status_records("me", &stored(i), 5, &Host::github_com(), &vis());
        let link = |db_id, name: &str| crate::issues::IssueLink {
            repo_db_id: db_id,
            full_name: name.into(),
            number: 3,
        };
        // A fix PR of the own repo and one of a private repo.
        let fixes = Some(Fixes {
            total: 2,
            prs: vec![
                pr(4, PrState::Merged, Some(1)),
                in_repo(pr(5, PrState::Open, None), 2, "o/secret"),
            ],
        });
        let r = status(issue(IssueState::Open, fixes, None));
        assert_eq!(r[1]["fixes"][0]["trust"], trust(Public));
        assert_eq!(r[1]["fixes"][1]["pr"], "o/secret#5");
        assert_eq!(r[1]["fixes"][1]["trust"], trust(Private));
        assert_eq!(r[1]["trust"], trust(Private));
        assert_eq!(r[0]["trust"], trust(Private));
        // Closed by a PR of a private repo.
        let mut i = issue(
            IssueState::Closed,
            Some(Fixes {
                total: 0,
                prs: vec![],
            }),
            Some(ClosedBy::Pr {
                pr: link(2, "o/secret"),
            }),
        );
        i.closed_at_ms = Some(1);
        let r = status(i.clone());
        assert_eq!(r[1]["closed_by_pr"], "o/secret#3");
        assert_eq!(r[1]["trust"], trust(Private));
        assert_eq!(r[0]["trust"], trust(Private));
        // A duplicate of an issue in a repo gic does not store.
        i.closer = None;
        i.duplicate_of = Some(Some(link(9, "x/gone")));
        let r = status(i.clone());
        assert_eq!(r[1]["duplicate_of"], "x/gone#3");
        assert_eq!(r[1]["trust"], trust(Unknown));
        assert_eq!(r[0]["trust"], trust(Unknown));
        // Only the own repo: the issue's label.
        i.duplicate_of = Some(Some(link(1, "o/r")));
        assert_eq!(status(i)[0]["trust"], trust(Public));
    }

    /// #621: a close as a duplicate of an issue in a private repo names
    /// that repo: the write's records are private.
    #[test]
    fn a_write_takes_the_label_of_the_duplicate_repo() {
        use crate::issue_writes::{CloseReason, DuplicateFacts, Kind, Planned, Report, Step};
        use Confidentiality::{Private, Public, Unknown};
        let report = |duplicate: &str| Report {
            issue: "o/r#7".into(),
            issue_id: issue(IssueState::Open, None, None).id(&Host::github_com()),
            repo_private: false,
            to_private: None,
            updated_at: "2026-11-16T00:00:00Z".into(),
            state: IssueState::Open,
            planned: Planned {
                kind: Kind::Close,
                steps: vec![Step::Close {
                    reason: CloseReason::Duplicate,
                    duplicate: Some(DuplicateFacts {
                        node_id: "I_3".into(),
                        full_name: duplicate.into(),
                        number: 3,
                    }),
                }],
                lines: vec![],
                skipped: vec![],
                body: None,
                spaces_replaced: 0,
            },
            plan_id: "p".into(),
            sent_before: None,
            outcomes: vec![None],
            stopped: None,
            moved_to: None,
        };
        for (duplicate, label) in [("o/r", Public), ("o/secret", Private), ("x/gone", Unknown)] {
            let r = issue_write_records("me", &report(duplicate), 5, &vis());
            assert_eq!(r[1]["duplicate_of"], format!("{duplicate}#3"));
            assert_eq!(r[0]["trust"], trust(label), "{duplicate}");
            assert_eq!(r[1]["trust"], trust(label), "{duplicate}");
        }
    }

    /// The fix is a fact or "unknown" with its reason: closing PRs not
    /// read; more PRs than read and none of those merged. A merged PR
    /// decides even then; the first merged wins. As the issues view's
    /// FIX column (`issues::fix_of`): a close by a commit with no linked
    /// PR has no linked PR (the view shows none), and an open PR whose
    /// CI failed comes before an approved one, which comes before an
    /// open one.
    #[test]
    fn the_fix_is_a_fact_or_unknown_with_a_reason() {
        use IssueState::{Closed, Open};
        let fixes = |prs: Vec<FixPr>, total| Some(Fixes { total, prs });
        let commit = || {
            Some(ClosedBy::Commit {
                oid: "a".repeat(40),
            })
        };
        assert_eq!(
            fix_of(&issue(Open, None, None)),
            ("unknown", Some("not_read"), None)
        );
        assert_eq!(
            fix_of(&issue(Closed, fixes(vec![], 0), commit())),
            ("no_linked_pr", None, None)
        );
        let failing = FixPr {
            ci_state: Some(gic_proto::CiState::Failure),
            ..pr(5, PrState::Open, None)
        };
        let approved = FixPr {
            review_decision: Some(gic_proto::ReviewDecision::Approved),
            ..pr(6, PrState::Open, None)
        };
        let open = vec![pr(4, PrState::Open, None), approved.clone(), failing];
        assert_eq!(
            fix_of(&issue(Open, fixes(open, 3), None)),
            ("failing", None, Some("o/r#5".into()))
        );
        assert_eq!(
            fix_of(&issue(
                Open,
                fixes(vec![pr(4, PrState::Open, None), approved], 2),
                None
            )),
            ("approved", None, Some("o/r#6".into()))
        );
        assert_eq!(
            fix_of(&issue(Closed, fixes(vec![], 0), Some(ClosedBy::NoCloser))),
            ("no_linked_pr", None, None)
        );
        assert_eq!(
            fix_of(&issue(
                Open,
                fixes(vec![pr(1, PrState::Open, None)], 4),
                None
            )),
            ("unknown", Some("more_than_read"), None)
        );
        assert_eq!(
            fix_of(&issue(Open, fixes(vec![], 2), None)),
            ("unknown", Some("more_than_read"), None)
        );
        let two = vec![
            pr(1, PrState::Open, None),
            pr(2, PrState::Merged, Some(20)),
            pr(3, PrState::Merged, Some(10)),
        ];
        assert_eq!(
            fix_of(&issue(Closed, fixes(two, 5), commit())),
            ("merged", None, Some("o/r#3".into()))
        );
    }

    /// #676: `issue status` and `issue show` give the issue's status: its
    /// name and category; `null` when GitHub names none; `unknown` with
    /// `not_read` when not read (a GitHub Enterprise Server, a row from
    /// before the status, or a later read of the state alone), never a
    /// guess; a category new to gic keeps the name. The name is host text.
    /// The `status:` filter takes the name; not read matches neither it
    /// nor its negation.
    #[test]
    fn records_give_the_issue_status_or_why_not_known() {
        use crate::cache::{SaidNow, StateRead};
        use crate::issues::PlanningStatus;
        use serde_json::json;
        let status = |name: &str, key: &str| {
            Some(Some(PlanningStatus {
                name: name.into(),
                category: key.into(),
            }))
        };
        let late = |mut s: StoredIssue| {
            s.state_read = Some(StateRead {
                at_ms: 9,
                said: SaidNow::Gone,
            });
            s
        };
        let with = |st: Option<Option<PlanningStatus>>| {
            let mut s = stored(issue(IssueState::Open, None, None));
            s.record.status = st;
            s
        };
        let cases = [
            (
                with(status("In review\u{1b}[31m", "started")),
                [
                    json!("In review [31m"),
                    json!(null),
                    json!("started"),
                    json!(null),
                ],
            ),
            (
                with(status("Waiting", "blocked")),
                [
                    json!("Waiting"),
                    json!(null),
                    json!("unknown"),
                    json!("not_known_value"),
                ],
            ),
            (
                with(Some(None)),
                [json!(null), json!(null), json!(null), json!(null)],
            ),
            (
                with(None),
                [
                    json!("unknown"),
                    json!("not_read"),
                    json!("unknown"),
                    json!("not_read"),
                ],
            ),
            (
                late(with(status("Backlog", "backlog"))),
                [
                    json!("unknown"),
                    json!("not_read"),
                    json!("unknown"),
                    json!("not_read"),
                ],
            ),
        ];
        let host = Host::github_com();
        let vis = Visibility::default();
        for (s, want) in &cases {
            for r in [
                issue_status_records("me", s, 10, &host, &vis),
                issue_show_records("me", s, None, (1000, false), 10, &host),
            ] {
                let i = &r[1];
                let got = [
                    &i["status"],
                    &i["status_unknown"],
                    &i["status_category"],
                    &i["status_category_unknown"],
                ];
                assert_eq!(got, want.each_ref(), "{i}");
                let untrusted = &r[0]["untrusted_fields"];
                assert!(
                    untrusted.as_array().unwrap().contains(&json!("status")),
                    "{untrusted}"
                );
            }
        }
        let matches = |s: &StoredIssue, f: &str| {
            crate::filter::Query::<StoredIssue>::parse(f)
                .unwrap()
                .matches(s, 10)
        };
        let review = &cases[0].0;
        assert!(matches(review, "status:review") && !matches(review, "-status:review"));
        assert!(!matches(review, "status:backlog") && matches(review, "-status:backlog"));
        let none = &cases[2].0;
        assert!(!matches(none, "status:review") && matches(none, "-status:review"));
        for not_known in [&cases[3].0, &cases[4].0] {
            assert!(!matches(not_known, "status:backlog"));
            assert!(!matches(not_known, "-status:backlog"));
        }
    }
}
