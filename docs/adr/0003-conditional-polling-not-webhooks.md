# 0003. Conditional polling with ETags, not webhooks

Date: 2026-09-20
Status: Accepted, partly superseded by 0007 (Search has no ETag; CI does not change updated_at)

## Context
The cache must stay fresh. GitHub allows 5,000 authenticated REST requests per
hour and 5,000 GraphQL points per hour. Webhooks need a public endpoint.

## Decision
Background workers poll each (host, org) context. REST list endpoints use
`If-None-Match`. GraphQL is used only for the initial hydrate and for detail
views. Each section keeps a cursor and an `updated_at` watermark. A token
bucket per host limits request rate. On 403 or 429 the worker backs off and
honours `Retry-After`. The UI shows sync status; a rate limit never crashes it.

## Why
- An authenticated conditional request that returns 304 does not count against
  GitHub's primary rate limit. Cheap "did anything change" polling is therefore
  free.
- GraphQL has no ETag support, so it stays off the polling loop.
- A local tool has no public endpoint for webhooks.
- GitLab.com has no ETag equivalent and allows about 2,000 requests per minute,
  so the same worker design applies with a tighter bucket.

## Consequences
- Freshness is bounded by the poll interval. The UI shows "last synced".
- Secondary rate limits (100 concurrent, 900 REST points per minute) also
  apply; the token bucket must respect them.
