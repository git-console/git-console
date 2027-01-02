//! The request pipeline (ADR 0008, 0013): GraphQL, and REST GET where
//! GraphQL has no equivalent (a PR's file patches, NEX-29).
//!
//! Rules:
//! - The token goes only to the one configured endpoint. Redirects are never
//!   followed, so the token cannot leak to another origin.
//! - A read the host refuses with a 401 asks gh for the token again, once,
//!   and goes out again when gh has a new one for the same account (#1020,
//!   `renewed`). A write is never sent again.
//! - Requests go in two lanes, with a minimum gap between starts in each
//!   (`gate`, NEX-154, NEX-169): one the user waits for, and next to it
//!   one background request, or up to three while the last minute was
//!   light (#1009).
//! - Bodies are capped; a larger answer is an error, not a truncated result.
//! - Server errors and network errors are retried a few times. Rate limits are
//!   not retried here: the caller gets the wait time and schedules.
//! - A GraphQL answer with `errors` is a failed request. Partial data is
//!   never returned (AGENTS.md: a partial fetch never overwrites good data).
//! - Logs hold method, host, status and duration only.
//! - A job's log lives behind a signed link on another host (NEX-31). It is
//!   read with a second client that never sends the token, from allowed
//!   hosts only, and the link, a credential for 10 minutes, is never logged.

use std::sync::{Arc, Once};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gic_core::{Error, Result};
use gic_proto::Host;
use reqwest::header::{
    ACCEPT, AUTHORIZATION, CONTENT_RANGE, HeaderMap, HeaderValue, LOCATION, RANGE, USER_AGENT,
};
use reqwest::{Response, StatusCode};
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;

use crate::gate::Kind;

/// A search page holds up to 100 PRs with full bodies; bot PR bodies are often
/// 10–30 KB and may reach 65,536 characters. 16 MiB covers a worst-case page.
const BODY_CAP: usize = 16 * 1024 * 1024;
const MAX_HOST_TEXT: usize = 200;
/// What the log calls a GraphQL request.
const GRAPHQL: &str = "POST graphql";
/// The largest part of a job log read (NEX-31): its last 4 MiB, about
/// 30,000 lines. A failure is near the end.
pub const LOG_WINDOW: usize = 4 * 1024 * 1024;

/// Tunables. Tests shorten the waits.
#[derive(Debug, Clone)]
pub struct Pacing {
    pub min_gap: Duration,
    /// The most background requests in flight, while the last minute was
    /// light (`gate`, #1009). 1: always serial.
    pub background_wide: usize,
    pub retries: u32,
    pub backoff_base: Duration,
    /// Connect, read and whole-request timeouts (ADR 0008).
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub request_timeout: Duration,
    /// An open HTTP/2 connection that sent nothing for this long while a
    /// request waits is asked if it lives; no answer for as long again
    /// ends it (#934). Twice this must be under `read_timeout`.
    pub ping_after: Duration,
    /// A 502 or 504 that took this long is GitHub stopping a slow query
    /// (at 10 s): `TIMED_OUT`, never sent again (NEX-99).
    pub query_limit: Duration,
    /// The largest answer body read, counted chunk by chunk.
    pub body_cap: usize,
    /// The largest part of a job log read.
    pub log_window: usize,
    /// The least time between two writes: GitHub asks for at least one
    /// second between mutating requests (NEX-127).
    pub mutation_gap: Duration,
    /// The least time between two asks for a new token (#1020): a sign-in
    /// that stays refused does not start gh for each request.
    pub renew_gap: Duration,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            min_gap: Duration::from_millis(250),
            background_wide: 3,
            retries: 3,
            backoff_base: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(5),
            read_timeout: Duration::from_secs(15),
            request_timeout: Duration::from_secs(30),
            ping_after: Duration::from_secs(5),
            query_limit: Duration::from_secs(8),
            body_cap: BODY_CAP,
            log_window: LOG_WINDOW,
            mutation_gap: Duration::from_secs(1),
            renew_gap: Duration::from_secs(60),
        }
    }
}

/// What every client of gic has: no redirects, the timeouts, and a check
/// that an open connection still lives (#934). All requests to a host share
/// one HTTP/2 connection, and a request that timed out does not end it. A
/// laptop that woke up, or changed its network, holds a dead one: every
/// read then timed out for as long as the system kept it (Go's client had
/// the same fault, golang/go#39750). A ping goes out only while a request
/// waits.
fn transport(pacing: &Pacing, https_only: bool) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(https_only)
        .connect_timeout(pacing.connect_timeout)
        .read_timeout(pacing.read_timeout)
        .timeout(pacing.request_timeout)
        .http2_keep_alive_interval(pacing.ping_after)
        .http2_keep_alive_timeout(pacing.ping_after)
}

/// Asks for the token again (`gh auth token`). It blocks: the client runs
/// it on the blocking pool.
pub type Renew = Arc<dyn Fn() -> Result<SecretString> + Send + Sync>;

/// The token in use, and how many a refusal replaced before it.
#[derive(Clone)]
struct Held {
    turn: u64,
    secret: SecretString,
}

/// Whose token it is: the user's database ID and the token's scopes. The
/// cache is one account's, built for these scopes.
#[derive(Debug, PartialEq, Eq)]
struct SignedIn {
    user_db_id: u64,
    scopes: String,
}

/// What a 401 does to a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    /// A read: with a new token it goes out again.
    ReadAgain,
    /// A write: the caller says that nothing was sent.
    Says,
}

pub struct Client {
    http: reqwest::Client,
    host: Host,
    endpoint: String,
    /// REST root, for example `https://api.github.com`.
    rest_base: String,
    token: std::sync::RwLock<Held>,
    /// How to get a newer token. `None`: it came from the environment,
    /// which does not change while gic runs.
    renew: Option<Renew>,
    /// Set by the first good `viewer` read: a new token must be its.
    signed_in: std::sync::OnceLock<SignedIn>,
    /// When gh was asked for a new token last. Held while one is asked
    /// for, so requests refused together ask once.
    renewing: Mutex<Option<Instant>>,
    pacing: Pacing,
    /// Whose turn it is, and how many go at once (NEX-169, #1009).
    gate: crate::gate::Gate,
    /// When the last write was sent, for `Pacing::mutation_gap`.
    last_mutation: Mutex<Option<Instant>>,
    /// Only a client for a local test server allows http.
    https_only: bool,
    /// For job logs on their storage host: no token, no GitHub headers.
    /// Built on the first log read.
    blob: std::sync::OnceLock<reqwest::Client>,
    /// The GraphQL budget the last answer named (#459).
    graphql_budget: std::sync::Mutex<Option<gic_core::provider::Budget>>,
}

/// A conditional REST answer.
#[derive(Debug)]
pub enum Conditional<T> {
    /// 304: nothing changed since the ETag.
    NotModified,
    Page {
        data: T,
        /// The cursor of the next (older) page, if any.
        next: Option<String>,
        etag: Option<String>,
    },
}

/// A REST path below the root: it starts with `/`, names no other host,
/// and has no `.` or `..` segment, also percent-encoded. A compare's
/// `a...b` is one segment and passes. The URL parser reads `\` as `/`,
/// so a path with one is refused too.
fn checked_path(path: &str) -> Result<()> {
    let route = path.split('?').next().unwrap_or_default();
    let dots = |seg: &str| {
        let seg = seg.to_ascii_lowercase().replace("%2e", ".");
        seg == "." || seg == ".."
    };
    if !path.starts_with('/')
        || path.contains("://")
        || route.contains('\\')
        || route.split('/').any(dots)
    {
        return Err(Error::Internal(format!("bad REST path `{path}`")));
    }
    Ok(())
}

/// The `after` cursor of the `rel="next"` link. Only cursor characters
/// pass, so nothing else reaches a URL.
pub fn next_cursor(link: &str) -> Option<String> {
    let next = link.split(',').find(|part| part.contains("rel=\"next\""))?;
    let url = next
        .split(';')
        .next()?
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>');
    let query = url.split_once('?')?.1;
    let value = query.split('&').find_map(|kv| kv.strip_prefix("after="))?;
    let decoded = value
        .replace("%3D", "=")
        .replace("%2B", "+")
        .replace("%2F", "/");
    decoded
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'=' | b'+' | b'/' | b'-' | b'_'))
        .then_some(decoded)
}

/// A cursor for a query string: `+`, `/` and `=` are escaped.
pub fn encode_cursor(cursor: &str) -> String {
    cursor
        .replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D")
}

/// A GraphQL answer plus the token scopes the host reported.
#[derive(Debug)]
pub struct Answer<T> {
    pub data: T,
    /// `X-OAuth-Scopes`, sorted and comma-joined. Empty for fine-grained tokens.
    pub scopes: String,
    /// Nodes an organization kept from the token (NEX-63), with why. Only
    /// `graphql_partial` returns an answer with any.
    pub denied: Vec<crate::access::Denied>,
    /// Host paths of explicit access errors. A caller can identify missing
    /// rows without treating the number of errors as a row count.
    pub denied_paths: Vec<Vec<serde_json::Value>>,
    /// `graphql_nodes`: the places of the IDs GitHub has no node for.
    /// `graphql_partial`: those of the repos a search names
    /// (`search::with_repos`) that GitHub does not know.
    pub gone: Vec<usize>,
}

/// The REST API version the answers' shapes are read for (NEX-63). The
/// next one, 2026-03-10, drops `merge_commit_sha`.
const API_VERSION: &str = "2022-11-28";

impl Client {
    /// Client for github.com or a GitHub Enterprise host.
    pub fn new(host: Host, token: SecretString) -> Result<Self> {
        let endpoint = graphql_endpoint(&host);
        Self::build(host, endpoint, token, Pacing::default(), true)
    }

    /// Client for a local test server. Only `http` URLs whose host is
    /// exactly `127.0.0.1`, `::1` or `localhost`, any port, with no user
    /// or password: the token must never leave the machine. The URL is
    /// parsed, never matched by prefix: in `http://localhost:x@evil/`
    /// the host is `evil` (NEX-174). https is refused: test servers
    /// speak http, and the client is built for http.
    pub fn for_local_test(endpoint: &str, token: SecretString, pacing: Pacing) -> Result<Self> {
        if !is_loopback_http(endpoint) {
            return Err(Error::Internal(
                "test clients may only use loopback URLs".into(),
            ));
        }
        Self::build(
            Host::github_com(),
            endpoint.to_owned(),
            token,
            pacing,
            false,
        )
    }

    /// `for_local_test`, but the client says it talks to `host`: a test
    /// of what gic sends to another kind of host (NEX-193).
    #[cfg(test)]
    pub(crate) fn for_local_test_as(
        host: Host,
        endpoint: &str,
        token: SecretString,
        pacing: Pacing,
    ) -> Result<Self> {
        let mut client = Self::for_local_test(endpoint, token, pacing)?;
        client.host = host;
        Ok(client)
    }

    fn build(
        host: Host,
        endpoint: String,
        token: SecretString,
        pacing: Pacing,
        https_only: bool,
    ) -> Result<Self> {
        install_crypto_provider();
        if https_only {
            let api = reqwest::Url::parse(&endpoint).ok();
            let api = api.as_ref().and_then(reqwest::Url::host_str);
            check_proxy(&host.to_string(), api.unwrap_or(host.domain()))?;
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/vnd.github+json"),
        );
        headers.insert(
            USER_AGENT,
            HeaderValue::from_static(concat!("gic/", env!("CARGO_PKG_VERSION"))),
        );
        // Stable node IDs in the new format (ADR 0006).
        headers.insert("X-Github-Next-Global-ID", HeaderValue::from_static("1"));
        let http = transport(&pacing, https_only)
            .default_headers(headers)
            .build()
            .map_err(|e| cannot_build(&host.to_string(), &e))?;
        let rest_base = endpoint
            .strip_suffix("/graphql")
            .map(|base| {
                // GitHub Enterprise Server: `/api/graphql` and `/api/v3`.
                if base.ends_with("/api") {
                    format!("{base}/v3")
                } else {
                    base.to_owned()
                }
            })
            .ok_or_else(|| Error::Internal("the endpoint does not end in /graphql".into()))?;
        Ok(Self {
            http,
            host,
            endpoint,
            rest_base,
            token: std::sync::RwLock::new(Held {
                turn: 0,
                secret: token,
            }),
            renew: None,
            signed_in: std::sync::OnceLock::new(),
            renewing: Mutex::new(None),
            gate: crate::gate::Gate::new(pacing.min_gap, pacing.background_wide),
            pacing,
            last_mutation: Mutex::new(None),
            https_only,
            blob: std::sync::OnceLock::new(),
            graphql_budget: std::sync::Mutex::new(None),
        })
    }

