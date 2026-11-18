//! GitHub provider (ADRs 0008, 0013): our own small GraphQL client.

pub mod access;
pub mod actions;
pub mod activity;
pub mod asks;
pub mod auth;
pub mod blobs;
pub mod checks;
pub mod client;
pub mod commits;
pub mod compare;
#[cfg(test)]
mod contract;
pub mod detail;
#[cfg(test)]
mod documents;
pub mod drift;
pub mod file_lists;
pub mod files;
mod gate;
pub mod issue_write;
pub mod issues;
pub mod landed;
pub mod links;
pub mod paths;
pub mod review_since;
pub mod rollups;
pub mod search;
pub mod since;
pub mod states;
mod time;
pub mod triage;
pub mod viewed;
pub mod write;

use ngt_core::provider::{Paging, Provider, SearchResult, Viewer};
use ngt_core::{Error, Result};
use ngt_proto::AccountId;
use serde::Deserialize;

pub use client::{Client, Pacing};

/// The queries that differ by host (NEX-193). GitHub Enterprise Server
/// has no native stacks, and refuses a whole query that names `stack`:
/// its queries leave the stack fragments out, so its stacks stay unknown.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Queries {
    pub search: &'static str,
    pub by_ids: &'static str,
    pub detail: &'static str,
    pub detail_batch: &'static str,
    pub by_number: &'static str,
    /// The issue tabs' search, an issue's detail by node ID and by number
    /// (NEX-421): GHES 3.19 has no full dependency summary.
    pub issue_search: &'static str,
    pub issue_detail: &'static str,
    pub issue_by_number: &'static str,
    /// What an issue names (NEX-423): GHES has no blockers.
    pub issue_related: &'static str,
    /// The next page of a commit's checks (NEX-406): GHES 3.19 to 3.21
    /// have no `runAttempt`.
    pub checks_page: &'static str,
    /// The Triage tab's repo facts and issue pages (NEX-424): GHES has no
    /// `issueCreationPolicy` and no suggestions.
    pub triage_repos: &'static str,
    pub triage_issues: &'static str,
    /// The host has native stacks: the queries ask for them.
    pub stacks: bool,
}

/// github.com and GHE.com: with stacks.
pub(crate) static WITH_STACKS: Queries = Queries {
    search: search::QUERY,
    by_ids: search::BY_IDS,
    detail: detail::QUERY,
    detail_batch: detail::BATCH,
    by_number: detail::BY_NUMBER,
    issue_search: issues::SEARCH,
    issue_detail: issues::DETAIL,
    issue_by_number: issues::BY_NUMBER,
    issue_related: issues::RELATED,
    checks_page: checks::PAGE,
    triage_repos: triage::REPOS,
    triage_issues: triage::ISSUES,
    stacks: true,
};

/// GitHub Enterprise Server: without stacks.
pub(crate) static NO_STACKS: Queries = Queries {
    search: search::QUERY_NO_STACK,
    by_ids: search::BY_IDS_NO_STACK,
    detail: detail::QUERY_NO_STACK,
    detail_batch: detail::BATCH_NO_STACK,
    by_number: detail::BY_NUMBER_NO_STACK,
    issue_search: issues::SEARCH_NO_DEPS,
    issue_detail: issues::DETAIL_NO_DEPS,
    issue_by_number: issues::BY_NUMBER_NO_DEPS,
    issue_related: issues::RELATED_NO_DEPS,
    checks_page: checks::PAGE_SERVER,
    triage_repos: triage::REPOS_SERVER,
    triage_issues: triage::ISSUES_SERVER,
    stacks: false,
};

impl Queries {
    /// Every host that is not github.com or GHE.com is a GitHub
    /// Enterprise Server (`client::graphql_endpoint`).
    pub(crate) fn of(host: &ngt_proto::Host) -> &'static Queries {
        if host.is_github_com() || client::is_ghe_com(host) {
            &WITH_STACKS
        } else {
            &NO_STACKS
        }
    }
}

pub struct GitHub {
    client: Client,
    /// A slow batch falls back to single details for this connection.
    detail_singles: std::sync::atomic::AtomicBool,
    /// Picked once from the client's host.
    queries: &'static Queries,
    /// The host has no `ISSUE_ADVANCED` search (NEX-76), learned once.
    basic_search: std::sync::atomic::AtomicBool,
    /// Each version's own change read in this session (NEX-247).
    own: compare::OwnMemo,
    /// Pushed commits per PR query for a repo, by node ID, after a query
    /// that GitHub stopped as too slow (NEX-358).
    push_batch: std::sync::Mutex<std::collections::HashMap<String, usize>>,
    /// Blobs per query for a repo, by name, after a query that asked too
    /// much (NEX-365).
    blob_batch: std::sync::Mutex<std::collections::HashMap<String, usize>>,
}

