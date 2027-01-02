//! `gic activity` and `gic landed` for agents and scripts (NEX-62).
//!
//! Cache only by default: fast, inert, and the `meta` record says how old
//! the data is. `--sync` reads the host first (the binary does that before
//! it hands over the cache). Records: `docs/specs/cli.md`.

use gic_core::agent::{self, Cursor};
use gic_core::cache::Cache;
use gic_core::events::{self, Since};
use gic_core::filter::{Fields, Query};
use gic_core::grammar::{ActivityArgs, LandedArgs};
use gic_core::records::Visibility;
use gic_core::text::UNKNOWN_AUTHOR;
use gic_core::{Error, Result, landed};
use serde_json::Value;

use crate::output::OutputMode;

/// The account's cache, ready to read.
pub struct Source {
    pub cache: Cache,
    /// `login@host`.
    pub account: String,
    /// The repos of my world now: their sync state goes into `meta`.
    pub world: Vec<u64>,
    pub now_ms: i64,
    /// `--sync` read the host in this run: no line says to pass it.
    pub synced: bool,
    /// What `sync` did (NEX-92); `None` for other commands.
    pub sync: Option<agent::SyncReport>,
    /// What `ci rerun` found and did (NEX-31); `None` for other commands.
    pub rerun: Option<agent::RerunReport>,
    /// What a review write planned and did (NEX-45); `None` for other
    /// commands.
    pub write: Option<gic_core::writes::Report>,
    /// What `ci failures` read (NEX-81); `None` for other commands.
    pub failures: Option<agent::FailuresReport>,
    /// Where the TUI keeps local state: `next` reads its snoozes.
    pub state_dir: std::path::PathBuf,
    /// The configured sections: `pr list --section` names one (NEX-236).
    pub sections: Vec<gic_core::session::Section>,
    /// The config file: where a repo joins my world (NEX-224).
    pub config_file: std::path::PathBuf,
    /// `[changes] repos` of the config: in my world before their first
    /// sync (NEX-224).
    pub config_repos: Vec<String>,
    /// Of those, the ones GitHub did not find when a sync of my world
    /// last looked them up, with that time (NEX-312): stored in the
    /// cache, so a run without `--sync` knows it too.
    pub config_not_found: Vec<(String, i64)>,
    /// The issue tabs: the config's, else the defaults (NEX-425).
    pub issue_tabs: Vec<gic_core::issues::Tab>,
    /// `[issues.triage]` (NEX-424): the triage queue's rules.
    pub triage: gic_core::triage::TriageConfig,
    /// What an issue write planned and did (NEX-425); `None` for other
    /// commands.
    pub issue_write: Option<gic_core::issue_writes::Report>,
    /// Where the repo of a bare PR or issue number came from (NEX-245,
    /// NEX-425), for `meta.repo_from`; `gic_cli::run` sets it from the
    /// command line.
    pub repo_from: Option<String>,
    /// Why the follow file could not be read (NEX-438), with no path.
    /// `None`: it was read, or this command did not read it.
    pub follows_error: Option<String>,
}

/// `meta.repo_from` (NEX-245, NEX-425): where the binary took the repo
/// of a bare PR or issue number from. Left out when the command named
/// the repo.
pub fn note_repo_from(meta: &mut Value, from: Option<&str>) {
    if let (Some(from), Some(meta)) = (from, meta.as_object_mut()) {
        meta.insert("repo_from".into(), from.into());
    }
}

/// The CLI-only options of the two commands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub after: Option<String>,
    pub fields: Option<Vec<String>>,
    pub limit: Option<usize>,
}

fn ms(d: std::time::Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// `--filter` (NEX-414): the view's `/` line, parsed by the view's own
/// code. A line that does not parse is a usage error.
pub fn query<R: Fields + ?Sized>(line: Option<&str>) -> Result<Option<Query<R>>> {
    line.map(|l| {
        Query::parse(l)
            .map_err(|e| Error::Usage(format!("--filter: {}", gic_core::text::clean(&e))))
    })
    .transpose()
}

/// Events stored after a cursor, or in a window, in insertion order.
/// `query`: `--filter`, parsed.
pub async fn activity(
    args: &ActivityArgs,
    query: Option<Query<events::FeedRow>>,
    opts: &Options,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let filter = events::Filter::from_args(args).map_err(Error::Usage)?;
    let after = opts.after.as_deref().map(Cursor::parse).transpose()?;
    // A cursor resumes by insertion: a window by host time would drop an
    // event that GitHub listed late. Only an explicit --since narrows it.
    let since_ms = match (filter.since, &args.since, &after) {
        (Since::LastLooked, _, _) => {
            return Err(Error::Usage(
                "`--since last` works in the TUI; an agent passes --after <cursor> instead".into(),
            ));
        }
        (Since::Ago(d), Some(_), _) | (Since::Ago(d), None, None) => Some(src.now_ms - ms(d)),
        (Since::Ago(_), None, Some(_)) => None,
    };
    let limit = opts.limit.unwrap_or(agent::DEFAULT_LIMIT);
    if !(1..=agent::MAX_LIMIT).contains(&limit) {
        return Err(Error::Usage(format!(
            "--limit must be 1 to {}",
            agent::MAX_LIMIT
        )));
    }
    if let Some(f) = &opts.fields {
        agent::check_fields("activity", f)?;
    }
    let pick = match query {
        None => None,
        // `is:new` reads the TUI's looks at Activity and never moves them
        // (NEX-336), as `landed` reads its own.
        Some(query) => {
            let file = events::looked::file(&src.state_dir, src.cache.account());
            let looks = looks(file, args.repo.as_deref(), src).await?;
            let marks = looks.marks.iter().map(|(id, m)| (*id, m.cursor)).collect();
            Some(events::Pick { query, marks })
        }
    };
    let page = src
        .cache
        .event_page_where(
            filter,
            since_ms,
            after.as_ref().map(|c| c.seq),
            src.world.clone(),
            limit,
            pick,
        )
        .await?;
    if let Some(c) = &after {
        c.check(&page)?;
    }
    let vis = src.cache.visibility().await?;
    let rows: Vec<Value> = page
        .rows
        .iter()
        .map(|r| agent::project(agent::event(r, &vis), opts.fields.as_deref()))
        .collect();
    let (scope, note) = asked_scope(args.repo.as_deref(), page.repos + page.unsynced, src).await?;
    let meta = agent::activity_meta(
        &src.account,
        &page,
        scope,
        args.filter.as_deref(),
        src.now_ms,
        &vis,
    );
    let gaps = note.or_else(|| gaps(&meta, since_ms, src.synced));
    Ok(render(out, meta, rows, agent::activity_end(&page), gaps))
}

/// The looks of one feed in `file`, for the repos it covers.
async fn looks(
    file: std::path::PathBuf,
    repo: Option<&str>,
    src: &Source,
) -> Result<events::FeedLooks> {
    let loaded = events::looked::load_async(file).await;
    let cache_id = src.cache.cache_id().await?;
    let covered = events::covered(&src.cache, repo, &src.world).await?;
    Ok(events::FeedLooks::of(loaded, &cache_id, &covered))
}

/// What landed in the window, as it stands now: a snapshot, no cursor.
/// `query`: `--filter`, parsed.
pub async fn landed(
    args: &LandedArgs,
    query: Option<Query<landed::LandedRow>>,
    opts: &Options,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    if opts.after.is_some() || opts.limit.is_some() {
        return Err(Error::Usage(
            "`landed` is a snapshot of its window: --after and --limit work only with `activity`"
                .into(),
        ));
    }
    let filter = landed::Filter::from_args(args).map_err(Error::Usage)?;
    if let Some(f) = &opts.fields {
        agent::check_fields("landed", f)?;
    }
    // The TUI's looks at Landed (NEX-380), read and never moved here: the
    // rows say what is new in any window, and `--since last` reads the
    // window the TUI reads.
    let file = events::looked::landed_file(&src.state_dir, src.cache.account());
    let looks = looks(file, args.repo.as_deref(), src).await?;
    let window = looks.window(filter.since, landed::DEFAULT_SINCE, src.now_ms);
    let since = window.since_ms.unwrap_or(src.now_ms - ms(landed::REACH));
    let mut feed = src
        .cache
        .landed_feed_in(filter, window, src.world.clone(), true)
        .await?;
    feed.looked_at_ms = looks.looked_at_ms();
    feed.look_lost = looks.lost;
    let vis = src.cache.visibility().await?;
    let (scope, note) = asked_scope(args.repo.as_deref(), feed.repos + feed.unsynced, src).await?;
    // `meta` and the `branch` records describe the whole window, also
    // with `--filter`; the rows and the release heads above them are those
    // the view's `/` keeps.
    let meta = agent::landed_meta(
        &src.account,
        &feed,
        scope,
        args.filter.as_deref(),
        src.now_ms,
        &vis,
    );
    let branches = agent::branches(&feed, src.now_ms, &vis);
    let read = feed.rows.len();
    if let Some(q) = query {
        // `is:followed` (NEX-438): read only when the filter can ask it.
        if args
            .filter
            .as_deref()
            .is_some_and(|f| f.contains("followed"))
        {
            let (view, _) = followed(src).await?;
            let Some(refs) = gic_core::followed::Refs::of(&view) else {
                let why = (view.problem)
                    .unwrap_or_else(|| "you follow more than the limit holds".to_owned());
                return Err(Error::Usage(format!(
                    "--filter: is:followed does not apply: {}",
                    gic_core::text::clean(&why)
                )));
            };
            feed.mark_followed(Some(&refs));
        }
        feed.rows.retain(|r| q.matches(r, src.now_ms));
    }
    let mut rows: Vec<Value> = feed
        .rows
        .iter()
        .map(|r| agent::project(agent::landed(r, src.now_ms, &vis), opts.fields.as_deref()))
        .collect();
    rows.extend(branches);
    rows.extend(agent::releases(&feed, &vis));
    let gaps = note.or_else(|| gaps(&meta, Some(since), src.synced));
    Ok(render(
        out,
        meta,
        rows,
        agent::landed_end(&feed, read),
        gaps,
    ))
}

/// The cached PRs that hold every term (NEX-32), best first. Only the
/// cache; `--limit` caps the list at `search::LIMIT`.
pub async fn search(
    args: &gic_core::grammar::SearchArgs,
    opts: &Options,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    use gic_core::text::clean;
    if opts.after.is_some() {
        return Err(Error::Usage(
            "`search` lists the best matches first: --after works only with `activity`".into(),
        ));
    }
    if let Some(f) = &opts.fields {
        agent::check_fields("search", f)?;
    }
    let limit = opts
        .limit
        .unwrap_or(gic_core::search::LIMIT)
        .min(gic_core::search::LIMIT);
    let query = args.query();
    let found = src
        .cache
        .search_at(query.clone(), limit, src.now_ms, None)
        .await?;
    if out == OutputMode::Human {
        let mut lines: Vec<String> = found
            .hits
            .iter()
            .map(|h| {
                let snippet = h.snippet.text("...");
                format!(
                    "{}#{}  {}\n    {}",
                    clean(&h.pr.pr_ref.full_name),
                    h.pr.pr_ref.number,
                    clean(&h.pr.title),
                    snippet
                )
            })
            .collect();
        lines.extend(found.commits.iter().map(|c| {
            format!(
                "{} {}  {}",
                clean(&c.repo),
                c.oid.chars().take(7).collect::<String>(),
                clean(&c.headline)
            )
        }));
        lines.push(format!(
            "{} of {} PRs, {} of {} landed commits · from the cache · {}",
            found.hits.len(),
            found.total,
            found.commits.len(),
            found.commits_total,
            src.account
        ));
        return Ok(lines.join("\n"));
    }
    let vis = src.cache.visibility().await?;
    let meta = agent::search_meta(&src.account, &query, &found, src.now_ms, &vis);
    let end = agent::search_end(&found);
    let rows = found
        .hits
        .iter()
        .map(|h| agent::search_hit(h, &vis))
        .chain(found.commits.iter().map(|c| agent::search_commit(c, &vis)))
        .map(|r| agent::project(r, opts.fields.as_deref()))
        .collect();
    Ok(render(out, meta, rows, end, None))
}

/// The last line of `gic next` for people: what waits, the notes, and how
/// old the oldest of its searches is (#776). No age when one has no good
/// sync: the notes say that.
fn next_footer<'a>(
    waits: &str,
    notes: &[String],
    searches: impl Iterator<Item = Option<&'a gic_core::cache::SyncStatus>>,
    now_ms: i64,
    account: &str,
) -> String {
    let all: Option<Vec<i64>> = searches.map(|s| s?.last_synced_at_ms).collect();
    let synced = all
        .and_then(|all| all.into_iter().min())
        .map(|at| format!(" · synced {}", gic_core::time::ago(now_ms, at)))
        .unwrap_or_default();
    let notes = match notes {
        [] => String::new(),
        notes => format!(" · {}", notes.join(", ")),
    };
    format!("{waits} on you{notes}{synced} · from the cache · {account}")
}

/// Whether `gic next --sync` can tell more (NEX-372): a search that never
/// ran or failed, a merge state, threads (NEX-343) or words not read, or
/// old facts. CI or reviews GitHub did not give, and a list GitHub cut,
/// stay unknown after a sync.
fn sync_helps(u: &gic_core::next::Unknown, never: usize, old: usize, failed: usize) -> bool {
    never > 0
        || u.merge_not_read > 0
        || u.threads_not_read > 0
        || u.asks_not_known > u.asks_cut
        || old > 0
        || failed > 0
}

/// The error of a list that GitHub was never read for: an empty list with
/// exit 0 would say that nothing is there (`gic sync` reads the sections,
/// not the queue, so `gic next` after it printed no rows). `sync`: the
/// last try, when there was one.
pub(crate) fn never_read(what: &str, sync: Option<&gic_core::cache::SyncStatus>) -> Error {
    let failed = sync
        .and_then(|s| s.last_error.as_ref())
        .map(|e| format!("; the last try failed: {}", e.code))
        .unwrap_or_default();
    Error::not_cached(format!("{what}: not read from GitHub yet{failed}"))
}

