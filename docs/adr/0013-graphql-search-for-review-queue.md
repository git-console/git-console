# 0013. GraphQL search for the review queue

Date: 2026-09-24
Status: Accepted. Changes the review-queue source in 0007 and the endpoint
list in 0008.

## Context
ADR 0007 used REST Search for the review queue and a GraphQL batch for
details. Two facts found while building the cache (NEX-21) change this:
- REST Search items carry no repository ID, only `repository_url`. The cache
  keys PRs by the repo's numeric ID (ADR 0006), so every REST result needs a
  second, GraphQL call before it can be stored.
- REST Search sends no ETag (ADR 0007), so it has no cost advantage.

Measured on 2026-09-24 with the founder's token: one GraphQL
`search(type: ISSUE, first: 100)` returning every field the list needs
(repo `databaseId`, author type, labels, `reviewDecision`, head commit
`statusCheckRollup`) cost 2 points and counted against the `graphql` bucket
(5,000 points per hour), not the `search` bucket (30 per minute). Responses
carry `X-OAuth-Scopes`.

## Decision
The review queue uses one GraphQL `search` query per section and page. The
client uses GraphQL only in M1: `viewer` for the account, `search` for
sections. No REST endpoint is needed yet, so the ETag and `Link` parts of
ADR 0008's pipeline wait until a REST endpoint needs them.

## Why
- One request instead of two per refresh, in the larger bucket.
- PR fields, review decision and CI state come from one response, so they
  describe the same moment. Two calls could mix states.
- The search bucket (30 per minute) stays free for later ad-hoc searches.

## Consequences
- ADR 0007's table: "Review queue section: GraphQL search", 60 s focused.
  At 2 points per page, one section costs about 120 points per hour.
- Results are capped at 1,000 per query, as with REST. A section with more
  matches is stored as incomplete and never prunes members.
- GraphQL errors are treated as a failed fetch: no partial data is stored.
