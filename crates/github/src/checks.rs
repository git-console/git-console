//! A head commit's checks (NEX-26, NEX-89): every page of its rollup's
//! contexts, and the workflows that wait for a maintainer's approval.
//!
//! Check status and conclusion are kept verbatim; core decides what they
//! mean (`gic_core::checks`).

use gic_core::cache::{CheckKind, CheckRecord};
use gic_core::provider::{WAITING_TIMEOUTS, Waiting, WaitingReads};
use gic_core::{Error, Result};
use serde::Deserialize;

use crate::client::Client;
use crate::time::parse_ms;

/// The next page of a commit's contexts, by the commit's node ID.
/// `$pr` is the PR's node ID: each check says whether that PR requires
/// it (`isRequired`, #634).
macro_rules! page {
    ($context:literal) => {
        concat!(
            "query ($id: ID!, $after: String!, $pr: ID, $number: Int, $required: Boolean = true) {\n",
            "  node(id: $id) { __typename ... on Commit { statusCheckRollup {\n",
            "    contexts(first: 100, after: $after) {\n",
            "      totalCount pageInfo { hasNextPage endCursor } nodes { ...Context }\n",
            "    }\n",
            "  } } }\n",
            "}\n",
            include_str!($context)
        )
    };
}

/// For github.com and GHE.com.
pub(crate) const PAGE: &str = page!("context.graphql");

/// For a GitHub Enterprise Server: without `runAttempt`, which 3.19 to
/// 3.21 do not have (NEX-406).
pub(crate) const PAGE_SERVER: &str = page!("context_server.graphql");

/// The waiting workflows of some PRs' heads, by PR node ID (NEX-89).
pub(crate) const WAITING: &str = concat!(
    "query ($ids: [ID!]!) {\n",
    "  nodes(ids: $ids) { __typename ... on PullRequest {\n",
    "    id headRefOid commits(last: 1) { nodes { commit {\n",
    "      oid statusCheckRollup { state } ...Waiting\n",
    "    } } }\n",
    "  } }\n",
    "}\n",
    include_str!("waiting.graphql")
);

/// At most this many pages of contexts for the PR view: 2,000 checks.
pub const DETAIL_PAGES: usize = 20;

/// The `HeadCi` fragment of a commit.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadCi {
    /// The commit's node ID, for the next pages.
    id: Option<String>,
    /// The contexts, through the alias: see `ci.graphql`. Outer `None`:
    /// missing from the answer; inner `None`: no rollup, no checks.
    #[serde(default, deserialize_with = "crate::search::present")]
    ci: Option<Option<CiContexts>>,
    check_suites: Option<Suites>,
}