/// The PRs that wait on me (NEX-64), others first; with `limit`, only
/// the first rows (NEX-230: an MCP result must stay small).
pub async fn next(limit: Option<usize>, out: OutputMode, src: &Source) -> Result<String> {
    use gic_core::next::snooze;
    use gic_core::text::clean;
    if limit.is_some_and(|n| !(1..=agent::MAX_LIMIT).contains(&n)) {
        return Err(Error::Usage(format!(
            "--limit must be 1 to {}",
            agent::MAX_LIMIT
        )));
    }
    let mut inputs = src.cache.next_inputs(gic_core::session::LIST_LIMIT).await?;
    // What I follow that is off track (NEX-438), as the TUI's queue.
    inputs.followed = Some(std::sync::Arc::new(followed(src).await?.0));
    let mut q = gic_core::next::derive(inputs, src.now_ms);
    // The heads of the diffs the user opened in the TUI (NEX-261): read,
    // never changed here.
    let seen =
        gic_core::seen::load_async(gic_core::seen::file(&src.state_dir, src.cache.account())).await;
    gic_core::next::looked_at(q.rows.iter_mut(), &seen);
    // The rows in lane order, as the TUI's: YOUR ISSUES after WAITING ON
    // ME (NEX-426).
    enum Item<'a> {
        Pr(&'a gic_core::next::NextRow),
        Issue(&'a gic_core::next::IssueRow),
    }
    let before = |r: &&gic_core::next::NextRow| r.lane() < gic_core::next::Lane::YourIssues;
    let json = out != OutputMode::Human;
    let items: Vec<Item<'_>> = q
        .rows
        .iter()
        .filter(before)
        .map(Item::Pr)
        .chain(q.issues.iter().filter(|r| !r.covered).map(Item::Issue))
        .chain(q.rows.iter().filter(|r| !before(r)).map(Item::Pr))
        // JSON keeps an issue whose PR's row says the same work, last, so
        // `--limit` cuts it first; people see the work once (NEX-458).
        .chain(
            q.issues
                .iter()
                .filter(|r| json && r.covered)
                .map(Item::Issue),
        )
        .collect();
    let searches = || {
        let prs = q.sources.iter().map(|(_, s)| s.as_ref());
        prs.chain(q.issue_sources.iter().map(|(_, s)| s.as_ref()))
    };
    if items.is_empty() && searches().all(|s| s.is_none_or(|s| s.last_synced_at_ms.is_none())) {
        let tried = searches().flatten().find(|s| s.last_error.is_some());
        return Err(never_read("what waits on you", tried));
    }
    let shown = limit.unwrap_or(usize::MAX).min(items.len());
    // The TUI's snoozes (NEX-120): read, never changed here. A file that
    // cannot be read counts as none: every PR shows as awake, and the
    // output says why (#822).
    let (snoozes, snoozes_error) =
        match snooze::read(snooze::file(&src.state_dir, src.cache.account())).await {
            Ok(snoozes) => (snoozes, None),
            Err(e) => (snooze::Snoozes::new(), Some(e.to_string())),
        };
    if out == OutputMode::Human {
        let issue_line = |r: &gic_core::next::IssueRow| {
            let i = &r.issue.record;
            format!(
                // Its wait as the TUI's WAIT (NEX-441).
                "{}#{}  {}  [{}]  ({}){}",
                clean(&i.repo.full_name),
                i.number,
                clean(&i.title),
                r.codes().join(", "),
                r.wait_words(src.now_ms),
                if gic_core::next::issues::holds(&snoozes, r) {
                    "  (snoozed)"
                } else {
                    ""
                }
            )
        };
        let mut lines: Vec<String> = items[..shown]
            .iter()
            .map(|item| {
                let r = match item {
                    Item::Pr(r) => *r,
                    Item::Issue(r) => return issue_line(r),
                };
                // Threads that wait on me (NEX-343) say how many.
                let mut reasons: Vec<String> = r
                    .reasons
                    .iter()
                    .map(|x| match x {
                        gic_core::next::Reason::Replies(w) => format!("{} {}", x.code(), w.threads),
                        gic_core::next::Reason::ChangesRequestedOnMine => {
                            let after = r.approvals.after_request;
                            let after = after.map(|a| format!(" {}", a.as_str()));
                            format!("{}{}", x.code(), after.unwrap_or_default())
                        }
                        _ => x.code().to_owned(),
                    })
                    .collect();
                // What else the host says (NEX-261), with its count.
                reasons.extend(r.gates.iter().map(|g| {
                    use gic_core::next::Gate;
                    match *g {
                        Gate::WorkflowsWaiting(n) | Gate::CommitsSince(n) => {
                            format!("{} {n}", g.code())
                        }
                        Gate::ForcePushedSince { times, more } => {
                            format!("{} {times}{}", g.code(), if more { "+" } else { "" })
                        }
                        _ => g.code().to_owned(),
                    }
                }));
                format!(
                    "{}#{}  {}  [{}]{}{}{}{}{}{}",
                    clean(&r.pr.pr_ref.full_name),
                    r.pr.pr_ref.number,
                    clean(&r.pr.title),
                    reasons.join(", "),
                    // What approved the head (#672), as the TUI says it.
                    r.approval_marks()
                        .iter()
                        .map(|m| format!("  ({})", m.words()))
                        .collect::<String>(),
                    // No activity for 14 days (NEX-341): the TUI folds it.
                    if r.stale { "  (stale)" } else { "" },
                    match r.not_seen_since_ms {
                        Some(at) => format!(
                            "  (not in last sync; seen {})",
                            gic_core::time::ago(src.now_ms, at)
                        ),
                        None => String::new(),
                    },
                    if r.new_activity() {
                        "  (new activity)"
                    } else {
                        ""
                    },
                    match r.old_facts(src.now_ms) {
                        Some(at) => format!("  (facts {})", gic_core::time::ago(src.now_ms, at)),
                        None => String::new(),
                    },
                    if snooze::holds_row(&snoozes, r) {
                        "  (snoozed)"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        let u = &q.unknown;
        let never = q.sources.iter().filter(|(_, sync)| sync.is_none()).count();
        let mut notes = Vec::new();
        if never > 0 {
            notes.push(format!("{never} of 3 searches never synced"));
        }
        // Each PR once (NEX-342): one can be in two of the counts.
        if u.prs > 0 {
            notes.push(format!("{} PRs not known yet", u.prs));
        }
        let old = q.old_facts(src.now_ms);
        if old > 0 {
            notes.push(format!("{old} with old facts"));
        }
        let unseen = q.not_seen();
        if unseen > 0 {
            notes.push(format!("{unseen} not in last sync"));
        }
        let failed = q
            .sources
            .iter()
            .filter_map(|(_, s)| s.as_ref())
            .filter(|s| s.last_error.is_some())
            .count();
        if failed > 0 {
            notes.push(format!("{failed} of 3 searches failed last time"));
        }
        if q.sources
            .iter()
            .any(|(_, s)| s.as_ref().is_some_and(|s| s.waiting_error.is_some()))
        {
            notes.push("waiting workflows not read: CI may be wrong".into());
        }
        if sync_helps(u, never, old, failed) {
            notes.push("run with --sync".into());
        }
        // YOUR ISSUES (NEX-426).
        let issues_never = q.issue_sources.iter().filter(|(_, s)| s.is_none()).count();
        if issues_never > 0 {
            notes.push(format!("{issues_never} of 2 issue searches never synced"));
        }
        if q.issue_unknown.issues > 0 {
            notes.push(format!(
                "{} not known yet",
                count(q.issue_unknown.issues as u64, "issue", "issues")
            ));
        }
        if shown < items.len() {
            notes.push(format!("{shown} shown"));
        }
        let waits = match q.issues.iter().filter(|r| !r.covered).count() {
            0 => count(q.rows.len() as u64, "PR waits", "PRs wait"),
            n => format!(
                "{} and {} wait",
                count(q.rows.len() as u64, "PR", "PRs"),
                count(n as u64, "issue", "issues")
            ),
        };
        for e in snoozes_error.iter().chain(&q.followed_problem) {
            lines.push(clean(e));
        }
        let searches = q.sources.iter().map(|(_, s)| s.as_ref());
        lines.push(next_footer(
            &waits,
            &notes,
            searches,
            src.now_ms,
            &src.account,
        ));
        return Ok(lines.join("\n"));
    }
    let vis = src.cache.visibility().await?;
    let rows = items[..shown]
        .iter()
        .map(|item| match item {
            Item::Pr(r) => agent::next_row(r, src.now_ms, &vis, &snoozes),
            Item::Issue(r) => agent::next_issue(r, &vis, &snoozes),
        })
        .collect();
    Ok(render(
        out,
        agent::next_meta(
            &src.account,
            &q,
            src.now_ms,
            &vis,
            &snoozes,
            snoozes_error.as_deref(),
        ),
        rows,
        agent::next_end(shown, shown < items.len()),
        None,
    ))
}

/// The system zone's UTC offsets at the two ends of a window (ADR 0020);
/// UTC when the zone cannot be read.
fn local_offsets(from_ms: i64, to_ms: i64) -> gic_core::shipped::text::Local {
    let tz = jiff::tz::TimeZone::try_system().unwrap_or(jiff::tz::TimeZone::UTC);
    let at = |ms: i64| {
        jiff::Timestamp::from_millisecond(ms)
            .map(|t| tz.to_offset(t).seconds())
            .unwrap_or(0)
    };
    gic_core::shipped::text::Local {
        from_offset_s: at(from_ms),
        to_offset_s: at(to_ms),
    }
}

/// `next --following` (NEX-438, ADR 0036): what changed on what the user
/// follows, from the change log: the news after `after`, or of the last
/// 24 hours, oldest first, at most `limit` (1 to 2000, default 500). A
/// cursor of another log, or into events the prune removed, is
/// `cursor_gone`.
pub async fn following(
    after: Option<Cursor>,
    limit: Option<usize>,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    use gic_core::follow_log::NEWS_WINDOW_MS;
    use gic_core::text::clean;
    let limit = limit.unwrap_or(agent::DEFAULT_LIMIT);
    if !(1..=agent::MAX_LIMIT).contains(&limit) {
        return Err(Error::Usage(format!(
            "--limit must be 1 to {}",
            agent::MAX_LIMIT
        )));
    }
    let since = after.is_none().then(|| src.now_ms - NEWS_WINDOW_MS);
    let page = (src.cache)
        .change_log(after.as_ref().map(|c| c.seq), since.unwrap_or(0), limit)
        .await?;
    if let Some(cursor) = &after {
        cursor.check_log(&page)?;
    }
    if out == OutputMode::Human {
        let short = |subject: &str| match subject.len() {
            40 if subject.bytes().all(|b| b.is_ascii_hexdigit()) => subject[..7].to_owned(),
            _ => clean(subject),
        };
        let mut lines: Vec<String> = (page.rows.iter())
            .map(|row| {
                let at = gic_core::time::ago(src.now_ms, row.host_ms.unwrap_or(row.seen_ms));
                let place = match &row.repo {
                    Some(repo) => format!("{}#{}", clean(repo), row.pr.number),
                    None => format!("{} (repo not stored)", row.pr),
                };
                let stands = row.standing.as_ref().map_or(String::new(), |s| {
                    let stage = gic_core::standing::stage_word(&s.stage);
                    format!("  ({stage} · {})", s.track)
                });
                format!(
                    "{at}  {}  {place}  {}{stands}",
                    row.kind.as_str(),
                    short(&row.subject)
                )
            })
            .collect();
        if let Some(e) = &src.follows_error {
            lines.push(format!("{}: no pass ran", clean(e)));
        }
        let pass = match page.passed_ms {
            Some(at) => format!("last pass {}", gic_core::time::ago(src.now_ms, at)),
            None => "no pass yet: the TUI runs one after each sync, or pass --sync".to_owned(),
        };
        let mut footer = vec![count(page.rows.len() as u64, "change", "changes"), pass];
        if page.more
            && let Some(id) = &page.log_id
        {
            let next = Cursor {
                cache_id: id.clone(),
                seq: page.next,
            };
            footer.push(format!("more: --after {}", next.encode()));
        }
        footer.push(src.account.clone());
        lines.push(footer.join(" · "));
        return Ok(lines.join("\n"));
    }
    let vis = src.cache.visibility().await?;
    let rows = (page.rows.iter())
        .map(|row| agent::following_change(row, &vis))
        .collect();
    Ok(render(
        out,
        agent::following_meta(
            &src.account,
            src.now_ms,
            &page,
            since,
            src.follows_error.as_deref(),
            &vis,
        ),
        rows,
        agent::following_end(&page),
        None,
    ))
}

/// `gic shipped` (NEX-440): the stored census of `--since`, its counts
/// and its PRs. Without a census of that window: `not_found`, with the
/// hint to pass `--sync`.
pub async fn shipped(
    args: &gic_core::grammar::ShippedArgs,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    use gic_core::shipped::{self, Filter, Kind};
    let stored = shipped::Stored::of_days(src.cache.census(src.now_ms).await?, args.since)?;
    let filter = Filter {
        repo: args.repo.clone(),
        head_prefix: args.head_prefix.clone(),
        label: args.label.clone(),
        public: args.public,
    };
    // Text to share: `--format md` and `--receipt` print it whatever the
    // terminal (`run` refuses them with --json and --ndjson).
    if args.format == Some(gic_core::grammar::ShippedFormat::Md) {
        let view = shipped::View::of(&stored, &filter);
        // The links are the account's host's (`login@host`).
        let host = (src.account.rsplit_once('@')).map_or("github.com", |(_, h)| h);
        return Ok(shipped::text::md(
            &view,
            local_offsets(stored.from_ms, stored.to_ms),
            host,
        ));
    }
    if args.receipt {
        let view = shipped::View::of(&stored, &filter);
        return Ok(shipped::text::receipt(
            &view,
            local_offsets(stored.from_ms, stored.to_ms),
        ));
    }
    let vis = src.cache.visibility().await?;
    let mut records = shipped::records(&stored, &filter, &src.account, src.now_ms, &vis);
    if out != OutputMode::Human {
        let end = records.pop().expect("an end record");
        let meta = records.remove(0);
        return Ok(render(out, meta, records, end, None));
    }
    // Counts, then each PR with its URL and its counts: no titles.
    let counts: Vec<String> = records
        .iter()
        .filter(|r| r["type"] == "count")
        .map(|r| {
            let floor = if r["complete"] == true { "" } else { "+" };
            format!(
                "{} {}{floor}",
                r["word"].as_str().unwrap_or("?"),
                r["count"]
            )
        })
        .collect();
    let mut lines = vec![counts.join(" · ")];
    lines.extend(records.iter().filter(|r| r["type"] == "pr").map(|r| {
        let words: Vec<&str> = r["counts"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        format!(
            "{}  [{}]",
            r["url"].as_str().unwrap_or("?"),
            words.join(", ")
        )
    }));
    for kind in Kind::ALL {
        if let Some(s) = stored.search(kind).filter(|s| !s.complete()) {
            lines.push(format!(
                "{}: {} of {} read{}",
                kind.as_str(),
                s.read,
                s.total,
                match s.hidden {
                    0 => String::new(),
                    n => format!(", {n} hidden from this token"),
                }
            ));
        }
    }
    let meta = &records[0];
    if let Some(n) = meta["filter"]["not_known"].as_u64().filter(|n| *n > 0) {
        lines.push(format!("{n} not known to pass the filter (in no count)"));
    }
    if meta["reach"]["token"] == "unknown" {
        lines.push("the token's reach is not known: complete only for the repos it can see".into());
    } else if meta["reach"]["private_repos"] == false {
        lines.push("the token has no repo scope: public repos only".into());
    }
    lines.push(format!(
        "{} · last {} days · read {}",
        src.account,
        stored.days,
        gic_core::time::ago(src.now_ms, stored.read_at_ms)
    ));
    Ok(lines.join("\n"))
}

/// What is followed, from the cache and the follow file as the TUI reads
/// them, and when `:next`'s search for my PRs last read. A follow file
/// that cannot be read leaves my PRs alone followed: `problem` says why,
/// in words that name no path.
async fn followed(src: &Source) -> Result<(gic_core::followed::FollowedView, Option<i64>)> {
    let file = gic_core::follows::file(&src.state_dir, src.cache.account());
    let (choices, problem) = match gic_core::follows::read(file).await {
        Ok(c) => (c, None),
        Err(e) => {
            tracing::warn!("{}", e.log_text());
            (Default::default(), Some(e.to_string()))
        }
    };
    let (mut view, mine_read_ms) = src.cache.followed_for_status(choices, src.now_ms).await?;
    view.problem = problem;
    Ok((view, mine_read_ms))
}

/// `gic status` (NEX-440): what I follow that is off track, my PRs that
/// wait on me and my merged PRs not released, from the cache only. The
/// follow file as the TUI reads it: one that cannot be read leaves my PRs
/// alone followed, and the count says it is a floor.
pub async fn status(
    args: &gic_core::grammar::StatusArgs,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    use gic_core::records::{Confidentiality, Integrity, Trust};
    use gic_core::status::{self, Status};
    let (followed, mine_read_ms) = followed(src).await?;
    let census = src.cache.census(src.now_ms).await?;
    let st = Status::of(&followed, mine_read_ms, census.as_ref());
    if args.line {
        return Ok(st.line(src.now_ms));
    }
    if out == OutputMode::Human {
        return Ok(st.human(src.now_ms));
    }
    // Counts only, in gic's words; they say something of the repos they
    // count, so they are as private as the most private of them.
    let vis = src.cache.visibility().await?;
    let repos = (followed.followed().map(|r| r.repo.as_str())).chain(
        census
            .iter()
            .flat_map(|c| c.rows.iter())
            .map(|r| r.pr.repo.full_name.as_str()),
    );
    let trust = Trust {
        integrity: Integrity::Trusted,
        confidentiality: repos
            .map(|r| vis.of_name(r))
            .max()
            .unwrap_or(Confidentiality::Public),
    };
    let mut records = status::records(
        &st,
        &src.account,
        src.now_ms,
        followed.problem.as_deref(),
        trust,
    );
    let end = records.pop().expect("an end record");
    let meta = records.remove(0);
    Ok(render(out, meta, records, end, None))
}

/// A PR's review threads (NEX-81), from the stored detail: the records,
/// or per thread its place and comments in human output. Without a
/// stored detail: `not_found`, with the hint to pass `--sync`.
pub async fn threads(
    target: &gic_core::grammar::PrTarget,
    args: &gic_core::grammar::PrThreadsArgs,
    after: Option<gic_core::threads::Cursor>,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let pr = agent::pr_for_status(&src.cache, target).await?;
    let stored = pr.detail.as_ref().map_or(&[][..], |d| d.threads.as_slice());
    let shown = gic_core::threads::select(stored, args.unresolved, after, args.max_bytes);
    let vis = src.cache.visibility().await?;
    let mut records = agent::threads_records(
        &src.account,
        &pr,
        &shown,
        (args.unresolved, after, args.max_bytes),
        src.now_ms,
        &vis,
    );
    note_repo_from(&mut records[0], src.repo_from.as_deref());
    Ok(match out {
        OutputMode::Ndjson => records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
        OutputMode::Json => serde_json::json!({
            "meta": records[0],
            "items": records[1..records.len() - 1],
            "end": records[records.len() - 1],
        })
        .to_string(),
        OutputMode::Human => threads_human(
            &records,
            &pr.summary.pr_ref.to_string(),
            &src.account,
            src.now_ms,
        ),
    })
}

/// `pr threads` for people: each thread, then its comments.
fn threads_human(records: &[Value], pr_ref: &str, account: &str, now_ms: i64) -> String {
    let mut lines = Vec::new();
    for t in records.iter().filter(|r| r["type"] == "thread") {
        let at = t["line"]
            .as_u64()
            .or(t["original_line"].as_u64())
            .map_or(String::new(), |l| format!(":{l}"));
        let mut notes = Vec::new();
        if t["resolved"] == true {
            notes.push("resolved");
        }
        if t["outdated"] == true {
            notes.push("outdated");
        }
        lines.push(format!(
            "● {}{at}{} · {}",
            t["path"].as_str().unwrap_or_default(),
            if notes.is_empty() {
                String::new()
            } else {
                format!(" ({})", notes.join(", "))
            },
            t["id"].as_str().unwrap_or_default()
        ));
        for c in t["comments"].as_array().into_iter().flatten() {
            let who = c["author"].as_str().unwrap_or(UNKNOWN_AUTHOR);
            let tie = c["association"].as_str().unwrap_or("unknown");
            let mut mark = if c["hidden_markup"] == true {
                " · hidden markup".to_owned()
            } else {
                String::new()
            };
            if let Some(n) = c["code_hidden_chars"].as_u64().filter(|n| *n > 0) {
                mark.push_str(&format!(" · {}", code_hidden_words(n)));
            }
            // The age says when GitHub sent it (NEX-318); with no such
            // time, when it was written.
            let sent = c["published_at_ms"]
                .as_i64()
                .or_else(|| c["created_at_ms"].as_i64());
            lines.push(format!(
                "  {who} ({tie}) · {}{mark}",
                gic_core::time::ago(now_ms, sent.unwrap_or(0))
            ));
            for l in c["body"].as_str().unwrap_or_default().lines() {
                lines.push(format!("    {l}"));
            }
        }
    }
    let end = &records[records.len() - 1];
    lines.push(format!(
        "{} of {} threads on {}{} · {}",
        end["count"],
        end["matched"],
        pr_ref,
        if end["more"] == true {
            " · more: --after ".to_owned() + end["next"].as_str().unwrap_or_default()
        } else {
            String::new()
        },
        account
    ));
    lines.join("\n")
}

/// `gic xray pr` (NEX-33): a PR's commits with the threads written on
/// each, from the cache: the commits after `after`, at most `limit`
/// (NEX-228). Without a stored detail or commit list: `not_found`, with
/// the hint to pass `--sync`.
pub async fn xray(
    target: &gic_core::grammar::PrTarget,
    page: (Option<&gic_core::xray::Cursor>, Option<usize>),
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let pr = agent::pr_for_status(&src.cache, target).await?;
    let stored = src.cache.xray(pr.summary.id.clone()).await?;
    let vis = src.cache.visibility().await?;
    let mut records = agent::xray_records(&src.account, &pr, &stored, page, src.now_ms, &vis)?;
    note_repo_from(&mut records[0], src.repo_from.as_deref());
    let (meta, end) = (&records[0], &records[records.len() - 1]);
    let rows = records[1..records.len() - 1].to_vec();
    if out != OutputMode::Human {
        return Ok(render(out, meta.clone(), rows, end.clone(), None));
    }
    Ok(xray_human(meta, &rows, end, src.now_ms, &src.account))
}

/// `gic xray compare` (NEX-345): two versions of a PR compared, from the
/// stored compare. Without one: `not_found`, with the hint to pass
/// `--sync`. `synced`: `--sync` read the versions in this run.
pub async fn xray_compare(
    target: &gic_core::grammar::PrTarget,
    args: &gic_core::grammar::XrayCompareArgs,
    page: (Option<&agent::CompareCursor>, Option<usize>),
    synced: bool,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let pick = agent::pick_compare(&src.cache, target, &args.a, &args.b, synced).await?;
    let compare = src
        .cache
        .version_compare(
            pick.pr.summary.id.clone(),
            pick.a.head.clone(),
            pick.b.head.clone(),
        )
        .await?
        .ok_or_else(|| {
            Error::not_cached(format!(
                "the compare of {} and {} is not in the local cache",
                short_head(&pick.a.head),
                short_head(&pick.b.head)
            ))
        })?;
    let vis = src.cache.visibility().await?;
    let mut records = agent::xray_compare_records(
        &src.account,
        &pick,
        &compare,
        args.all,
        page,
        src.now_ms,
        &vis,
    )?;
    note_repo_from(&mut records[0], src.repo_from.as_deref());
    let (meta, end) = (&records[0], &records[records.len() - 1]);
    let rows = records[1..records.len() - 1].to_vec();
    if out != OutputMode::Human {
        return Ok(render(out, meta.clone(), rows, end.clone(), None));
    }
    Ok(xray_compare_human(meta, &rows, end, src.now_ms))
}

fn short_head(oid: &str) -> String {
    oid.chars().take(7).collect()
}

/// `xray compare` for people, in the TUI's words: the range and how the
/// versions relate, a line per file, what is folded, and how old.
fn xray_compare_human(meta: &Value, rows: &[Value], end: &Value, now_ms: i64) -> String {
    let side = |v: &str, h: &str| {
        let head = short_head(meta[h].as_str().unwrap_or_default());
        match meta[v].as_u64() {
            Some(n) => format!("v{n} {head}"),
            None => head,
        }
    };
    let how = match meta["how"].as_str().unwrap_or_default() {
        "pushed" | "rewritten" => "same base",
        "new_base" => "new base",
        _ => "base not known",
    };
    let size = |v: &Value| {
        format!(
            "+{} −{}",
            v["additions"].as_u64().unwrap_or_default(),
            v["deletions"].as_u64().unwrap_or_default()
        )
    };
    let plural = |n: u64, one: &str, many: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {many}")
        }
    };
    let pr_files = meta["pr_files"].as_u64().unwrap_or_default();
    let summary = if meta["rebase_only"] == true {
        "rebase only: no change of the PR's own".to_owned()
    } else {
        let files = plural(pr_files, "file", "files");
        match (&meta["totals"], meta["no_totals"].as_str()) {
            (t, _) if t.is_object() => {
                let mut text = format!("{files} · {}", size(t));
                if t["was"].is_object() {
                    text.push_str(&format!(" (was {}) the PR's own change", size(&t["was"])));
                }
                match t["not_counted"].as_u64().unwrap_or_default() {
                    0 => text,
                    n => format!("{text} · {n} not counted"),
                }
            }
            (_, Some("to_count")) => format!("{files} · lines still to count: run with --sync"),
            (_, Some("own_list_cut")) => {
                format!(
                    "{files} · no total: GitHub lists at most 300 files of a version's own change"
                )
            }
            (_, Some("own_not_read")) => {
                format!("{files} · no total: the PR's own change was not read")
            }
            (_, Some("base_not_known")) => {
                format!("{files} · a head is in the base: no line counts")
            }
            _ => format!("{files} · no total"),
        }
    };
    let mut lines = vec![format!(
        "{} · {}..{} · {how} · {summary}",
        meta["pr"].as_str().unwrap_or_default(),
        side("a_version", "a_head"),
        side("b_version", "b_head"),
    )];
    if meta["complete"] == false {
        lines.push("first 300 paths; more not listed".into());
    }
    for r in rows {
        let counts = if r["additions"].is_u64() {
            size(r)
        } else if r["own_now"].is_object() {
            format!("{} (was {})", size(&r["own_now"]), size(&r["own_was"]))
        } else {
            match r["not_counted"].as_str().unwrap_or_default() {
                "directory" => "directory".into(),
                "to_count" => "not counted yet: run with --sync".into(),
                "base_not_checked" => "not known if it changed".into(),
                "own_list_cut" => "not counted: GitHub's list was cut".into(),
                "too_large" => "too large to count".into(),
                "not_given" => "no count from GitHub".into(),
                "not_utf8" => "not UTF-8 text".into(),
                "not_text" => "not text".into(),
                "moved" => "same at both heads".into(),
                "base" => "the base's change".into(),
                other => other.replace('_', " "),
            }
        };
        let path = match r["previous_path"].as_str() {
            Some(old) => format!("{old} → {}", r["path"].as_str().unwrap_or_default()),
            None => r["path"].as_str().unwrap_or_default().to_owned(),
        };
        lines.push(format!(
            "  {} {path}  {counts}",
            r["change"].as_str().unwrap_or_default()
        ));
    }
    let moved = meta["moved_files"].as_u64().unwrap_or_default();
    let base = meta["base_files"].as_u64().unwrap_or_default();
    let listed = rows.iter().any(|r| r["group"] != "pr");
    let mut folded = Vec::new();
    if moved > 0 {
        folded.push(format!(
            "{} only moved with the new base",
            plural(moved, "file", "files")
        ));
    }
    if base > 0 {
        folded.push(format!(
            "{} only the base changed",
            plural(base, "file", "files")
        ));
    }
    if !folded.is_empty() && !listed {
        lines.push(format!("{}: --all lists them", folded.join(" · ")));
    }
    if let (Some(left), Some(next)) = (meta["files_left"].as_u64(), end["next"].as_str())
        && left > 0
    {
        lines.push(format!("{left} more files: --after {next}"));
    }
    lines.push(format!(
        "compared {} · heads {} {} · {}",
        gic_core::time::ago(now_ms, meta["compared_at_ms"].as_i64().unwrap_or_default()),
        meta["a_head"].as_str().unwrap_or_default(),
        meta["b_head"].as_str().unwrap_or_default(),
        meta["account"].as_str().unwrap_or_default()
    ));
    lines.join("\n")
}

/// `gic xray path` (NEX-234): the records, or the four sections for
/// people. Cache only; `--sync` read the host before.
pub async fn xray_path(
    ask: &gic_core::xray::path::Ask,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let view = src.cache.xray_path(ask.clone(), src.now_ms).await?;
    let vis = src.cache.visibility().await?;
    let records = agent::xray_path_records(&src.account, &view, &vis);
    let (meta, end) = (&records[0], &records[records.len() - 1]);
    let rows = records[1..records.len() - 1].to_vec();
    if out != OutputMode::Human {
        return Ok(render(out, meta.clone(), rows, end.clone(), None));
    }
    Ok(xray_path_human(meta, &rows, src.now_ms))
}

/// The first release that holds a landed change. For a prerelease it says
/// so, and whether a stable release ships the change too (#973, founder
/// 2026-12-10).
fn release_words(r: &Value) -> String {
    let o = &r["release"];
    let tag = o["tag"].as_str().unwrap_or_default();
    if o["prerelease"] != true {
        return tag.to_owned();
    }
    let stable = if r["ship_prerelease"] == false {
        ", also in a stable release"
    } else {
        ""
    };
    format!("{tag} (pre-release){stable}")
}

/// Where a landed change stands, in `:xray path`'s words (#662).
fn placement_words(r: &Value) -> Vec<String> {
    let by = reverted_by(r);
    match (r["ship"].as_str(), by) {
        (Some("released"), None) => vec![release_words(r)],
        (Some("released"), Some(by)) => vec![format!("in {}", release_words(r)), by],
        (Some("reverted"), by) => vec![by.unwrap_or_else(|| "reverted".into())],
        (Some("unreleased"), _) => vec!["not released".into()],
        (Some("no_releases"), _) => vec!["no releases".into()],
        // The reasons that know of a revert.
        (_, Some(by)) => vec![format!("? {by}")],
        (_, None) => vec!["? release".into()],
    }
}

/// `reverted by #12`, or with the commit when it has no known PR.
pub(crate) fn reverted_by(r: &Value) -> Option<String> {
    let by = &r["reverted_by"];
    let oid = by["oid"].as_str()?;
    Some(match by["pr"].as_u64() {
        Some(n) => format!("reverted by #{n}"),
        None => format!("reverted by {}", short_head(oid)),
    })
}

/// The rules of a folder's `owners` record, a line each.
fn folder_rules(r: &Value) -> String {
    let s = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let rules = r["rules"].as_array().map_or(&[][..], Vec::as_slice);
    let file = s(&r["file"]);
    let Some(first) = rules.first() else {
        return format!("  no owner: no rule in {file} matches a file here");
    };
    let mut lines = vec![match (first["every_file"] == true, rules.len()) {
        (true, 1) => format!("  one rule of {file} decides every file here"),
        (true, _) => format!("  rules of {file} for files here: the last match wins"),
        (false, _) => format!(
            "  rules of {file} for files here: the last match wins, and a file that matches none \
             has no owner"
        ),
    }];
    lines.extend(rules.iter().map(|r| {
        let owners: Vec<String> = (r["owners"].as_array().into_iter().flatten())
            .map(s)
            .collect();
        format!(
            "  line {}: {} → {}",
            r["line"],
            s(&r["pattern"]),
            if owners.is_empty() {
                "no owner".to_owned()
            } else {
                owners.join(" ")
            }
        )
    }));
    let more = (r["rules_total"].as_u64()).map_or(0, |n| n.saturating_sub(rules.len() as u64));
    if more > 0 {
        lines.push(format!("  and {more} more rules"));
    }
    lines.join("\n")
}

/// `xray path` for people: each section's heading with its state and
/// age, then its rows. Values are cleaned already.
fn xray_path_human(meta: &Value, rows: &[Value], now_ms: i64) -> String {
    let ago = |v: &Value| v.as_i64().map(|at| gic_core::time::ago(now_ms, at));
    let s = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let branch = meta["branch"].as_str().unwrap_or("the default branch");
    let kind = match meta["path_kind"].as_str() {
        Some("file") => format!("a file on {branch}"),
        Some("folder") => format!("a folder on {branch}"),
        Some("missing") => format!("not on {branch} now (deleted or renamed?)"),
        Some("other") => format!("a submodule or link on {branch}"),
        _ => "not read on the default branch".to_owned(),
    };
    let mut lines = vec![format!(
        "{} {} · {kind} · renames not followed",
        s(&meta["repo"]),
        s(&meta["path"])
    )];
    let state_note = |r: &Value| -> String {
        let read = ago(&r["read_at_ms"]).map_or(String::new(), |a| format!(" · read {a}"));
        let state = match r["state"].as_str().unwrap_or_default() {
            "complete" => String::new(),
            "not_read" => " · not read: run with --sync".to_owned(),
            "partial" if r["name"] == "open_prs" => " · some files not known".to_owned(),
            // A read that ended early: the newest merges are missing.
            "partial" if r["covered_to_ms"].as_i64() < r["read_at_ms"].as_i64() => format!(
                " · not read whole after {}: run with --sync",
                ago(&r["covered_to_ms"]).unwrap_or_default()
            ),
            "partial" => format!(
                " · whole only from {}: run with --sync",
                ago(&r["covered_from_ms"]).unwrap_or_default()
            ),
            "cut" => format!(
                " · {} PRs with more than 100 files may touch it too",
                r["cut"]
            ),
            _ => format!(" · unknown ({})", s(&r["why"]).replace('_', " ")),
        };
        format!("{read}{state}")
    };
    let since = gic_core::xray::path::since_text(meta["since_ms"].as_i64().unwrap_or_default());
    for r in rows {
        match r["type"].as_str().unwrap_or_default() {
            "section" => {
                lines.push(String::new());
                lines.push(match r["name"].as_str().unwrap_or_default() {
                    "open_prs" => format!(
                        "Open PRs on it: {} of {} open PRs in your sections and `next`'s searches{}",
                        r["rows"].as_u64().unwrap_or(0) - r["not_known"].as_u64().unwrap_or(0),
                        r["looked_at"],
                        state_note(r)
                    ),
                    "merged_prs" => format!(
                        "Merged PRs on it, last {since}: {}{}",
                        r["rows"],
                        state_note(r)
                    ),
                    "owners" => format!("Owners (CODEOWNERS){}", state_note(r)),
                    "recent_hands" => format!(
                        "Recent hands: who wrote and reviewed those merged PRs{}",
                        if r["reviews_cut"].as_u64().unwrap_or(0) > 0 {
                            format!(" ({} reviews not listed)", r["reviews_cut"])
                        } else {
                            String::new()
                        }
                    ),
                    _ => format!(
                        "Files that change with it: of {} merged PRs with at most {} files, from {} PRs on{}{}",
                        r["base"],
                        r["max_pr_files"],
                        r["min_prs"],
                        match r["left_out"].as_u64() {
                            Some(n) if n > 0 => format!(" ({n} larger PRs left out)"),
                            _ => String::new(),
                        },
                        match (r["total"].as_u64(), r["rows"].as_u64()) {
                            (Some(t), Some(n)) if t > n => format!(" · {} of {t} files shown", n),
                            _ => String::new(),
                        }
                    ),
                });
            }
            "open_pr" => {
                let review = s(&r["review"]).replace('_', " ");
                let conflict = if r["mergeable"] == "CONFLICTING" {
                    " · conflicts with base"
                } else {
                    ""
                };
                lines.push(format!(
                    "  #{} {} · {} · CI {} · review {review}{conflict}",
                    r["number"],
                    s(&r["title"]),
                    r["author"].as_str().unwrap_or(UNKNOWN_AUTHOR),
                    ci_words(r),
                ));
            }
            "open_not_known" => lines.push(format!(
                "  #{} {} · files not known ({}): it may touch the path",
                r["number"],
                s(&r["title"]),
                s(&r["why"]).replace('_', " ")
            )),
            "merged_pr" => {
                let mut parts = vec![
                    format!("#{} {}", r["number"], s(&r["title"])),
                    match (r["author"].as_str(), r["author_kind"].as_str()) {
                        (Some(a), Some("bot")) => format!("{a} (bot)"),
                        (Some(a), _) => a.to_owned(),
                        (None, _) => UNKNOWN_AUTHOR.to_owned(),
                    },
                    format!("merged {}", ago(&r["merged_at_ms"]).unwrap_or_default()),
                ];
                if r["landed"] == true {
                    parts.push(format!(
                        "CI on {branch} {}",
                        s(&r["ci_on_branch"]).replace('_', " ")
                    ));
                    parts.extend(placement_words(r));
                } else {
                    parts.push("CI, reverts and release not known (not in `gic landed`)".into());
                }
                lines.push(format!("  {}", parts.join(" · ")));
            }
            "owners" => lines.push(match r["verdict"].as_str().unwrap_or_default() {
                "rule" => {
                    let owners: Vec<String> = r["owners"]
                        .as_array()
                        .map_or(&[][..], Vec::as_slice)
                        .iter()
                        .map(s)
                        .collect();
                    format!(
                        "  {} line {}: {} → {}",
                        s(&r["file"]),
                        r["line"],
                        s(&r["pattern"]),
                        if owners.is_empty() {
                            "no owner (the rule leaves it without one)".to_owned()
                        } else {
                            owners.join(" ")
                        }
                    )
                }
                "no_rule" => format!("  no owner: no rule in {} matches", s(&r["file"])),
                "no_file" => "  no owner: the repo has no CODEOWNERS file".to_owned(),
                "file_errors" => format!(
                    "  unknown: GitHub reports errors in {} (lines {})",
                    s(&r["file"]),
                    r["lines"]
                ),
                "errors_not_read" => {
                    format!("  unknown: GitHub gave no error list for {}", s(&r["file"]))
                }
                "lines_not_read" => format!(
                    "  unknown: gic cannot read lines {} of {} as GitHub does",
                    r["lines"],
                    s(&r["file"])
                ),
                "unreadable" => format!(
                    "  unknown: {} is {}",
                    s(&r["file"]),
                    s(&r["why"]).replace('_', " ")
                ),
                "folder" => folder_rules(r),
                "not_a_file" if r["why"] == "missing" => {
                    "  unknown: the path is not on the default branch now".to_owned()
                }
                "not_a_file" => "  unknown: the path is a submodule or a link".to_owned(),
                _ => "  not read: run with --sync".to_owned(),
            }),
            "hand" => {
                let mut parts = Vec::new();
                let wrote: Vec<String> = r["wrote"]
                    .as_array()
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .map(|w| {
                        format!(
                            "#{} ({})",
                            w["number"],
                            ago(&w["merged_at_ms"]).unwrap_or_default()
                        )
                    })
                    .collect();
                if !wrote.is_empty() {
                    parts.push(format!("wrote {}", wrote.join(", ")));
                }
                let reviewed: Vec<String> = r["reviewed"]
                    .as_array()
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .map(|w| {
                        format!(
                            "#{} {}{}",
                            w["number"],
                            s(&w["state"]).to_ascii_lowercase().replace('_', " "),
                            ago(&w["at_ms"]).map_or(String::new(), |a| format!(" ({a})"))
                        )
                    })
                    .collect();
                if !reviewed.is_empty() {
                    parts.push(format!("reviewed {}", reviewed.join(", ")));
                }
                let bot = if r["kind"] == "bot" { " (bot)" } else { "" };
                lines.push(format!("  {}{bot}: {}", s(&r["login"]), parts.join("; ")));
            }
            "co_change" => lines.push(format!(
                "  {:>3} of {:<3} {}",
                r["count"].as_u64().unwrap_or(0),
                r["of"].as_u64().unwrap_or(0),
                s(&r["path"])
            )),
            _ => {}
        }
    }
    lines.push(String::new());
    lines.push(format!(
        "from the cache · {}",
        meta["account"].as_str().unwrap_or_default()
    ));
    lines.join("\n")
}

/// One `version` record of `xray pr` for people (NEX-233), in the TUI's
/// words.
fn version_human(r: &Value, now_ms: i64) -> String {
    let short = r["head"]
        .as_str()
        .map(|h| h.chars().take(7).collect::<String>());
    // `v2 aaaaaaa  force push · …`, `v1 9999999  First try · …`,
    // `after v2 · …`.
    let head = match (r["number"].as_u64(), r["after"].as_u64()) {
        (Some(n), _) => {
            let mut h = match &short {
                Some(s) => format!("v{n} {s}  "),
                None => format!("v{n}  "),
            };
            if let Some(line) = r["headline"].as_str() {
                h.push_str(&format!("{line} · "));
            }
            h
        }
        (None, Some(a)) => format!("after v{a} · "),
        (None, None) => String::new(),
    };
    let mut parts: Vec<String> = Vec::new();
    if r["number"].is_u64() {
        match r["how"].as_str().unwrap_or_default() {
            "push" => parts.push("push".into()),
            "force_push" => parts.push("force push".into()),
            "opened" => parts.push("opened".into()),
            _ => {}
        }
        parts.extend(r["pusher"].as_str().map(str::to_owned));
        parts.extend(
            r["pushed_at_ms"]
                .as_i64()
                .map(|at| gic_core::time::ago(now_ms, at)),
        );
    }
    let replaced = r["replaced"] == true;
    match r["commits"].as_str().unwrap_or_default() {
        "not_listed" => parts.push("replaced by a force push".into()),
        "collected" => parts.push("commits collected by GitHub after a force push".into()),
        _ => parts.push(match r["listed_commits"].as_u64().unwrap_or_default() {
            1 => "1 commit".into(),
            n => format!("{n} commits"),
        }),
    }
    if r["number"].is_null() {
        parts.push("push boundaries not known".into());
    }
    if r["my_review"] == true {
        parts.push("my review".into());
    }
    if r["new_since_my_review"] == true {
        parts.push("new".into());
    }
    // The head commit's own rollup (no workflows that wait, NEX-89).
    parts.push(match r["ci"].as_str().unwrap_or("unknown") {
        "unknown" => "no commit CI known".into(),
        "pending" if replaced => "commit CI pending (replaced)".into(),
        ci => format!("commit CI {ci}"),
    });
    let reviews: Vec<String> = r["reviews"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|x| {
            format!(
                "{} {}",
                x["author"].as_str().unwrap_or(UNKNOWN_AUTHOR),
                x["state"].as_str().unwrap_or_default().replace('_', " ")
            )
        })
        .collect();
    match (reviews.is_empty(), r["reviews_complete"] == true) {
        (true, true) => {}
        (true, false) => parts.push("reviews not known".into()),
        (false, true) => parts.push(reviews.join(", ")),
        (false, false) => parts.push(format!("{}; older not known", reviews.join(", "))),
    }
    format!("{head}{}", parts.join(" · "))
}

/// `xray pr` for people: a line per commit, gone commit and unknown
/// group, then how old the data is. Values are cleaned already
/// (`agent::xray_records`).
fn xray_human(meta: &Value, rows: &[Value], end: &Value, now_ms: i64, account: &str) -> String {
    let ids = |r: &Value| r["thread_ids"].as_array().map_or(0, Vec::len);
    let threads = |r: &Value| match (ids(r), r["open_threads"].as_u64().unwrap_or(0)) {
        (0, _) => String::new(),
        (n, open) => format!(
            " · {n} {}, {open} open",
            if n == 1 { "thread" } else { "threads" }
        ),
    };
    // Not stored: unknown, never 0. Cut: say how many (NEX-228).
    let threads_of = if meta["synced_at_ms"].is_null() {
        "threads not read".to_owned()
    } else {
        format!(
            "{} threads, {} open{}",
            meta["threads_stored"],
            meta["open_threads"],
            if meta["threads_complete"] == true {
                String::new()
            } else {
                format!(
                    " (first {} of {})",
                    meta["threads_stored"], meta["threads_total"]
                )
            },
        )
    };
    let mut lines = vec![format!(
        "{} · {} commits{} · {threads_of}",
        meta["pr"].as_str().unwrap_or_default(),
        meta["commits_total"],
        if meta["commits_complete"] == true {
            String::new()
        } else {
            format!(" (first {})", meta["commits_listed"])
        },
    )];
    for r in rows {
        let short = |v: &Value| {
            v.as_str()
                .unwrap_or_default()
                .chars()
                .take(7)
                .collect::<String>()
        };
        match r["type"].as_str().unwrap_or_default() {
            "commit" => {
                let files = match r["files"].as_u64() {
                    Some(1) => "1 file".to_owned(),
                    Some(n) => format!("{n} files"),
                    None => "files unknown".to_owned(),
                };
                let who = r["author"]
                    .as_str()
                    .or(r["author_name"].as_str())
                    .unwrap_or(UNKNOWN_AUTHOR);
                let at = r["authored_at_ms"]
                    .as_i64()
                    .unwrap_or_else(|| r["committed_at_ms"].as_i64().unwrap_or_default());
                lines.push(format!(
                    "{:>3} {}  {}  {who} · {} · +{} −{} · {files}{}",
                    r["position"].as_u64().unwrap_or_default(),
                    short(&r["oid"]),
                    r["headline"].as_str().unwrap_or_default(),
                    gic_core::time::ago(now_ms, at),
                    r["additions"],
                    r["deletions"],
                    threads(r)
                ));
            }
            "gone" => lines.push(format!(
                "    {}  no longer in the PR{}",
                short(&r["oid"]),
                threads(r)
            )),
            "version" => lines.push(version_human(r, now_ms)),
            _ => {
                let why = match r["why"].as_str().unwrap_or_default() {
                    "not_read" => "stored before gic read thread commits; --sync tells",
                    "no_commit" => "GitHub names none",
                    "old_list" => "the commits were read for an older head; --sync tells",
                    _ => "beyond the 250 commits GitHub lists",
                };
                lines.push(format!("    commit not known ({why}){}", threads(r)));
            }
        }
    }
    let synced = meta["synced_at_ms"]
        .as_i64()
        .map_or("threads not read".to_owned(), |at| {
            format!("threads read {}", gic_core::time::ago(now_ms, at))
        });
    let mut head = if meta["commits_current"] == false {
        " · the PR has a newer head or base: run with --sync".to_owned()
    } else {
        String::new()
    };
    // NEX-233: commits stored before gic read versions.
    if meta.get("versions_read_at_ms").is_some_and(Value::is_null) {
        head.push_str(" · versions not read: run with --sync");
    }
    if let (Some(left), Some(next)) = (meta["commits_left"].as_u64(), end["next"].as_str())
        && left > 0
    {
        lines.push(format!("{left} more commits: --after {next}"));
    }
    lines.push(format!(
        "commits read {} · {synced}{head} · {account}",
        gic_core::time::ago(now_ms, meta["commits_read_at_ms"].as_i64().unwrap_or(0)),
    ));
    lines.join("\n")
}

/// Why one PR waits (NEX-101), from the stored detail: GitHub's merge
/// state and what blocks it. Without a stored detail: `not_found`, with
/// the hint to pass `--sync`.
pub async fn pr_status(
    target: &gic_core::grammar::PrTarget,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let pr = agent::pr_for_status(&src.cache, target).await?;
    let pr = src.cache.with_main_ci_history(pr).await;
    let vis = src.cache.visibility().await?;
    let mut meta = agent::pr_status_meta(&src.account, &pr, src.now_ms, &vis);
    note_repo_from(&mut meta, src.repo_from.as_deref());
    let row = agent::pr_status(&pr, src.now_ms, &vis);
    let end = agent::pr_status_end();
    Ok(match out {
        OutputMode::Human => {
            let checked = meta["synced_at_ms"]
                .as_i64()
                .map_or("not read yet".to_owned(), |at| {
                    format!("read {}", gic_core::time::ago(src.now_ms, at))
                });
            format!(
                "{}#{}  {}\n{checked} · {}",
                row["repo"].as_str().unwrap_or_default(),
                row["number"],
                row["summary"].as_str().unwrap_or_default(),
                src.account
            )
        }
        _ => render(out, meta, vec![row], end, None),
    })
}

/// Records as `--ndjson` (one per line) or `--json` (one object).
pub(crate) fn records_out(records: &[Value], ndjson: bool) -> String {
    if ndjson {
        return records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
    }
    serde_json::json!({
        "meta": records[0],
        "items": records[1..records.len() - 1],
        "end": records[records.len() - 1],
    })
    .to_string()
}

/// `gic pr show` (NEX-236): a PR's body, reviews and conversation from
/// the stored detail. Without one: `not_found`, with the hint to pass
/// `--sync`.
pub async fn pr_show(
    target: &gic_core::grammar::PrTarget,
    budget: (usize, bool),
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let pr = agent::pr_for_status(&src.cache, target).await?;
    let vis = src.cache.visibility().await?;
    let mut records = agent::pr_show_records(&src.account, &pr, budget, src.now_ms, &vis);
    note_repo_from(&mut records[0], src.repo_from.as_deref());
    if out != OutputMode::Human {
        return Ok(records_out(&records, out == OutputMode::Ndjson));
    }
    Ok(pr_show_human(&records, src.now_ms, &src.account))
}

/// `pr show` for people: the PR, its description, reviews and comments.
fn pr_show_human(records: &[Value], now_ms: i64, account: &str) -> String {
    let ago =
        |at: Option<i64>| at.map_or("unknown".to_owned(), |at| gic_core::time::ago(now_ms, at));
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let mut lines = Vec::new();
    for r in records {
        match r["type"].as_str() {
            Some("pr") => {
                lines.push(format!(
                    "{}#{}  {}",
                    text(r, "repo"),
                    r["number"],
                    text(r, "title")
                ));
                let mut facts = vec![text(r, "state")];
                if r["draft"] == true {
                    facts.push("draft".into());
                }
                facts.push(r["author"].as_str().unwrap_or(UNKNOWN_AUTHOR).into());
                if let Some(base) = r["base"].as_str() {
                    let head = r["head_ref"].as_str().unwrap_or("(head branch not known)");
                    facts.push(format!("{base} ← {head}"));
                }
                facts.push(format!("updated {}", ago(r["updated_at_ms"].as_i64())));
                lines.push(facts.join(" · "));
            }
            Some("body") => {
                lines.push(String::new());
                let body = text(r, "text");
                if body.trim().is_empty() {
                    lines.push("    (no description)".into());
                }
                lines.extend(body.lines().map(|l| format!("    {l}")));
                if let Some(n) = r["hidden_left_out"].as_u64().filter(|n| *n > 0) {
                    lines.push(format!(
                        "    ({n} hidden blocks left out: --include-hidden keeps them)"
                    ));
                } else if r["hidden_markup"] == true {
                    lines.push("    (holds hidden markup)".into());
                }
                if let Some(n) = r["code_hidden_chars"].as_u64().filter(|n| *n > 0) {
                    lines.push(format!("    ({})", code_hidden_words(n)));
                }
            }
            Some(kind @ ("review" | "comment")) => {
                lines.push(String::new());
                let who = r["author"].as_str().unwrap_or(UNKNOWN_AUTHOR);
                let head = if kind == "review" {
                    format!(
                        "── {who} · {} · {}",
                        text(r, "state"),
                        ago(r["submitted_at_ms"].as_i64())
                    )
                } else {
                    let hidden = r["minimized_reason"]
                        .as_str()
                        .map_or(String::new(), |why| format!(" · hidden: {why}"));
                    format!("── {who} · {}{hidden}", ago(r["created_at_ms"].as_i64()))
                };
                lines.push(head);
                lines.extend(text(r, "body").lines().map(|l| format!("    {l}")));
                if let Some(n) = r["hidden_left_out"].as_u64().filter(|n| *n > 0) {
                    lines.push(format!(
                        "    ({n} hidden blocks left out: --include-hidden keeps them)"
                    ));
                } else if r["hidden_markup"] == true {
                    lines.push("    (holds hidden markup)".into());
                }
                if let Some(n) = r["code_hidden_chars"].as_u64().filter(|n| *n > 0) {
                    lines.push(format!("    ({})", code_hidden_words(n)));
                }
            }
            _ => {}
        }
    }
    let (meta, end) = (&records[0], &records[records.len() - 1]);
    let total = |k: &str| match &meta[k] {
        Value::Number(n) => n.to_string(),
        _ => "unknown".into(),
    };
    let shown = |kind: &str| records.iter().filter(|r| r["type"] == kind).count();
    lines.push(String::new());
    lines.push(format!(
        "{} of {} reviews, {} of {} comments{} · detail {} · {}",
        shown("review"),
        total("reviews_total"),
        shown("comment"),
        total("comments_total"),
        if end["truncated"] == true {
            " · cut: --max-bytes".to_owned()
        } else {
            String::new()
        },
        meta["synced_at_ms"]
            .as_i64()
            .map_or("not read".to_owned(), |at| format!(
                "read {}",
                gic_core::time::ago(now_ms, at)
            )),
        account
    ));
    lines.join("\n")
}

/// A record's `ci`, with why when it is `unknown` (#658).
fn ci_words(r: &Value) -> String {
    let ci = r["ci"].as_str().unwrap_or("unknown");
    match r["ci_unknown"].as_str() {
        Some(why) => format!("{ci} ({})", why.replace('_', " ")),
        None => ci.to_owned(),
    }
}

/// `gic pr list` (NEX-236): the rows of one section from the cache,
/// newest update first, with `--head-prefix` and `--limit`.
pub async fn pr_list(
    args: &gic_core::grammar::PrListArgs,
    opts: &Options,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    use gic_core::text::clean;
    let (of, section) = agent::list_section(args, &src.sections)?;
    if opts
        .limit
        .is_some_and(|n| !(1..=agent::MAX_LIMIT).contains(&n))
    {
        return Err(Error::Usage(format!(
            "--limit must be 1 to {}",
            agent::MAX_LIMIT
        )));
    }
    let view = src
        .cache
        .section(section.key.clone(), gic_core::session::LIST_LIMIT)
        .await?;
    // A branch gic does not know may match: counted, never shown as a
    // match or a miss.
    let mut head_unknown = 0;
    let mut matching = Vec::new();
    for pr in &view.prs {
        let head = pr.details.as_ref().and_then(|d| d.head_ref.as_deref());
        match (&of.head_prefix, head) {
            (None, _) => matching.push(pr),
            (Some(p), Some(h)) if h.starts_with(p.as_str()) => matching.push(pr),
            (Some(_), Some(_)) => {}
            (Some(_), None) => head_unknown += 1,
        }
    }
    let shown = opts.limit.unwrap_or(usize::MAX).min(matching.len());
    let rows = &matching[..shown];
    let synced = view.sync.as_ref().and_then(|s| s.last_synced_at_ms);
    if view.prs.is_empty() && synced.is_none() {
        let what = format!("the section {}", clean(&of.title));
        return Err(never_read(&what, view.sync.as_ref()));
    }
    if out == OutputMode::Human {
        let mut lines: Vec<String> = rows
            .iter()
            .map(|pr| {
                let r = agent::pr_list_row(pr, synced, src.now_ms, &Visibility::default());
                let word = |k: &str| match &r[k] {
                    Value::String(v) => v.clone(),
                    _ => "unknown".into(),
                };
                let mut facts = vec![
                    format!("ci {}", ci_words(&r)),
                    format!("review {}", word("review")),
                ];
                if let Some(at) = r["head_at_ms"].as_i64() {
                    facts.push(format!("head {}", gic_core::time::age(src.now_ms, at)));
                }
                if r["draft"] == true {
                    facts.push("draft".into());
                }
                if r["not_seen_since_ms"].is_i64() {
                    facts.push("not in last sync".into());
                }
                format!(
                    "{}#{}  {}  [{}]",
                    clean(&pr.pr_ref.full_name),
                    pr.pr_ref.number,
                    clean(&pr.title),
                    facts.join(" · ")
                )
            })
            .collect();
        let mut notes = Vec::new();
        if head_unknown > 0 {
            notes.push(format!("{head_unknown} with an unknown branch left out"));
        }
        if shown < matching.len() {
            notes.push(format!("{shown} shown"));
        }
        if view.sync.as_ref().is_some_and(|s| s.last_error.is_some()) {
            notes.push("the last sync failed".into());
        }
        lines.push(format!(
            "{} PRs in {}{} · {} · from the cache · {}",
            matching.len(),
            clean(&of.title),
            if notes.is_empty() {
                String::new()
            } else {
                format!(" · {}", notes.join(", "))
            },
            synced.map_or("never synced: run with --sync".to_owned(), |at| format!(
                "synced {}",
                gic_core::time::ago(src.now_ms, at)
            )),
            src.account
        ));
        return Ok(lines.join("\n"));
    }
    let vis = src.cache.visibility().await?;
    let meta = agent::pr_list_meta(
        &src.account,
        &of,
        &view,
        rows,
        head_unknown,
        src.now_ms,
        &vis,
    );
    let items = rows
        .iter()
        .map(|pr| {
            agent::project(
                agent::pr_list_row(pr, synced, src.now_ms, &vis),
                opts.fields.as_deref(),
            )
        })
        .collect();
    Ok(render(
        out,
        meta,
        items,
        agent::pr_list_end(shown, shown < matching.len()),
        None,
    ))
}

/// How `agent-context` prints (NEX-236).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextOut {
    Md,
    Json,
    Ndjson,
}

/// The text budget `agent-context --sync` gives the CI failures: a
/// quarter of the document, at least what `ci failures` takes.
pub fn context_failures_budget(max_bytes: usize) -> usize {
    (max_bytes / 4).max(gic_core::failures::MIN_MAX_BYTES)
}

/// `gic agent-context` (NEX-236): one bounded document about a PR, from
/// the cache and, after `--sync`, the CI failures read now.
pub async fn agent_context(
    target: &gic_core::grammar::PrTarget,
    args: &gic_core::grammar::AgentContextArgs,
    out: ContextOut,
    src: &Source,
) -> Result<String> {
    use gic_core::context::{self, Document, Format};
    let pr = agent::pr_for_status(&src.cache, target).await?;
    let pr = src.cache.with_main_ci_history(pr).await;
    let stored = src.cache.xray(pr.summary.id.clone()).await?;
    let vis = src.cache.visibility().await?;
    let inputs = context::Inputs {
        account: &src.account,
        pr: &pr,
        xray: &stored,
        failures: src.failures.as_ref(),
        now_ms: src.now_ms,
        vis: &vis,
    };
    let opts = context::Options {
        format: if out == ContextOut::Md {
            Format::Md
        } else {
            Format::Json
        },
        max_bytes: args.max_bytes,
        trusted_only: args.trusted_only,
        include_hidden: args.include_hidden,
        nonce: context::nonce(),
    };
    Ok(match context::build(&inputs, &opts)? {
        Document::Md(md) => md,
        Document::Records(mut records) => {
            note_repo_from(&mut records[0], src.repo_from.as_deref());
            records_out(&records, out == ContextOut::Ndjson)
        }
    })
}

/// Open PRs that change the same files (NEX-173), from the cache: the
/// groups, then the PRs whose files are not known.
pub async fn overlap(
    args: &gic_core::grammar::PrOverlapArgs,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    use gic_core::text::clean;
    let map = gic_core::overlap::read(&src.cache, args.repo.as_deref(), None, src.now_ms).await?;
    if out == OutputMode::Human {
        let mut lines = Vec::new();
        for g in &map.groups {
            let prs: Vec<String> = g
                .prs
                .iter()
                .map(|m| {
                    let conflict = match gic_core::merge::mergeable(&m.pr, None) {
                        Some((m, _)) if m.as_str() == "conflicting" => " (conflicts with base)",
                        _ => "",
                    };
                    format!("#{}{conflict}", m.pr.id.number)
                })
                .collect();
            let shown: Vec<String> = g.paths.iter().take(5).map(|p| clean(p)).collect();
            let more = g.paths.len().saturating_sub(shown.len());
            lines.push(format!(
                "{} → {}  {}  ·  {} {}: {}{}",
                clean(&g.repo),
                clean(&g.base),
                prs.join(", "),
                g.paths.len(),
                if g.paths.len() == 1 { "file" } else { "files" },
                shown.join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            ));
        }
        if !map.not_known.is_empty() {
            let cut = map
                .not_known
                .iter()
                .filter(|n| matches!(n.why, gic_core::overlap::Why::Cut { .. }))
                .count();
            lines.push(format!(
                "{} not known ({cut} with more than 100 files): they may overlap",
                count(map.not_known.len() as u64, "open PR", "open PRs")
            ));
        }
        for p in &map.problems {
            lines.push(format!("the last file read failed: {}", clean(p)));
        }
        let read = map.oldest_files_ms.map_or(String::new(), |at| {
            format!(" · files read {}", gic_core::time::ago(src.now_ms, at))
        });
        lines.push(format!(
            "{} · {} of {} {}{read} · from the cache · {}",
            count(map.groups.len() as u64, "group", "groups"),
            map.overlapping(),
            map.prs,
            if map.overlapping() == 1 {
                "open PRs overlaps"
            } else {
                "open PRs overlap"
            },
            src.account
        ));
        return Ok(lines.join("\n"));
    }
    let vis = src.cache.visibility().await?;
    let rows = agent::overlap_rows(&map, &vis);
    let end = agent::overlap_end(rows.len());
    Ok(render(
        out,
        agent::overlap_meta(&src.account, args.repo.as_deref(), &map, &vis),
        rows,
        end,
        None,
    ))
}

/// `gic ci` (NEX-403): the CI board from the cache, as the TUI's `:ci`
/// reads it: my PRs, my world's default branches, my merge queue.
pub async fn ci_board(out: OutputMode, src: &Source) -> Result<String> {
    let board = src
        .cache
        .ci_board(
            src.world.clone(),
            None,
            gic_core::session::LIST_LIMIT,
            src.now_ms,
        )
        .await?;
    let vis = src.cache.visibility().await?;
    // NEX-416: machine output fits an MCP result; people get every PR.
    let max_bytes = (out != OutputMode::Human).then_some(agent::BOARD_MAX_BYTES);
    let records = agent::ci_board_records(&src.account, &board, src.now_ms, &vis, max_bytes);
    if out != OutputMode::Human {
        return Ok(records_out(&records, out == OutputMode::Ndjson));
    }
    Ok(ci_board_human(
        &records,
        src.now_ms,
        &src.account,
        src.synced,
    ))
}

/// A check for people: `failing  name · workflow`.
fn check_human(c: &Value) -> String {
    let workflow = c["workflow"]
        .as_str()
        .map_or(String::new(), |w| format!(" · {w}"));
    let raw = match c["state"].as_str() {
        Some("unknown") => format!(
            " ({})",
            [&c["status"], &c["conclusion"]]
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join("/")
        ),
        _ => String::new(),
    };
    format!(
        "{}{raw}  {}{workflow}",
        c["state"].as_str().unwrap_or_default(),
        c["name"].as_str().unwrap_or_default()
    )
}

/// `gic ci` for people: one line per row, the checks under each PR.
/// `synced`: `--sync` ran, so another one now helps no more.
fn ci_board_human(records: &[Value], now_ms: i64, account: &str, synced: bool) -> String {
    let ago = |v: &Value| v.as_i64().map(|at| gic_core::time::ago(now_ms, at));
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let mut lines = Vec::new();
    for r in records {
        match r["type"].as_str() {
            Some("pr") => {
                // `running` and `waiting` only where a check run's own
                // status says so (#876).
                let state = match (r["ci"].as_str(), r["ci_runs"].as_str()) {
                    (Some("failure" | "error"), _) => "failing",
                    (Some("expected"), _) => "waiting",
                    (_, Some(runs @ ("running" | "waiting"))) => runs,
                    _ => "pending",
                };
                let read = match (&r["checks"], ago(&r["checks_at_ms"])) {
                    (Value::String(_), _) | (_, None) => {
                        "checks not read: run with --sync".to_owned()
                    }
                    _ if r["checks_stale"] == true => {
                        "checks are for an older commit: run with --sync".to_owned()
                    }
                    (_, Some(at)) => format!("checks read {at}"),
                };
                lines.push(format!(
                    "{}#{}  {}  [{state} · {read}]",
                    text(&r["repo"]),
                    r["number"],
                    text(&r["title"])
                ));
                for c in r["checks"].as_array().into_iter().flatten() {
                    lines.push(format!("    {}", check_human(c)));
                }
                // NEX-416: as the TUI's board says "and N more".
                if let Some(n) = r["checks_left_out"].as_u64().filter(|n| *n > 0) {
                    lines.push(format!(
                        "    and {n} more: gic ci {}#{}",
                        text(&r["repo"]),
                        r["number"]
                    ));
                }
            }
            Some("branch") => {
                let state = if r["state"] == "red" {
                    "red"
                } else {
                    "passed on retry"
                };
                let mut facts = Vec::new();
                let failed: Vec<String> = r["failed"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain(
                        r["failed_checks"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|c| &c["name"]),
                    )
                    .map(text)
                    .collect();
                if !failed.is_empty() {
                    facts.push(format!("failed: {}", failed.join(", ")));
                }
                if let Some(oid) = r["red_since"].as_str() {
                    let at =
                        ago(&r["red_since_ms"]).map_or(String::new(), |a| format!(", landed {a}"));
                    facts.push(format!("red since {}{at}", short_head(oid)));
                }
                facts.push(
                    ago(&r["synced_at_ms"])
                        .map_or("never synced".into(), |a| format!("synced {a}")),
                );
                let tip = text(&r["tip"]);
                lines.push(format!(
                    "{state}  {}  {} {}  [{}]",
                    text(&r["repo"]),
                    short_head(&tip),
                    text(&r["headline"]),
                    facts.join(" · ")
                ));
            }
            Some("queue") => lines.push(format!(
                "in merge queue  {}#{}  {}  [position {} · {}]",
                text(&r["repo"]),
                r["number"],
                text(&r["title"]),
                r["position"],
                text(&r["state"])
            )),
            _ => {}
        }
    }
    let meta = &records[0];
    let shown = |kind: &str| records.iter().filter(|r| r["type"] == kind).count();
    let red = records.iter().filter(|r| r["state"] == "red").count();
    // NEX-406: as `landed` says them; never a stale branch as fresh.
    let n = |k: &str| meta[k].as_u64().unwrap_or(0);
    let mut stale = String::new();
    if n("failing_repos") > 0 {
        let repos = count(n("failing_repos"), "repo", "repos");
        stale.push_str(&format!(" · {repos} failed to sync"));
    }
    if n("unsynced_repos") > 0 {
        let repos = count(n("unsynced_repos"), "repo", "repos");
        // What helps (#776), unless it ran just now.
        let next = if synced {
            ""
        } else {
            " (run again with --sync)"
        };
        stale.push_str(&format!(" · {repos} not synced yet{next}"));
    }
    lines.push(format!(
        "{} of {} open PRs of mine fail, run or wait ({} not known) · {red} of {} default branches red ({} not known){stale} · my PRs {} · branches {} · from the cache · {account}",
        shown("pr"),
        meta["mine_total"],
        meta["mine_unknown"],
        meta["branches"],
        meta["branches_unknown"],
        ago(&meta["mine_synced_at_ms"]).map_or("never synced".into(), |a| format!("synced {a}")),
        ago(&meta["landed_synced_at_ms"])
            .map_or("not all synced".into(), |a| format!("synced {a}")),
    ));
    lines.join("\n")
}

/// `gic ci <PR>` (NEX-403): the PR's stored checks, as the TUI's checks
/// view shows them. Without a stored detail: `not_found`, with the hint
/// to pass `--sync`.
pub async fn ci_checks(
    target: &gic_core::grammar::PrTarget,
    needs_look: bool,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let pr = agent::pr_for_status(&src.cache, target).await?;
    let Some(detail) = &pr.detail else {
        return Err(Error::Internal("the detail was not read".into()));
    };
    let vis = src.cache.visibility().await?;
    let mut records = agent::ci_checks_records(
        &src.account,
        &pr.summary,
        detail,
        needs_look,
        src.now_ms,
        &vis,
    );
    note_repo_from(&mut records[0], src.repo_from.as_deref());
    if out != OutputMode::Human {
        return Ok(records_out(&records, out == OutputMode::Ndjson));
    }
    let meta = &records[0];
    let mut lines = vec![format!(
        "{}  ci {}",
        meta["pr"].as_str().unwrap_or_default(),
        ci_words(meta)
    )];
    lines.extend(
        records
            .iter()
            .filter(|r| r["type"] == "check")
            .map(|c| format!("  {}", check_human(c))),
    );
    let mut notes = Vec::new();
    if meta["checks_stale"] == true {
        notes.push("for an older commit than the head: run with --sync".to_owned());
    }
    if meta["checks_complete"] == false {
        notes.push(format!("GitHub has {} checks", meta["checks_total"]));
    }
    if let Some(n) = meta["replaced"].as_u64().filter(|n| *n > 0) {
        notes.push(count(
            n,
            "replaced run not counted",
            "replaced runs not counted",
        ));
    }
    if let Some(n) = meta["waiting"].as_u64().filter(|n| *n > 0) {
        notes.push(count(
            n,
            "workflow waits for approval",
            "workflows wait for approval",
        ));
    }
    if needs_look {
        let c = &meta["counts"];
        // NEX-416: per state, `counts` less the printed checks: the
        // checks that need a look past the running cap or the byte budget,
        // then every passing and skipped one.
        let printed = |state: &str| {
            records
                .iter()
                .filter(|r| r["type"] == "check" && r["state"] == state)
                .count() as u64
        };
        let others = [
            "failing",
            "running",
            "waiting",
            "pending",
            "unknown",
            "cancelled",
            "passing",
            "skipped",
        ]
        .iter()
        .filter_map(|k| {
            c[*k]
                .as_u64()
                .map(|n| n.saturating_sub(printed(k)))
                .filter(|n| *n > 0)
                .map(|n| format!("{n} {k}"))
        })
        .collect::<Vec<_>>();
        if !others.is_empty() {
            notes.push(format!("not listed: {}", others.join(", ")));
        }
    }
    let read = meta["checks_at_ms"]
        .as_i64()
        .map_or(String::new(), |at| gic_core::time::ago(src.now_ms, at));
    notes.push(format!("read {read}"));
    lines.push(format!(
        "{} checks · {} · from the cache · {}",
        records.len() - 2,
        notes.join(" · "),
        src.account
    ));
    Ok(lines.join("\n"))
}

/// `gic ci failures` (NEX-81): the records, or per failed check its
/// annotations and log lines in human output.
pub fn failures(
    report: &agent::FailuresReport,
    out: OutputMode,
    (account, repo_from): (&str, Option<&str>),
    now_ms: i64,
    vis: &Visibility,
) -> String {
    let mut records = agent::failures_records(account, report, now_ms, vis);
    note_repo_from(&mut records[0], repo_from);
    match out {
        OutputMode::Ndjson => records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
        OutputMode::Json => serde_json::json!({
            "meta": records[0],
            "items": records[1..records.len() - 1],
            "end": records[records.len() - 1],
        })
        .to_string(),
        OutputMode::Human => {
            let mut lines = Vec::new();
            for job in records.iter().filter(|r| r["type"] == "job") {
                let s = |k: &str| job[k].as_str().unwrap_or_default().to_owned();
                let workflow = job["workflow"]
                    .as_str()
                    .map_or(String::new(), |w| format!(" ({w})"));
                lines.push(format!("✗ {}{workflow} · {}", s("check"), s("conclusion")));
                for a in records
                    .iter()
                    .filter(|r| r["type"] == "annotation" && r["check"] == job["check"])
                {
                    lines.push(format!(
                        "  {}:{} {}: {}",
                        a["path"].as_str().unwrap_or_default(),
                        a["line"],
                        a["level"].as_str().unwrap_or_default(),
                        a["message"].as_str().unwrap_or_default()
                    ));
                }
                match job["log"].as_str() {
                    Some("none") => lines.push(format!("  no log here: {}", s("url"))),
                    Some("not_read") => lines.push("  log not read: over 10 failed jobs".into()),
                    Some("failed") => lines.push(format!(
                        "  log not read: {}",
                        job["log_error"]["message"].as_str().unwrap_or_default()
                    )),
                    _ => {}
                }
                let windows = job["windows"].as_array().cloned().unwrap_or_default();
                for w in windows
                    .iter()
                    .chain(job["tail"].as_object().map(|_| &job["tail"]))
                {
                    lines.push(format!("  lines {}-{}:", w["from_line"], w["to_line"]));
                    for l in w["text"].as_str().unwrap_or_default().lines() {
                        lines.push(format!("    {l}"));
                    }
                }
            }
            let end = &records[records.len() - 1];
            lines.push(format!(
                "{} failed checks on {}{} · {} of {} bytes{} · {account}",
                end["jobs"],
                report.pr_ref,
                if records[0]["checks_complete"] == false {
                    " · not every check was read"
                } else {
                    ""
                },
                end["bytes"],
                report.max_bytes,
                if end["truncated"] == true {
                    " · truncated"
                } else {
                    ""
                }
            ));
            lines.join("\n")
        }
    }
}

/// `gic ci rerun` (NEX-31, ADR 0024): the records, or a line per run in
/// human output. A dry run ends with how to send.
/// A review write's records (NEX-45): `meta`, one `write`, `end`.
pub fn write(
    report: &gic_core::writes::Report,
    out: OutputMode,
    (account, repo_from): (&str, Option<&str>),
    now_ms: i64,
    vis: &Visibility,
) -> String {
    let mut records = agent::write_records(account, report, now_ms, vis);
    note_repo_from(&mut records[0], repo_from);
    match out {
        OutputMode::Ndjson => records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
        OutputMode::Json => serde_json::json!({
            "meta": records[0],
            "items": records[1..records.len() - 1],
            "end": records[records.len() - 1],
        })
        .to_string(),
        OutputMode::Human => {
            use gic_core::writes::Outcome;
            let clean = gic_core::text::clean;
            let mut lines: Vec<String> = report.lines.iter().map(|l| clean(l)).collect();
            if let Some(body) = &report.body {
                lines.push(format!("text: {} characters", body.chars().count()));
            }
            lines.push(match &report.outcome {
                None => format!("nothing was sent; to send it: --confirm {}", report.plan_id),
                Some(Outcome::Sent) => "sent".into(),
                Some(Outcome::Unknown(m)) => format!("unknown: {}", clean(m)),
            });
            lines.join("\n")
        }
    }
}

pub fn rerun(
    report: &agent::RerunReport,
    out: OutputMode,
    (account, repo_from): (&str, Option<&str>),
    now_ms: i64,
    vis: &Visibility,
) -> String {
    let mut records = agent::rerun_records(account, report, now_ms, vis);
    note_repo_from(&mut records[0], repo_from);
    match out {
        OutputMode::Ndjson => records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
        OutputMode::Json => serde_json::json!({
            "meta": records[0],
            "items": records[1..records.len() - 1],
            "end": records[records.len() - 1],
        })
        .to_string(),
        OutputMode::Human => {
            use gic_core::rerun::RerunOutcome as O;
            let clean = gic_core::text::clean;
            let mut lines: Vec<String> = report
                .runs
                .iter()
                .map(|(plan, outcome)| {
                    let what = format!(
                        "{} · run {} · attempt {} · jobs: {}",
                        clean(&plan.run.name),
                        plan.run.id,
                        plan.run.attempt,
                        plan.failed
                            .iter()
                            .map(|j| clean(j))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    let said = match outcome {
                        None => "would re-run".to_owned(),
                        Some(O::Started { attempt }) => {
                            format!("re-run started (attempt {attempt})")
                        }
                        Some(O::Accepted) => {
                            "re-run accepted; GitHub does not show the new attempt yet".to_owned()
                        }
                        Some(O::Unknown(m)) => format!(
                            "unknown: {}; check the run on GitHub before you try again",
                            clean(m)
                        ),
                        Some(O::Failed(m)) => format!("failed: {}", clean(m)),
                        Some(O::NotSent(m)) => format!("not sent: {}", clean(m)),
                    };
                    format!("{what}\n  {said}")
                })
                .collect();
            if report.runs.is_empty() {
                lines.push(format!(
                    "{}: no failed run on commit {} to re-run",
                    report.pr_ref,
                    report.head.chars().take(12).collect::<String>()
                ));
            } else if !report.confirm {
                lines.extend(report.sent_before.map(|b| b.line(now_ms)));
                lines.push(format!(
                    "nothing was sent; to send these re-runs: --confirm {}",
                    report.plan_id
                ));
            }
            lines.push(format!("as {account}"));
            lines.join("\n")
        }
    }
}

/// The line `gic sync` prints on a terminal's stderr before each step
/// (NEX-224): a sync can take a minute. The title is config text.
pub fn sync_step(step: &gic_core::agent::SyncStep<'_>) -> String {
    use gic_core::agent::SyncStep as S;
    match step {
        S::Section { at, of, title } => format!(
            "reading section {at} of {of} from GitHub: {}",
            gic_core::text::clean(title)
        ),
        S::Queue => "reading what waits on me from GitHub: the queue of `gic next`".into(),
        S::World => "reading my world from GitHub: the events and landings of its repos".into(),
        S::Resync { repo: None } => "reading the history of my world again".into(),
        S::Resync { repo: Some(r) } => {
            format!("reading the history of {} again", gic_core::text::clean(r))
        }
    }
}

/// `gic sync` (NEX-92): the records, or a line per section and one for my
/// world in human output.
pub fn sync(
    report: &agent::SyncReport,
    out: OutputMode,
    account: &str,
    now_ms: i64,
    vis: &Visibility,
) -> String {
    let records = agent::sync_records(account, report, now_ms, vis);
    match out {
        OutputMode::Ndjson => records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
        OutputMode::Json => serde_json::json!({
            "meta": records[0],
            "items": records[1..records.len() - 1],
            "end": records[records.len() - 1],
        })
        .to_string(),
        OutputMode::Human => {
            let failed = |f: &agent::Failed| {
                format!(
                    "failed ({}): {}",
                    f.code.as_str(),
                    gic_core::text::clean(&f.message)
                )
            };
            // The titles are config text, which an import can bring
            // from another file (#673).
            let title = |s: &agent::SectionSynced| gic_core::text::clean(&s.title);
            let mut lines: Vec<String> = report
                .sections
                .iter()
                .map(|s| match &s.result {
                    Ok((complete, total)) => format!(
                        "{}: {total} PRs{}{}",
                        title(s),
                        if *complete {
                            ""
                        } else {
                            ", not complete (the list moved while read)"
                        },
                        // NEX-143: the list synced; a read after it stopped.
                        match &s.stopped {
                            Some(f) => format!(" · then {}", failed(f)),
                            None => String::new(),
                        }
                    ),
                    Err(f) => match &s.stopped {
                        Some(stop) => format!("{}: {} · {}", title(s), failed(stop), failed(f)),
                        None => format!("{}: {}", title(s), failed(f)),
                    },
                })
                .collect();
            lines.push(match &report.queue {
                Ok(()) => "what waits on me: read, see `gic next`".into(),
                Err(f) => format!("what waits on me: {}", failed(f)),
            });
            lines.push(match &report.world {
                Ok(w) => {
                    let mut line = format!(
                        "my world: {}, {} new events, {} landed",
                        count(w.repos as u64, "repo", "repos"),
                        w.new_events,
                        w.landed
                    );
                    if !w.failed.is_empty() {
                        let failed = count(w.failed.len() as u64, "repo", "repos");
                        line.push_str(&format!(" · {failed} failed to sync"));
                    }
                    if w.history_left > 0 {
                        let left = count(w.history_left as u64, "repo", "repos");
                        line.push_str(&format!(" · the next sync reads older events of {left}"));
                    }
                    if let Some(problem) = w.config_problem() {
                        line.push_str(&format!(" · {}", gic_core::text::clean(&problem)));
                    }
                    line
                }
                Err(f) => format!("my world: {}", failed(f)),
            });
            for r in &report.resync {
                let repo = gic_core::text::clean(&r.repo);
                lines.push(match &r.result {
                    Ok((events, landed)) => {
                        format!("resync {repo}: {events} events, {landed} landed")
                    }
                    Err(f) => format!("resync {repo}: {}", failed(f)),
                });
            }
            lines.push(format!(
                "{} · {}",
                if report.first_failure().is_none() {
                    "synced"
                } else {
                    "synced with failures"
                },
                account
            ));
            lines.join("\n")
        }
    }
}

/// A body's `code_hidden_chars` in words (NEX-243): the cleaned text
/// shows the code without them.
fn code_hidden_words(n: u64) -> String {
    let what = if n == 1 { "character" } else { "characters" };
    format!("{n} hidden {what} left out of its code")
}

/// `repo_scope` for a feed that covers `covered` repos. It says so when
/// `--repo` names the repo by a name it had before.
async fn asked_scope(
    repo: Option<&str>,
    covered: u64,
    src: &Source,
) -> Result<(agent::RepoScope, Option<String>)> {
    let (mut scope, mut note) = repo_scope(
        repo,
        covered,
        &src.config_repos,
        &src.config_not_found,
        &src.config_file,
        src.now_ms,
        src.synced,
    );
    if let Some(asked) = repo.filter(|_| covered > 0)
        && let Some(r) = src.cache.named_repo(asked.to_owned()).await?
        && r.renamed(asked)
    {
        let now = gic_core::text::clean(&r.full_name);
        note = Some(format!("{asked} is now {now}: use its new name"));
        scope.hint.clone_from(&note);
    }
    Ok((scope, note))
}

/// With `--repo` (NEX-224): whether the repo is in my world, whether gic
/// reads it and why not (`meta`'s `repo_in_world`, `repo_status`,
/// `repo_hint`), and, when the feed covers none of my world's repos
/// (`covered`), the one line that says why. The feed's own gaps say
/// nothing true then. The rule is the TUI's (`RepoAsked::of`, NEX-362):
/// a repo of `[changes] repos` (any case) is in my world before its
/// first sync, and also when GitHub did not find it (`not_found`, stored
/// with the time of the lookup; NEX-312).
fn repo_scope(
    repo: Option<&str>,
    covered: u64,
    config_repos: &[String],
    not_found: &[(String, i64)],
    config: &std::path::Path,
    now_ms: i64,
    synced: bool,
) -> (agent::RepoScope, Option<String>) {
    use events::RepoAsked;
    let Some(repo) = repo else {
        return (agent::RepoScope::default(), None);
    };
    let status = RepoAsked::of(Some(repo), covered, config_repos, not_found);
    let path = config.display();
    let mut gone_at = None;
    let note = match status {
        RepoAsked::Read => None,
        RepoAsked::NotFound => {
            let at = not_found
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(repo))
                .map(|&(_, at)| at);
            gone_at = at;
            Some(format!(
                "{repo} is in [changes] repos, but GitHub did not find it{} (a wrong name, or a \
                 repo this token cannot see): check the name in {path}, then run again with \
                 --sync",
                at.map(|at| format!(" {}", gic_core::time::ago(now_ms, at)))
                    .unwrap_or_default()
            ))
        }
        // `--sync` looked it up, and that failed.
        RepoAsked::Queued if synced => Some(format!(
            "{repo} is in [changes] repos but has not synced yet: its lookup failed, and the log \
             says why"
        )),
        RepoAsked::Queued => Some(format!(
            "{repo} is in [changes] repos but has not synced yet: run again with --sync"
        )),
        RepoAsked::NotRead => Some(format!(
            "{repo} is not in your repos: gic reads the repos of the PRs in your sections \
             and in `gic next`'s searches, and the repos in [changes] repos. To add it, put \
             it in [changes] repos in {path}, then run again with --sync"
        )),
    };
    let scope = agent::RepoScope {
        in_world: Some(status != RepoAsked::NotRead),
        not_found_at_ms: gone_at,
        status: Some(status),
        hint: note.clone(),
    };
    (scope, note)
}

/// What makes a feed less than whole, in the words of the TUI's feeds
/// (NEX-110): one line, or `None`. The JSON `meta` carries the same facts.
/// `since_ms`: the start of the window, if the feed has one. `synced`:
/// `--sync` ran, so another one now helps no more.
fn gaps(meta: &Value, since_ms: Option<i64>, synced: bool) -> Option<String> {
    let n = |k: &str| meta[k].as_u64().unwrap_or(0);
    let mut notes = Vec::new();
    if n("failing_repos") > 0 {
        let repos = count(n("failing_repos"), "repo", "repos");
        notes.push(format!("{repos} failed to sync"));
    }
    if n("releases_failing_repos") > 0 {
        let repos = count(n("releases_failing_repos"), "repo", "repos");
        notes.push(format!("releases of {repos} failed to sync"));
    }
    if n("unsynced_repos") > 0 {
        let repos = count(n("unsynced_repos"), "repo", "repos");
        let next = if synced {
            ""
        } else {
            " (run again with --sync)"
        };
        notes.push(format!("{repos} not synced yet{next}"));
    }
    let now = meta["read_at_ms"].as_i64().unwrap_or_default();
    match (meta["complete_since_ms"].as_i64(), since_ms) {
        (Some(from), Some(since)) if from > since => notes.push(format!(
            "complete only from {}",
            gic_core::time::ago(now, from)
        )),
        // Of a landed feed; while no repo was read, the count above says it.
        (None, Some(_)) if meta["command"] == "landed" && n("repos") > 0 => {
            notes.push("history not complete yet".into());
        }
        _ => {}
    }
    if n("landings_pending") > 0 {
        let landings = count(n("landings_pending"), "landing", "landings");
        notes.push(format!("{landings} not read yet"));
    }
    if n("landings_unreached") > 0 {
        let landings = count(n("landings_unreached"), "landing", "landings");
        notes.push(format!("{landings} too deep in the history"));
    }
    (!notes.is_empty()).then(|| notes.join(" · "))
}

/// NDJSON: one record per line. JSON: one object. Human: one line per
/// row, then what is missing (`gaps`), then how far to trust it.
fn render(
    out: OutputMode,
    meta: Value,
    rows: Vec<Value>,
    end: Value,
    gaps: Option<String>,
) -> String {
    match out {
        OutputMode::Ndjson => std::iter::once(&meta)
            .chain(&rows)
            .chain(std::iter::once(&end))
            .map(|r| r.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
        OutputMode::Json => {
            serde_json::json!({ "meta": meta, "items": rows, "end": end }).to_string()
        }
        OutputMode::Human => {
            let now = meta["read_at_ms"].as_i64().unwrap_or_default();
            let mut lines: Vec<String> = rows.iter().map(|r| human(r, now)).collect();
            lines.extend(gaps);
            // A --repo the feed does not cover has no sync to tell
            // (NEX-224).
            let none = |k: &str| meta[k].as_u64() == Some(0);
            let uncovered =
                !meta["repo_in_world"].is_null() && none("repos") && none("unsynced_repos");
            let synced = match meta["synced_at_ms"].as_i64() {
                _ if uncovered => String::new(),
                // Said over it, with how to sync them (#776).
                None if !none("unsynced_repos") => String::new(),
                Some(at) => format!(" · synced {}", gic_core::time::ago(now, at)),
                None => " · not all repos synced yet".to_owned(),
            };
            // Say what the count counts: `landed` also prints a `tip`
            // line per repo, which the count leaves out (NEX-224).
            let (one, many) = match meta["command"].as_str() {
                Some("activity") => ("event", "events"),
                Some("landed") => ("landed commit", "landed commits"),
                _ => ("row", "rows"),
            };
            let n = |v: &Value| v.as_u64().unwrap_or_default();
            lines.push(format!(
                "{} · {}{synced} · {}",
                count(n(&end["count"]), one, many),
                count(n(&meta["repos"]), "repo", "repos"),
                meta["account"].as_str().unwrap_or_default()
            ));
            // The cursor is for paging: only when more rows match.
            if let (Some(true), Some(next)) = (end["more"].as_bool(), end["next"].as_str()) {
                lines.push(format!("more {many}: --after {next}"));
            }
            lines.join("\n")
        }
    }
}

/// `1 repo`, `2 repos`.
fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// One row as a line of text. Values are cleaned already. An event's
/// time is its age at `now_ms`, as the CLI says other host times; its
/// kind is the `--type` word and its ref the branch name (NEX-224).
fn human(r: &Value, now_ms: i64) -> String {
    let s = |k: &str| match &r[k] {
        Value::String(v) => v.clone(),
        Value::Null => "-".into(),
        other => other.to_string(),
    };
    let short = |k: &str| s(k).chars().take(7).collect::<String>();
    match r["type"].as_str() {
        Some("event") => {
            let at = r["at_ms"]
                .as_i64()
                .map_or_else(|| s("at"), |at| gic_core::time::ago(now_ms, at));
            let kind = s("kind");
            let kind = gic_core::filter::event_kind(&kind).map_or(kind.clone(), str::to_owned);
            let git_ref = s("ref");
            let mut line = format!(
                "{at}  {}  {kind}  {}  {}",
                s("repo"),
                gic_core::filter::short_ref(&git_ref),
                r["actor"].as_str().unwrap_or(UNKNOWN_AUTHOR)
            );
            // Its PR and commit count, when known (NEX-162).
            if let Some(n) = r["pr"].as_u64() {
                line.push_str(&format!("  #{n}"));
            }
            if let Some(n) = r["commits"].as_u64() {
                line.push_str(&format!("  {}", count(n, "commit", "commits")));
            }
            line
        }
        Some("landed") => {
            // Its placement (#662), as Landed's RELEASE column says it.
            let release = match (r["ship"].as_str(), &r["release"]) {
                (Some("unknown"), _) if r["reverted_by"]["oid"].is_string() => "? reverted".into(),
                (Some(w @ ("reverted" | "unknown")), _) => w.to_owned(),
                (_, Value::Object(_)) => release_words(r),
                (_, other) => other.as_str().unwrap_or_default().to_owned(),
            };
            // The PR's title when known, not the merge commit's
            // headline; "no PR" for a change that skipped review (NEX-162).
            let text = match &r["pr_title"] {
                Value::String(t) if r["position"].as_u64() == Some(0) => t.clone(),
                _ => s("headline"),
            };
            let pr = match r["pr"].as_u64() {
                _ if r["no_pr"].as_bool() == Some(true) => "no PR".to_owned(),
                Some(n) => format!("#{n}"),
                None => s("pr"),
            };
            let mut line = format!(
                "{}  {}  {}  {}  {}  {}",
                s("repo"),
                short("oid"),
                pr,
                s("ci"),
                release,
                text
            );
            // Reverted after that release, as its tag (#662).
            if r["ship"] == "released" && r["reverted_by"]["oid"].is_string() {
                line.push_str("  reverted");
            }
            // Mapped since the TUI's last look (NEX-380), as its tag.
            if r["new"] == true {
                line.push_str("  new");
            }
            line
        }
        Some("branch") => {
            let mut line = format!("{}  tip {}  {}", s("repo"), short("tip"), s("ci"));
            // What waits to ship (NEX-313); a repo with no releases says
            // nothing.
            match &r["unreleased"] {
                Value::Object(u) => {
                    line.push_str(&format!(
                        "  unreleased {} since {}",
                        u.get("commits").and_then(Value::as_u64).unwrap_or_default(),
                        u.get("since_tag")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                    ));
                    // The last read failed: a release since may be
                    // missing (review of #472).
                    if let (Some(true), Some(at)) = (
                        u.get("read_failed").and_then(Value::as_bool),
                        u.get("read_at_ms").and_then(Value::as_i64),
                    ) {
                        line.push_str(&format!(
                            " (releases read {})",
                            gic_core::time::ago(now_ms, at)
                        ));
                    }
                }
                Value::String(w) if w == "unknown" => line.push_str("  unreleased not known"),
                _ => {}
            }
            line
        }
        Some("release") => {
            let mut line = format!("{}  release {}", s("repo"), s("tag"));
            // The issues it fixed (#614), as the TUI's release head says
            // them; a whole list with none says nothing.
            match &r["fixes"] {
                Value::Array(refs) if !refs.is_empty() => {
                    let refs: Vec<&str> = refs.iter().filter_map(Value::as_str).collect();
                    line.push_str(&format!("  fixes {}", refs.join(" ")));
                    if r["fixes_whole"] != true {
                        line.push_str(", more not known");
                    }
                }
                Value::String(w) if w == "unknown" => line.push_str("  fixes not known"),
                _ => {}
            }
            line
        }
        _ => r.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_790_000_000_000;
    const HOUR: i64 = 3_600_000;

    /// #1067: with checks that were not read, "0 failed checks" is not the
    /// whole answer, and the line says so.
    #[test]
    fn failures_say_when_not_every_check_was_read() {
        use gic_proto::{Host, PrId, PrRef};
        let line = |checks_complete| {
            let report = agent::FailuresReport {
                author_login: None,
                author_association: None,
                pr_ref: PrRef {
                    host: Host::github_com(),
                    full_name: "o/r".into(),
                    number: 7,
                },
                pr_id: PrId {
                    host: Host::github_com(),
                    repo_db_id: 1,
                    number: 7,
                },
                head: None,
                checks_at_ms: Some(NOW),
                checks_complete,
                max_bytes: 1024,
                jobs: Vec::new(),
                bytes: 0,
                truncated: false,
                commits_read: false,
            };
            let who = ("me@github.com", None);
            failures(&report, OutputMode::Human, who, NOW, &Visibility::default())
        };
        let words = "0 failed checks on o/r#7 · not every check was read · 0 of 1024";
        assert!(line(false).starts_with(words), "{}", line(false));
        assert!(!line(true).contains("not every"), "{}", line(true));
    }

    /// NEX-372 (review of #619): a list GitHub cut stays cut after a
    /// sync, so a PR not known only for that is no reason to say "run
    /// with --sync"; words not read since the PR's update are.
    #[test]
    fn a_cut_list_is_no_reason_to_sync() {
        let cut = gic_core::next::Unknown {
            asks_not_known: 2,
            asks_cut: 2,
            prs: 2,
            ..Default::default()
        };
        assert!(!sync_helps(&cut, 0, 0, 0));
        let unread = gic_core::next::Unknown {
            asks_cut: 1,
            ..cut.clone()
        };
        assert!(sync_helps(&unread, 0, 0, 0));
    }

    /// A commit ID comes from the host as text: one that is no hash is
    /// cut on a character, never inside it.
    #[test]
    fn a_commit_id_is_cut_on_a_character() {
        let r = serde_json::json!({"reverted_by": {"oid": "aaaaaa\u{e9}0"}});
        assert_eq!(reverted_by(&r).as_deref(), Some("reverted by aaaaaa\u{e9}"));
    }

    /// NEX-224: one line per step of `gic sync`, the title cleaned.
    #[test]
    fn sync_says_each_step() {
        use gic_core::agent::SyncStep as S;
        let lines: Vec<String> = [
            S::Section {
                at: 2,
                of: 4,
                title: "Needs my review\u{1b}[2J",
            },
            S::Queue,
            S::World,
            S::Resync { repo: None },
            S::Resync {
                repo: Some("cli/cli"),
            },
        ]
        .iter()
        .map(sync_step)
        .collect();
        assert_eq!(
            lines,
            [
                "reading section 2 of 4 from GitHub: Needs my review [2J",
                "reading what waits on me from GitHub: the queue of `gic next`",
                "reading my world from GitHub: the events and landings of its repos",
                "reading the history of my world again",
                "reading the history of cli/cli again",
            ]
        );
    }

    fn human(meta: Value, since_ms: Option<i64>) -> String {
        let end = serde_json::json!({ "type": "end", "count": 0 });
        render(
            OutputMode::Human,
            meta.clone(),
            vec![],
            end,
            gaps(&meta, since_ms, false),
        )
    }

    /// NEX-33: `xray pr` for people: each commit with its author, age,
    /// size and threads; a gone commit and unknown threads say so; the
    /// footer says how old the commits and threads are.
    #[test]
    fn xray_says_each_commit_and_what_is_not_known() {
        let meta = serde_json::json!({
            "pr": "o/r#8", "commits_total": 300, "commits_listed": 250,
            "commits_complete": false, "threads_stored": 3, "open_threads": 2,
            "threads_total": 5, "threads_complete": false, "commits_left": 248,
            "commits_read_at_ms": NOW - HOUR, "synced_at_ms": NOW - 2 * HOUR,
            "commits_current": false,
        });
        let rows = vec![
            serde_json::json!({ "type": "commit", "position": 1, "oid": "a".repeat(40),
                "headline": "Fix the lock", "author": "lena", "author_login": "lena",
                "author_name": "Lena",
                "authored_at_ms": NOW - 3 * HOUR, "committed_at_ms": NOW - HOUR,
                "additions": 4, "deletions": 5, "files": "unknown", "open_threads": 1,
                "thread_ids": ["PRRT_a"] }),
            serde_json::json!({ "type": "commit", "position": 2, "oid": "b".repeat(40),
                "headline": "Docs", "author": null, "author_login": null,
                "author_name": "Lena",
                "authored_at_ms": null, "committed_at_ms": NOW - HOUR,
                "additions": 1, "deletions": 0, "files": 1, "open_threads": 0,
                "thread_ids": [] }),
            serde_json::json!({ "type": "gone", "oid": "9".repeat(40), "open_threads": 0,
                "thread_ids": ["PRRT_g"] }),
            serde_json::json!({ "type": "not_known", "why": "not_read", "open_threads": 1,
                "thread_ids": ["PRRT_o"] }),
        ];
        let end = serde_json::json!({ "type": "end", "more": true, "next": "x1.2.cc" });
        assert_eq!(
            xray_human(&meta, &rows, &end, NOW, "me@github.com"),
            "o/r#8 · 300 commits (first 250) · 3 threads, 2 open (first 3 of 5)\n\
             \x20 1 aaaaaaa  Fix the lock  lena · 3h ago · +4 −5 · files unknown · 1 thread, 1 open\n\
             \x20 2 bbbbbbb  Docs  Lena · 1h ago · +1 −0 · 1 file\n\
             \x20   9999999  no longer in the PR · 1 thread, 0 open\n\
             \x20   commit not known (stored before gic read thread commits; --sync tells) · 1 thread, 1 open\n\
             248 more commits: --after x1.2.cc\n\
             commits read 1h ago · threads read 2h ago · the PR has a newer head or base: run with --sync · me@github.com"
        );
    }

    /// NEX-411: GitHub's `EXPECTED` is "waiting", as the TUI's CI board
    /// says: a required check that has not reported yet is expected too,
    /// not only a workflow that waits for approval.
    #[test]
    fn ci_says_waiting_for_an_expected_check() {
        let records = vec![
            serde_json::json!({ "type": "meta", "mine_total": 1, "mine_unknown": 0,
                "branches": 0, "branches_unknown": 0, "mine_synced_at_ms": NOW - HOUR,
                "landed_synced_at_ms": NOW - HOUR }),
            serde_json::json!({ "type": "pr", "repo": "o/r", "number": 8, "title": "Fix",
                "ci": "expected", "checks": [], "checks_at_ms": NOW - HOUR }),
        ];
        let out = ci_board_human(&records, NOW, "me@github.com", false);
        assert!(
            out.starts_with("o/r#8  Fix  [waiting · checks read 1h ago]"),
            "{out}"
        );
    }

    /// NEX-416: a PR with more checks than the board lists says how many
    /// more and where to see them, as the TUI's board says "and N more";
    /// before, the human board dropped them with no sign.
    #[test]
    fn ci_says_how_many_checks_it_left_out() {
        let check = |name: &str| {
            serde_json::json!({ "name": name, "workflow": "pull", "state": "failing",
                "status": "COMPLETED", "conclusion": "FAILURE" })
        };
        let records = vec![
            serde_json::json!({ "type": "meta", "mine_total": 2, "mine_unknown": 0,
                "branches": 0, "branches_unknown": 0, "mine_synced_at_ms": NOW - HOUR,
                "landed_synced_at_ms": NOW - HOUR }),
            serde_json::json!({ "type": "pr", "repo": "o/r", "number": 8, "title": "Fix",
                "ci": "failure", "checks": [check("test (1)"), check("test (2)")],
                "checks_left_out": 398, "checks_at_ms": NOW - HOUR }),
            serde_json::json!({ "type": "pr", "repo": "o/r", "number": 9, "title": "Docs",
                "ci": "failure", "checks": [check("lint")], "checks_left_out": 0,
                "checks_at_ms": NOW - HOUR }),
            serde_json::json!({ "type": "end", "count": 2 }),
        ];
        assert_eq!(
            ci_board_human(&records, NOW, "me@github.com", false),
            "o/r#8  Fix  [failing · checks read 1h ago]\n\
             \x20   failing  test (1) · pull\n\
             \x20   failing  test (2) · pull\n\
             \x20   and 398 more: gic ci o/r#8\n\
             o/r#9  Docs  [failing · checks read 1h ago]\n\
             \x20   failing  lint · pull\n\
             2 of 2 open PRs of mine fail, run or wait (0 not known) · 0 of 0 default branches red (0 not known) · my PRs synced 1h ago · branches synced 1h ago · from the cache · me@github.com"
        );
    }

    /// NEX-406: the board says which repos' syncs failed or never ran,
    /// in `landed`'s words: their branches are not fresh.
    #[test]
    fn ci_says_when_a_repo_failed_to_sync() {
        let records = vec![
            serde_json::json!({ "type": "meta", "mine_total": 0, "mine_unknown": 0,
                "branches": 3, "branches_unknown": 0, "mine_synced_at_ms": NOW - HOUR,
                "landed_synced_at_ms": NOW - HOUR, "failing_repos": 1, "unsynced_repos": 2 }),
            serde_json::json!({ "type": "end", "count": 0 }),
        ];
        assert_eq!(
            ci_board_human(&records, NOW, "me@github.com", false),
            "0 of 0 open PRs of mine fail, run or wait (0 not known) · 0 of 3 default branches red (0 not known) · 1 repo failed to sync · 2 repos not synced yet (run again with --sync) · my PRs synced 1h ago · branches synced 1h ago · from the cache · me@github.com"
        );
        // #776: after a `--sync` another one is not the answer.
        let after = ci_board_human(&records, NOW, "me@github.com", true);
        assert!(after.contains(" · 2 repos not synced yet · "), "{after}");
    }

    /// NEX-311: an author GitHub gave no account for reads `(unknown)`,
    /// as in the TUI; `ghost` is GitHub's real user for a deleted account.
    #[test]
    fn an_unknown_author_is_not_the_ghost_user() {
        let version = serde_json::json!({ "type": "version", "number": 2,
            "after": null, "how": "force_push", "head": "a".repeat(40), "headline": null,
            "pushed_at_ms": null, "pusher": null, "replaced": false,
            "commits": "listed", "listed_commits": 1, "ci": "unknown",
            "reviews": [
                { "author": "ghost", "state": "approved", "commit": null, "submitted_at_ms": NOW },
                { "author": null, "state": "changes_requested", "commit": null, "submitted_at_ms": NOW },
            ],
            "reviews_complete": true, "new_since_my_review": false, "my_review": false });
        let text = version_human(&version, NOW);
        assert!(
            text.ends_with("ghost approved, (unknown) changes requested"),
            "{text}"
        );
        let meta = serde_json::json!({ "path": "src", "path_kind": "folder", "branch": "main" });
        let rows = [
            serde_json::json!({ "type": "open_pr", "number": 7, "title": "Fix",
                "author": null, "ci": "success", "review": "approved" }),
            serde_json::json!({ "type": "merged_pr", "number": 6, "title": "Old",
                "author": null, "author_kind": "unknown", "merged_at_ms": NOW, "landed": false }),
        ];
        // #662: where a merged PR stands, in `:xray path`'s words.
        let by = serde_json::json!({ "oid": "f".repeat(40), "pr": 12 });
        let v1 = serde_json::json!({ "tag": "v1.0", "prerelease": false });
        // #973: a change in a prerelease and then in a stable release.
        let rc = serde_json::json!({ "tag": "v2.0.0-rc.1", "prerelease": true });
        for (only_pre, by, path, landed) in [
            (
                serde_json::json!(false),
                Value::Null,
                "pass · v2.0.0-rc.1 (pre-release), also in a stable release\n",
                "  v2.0.0-rc.1 (pre-release), also in a stable release  Old",
            ),
            (
                serde_json::json!(false),
                by.clone(),
                "· in v2.0.0-rc.1 (pre-release), also in a stable release · reverted by #12\n",
                "  v2.0.0-rc.1 (pre-release), also in a stable release  Old  reverted",
            ),
            // No stable release holds it yet, or gic does not know.
            (
                serde_json::json!(true),
                Value::Null,
                "pass · v2.0.0-rc.1 (pre-release)\n",
                "  v2.0.0-rc.1 (pre-release)  Old",
            ),
            (
                Value::Null,
                Value::Null,
                "pass · v2.0.0-rc.1 (pre-release)\n",
                "  v2.0.0-rc.1 (pre-release)  Old",
            ),
        ] {
            let mut row = serde_json::json!({ "type": "merged_pr", "number": 6, "title": "Old",
                "author": "ana", "author_kind": "user", "merged_at_ms": NOW, "landed": true,
                "ci_on_branch": "pass", "ship": "released", "ship_prerelease": only_pre,
                "release": rc, "reverted_by": by });
            let text = xray_path_human(&meta, std::slice::from_ref(&row), NOW) + "\n";
            assert!(text.contains(path), "{path:?}: {text}");
            row["type"] = "landed".into();
            row["headline"] = "Old".into();
            let text = super::human(&row, NOW);
            assert!(text.ends_with(landed), "{landed:?}: {text}");
        }
        for (ship, release, by, want) in [
            ("released", v1.clone(), Value::Null, "pass · v1.0\n"),
            (
                "released",
                v1.clone(),
                by.clone(),
                "· in v1.0 · reverted by #12\n",
            ),
            (
                "reverted",
                v1.clone(),
                by.clone(),
                "pass · reverted by #12\n",
            ),
            ("unknown", v1, by, "pass · ? reverted by #12\n"),
            (
                "unknown",
                "unknown".into(),
                Value::Null,
                "pass · ? release\n",
            ),
            (
                "unreleased",
                "unreleased".into(),
                Value::Null,
                "pass · not released\n",
            ),
            (
                "no_releases",
                "no_releases".into(),
                Value::Null,
                "pass · no releases\n",
            ),
        ] {
            let row = serde_json::json!({ "type": "merged_pr", "number": 6, "title": "Old",
                "author": "ana", "author_kind": "user", "merged_at_ms": NOW, "landed": true,
                "ci_on_branch": "pass", "ship": ship, "release": release, "reverted_by": by });
            let text = xray_path_human(&meta, &[row], NOW) + "\n";
            assert!(text.contains(want), "{want:?}: {text}");
        }
        // A folder's owners: each rule that can decide for a file in it.
        let rule = |line: u64, pattern: &str, owners: &[&str], every: bool| {
            serde_json::json!({ "line": line, "pattern": pattern, "owners": owners,
                "every_file": every })
        };
        let owners = |rules: Vec<Value>, total: u64| {
            let row = serde_json::json!({ "type": "owners", "verdict": "folder",
                "file": "CODEOWNERS", "rules": rules, "rules_total": total });
            xray_path_human(&meta, &[row], NOW)
        };
        let all = || rule(1, "*", &["@o/all"], true);
        let text = owners(vec![all(), rule(3, "*.go", &["@a", "@b"], false)], 9);
        let want = "  rules of CODEOWNERS for files here: the last match wins\n  line 1: * → \
                    @o/all\n  line 3: *.go → @a @b\n  and 7 more rules";
        assert!(text.contains(want), "{text}");
        let text = owners(vec![all()], 1);
        assert!(
            text.contains("one rule of CODEOWNERS decides every file here\n"),
            "{text}"
        );
        let text = owners(vec![rule(3, "gen/", &[], false)], 1);
        assert!(
            text.contains("a file that matches none has no owner\n"),
            "{text}"
        );
        assert!(text.contains("  line 3: gen/ → no owner"), "{text}");
        let text = owners(Vec::new(), 0);
        assert!(
            text.contains("no owner: no rule in CODEOWNERS matches a file here"),
            "{text}"
        );
        let text = xray_path_human(&meta, &rows, NOW);
        assert!(text.contains("#7 Fix · (unknown) · CI success"), "{text}");
        assert!(text.contains("#6 Old · (unknown) · merged"), "{text}");
        assert!(!text.contains("ghost"), "{text}");
    }

    /// NEX-311: `pr threads`, `pr show` and `activity` say `(unknown)`
    /// for an author GitHub gave no account for, as the TUI does; never
    /// "deleted account" (a deleted account is GitHub's `ghost` user) or
    /// `-`.
    #[test]
    fn pr_threads_show_and_activity_say_unknown_for_no_account() {
        let end = serde_json::json!({ "type": "end", "count": 1, "matched": 1, "more": false });
        let threads = [
            serde_json::json!({ "type": "meta" }),
            serde_json::json!({ "type": "thread", "path": "src/a.rs", "line": 3, "id": "T_1",
                "comments": [{ "author": null, "association": "NONE",
                    "created_at_ms": NOW - HOUR, "body": "Why?" }] }),
            end.clone(),
        ];
        let text = threads_human(&threads, "o/r#8", "me@github.com", NOW);
        assert!(text.contains("\n  (unknown) (NONE) · 1h ago"), "{text}");
        let show = [
            serde_json::json!({ "type": "meta", "reviews_total": 1, "comments_total": 1,
                "synced_at_ms": NOW }),
            serde_json::json!({ "type": "pr", "repo": "o/r", "number": 8, "title": "Fix",
                "state": "open", "author": null, "base": null, "updated_at_ms": NOW - HOUR }),
            serde_json::json!({ "type": "review", "author": null, "state": "APPROVED",
                "submitted_at_ms": NOW - HOUR, "body": "" }),
            serde_json::json!({ "type": "comment", "author": null,
                "created_at_ms": NOW - HOUR, "body": "Thanks" }),
            serde_json::json!({ "type": "end" }),
        ];
        let text = pr_show_human(&show, NOW, "me@github.com");
        assert!(
            text.contains("\nopen · (unknown) · updated 1h ago"),
            "{text}"
        );
        assert!(text.contains("── (unknown) · APPROVED · 1h ago"), "{text}");
        assert!(text.contains("── (unknown) · 1h ago"), "{text}");
        let event = serde_json::json!({ "type": "event", "at_ms": NOW - HOUR, "repo": "o/r",
            "kind": "push", "ref": "refs/heads/main", "actor": null });
        let line = super::human(&event, NOW);
        assert!(line.ends_with("  (unknown)"), "{line}");
    }

    /// NEX-318: a thread comment's age in `pr threads` says when GitHub
    /// sent it; with no such time (`null`), when it was written.
    #[test]
    fn pr_threads_age_a_comment_from_when_github_sent_it() {
        let threads = [
            serde_json::json!({ "type": "meta" }),
            serde_json::json!({ "type": "thread", "path": "src/a.rs", "line": 3, "id": "T_1",
                "comments": [
                    { "author": "lena", "association": "MEMBER", "created_at_ms": NOW - 2 * HOUR,
                      "published_at_ms": NOW - HOUR, "body": "Why?" },
                    { "author": "sam", "association": "MEMBER", "created_at_ms": NOW - 3 * HOUR,
                      "published_at_ms": null, "body": "Because." },
                ] }),
            serde_json::json!({ "type": "end", "count": 1, "matched": 1, "more": false }),
        ];
        let text = threads_human(&threads, "o/r#8", "me@github.com", NOW);
        assert!(text.contains("\n  lena (MEMBER) · 1h ago\n"), "{text}");
        assert!(text.contains("\n  sam (MEMBER) · 3h ago\n"), "{text}");
    }

    /// NEX-345: `xray compare` for people, as cli/cli#14356 v8..v9 reads
    /// (live, 2026-11-12): the range and how the versions relate, the
    /// PR's own change, the folded files with how to list them, and both
    /// whole heads to repeat the compare.
    #[test]
    fn xray_compare_says_the_range_and_what_folds() {
        let a = "fb27f6df842f12d5eb3441cc27d834313642bf92";
        let b = "d5fb2b8a50d82e0a0155d69b55b302624dfbf255";
        let meta = serde_json::json!({
            "pr": "cli/cli#14356", "account": "me@github.com",
            "a_head": a, "b_head": b, "a_version": 8, "b_version": 9,
            "how": "new_base", "rebase_only": false, "complete": true,
            "totals": { "additions": 0, "deletions": 0, "not_counted": 0,
                        "was": { "additions": 4, "deletions": 0 } },
            "no_totals": null, "pr_files": 1, "moved_files": 156, "base_files": 15,
            "files_left": 0, "compared_at_ms": NOW - 60_000,
        });
        let rows = [serde_json::json!({
            "group": "pr", "path": "AGENTS.md", "previous_path": null, "change": "M",
            "additions": null, "deletions": null,
            "own_now": { "additions": 0, "deletions": 0 },
            "own_was": { "additions": 4, "deletions": 0 }, "not_counted": null,
        })];
        let end = serde_json::json!({ "count": 1, "more": false, "next": null });
        assert_eq!(
            xray_compare_human(&meta, &rows, &end, NOW),
            format!(
                "cli/cli#14356 · v8 fb27f6d..v9 d5fb2b8 · new base · 1 file · +0 −0 (was +4 −0) \
                 the PR's own change\n  \
                 M AGENTS.md  +0 −0 (was +4 −0)\n\
                 156 files only moved with the new base · 15 files only the base changed: \
                 --all lists them\n\
                 compared 1m ago · heads {a} {b} · me@github.com"
            )
        );
    }

    /// NEX-233: versions for people: each before its commits; a replaced
    /// one says why; a group with no number says its push boundaries are
    /// not known.
    #[test]
    fn xray_says_each_version() {
        let meta = serde_json::json!({
            "pr": "o/r#8", "commits_total": 2, "commits_listed": 2,
            "commits_complete": true, "threads_stored": 0, "open_threads": 0,
            "threads_total": 0, "threads_complete": true, "commits_left": 0,
            "commits_read_at_ms": NOW - HOUR, "synced_at_ms": NOW - HOUR,
            "commits_current": true, "versions_read_at_ms": NOW - HOUR,
        });
        let version = |v: serde_json::Value| {
            let mut base = serde_json::json!({ "type": "version", "number": null,
                "after": null, "how": "not_known", "head": null, "headline": null,
                "pushed_at_ms": null, "pusher": null, "replaced": false,
                "commits": "listed", "listed_commits": 0, "ci": "unknown",
                "reviews": [], "reviews_complete": true,
                "new_since_my_review": false, "my_review": false });
            for (k, x) in v.as_object().unwrap() {
                base[k] = x.clone();
            }
            base
        };
        let commit = |p: u64, c: char| {
            serde_json::json!({ "type": "commit", "position": p,
            "oid": c.to_string().repeat(40), "headline": "Fix", "author": "lena",
            "author_name": "Lena", "authored_at_ms": NOW - HOUR, "committed_at_ms": NOW - HOUR,
            "additions": 1, "deletions": 0, "files": 1, "open_threads": 0, "thread_ids": [] })
        };
        let rows = vec![
            version(serde_json::json!({ "number": 1, "head": "9".repeat(40),
                "headline": "First try", "replaced": true, "commits": "not_listed",
                "ci": "pending" })),
            version(serde_json::json!({ "number": 2, "how": "force_push",
                "head": "a".repeat(40), "pusher": "lena", "pushed_at_ms": NOW - 2 * HOUR,
                "listed_commits": 1, "my_review": true,
                "reviews": [{ "author": "ann", "state": "approved", "commit": null,
                              "submitted_at_ms": NOW - HOUR }] })),
            commit(1, 'a'),
            version(serde_json::json!({ "after": 2, "head": "b".repeat(40),
                "listed_commits": 1, "ci": "success", "new_since_my_review": true })),
            commit(2, 'b'),
        ];
        let end = serde_json::json!({ "type": "end", "more": false, "next": null });
        assert_eq!(
            xray_human(&meta, &rows, &end, NOW, "me@github.com"),
            "o/r#8 · 2 commits · 0 threads, 0 open\n\
             v1 9999999  First try · replaced by a force push · commit CI pending (replaced)\n\
             v2 aaaaaaa  force push · lena · 2h ago · 1 commit · my review · no commit CI known · ann approved\n\
             \x20 1 aaaaaaa  Fix  lena · 1h ago · +1 −0 · 1 file\n\
             after v2 · 1 commit · push boundaries not known · new · commit CI success\n\
             \x20 2 bbbbbbb  Fix  lena · 1h ago · +1 −0 · 1 file\n\
             commits read 1h ago · threads read 1h ago · me@github.com"
        );
        let mut old = meta.clone();
        old["versions_read_at_ms"] = serde_json::Value::Null;
        let text = xray_human(&old, &rows[2..3], &end, NOW, "me@github.com");
        assert!(
            text.ends_with("versions not read: run with --sync · me@github.com"),
            "{text}"
        );
        // A group with no version before it never says "opened".
        let first = version(serde_json::json!({ "listed_commits": 2 }));
        let text = xray_human(&meta, &[first], &end, NOW, "me@github.com");
        assert_eq!(
            text.lines().nth(1),
            Some("2 commits · push boundaries not known · no commit CI known")
        );
    }

    /// NEX-224: a `--repo` the feed does not cover says why: outside my
    /// world (and how to add it), in `[changes] repos` but not synced yet,
    /// or not found by GitHub, with when gic looked (NEX-312: stored, so
    /// a run without `--sync` says it too). Never "history not complete
    /// yet" or "not all repos synced yet" for it.
    #[test]
    fn a_repo_the_feed_does_not_cover_says_why() {
        let config = std::path::Path::new("/home/u/.config/gic/config.toml");
        let listed = vec!["CLI/cli".to_owned()];
        let gone = vec![("cli/CLI".to_owned(), NOW - 2 * HOUR)];
        // The human text and `repo_in_world` for `--repo cli/cli`, when
        // the feed covers `covered` repos of my world.
        let text = |covered: u64, repos: &[String], not_found: &[(String, i64)]| {
            let (scope, note) = repo_scope(
                Some("cli/cli"),
                covered,
                repos,
                not_found,
                config,
                NOW,
                false,
            );
            let in_world = scope.in_world;
            let m = serde_json::json!({
                "command": "landed",
                "account": "speed@github.com",
                "read_at_ms": NOW,
                "repos": covered,
                "unsynced_repos": 0,
                "synced_at_ms": null,
                "complete_since_ms": null,
                "repo_in_world": in_world,
            });
            let end = serde_json::json!({ "type": "end", "count": 0 });
            let gaps = note.or_else(|| gaps(&m, Some(NOW - 24 * HOUR), false));
            (in_world, render(OutputMode::Human, m, vec![], end, gaps))
        };
        assert_eq!(
            text(0, &[], &[]),
            (
                Some(false),
                format!(
                    "cli/cli is not in your repos: gic reads the repos of the PRs in your \
                     sections and in `gic next`'s searches, and the repos in [changes] repos. \
                     To add it, put it in [changes] repos in {}, then run again with --sync\n\
                     0 landed commits · 0 repos · speed@github.com",
                    config.display()
                )
            )
        );
        // Listed in the config (any case), never synced: it is in my world.
        assert_eq!(
            text(0, &listed, &[]),
            (
                Some(true),
                "cli/cli is in [changes] repos but has not synced yet: run again with --sync\n\
                 0 landed commits · 0 repos · speed@github.com"
                    .to_owned()
            )
        );
        // A sync, this run's or an earlier one, did not find it.
        assert_eq!(
            text(0, &listed, &gone),
            (
                Some(true),
                format!(
                    "cli/cli is in [changes] repos, but GitHub did not find it 2h ago (a wrong \
                     name, or a repo this token cannot see): check the name in {}, then run \
                     again with --sync\n0 landed commits · 0 repos · speed@github.com",
                    config.display()
                )
            )
        );
        let (scope, note) = repo_scope(Some("cli/cli"), 0, &listed, &gone, config, NOW, false);
        assert_eq!(
            scope,
            agent::RepoScope {
                in_world: Some(true),
                not_found_at_ms: Some(NOW - 2 * HOUR),
                status: Some(events::RepoAsked::NotFound),
                hint: note,
            }
        );
        // A stored name the config no longer lists says nothing of it.
        let (scope, note) = repo_scope(Some("cli/cli"), 0, &[], &gone, config, NOW, false);
        assert_eq!(
            scope,
            agent::RepoScope {
                in_world: Some(false),
                not_found_at_ms: None,
                status: Some(events::RepoAsked::NotRead),
                hint: note,
            }
        );
        // Review of #795: after a `--sync` another one is not the answer.
        let (scope, note) = repo_scope(Some("cli/cli"), 0, &listed, &[], config, NOW, true);
        assert_eq!(scope.status, Some(events::RepoAsked::Queued));
        assert!(note.is_some_and(|n| n.contains("its lookup failed") && !n.contains("--sync")));
        let (scope, _) = repo_scope(Some("cli/cli"), 0, &[], &gone, config, NOW, false);
        // The JSON hint is the human line (NEX-362).
        assert!(
            scope
                .hint
                .is_some_and(|h| h.contains("put it in [changes] repos"))
        );
        // Covered: the feed's own gaps, as before.
        assert_eq!(
            text(1, &[], &[]),
            (
                Some(true),
                "history not complete yet\n0 landed commits · 1 repo · not all repos synced yet · \
                 speed@github.com"
                    .to_owned()
            )
        );
        assert_eq!(
            repo_scope(None, 0, &listed, &gone, config, NOW, false),
            (agent::RepoScope::default(), None)
        );
    }

    /// #776: `gic next` says how old its oldest search is; a search never
    /// synced has its own words, and no age then.
    #[test]
    fn next_says_how_old_its_searches_are() {
        let sync = |at: i64| {
            Some(gic_core::cache::SyncStatus {
                last_attempt_at_ms: at,
                last_synced_at_ms: Some(at),
                last_synced_end_ms: None,
                complete: Some(true),
                read_all: None,
                total: None,
                last_error: None,
                next_allowed_at_ms: None,
                hidden: None,
                waiting_error: None,
                asks_error: None,
                since_error: None,
                links_error: None,
            })
        };
        let of = |sources: [Option<gic_core::cache::SyncStatus>; 2], notes: &[String]| {
            let searches = sources.iter().map(Option::as_ref);
            next_footer("8 PRs wait", notes, searches, NOW, "me@github.com")
        };
        let (cache, me) = ("from the cache", "me@github.com");
        assert_eq!(
            of([sync(NOW - 1_000), sync(NOW)], &[]),
            format!("8 PRs wait on you · synced just now · {cache} · {me}")
        );
        assert_eq!(
            of([sync(NOW), sync(NOW - 2 * HOUR)], &["2 shown".into()]),
            format!("8 PRs wait on you · 2 shown · synced 2h ago · {cache} · {me}")
        );
        let failed = sync(NOW).map(|s| gic_core::cache::SyncStatus {
            last_synced_at_ms: None,
            ..s
        });
        for never in [None, failed] {
            assert_eq!(
                of([sync(NOW), never], &[]),
                format!("8 PRs wait on you · {cache} · {me}")
            );
        }
    }

    /// NEX-110: the human footer says what the JSON `meta` says about a
    /// partial feed, in the TUI's words; a whole feed gets no extra line.
    #[test]
    fn a_partial_feed_says_what_is_missing() {
        let meta = serde_json::json!({
            "command": "landed",
            "account": "speed@github.com",
            "read_at_ms": NOW,
            "repos": 4,
            "failing_repos": 1,
            "releases_failing_repos": 1,
            "unsynced_repos": 1,
            "synced_at_ms": null,
            "complete_since_ms": NOW - 3 * HOUR,
            "landings_pending": 2,
            "landings_unreached": 1,
        });
        assert_eq!(
            human(meta, Some(NOW - 24 * HOUR)),
            "1 repo failed to sync · releases of 1 repo failed to sync · 1 repo not synced yet (run \
             again with --sync) · complete only from 3h ago · 2 landings not read yet · 1 landing \
             too deep in the history\n\
             0 landed commits · 4 repos · speed@github.com"
        );

        // #776: before the first sync, once, with what to run.
        for (command, what) in [("landed", "landed commits"), ("activity", "events")] {
            let cold = serde_json::json!({
                "command": command,
                "account": "speed@github.com",
                "read_at_ms": NOW,
                "repos": 0,
                "unsynced_repos": 1,
                "synced_at_ms": null,
                "complete_since_ms": null,
            });
            assert_eq!(
                human(cold.clone(), Some(NOW - 24 * HOUR)),
                format!(
                    "1 repo not synced yet (run again with --sync)\n\
                     0 {what} · 0 repos · speed@github.com"
                )
            );
            // After a `--sync` another one now helps no more.
            assert_eq!(
                gaps(&cold, Some(NOW - 24 * HOUR), true).as_deref(),
                Some("1 repo not synced yet")
            );
        }

        let landed = serde_json::json!({
            "command": "landed",
            "account": "speed@github.com",
            "read_at_ms": NOW,
            "repos": 2,
            "failing_repos": 2,
            "unsynced_repos": 0,
            "synced_at_ms": NOW - HOUR,
            "complete_since_ms": null,
        });
        assert_eq!(
            human(landed, Some(NOW - 24 * HOUR)),
            "2 repos failed to sync · history not complete yet\n\
             0 landed commits · 2 repos · synced 1h ago · speed@github.com"
        );

        let whole = serde_json::json!({
            "command": "activity",
            "account": "speed@github.com",
            "read_at_ms": NOW,
            "repos": 2,
            "failing_repos": 0,
            "synced_at_ms": NOW - HOUR,
            "complete_since_ms": NOW - 48 * HOUR,
        });
        assert_eq!(
            human(whole.clone(), Some(NOW - 24 * HOUR)),
            "0 events · 2 repos · synced 1h ago · speed@github.com"
        );
        // A cursor has no window: nothing to be complete from.
        assert_eq!(
            human(whole, None),
            "0 events · 2 repos · synced 1h ago · speed@github.com"
        );
    }

    /// NEX-224: people read an age, the `--type` word, the branch name and
    /// whole words for counts; the footer names what it counts; the agent
    /// cursor shows only when more rows match.
    #[test]
    fn human_feeds_read_as_words() {
        let meta = |command: &str| {
            serde_json::json!({
                "command": command, "account": "me@github.com", "read_at_ms": NOW,
                "repos": 1, "unsynced_repos": 0, "synced_at_ms": NOW - HOUR,
            })
        };
        let event = serde_json::json!({
            "type": "event", "repo": "o/r", "kind": "pr_merge", "ref": "refs/heads/main",
            "actor": "lena", "at": "2026-11-08T12:00:00Z", "at_ms": NOW - 3 * HOUR,
            "pr": 5, "commits": 1,
        });
        let tag = serde_json::json!({
            "type": "event", "repo": "o/r", "kind": "force_push", "ref": "refs/tags/v1",
            "actor": null, "at": "2026-11-08T12:00:00Z", "at_ms": NOW - 30_000,
            "pr": null, "commits": null,
        });
        let end = |more: bool| serde_json::json!({ "type": "end", "count": 2, "more": more, "next": "v1.c.9" });
        let rows = vec![event, tag];
        assert_eq!(
            render(
                OutputMode::Human,
                meta("activity"),
                rows.clone(),
                end(false),
                None
            ),
            "3h ago  o/r  merge  main  lena  #5  1 commit\n\
             just now  o/r  force-push  v1  (unknown)\n\
             2 events · 1 repo · synced 1h ago · me@github.com"
        );
        assert!(
            render(OutputMode::Human, meta("activity"), rows, end(true), None)
                .ends_with("\nmore events: --after v1.c.9")
        );

        let landed = serde_json::json!({
            "type": "landed", "repo": "o/r", "oid": "a".repeat(40), "pr": 5, "no_pr": false,
            "ci": "pass", "release": "unreleased", "headline": "Fix", "position": 1,
            // NEX-380: mapped since the TUI's last look.
            "new": true,
        });
        let branch = serde_json::json!({
            "type": "branch", "repo": "o/r", "tip": "a".repeat(40), "ci": "pass",
            "unreleased": { "since_tag": "v2.62.0", "commits": 14 },
        });
        let stale = serde_json::json!({
            "type": "branch", "repo": "o/u", "tip": "d".repeat(40), "ci": "pass",
            "unreleased": { "since_tag": "v1.0", "commits": 2, "read_failed": true,
                            "read_at_ms": NOW - 2 * HOUR },
        });
        let unknown = serde_json::json!({
            "type": "branch", "repo": "o/s", "tip": "b".repeat(40), "ci": "fail",
            "unreleased": "unknown",
        });
        let none = serde_json::json!({
            "type": "branch", "repo": "o/t", "tip": "c".repeat(40), "ci": "pass",
            "unreleased": "no_releases",
        });
        // #614: the issues each release fixed.
        let release = |tag: &str, fixes: serde_json::Value, whole: bool| {
            serde_json::json!({ "type": "release", "repo": "o/r", "tag": tag,
                                "fixes": fixes, "fixes_whole": whole })
        };
        let end = serde_json::json!({ "type": "end", "count": 1, "more": false, "next": null });
        assert_eq!(
            render(
                OutputMode::Human,
                meta("landed"),
                vec![
                    landed,
                    branch,
                    unknown,
                    none,
                    stale,
                    release("v3", serde_json::json!(["o/r#12", "x/y#4"]), true),
                    release("v2", serde_json::json!(["o/r#7"]), false),
                    release("v1", serde_json::json!([]), true),
                    release("v0", serde_json::json!("unknown"), false),
                ],
                end,
                None
            ),
            "o/r  aaaaaaa  #5  pass  unreleased  Fix  new\n\
             o/r  tip aaaaaaa  pass  unreleased 14 since v2.62.0\n\
             o/s  tip bbbbbbb  fail  unreleased not known\n\
             o/t  tip ccccccc  pass\n\
             o/u  tip ddddddd  pass  unreleased 2 since v1.0 (releases read 2h ago)\n\
             o/r  release v3  fixes o/r#12 x/y#4\n\
             o/r  release v2  fixes o/r#7, more not known\n\
             o/r  release v1\n\
             o/r  release v0  fixes not known\n\
             1 landed commit · 1 repo · synced 1h ago · me@github.com"
        );
    }

    /// #673: a section title is config text, which an import can bring
    /// from another file: the terminal gets it cleaned, in every line
    /// that names it.
    #[test]
    fn sync_cleans_section_titles_for_a_terminal() {
        use gic_core::agent::{Failed, SectionSynced, SyncReport};
        let title = "Mine\u{1b}]8;;http://x\u{7}\u{0}\u{202e}evil\u{200b}";
        let failed = || Failed {
            code: gic_core::ErrorCode::Network,
            message: "cannot reach github.com".into(),
        };
        let section = |result, stopped| SectionSynced {
            key: "is:pr author:@me".into(),
            title: title.into(),
            result,
            stopped,
        };
        let report = SyncReport {
            sections: vec![
                section(Ok((true, 1)), None),
                section(Err(failed()), None),
                section(Err(failed()), Some(failed())),
            ],
            queue: Err(failed()),
            world: Err(failed()),
            resync: vec![],
        };
        let text = sync(
            &report,
            OutputMode::Human,
            "me@github.com",
            NOW,
            &Visibility::default(),
        );
        for bad in ['\u{1b}', '\u{7}', '\u{0}', '\u{202e}', '\u{200b}'] {
            assert!(!text.contains(bad), "U+{:04X} in {text:?}", u32::from(bad));
        }
        assert_eq!(text.matches("Mine").count(), 3, "{text}");
    }

    /// NEX-92: `gic sync` prints every section, my world and `end`; a
    /// failed part keeps the others and sets the exit status.
    #[test]
    fn sync_prints_each_part_and_the_first_failure_sets_the_status() {
        use gic_core::agent::{Failed, SectionSynced, SyncReport};
        use gic_core::events::WorldSync;
        let report = SyncReport {
            sections: vec![
                SectionSynced {
                    key: "is:pr is:open review-requested:@me".into(),
                    title: "Needs my review".into(),
                    result: Ok((true, 12)),
                    stopped: None,
                },
                SectionSynced {
                    key: "is:pr is:open author:@me".into(),
                    title: "My PRs".into(),
                    result: Err(Failed {
                        code: gic_core::ErrorCode::RateLimited,
                        message: "rate limited by github.com; retry in 60 s".into(),
                    }),
                    stopped: None,
                },
            ],
            queue: Ok(()),
            world: Ok(WorldSync {
                repos: 3,
                new_events: 5,
                landed: 2,
                failed: vec![(7, "HTTP 502".into())],
                unknown_config: vec![events::ConfigFailed {
                    name: "org/down".into(),
                    fault: events::ConfigFault::Passing,
                    why: "HTTP 502".into(),
                }],
                history_left: 2,
            }),
            resync: vec![
                gic_core::agent::RepoResynced {
                    repo: "cli/cli".into(),
                    result: Ok((1000, 249)),
                },
                gic_core::agent::RepoResynced {
                    repo: "org/app".into(),
                    result: Err(Failed {
                        code: gic_core::ErrorCode::Network,
                        message: "cannot reach github.com".into(),
                    }),
                },
            ],
        };
        let json: Value = serde_json::from_str(&sync(
            &report,
            OutputMode::Json,
            "me@github.com",
            NOW,
            &Visibility::default(),
        ))
        .unwrap();
        insta::assert_json_snapshot!(json);
        assert_eq!(
            sync(
                &report,
                OutputMode::Ndjson,
                "me@github.com",
                NOW,
                &Visibility::default()
            )
            .lines()
            .count(),
            8,
            "meta, two sections, queue, world, two resyncs, end"
        );
        assert_eq!(
            sync(
                &report,
                OutputMode::Human,
                "me@github.com",
                NOW,
                &Visibility::default()
            ),
            "Needs my review: 12 PRs\n\
             My PRs: failed (rate_limited): rate limited by github.com; retry in 60 s\n\
             what waits on me: read, see `gic next`\n\
             my world: 3 repos, 5 new events, 2 landed · 1 repo failed to sync · the \
             next sync reads older events of 2 repos · [changes] repos \
             not read, the next sync tries again: org/down (HTTP 502)\n\
             resync cli/cli: 1000 events, 249 landed\n\
             resync org/app: failed (network): cannot reach github.com\n\
             synced with failures · me@github.com"
        );
        assert_eq!(report.exit_status(), 5, "rate limited");
        let ok = SyncReport {
            sections: vec![report.sections[0].clone()],
            queue: Ok(()),
            world: Ok(WorldSync::default()),
            resync: vec![report.resync[0].clone()],
        };
        assert_eq!(ok.exit_status(), 0);
    }

    /// NEX-31: `ci rerun` prints each run with its jobs and what happened;
    /// a dry run ends with how to send. Golden output, human and JSON.
    #[test]
    fn rerun_prints_each_run_and_how_to_send() {
        use gic_core::rerun::{RerunOutcome, RerunPlan, RunInfo};
        use gic_proto::{Host, PrId, PrRef};
        let pr_ref = PrRef {
            host: Host::github_com(),
            full_name: "o/r".into(),
            number: 7,
        };
        let plan = |id: u64, name: &str, jobs: &[&str]| RerunPlan {
            pr: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            pr_ref: pr_ref.clone(),
            run: RunInfo {
                id,
                name: name.into(),
                attempt: 1,
                status: "completed".into(),
                conclusion: Some("failure".into()),
                head_sha: "a".repeat(40),
            },
            failed: jobs.iter().map(|j| (*j).to_owned()).collect(),
            pr_head: None,
        };
        let report = |confirm: bool, outcomes: [Option<RerunOutcome>; 2]| agent::RerunReport {
            pr_ref: pr_ref.clone(),
            pr_id: gic_proto::PrId {
                host: gic_proto::Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            head: "a".repeat(40),
            confirm,
            plan_id: "p1.aaaaaaaaaaaa.0123456789abcdef".into(),
            sent_before: None,
            runs: vec![
                (plan(11, "Lint", &["lint", "vet"]), outcomes[0].clone()),
                (plan(12, "Tests", &["test (linux)"]), outcomes[1].clone()),
            ],
            stopped: None,
        };
        let dry = rerun(
            &report(false, [None, None]),
            OutputMode::Human,
            ("me@github.com", None),
            5,
            &Visibility::default(),
        );
        insta::assert_snapshot!("rerun_dry_human", dry);
        let sent = report(
            true,
            [
                Some(RerunOutcome::Started { attempt: 2 }),
                Some(RerunOutcome::Failed(
                    "HTTP 403: Resource not accessible by integration".into(),
                )),
            ],
        );
        insta::assert_snapshot!(
            "rerun_sent_human",
            rerun(
                &sent,
                OutputMode::Human,
                ("me@github.com", None),
                5,
                &Visibility::default()
            )
        );
        let json: serde_json::Value = serde_json::from_str(&rerun(
            &sent,
            OutputMode::Json,
            ("me@github.com", None),
            5,
            &Visibility::default(),
        ))
        .unwrap();
        insta::assert_json_snapshot!("rerun_sent_json", json);
        assert_eq!(sent.exit_status(), 1);
    }
}
