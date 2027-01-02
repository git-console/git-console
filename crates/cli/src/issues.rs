//! `gic issue list|show|status` and the issue writes (NEX-425): records
//! from `gic_core::issue_records`, as JSON, NDJSON or lines for people.

use gic_core::Result;
use gic_core::issue_records as ir;
use gic_core::triage::Known;
use serde_json::Value;

use crate::feeds::{Source, records_out};
use crate::output::OutputMode;

fn text(v: &Value, k: &str) -> String {
    gic_core::text::clean(v[k].as_str().unwrap_or_default())
}

/// A field that can be a number or `"unknown"`, as words.
fn num(v: &Value) -> String {
    match v {
        Value::Number(n) => n.to_string(),
        Value::String(s) => gic_core::text::clean(s),
        _ => "?".into(),
    }
}

/// `fix` with its PR or its reason, as people read it.
fn fix_words(r: &Value) -> String {
    match (
        r["fix"].as_str(),
        r["fix_pr"].as_str(),
        r["fix_unknown"].as_str(),
    ) {
        (Some("no_linked_pr"), ..) => "no PR links it".into(),
        (Some("unknown"), _, Some(why)) => format!("fix not known ({})", why.replace('_', " ")),
        (Some(state), Some(pr), _) => format!("fix {} {state}", gic_core::text::clean(pr)),
        _ => "fix not known".into(),
    }
}

/// The repo of `ship_pr` when it is not the issue's own: a fix in
/// another repo ships in that repo's release.
fn ship_repo(r: &Value) -> Option<String> {
    let pr = r["ship_pr"].as_str()?;
    let repo = pr.rsplit_once('#')?.0;
    (!repo.eq_ignore_ascii_case(r["repo"].as_str()?)).then(|| gic_core::text::clean(repo))
}

/// The release with its repo when that is another, and " (pre-release)".
fn release_words(r: &Value) -> String {
    let repo = ship_repo(r).map_or(String::new(), |p| format!("{p} "));
    let pre = if r["prerelease"] == true {
        " (pre-release)"
    } else {
        ""
    };
    format!("{repo}{}{pre}", text(r, "release"))
}

/// The ship as the issues view's tag says it: only `in vX`, `not
/// released` and `reverted` (the row's tags); else nothing. A prerelease
/// says so in its words (#927).
fn ship_tag(r: &Value) -> Option<String> {
    match r["ship"].as_str()? {
        "released" | "prereleased" => Some(match crate::feeds::reverted_by(r) {
            Some(_) => format!("in {}, reverted", release_words(r)),
            None => format!("in {}", release_words(r)),
        }),
        "unreleased" => Some("not released".into()),
        "reverted" if r["state_reason"] != "not_planned" && r["state_reason"] != "duplicate" => {
            Some("reverted".into())
        }
        _ => None,
    }
}

/// The ship as the issues view's preview says it; `None` without a
/// linked PR.
fn ship_words(r: &Value) -> Option<String> {
    let in_repo = ship_repo(r).map_or(String::new(), |p| format!(" in {p}"));
    Some(match r["ship"].as_str()? {
        "no_fix" => return None,
        "not_merged" => "not merged".into(),
        "released" => {
            // A prerelease that is released: the repo publishes only
            // prereleases, and that is the end (review of #944).
            let only = match r["prerelease"] == true {
                true => " · this repo publishes only prereleases",
                false => "",
            };
            match crate::feeds::reverted_by(r) {
                Some(by) => format!("in {}{only} · {by}", release_words(r)),
                None => format!("in {}{only}", release_words(r)),
            }
        }
        // In a prerelease, no stable yet: on the way (#927). Reverted
        // before any stable release: the revert words decide.
        "prereleased" => match crate::feeds::reverted_by(r) {
            Some(by) => format!("in {} · {by}", release_words(r)),
            None => format!("in {} · no stable yet", release_words(r)),
        },
        "unreleased" => format!("merged{in_repo}, not released"),
        "no_releases" => match ship_repo(r) {
            Some(p) => format!("merged; {p} makes no releases"),
            None => "merged; the repo makes no releases".into(),
        },
        "reverted" => format!("merged{in_repo}, but its merge was reverted"),
        "merged_open" => format!("merged{in_repo}, but the issue is open"),
        "not_claimed" => {
            let standing = match r["state_reason"].as_str() {
                Some("duplicate") => "closed as a duplicate",
                _ => "closed as not planned",
            };
            let what = if r["release"].is_string() {
                format!("the linked PR is in {}", release_words(r))
            } else {
                format!("the linked PR merged{in_repo}, not released")
            };
            format!("{what}; the issue was {standing}")
        }
        _ => {
            let why = gic_core::issues::ShipUnknown::ALL
                .into_iter()
                .find(|w| r["ship_unknown"] == w.key())
                .map_or("no reason given", gic_core::issues::ShipUnknown::words);
            format!("not known ({why})")
        }
    })
}