    /// Ask `renew` for the token again when the host refuses it (#1020).
    #[must_use]
    pub fn renewed_by(mut self, renew: Renew) -> Self {
        self.renew = Some(renew);
        self
    }

    /// The host named the token's owner: a later token must be the same
    /// account's, with the same scopes.
    pub(crate) fn signed_in(&self, user_db_id: u64, scopes: &str) {
        let _ = self.signed_in.set(SignedIn {
            user_db_id,
            scopes: scopes.to_owned(),
        });
    }

    fn held(&self) -> Held {
        self.token
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The host refused the token of `turn`: whether a newer one is in
    /// use now. gh's token can expire while gic runs (after 8 hours,
    /// since gh 2.108), and gh then has a new one. Never a loop: at most
    /// one ask per `renew_gap`. A token of another account or with other
    /// scopes is not taken: the caller's reconnect opens the right cache.
    async fn renewed(&self, turn: u64) -> bool {
        let (Some(renew), Some(owner)) = (&self.renew, self.signed_in.get()) else {
            return false;
        };
        let mut asked = self.renewing.lock().await;
        let held = self.held();
        if held.turn != turn {
            return true;
        }
        if asked.is_some_and(|at| at.elapsed() < self.pacing.renew_gap) {
            return false;
        }
        tracing::info!(host = %self.host, "the token was refused; asking for a new one");
        let renew = Arc::clone(renew);
        let got = tokio::task::spawn_blocking(move || renew()).await;
        *asked = Some(Instant::now());
        let secret = match got {
            Ok(Ok(secret)) => secret,
            Ok(Err(e)) => {
                tracing::warn!("no new token: {}", e.log_text());
                return false;
            }
            Err(e) => {
                tracing::warn!("no new token: {}", Error::stopped("token", &e).log_text());
                return false;
            }
        };
        if secret.expose_secret() == held.secret.expose_secret() {
            tracing::info!("the token did not change");
            return false;
        }
        match self.owner_of(&secret).await {
            Ok(now) if now == *owner => {}
            Ok(_) => {
                tracing::warn!("the new token is another account's, or has other scopes");
                return false;
            }
            Err(e) => {
                tracing::warn!("the new token does not work: {}", e.log_text());
                return false;
            }
        }
        *self
            .token
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Held {
            turn: turn + 1,
            secret,
        };
        tracing::info!("a new token is in use");
        true
    }

    /// Whose token `secret` is, as the host says.
    async fn owner_of(&self, secret: &SecretString) -> Result<SignedIn> {
        let body = serde_json::json!({ "query": crate::VIEWER, "variables": {} });
        let (status, headers, bytes) = self
            .send_with(
                secret,
                |http| http.post(&self.endpoint).json(&body),
                "POST graphql",
            )
            .await?;
        self.classified(status, &headers, &bytes)?;
        let answer: Answer<crate::ViewerData> =
            decode(&self.host, &headers, &bytes, (Asked::Query, false))?;
        Ok(SignedIn {
            user_db_id: answer.data.user_db_id(&self.host)?,
            scopes: answer.scopes,
        })
    }

    /// The GraphQL budget the host's last answer named (#459).
    pub fn graphql_budget(&self) -> Option<gic_core::provider::Budget> {
        *self
            .graphql_budget
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    /// Run one GraphQL query and decode `data` into `T`.
    pub async fn graphql<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<Answer<T>> {
        self.read(query, variables, Asked::Query).await
    }

    /// A read, retried as any query.
    async fn read<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: serde_json::Value,
        asked: Asked,
    ) -> Result<Answer<T>> {
        let body = serde_json::json!({ "query": query, "variables": variables });
        let mut attempt = 0;
        loop {
            match self.send_once(&body, Refused::ReadAgain).await {
                Err(e) if retryable(&e) && attempt < self.pacing.retries => {
                    let wait = self.pacing.backoff_base * 2u32.pow(attempt);
                    tracing::warn!(host = %self.host, attempt, "retrying after: {}", e.log_text());
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                other => {
                    return self.heed(other.and_then(|(headers, bytes)| {
                        decode(&self.host, &headers, &bytes, (asked, asks_status(query)))
                    }));
                }
            }
        }
    }

    /// Like `graphql`, but an answer where organizations kept some nodes
    /// from the token (SAML SSO, OAuth-app restrictions) comes back with
    /// the rest and the denials, as `gh status` does (NEX-63). The caller
    /// must treat it as incomplete.
    pub async fn graphql_partial<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<Answer<T>> {
        self.read(query, variables, Asked::Partial).await
    }

    /// Like `graphql_partial`, for a batch by node ID (`nodes(ids:)`): a
    /// node GitHub cannot find is named in `Answer::gone`, and the rest
    /// of the batch comes with it (#645; live on cli/cli, 2026-11-24:
    /// one gone ID of 21 gave 20 nodes and a `null`). The same holds for
    /// the fields `p{i}` of one `node`, a batch by number.
    pub async fn graphql_nodes<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<Answer<T>> {
        self.read(query, variables, Asked::Nodes).await
    }

    /// The whole answer, `data` and `errors`, as GitHub sent it: for the
    /// fixture contract, which compares shapes (NEX-92).
    #[cfg(test)]
    pub(crate) async fn envelope(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let body = serde_json::json!({ "query": query, "variables": variables });
        let (_, bytes) = self.send_once(&body, Refused::ReadAgain).await?;
        serde_json::from_slice(&bytes).map_err(|e| Error::Internal(unexpected(&e)))
    }

    /// Run one GraphQL mutation: sent once, never retried. A retry after a
    /// timeout could apply a write twice (GitHub has no idempotency key).
    pub async fn mutate<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<Answer<T>> {
        let body = serde_json::json!({ "query": query, "variables": variables });
        let mut last = self.space_mutation().await;
        let sent = self.send_once(&body, Refused::Says).await;
        *last = Some(Instant::now());
        let (headers, bytes) = sent.map_err(refused_write)?;
        decode(&self.host, &headers, &bytes, (Asked::Mutation, false))
    }

    /// Run one GraphQL mutation of several fields, sent once as `mutate`:
    /// one answer or error for each of `fields` (their names in `query`),
    /// in order. GitHub answers each on its own.
    pub async fn mutate_each(
        &self,
        query: &str,
        variables: serde_json::Value,
        fields: &[String],
    ) -> Result<Vec<Result<serde_json::Value>>> {
        let body = serde_json::json!({ "query": query, "variables": variables });
        let mut last = self.space_mutation().await;
        let sent = self.send_once(&body, Refused::Says).await;
        *last = Some(Instant::now());
        let (headers, bytes) = sent.map_err(refused_write)?;
        decode_each(&self.host, &headers, &bytes, fields)
    }

    /// Wait until `mutation_gap` has passed since the last write ended.
    /// Hold the guard while the write is sent, then stamp its end: a
    /// write that waited behind a slow read still keeps the gap.
    async fn space_mutation(&self) -> tokio::sync::MutexGuard<'_, Option<Instant>> {
        let last = self.last_mutation.lock().await;
        if let Some(prev) = *last {
            let next = prev + self.pacing.mutation_gap;
            let now = Instant::now();
            if next > now {
                tokio::time::sleep(next - now).await;
            }
        }
        last
    }

    /// GET one REST page, `path` below the REST root (it must start with
    /// `/`). Retried like a query: a GET changes nothing. A 404 is
    /// `NotFound`. Returns the JSON and whether a next page exists.
    pub async fn rest_get<T: DeserializeOwned>(&self, path: &str) -> Result<(T, bool)> {
        self.rest_page(path, false).await
    }

    /// `rest_get` of `/repos/{name}`. GitHub answers a name that a repo had
    /// before with a 301 to `/repositories/{id}`: that form alone, on the
    /// same REST root, is followed, once.
    pub async fn rest_get_repo<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        Ok(self.rest_page(path, true).await?.0)
    }

