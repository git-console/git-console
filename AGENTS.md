# AGENTS.md — next-gen tui (working title)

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
- `crates/ngt`    the one binary: picks TUI or CLI, logging, panic hook (ADR 0011)
- `crates/tui`    ratatui + crossterm front-end (library; never prints)
- `crates/cli`    JSON / NDJSON front-end (library; same grammar as the TUI `:` bar)
- `crates/mcp`    `ngt mcp`: the agent commands as MCP tools over stdio (library, ADR 0028)
- `docs/adr`      one ADR per architectural decision; add one for any new dependency
- `docs/research/engineering` research per topic; a number that is missing was a private note

Crate and binary names carry the placeholder prefix `ngt` until the name is decided.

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
- New popup or menu: it opens on the row it last had chosen (NEX-246).
  Keep a `popup::Memory` in the view that owns it (`Memories` when its
  rows depend on a scope: a PR, a kind of view), `keep` the row's key
  and place at every close (Esc too: `Step::Closed` carries the row)
  and open with `find`. Key by what the row is (a path, a node ID, a
  value), never its place; `find` falls back to the place, clamped.
  Typed text never comes back. A popup whose rows write or copy (the
  `a` thread menu, the reviewer picker, the copy menu, the `c` version
  picker) is safer: it keeps a memory per target (thread, PR), opens
  with `find_key` only and else on its first row (or its documented
  default), never on a row in the gone one's place: after a resolve,
  unresolve sits where resolve was, and `a` Enter `y` undid it in
  review. The copy menu keeps only a real copy (Enter), not Esc. The
  app owns the help's and the copy menu's memory (per kind of view),
  the reviewer picker's (per PR) and the diff file picker's (per PR,
  the newest `PRS_KEPT`, shared with each diff through
  `Component::share_file_picks`); an account switch clears them. Not
  used: `s` opens on the order on screen; completion popups follow the
  typed text; the file tree has no cursor (it marks the file in view).
- New CLI command: golden JSON test, exit codes documented, readable `--help`.
- End-to-end tests run the real binary (`CARGO_BIN_EXE_ngt`) with a cleared
  environment and temporary `NGT_*_DIR`s; see `crates/ngt/tests/cli.rs`.
  Debug builds panic on purpose when `NGT_DEBUG_PANIC` is set, to test the crash path
  (`1`: a literal message; any other value: a message that quotes it, which
  must stay out of the log),
  and fail with a host error whose message is `NGT_DEBUG_HOST_ERROR`, to test
  that host text stays out of the log. `NGT_DEBUG_FRAME_BUDGET_MS` sets the
  slow-frame budget (0 logs every frame). `NGT_DEBUG_GITHUB_URL`
  (`http://127.0.0.1:<port>/graphql`) sends a debug build's GitHub
  requests to a fake host, with no waits or retries: the `FakeGitHub`
  in `crates/ngt/tests/cli.rs` serves writes and failures end to end
  (NEX-174). `NGT_DEBUG_RELEASES_URL` does the same for the update
  check (NEX-191; `release_server` in `crates/ngt/tests/terminal.rs`).
- Speed gates (ADR 0014): `crates/ngt/tests/terminal.rs` (cold start, smoke,
  tmux), `crates/tui/tests/frame_budget.rs` (release only:
  `cargo test --release -p ngt-tui --test frame_budget`) and
  `crates/tui/benches/frame.rs` (Linux with Valgrind only). A change that needs
  more instructions raises the cap in the bench in the same PR and says why.
  `terminal.rs` also times key to frame (16 ms in release, 50 ms in the
  debug CI run).
  Every view with a large list or text has a frame-budget test at its limit
  (list, filter, bar, diff, activity, landed, PR view). A new view adds one.
  The wall-clock cache test is `#[ignore]`d; CI runs it alone:
  `cargo test -p ngt-core --lib -- --ignored --exact cache::tests::opening_and_listing_two_thousand_prs_is_fast`.
