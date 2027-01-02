# Notes for agents: crates/gic

The rules are in the root `AGENTS.md`; read it first. These notes hold
for work in `crates/gic`. Add a note here when you learn something about
this part that the next agent needs. Keep it short, factual and
actionable.

## Learned so far
- Event fixtures derive every host time from the supplied `now_ms`.
  A fresh clock read per row made release-delay snapshots drift by 1 ms.
  Test with a past anchor and assert exact event times and release delays.
- Plain Cargo still follows an mbx `target` symlink. If collection removes
  a live test binary, use a scratch `CARGO_TARGET_DIR` outside mbx for
  verification. Keep `scripts/run-gic` unchanged.
- `Events::store_released_with_links` seeds unknown, absent and linked PRs
  for real-binary search contract tests. `pr: null` alone does not prove
  absence; check `pr_known` too.
- When agent detection changes in `cli::output::agent`, update the marker
  list in `scripts/soak` too. Clear markers inside the pane command: an
  existing tmux server can retain them.
- The local mbx Cargo wrapper can move the `target` symlink between
  commands. Use Cargo's JSON `executable` path and copy that binary before
  another Cargo command. A retained target can hold an older binary; check
  its build time and checksum before a live check.
- Keep the MCP source future boxed at its CLI boundary. Native Windows
  debug tests hit a main-thread stack overflow on tool calls when the
  CLI stored the full source future in each command branch. The CLI
  integration tests report child status and stderr for such exits.
- The terminal slow-frame test uses a debug-only budget override. It is
  ignored in release; the release startup and key timing tests still run.
  Any test that needs an `GIC_DEBUG_*` override gets the same
  `cfg_attr(not(debug_assertions), ignore)`: the speed gates job runs
  `terminal.rs` in release (NEX-191).