    /// Where a renamed repo is: a URL of `/repositories/{id}` below this
    /// host's REST root.
    fn renamed(&self, headers: &HeaderMap) -> Option<String> {
        let to = headers.get("location")?.to_str().ok()?;
        let id = to
            .strip_prefix(self.rest_base.as_str())?
            .strip_prefix("/repositories/")?;
        let digits = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| to.to_owned())
    }

    async fn rest_page<T: DeserializeOwned>(
        &self,
        path: &str,
        mut follow: bool,
    ) -> Result<(T, bool)> {
        checked_path(path)?;
        let mut url = format!("{}{path}", self.rest_base);
        let mut attempt = 0;
        loop {
            let sent = self
                .send_raw(
                    |http| http.get(&url).header("X-GitHub-Api-Version", API_VERSION),
                    "GET",
                    Refused::ReadAgain,
                )
                .await;
            let answer = match sent {
                Ok((StatusCode::MOVED_PERMANENTLY, headers, _))
                    if follow && self.renamed(&headers).is_some() =>
                {
                    follow = false;
                    url = self.renamed(&headers).unwrap_or(url);
                    continue;
                }
                Ok((status, headers, bytes)) => self
                    .classified(status, &headers, &bytes)
                    .map(|()| (headers, bytes)),
                Err(e) => Err(e),
            };
            match answer {
                Err(e) if retryable(&e) && attempt < self.pacing.retries => {
                    let wait = self.pacing.backoff_base * 2u32.pow(attempt);
                    tracing::warn!(host = %self.host, attempt, "retrying after: {}", e.log_text());
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                Err(Error::Host { message, .. }) if message.starts_with("HTTP 404") => {
                    return Err(Error::NotFound {
                        what: format!("{path} on {}", self.host),
                    });
                }
                Err(e) => return Err(e),
                Ok((headers, bytes)) => {
                    let next = headers
                        .get("link")
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|l| l.contains("rel=\"next\""));
                    let data = serde_json::from_slice(&bytes).map_err(|e| Error::Host {
                        host: self.host.to_string(),
                        message: unexpected(&e),
                    })?;
                    return Ok((data, next));
                }
            }
        }
    }

    /// One REST POST, sent once and never retried (ADR 0019, ADR 0024): a
    /// lost answer may have applied it. `path` as for `rest_get`. A 404 is
    /// `NotFound`, a 422 `HostRefused`; the answer's body is not read
    /// further.
    pub async fn rest_post_once(&self, path: &str, body: &serde_json::Value) -> Result<()> {
        checked_path(path)?;
        let url = format!("{}{path}", self.rest_base);
        let mut last = self.space_mutation().await;
        let sent = self
            .send(
                |http| {
                    http.post(&url)
                        .header("X-GitHub-Api-Version", API_VERSION)
                        .json(body)
                },
                "POST",
                Refused::Says,
            )
            .await;
        *last = Some(Instant::now());
        match sent {
            Err(Error::Host { message, .. }) if message.starts_with("HTTP 404") => {
                Err(Error::NotFound {
                    what: format!("{path} on {}", self.host),
                })
            }
            other => other.map(|_| ()).map_err(refused_write),
        }
    }

    /// GET one REST page with `If-None-Match: etag`. A 304 answer means
    /// "unchanged" and costs no rate limit. Not retried on 5xx: the next
    /// scheduled poll tries again. The next page's cursor comes from the
    /// `Link` header (`after=…`).
    pub async fn rest_get_if<T: DeserializeOwned>(
        &self,
        path: &str,
        etag: Option<&str>,
    ) -> Result<Conditional<T>> {
        checked_path(path)?;
        let url = format!("{}{path}", self.rest_base);
        let etag_value = etag
            .map(HeaderValue::from_str)
            .transpose()
            .map_err(|_| Error::Internal("a stored ETag cannot be sent".into()))?;
        let result = self
            .send(
                |http| {
                    let req = http.get(&url).header("X-GitHub-Api-Version", API_VERSION);
                    match &etag_value {
                        Some(v) => req.header(reqwest::header::IF_NONE_MATCH, v),
                        None => req,
                    }
                },
                "GET",
                Refused::ReadAgain,
            )
            .await;
        let (headers, bytes) = match result {
            Err(Error::Host { message, .. }) if message.starts_with("HTTP 304") => {
                return Ok(Conditional::NotModified);
            }
            Err(Error::Host { message, .. }) if message.starts_with("HTTP 404") => {
                return Err(Error::NotFound {
                    what: format!("{path} on {}", self.host),
                });
            }
            other => other?,
        };
        let header = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let next = header("link").and_then(|l| next_cursor(&l));
        let data = serde_json::from_slice(&bytes).map_err(|e| Error::Host {
            host: self.host.to_string(),
            message: unexpected(&e),
        })?;
        Ok(Conditional::Page {
            data,
            next,
            etag: header("etag"),
        })
    }

    async fn send_once(
        &self,
        body: &serde_json::Value,
        refused: Refused,
    ) -> Result<(HeaderMap, Vec<u8>)> {
        self.send(
            |http| http.post(&self.endpoint).json(body),
            GRAPHQL,
            refused,
        )
        .await
    }

    /// One request: in its lane's turn, paced, authorized, capped, classified.
    async fn send(
        &self,
        make: impl Fn(&reqwest::Client) -> reqwest::RequestBuilder,
        what: &str,
        refused: Refused,
    ) -> Result<(HeaderMap, Vec<u8>)> {
        let (status, headers, bytes) = self.send_raw(make, what, refused).await?;
        self.classified(status, &headers, &bytes)?;
        Ok((headers, bytes))
    }

    /// `classify`, heeded.
    fn classified(&self, status: StatusCode, headers: &HeaderMap, body: &[u8]) -> Result<()> {
        self.heed(classify(&self.host, status, headers, body))
    }

    /// After a rate limit, background requests go one at a time for a
    /// while (#1009).
    fn heed<T>(&self, answer: Result<T>) -> Result<T> {
        if matches!(answer, Err(Error::RateLimited { .. })) {
            self.gate.narrow();
        }
        answer
    }

    /// `send` without the classification: the caller reads the status.
    async fn send_raw(
        &self,
        make: impl Fn(&reqwest::Client) -> reqwest::RequestBuilder,
        what: &str,
        refused: Refused,
    ) -> Result<(StatusCode, HeaderMap, Vec<u8>)> {
        let held = self.held();
        let sent = self.send_with(&held.secret, &make, what).await?;
        if sent.0 != StatusCode::UNAUTHORIZED
            || refused == Refused::Says
            || !self.renewed(held.turn).await
        {
            return Ok(sent);
        }
        self.send_with(&self.held().secret, &make, what).await
    }

    /// One request with this token.
    async fn send_with(
        &self,
        token: &SecretString,
        make: impl FnOnce(&reqwest::Client) -> reqwest::RequestBuilder,
        what: &str,
    ) -> Result<(StatusCode, HeaderMap, Vec<u8>)> {
        // Hold the place in the lane for the whole request.
        let lane = gic_core::provider::lane();
        let kind = if what == GRAPHQL {
            Kind::Graphql
        } else {
            Kind::Rest
        };
        let permit = self.gate.enter(lane, kind).await;
        let start = Instant::now();

        let mut auth = HeaderValue::from_str(&format!("Bearer {}", token.expose_secret()))
            .map_err(|_| Error::Auth {
                message: "the token contains characters that cannot be sent".into(),
                remediation: "Check GH_TOKEN, or run `gh auth login` again.".into(),
            })?;
        auth.set_sensitive(true);

        let resp = make(&self.http)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| self.network(&e))?;
        let status = resp.status();
        tracing::debug!(
            host = %self.host,
            %status,
            ms = start.elapsed().as_millis() as u64,
            waited_ms = permit.waited.as_millis() as u64,
            ?lane,
            "{what}"
        );
        let headers = resp.headers().clone();
        crate::notices::from_headers(&self.host, &headers);
        if let Some(seen) = graphql_budget_of(&headers) {
            let mut budget = self
                .graphql_budget
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *budget = Some(merge_budget(*budget, seen));
        }
        let cap = self.pacing.body_cap;
        let bytes = read_capped(resp, cap).await.map_err(|e| match e {
            ReadError::TooLarge => Error::Host {
                host: self.host.to_string(),
                message: format!("{TOO_LARGE} {} KiB", cap / 1024),
            },
            ReadError::Network(e) => self.network(&e),
        })?;
        // GitHub stops a query that runs longer than 10 s with a 502 or
        // 504. The same query would time out again, and each timeout costs
        // rate-limit points for an hour (GitHub docs): not retryable.
        let gave_up = matches!(status.as_u16(), 502 | 504);
        if gave_up && start.elapsed() >= self.pacing.query_limit {
            return Err(Error::Host {
                host: self.host.to_string(),
                message: format!("{TIMED_OUT} (HTTP {})", status.as_u16()),
            });
        }
        Ok((status, headers, bytes))
    }

    /// The log of a finished job (NEX-31): GitHub answers with a signed
    /// link to its storage; the log is read from there without the token.
    /// Its last `log_window` bytes when it is larger. A job that still
    /// runs has no log yet: `NotFound`. An expired log is HTTP 410.
    pub async fn job_log(&self, repo: &str, job_id: u64) -> Result<gic_core::ci::JobLog> {
        let repo = crate::files::checked_name(repo)?;
        let path = format!("/repos/{repo}/actions/jobs/{job_id}/logs");
        checked_path(&path)?;
        let url = format!("{}{path}", self.rest_base);
        let (status, headers, bytes) = self
            .send_raw(
                |http| http.get(&url).header("X-GitHub-Api-Version", API_VERSION),
                "GET job log",
                Refused::ReadAgain,
            )
            .await?;
        if status == StatusCode::NOT_FOUND {
            return Err(Error::NotFound {
                what: format!("the log of job {job_id}: a running job has none yet"),
            });
        }
        // GitHub's body for this says only "Server Error".
        if status == StatusCode::GONE {
            return Err(Error::Host {
                host: self.host.to_string(),
                message: "HTTP 410: GitHub no longer keeps this log; logs expire after \
                          the repo's retention (90 days by default)"
                    .into(),
            });
        }
        if status != StatusCode::FOUND {
            self.classified(status, &headers, &bytes)?;
            return Err(self.bad("GitHub sent no link to the log"));
        }
        let link = headers
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| reqwest::Url::parse(v).ok())
            .ok_or_else(|| self.bad("GitHub sent no link to the log"))?;
        if !self.log_host_allowed(&link) {
            return Err(self.bad("the log is stored on a host gic does not read from"));
        }
        let window = self.pacing.log_window as u64;
        let (head, total) = match self.log_part(&link, 0, window).await? {
            Part::Whole(bytes) => return Ok(whole(bytes)),
            Part::Range { bytes, total } => (bytes, total),
        };
        // Bytes 0..len with nothing after them: the whole log.
        if total == head.len() as u64 {
            return Ok(whole(head));
        }
        // One more read for the end; a log that changes between the two
        // reads is an error, never a guess at where its bytes go.
        let start = total.saturating_sub(window);
        match self.log_part(&link, start, window).await? {
            Part::Range { bytes, total: now }
                if now == total && start.checked_add(bytes.len() as u64) == Some(total) =>
            {
                Ok(gic_core::ci::JobLog {
                    bytes,
                    total,
                    start,
                })
            }
            // The storage ignored the range: what it sent is all of it.
            Part::Whole(bytes) => Ok(whole(bytes)),
            Part::Range { .. } => Err(self.bad("the log changed while it was read; open it again")),
        }
    }

    /// GitHub's log storage (Azure blobs), or the account's own host.
    /// Only a client for a local test server reads from loopback.
    fn log_host_allowed(&self, link: &reqwest::Url) -> bool {
        let Some(host) = link.host_str() else {
            return false;
        };
        if !self.https_only {
            return matches!(host, "127.0.0.1" | "localhost");
        }
        // An Enterprise host can name a port.
        let own = match link.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        link.scheme() == "https"
            && (host.ends_with(".blob.core.windows.net")
                || own.eq_ignore_ascii_case(self.host.domain()))
    }

    /// Up to `len` bytes of the log from `from`, checked against what the
    /// storage says it sent (RFC 9110 §14.4, §15.3.7).
    async fn log_part(&self, link: &reqwest::Url, from: u64, len: u64) -> Result<Part> {
        // Never a default client: it would follow redirects and allow http.
        let blob = match self.blob.get() {
            Some(client) => client,
            None => {
                // `NO_PROXY` can name the API's host and not this one.
                if self.https_only {
                    check_proxy(&self.host.to_string(), link.host_str().unwrap_or_default())?;
                }
                let client = transport(&self.pacing, self.https_only)
                    .build()
                    .map_err(|e| cannot_build(&self.host.to_string(), &e))?;
                self.blob.get_or_init(|| client)
            }
        };
        let range = format!("bytes={from}-{}", from + len - 1);
        // Never the error's text: it holds the link.
        let resp = blob
            .get(link.clone())
            .header(RANGE, range)
            .send()
            .await
            .map_err(|e| self.network(&e))?;
        let status = resp.status();
        tracing::debug!(%status, "GET job log part");
        let range = resp
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(content_range);
        match status {
            StatusCode::OK | StatusCode::PARTIAL_CONTENT => {}
            // An empty log has no byte 0 to send (§15.5.17).
            StatusCode::RANGE_NOT_SATISFIABLE
                if from == 0 && matches!(range, Some(ContentRange::Unsatisfied(0))) =>
            {
                return Ok(Part::Whole(Vec::new()));
            }
            StatusCode::FORBIDDEN => {
                return Err(self.bad("the link to the log expired; ask for it again"));
            }
            s => return Err(self.bad(&format!("the log storage answered HTTP {}", s.as_u16()))),
        }
        let cap = len as usize;
        let bytes = read_capped(resp, cap).await.map_err(|e| match e {
            ReadError::TooLarge => self.bad(&format!(
                "the log storage sent more than {} KiB",
                cap / 1024
            )),
            ReadError::Network(e) => self.network(&e),
        })?;
        if status == StatusCode::OK {
            return Ok(Part::Whole(bytes));
        }
        // A part must say where its bytes are, start where they were asked
        // for, hold exactly them, and end inside the log.
        let placed = match range {
            Some(ContentRange::Bytes {
                first,
                last,
                total: Some(total),
            }) if first == from && last < total && last - first + 1 == bytes.len() as u64 => {
                Some(total)
            }
            _ => None,
        };
        match placed {
            Some(total) => Ok(Part::Range { bytes, total }),
            None => Err(self.bad("the log storage sent a part gic cannot place")),
        }
    }

    fn bad(&self, message: &str) -> Error {
        Error::Host {
            host: self.host.to_string(),
            message: message.into(),
        }
    }

    fn network(&self, e: &reqwest::Error) -> Error {
        Error::Network {
            host: self.host.to_string(),
            message: why(e).into(),
        }
    }
}

enum ReadError {
    TooLarge,
    Network(reqwest::Error),
}

