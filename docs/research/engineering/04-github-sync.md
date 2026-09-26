# GitHub sync for the vertical slice

Date: 2026-09-20. For NEX-11.

> Corrected 2026-09-24: the Search API sends no ETag, even authenticated, and
> finished CI does not change a PR's `updated_at`. Conclusions 2, 3 and 5 are
> superseded by `07-polling.md` (ADR 0007) and `08-http-client.md` (ADR 0008).

## 1. Token from `gh`

- `gh auth token` prints the token (`--hostname`, `--user`). https://cli.github.com/manual/gh_auth_token
- Env precedence: `GH_TOKEN` then `GITHUB_TOKEN`. Config dir `$XDG_CONFIG_HOME/gh` or `$HOME/.config/gh`. https://cli.github.com/manual/gh_help_environment
- Storage: OS credential store by default (service `gh:<hostname>`), plaintext `hosts.yml` as fallback. go-gh (used by all extensions) resolves env, then config, and shells out to `gh auth token` for the keyring.
  https://raw.githubusercontent.com/cli/go-gh/trunk/pkg/auth/auth.go
- Caveats: macOS Keychain multi-account bug (#12885); when Keychain access times out, `gh api` silently goes unauthenticated (#13317, open).
- `gh api` as subprocess: no ETag handling, one process spawn per poll, depends on `gh` being installed. Not suitable for polling.
- Verdict: read `GH_TOKEN`, then `GITHUB_TOKEN`, then run `gh auth token` once; do HTTP ourselves.

## 2. Cheapest "review requested" listing

- REST Search: `GET /search/issues?q=is:pr is:open review-requested:@me`. 30 requests/minute, max 1,000 results, `per_page` up to 100, documents `304`. Since 2025-09-04 issue search uses advanced search by default.
  https://docs.github.com/en/rest/search/search
- Whether a 304 on Search is exempt from the 30/minute bucket is not documented. UNVERIFIED.
- Qualifiers: `review-requested:@me` (includes team requests, drops out after you review), `user-review-requested:@me` (direct only), `team-review-requested:ORG/TEAM`, `review-involves:`.
  https://docs.github.com/en/search-github/searching-on-github/searching-issues-and-pull-requests
- GraphQL `search(query:, type: ISSUE)`: cost is unique connections ÷ 100, minimum 1 point; no ETags.
- Per-repo `pulls` has no "review requested by me" filter. Not viable across orgs.
- Notifications API (`reason: review_requested`) supports `If-Modified-Since` and `X-Poll-Interval`, but it is a delta feed, not a queue. It needs `notifications` or `repo` scope, so `gh`'s default token works; fine-grained PATs and App tokens cannot use it (corrected 2026-09-26, doc 20).
  https://docs.github.com/en/rest/activity/notifications

## 3. Conditional requests and limits

- Save `etag`, send `if-none-match`; a 304 "does not count against your primary rate limit". Not for POST/PUT/PATCH/DELETE. Keep query params fixed so ETags stay stable.
  https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api
- Limits: 5,000 requests/hour primary. Secondary: 100 concurrent (REST and GraphQL together), 900 REST points/minute, 2,000 GraphQL points/minute, 80 content-creating/minute, 90 s CPU per 60 s. GET 1 point, mutating 5.
  https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api
- Headers: `x-ratelimit-limit/remaining/used/reset/resource`, `retry-after`. On 403 or 429: honour `retry-after`; if remaining is 0 wait for `reset`; else wait at least one minute with exponential backoff.
- Secondary limits are invisible to `/rate_limit` (shows 5000/5000 while returning 403).

## 4. Fields: REST vs GraphQL

- REST search item: `id`, `node_id`, `number`, `title`, `body`, `user`, `state`, `draft`, `labels`, `updated_at`, `pull_request{url, merged_at}`. No head/base, no mergeability.
- REST get PR adds `mergeable` (async, may be null), `mergeable_state`, `merged`, counts, `head`, `base`, `requested_reviewers`.
- GraphQL only: `reviewDecision`, `mergeStateStatus`, `reviewThreads { isResolved, isOutdated, path, line }`, `commits(last:1) { statusCheckRollup { state } }`. Quirk: selecting `contexts` alongside `state` can change `statusCheckRollup.state`.
  https://docs.github.com/en/graphql/reference/pulls , https://github.com/cli/cli/issues/7421

## 5. Rust clients

- octocrab 0.54.2 (2026-09-14): typed API hides headers; an `etag` module exists but typed handlers do not send `If-None-Match`. Large dependency for two endpoints.
  https://github.com/XAMPPRocky/octocrab
- reqwest 0.13.5 (2026-09-08): rustls default since 0.13.0 (aws-lc, platform verifier). https://seanmonstar.com/blog/reqwest-v013-rustls-default/
- Verdict: reqwest plus serde. We need raw headers on every call.

## 6. Token types and scopes

- `gh auth login` requests `repo`, `read:org`, `gist` by default. `repo` covers private repos, commit statuses and the Notifications API (tested 2026-09-26, doc 20).
  https://cli.github.com/manual/gh_auth_login
- Fine-grained PATs: "Pull requests" read for list and reviews, write for approve; "Contents" write for merge. They cannot use the Notifications API or the Checks API and cannot span orgs.
  https://docs.github.com/en/rest/authentication/permissions-required-for-fine-grained-personal-access-tokens
- Narrowest that works across orgs today: the `gh` OAuth token.

## 7. How others do it

- gh-dash: GraphQL `search` via go-gh, query `is:pr archived:false <filter> sort:updated`, cursor pagination, fields `reviewDecision`, `mergeStateStatus`, `isDraft`, `statusCheckRollup`; refetch every 30 minutes, 20 items per section; no ETags.
  https://raw.githubusercontent.com/dlvhdr/gh-dash/main/internal/data/prapi.go
- Octobox: `GET /notifications?all=true` with `If-Modified-Since`; users report sync drift from GitHub's inbox.
  https://github.com/octobox/octobox/issues/3036
- gh-notify: one-shot `gh api notifications`, PR details lazily via `gh pr view`.
- Lessons: gh CLI caches rate-limit error responses for 24 h (cli/cli #12812); tools often read the REST bucket when they are limited on GraphQL.

## Conclusions

1. Token: `GH_TOKEN`, then `GITHUB_TOKEN`, then `gh auth token` (subprocess, once at startup, retried on 401). Never read `hosts.yml`. Exit code 3 with remediation if all fail.
2. Discovery poll (REST, ETag): `GET /search/issues?q=is:pr+is:open+review-requested:@me&per_page=100&sort=updated&order=desc` with fixed params. Store the ETag per exact URL in `sync_state`. On 304 do nothing. Interval 60 s (inside 30/minute even if 304s count). Page 2 and later only when `total_count` > 100; cap at 1,000.
3. Detail hydrate (GraphQL, no ETag): for PRs whose search `updated_at` is newer than the cache, batch up to 20 `node(id:)` aliases per query for `reviewDecision`, `mergeStateStatus`, `mergeable`, `isDraft`, refs, labels, `reviewThreads(first:50)`, `statusCheckRollup { state }`. Read `rateLimit { remaining resetAt }` from the same response.
4. Storage: `pull_requests` keyed by `node_id`, plus `number`, `repo`, `title`, `body`, `author`, `state`, `draft`, `review_decision`, `merge_state`, `ci_state`, `updated_at`, labels JSON; `sync_state(url, etag, last_status, next_allowed_at)`.
5. Limits: single worker, serial requests, token bucket 1 request/s; on 403 or 429 read `retry-after`, then `x-ratelimit-reset`, then exponential backoff from 60 s. Post status events to the UI. Never panic.
6. Crates: `reqwest 0.13` (rustls, `json`), `serde`, `serde_json`, `tokio`, `rusqlite`. No octocrab.