impl GitHub {
    pub fn new(client: Client) -> Self {
        Self {
            queries: Queries::of(client.host()),
            client,
            detail_singles: std::sync::atomic::AtomicBool::new(false),
            basic_search: std::sync::atomic::AtomicBool::new(false),
            own: compare::OwnMemo::default(),
            push_batch: std::sync::Mutex::default(),
            blob_batch: std::sync::Mutex::default(),
        }
    }

    /// One search page. A host without `ISSUE_ADVANCED` gets the basic
    /// search from then on; a boolean query cannot run there.
    async fn search_page(
        &self,
        query: &str,
        first: u64,
        after: &Option<String>,
    ) -> Result<client::Answer<search::SearchData>> {
        self.search_page_of(self.queries.search, query, first, after)
            .await
    }

    /// `search_page` for any search document: the PR list's or the
    /// issue tabs' (NEX-421).
    async fn search_page_of<T: serde::de::DeserializeOwned>(
        &self,
        document: &str,
        query: &str,
        first: u64,
        after: &Option<String>,
    ) -> Result<client::Answer<T>> {
        use std::sync::atomic::Ordering;
        let vars = serde_json::json!({ "q": query, "first": first, "after": after });
        if !self.basic_search.load(Ordering::Relaxed) {
            match self
                .client
                .graphql_partial::<T>(document, vars.clone())
                .await
            {
                Err(Error::Host { message, .. }) if message.contains("ISSUE_ADVANCED") => {
                    tracing::info!("the host has no ISSUE_ADVANCED search; using ISSUE");
                    self.basic_search.store(true, Ordering::Relaxed);
                }
                other => return other,
            }
        }
        if search::is_boolean(query) {
            return Err(Error::Usage(
                "this host's search does not read OR or parentheses; \
                 change the section's query"
                    .into(),
            ));
        }
        self.client
            .graphql_partial::<T>(&search::basic_query(document), vars)
            .await
    }
}

const VIEWER: &str = "query { viewer { login databaseId } }";

#[derive(Deserialize)]
struct ViewerData {
    viewer: ViewerNode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewerNode {
    login: String,
    database_id: Option<u64>,
}

impl Provider for GitHub {
    fn graphql_budget(&self) -> Option<ngt_core::provider::Budget> {
        self.client.graphql_budget()
    }

    async fn viewer(&self) -> Result<Viewer> {
        let answer = self
            .client
            .graphql::<ViewerData>(VIEWER, serde_json::json!({}))
            .await?;
        let v = answer.data.viewer;
        let user_db_id = v
            .database_id
            .filter(|id| *id > 0)
            .ok_or_else(|| Error::Host {
                host: self.client.host().to_string(),
                message: "viewer has no database ID".into(),
            })?;
        Ok(Viewer {
            account: AccountId {
                host: self.client.host().clone(),
                user_db_id,
            },
            login: v.login,
            scopes: answer.scopes,
        })
    }

    async fn pr_detail(&self, node_id: &str) -> Result<ngt_core::cache::PrDetailRecord> {
        let answer = self
            .client
            .graphql::<detail::DetailData>(
                self.queries.detail,
                serde_json::json!({ "id": node_id }),
            )
            .await?;
        let stack = detail::stack_id(&answer.data);
        let (d, left) = detail::to_record(self.client.host(), answer.data)?;
        let d = detail::more(&self.client, d, left).await?;
        detail::stack_base(&self.client, d, stack).await
    }