async fn read_capped(mut resp: Response, cap: usize) -> std::result::Result<Vec<u8>, ReadError> {
    if resp.content_length().is_some_and(|n| n > cap as u64) {
        return Err(ReadError::TooLarge);
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(ReadError::Network)? {
        if buf.len() + chunk.len() > cap {
            return Err(ReadError::TooLarge);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// What the log storage sent for one range request.
enum Part {
    /// HTTP 200: the range was ignored and this is the whole log.
    Whole(Vec<u8>),
    /// HTTP 206: the bytes from the asked start, inside a log of `total`.
    Range { bytes: Vec<u8>, total: u64 },
}

fn whole(bytes: Vec<u8>) -> gic_core::ci::JobLog {
    gic_core::ci::JobLog {
        total: bytes.len() as u64,
        bytes,
        start: 0,
    }
}

/// A `Content-Range` header (RFC 9110 §14.4).
#[derive(Debug, PartialEq, Eq)]
enum ContentRange {
    /// `bytes first-last/total`; `total` is `None` for `*`.
    Bytes {
        first: u64,
        last: u64,
        total: Option<u64>,
    },
    /// `bytes */total`, sent with 416.
    Unsatisfied(u64),
}

/// `None` for anything but a well-formed byte range.
fn content_range(value: &str) -> Option<ContentRange> {
    // Digits only: `u64::from_str` also takes a leading `+`.
    fn number(s: &str) -> Option<u64> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    }
    let (unit, rest) = value.split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (range, total) = rest.split_once('/')?;
    if range == "*" {
        return number(total).map(ContentRange::Unsatisfied);
    }
    let (first, last) = range.split_once('-')?;
    let (first, last) = (number(first)?, number(last)?);
    let total = match total {
        "*" => None,
        n => Some(number(n)?),
    };
    (first <= last).then_some(ContentRange::Bytes { first, last, total })
}

/// Map a non-success HTTP answer to an error. `Ok` means status 2xx.
fn classify(host: &Host, status: StatusCode, headers: &HeaderMap, body: &[u8]) -> Result<()> {
    if status.is_success() {
        return Ok(());
    }
    let host_s = host.to_string();
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if status == StatusCode::UNAUTHORIZED {
        return Err(Error::Auth {
            message: format!("{host} rejected the token"),
            remediation: "Run `gh auth refresh`, or `gh auth login` again.".into(),
        });
    }
    if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
        if let Some(wait) = rate_limit_wait(headers, body) {
            return Err(Error::RateLimited {
                host: host_s,
                retry_after_secs: wait,
            });
        }
        // A 429 is a rate limit even without headers: wait GitHub's minimum.
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(Error::RateLimited {
                host: host_s,
                retry_after_secs: 60,
            });
        }
        if status == StatusCode::FORBIDDEN
            && let Some(d) = crate::access::denied(
                None,
                header("x-github-sso").is_some(),
                &message_of(body),
                headers,
                host,
            )
        {
            return Err(d.error(host));
        }
    }
    Err(Error::Host {
        host: host_s,
        message: format!("HTTP {}: {}", status.as_u16(), host_text(&message_of(body))),
    })
}

/// The longest wait a host answer can ask for. GitHub's limits reset within
/// one hour; a later reset is clock skew or a proxy, and must not stop
/// syncing for longer (NEX-52).
pub const MAX_WAIT_SECS: u64 = 3_600;

/// Seconds to wait, if this is a rate-limit answer: `retry-after` first, then
/// the primary limit's reset time, then GitHub's secondary-limit message.
/// At most `MAX_WAIT_SECS`.
fn rate_limit_wait(headers: &HeaderMap, body: &[u8]) -> Option<u64> {
    asked_wait(headers, body).map(|secs| secs.min(MAX_WAIT_SECS))
}

fn asked_wait(headers: &HeaderMap, body: &[u8]) -> Option<u64> {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if let Some(secs) = header("retry-after").and_then(|v| v.trim().parse::<u64>().ok()) {
        return Some(secs);
    }
    if header("x-ratelimit-remaining") == Some("0") {
        let reset = header("x-ratelimit-reset").and_then(|v| v.parse::<u64>().ok())?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        return Some(reset.saturating_sub(now).max(1));
    }
    if message_of(body)
        .to_ascii_lowercase()
        .contains("secondary rate limit")
    {
        return Some(60);
    }
    None
}

/// The GraphQL budget an answer names (#459): its `x-ratelimit-*`
/// headers when the resource is `graphql`. REST answers name `core`,
/// searches `search`: their own budgets.
fn graphql_budget_of(headers: &HeaderMap) -> Option<gic_core::provider::Budget> {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if header("x-ratelimit-resource")? != "graphql" {
        return None;
    }
    let number = |name: &str| header(name)?.trim().parse::<u64>().ok();
    let reset_secs = i64::try_from(number("x-ratelimit-reset")?).ok()?;
    Some(gic_core::provider::Budget {
        remaining: number("x-ratelimit-remaining")?,
        limit: number("x-ratelimit-limit")?,
        reset_ms: reset_secs.checked_mul(1_000)?,
    })
}

/// The budget after an answer: a later window replaces the stored one;
/// in the same window the lower count wins, because the two lanes'
/// answers can arrive out of order and points are only spent.
fn merge_budget(
    stored: Option<gic_core::provider::Budget>,
    seen: gic_core::provider::Budget,
) -> gic_core::provider::Budget {
    match stored {
        Some(s) if s.reset_ms == seen.reset_ms => gic_core::provider::Budget {
            remaining: s.remaining.min(seen.remaining),
            ..seen
        },
        Some(s) if s.reset_ms > seen.reset_ms => s,
        _ => seen,
    }
}

/// The message of a query GitHub stopped because it ran too long.
pub const TIMED_OUT: &str = "the query took too long";
/// The message of an answer over the body cap.
pub const TOO_LARGE: &str = "answer larger than";
/// The message of a query GitHub stopped at its resource limits.
pub const TOO_MUCH: &str = "GitHub stopped the query: it reads too much at once";

/// The message when the token may not read commit statuses (#1067).
pub const NO_STATUSES: &str = "this token may not read the state of the checks of a private repo; \
                               give it the permission \"Commit statuses: read\"";

/// The message of a query whose issue fields (#614) or issue status
/// (#676) GitHub refused.
pub const FIELDS_REFUSED: &str = "GitHub refused the issue fields or status";

/// GitHub refused the issue fields (#614) or the issue status (#676) of a
/// read, and nothing else: the read without them can work.
pub fn fields_refused(e: &Error) -> bool {
    refusal_of(e).is_some()
}

/// How GitHub refused the issue fields or status: `FORBIDDEN` or
/// `undefinedField`, its own words. `None`: no refusal of them.
pub fn refusal_of(e: &Error) -> Option<&'static str> {
    let Error::Host { message, .. } = e else {
        return None;
    };
    let rest = message.strip_prefix(FIELDS_REFUSED)?.strip_prefix(" (")?;
    LASTING
        .into_iter()
        .find(|k| rest.starts_with(&format!("{k})")))
}

/// The refusals of a field that stay (#614), as GitHub types them: the
/// token may not read it (`type: FORBIDDEN`), or the host has no such
/// field (`extensions.code: undefinedField`, a validation error).
const LASTING: [&str; 2] = ["FORBIDDEN", "undefinedField"];

/// GitHub stopped the query because it asked for too much: it ran too
/// long, or reached the resource limits (NEX-99). The same query would
/// stop again; ask for less.
pub fn asked_too_much(e: &Error) -> bool {
    timed_out(e) || matches!(e, Error::Host { message, .. } if message.starts_with(TOO_MUCH))
}

/// GitHub stopped the query because it ran too long (NEX-99).
pub fn timed_out(e: &Error) -> bool {
    matches!(e, Error::Host { message, .. } if message.starts_with(TIMED_OUT))
}

/// HTTP 422 on a write: the host refused it as it is (NEX-196). Sending
/// the same write again gets the same answer; nothing was applied.
fn refused_write(e: Error) -> Error {
    match e {
        Error::Host { host, message } if message.starts_with("HTTP 422") => {
            Error::HostRefused { host, message }
        }
        // GitHub stopped it after 10 s: it can have run, as after any 5xx.
        Error::Host { host, message } if message.starts_with(TIMED_OUT) => Error::Host {
            host,
            message: format!("HTTP 5xx: {message}"),
        },
        other => other,
    }
}

pub(crate) fn retryable(e: &Error) -> bool {
    e.is_transient()
}

#[derive(serde::Deserialize)]
struct Envelope<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GqlError>,
    /// GitHub's warnings are in `extensions.warnings` (`notices`).
    #[serde(default)]
    extensions: Option<serde_json::Value>,
    #[serde(default)]
    warnings: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct GqlError {
    #[serde(default)]
    message: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    extensions: Option<serde_json::Value>,
    #[serde(default)]
    path: Option<Vec<serde_json::Value>>,
}

/// Whether a query asks for the issue status (#676): only such a query
/// can have it refused.
fn asks_status(query: &str) -> bool {
    query.contains("fragment IssueStatus on Issue")
}

impl GqlError {
    /// The names in the path of what GitHub refused, by its type and not
    /// by its words: they name the kind of token. An organization's denial
    /// (`access::denied`) has the same type: ask for it first.
    fn forbidden(&self) -> Option<Vec<&str>> {
        (self.kind.as_deref() == Some("FORBIDDEN")).then(|| {
            (self.path.iter().flatten())
                .filter_map(serde_json::Value::as_str)
                .collect()
        })
    }

    /// One check run or check suite of a list that this token may not read
    /// (#1067). A fine-grained token never can in a private repo: GitHub
    /// has no "Checks" permission for it. The rest of the answer is good:
    /// the rollup's state and the lists' counts are there, and each
    /// withheld node is `null` with an error of its own.
    fn withholds_check(&self) -> bool {
        let node = matches!(self.path.as_deref(), Some([.., i]) if i.is_u64());
        node && self
            .forbidden()
            .is_some_and(|names| matches!(names[..], [.., "contexts" | "checkSuites", "nodes"]))
    }

    /// The app that made a check, which another organization owns and keeps
    /// from this token: by an IP allow list (live, 2026-12-31: Cursor's
    /// Bugbot on grafana/grafana#137900), or by its other rules. It says
    /// nothing about the PR's own repo. The check is there with `app: null`,
    /// as GitHub sends it for a private app without an error.
    fn withholds_app(&self) -> bool {
        self.forbidden()
            .is_some_and(|names| matches!(names[..], [.., "checkSuite", "app"]))
    }

    /// The number of the repo that a search names (`search::with_repos`).
    fn named_repo(&self) -> Option<usize> {
        let [alias] = self.path.as_deref()? else {
            return None;
        };
        alias
            .as_str()?
            .strip_prefix(crate::search::NAMED)?
            .parse()
            .ok()
    }

    /// The whole rollup refused: the token lacks "Commit statuses". Its
    /// `null` would read as "no checks", so the read fails.
    fn withholds_rollup(&self) -> bool {
        self.forbidden()
            .is_some_and(|names| matches!(names[..], [.., "statusCheckRollup" | "ci"]))
    }

    /// It names the issue fields (#614) or the issue status (#676) by its
    /// path. The fields: as the query ran (`["node", "issueFieldValues"]`),
    /// or when GitHub has no such field (`["fragment IssueFields",
    /// "issueFieldValues"]`). The status, a GitHub preview: when GitHub has
    /// no such field, or no longer a part of it, a path in its fragment
    /// (`["fragment IssueStatus", "status"]`); as the query ran, a path
    /// that ends in `status` or a part of it (`["node", "status"]`,
    /// `["search", "nodes", 0, "status", "category"]`), and only in a query
    /// that asks for it (`asks_status`): no other field of the issue reads
    /// is called `status`. A query GitHub stopped at its resource limits
    /// names the place it reached: that is no refusal.
    ///
    /// Only a refusal that stays counts (`LASTING`): a timeout, a "Something
    /// went wrong" with no type, or a node not found there fails the read as
    /// any other error, and the next read asks for them again.
    fn refuses_issue_fields(&self, asks_status: bool) -> Option<&'static str> {
        let code = self.extensions.as_ref().and_then(|x| x.get("code"));
        let how = LASTING.into_iter().find(|k| {
            self.kind.as_deref() == Some(*k) || code.and_then(|c| c.as_str()) == Some(*k)
        })?;
        let names: Vec<&str> = (self.path.iter().flatten())
            .filter_map(serde_json::Value::as_str)
            .collect();
        let fields = names.contains(&"issueFieldValues");
        let in_fragment = names.first() == Some(&"fragment IssueStatus");
        let ran = asks_status
            && names
                .iter()
                .rposition(|n| *n == "status")
                .is_some_and(|at| {
                    names[at + 1..]
                        .iter()
                        .all(|n| matches!(*n, "name" | "category" | "key"))
                });
        (fields || in_fragment || ran).then_some(how)
    }
}

