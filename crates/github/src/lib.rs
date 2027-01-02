//! GitHub provider (ADRs 0008, 0013): our own small GraphQL client.

pub mod access;
pub mod actions;
pub mod activity;
pub mod asks;
pub mod auth;
pub mod blame;
pub mod blobs;
pub mod census;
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
mod notices;
mod oid;
mod page_size;
pub mod paths;
pub mod reverts;
pub mod review_since;
pub mod review_waits;
pub mod rollups;
pub mod search;
pub mod since;
pub mod states;
mod time;
pub mod triage;
pub mod viewed;
pub mod write;

use gic_core::provider::{Paging, Provider, SearchResult, Viewer};
use gic_core::{Error, Result};
use gic_proto::AccountId;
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
    /// The next page of a commit's checks (NEX-406): GHES 3.19 to 3.21
    /// have no `runAttempt`.
    pub checks_page: &'static str,
    /// The Triage tab's repo facts (NEX-424): GHES has no
    /// `issueCreationPolicy`.
    pub triage_repos: &'static str,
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
    checks_page: checks::PAGE,
    triage_repos: triage::REPOS,
    stacks: true,
};

/// GitHub Enterprise Server: without stacks.
pub(crate) static NO_STACKS: Queries = Queries {
    search: search::QUERY_NO_STACK,
    by_ids: search::BY_IDS_NO_STACK,
    detail: detail::QUERY_NO_STACK,
    detail_batch: detail::BATCH_NO_STACK,
    by_number: detail::BY_NUMBER_NO_STACK,
    checks_page: checks::PAGE_SERVER,
    triage_repos: triage::REPOS_SERVER,
    stacks: false,
};

impl Queries {
    /// Every host that is not github.com or GHE.com is a GitHub
    /// Enterprise Server (`client::graphql_endpoint`).
    pub(crate) fn of(host: &gic_proto::Host) -> &'static Queries {
        if is_server(host) {
            &NO_STACKS
        } else {
            &WITH_STACKS
        }
    }
}

/// Every host that is not github.com or GHE.com is a GitHub Enterprise
/// Server.
fn is_server(host: &gic_proto::Host) -> bool {
    !(host.is_github_com() || client::is_ghe_com(host))
}

/// The issue reads that differ by host and, on a GitHub Enterprise
/// Server, by its version (#614): the issue tabs' search, an issue's
/// detail by node ID and by number (NEX-421), what an issue names
/// (NEX-423) and the Triage tab's issue pages (NEX-424). GHES has no
/// full dependency summary, no blockers and no suggestions; 3.19 and
/// 3.20 have no issue fields, and 3.21 has no multi select field.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct IssueQueries {
    pub search: &'static str,
    pub detail: &'static str,
    pub by_number: &'static str,
    pub related: &'static str,
    pub triage: &'static str,
}

/// github.com and GHE.com.
pub(crate) static ISSUES_CLOUD: IssueQueries = IssueQueries {
    search: issues::SEARCH,
    detail: issues::DETAIL,
    by_number: issues::BY_NUMBER,
    related: issues::RELATED,
    triage: triage::ISSUES,
};

/// GHES 3.19 and 3.20, and a server whose version gic does not know:
/// no issue fields, so they stay not known.
pub(crate) static ISSUES_SERVER: IssueQueries = IssueQueries {
    search: issues::SEARCH_NO_DEPS,
    detail: issues::DETAIL_NO_DEPS,
    by_number: issues::BY_NUMBER_NO_DEPS,
    related: issues::RELATED_NO_DEPS,
    triage: triage::ISSUES_SERVER,
};

/// GHES 3.21: issue fields, with no multi select.
pub(crate) static ISSUES_GHES_3_21: IssueQueries = IssueQueries {
    search: issues::SEARCH_GHES_3_21,
    detail: issues::DETAIL_GHES_3_21,
    by_number: issues::BY_NUMBER_GHES_3_21,
    related: issues::RELATED_GHES_3_21,
    triage: triage::ISSUES_GHES_3_21,
};

/// GHES 3.22 and later: every issue field.
pub(crate) static ISSUES_GHES_3_22: IssueQueries = IssueQueries {
    search: issues::SEARCH_GHES_3_22,
    detail: issues::DETAIL_GHES_3_22,
    by_number: issues::BY_NUMBER_GHES_3_22,
    related: issues::RELATED_GHES_3_22,
    triage: triage::ISSUES_GHES_3_22,
};

/// github.com and GHE.com, when they refuse the issue fields (#614) or
/// the issue status (#676): the same reads without both. Both then stay
/// not known.
pub(crate) static ISSUES_CLOUD_NO_FIELDS: std::sync::LazyLock<IssueQueries> =
    std::sync::LazyLock::new(|| {
        let less = |document: &str| -> &'static str {
            document
                .replace(" ...IssueFields", "")
                .replace(include_str!("issue_fields.graphql"), "")
                .replace(" ...IssueStatus", "")
                .replace(include_str!("issue_status.graphql"), "")
                .leak()
        };
        IssueQueries {
            search: less(issues::SEARCH),
            detail: less(issues::DETAIL),
            by_number: less(issues::BY_NUMBER),
            related: less(issues::RELATED),
            triage: less(triage::ISSUES),
        }
    });

/// A GitHub Enterprise Server's issue reads by version (major, minor),
/// oldest first: each from its version up to the next one's. A version
/// below the second, or not known, gets the first. The weekly schema
/// check validates each against the versions it goes to
/// (`documents.rs`).
pub(crate) static SERVER_ISSUES: [((u32, u32), &IssueQueries); 3] = [
    ((0, 0), &ISSUES_SERVER),
    ((3, 21), &ISSUES_GHES_3_21),
    ((3, 22), &ISSUES_GHES_3_22),
];

impl IssueQueries {
    /// A GitHub Enterprise Server's issue reads by its version (major,
    /// minor). Not known: the reads every supported version answers.
    pub(crate) fn of_server(version: Option<(u32, u32)>) -> &'static IssueQueries {
        let Some(version) = version else {
            return &ISSUES_SERVER;
        };
        SERVER_ISSUES
            .iter()
            .rev()
            .find(|(from, _)| version >= *from)
            .map_or(&ISSUES_SERVER, |(_, q)| q)
    }
}