/// `gic issue list`: the tab's stored rows.
pub async fn list(
    args: &gic_core::grammar::IssueListArgs,
    limit: Option<usize>,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let tab = ir::list_tab(args, &src.issue_tabs)?;
    let view = src.cache.issue_tab(tab.key.clone(), ir::LIST_MAX).await?;
    let synced = view.sync.as_ref().and_then(|s| s.last_synced_at_ms);
    if view.issues.is_empty() && synced.is_none() {
        let what = format!("the issue tab {}", gic_core::text::clean(&tab.title));
        return Err(crate::feeds::never_read(&what, view.sync.as_ref()));
    }
    let host = src.cache.account().host.clone();
    let vis = src.cache.visibility().await?;
    let repo = name_now(args.repo.as_deref(), src).await?;
    let records = ir::issue_list_records(
        &src.account,
        &tab,
        repo.as_deref(),
        &view,
        limit,
        src.now_ms,
        (&host, &vis),
    );
    if out != OutputMode::Human {
        return Ok(records_out(&records, out == OutputMode::Ndjson));
    }
    let meta = &records[0];
    let synced = meta["synced_at_ms"]
        .as_i64()
        .map_or("never synced".to_owned(), |at| {
            format!("synced {}", gic_core::time::ago(src.now_ms, at))
        });
    let mut lines = vec![format!(
        "{} · {} · {}",
        text(meta, "tab"),
        src.account,
        synced
    )];
    for r in &records[1..records.len() - 1] {
        let reason = r["state_reason"]
            .as_str()
            .map_or(String::new(), |w| format!(" ({})", w.replace('_', " ")));
        let tag = ship_tag(r).map_or(String::new(), |t| format!(" [{t}]"));
        lines.push(format!(
            "{}#{}  {}{}  {}  {}{tag}",
            text(r, "repo"),
            r["number"],
            text(r, "state"),
            reason,
            fix_words(r),
            text(r, "title")
        ));
    }
    if records.len() == 2 {
        lines.push("no issues stored for this tab; add --sync to read it".into());
    }
    Ok(lines.join("\n"))
}

/// One row of `issue triage` for people. A row whose state or last word
/// is not known says so first, with no wait (#645).
fn triage_line(r: &Value, now_ms: i64) -> String {
    let wait = match r["waiting_since_ms"].as_i64() {
        Some(at) => gic_core::time::ago(now_ms, at).replace(" ago", ""),
        None if r["wait_level"] == "unknown" => "?".into(),
        None => "-".into(),
    };
    let known = if r["state_unknown"] == "not_read_again" {
        Known::NotRead
    } else if r["state"] != "open" {
        Known::Left
    } else if r["facts_current"] == false {
        Known::Changed
    } else {
        Known::Current
    };
    let known = known.words().map(Value::from);
    let why: Vec<String> = known
        .iter()
        .chain(r["rules"].as_array().into_iter().flatten())
        .chain(r["tags"].as_array().into_iter().flatten())
        .filter_map(|v| {
            v.as_str()
                .map(|s| gic_core::text::clean(&s.replace('_', " ")))
        })
        .collect();
    format!(
        "  {wait:>4}  {}#{}  {}  ({})",
        text(r, "repo"),
        r["number"],
        text(r, "title"),
        why.join(" · ")
    )
}

/// The name that the rows of `--repo` hold: its name now, also when it was
/// asked for by an old one.
async fn name_now(asked: Option<&str>, src: &Source) -> Result<Option<String>> {
    let Some(asked) = asked else {
        return Ok(None);
    };
    let known = src.cache.named_repo(asked.to_owned()).await?;
    Ok(Some(
        known.map_or_else(|| asked.to_owned(), |r| r.full_name),
    ))
}

