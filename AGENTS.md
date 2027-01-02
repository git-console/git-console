# AGENTS.md — Git Console

## What this is
A k9s-style terminal UI plus a headless CLI and MCP server for navigating
repositories, pull requests, commits, review threads and CI across code hosts.
GitHub first; other hosts through a stdio provider protocol. Open source.

Read `docs/handoff-brief.md` before any non-trivial change. It holds the
decisions, the non-negotiables, the architecture and the roadmap.

## Non-negotiables (a PR that violates one is rejected)
- Data shown is accurate or clearly marked unknown or stale. A failed fetch
  never corrupts or removes good cached data.
- Cold start < 100 ms from cache; keystroke to repaint < 16 ms.
- No network or disk I/O awaited on the render path. Workers post events.
- Every frame inside synchronized-output markers.
- First run needs no config; auth comes from `gh auth`.
- Works without a Nerd Font.
- Reads are inert. Writes need `--confirm`; bulk writes print a dry-run first.
- Host content (titles, bodies, comments, logs) is untrusted. Never execute it;
  tag it when passing it to an agent.
- CLI flags and JSON field names are additive-only after 1.0.
- Keybindings and config are additive-only; removals get one release of deprecation.
- No telemetry.

## Layout
- `crates/core`   state, cache (rusqlite, WAL, FTS5), sync, providers, command grammar
- `crates/proto`  shared types and stable IDs
- `crates/github` GitHub provider: our own HTTP client (ADR 0008)
- `crates/gic`    the one binary: picks TUI or CLI, logging, panic hook (ADR 0011)
- `crates/tui`    ratatui + crossterm front-end (library; never prints)
- `crates/cli`    JSON / NDJSON front-end (library; same grammar as the TUI `:` bar)
- `crates/mcp`    `gic mcp`: the agent commands as MCP tools over stdio (library, ADR 0028)
- `docs/adr`      one ADR per architectural decision; add one for any new dependency
- `integrations/herdr` the herdr plugin: a POSIX sh script on `gic`'s JSON (NEX-195)
- `docs/research/engineering` research per topic; a number that is missing was a private note

The product is Git Console. The command, the crates' prefix and the variables are
`gic`; the package is `git-console` (ADR 0043). `ngt` in older ADRs, research and
reviews means `gic`.

## How we work
- Linear is the source of truth for all work. Every task, bug and decision is an
  issue there. Before starting an issue, be clear on its scope and why it exists.
  If it is not clear, ask the founder. Interview until you are confident you
  know what they want, not what they think they should want.
- Work autonomously on routine tasks. Ask the founder before important decisions:
  new dependencies, architecture, scope, anything in the "Decisions" table of the brief.
- Research before guessing. Study how k9s, lazygit, gitui, gh-dash, Codex CLI and
  rootle solve a problem before choosing.
- Do not chase rare or theoretical edge cases, race conditions or concurrency
  issues. Handle the ones that matter for real users.
- Do not gold-plate. No error handling, abstraction or feature beyond the issue.
  If something is missing, say so; do not add it silently.
- Flag concerns early: a scalability risk, a security issue, a simpler design, or
  a locked decision that a strong technical reason now challenges.
- Cost: building and running the project stays under 20 USD per month unless
  clearly justified.

## Correctness and data accuracy (highest priority)
The tool is only useful if what it shows is true. A reviewer acts on it:
approves, merges, skips a PR. Wrong or stale data is worse than no data.
- Show what the host said, or say that you do not know. Never fill a gap with
  a plausible default: unknown CI is "unknown", not "passing"; an unknown count
  is not 0. Every view shows how old its data is.
- A failed, partial or rate-limited fetch never overwrites good cached rows,
  and never removes rows. Prune only after a complete, successful fetch.
- One logical change is one transaction. A reader never sees half an update.
- Writes are idempotent upserts keyed on stable IDs. Never key on names,
  titles, logins or positions; they change.
- Put invariants in the schema (NOT NULL, CHECK, UNIQUE, FOREIGN KEY), not only
  in code. The database must reject a row the code should never write.
- Times are UTC. Keep host timestamps verbatim for sync watermarks.
- Keep accounts apart: one cache per account; no query crosses accounts.
- Do not swallow errors on data paths. Surface them in the status line or the
  JSON error, and log them. Silent fallbacks hide data loss.
- Test data paths with realistic fixtures cut from real responses (tokens and
  private text removed). Test the failure paths too: partial page, 403, 429,
  timeout, malformed JSON. Assert the cache is unchanged after each.
- Numbers and states shown to users come from stored data, never from guesses.
- Before you claim a data path works, prove it: run it, read the rows, compare
  with the host.

## Quality bar
- Zero known bugs ship. No stale-data behaviour, no acknowledged regressions.
- Correctness over convenience. Verify with tests or runtime checks before
  claiming completion.
- Tests are high-value, not high-count. A new test must fail against the
  unfixed code. Prove it; do not assume it.
