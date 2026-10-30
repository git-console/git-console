# Live refresh

2026-10-27; updated 2026-10-29. The founder reported stale Activity data and requested
updates within 15 to 30 seconds, flowing into the UI as they arrive.
The founder also requested continued polling while focused without keys,
and allowed this work without a Linear issue.
On 2026-10-29, the founder asked for faster focused refresh and k9s-level
responsiveness. The feed and open-detail targets below now use 15 seconds.

## Evidence

- `events::interval` used five minutes while active and 15 minutes while
  away. Returning to the terminal left that next event read in place.
  Regression tests reproduced both delays with the session's paused clock.
- `schedule::presence` slowed polling after five minutes without a key
  and stopped it after 30 minutes, even in a focused terminal. A person
  watching updates therefore lost updates until they pressed a key.
- The first Activity page was shown early only on a repo's first sync.
  A later sync could wait on more pages. A test with a slow, failed
  second page reproduced that delay. The event store already supports
  inserting immutable events without advancing the sync state.
- Activity replaced its feed before finding the selected event's key.
  Its old indexes then named different rows. Inserting a row above a
  selected force push made Enter open a different PR in a render test.
- `:next` reread the cache after section updates, but waited five
  minutes before refreshing its own searches and details. A session
  test reproduced the missed refresh at the earliest focused poll.
- Cache search listened to section changes but missed event updates.
  New commits could therefore wait for a section sync before matching.
  A render test reproduced this with an event notification alone.
- PR list syncs already publish search pages. Open PR details and CI
  share one scheduled detail read. Activity and Landed consume cache
  reads after worker notifications. These paths need no render-path I/O.
- The lease renewal starts 20 seconds before expiry. A 15-second running
  lease made the session renew continuously before polling its fetch.
  Keep the running lease at least 30 seconds and restore the 15-second
  polling deadline after completion. Delayed-page tests reproduce the
  starvation with a shorter lease and pass with the separate deadlines.

- Faster feed timers exposed a shared-cache delay: recalculating a section
  deadline after a feed update skipped the earlier cache read when another
  process had synced. Keep that earlier wake until its timer runs. The
  existing follower test fails without this change and passes with it.

## External research

- GitHub recommends efficient polling when webhooks cannot be used:
  authenticated conditional reads, fixed schedules, serial requests and
  waits after rate limits. A correctly authenticated 304 does not count
  against the primary rate limit. Keep the existing ETags and request
  scheduler. [GitHub REST best practices](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api)
- A read of `cli/cli` repository activity today returned HTTP 200, an
  ETag and a 5,000-request core limit, with no `X-Poll-Interval` header.
  The general Events API's 60-second header is not this endpoint's rule.
- Webhooks send HTTP requests to a configured server URL. They require
  access to set up the repository, organization or App webhook. This is
  a different setup from a local TUI using gh authentication.
  [GitHub webhooks](https://docs.github.com/en/webhooks/about-webhooks)
- The general Events API explicitly has 30-second to six-hour latency
  and a 300-event window. It cannot replace the repository Activity API
  to provide reliable live updates.
  [GitHub Events API](https://docs.github.com/en/rest/activity/events)
- gh-dash uses scheduled refresh messages and asynchronous result
  messages in its UI loop. lazygit posts worker results back to the UI
  and keeps the viewport for background refreshes. Both support keeping
  network work off the UI path and preserving the user's position.
  [gh-dash source](https://github.com/dlvhdr/gh-dash/blob/main/internal/tui/ui.go),
  [lazygit source](https://github.com/jesseduffield/lazygit/blob/master/pkg/gui/controllers/helpers/refresh_helper.go)
- k9s exposes a two-second refresh setting, but its main data path uses
  Kubernetes watch and informer semantics. Its own issue tracker warns that
  frequent refreshes can overload an API server. GitHub search and detail
  polling has different cost and rate-limit behaviour, so the same interval
  is not safe here.
  [k9s README](https://github.com/derailed/k9s),
  [k9s refresh discussion](https://github.com/derailed/k9s/issues/1715)

## Decisions

- Use a 30-second focused target for section and search syncs. Use 15 seconds
  for Activity and Landed feeds, which use conditional REST reads, and for an
  open PR detail. Section jitter must not extend its target. Keep existing
  shared claims, conditional requests, bounded page walks and host rate-limit
  waits.
- Treat a focused terminal as active without keys. A terminal that sends
  no focus events also counts as focused. Slow down when unfocused;
  stop after 30 minutes away without activity. Start that away timer
  when focus is lost, also after a long watch.
- On return, bring this process's old event read forward. Move only its
  completed claim. Never replace another process's claim or a rate limit.
- Show the newest Activity page on later syncs too. Keep ETags,
  watermarks and freshness unchanged until the whole read succeeds.
  Retain known events and show the failure if a later page fails.
- Notify views after storing landings and older events, before later
  reads can hold them up. Keep the selected Activity event by its key.
  Run an open cache search again when stored events change.
- Let an open `:next` refresh at the earliest focused section poll,
  rather than skipping that update until its data is five minutes old.
  Keep its 30-detail cap. With three single-page searches and 30 details,
  a round costs about 33 GraphQL points: about 3,960 points per hour at
  30 seconds, before other reads or pagination. Large queues can reach
  the host limit; existing host pacing and rate-limit waits still apply.
- A 15-second open-detail target adds at most 240 scheduled detail reads
  per hour before slow reads and host waits. Making every full `:next`
  round twice as frequent could cost about 7,920 points per hour, above
  GitHub's standard 5,000-point user limit. Keep that search cadence at
  30 seconds. A feed target makes up to 240 newest-page checks per repo
  per hour; conditional 304s save primary quota, but still use network
  time and count toward secondary limits.
  [GitHub GraphQL limits](https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api)

This is automatic polling with immediate delivery of stored results,
not a guaranteed host-to-screen deadline. Host indexing, network delay,
a long sync and rate limits can extend the time. There is no new service,
dependency or recurring service cost. Unchanged requests still use
network and worker time. Conditional reads limit primary API cost;
the existing page caps and shared scheduler bound work across sessions.

## Verification on 2026-10-29

The local workspace suite passed 1,805 tests. All 39 release frame gates
and 23 release terminal tests passed. The Activity and open-detail cadence
tests fail when their intervals return to 30 seconds. The PR stale-data
test fails with the old 60-second threshold. The existing follower test
fails without preserving the earlier section timer.

A live tmux run used an isolated cache, public `cli/cli` data and the
current release executable (SHA-256 prefix `a94aeb67afaf`). An empty
section query kept section updates from changing the PR's detail timestamp.
With PR 14846 open, fresh detail reads were 16.088 and 15.948 seconds
apart, including host time. Fresh feed reads were 15.002 seconds apart.
The first cached timestamps came from an earlier run and are excluded
from these intervals. The stored PR head and state, and the newest
Activity event's type, before/after commits and host time, matched GitHub.
These samples verify this path; they are not a host-to-screen guarantee.