/// What a request asked, for `decode`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// A query: any error fails it.
    Query,
    /// A query that takes the nodes organizations let through (NEX-63).
    Partial,
    /// `Partial`, for a batch by node ID: a gone node fails only itself.
    Nodes,
    /// A mutation: an `UNPROCESSABLE` error is a refusal (NEX-196).
    Mutation,
}

/// What one error of an answer means.
fn error_of(host: &Host, headers: &HeaderMap, first: &GqlError, asked: Asked) -> Error {
    let bad = |what: String| Error::Host {
        host: host.to_string(),
        message: what,
    };
    if first.kind.as_deref() == Some("RATE_LIMITED")
        || first.message.to_ascii_lowercase().contains("rate limit")
    {
        // GraphQL rate limits come as HTTP 200; the headers say how long.
        return Error::RateLimited {
            host: host.to_string(),
            retry_after_secs: rate_limit_wait(headers, b"").unwrap_or(60),
        };
    }
    if first.kind.as_deref() == Some("RESOURCE_LIMITS_EXCEEDED") {
        // Since 2025-09 a costly query stops with partial data (NEX-76).
        // Nothing of it is stored; the same query would stop again.
        return bad(format!("{TOO_MUCH} (resource limits)"));
    }
    if first.withholds_rollup() {
        return Error::no_permission(host.to_string(), NO_STATUSES);
    }
    if first.kind.as_deref() == Some("NOT_FOUND") {
        // A node that is gone, or that this token cannot see.
        return Error::NotFound {
            what: host_text(&first.message),
        };
    }
    if asked == Asked::Mutation && first.kind.as_deref() == Some("FORBIDDEN") {
        // The viewer may not do this here ("does not have the correct
        // permissions to execute"): nothing applied, and the repo's
        // other issues get the same answer (review of #610).
        return Error::no_permission(host.to_string(), &host_text(&first.message));
    }
    if asked == Asked::Mutation && first.kind.as_deref() == Some("UNPROCESSABLE") {
        // GitHub refused the write as it is: a stale head, a merge
        // method or queue the repo does not have, a merged PR
        // (`write_sandbox_answers.json`). Retrying gives the same.
        return Error::HostRefused {
            host: host.to_string(),
            message: host_text(&first.message),
        };
    }
    bad(host_text(&first.message))
}

/// `decode` for a mutation of several fields. A field with a value ran,
/// whatever else failed; a field without one takes the error that names
/// it, else one that names no field.
fn decode_each(
    host: &Host,
    headers: &HeaderMap,
    bytes: &[u8],
    fields: &[String],
) -> Result<Vec<Result<serde_json::Value>>> {
    let env: Envelope<serde_json::Value> =
        serde_json::from_slice(bytes).map_err(|e| Error::Host {
            host: host.to_string(),
            message: unexpected(&e),
        })?;
    crate::notices::from_graphql(host, env.extensions.as_ref(), env.warnings.as_ref());
    let error = |e: &GqlError| {
        let saml = e
            .extensions
            .as_ref()
            .and_then(|x| x.get("saml_failure"))
            .and_then(serde_json::Value::as_bool)
            == Some(true);
        let denied = crate::access::denied(e.kind.as_deref(), saml, &e.message, headers, host);
        match (denied, error_of(host, headers, e, Asked::Mutation)) {
            (Some(d), _) => d.error(host),
            // No type and no field: GitHub does not say what ran.
            (None, Error::Host { host, message }) if e.kind.is_none() && e.path.is_none() => {
                Error::Host {
                    host,
                    message: format!("unexpected answer: {message}"),
                }
            }
            (None, e) => e,
        }
    };
    let names = |e: &GqlError, field: &str| {
        let first = e.path.as_ref().and_then(|p| p.first()?.as_str());
        first == Some(field)
    };
    let any = env
        .errors
        .iter()
        .find(|e| !fields.iter().any(|f| names(e, f)));
    let Some(mut data) = env.data.filter(serde_json::Value::is_object) else {
        return Err(match any.or(env.errors.first()) {
            Some(e) => error(e),
            None => Error::Host {
                host: host.to_string(),
                message: "unexpected answer: no data".into(),
            },
        });
    };
    Ok(fields
        .iter()
        .map(|field| {
            let value = data.get_mut(field).map(serde_json::Value::take);
            if let Some(value) = value.filter(|v| !v.is_null()) {
                return Ok(value);
            }
            match env.errors.iter().find(|e| names(e, field)).or(any) {
                Some(e) => Err(error(e)),
                // As `write::check_answer`.
                None => Err(Error::Host {
                    host: host.to_string(),
                    message: "GitHub made no change".into(),
                }),
            }
        })
        .collect())
}

/// The issue fields (#614) or the issue status (#676) refused, and
/// nothing else: every error is a lasting refusal of them, or a denial of
/// a row beside them. Before the denials: a denied field hides no row.
fn fields_refusal(
    errors: &[GqlError],
    headers: &HeaderMap,
    host: &Host,
    asks_status: bool,
) -> Option<Error> {
    let deny = |e: &GqlError| {
        let saml = e
            .extensions
            .as_ref()
            .and_then(|x| x.get("saml_failure"))
            .and_then(serde_json::Value::as_bool)
            == Some(true);
        crate::access::denied(e.kind.as_deref(), saml, &e.message, headers, host).is_some()
    };
    let refuses = |e: &GqlError| e.refuses_issue_fields(asks_status);
    let first = errors.iter().find(|e| refuses(e).is_some())?;
    let how = refuses(first)?;
    errors
        .iter()
        .all(|e| refuses(e).is_some() || deny(e))
        .then(|| Error::Host {
            host: host.to_string(),
            message: format!("{FIELDS_REFUSED} ({how}): {}", host_text(&first.message)),
        })
}

/// `asks_status`: the query asks for the issue status (#676).
fn decode<T: DeserializeOwned>(
    host: &Host,
    headers: &HeaderMap,
    bytes: &[u8],
    (asked, asks_status): (Asked, bool),
) -> Result<Answer<T>> {
    let partial = matches!(asked, Asked::Partial | Asked::Nodes);
    let bad = |what: String| Error::Host {
        host: host.to_string(),
        message: what,
    };
    let mut env: Envelope<T> = match serde_json::from_slice(bytes) {
        Ok(env) => env,
        Err(e) => {
            // GitHub sets the parent of a refused field to `null`, so the
            // answer does not parse as the read's shape (#614).
            let errors = serde_json::from_slice::<Envelope<serde::de::IgnoredAny>>(bytes)
                .map(|env| env.errors)
                .unwrap_or_default();
            if asked != Asked::Mutation
                && let Some(refused) = fields_refusal(&errors, headers, host, asks_status)
            {
                return Err(refused);
            }
            return Err(bad(unexpected(&e)));
        }
    };
    crate::notices::from_graphql(host, env.extensions.as_ref(), env.warnings.as_ref());
    // A rate limit anywhere in a read's answer binds the account: never
    // hidden behind a gone node or a denial before it (review of #655). A
    // mutation's first error says what happened to it.
    let limit = env
        .errors
        .iter()
        .find(|e| e.kind.as_deref() == Some("RATE_LIMITED"));
    if let Some(e) = limit.filter(|_| asked != Asked::Mutation) {
        return Err(error_of(host, headers, e, asked));
    }
    // The repos a search names, asked for beside it: what GitHub says of
    // one tells nothing of the rows.
    let mut unknown = Vec::new();
    if asked == Asked::Partial {
        (env.errors).retain(|e| match e.named_repo() {
            None => true,
            Some(i) => {
                if e.kind.as_deref() == Some("NOT_FOUND") {
                    unknown.push(i);
                }
                false
            }
        });
    }
    // Nodes an organization kept from the token (NEX-63).
    let deny = |e: &GqlError| {
        let saml = e
            .extensions
            .as_ref()
            .and_then(|x| x.get("saml_failure"))
            .and_then(serde_json::Value::as_bool)
            == Some(true);
        crate::access::denied(e.kind.as_deref(), saml, &e.message, headers, host)
    };
    // Checks this token may not read (#1067): each is `null` in its list,
    // so the reader sees that the list is not whole.
    if asked != Asked::Mutation {
        (env.errors).retain(|e| !e.withholds_check() || deny(e).is_some());
        (env.errors).retain(|e| !e.withholds_app());
    }
    if asked != Asked::Mutation
        && let Some(refused) = fields_refusal(&env.errors, headers, host, asks_status)
    {
        return Err(refused);
    }
    // Of a batch by node ID, the place of a node GitHub cannot find.
    let gone_at = |e: &GqlError| -> Option<usize> {
        if asked != Asked::Nodes || e.kind.as_deref() != Some("NOT_FOUND") {
            return None;
        }
        match e.path.as_deref() {
            Some([nodes, i]) if nodes.as_str() == Some("nodes") => {
                i.as_u64().and_then(|i| usize::try_from(i).ok())
            }
            Some([node, p]) if node.as_str() == Some("node") => {
                p.as_str()?.strip_prefix('p')?.parse().ok()
            }
            _ => None,
        }
    };
    let gone: Vec<usize> = env.errors.iter().filter_map(gone_at).collect();
    let others = || env.errors.iter().filter(|e| gone_at(e).is_none());
    let denied: Vec<crate::access::Denied> = others().map_while(deny).collect();
    if (!denied.is_empty() || !gone.is_empty()) && denied.len() + gone.len() == env.errors.len() {
        let denied_paths = others().filter_map(|e| e.path.clone()).collect();
        return match (partial, env.data, denied.first()) {
            (true, Some(data), _) => Ok(Answer {
                data,
                scopes: scopes(headers),
                denied,
                denied_paths,
                gone: if partial && gone.is_empty() {
                    unknown
                } else {
                    gone
                },
            }),
            (_, _, Some(d)) => Err(d.error(host)),
            (_, _, None) => Err(bad("answer has no data".into())),
        };
    }
    // Other errors too: a denial first still names its cause. A partial
    // read expects denials, so it judges by the other errors: a gone node
    // lets a caller read in halves (`checks`), a rate limit holds, a
    // costly batch is split (NEX-140, NEX-143).
    if !partial && let Some(d) = denied.first() {
        return Err(d.error(host));
    }
    if let Some(first) = others().find(|e| !partial || deny(e).is_none()) {
        return Err(error_of(host, headers, first, asked));
    }
    let data = env.data.ok_or_else(|| bad("answer has no data".into()))?;
    Ok(Answer {
        data,
        scopes: scopes(headers),
        denied: Vec::new(),
        denied_paths: Vec::new(),
        gone: unknown,
    })
}

fn scopes(headers: &HeaderMap) -> String {
    let raw = headers
        .get("x-oauth-scopes")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let mut list: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    list.sort_unstable();
    list.dedup();
    list.join(",")
}

fn message_of(body: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_owned))
        .unwrap_or_default()
}

/// Host text is data, not instructions: drop control characters and shorten.
pub(crate) fn host_text(text: &str) -> String {
    // The same cleaning as the screen (NEX-52): bidi and invisible marks
    // too, since this text reaches the status line, JSON and the cache.
    let clean = gic_core::text::clean(text);
    match clean.char_indices().nth(MAX_HOST_TEXT) {
        Some((i, _)) => format!("{}…", &clean[..i]),
        None => clean,
    }
}

/// What serde says about an answer. It quotes a value of the wrong type
/// whole, so it is host text: cleaned and cut.
fn unexpected(e: &serde_json::Error) -> String {
    format!("unexpected answer: {}", host_text(&e.to_string()))
}

/// `endpoint` parses as an `http` URL with no user or password, whose
/// host is the IP 127.0.0.1 or ::1, or the name `localhost`. The host is
/// the parser's: userinfo is split off, and an IP is in its canonical
/// form (`[::1]` in brackets). reqwest does not re-export `url::Host`,
/// so the IP is compared as a typed `IpAddr`.
fn is_loopback_http(endpoint: &str) -> bool {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    let Ok(url) = reqwest::Url::parse(endpoint) else {
        return false;
    };
    let host_ok = match url.host_str() {
        Some("localhost") => true,
        Some(host) => host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|ip| {
                ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || ip == IpAddr::V6(Ipv6Addr::LOCALHOST)
            }),
        None => false,
    };
    url.scheme() == "http" && url.username().is_empty() && url.password().is_none() && host_ok
}

