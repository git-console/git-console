//! GitHub provider (ADRs 0008, 0013): our own small GraphQL client.

pub mod access;
pub mod actions;
pub mod activity;
pub mod auth;
pub mod blobs;
pub mod checks;
pub mod client;
#[cfg(test)]
mod contract;
pub mod detail;
pub mod file_lists;
pub mod files;
mod gate;
pub mod landed;
pub mod search;
pub mod since;
pub mod states;
mod time;
pub mod viewed;
pub mod write;

use ngt_core::provider::{Paging, Provider, SearchResult, Viewer};
use ngt_core::{Error, Result};
use ngt_proto::AccountId;
use serde::Deserialize;

pub use client::{Client, Pacing};

pub struct GitHub {
    client: Client,
    /// The host has no `ISSUE_ADVANCED` search (NEX-76), learned once.
    basic_search: std::sync::atomic::AtomicBool,
}

impl GitHub {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            basic_search: std::sync::atomic::AtomicBool::new(false),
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
        use std::sync::atomic::Ordering;
        let vars = serde_json::json!({ "q": query, "first": first, "after": after });
        if !self.basic_search.load(Ordering::Relaxed) {
            match self
                .client
                .graphql_partial::<search::SearchData>(search::QUERY, vars.clone())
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
            .graphql_partial::<search::SearchData>(&search::basic_query(), vars)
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
            .graphql::<detail::DetailData>(detail::QUERY, serde_json::json!({ "id": node_id }))
            .await?;
        let stack = detail::stack_id(&answer.data);
        let (d, read) = detail::to_record(self.client.host(), answer.data)?;
        let d = detail::more_checks(&self.client, d, read).await?;
        detail::stack_base(&self.client, d, stack).await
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
                detail::BY_NUMBER,
                serde_json::json!({ "owner": owner, "name": name, "number": number }),
            )
            .await?;
        let data: detail::DetailData = answer.data.into();
        let stack = detail::stack_id(&data);
        let (d, read) = detail::to_record(self.client.host(), data)?;
        let d = detail::more_checks(&self.client, d, read).await?;
        detail::stack_base(&self.client, d, stack).await
    }

    async fn waiting_workflows(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<ngt_core::provider::Waiting>> {
        checks::waiting_of(&self.client, node_ids).await
    }

    async fn prs_by_id(&self, node_ids: &[String]) -> Result<Vec<ngt_core::cache::PrRecord>> {
        search::by_ids(&self.client, node_ids).await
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
        write::to_context(self.client.host(), answer.data)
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

    async fn run_of_job(&self, full_name: &str, job_id: u64) -> Result<ngt_core::rerun::RunInfo> {
        actions::run_of_job(&self.client, full_name, job_id).await
    }

    async fn run_info(&self, full_name: &str, run_id: u64) -> Result<ngt_core::rerun::RunInfo> {
        actions::run(&self.client, full_name, run_id).await
    }

    async fn failed_jobs(&self, full_name: &str, run_id: u64) -> Result<Vec<String>> {
        actions::failed_jobs(&self.client, full_name, run_id).await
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
        // Enough pages for GitHub's cap at the smallest page size.
        let max_pages = search::RESULT_CAP.div_ceil(search::MIN_PAGE_SIZE);
        let mut size = search::PAGE_SIZE;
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
                Some(cursor) => after = cursor,
            }
        }
        // Complete only if we read every page, GitHub's cap did not cut
        // the result, and no organization hid a PR. Only a complete result
        // may prune a section.
        let read_all = pages_complete && stable && total <= search::RESULT_CAP;
        Ok(SearchResult {
            prs,
            complete: read_all && denied.is_empty(),
            total,
            hidden: denied.first().map(|d| d.hidden(&host, denied.len() as u64)),
            read_all,
        })
    }
}