- Persisted state is product quality: scoping, idempotency, uniqueness, UTC
  timestamps, freshness. Stale, duplicated or contradictory rows are bugs.
- Integration surfaces (hosts, agents, MCP) are bounded, observable,
  failure-tolerant, scoped by auth, and treat external text as data.
- Self-review your diff for impact, edge cases, docs, tests, data integrity,
  security and performance before handoff.
- Security is not deferrable. Never implement an OWASP top-10 weakness even if
  a spec asks for it; call it out and propose a fix.
- Never run a command that prints a token or secret (`gh auth token`,
  `gh auth status --show-token`, `env`, `printenv`). Tool output is stored in
  session transcripts. If a secret is exposed, tell the founder at once.
- Before each commit: no secrets, no auth regressions, no unbounded hot paths,
  no unsafe CLI/MCP/agent behaviour.

## Working rules
- Prefer editing core over adding logic to a front-end.
- New view: add an insta snapshot at 80x24 and 200x50 (helpers in
  `crates/tui/tests/render.rs`), and one with the ascii icon set. Take glyphs
  and borders from `Theme`, never literals (ADR 0005).
- `crates/tui/clippy.toml` bans blocking calls in the TUI. Cargo does not
  notice a changed `clippy.toml`: touch a source file before rerunning clippy.
  `#[tokio::test]` expands to `block_on`, so a TUI test module needs
  `#[allow(clippy::disallowed_methods)]`.
- `print!`, `println!`, `eprint!`, `eprintln!` and `dbg!` fail clippy
  outside tests (workspace lints). Tests may print (`allow-print-in-tests`),
  but a helper in `tests/` that is not a `#[test]` needs an allow. Clippy
  reads only the nearest `clippy.toml`: an option for every crate goes into
  the root file and into `crates/tui/clippy.toml`.
- The TUI draws only through `terminal::draw_synced`, which wraps each frame in
  synchronized output markers. ratatui does not send them.
