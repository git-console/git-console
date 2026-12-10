# The history file

Status: built in part (ADR 0037, NEX-440, slice 6 of doc 72 section 7).
Built: the file, its schema steps 1 and 2 (the prerelease mark, #946), the writes after each landed sync and
before the daily prune, `ngt stats forget`, the doctor line, and the first
number that reads it: main CI's usual time ("usually done by", #669), when
the cache's 30 days hold too few landings (see "Readers").

The cache keeps 30 days, and a rebuild empties it. `history.db` keeps
the numbers of each landed commit for 400 days, so a number such as "CI
here usually takes 12 minutes" outlives both. It is canonical for the
file's rules; the code is `ngt_core::history_file` and
`ngt_core::cache::history`.

## Where

One file per account: `<state dir>/stats/<host>-<user ID>/history.db`
(`history_file::path`), with SQLite's `-wal` and `-shm` beside it. The
folder name is the account's stable ID, never its login. The file is
0600 and its folder 0700. It is in the state directory, not the cache
directory: deleting the cache, or a rebuild of it, leaves it.

## What it holds

Numbers and stable IDs only. **No titles, logins, branch names or tag
names**: the schema has no column that could hold them, and its CHECKs
refuse a word ngt does not know.

`landings`: one row per landed commit, keyed by (repo ID, commit ID).

| Column | Means |
| --- | --- |
| `repo_db_id`, `oid` | The repo's numeric ID and the commit's ID: the key |
| `landed_at_ms` | When its landing event happened (the host's time, UTC ms) |
| `kind` | The landing event: `push`, `pr_merge`, `merge_queue_merge`, `force_push` |
| `position` | Its place in the landing: 0 is the tip |
| `pr`, `pr_number` | `pr` and the number, `none` (a direct push), or `unknown` |
| `author_kind` | The PR author's kind, `user`, `bot` or `unknown`; `NULL` with no PR |
| `ci` | Its CI as the landed feed shows it at the write (newest attempts, all checks; `no runs` on a commit older than its repo keeps CI history is `unknown`, NEX-75): `pass`, `fail`, `running`, `waiting`, `pending`, `cancelled`, `no runs`, `unknown` |
| `ci_of` | Whose CI `ci` is: `own`, or `push_tip` (it came inside a push, NEX-335) |
| `first` | What attempt 1 of its own push runs says, by #663's rule: `green`, `failed`, `cancelled`, `skipped`, or why there is no time (`running`, `not_settled`, `not_reached`, `expired`, `no_runs`, `queue`, `not_known`); `not_seen` (ngt never saw attempt 1 start and end); `push_tip`. With no push run of its own stored, only a reason that holds with no run at all (`no_runs`, `not_reached`, `not_settled`, `queue`, `expired`); else `not_known` |
| `first_took_ms`, `first_ended_ms` | Attempt 1's time and end, for `green` and `failed` only (`main_ci_time::FirstAttempts`) |
| `queued_ms` | The longest attempt 1 waited to start |
| `attempts` | The highest attempt of its own push runs; `NULL`: none stored |
| `ship` | Where the change stands (`landed::Placement::key`): `released`, `unreleased`, `no_releases`, `reverted`, `unknown`. A prerelease that holds the change makes it `released` |
| `prerelease` | With `ship` `released` (step 2, #946): 1 when only a prerelease ships the change (no stable release holds it yet, or the repo has only ever published prereleases: released, marked (pre)); 0 when a stable release ships it. `NULL`: another `ship`, not known, or a row written before step 2. `NULL` is never stable. By `LandedRow::ship_prerelease`, the rule of Landed's records, an issue's ship and the PR's journey |
| `released_at_ms` | When its first release was published: a GitHub Release only, and only when `ship` is `released` |
| `reverted_at_ms` | When the commit that reverts it landed, if the feed holds it |
| `gone` | 1: the default branch no longer holds it (#902); 0: it does, or this is not known |
| `rule` | The version of the rule that wrote the row (`history_file::RULE`) |
| `written_ms`, `sealed` | When ngt last wrote it; 1: sealed, never written again |

`reads`: the hours of each repo whose landings were all read, as spans
of whole UTC hours (`from_hour` up to, not with, `to_hour`; an hour is
UTC ms / 3,600,000). An hour is read by NEX-262's rule (the landed
feed's hours): the events and the landed sync were read after its end,
the event history is complete from its start, and no landing event in
it waits to be mapped or lies too deep. The first hour of the cache's
window and the newest hour are never written: the window cuts one, and
the other can still get landings.

`meta`: `account`, the host and user ID the file is for.

## Rules

- **Gaps are data.** An hour not in `reads` is not known, never zero. A
  number over a window counts only the hours read, and says from when
  its data covers the window (`Measure::coverage`).
- **Writes** happen on the file's own thread (`HistoryFile`), with its own
  connection, and a read-only connection of its own to the cache: a view
  never waits for them, and they never wait for a view.
  - After each landed sync that a process with the file stores
    (`Cache::record_landed`): that repo's rows. Nothing waits for it.
  - Before the daily prune (`Cache::prune_if_due`, when it is due):
    every repo with a landed sync, then seal and retention, also when no
    repo has one (a rebuilt cache). The prune waits for this write, then
    prunes even when it failed. An account with no landed sync gets no
    file: the file is made at a landed sync.
  - A one-shot process (a command, `ngt mcp`) waits up to 3 s when it
    ends for the writes queued (`history_file::flush`): `--sync` keeps
    what it read. A write still running then is lost whole, never half.
    Dropping the cache waits for nothing, so the TUI and a reconnect
    never block on the file. A write still queued when the TUI quits is
    lost; the cache still holds those landings, and the next landed
    sync or daily write takes them.
  - A write reads the repo's landed feed over `landed::REACH` (30 days,
    at most `MAX_FEED_LIMIT` commits, the newest), and its push runs.
    When the limit cuts the feed (more than 2,000 landings in 30 days),
    only the hours after the oldest commit's hour are written as read:
    the commits before it are not in the write, so their hours stay
    unknown.
- **One write is one transaction**: seal, upsert, hours, retention.
  Rows are upserts keyed on (repo ID, commit ID): writing the same rows
  again changes nothing.
- **Attempt 1 is final** once it is `green`, `failed`, `cancelled` or
  `skipped`: a later write that sees no time (the host deleted the
  runs, `expired`) keeps it, as the cache keeps attempt 1 (cache rule
  98). `attempts` only grows. The other columns follow the cache while
  the row is open.
- **"Not known" never replaces an answer** (#987). The cache can lose a
  fact that the file still holds (a branch chain cut at its page cap, a
  rollup not read), and the row would seal without it. A write keeps:
  - `ci` (with `ci_of`, and `first` when the CI is the commit's own)
    when it is `pass`, `fail`, `cancelled` or `no runs`;
  - `pr` and `pr_number`, and an `author_kind` of `user` or `bot`;
  - `ship` `released`, with `released_at_ms`, and `prerelease` 0;
  - `ship` `reverted` and `reverted_at_ms`, also when the new answer is
    `no_releases`, which says nothing of a revert. New facts take it
    away: nothing reverts the change, its revert was reverted, or a
    later commit may have undone it. Only while the branch chain holds
    the change: off the chain, the cache may have lost the revert;
  - `gone` 1, while it is not known whether the branch holds the commit.

  One answer still replaces another (a later release, a re-run, a revert
  undone). "Not yet" is no answer to keep: CI that runs or waits,
  `unreleased`, `no_releases` and `prerelease` 1 (no stable release yet)
  were true at their read only, and give way to "not known". Rows sealed
  before this rule keep what they hold: nothing can tell which lost a
  fact. `RULE` stays 1: what a write fills in did not change.
- **A row is open for 31 days** after it landed (`OPEN_DAYS`), for
  re-runs, reverts and releases. Then it is sealed. A commit first
  written after 31 days goes in sealed.
- **A newer rule wins**: a write never replaces a row of a higher
  `rule`. Numbers of two rules are never compared.
- **Retention:** 400 days (`KEEP_DAYS`). A write deletes older rows and
  hours; the daily write does so also when no repo has a landed sync.
- **Failures** never stop or slow a view, a sync or the prune. A file
  that cannot be opened, written or read is logged; a number that would
  read it says "not read". Another ngt that holds the file makes a write
  wait at most 5 s.
- **Versions** go forward only (`PRAGMA user_version`, one step per
  version in `history_file::STEPS`). Step 2 (#946) adds `prerelease`:
  rows written before it keep `NULL` (not known), and an open row takes
  the rule's answer at its next write; a sealed row keeps `NULL`. An older ngt that finds a newer file
  reads and writes nothing in it, never rebuilds it, logs it once, and
  `ngt doctor` warns. It checks the version before it sets a pragma, so
  the file stays byte for byte as it was.
- **Accounts:** the file names its account in `meta`; a file of another
  account is refused. No read crosses accounts. A number shows only repos
  the account can see now: a reader passes the repo IDs of the account's
  current cache, never the file's own list.
- Numbers from the file go through `stats::Measure`, with their count,
  window, coverage, source and rule.

## Readers

**Main CI's usual time** (`main_ci_time::Expected::of_history`, read by
`history_file::kept_first_attempts`). When the cache's window holds under
20 green first attempts for a repo, the PR view
(`Cache::with_main_ci_history` on each PR the session shows), Following (`Cache::followed`), `pr status`
and `agent context` read the file for that repo. Other reads of a PR
(`Cache::get_pr`) do not read the file.
- Rows of the 90 days before the read (`HISTORY_DAYS`), with push runs
  of their own (`attempts` not `NULL`, `first` not `push_tip`): the same
  landings the cache's rule measures. The index `landings_by_time`
  serves the read; it stops at the 20th green row.
- Only landings in the newest span of hours read (`reads`) in those 90
  days. An hour not read is not known, never quiet: the read never
  crosses one to older rows, and the measure's coverage starts at the
  span's start. A repo whose newest span holds under 20 green keeps the
  cache's answer.
- Only rows of this build's `RULE`: the read stops at the first row of
  another rule. A newer ngt writes its rule on the newest rows, and the
  rows past them are not the newest. Numbers of two rules are never
  compared.
- The same rule as the cache's: the newest 20 green first attempts,
  the newer landings left out by their `first` (`not_seen` is not known).
  The history answers only with 20; else the cache's answer stays. The
  line then says `history` as its source: `CI on main usually done by
  14:32 (20 landings, 40 days, history)`; `pr status` says
  `source: "history"`. The days run from the oldest landing counted to
  the last hour of the newest span read, never to now: hours after it
  were not read (`main_ci_usual.to_ms` is that hour's end). It counts from the PR's own commit's first run in
  the cache.
- The read opens the file read-only, on a thread of tokio's blocking pool
  with a connection of its own, never on the cache's threads or the
  frame. It never waits for a lock. A view reads all its repos on one
  thread, one after another, and waits for them at most 200 ms in all
  (`HISTORY_READ_WAIT`). A repo not read by then is not read. A file
  that is missing holds nothing. A file of an older version is read as
  it is, before the next write migrates it (#973): the read uses columns
  of step 1 only. A file that is locked, broken, of
  a newer version or of another account is not read: the view keeps the cache's answer, `pr status` says
  `main_ci_usual_unknown: "history_not_read"`, and the log says why.
- A repo with no Actions push run in the cache's 30 days says
  `no_actions` (another app's checks, or no push in 30 days) and does not
  read the file: the file cannot tell a repo without Actions from a
  quiet one. A repo whose last push is older than 30 days shows no
  usual time, even when the file holds one (decision 2026-12-05).
- A PR's running checks ("usually ends by", #875) do not read the file:
  its rows are landings on the default branch, not the checks of PR
  heads.

## Releases

No number reads `ship` or `prerelease` yet. A number that counts
released changes counts a `released` row, with or without the
prerelease mark (founder, 2026-12-06). A line that names releases tells
the marked ones apart, as Landed's `(pre)` does.

`released_at_ms` is the time of the first release of any kind. It can
be a prerelease's time, also when `prerelease` is 0: a change in
`v2.0.0-rc.1` and then in `v2.0.0` has rc.1's time. A number of time
to a stable release cannot use it as it is.

## Red spans

ADR 0037 lists red spans. They are not rows: a red span of a default
branch is the run of landings from one whose `ci` is `fail` (with
`ci_of` `own`) to the next `pass`, and the `landings` rows hold all of
it. A span written apart from them could contradict them. A reader
builds spans from the rows, and a span that crosses an hour not read is
not known.

## Removal

`ngt stats forget` lists every account's file; `--confirm` removes each
with its `-wal` and `-shm` files, and its folder when that is then empty
(`docs/specs/cli.md`). An ngt that has the file open keeps writing to
the removed file only, which is gone when it quits: no file comes back.
The next ngt makes a new file at its next landed sync.

## Size

Measured for ADR 0037 on synthetic rows: about 74 bytes of numbers per
landing; the commit ID as text adds 40. 50 repos for a year are about
20 MB.