/// The largest latest-release answer read: its notes are host text of any
/// length, and only the tag is used.
const RELEASE_CAP: usize = 1024 * 1024;

/// A repo's latest release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestRelease {
    pub tag: String,
    /// `owner/name` of the repo now.
    pub repo: String,
}

/// Reads gic's latest release (NEX-191) with no token, no cookie and no
/// other header than the user agent. GitHub never gives a draft or a
/// pre-release as the latest. No redirect is followed and nothing is
/// retried: the next check comes a day later.
pub struct Releases {
    http: reqwest::Client,
    api: String,
}

impl Releases {
    /// For `api`: `https://api.github.com`, or in tests an http loopback
    /// URL. Slow (TLS setup): build it on the blocking pool (NEX-78).
    pub fn new(api: &str, pacing: &Pacing) -> Result<Self> {
        let https = api == "https://api.github.com";
        if !https && !is_loopback_http(api) {
            return Err(Error::Internal(
                "the release check reads only api.github.com".into(),
            ));
        }
        if https {
            check_proxy("github.com", "api.github.com")?;
        }
        install_crypto_provider();
        let http = transport(pacing, https)
            .build()
            .map_err(|e| cannot_build("github.com", &e))?;
        Ok(Self {
            http,
            api: api.to_owned(),
        })
    }

    /// The latest release of the repo with this numeric ID, which survives
    /// a rename, where a name can go to another person. `None`: the repo
    /// has no release, or cannot be seen without a token (404).
    pub async fn latest(&self, repo_id: u64) -> Result<Option<LatestRelease>> {
        latest_release(&self.http, &self.api, repo_id).await
    }
}

async fn latest_release(
    http: &reqwest::Client,
    api: &str,
    repo_id: u64,
) -> Result<Option<LatestRelease>> {
    let network = |what: &str| Error::Network {
        host: "api.github.com".into(),
        message: what.into(),
    };
    let send_error = |e: reqwest::Error| network(why(&e));
    let resp = http
        .get(format!("{api}/repositories/{repo_id}/releases/latest"))
        .header(ACCEPT, "application/vnd.github+json")
        .header(USER_AGENT, concat!("gic/", env!("CARGO_PKG_VERSION")))
        .send()
        .await
        .map_err(send_error)?;
    let status = resp.status();
    tracing::debug!(%status, "GET latest release");
    match status {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Ok(None),
        s => {
            return Err(Error::Host {
                host: "api.github.com".into(),
                message: format!("the release check answered HTTP {}", s.as_u16()),
            });
        }
    }
    let bytes = read_capped(resp, RELEASE_CAP).await.map_err(|e| match e {
        ReadError::TooLarge => network("the release answer is too large"),
        ReadError::Network(e) => send_error(e),
    })?;
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
        html_url: String,
    }
    serde_json::from_slice::<Release>(&bytes)
        .ok()
        .and_then(|r| {
            Some(LatestRelease {
                repo: gic_core::update::repo_of_release(&r.html_url)?,
                tag: r.tag_name,
            })
        })
        .map(Some)
        .ok_or_else(|| Error::Host {
            host: "api.github.com".into(),
            message: "the release answer is not the expected JSON".into(),
        })
}

/// The GraphQL URL for a host.
pub(crate) fn graphql_endpoint(host: &Host) -> String {
    if host.is_github_com() {
        "https://api.github.com/graphql".to_owned()
    } else if is_ghe_com(host) {
        // GHE.com (data residency): the API lives on `api.<sub>.ghe.com`.
        format!("https://api.{}/graphql", host.domain())
    } else {
        // GitHub Enterprise Server.
        format!("https://{}/api/graphql", host.domain())
    }
}

/// GitHub Enterprise Cloud with data residency: `<subdomain>.ghe.com`.
pub(crate) fn is_ghe_com(host: &Host) -> bool {
    host.domain().ends_with(".ghe.com")
}

/// On Linux, a system with no root certificates: a bare container image.
const NO_ROOTS: &str = "this system has no root certificates. Install its \
     `ca-certificates` package, or set SSL_CERT_FILE to a PEM file with them";

/// A proxy that reads HTTPS, a wrong clock, or an attacker.
const UNTRUSTED: &str = "this system does not trust the certificate it got. \
     Behind a proxy that reads HTTPS, install the proxy's root certificate; \
     else check the clock";

/// Why a request failed. Never the error's own text: it can hold the link.
fn why(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "timed out"
    } else if matches!(tls_error(e), Some(rustls::Error::InvalidCertificate(_))) {
        UNTRUSTED
    } else if e.is_connect() {
        "connection failed"
    } else {
        "request failed"
    }
}

/// Why reqwest could not build a client. The one cause outside gic is a
/// system with no root certificates, which is no bug of gic.
fn cannot_build(host: &str, e: &(dyn std::error::Error + 'static)) -> Error {
    match tls_error(e) {
        Some(rustls::Error::General(m)) if m.contains("No CA certificates") => Error::Network {
            host: host.to_owned(),
            message: NO_ROOTS.into(),
        },
        Some(tls) => Error::Internal(format!("cannot build HTTP client: {tls}")),
        None => Error::Internal(format!("cannot build HTTP client: {e}")),
    }
}

/// The TLS error under `e`. The `source` of an `io::Error` skips the error
/// it wraps, and TLS errors come wrapped in two of them.
fn tls_error<'a>(e: &'a (dyn std::error::Error + 'static)) -> Option<&'a rustls::Error> {
    std::iter::successors(Some(e), |e| match e.downcast_ref::<std::io::Error>() {
        Some(io) => io.get_ref().map(|e| e as _),
        None => e.source(),
    })
    .find_map(|e| e.downcast_ref())
}

/// An error when a request to the host name `target` cannot go through the
/// proxy that the environment names. Call it before each client that
/// leaves this machine; `host` is the host the user knows.
fn check_proxy(host: &str, target: &str) -> Result<()> {
    match proxy_refusal(target, |k| std::env::var(k).ok()) {
        Some(message) => Err(Error::Network {
            host: host.to_owned(),
            message,
        }),
        None => Ok(()),
    }
}

/// Why the proxy that the environment names cannot carry a request to
/// `target`: reqwest drops a value it cannot read and connects directly,
/// so a user behind a proxy went around it without a word (security audit
/// 2026-12-30). The words name the variable, never its value: it can hold
/// a password. The order is reqwest's: of two spellings the first one that
/// is set, also when it is empty (`HTTPS_PROXY= gic` is no proxy).
/// `NO_PROXY` still wins.
fn proxy_refusal(target: &str, env: impl Fn(&str) -> Option<String>) -> Option<String> {
    let first = |names: [&'static str; 2]| {
        names
            .into_iter()
            .find_map(|n| env(n).map(|v| (n, v)))
            .filter(|(_, v)| !v.is_empty())
    };
    let (var, value) =
        first(["HTTPS_PROXY", "https_proxy"]).or_else(|| first(["ALL_PROXY", "all_proxy"]))?;
    let skipped = first(["NO_PROXY", "no_proxy"]).is_some_and(|(_, list)| {
        list.split(',').map(str::trim).any(|entry| {
            let entry = entry.trim_start_matches('.');
            entry == "*"
                || (!entry.is_empty()
                    && (target.eq_ignore_ascii_case(entry)
                        || target
                            .to_ascii_lowercase()
                            .ends_with(&format!(".{}", entry.to_ascii_lowercase()))))
        })
    });
    let scheme = value.split_once("://").map_or("http", |(s, _)| s);
    let known = ["http", "https"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s));
    let readable = is_proxy_address(&value);
    if skipped || (known && readable) {
        return None;
    }
    let why = if known {
        "it is not a proxy URL"
    } else {
        "gic takes http and https proxies only"
    };
    Some(format!(
        "cannot use the proxy in {var}: {why}. Set HTTPS_PROXY to an http proxy, or add \
         {target} to NO_PROXY to connect without one"
    ))
}

/// Whether reqwest reads `value` as a proxy. It parses an `http::Uri`,
/// which takes fewer characters than a URL and, with no scheme, no path.
fn is_proxy_address(value: &str) -> bool {
    let (url, rest) = match value.split_once("://") {
        Some((_, rest)) => (value.to_owned(), rest),
        None if value.contains(['/', '?']) => return false,
        None => (format!("http://{value}"), value),
    };
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (login, host) = rest[..end].split_once('@').unwrap_or(("", &rest[..end]));
    let plain = |c: char| c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:".contains(c);
    !host.is_empty()
        && login.chars().all(|c| plain(c) || c == '%')
        && host.chars().all(|c| plain(c) || "[]".contains(c))
        && rest[end..].chars().all(|c| plain(c) || "/?%@".contains(c))
        && reqwest::Url::parse(&url).is_ok_and(|u| u.has_host())
}

fn install_crypto_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Fails only if another provider was installed first; that one is used.
        let _ = crypto_provider().install_default();
    });
}