- New CLI command: golden JSON test, exit codes documented, readable `--help`.
- End-to-end tests run the real binary (`CARGO_BIN_EXE_gic`) with a cleared
  environment and temporary `GIC_*_DIR`s; see `crates/gic/tests/cli.rs`.
  Debug builds panic on purpose when `GIC_DEBUG_PANIC` is set, to test the crash path
  (`1`: a literal message; any other value: a message that quotes it, which
  must stay out of the log),
  and fail with a host error whose message is `GIC_DEBUG_HOST_ERROR`, to test
  that host text stays out of the log. `GIC_DEBUG_FRAME_BUDGET_MS` sets the
  slow-frame budget (0 logs every frame). `GIC_DEBUG_GITHUB_URL`
  (`http://127.0.0.1:<port>/graphql`) sends a debug build's GitHub
  requests to a fake host, with no waits or retries: the `FakeGitHub`
  in `crates/gic/tests/cli.rs` serves writes and failures end to end
  (NEX-174). `GIC_DEBUG_RELEASES_URL` does the same for the update
  check (NEX-191; `release_server` in `crates/gic/tests/terminal.rs`).
  `GIC_DEBUG_READ_AGAIN_MS` sets how often the TUI looks at the cache
  after a failure, or while a wait holds, when the user is here (15 s
  otherwise): `fault_soak` uses 1 s, so it does not wait 15 s for each
  recovery (#939). `watch mine` takes it for each of its waits (#670).
  A backoff after an error still lasts a minute: test a recovery on the
  paused clock (`session/tests/mine.rs`).
- Speed gates (ADR 0014): `crates/gic/tests/terminal.rs` (cold start, smoke,
  tmux), `crates/tui/tests/frame_budget.rs` (optimized builds only:
  `cargo test --profile bench -p gic-tui --test frame_budget`, as the
  speed job; `--release` gives the same times, NEX-359) and
  `crates/tui/benches/frame.rs` (Linux with Valgrind only). A change that needs
  more instructions raises the cap in the bench in the same PR and says why.
  `terminal.rs` also times key to frame (16 ms in release, 50 ms in the
  debug CI run).
  Every view with a large list or text has a frame-budget test at its limit
  (list, filter, bar, diff, activity, landed, PR view). A new view adds one.
  Every gate in `frame_budget.rs` goes through `within_budget` (NEX-402):
  at least `RUNS` (20) runs, the median and one run near the slow end
  under 16 ms, and the slowest run never decides. Under 200 runs the run
  near the end is the second slowest: rank 19 of 20, not a p99 (#934).
  The line it prints counts the runs over the budget. One stalled frame
  on a runner failed a gate on the slowest of 20 runs three times.
  Time a step that happens once (an arrival, a tab) `RUNS` times
  (`timed_arrivals`, `timed_switches`), but only where a second run does
  the same work. Where it does less (a first frame, a first answer, the
  steps of one read), play the steps in `RUNS` fresh views
  (`timed_in_fresh_views`, #660) and gate each step alone: one timing of
  a step, or the max over steps, lets one stalled frame decide.
  The wall-clock cache test is `#[ignore]`d; CI runs it alone:
  `cargo test -p gic-core --lib -- --ignored --exact cache::tests::opening_and_listing_two_thousand_prs_is_fast`.
- Snapshots: `INSTA_UPDATE=always cargo test`, then read every new `.snap` before committing.
- New provider capability: extend the provider protocol, never special-case a host in core.
- Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` before proposing changes.
- Do not add a dependency without an ADR. Approved crates, versions and features
  are listed in ADR 0011 (and 0008, 0014, 0015, 0016, 0018, 0020, 0021, 0022, 0023, 0025, 0027, 0028, 0031, 0039, 0040); add an entry to `[workspace.dependencies]`
  only in the PR that first uses it. cargo-shear fails on unused entries.
  A version names the major only, or the minor for 0.x (`tokio = "1"`,
  `rusqlite = "0.40"`); `Cargo.lock` holds the exact version. A patch
  floor needs a comment with its reason, such as an advisory (ADR 0011).
- Docs are part of the product. When behaviour, contracts, setup or scope change,
  update the canonical doc in the same change. One canonical doc per topic; merge
  or remove duplicates. If implementation supersedes a plan, update the plan or
  mark it historical.
- When you learn something that would help the next agent (a surprise, a bug, a
  missing step, unclear guidance), update this file or the nearest nested
  AGENTS.md. Keep it short, factual and actionable.
- Capture non-critical quality or performance debt as a Linear issue.
- A PR that conflicts with `main` runs no CI at all (`gh pr checks`: "no
  checks reported"). Merge `origin/main` into the branch; never rebase or
  reset onto it. When two sessions work at once, each merge to `main`
  makes the next PR conflict on the top of `CHANGELOG.md`; a local
  `CHANGELOG.md merge=union` line in `.git/info/attributes` keeps both
  sides.
- A stacked PR: after its base PR is squash-merged, `git merge
  origin/main` into the upper PR uses an older merge base and can add
  the base PR's code a second time with no conflict (#938: a second
  `followed_for_status`, then a second match arm; two CI runs failed).
  Check every file the merge touched: `git merge-file -p <upper tip>
  <base PR tip> <origin/main version>` must equal the merged file.

## Notes next to the code
Notes for one part of the repo live next to it. Read the `AGENTS.md` of
each crate you change before you start, and add a new note to the
nearest one.
- `crates/core/AGENTS.md`: cache, SQLite and FTS5, session, grammar,
  filter, text, writes, agent records.
- `crates/github/AGENTS.md`: GitHub API behaviour and the client.
- `crates/tui/AGENTS.md`: terminal, crossterm and ratatui, views, keys,
  the header.
- `crates/gic/AGENTS.md`: the binary, end-to-end and terminal tests,
  agent mode, speed in live runs.
- `crates/cli/AGENTS.md`: CLI flags and output.
- `crates/mcp/AGENTS.md`: `gic mcp`.
- `docs/AGENTS.md`: launch text and the public history.

## Learned so far
- `.claude/` holds agent worktrees and local settings and is git-ignored.
  Check `git status` before committing; never commit a nested repository.
- macOS scans a freshly built binary on its first launch (about 1 s, even for
  `--version`). Time startup only after one warm-up run.
- Never block an async worker (TLS setup, gh, file I/O): it also delays tokio
  timers that are due later (the first-frame wait, the frame limit) and
  worker results. A frame that is due draws without a timer
  (`Events::next`, NEX-221): through `sleep_until` it needed a worker to
  turn the timer driver, and under CPU load keys waited 27 to 139 ms at
  p95. A test that loads the CPU gates the median: its own threads wait
  for the CPU too (`a_key_draws_at_once_under_cpu_load`). Use `spawn_blocking`.
- The config is documented in `docs/specs/config.md`. Update it with every
  config change.
- The key glossary is `docs/specs/keys.md` (NEX-231). Update it with
  every key change. An `r` label says "sync" when it reads from GitHub
  and "read again" when it reads the cache only.
- The threat model is `docs/specs/threat-model.md`. Update it when a change
  adds an asset, a trust boundary, a write, a child process, or a new place
  that host text reaches.
- The CLI contract (output, exit statuses, doctor JSON) is in
  `docs/specs/cli.md`. Update it with every CLI change.
- Test directories must have unique names within a crate: tests run in
  parallel, and two tests on one directory corrupt each other.
- When you break code on purpose to prove a test, restore the saved text.
  Never `git checkout` the file: it also drops your uncommitted fix.
- CI minutes: standard runners are free since the repository is public.
  The queue and the GitHub API budget are not: the rules here still hold.
  Add steps to an existing job; add a job only with a reason.
  Every CI job has `timeout-minutes`: a stalled apt mirror once held the
  speed gates 6 h (NEX-267). A new job or a network step gets one too.
  An apt outage can take all of ubuntu.com, archive.ubuntu.com too
  (2026-11-11, NEX-363): an apt step falls back to a mirror outside
  ubuntu.com, as `speed.yml` does. Test a workflow step in a temporary
  workflow that runs on a push to your branch, before the PR: a probe
  job bills about 2 minutes, a speed run 8 or more.
  A CI run bills about 21 minutes, and the budget is small
  (NEX-357). CI and Audit no longer run on pushes to
  `main`; they run daily there, and skip a commit whose last run passed,
  except on Mondays (job `changed`). Push a PR only when it is ready: each
  push runs CI again, and a cancelled run still bills its minutes.
  Merge `origin/main` into a PR only when it conflicts.
  The check job builds with line tables only
  (`CARGO_PROFILE_DEV_DEBUG`, #939): a test there must not need more
  debug info than a file and line.
  PR runs are light (`GIC_TEST_SCALE=quarter`, founder 2026-12-06,
  #939): the size sweep `no_view_panics_at_any_size_or_under_random_keys`
  draws about a quarter of its sizes (`crates/tui/tests/support/scale.rs`)
  and gic-core's property tests run a quarter of their cases, at least
  32 (`crates/core/src/test_scale.rs`). The daily run on `main`,
  `workflow_dispatch` and a local `cargo test` leave it unset and run
  the whole suite (`gh workflow run CI --ref <branch>` runs it on a
  branch); `GIC_TEST_SCALE=quarter cargo test` runs a PR's light suite.
  A new slow sweep or property test takes its size from these helpers,
  never from a random choice per run, so a failure comes back. A
  failure on the daily run names its size (`{w}x{rows}`) or its smallest
  proptest input: add that case as a plain test in the fix.
  The speed gates run on a PR only with the `speed` label
  (`speed.yml`, founder 2026-11-11). Add it to a PR that changes the
  render path, the cache, sync timing or the bench; run
  `cargo test --profile bench -p gic-tui --test frame_budget` locally anyway.
- `ci.yml` skips changes to docs and markdown only, except `skills/**`,
  `docs/specs/schema.json` and `THIRD-PARTY-NOTICES-SYNTAXES.md`: the
  binary builds the skill in, and tests read the other two (NEX-204,
  ADR 0042). A new file under `docs/` or a new markdown file that a
  build or test reads goes into the filter of its job `changed` too, and
  into `paths` in `speed.yml`. `ci-ok` is the one required check: it
  always reports, also for docs (#718). A `paths` filter on a required
  workflow makes a docs PR wait for ever.
- A test that feeds a fixture's fixed times to code that reads the real
  clock fails one day by itself (3 days, 30 days or 90 days later), and
  no CI run on an old commit shows it. Move the fixture's times with now
  (`shift_times` in `crates/gic/tests/cli.rs`) or pass a fixed now. To
  find such tests, add 120 days in `gic_core::time::now_ms`, run the
  suite, and restore the file from a copy.
- macOS has no `timeout` command. A hung session test ends through its own
  30 s watchdog.
- `INSTA_UPDATE=always` can leave `.snap.new` files from an earlier failing
  run. Delete them before you commit; read every changed `.snap`.
- `cargo test` stops at the first test binary that fails: a golden
  failure in `gic` hid two failing `render` snapshots, and CI found them
  (NEX-261). Run the gate with `--no-fail-fast`.
- A test that passes on the first run proves nothing. Break the code on
  purpose and watch the test fail before you trust it.
- A probe must change behaviour, not break the build: a probe that does
  not compile shows no FAILED line and proves nothing. Grep for `^error`
  too. Check that the probe ran a test: "0 passed; 0 failed" means the
  filter matched nothing.
- Live checks start on the founder's review queue, which holds private
  repos. Do not capture the list screen; filter views to a public repo
  (`:landed --repo cli/cli`) first.
  A config with only public sections is not enough: the built-in
  `:next` searches run on the alerts timer and add the founder's private
  repos to "my world", so activity and landed show them (NEX-87).
- Never start a real browser in a test or live check: set `GH_BROWSER`
  to a script that logs its arguments (NEX-70).
- Another session can switch branches in the main checkout while you
  work: a commit once went straight to `main`. Build each issue in its own
  worktree (`git worktree add .claude/worktrees/<issue> -b <branch>
  origin/main`), check `git branch --show-current` in the commit command,
  and push with `origin <branch>`. After `git worktree add … && cd …`,
  check `pwd` before the first edit: the next command can run in the main
  checkout again, and edits then land there (NEX-76).
- `pkill -f <pattern>` also matches your own shell when its command line
  holds the pattern. Kill by PID. A PID found by the binary's path can
  be the tmux server: its process line is the `new-session` command that
  started it (NEX-367). Kill only the PID whose line is the binary alone. Scripting Terminal.app from a session
  raises macOS automation prompts; ask the founder to check it by hand.
- Wall time on shared CI runners varies by up to about 50% with no code
  change. Gate precision with instruction counts (gungraun); keep
  wall-clock tests as coarse smoke gates (doc 25, NEX-74). The cold start
  gates its median at the 100 ms budget; its p95 over 30 runs is the
  second slowest start, one runner hiccup, so it is a 500 ms stall gate.
- `gic` prints one JSON line when stdout is not a terminal, so `tail -1`
  or `head` prints all of it. In live checks on the founder's account,
  read counts and states with python; never print the output (NEX-64
  printed private titles once).
- Back up probe files under unique names: two files named `next.rs` in
  one scratch folder overwrite each other, and the restore then puts the
  wrong file in place.
  Make the backup folder in the same command, and stop when `cp` fails
  (`|| exit 1`): a `/tmp` folder from earlier in the session was gone
  once, the backup failed, and the probe edits stayed in the code.
- A full disk (ENOSPC) can stop a probe script before its restore,
  and the tool then shows no output: the probe stays in the code and
  compiles (NEX-422, `if false &&`). After a run that hit a full disk,
  grep `git diff` for the probe's text before anything else.
- zsh (the shell here) does not split `$var` into words. A probe script
  that keeps cargo's test filter in a variable needs `${=var}`; else
  cargo reads one bad argument and the probe proves nothing.
- Two checkouts that share one `CARGO_TARGET_DIR` (an exported `main`
  and a worktree) gave the same `gic` binary: cargo found the other
  checkout's build fresh. Build a before/after pair in separate target
  dirs and compare their checksums.
- `scripts/rename/rename.py` changes the product's name in the whole
  checkout (ADR 0043). Keep that mechanical: never hardcode the name's
  length (`"gic ".len()`, not 4) or its sort order against other names in
  a test. A command of 4 letters or more changes the header layout (doc
  29). In Markdown, put a command in backticks: the script reads the name
  outside them as the product. Write "two gic windows", not "two gic".
- macOS and Windows: the tests run only in the `Platforms` workflow
  (daily, or `gh workflow run Platforms --ref <branch>`; 15 to 25 min).
  Read its result: no PR shows it. "The job was not acquired by Runner"
  means that GitHub had no free Mac: run it again. On Windows, `/home/u` is not absolute there (no drive): path tests
  build absolute paths per system. Build shown paths with `Path::join`;
  doctor snapshots replace `MAIN_SEPARATOR` with `/`. Windows cannot
  delete an open file, and a dropped `Cache` closes its file later, on
  its threads: a test rebuilds a cache in place, never deletes it.

## Writing
Use Simplified Technical English. Short sentences, one idea each, active voice,
plain words, no jargon or invented process labels. This applies to commit
messages, Linear issues, code comments and docs. Be thorough on evidence and
requirements, brief on everything else.

Commit messages and PR titles: `type(scope): imperative description`, subject
under 72 characters, a short body that says why. Types: feat, fix, docs,
refactor, test, perf, build, ci, chore. Reference the Linear issue; an
outside author references the GitHub issue, such as `(#775)`.

## Change workflow (ADR 0009)
1. Take a Linear issue. Use Linear's branch name (for example
   `torbenlabs97/nex-12-speed-gate-tests-in-ci`).
2. One PR per issue. Title `feat(tui): add PR list view (NEX-12)`. The body
   starts with `Fixes NEX-12`.
3. Add a line under `## Unreleased` in `CHANGELOG.md` when behaviour changes.
   Put it under the existing heading of its kind, at the top. The headings
   come once each, in this order: Added, Changed, Deprecated, Removed,
   Fixed, Security. Never add a second heading of a kind.
4. CI must be green. Squash merge. Linear moves the issue to Done on merge.
5. No direct pushes to `main`: a ruleset of the public repository refuses
   them, for the maintainer too. A PR body that says `Refs NEX-n` moves
   that issue to "In Progress": move it back if no work started.

### One task, start to end (the flow that worked)
1. **Start clean.** `git status`, `git worktree list`, `git log -1`: another
   session may have edited the tree. Branch from an up-to-date `main`.
2. **Read before building.** The issue, its comments (research and founder
   decisions live there), the `AGENTS.md` of each crate you change, the
   canonical spec, and
   `docs/research/engineering/`. Do not repeat research that is days old;
   research only what the next issue needs. A research subagent in the
   background can run while you fix something else.
3. **Ask early.** Use a question with options for anything visible to users
   (glyphs, keys, layout), new dependencies, scope and schema contracts.
   Record the answer on the issue before you build.
4. **Test first where you can**, then fix. Prove each test: copy the file to
   the scratchpad, break the fix, run the test, copy the file back. Never
   `git checkout` or `git stash` to undo a probe.
5. **Live check** data paths: build release, run `gic` in tmux with scratch
   `GIC_STATE_DIR`, `GIC_CACHE_DIR`, `GIC_CONFIG_DIR` (a config with public
   repos such as `cli/cli` in `[changes] repos`), then read the cache with
   `sqlite3 "file:…/cache.db?mode=ro"` (after gic quit, `mode=ro` once
   failed with "unable to open database file"; `immutable=1` worked,
   NEX-335; `immutable=1` skips the WAL, so after a run that left rows
   in it, it read "malformed" and `mode=ro` worked, NEX-379). Compare
   with `gh api`. For private
   repos print counts and states only, never titles or bodies.
6. **Gate.** `cargo fmt`, touch a source file, `cargo clippy --workspace
   --all-targets --locked -- -D warnings`, `cargo test --workspace
   --locked`; for render changes also the release frame budget. Commit only
   when clippy passes (`cargo clippy … >/dev/null && git commit …`).
7. **Docs in the same PR:** the spec, `CHANGELOG.md`, and a line here when
   you learned something.
8. **PR and CI.** `gh pr create`, then `gh run watch <id> --exit-status`.
   Merge only after `gh pr checks <n>` itself exits 0: never through a
   pipe (`| tail` hides the status), and read the exit line of a
   background watch, not the task's status. A red test job once merged
   that way (NEX-79), and again when a one-line loop guarded only an
   `echo` with the check (NEX-192): write `gh pr checks N && gh pr merge N`.
   `gh pr checks` can exit 0 while the CI run of a new push is still
   queued: it lists only the jobs that exist, such as the finished
   audit. Watch the CI run of the head commit itself (`gh run list
   --branch <b> --workflow CI`, then `gh run watch <id> --exit-status`)
   (NEX-129).
   A failure your change did not cause: prove it (for example, the same
   timing on `main`), rerun, and note it on its issue.
9. **After merge.** A short Linear comment: what changed, how it was proved,
   what was split out. File follow-ups as new issues; never leave them only
   in a PR body.
- To squash a branch into one commit, reset onto the main you merged
  (`git reset --soft $(git merge-base HEAD origin/main)`), never onto
  `origin/main` after a new fetch: that commit then reverts everything
  merged since, and it passes review unless you look (NEX-109). Before
  each commit, check that `git diff --stat origin/main` lists only your
  files.
- CI builds with `--locked`. Update `Cargo.lock` in the same PR as a
  dependency change.
- `THIRD-PARTY-NOTICES.md` is generated (ADR 0042). A PR that changes
  `Cargo.lock` runs `scripts/notices.sh` (cargo-about 0.9.3: `cargo
  install --locked cargo-about@0.9.3 --features cli`) and commits the
  file; the Notices workflow fails otherwise. Edit the palette notices
  in `about.hbs`, never in the file. A two-face update also changes
  `THIRD-PARTY-NOTICES-SYNTAXES.md` (bat's syntaxes and themes):
  `UPDATE_NOTICES=1 cargo test -p gic-core --lib syntax::tests`.
- A Dependabot cargo PR fails the Notices check until someone runs
  `scripts/notices.sh` on its branch and pushes the file. After that
  push, Dependabot stops rebasing the PR: merge it soon, or close it
  and let Dependabot open it again. An automatic fix needs a PAT or an
  App token, which we do not use.
- The toolchain is pinned in `rust-toolchain.toml`. Keep `rust-version` in
  `Cargo.toml` equal to it.
- Every action in `.github/workflows` is pinned by commit SHA. `release.yml`
  is generated: edit `dist-workspace.toml`, then run
  `scripts/dist-generate.sh`, never `dist generate` alone: the script
  changes two steps (its header says why).
  Dependabot bumps the SHAs in `release.yml` itself: put the same SHAs in
  `[dist.github-action-commits]` on its PR, then run
  `scripts/dist-generate.sh --check`.

## Git safety
Never lose committed work. Do not force-push, hard-reset or overwrite shared
history. Integrate with merge or cherry-pick. Every deliverable is committed and
pushed; a change that exists only in a working tree or unmerged branch is at risk.

## Out of scope
Local git operations (use lazygit/gitui), deployment control, AI review quality,
terminal image protocols in v1, any paid tier for the TUI.

## Contribution policy
Disclose AI assistance in the PR description and with a `Co-authored-by:`
trailer for the AI tool (founder decision 2026-10-26, NEX-226).
Every line in a PR must be explainable by its author. PRs not tied to an
accepted issue are closed by default.

## Learned since the notes moved (2026-10-29)

- `scripts/run-gic` uses `cargo run`. Do not force `--target-dir`: it
  disables mbx target recovery after collection. Let Cargo launch its
  chosen artifact; configured output can differ from `target/release`.

- Feed row budgets are part of `events::Filter` and `landed::Filter`:
  a late smaller read must not replace an expanded view. Label retained
  data with its feed's window while a wider read is pending or failed.
  Gate facet opening at `MAX_FEED_LIMIT`, not only the opening budget:
  10,000 Activity rows passed navigation but took 23 ms to open `f`.
  At 5,000, CI took 18.6 ms: count only actual needle byte lengths per
  smart-case mode, and format only picker rows near the selection.

- Let `cargo fmt` finish before editing Rust files. It can overwrite an
  edit made while it was reading and formatting the same file.

- Filter completion and facet pickers must use `filter::writable`: a
  stored value with `|` or `"` changes meaning when put in the filter.

- An invalid list filter keeps input focus after Enter. Otherwise its
  error disappears and typed letters can fire global keys such as quit.

- List filter keys do not need a selected row. Keep them available when
  no row passes. A landed commit can have `failed` names without `red`
  history when it is outside the stored main chain; show those names too.

- List filter pickers use `components/facets::Picker` and core `Facets`.
  Add stored text values through `Fields::facet_texts`. Counts must match
  the term: `pr:` takes a whole number; other text fields use substrings.

- Activity's `pr_size` is the whole PR's size, not a push delta. Show it
  only for a matching stored head or a completed landing that maps the
  event tip to that PR. The cache reads it in the feed transaction.

- A background Activity update must keep the selected event key before
  replacing the feed: the old row indexes refer to the old feed. Newest
  event pages can be stored early, but never advance the ETag, watermark
  or sync age until the whole read succeeds.

- Who acted (NEX-237, live 2026-10-26, public repos): GraphQL gives
  `author { __typename login }` as `Bot` for apps: a Copilot code
  review is login `copilot-pull-request-reviewer`, a Copilot agent's
  PR `copilot-swe-agent`, also `dependabot`, `renovate`,
  `github-actions`, `coderabbitai`. A deleted account is the `User`
  `ghost`, never `null`; a person's account named `...bot` is `User`.
  Copilot's approval is in `latestOpinionatedReviews(writersOnly:
  true)`, and GitHub's `reviewDecision` said `APPROVED` with it alone
  (kyverno/kyverno#18298); a later CodeRabbit (`Bot`) change request
  made it `CHANGES_REQUESTED`. Read kinds only from `__typename`
  (`search::author_kind`); bot counts through `Opinions::bots`, never
  from logins. `ALTER TABLE … ADD COLUMN` with a CHECK that names
  another column: write `x IS NULL OR (…)`, since `NULL AND false` is
  false. A JSON array built by a subquery loses its JSON type: wrap it
  in `json(…)` before `json_set`.

- A snooze fingerprint keeps its old form unless the new fact is there
  (NEX-248: people's counts follow GitHub's decision only after a bot's
  opinion), and `snooze::holds` compares a snooze stored without a part
  without it. Kinds stored before NEX-237 become known at the next
  read: a new part in every fingerprint would wake those snoozes.
  A list column one cell wider moves every list snapshot; the
  `glyphs` and `marks` helpers in `render.rs` read cells by position.

- PR descriptions (NEX-161): the cache read parses the body into
  `PrView::doc` (`gic_core::markdown`, off the UI loop). A test that
  changes `PrView::body` must set `doc` too, or the view shows the old
  text. Hidden text (HTML comments, `<details>`) stays in the doc as
  folds; never drop it.
  A code block with hidden characters (NEX-243) gets a `Kind::Hidden`
  line before it and a count on each `Kind::Code` line. Comments and
  reviews shown line by line take their blocks from `PrView::code`
  (`cache::bodies_code`, built on the cache thread); the PR view builds
  its review and conversation rows every second, and a no-break space
  makes `markdown::hidden_code` parse the whole body. The diff takes
  them too (`DiffView::new`), and `crates/tui/clippy.toml` bans the call
  (#1027). A test that
  changes a comment's body builds `code` again, as with `doc`.

- Line diffs between two blobs (NEX-233): `similar`'s Myers breaks
  ties unlike git's xdiff. `xray::version_diff::unified` moves the runs
  as git's `xdl_change_compact` does (indent heuristic too), but on
  larger edits hunks and counts can still differ from `git diff` (they
  equal `git diff --minimal`; review of #283: 8 of 14 real pairs
  equal, table.rs +365 −283 against +366 −284). Where GitHub has a
  patch (a plain push), show GitHub's patch and counts; never two
  numbers for one file. Syntax colour of two 512 KB files takes about
  3.5 s: send the rows first, the colours after. `record_blobs` stores
  only blobs a stored PR diff names, and `record_version_compare`
  replaces a stored compare only with a newer fetch: a test that stores
  twice must move `fetched_at_ms`.

- GraphQL `object(expression: "<commit oid>:<path>")` answers `null`
  for some paths that exist (git/git `ci`, `t/t3900/ISO8859-1.txt`);
  `"<commit oid>^{tree}:<path>"` finds them. A blob's `text` is lossy
  for other encodings with `isBinary: false`: compare its UTF-8 length
  with `byteSize`. A submodule has no object: look for a `commit` entry
  in its directory.

- A patch of patches (NEX-247, `xray::interdiff`) diffs GitHub's two
  own patches (`compare/{merge_base}...{head}` per version), as lines
  with their mark. Hunk starts compare as `@@` and section, without
  numbers (`git range-diff` drops them too). A context line the base
  changed shows as dropped and new; counts are GitHub's. Never count a
  change from blobs read by path at a merge base: `blobs_at` answers
  Missing also for a shape it does not know, and a rename has no blob at
  the new path there (review of #294). A file both heads hold the same
  can still have a different own change (part of the PR went into the
  new base): list paths from the own lists, not only the tree walk.
  Pair the two lists by rename too (`compare::own_pairs`).

- GitHub's REST compare and commit answers can count a file and send no
  patch (TypeScript 2407979: +6645 −3113): that is no line view, never
  "no change". A rename or a copy with no patch and 0/0 is no count: a
  renamed binary that changed reads the same (yarnpkg/berry 3ad9e35),
  and the answer gives no old blob to tell.

- `e` and `E` in the diff are offered only when it has gaps: a view
  whose hunk rows do not parse as `@@ -a,b +c,d @@` has none.

- `Harness::new` in `render.rs` draws without colour: a `painted`
  snapshot needs `Harness::themed(Theme::new(.., true))`, and a view the
  compare opens can be pushed with `Action::Push` to get one.

- Each worktree builds into its own `target/` (5 to 27 GB with release
  builds). Ten worktrees filled the disk once (2026-11-02): commands
  then fail with `ENOSPC`, and a tool cannot even write its output.
  Delete the `target/` of a worktree whose PR merged (`rm -rf
  <worktree>/target`); keep its source.

- mbx can remove `target/release/gic` minutes after a build (NEX-336):
  a tmux session then exits at once with "no such file". For a live
  check with scratch `GIC_*_DIR`s, copy the binary to the scratchpad
  right after `cargo build --release` and run the copy.
- Two cargo commands share a build only when they select the same
  packages: Cargo unifies dependency features over the selection
  (NEX-359: `-p gic-tui` alone gives `tokio` and `serde` fewer
  features than `-p gic-tui -p git-console`, so every crate on them builds
  again). To test what Cargo
  reuses, run plain cargo (`$HOME/.cargo/bin` first in `PATH`): mbx
  collected a live scratch target directory during such a test.
- The app header's top line names a red default branch of any repo in
  my world, also in a view filtered to a public repo (NEX-336 live
  check). Cut line 1 from every `tmux capture-pane`.

- Linear moves an issue to Done when a PR that names it merges, also
  when only the title names it. NEX-438, the Follow epic, closed 2 s
  after #840 merged (2026-11-28): its title said `(NEX-438)`, and its
  body had `Refs #670` but no `Refs NEX-438`. A PR of an issue that
  takes many PRs puts `Refs NEX-n` in its body (a word that does not
  close). Read the issue's status after each merge.
- Run Cargo checks locally when possible. On the Mac, use
  `~/.local/bin/disk-safe-run` with the managed mbx cache for disk-heavy checks.
  If a check cannot run locally, a builder can push a `probe/<topic>` branch
  with one workflow that runs clippy and the named tests with
  `INSTA_UPDATE=always`, breaks each fix on purpose, and uploads
  `git diff` and the HTML of `shots::shots` as an artifact. Give each
  step its own `timeout-minutes`: a hung test once held a probe for its
  whole 40 minutes. Build workspace-wide (`--workspace`), or the cache of
  `main` does not fit. Delete the branch after.
- `.cargo/config.toml` holds every new crate version back for 7 days
  (ADR 0011). A security fix that cannot wait:
  `CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE=0 cargo update -p <crate>
  --precise <v>`. Dependabot's own cooldown holds only the crates its PR
  names: compare `Cargo.lock` with the PR's text (#1015).
- A new crate with a build script fails `cargo deny` until its name is in
  `[bans.build]` in `deny.toml`. Read its `build.rs` first.
- unicode-width stays at 0.2.2 and tui-input at 0.15.5 until ratatui
  counts halfwidth sound marks as unicode-width 0.2.3 does
  (`.github/dependabot.yml`). A plain `cargo update` moves them: two
  width tests in `gic-tui` then fail.
  `scripts/notices.sh` needs no build of cargo-about: its GitHub release
  has binaries with checksums.
- A yanked crate fails `cargo deny` on every Rust PR and on `main`.
  Check `cargo deny check` first when every PR goes red at once.
- GitHub shows a PR as conflicting when only `CHANGELOG.md` conflicts,
  although git here merges it (union). Do not push a merge while its CI
  runs: that cancels the run. When it is green, merge `main` in, check
  which other files both sides changed, push, and squash with
  `--match-head-commit`.