    async fn pr_details(
        &self,
        ids: &[String],
    ) -> Result<Vec<Result<ngt_core::cache::PrDetailRecord>>> {
        use std::sync::atomic::Ordering;
        if ids.len() > ngt_core::provider::DETAIL_BATCH {
            return Err(Error::Usage(
                "a detail batch holds at most three PRs".into(),
            ));
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        if ids.len() > 1 && !self.detail_singles.load(Ordering::Relaxed) {
            let answer = self
                .client
                .graphql::<detail::BatchData>(
                    self.queries.detail_batch,
                    serde_json::json!({"ids": ids}),
                )
                .await;
            match answer {
                Ok(answer) => {
                    if answer.data.nodes.len() != ids.len()
                        || answer.data.nodes.iter().zip(ids).any(|(node, id)| {
                            node.as_ref().is_some_and(|n| {
                                n.get("id").and_then(|v| v.as_str()) != Some(id.as_str())
                            })
                        })
                    {
                        return Err(Error::Host {
                            host: self.client.host().to_string(),
                            message: "detail batch identities do not match the request".into(),
                        });
                    }
                    let mut rows = Vec::with_capacity(ids.len());
                    for node in answer.data.nodes {
                        let data = detail::DetailData { node };
                        let stack = detail::stack_id(&data);
                        let row = match detail::to_record(self.client.host(), data) {
                            Ok((d, left)) => match detail::more(&self.client, d, left).await {
                                Ok(d) => detail::stack_base(&self.client, d, stack).await,
                                Err(e) => Err(e),
                            },
                            Err(e) => Err(e),
                        };
                        if row.as_ref().is_err_and(ngt_core::provider::stops_batch) {
                            return Err(row.expect_err("checked"));
                        }
                        rows.push(row);
                    }
                    return Ok(rows);
                }
                // An organization keeps one of them from the token: read
                // them one by one, so only its row fails (NEX-400).
                Err(e) if e.is_org_denial() => {}
                Err(e) if e.stops_all() || e.is_transient() => return Err(e),
                Err(e) if client::asked_too_much(&e) => {
                    self.detail_singles.store(true, Ordering::Relaxed);
                }
                // A missing or forbidden node can fail the whole query.
                // Isolate it with at most three serial reads.
                Err(Error::NotFound { .. } | Error::Host { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        let mut rows = Vec::with_capacity(ids.len());
        for id in ids {
            let row = self.pr_detail(id).await;
            if row.as_ref().is_err_and(ngt_core::provider::stops_batch) {
                return Err(row.expect_err("checked"));
            }
            rows.push(row);
        }
        Ok(rows)
    }

    async fn pr_by_number(
        &self,
        full_name: &str,
        number: u64,
    ) -> Result<ngt_core::cache::PrDetailRecord> {
        let (owner, name) = full_name
            .split_once('/')
            .ok_or_else(|| Error::Usage(format!("`{full_name}` is not owner/repo")))?;
        let answer = self
            .client
            .graphql::<detail::ByNumberData>(
                self.queries.by_number,
                serde_json::json!({ "owner": owner, "name": name, "number": number }),
            )
            .await?;
        let data: detail::DetailData = answer.data.into();
        let stack = detail::stack_id(&data);
        let (d, left) = detail::to_record(self.client.host(), data)?;
        let d = detail::more(&self.client, d, left).await?;
        detail::stack_base(&self.client, d, stack).await
    }

    async fn waiting_workflows(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<ngt_core::provider::Waiting>> {
        checks::waiting_of(&self.client, node_ids).await
    }

    async fn review_asks(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<ngt_core::provider::ReviewAsks>> {
        asks::asks_of(&self.client, node_ids).await
    }

    async fn since_my_reviews(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<ngt_core::provider::SinceMyReview>> {
        review_since::since_of(&self.client, node_ids).await
    }

    async fn issue_links(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<ngt_core::provider::IssueLinks>> {
        links::links_of(&self.client, node_ids).await
    }

    async fn pr_rollups(&self, node_ids: &[String]) -> Result<ngt_core::provider::Rollups> {
        links::rollups_of(&self.client, node_ids).await
    }

    async fn my_teams(&self, login: &str) -> Result<Option<Vec<String>>> {
        asks::teams_of(&self.client, login).await
    }

    async fn prs_by_id(&self, node_ids: &[String]) -> Result<Vec<ngt_core::cache::PrRecord>> {
        search::by_ids(&self.client, self.queries.by_ids, node_ids).await
    }

    async fn pr_states(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<(String, Option<ngt_proto::PrState>)>> {
        states::states_of(&self.client, node_ids).await
    }

    async fn repo_activity(
        &self,
        repo_db_id: u64,
        after: Option<String>,
        etag: Option<String>,
    ) -> Result<ngt_core::events::ActivityPage> {
        activity::page(&self.client, repo_db_id, after, etag).await
    }

    async fn repo(&self, full_name: &str) -> Result<ngt_core::cache::RepoRecord> {
        activity::repo(&self.client, full_name).await
    }

    async fn pr_diff(
        &self,
        full_name: &str,
        number: u64,
        started_ms: i64,
    ) -> Result<ngt_core::diff::PrDiff> {
        files::pr_diff(&self.client, full_name, number, started_ms).await
    }

    async fn viewed_files(
        &self,
        full_name: &str,
        number: u64,
        started_ms: i64,
    ) -> Result<(
        ngt_core::diff::ViewedFiles,
        Option<ngt_core::files::FileList>,
    )> {
        viewed::viewed_files(&self.client, full_name, number, started_ms).await
    }

    async fn pr_files(
        &self,
        node_ids: &[String],
        started_ms: i64,
    ) -> Result<Vec<(String, ngt_core::files::FileList)>> {
        file_lists::file_lists(&self.client, node_ids, started_ms).await
    }

    async fn since_review(
        &self,
        node_id: &str,
        reviewed: &ngt_core::review::ReviewedAt,
    ) -> Result<ngt_core::review::SinceReview> {
        since::since_review(&self.client, node_id, reviewed).await
    }

    async fn pr_commits(
        &self,
        node_id: &str,
        started_ms: i64,
    ) -> Result<ngt_core::xray::CommitList> {
        commits::pr_commits(&self.client, node_id, started_ms).await
    }

    async fn compare_versions(
        &self,
        ask: &ngt_core::xray::compare::Ask,
        started_ms: i64,
    ) -> Result<ngt_core::xray::compare::Compare> {
        compare::compare_versions(&self.client, &self.own, ask, started_ms).await
    }

    async fn commit_files(
        &self,
        full_name: &str,
        oid: &str,
        started_ms: i64,
    ) -> Result<ngt_core::xray::CommitFiles> {
        commits::commit_files(&self.client, full_name, oid, started_ms).await
    }

    async fn path_facts(&self, full_name: &str, path: &str) -> Result<ngt_core::xray::path::Facts> {
        paths::facts(&self.client, full_name, path).await
    }

    async fn merged_with_files(
        &self,
        full_name: &str,
        branch: &str,
        from_ms: i64,
        to_ms: i64,
        after: Option<String>,
    ) -> Result<ngt_core::xray::path::MergedPage> {
        paths::merged_with_files(&self.client, full_name, branch, from_ms, to_ms, after).await
    }

    async fn write_context(
        &self,
        node_id: &str,
        login: Option<&str>,
    ) -> Result<ngt_core::review::WriteContext> {
        let answer = self
            .client
            .graphql::<write::ContextData>(
                write::CONTEXT,
                serde_json::json!({ "id": node_id, "login": login }),
            )
            .await?;
        write::to_context(self.client.host(), self.queries.stacks, answer.data)
    }

    async fn write(&self, w: &ngt_core::review::Write) -> Result<()> {
        let (query, variables, field) = write::mutation(w)?;
        let answer = self
            .client
            .mutate::<serde_json::Value>(query, variables)
            .await?;
        write::check_answer(self.client.host(), &answer.data, field)
    }

    async fn main_history(
        &self,
        repo_node_id: &str,
        after: Option<String>,
    ) -> Result<ngt_core::landed::MainHistory> {
        landed::history(&self.client, repo_node_id, after).await
    }

    async fn history_from(
        &self,
        repo_node_id: &str,
        oid: &str,
        after: Option<String>,
    ) -> Result<Option<ngt_core::landed::HistoryPage>> {
        landed::history_from(&self.client, repo_node_id, oid, after).await
    }

    async fn ancestors(&self, repo_node_id: &str, oid: &str) -> Result<Option<Vec<String>>> {
        landed::ancestors(&self.client, repo_node_id, oid).await
    }

    async fn merged_prs_between(
        &self,
        full_name: &str,
        branch: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<ngt_core::landed::MergedPrs> {
        landed::merged_between(&self.client, full_name, branch, from_ms, to_ms).await
    }

    async fn merged_prs(
        &self,
        repo_node_id: &str,
        branch: &str,
        since_ms: i64,
    ) -> Result<ngt_core::landed::MergedPrs> {
        landed::merged(&self.client, repo_node_id, branch, since_ms).await
    }

    async fn commit_prs(
        &self,
        repo_node_id: &str,
        branch: &str,
        oids: &[String],
    ) -> Result<Vec<ngt_core::landed::CommitPr>> {
        landed::commit_prs(&self.client, repo_node_id, branch, oids).await
    }

    async fn merged_pr_sizes(
        &self,
        repo_node_id: &str,
        numbers: &[u64],
    ) -> Result<Vec<ngt_core::landed::PrSize>> {
        landed::merged_pr_sizes(&self.client, repo_node_id, numbers).await
    }

    async fn merged_pr_closes(
        &self,
        repo_node_id: &str,
        numbers: &[u64],
    ) -> Result<ngt_core::landed::ClosesRead> {
        landed::merged_pr_closes(&self.client, repo_node_id, numbers).await
    }

    async fn push_prs(
        &self,
        repo_node_id: &str,
        pushes: &[ngt_core::events::PushToRead],
        budget: std::time::Duration,
    ) -> Result<ngt_core::events::PushPrs> {
        let batch = || {
            self.push_batch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let mut size = batch()
            .get(repo_node_id)
            .copied()
            .unwrap_or(landed::PUSHES_PER_QUERY);
        let got = landed::push_prs(&self.client, repo_node_id, pushes, budget, &mut size).await;
        if size < landed::PUSHES_PER_QUERY {
            batch().insert(repo_node_id.to_owned(), size);
        }
        got
    }

    async fn run_attempt(
        &self,
        repo_db_id: u64,
        run_id: u64,
        attempt: u32,
    ) -> Result<ngt_core::landed::RunAttempt> {
        landed::run_attempt(&self.client, repo_db_id, run_id, attempt).await
    }

    async fn attempt_jobs(&self, repo_db_id: u64, run_id: u64, attempt: u32) -> Result<u64> {
        landed::attempt_jobs(&self.client, repo_db_id, run_id, attempt).await
    }

    async fn commit_rollups(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> Result<Vec<ngt_core::landed::RollupRead>> {
        rollups::states(&self.client, repo_node_id, oids).await
    }

    async fn rollup_contexts(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> Result<ngt_core::landed::CommitContexts> {
        rollups::contexts(&self.client, repo_node_id, oids).await
    }

    async fn branch_tip(
        &self,
        repo_node_id: &str,
        branch: &str,
    ) -> Result<Option<ngt_core::origin::BranchTip>> {
        rollups::branch_tip(&self.client, repo_node_id, branch).await
    }

    async fn branch_merge_base(
        &self,
        repo_db_id: u64,
        branch: &str,
        head: &str,
    ) -> Result<Option<ngt_core::drift::MergeBase>> {
        drift::branch_merge_base(&self.client, repo_db_id, branch, head).await
    }

    async fn workflow_runs(
        &self,
        repo_db_id: u64,
        event: &str,
        branch: &str,
        from_day: &str,
        page: u32,
        etag: Option<String>,
    ) -> Result<ngt_core::landed::RunsPage> {
        landed::runs(
            &self.client,
            repo_db_id,
            event,
            branch,
            from_day,
            page,
            etag,
        )
        .await
    }

    async fn tags(&self, repo_node_id: &str, from_ms: i64) -> Result<ngt_core::landed::TagList> {
        landed::tags(&self.client, repo_node_id, from_ms).await
    }

    async fn blobs(
        &self,
        full_name: &str,
        oids: &[String],
    ) -> Result<Vec<(String, Option<ngt_core::diff::Blob>)>> {
        blobs::blobs(&self.client, full_name, oids).await
    }

    async fn blobs_at(
        &self,
        full_name: &str,
        at: &[ngt_core::xray::version_diff::BlobAt],
    ) -> Result<Vec<ngt_core::xray::version_diff::Fetched>> {
        let batch = || {
            self.blob_batch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        let mut size = batch().get(full_name).copied().unwrap_or(blobs::AT_BATCH);
        let got = blobs::blobs_at(&self.client, full_name, at, &mut size).await;
        if size < blobs::AT_BATCH {
            batch().insert(full_name.to_owned(), size);
        }
        got
    }

    async fn own_change(
        &self,
        repo_db_id: u64,
        base: &str,
        head: &str,
    ) -> Result<std::sync::Arc<ngt_core::xray::compare::OwnChange>> {
        self.own.read(&self.client, repo_db_id, base, head).await
    }

    async fn run_of_job(&self, full_name: &str, job_id: u64) -> Result<ngt_core::rerun::RunInfo> {
        actions::run_of_job(&self.client, full_name, job_id).await
    }

    async fn run_info(&self, full_name: &str, run_id: u64) -> Result<ngt_core::rerun::RunInfo> {
        actions::run(&self.client, full_name, run_id).await
    }

    async fn failed_jobs(&self, full_name: &str, run_id: u64) -> Result<Vec<String>> {
        actions::failed_jobs(&self.client, full_name, run_id).await
    }

    async fn run_jobs(
        &self,
        full_name: &str,
        run_id: u64,
    ) -> Result<Vec<ngt_core::rerun::JobInfo>> {
        actions::run_jobs(&self.client, full_name, run_id).await
    }

    async fn runs_for_head(
        &self,
        full_name: &str,
        head_sha: &str,
    ) -> Result<Vec<ngt_core::rerun::RunInfo>> {
        actions::runs_for_head(&self.client, full_name, head_sha).await
    }

    async fn rerun_failed(&self, full_name: &str, run_id: u64) -> Result<()> {
        actions::rerun_failed(&self.client, full_name, run_id).await
    }

    async fn job_log(&self, full_name: &str, job_id: u64) -> Result<ngt_core::ci::JobLog> {
        self.client.job_log(full_name, job_id).await
    }

    async fn check_annotations(
        &self,
        full_name: &str,
        check_run_id: u64,
    ) -> Result<Vec<ngt_core::failures::Annotation>> {
        actions::check_annotations(&self.client, full_name, check_run_id).await
    }

    async fn ci_retention(&self, full_name: &str) -> Result<Option<u32>> {
        #[derive(Deserialize)]
        struct Retention {
            days: u32,
        }
        let name = files::checked_name(full_name)?;
        let path = format!("/repos/{name}/actions/permissions/artifact-and-log-retention");
        match self.client.rest_get::<Retention>(&path).await {
            Ok((r, _)) if (1..=400).contains(&r.days) => Ok(Some(r.days)),
            Ok(_) => Err(Error::Host {
                host: self.client.host().to_string(),
                message: "the retention answer is out of range".into(),
            }),
            // Not readable with this token: the caller falls back.
            Err(Error::Host { message, .. }) if message.starts_with("HTTP 403") => Ok(None),
            Err(Error::NotFound { .. } | Error::Auth { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn merge_base(&self, repo_db_id: u64, a: &str, b: &str) -> Result<String> {
        landed::merge_base(&self.client, repo_db_id, a, b).await
    }

    async fn search_issues_paged(
        &self,
        query: &str,
        paging: Paging<'_, ngt_core::issues::IssueRecord>,
    ) -> Result<ngt_core::issues::IssueSearch> {
        issues::search(self, query, paging).await
    }

    async fn triage_repos(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<Option<ngt_core::triage::TriageRepo>>> {
        triage::repos(&self.client, self.queries.triage_repos, node_ids).await
    }

    async fn saved_replies(&self) -> Result<Vec<(String, String)>> {
        triage::saved_replies(&self.client).await
    }

    async fn triage_issues(
        &self,
        ask: &ngt_core::triage::RepoAsk,
    ) -> Result<ngt_core::triage::RepoRead> {
        triage::issues(&self.client, self.queries.triage_issues, ask).await
    }

    async fn issue_detail(&self, node_id: &str) -> Result<ngt_core::issues::IssueDetailRecord> {
        issues::detail(&self.client, self.queries.issue_detail, node_id).await
    }

    async fn issue_by_number(
        &self,
        full_name: &str,
        number: u64,
    ) -> Result<ngt_core::issues::IssueDetailRecord> {
        issues::by_number(
            &self.client,
            self.queries.issue_by_number,
            full_name,
            number,
        )
        .await
    }

    async fn issue_related(&self, node_id: &str) -> Result<ngt_core::issues::IssueRelated> {
        issues::related(&self.client, self.queries.issue_related, node_id).await
    }

    async fn issue_write_context(
        &self,
        ask: &ngt_core::issue_writes::Ask,
    ) -> Result<ngt_core::issue_writes::Context> {
        issue_write::context(&self.client, ask).await
    }

    async fn issue_write(&self, issue: &str, step: &ngt_core::issue_writes::Step) -> Result<()> {
        let (query, variables, field) = issue_write::mutation(issue, step);
        let answer = self
            .client
            .mutate::<serde_json::Value>(query, variables)
            .await?;
        write::check_answer(self.client.host(), &answer.data, field)
    }

    async fn search_prs_paged(&self, query: &str, paging: Paging<'_>) -> Result<SearchResult> {
        let host = self.client.host().clone();
        let mut prs = Vec::new();
        let mut after: Option<String> = None;
        let mut total = 0;
        let mut pages_complete = false;
        // Cursor pages are not one snapshot: a PR can move across a page
        // boundary while we read. If the total changes or a PR repeats, the
        // result is marked incomplete, so it cannot prune the section.
        let mut stable = true;
        let mut seen = std::collections::HashSet::new();
        // PRs an organization kept from the token (NEX-63): the rest stay.
        let mut denied: Vec<access::Denied> = Vec::new();
        let mut hidden_rows = 0_u64;
        // Enough pages for GitHub's cap at the smallest page size.
        let max_pages = search::RESULT_CAP.div_ceil(search::MIN_PAGE_SIZE);
        let mut size = search::PAGE_SIZE;
        let mut pages = 0_u64;
        // A smaller first page comes sooner (NEX-169); one more page at most.
        let mut first_page = paging
            .first
            .map(|n| n.clamp(search::MIN_PAGE_SIZE, search::PAGE_SIZE));
        for _ in 0..=max_pages {
            let first = first_page.map_or(size, |n| n.min(size));
            // A page GitHub stopped for asking too much: the same cursor,
            // half as many PRs, and that size from then on (NEX-99).
            let answer = match self.search_page(query, first, &after).await {
                Err(e) if client::asked_too_much(&e) && first > search::MIN_PAGE_SIZE => {
                    size = (first / 2).max(search::MIN_PAGE_SIZE);
                    first_page = None;
                    tracing::warn!(
                        first = size,
                        "search page asked too much; reading fewer PRs per page"
                    );
                    continue;
                }
                other => other?,
            };
            first_page = None;
            denied.extend(answer.denied);
            let page = answer.data.search;
            hidden_rows =
                hidden_rows.saturating_add(search::denied_rows(&answer.denied_paths, &page) as u64);
            if after.is_some() && page.issue_count != total {
                stable = false;
            }
            total = page.issue_count;
            let next = page
                .page_info
                .has_next_page
                .then(|| page.page_info.end_cursor.clone());
            let start = prs.len();
            for pr in search::to_records(&host, page)? {
                if seen.insert(pr.node_id.clone()) {
                    prs.push(pr);
                } else {
                    stable = false;
                }
            }
            if let Some(each) = paging.each {
                each(&prs[start..]);
            }
            pages += 1;
            match next {
                None => {
                    pages_complete = true;
                    break;
                }
                Some(None) => {
                    return Err(Error::Host {
                        host: host.to_string(),
                        message: "search says there is a next page but gives no cursor".into(),
                    });
                }
                Some(cursor) => {
                    if pages >= paging.pages.unwrap_or(u64::MAX).max(1) {
                        break;
                    }
                    after = cursor;
                }
            }
        }
        // Complete only if we read every page, GitHub's cap did not cut
        // the result, and no organization hid a PR. Only a complete result
        // may prune a section.
        // The terminal cursor does not prove that the host returned every
        // match. Count visible PRs and distinct, explicitly denied rows.
        let counted = (prs.len() as u64).saturating_add(hidden_rows);
        let read_all = pages_complete && stable && total <= search::RESULT_CAP && counted == total;
        Ok(SearchResult {
            prs,
            complete: read_all && denied.is_empty(),
            total,
            hidden: denied.first().map(|d| d.hidden(&host, denied.len() as u64)),
            read_all,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ngt_core::provider::Provider;
    use ngt_proto::Host;
    use secrecy::SecretString;
    use serde_json::{Value, json};

    use super::*;

    /// NEX-193: github.com and GHE.com have native stacks; every other
    /// host is a GitHub Enterprise Server, which has none.
    #[test]
    fn the_host_picks_its_queries() {
        for (name, want) in [
            ("github.com", &WITH_STACKS),
            ("acme.ghe.com", &WITH_STACKS),
            ("git.corp:8443", &NO_STACKS),
            ("github.corp.example", &NO_STACKS),
            ("ghe.com.corp.example", &NO_STACKS),
        ] {
            let host = Host::parse(name).unwrap();
            let client = Client::new(host, SecretString::from("t".to_owned())).unwrap();
            let gh = GitHub::new(client);
            assert!(std::ptr::eq(gh.queries, want), "{name}");
        }
    }

    /// The queries without stacks are the others less the stack fragment
    /// and its spread, and `runAttempt` (NEX-406), and nothing else: both
    /// kinds of host get the same fields otherwise (NEX-193).
    #[test]
    fn the_queries_without_stacks_lack_only_the_stack() {
        let place = include_str!("stack_place.graphql");
        let layers = include_str!("stack_layers.graphql");
        for (with, without, name, fragment) in [
            (WITH_STACKS.search, NO_STACKS.search, "StackPlace", place),
            (WITH_STACKS.by_ids, NO_STACKS.by_ids, "StackPlace", place),
            (WITH_STACKS.detail, NO_STACKS.detail, "StackLayers", layers),
            (
                WITH_STACKS.detail_batch,
                NO_STACKS.detail_batch,
                "StackLayers",
                layers,
            ),
            (
                WITH_STACKS.by_number,
                NO_STACKS.by_number,
                "StackLayers",
                layers,
            ),
        ] {
            let spread = format!(" ...{name}");
            assert_eq!(with.matches(&spread).count(), 1, "{with}");
            assert_eq!(with.matches(fragment).count(), 1, "{with}");
            let attempts = with.matches(" runAttempt").count();
            assert_eq!(attempts, usize::from(name == "StackLayers"), "{with}");
            assert_eq!(
                with.replace(&spread, "")
                    .replace(fragment, "")
                    .replace(" runAttempt", ""),
                without
            );
        }
        // The page of checks differs by `runAttempt` alone.
        assert_eq!(WITH_STACKS.checks_page.matches(" runAttempt").count(), 1);
        assert_eq!(
            WITH_STACKS.checks_page.replace(" runAttempt", ""),
            NO_STACKS.checks_page
        );
    }

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// Answers each request with a real answer and keeps its query. For a
    /// host without stacks (`stacks: false`) the answers have none.
    struct Host_ {
        stacks: bool,
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl Host_ {
        fn pr(&self, mut pr: Value) -> Value {
            if !self.stacks {
                let pr = pr.as_object_mut().unwrap();
                pr.remove("stack").unwrap();
                pr.remove("stackEntry").unwrap();
            }
            pr
        }

        fn respond(&self, req: &httpmock::HttpMockRequest) -> httpmock::HttpMockResponse {
            let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
            let q = body["query"].as_str().unwrap().to_owned();
            self.seen.lock().unwrap().push(q.clone());
            // cli/cli#14453: layer 4 of a native stack of 7.
            let stacked = || {
                let a = fixture("pr_detail_cli_14453_stack.json");
                self.pr(a["data"]["repository"]["pullRequest"].clone())
            };
            let listed = || {
                let a = fixture("list_mergeable_states.json");
                let nodes = a["data"]["nodes"].as_array().unwrap().clone();
                Value::Array(nodes.into_iter().map(|n| self.pr(n)).collect())
            };
            let data = if q.contains("search(") {
                json!({ "search": { "issueCount": 3, "nodes": listed(),
                    "pageInfo": { "hasNextPage": false, "endCursor": null } } })
            } else if q.contains("nodes(ids:") {
                json!({ "nodes": listed() })
            } else if q.contains("pullRequest(number:") {
                json!({ "repository": { "pullRequest": stacked() } })
            } else if q.contains("assignableUsers") {
                let a = fixture("write_sandbox_answers.json");
                a["context_squash_only"]["data"].clone()
            } else if q.contains("...Detail") {
                json!({ "node": stacked() })
            } else if q.contains("PullRequestStack") {
                fixture("stack_base_cli_14457.json")["data"].clone()
            } else {
                return httpmock::HttpMockResponse::builder().status(400).build();
            };
            httpmock::HttpMockResponse::builder()
                .status(200)
                .body(json!({ "data": data }).to_string())
                .build()
        }
    }

    /// Every read that names a stack, on `host`: the stack each one
    /// stored, whether the write context says the host has no stacks,
    /// and the queries sent.
    async fn read_all(
        host: Option<&str>,
    ) -> (
        Vec<Option<Option<ngt_core::stack::Place>>>,
        bool,
        Vec<String>,
    ) {
        let server = httpmock::MockServer::start_async().await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let host_ = Host_ {
            stacks: host.is_none(),
            seen: seen.clone(),
        };
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.respond_with(move |req| host_.respond(req));
            })
            .await;
        let pacing = Pacing {
            min_gap: std::time::Duration::ZERO,
            retries: 0,
            mutation_gap: std::time::Duration::ZERO,
            ..Pacing::default()
        };
        let endpoint = format!("{}/graphql", server.base_url());
        let token = SecretString::from("t".to_owned());
        let client = match host {
            None => Client::for_local_test(&endpoint, token, pacing),
            Some(h) => Client::for_local_test_as(Host::parse(h).unwrap(), &endpoint, token, pacing),
        };
        let gh = GitHub::new(client.unwrap());
        let stack = |d: &ngt_core::cache::PrRecord| d.details.as_ref().unwrap().stack.clone();
        let mut stacks = Vec::new();
        let listed = gh.search_prs("is:pr").await.unwrap().prs;
        stacks.extend(listed.iter().map(stack));
        let ids: Vec<String> = listed.iter().map(|p| p.node_id.clone()).collect();
        stacks.extend(gh.prs_by_id(&ids).await.unwrap().iter().map(stack));
        let d = gh.pr_detail("PR_kwDODKw3uc8AAAABGLgDqw").await.unwrap();
        stacks.push(stack(&d.pr));
        let d = gh.pr_by_number("cli/cli", 14453).await.unwrap();
        stacks.push(stack(&d.pr));
        let ctx = gh
            .write_context("PR_kwDODKw3uc8AAAABGLgDqw", None)
            .await
            .unwrap();
        let queries = seen.lock().unwrap().clone();
        (stacks, ctx.merge.unwrap().no_stacks, queries)
    }

    /// NEX-193: GitHub Enterprise Server refuses a whole query that names
    /// `stack`, `stackEntry` or `PullRequestStack`. ngt never sends one
    /// there: the list, the detail and a merge load, and each stack stays
    /// unknown, never "not in a stack". The stack base is never asked.
    /// Nor is a check's `runAttempt`, which GHES 3.19 to 3.21 refuse
    /// (NEX-406).
    #[tokio::test]
    async fn a_server_is_never_asked_for_stacks() {
        let (stacks, no_stacks, queries) = read_all(Some("git.corp:8443")).await;
        assert_eq!(queries.len(), 5, "{queries:#?}");
        for q in &queries {
            // Comments are not fields: drop them.
            let fields: String = q.lines().map(|l| l.split('#').next().unwrap()).collect();
            assert!(!fields.to_lowercase().contains("stack"), "{q}");
            assert!(!fields.contains("runAttempt"), "{q}");
        }
        assert_eq!(stacks.len(), 8);
        assert!(stacks.iter().all(Option::is_none), "{stacks:?}");
        assert!(no_stacks);
    }

    /// github.com is asked what it was asked before NEX-193: each stack,
    /// and the stack base of a layer above it.
    #[tokio::test]
    async fn github_com_is_asked_for_stacks() {
        let (stacks, no_stacks, queries) = read_all(None).await;
        assert!(!no_stacks);
        assert!(stacks.iter().all(Option::is_some), "{stacks:?}");
        let has = |s: &str| queries.iter().filter(|q| q.contains(s)).count();
        assert_eq!(has("...StackPlace"), 2, "the search and BY_IDS");
        assert_eq!(has("...StackLayers"), 2, "the detail by ID and by number");
        assert_eq!(
            has("... on PullRequestStack"),
            2,
            "each detail's stack base"
        );
    }
}
