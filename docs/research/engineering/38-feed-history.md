# Activity and Landed history

2026-10-29. The founder reported that Activity stopped at yesterday,
including after `G`, and asked for more history with bounded cost.
This is the task record; no Linear connector is available in this session.

## Evidence

- Activity opens at seven days and 2,000 rows. Landed opens at 24 hours
  and 500 rows. These are separate time and row bounds.
- Both feeds share 30 days of background event history. Events stay in
  the cache for 90 days. An explicit Activity window can read 90 days,
  but it does not fetch the missing part beyond the background target.
- New history walks are bounded at ten newest pages per repo, then 20
  older pages per repo per sync, at 100 events per page. A stored cursor
  continues the walk; incomplete history brings the next sync forward
  to a minute. The first page can show before the walk completes.
- A read-only snapshot of the running fresh cache had about 1,200
  visible events in seven days and 55 landed commits in 24 hours.
  The founder confirmed these windows and counts on screen. All eight
  repos had completed the background history target. The opening row
  cap did not explain this report in that snapshot.
- A temporary render probe with 1,200 events across seven days proved
  that `G` selected the oldest event and opened its PR. It did not
  reproduce the early stop. The probe was removed. We do not claim
  that the reported early stop has been reproduced or fixed.
- Event rows showed only clock times. On a long day, its heading can
  be far above the viewport, including after `G`. Selected-row details
  also lacked the date. This made the current day hard to verify.
- A live host read of 100 events from one repo matched all 100 cached
  events by ID, timestamp, kind, ref, before/after commits and actor.
  Only counts were printed; no private host text was saved in this record.

## Primary-source research

GitHub's [repository Activity API](https://docs.github.com/en/rest/repos/repos#list-repository-activities)
supports 100 rows per page, cursor pagination and time-period filters
from day through year. Our 30-day fetch target is a product bound,
not a two-day host limit. This is a different endpoint from the general
Events API. A wider background target would increase REST calls and
landed commit mapping, CI and release reads; it is not needed to expose
the history this cache already holds.

[gh-dash's defaults](https://github.com/dlvhdr/gh-dash/blob/main/docs/src/content/docs/configuration/defaults.mdx)
start with 20 PRs, issues and notifications per section. Its documented
section limits allow more rows as the user moves down the list.
[lazygit's commit controller](https://github.com/jesseduffield/lazygit/blob/master/pkg/gui/controllers/local_commits_controller.go)
removes its initial commit limit after moving past a threshold. These
support keeping a small opening read and expanding it on demand.
We keep an explicit upper bound because ngt also builds local filters
and facet counts over the loaded rows.

## Change

Use the existing worker read and request identity. A row budget belongs
to each feed request, so a late smaller result or error cannot replace a
larger read. There is no new dependency, cache schema, host endpoint or
scheduler. Canonical behavior and limits are in
[config.md](../../specs/config.md#changes) and the key is in
[keys.md](../../specs/keys.md). CLI defaults and limits stay the same.

`m` first fills a cut window by doubling its row budget. When all cached
rows in the window fit, it extends the window through 1, 7, 14 and 30 days.
The upper budgets are 5,000 Activity events and 2,000 landed commits.
The view retains its last good feed while reading and after failure;
it labels that feed with its actual window. Selection, account, scopes,
last-look marks and the local filter stay in place. `last` keeps its
insertion-order meaning: only its row budget grows. Full local dates
stay visible in selected-row details even when a day heading is off-screen.

A 10,000-row Activity prototype passed navigation but failed the
16 ms frame gate when opening facets: median 23.1 ms with unique refs.
It was reduced to 5,000 rows. Larger unbounded lists need a separate
paging or facet-count design and a measured frame gate. Raising the
background target beyond 30 days also needs a cost decision.

The first CI run then found 18.60 ms for Activity facet opening even at
5,000 rows. Navigation and the other 37 frame gates passed. The local
13 ms result was not enough margin for the Linux runner. The follow-up
keeps the row budget and the 16 ms gate: substring counts try only byte
lengths present among actual needles, separately for each smart-case
mode, with UTF-8 boundaries checked. The picker formats only rows near
the selection, as the diff file picker already does. It keeps all row
positions and field headings. The existing count tests compare facet
counts with the filter, including Unicode and smart case. The frame
gate also checks reopening at a remembered value far down the list.

## Verification

- Format, Clippy and all 1,775 locked workspace tests passed, with
  49 intentional skips. The staged diff passed the secret scan.
- Regressions failed with the old cache and view code, then passed with
  the changes. They cover larger reads and hard row caps, selection and
  filter retention, late smaller answers, failed reads and retry.
- All 511 render tests passed. Changed snapshots were read at 80 and
  200 columns, including the ASCII icon set.
- All 38 release frame gates passed with unchanged time bounds. At
  5,000 Activity rows, navigation p99 was 0.55 ms and facet opening p99
  was 4.27 ms (4.61 ms when reopened at a remembered value far down
  the list). At 2,000 landed rows, navigation p99 was 0.53 ms.
- All 22 applicable release terminal tests passed (four debug-only
  probes skipped). Cached startup median was 12.82 ms and key-to-frame
  p95 was 3.40 ms.
- In a scratch live session, `G` selected 22 October in the opening
  seven-day Activity feed, exactly matching its oldest cached event.
  `m` retained that selection, extended to 14 days and grew the row
  budget. `G` then selected 15 October, again matching the cache.
  The window also extended to 30 days. Landed expanded from 24 hours
  to seven days. A fresh public host read matched all 100 cached events
  with no missing rows or field mismatches. The scratch session was closed.

The reported early stop remains unconfirmed. The new date in selected-row
details makes the oldest selected day directly visible.