- A read of an `GIC_DEBUG_*` variable, in any crate, goes under
  `#[cfg(debug_assertions)]`, never `cfg!(debug_assertions)` (#690): a
  release build must not hold the name.
  `every_debug_variable_is_read_only_in_a_debug_build` in `cli.rs`
  reads the sources of every crate.
- A TUI test against a fake GitHub (`gone_head_github` in
  `terminal.rs`, NEX-314) must wait until the session holds its
  provider: the list draws from the cache before the viewer's answer,
  and a key pressed then says "not connected to the host" (5 of 8
  runs). Nothing on screen tells; wait for the fake's second request.
  A fresh cached section syncs nothing at start.
- Terminal tests find a frame's end (`ESC[?2026l`) and the probe
  (`ESC[c`) across reads (`arrived`, NEX-211): a marker split over two
  reads was missed before. A key test waits for the frame that shows
  the key's effect (the selected PR), never for any changed screen: a
  sync's frame passed it. `scripts/soak [minutes]` runs gic in tmux on
  your own account and writes RSS, footprint, CPU, context switches, frames, cache and WAL size
  per minute (numbers only, never the screen). One hour on 2026-10-23
  (release, Apple silicon, live account, public sections): RSS 37 to
  58 MB with no growth, 0.64 CPU s a minute (median), cache 2.7 to
  8.1 MB, WAL at most 1.8 MB. 2,555 frames, p95 2.7 ms; the 23 over
  16 ms all spent it writing to tmux (draw at most 11 ms, write up to
  299 ms). Keys p95 9.3 ms, 51 of 1,498 over 16 ms: most waited for a
  tokio timer under the CPU load of other builds (NEX-221, fixed). top's
  IDLEW is a total since start, not a rate: that soak saw 42 idle
  wakeups in the hour. On a busy Mac it stayed 0 for 40 minutes, so the
  script counts context switches. A settled live list: about 10 context switches per 30 s,
  about 160 per section sync (NEX-221).
  Since #413 the script also runs the CLI on the TUI's cache each
  minute (`gic next`, `gic doctor --full`), runs `gic doctor --full
  --verify` at the end, prints the growth per minute and exits 1 when
  a doctor run failed (report 56). The Mac may have no tmux: `lima
  bash scripts/soak 30 <binary>` runs it in the VM.
  Footprint (not RSS: macOS compresses pages) grows for about 12 minutes
  and then settles near 70 MB, in old builds too: never call a 10-minute
  slope a leak. Compare builds side by side on one machine, with one
  cycle. Delete its scratch folder after the run: it holds private data.
- Faults on one cache (`tests/fault_soak.rs`, #413): the debug binary in
  tmux and as a command against a scripted fake host. A new fault is a
  row of `FAULTS`. The session keeps its backoff in memory and `r` takes
  5 s between two reads (`MANUAL_GAP`), so a round costs about 5 s.
  A tmux pane has only the sandbox's empty PATH: name `/bin/cat` and
  `/bin/sleep`, or the frame count reads an empty file and proves
  nothing. The list holds 1,000 rows: a burst of more hides some.
- A wall-clock gate in the debug check job needs a debug bound
  (`KEY_BUDGET`, NEX-214): a shared runner made five debug starts take
  44 to 231 ms with no change. Prove an order with the log instead of a
  clock: the silent-terminal test checks that `phase="first_frame"`
  comes before the probe's "no answer … in time" line.
- tmux runs its command through `sh`. Quote paths: this repo's path holds a
  space.
- End-to-end tests set `PATH` to an empty directory. A cleared environment
  is not enough: without `PATH` the system searches /bin and /usr/bin and
  finds a real, logged-in `gh` (CI has one in /usr/bin).
- Terminal tests spawn gic with `process_group(0)`: Ctrl-Z stops the whole
  process group, and must never stop the test runner. Tests in
  `crates/gic/tests/terminal.rs` hold one lock, so the timing test never
  shares the CPU. macOS `openpt` has no close-on-exec flag: set it with
  `fcntl_setfd`, or the child keeps its own master, never sees a
  hang-up, and outlives a failed test. `Pty`'s `Drop` kills the child
  (NEX-113).
- A pty that is not the process's controlling terminal behaves differently
  on hang-up than a real window. The Rust pty harness cannot make one
  without `unsafe`; reproduce such cases with `pty.fork()` in a scratch
  python script.
- vt100 keeps a cell that was never written apart from a written space:
  `contents_formatted` can differ with no visible change. Compare text or
  cell attributes (`selected` in `crates/gic/tests/terminal.rs`). tmux
  shows a pane's mouse modes in `#{mouse_standard_flag}` and
  `#{mouse_sgr_flag}`; crossterm parses SGR wheel bytes whether or not gic
  asked for them, so test the modes sent, not only the keys.
- Speed where users are (NEX-93, release build, Apple silicon,
  2026-09-29). `gic doctor` and `<state>/last-run.json` show your own.
  - Warm cache: cached rows in 3 ms, first frame at 5 ms.
  - First run: first frame at about 55 ms; the first (empty) section
    update at about 450 ms, after the new cache exists.
  - First fresh data (a review queue, 5 runs each): median 6.8 s on
    macOS (token from gh), 6.3 s on Linux (Docker on the same Mac,
    `GH_TOKEN`). The search query is most of it (NEX-99). A 705-PR
    section took 134 s (28 pages).
  - Keys during that sync: p95 2.1 ms, max 9.5 ms to the frame.
  - A 3-hour session cycling every view: RSS 20 to 220 MB, no upward
    trend. About 0.45% of frames took over 16 ms, loaded or quiet
    (NEX-116).
- Speed under load (NEX-150, release, Apple silicon, 2026-10-10). Keys
  written at 30 and 60 a second without waiting for frames, on a PTY,
  quiet or during a section sync: median 2 ms, p95 under 4 ms to the
  screen, and every run ended on the right PR. Its filter check was the
  harness's own fault (tmux read Esc and `/` as Alt+`/`; all 12 raw
  samples say `filter_right: false`), so it proved nothing about the
  filter (NEX-211). `a_burst_of_keys_reaches_the_screen_within_budget`
  now checks a 60-a-second burst in every CI run: each key timed to the
  first frame that selects its PR or a later one. A reader that
  drains 80 KB/s coalesces a burst into fewer frames (one 340 ms frame,
  no backlog). Idle: under 0.15 CPU s a minute, 30 MB. (The "3 to 4
  wakeups a minute" read then may have been top's IDLEW total; see the
  soak note above.)
  An hour cycling views in tmux: RSS 37 to 52 MB, no growth.
  Reads waited for the write before them when one thread ran the cache:
  the daily prune held them about 0.5 s at 10,000 PRs. Since NEX-187 a
  reader thread runs them (ADR 0029): under 16 ms behind any write;
  measure with `cache::tests::a_search_waits_behind_cache_work`. A PTY harness
  in Python must not busy-wait its writer: it starves the reader thread
  (GIL), and gic's frames then wait on the PTY write.
- In `terminal.rs`, `row(screen, n)` builds every line above `n` too. A
  timed test that calls it for each line of the screen gets slower as the
  cursor moves down: 3 to 8 ms at p95 with no change in gic. Walk
  `screen.rows` once (`selected_in_the_queue`).
- Slow frames and keys in live runs come from outside gic (NEX-116,
  2026-09-30). Slow frames spend their time writing to the pty (15 to
  31 ms for 4.5 to 9 KB into tmux), never drawing (under 6 ms). Three
  30-minute runs side by side (tmux; a pty whose reader never waits;
  tmux with one write per frame) had no slow frame at all. Their only
  slow keys (73 ms, frame 1.6 ms, steps 0.01 ms) came in two processes
  at the same moment: a machine-wide pause. Before you blame gic for a
  slow key, check `steps_ms` and another process's log. Keep the Mac
  awake in long runs (`caffeinate -i`): idle sleep stops the key cycle
  and compresses memory, so RSS drops.
- Agent mode (NEX-82) refuses the TUI when `CLAUDECODE` or another agent
  variable is set, and tmux passes the session's environment on. A live
  check of the TUI from an agent session starts gic with
  `env -u CLAUDECODE -u CLAUDE_CODE -u AI_AGENT -u CLAUDE_CODE_CHILD_SESSION …`
  (NEX-164 added the last one; a Claude Code subagent sets it). Codex
  live checks also clear the names in `cli/src/output.rs::agent`, such as
  `CODEX_THREAD_ID` and `CODEX_SANDBOX`; each name needs its own `-u`.
  The log says "an agent runs gic with a command" when this was missed.
- `serde_json::Value`'s `v["key"]` on a missing key inserts `null`: a
  golden test that masks fields must use `get_mut`.
- The CLI's `FakeGitHub` (`crates/gic/tests/cli.rs`) tells requests
  apart by their query and variables; a new query with an `id`
  variable is answered as the write context until it gets its own kind.
- In agent mode a CLI `--confirm` needs `GIC_ALLOW_WRITES=1` or
  `[safety] agent_writes` (NEX-230; checked in `main.rs`, so `gic mcp`
  is not affected). An e2e test that sends with an agent variable set
  must set it. The default `tools/list` holds 13,284 of its 13,312
  bytes after NEX-233 (ADR 0028; record types in an output schema
  count too): a new argument must trim text
  elsewhere. A tool's `title` may change, its hints may not.
- `GIC_LOG=gic_github=debug` logs each request's lane and time, not
  which PR it read, and logs it when the answer ends. To prove which PRs
  a prefetch read, read `pr_detail_state.fetched_at_ms` (the start of
  the read) for the public repo, and match it with the log's end times
  (NEX-381).
- A live check moves between public views with `:` only: `q` or `Esc`
  can return to the private PR list. To see a compare's result in the
  x-ray tree, run `:xray pr OWNER/NAME#N` again; the new tree reads the
  stored compares (NEX-346). A tmux pane started with `env … gic` is
  gic itself: `tmux kill-server` on its own socket (`-L`) stops it.
- The preview-latency harness (`tests/preview_latency.rs`) runs the
  real session, so every background sync reads its fake. A REST read
  that no mock matches gets httpmock's 404, and the session logs
  `not found`. Give each REST read the session makes a route (NEX-332:
  `GET /repositories/4242/activity`), and count `not found` lines in
  the log before and after.
- `serde_json::Value`'s `IndexMut` adds a missing key as `null`: a
  golden test that masks `item["key"]` on rows without that key adds a
  field to the snapshot. Use `get_mut` (NEX-403).
- `FakeGitHub` knows tokens (#665): `expiring` maps a token to the
  requests it is still good for (then HTTP 401), `other_account` names
  a token whose viewer is another user, and `bearers` lists each
  request's token. `renewing_gh` is a gh whose second `gh auth token`
  prints another token, for a test of a token that changes while a
  command runs. Use test words, never a real token.
- `FakeGitHub` in `crates/gic/tests/cli.rs` serves issues too (NEX-425):
  astral-sh/uv#22579 from `issue_detail_uv_22579.json` (made private),
  its write context built from it, label, assignee, duplicate and repo
  lookups, the issue mutations (`issue_mutations()`), and a failure at
  a chosen step (`fail_issue_step`). Its request kinds start with
  `issue`; `issue_kind` classifies them before the PR kinds, since the
  issue reads also send `number` and `id`.
  A status of 0 in its answer drops the connection, 1 waits 3 s; with
  `GIC_DEBUG_READ_TIMEOUT_MS` (debug builds) the client's read and
  request timeouts shrink, so a lost write answer takes under a second.
- `gic demo` (#673): `run_demo` in `main.rs` comes before `Dirs`, the
  log and the config, and must stay there. Its tests in `terminal.rs`
  (`demo_home`, `demo_env`, `counting_host`, `files_under`) start it in
  a home with no gic folder, with a token, a host, a release address
  and a proxy that all point at a listener, and compare every file
  before and after. Keep the control test
  (`a_normal_start_in_the_demo_s_home_…`): without it the proof passes
  for a binary that ignores those variables. The whole output of the
  pty is searched for `demo::DENIED`: it found the OSC 8 links to
  github.com, which no screen text shows.
- The agent benchmark (`tests/agent_bench.rs`, `docs/agent-bench.md`)
  writes `gic_core::demo::world` into a real cache from the public world
  functions (`sections`, `pr_view`). Its answers live in
  `scripts/agent_bench_questions.json`; `the_reference_answers_hold`
  fails when a world or CLI change moves one. Change the answer and the
  file's `version` together. A read that needs the host logs
  `code="auth"` there; the checker counts those lines.
- The herdr plugin's script (`integrations/herdr/gic-herdr.sh`) is
  tested in `tests/herdr_plugin.rs` with a stand-in `herdr` and `gic`.
  Its gic fixtures were recorded from the agent benchmark's demo world:
  record them again when `gic next --json` or `pr list --mine --json`
  changes a field it reads (`lane`, `repo`, `head_ref`, `ci`,
  `meta.sources[].synced_at_ms`, `meta.synced_at_ms`). The tests need
  jq and git; without them they skip, except on CI (`CI` set).
- `build.rs` gives `--version` its commit and target (NEX-225) as
  `GIC_BUILD_COMMIT` and `GIC_BUILD_TARGET`. It reruns when the
  checkout's `HEAD` or `logs/HEAD` changes, so the commit is never an
  older one; `version_names_the_commit_and_the_target` compares it with
  `git rev-parse HEAD`. Uncommitted changes are not seen.
- The main stack: a CLI command's future lives on the main thread and
  takes 2 to 3 MiB in a debug build. Windows gives 1 MiB, so each
  command overflowed there (2026-12-28). `build.rs` links 8 MiB for
  Windows; `every_command_fits_in_half_the_main_stack` runs the commands
  under `ulimit -s 4096` on macOS and Linux. When it fails, box the
  future that grew (`Box::pin`), do not raise the limit.
  The TUI runs the same reads on the runtime's workers: they have 8 MiB
  too (`WORKER_STACK`). With a thread's default of 2 MiB, a debug build
  crashed at the first read of a repo (2027-01-02), and no test saw it:
  each fake host answered 404 before the read went deep.
  `the_first_read_of_a_repo_fits_in_a_workers_stack` goes deep.
- `gic completions` (ADR 0040): clap_complete offers hidden flags and
  commands, so `visible` in `main.rs` copies the built grammar without
  them. A new hidden flag or command needs nothing more; the bash check
  in `completions_print_a_script_for_each_shell` proves the copy.

- A soak needs no local build (2026-12-11, 44 GiB free): a workflow on a
  `probe/<topic>` branch builds one Mac binary (`macos-15`, `cargo build
  --release --locked -p git-console`, about 6 minutes, 10x price) and uploads it.
  `scripts/follow_soak.py` then follows public PRs with it (NEX-438).
  When it says `wrong`, look at GitHub first: its first `wrong` was the
  script's own. A nightly on a schedule and a job that may fail are not in
  GitHub's rollup. `GIC_LOG=info,gic_core=debug` gives the time of each
  repo's read.

- Hostile text (#1025): `fixture::hostile` poisons each text column of a
  filled cache. A new read command or view gets a line in
  `no_command_prints_a_hostile_character` (`cli.rs`) or
  `no_view_draws_a_hostile_character` (`terminal.rs`). ratatui drops a
  lone control or zero-width character by itself: to probe the view
  test, let U+200D or a Tag (U+E0041) through `text::clean`, since those
  join the character before them.
- gic starts on the queue (NEX-453). The `Sandbox` of `tests/terminal.rs`
  writes `[ui] start = "prs"`, as most tests there drive the list: set
  more keys with `Sandbox::config`, and take the default start with
  `starts_on_the_queue`.