/// `gic issue triage`: the triage queue as stored (NEX-424).
pub async fn triage(
    args: &gic_core::grammar::IssueTriageArgs,
    limit: Option<usize>,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let (repos, unknown) =
        gic_core::triage::shown_repos(&src.cache, &src.triage, src.now_ms).await?;
    let q = src
        .cache
        .triage_queue(gic_core::cache::QueueAsk {
            repos,
            unknown,
            config: src.triage.clone(),
            viewer: Some(src.cache.login().to_owned()),
            now_ms: src.now_ms,
        })
        .await?;
    let host = src.cache.account().host.clone();
    let vis = src.cache.visibility().await?;
    let records = ir::triage_records(
        &src.account,
        &q,
        args.repo.as_deref(),
        limit,
        src.now_ms,
        (&host, &vis),
        &src.triage,
    );
    // With `--repo`, `meta.repo_status` says what is known; after a try that
    // failed, `meta.error` and each repo's state do.
    let meta = &records[0];
    if records.len() == 2
        && args.repo.is_none()
        && meta["synced_at_ms"].is_null()
        && meta["error"].is_null()
    {
        return Err(crate::feeds::never_read("the triage queue", None));
    }
    if out != OutputMode::Human {
        return Ok(records_out(&records, out == OutputMode::Ndjson));
    }
    let meta = &records[0];
    let synced = meta["synced_at_ms"]
        .as_i64()
        .map_or("never synced".to_owned(), |at| {
            format!("synced {}", gic_core::time::ago(src.now_ms, at))
        });
    let triaged = meta["repos"]
        .as_array()
        .map_or(0, |r| r.iter().filter(|x| x["triaged"] == true).count());
    let mut lines = vec![format!(
        "triage · {} · {triaged} repos · {synced}",
        src.account
    )];
    let mut lane = String::new();
    for r in &records[1..records.len() - 1] {
        let this = text(r, "lane");
        if this != lane {
            lines.push(format!("{}:", this.replace('_', " ").to_uppercase()));
            lane = this;
        }
        lines.push(triage_line(r, src.now_ms));
    }
    if records.len() == 2 {
        lines.push(if let Some(hint) = meta["repo_hint"].as_str() {
            gic_core::text::clean(hint)
        } else if triaged == 0 {
            "no repo here that you can triage; add one under [issues.triage] repos, or add \
             --sync to read the repos' permissions"
                .into()
        } else {
            "nothing waits on you".into()
        });
        // A read cut at the limit: older issues are not known. A small repo
        // has none: its issues changed while gic read them.
        let part = |small: bool| {
            meta["repos"].as_array().map_or(0, |r| {
                r.iter()
                    .filter(|x| x["triaged"] == true && x["complete"] == false)
                    .filter(|x| {
                        x["total"]
                            .as_u64()
                            .is_some_and(|t| t <= gic_core::triage::REPO_LIMIT as u64)
                            == small
                    })
                    .count()
            })
        };
        let (moved, cut) = (part(true), part(false));
        if triaged > 0 && moved > 0 {
            lines.push(format!(
                "{moved} repo(s) read in part: the issues changed during the read; sync again"
            ));
        }
        if triaged > 0 && cut > 0 {
            lines.push(format!(
                "{cut} repo(s) read in part: the newest {} open issues each; older ones are not \
                 known",
                gic_core::triage::REPO_LIMIT
            ));
        }
    }
    Ok(lines.join("\n"))
}

/// `gic issue status`: the fix chain from the stored issue.
pub async fn status(
    target: &gic_core::grammar::IssueTarget,
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let stored = ir::stored(&src.cache, target).await?;
    let host = src.cache.account().host.clone();
    let vis = src.cache.visibility().await?;
    let mut records = ir::issue_status_records(&src.account, &stored, src.now_ms, &host, &vis);
    crate::feeds::note_repo_from(&mut records[0], src.repo_from.as_deref());
    if out != OutputMode::Human {
        return Ok(records_out(&records, out == OutputMode::Ndjson));
    }
    let s = &records[1];
    let mut lines = vec![format!(
        "{}#{}  {}",
        text(s, "repo"),
        s["number"],
        text(s, "title")
    )];
    let reason = s["state_reason"]
        .as_str()
        .map_or(String::new(), |w| format!(" as {}", w.replace('_', " ")));
    let mut state = format!("state: {}{reason}", text(s, "state"));
    match s["closed_by"].as_str() {
        Some("pr") => state.push_str(&format!(", closed by {}", text(s, "closed_by_pr"))),
        Some("commit") => state.push_str(&format!(
            ", closed by commit {}",
            text(s, "closed_by_commit")
        )),
        Some("no_closer") => state.push_str(&format!(
            ", closed by {}, no PR or commit visible",
            s["closed_by_actor"].as_str().map_or(
                "an account GitHub does not name".into(),
                gic_core::text::clean
            )
        )),
        Some("project") => state.push_str(", closed by a project's automation"),
        Some(_) => state.push_str(", closer not known"),
        None => {}
    }
    lines.push(state);
    lines.push(format!(
        "{} · {} PRs link it",
        fix_words(s),
        num(&s["fixes_total"])
    ));
    if let Some(ship) = ship_words(s) {
        lines.push(format!("ship: {ship}"));
    }
    for f in s["fixes"].as_array().into_iter().flatten() {
        lines.push(format!(
            "  {} {} · CI {} · review {}",
            text(f, "pr"),
            text(f, "state"),
            num(&f["ci"]),
            num(&f["review"]).replace('_', " ")
        ));
    }
    lines.push(format!(
        "read {}",
        gic_core::time::ago(src.now_ms, records[0]["synced_at_ms"].as_i64().unwrap_or(0))
    ));
    Ok(lines.join("\n"))
}