- Snapshots: `INSTA_UPDATE=always cargo test`, then read every new `.snap` before committing.
- New provider capability: extend the provider protocol, never special-case a host in core.
- Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` before proposing changes.
- Do not add a dependency without an ADR. Approved crates, versions and features
  are listed in ADR 0011 (and 0008, 0014, 0016, 0018, 0020, 0021, 0022, 0023, 0025, 0027, 0028); add an entry to `[workspace.dependencies]`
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

## Learned so far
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
- MCP dependency logs can contain client text even at INFO/WARN (cancellation
  reasons, metadata and request IDs). Keep `rmcp` logs disabled; log only
  validated static tool names in ngt. Test the real binary at INFO and DEBUG.
- Child stdin can fill a pipe before a timeout loop starts. Send input on
  a worker so the caller can enforce the deadline, kill and reap the child.
- Test both manual and daily pruning when you check that private text
  leaves the file. Both paths must rewrite the FTS indexes in the prune
  transaction. A partial commit list cannot prove that a cached commit
  is gone; compare its length with the host's total before deleting.
- The terminal slow-frame test uses a debug-only budget override. It is
  ignored in release; the release startup and key timing tests still run.
  Any test that needs an `NGT_DEBUG_*` override gets the same
  `cfg_attr(not(debug_assertions), ignore)`: the speed gates job runs
  `terminal.rs` in release (NEX-191).
- Terminal tests find a frame's end (`ESC[?2026l`) and the probe
  (`ESC[c`) across reads (`arrived`, NEX-211): a marker split over two
  reads was missed before. A key test waits for the frame that shows
  the key's effect (the selected PR), never for any changed screen: a
  sync's frame passed it. `scripts/soak [minutes]` runs ngt in tmux on
  your own account and writes RSS, CPU, idle wakeups, cache and WAL size
  per minute (numbers only, never the screen). One hour on 2026-10-23
  (release, Apple silicon, live account, public sections): RSS 37 to
  58 MB with no growth, 0.64 CPU s a minute (median), cache 2.7 to
  8.1 MB, WAL at most 1.8 MB. 2,555 frames, p95 2.7 ms; the 23 over
  16 ms all spent it writing to tmux (draw at most 11 ms, write up to
  299 ms). Keys p95 9.3 ms, 51 of 1,498 over 16 ms: most waited for a
  tokio timer under the CPU load of other builds (NEX-221, fixed). top's
  IDLEW is a total since start, not a rate: that soak saw 42 idle
  wakeups in the hour. The script now prints the difference of two
  samples. A settled live list: about 10 context switches per 30 s,
  about 160 per section sync (NEX-221).
- A wall-clock gate in the debug check job needs a debug bound
  (`KEY_BUDGET`, NEX-214): a shared runner made five debug starts take
  44 to 231 ms with no change. Prove an order with the log instead of a
  clock: the silent-terminal test checks that `phase="first_frame"`
  comes before the probe's "no answer … in time" line.
- Snooze fingerprints use CI at its stored read time, including waiting
  workflows. The host rollup alone can stay green while shown CI changes.
- SQLite gives its `-wal` and `-shm` files the main file's mode. Create the
  DB file 0600 before opening it and the side files follow.
- `libsqlite3-sys` is built with `opt-level = 3` in dev and test
  (`[profile.dev.package.libsqlite3-sys]`), so local timings match release.
- REST Search items carry no repository ID, only `repository_url`. PR rows need
  the repo's numeric ID from GraphQL. The review queue therefore uses one
  GraphQL `search` (ADR 0013): 25 PRs per page, 1 point each, `graphql`
  bucket (NEX-99).
- GraphQL rate limits arrive as HTTP 200 with `errors`; the wait time is in
  the `x-ratelimit-reset` header. Cursor pages are not one snapshot.
- The test server always sends Content-Length; real GitHub answers are gzip,
  so the chunk-counting body cap is the check that matters in production.
  Test it with a raw `std::net` server that sends a chunked answer
  (`failure_paths` in `crates/github/tests/client.rs`). Timeouts and the
  cap are `Pacing` fields, so tests make them small.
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
- Check the real screen with a terminal emulator (pyte in a scratch venv), not
  by searching the byte stream: ratatui redraws only changed cells.
- Unoptimized ratatui is about 13x slower than release. Time frames only
  in release builds.
- tmux runs its command through `sh`. Quote paths: this repo's path holds a
  space.
- `Cache::open` rebuilds a cache whose owner or version does not match,
  in place (NEX-108). A command that fetches nothing uses
  `Cache::open_existing`, which never creates or rebuilds. To only look
  at a cache, use `cache::inspect` (read-only). Never unlink a SQLite file
  another process may have open: it keeps the old file. SQLite's
  `RESET_DATABASE` makes other connections read "malformed" until the
  tables exist again; drop and create in one transaction instead. A read-only WAL
  reader still creates empty `-wal` and `-shm` files; that changes no data.
- The config is documented in `docs/specs/config.md`. Update it with every
  config change.
- The key glossary is `docs/specs/keys.md` (NEX-231). Update it with
  every key change. An `r` label says "sync" when it reads from GitHub
  and "read again" when it reads the cache only.
- The diff's writes (`v`, `c`, the `a` thread menu; NEX-231) build the
  PR view's `Prepare` through `pr_detail::prepare` and `offered`; never
  a second copy. The diff needs the PR's node ID: the PR view passes it
  (`DiffView::with_node_id`); else it comes with the next `Update::Pr`
  (the x-ray's diff waits for it). The head a diff write names is the
  diff's, so a write from an old diff stops in the dialog.
- The threat model is `docs/specs/threat-model.md`. Update it when a change
  adds an asset, a trust boundary, a write, a child process, or a new place
  that host text reaches.
- The CLI contract (output, exit statuses, doctor JSON) is in
  `docs/specs/cli.md`. Update it with every CLI change.
- End-to-end tests set `PATH` to an empty directory. A cleared environment
  is not enough: without `PATH` the system searches /bin and /usr/bin and
  finds a real, logged-in `gh` (CI has one in /usr/bin).
- Session tests run on tokio's paused clock. It jumps to the next timer
  whenever the runtime is idle, also while another thread (the cache)
  works. Core's test build therefore waits for the cache through
  `spawn_blocking`, which holds the clock. Do not sleep in a test while a
  session should be working; wait on its updates.
- The session takes its clock (`session::Clock`). Never call `now_ms()`
  inside the session; tests would mix two clocks.
- Terminal tests spawn ngt with `process_group(0)`: Ctrl-Z stops the whole
  process group, and must never stop the test runner. Tests in
  `crates/ngt/tests/terminal.rs` hold one lock, so the timing test never
  shares the CPU. macOS `openpt` has no close-on-exec flag: set it with
  `fcntl_setfd`, or the child keeps its own master, never sees a
  hang-up, and outlives a failed test. `Pty`'s `Drop` kills the child
  (NEX-113).
- GraphQL cost counts connection requests / 100, not nodes: nested lists are
  cheap. Measure a query with `rateLimit(dryRun: true) { cost }` before
  worrying about it.
- Test directories must have unique names within a crate: tests run in
  parallel, and two tests on one directory corrupt each other.
- GraphQL reports a missing node as HTTP 200 with `errors[].type ==
  "NOT_FOUND"` and `data.node: null`. The client maps it to `not_found`;
  fixtures must use GitHub's real shape, not only `node: null`.
- Clean host text with `ngt_core::text::clean` (control, bidi and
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
- Keys live in one table per view (`Component::keymap`) plus `GLOBAL` in
  `app.rs` (NEX-44). Dispatch, the `?` help and the header hints all read
  these tables; a key outside them is a test failure
  (`keys_work_only_through_the_registry`). Add a key by adding an entry.
- A view gives its breadcrumb part in `Component::crumb` and the command
  that refreshes it after `]` in `Component::reopen` (NEX-43). `Back` keeps
  the popped view for `]`; opening a view or switching account clears it.
- Top-level views (activity, landed, `:next`, `:ci`, search; NEX-158)
  return `Component::view_key` and open through `Action::Top`, never
  `Action::Push`: `App::open_top` replaces the stack above the list, or
  goes back to the same view. Their breadcrumb leaves out the list.
  Every removal from the stack goes through `App::pop_to`, which sends
  each leaving view's `Component::on_leave` (the activity feed saves the
  look there, not when it reads).
- The `:` bar parses with `ngt_core::grammar` and completes from the same
  clap tree (`ngt_core::complete`), so a new subcommand or flag appears in
  completion and help by itself. Run it in `App::run_command`; the CLI gets
  it through `ngt_cli::run` (NEX-42).
- Overlays take keys and pastes in the order they are drawn, top
  first: a write dialog, the help, the bar, then the view (NEX-138).
- Popups that filter a list (help, file picker) use `popup::Filter`;
  a list with a chosen row uses `popup::Choice` (NEX-135). A new popup
  uses them too, so keys, paste, clamp and scroll stay the same.
- The diff view scrolls the rows on screen (`Shown`, NEX-205): the
  layout's rows with thread rows, unfolded thread text, wrapped pieces
  and split pairs (NEX-177) between them. `top` (a `Cell`) is a place in
  it; a rebuild (after `reshow()`, or a new width) moves `top` to the
  same line (`place_of`), because wrapping changes the row count above
  it. Never measure a whole line on the UI loop: ASCII lines are one
  cell per byte, a line that fits at two cells per char takes one row,
  and only long non-ASCII lines are measured, up to `WRAP_ROWS`, at
  build, with byte offsets (`Starts`). A 4 MiB line took 2.5 s before.
  Lines around hunks (NEX-206) are `Item::Ctx` rows from the file's
  text at the head (`diff::FileText`: cleaned and coloured in core).
  Every line row draws through `Drawn`, so a new kind of line fills one
  instead of a second drawing path. A text shows only when each line
  the diff shows of the file matches it (`text_fits`).
- VHS screenshots can show a mix of two frames after a jump (rows of
  the old frame below the new one), while tmux and the frame buffer are
  right. Check positions in tmux; use VHS for colour only.
- Completion under a line input (ghost text, chosen row, popup) is
  `components/completion.rs`; the `:` bar and the `/` filter share it
  (NEX-179). A popup over a view's rows draws in
  `Component::render_over`, which the app calls after `render`. A view
  with `/` keeps the `Update::Values` it gets and passes them to its
  `FilterLine`; the app gives each pushed view the current ones.
- Text inputs use `components/input.rs` (ADR 0018), never tui-input's own
  crossterm key map. A view that captures keys returns `Action::Consumed`, so
  global keys (`q`) never fire while the user types.
- When you break code on purpose to prove a test, restore the saved text.
  Never `git checkout` the file: it also drops your uncommitted fix.
- GitHub's search `issueCount` can exceed the rows it returns. Claim hidden
  rows only when the list stopped at `LIST_LIMIT`.
- Two `spawn_blocking` tasks that read, change and write one file lose
  updates. Await such writes in order (the session's history save does).
- Read-only mode (NEX-82): the binary wraps every provider in
  `provider::Guarded`, which refuses `write` and `rerun_failed`. A new
  write method on `Provider` must be refused there too, and get a test in
  `read_only_refuses_every_write_before_it_is_sent`.
- Writes go prepare, confirm, send once (ADR 0019). Mutations use
  `Client::mutate`, which never retries; never send one through `graphql`.
- crossterm's `EventStream` reader thread holds crossterm's global reader
  lock while it waits. Drop the stream before `EventStream::new()` (the
  editor hand-off in `lib.rs`), or `new()` blocks until the next key.
- pyte has no alternate screen and does not answer cursor-position
  queries. Do not use ratatui's `Terminal::clear` outside the first frame;
  clear through the backend.
- GitHub's REST compare is three-dot only (`a..b` is 404): after a force
  push it diffs from the merge base and shows old changes as new. Compare
  two commits by walking their trees (`github/src/since.rs`).
- Force-pushed commits have no rolling retention (doc 34, 2026-10-24):
  each repo lost them once, at its own date (kubernetes about 2023-11).
  Then `beforeCommit`, `afterCommit` and `PullRequestReview.commit` read
  `null` and REST `commits/{sha}` answers 422: "unknown", never "no
  change". `PULL_REQUEST_COMMIT` sorts by commit date, not push time;
  `pushedDate` is always `null`; a normal push to a fork leaves no
  trace. Inside one push only the newest commit has CI (`null` = not
  run); a superseded commit can stay PENDING for good.
- `timelineItems(itemTypes: …).totalCount` counts every kind, not the
  kinds asked (57 against 2 force pushes on ratatui#1997): the count of
  the kinds asked is `filteredCount` (NEX-233). Versions are built in
  the cache read (`xray::Versions::derive`), never on the UI loop; only
  push facts set a boundary, and a number only goes to a version whose
  commits are known exactly. `event_sync.complete_since_ms` is the
  start of a whole history only since the prune moves it up to the
  90-day limit; before NEX-233 it stayed older than the kept events.
- `blame` and `history` with inline `associatedPullRequests` answer 502
  on vscode; nixpkgs' biggest file answers 502 even without it. `blame`
  has no line range, and a missing path gives `ranges: []` with no
  error. `dependency-graph/compare` answers 200 `[]` for a SHA that does
  not exist. REST compare pages commits (`per_page`, `page`) past 250;
  files come only on page 1. `releases(orderBy: CREATED_AT)` is not
  version order. Every repo has a `copilot` deployment environment.
- A GraphQL field that is `null` differs from one that is missing (not
  asked for). Keep both apart (`Option<Option<T>>`, see `search::present`);
  missing is unknown, never "none".
- ratatui's `Terminal` drop prints to stderr when it cannot show the
  cursor, and `eprintln!` panics when the terminal is gone. Exit through
  `terminal::release`; never print with `eprintln!` in exit or panic paths.
- A pty that is not the process's controlling terminal behaves differently
  on hang-up than a real window. The Rust pty harness cannot make one
  without `unsafe`; reproduce such cases with `pty.fork()` in a scratch
  python script.
- REST calls go through `Client::rest_get` (same token rules, cap and
  retries as GraphQL). Build paths only from checked parts
  (`files::checked_name`, numbers).
- A PR's patches come from REST `pulls/{n}/files` (GraphQL has none);
  research and choices: `docs/research/engineering/18-diff-view-and-highlighting.md`.
- Repository activity: `GET /repositories/{id}/activity` (by database
  ID, survives renames), newest first, `after=` cursor pages; a 304 on
  the ETag costs no rate limit. Use `Client::rest_get_if` for polls.
- Each new schema step must also be undone in
  `a_step_two_cache_upgrades_and_keeps_its_data`.
- Local times come from `jiff` (ADR 0020): the App loads the zone before
  the first frame; views take it at creation. Core and the cache stay UTC.
  Tests use a fixed offset (`TimeZone::fixed`), with an event near
  midnight so a UTC day and a local day differ.
- CI of a commit: read the Actions runs list (`event=push&branch=`,
  `event=merge_group`), not check suites. Issue and comment workflows add
  dozens of suites to a commit (160 on one cli/cli commit), and a
  100-commit query with suites fails with HTTP 502.
- GraphQL `history` cursors hold a space (`<oid> 1`). Send them only as
  query variables.
- Never use SQLite `rowid` as a cursor: it restarts in a rebuilt cache and
  can be reused after a delete. Events have `seq` and the cache has
  `cache_id` (NEX-66).
- SQLite 3.53.0 (we bundle 3.53.2) adds `ALTER TABLE … ADD CONSTRAINT …
  CHECK (…)` and `DROP CONSTRAINT`; the ADD fails if a stored row breaks
  the rule. Use it for new rules; schema step 10 used triggers with
  `RAISE(ABORT, …)` because older SQLite could not (doc 25).
- Randomness and IDs in SQL: `lower(hex(randomblob(16)))` (the `cache_id`).
  Counters that must only grow live in `meta` (`event_seq`).
- A cache from a newer ngt is rebuilt by an older build on purpose: the old
  build cannot write the newer rules. Say so in docs; never "accept" it.
- A list fetch that did not ask for a field keeps the stored value (`CASE
  WHEN known …`, `coalesce`). "Not asked" is not "none".
- Pass the fetch start time into every cache write as a parameter; never
  trust a time the provider echoes back.
- ratatui's `Wrap` and a row count by cell width disagree: words move to
  the next row. Wrap with `text::wrap_line`, render without `Wrap`, and
  draw only the visible rows. Cache the wrapped text per width when it is
  large; the PR view missed the frame budget until it did.
- Glyphs: the unicode set must stay free of East Asian Ambiguous code
  points (`theme.rs` test). Never guess the width from the locale (k9s
  #1091).
- Emoji sequences have no single width: terminals with grapheme
  clustering (Ghostty, WezTerm, iTerm2) draw 👋🏽 in 2 cells, tmux and
  Terminal.app in 4, while ratatui assumes 2. The TUI's `text::clean`
  drops skin tones and emoji variation selectors, so every terminal agrees
  (NEX-67). Test widths per code point, not only in ratatui's buffer.
- The header gives room to the main keys (priority 0 and 1) first, then
  the breadcrumb, then the other keys (NEX-231; `WIDE_HEADER` = 120).
  Views that show their own ref return `shows_its_ref() == true`; a
  narrow header passes the account to views through `Ctx::account`.
  The header leaves out `A`/`L` inside the view they open
  (`App::opens_the_top`); the keys still work.
- Show why a feed is stale: the session keeps `events_problem` and puts it
  into both feeds. A problem that only reaches the log is a silent failure.
- `Error::may_have_applied()` decides "unknown" after a failed write;
  `Error::log_text()` is the only form of an error for the log.
  It prints `Cache` contexts and `Internal` messages whole: give them
  fixed words and numbers (repo ID, PR number), never a repo name, path,
  check key or tag (NEX-238).
- A write GitHub refuses as it is is `Error::HostRefused` (`host_refused`,
  exit 12, NEX-196): a mutation's first GraphQL error of type
  `UNPROCESSABLE` (`decode` with `Asked::Mutation`), or HTTP 422 from
  `mutate` or `rest_post_once`. Reads keep `host`. Every refusal in
  `write_sandbox_answers.json` is `UNPROCESSABLE`; a re-run's 403 stays
  `host` (it can be a missing permission).
- Review threads have one permission per direction (NEX-199): a
  resolved thread says `viewerCanResolve: false` and
  `viewerCanUnresolve: true`. Check a thread write with
  `review::thread_refusal`; the CLI and the TUI's prepare both use it.
- GitHub facts from `:landed` (NEX-50): `associatedPullRequests` is the slow
  field (about 4 s for 50 commits); match merged PRs on `mergeCommit.oid`
  first. Merge-queue runs sit on `gh-readonly-queue/<branch>/…` with the
  commit that lands. A query over several repos with history timed out
  (HTTP 502): one repo per query.
- GitHub notifications need the `repo` or `notifications` scope; fine-grained
  and App tokens cannot read them. Done or saved states are not in the API.
- A private repo on the Free plan answers 403 for branch protection and
  rulesets. Required check names are therefore free to change.
- CI minutes: each job bills by the started minute (budget in ADR 0009).
  Add steps to an existing job; add a job only with a reason.
- `ci.yml` skips changes to docs and markdown only, except `skills/**`
  and `docs/specs/schema.json`: the binary builds the skill in, and a
  test reads the schema (NEX-204). A new file under `docs/` or a new
  markdown file that a build or test reads goes into its `paths` too.
- macOS has no `timeout` command. A hung session test ends through its own
  30 s watchdog.
- `INSTA_UPDATE=always` can leave `.snap.new` files from an earlier failing
  run. Delete them before you commit; read every changed `.snap`.
- A test that passes on the first run proves nothing. Break the code on
  purpose and watch the test fail before you trust it.
- Releases (NEX-65): the activity feed has no tag events; poll the list.
  Compare `tip...tag`, never `tag...tip`: both give the merge base, but
  the second lists every file changed since the tag (835 KB on cli/cli).
  A release page of 50 reaches years back: drop what was published
  before the reach, or each old release costs a compare.
- An agent cursor pages by insertion order (`events.seq`), never by host
  time: a page sorted by time and cut by a limit skips rows, and a late
  event has an old host time. With a cursor, apply no default window.
- A probe must change behaviour, not break the build: a probe that does
  not compile shows no FAILED line and proves nothing. Grep for `^error`
  too. Check that the probe ran a test: "0 passed; 0 failed" means the
  filter matched nothing.
- An overlay that takes keys outside the `Entry` tables (dialogs, help,
  file picker) must name each key in its hints; the render test
  `every_key_an_overlay_takes_is_in_its_hints` presses every key and
  checks. A view with a text input returns `typing() == true`, so the
  header hides the letter keys.
- `pulls/{n}/files` diffs from the merge base, not from `base.sha` (the
  base tip). The old side of a file is the new text with the hunks undone
  (`diff::sides`, NEX-72). Each file's `sha` is its blob at the head; for
  a removed file it is the old blob.
- GraphQL `Blob.text` stops at about 512 KB and sets `isTruncated`.
  `object(oid:)` gives `{}` for a non-blob and `null` for a missing oid.
- Text snapshots do not show colour. Use `painted` (colour letters under
  each row) or `marked` (reverse video) in `crates/tui/tests/render.rs`.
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
- A revert merged with a merge commit names the reverted commit only in
  its merged branch tip, not in the merge's own message (cli/cli#14462).
  The history query asks for both bodies at the same cost.
- SAML SSO and OAuth-app restrictions (NEX-63): GraphQL answers HTTP 200
  with a `null` per blocked node and a FORBIDDEN error each
  (`extensions.saml_failure` for SAML). Only `Client::graphql_partial`
  returns such an answer, with its denials; `graphql` makes it an error.
  Keep host text (the org, the SSO link) out of `Error::Auth` messages:
  `log_text` logs the message; put them in the remediation.
  A search with SSO-hidden rows is never complete, but `read_all` says
  it read every page: an unseen member the token can still read has
  left (NEX-140). Read such members through `graphql_partial`; a hidden
  one is unknown, never gone.
- A `rest_get` path refuses only `.` and `..` segments, so a compare's
  `a...b` passes. Keep building paths from checked parts.
- GraphQL `search(type: ISSUE)` returns 0 rows, with no error, for a
  query with `OR` or parentheses; `ISSUE_ADVANCED` returns them (NEX-76).
- From 2026-10-01 GitHub deletes checks, runs and statuses older than the
  repo's retention (default 90 days). No CI data for an old commit is
  "unknown", never "none" (NEX-75). Deleted history looks like no CI,
  never an error (NEX-95): `statusCheckRollup` and `status` are `null`,
  `checkSuites.totalCount` is 0, REST check-runs, check-suites and
  `actions/runs?head_sha=` give `total_count: 0`, and the combined
  `/status` says `pending` with 0 statuses (ngt does not read it).
  Before the change, GitHub kept CI for about 400 days; older commits
  already answer like this (cli/cli, kubernetes). On 2026-10-01 at
  11:00 UTC no public repo had lost CI younger than that yet. The
  weekly contract stops checking a fixture's CI shapes once its head's
  history is gone: a `null` hides what is below it.
- A repo's CI retention (`/repos/{o}/{r}/actions/permissions/artifact-and-log-retention`)
  answers only for repos you belong to; a public repo you do not belong
  to answers 403 (NEX-75). Any repo, public too, can set 1 to 90 days,
  so an unread setting counts as 1 day (NEX-104). Resolve "no checks" through
  `PrDetailsView::ci(now)` and a landed row through `LandedRow::ci_at(now)`,
  never from the stored field alone.
- ratatui drops control characters (ESC, BEL) from cells, so a TUI
  screen test cannot catch a missing `clean`. Test `clean` itself, and
  test printed CLI output, where escape sequences do reach the terminal.
- gh sends usage telemetry for most commands (not `gh auth`). Run gh with
  `GH_TELEMETRY=0`; check with `GH_TELEMETRY=log` (NEX-77).
- Never call crossterm's `supports_keyboard_enhancement`: it waits 2 s when
  the terminal does not answer. `terminal::send_probe` and `read_probe`
  ask once per run, with a 250 ms limit, while the first frame draws; no
  `EventStream` may exist while `read_probe` reads (NEX-78). What ngt
  sends to a terminal is in `docs/specs/terminals.md`.
- crossterm 0.29 does not read OSC (NEX-61): a late `ESC ] 11;rgb:…
  ESC \` arrives as Alt+`]`, plain keys and Alt+`\` (Ctrl-G after BEL),
  and the `:` opened the bar. `Probe::may_answer_late` (not in tmux
  for a missing colour answer alone, NEX-213) arms
  `Events::guard_late_reply`: a late attributes answer, a cut answer, or
  none at all (GNU screen answers DA1 itself). A read can stop between
  ESC and `]` or `\`: crossterm then sends Esc and a plain key.
  `NGT_DEBUG_PROBE_EXTRA_MS` sets a debug build's read-on time. Never send `CSI ? … n` queries (`996 n`):
  crossterm keeps an answer it does not know and drops every key until a
  `u` or a `c`. The pty harness answers on `CSI c` only; an e2e test
  that needs the background sets `COLORTERM=truecolor` (the sandbox has
  none, so the other tests never ask).
- Size bugs are integer underflows. Debug builds panic on them, release
  builds wrap: run size sweeps in debug. Most of a debug frame is ratatui's
  layout solver (`kasuari`); the dev profile builds ratatui and its caches
  at `opt-level = 1`, which keeps overflow checks. The 0x0 to 120x40 sweep
  still runs one thread per view. Measure a new slow test on CI before
  merging: the runner has fewer cores (the sweep took 111 s there at
  first).
- tmux with `mouse on` (the default from 3.8) swallows the wheel in an
  alternate-screen app that asks for no mouse events. Check it with an
  attached client in a python pty and SGR wheel bytes (`\x1b[<64;10;5M`).
- `pkill -f <pattern>` also matches your own shell when its command line
  holds the pattern. Kill by PID. Scripting Terminal.app from a session
  raises macOS automation prompts; ask the founder to check it by hand.
- Wall time on shared CI runners varies by up to about 50% with no code
  change. Gate precision with instruction counts (gungraun); keep
  wall-clock tests as coarse smoke gates (doc 25, NEX-74). The cold start
  gates its median at the 100 ms budget; its p95 over 30 runs is the
  second slowest start, one runner hiccup, so it is a 500 ms stall gate.
- GitHub's `statusCheckRollup.state` depends on the query: alone it
  counts only the newest run of each check (the merge box's answer);
  next to `contexts` it counts every run, and a replaced cancelled run
  makes it FAILURE. Ask for contexts through an alias (`ci.graphql`).
  Neither form counts workflows that wait for approval (NEX-89). The
  list query already takes 8-10 s on big repos: check suites in it gave
  HTTP 502; read them in a query of their own.
- GitHub stops a query at 10 s with HTTP 502 or 504, and charges extra
  rate-limit points for an hour after each. The client never sends such a
  query again; ask for less (`client::asked_too_much` also covers
  `RESOURCE_LIMITS_EXCEEDED`, which nested connections such as a run count
  per check suite reach: 20 zephyr PRs did). `reviewDecision`
  and `commits(last:1)` are the slow PR fields (NEX-99). macOS `sed` has
  no `0,/re/`: a script that edits a query silently did nothing once.
- Why a PR waits (NEX-79): `mergeStateStatus` never names the blocker,
  is computed lazily (UNKNOWN first, a value seconds later), stays
  UNKNOWN in a merge queue, and is slow in batches (detail query only).
  A non-member can read `baseRef.refUpdateRule` and `baseRef.rules`
  (required checks, approvals); `branchProtectionRule` is null for them.
  Merge-queue positions start at 1 (servo/servo has a live queue).
- Never order fetches by wall clock alone: after a backward clock step
  every new fetch looks older. A stored time more than
  `time::CLOCK_STEP_MS` ahead is from before the step (NEX-91). A new
  column that a write sets must be set in the INSERT too, not only in
  `ON CONFLICT DO UPDATE`: the first sync inserts.
- vt100 keeps a cell that was never written apart from a written space:
  `contents_formatted` can differ with no visible change. Compare text or
  cell attributes (`selected` in `crates/ngt/tests/terminal.rs`). tmux
  shows a pane's mouse modes in `#{mouse_standard_flag}` and
  `#{mouse_sgr_flag}`; crossterm parses SGR wheel bytes whether or not ngt
  asked for them, so test the modes sent, not only the keys.
- SQLite keeps deleted text in free pages, the WAL and FTS segments
  unless told otherwise: `secure_delete`, an FTS5 `optimize` of both
  search indexes after a prune (NEX-32 replaced FTS5 `secure-delete`) and
  a `wal_checkpoint(TRUNCATE)` after the prune (NEX-83). Prove it by
  searching the file bytes. A checkpoint shrinks the WAL only at its next
  reset; `journal_size_limit` alone leaves a big write's WAL in place.
- A view's `update` runs on the UI loop. Work that grows with host data
  (parse, clean, word changes) belongs in the session's blocking worker;
  send the result in an `Arc`, so the view swaps it in without a clone
  (`diff::rows::DiffRows`, NEX-109). The frame-budget tests time the
  arrival too, not only keys on a ready view.
- `nodes(ids:)` with one gone ID answers partial data plus a
  `NOT_FOUND` error per missing path; the client makes the whole batch
  `not_found`. Read such a batch in halves (`github/src/states.rs`).
  On busy repos a walk of hundreds of PRs is rarely stable in either sort
  order: PRs open and close during it (NEX-100).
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
  (`an_old_busy_cache_reads_fast`, ignored; run by hand). A PR opened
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
- Speed where users are (NEX-93, release build, Apple silicon,
  2026-09-29). `ngt doctor` and `<state>/last-run.json` show your own.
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
  (GIL), and ngt's frames then wait on the PTY write.
- Slow frames and keys in live runs come from outside ngt (NEX-116,
  2026-09-30). Slow frames spend their time writing to the pty (15 to
  31 ms for 4.5 to 9 KB into tmux), never drawing (under 6 ms). Three
  30-minute runs side by side (tmux; a pty whose reader never waits;
  tmux with one write per frame) had no slow frame at all. Their only
  slow keys (73 ms, frame 1.6 ms, steps 0.01 ms) came in two processes
  at the same moment: a machine-wide pause. Before you blame ngt for a
  slow key, check `steps_ms` and another process's log. Keep the Mac
  awake in long runs (`caffeinate -i`): idle sleep stops the key cycle
  and compresses memory, so RSS drops.
- A new fixture in `crates/github/tests/fixtures` joins the weekly
  contract (`crates/github/src/contract.rs`): add its query and
  variables to `cases()`, or put it in `SKIPPED` with the reason
  (`every_fixture_is_replayed_or_skipped`, NEX-92). GitHub deletes CI
  history after at most 90 days on public repos, and a `null` hides the
  shape below it: the weekly report asks for a fresh fixture when no
  replay compared check runs, statuses or check suites (`MUST_COVER`,
  NEX-130).
- A job's log (NEX-31): `GET /actions/jobs/{id}/logs` needs the token
  even on a public repo and answers 302 to a signed Azure blob link
  (10 minutes). Read it only through `Client::job_log`: no token, allowed
  hosts, the link never logged. The blob sends no gzip, honours `Range:
  bytes=a-b` (206, `Content-Range: …/total`) but ignores `bytes=-N`. A
  log starts with a BOM; a tail read starts mid-line. A check run's
  `databaseId` is the job ID; the step-log endpoint answers 404.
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
  member seen after the last stored sync reads "checking"
  (`section_rows`); that temporary unknown holds a `:next` snooze
  (`snooze::holds`), or a walk would drop snoozes for good. A sequence test sees a page's `Section` before the
  synced one. A new provider implements `search_prs_paged`;
  `search_prs` calls it.
- `Syncing(true)` comes before the sync's first provider call: the loop
  polls the sync only in its next round. A test that quits at
  `Syncing(true)` may quit before the call: a fake's gate or queued
  answer it set for that call is then left for the next start. Take it
  back after the quit (`quitting_mid_sync_releases_the_claim`).
- A pushed view sends its `reopen()` command at once: a view that asks
  for data on its own must not ask again when it is pushed (the search
  view once sent two queries and dropped the answer to the first).
- A search term goes to FTS5 quoted (`"…"*`); unquoted, `pr-list` and
  `--json` are syntax errors. FTS5 `snippet()` reads each body again: build
  snippets from the row (`search::snippet`).
- Job logs (NEX-31): an expired log answers HTTP 410 with the body
  "Server Error". Real failed jobs often mark only the runner's "Process
  completed with exit code 1."; the cause is the output above it
  (gofmt diffs, cargo's `failures:`). Rust panics read `thread 'x'
  (12921) panicked at`. Fixtures: `crates/core/tests/fixtures/job_log_*`.
- A view built from cached rows (the `:ci` board) reads again through
  `Component::on_section_changed`: after each `Update::Section` and on
  Back to it. Otherwise it shows "not read yet" for a PR the next view
  just read. GitHub search's `status:` filter lags the real rollup (3
  vs 5 failing on cli/cli); compare with `statusCheckRollup` instead.
- The PR list changes only on `Update::Section` (NEX-200). A session
  step that stores a PR read from the host (the open PR's detail, a
  write, a re-run, a merge prepare) sends it through `show_fresh_pr`:
  the PR, then the section as stored. Else the list keeps the old row
  until the next sync. A thread the user chose stays chosen by its ID,
  never by its place: a resolve moves it down the order. Only a choice
  the user made follows its thread (and scrolls); the default choice
  keeps its place, or each 60 s refresh could scroll the view.
- `ngt` prints one JSON line when stdout is not a terminal, so `tail -1`
  or `head` prints all of it. In live checks on the founder's account,
  read counts and states with python; never print the output (NEX-64
  printed private titles once).
- Agent records are types in `crates/core/src/records.rs` (NEX-82, ADR
  0025); `agent.rs` fills them. A new field is a struct field, then
  `UPDATE_SCHEMA=1 cargo test -p ngt-core --lib records` records it in
  `docs/specs/schema.json`. The gate refuses a removed, renamed or
  narrowed field even then. Never enable schemars' `preserve_order`: it
  reorders every record's keys.
- CI logs (NEX-81): about 60 failed public Rust jobs held no rustc
  `error[E…]`; CI fails mostly on tests and lints. The runner ends a
  failing step with "Process completed with exit code N." and then logs
  its own cleanup (about 18 lines of git config): the cause is above
  that line, never after it. Most check-run annotations are the runner's
  own, on `.github`.
- The agent skill (`skills/ngt`) must name only real commands:
  `the_agent_skill_is_valid_and_names_real_commands` walks clap's tree
  for every `ngt …` in its code. `ngt <cmd> --help` is no such check: a
  command with an optional argument (`ci [PR]`) parses a wrong
  subcommand as that argument. `gh skill publish --dry-run` validates
  the spec locally (its only warning: no `license`, NEX-8).
- `ngt skill install` (NEX-164) writes the files of `ngt_core::skill::FILES`,
  built in with `include_str!`. A new file in `skills/ngt` goes there too
  (`the_bundle_holds_every_file_of_the_skill`). Claude Code does not read
  `.agents/skills`; Codex and Copilot share it. An error kind needs a
  `remediation` (`every_error_names_a_next_step`).
- Agent mode (NEX-82) refuses the TUI when `CLAUDECODE` or another agent
  variable is set, and tmux passes the session's environment on. A live
  check of the TUI from an agent session starts ngt with
  `env -u CLAUDECODE -u CLAUDE_CODE -u AI_AGENT -u CLAUDE_CODE_CHILD_SESSION …`
  (NEX-164 added the last one; a Claude Code subagent sets it); the log
  says "an agent runs ngt with a command" when this was missed.
- Native stacks (NEX-39): `PullRequest.stack` and `stackEntry` need no
  preview header; position 1 is next to the base; merged and closed
  layers stay and count in `size`. Adding a PR to a stack does not move
  its `updatedAt`, so stack data goes with the details (fetch-start
  order). Search has no stack qualifier. A layer's own base is the layer
  below; the stack base's rules apply to every layer (NEX-131).
- Terminal links (NEX-84): views report `ctx.link(area, label, page)`;
  `App::render_linked` turns the first place each label shows into one
  OSC 8 cell (`ForcedWidth`, covered cells `Skip`). Snapshots use
  `App::render`, so they never hold escapes; the terminal and the speed
  gates use `render_linked`. Bytes are tested in `ngt/tests/terminal.rs`.
- A view that draws a selected row (`t.selected`) also calls
  `ctx.select_row` there: `[ui] cursor = "selection"` puts the cursor on
  it for screen readers (NEX-85). Add a new view to
  `the_cursor_sits_on_the_selection`. `t.selected` is not the only
  reverse video: the diff's changed words use it too.
- `PullRequest.isReadByViewer` (NEX-119) follows the notification
  thread: `true` also means "no notification" (every open cli/cli PR,
  never opened). Only `false` says something. Reading a PR does not
  move `updatedAt`, and the detail query does not ask for it: it has
  its own fetch-start time (`read_by_viewer_at_ms`). A field that only
  some fetches ask for needs its own time, not the details' one.
- GraphQL refuses a query that defines a fragment it does not use
  (`useAndDefineFragment`). Keep each fragment in its own `.graphql`
  file; `every_query_uses_each_fragment_it_defines` checks the queries.
- GitHub Enterprise Server (3.19 to 3.22) has no native stacks (NEX-193).
  A host refuses a whole query that names a field it does not have, and
  `@include(if:)` does not help: validation runs first. Queries that
  differ by host are in `Queries` (`github/src/lib.rs`), picked once from
  the host: github.com and `*.ghe.com` ask for stacks, any other host is
  GHES and does not. A stack not asked stays unknown; only the merge
  rule may read `MergeContext::no_stacks`. Each week `scheduled.yml`
  validates every document of `github/src/documents.rs` against the
  github.com, GHE.com and supported GHES schemas from github/docs
  (`scripts/check_graphql_schemas.py`). A new query or a built one goes
  into `documents()`, with the hosts it is for, and its call site into
  `SENT` (`every_call_site_sends_a_listed_document`, NEX-197).

- Writes from the CLI bind to their dry run (NEX-45): the dry run prints
  a `plan_id` (`plan.rs`), and `--confirm <plan_id>` sends only when the
  plan is the same now (else exit 11, `plan_stale`). Review writes go
  through `ngt_core::writes::run`; a new write kind or a new field it
  sends must go into `writes::plan_id`.
- A `:` bar command that needs a PR's node ID waits for `Update::Pr`:
  `Found` carries only the summary (`BarWrite` in `app.rs`).
- A cache handle refuses every job after another process rebuilt the
  file (`Error::CacheReplaced`, NEX-125). It compares owner, scopes and
  schema version, not `cache_id`: a resync renews `cache_id` on purpose
  (cursors answer `cursor_gone`), and other handles must go on working.
- A session never rebuilds a cache another ngt just rebuilt: two ngts
  of other versions or token scopes would delete each other's rows in
  turn (NEX-129). The connect closure gets a `cache::Rebuild` policy.
- `Error::stops_all()` (a rate limit or a refused token) is the rule for
  any loop over host requests: stop there, every next request fails too.
- Check a URL's host by parsing it (`reqwest::Url`), never by prefix:
  in `http://localhost:x@evil.example/` the host is `evil.example`
  (`Client::for_local_test`, NEX-174).
- A write reads the PR before it checks the plan, so after `plan_stale`
  the rows are the same but their read times moved. Compare the rows
  without read times there; after a rate limit or a refused token,
  compare them whole (NEX-174).
- Back up probe files under unique names: two files named `next.rs` in
  one scratch folder overwrite each other, and the restore then puts the
  wrong file in place.
  Make the backup folder in the same command, and stop when `cp` fails
  (`|| exit 1`): a `/tmp` folder from earlier in the session was gone
  once, the backup failed, and the probe edits stayed in the code.
- zsh (the shell here) does not split `$var` into words. A probe script
  that keeps cargo's test filter in a variable needs `${=var}`; else
  cargo reads one bad argument and the probe proves nothing.

- Messages and freshness are in the header row (NEX-157, founder
  2026-10-06: every body row stays the view's). Views never draw
  messages: they return them from `take_message` (`status::Message`
  info, success or failure). The app takes it only from the view on
  top; a view below keeps it until it is on top again (NEX-202). It shows
  one in place of the key
  hints, never over the freshness, and drops it at
  the next key or after `MESSAGE_MS` (a failure only at a key). A view
  says how fresh it is in `status()` with `status::Fresh` (synced,
  updating, STALE in warn, red when the last read failed); the app puts
  it at the right end in a room of fixed width (`STATUS_NARROW`;
  wide, by state, never by width: `STATUS_USUAL` for every line that is
  not in `alert`, `STATUS_WIDE` for a failure, NEX-231), so changing
  words never move a key. A new usual line must fit `STATUS_USUAL`
  after "updating · " or "connecting · ". A wide message too long for
  the rest takes the room of a breadcrumb that was placed, until the
  next key. Failure words are `status::SYNC_FAILED` (host)
  and `status::READ_FAILED` (cache); loading text is
  `status::reading`. `warn` (yellow) is for doubt only: running and
  waiting CI and open threads are `Theme::pending`. Keep it short and
  put the age first: the room cuts the end. Why a read failed goes in
  the view, not the header. "Updating" comes from `Update::Reading`,
  `Update::Syncing` or the view's own flag; the list says "connecting"
  while `Reading::connecting` holds (NEX-182). Warn (yellow) is only for
  data that may be incomplete or untrue: "new" is `Theme::new`,
  attention is `Theme::notable`.
- Frame fixtures must vary line length as well as total bytes. One 4 MiB
  ASCII line missed 16 ms while a log of short lines passed; one `✓`
  before it missed again (NEX-146). Never measure a whole line to draw
  part of it: cut it with `text::visible` (any text, any script), then
  `fit`. Ranges a row draws (changed words, colours) are sorted: walk
  them once per line, never once per char.
- Requests the user waits for go in the client's user lane (NEX-154):
  wrap the future in `provider::as_user`. Each lane has one request in
  flight, so a user request never waits for a background one (NEX-169,
  ADR 0008). Background requests go in arrival order, except the next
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
- clap's `mut_subcommand` and `mut_arg` move the changed item to the
  end: the popup's order changed, and a moved positional takes another
  index. Change items in place with `mut_subcommands` and `mut_args`
  (`grammar::bar_command`, NEX-153).
- `:doctor` runs the binary's doctor (`doctor::Runner`) on the blocking
  pool; the runner drives `--online` with `Handle::block_on`, which is
  allowed there. Doctor text is core's `doctor::human`, for the shell
  and the TUI alike.
- An overlay whose keys depend on what the last frame showed (the bar's
  PgDn) must be drawn once in its opener in
  `every_key_an_overlay_takes_is_in_its_hints`, or the key changes
  nothing and the test passes without proving the hint.
- To check Cmd (SUPER) keys live, run ngt in a python pty that answers
  the probe (`CSI ? 0 u` then `CSI ? 62 ; 22 c`), then send kitty
  sequences: `CSI 127 ; 9 u` is Cmd+Backspace. tmux cannot pass them.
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
- `ngt mcp` (NEX-174, ADR 0028): a tool builds the CLI command line
  (`--flag=value`, values after `--`) and runs `ngt_cli::run`; never
  write a second implementation in `crates/mcp`. A new tool or argument
  updates the golden `tools/list` snapshot; its gate refuses removals
  and new required arguments, and `tools/list` stays under 14.5 KB (ADR
  0028; NEX-207 raised it from 12 KB, NEX-236 from 13 KB, each with a
  measured reason).
  rmcp logs whole results at `debug` and client text at `info`: the
  binary turns every `rmcp` target off, and rmcp's own error text (it
  quotes the client's first message) never reaches the log (NEX-210).
  A send's result is never refused for its size: after a send, "too
  large" reads as "nothing happened" and an agent sends again. A `body`
  over `BODY_MAX_BYTES` is refused before anything runs. Test with raw JSON-RPC lines (`mod mcp` in
  `crates/ngt/tests/cli.rs`); the stateless revision needs
  `io.modelcontextprotocol/protocolVersion` and `…/clientCapabilities`
  in each request's `_meta`.
- Merged-PR `title` and `author` cost no point and no time; `additions`,
  `deletions` and `changedFiles` cost no point but 0.1 to 2 s per page
  of 50 (cli/cli, NEX-162). Time a field with real queries, not only a
  `dryRun`.
- The runs list gives only a run's newest attempt. "Passed on retry"
  needs the failed attempt ngt stored before the re-run
  (`workflow_runs.failed_attempt`); never infer it from `run_attempt >
  1` alone (NEX-162).
- A view that reads on both `on_section_changed` and `on_events_changed`
  (the CI board) gets one read on Back: the app drops the same command
  twice. `:next`'s syncs reach other views through `on_next_changed`;
  never route `Update::Next` to `on_section_changed` (`:next` would ask
  again and again).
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
  was stored first, so `ngt sync` keeps the list's facts.
- An answer names its request (NEX-149): `Searched` its query number
  (one counter per App, `App::queries`), `Activity`/`Landed` and their
  failures their filter. A view takes only answers for its own query or
  filter; a late answer for a replaced view with another filter is
  dropped (one with the same filter is the same data, a moment older).
  A new request/answer pair names its request too.
- The `/` grammar is `ngt_core::filter::Query<R>` over a `Fields` kind
  of row (NEX-159): a new list adds an `impl Fields`, never its own
  parser, and shares `components/filter_line.rs`. A row type that
  borrows (`BoardItem<'a>`) keeps `Query<…<'static>>` and `cast`s it.
  `:search` qualifiers are SQL with three-valued logic: an unknown value
  is `NULL`, so `NOT` keeps it out too.
- The header leaves out a global key that the top view runs itself
  (`keys::shadowed` in `global_available`): Esc says "clear filter",
  not "back", while a feed has a filter (NEX-159).
- A claim renewed while a long sync runs goes back to its first end when
  the sync ends (`sync_claim_first`): else the schedule moves with the
  last renewal and the section syncs less often (NEX-149 review).
- Read a PR's review through `review_now()`, never `review()` alone:
  GitHub's `null` decision also comes where a ruleset asks for an
  approval (hol-guard#3537). Say "none" only when the base's rules, read
  whole, ask for no approval (NEX-168). A test that stores a real answer
  and reads it back through core (`:next`, snooze) can live in
  `crates/github` with a scratch `Cache` (`detail::opinion_tests::stored`).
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
- Diff colours (NEX-155): code never takes `syntax::DIFF_COLOURS` (red
  and green mark lines, cyan the hunk header). Core changes the `ansi`
  theme when it loads; a new theme rule passes through `code_colour`.
  Changed lines are marked in their line numbers, not in the code. Word
  likeness ignores spaces: shared indent paired a comment with code.
- Two checkouts that share one `CARGO_TARGET_DIR` (an exported `main`
  and a worktree) gave the same `ngt` binary: cargo found the other
  checkout's build fresh. Build a before/after pair in separate target
  dirs and compare their checksums.
- Size and conflicts (NEX-160): a dry run of 1 point says nothing about
  time. `additions deletions changedFiles` in the search kept 1 point but
  made a 25-PR page about 0.45 s slower (median of 8). Time 8 interleaved
  runs before and after; 4 runs were within noise once.
- GitHub computes `mergeable` when a query asks for it: the next read
  says MERGEABLE or CONFLICTING. Many open nixpkgs PRs say UNKNOWN. To
  record UNKNOWN, list the IDs without `mergeable`, then read them once.
  A stored `mergeable` holds only for its head (`mergeable_head`).
- GitHub's `actions/runs` list (by branch or event) sometimes answers
  from a copy days or weeks old (NEX-152). Seen live on
  microsoft/vscode on 2026-10-04: newest run 2026-08-17, current again
  seconds later. Lists by `head_sha` were reported current. A run's
  stored state never goes back, and a list older than the stored runs
  changes nothing (`write::old_copy`). Old copies cannot be fetched on
  demand: test with a real list cut for an earlier date range.
- Diff positions (NEX-156): the view scrolls a `diff::rows::Layout`
  (generated files folded or open), not `DiffRows::rows`. `top` is a
  place in `layout().rows`; threads and syntax colour stay keyed by the
  row index. The first line is the file's header when the top row is
  inside a file, so a jump to a hunk puts `top` one place before it.
- A view key wins over a `GLOBAL` key: the diff's `[`/`]` are hunks, not
  back and forward. The help leaves out a global entry the top view
  takes (`keys::shadowed`).
- `viewerViewedState` is per viewer and per head: show marks only when
  their `head_oid` is the diff's head. ngt may not set marks to record a
  fixture (read-only): the VIEWED and DISMISSED cases change values of
  a real answer in the test.
- PR descriptions (NEX-161): the cache read parses the body into
  `PrView::doc` (`ngt_core::markdown`, off the UI loop). A test that
  changes `PrView::body` must set `doc` too, or the view shows the old
  text. Hidden text (HTML comments, `<details>`) stays in the doc as
  folds; never drop it.
  A code block with hidden characters (NEX-243) gets a `Kind::Hidden`
  line before it and a count on each `Kind::Code` line. Comments and
  reviews shown line by line take their blocks from `PrView::code`
  (`cache::bodies_code`, built on the cache thread); the PR view builds
  its review and conversation rows every second, and a no-break space
  makes `markdown::hidden_code` parse the whole body. A test that
  changes a comment's body builds `code` again, as with `doc`.
- GitHub hides ("minimizes") comments often: bots minimize their old
  comments (rust-lang/rust, nodejs/node), maintainers mark spam.
  `minimizedReason` comes in either case (`OUTDATED`, `outdated`,
  `spam`): compare without case. A hidden comment keeps its text.
- Activity history (NEX-162, measured 2026-10-05): the `after` cursor
  is base64 of `cursor:v2:` and a time and an event ID, so a stored
  cursor gives the same older page later. `ref=<branch>` gives the same
  events (IDs and fields) as the full list on that ref. 30 days of
  microsoft/vscode: about 107 pages for every ref (60 pages reached 16.9
  days), 17 pages for `main` alone; cli/cli: 3 pages. `time_period=month`
  ends the list at 30 days. ngt reads the full list: the activity feed
  shows every ref. Older events get new insertion numbers, so they count
  as new since my last look when in the window.
- The world sync's claim (`sync_state` scope `events`) is the shared
  schedule. To sync sooner, move this process's own claim
  (`Cache::move_events_claim`, only if it is still the one it wrote);
  setting `events_next_ms` alone meets the held claim and syncs nothing.
  Its rate limit is stored on that row too (`hold_events`), and
  `sync_world_with` sends nothing while it or a section's limit holds
  (`world_hold`, NEX-183).
- File lists (NEX-173): `files(first: 100)` on 50 PRs in `nodes(ids:)`
  costs 1 point. In the section search it cost no time we could measure,
  but the search reads every PR at each sync; a query of its own reads
  only PRs with a new head or base. A list holds for its head and its
  base (a retarget moves the merge base). A cut list never replaces a
  longer one for the same head and base. Areas are stored with the list
  (`areas_json`), so the list reads no files.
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
- `serde_json::Value`'s `v["key"]` on a missing key inserts `null`: a
  golden test that masks fields must use `get_mut`.
- Run programs that ngt waits for through `ngt_core::child::run`: a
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
- `mergeStateStatus` never says DRAFT (deprecated since 2021): a draft
  that no rule blocks reads CLEAN or UNSTABLE (2 and 10 of 16 public
  drafts, 2026-10-08). A merged or closed PR reads UNKNOWN for good:
  never retry "still computing" for a PR that is not open (NEX-180).
- The TUI never loses a command to a full session queue (NEX-145):
  `App::send` keeps what the user did (`Sent::Kept`, sent later in
  order) and marks a lost read, which `App::resend` asks again for the
  view on top. A new user-action `Command` goes into `Sent::of`'s kept
  list; anything else counts as a read. Cache reads use `Cache::read`,
  which skips a job whose caller left; writes use `call`.
- The rename of `ngt` is rehearsed (doc 29): `scripts/rename/rename.py`
  renames the checkout mechanically, and the suite passes after it. Keep
  it so: never hardcode the placeholder's length (`"ngt ".len()`, not 4)
  or its sort order against other names in a test. A name of 4 letters or
  more changes the header layout (doc 29).
- Windows (NEX-165): the tests run only in the `Scheduled` workflow
  (weekly, or `gh workflow run Scheduled --ref <branch>`; about 25 min,
  2x minutes). `/home/u` is not absolute there (no drive): path tests
  build absolute paths per system. Build shown paths with `Path::join`;
  doctor snapshots replace `MAIN_SEPARATOR` with `/`. Windows cannot
  delete an open file, and a dropped `Cache` closes its file later, on
  its threads: a test rebuilds a cache in place, never deletes it.
- On Windows the blocking pool often answers before the runtime turns
  to the test: the session ran several cache steps ahead of a test that
  an update woke (NEX-165). Core's test build yields once after each
  cache job (`Cache::run`), so a test sees each update before the
  session's next step. To reproduce the Windows order on macOS, wait
  for the cache inline (a `std::thread` joined in `Cache::run`) without
  that yield.

- `:xray pr` (NEX-33): a thread's first comment's `originalCommit` can
  name a commit a force push removed (3 of 12 threads on
  ratatui/ratatui#1997). Call it "no longer in the PR" only when the
  commit list is whole and for the PR's head: GitHub lists at most 250
  commits, and a list read before a push lacks the new commit; both are
  "not known" (`beyond_list`, `old_list`). REST `commits/{sha}` pages its files
  with `?page=` (300 a page without `per_page`, at most 3,000); at the
  cap the list may be cut without a `next` link, so a list that reaches
  it is never whole.
- `Stdout` is a `LineWriter` of 1 KB: a 9 KB frame went out in about 9
  writes. `terminal::Out` keeps every byte until a flush and writes it
  in one write (NEX-218). ratatui flushes after its cursor commands,
  inside a frame; `draw_synced` marks the frame open, and `Out` holds
  those flushes until the end marker. A new write to the terminal must
  flush, or it waits for the next frame. Input asks for a frame with
  `Events::request_input_frame` (at once); updates and timers with
  `request_frame` (at most 120 a second).
- A rate limit another process stored reaches the session's own
  `events_hold_ms` only after the world sync looked. Check a stored
  limit of any process with `Cache::world_hold` (the diff fetched
  ahead does, NEX-217). The client's debug log names no path: find a
  request of a live run by the fetch start stored with its rows.
- `--after` and `--limit` are global flags (`Cli` in
  `crates/cli/src/lib.rs`): a command that pages (`pr threads`, `xray
  pr`) reads them in `ngt_cli::run` and refuses the ones it does not
  take. An MCP read that can pass 64 KiB needs a paging argument; the
  refusal names only the tool's own arguments (`too_large_remediation`,
  NEX-228). `xray pr` cursors bind to the head, the last oid printed and the
  detail's read time: positions shift under one head after a retarget.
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
- `serde_json::Value`'s `Display` ignores width and alignment:
  `format!("{:>3}", v["n"])` does not pad. Take the number out first.
- A REST compare's page 2 (`compare/{a}...{b}?per_page=1&page=2`)
  holds `status`, `ahead_by`, `behind_by` and `merge_base_commit` but no
  `files` (only page 1 has them: up to 300 files, 2.7 MB on big repos),
  also when page 2 has no commit. Undocumented: a fixture and the weekly
  contract guard it, and ngt falls back to page 1 (NEX-233). A head that
  is its own merge base is in the base (a merged PR): its base is not
  known. github.com's web compare takes two dots (`compare/a..b`), as
  its own force-push links do. The merge base's tree is in the answer
  (`merge_base_commit.commit.tree.sha`). To tell a new base's files from
  a PR's, walk the four trees (each head and its merge base) together:
  a directory where each head holds its merge base's tree is the base's
  alone and needs no read. On ratatui#1997 that gave the PR's 6 files
  and 42 base paths (19 whole directories) with no path lookups. A
  submodule reads as `null` from `object(expression:)`, as an absent
  path does: read tree entries (`type: commit`) instead (#277 review).
- GitHub's compare and commit files give a binary 0 added, 0 removed
  and no `patch` (microsoft/vscode d412f89). That is no count, not "no
  change"; a rename with no change has no patch and 0/0 too.
- Markdown for agents (`agent-context`, NEX-236): headings, states,
  counts, IDs and next commands are ngt's words; host text goes only
  through `context::fenced` (info string `untrusted-<nonce>`, the line
  `untrusted-<nonce> ends` after it, a fence longer than any backtick
  run in the text; a text that holds the nonce draws a new one). Golden tests mask the
  nonce (`masked_md`) and check lines outside fences
  (`outside_fences`). Host times there use `time::utc_minute`, never
  "ago": an age of fixture data ages the snapshot.
- The detail stores `authorAssociation` only for review-thread
  comments, not for conversation comments or reviews: filters on it
  (`--trusted-only`) apply to threads only (NEX-236).
- `pr list` and `pr show` run in the shell now (NEX-236). A test that
  needs a command that is not implemented uses `ngt ci <PR>` (the
  checks view, TUI only).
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
- The CLI's `FakeGitHub` (`crates/ngt/tests/cli.rs`) tells requests
  apart by their query and variables; a new query with an `id`
  variable is answered as the write context until it gets its own kind.
- Write bodies (NEX-230) go through `review::check_body`, which refuses
  what `text::hidden_in_sent_text` finds: what `clean` would change and
  every other default-ignorable char (VS1–16 runs carry 4 bits each;
  Hangul fillers are blank), except line breaks, tabs, one FE0E/FE0F
  after a char that shows, a joiner between two visible non-ASCII
  chars (emoji sequences, Persian) and the three subdivision flags.
  `clean` alone would refuse 👩‍💻: it makes the joiner a space. `clean`
  itself still keeps VS1–16 in host text (NEX-240).
- In agent mode a CLI `--confirm` needs `NGT_ALLOW_WRITES=1` or
  `[safety] agent_writes` (NEX-230; checked in `main.rs`, so `ngt mcp`
  is not affected). An e2e test that sends with an agent variable set
  must set it. The default `tools/list` holds 13,284 of its 13,312
  bytes after NEX-233 (ADR 0028; record types in an output schema
  count too): a new argument must trim text
  elsewhere. A tool's `title` may change, its hints may not.
- (removed)
- (removed)

## Writing
Use Simplified Technical English. Short sentences, one idea each, active voice,
plain words, no jargon or invented process labels. This applies to commit
messages, Linear issues, code comments and docs. Be thorough on evidence and
requirements, brief on everything else.

Commit messages and PR titles: `type(scope): imperative description`, subject
under 72 characters, a short body that says why. Types: feat, fix, docs,
refactor, test, perf, build, ci, chore. Reference the Linear issue.

## Change workflow (ADR 0009)
1. Take a Linear issue. Use Linear's branch name (for example
   `torbenlabs97/nex-12-speed-gate-tests-in-ci`).
2. One PR per issue. Title `feat(tui): add PR list view (NEX-12)`. The body
   starts with `Fixes NEX-12`.
3. Add a line under `## Unreleased` in `CHANGELOG.md` when behaviour changes.
4. CI must be green. Squash merge. Linear moves the issue to Done on merge.
5. Direct pushes to `main` only for typo-sized doc fixes, with `Refs NEX-n`.
   A PR body that says `Refs NEX-n` moves that issue to "In Progress": move
   it back if no work started.

### One task, start to end (the flow that worked)
1. **Start clean.** `git status`, `git worktree list`, `git log -1`: another
   session may have edited the tree. Branch from an up-to-date `main`.
2. **Read before building.** The issue, its comments (research and founder
   decisions live there), the canonical spec, and
   `docs/research/engineering/`. Do not repeat research that is days old;
   research only what the next issue needs. A research subagent in the
   background can run while you fix something else.
3. **Ask early.** Use a question with options for anything visible to users
   (glyphs, keys, layout), new dependencies, scope and schema contracts.
   Record the answer on the issue before you build.
4. **Test first where you can**, then fix. Prove each test: copy the file to
   the scratchpad, break the fix, run the test, copy the file back. Never
   `git checkout` or `git stash` to undo a probe.
5. **Live check** data paths: build release, run `ngt` in tmux with scratch
   `NGT_STATE_DIR`, `NGT_CACHE_DIR`, `NGT_CONFIG_DIR` (a config with public
   repos such as `cli/cli` in `[changes] repos`), then read the cache with
   `sqlite3 "file:…/cache.db?mode=ro"`. Compare with `gh api`. For private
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
- The toolchain is pinned in `rust-toolchain.toml`. Keep `rust-version` in
  `Cargo.toml` equal to it.
- Every action in `.github/workflows` is pinned by commit SHA. `release.yml`
  is generated: edit `dist-workspace.toml`, then run `dist generate`.
  Dependabot bumps the SHAs in `release.yml` itself: put the same SHAs in
  `[dist.github-action-commits]` on its PR, then check that `dist generate`
  changes nothing.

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
