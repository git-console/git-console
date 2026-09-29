//! The request pipeline (ADR 0008, 0013): GraphQL, and REST GET where
//! GraphQL has no equivalent (a PR's file patches, NEX-29).
//!
//! Rules:
//! - The token goes only to the one configured endpoint. Redirects are never
//!   followed, so the token cannot leak to another origin.
//! - Requests are serial with a minimum gap (GitHub asks for serial requests).
//! - Bodies are capped; a larger answer is an error, not a truncated result.
//! - Server errors and network errors are retried a few times. Rate limits are
//!   not retried here: the caller gets the wait time and schedules.
//! - A GraphQL answer with `errors` is a failed request. Partial data is
//!   never returned (AGENTS.md: a partial fetch never overwrites good data).
//! - Logs hold method, host, status and duration only.

use std::sync::Once;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ngt_core::{Error, Result};
use ngt_proto::Host;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use reqwest::{Response, StatusCode};
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;

/// A search page holds up to 100 PRs with full bodies; bot PR bodies are often
/// 10–30 KB and may reach 65,536 characters. 16 MiB covers a worst-case page.
const BODY_CAP: usize = 16 * 1024 * 1024;
const MAX_HOST_TEXT: usize = 200;

/// Tunables. Tests shorten the waits.
#[derive(Debug, Clone)]
pub struct Pacing {
    pub min_gap: Duration,
    pub retries: u32,
    pub backoff_base: Duration,
    /// Connect, read and whole-request timeouts (ADR 0008).
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub request_timeout: Duration,
    /// A 502 or 504 that took this long is GitHub stopping a slow query
    /// (at 10 s): `TIMED_OUT`, never sent again (NEX-99).
    pub query_limit: Duration,
    /// The largest answer body read, counted chunk by chunk.
    pub body_cap: usize,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            min_gap: Duration::from_millis(250),
            retries: 3,
            backoff_base: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(5),
            read_timeout: Duration::from_secs(15),
            request_timeout: Duration::from_secs(30),
            query_limit: Duration::from_secs(8),
            body_cap: BODY_CAP,
        }
    }
}

pub struct Client {
    http: reqwest::Client,
    host: Host,
    endpoint: String,
    /// REST root, for example `https://api.github.com`.
    rest_base: String,
    token: SecretString,
    pacing: Pacing,
    last_request: Mutex<Option<Instant>>,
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