/// A GitHub Enterprise Server's version from `GET /meta`'s
/// `installed_version` (`3.21.4`): its major and minor. `None` for any
/// other text.
fn server_version(installed: &str) -> Option<(u32, u32)> {
    let mut parts = installed.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

#[derive(Deserialize)]
struct Meta {
    installed_version: Option<String>,
}

/// What gic knows of a GitHub Enterprise Server's version (#614).
#[derive(Debug, Clone, Copy)]
enum Version {
    NotRead,
    /// `/meta` answered: the version, or `None` when it gives none or
    /// will not answer (404, not JSON, a refusal).
    Read(Option<(u32, u32)>),
    /// The read failed in a way that can pass: ask again after `until`.
    Failed {
        until: std::time::Instant,
    },
}

/// How long after a failed read of `/meta` (network, HTTP 5xx, a rate
/// limit) gic asks again (#614): each read retries with waits, and a
/// broken `/meta` must not slow every issue read.
const META_RETRY: std::time::Duration = std::time::Duration::from_secs(300);

pub struct GitHub {
    client: Client,
    /// A slow batch falls back to single details for this connection.
    detail_singles: std::sync::atomic::AtomicBool,
    /// Picked once from the client's host.
    queries: &'static Queries,
    /// The host has no `ISSUE_ADVANCED` search (NEX-76), learned once.
    basic_search: std::sync::atomic::AtomicBool,
    /// The name now of each repo that a search named by an old one (#54),
    /// by the old name in lower case.
    renames: std::sync::Mutex<std::collections::HashMap<String, String>>,
    /// A GitHub Enterprise Server's version (#614).
    server_version: tokio::sync::Mutex<Version>,
    /// How long after a failed read of `/meta` gic asks again.
    meta_retry: std::time::Duration,
    /// The host refused the issue fields (#614) or the issue status
    /// (#676), learned once: the issue reads go without both from then on.
    fields_refused: std::sync::atomic::AtomicBool,
    /// Each version's own change read in this session (NEX-247).
    own: compare::OwnMemo,
    /// Pushed commits per PR query for a repo, by node ID, after a query
    /// that GitHub stopped as too slow (NEX-358).
    push_batch: std::sync::Mutex<std::collections::HashMap<String, usize>>,
    /// Blobs per query for a repo, by name, after a query that asked too
    /// much (NEX-365).
    blob_batch: std::sync::Mutex<std::collections::HashMap<String, usize>>,
    /// What each commit reverts that GitHub was asked for.
    reverts: reverts::Memo,
}

impl GitHub {
    pub fn new(client: Client) -> Self {
        Self {
            queries: Queries::of(client.host()),
            client,
            detail_singles: std::sync::atomic::AtomicBool::new(false),
            basic_search: std::sync::atomic::AtomicBool::new(false),
            renames: std::sync::Mutex::default(),
            server_version: tokio::sync::Mutex::new(Version::NotRead),
            meta_retry: META_RETRY,
            fields_refused: std::sync::atomic::AtomicBool::new(false),
            own: compare::OwnMemo::default(),
            push_batch: std::sync::Mutex::default(),
            blob_batch: std::sync::Mutex::default(),
            reverts: reverts::Memo::default(),
        }
    }

    /// The issue reads for this host (#614). A GitHub Enterprise Server
    /// says its version in `GET /meta` (1 request, no GraphQL point), read
    /// once per connection. An answer that will not change (no `/meta`,
    /// no version in it, not JSON, a refusal) keeps the version not known
    /// for the connection: the reads every supported version answers,
    /// with no issue fields. A failure that can pass (network, HTTP 5xx,
    /// a rate limit) fails this read, so nothing is stored from it; for
    /// `META_RETRY` after it the reads go without fields, then gic asks
    /// again. A read without fields leaves them not known in the cache
    /// (#796): it says nothing about them now.
    ///
    /// A host that refused the fields or the status is not asked for
    /// either again (#676).
    pub(crate) async fn issue_queries(&self) -> Result<&'static IssueQueries> {
        let refused = self
            .fields_refused
            .load(std::sync::atomic::Ordering::Relaxed);
        if !is_server(self.client.host()) {
            return Ok(if refused {
                &ISSUES_CLOUD_NO_FIELDS
            } else {
                &ISSUES_CLOUD
            });
        }
        if refused {
            return Ok(&ISSUES_SERVER);
        }
        // Held while `/meta` is read: one read at a time, and the others
        // take its answer.
        let mut state = self.server_version.lock().await;
        match *state {
            Version::Read(v) => return Ok(IssueQueries::of_server(v)),
            Version::Failed { until } if std::time::Instant::now() < until => {
                return Ok(&ISSUES_SERVER);
            }
            _ => {}
        }
        match self.client.rest_get::<Meta>("/meta").await {
            Ok((meta, _)) => {
                let v = meta.installed_version.as_deref().and_then(server_version);
                tracing::info!(version = ?v, "GitHub Enterprise Server version");
                *state = Version::Read(v);
                Ok(IssueQueries::of_server(v))
            }
            Err(e) if e.is_transient() || matches!(e, Error::RateLimited { .. }) => {
                tracing::warn!("cannot read the server's version: {}", e.log_text());
                *state = Version::Failed {
                    until: std::time::Instant::now() + self.meta_retry,
                };
                Err(e)
            }
            Err(e) => {
                tracing::info!("the server's version is not known: {}", e.log_text());
                *state = Version::Read(None);
                Ok(&ISSUES_SERVER)
            }
        }
    }

    /// Whether `e` says that the host refused the issue fields (#614) or
    /// the issue status (#676) of a read that asked for them: the caller
    /// reads once more, with `issue_queries`, which leaves both out from
    /// now on.
    pub(crate) fn without_fields(&self, e: &Error) -> bool {
        use std::sync::atomic::Ordering;
        if !client::fields_refused(e) {
            return false;
        }
        if !self.fields_refused.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                refusal = client::refusal_of(e),
                "the host refused the issue fields or status; reading issues without both: {}",
                e.log_text()
            );
        }
        true
    }

    /// `read` with this host's issue documents, and once more without the
    /// issue fields and status when the host refuses one of them (#614,
    /// #676).
    async fn reading_issues<T, F>(&self, read: impl Fn(&'static IssueQueries) -> F) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        match read(self.issue_queries().await?).await {
            Err(e) if self.without_fields(&e) => read(self.issue_queries().await?).await,
            other => other,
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
    /// issue tabs' (NEX-421). The first page also asks for the repos that
    /// the query names (#54): one that was renamed is searched for by its
    /// name now. A search that finds nothing, since GitHub knows none of
    /// its repos, is an error.
    async fn search_page_of<T: serde::de::DeserializeOwned + search::Found>(
        &self,
        document: &str,
        query: &str,
        first: u64,
        after: &Option<String>,
    ) -> Result<client::Answer<T>> {
        let mut now = self.now_named(query);
        let named = match after {
            None => search::repos_named(query),
            Some(_) => Vec::new(),
        };
        if named.is_empty() {
            return self.search_once(document, &now, first, after).await;
        }
        let document = search::with_repos(document, &named);
        let mut again = false;
        loop {
            let answer = self
                .search_once::<search::WithRepos<T>>(&document, &now, first, after)
                .await?;
            self.learn_names(&named, &answer.data);
            let renamed = self.now_named(query);
            if !again && renamed != now {
                tracing::info!("a search names a renamed repo: searching by its new name");
                (now, again) = (renamed, true);
                continue;
            }
            let gone = |i: usize| answer.gone.contains(&i);
            let wanted: Vec<usize> = (0..named.len()).filter(|i| named[*i].1).collect();
            if answer.data.page.found() == 0
                && !wanted.is_empty()
                && wanted.iter().all(|i| gone(*i))
            {
                let names: Vec<&str> = wanted.iter().map(|i| named[*i].0.as_str()).collect();
                return Err(Error::NotFound {
                    what: format!("{}, which the query names", names.join(", ")),
                });
            }
            return Ok(client::Answer {
                data: answer.data.page,
                scopes: answer.scopes,
                denied: answer.denied,
                denied_paths: answer.denied_paths,
                gone: Vec::new(),
            });
        }
    }

    /// `query` with the names now of the repos known to be renamed.
    fn now_named(&self, query: &str) -> String {
        let renames = self.renames.lock().unwrap_or_else(|e| e.into_inner());
        search::renamed(query, |n| renames.get(&n.to_ascii_lowercase()).cloned())
    }

    /// Keep what a search said of the repos it named: another repo can
    /// take an old name.
    fn learn_names<T>(&self, named: &[(String, bool)], answer: &search::WithRepos<T>) {
        let mut renames = self.renames.lock().unwrap_or_else(|e| e.into_inner());
        for (i, (asked, _)) in named.iter().enumerate() {
            let Some(now) = answer.name(i) else {
                continue;
            };
            let old = asked.to_ascii_lowercase();
            if now.eq_ignore_ascii_case(asked) || files::checked_name(now).is_err() {
                renames.remove(&old);
            } else {
                renames.insert(old, now.to_owned());
            }
        }
    }

    /// One request of `search_page_of`.
    async fn search_once<T: serde::de::DeserializeOwned>(
        &self,
        document: &str,
        query: &str,
        first: u64,
        after: &Option<String>,
    ) -> Result<client::Answer<T>> {
        use std::sync::atomic::Ordering;
        let vars = |q: &str| serde_json::json!({ "q": q, "first": first, "after": after });
        if !self.basic_search.load(Ordering::Relaxed) {
            match self
                .client
                .graphql_partial::<T>(document, vars(&search::advanced(query)))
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
                "this host does not support a search with OR or parentheses \
                 (GitHub Enterprise Server 3.18 or older): `:next` cannot find \
                 the PRs you reviewed or commented on, and a section's query \
                 must not use them"
                    .into(),
            ));
        }
        self.client
            .graphql_partial::<T>(&search::basic_query(document), vars(query))
            .await
    }
}