/// `gic issue show`: the description and the newest comments.
pub async fn show(
    target: &gic_core::grammar::IssueTarget,
    budget: (usize, bool),
    out: OutputMode,
    src: &Source,
) -> Result<String> {
    let stored = ir::stored(&src.cache, target).await?;
    let detail = src.cache.issue_detail(stored.id.clone()).await?;
    let host = src.cache.account().host.clone();
    let mut records = ir::issue_show_records(
        &src.account,
        &stored,
        detail.as_ref(),
        budget,
        src.now_ms,
        &host,
    );
    crate::feeds::note_repo_from(&mut records[0], src.repo_from.as_deref());
    if out != OutputMode::Human {
        return Ok(records_out(&records, out == OutputMode::Ndjson));
    }
    let mut lines = Vec::new();
    for r in &records {
        match r["type"].as_str() {
            Some("issue") => {
                lines.push(format!(
                    "{}#{}  {}",
                    text(r, "repo"),
                    r["number"],
                    text(r, "title")
                ));
                lines.push(format!(
                    "{} · by {} · labels: {}",
                    text(r, "state"),
                    text(r, "author"),
                    r["labels"]
                        .as_array()
                        .map(|l| {
                            l.iter()
                                .filter_map(Value::as_str)
                                .map(gic_core::text::clean)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default()
                ));
            }
            Some("body") => {
                lines.push(String::new());
                lines.push(text(r, "text"));
            }
            Some("comment") => {
                lines.push(String::new());
                lines.push(format!(
                    "{} ({}) · {}",
                    text(r, "author"),
                    text(r, "author_association").to_ascii_lowercase(),
                    r["created_at_ms"]
                        .as_i64()
                        .map_or("?".into(), |at| gic_core::time::ago(src.now_ms, at))
                ));
                lines.push(text(r, "body"));
            }
            _ => {}
        }
    }
    Ok(lines.join("\n"))
}

/// An issue write's records, or its lines for people.
pub fn write(
    report: &gic_core::issue_writes::Report,
    out: OutputMode,
    src: &Source,
    vis: &gic_core::records::Visibility,
) -> String {
    let mut records = ir::issue_write_records(&src.account, report, src.now_ms, vis);
    crate::feeds::note_repo_from(&mut records[0], src.repo_from.as_deref());
    if out != OutputMode::Human {
        return records_out(&records, out == OutputMode::Ndjson);
    }
    let clean = gic_core::text::clean;
    let p = &report.planned;
    let mut lines: Vec<String> = p.lines.iter().map(|l| clean(l)).collect();
    lines.extend(p.skipped.iter().map(|l| format!("not sent: {}", clean(l))));
    if let Some(body) = &p.body {
        lines.push(format!("text: {} characters", body.chars().count()));
    }
    if !report.confirmed() {
        lines.push(format!(
            "nothing was sent; to send it: --confirm {}",
            report.plan_id
        ));
        return lines.join("\n");
    }
    for (step, outcome) in p.steps.iter().zip(&report.outcomes) {
        let Some(o) = outcome else { continue };
        lines.push(match o.message() {
            Some(m) => format!("{}: {} ({})", step.mutation(), o.word(), clean(m)),
            None => format!("{}: {}", step.mutation(), o.word()),
        });
    }
    if let Some(at) = &report.moved_to {
        lines.push(format!("the issue is now {}", clean(at)));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #645: a row that was not read again, and one updated since its
    /// read, never print a wait, and say why first.
    #[test]
    fn a_triage_row_not_read_again_says_so() {
        let row = |state: &str, current: bool, since: Option<i64>, level: &str| {
            let why = (state == "unknown").then_some("not_read_again");
            serde_json::json!({ "state_unknown": why, "repo": "o/r", "number": 7, "title": "t", "rules": ["new"],
                "tags": ["1 link"], "state": state, "facts_current": current,
                "waiting_since_ms": since, "wait_level": level })
        };
        let day = 86_400_000;
        for (r, line) in [
            (
                row("open", true, Some(day), "ok"),
                "    2d  o/r#7  t  (new · 1 link)",
            ),
            (
                row("open", true, None, "none"),
                "     -  o/r#7  t  (new · 1 link)",
            ),
            (
                row("open", false, None, "unknown"),
                "     ?  o/r#7  t  (updated since gic read it · new · 1 link)",
            ),
            (
                row("unknown", false, None, "unknown"),
                "     ?  o/r#7  t  (open? not read again · new · 1 link)",
            ),
        ] {
            assert_eq!(triage_line(&r, 3 * day), line);
        }
        // A decision whose issue left (review of #655).
        for (state, why) in [
            ("closed", None),
            ("unknown", Some("gone")),
            ("unknown", Some("not_listed")),
            ("unknown", Some("moved")),
        ] {
            let mut r = row("open", false, None, "unknown");
            r["state"] = state.into();
            r["state_unknown"] = why.into();
            let line = triage_line(&r, 3 * day);
            assert!(line.contains("(not open on GitHub now · new"), "{line}");
        }
    }

    /// NEX-425: people read a ship in the issues view's words: the
    /// preview's in `issue status`, the row's tag in `issue list` (none
    /// for an open issue's merged fix or a linked PR of an issue closed
    /// as not planned). A fix in another repo names that repo.
    #[test]
    fn a_ship_reads_as_the_issues_view_says_it() {
        let row = |ship: &str, reason: &str, release: Option<&str>, pr: &str| {
            serde_json::json!({ "repo": "org/app", "state_reason": reason, "ship": ship,
                "release": release, "prerelease": release.map(|_| false), "ship_pr": pr,
                "ship_unknown": null })
        };
        let mut pre = row(
            "prereleased",
            "completed",
            Some("v2.0.0-rc.1"),
            "org/app#17",
        );
        pre["prerelease"] = true.into();
        // Review of #944: reverted before any stable release, and a repo
        // of prereleases only, where the prerelease is the end.
        let mut pre_reverted = pre.clone();
        pre_reverted["reverted_by"] = serde_json::json!({ "oid": "f".repeat(40), "pr": 12 });
        let mut only = row("released", "completed", Some("v0.3.0-beta.2"), "org/app#18");
        only["prerelease"] = true.into();
        let mut after = row("released", "completed", Some("v1.0.0"), "org/app#10");
        after["reverted_by"] = serde_json::json!({ "oid": "f".repeat(40), "pr": 12 });
        let cases = [
            (
                after,
                Some("in v1.0.0 · reverted by #12"),
                Some("in v1.0.0, reverted"),
            ),
            (
                row("reverted", "completed", None, "org/app#11"),
                Some("merged, but its merge was reverted"),
                Some("reverted"),
            ),
            (
                row("merged_open", "reopened", None, "org/app#12"),
                Some("merged, but the issue is open"),
                None,
            ),
            (
                row("not_claimed", "not_planned", Some("v1.0.0"), "org/app#13"),
                Some("the linked PR is in v1.0.0; the issue was closed as not planned"),
                None,
            ),
            (
                row("not_claimed", "duplicate", None, "org/lib#13"),
                Some(
                    "the linked PR merged in org/lib, not released; the issue was closed as a duplicate",
                ),
                None,
            ),
            (
                row("released", "completed", Some("v2.0.0"), "org/lib#14"),
                Some("in org/lib v2.0.0"),
                Some("in org/lib v2.0.0"),
            ),
            (
                row("unreleased", "completed", None, "org/app#15"),
                Some("merged, not released"),
                Some("not released"),
            ),
            (row("no_fix", "completed", None, ""), None, None),
            // #927: in a prerelease, no stable yet.
            (
                pre,
                Some("in v2.0.0-rc.1 (pre-release) · no stable yet"),
                Some("in v2.0.0-rc.1 (pre-release)"),
            ),
            (
                pre_reverted,
                Some("in v2.0.0-rc.1 (pre-release) · reverted by #12"),
                Some("in v2.0.0-rc.1 (pre-release), reverted"),
            ),
            (
                only,
                Some("in v0.3.0-beta.2 (pre-release) · this repo publishes only prereleases"),
                Some("in v0.3.0-beta.2 (pre-release)"),
            ),
        ];
        for (r, words, tag) in cases {
            assert_eq!(ship_words(&r).as_deref(), words, "{r}");
            assert_eq!(ship_tag(&r).as_deref(), tag, "{r}");
        }
        let mut unknown = row("unknown", "completed", None, "org/app#16");
        unknown["ship_unknown"] = "revert_not_known".into();
        assert_eq!(
            ship_words(&unknown).as_deref(),
            Some("not known (whether a later commit reverts its merge is not known)")
        );
    }
}