    /// Client for a local test server. Only loopback `http://` URLs.
    pub fn for_local_test(endpoint: &str, token: SecretString, pacing: Pacing) -> Result<Self> {
        let loopback =
            endpoint.starts_with("http://127.0.0.1:") || endpoint.starts_with("http://localhost:");
        if !loopback {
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

    fn build(
        host: Host,
        endpoint: String,
        token: SecretString,
        pacing: Pacing,
        https_only: bool,
    ) -> Result<Self> {
        install_crypto_provider();
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/vnd.github+json"),
        );
        headers.insert(
            USER_AGENT,
            HeaderValue::from_static(concat!("ngt/", env!("CARGO_PKG_VERSION"))),
        );
        // Stable node IDs in the new format (ADR 0006).
        headers.insert("X-Github-Next-Global-ID", HeaderValue::from_static("1"));
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none())
            .https_only(https_only)
            .connect_timeout(pacing.connect_timeout)
            .read_timeout(pacing.read_timeout)
            .timeout(pacing.request_timeout)
            .build()
            .map_err(|e| Error::Internal(format!("cannot build HTTP client: {e}")))?;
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
            token,
            pacing,
            last_request: Mutex::new(None),
        })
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
        let body = serde_json::json!({ "query": query, "variables": variables });
        let mut attempt = 0;
        loop {
            match self.send_once(&body).await {
                Err(e) if retryable(&e) && attempt < self.pacing.retries => {
                    let wait = self.pacing.backoff_base * 2u32.pow(attempt);
                    tracing::warn!(host = %self.host, attempt, "retrying after: {}", e.log_text());
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                other => {
                    return other
                        .and_then(|(headers, bytes)| decode(&self.host, &headers, &bytes, false));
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
        let body = serde_json::json!({ "query": query, "variables": variables });
        let mut attempt = 0;
        loop {
            match self.send_once(&body).await {
                Err(e) if retryable(&e) && attempt < self.pacing.retries => {
                    let wait = self.pacing.backoff_base * 2u32.pow(attempt);
                    tracing::warn!(host = %self.host, attempt, "retrying after: {}", e.log_text());
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                other => {
                    return other
                        .and_then(|(headers, bytes)| decode(&self.host, &headers, &bytes, true));
                }
            }
        }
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
        let (_, bytes) = self.send_once(&body).await?;
        serde_json::from_slice(&bytes)
            .map_err(|e| Error::Internal(format!("unexpected answer: {e}")))
    }

    /// Run one GraphQL mutation: sent once, never retried. A retry after a
    /// timeout could apply a write twice (GitHub has no idempotency key).
    pub async fn mutate<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<Answer<T>> {
        let body = serde_json::json!({ "query": query, "variables": variables });
        let (headers, bytes) = self.send_once(&body).await?;
        decode(&self.host, &headers, &bytes, false)
    }

    /// GET one REST page, `path` below the REST root (it must start with
    /// `/`). Retried like a query: a GET changes nothing. A 404 is
    /// `NotFound`. Returns the JSON and whether a next page exists.
    pub async fn rest_get<T: DeserializeOwned>(&self, path: &str) -> Result<(T, bool)> {
        checked_path(path)?;
        let url = format!("{}{path}", self.rest_base);
        let mut attempt = 0;
        loop {
            match self.send_get(&url).await {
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
                        message: format!("unexpected answer: {e}"),
                    })?;
                    return Ok((data, next));
                }
            }
        }
    }

    async fn send_get(&self, url: &str) -> Result<(HeaderMap, Vec<u8>)> {
        self.send(
            |http| http.get(url).header("X-GitHub-Api-Version", API_VERSION),
            "GET",
        )
        .await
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
                    match etag_value {
                        Some(v) => req.header(reqwest::header::IF_NONE_MATCH, v),
                        None => req,
                    }
                },
                "GET",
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
            message: format!("unexpected answer: {e}"),
        })?;
        Ok(Conditional::Page {
            data,
            next,
            etag: header("etag"),
        })
    }

    async fn send_once(&self, body: &serde_json::Value) -> Result<(HeaderMap, Vec<u8>)> {
        self.send(|http| http.post(&self.endpoint).json(body), "POST graphql")
            .await
    }

    /// One request: serial, paced, authorized, capped, classified.
    async fn send(
        &self,
        make: impl FnOnce(&reqwest::Client) -> reqwest::RequestBuilder,
        what: &str,
    ) -> Result<(HeaderMap, Vec<u8>)> {
        // Serial: hold the lock for the whole request.
        let mut last = self.last_request.lock().await;
        if let Some(prev) = *last {
            let next = prev + self.pacing.min_gap;
            let now = Instant::now();
            if next > now {
                tokio::time::sleep(next - now).await;
            }
        }
        let start = Instant::now();
        *last = Some(start);

        let mut auth = HeaderValue::from_str(&format!("Bearer {}", self.token.expose_secret()))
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
        tracing::debug!(host = %self.host, %status, ms = start.elapsed().as_millis() as u64, "{what}");
        let headers = resp.headers().clone();
        let cap = self.pacing.body_cap;
        let bytes = read_capped(resp, cap).await.map_err(|e| match e {
            ReadError::TooLarge => Error::Host {
                host: self.host.to_string(),
                message: format!("answer larger than {} KiB", cap / 1024),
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
        classify(&self.host, status, &headers, &bytes)?;
        Ok((headers, bytes))
    }

    fn network(&self, e: &reqwest::Error) -> Error {
        let what = if e.is_timeout() {
            "timed out"
        } else if e.is_connect() {
            "connection failed"
        } else {
            "request failed"
        };
        Error::Network {
            host: self.host.to_string(),
            message: what.into(),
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

/// The message of a query GitHub stopped because it ran too long.
pub const TIMED_OUT: &str = "the query took too long";
/// The message of a query GitHub stopped at its resource limits.
pub const TOO_MUCH: &str = "GitHub stopped the query: it reads too much at once";

/// GitHub stopped the query because it asked for too much: it ran too
/// long, or reached the resource limits (NEX-99). The same query would
/// stop again; ask for less.
pub fn asked_too_much(e: &Error) -> bool {
    matches!(e, Error::Host { message, .. }
        if message.starts_with(TIMED_OUT) || message.starts_with(TOO_MUCH))
}

fn retryable(e: &Error) -> bool {
    match e {
        Error::Network { .. } => true,
        Error::Host { message, .. } => message.starts_with("HTTP 5"),
        _ => false,
    }
}

#[derive(serde::Deserialize)]
struct Envelope<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GqlError>,
}

#[derive(serde::Deserialize)]
struct GqlError {
    #[serde(default)]
    message: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    extensions: Option<serde_json::Value>,
}

fn decode<T: DeserializeOwned>(
    host: &Host,
    headers: &HeaderMap,
    bytes: &[u8],
    partial: bool,
) -> Result<Answer<T>> {
    let bad = |what: String| Error::Host {
        host: host.to_string(),
        message: what,
    };
    let env: Envelope<T> =
        serde_json::from_slice(bytes).map_err(|e| bad(format!("unexpected answer: {e}")))?;
    // Nodes an organization kept from the token (NEX-63).
    let denied: Vec<crate::access::Denied> = env
        .errors
        .iter()
        .map_while(|e| {
            let saml = e
                .extensions
                .as_ref()
                .and_then(|x| x.get("saml_failure"))
                .and_then(serde_json::Value::as_bool)
                == Some(true);
            crate::access::denied(e.kind.as_deref(), saml, &e.message, headers, host)
        })
        .collect();
    if !denied.is_empty() && denied.len() == env.errors.len() {
        return match (partial, env.data) {
            (true, Some(data)) => Ok(Answer {
                data,
                scopes: scopes(headers),
                denied,
            }),
            _ => Err(denied[0].error(host)),
        };
    }
    // Other errors too: a denial first still names its cause.
    if let Some(d) = denied.first() {
        return Err(d.error(host));
    }
    if let Some(first) = env.errors.first() {
        if first.kind.as_deref() == Some("RATE_LIMITED")
            || first.message.to_ascii_lowercase().contains("rate limit")
        {
            // GraphQL rate limits come as HTTP 200; the headers say how long.
            return Err(Error::RateLimited {
                host: host.to_string(),
                retry_after_secs: rate_limit_wait(headers, b"").unwrap_or(60),
            });
        }
        if first.kind.as_deref() == Some("RESOURCE_LIMITS_EXCEEDED") {
            // Since 2025-09 a costly query stops with partial data (NEX-76).
            // Nothing of it is stored; the same query would stop again.
            return Err(bad(format!("{TOO_MUCH} (resource limits)")));
        }
        if first.kind.as_deref() == Some("NOT_FOUND") {
            // A node that is gone, or that this token cannot see.
            return Err(Error::NotFound {
                what: host_text(&first.message),
            });
        }
        return Err(bad(host_text(&first.message)));
    }
    let data = env.data.ok_or_else(|| bad("answer has no data".into()))?;
    Ok(Answer {
        data,
        scopes: scopes(headers),
        denied: Vec::new(),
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
    let clean = ngt_core::text::clean(text);
    match clean.char_indices().nth(MAX_HOST_TEXT) {
        Some((i, _)) => format!("{}…", &clean[..i]),
        None => clean,
    }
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

fn install_crypto_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Fails only if another provider was installed first; that one is used.
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