const VIEWER: &str = "query { viewer { login databaseId } }";

#[derive(Deserialize)]
pub(crate) struct ViewerData {
    viewer: ViewerNode,
}

impl ViewerData {
    pub(crate) fn user_db_id(&self, host: &gic_proto::Host) -> Result<u64> {
        self.viewer
            .database_id
            .filter(|id| *id > 0)
            .ok_or_else(|| Error::Host {
                host: host.to_string(),
                message: "viewer has no database ID".into(),
            })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewerNode {
    login: String,
    database_id: Option<u64>,
}

impl Provider for GitHub {
    fn graphql_budget(&self) -> Option<gic_core::provider::Budget> {
        self.client.graphql_budget()
    }

    async fn viewer(&self) -> Result<Viewer> {
        let answer = self
            .client
            .graphql::<ViewerData>(VIEWER, serde_json::json!({}))
            .await?;
        let user_db_id = answer.data.user_db_id(self.client.host())?;
        let v = answer.data.viewer;
        self.client.signed_in(user_db_id, &answer.scopes);
        Ok(Viewer {
            account: AccountId {
                host: self.client.host().clone(),
                user_db_id,
            },
            login: v.login,
            scopes: answer.scopes,
        })
    }

    async fn pr_detail(&self, node_id: &str) -> Result<gic_core::cache::PrDetailRecord> {
        let answer = self
            .client
            .graphql::<detail::DetailData>(
                self.queries.detail,
                // The PR asks `isRequired` of its checks (#634).
                serde_json::json!({ "id": node_id, "pr": node_id }),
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
    ) -> Result<Vec<Result<gic_core::cache::PrDetailRecord>>> {
        use std::sync::atomic::Ordering;
        if ids.len() > gic_core::provider::DETAIL_BATCH {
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
                        if row.as_ref().is_err_and(gic_core::provider::stops_batch) {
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
            if row.as_ref().is_err_and(gic_core::provider::stops_batch) {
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
    ) -> Result<gic_core::cache::PrDetailRecord> {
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
    ) -> Result<gic_core::provider::WaitingReads> {
        checks::waiting_of(&self.client, node_ids).await
    }

    async fn review_asks(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<gic_core::provider::ReviewAsks>> {
        asks::asks_of(&self.client, node_ids).await
    }

    async fn since_my_reviews(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<gic_core::provider::SinceMyReview>> {
        review_since::since_of(&self.client, node_ids).await
    }

    async fn issue_links(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<gic_core::provider::IssueLinks>> {
        links::links_of(&self.client, node_ids).await
    }

    async fn pr_rollups(&self, node_ids: &[String]) -> Result<gic_core::provider::Rollups> {
        links::rollups_of(&self.client, node_ids).await
    }

    async fn my_teams(&self, login: &str) -> Result<Option<Vec<String>>> {
        asks::teams_of(&self.client, login).await
    }

    async fn prs_by_id(&self, node_ids: &[String]) -> Result<Vec<gic_core::cache::PrRecord>> {
        search::by_ids(&self.client, self.queries.by_ids, node_ids).await
    }

    async fn pr_states(
        &self,
        node_ids: &[String],
    ) -> Result<Vec<(String, Option<gic_proto::PrState>)>> {
        states::states_of(&self.client, node_ids).await
    }

    async fn repo_activity(
        &self,
        repo_db_id: u64,
        after: Option<String>,
        etag: Option<String>,
    ) -> Result<gic_core::events::ActivityPage> {
        activity::page(&self.client, repo_db_id, after, etag).await
    }

    async fn repo(&self, full_name: &str) -> Result<gic_core::cache::RepoRecord> {
        activity::repo(&self.client, full_name).await
    }

    async fn pr_diff(
        &self,
        full_name: &str,
        number: u64,
        started_ms: i64,
    ) -> Result<gic_core::diff::PrDiff> {
        files::pr_diff(&self.client, full_name, number, started_ms).await
    }

    async fn viewed_files(
        &self,
        full_name: &str,
        number: u64,
        started_ms: i64,
    ) -> Result<(
        gic_core::diff::ViewedFiles,
        Option<gic_core::files::FileList>,
    )> {
        viewed::viewed_files(&self.client, full_name, number, started_ms).await
    }

    async fn pr_files(
        &self,
        node_ids: &[String],
        started_ms: i64,
    ) -> Result<Vec<(String, gic_core::files::FileList)>> {
        file_lists::file_lists(&self.client, node_ids, started_ms).await
    }

    async fn since_review(
        &self,
        node_id: &str,
        reviewed: &gic_core::review::ReviewedAt,
    ) -> Result<gic_core::review::SinceReview> {
        since::since_review(&self.client, node_id, reviewed).await
    }

    async fn pr_commits(
        &self,
        node_id: &str,
        started_ms: i64,
    ) -> Result<gic_core::xray::CommitList> {
        commits::pr_commits(&self.client, node_id, started_ms).await
    }

    async fn compare_versions(
        &self,
        ask: &gic_core::xray::compare::Ask,
        started_ms: i64,
    ) -> Result<gic_core::xray::compare::Compare> {
        compare::compare_versions(&self.client, &self.own, ask, started_ms).await
    }

    async fn commit_files(
        &self,
        full_name: &str,
        oid: &str,
        started_ms: i64,
    ) -> Result<gic_core::xray::CommitFiles> {
        commits::commit_files(&self.client, full_name, oid, started_ms).await
    }

    async fn path_facts(&self, full_name: &str, path: &str) -> Result<gic_core::xray::path::Facts> {
        paths::facts(&self.client, full_name, path).await
    }

    async fn merged_with_files(
        &self,
        full_name: &str,
        branch: &str,
        from_ms: i64,
        to_ms: i64,
        after: Option<String>,
    ) -> Result<gic_core::xray::path::MergedPage> {
        paths::merged_with_files(&self.client, full_name, branch, from_ms, to_ms, after).await
    }

    async fn census_page(
        &self,
        kind: gic_core::shipped::Kind,
        from_ms: i64,
        to_ms: i64,
        after: Option<String>,
    ) -> Result<gic_core::shipped::CensusPage> {
        census::page(&self.client, kind, from_ms, to_ms, after).await
    }

    async fn merged_review_waits(
        &self,
        full_name: &str,
        branch: &str,
        from_ms: i64,
        to_ms: i64,
        after: Option<String>,
    ) -> Result<gic_core::review_wait::Page> {
        review_waits::merged_review_waits(&self.client, full_name, branch, from_ms, to_ms, after)
            .await
    }

    async fn blame(
        &self,
        full_name: &str,
        oid: &str,
        path: &str,
        started_ms: i64,
    ) -> Result<gic_core::xray::line::Blame> {
        blame::blame(&self.client, full_name, oid, path, started_ms).await
    }

    async fn prs_of_commit(
        &self,
        repo_db_id: u64,
        oid: &str,
    ) -> Result<gic_core::xray::line::CommitPrs> {
        blame::prs_of_commit(&self.client, repo_db_id, oid).await
    }

    async fn write_context(
        &self,
        node_id: &str,
        login: Option<&str>,
    ) -> Result<gic_core::review::WriteContext> {
        let answer = self
            .client
            .graphql::<write::ContextData>(
                write::CONTEXT,
                serde_json::json!({ "id": node_id, "login": login }),
            )
            .await?;
        write::to_context(self.client.host(), self.queries.stacks, answer.data)
    }

    async fn write(&self, w: &gic_core::review::Write) -> Result<()> {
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
    ) -> Result<gic_core::landed::MainHistory> {
        landed::history(&self.client, repo_node_id, after, &self.reverts).await
    }

    async fn default_tip(
        &self,
        repo_node_id: &str,
    ) -> Result<Option<gic_core::landed::DefaultTip>> {
        landed::default_tip(&self.client, repo_node_id).await
    }

    async fn history_from(
        &self,
        repo_node_id: &str,
        oid: &str,
        after: Option<String>,
    ) -> Result<Option<gic_core::landed::HistoryPage>> {
        landed::history_from(&self.client, repo_node_id, oid, after, &self.reverts).await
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
    ) -> Result<gic_core::landed::MergedPrs> {
        landed::merged_between(&self.client, full_name, branch, from_ms, to_ms).await
    }

    async fn merged_prs(
        &self,
        repo_node_id: &str,
        branch: &str,
        since_ms: i64,
    ) -> Result<gic_core::landed::MergedPrs> {
        landed::merged(&self.client, repo_node_id, branch, since_ms).await
    }

    async fn commit_prs(
        &self,
        repo_node_id: &str,
        branch: &str,
        oids: &[String],
    ) -> Result<Vec<gic_core::landed::CommitPr>> {
        landed::commit_prs(&self.client, repo_node_id, branch, oids).await
    }

    async fn merged_pr_sizes(
        &self,
        repo_node_id: &str,
        numbers: &[u64],
    ) -> Result<Vec<gic_core::landed::PrSize>> {
        landed::merged_pr_sizes(&self.client, repo_node_id, numbers).await
    }

    async fn merged_pr_closes(
        &self,
        repo_node_id: &str,
        numbers: &[u64],
    ) -> Result<gic_core::landed::ClosesRead> {
        landed::merged_pr_closes(&self.client, repo_node_id, numbers).await
    }

    async fn push_prs(
        &self,
        repo_node_id: &str,
        pushes: &[gic_core::events::PushToRead],
        budget: std::time::Duration,
    ) -> Result<gic_core::events::PushPrs> {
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
    ) -> Result<gic_core::landed::RunAttempt> {
        landed::run_attempt(&self.client, repo_db_id, run_id, attempt).await
    }

    async fn attempt_jobs(&self, repo_db_id: u64, run_id: u64, attempt: u32) -> Result<u64> {
        landed::attempt_jobs(&self.client, repo_db_id, run_id, attempt).await
    }

    async fn commit_rollups(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> Result<Vec<gic_core::landed::RollupRead>> {
        rollups::states(&self.client, repo_node_id, oids).await
    }

    async fn rollup_contexts(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> Result<gic_core::landed::CommitContexts> {
        rollups::contexts(&self.client, repo_node_id, oids).await
    }

    async fn rollup_counts(
        &self,
        repo_node_id: &str,
        oids: &[String],
    ) -> Result<gic_core::landed::CommitCounts> {
        rollups::counts(&self.client, repo_node_id, oids).await
    }

    async fn branch_tip(
        &self,
        repo_node_id: &str,
        branch: &str,
    ) -> Result<Option<gic_core::origin::BranchTip>> {
        rollups::branch_tip(&self.client, repo_node_id, branch).await
    }

    async fn branch_merge_base(
        &self,
        repo_db_id: u64,
        branch: &str,
        head: &str,
    ) -> Result<Option<gic_core::drift::MergeBase>> {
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
    ) -> Result<gic_core::landed::RunsPage> {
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

    async fn tags(
        &self,
        repo_node_id: &str,
        from_ms: i64,
        moved: &std::collections::HashSet<String>,
    ) -> Result<gic_core::landed::TagList> {
        landed::tags(&self.client, repo_node_id, from_ms, moved).await
    }

    async fn releases_from(
        &self,
        repo_node_id: &str,
        from_ms: i64,
    ) -> Result<gic_core::landed::TagList> {
        landed::releases_from(&self.client, repo_node_id, from_ms).await
    }

    async fn holders(
        &self,
        repo_node_id: &str,
        oid: &str,
        tags: &[String],
    ) -> Result<gic_core::first_release::Holders> {
        landed::holders(&self.client, repo_node_id, oid, tags).await
    }

    async fn branch_points(
        &self,
        repo_node_id: &str,
        tip: &str,
        until_ms: i64,
        tags: &[String],
    ) -> Result<gic_core::landed::BranchPoints> {
        landed::branch_points(&self.client, repo_node_id, tip, until_ms, tags).await
    }

    async fn blobs(
        &self,
        full_name: &str,
        oids: &[String],
    ) -> Result<Vec<(String, Option<gic_core::diff::Blob>)>> {
        blobs::blobs(&self.client, full_name, oids).await
    }

    async fn blobs_at(
        &self,
        full_name: &str,
        at: &[gic_core::xray::version_diff::BlobAt],
    ) -> Result<Vec<gic_core::xray::version_diff::Fetched>> {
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
    ) -> Result<std::sync::Arc<gic_core::xray::compare::OwnChange>> {
        self.own.read(&self.client, repo_db_id, base, head).await
    }

    async fn run_of_job(&self, full_name: &str, job_id: u64) -> Result<gic_core::rerun::RunInfo> {
        actions::run_of_job(&self.client, full_name, job_id).await
    }

    async fn run_info(&self, full_name: &str, run_id: u64) -> Result<gic_core::rerun::RunInfo> {
        actions::run(&self.client, full_name, run_id).await
    }

    async fn failed_jobs(&self, full_name: &str, run_id: u64) -> Result<Vec<String>> {
        actions::failed_jobs(&self.client, full_name, run_id).await
    }

    async fn run_jobs(
        &self,
        full_name: &str,
        run_id: u64,
        attempt: u32,
    ) -> Result<Vec<gic_core::rerun::JobInfo>> {
        actions::run_jobs(&self.client, full_name, run_id, attempt).await
    }

    async fn runs_for_head(
        &self,
        full_name: &str,
        head_sha: &str,
    ) -> Result<Vec<gic_core::rerun::RunInfo>> {
        actions::runs_for_head(&self.client, full_name, head_sha).await
    }

    async fn set_viewed(
        &self,
        node_id: &str,
        marks: &[gic_core::viewed::Mark],
    ) -> Result<gic_core::viewed::Answer> {
        viewed::set_viewed(&self.client, node_id, marks).await
    }

    async fn rerun_failed(&self, full_name: &str, run_id: u64) -> Result<()> {
        actions::rerun_failed(&self.client, full_name, run_id).await
    }

    async fn job_log(&self, full_name: &str, job_id: u64) -> Result<gic_core::ci::JobLog> {
        self.client.job_log(full_name, job_id).await
    }

    async fn check_annotations(
        &self,
        full_name: &str,
        check_run_id: u64,
    ) -> Result<Vec<gic_core::failures::Annotation>> {
        actions::check_annotations(&self.client, full_name, check_run_id).await
    }

    async fn ci_retention(&self, full_name: &str, now_ms: i64) -> Result<gic_core::ci::Retention> {
        use gic_core::ci::Retention;
        #[derive(Deserialize)]
        struct Setting {
            days: u32,
        }
        let name = files::checked_name(full_name)?;
        let path = format!("/repos/{name}/actions/permissions/artifact-and-log-retention");
        match self.client.rest_get::<Setting>(&path).await {
            Ok((r, _)) if (1..=400).contains(&r.days) => Ok(Retention::of(r.days)),
            Ok(_) => Err(Error::Host {
                host: self.client.host().to_string(),
                message: "the retention answer is out of range".into(),
            }),
            // Not readable with this token: an old run tells. An
            // organization's denial is a 403 for its repos only, and its
            // runs are denied too.
            Err(e) if e.is_org_denial() => Ok(Retention::default()),
            Err(e) if actions::not_readable(&e) => actions::kept(&self.client, name, now_ms).await,
            // A refused token says nothing of the repo (#987): what is
            // stored stays, and the caller says why.
            Err(e) => Err(e),
        }
    }

    async fn merge_base(&self, repo_db_id: u64, a: &str, b: &str) -> Result<String> {
        landed::merge_base(&self.client, repo_db_id, a, b).await
    }

    async fn search_issues_paged(
        &self,
        query: &str,
        paging: Paging<'_, gic_core::issues::IssueRecord>,
    ) -> Result<gic_core::issues::IssueSearch> {
        issues::search(self, query, paging).await
    }

    async fn triage_repos(&self, node_ids: &[String]) -> Result<Vec<gic_core::triage::RepoNow>> {
        triage::repos(&self.client, self.queries.triage_repos, node_ids).await
    }

    async fn saved_replies(&self) -> Result<Vec<(String, String)>> {
        triage::saved_replies(&self.client).await
    }

    async fn triage_issues(
        &self,
        ask: &gic_core::triage::RepoAsk,
    ) -> Result<gic_core::triage::RepoRead> {
        self.reading_issues(|q| triage::issues(&self.client, q.triage, ask))
            .await
    }

    async fn issue_states(
        &self,
        repo_db_id: u64,
        node_ids: &[String],
    ) -> Result<Vec<(String, gic_core::triage::StateNow)>> {
        states::issues_of(&self.client, repo_db_id, node_ids).await
    }

    async fn issue_detail(&self, node_id: &str) -> Result<gic_core::issues::IssueDetailRecord> {
        self.reading_issues(|q| issues::detail(&self.client, q.detail, node_id))
            .await
    }

    async fn issue_by_number(
        &self,
        full_name: &str,
        number: u64,
    ) -> Result<gic_core::issues::IssueDetailRecord> {
        self.reading_issues(|q| issues::by_number(&self.client, q.by_number, full_name, number))
            .await
    }

    async fn issue_related(&self, node_id: &str) -> Result<gic_core::issues::IssueRelated> {
        self.reading_issues(|q| issues::related(&self.client, q.related, node_id))
            .await
    }

    async fn issue_write_context(
        &self,
        ask: &gic_core::issue_writes::Ask,
    ) -> Result<gic_core::issue_writes::Context> {
        issue_write::context(&self.client, ask).await
    }

    async fn issue_write(&self, issue: &str, step: &gic_core::issue_writes::Step) -> Result<()> {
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
        let mut pages = 0_u64;
        // A smaller first page comes sooner (NEX-169); one more page at most.
        let mut size = page_size::PageSize::new(search::PAGE_SIZE, paging.first);
        for _ in 0..page_size::MAX_REQUESTS {
            // A page GitHub stopped for asking too much: the same cursor,
            // half as many PRs (NEX-99).
            let answer = match self.search_page(query, size.ask(), &after).await {
                Err(e) if client::asked_too_much(&e) && size.too_much() => {
                    tracing::warn!(
                        first = size.ask(),
                        "search page asked too much; reading fewer PRs per page"
                    );
                    continue;
                }
                other => other?,
            };
            size.answered();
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

    use gic_core::provider::Provider;
    use gic_proto::Host;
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
        Vec<Option<Option<gic_core::stack::Place>>>,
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
        let stack = |d: &gic_core::cache::PrRecord| d.details.as_ref().unwrap().stack.clone();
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
    /// `stack`, `stackEntry` or `PullRequestStack`. gic never sends one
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

    /// #614: a GitHub Enterprise Server's version picks its issue reads:
    /// 3.19 and 3.20 have no issue fields, 3.21 has no multi select. A
    /// version gic cannot read gets the reads every version answers.
    #[test]
    fn the_server_version_picks_the_issue_reads() {
        for (installed, want) in [
            ("3.19.3", &ISSUES_SERVER),
            ("3.20.0", &ISSUES_SERVER),
            ("3.21.4", &ISSUES_GHES_3_21),
            ("3.21", &ISSUES_GHES_3_21),
            ("3.22.0", &ISSUES_GHES_3_22),
            ("3.23.0.rc1", &ISSUES_GHES_3_22),
            ("4.0.0", &ISSUES_GHES_3_22),
            ("2.22.9", &ISSUES_SERVER),
            ("", &ISSUES_SERVER),
            ("enterprise", &ISSUES_SERVER),
            ("3", &ISSUES_SERVER),
        ] {
            let got = IssueQueries::of_server(server_version(installed));
            assert!(std::ptr::eq(got, want), "{installed}: {got:?}");
        }
        assert!(std::ptr::eq(IssueQueries::of_server(None), &ISSUES_SERVER));
    }

    /// #614: GHES 3.21's fields are 3.22's less the multi select value,
    /// and each server read with fields is the read without them plus
    /// the spread and the fragment, and nothing else.
    #[test]
    fn the_server_reads_with_fields_add_only_the_fields() {
        let code = |t: &str| -> String {
            t.lines()
                .filter(|l| !l.starts_with('#'))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let full = include_str!("issue_fields.graphql");
        let no_multi = include_str!("issue_fields_3_21.graphql");
        let less: String = code(full)
            .lines()
            .filter(|l| !l.contains("IssueFieldMultiSelectValue"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(less, code(no_multi));
        let parts =
            |q: &'static IssueQueries| [q.search, q.detail, q.by_number, q.related, q.triage];
        for (with, fragment) in [(&ISSUES_GHES_3_21, no_multi), (&ISSUES_GHES_3_22, full)] {
            for (with, without) in parts(with).into_iter().zip(parts(&ISSUES_SERVER)) {
                assert!(with.contains(fragment));
                assert_eq!(
                    with.replace(fragment, "").replace(" ...IssueFields", ""),
                    without
                );
            }
        }
        assert!(
            !ISSUES_GHES_3_21
                .search
                .contains("IssueFieldMultiSelectValue")
        );
        assert!(
            ISSUES_GHES_3_22
                .search
                .contains("IssueFieldMultiSelectValue")
        );
    }

    /// #614: a GitHub Enterprise Server is asked its version once
    /// (`GET /meta`), and its issue reads ask for the fields it has. An
    /// answer that will not change (404, no version, not JSON, a
    /// refusal) is kept: no fields, and `/meta` is not asked again. A
    /// failure that can pass (HTTP 5xx) fails that issue read, so nothing
    /// is stored; the reads during `META_RETRY` go without fields and
    /// without asking. github.com is never asked.
    #[tokio::test]
    async fn a_server_is_asked_for_the_issue_fields_it_has() {
        // What two issue searches ask: `None` for a read that fails;
        // else whether it asks for fields and for multi select.
        type Asked = Option<(bool, bool)>;
        let none: Asked = Some((false, false));
        let fields: Asked = Some((true, false));
        let all: Asked = Some((true, true));
        let version = |v: &str| json!({ "installed_version": v }).to_string();
        // (host, /meta status, its body, first read, second read, /meta reads)
        let cases: Vec<(&str, u16, String, Asked, Asked, usize)> = vec![
            ("git.corp", 200, version("3.19.3"), none, none, 1),
            ("git.corp", 200, version("3.20.0"), none, none, 1),
            ("git.corp", 200, version("3.21.4"), fields, fields, 1),
            ("git.corp", 200, version("3.22.1"), all, all, 1),
            ("git.corp", 200, version("3.23.0"), all, all, 1),
            (
                "git.corp",
                200,
                json!({ "x": true }).to_string(),
                none,
                none,
                1,
            ),
            (
                "git.corp",
                200,
                "<html>maintenance</html>".into(),
                none,
                none,
                1,
            ),
            (
                "git.corp",
                404,
                json!({ "message": "Not Found" }).to_string(),
                none,
                none,
                1,
            ),
            (
                "git.corp",
                403,
                json!({ "message": "Forbidden" }).to_string(),
                none,
                none,
                1,
            ),
            (
                "git.corp",
                500,
                json!({ "message": "Server Error" }).to_string(),
                None,
                none,
                1,
            ),
            ("github.com", 200, "{}".into(), all, all, 0),
        ];
        for (host, status, body, first, second, metas) in cases {
            let case = format!("{host} {status} {body}");
            let (gh, server, seen) = issue_host(host, status, &body).await;
            let mut asked = Vec::new();
            for _ in 0..2 {
                let before = seen.lock().unwrap().len();
                let read = gh.search_issues_paged("is:issue", no_paging()).await;
                let queries = seen.lock().unwrap().clone();
                asked.push(match read {
                    Err(_) => {
                        assert_eq!(
                            queries.len(),
                            before,
                            "{case}: a failed read sends no query"
                        );
                        None
                    }
                    Ok(found) => {
                        assert!(found.issues.is_empty());
                        let q = &queries[before];
                        Some((
                            q.contains("issueFieldValues"),
                            q.contains("IssueFieldMultiSelectValue"),
                        ))
                    }
                });
            }
            assert_eq!(asked, [first, second], "{case}");
            assert_eq!(server.calls_async().await, metas, "{case}");
        }
    }

    /// #614: after a failure that can pass, gic asks `/meta` again once
    /// `META_RETRY` is over, and then reads the fields.
    #[tokio::test]
    async fn a_failed_version_read_is_asked_again_after_the_wait() {
        let (mut gh, meta, seen) = issue_host("git.corp", 503, "{}").await;
        gh.meta_retry = std::time::Duration::ZERO;
        assert!(
            gh.search_issues_paged("is:issue", no_paging())
                .await
                .is_err()
        );
        assert!(
            gh.search_issues_paged("is:issue", no_paging())
                .await
                .is_err()
        );
        assert_eq!(meta.calls_async().await, 2);
        assert!(seen.lock().unwrap().is_empty());
    }

    /// An answer whose one error is on the issue fields, as GitHub gives
    /// them: refused while it ran, and a field it does not have.
    fn fields_errors() -> [Value; 3] {
        // GitHub's own answers for another field (no refusal of the issue
        // fields was ever seen live), at the places of the issue fields:
        // the assumption is that GitHub refuses them as it refuses others.
        let real = |name: &str| -> Value {
            let text = match name {
                "forbidden" => include_str!("../tests/fixtures/issue_fields_forbidden.json"),
                _ => include_str!("../tests/fixtures/issue_fields_undefined.json"),
            };
            serde_json::from_str(text).unwrap()
        };
        let at = |mut answer: Value, path: Value| {
            answer["errors"][0]["path"] = path;
            answer
        };
        let mut undefined = real("undefined");
        undefined["errors"][0]["extensions"]["fieldName"] = json!("issueFieldValues");
        [
            at(real("forbidden"), json!(["node", "issueFieldValues"])),
            at(
                real("forbidden"),
                json!(["search", "nodes", 0, "issueFieldValues"]),
            ),
            at(
                undefined,
                json!(["fragment IssueFields", "issueFieldValues"]),
            ),
        ]
    }

    /// A host with the real issue answers (no fields in them). A query that
    /// asks for fields gets `refusal`. Returns the issue queries it saw.
    /// The server goes back to httpmock's pool of 25 when it is dropped.
    async fn refusing_host(
        host: &str,
        refusal: Value,
    ) -> (GitHub, Arc<Mutex<Vec<String>>>, httpmock::MockServer) {
        refusing_host_of(host, refusal, "issueFieldValues").await
    }

    /// `refusing_host`, where a query that holds `asked` gets `refusal`.
    async fn refusing_host_of(
        host: &str,
        refusal: Value,
        asked: &'static str,
    ) -> (GitHub, Arc<Mutex<Vec<String>>>, httpmock::MockServer) {
        let server = httpmock::MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/meta");
                then.status(200)
                    .body(json!({ "installed_version": "3.22.1" }).to_string());
            })
            .await;
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let kept = seen.clone();
        server
            .mock_async(|when, then| {
                when.method("POST").path("/graphql");
                then.respond_with(move |req: &httpmock::HttpMockRequest| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    let query = body["query"].as_str().unwrap().to_owned();
                    // One page each.
                    let real = |text: &str| -> Value {
                        let one = text.replace("\"hasNextPage\": true", "\"hasNextPage\": false");
                        serde_json::from_str(&one).unwrap()
                    };
                    let detail = real(include_str!("../tests/fixtures/issue_detail_uv_23202.json"));
                    let answer = if query.contains(asked) {
                        refusal.clone()
                    } else if query.contains("search(") {
                        real(include_str!(
                            "../tests/fixtures/issue_search_uv_closed_linked.json"
                        ))
                    } else if query.contains("issue(number:") {
                        detail
                    } else if query.contains("subIssues(first") {
                        real(include_str!("../tests/fixtures/issue_related_ty_3556.json"))
                    } else if query.contains("issues(first:") {
                        real(include_str!("../tests/fixtures/triage_issues_uv.json"))
                    } else {
                        json!({ "data": { "node": detail["data"]["repository"]["issue"] } })
                    };
                    if query.contains("fragment IssueRow") {
                        kept.lock().unwrap().push(query);
                    }
                    httpmock::HttpMockResponse::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(answer.to_string())
                        .build()
                });
            })
            .await;
        let pacing = Pacing {
            min_gap: std::time::Duration::ZERO,
            retries: 0,
            ..Pacing::default()
        };
        let endpoint = format!("{}/graphql", server.base_url());
        let token = SecretString::from("t".to_owned());
        let client =
            Client::for_local_test_as(Host::parse(host).unwrap(), &endpoint, token, pacing);
        (GitHub::new(client.unwrap()), seen, server)
    }

    /// One issue read: how many issues it gave and whether each one's
    /// fields are not known, or its error.
    async fn read_issues(gh: &GitHub, read: &str) -> Result<(usize, bool)> {
        let of = |list: Vec<&gic_core::issues::IssueRecord>| {
            (list.len(), list.iter().all(|i| i.fields.is_none()))
        };
        Ok(match read {
            "search" => of(gh
                .search_issues_paged("is:issue", no_paging())
                .await?
                .issues
                .iter()
                .collect()),
            "detail" => of(vec![&gh.issue_detail("I_1").await?.issue]),
            "by_number" => of(vec![
                &gh.issue_by_number("astral-sh/uv", 23202).await?.issue,
            ]),
            "related" => {
                let r = gh.issue_related("I_1").await?;
                let blockers = r.blocked_by.iter().flat_map(|b| &b.issues);
                of(r.sub_issues.issues.iter().chain(blockers).collect())
            }
            _ => {
                let ask = gic_core::triage::RepoAsk {
                    node_id: "R_1".into(),
                    full_name: "astral-sh/uv".into(),
                    intake: None,
                    limit: 50,
                };
                let r = gh.triage_issues(&ask).await?;
                of(r.issues.iter().map(|i| &i.issue).collect())
            }
        })
    }

    /// #614: a host that refuses the issue fields, and only them, does not
    /// fail an issue read: each read asks once more without them, the
    /// fields are not known, and no later read asks for them. On a server
    /// too.
    #[tokio::test]
    async fn an_issue_read_goes_on_when_the_fields_are_refused() {
        let reads = ["search", "detail", "by_number", "related", "triage"];
        for host in ["github.com", "git.corp"] {
            for refusal in fields_errors() {
                for read in reads {
                    let case = format!("{host} {read} {refusal}");
                    let (gh, seen, _server) = refusing_host(host, refusal.clone()).await;
                    let (issues, unknown) = read_issues(&gh, read)
                        .await
                        .unwrap_or_else(|e| panic!("{case}: {e}"));
                    assert!(issues > 0 && unknown, "{case}: {issues}");
                    let asked: Vec<bool> = {
                        let seen = seen.lock().unwrap();
                        seen.iter()
                            .map(|q| q.contains("issueFieldValues"))
                            .collect()
                    };
                    assert!(asked[0] && !asked[1..].contains(&true), "{case}: {asked:?}");
                    assert!(asked.len() > 1, "{case}");
                    // Every read knows it now.
                    seen.lock().unwrap().clear();
                    for next in reads {
                        read_issues(&gh, next).await.unwrap();
                    }
                    let seen = seen.lock().unwrap();
                    assert!(
                        !seen.iter().any(|q| q.contains("issueFieldValues")),
                        "{case}"
                    );
                }
            }
        }
    }

    /// #676: the issue status is a GitHub preview. A host that refuses it
    /// (it withdrew or renamed the field: `undefinedField`; a token that may
    /// not read it: `FORBIDDEN`), and only it, does not fail an issue read:
    /// each read asks once more without it (and without the fields), the
    /// status is not known, never none, and no later read asks for it.
    /// GitHub's own answers for another field, at the status's places.
    #[tokio::test]
    async fn an_issue_read_goes_on_when_the_status_is_refused() {
        let real = |text: &str| -> Value { serde_json::from_str(text).unwrap() };
        let at = |mut answer: Value, path: Value| {
            answer["errors"][0]["path"] = path;
            answer
        };
        let forbidden = || {
            real(include_str!(
                "../tests/fixtures/issue_fields_forbidden.json"
            ))
        };
        let mut undefined = real(include_str!(
            "../tests/fixtures/issue_fields_undefined.json"
        ));
        undefined["errors"][0]["extensions"]["fieldName"] = json!("status");
        let refusals = [
            at(undefined, json!(["fragment IssueStatus", "status"])),
            at(forbidden(), json!(["node", "status"])),
            at(forbidden(), json!(["search", "nodes", 0, "status"])),
        ];
        let reads = ["search", "detail", "by_number", "related", "triage"];
        for host in ["github.com", "acme.ghe.com"] {
            for refusal in &refusals {
                for read in reads {
                    let case = format!("{host} {read} {refusal}");
                    let (gh, seen, _server) =
                        refusing_host_of(host, refusal.clone(), "fragment IssueStatus").await;
                    let statuses = read_statuses(&gh, read)
                        .await
                        .unwrap_or_else(|e| panic!("{case}: {e}"));
                    assert!(!statuses.is_empty(), "{case}");
                    assert!(statuses.iter().all(Option::is_none), "{case}: {statuses:?}");
                    let asked: Vec<bool> = {
                        let seen = seen.lock().unwrap();
                        seen.iter().map(|q| q.contains("IssueStatus")).collect()
                    };
                    assert!(asked.len() > 1, "{case}");
                    assert!(asked[0] && !asked[1..].contains(&true), "{case}: {asked:?}");
                    seen.lock().unwrap().clear();
                    for next in reads {
                        read_statuses(&gh, next).await.unwrap();
                    }
                    let seen = seen.lock().unwrap();
                    assert!(!seen.iter().any(|q| q.contains("IssueStatus")), "{case}");
                }
            }
        }
    }

    /// The statuses of one issue read's issues, or its error.
    async fn read_statuses(
        gh: &GitHub,
        read: &str,
    ) -> Result<Vec<Option<Option<gic_core::issues::PlanningStatus>>>> {
        let of = |list: Vec<&gic_core::issues::IssueRecord>| {
            list.iter().map(|i| i.status.clone()).collect()
        };
        Ok(match read {
            "search" => of(gh
                .search_issues_paged("is:issue", no_paging())
                .await?
                .issues
                .iter()
                .collect()),
            "detail" => of(vec![&gh.issue_detail("I_1").await?.issue]),
            "by_number" => of(vec![
                &gh.issue_by_number("astral-sh/uv", 23202).await?.issue,
            ]),
            "related" => {
                let r = gh.issue_related("I_1").await?;
                let blockers = r.blocked_by.iter().flat_map(|b| &b.issues);
                of(r.sub_issues.issues.iter().chain(blockers).collect())
            }
            _ => {
                let ask = gic_core::triage::RepoAsk {
                    node_id: "R_1".into(),
                    full_name: "astral-sh/uv".into(),
                    intake: None,
                    limit: 50,
                };
                let r = gh.triage_issues(&ask).await?;
                of(r.issues.iter().map(|i| &i.issue).collect())
            }
        })
    }

    /// #614: only a refusal of the fields alone does that. Another error
    /// beside it, a query GitHub stopped at its resource limits inside the
    /// fields, and a rate limit fail the read as before, and the next read
    /// asks for the fields again.
    #[tokio::test]
    async fn another_error_keeps_the_fields() {
        let fields = fields_errors()[0]["errors"][0].clone();
        let mut limits = fields.clone();
        limits["type"] = json!("RESOURCE_LIMITS_EXCEEDED");
        let mut rate = fields.clone();
        rate["type"] = json!("RATE_LIMITED");
        let other = json!({ "message": "Something went wrong", "path": ["node", "title"] });
        // Errors on the fields that may pass: no type, a node not found, a
        // timeout. They say nothing that lasts.
        let field = |kind: Option<&str>, message: &str| {
            let mut e = json!({ "message": message, "path": ["node", "issueFieldValues"] });
            if let Some(kind) = kind {
                e["type"] = json!(kind);
            }
            e
        };
        let passing = field(None, "Something went wrong while executing your query.");
        let gone = field(Some("NOT_FOUND"), "Could not resolve to a node");
        let slow = field(Some("TIMEOUT"), "Timeout on the issue fields");
        for (errors, want) in [
            (json!([fields, other]), "Something went wrong"),
            (json!([other]), "Something went wrong"),
            (json!([limits]), client::TOO_MUCH),
            (json!([rate]), "rate limited"),
            (json!([passing]), "Something went wrong"),
            (json!([gone]), "Something went wrong"),
            (json!([slow]), "Something went wrong"),
        ] {
            let refusal = json!({ "data": null, "errors": errors });
            let (gh, seen, _server) = refusing_host("github.com", refusal).await;
            for _ in 0..2 {
                let e = read_issues(&gh, "detail").await.unwrap_err();
                let said = e.to_string();
                assert!(
                    said.contains(want) || want.starts_with("Something"),
                    "{errors}: {said}"
                );
                assert!(!client::fields_refused(&e), "{errors}: {said}");
            }
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 2, "{errors}");
            assert!(seen.iter().all(|q| q.contains("issueFieldValues")));
        }
    }

    /// #614: a denied field beside a row an organization hides is the
    /// fields' refusal; the row stays hidden in the read after it.
    #[tokio::test]
    async fn a_hidden_row_beside_refused_fields_is_no_other_error() {
        let refusal = json!({ "data": null, "errors": [
            { "type": "FORBIDDEN", "path": ["search", "nodes", 1],
              "extensions": { "saml_failure": true },
              "message": "Resource protected by organization SAML enforcement." },
            fields_errors()[1]["errors"][0],
        ] });
        let (gh, seen, _server) = refusing_host("github.com", refusal).await;
        assert!(read_issues(&gh, "search").await.unwrap().0 > 0);
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    /// #614, #676: the reads without fields are the reads less the
    /// spreads and the fragments of the fields and the status, and nothing
    /// else.
    #[test]
    fn the_reads_without_fields_lack_only_the_fields() {
        let fragment = include_str!("issue_fields.graphql");
        let status = include_str!("issue_status.graphql");
        let parts =
            |q: &'static IssueQueries| [q.search, q.detail, q.by_number, q.related, q.triage];
        for (with, without) in parts(&ISSUES_CLOUD)
            .into_iter()
            .zip(parts(&ISSUES_CLOUD_NO_FIELDS))
        {
            let spreads = with.matches(" ...IssueFields").count();
            let status_spreads = with.matches(" ...IssueStatus").count();
            assert!(spreads > 0 && status_spreads == spreads);
            assert!(!without.contains("IssueFields") && !without.contains("issueFieldValues"));
            assert!(!without.contains("IssueStatus") && !without.contains("status {"));
            assert_eq!(
                with.len() - without.len(),
                fragment.len()
                    + spreads * " ...IssueFields".len()
                    + status.len()
                    + status_spreads * " ...IssueStatus".len()
            );
            assert!(without.contains("issueDependenciesSummary"));
        }
    }

    fn no_paging() -> gic_core::provider::Paging<'static, gic_core::issues::IssueRecord> {
        gic_core::provider::Paging {
            first: None,
            pages: None,
            each: None,
        }
    }

    /// A host whose `/meta` answers `status` and `body`, and whose
    /// GraphQL answers an empty issue search; the queries sent.
    async fn issue_host(
        host: &str,
        status: u16,
        body: &str,
    ) -> (GitHub, httpmock::Mock<'static>, Arc<Mutex<Vec<String>>>) {
        let server: &'static httpmock::MockServer =
            Box::leak(Box::new(httpmock::MockServer::start_async().await));
        let meta = server
            .mock_async(|when, then| {
                when.method("GET").path("/meta");
                then.status(status).body(body);
            })
            .await;
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let kept = seen.clone();
        server
            .mock_async(|when, then| {
                when.method("POST").path("/graphql");
                then.respond_with(move |req: &httpmock::HttpMockRequest| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    kept.lock()
                        .unwrap()
                        .push(body["query"].as_str().unwrap().to_owned());
                    let data = json!({ "data": { "search": { "issueCount": 0, "nodes": [],
                        "pageInfo": { "hasNextPage": false, "endCursor": null } } } });
                    httpmock::HttpMockResponse::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(data.to_string())
                        .build()
                });
            })
            .await;
        let pacing = Pacing {
            min_gap: std::time::Duration::ZERO,
            retries: 0,
            ..Pacing::default()
        };
        let endpoint = format!("{}/graphql", server.base_url());
        let token = SecretString::from("t".to_owned());
        let client =
            Client::for_local_test_as(Host::parse(host).unwrap(), &endpoint, token, pacing);
        (GitHub::new(client.unwrap()), meta, seen)
    }
}