#[derive(Debug, Deserialize)]
struct CiContexts {
    contexts: Contexts,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contexts {
    total_count: u64,
    page_info: Option<PageInfo>,
    nodes: Vec<Option<GqlCheck>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageInfo {
    pub(crate) has_next_page: bool,
    pub(crate) end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suites {
    total_count: u64,
    nodes: Vec<Option<Suite>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    conclusion: Option<String>,
    check_runs: Option<Count>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlCheck {
    #[serde(rename = "__typename")]
    typename: String,
    // CheckRun
    database_id: Option<u64>,
    name: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    details_url: Option<String>,
    /// The check run's output title: what the app says the check found.
    title: Option<String>,
    check_suite: Option<CheckSuite>,
    // StatusContext
    id: Option<String>,
    context: Option<String>,
    state: Option<String>,
    target_url: Option<String>,
    created_at: Option<String>,
    description: Option<String>,
    /// Both kinds: GitHub's `isRequired` for the PR (#634); missing when
    /// not asked.
    is_required: Option<bool>,
}

/// The most characters of a check's description gic keeps (NEX-406):
/// any app that can write checks sets this text, and one long title
/// must not push other PRs out of a byte-limited board. Longer text ends
/// in `…`.
const DESCRIPTION_CHARS: usize = 256;

fn capped(s: String) -> String {
    match s.char_indices().nth(DESCRIPTION_CHARS) {
        None => s,
        Some((at, _)) => format!("{}…", &s[..at]),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckSuite {
    app: Option<CheckApp>,
    workflow_run: Option<WorkflowRun>,
}

/// The app that made a check run: its database ID tells two apps'
/// checks of one name apart (NEX-396).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckApp {
    database_id: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct WorkflowRun {
    event: Option<String>,
    #[serde(rename = "runAttempt")]
    run_attempt: Option<u32>,
    workflow: Workflow,
}

#[derive(Debug, Deserialize)]
struct Workflow {
    name: String,
}

/// Workflows that wait for a maintainer's approval: check suites that are
/// `ACTION_REQUIRED` and have no runs. Outer `None`: the answer has no
/// suites; inner `None`: more than the 100 suites listed, or a suite this
/// token may not read (`null`, #1067).
pub fn waiting(suites: Option<&Suites>) -> Option<Option<u64>> {
    let s = suites?;
    let read = s.nodes.iter().flatten().count() as u64;
    let counted = (s.total_count <= read).then(|| {
        s.nodes
            .iter()
            .flatten()
            .filter(|s| {
                s.conclusion.as_deref() == Some("ACTION_REQUIRED")
                    && s.check_runs.as_ref().is_some_and(|r| r.total_count == 0)
            })
            .count() as u64
    });
    Some(counted)
}

/// A head's checks as read so far.
#[derive(Debug)]
pub struct Read {
    pub checks: Vec<CheckRecord>,
    /// Contexts the host reported; more than `checks.len()` while pages
    /// are left, or for a kind of check gic does not know.
    pub total: u64,
    /// Workflows that wait for approval, as `waiting` says it.
    pub waiting: Option<Option<u64>>,
    /// The commit's node ID and the cursor of the next page.
    next: Option<(String, String)>,
}

impl HeadCi {
    /// The first page. `Err`: what is missing or invalid.
    pub fn read(self) -> std::result::Result<Read, String> {
        let mut read = Read {
            checks: Vec::new(),
            total: 0,
            waiting: waiting(self.check_suites.as_ref()),
            next: None,
        };
        match self.ci {
            None => return Err("checks".into()),
            Some(None) => {}
            Some(Some(ci)) => read.add(ci.contexts, self.id.as_deref())?,
        }
        Ok(read)
    }
}

impl Read {
    /// Add one page; a check a page already gave is not added twice.
    fn add(&mut self, page: Contexts, commit_id: Option<&str>) -> std::result::Result<(), String> {
        self.total = page.total_count;
        // Checks this token may not read (#1067): the next page has none
        // either. The total says how many are missing.
        let withheld = !page.nodes.is_empty() && page.nodes.iter().all(Option::is_none);
        let mut seen: std::collections::HashSet<String> =
            self.checks.iter().map(|c| c.key.clone()).collect();
        for c in page.nodes.into_iter().flatten() {
            if let Some(c) = check(c)?
                && seen.insert(c.key.clone())
            {
                self.checks.push(c);
            }
        }
        self.next = match (page.page_info, commit_id) {
            (Some(p), Some(id)) if p.has_next_page && !withheld => {
                p.end_cursor.map(|c| (id.to_owned(), c))
            }
            _ => None,
        };
        Ok(())
    }

    /// Read up to `pages` more pages of the checks of PR `pr` (its node
    /// ID). Pages are not one snapshot: the count of the last page is the
    /// total.
    pub async fn more(&mut self, client: &Client, pr: &str, pages: usize) -> Result<()> {
        #[derive(Deserialize)]
        struct Data {
            node: Option<PageNode>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PageNode {
            status_check_rollup: Option<PageRollup>,
        }
        #[derive(Deserialize)]
        struct PageRollup {
            contexts: Contexts,
        }
        let document = crate::Queries::of(client.host()).checks_page;
        let mut used = 0;
        while used < pages
            && let Some((id, after)) = self.next.take()
        {
            used += 1;
            let answer = client
                .graphql::<Data>(
                    document,
                    serde_json::json!({ "id": id, "after": after, "pr": pr }),
                )
                .await?;
            let bad = |what: &str| Error::Host {
                host: client.host().to_string(),
                message: format!("checks page is missing or has an invalid {what}"),
            };
            let page = answer
                .data
                .node
                .and_then(|n| n.status_check_rollup)
                .ok_or_else(|| bad("rollup"))?;
            self.add(page.contexts, Some(&id))
                .map_err(|what| bad(&what))?;
        }
        Ok(())
    }
}

/// The `WAITING` answer.
#[derive(Debug, Deserialize)]
pub struct WaitingData {
    nodes: Vec<Option<serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WaitingPr {
    id: String,
    #[serde(deserialize_with = "crate::oid::required")]
    head_ref_oid: String,
    commits: CommitNodes,
}

#[derive(Debug, Deserialize)]
struct CommitNodes {
    nodes: Vec<Option<CommitNode>>,
}

#[derive(Debug, Deserialize)]
struct CommitNode {
    commit: WaitingCommit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WaitingCommit {
    #[serde(deserialize_with = "crate::oid::required")]
    oid: String,
    status_check_rollup: Option<StateOnly>,
    check_suites: Option<Suites>,
}

#[derive(Debug, Deserialize)]
struct StateOnly {
    state: String,
}

/// The waiting workflows of some PRs' heads (NEX-89). Each suite's run
/// count is a lookup of its own: 20 zephyr PRs with 17 suites each hit
/// GitHub's resource limits (NEX-99). A batch GitHub stops for asking too
/// much is read again in halves; a single PR that still reaches the
/// limits, or is gone, is `uncounted`: a read costs up to 5 queries to
/// learn that. One that only takes too long is left out.
pub async fn waiting_of(client: &Client, node_ids: &[String]) -> Result<WaitingReads> {
    let mut out = WaitingReads::default();
    let mut todo = vec![node_ids];
    while let Some(ids) = todo.pop() {
        if ids.is_empty() {
            continue;
        }
        // A PR an organization hides from the token (SAML SSO, OAuth-app
        // rules) comes back `null`: it is left out, so its stored waiting
        // state stays, and the rest of the batch is read (NEX-143). A gone
        // PR fails the batch; read it in halves.
        match client
            .graphql_partial::<WaitingData>(WAITING, serde_json::json!({ "ids": ids }))
            .await
        {
            Ok(answer) => out.reads.extend(waiting_from(client.host(), answer.data)?),
            Err(Error::NotFound { .. }) if ids.len() > 1 => {
                let (a, b) = ids.split_at(ids.len() / 2);
                todo.extend([b, a]);
            }
            Err(Error::NotFound { .. }) => out.uncounted.extend_from_slice(ids),
            Err(e) if crate::client::asked_too_much(&e) && ids.len() > 1 => {
                let (a, b) = ids.split_at(ids.len() / 2);
                todo.extend([b, a]);
            }
            // Too slow alone: the host is slow now, or this PR is. It stays
            // due. Each such query takes 10 s and costs points: the second
            // one ends the read.
            Err(e) if crate::client::timed_out(&e) => {
                out.timeouts.push(e);
                if out.timeouts.len() == WAITING_TIMEOUTS {
                    return Ok(out);
                }
            }
            Err(e) if crate::client::asked_too_much(&e) => {
                tracing::warn!(
                    "one PR's check suites ask too much; its waiting workflows are not counted"
                );
                out.uncounted.extend_from_slice(ids);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// Map the `WAITING` answer. A PR whose last commit is not its head (mid
/// push), or that came without its suites, is left out: it stays due.
pub fn waiting_from(host: &gic_proto::Host, data: WaitingData) -> Result<Vec<Waiting>> {
    let bad = || Error::Host {
        host: host.to_string(),
        message: "waiting workflows answer is missing or has an invalid PR".into(),
    };
    let mut out = Vec::new();
    for node in data.nodes.into_iter().flatten() {
        if node.get("__typename").and_then(|t| t.as_str()) != Some("PullRequest") {
            continue;
        }
        let pr: WaitingPr = serde_json::from_value(node).map_err(|e| {
            // The kind only: a serde message can quote host text (NEX-52).
            tracing::warn!("waiting workflows shape does not match: {:?}", e.classify());
            bad()
        })?;
        let Some(last) = pr.commits.nodes.into_iter().flatten().next() else {
            continue;
        };
        if last.commit.oid != pr.head_ref_oid {
            tracing::warn!("last listed commit is not the head commit; its suites are not read");
            continue;
        }
        let Some(waiting) = waiting(last.commit.check_suites.as_ref()) else {
            tracing::warn!("a head came without its check suites");
            continue;
        };
        let (ci_state, ci_known) = crate::search::rollup_state(
            last.commit
                .status_check_rollup
                .as_ref()
                .map(|r| r.state.as_str()),
        );
        out.push(Waiting {
            node_id: pr.id,
            head_sha: pr.head_ref_oid,
            ci_state,
            ci_known,
            waiting,
        });
    }
    Ok(out)
}

/// One check. `Ok(None)` for a kind we do not know: it is counted in the
/// total, so the view says that some checks are not shown.
fn check(c: GqlCheck) -> std::result::Result<Option<CheckRecord>, String> {
    let time = |t: Option<String>, what: &str| -> std::result::Result<Option<i64>, String> {
        t.map(|t| parse_ms(&t).ok_or_else(|| what.to_owned()))
            .transpose()
    };
    match c.typename.as_str() {
        "CheckRun" => {
            let (app, run) = match c.check_suite {
                Some(s) => (s.app, s.workflow_run),
                None => (None, None),
            };
            Ok(Some(CheckRecord {
                key: format!(
                    "run:{}",
                    c.database_id.filter(|v| *v > 0).ok_or("check run ID")?
                ),
                kind: CheckKind::Run,
                name: c.name.ok_or("check run name")?,
                event: run.as_ref().and_then(|r| r.event.clone()),
                attempt: run.as_ref().and_then(|r| r.run_attempt),
                workflow: run.map(|r| r.workflow.name),
                status: Some(c.status.ok_or("check run status")?),
                conclusion: c.conclusion,
                started_at_ms: time(c.started_at, "check start time")?,
                completed_at_ms: time(c.completed_at, "check end time")?,
                url: c.details_url,
                description: c.title.map(capped),
                app_id: app.and_then(|a| a.database_id).filter(|id| *id > 0),
                is_required: c.is_required,
            }))
        }
        "StatusContext" => Ok(Some(CheckRecord {
            key: format!(
                "status:{}",
                c.id.filter(|v| !v.is_empty()).ok_or("status ID")?
            ),
            kind: CheckKind::Status,
            name: c.context.ok_or("status context")?,
            workflow: None,
            event: None,
            status: None,
            conclusion: Some(c.state.ok_or("status state")?),
            started_at_ms: time(c.created_at, "status time")?,
            completed_at_ms: None,
            url: c.target_url,
            attempt: None,
            description: c.description.map(capped),
            app_id: None,
            is_required: c.is_required,
        })),
        _ => {
            tracing::warn!("unknown check kind; not shown");
            Ok(None)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gic_core::checks::newest;
    use gic_proto::{CiState, Host};

    #[test]
    fn unknown_check_kinds_do_not_log_host_text() {
        let value = serde_json::json!({ "__typename": "private-host-marker\u{1b}[31m" });
        let log = crate::search::tests::captured(|| {
            assert!(
                check(serde_json::from_value(value).unwrap())
                    .unwrap()
                    .is_none()
            );
        });
        assert!(log.contains("unknown check kind"), "{log}");
        assert!(!log.contains("private-host-marker"), "{log}");
    }

    /// Real answers, saved 2026-09-28 (public PRs).
    fn fixture(name: &str) -> serde_json::Value {
        let text = match name {
            "zephyr_105183" => include_str!("../tests/fixtures/pr_detail_zephyr_105183.json"),
            "cli_14474" => include_str!("../tests/fixtures/pr_detail_cli_14474.json"),
            "pytorch_196435" => include_str!("../tests/fixtures/pr_detail_pytorch_196435.json"),
            "page_2" => include_str!("../tests/fixtures/checks_page_pytorch_196435_2.json"),
            "page_3" => include_str!("../tests/fixtures/checks_page_pytorch_196435_3.json"),
            "page_4" => include_str!("../tests/fixtures/checks_page_pytorch_196435_4.json"),
            "waiting" => include_str!("../tests/fixtures/waiting_three_prs.json"),
            "grafana_137900" => include_str!("../tests/fixtures/checks_page_grafana_137900.json"),
            "uv_23223" => include_str!("../tests/fixtures/checks_page_uv_23223.json"),
            "home_assistant_193367" => {
                include_str!("../tests/fixtures/checks_page_home_assistant_193367.json")
            }
            "cpython_162252" => include_str!("../tests/fixtures/checks_page_cpython_162252.json"),
            _ => unreachable!(),
        };
        serde_json::from_str::<serde_json::Value>(text).unwrap()["data"].clone()
    }

    fn detail(name: &str) -> (gic_core::cache::PrDetailRecord, Read) {
        let data: crate::detail::ByNumberData = serde_json::from_value(fixture(name)).unwrap();
        let (d, left) = crate::detail::to_record(&Host::github_com(), data.into()).unwrap();
        (d, left.checks)
    }

    fn rollup(d: &gic_core::cache::PrDetailRecord) -> Option<CiState> {
        d.pr.details.as_ref().unwrap().ci_state
    }

    /// zephyr#105183: a cancelled run that a newer run of the same
    /// workflow and event replaced. Asked next to its contexts, GitHub's
    /// rollup says FAILURE; asked alone, as the list asks, SUCCESS. The
    /// detail keeps the list's value, so opening the PR does not turn it
    /// red, and the PR view counts only the newest runs.
    #[test]
    fn a_replaced_run_neither_fails_the_pr_nor_counts() {
        let (d, _) = detail("zephyr_105183");
        assert_eq!(rollup(&d), Some(CiState::Success));
        assert_eq!(d.checks.len() as u64, d.checks_total);
        let prevent: Vec<_> = d
            .checks
            .iter()
            .filter(|c| c.name == "Prevent Merging")
            .map(|c| (c.conclusion.as_deref(), c.event.as_deref()))
            .collect();
        assert_eq!(
            prevent,
            [
                (Some("CANCELLED"), Some("pull_request")),
                (Some("SUCCESS"), Some("pull_request"))
            ]
        );
        let (kept, replaced) = newest(&d.checks, true);
        assert_eq!(replaced, 3, "Prevent Merging, Backport and the greeter");
        assert!(
            kept.iter()
                .all(|c| c.conclusion.as_deref() != Some("CANCELLED"))
        );
        assert_eq!(d.waiting, Some(Some(0)));
    }

    /// cli/cli#14474: "Unit and Integration Tests" waits for a
    /// maintainer's approval and never ran; GitHub's rollup says SUCCESS.
    #[test]
    fn a_workflow_that_waits_for_approval_is_counted() {
        let (d, _) = detail("cli_14474");
        assert_eq!(rollup(&d), Some(CiState::Success));
        assert_eq!(d.waiting, Some(Some(1)));
    }

    /// A check's description is host text any app can set: it is kept up
    /// to `DESCRIPTION_CHARS` characters, cut on a character, never a
    /// byte, and ends in `…` when cut.
    #[test]
    fn a_long_description_is_cut() {
        assert_eq!(capped("passed".into()), "passed");
        let exact = "é".repeat(DESCRIPTION_CHARS);
        assert_eq!(capped(exact.clone()), exact);
        let long = capped("é".repeat(DESCRIPTION_CHARS + 1));
        assert_eq!(long.chars().count(), DESCRIPTION_CHARS + 1);
        assert!(long.ends_with("é…"));
    }

    /// One page of real contexts, as `Read::add` keeps them.
    fn page(name: &str) -> Vec<CheckRecord> {
        records(fixture(name)["node"]["statusCheckRollup"]["contexts"].clone())
    }

    /// The checks of one recorded page's `contexts`.
    pub(crate) fn records(contexts: serde_json::Value) -> Vec<CheckRecord> {
        let mut read = Read {
            checks: Vec::new(),
            total: 0,
            waiting: None,
            next: None,
        };
        read.add(serde_json::from_value(contexts).unwrap(), None)
            .unwrap();
        read.checks
    }

    /// #634 (real answers, 2026-11-19): GitHub's `isRequired` for the PR
    /// is kept per check, for a check run and a commit status alike
    /// (home-assistant/core#193367: the `ha-bot` status and three Actions
    /// checks; cpython#162252: three statuses and four Actions checks).
    /// A page recorded without it has none: not asked.
    #[test]
    fn a_check_keeps_github_s_required_word() {
        let required = |name: &str| -> Vec<String> {
            let mut v: Vec<String> = page(name)
                .into_iter()
                .filter(|c| c.is_required == Some(true))
                .map(|c| c.name)
                .collect();
            v.sort_unstable();
            v
        };
        assert_eq!(
            required("home_assistant_193367"),
            [
                "Check all requirements",
                "Check hassfest",
                "Collect information & changes data",
                "ha-bot"
            ]
        );
        assert_eq!(
            required("cpython_162252"),
            [
                "All required checks pass",
                "CLA Signing",
                "DO-NOT-MERGE",
                "Unresolved review",
                "bedevere/issue-number",
                "bedevere/news",
                "lint"
            ]
        );
        let ha = page("home_assistant_193367");
        assert!(
            ha.iter().all(|c| c.is_required.is_some()),
            "every check asked"
        );
        let bot = ha.iter().find(|c| c.name == "ha-bot").unwrap();
        assert_eq!(bot.kind, CheckKind::Status);
        assert!(
            page("grafana_137900")
                .iter()
                .all(|c| c.is_required.is_none())
        );
    }

    /// NEX-406 (real answers, 2026-11-15): a check run's output title and
    /// a commit status's description are kept verbatim as what the check
    /// found (grafana#137900); a re-run's workflow attempt is kept (uv#23223
    /// ran twice). An app's check run with no workflow has no attempt.
    #[test]
    fn a_check_keeps_its_description_and_attempt() {
        let grafana = page("grafana_137900");
        let by_name = |name: &str| grafana.iter().find(|c| c.name == name).unwrap();
        assert_eq!(
            by_name("Socket Security: Pull Request Alerts")
                .description
                .as_deref(),
            Some("Pull Request #137900 Alerts: Skipped")
        );
        let policy = by_name("policy-bot");
        assert_eq!(policy.kind, CheckKind::Status);
        assert_eq!(policy.description.as_deref(), Some("0/1 rules approved"));
        assert_eq!(policy.attempt, None, "a status has no attempt");
        assert_eq!(by_name("signed-commits").attempt, Some(1));
        assert_eq!(by_name("signed-commits").description, None);
        assert_eq!(by_name("Cursor Bugbot").attempt, None, "not a workflow run");
        let uv = page("uv_23223");
        assert_eq!(uv.len(), 6);
        assert!(uv.iter().all(|c| c.attempt == Some(2)), "{uv:?}");
    }

    /// NEX-396 (grafana#137900, app IDs read live 2026-11-19): each check
    /// run keeps its app's database ID, the one `checkSuite.app` gives on
    /// the base too. Socket Security's two checks share their app; a
    /// commit status has none. Semgrep's app is private to grafana:
    /// GraphQL gives no app for it (REST does), so it has none. A fixture
    /// from before NEX-396 has no app.
    #[test]
    fn a_check_run_keeps_its_app() {
        let grafana = page("grafana_137900");
        let app = |name: &str| grafana.iter().find(|c| c.name == name).unwrap().app_id;
        assert_eq!(app("signed-commits"), Some(15_368), "GitHub Actions");
        assert_eq!(app("Cursor Bugbot"), Some(1_210_556));
        assert_eq!(app("Socket Security: Pull Request Alerts"), Some(156_372));
        assert_eq!(app("Socket Security: Project Report"), Some(156_372));
        assert_eq!(app("semgrep-cloud-platform/scan"), None, "a private app");
        assert_eq!(app("policy-bot"), None, "a status");
        assert!(page("uv_23223").iter().all(|c| c.app_id.is_none()));
    }

    /// pytorch#196435 has 340 contexts; its one failure is on page 3.
    #[test]
    fn every_page_is_read() {
        let (mut d, mut read) = detail("pytorch_196435");
        assert_eq!((d.checks.len(), d.checks_total), (100, 340));
        let failed = |checks: &[CheckRecord]| {
            checks
                .iter()
                .filter(|c| c.conclusion.as_deref() == Some("FAILURE"))
                .count()
        };
        assert_eq!(failed(&d.checks), 0, "not on the first page");
        read.checks = std::mem::take(&mut d.checks);
        for page in ["page_2", "page_3", "page_4"] {
            let contexts = fixture(page)["node"]["statusCheckRollup"]["contexts"].clone();
            let id = read.next.as_ref().expect("more pages").0.clone();
            read.add(serde_json::from_value(contexts).unwrap(), Some(&id))
                .unwrap();
        }
        assert!(read.next.is_none());
        assert_eq!((read.checks.len(), read.total), (340, 340));
        assert_eq!(failed(&read.checks), 1);
        // A page read twice adds nothing.
        let contexts = fixture("page_4")["node"]["statusCheckRollup"]["contexts"].clone();
        read.add(serde_json::from_value(contexts).unwrap(), None)
            .unwrap();
        assert_eq!(read.checks.len(), 340);
    }

    #[test]
    fn waiting_workflows_are_read_per_pr_head() {
        let data: WaitingData = serde_json::from_value(fixture("waiting")).unwrap();
        let got: Vec<_> = waiting_from(&Host::github_com(), data)
            .unwrap()
            .into_iter()
            .map(|w| (w.node_id, w.ci_state, w.waiting, w.head_sha.len()))
            .collect();
        let success = Some(CiState::Success);
        assert_eq!(
            got,
            [
                // cli/cli#14474, zephyr#105183, zephyr#120483
                ("PR_kwDODKw3uc8AAAABEKH9eQ".into(), success, Some(1), 40),
                ("PR_kwDOA5AKIc7JRgFI".into(), success, Some(0), 40),
                ("PR_kwDOA5AKIc8AAAABFYcbaw".into(), success, Some(8), 40),
            ]
        );
    }

    /// #658 review: an answer without suites says nothing. The PR is left
    /// out, so it stays due; before, it read as "too many to count".
    #[test]
    fn a_head_without_its_suites_is_left_out() {
        let mut answer = fixture("waiting");
        answer["nodes"][1]["commits"]["nodes"][0]["commit"]["checkSuites"] =
            serde_json::Value::Null;
        let data: WaitingData = serde_json::from_value(answer).unwrap();
        let got = waiting_from(&Host::github_com(), data).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|w| w.waiting.is_some()));
    }

    /// Suites past the first 100 are not read: the count is not known.
    #[test]
    fn a_cut_suite_list_is_not_counted() {
        let suites = |total: u64| -> Suites {
            serde_json::from_value(serde_json::json!({
                "totalCount": total,
                "nodes": [{ "conclusion": "ACTION_REQUIRED", "checkRuns": { "totalCount": 0 } },
                          { "conclusion": "ACTION_REQUIRED", "checkRuns": { "totalCount": 2 } },
                          { "conclusion": "SUCCESS", "checkRuns": { "totalCount": 0 } }]
            }))
            .unwrap()
        };
        assert_eq!(waiting(Some(&suites(3))), Some(Some(1)));
        assert_eq!(waiting(Some(&suites(101))), Some(None));
        assert_eq!(waiting(None), None);
    }

    /// The rollup a PR row stores must be asked alone: next to its
    /// contexts GitHub counts replaced runs (NEX-89). Contexts come
    /// through the alias `ci`.
    #[test]
    fn the_detail_asks_for_the_rollup_alone() {
        for q in [
            crate::detail::QUERY,
            crate::detail::BY_NUMBER,
            crate::detail::QUERY_NO_STACK,
            crate::detail::BY_NUMBER_NO_STACK,
        ] {
            let q: String = q
                .lines()
                .filter(|l| !l.trim_start().starts_with('#'))
                .collect::<Vec<_>>()
                .join("\n");
            let mut plain = 0;
            for (i, _) in q.match_indices("statusCheckRollup") {
                if q[..i].ends_with("ci: ") {
                    continue;
                }
                plain += 1;
                let rest = &q[i..];
                let body = &rest[..rest.find('}').unwrap()];
                assert!(!body.contains("contexts"), "{body}");
            }
            assert_eq!(plain, 1, "{q}");
            assert!(q.contains("ci: statusCheckRollup"));
        }
    }

    /// GitHub rejects a query that defines a fragment it does not use,
    /// or uses one it does not define. The variants without stacks
    /// leave out both (NEX-193).
    #[test]
    fn every_query_uses_each_fragment_it_defines() {
        for q in [
            PAGE,
            WAITING,
            crate::detail::QUERY,
            crate::detail::BY_NUMBER,
            crate::detail::QUERY_NO_STACK,
            crate::detail::BY_NUMBER_NO_STACK,
            crate::detail::STACK_BASE,
            crate::search::QUERY,
            crate::search::QUERY_NO_STACK,
            crate::search::BY_IDS,
            crate::search::BY_IDS_NO_STACK,
        ] {
            for def in q.lines().filter_map(|l| l.strip_prefix("fragment ")) {
                let name = def.split_whitespace().next().unwrap();
                assert!(q.contains(&format!("...{name}")), "`{name}` unused in {q}");
            }
            for (i, _) in q.match_indices("...") {
                let name: String = q[i + 3..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() && name != "on" {
                    let def = format!("fragment {name} on ");
                    assert!(q.contains(&def), "`{name}` not defined in {q}");
                }
            }
        }
    }
}
