# Notes for agents: crates/core

The rules are in the root `AGENTS.md`; read it first. These notes hold
for work in `crates/core`. Add a note here when you learn something about
this part that the next agent needs. Keep it short, factual and
actionable.

## Learned so far
- When the disk guard refuses a build, a pure module can still be
  tested alone: `rustc --edition 2024 --test` on a `main.rs` that
  mounts it with `#[path]`, plus `stats.rs`, `time.rs` and a stub of
  the `landed` items it uses (re-review of #979: `release_rhythm.rs`
  in seconds, probes included). `clippy-driver` takes the same file;
  set `TMPDIR` to a scratch folder, or it fails on `/dev`.
- A landing's place comes from `Place::read` (`cache/read.rs`), never from
  `RepoReverts::place` alone: past 30 days the chain and the list of
  releases do not reach the landing, and `kept_releases` answers.
  What a fact kept past the chain must hold: the reverts too. A chain
  commit with no landing can revert a change, and goes with the chain;
  `every_caller_places_a_change_by_the_claims_end` ages each case.
- Never key a release line on the stored chain (`base_seq`, final
  review of #979). The releases reach is 31 days and the chain prune
  keeps 30, so a release in reach can sit on a pruned row; and a walk
  below the chain keeps rows that a line's first release no longer
  uses. A repo that goes by branch point reads every release's from
  GitHub (`landed::branch_points`). `unreleased` and `newest_holding`
  still need `base_seq` as stored: never set it to 0 at the prune.
- `PrView::review_wait` (#891) is filled only by `read::get_pr`, only
  while the PR waits for review (`review_wait::waits`). Its host read
  is never in `get_pr`: the session reads it after the open PR's detail
  (`read_open_review_wait`, which asks `Cache::pr_waits_for_review`
  the same question), at most daily per repo by
  `review_wait_reads.read_ms`, failed reads too. A failed or partial
  read keeps the PRs but sets `whole` to 0: `Wait::NotWhole`, no number.
  Shipped's `standing_record_of` leaves the review wait out.
- Followed issues (#900): the world sync's last step reads them again
  through `issue_records::read_issue`, claimed by
  `write::claim_follow_issues` (`issues.follow_read_ms`, step 107) from
  `read::followed_issue_ids`, which picks "not ended" by the same
  `issue_probe` as `followed_repos`. The pick runs on the reader thread
  (review of #971: it read up to 1000 standings on the writer every 15
  s); the claim's IMMEDIATE transaction asks `issue_ended` again for
  each issue it takes. `issue_probe` computes no standing for an open
  fix PR: it cannot have ended. Every read that stores closing PRs
  moves `fixes_at_ms`, so the claim needs no tab check. The Following
  read ages a fix's standing by it (`Standing::resting_on`); a row with
  no fix says it through `FollowedRow::fixes_old_at`.
- `PrLanding::unreleased` (NEX-407) is filled only by `read::get_pr_in`,
  and only while `PrLanding::waits_for_release` holds. Landed and the PR
  view count through one function (`read::unreleased_above`). The PR view
  finds the branch's newest landing with `newest_landing`, by the partial
  index `events_landings`: never walk `events_repo_time` for it, which
  holds every push to every branch. `window_facts` holds it equal to
  Landed's own tip in every debug test, so change both together.
- `PrView::main_ci_time` (#669) is filled only by `read::get_pr`, and
  only when the standing is `main_ci`. Every other reader leaves it
  `None`, and `pr status` then says `not_read`. The Following read
  (`Cache::followed`) fills `FollowedRow::waits` instead: one measure
  per repo, then `Expected::waiting` for each row's commit. Count a
  per-repo read in a test with `StatementStatus::Run` of its cached
  statement, after raising the statement cache's capacity (the default
  16 drops it during a followed read).
- Time preview SQL and parsing inside the reader for cost probes. Core
  unit tests add a blocking reply wait to hold paused clocks; that wait
  is not production reader work. Report 64 records repeated-read cost,
  not key-to-preview latency.
- CI-board and landing-run commands each have one pending cache read.
  Capture the board's scope, and check cache path and `built_for` before
  delivery. A view read must not hold command dispatch behind the reader.
- A PR-specific prefetch failure (missing, HTTP 4xx, or an
  organization's denial: `Error::is_org_denial`) skips that wish, not
  the whole queue, while the wishes still name it; it has no timer (a
  60 s retry read a dead PR ten times in ten minutes). Another `Host`
  error retries after 1, 5, 30 min (`PREFETCH_RETRY`). A provider builds
  every org denial with `Error::org_denial`, and a batch stops only on
  `provider::stops_batch`, so a denied PR fails its row alone. Match repository names without
  case, and clear the failures and the wanted rows on account changes.
  Store prefetch rate limits for the account before returning a batch or
  by-number result. Shared failures still pause.
- Section schedules combine their own wait with `world_hold` in one read
  transaction, including keys with no row. Warming checks the same account
  hold before its host read; a hold is not a sync attempt.
- When joining appended session tests, keep the rest of main too,
  including fake-provider fields and test modules added elsewhere.
- A selected PR preview uses the complete detail's read time for its
  30-second refresh deadline. Nearby rows stay change-based. Keep this
  optional work behind dwell, focus, account holds and the hourly cap.
  Activity and Landed select by repo and number. Resolve that wish in
  the existing cache plan, and keep its original form when scheduling
  the aged detail. Otherwise it can batch the selected PR with neighbors.
  Selecting a cached preview must reset its age deadline even when
  the wanted rows did not change.
- Prefetch scheduling reads must stay pending, as preview and schedule
  reads do. Recheck account, selection, ID and number reads, and background
  limits before starting the host read. Charge the hourly cap only then.
  A prefetch reader-stall test first finishes the initial feed sync,
  which also uses that reader. Hold a clone of the session's Cache:
  opening the same file again starts a separate reader.
- Search-row UPDATE guards compare the values the SET would store,
  including retained CI. Put the read-time check first, so a new read
  need not compare all retained values.
  Equal fetch times alone cannot prove equal host facts.
- First-run section warming uses `Paging.pages = Some(1)` and
  `record_section_page`. It never claims a full sync. Keep it behind
  account verification, visible work, focus, budget reserve and backoff.
- Detail prefetch reads the selected row alone, then at most three nearby
  rows. Count PRs against the hourly cap. A batch is ordered and each
  result is complete; check stable identities before each cache write.
- `fetch_by_number` stores the host answer and returns its stable ID.
  Find reads `get_pr_summary`; fetched previews read `get_pr_preview`.
  Do not read a full `PrView` to discard most of it.
  A full `get_pr` runs about 14 statements, one more per thread and per
  overlapping PR, and parses the body. Only a read that shows the PR
  takes it (`open`, `detail_done`, `show_open_pr`, writes). The reads
  after a refresh of the open PR take one fact beside the summary
  (`pr_since_review`, `pr_file_count`, `pr_drift_kind`,
  `pr_waits_for_review`) or `pr_handle` (ref, node ID, head, seen
  base), with `get_pr`'s scope and "not stored" answer (#932). A test
  counts each PR read by name with `Cache::pr_reads` (one refresh: one
  `get_pr`, one of each small read). To count the reads of a loop arm,
  end on the answer to a command the test sends after the arm's last
  update: the loop takes commands only between arms. A sleep on the
  paused clock does not wait for the reader.
- Preview reads return `PrPreview`, not a partial `PrView`. Its detail
  is complete. Skip only the full view's unused files, overlap,
  comparisons, landing history and comment-code parsing. Keep displayed
  facts in one read transaction and report errors in those facts.
- Search carries `landed::PrLink` through `CommitHit`. A null PR number
  alone cannot distinguish unknown from absent; search records also expose
  `pr_known`.
- `landing_runs` also serves Activity tips outside landed history. Read
  stored PR commit headlines and exact-oid runs there, but keep CI
  unknown and completeness false without a landing.
- A red-main badge with no successful sync time must receive the first
  known time even if its red facts stay the same. Otherwise it stays stale.
- Diff colour work must use `version_diff::colour_in_background`
  (`ColourJob::run_async` does): dropping a `spawn_blocking` handle
  alone does not stop its syntax loop. Keep the interest receiver in the
  awaiting future, outside the blocking closure.
- An update the session sent before it took a command can be read after
  the command was sent (#980: colours beside `DiffLeft`). A test that
  wants "nothing after this command" sends a second command and waits for
  its answer first: commands run in order.
- A pending preview alone does not free session dispatch: the routine
  `due_ms` read uses the same cache reader. Keep both reads pending,
  replace schedule reads when local state changes, and keep an earlier
  promised section wake so another process's cached rows still appear.
- Every preview read shares the one `preview_pending` slot (`Previewing`:
  a PR by ID, by repo and number, or a commit's runs), so a newer
  selection of any kind replaces a waiting one. The preview's host read
  (`FetchPreview`) has its own slot: one runs, one waits. It reads and
  stores through `fetch_by_number`, the `find` path; never add a second
  way to fetch a PR by number. Prefetch by number (NEX-381) uses it too,
  in the background lane. Keep a running find's PR (`find_for`) and
  `preview_fetching` out of the prefetch: an open by ID has its own
  guard (`busy`), but a read by number has no ID until it ends. Pass
  the open and busy IDs into `prefetch_picks`, which resolves numbers:
  dropping a pick after it stalls the rows behind it for a minute.
  A read by number is a batch of one: it cannot join `pr_details`.
  A running prefetch is kept while any wish names it, also by the ID it
  resolved to; an account change forgets it (`connected`, `!same`), so
  a pane of the new account never waits for the old account's read.
  A `FetchPreview` of the PR the prefetch reads waits for that read
  (`preview_after_prefetch`); the TUI sends the preview read before
  the prefetch wish, so the session keeps that read (review of #550).
  A session test that holds a fake read must not wait for an update
  while it holds it: the paused clock runs to the read's timeout. And
  `run.send` only queues: sleep a little before releasing a gate.
- Doctor drift checks must exclude native stack membership, as they exclude
  CI: both can change without moving the PR `updatedAt`.
- Keep a section timer until it runs. Recomputing it after a feed update
  can skip data another process stored before the next host fetch. The
  follower test covers this with the faster feed timer.
- A running sync lease must exceed `RENEW_BEFORE_MS`. The 15-second feed
  poll uses a 30-second lease, then restores its poll deadline on completion.
  A shorter lease made renewal run continuously and starved the fetch.
- Child stdin can fill a pipe before a timeout loop starts. Send input on
  a worker so the caller can enforce the deadline, kill and reap the child.
- Test both manual and daily pruning when you check that private text
  leaves the file. Both paths must rewrite the FTS indexes in the prune
  transaction. A partial commit list cannot prove that a cached commit
  is gone; compare its length with the host's total before deleting.
- Snooze fingerprints use CI at its stored read time, including waiting
  workflows. The host rollup alone can stay green while shown CI changes.
- SQLite gives its `-wal` and `-shm` files the main file's mode. Create the
  DB file 0600 before opening it and the side files follow.
- `libsqlite3-sys` is built with `opt-level = 3` in dev and test
  (`[profile.dev.package.libsqlite3-sys]`), so local timings match release.
- `Cache::open` rebuilds a cache whose owner or version does not match,
  in place (NEX-108). A command that fetches nothing uses
  `Cache::open_existing`, which never creates or rebuilds. To only look
  at a cache, use `cache::inspect` (read-only). Never unlink a SQLite file
  another process may have open: it keeps the old file. SQLite's
  `RESET_DATABASE` makes other connections read "malformed" until the
  tables exist again; drop and create in one transaction instead. A read-only WAL
  reader still creates empty `-wal` and `-shm` files; that changes no data.
- Only the last close of a file folds and deletes its `-wal` file: a
  closing connection tries once for an exclusive lock. Two handles of
  one file that close at the same moment can both fail, and the WAL
  stays (#965; about 1 in 12 in a probe). That loses no data: the next
  open reads it. A test that waits for the close (`wait_until_closed`)
  closes such handles one after the other with `Cache::close`, which
  joins the handle's threads.
- Session tests run on tokio's paused clock. It jumps to the next timer
  whenever the runtime is idle, also while another thread (the cache)
  works. Core's test build therefore waits for the cache through
  `spawn_blocking`, which holds the clock. Do not sleep in a test while a
  session should be working; wait on its updates. A test that checks
  the state before a timed sync can still lose to it on CI (the world
  sync 20 s after the connect, NEX-395): hold that sync with
  `claim_events` until the checks end, then `release_events`. A claim
  more than `CLOCK_STEP_MS` (15 min) ahead counts as a clock step, and
  the session takes it over.
- The session takes its clock (`session::Clock`). Never call `now_ms()`
  inside the session; tests would mix two clocks.
- Clean host text with `gic_core::text::clean` (control, bidi and
  zero-width characters become spaces; every other default-ignorable
  character goes, except one U+FE0E/FE0F after a char that shows); diff
  lines with `clean_code` (`shown_code` for a terminal). The TUI
  re-exports `clean`. `clean` and `hidden_in_sent_text` read the same
  tables (`text::ignorable`, `text::odd_space` for spaces other than
  U+0020): add a character there, never to one side (NEX-240, NEX-242).
  A code line's hidden-character count (`text::hidden_chars`) is what
  `hidden_in_sent_text` refuses, less controls: count it with the rows,
  never per frame. `check_body` makes odd spaces plain and counts them
  (`Body::spaces_replaced`); the plan is of that text. Log errors with
  `Error::log_text()`, never `{e}`: host messages must not reach the
  log file (ADR 0008).
- Two `spawn_blocking` tasks that read, change and write one file lose
  updates. The session saves its state files through `StateFiles`
  (`session/files.rs`, #788): a queue per file, in order, off the loop.
  Never await a save in the loop: one takes 9 to 17 ms at the median,
  and 0.7 s, up to 2.3 s, on a busy disk (report 75). Read such a file
  through the same queue, so the read comes after the saves, and send
  the answer with `answer_later`: answers go in the order asked for
  (`:next` too, #806). The snooze file has its own queue too (#815):
  `:next` reads it there, and wakes snoozed PRs under its lock there.
  Answers go strictly in order: while another gic holds the snooze
  lock, every later `answer_later` answer (visits, the diff's looked
  head) waits too.
  A test waits for a save with
  `saved(..)`, or ends the session (`Run::quit`): an answer to a later
  command proves nothing.
  A test that reads the snooze file snoozes with a fingerprint that
  holds (`next::fingerprint` of the stored PR), never a made-up one
  such as `"f"`: the first complete `:next` wakes such a snooze, and
  its save drops it from the file while the test reads (#955). The
  file lock waits in real time (`std::thread::sleep`), not on the
  paused clock.
  Two processes lose them too: read, change and write a state file only
  inside `paths::locked`, through its module's `update` (seen, prefs,
  snoozes). Change only the keys of this change; never save a map you
  read before an await. Read it with `paths::read_to_change`, never a
  `load` that gives the defaults on an error: a save would wipe every
  other entry. A set the view holds whole (seen hunks) is merged, not
  saved over another window's. Name a new state file with
  `paths::account_name`, never `host.domain()`. `write_private` flushes
  to the disk: on macOS that costs 7 to 12 ms per write on a quiet disk. A test fills a
  big file in one plain write, not with a loop of saves (NEX-360).
- Read-only mode (NEX-82): the binary wraps every provider in
  `provider::Guarded`, which refuses `write`, `issue_write`,
  `rerun_failed` and `set_viewed`. A new
  write method on `Provider` must be refused there too, and get a test in
  `read_only_refuses_every_write_before_it_is_sent`.
- Each new schema step must also be undone in
  `a_step_two_cache_upgrades_and_keeps_its_data` (`UNDO_58`), and by
  an `UNDO_<step>` run first in each test that sets `user_version`
  below it: re-running an `ADD COLUMN` step fails (NEX-382).
- Two apps can report a check of one name (NEX-396). Compare
  `origin::Key`s with `same_job`, never `==`, and pick runs with
  `origin::of_job`: a key with no app (a check stored before step 85,
  or a private app) matches by name, but never hides a run of the
  job's own app. `checks::same` holds the app too; a new place that
  groups checks by name takes it from there (the medians do, for checks
  with no workflow). A check seen with no app is the same check when
  the next read brings its app (`changes::without_app`): the upgrade
  must mark nothing.
- A required check matches by its rule's source (#631):
  `BaseRules::checks` holds one `Source` per rule (`Any`, `App(id)`,
  `Unknown`). Ask `BaseRules::requires` per check; never match
  `required_checks` by name alone. Under a bound rule only a known
  other app is left out; a check with no app (a status, a private app)
  counts by name, as `same_job` does (a status bound to an app is
  common: grafana `policy-bot`, home-assistant `ha-bot`).
- GitHub's `isRequired` (#634, `CheckRecord::is_required`, step 86)
  decides a check before the rules: `BaseRules::requires(&check)`
  reads it. `None` is "not asked" (the background batch cannot ask:
  `isRequired` needs one PR), never `false`; the detail write keeps a
  stored answer of the same `check_key` when the new read did not ask,
  only for the same base branch and the same `BaseRules` (a retarget
  keeps the runs; review of #636).
  "Not reported yet" still needs the rules: only reported checks have
  `isRequired`. A test that builds a `CheckRecord` sets
  `is_required: None` unless it tests this. `agent::required_of` gives
  `required` with its source, which agents read as `required_from`
  (#637): keep both behind the same head gate.
- Never use SQLite `rowid` as a cursor: it restarts in a rebuilt cache and
  can be reused after a delete. Events have `seq` and the cache has
  `cache_id` (NEX-66).
- rusqlite (0.43 and later) refuses SQL that is empty or only a comment in
  `prepare`, `prepare_cached`, `execute` and `query_row`
  (`Error::Empty`); `execute_batch` still skips it (#811). Never build a
  statement whose text can come out empty.
- SQLite 3.53.0 (we bundle 3.55.0, rusqlite 0.44) adds `ALTER TABLE … ADD CONSTRAINT …
  CHECK (…)` and `DROP CONSTRAINT`; the ADD fails if a stored row breaks
  the rule. Use it for new rules; schema step 10 used triggers with
  `RAISE(ABORT, …)` because older SQLite could not (doc 25).
- Randomness and IDs in SQL: `lower(hex(randomblob(16)))` (the `cache_id`).
  Counters that must only grow live in `meta` (`event_seq`).
- A cache from a newer gic is rebuilt by an older build on purpose: the old
  build cannot write the newer rules. Say so in docs; never "accept" it.
- A list fetch that did not ask for a field keeps the stored value (`CASE
  WHEN known …`, `coalesce`). "Not asked" is not "none".
- Pass the fetch start time into every cache write as a parameter; never
  trust a time the provider echoes back.
- Show why a feed is stale: the session keeps `events_problem` and puts it
  into both feeds. A problem that only reaches the log is a silent failure.
- `Error::may_have_applied()` decides "unknown" after a failed write;
  `Error::log_text()` is the only form of an error for the log.
  It prints `Cache` contexts and `Internal` messages whole: give them
  fixed words and numbers (repo ID, PR number), never a repo name, path,
  check key or tag (NEX-238).
- An agent cursor pages by insertion order (`events.seq`), never by host
  time: a page sorted by time and cut by a limit skips rows, and a late
  event has an old host time. With a cursor, apply no default window.
- Never order fetches by wall clock alone: after a backward clock step
  every new fetch looks older. A stored time more than
  `time::CLOCK_STEP_MS` ahead is from before the step (NEX-91). A new
  column that a write sets must be set in the INSERT too, not only in
  `ON CONFLICT DO UPDATE`: the first sync inserts.
- SQLite keeps deleted text in free pages, the WAL and FTS segments
  unless told otherwise: `secure_delete`, an FTS5 `optimize` of both
  search indexes after a prune (NEX-32 replaced FTS5 `secure-delete`) and
  a `wal_checkpoint(TRUNCATE)` after the prune (NEX-83). Prove it by
  searching the file bytes. A checkpoint shrinks the WAL only at its next
  reset; `journal_size_limit` alone leaves a big write's WAL in place.
- A session job that the loop wakes at a time (`*_wake_ms`) must move
  that time on at every early return of its start function. Otherwise
  the loop wakes at once again and again: the paused test clock then
  never advances, and the test hangs (NEX-94).
- An old, busy cache reads fast (NEX-114, NEX-219, release, Apple
  silicon, 2026-10-24): 30 repos, 90 days of events (108,000), 30 days of
  landed commits with runs, 10,000 PRs: 44 MB, opened again so the
  planner has statistics. p95: list 0.4 ms, `:next` inputs 0.2 ms,
  activity 1 day 1.6 ms (7 days 9.3 ms, 90 days 46 ms), landed 1 day
  4.9 ms (30 days 31 ms), CI board 15 ms, search 14 ms
  (`an_old_busy_cache_reads_fast`, ignored; run by hand). Since NEX-316
  it holds a chain, and the landed reads have Health, red streaks and
  releases: p95 landed 1 day 47 ms, 30 days 91 ms, CI board 32 ms
  (NEX-378, 2026-11-19, load about 2). A PR opened
  during zephyr's 2,028-PR sync showed its detail after 4.8 s: one search
  page, not the whole sync.
- Feed reads do one statement per kind of fact, not one per row
  (NEX-219): 2,000 rows times three link lookups cost 18 ms. Pass the
  rows' keys as JSON and join `json_each`; put `CROSS JOIN` after it, or
  the planner reads every PR of the repo for each key. A window filter
  `?1 IS NULL OR col >= ?1` hides the range from the planner (it reads
  every row); write `col >= coalesce(?1, <min>)`. A range over all rows
  (90 days) costs about twice a scan, with or without statistics. A
  plan that must not depend on statistics gets `INDEXED BY`: an agent's
  page after a cursor walks `events_seq` and stops at the limit; with
  big-table statistics the planner read every event and sorted it
  (#258 review). Test plans on a fresh cache and on one with statistics
  (fake `sqlite_stat1` rows, then `ANALYZE sqlite_schema`).
  An empty table has no statistics row, and SQLite then takes it for a
  big one: a join that starts from a table that is empty in most caches
  needs `CROSS JOIN` (#1017: `all_reverts` walked 108,000 events, 58 ms in
  each landed read, for no row). Leave that table empty in the plan test.
- A sync never removes old rows (#1017): once a cache is as old as the
  limit, each sync finds one more to remove. Put it in the daily prune.
- STAT4 samples (`PRAGMA optimize` stores them) make SQLite prepare a
  statement again on every run after the first (rusqlite binds anew
  each run) when its plan used a sample for a bound value: `p.repo_db_id = ?1 AND p.number = ?2` joined with
  `repos r ON r.repo_db_id = p.repo_db_id` took 97.5 µs, against 8 µs
  by `p.pk` (#963). The join gives `r` the bound value too, and the
  planner samples it. The same read without the join, a key from
  `json_each`, or a lookup by `pk` is not affected (SQLite 3.53). Read rows of many PRs in one
  statement over `json_each` of the keys (`FOLLOWED_PRS_SQL`), or by
  `pk`. Count runs and new prepares with `Statement::get_status`
  (`StatementStatus::Run`, `RePrepare`) on a cache with statistics:
  `ANALYZE` on the writer, then open the cache again, so the reader
  loads them (`followed_reads_its_rows_in_one_statement`). The
  `sqlite3` CLI shows the same count: `.stats stmt`, then
  `.parameter set ?1 …`.
- `:next` reads its details in one statement per kind of fact for all
  its PRs (`next_details`, #963): keys and states, checks, threads,
  comments, each over `json_each` of the keys, `CROSS JOIN` after it.
  It sorts each PR's rows in Rust as the one-PR reads sort them (an
  `ORDER BY` over all rows cost 12 to 77 ms at the limit): text by its
  bytes, as SQLite's BINARY collation, a NULL line first. Each search
  reads only what it uses (`next::NextDetail`): my PRs and others' PRs
  I reviewed get each comment's facts, never its text
  (`Comments::Facts`; `thread_facts` reads my own PRs' threads too, so
  they need them); a PR that only asks my review gets no comment
  (`Comments::NotRead`). A new fact that `derive` reads from a comment
  must be in `NEXT_COMMENTS_SQL`. `next_reads_what_each_search_uses`
  compares the queue with the one the whole details give;
  `next_reads_each_kind_of_fact_in_one_statement` counts runs and checks
  the plans, fresh and with statistics. `Cache::next_detail_reads`
  counts PRs through a thread-local of the reader thread.
- FTS5 plans its own page lookups with the statistics of its shadow
  tables. `PRAGMA optimize` on a new cache records them while the index
  is nearly empty, and every later write of that connection gets slower
  as the index grows (3,000 PRs: 11 s against 2 s). Deleting the rows is
  not enough: FTS5 keeps its statements prepared, so open the connection
  again (`forget_index_statistics`, NEX-32). Profile with `sample <pid>`;
  a cache thread busy in `pread` is reading pages it should not need.
  Because of the forget, every `optimize` analyzes those tables again:
  run it only when due (`statistics_due`, NEX-216; also when a big
  table outgrew its `sqlite_stat1` rows, NEX-223). Opening a current
  cache writes nothing; a write there (a migrate's foreign key check read
  all 44 MB of a busy cache) costs every start and every CLI command.
  Prove it with `PRAGMA data_version` on a second connection.
- `PRAGMA optimize` analyzes a table only after its row count changed
  about ten times since its last ANALYZE: 20 → 60 PRs left
  `sqlite_stat1` at 20. A rule that takes statistics when a table grew
  must `ANALYZE <table>` itself, or it stays true on every open. Count
  growth as rowids above a mark, never as the rowid range (a kept PR
  holds a low rowid). Move a table's mark only when that table was
  analyzed: a daily run moved it, and 20 → 96 PRs in steps of 19 kept
  `sqlite_stat1` at 20 (NEX-229).
- One timed FTS write is not a stable sample: FTS5 merges index segments
  in some writes, so the next write of the same size can take half the
  time, and a CI runner can stall for most of a second (NEX-137: 180 ms
  usual, 900 ms twice). Gate wall-clock writes on the median of several.
  A big write leaves merges for the next writes: after 10,000 PRs in one
  write, the 4th to 6th write of 50 PRs wrote 3,000 to 7,000 pages, the
  others 700 to 2,000, in every run. A median of five then had two slow
  writes before any noise (NEX-307). Take enough writes for a whole
  merge cycle (15), and count pages (`wal_checkpoint(PASSIVE)` before
  the truncate) to see merges: they are the same in each run.
- A changed title costs its body in both indexes: FTS5 has no update of
  one column, and the triggers fire only on a changed title or body. The
  old copies go at a merge: `merge_indexes` in the daily prune (a negative
  `merge`; a positive one merges only levels of 4 segments and did
  nothing for this: 5.2 times the live size, `automerge=2` 3.4, the
  negative one 1.0 to 1.7).
- FTS5 `secure-delete` makes a changed body cost a page write per term:
  50 changed bodies in 10,000 PRs took 0.5 s (2 s with trigrams) against
  30 ms without. Remove deleted text with `optimize` after a prune.
- FTS5 external content over a table without an `INTEGER PRIMARY KEY`
  (`landed_commits`) keys on its implicit rowid. Upserts keep it; a
  VACUUM can renumber it, so rebuild those indexes after one (NEX-32).
  Every prune that deletes indexed text rewrites the indexes (`optimize`)
  and empties the WAL; the events prune did not until NEX-32 part 3.
- A section's key is its normalized query, so a built-in search with a
  configured section's query shares its rows (`:next`, NEX-64). The daily
  prune forgets every section it is not told about: pass built-in
  searches through `session::kept_sections`, or their rows vanish.
- Every section sync in the TUI reads through
  `Provider::search_prs_paged` (NEX-169; every sync since NEX-220, not
  only the first): a 10-PR first page (1.8 s against 4.0 s for 25 on
  cli/cli), each page stored by `record_section_page` and sent while its
  section is on screen (`Early`, NEX-27). The walk runs in
  `provider::as_walk`: its next page goes before waiting background
  requests for its first 3 pages, while on screen (`Walk::end`). A
  head with no approval check reads "not checked" (#658); that
  temporary unknown holds a `:next` snooze (`snooze::holds`), or a walk
  would drop snoozes for good. A sequence test sees a page's `Section`
  before the synced one. A new provider implements `search_prs_paged`;
  `search_prs` calls it.
- `Syncing(true)` comes before the sync's first provider call: the loop
  polls the sync only in its next round. A test that quits at
  `Syncing(true)` may quit before the call: a fake's gate or queued
  answer it set for that call is then left for the next start. Take it
  back after the quit (`quitting_mid_sync_releases_the_claim`).
- Tests that need to observe a provider request use a fake-provider start
  signal; an `Update` or a fixed `yield_now()` count does not prove the call
  reached the provider under concurrent test load.
- `Update::Syncing(false)` is sent before the session's first-run event
  follow-up. Tests that write a section rate-limit hold after that update
  must make the automatic follow-up quiescent before testing a manual read.
- A search term goes to FTS5 quoted (`"…"*`); unquoted, `pr-list` and
  `--json` are syntax errors. FTS5 `snippet()` reads each body again: build
  snippets from the row (`search::snippet`).
- Job logs (NEX-31): an expired log answers HTTP 410 with the body
  "Server Error". Real failed jobs often mark only the runner's "Process
  completed with exit code 1."; the cause is the output above it
  (gofmt diffs, cargo's `failures:`). Rust panics read `thread 'x'
  (12921) panicked at`. Fixtures: `crates/core/tests/fixtures/job_log_*`.
- The PR list's tab counts come from `Update::SectionSizes` (NEX-405):
  `show_section` sends it after each `Section`, and a step that stores
  rows of a section not on screen without `show_section` calls
  `send_sizes` (the warm does). A test of the update order sees it
  (`kinds` prints `sizes [n]`).
- The PR list changes only on `Update::Section` (NEX-200). A session
  step that stores a PR read from the host (the open PR's detail, a
  write, a re-run, a merge prepare) sends it through `show_fresh_pr`:
  the PR, then the section as stored. Else the list keeps the old row
  until the next sync. A thread the user chose stays chosen by its ID,
  never by its place: a resolve moves it down the order. Only a choice
  the user made follows its thread (and scrolls); the default choice
  keeps its place, or each 60 s refresh could scroll the view.
- A PR row's CI is passing or "no checks" only with a stored approval
  check for its head (#658, `approval_answered!` in `cache/read.rs`):
  `PrDetailsView::waiting_not_known` says why not, and `ci()` answers
  unknown. It is one fact in the cache, never a mark in one process
  (NEX-310's `Checking` did that, and another process saw "passing").
  A test that stores a passing row and wants it passing also stores
  `record_waiting`, or reads a detail with `waiting: Some(0)`. Compare
  CI for "what changed" (snooze, escalation) with a head not checked as
  GitHub's rollup, or each new check wakes a snooze.
- Only a check that found the rollup the row shows answers it (#658
  review). A newer check that found another one does not: list SUCCESS
  from one fast status, a maintainer approves, the check finds 0 waiting
  and PENDING. `ci_at_ms` is a walk's start for every page, so it dates
  no page's own read.
- A linked PR (`FixPr`, `LinkingPr`) is shown through `ci_now` (#714),
  never from its raw rollup. The PR's own row answers when read at or
  after the links; else the approval check of the head the links name
  (`head_oid`, step 94, #766) when it found the links' rollup, but not an
  early "no checks" (#713: no later check comes for a PR outside the
  sections). Links with no head (stored before step 94) say "not
  checked". Both kinds of link build their `Linked` from the same answer
  as their rollup.
- An approval check that found no checks and none waiting is final only
  from `SETTLES_MS` after the PR's update (#713): GitHub makes a push's
  suites some seconds later. Until then nothing asks again: one later
  check per head (`WaitingDue::early`, `Cache::settled`), never a poll. A
  test of `waiting_due` passes its time; `0` leaves this rule out.
- A read that can take minutes must not hold the section's sync slot
  (`pending`): `Early::wanted` ends the checks when the user wants it.
  A whole sync leaves the slot when the user opens another section or
  presses `r` there, and goes on in `beside` (#63, `leaves_slot`); back on
  its section it takes the slot again. So two syncs can end in any order:
  `Done::Synced` names its section. Ask for no slot of a section in
  `beside`: it would be read twice (`next_of_round`).
  Issue tabs do the same (#70, `IssueTabs::make_room`); only an ask of
  the user's moves a running read.
- The approval check of a sync (NEX-310) is `Approvals` (what it asked,
  no head twice). `Walk::default()` does not go first; use `Walk::new()`.
  Measured on cli/cli, 59 PRs: the six queries cost 1 point and 1 to 2 s
  each; other background requests between them took the rest of the
  30 s. Priority for all six queries was no faster than for three.
- Agent records are types in `crates/core/src/records.rs` (NEX-82, ADR
  0025); `agent.rs` fills them. A new field is a struct field, then
  `UPDATE_SCHEMA=1 cargo test -p gic-core --lib records` records it in
  `docs/specs/schema.json`. The gate refuses a removed, renamed or
  narrowed field even then. A field that never reached `main` (one
  added earlier in the same PR) can still go: write `main`'s
  `schema.json` back first (`git show origin/main:docs/specs/schema.json`),
  then record it (NEX-425). Never enable schemars' `preserve_order`: it
  reorders every record's keys.
- A local file that a command reads for its records and cannot read is
  said, never taken for "none": its error goes in `meta` as
  `<name>_error`, cleaned, `null` when read or missing (`next`'s
  `snoozes_error`, #822). Use `Error::io(context, e)`: its text holds no
  path. Log the path; never print it.
- CI logs (NEX-81): about 60 failed public Rust jobs held no rustc
  `error[E…]`; CI fails mostly on tests and lints. The runner ends a
  failing step with "Process completed with exit code N." and then logs
  its own cleanup (about 18 lines of git config): the cause is above
  that line, never after it. Most check-run annotations are the runner's
  own, on `.github`.
- The agent skill (`skills/gic`) must name only real commands:
  `the_agent_skill_is_valid_and_names_real_commands` walks clap's tree
  for every `gic …` in its code. `gic <cmd> --help` is no such check: a
  command with an optional argument (`ci [PR]`) parses a wrong
  subcommand as that argument. `gh skill publish --dry-run` validates
  the spec locally (its only warning: no `license`, NEX-8).
- `gic skill install` (NEX-164) writes the files of `gic_core::skill::FILES`,
  built in with `include_str!`. A new file in `skills/gic` goes there too
  (`the_bundle_holds_every_file_of_the_skill`). Claude Code does not read
  `.agents/skills`; Codex and Copilot share it. An error kind needs a
  `remediation` (`every_error_names_a_next_step`).
- Writes from the CLI bind to their dry run (NEX-45): the dry run prints
  a `plan_id` (`plan.rs`), and `--confirm <plan_id>` sends only when the
  plan is the same now (else exit 11, `plan_stale`). Review writes go
  through `gic_core::writes::run`; a new write kind or a new field it
  sends must go into `writes::plan_id`.
- A cache handle refuses every job after another process rebuilt the
  file (`Error::CacheReplaced`, NEX-125). It compares owner, scopes and
  schema version, not `cache_id`: a resync renews `cache_id` on purpose
  (cursors answer `cursor_gone`), and other handles must go on working.
- A session never rebuilds a cache another gic just rebuilt: two gic windows
  of other versions or token scopes would delete each other's rows in
  turn (NEX-129). The connect closure gets a `cache::Rebuild` policy.
- `Error::stops_all()` (a rate limit or a refused token) is the rule for
  any loop over host requests: stop there, every next request fails too.
  An organization's denial (SAML, OAuth app, IP allow list) has the same
  error code and is not one: `stops_all()` says so itself since #1088.
  Never compare `ErrorCode::Auth` in a loop.
- In `events::world`, stop the run before you store why: while the
  failure was stored first, the reads next to it asked for more repos
  after a rate limit (82 of 100 runs of a sharper test, one CI run).
- `watch pr --until checks` (#692) is reached only when
  `watch::State::not_done` is empty: the checks GitHub lists can all be
  finished while workflows wait for approval or a required check never
  reported. What gic cannot tell is a reason too, never "reached".
  Required checks come from `merge::required_open` (GitHub's merge
  state first, else the rules read whole, as the blockers and
  `agent::required_of` read them). A watch test's detail needs a head,
  `waiting: Some(0)` and merge facts (`watched` in the session tests);
  `detail_of` alone never ends `--until checks`. Two reads with the
  same reasons still print two lines when the verdict differs.
- The world sync reads a repo's landings only after its new events. When
  those fail, `new_events_failed` stores the failure for both feeds (#934):
  a step that is skipped because an earlier one failed must say so too, or
  its view shows a calm age.
- `backoff_until_ms` holds waits of two kinds. Only the wait of a failed
  sync (`failed_sync`) ends at a newer good sync of the section by any
  process (`allowed`, #760); a rate limit never does. Ask `allowed_ms`
  with the section's `ScheduleState`, not `backoff_until_ms` alone, before
  a section sync. A read that meets a limit calls `limit_met`, never sets
  `backoff_until_ms` itself. After a failure `due_ms` wakes the loop as
  often as the feeds poll, to show what is stored: its wake time is not
  always a sync.
- A refused token (`session::token_refused`: an `Error::Auth` that is
  no organization's denial) goes through `Session::reread_token` (#665,
  NEX-76): it drops the provider and asks for `r`'s reconnect, once per
  good sync. `connected` then checks the account. While the provider is
  gone, a second refusal is the old token's and counts for nothing. A
  read that runs again after the reconnect (the detail, a log, the
  prefetch) keeps its own mark (`detail_again`, `prefetch_again`, the
  loop's `log_again`): the sync's success must not allow its next ask,
  or a read that alone stays refused connects again every 5 s. A write
  only asks and says that nothing was sent; it is never sent again.
  Since #1020 the GitHub client asks gh first, on every read
  (`Client::renewed`), so these paths see a refusal only when gh has no
  token that fits. `watch::run` has the same rule with its own flag and
  takes the connect as a closure. In session tests one `State` is one
  token: give each connect its own (`expiring_token::token`).
- A write reads the PR before it checks the plan, so after `plan_stale`
  the rows are the same but their read times moved. Compare the rows
  without read times there; after a rate limit or a refused token,
  compare them whole (NEX-174).
- Requests the user waits for go in the client's user lane (NEX-154):
  wrap the future in `provider::as_user`. A user request never waits for
  a background one (NEX-169, ADR 0008). The user lane has one request in
  flight, the background lane up to three (#1009). The world sync reads
  three repos side by side: a test that needs an order gives the fake a
  delay, or more repos than workers. Background requests go in arrival order, except the next
  page of the walk on screen for its first 3 pages (`provider::as_walk`,
  NEX-220); in the user
  lane the newest `as_user` goes first (`provider::turn`). The turn is taken
  when `as_user` is called: work queued or started on a timer takes
  `provider::next_turn()` when the user acts and runs in `as_user_at`
  (colour jobs, the open PR's detail, a diff's Viewed marks). Work in the
  background lane gets its own slot, never one a user job waits for
  (colour read ahead: `ahead_pending`). In the session: write steps,
  the open PR's detail on open and `r`, the diff, syntax colour, job logs
  and `Find`. Syncs, scheduled refreshes, prefetch, events and `:next`
  are background. The lane is a task-local: work handed to
  `tokio::spawn` or `spawn_blocking` is background again.
- clap is built without `wrap_help`, so it never wraps: the shell's
  `--help` goes through `grammar::wrap_help` (100 columns), the bar's
  help through `wrap_help_line`. Write each help paragraph as one line.
  The bar's help is the short help of `bar_command()`, which hides
  shell-only commands and flags (`SHELL_ONLY`); they still parse
  (NEX-153). Usage errors go through `grammar::usage_error`.
  A `///` comment on a grammar item or a `Cli` flag is help text: it
  names no issue or ADR number (NEX-224; tests in `grammar.rs` and
  `crates/gic/tests/cli.rs` read every help page). Put the ID in a `//`
  comment above it.
- clap's `mut_subcommand` and `mut_arg` move the changed item to the
  end: the popup's order changed, and a moved positional takes another
  index. Change items in place with `mut_subcommands` and `mut_args`
  (`grammar::bar_command`, NEX-153).
- `:doctor` runs the binary's doctor (`doctor::Runner`) on the blocking
  pool; the runner drives `--online` with `Handle::block_on`, which is
  allowed there. Doctor text is core's `doctor::human`, for the shell
  and the TUI alike.
- Review state (NEX-151): `reviewDecision: null` does not mean "no
  review required". It was `null` with an approval on a PR whose ruleset
  asks for one (hol-guard#3537). `latestReviews` keeps each person's last
  review, so a reply after an approval reads COMMENTED; each person's
  opinion is in `latestOpinionatedReviews`. Show the decision through
  `PrDetailsView::review_now()`, never `review()` alone.
- `/` filter terms answer yes, no or unknown (NEX-159): an unknown value
  fails the term and its negation, so `-is:conflict` never shows a PR as
  clean. A new state term must keep that. `ci:` reads `PrDetailsView::ci`
  at the frame's time, never the stored field.
- The bar's values (`complete::Values`) come from the session after
  connect, sync and new events (`Update::Values`). A GROUP BY over every
  stored event took 55 ms on the busy cache; bound such reads by time.
  An update the session sends at connect shows in the sequences of
  `paints_from_cache_then_syncs` and the account-switch test.
- Merge, close, reopen (NEX-167, private Free-plan sandbox, 2026-10-07):
  `closePullRequest` on a closed PR, `reopenPullRequest` on an open
  one, and `requestReviews` for the author or a user without access
  all answer success and change nothing. Refuse them in core from the
  write context; offer only `assignableUsers` as reviewers. A wrong
  `expectedHeadOid` fails ("Head branch was modified"). Free private
  repos have no auto-merge and no merge queue, so their success answers
  cannot be cut there. A merge is planned from the merge line core
  computes after reading the PR again (`review::merge_how`).
- A secondary read must return a typed `stops_all()` error after storing
  its outcome, so callers stop later sections too: only a rate limit or a
  refused token. A stored cooldown alone does not stop requests already in
  the current operation. An SSO denial of some nodes is not a refusal:
  read node batches through `graphql_partial`, or one hidden PR stops the
  whole sync (NEX-143). Such a stop sets `Failure::listed` when the list
  was stored first, so `gic sync` keeps the list's facts.
- The `/` grammar is `gic_core::filter::Query<R>` over a `Fields` kind
  of row (NEX-159): a new list adds an `impl Fields`, never its own
  parser, and shares `components/filter_line.rs`. A row type that
  borrows (`BoardItem<'a>`) keeps `Query<…<'static>>` and `cast`s it.
  `:search` qualifiers are SQL with three-valued logic: an unknown value
  is `NULL`, so `NOT` keeps it out too.
- A filter word means the same in every view (#671). A view that says
  a fact with its own word takes the shared word through
  `Fields::ALIASES` (`IS_BOT`, `CI_RUNNING_PART`, …), never a second arm in
  `value()`: the parse reads the alias as its words, and `f` does not
  offer it. List the alias's value in `FIELDS` too, so completion, the
  error text and the chips know it. Update the table in `cli.md`.
- `Facets::for_rows` (the `f` picker's counts) runs on a key over up
  to 5,000 rows with 5,000 distinct branches (#845). Each text field
  numbers its values once, keeps rows and holders in flat lists
  (`Lists`), not one list per value, and finds the values that hold a
  needle with a byte tree of the needles (`holders`).
  `filter/reference.rs` keeps the count from before #845 for tests
  only: `facets_count_as_the_reference_does` compares the two on
  generated rows. A change of what a count means changes both.
- A claim renewed while a long sync runs goes back to its first end when
  the sync ends (`Claim::hold`): else the schedule moves with the
  last renewal and the section syncs less often (NEX-149 review).
- The session loop awaits no write of the shared schedule (NEX-188): a
  write can wait 0.5 to 2.3 s behind the daily prune. A claim is the
  first step in its sync's slot (`ask_slot`, `ask_events`; the answer
  starts the sync), the sync renews it (`session/claims.rs`), and moves
  and give-backs go through `queue_claim_write`, in the order asked. A
  read that meets a rate limit sets this process's wait at once and
  queues its store (`account_limited`); `Cache::world_hold` counts a
  limit whose write still waits. A test holds one write with
  `Cache::hold_write` (`session/tests/claims.rs`); the paused clock
  stands while the session waits for that write, so wait on its `asked`,
  never sleep.
- Read a PR's review through `review_now()`, never `review()` alone:
  GitHub's `null` decision also comes where a ruleset asks for an
  approval (hol-guard#3537). Say "none" only when the base's rules, read
  whole, ask for no approval (NEX-168). A test that stores a real answer
  and reads it back through core (`:next`, snooze) can live in
  `crates/github` with a scratch `Cache` (`detail::opinion_tests::stored`).
- Diff colours (NEX-155): code never takes `syntax::DIFF_COLOURS` (red
  and green mark lines, cyan the hunk header). Core changes the `ansi`
  theme when it loads; a new theme rule passes through `code_colour`.
  Changed lines are marked in their line numbers, not in the code. Word
  likeness ignores spaces: shared indent paired a comment with code.
- pulldown-cmark's time is the open quotes and lists times the lines. Call
  `markdown::too_deep` before each new `Parser::new_ext` on host text, and
  choose what a body that is not parsed means there: for agents, hidden.
- PR descriptions (NEX-161): the cache read parses the body into
  `PrView::doc` (`gic_core::markdown`, off the UI loop). A test that
  changes `PrView::body` must set `doc` too, or the view shows the old
  text. Hidden text (HTML comments, `<details>`) stays in the doc as
  folds; never drop it.
- A read that shows no body takes `LIST_COLUMNS`, not `COLUMNS`: the
  list, `:next`, the overlap map and a PR's overlap. Agent PR bodies are
  10 to 60 KB. `into_summary_and_body` is for `COLUMNS` reads only
  (the PR view, search). `list_reads_do_not_take_the_body` breaks every
  body, then drops `pr_bodies`, and reads the lists. A read that needs
  one field of the PR view reads that field (`next_inputs` reads
  `next_details`), not `get_pr_in`: that also parses the body and reads
  the files and their overlap.
- A big column costs a read that does not select it: SQLite walks a
  row's overflow pages to reach each later column. So a PR's body lives
  in `pr_bodies` (step 58), not in `pull_requests`; the list read of
  1,000 PRs with 30 KB bodies went from 11 ms to 2.8 ms on a new cache,
  about 4 ms on an upgraded one (`agent_bodies_stay_out_of_list_reads`).
  `DROP COLUMN` leaves the upgraded rows on sparse pages. Do not VACUUM
  to pack them: it renumbers `landed_commits` rowids, which
  `landed_fts` keys on. Put a new big column in its
  own table, not in a hot row. A trigger that must see a child row on a
  parent's delete is `BEFORE DELETE`: `ON DELETE CASCADE` runs before
  the parent's AFTER triggers (`pr_bd`).
- The world sync's claim (`sync_state` scope `events`) is the shared
  schedule. To sync sooner, move this process's own claim
  (`Cache::move_events_claim`, only if it is still the one it wrote);
  setting `events_next_ms` alone meets the held claim and syncs nothing.
  Its rate limit is stored on that row too (`hold_events`), and
  `sync_world_with` sends nothing while it or a section's limit holds
  (`world_hold`, NEX-183).
- Never set `busy_timeout` on a cache connection (#781): it replaces the
  busy handler (`wait_when_busy`) and looks every 100 ms. In the soak's
  burst the TUI stored 4 pages of 200 rows back to back (4.3 s, gaps of 4
  to 25 ms) and the CLI's write waited through all of them. To find which
  job holds the lock, time `f` in `Cache::run` and log
  `std::any::type_name::<F>()`: it names the method. A whole list in one
  transaction (`record_section_fetch` of 900 changed PRs) holds the lock
  for 3 s, and up to 20 s at load 28: `store_pages` stores its rows first,
  25 a transaction. `record_issue_tab` is still one transaction. A
  truncating checkpoint of 37 MB
  held it for up to 12.6 s with six writers that sync (F_FULLFSYNC), 2 s
  after a passive one.
- The cache has a writer and a reader thread (ADR 0029, NEX-187). A
  `read` sees what a finished write committed, not a write still queued:
  await the write first. A test that reads while the session writes
  waits for the session's step (a fake's signal), never for the cache's
  queue. A read job cannot write (`query_only`).
- Two PRs open at once can take the same schema step: the one that
  merges second renumbers its step after `git merge origin/main`, in
  `schema.rs`, the upgrade test and `cache-schema.md`. A test that sets
  `user_version` back to an older step (`unreached_events_are_mapped_
  again_after_the_upgrade`) must undo every later step too.
- A PR's state can be newer than its row (#661, rule 88): a state read
  alone moves `state`, never `updated_at_ms`. A reader that takes
  `updated_at_ms` as a merged PR's last update, or an end time from the
  detail, asks `state_fetched IS NULL` too (`closes_by_pr`, `links_read`,
  `BRANCH_PRS_SQL`). Never compare `state_read_ms` with `fetched_at_ms`
  for that: a fetch of a merged PR can start just before the pass.
  A merged row never turns back: a fixture that stores a PR merged, then
  open, needs another PR number.
- From rule 45, `cache-schema.md` rule N documents schema step N, in
  order (NEX-417). A new step adds its rule with the same number at
  the end of the Rules list; a step that only adds to an older rule
  still gets a short rule that points to it (rules 49 and 59).
- Run programs that gic waits for through `gic_core::child::run`: a
  limit, a capped output, a stop and reap (NEX-148). The binary runs
  each runtime through `block_on` in `main.rs`, which calls
  `child::stop_all` first: a dropped tokio runtime waits for its
  blocking tasks, and a gh on a locked keyring held the exit for 60 s.
- Landed history (NEX-175, 2026-10-10): a busy branch holds more than
  one sync's 1,000 commits in 30 days (vscode 2,450, nixpkgs 16,475).
  `object(oid:) { history }` reads below a stored commit at 1 point a
  page, the same answer in every sync. `landed_sync.frontier_oid` must
  be a `main_chain` row (triggers): a walk that sets it must also put
  its chain under the stored one, which is pruned to the oldest landing.
  A test whose first sync starts with an empty chain hides that; the
  live run found it. Merged PRs ordered by update time do not reach
  two-week-old merges there; search `merged:<from>..<to>` takes UTC
  times (0.8 s per 50 PRs), `associatedPullRequests` 6 s per 25 commits.
- On Windows the blocking pool often answers before the runtime turns
  to the test: the session ran several cache steps ahead of a test that
  an update woke (NEX-165). Core's test build yields once after each
  cache job (`Cache::run`), so a test sees each update before the
  session's next step. To reproduce the Windows order on macOS, wait
  for the cache inline (a `std::thread` joined in `Cache::run`) without
  that yield.
- A PR's commit list is for a head and a base (NEX-382): a retarget
  with no push changes it (j178/prek#3014). Ask `CommitList::against`
  with the row's head and the detail's `seen_base()`, never compare
  heads alone. Of two bases the later read wins: a list read after the
  detail is not older (review of #565). Both bases are GitHub's
  `baseRefOid` (the base at the PR's last update, NEX-387), so they
  compare; neither is the branch tip now.
- The commits that left at a base change (NEX-427) are known only from
  the list the store is about to replace: `base_change_left` reads it
  before the upsert of `record_pr_commits`, inside its transaction.
  The rule is cache rule 82 (whole lists and timelines, one head, two
  base commits, the base change the only new event, the reads on its
  `from_ref` and `to_ref` branches). A differing base oid alone does
  not prove a base change: the new branch moves too (review of #618).
  Compare branch names, never GitHub's event time with gic's clock. Old timeline rows go
  with each replace; keep NEX-427 rows on `pull_requests`, never on
  `pr_timeline_events`, or the next read deletes them.
- `:xray pr` (NEX-33): a thread's first comment's `originalCommit` can
  name a commit a force push removed (3 of 12 threads on
  ratatui/ratatui#1997). Call it "no longer in the PR" only when the
  commit list is whole and for the PR's head: GitHub lists at most 250
  commits, and a list read before a push lacks the new commit; both are
  "not known" (`beyond_list`, `old_list`). REST `commits/{sha}` pages its files
  with `?page=` (300 a page without `per_page`, at most 3,000); at the
  cap the list may be cut without a `next` link, so a list that reaches
  it is never whole.
- A rate limit another process stored reaches the session's own
  `events_hold_ms` only after the world sync looked. Check a stored
  limit of any process with `Cache::world_hold` (the diff fetched
  ahead does, NEX-217). The client's debug log names no path: find a
  request of a live run by the fetch start stored with its rows.
- Markdown for agents (`agent-context`, NEX-236): headings, states,
  counts, IDs and next commands are gic's words; host text goes only
  through `context::fenced` (info string `untrusted-<nonce>`, the line
  `untrusted-<nonce> ends` after it, a fence longer than any backtick
  run in the text; a text that holds the nonce draws a new one). Golden tests mask the
  nonce (`masked_md`) and check lines outside fences
  (`outside_fences`). Host times there use `time::utc_minute`, never
  "ago": an age of fixture data ages the snapshot.
- `agent-context --trusted-only` drops comments of threads only
  (NEX-236). `gic mcp --trusted-only` (`trusted.rs`) covers all
  text of every tool: since step 114 a PR, a conversation comment, an
  opinion and a landed PR hold GitHub's `authorAssociation` too. NULL is
  not known, never trusted, and a newer read that did not say makes it
  NULL again.
- Write bodies (NEX-230) go through `review::check_body`, which refuses
  what `text::hidden_in_sent_text` finds: what `clean` would change and
  every other default-ignorable char (VS1–16 runs carry 4 bits each;
  Hangul fillers are blank), except line breaks, tabs, one FE0E/FE0F
  after a char that shows, a joiner between two visible non-ASCII
  chars (emoji sequences, Persian) and the three subdivision flags.
  `clean` alone would refuse 👩‍💻: it makes the joiner a space. `clean`
  itself still keeps VS1–16 in host text (NEX-240).

- `R`'s proposal (#676, `read::path_history`) joins the PR's files to
  `merged_pr_files` by exact path. With plain JOINs SQLite walked every
  merged PR of the window by `merged_prs_time` first; `CROSS JOIN` keeps
  the path index first. `the_read_uses_the_path_index` checks the plan.
- `:xray path` (NEX-234): merged PRs are read in merge-time slices. GitHub search caps a query at 1,000 results, so large windows are split and each complete slice is stored. A path view uses `view_key` and opens as a top-level view; `T` and co-change Enter push it so Back returns to its source.

- Line to PR (NEX-234 part 2, `xray::line`): `step` reads one part per
  call (merge base, blame, the commit's PRs, the PR's threads), so the
  session sends the card each part and a new press replaces the read
  between two requests. The old side of a PR's diff is the merge base
  of `base_oid` and `head_oid`, never `base_oid` itself: its line numbers
  are the merge base's. `Keep` holds answers by the cache's path, so an
  account keeps its own; only answers that cannot change go in (a
  blame, a merge base, the PR whose merge commit a commit is).
  `landed_commits.pr_state` and `pr_number` are a choice (the first
  merged PR into the default branch of five, `landed::commit_prs`): a
  PR merged into another branch reads as "none" there. Never answer
  "which PRs hold this commit" from it (review of #749).
  A PR's detail read before its merge can lack its last threads: it is
  read again. Two fixtures' threads with one node ID move to the PR
  stored last: give each PR's threads their own IDs.

- The diff's `i` (NEX-299, `xray::since`) reads a range as the versions
  compare reads two versions. A compare's head that GitHub collected
  after a force push is `Error::NotFound` with `compare::HEAD_GONE` as
  its `what`; `since::read` turns only that into "not known (force
  push)". Keep the GitHub provider's text equal to the constant.
  NEX-314: the provider names the older head apart (`OLD_HEAD_GONE`),
  also for a REST 404 or 422 from the compare of the base and a head.
  Match both with `compare::head_gone`; the session says them through
  `compare::failure_text`, which the compare view reads to drop "r
  tries again".
  Opening a diff saves its head as looked at once (`save_looked`): read
  the head looked at before (`seen_entry`) ahead of `open_diff`, or it
  is the head just shown. `CommitDiff` and `SinceDiff` share one
  session slot: the diff shows one scope at a time, and a newer read of
  either replaces the other.

- Landed sizes (founder report 2026-11-05): a landed row took its size
  only from `pull_requests`, the PR list's cache. That holds the PRs of
  my sections, not the PRs others merged, so almost every row said `?`.
  The tests seeded the PRs they sized, and one asserted `None` for a
  PR not in the cache as if that were rare. A size that a view shows
  needs a read for every row the view lists, not only for rows another
  view stored. `landed_commits.pr_size_at_ms` marks a read: a read
  without counts is "not known", and is not read again.

- Activity sizes (founder report 2026-11-06): the fix for Landed did not
  reach Activity, which also took sizes only from `pull_requests`. A
  push often has no PR in the cache, so the PR comes from a read by the
  pushed commit and branch (`event_pr_reads`), not by number. Store an
  open PR's size with the head it was read at: a size is true only for
  that head. Show it at another push only as later (`pr_size_later`).
- A write that changes what a feed shows must count as written, or the
  feeds hear of it only at the end of the whole world sync. #423 stored
  landed sizes without counting them: Landed showed them only when the
  sync of every repo ended, or after Back. The reverse also holds: count
  a write only when it changes what a feed shows. An upsert that stores
  the same answer again is not a change, or each 15 s poll repaints the
  feeds (review of #430).
- A read that runs on every poll needs a schedule per repo, not per
  row: "each row an hour after its own read" spreads the reads over the
  hour, one query each. Read the due rows of a repo together when the
  oldest is due. A failed read needs a backoff, or it costs a query each
  sync (review of #430). Count strikes only for a row's own failure:
  an outage, a cap or a gone repo struck every row and stopped them for
  good after three syncs. Hold those rows for an hour with no strike,
  stop the pass on a transient error (`Error::is_transient`), and let
  new evidence (a PR found on the branch) lift a row's strikes (second
  review of #430). Keep a hold in its own column
  (`event_pr_reads.held_until_ms`): folding it into the strike count
  (`max(failures, 1)`) made a held row that then failed alone count 2
  strikes, and restarted a 6 h wait.
- Compare times on one clock. `read_at_ms` and `size_at_ms` are gic's;
  `occurred_at_ms` is GitHub's. To ask "read after the event", compare
  with `events.fetched_at_ms` (review of #430).
- `event_pr_reads.head_oid` refuses an oid that is not lower-case hex.
  Test oids such as `o('w')` fail there: use hex digits.

- Config checks after the TOML parse (`config::parse`: sections,
  aliases, `[changes] repos`) push a `Problem` with its path of keys
  and indexes; `located` finds each line from a second parse with
  `toml_edit::Document` (it keeps spans; `DocumentMut` does not) and
  joins them in file order (NEX-224). A new check pushes a problem
  too; never return at the first.

- A session test that reads a PR's detail while section syncs run must
  give the fake's search (`State::fallback`) the PR with the detail's
  facts. `upsert_pr` lets a later-started fetch win a tie of
  `updatedAt`, and test PRs share one: an open `pr(1)` from
  `open_session` turned a merged PR open between a detail write and its
  read-back, in 7 of 10 runs at the 15 s cadence (NEX-241).

- The PR view's visit (NEX-315, `seen::Opened`) compares GitHub's
  `createdAt`, `submittedAt` and, for review comments, `publishedAt`
  with gic's fetch start of the detail shown, or the newest host time
  in it if later (`seen::data_of`: GitHub reads after the request
  starts): two clocks, by founder decision. `Command::Open` reads the
  visit after it sends the stored PR: the whole seen file parses in
  20 ms with 2,000 hunks in each of 200 PRs, 440 ms at `HUNKS_KEPT`
  (release, 2026-11-09). Visits have their own cap (`OPENED_KEPT`):
  under the one `PRS_KEPT` cap, opening PRs would drop the diffs' seen
  hunks.
- A review comment's `createdAt` is when it was drafted; GitHub sends
  it with its review at `publishedAt` (NEX-318: cli/cli#14475, 4 h 43
  min later). Whenever gic asks "when could the user first see it"
  ("new", `data_of`, how long a thread waits, the age shown), read
  `CommentRecord::sent_at_ms`, never `created_at_ms`: the later of the
  two, and `created_at_ms` for a pending comment and a row stored
  before step 75. The two times are not in order (MeshMC#9: comment
  3855647048 written at 20:22:41, `publishedAt` 20:11:57; rust-lang/
  rust#166005: 1 s): never CHECK one against the other, and never show
  a comment as seen before it was written. Records keep GitHub's
  `publishedAt` raw. `pr threads --after` pages by (sent time, ID),
  never by ID alone: IDs grow in draft order (ratatui#1997). A test
  helper that clones a fixture comment and changes its `createdAt`
  changes `publishedAt` too.

- Unreleased commits (NEX-313, live on cli/cli 2026-11-08): count them
  on `main_chain`, never from landed rows. GitHub's activity listed no
  event for the merge of #14837 (5687d4f), so the chain held 18 commits
  above v2.103.3 and the rows 17. GitHub's compare `ahead_by` (71)
  counts the commits inside each merged PR too: compare first parents.
  The chain moves with a good read of releases, and also without one: a
  walk from the tip that left landings behind (NEX-175, `cut_chain`)
  extends it when the read failed or was not due. So the count needs the
  newest landing in reach on the chain and its event fetched at or
  before the last good read (`NotKnown::Behind`; `events.fetched_at_ms`
  against `tags_success_ms`, one clock, as for a row's release); a walk
  whose own landings were cut can still move the top up to `TAGS_EVERY`
  (15 min) before the next read. Bound every "newest landing" by
  `REACH`: events stay 90 days, and after 30 quiet days `sync_repo`
  stops reading releases (review of #472).

- `:next`'s `Unknown` counts overlap (NEX-342): one PR of mine can have
  its merge state not read and its CI not known. Show `Unknown::prs`,
  never a sum. A review-requested hit is answered when my stored review
  is newer than the search's sighting (`seen_ms`): the read after a
  write stores the review before the next search sync.
- `:next`'s lanes and order live in core (`next::Lane`, `next::order`,
  NEX-341): the TUI and `gic next --json` show the same order. Change
  the order there, never in a front-end. Lane names are TUI text and
  not in a snooze fingerprint, so a rename wakes no snooze.
- A landed row's CI has one rule in two places (NEX-335, NEX-333):
  `landed::ci_with` (called by `landed_rows` and `landing_runs`) and
  `failed_ci()` in SQL (the window's "failed CI" count). A commit
  inside a push with no run and no check of its own takes its tip's runs
  and rollup, and a cancelled run with `jobs = 0` is no run. GitHub's
  rollup decides a pass; a rollup not read is "not known". Change both
  together, with `landed::failed` (the window's count with facts);
  `every_check_counts_in_a_landings_ci`,
  `the_window_counts_reverts_ci_time_and_main_now` and
  `the_one_read_says_what_the_rows_say` compare them.
- A cancelled check is no failure (founder, 2026-11-30 (#900)). The
  stored check lists (`rollup_failed`, `rollup_failed_push`) hold
  `landed::RollupCheck` `{name, failed, cancelled}`; an entry with no
  `cancelled` key was stored before #900 and counts cancelled checks in
  `failed`: not known (`RollupCheck::known`), and `checks_due` reads it
  again once. With no list, GitHub's counts decide (`rollup_counted`,
  rule 120). `landed::Checks::of` summarises both for `ci_with`;
  the SQL tests the same `$.cancelled` key with `json_type`. A test that
  stores a failing rollup must store its check list too (as a sync does),
  or the CI is `unknown`.
  The tip rule is `landed::takes_tip`, for rows and `landing_runs`
  (the preview) alike (NEX-356). A rollup's failed push workflows
  (`rollup_failed_push`) only name a failure on a row with no stored
  run (`landed::shown_checks`); they never change its CI, so
  `failed_ci()` does not read them. A red streak of a check the runs
  do not hold comes from the stored rollups (`RollupResults` in
  `read.rs`): a pass is green for every check, a failure is red only
  for the names it lists.
- A check outside the push runs is green again only where a later
  rollup's `rollup_passed` names it with each check that failed
  (#905, rule 104, `FailedGroup::passed_in`): a rollup that passed
  alone may not hold the check, and a group can pass with the failed
  check skipped. Both lists leave push runs out: a workflow of one name
  can run on push and on schedule (review of #922). A test that stores
  a later landing's contexts with `RollupChecks::of` stores its passed
  checks too; a literal `RollupChecks` with `passed: Vec::new()` says
  "read, none passed". `RollupResults::of` and `window_health` track
  the red before each landing alike; change both together.
- A test that stores runs for a landing must store its rollup too
  (`actions_rollups` in `flow_rows`): without one, a passing landing is
  "not known". The session `Fake` answers "no checks" by default, which
  keeps the runs' answer. A sync that changes a run reads that commit's
  rollup again in the same sync (`run_states`): a rollup read once and
  runs read later disagree for up to `RERUN_EVERY`.
- After a new base (NEX-346) a version compare has three kinds of file:
  the PR's, the ones that only moved with the base (`=`: both heads hold
  the same file; `CompareFile::only_moved`, derived, never stored) and
  the base's (`from_base` 1). `pr_files` leaves out the other two. A
  file whose own patches differ only in context is the base's only when
  `same_after_rebase` (three-way merge of the four blobs, as Gerrit's
  trivial rebase) gives the newer head's file exactly; `git range-diff`
  calls such a pair `!` (cli/cli#14356 v17..v18, README). Equal +/-
  lines alone never prove it: the author can move an insertion.
- Activity's "since you looked" has one mark per repo (NEX-336,
  `events::Looks`). The feed's new count passes the marks as one JSON
  object (`AFTER_MARK`): a per-row `json_extract` with every repo marked
  at 0 cost 25 ms over 90 days (108,000 events), so the test against
  the lowest mark comes first and few rows reach it. A `looked/` file
  from before NEX-336 is one line, not JSON: never read it with
  `paths::read_to_change`, which moves a non-JSON file aside.
  Landed has the same marks over its own sequence (NEX-380,
  `landed_commits.mapped_seq`, file `looked-landed/`): the window,
  marks and save are `events::FeedLooks` and `events::moved_marks`,
  shared by both feeds and the CLI; never add a third copy. A new
  schema step that sets `user_version` back below 69 in a test runs
  `UNDO_69` first: its trigger refuses a landed row with no number. A
  repo resync renumbers `mapped_seq` like `events.seq`, or the swap
  breaks the UNIQUE index when another repo keeps its landings.
- To see where a world sync spends its time (NEX-338), run with
  `GIC_LOG=info,gic_core=debug,gic_github=debug`: `repo read`, `landed
  read` (per step), `push PRs read` and `world sync steps` name repos by
  ID only, and `events synced` has the whole sync's `ms`. The first hour
  of a new cache is catch-up (older pages, PRs of pushes, rollups,
  check names), with syncs of 4 to 10 min: measure a quiet sync only
  after it, or on a copy of a warmed cache.
- The world sync's order (NEX-337): every repo's newest events page
  first (`events::NewWalk` pauses after one page and reads on later,
  the same pages as one walk), then each repo's other new pages and
  landings; never-read repos first, and the repo of the feed on screen
  (`Command::FeedOnScreen`) before all, asked again before each step.
  A test of several repos queues each repo's pages in the fake's
  `activity_of`, not the shared `activity` queue: the pages interleave.
  `world_log` lists the world sync's reads in order.
- `:next`'s RETURNED TO YOU (NEX-343) reads stored threads through
  `review::waits_on_me`, the PR view's rule; never add a second rule.
  A row's snooze fingerprint is `NextRow::fingerprint` (the PR's, plus
  `|replies=<newest waiting comment ID>` when its threads are whole);
  compare with `snooze::holds_row`, never `holds` on a `:next` row. A
  snooze without the part compares the PR alone, so old snoozes hold.
  On 30 cli/cli PRs no thread comment was newer than the PR's
  `updatedAt`: a detail read at or after the update holds the latest
  threads. A resolve may not move it, so a row that waits is read again.
- `:next`'s `asked` (NEX-372) and YOUR ISSUES' `asked` share one rule,
  `next::asks` (`ask_state`, `mentions`); never copy it. A PR's words
  are its stored comments and its reviews' text (`Conversation::
  reviews`, inside `conversation_json`), counted only when the detail
  was read at or after the PR's update. The write runs the rule for the
  cache's login and keeps the answer in `asks_json` (rule 83);
  `next_inputs` reads that digest and never parses conversations
  (`next_details`): 150 PRs of 100 words cost 11.5 ms of the cache
  thread parsed, about 1 ms as a digest. A detail written without
  `record_pr_detail`'s login has no digest. The row's snooze fingerprint
  adds `|asked=<newest ms>` (0 for none) only when the words are known;
  `snooze::holds_row` compares a part only when the snooze and the row
  both have it. `mentions` looks for `@login` with no copy first (150
  PRs of 100 words: 69 ms without it, 5 ms with it, release).
- `:next`'s unsent review (#676, `Reason::Unsent`) comes from the stored
  detail's `pending_review`; `next_inputs` reads the details of the
  review-requested PRs too for it. Not asked (outer `None`) is not
  known: no reason and no fingerprint part. The part is
  `|pending=<review node ID>` (`-` for none): only a review ID that
  differs from the snooze's wakes it, so a new comment in the same
  review, or a sent review, wakes nothing. An update of the PR does not
  change my pending review, so the reason does not need a detail read
  since the update; the row's `facts_at_ms` gives its age.
- Core's test build starts each new cache file as a copy of one cache
  the test process migrated once (`cache/seed.rs`, NEX-360). A
  migration from empty takes 86 ms (each `ALTER TABLE` parses the whole
  schema again), and on two threads SQLite's global memory mutex made
  the suite 2.3 times slower than on one. A file that exists is never
  seeded: a test of an upgrade or a rebuild writes its file first. A
  test of the real first open calls `open_file`, as
  `a_seeded_cache_equals_a_migrated_one` does. A new schema step needs
  no change here.

- The whole compare's diff (NEX-347, `xray::compare_diff`) reads in
  steps: `Job` goes into each step's future and comes back in
  `Done::CompareDiffStep`, as counting does. Each file is read with
  `version_diff::read_file` and the `Owns` read once for the job, never
  once per file (a page can be 2.7 MB). Colour jobs wait in the
  session's queue; a new `CompareDiff` or `DiffLeft` of its PR clears
  the read, the running colour job and the queue. `version_diff::read`
  is the same path for one file (the GitHub client tests use it).
  After the first file, a step reads the next files' blobs ahead in
  one `blobs_at` call (NEX-365, `AHEAD_BLOBS`), and `read_file` takes
  them from `Ahead`. `version_diff::blobs_of` (and
  `interdiff::blobs_of`) list the blobs `read_file` reads: change both
  together. Blobs are keyed by `BlobAt`, so a list that differs costs
  one more query per file, never a wrong file. A failed read ahead
  sets `file_by_file`, and the per-file rules apply as before.
  The step in flight holds the `Job`: a move to a file not read yet
  (`CompareDiffAt`, NEX-370) waits in the session loop and
  `Job::prefer` takes it before the next step, after `ahead_to`, so
  blobs read ahead are never read again.

- A sync that asks the host outside a section's schedule (`:next`,
  the world sync, `pr list --sync`) checks `events::rate_limit_held`
  first and stores a limit it meets with `events::hold_rate_limit`
  (NEX-350). `sync_section` stores a search's limit but checks none:
  the session's schedule and `agent::sync_all_with` check before it.
  A read the user starts checks `events::not_held` inside its own
  future, never in the loop (NEX-371). Do not store a limit that such a
  check found: each store rounds its end up by as much as 1 s. A
  read that the cache can answer checks only before it asks the host
  (`xray::commit_diff`, `since`, `version_diff`, `colour_files`,
  `context_text`; #659), so stored data shows while a limit holds. The
  CLI's reads of one PR or path check at their start
  (`agent::fetch_pr_status`, `read_xray`, `read_xray_path`,
  `read_failures`, `sync_compare`), never `fetch_pr`: writes use it.
  A new
  read of these kinds needs a test like `asks_nothing`.

- `xray compare` (NEX-345): `xray::pair` is the one rule that turns
  `vN` or an oid into two heads, older first; the CLI, the MCP tool and
  the TUI's `:xray compare` all use it. A version number is a place in
  the stored versions, not a fact of GitHub's: every record prints both
  heads. `agent::sync_compare` reads a compare only when it is not
  stored (two commits never change), so a second `--sync` reads the PR
  again but not the compare or its blobs.
- Capture log lines in a test with `Logs::install` (session tests) or
  `search::tests::captured` (GitHub client), never with a bare
  `tracing::subscriber::set_default` or `with_default` (NEX-364).
  tracing keeps one interest per log line for all threads. While only
  one subscriber is registered, the thread that meets a line first
  decides it, and another test's thread has no subscriber: the line is
  then off for the capture too. Both helpers keep a second, quiet
  subscriber registered for the whole run. The capture sees only its
  own thread: a line written in `spawn_blocking` does not reach it.
- A unit test that proves a bound on hostile input counts work or runs
  the success case without a deadline; it never asserts on wall time
  (NEX-366: a 2 s and a 30 s limit failed at load average 55 to 175).
  `codeowners::tests::step` gives `close` a step budget in test builds;
  `interdiff_within(.., None)` diffs with no deadline. A short deadline
  that must pass (1 ms on a slow input) stays: load only makes it surer.
- A check of stored data reads the host by the rule that stored it
  (NEX-368). `doctor --verify` once read only `commit_prs`, but the
  sync links a landing from the merged PR list first: a squash merge
  that GitHub associates with no PR counted as drift. Landed links go
  through `landed::links_since` (or `pr_links` with a merged list).
  The sync links landings all older than a day by a search for their
  time (`links_between`): in a busy repo the list of `links_since`, the
  newest updated first, ends before them, and GitHub then takes 7 s for
  each 24 commits asked for alone.

- Landed health (NEX-316, `landed::health`): the walk reads the whole
  chain in `REACH` per feed read, from `Reach` (every landing in
  reach) and `ChainRuns` (every run on the chain), both shared with
  the rows (NEX-378, below). A rule test proves its rule only if its fixture
  can tell the rule from a near miss: a start that is not known because
  nothing came before passes with or without the cut rule, so the
  fixture puts a stored pass before the commit not reached.
- The landed feed read (NEX-378) took 98 ms (1 day) and 155 ms (30
  days) at p95 on the busy cache, load about 2. Measured per statement
  with temporary timers (release, `an_old_busy_cache_reads_fast`),
  1 day: the branches 42 ms (30 `landed_rows` calls, each reading
  every run of its repo for the red streaks), the rows' red streaks
  27 ms, Health 27 ms (chain 10, runs 14); 30 days added the failed
  count 20 ms, CI times 19 ms, landing events 11 ms. After: 47 ms and
  91 ms. How:
  - One read transaction shares what `landed_rows` reads per repo or
    commit (`RowFacts`: workflow results, rollups, tags, red streaks).
    Never keep it past the transaction.
  - `ChainRuns` reads every run on the chain once, from `main_chain`
    (not from every run: a third of the lookups); the red streaks
    (`results_of`) and Health take it. `workflow_results` stays for
    reads without the window's facts;
    `red_streaks_from_one_read_equal_the_repo_reads` holds the two
    equal, also for a streak that started past `REACH`.
  - `Reach` reads every landing in reach once: Health walks it, and
    each branch's newest rows are picked from it (`LANDED_ORDER`, with
    the row ID last so both paths agree) and read in one `landed_rows`
    call. The `:ci` board keeps one statement per branch.
  - Branch rows get red streaks only on the two rows `ci::branch` and
    a repo's tip read (`Streaks::Branch`).
  - With a limit, `landed_rows` picks its rows from `c`, `e` and `r`
    first and joins the other tables for those rows only.
- The same read again (#704): it grew to 1,730 M instructions for 30 days
  (the Actions times, releases' fixes and placements). Now 1,110 M, and 1 day
  915 to 775 M. The window's Actions times, its counts by hour and the
  releases' commits come from `Reach` and `ChainRuns` too; `OffChain` reads
  the runs of the feed's commits that are not on the chain. How to keep it:
  - A rule of a run works on the rows' `WorkflowRun` and on the lean
    `ChainRun` by one trait (`landed::Ran`): `ci_of`, `CiTiming::of`,
    `failed`. Never copy a rule for speed.
  - In test builds each feed read compares its counts with
    `landed_counts_sql`, and its chain with the chain's own statement, so
    every test with a feed holds them equal;
    `the_one_read_says_what_the_rows_say` compares times, streaks and
    counts with the rows, which are read apart.
  - Wall time means nothing at a load over 10 (the same build gave 87 and
    450 ms): compare instructions (`/usr/bin/time -l`, with and without
    the reads).
  - What is left of 30 days is SQLite: `landing_events_sql` 7 ms, the rows
    and their joins, `red_workflow`'s changes; 17% was `pread` (the page
    cache is 2 MB, #722 point 5: 16 MB showed no clear gain at a load of
    16 to 45).
  - Step 84's partial indexes (failed runs, landing events): a partial
    index works only for a query with its condition word for word.
  - A time bound on the runs would cut nothing: the landed sync prunes
    runs older than `REACH` + 1 day and chain rows below the oldest
    landing in reach. Red streaks need the whole chain anyway.
  - To prove such a change keeps every result, dump the Debug of each
    `landed_feed` and `ci_board` answer (an env var in a temporary
    hook) on `main` and on the branch, run the same tests one thread at
    a time, and compare. `ci_board`'s `branch_synced_at_ms` is a
    `HashMap`: compare it as a map.
- A landed sync knows only the events stored when it runs. A busy repo's
  first events page holds about a day (oven-sh/bun: 300 events), and
  older events come in later syncs. Anything a walk adds to the stored
  chain must also work for a landing mapped after the prune cut the
  chain (NEX-379). Live check: count `landed_commits` in reach with no
  `main_chain` row; it must be 0.
- `check_history` is keyed on the run (`run:<id>`), not on the head: a
  test that stores two details with the same check key for two heads
  keeps only the second head's row. Give each head its own run key
  (NEX-386, `session::tests::origin`).
- `check_history` keeps no event. A workflow that runs for `push` and
  for `pull_request` on one head (a branch of the base repo) has two
  runs of each job there, and the green push run can hide a red
  `pull_request` run. `origin` reads such jobs from the heads' contexts,
  which carry the event (review of #560).

- `:xray path` completion (NEX-393): the bar shows `reading paths`
  until `Update::RepoPaths` names its repo. Every answer path must
  send one, a failed read too (`RepoPaths::failed`) and no open cache
  (`known: false`), or the row stays for good. Two cases send none:
  the cache changed while it read (`CacheReplaced`, or another
  account's cache on screen); both are rare, and a new bar asks again.
  Help in the bar names only what the bar takes: it has no `--sync`.
  GitHub gives every deleted account the login `ghost`: never
  match a PR author with a reviewer by that login (`life::first_reviews`).
- A CHECK on a key inside a JSON column (NEX-384, step 71): a missing
  key gives `json_type(…)` NULL, and a CHECK passes on NULL. Compare
  with `IS 'array'` or `coalesce(json_type(…), '') IN (…)`. A rule added
  with `ADD CONSTRAINT <name>` is undone in tests with `DROP CONSTRAINT
  <name>` (in `UNDO_70` and `UNDO_58`).

- Base drift (NEX-387, `drift.rs`): a merge commit's committer time
  is not when it landed. bors and merge queues make the commit, test
  it for hours, then push it (rust-lang/rust 29a5d06: committed 11:25,
  its PR merged 14:31; the tip 5f4effd: 19:23 and 22:17). Bound "PRs
  since the merge base" by the merge time of the merge base's own PR
  and of the tip's own PR when the store holds them. GitHub's compare
  `behind_by` counts every merged branch's commits (197 against 6
  first-parent commits there). `record_merged_slice` now stores a
  slice for a repo with no path facts (the drift read found the
  default branch) and drops other branches' rows; the daily prune
  keeps the window of a repo with a `pr_base_drift` row.
- A good section sync clears the stored rate-limit wait
  (`record_section_fetch`). A session test that checks the stored wait
  after `r` races the sync `r` starts: meet the limit on an open, which
  starts no sync (review of #580, `a_rate_limit_on_the_drift_read_holds_the_account`).

- Issues (NEX-421): `cache/issues.rs` writes and reads the step-74
  tables; `issues.rs` holds the records, `Tab` and `sync_tab`. A tab's
  `sync_state` scope is `issues:<key>`: `world_hold`, `hold_sections`
  and `hold_events` include it, so a rate limit on a tab or a section
  holds both. `hold_sections(key)` inserts a `section:<key>` row: hold a
  tab with `hold_issue_tab`, never `hold_sections` with a tab key. The
  issue model test (`cache::tests::issue_model`) drives the tab store,
  not `sync_tab`: the claims and holds there would need a model of
  their own. Each new schema step adds empty pages:
  `a_rebuilt_cache_counts_the_pages_it_uses` needs its data to outweigh
  the empty schema four times (step 74 took it from 176 to 661 pages).
- Issue `moved_to` (review of NEX-421): only a transfer with evidence
  sets it (the same node ID, or a detail answer whose `TransferredEvent`
  names the asked row's repo); it is not in `ROW_COLUMNS`, so no row
  write clears it. A transfer changes the node ID (it holds the repo's
  database ID), and GraphQL answers `NOT_FOUND` for the old number.
- A live check of issue tabs: `GIC_LIVE_CACHE_DIR=<scratch> cargo test
  -p gic-github --lib -- --ignored --exact
  issues::tests::live_tab_sync_on_public_repos --nocapture`. Comparing
  with `gh issue view --json closedByPullRequestsReferences`: gh leaves
  closed PRs out (`includeClosedPrs` false), gic asks for them; gh
  prints an app's login as `app/<name>`, GraphQL as `<name>`.
- The issues view (NEX-422): the session's tab schedule is
  `session/issue_tabs.rs` (`Command::IssueTab`, `IssuesLeft`,
  `IssuePreview`); the sync is NEX-421's `issues::sync_tab`. A list read
  of a tab is `Cache::issue_rows` (no bodies; the ship placed). The ship
  places a fix's merge commit as Landed places a landed commit: by its
  `main_chain` number and its landing event's times. The read of the
  fixes (`fixes_at_ms`) is not when gic learned of the commit:
  `first_release` with it answers Unknown after every tab sync.
  The CLI and MCP (NEX-425) read the same `StoredIssue.ship` and
  `issues::fix_of`: never place a fix's release outside
  `Releases::first`. A second path once said `v1.0.0` for a reverted
  fix and for an open issue's merged fix. Every claim there goes
  through `RepoReverts::state` (#662): it checks the chain for commits
  whose message was not read (`main_chain.reverts_known <> 1`, never
  "has no landing": GitHub lists no event for some merges; 2 is also a
  message that names a revert gic cannot read, #726) up to the claim's
  end, and compares each revert's number with the release's place. A
  squash of several reverts (#831, step 97) keeps each target in
  `landed_revert_targets` / `chain_revert_targets`, under a row with
  `reverts_known = 1` and `reverts_oid` NULL: a reader of
  `reverts_oid` reads those tables too (`all_reverts`,
  `several_reverted`, the window's count), or it takes such a commit
  for "reverts nothing". A
  revert above it leaves the change in that release. A not-known landing
  stops
  `ship_placed`'s loop; only a clean `Reverted` lets the next PR decide.
  A sync the user waits for reads through `search_issues_paged` and
  `issues::Showing` (the section's `Early`): each page goes through
  `record_issue_tab_page`, and the walk tells the session (cache path,
  tab). The session sends the tab from the cache on screen, only when
  that cache and tab are on screen (`issue_page_stored`): a walk that
  sent its own rows could send the old account's after a switch (second
  review). An account change drops the running walk (`issues_for`), as
  `warm_pending`, and gives back its claim on the tab's slot
  (`release_issue_claim`; the walk sets `Showing::claimed`), as a quit
  does. A session test that goes A → B → A needs bob's next section
  sync to meet the refused token too, and `r` presses 5 s apart
  (`MANUAL_GAP`); else the switch back waits for the poll. Bob's other
  tabs sync too and take queued `issue_answers`. A background walk the user starts to wait for stores
  its later pages too (`Running::go_first`). The count is the members of
  the last whole read (`tab_sizes`). A session test that counts
  `IssueTab` updates sees a page's before the synced one.
- A struct literal of a type many tests build (`LandedRow`) gets a new
  field from the compiler's errors: `cargo check --tests` names each
  `missing field` with its line; insert there. A text search for the
  literal also hits impls and nested braces.
- A new config key goes into `config.example.toml` too:
  `config::tests::the_example_lists_every_key` serializes a filled
  `Config` (the config types derive `Serialize` in tests only) and
  fails on a key path the example lacks. A new field of `Config` itself
  fails to compile there first.
- `local_repo` (NEX-245) follows gh, then git: only remotes on the
  account's host count (gh's `FilterByHosts`), before `gh-resolved` and
  the name order; the `.git` search stops at another user's `.git` and
  at `GIT_CEILING_DIRECTORIES`. Tests pass the owner check as a closure
  (`from_checkout_owned`): a test cannot make a file of another user.

- The Triage tab (NEX-424, `triage.rs`, `cache/triage.rs`): a repo's
  read is an issue tab with the key `triage:<repo_db_id>`
  (`issues::record_tab_with` stores its facts in the same
  transaction), so pruning, holds and failures follow rule 74. The
  queue is judged when read, never stored. GitHub's timeline events
  have no `authorAssociation`: a person's label, assign, type or
  milestone event counts as a member's unless the person is the
  reporter (template labels show as the reporter's own). A walk of a
  connection must stop when a page adds nothing new: deduplication
  alone made the e2e fake (which repeats its page) loop for ever. Judge
  "nothing new" against the walk's own issues: against both walks, the
  intake walk was never complete and the tab never pruned (review of
  #610). The read has no window (rules 1, 2, 4, 5 have none); a read cut
  at `REPO_LIMIT` prunes only the rows it covers (`prune_covered`).
- Triage writes go through `issue_writes` (`send_steps`,
  `plan_triage`): never a second send loop. A decision of which
  anything went out leaves the stage, also after a lost answer. A send
  claims each decision first (`Cache::claim_triage`, kind `sending`)
  and gives it back after (`release_triage`); a claim left by a crash
  shows in its own lane and no batch takes it (review of #610).

- The issue view (NEX-423): `Cache::issue_page` reads an issue for the
  view (body and comments parsed as markdown there, its links, the
  parent's row, the deciding fix's landing). Its host read is
  `issue_records::read_issue` then `read_related` (one `RELATED` query,
  only when the row names sub-issues, a parent or blockers); the links
  read never fails the detail read. Journey stages are
  `issue_journey::of`; its triage leaves out the intake label
  (`IssuePage::intake`, found as `triage::Rules::of` finds it, so
  `issue_page` takes the triage config); release is the stored `ship`, never a second
  placement. `first_reply` is not known also when GitHub counts more
  comments than the read holds. The session's poll is
  `session/issue_view.rs`; a test that checks no read starts after a
  leave looks for `IssueRead { reading: true }`, not provider calls:
  `advance` alone does not run the read far enough to call the host.
  `IssueLeft` (by target) stops the reads, `LeftIssue` saves the visit.
  A test sends a round trip after the leave before it moves the paused
  clock: else the poll can start between the two commands.

- `:next`'s YOUR ISSUES (NEX-426) is `next::issues`: `derive` reads the
  PR rows before the snoozes, so a PR in my searches speaks through its
  own row and the two lanes never disagree. Its snoozes share the PR
  snooze file, keyed `issue:…`; `split` wakes them only after both issue
  searches synced whole, and never drops them on a PR sync. A stored
  issue detail holds the newest comments only when
  `issue_details.updated_ms` (the issue's `updatedAt` the read saw) is at
  or after the row's: two host times, never gic's clock. The issue row
  read takes every column `SELECT_ISSUE` lists: a fixed count (40) once
  dropped `moved_to` when step 80 added a column.

- Landed PRs' closing links (#613): the landed sync reads them into
  `landed_pr_closes` (step 81), keyed by repo and PR number: most landed
  PRs have no `pull_requests` row, so `issue_links` cannot hold them.
  `issues::links_read` and `closes_by_pr` read both tables; a
  `landed_pr_closes` row counts only when no stored PR row is newer.
  The due list (`LandedWork::closes_due`) puts released landings first,
  by the stored tags: on a repo's first sync no tag is stored yet, so
  that sync reads the newest PRs.
  Every landed read stops the repo's sync on `stops_all`, never on an
  org denial: closing links name data of other repos, and one SAML-hidden
  issue once threw away the sync's landings and ended the world sync
  (review of #613). A PR the read can never store gets a row or a strike, or it
  stays first in the due list and costs a query each sync.

- dist 0.33's shell and PowerShell installers write a receipt
  (`<config home>/git-console/git-console-receipt.json`) even with
  `install-updater = false`; only `GIT_CONSOLE_DISABLE_UPDATE=1` or
  `GIT_CONSOLE_UNMANAGED_INSTALL` skip it (NEX-432). Both write the same JSON,
  so on Windows it cannot tell them apart. To read what the installers
  do, run `dist build --artifacts=global --tag v0.0.0` (local only)
  and read `target/distrib/git-console-installer.{sh,ps1}`. With the `target`
  link of mbx broken, dist fails ("File exists"): run it in a scratch
  `git archive` copy with one commit. An installer never reads its old
  receipt: it installs to `GIT_CONSOLE_INSTALL_DIR`, `CARGO_DIST_FORCE_INSTALL_DIR`,
  `CARGO_HOME` or `~/.cargo` as set now (review of #615).

- Release heads among Landed's rows are placed by `landed::Heads`
  (#614): the TUI's heads and `gic landed`'s `release` records use it
  over the rows they show. `RepoReleases::fixed` covers every release
  in the facts' reach, which is wider than the rows (`--since last`,
  the row cap): never print a release from `fixed` alone. A record that
  names another repo (an issue in `fixes`) takes that repo's trust too.
  Use `Visibility::host_text(repos)` with every repo the record names
  (#621), and build `meta.trust` from the rows' own labels, never from
  each row's repo alone: `next_meta` once missed the duplicates'
  repos. An issue's own repo takes `record.repo.is_private`; leave it
  out of the names, or a test `Visibility` without it makes it
  `unknown`.
- Moved code (NEX-300, `diff::moves`): the anchor rule, never git's
  `--color-moved` (the spike on the issue: 21% false). `DiffRows::with_rows`
  marks the rows; a diff built from another diff's rows
  (`compare_diff`) gets its own marks, and the old ones go. Compare raw
  text: shown text hides tabs and hidden characters, and a move must
  never hide an edit. A test patch needs true `@@` lengths: a wrong one
  gives a `Row::Note`, and a test of "no move" then proves nothing
  (`counted` in its tests).
- Viewed marks (NEX-297, `viewed.rs`): `Provider::set_viewed` answers per
  file. `viewed::send` reads the head again before each request (a
  question can be open for hours), and `viewed::settle` takes a mark as
  set only when the read after the send shows it; a read that does not
  show it proves nothing. A new write goes into `provider::Guarded`, the session's
  `write_pending` slot, and the two places that clear prepared writes on
  an account change.
- A cut Viewed read of the stored head keeps the marks it did not
  read (#931): `pr_viewed.read_ms` orders the reads, and
  `fetched_at_ms` is the age of the oldest mark. Marks and the file
  list of one read go through `record_pr_viewed_and_files`, one
  transaction. Its `sent` paths (the marks the user just sent) lose a
  stored mark that the read does not give.
- A list answer that lacks a PR's `body` or label list keeps the
  stored ones (#931): `PrRecord::body_known` and `labels_known`. A list
  that is not whole (`labels_whole`, from `labels { totalCount }`)
  replaces the stored labels and stores 0; no list keeps them and
  stores 0 too. A new `PrRecord` or `PrSummary` literal sets these;
  `labels_whole: false` makes `label:` and `-label:` "not known" for a
  label it does not hold.
- `gic demo` (#673, ADR 0038): `demo::Demo::answer` is the demo's
  whole session, and its `match` has no catch-all: a new
  `session::Command` does not compile until you say what the demo does
  with it. Answer what the world (`demo/world.rs`) holds, else the
  command's failure update with `demo::NOT_HELD`, never an empty
  result; a write gets `demo::NO_WRITE`. A world function that takes a
  number or an ID from the front-end returns `Option` or is asked
  through `world::holds` first: the others panic outside the world.
  Every event of the world is `now - ago`, which counts back from the
  start of the run: a poll (every 15 s) moves no event, or the PR view
  calls old reviews `new` (#994: `changes::pr` compares two reads). A
  window over the events counts from `now.ms()`, and a landing can leave
  it. The checks that run are the exception: they have run as long at
  each read, since they never end. A time that says when data
  was read goes through `Time::read` (in the live demo a list row said
  "[not seen 1m]" and the header STALE, because a film's read is a
  minute old). `every_time_of_the_world_moves_with_now` finds a fixed
  time. New world text: no real account, repo or person, and no link to
  GitHub (`demo::DENIED`; the test dumps every answer).
  The world's user has four of the landings (#4798, #1201, #1207,
  #4809): Shipped's census (`world::census`) and Following both read
  them from `pr_view`. `Command::Next` answers with the census too, so
  the demo's Shipped tab has its count before it is opened; the real
  session sends the census only when the tab opens, and says `?` until
  then.

- A scope's people terms (NEX-320) are decided by `Scope::holds_who`.
  Activity and Landed (#757) read each (author, actor, kind) their
  statements can see (`feed_who_sql`, `landed_who_sql`), ask
  `holds_who` once per person, and give SQL the people that pass as a
  JSON list (`people_in`; one parameter, ?10 and ?5). A new statement
  that reads rows the who-read does not see (another window, another
  mark) must widen that read: a person it misses counts as hidden.
  Only search still asks each term in SQL (`read::people_sql`, per
  matched row); the test
  `the_people_decided_once_keep_the_rows_of_the_sql_rule` holds that
  rule equal to the Rust one. `Window::people` carries the scope; the
  CLI leaves it `None`, and looks then read every row. `LANDED_AUTHOR`
  is `LandedRow::author` in SQL: change both together. In `landed_feed` the people narrow the
  rows and their counts (`scope`), never the branches, releases or
  Health. A row they hide stops its repo's mark (`Feed::hid`, in the window):
  the CLI's `--since last` reads the same marks. Whether a saved mark is
  older than the last look is `Feed::held`: no window and no `--type`.
- A scope's label terms (NEX-320, part 4) are decided by
  `Scope::holds_who` too, where `People::label` says that the view's rows
  hold their labels (`Who::labels`). Each `label:` word must hold, as in
  `/`; the words of a people field add up. `labels_whole` is not asked: a
  label that is not in the list matches nothing, so a hide keeps the row
  and a show leaves it out. Tab sizes and tallies (`RowsOf`, `Tally`)
  hold the label names, so a `GROUP BY` there needs `labels_json`. Never
  ask labels in SQL: `lower()` folds ASCII only, and each `json_each` per
  match cost about 30 ms for 10,000 matches. Search reads the label list
  of each match, decides each list once (`read::labels_in`), and gives
  SQL the keys that fail. Before `People::LANDED` or `EVENTS` get
  `label: true`, `people_in` must carry the labels in its key.
- A PR that only a label term keeps out of the scope stays out of
  `alert::Seen` (`alert::held_out`), so it alerts when it comes in. Set
  `Session::scope` only through `set_scope`: it marks what the old scope
  held out as seen, or the next read alerts for all of it.
- What was checked on a head (#672) is `checked::of`, a pure function;
  `get_pr` fills `PrView::checked` in its read transaction, with the
  x-ray's stored commit list and the repo's stored CODEOWNERS
  (`checked_inputs`). `ci_board`'s `get_pr_in` does not. A review's
  commit is `ReviewRecord::commit` (outer `None`: not asked, also every
  review stored before #672; it is a key in the reviews JSON, so no
  schema step). Only `latestReviews` and the opinions ask it. A
  `ReviewRecord` literal needs `commit: None` (46 of them; a script that
  adds a field must skip `-> ReviewRecord {` and `PendingReviewRecord`).
  `get_pr` now reads `pr_commit_lists`, `pr_version_reads` and
  `path_facts`: a test that breaks a table to fail only the x-ray's read
  breaks `pr_base_change_reads`. Every job of a workflow run shares its
  `attempt` (review of #850): "passed after failing" needs an earlier
  failed run of the same check (`checks::same`, a lower run ID) in the
  same read; GitHub's list keeps a re-run's older runs. An approval
  missing from the opinions (`writersOnly`), read whole, has no write
  access. The `checked_on_head` record's optional reviewer keys are left
  out, not `null`: `agent-context`'s 8 KiB budget had no room
  (`agent_context_fits_the_budget_and_names_what_it_left_out`).
  A text merge of `docs/specs/schema.json` can merge clean and still fail
  `the_schema_file_is_current_and_only_grows`: schemars numbers shared
  definitions (`OrUnknown2`), and two branches number them apart. After a
  merge that touched it, write `main`'s file back and record again.
- `:next`'s approval facts (#672 part 2, `approval:old|bot|unknown`)
  are `checked::head_approvals` over the detail `next_inputs` already
  reads: no read more. `derive` fills `NextRow::approvals` for every
  row. It needs the detail read at or after the PR's last update
  (`before_update`): a newer approval can be missing, and `old` would
  then be a false yes. The PR view's block (`checked::of`) asks the same
  of its reviews since #856 (`read_since_update`); a test fixture whose
  detail is meant to be current sets `pr_updated_at_ms` to the PR's
  `updated_at_ms`, else its reviews say `before_update`. A known approval of the
  head answers `old` (no) and a person's answers `bot` (no) even when
  another approval is not known. A row's tags are
  `NextRow::approval_marks`, shared by the TUI and the CLI.
- `config::edit` (#673) is the write path for a change to the user's
  config: through a symlink, under the lock, with the byte-order mark
  and CRLF kept, and the result must load. `gh_dash` builds on it.
  `serde_saphyr::Budget` and `Options` are `non_exhaustive`: set fields
  on `default()`. A budget breach says its kind (`Depth`, `Nodes`,
  `ScalarBytes`, `RecordedAnchorEvents`): the hostile-input test checks
  those words, so a renamed limit fails it. The flow nesting limit
  (`recursion limit exceeded`, at 256) is the parser's own, not the
  budget's.

- A median or percentile that gic shows goes through `stats::Measure`
  (NEX-440, doc 72 section 5): one repo's samples (`Measure::of` refuses
  two repos), nearest rank, each value only from its `Rule`'s count
  (`None` below it: too few), no mean, and with its window, coverage,
  source and the cases not known or left out. `landed::Took` is the
  first number on it (`TOOK_RULE`); the checks view's medians
  (`check_history`, `CheckMedian`) and the time left of running checks
  go through it with `time_left::RULE` (#669); the release rhythm
  beside "not released" with `release_rhythm::RULE` (#669); `timing.rs`
  still has its own rule. The stored list of releases is whole only from
  `tags_complete_from_ms`: since #879 the read goes on past the reach
  until `release_rhythm::read_enough` (6 line starts, or the page cap),
  and the list keeps the releases before the reach. A number over
  releases counts only that part. A release before the reach has
  `base_seq` 0 (it holds no commit that landed in reach: never placed,
  never reset by a chain reset or a walk below the chain). The rhythm's
  line follows one rule per repo (`release_rhythm::by_version`, re-review
  of #979): the semver `major.minor` of the name when every stable name
  in the whole part that does not move is semver (no query); else, for
  every stable release in the whole part, in the reach too,
  `branch_point` (`landed::branch_points`, one query of at most 25 a
  read, kept per commit; `known` only while `tags_complete_from_ms`
  stays). `landed::branch_points` and `release_rhythm::lines` must
  decide `by_version` over the same releases. A place on a chain row
  that the prune removed stays stored for `unreleased`. The read
  stops by `read_enough` with the stored moving names (`moves`), the rule
  of the rows. A failed branch-point query is logged and never fails the
  read: `release_rhythm::of` then says `unplaced`. `CHECK_MEDIANS_SQL` keeps its partial index's condition
  word for word: a new column goes in the select only if the index
  holds it.
- Landed's CI that has not finished has three states (#870): `Running`
  (a newest run is `in_progress`), `Waiting` (none is, one is queued,
  waiting, requested or pending) and `Pending` (not known which: a run
  status gic does not know, or a pending rollup no run explains). Where
  code means "not finished", use `Ci::not_finished()`, never
  `Ci::Running` alone. `Pending` is on neither side of `ci:running` and
  `ci:waiting`.
- #876: `running` and `waiting` come only from a check run's own
  status, in every view. A PR row's are `PrDetailsView::runs`
  (`runs_of_head!` in `cache/read.rs`, the SQL twin of
  `checks::Runs::of`; a cache test compares them for every state). It
  is read only for a pending rollup, from checks of the row's head read
  no earlier than its `ci_at_ms`. Ask `ci::unfinished`, never
  `CiState::Pending` alone, for running or waiting. `checks::Outcome` has `Running`, `Waiting`
  (queued) and `Pending` (a commit status); use `not_finished()` where
  code means "not finished". Landed's pending rollup beside runs that
  wait is `Pending`: other apps' checks have no stored status.
- #881: `watch::State` counts `running`, `queued` and `pending` apart,
  as `gic ci <PR>` does. `not_done` and `--until checks` ask
  `not_finished` (every check that `Outcome::not_finished` calls not
  finished), never `running`: a queued check holds the watch. A PR
  record's `ci_runs` comes from `PrDetailsView::runs` only while `ci`
  is `pending` (`agent::ci_runs`).
- The history file (ADR 0037, `history_file`, `cache::history`) has its
  own thread and reads the cache through its own read-only connection:
  never put its work on the cache's writer or reader. A process writes
  it only after `Cache::keep_history` (the binary's `connect`); a test
  waits for its queue with `HistoryFile::settled`. Check
  `user_version` before any pragma when opening a SQLite file that a
  newer gic may own: `journal_mode = WAL` alone rewrites the header.
  A schema step there is a new entry in `history_file::STEPS`, never a
  change to an old one, and a rule change bumps `history_file::RULE`.
  Dropping a `Cache` never waits for the history thread (it can drop on
  an async worker); a one-shot process calls `history_file::flush` when
  it ends (the binary's `block_on`).
  A number reads the file in `Cache`'s async method, after the cache's
  read (`main_ci_from_history`): all repos of a view through one
  `spawn_blocking`, a read-only connection with no busy wait, and one
  `HISTORY_READ_WAIT` for the whole view. Never from a `read::`
  function: those run on the cache's reader thread. `get_pr` does not
  read the file: only a read that shows the number calls
  `Cache::with_main_ci_history` (the session's PR view sends,
  `pr status`, `agent context`). Walk only the newest span of hours
  read (`reads`), and stop at the first row of another rule: a filter
  by `rule = RULE` or a skip of unread hours takes older rows as the
  newest (review of #936). To test a lock that keeps
  WAL readers out: `PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;`
  and one write. In `cache/tests.rs` a followed PR at `main_ci` has
  ended at the real time (the fixture `T` is fixed): ask `followed` at
  `T`, and place history rows relative to the time asked.
- `workflow_runs` holds only `push` and `merge_group` runs (a schema
  CHECK): a test run of another event fails to store, so a feed's
  `CiTiming` never sees one.
- #904: a prerelease is `landed::is_prerelease` (GitHub's flag, or a
  known word or a PEP 440 letter with a number after the version,
  `landed::pre_part`; never the release GitHub marks Latest,
  `Tag::latest`). The cache stores the flag and the mark verbatim and
  `read::release_tags` adds the name rule, so a test tag such as
  `v1.9.0-rc` is a prerelease: name a stable test tag without such a
  word (`v1.9.0+early`, `v1.9.0-early`). A name rule on every part
  after a dash once made ImageMagick's and tmux's stable releases
  prereleases (review of #924): check a new word against real names. A `LandedRow` places
  its change twice by the same rules: `release` is the first release of
  any kind (Landed keeps `(pre)`), `stable_*()` the first stable one
  (`stable: None` when the repo's list holds no prerelease). The
  standing, the log and Shipped read the stable one. An issue's ship
  has no `LandedRow`: the cache places the fix twice, with all
  releases and with `landed::stable_tags`, and `issues::ship_placement`
  joins them (#927). The PR's journey (#945) joins its row's two
  placements with `LandedRow::ship_placement`; both call
  `landed::any_ships`, the one rule: never join them a second way
  (review of #947 found two answers for one change).
  `first_prerelease()` is the one rule of the stop on the way. A
  `LandedRow` test fixture with a prerelease `release` and `stable:
  None` is a stable placement not read (`Release::Unknown`): give it a
  `Stable`, as the cache does. `Ship::In { prerelease: true }` alone is
  not "on the way": ask `Ship::on_the_way()`. With `only_prereleases`
  (the repo publishes only prereleases, `TagState`) it is the end, as
  `Standing::ended`; with `reverted_by` the revert decides. Every
  reader (filter, JSON, journey, TUI and CLI words) goes by these.
  A PR's standing there is `Stage::Released`, with the prerelease as
  `release` and in `prerelease` with `only` (#949): ask
  `Standing::pre_release()` for the (pre) mark. `Stage::Prereleased`
  is always on the way, never an end.
  Landed's record (`ship_prerelease`) and the history file's
  `prerelease` column ask `LandedRow::ship_prerelease` (#946): `ship`
  stays `released` for a prerelease, and the mark tells it apart.
  `release.prerelease` is only the first release's flag.
- The history file's reader (`kept_first_attempts`) reads a file of any
  step up to this build's as it is (#973): only a write migrates it. So
  its queries (`KEPT_SQL`, `reads`, `meta`) use columns of step 1 only. A
  query that needs a column of a later step asks the file's version first.
- A new schema step that adds a column: every `UNDO_` text in
  `cache/tests.rs` that a test runs first must drop it, first. SQLite's
  `DROP COLUMN` has no `IF EXISTS`, so the texts that only run after
  another (`UNDO_57`, `UNDO_69`, `UNDO_74`, `UNDO_75`) must not.
- The log's pass (`follow_pass`) finds only stored PRs: a followed PR
  that only Landed knows (#897) has a standing and no events. Test the
  log with a stored PR (`merged_prs`) and chosen follows.
- An alert of the log is judged once (#670, `alert::of_log`). So a
  standing must say the whole truth at the first read of a fact: a red
  commit at main's tip has `RedWorkflow::still_red` false (no newer run
  says it again). Ask `LandedRow::turned_main_red` whether main is red
  since a commit. `last_green` is some older green run, not "the landing
  before was green": a run between them can run, be cancelled or not
  exist. `green_before` is that proof (`RowFacts::main_before`).
- `send_red_mains(true)` must be followed by `send_followed`: the red
  branches wait in `red_waits` for the pass that one starts. `log_due`
  marks that pass: it alone takes the log's news, and however it ends, or
  cannot run, it sends `LogTold`, which lets the branches go.
- A quiet repo's landed sync (no landing to map, nothing active in
  reach) reads `Provider::default_tip` when `landed_sync.tip_read_ms`
  is NULL or a day old (`landed::TIP_REFRESH`; #908, rule 105). The session tests' `Fake` answers `Ok(None)`
  when no answer is queued (an empty repo: nothing stored), so a test of
  a quiet repo stores no branch unless it queues one in `default_tips`.
- Auto-merge has two stores (#928): the row (`PrDetailsView::auto_merge`,
  written by the list and the detail with the other details) and the
  detail's `MergeFacts::auto_merge` (a detail stored before step 106).
  Read it only through `merge::auto_merge`: the newer read decides. A
  test that wants an on past `DETAIL_OLD_MS` sets the row's too.
- The world sync ends with a detail read of followed open PRs that no
  list read saw within the hour (`section_members.last_seen_ms`;
  `events::follow_details`, claimed by
  `Cache::claim_follow_details`), and of listed ones whose row says
  auto-merge is on for its head with no detail of that head under an
  hour old (#948). A world sync test with such a PR sees
  `pr_detail` calls on the fake, and they take its queued details.
- `:next`'s standings (#883, `NextRow::standing`) come only from
  `Cache::next_inputs_with_standings`, the session's read; `next_inputs`
  (the syncs, `gic next`) reads none. `next_standings` takes the detail
  that read already holds (`next_details`) and reads no second one:
  an open PR has a standing only with a detail of its head; an ended
  one always, by Following's rule (`ended_detail`, then the landing;
  `next_standings` copies a detail only when `reopened` changes it).
  The landings of all merged rows come from one `pr_landings_in` (one
  statement per kind over `json_each`), never `pr_landing_in` per row:
  at the limit, a landing read per row cost about 90 ms (#962). A fact that
  `standing::of` starts to read must be in both `Words::Standing` and
  `next_details` (also for `Comments::NotRead`), or a `:next` row and
  Following disagree.
  `a_next_row_stands_as_following_says` compares them on open rows with
  auto-merge on from the list, checks and threads, and on merged rows
  with a detail and with only a landing. It has no merge queue entry,
  draft or closed row.
- YOUR ISSUES' standings (#962, `IssueRow::standing`) come from the same
  read: `next_issue_standings` finds each live issue's fix with
  `fix_pr` (Following's rule) and gives the fix `next_standings`, resting
  on the read of the closing PRs (`issue_standing`, #900) as Following.
  Change those rules in the shared functions (`fix_pr`,
  `issue_standing`, `followed::issue_ended`, `followed::has_path`),
  never in one caller. A fix that is a queue row (by its ID) takes its
  row's standing, or none when its row has none: it is never read twice.
  The stored fixes that are no queue row take their details from
  `standing_details`: the detail state alone (`next_states`, one
  statement), with no checks and no threads, where the standing reads
  neither (`standing::reads_checks`: an open PR whose row CI failed or
  with auto-merge on reads them). Only those go through `next_details`
  whole. At the limit, the whole read of 1,000 fixes with 64 checks
  each cost about 56 ms (#962). A new read of checks or threads in
  `standing::of` must make `reads_checks` say yes there: the standing
  tests' `of_view` compares each case with a detail without them. A
  fix that is not stored takes `landed_only`'s
  standing from one `pr_landings_in` for all such fixes
  (`landed_only_of`). `pr_landings_in` equals `pr_landing_in` per PR
  (`many_landings_read_as_each_alone`); `next_reads_the_landings_together`
  counts its runs. `a_next_issue_row_stands_as_its_fix` compares an
  issue with its fix's row and with Following;
  `next_reads_standings_at_its_limit` times the issue lane too.
- A table with a foreign key to a table of `write::HISTORY` loses its
  rows at each repo resync (#987: step 97's revert lists, for good). Put
  it in `HISTORY` (copied, after its parent) or `HISTORY_KEPT`;
  `a_resync_forgets_no_table_under_the_history` checks it. The order
  matters for triggers too: `landed_sync` after `main_chain`, as its
  frontier must be a chain row.
- SQL can be tried without a build (#987): python's `sqlite3` runs every
  step of `schema.rs` (`re.findall(r'r#"\n(.*?)"#,', …)`), then the
  statement under test on rows made by hand.

- `hostile.rs` runs the parsers of host text on random pieces (T6). A new
  parser of host text goes in there. Give work that grows with host text
  a budget the caller holds (`Steps`, `WORD_DIFF_BUDGET`), and test the
  budget, not the time. A panic is half the check: time the input at 1x,
  2x and 4x, since the slow cases (`strip_hidden`, nested quotes) never
  panicked.
- The change log's high-water mark (#670) moves also when a pass stores
  no event: SQLite raises an AUTOINCREMENT sequence for an insert that
  `ON CONFLICT` drops. So two cursors with no news between them can
  differ. Compare what a read after each cursor gives, never the cursors.
- `watch mine` (`session::mine`) reads no slot without `Claim::take`, and
  waits one pace after the last attempt of any process. A new read of the
  loop goes under one of its two claims, and into the count of
  `an_hour_of_twenty_changes_stays_in_its_budget` and ADR 0015.