/// aws-lc-rs with X25519 as the first classical group.
///
/// A TLS 1.3 client sends key shares for its first post-quantum and its
/// first classical group. rustls 0.23.48 made P-384 the first classical
/// one, and GitHub takes X25519 and P-256 only (checked 2026-12-30): each
/// new connection then needed a second round trip (`HelloRetryRequest`).
fn crypto_provider() -> rustls::crypto::CryptoProvider {
    use rustls::crypto::aws_lc_rs::{self, kx_group};
    rustls::crypto::CryptoProvider {
        kx_groups: vec![
            kx_group::X25519MLKEM768,
            kx_group::X25519,
            kx_group::SECP256R1,
            kx_group::SECP384R1,
        ],
        ..aws_lc_rs::default_provider()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// reqwest gives the TLS error inside an `io::Error`, whose `source`
    /// skips it: an untrusted certificate read as "connection failed".
    #[test]
    fn a_tls_error_is_found_in_an_io_error() {
        let untrusted = rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
        let wrapped = std::io::Error::other(std::io::Error::other(untrusted.clone()));
        assert_eq!(tls_error(&wrapped), Some(&untrusted));
        assert_eq!(tls_error(&std::io::Error::other("reset")), None);
    }

    /// An HTTP/2 host on a local port. Its first connection answers one
    /// request and is silent for ever after that, as a connection is after
    /// the network under it changed; each later one answers all. Returns
    /// the address and the connections made.
    fn host_with_a_dead_connection() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        const HEADERS: u8 = 1;
        const SETTINGS: u8 = 4;
        const PING: u8 = 6;
        const ACK: u8 = 1;
        let frame = |kind: u8, flags: u8, stream: u32, body: &[u8]| {
            let mut f = vec![0, 0, u8::try_from(body.len()).unwrap(), kind, flags];
            f.extend(stream.to_be_bytes());
            f.extend(body);
            f
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let made = Arc::new(AtomicUsize::new(0));
        let count = made.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let first = count.fetch_add(1, Ordering::SeqCst) == 0;
                std::thread::spawn(move || {
                    let mut conn = conn.unwrap();
                    let mut preface = [0; 24];
                    conn.read_exact(&mut preface).unwrap();
                    conn.write_all(&frame(SETTINGS, 0, 0, &[])).unwrap();
                    let mut dead = false;
                    let mut head = [0; 9];
                    while conn.read_exact(&mut head).is_ok() {
                        let len = u32::from_be_bytes([0, head[0], head[1], head[2]]);
                        let mut body = vec![0; len as usize];
                        conn.read_exact(&mut body).unwrap();
                        let stream = u32::from_be_bytes([head[5], head[6], head[7], head[8]]);
                        let answer = match (head[3], head[4] & ACK) {
                            _ if dead => continue,
                            (SETTINGS, 0) => frame(SETTINGS, ACK, 0, &[]),
                            (PING, 0) => frame(PING, ACK, 0, &body),
                            (HEADERS, _) => {
                                dead = first;
                                // END_STREAM and END_HEADERS; `:status 200`.
                                frame(HEADERS, 0x5, stream, &[0x88])
                            }
                            _ => continue,
                        };
                        conn.write_all(&answer).unwrap();
                    }
                });
            }
        });
        (address, made)
    }

    /// #934: a connection that died with no word is left within twice
    /// `ping_after`, and the next request gets a new one. Without the
    /// ping every later request waited on it and timed out.
    #[tokio::test]
    async fn a_dead_connection_is_left_for_a_new_one() {
        install_crypto_provider();
        let pacing = Pacing {
            ping_after: Duration::from_millis(200),
            read_timeout: Duration::from_secs(3),
            ..Pacing::default()
        };
        assert!(Pacing::default().ping_after * 2 < Pacing::default().read_timeout);
        let (address, made) = host_with_a_dead_connection();
        let http = transport(&pacing, false)
            .http2_prior_knowledge()
            .build()
            .unwrap();
        let connections = || made.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(http.get(&address).send().await.unwrap().status(), 200);
        assert_eq!(connections(), 1);
        let began = Instant::now();
        assert!(http.get(&address).send().await.is_err(), "it was lost");
        assert!(began.elapsed() < pacing.read_timeout, "before the timeout");
        assert_eq!(http.get(&address).send().await.unwrap().status(), 200);
        assert_eq!(connections(), 2);
    }

    /// GitHub takes X25519 and no post-quantum group: a first
    /// ClientHello with no X25519 share costs every new connection a
    /// second round trip.
    #[test]
    fn the_first_hello_has_an_x25519_key_share() {
        let config = rustls::ClientConfig::builder_with_provider(crypto_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        let name = "api.github.com".try_into().unwrap();
        let mut tls = rustls::ClientConnection::new(config.into(), name).unwrap();
        let mut hello = Vec::new();
        tls.write_tls(&mut hello).unwrap();
        // A key share entry: the group (2 bytes), the length (2), the key.
        let share = |entry: [u8; 4]| hello.windows(4).any(|w| w == entry);
        assert!(share([0x00, 0x1d, 0x00, 0x20]), "X25519, 32 bytes");
        assert!(
            share([0x11, 0xec, 0x04, 0xc0]),
            "X25519MLKEM768, 1216 bytes"
        );
        assert!(!share([0x00, 0x18, 0x00, 0x61]), "P-384, 97 bytes");
    }

    /// #459: an answer names the GraphQL budget in its `x-ratelimit-*`
    /// headers. REST (`core`) and search answers name other budgets; a
    /// missing or malformed header names none.
    #[test]
    fn an_answer_names_the_graphql_budget() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.insert(*k, HeaderValue::from_static(v));
            }
            h
        };
        let full = [
            ("x-ratelimit-resource", "graphql"),
            ("x-ratelimit-remaining", "4321"),
            ("x-ratelimit-limit", "5000"),
            ("x-ratelimit-reset", "1800000000"),
        ];
        assert_eq!(
            graphql_budget_of(&headers(&full)),
            Some(gic_core::provider::Budget {
                remaining: 4321,
                limit: 5000,
                reset_ms: 1_800_000_000_000,
            })
        );
        let mut core = full;
        core[0] = ("x-ratelimit-resource", "core");
        assert_eq!(graphql_budget_of(&headers(&core)), None, "REST's own");
        assert_eq!(graphql_budget_of(&headers(&full[..3])), None, "no reset");
        let mut bad = full;
        bad[1] = ("x-ratelimit-remaining", "lots");
        assert_eq!(graphql_budget_of(&headers(&bad)), None, "malformed");
        assert_eq!(graphql_budget_of(&HeaderMap::new()), None);
    }

    /// #459: in one window the lower count wins (the lanes' answers can
    /// arrive out of order); a later window replaces it, an earlier one
    /// is late and changes nothing.
    #[test]
    fn the_budget_keeps_the_lowest_count_of_its_window() {
        let b = |remaining, reset_ms| gic_core::provider::Budget {
            remaining,
            limit: 5_000,
            reset_ms,
        };
        assert_eq!(merge_budget(None, b(900, 10)), b(900, 10));
        assert_eq!(merge_budget(Some(b(800, 10)), b(900, 10)), b(800, 10));
        assert_eq!(merge_budget(Some(b(900, 10)), b(800, 10)), b(800, 10));
        assert_eq!(merge_budget(Some(b(10, 10)), b(4_999, 20)), b(4_999, 20));
        assert_eq!(merge_budget(Some(b(4_999, 20)), b(10, 10)), b(4_999, 20));
    }

    /// NEX-174: a test client sends the token only to loopback over
    /// http. Text before `@` is userinfo, not the host; a name that
    /// starts like a loopback name is another host; https is refused.
    #[test]
    fn a_test_client_takes_only_a_loopback_url() {
        let ok = |u: &str| {
            Client::for_local_test(u, SecretString::from("t".to_owned()), Pacing::default()).is_ok()
        };
        let mut wrong: Vec<String> = [
            "http://127.0.0.1:12345/graphql",
            "http://localhost:12345/graphql",
            "http://[::1]:12345/graphql",
            "http://127.0.0.1/graphql",
        ]
        .into_iter()
        .filter(|u| !ok(u))
        .map(|u| format!("refused: {u}"))
        .collect();
        for bad in [
            "http://localhost:x@evil.example/graphql",
            "http://127.0.0.1:80@evil.example/graphql",
            "http://localhost.evil.example:1/graphql",
            "http://127.0.0.1.nip.io:1/graphql",
            "https://127.0.0.1:1/graphql",
            "http://user@127.0.0.1:1/graphql",
            "http://:pw@127.0.0.1:1/graphql",
            "http://127.0.0.2:1/graphql",
            "http://evil.example/graphql",
            "file:///graphql",
            "not a url",
        ] {
            if ok(bad) {
                wrong.push(format!("allowed: {bad}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// NEX-31: a real client reads a job log only from GitHub's log storage
    /// (Azure blobs) or its own host, over https.
    #[test]
    fn logs_are_read_from_known_hosts_only() {
        let client = Client::new(Host::github_com(), SecretString::from("t".to_owned())).unwrap();
        let allowed = |u: &str| client.log_host_allowed(&reqwest::Url::parse(u).unwrap());
        assert!(allowed(
            "https://productionresultssa19.blob.core.windows.net/actions-results/a/job-logs.txt?sig=x"
        ));
        assert!(allowed("https://github.com/o/r/logs"));
        assert!(!allowed("http://x.blob.core.windows.net/a"), "http");
        assert!(!allowed("https://blob.core.windows.net.evil.com/a"));
        assert!(!allowed("https://evil.com/x.blob.core.windows.net"));
        assert!(!allowed("https://evilblob.core.windows.net/a"));
        assert!(
            !allowed("https://127.0.0.1/a"),
            "loopback only for test clients"
        );
        let ghes = Host::parse("ghe.corp:8443").unwrap();
        let client = Client::new(ghes, SecretString::from("t".to_owned())).unwrap();
        let allowed = |u: &str| client.log_host_allowed(&reqwest::Url::parse(u).unwrap());
        assert!(allowed("https://ghe.corp:8443/logs"), "its own port");
        assert!(!allowed("https://ghe.corp/logs"), "another port");
    }

    /// Security audit 2026-12-30: a value of the wrong type came back
    /// whole in the error, however long.
    #[test]
    fn an_answer_of_the_wrong_type_is_cut_in_the_error() {
        let body = format!("\"{}\"", "x".repeat(1_000_000));
        let e = serde_json::from_str::<u32>(&body).unwrap_err();
        let said = unexpected(&e);
        assert!(said.chars().count() < 300, "{} chars", said.len());
    }

    /// Security audit 2026-12-30: a proxy that gic cannot use is an error,
    /// never a direct connection. The value can hold a password.
    #[test]
    fn a_proxy_gic_cannot_use_is_an_error() {
        let said = |pairs: &[(&str, &str)]| {
            proxy_refusal("api.github.com", |k| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            })
        };
        let socks = ("ALL_PROXY", "socks://user:hunter2@127.0.0.1:1080");
        let message = said(&[socks]).unwrap();
        assert!(message.contains("ALL_PROXY"), "{message}");
        assert!(!message.contains("hunter2"), "{message}");
        assert!(said(&[("https_proxy", "http://u:a b@proxy:1")]).is_some());
        assert!(said(&[("all_proxy", "socks5h://127.0.0.1:1")]).is_some());
        assert!(said(&[socks, ("NO_PROXY", "example.com, localhost")]).is_some());
        // reqwest reads a URL more strictly than a browser does.
        for bad in [
            "http://u:a^b@proxy.corp:3128",
            "http://u:a|b@proxy.corp:3128",
            "http://u:{ab}@proxy.corp:3128",
            "proxy.corp:3128/",
            "http://",
            "http://u:p@",
            "http://pröxy.corp",
        ] {
            assert!(said(&[("HTTPS_PROXY", bad)]).is_some(), "{bad}");
        }
        for fine in [
            &[][..],
            &[("HTTPS_PROXY", "")],
            &[("HTTPS_PROXY", ""), ("https_proxy", "socks://127.0.0.1:1")],
            &[("HTTPS_PROXY", "http://u:a%5Eb@proxy.corp:3128/")],
            &[("HTTPS_PROXY", "http://[::1]:3128")],
            &[("HTTPS_PROXY", "http://proxy.corp:3128/a?b")],
            &[("HTTPS_PROXY", "proxy.corp:3128")],
            &[("HTTPS_PROXY", "http://u:p@proxy.corp:3128")],
            &[("HTTPS_PROXY", "HTTPS://proxy.corp")],
            &[("HTTPS_PROXY", "http://proxy.corp"), socks],
            &[("HTTP_PROXY", "socks://127.0.0.1:1")],
            &[socks, ("NO_PROXY", "localhost,.github.com")],
            &[socks, ("no_proxy", "*")],
        ] {
            assert_eq!(said(fine), None, "{fine:?}");
        }
    }

    /// Traversal segments are refused, also encoded; a compare's three
    /// dots inside a segment are not traversal.
    #[test]
    fn rest_paths_refuse_dot_segments() {
        for bad in [
            "repos/x",
            "/repos/../user",
            "/repos/x/..",
            "/repos/./x",
            "/repos/%2E%2e/user",
            "/repos\\..\\user",
            "/repos/x?u=https://evil",
        ] {
            assert!(checked_path(bad).is_err(), "{bad}");
        }
        for good in [
            "/repositories/5/compare/abc...def?per_page=1",
            "/repositories/5/activity?after=a..b",
        ] {
            assert!(checked_path(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn endpoints_per_host_kind() {
        let at = |d: &str| graphql_endpoint(&Host::parse(d).unwrap());
        assert_eq!(at("github.com"), "https://api.github.com/graphql");
        assert_eq!(at("acme.ghe.com"), "https://api.acme.ghe.com/graphql");
        assert_eq!(at("git.corp:8443"), "https://git.corp:8443/api/graphql");
    }

    #[test]
    fn scopes_are_normalized() {
        let mut h = HeaderMap::new();
        h.insert(
            "x-oauth-scopes",
            HeaderValue::from_static("repo, read:org,  gist, repo"),
        );
        assert_eq!(scopes(&h), "gist,read:org,repo");
        assert_eq!(scopes(&HeaderMap::new()), "");
    }

    #[test]
    fn host_text_is_cleaned_and_bounded() {
        assert_eq!(host_text("a\u{1b}[31mb\nc"), "a [31mb c");
        // NEX-52: bidi and invisible marks go too.
        assert_eq!(host_text("x\u{202E}y\u{200B}z"), "x y z");
        let long = "x".repeat(500);
        assert_eq!(host_text(&long).chars().count(), MAX_HOST_TEXT + 1);
    }

    #[test]
    fn rate_limit_wait_order() {
        let mut h = HeaderMap::new();
        h.insert("retry-after", HeaderValue::from_static("30"));
        h.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        assert_eq!(rate_limit_wait(&h, b""), Some(30));
        let body = br#"{"message":"You have exceeded a secondary rate limit."}"#;
        assert_eq!(rate_limit_wait(&HeaderMap::new(), body), Some(60));
        assert_eq!(
            rate_limit_wait(&HeaderMap::new(), br#"{"message":"Forbidden"}"#),
            None
        );
        // NEX-52: a wait past GitHub's hour (a skewed clock, a proxy) is
        // capped.
        let mut far = HeaderMap::new();
        far.insert("retry-after", HeaderValue::from_static("99999999999"));
        assert_eq!(rate_limit_wait(&far, b""), Some(MAX_WAIT_SECS));
        let mut reset = HeaderMap::new();
        reset.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        reset.insert("x-ratelimit-reset", HeaderValue::from_static("99999999999"));
        assert_eq!(rate_limit_wait(&reset, b""), Some(MAX_WAIT_SECS));
    }

    #[test]
    fn a_content_range_is_read_only_when_well_formed() {
        let bytes = |first, last, total| Some(ContentRange::Bytes { first, last, total });
        assert_eq!(content_range("bytes 0-63/200"), bytes(0, 63, Some(200)));
        assert_eq!(
            content_range("Bytes 136-199/200"),
            bytes(136, 199, Some(200))
        );
        assert_eq!(content_range("bytes 0-63/*"), bytes(0, 63, None));
        assert_eq!(
            content_range("bytes */0"),
            Some(ContentRange::Unsatisfied(0))
        );
        for bad in [
            "",
            "bytes",
            "bytes 0-63",
            "items 0-63/200",
            "bytes 63-0/200",
            "bytes +0-63/200",
            "bytes 0-+63/200",
            "bytes -63/200",
            "bytes 0-63/-1",
            "bytes 0-63/2x",
            "bytes */*",
            "bytes 0-18446744073709551616/1",
        ] {
            assert_eq!(content_range(bad), None, "{bad:?}");
        }
    }
}

/// #614: how GitHub refused the issue fields, in its own words, for the
/// one log line: each fixture's answer at the place of the issue fields.
#[cfg(test)]
mod refusal_tests {
    use super::*;

    fn decoded(fixture: &str, path: serde_json::Value) -> Error {
        decoded_of(fixture, path, false)
    }

    /// `asks_status`: the query asks for the issue status (#676).
    fn decoded_of(fixture: &str, path: serde_json::Value, asks_status: bool) -> Error {
        let mut answer: serde_json::Value = serde_json::from_str(fixture).unwrap();
        answer["errors"][0]["path"] = path;
        let host = Host::github_com();
        let bytes = answer.to_string();
        let asked = (Asked::Query, asks_status);
        match decode::<serde_json::Value>(&host, &HeaderMap::new(), bytes.as_bytes(), asked) {
            Err(e) => e,
            Ok(_) => panic!("an error"),
        }
    }

    /// #676: the issue status is a GitHub preview. A lasting refusal of it
    /// is a refusal as for the fields: in its fragment (GitHub has no such
    /// field, or no longer a part of it), or as the query ran, at a path
    /// that ends in `status` or a part of it, in a query that asks for it.
    /// The same answer elsewhere, or for a query that does not ask for the
    /// status, is no refusal: it fails the read as any other error.
    #[test]
    fn a_refusal_of_the_status_is_one_only_where_it_was_asked() {
        let forbidden = include_str!("../tests/fixtures/issue_fields_forbidden.json");
        let undefined = include_str!("../tests/fixtures/issue_fields_undefined.json");
        for path in [
            serde_json::json!(["node", "status"]),
            serde_json::json!(["search", "nodes", 3, "status"]),
            serde_json::json!(["repository", "issue", "status"]),
            serde_json::json!(["node", "subIssues", "nodes", 0, "status", "category"]),
            serde_json::json!(["node", "parent", "status", "category", "key"]),
        ] {
            let e = decoded_of(forbidden, path.clone(), true);
            assert_eq!(refusal_of(&e), Some("FORBIDDEN"), "{path}");
            let e = decoded_of(forbidden, path.clone(), false);
            assert_eq!(refusal_of(&e), None, "not asked: {path}");
        }
        for path in [
            serde_json::json!(["fragment IssueStatus", "status"]),
            serde_json::json!(["fragment IssueStatus", "status", "category", "key"]),
        ] {
            let e = decoded_of(undefined, path.clone(), true);
            assert_eq!(refusal_of(&e), Some("undefinedField"), "{path}");
        }
        for path in [
            serde_json::json!(["node", "statusCheckRollup"]),
            serde_json::json!(["node", "status", "id"]),
            serde_json::json!(["node", "title"]),
            serde_json::json!(["fragment IssueRow", "state"]),
        ] {
            let e = decoded_of(forbidden, path.clone(), true);
            assert_eq!(refusal_of(&e), None, "{path}");
            let e = decoded_of(undefined, path.clone(), true);
            assert_eq!(refusal_of(&e), None, "{path}");
        }
    }

    #[test]
    fn a_refusal_says_how_in_githubs_words() {
        let forbidden = include_str!("../tests/fixtures/issue_fields_forbidden.json");
        let undefined = include_str!("../tests/fixtures/issue_fields_undefined.json");
        let at = serde_json::json!(["node", "issueFieldValues"]);
        let fragment = serde_json::json!(["fragment IssueFields", "issueFieldValues"]);
        assert_eq!(
            refusal_of(&decoded(forbidden, at.clone())),
            Some("FORBIDDEN")
        );
        assert_eq!(
            refusal_of(&decoded(undefined, fragment)),
            Some("undefinedField")
        );
        // The same answers elsewhere are no refusal of the fields.
        let elsewhere = serde_json::json!(["node", "title"]);
        assert_eq!(refusal_of(&decoded(forbidden, elsewhere)), None);
        // Nor is a message that only says the words.
        let said = Error::Host {
            host: "github.com".into(),
            message: format!("{FIELDS_REFUSED} (TIMEOUT): slow"),
        };
        assert_eq!(refusal_of(&said), None);
    }
}

/// #1020: a gh token can expire while gic runs. One place in the client
/// asks gh for the new one, so no caller can forget it.
#[cfg(test)]
mod renewed_token {
    use super::*;
    use crate::GitHub;
    use gic_core::ErrorCode;
    use gic_core::provider::Provider;
    use httpmock::MockServer;
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TOKEN: &str = "gho_testtoken123";

    const NEW: &str = "gho_testtoken456";

    /// A gh that gives `token`, and how often it was asked.
    fn gives(token: &'static str) -> (Renew, Arc<AtomicUsize>) {
        let asks = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asks);
        let renew: Renew = Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(SecretString::from(token.to_owned()))
        });
        (renew, asks)
    }

    fn client(server: &MockServer, renew: Renew) -> Client {
        Client::for_local_test(
            &format!("{}/graphql", server.base_url()),
            SecretString::from(TOKEN.to_owned()),
            Pacing {
                min_gap: Duration::ZERO,
                mutation_gap: Duration::ZERO,
                retries: 0,
                ..Pacing::default()
            },
        )
        .unwrap()
        .renewed_by(renew)
    }

    fn viewer(id: u64) -> Value {
        json!({ "data": { "viewer": { "login": "octo", "databaseId": id } } })
    }

    /// A host that takes only the new token, once `viewer` read the
    /// account with the old one.
    async fn expired(server: &MockServer, gh: &GitHub, new_id: u64, scopes: &str) {
        let first = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("viewer");
                then.status(200)
                    .header("x-oauth-scopes", "repo")
                    .json_body(viewer(7));
            })
            .await;
        gh.viewer().await.unwrap();
        first.delete_async().await;
        let scopes = scopes.to_owned();
        server
            .mock_async(move |when, then| {
                when.header("authorization", format!("Bearer {NEW}"))
                    .body_includes("viewer");
                then.status(200)
                    .header("x-oauth-scopes", scopes)
                    .json_body(viewer(new_id));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.header("authorization", format!("Bearer {TOKEN}"));
                then.status(401)
                    .json_body(json!({ "message": "Bad credentials" }));
            })
            .await;
    }

    #[tokio::test]
    async fn every_read_goes_on_with_it() {
        let server = MockServer::start_async().await;
        let (renew, asks) = gives(NEW);
        // One client per read: each one meets the refusal itself.
        for read in ["query", "page", "poll"] {
            server.reset_async().await;
            let gh = GitHub::new(client(&server, renew.clone()));
            expired(&server, &gh, 7, "repo").await;
            server
                .mock_async(|when, then| {
                    when.header("authorization", format!("Bearer {NEW}"))
                        .path_prefix("/graphql")
                        .body_includes("hello");
                    then.status(200).json_body(json!({ "data": { "n": 1 } }));
                })
                .await;
            server
                .mock_async(|when, then| {
                    when.method("GET")
                        .header("authorization", format!("Bearer {NEW}"));
                    then.status(200).json_body(json!({ "n": 1 }));
                })
                .await;
            asks.store(0, Ordering::SeqCst);
            let c = &gh.client;
            for _ in 0..2 {
                let got: Value = match read {
                    "query" => c.graphql("query { hello }", json!({})).await.unwrap().data,
                    "page" => c.rest_get("/repos/o/r").await.unwrap().0,
                    _ => match c.rest_get_if("/repos/o/r", Some("\"e\"")).await.unwrap() {
                        Conditional::Page { data, .. } => data,
                        Conditional::NotModified => panic!("not a 304"),
                    },
                };
                assert_eq!(got["n"], 1, "{read}");
            }
            assert_eq!(asks.load(Ordering::SeqCst), 1, "{read}: asked once");
        }
    }

    /// Reads refused together ask gh once.
    #[tokio::test]
    async fn two_lanes_ask_once() {
        let server = MockServer::start_async().await;
        let (renew, asks) = gives(NEW);
        let gh = GitHub::new(client(&server, renew));
        expired(&server, &gh, 7, "repo").await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .header("authorization", format!("Bearer {NEW}"));
                then.status(200).json_body(json!({ "n": 1 }));
            })
            .await;
        let c = &gh.client;
        let (a, b) = tokio::join!(
            c.rest_get::<Value>("/repos/o/a"),
            gic_core::provider::as_user(c.rest_get::<Value>("/repos/o/b")),
        );
        assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
        assert_eq!(asks.load(Ordering::SeqCst), 1);
    }

    /// A sign-in that stays refused, another account's token and one with
    /// other scopes are not taken: the caller says so, and gh runs once.
    #[tokio::test]
    async fn a_token_that_does_not_fit_is_not_taken() {
        for (case, token, id, scopes) in [
            ("the same token", TOKEN, 7, "repo"),
            ("another account", NEW, 8, "repo"),
            ("other scopes", NEW, 7, "read:org, repo"),
        ] {
            let server = MockServer::start_async().await;
            let (renew, asks) = gives(token);
            let gh = GitHub::new(client(&server, renew));
            expired(&server, &gh, id, scopes).await;
            let read = server
                .mock_async(|when, then| {
                    when.method("GET")
                        .header("authorization", format!("Bearer {NEW}"));
                    then.status(200).json_body(json!({ "n": 1 }));
                })
                .await;
            for _ in 0..3 {
                let e = gh.client.rest_get::<Value>("/repos/o/r").await.unwrap_err();
                assert_eq!(e.code(), ErrorCode::Auth, "{case}");
                let said = format!("{e:?} {e}");
                assert!(!said.contains(TOKEN) && !said.contains(NEW), "{case}");
            }
            assert_eq!(read.calls_async().await, 0, "{case}: sent with it");
            assert_eq!(asks.load(Ordering::SeqCst), 1, "{case}: no loop");
        }
    }

    /// A write is never sent again: the caller says that nothing was
    /// sent, and the user asks again.
    #[tokio::test]
    async fn a_write_is_not_sent_again() {
        let server = MockServer::start_async().await;
        let (renew, asks) = gives(NEW);
        let gh = GitHub::new(client(&server, renew));
        expired(&server, &gh, 7, "repo").await;
        let write = server
            .mock_async(|when, then| {
                when.method("POST")
                    .header("authorization", format!("Bearer {NEW}"))
                    .body_excludes("viewer");
                then.status(200).json_body(json!({ "data": { "n": 1 } }));
            })
            .await;
        let c = &gh.client;
        let e = c.mutate::<Value>("mutation { hello }", json!({})).await;
        assert_eq!(e.err().map(|e| e.code()), Some(ErrorCode::Auth));
        let e = c.rest_post_once("/repos/o/r/x", &json!({})).await;
        assert_eq!(e.err().map(|e| e.code()), Some(ErrorCode::Auth));
        assert_eq!(write.calls_async().await, 0);
        assert_eq!(asks.load(Ordering::SeqCst), 0);
    }
}
