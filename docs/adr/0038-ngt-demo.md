# 0038. `ngt demo`: the app on demo data, with a scripted session

Date: 2026-11-25
Status: Accepted 2026-11-25 by the founder (#673). The founder chose
the feature (doc 68, bet 4) and accepted this design, its words and
the dependency names in its world.

## Context
A visitor cannot see ngt before they give it a token, and "it wants my
credentials" is the first charge against a young tool (doc 28). The
README's films show the real app on a scripted demo world (ADR 0033),
but that world lived in the TUI's test code: only a test could show it.

`ngt demo` must be the real binary. Three designs were looked at:

- **A demo provider** behind the provider trait, with the real session
  and a real cache in a temporary directory. The trait has about 60
  methods, and the world is written as what the session sends (a PR
  view, a landed feed, the queue), not as what a host answers. The
  world would need a second form at the host's level, and the films'
  takes would keep the first: two sources. A new cache also costs about
  88 ms to migrate before the first frame, a temporary directory must
  be removed on every way out, and the build is far over 1,500 lines.
- **The same with an in-memory cache.** The cache has a writer and a
  reader connection on their own threads (ADR 0029): one in-memory
  database for both is a change to the cache layer.
- **A scripted session** in place of the real one, behind the channel
  the TUI already talks to. Chosen.

## Decision
- **The world lives in `ngt_core::demo::world`.** It moved from
  `crates/tui/tests/shots/demo/`. The films' takes and `ngt demo` read
  it through the same answers (`demo::Demo::answer`): one source.
- **Every event in the world is "this long before the run started"**
  (`world::Time`; amended 2026-12-10, #994: it was "before now", so each
  poll moved every event, and an open PR view called old reviews `new`).
  Its age grows while the demo runs, as on a host. The checks that still
  run are the exception: they never end, so each read finds them as far
  as the first did.
  A film's moment is fixed, and its data was read a little before it,
  as the frames show. In `ngt demo` the data was read at the poll.
- **`demo::run` is the session.** It answers each `session::Command`
  with the `Update` the real session sends, from the world. Every 15 s
  it reads the world again as it is then, as the real session polls the
  host, so no view calls its data stale; a sync key does so at once.
  Nothing changes in the world between two reads.
- **What the world does not hold gets its failure answer** with the
  words "demo data: the demo does not hold this". Never an empty
  result: an empty list would say "nothing is there".
- **The binary takes the demo branch first**, before the account, the
  folders, the log, the config and the cache (`run_demo` in
  `crates/ngt/src/main.rs`).
- **`ngt demo` is the TUI only.** An agent, a pipe, an output flag or
  `--account` gets a usage error. `ngt demo pr list --json` would need
  the cache's read side, which the demo does not have: it is a second
  feature, and it is not built.
- **The TUI knows that it shows demo data** (`Options::demo`). The
  header's top line says "demo data" after the name on every screen.

## What demo mode can never do
Each line holds by how the code is built, and a test with the real
binary checks it (`crates/ngt/tests/terminal.rs`).

- **Reach a host.** The demo path builds no HTTP client and holds no
  provider. The update check never starts.
- **Read a token or run gh.** No token lookup is on the path. No editor
  starts, because finding the editor can run gh.
- **Read or write the user's files.** No `Dirs` are resolved: no
  config, cache, state, history or log is opened, and the log is never
  started. Preferences, snoozes, looks and the bar's history stay in
  memory and end with the process.
- **Send a write.** Demo mode turns read-only mode on, and nothing
  turns it off. The session answers every write command as refused,
  whatever the front-end sends.
- **Start a browser or fill the clipboard**, or write a terminal link
  or show a URL of a demo page. The demo's org and logins do not exist
  on GitHub: a link would lead to whoever takes those names.
- **Show a real account, repo or person.** `demo::DENIED` guards the
  films' frames, every answer of the world and the demo's screens.

## Consequences
- The demo shows the real views, keys and layout. It does not show the
  sync, the cache, the search index or the CLI. The ADR and the help
  text say so.
- The world holds one day of one org: four sections, `:next`, landed,
  the CI board, activity, and one PR with a diff, a history and
  threads. It holds no issues; `:search` finds only `lock`; a feed
  filter other than the default, the overlap map, a compare and
  `:xray path` answer "the demo does not hold this". More world is more
  fixture, not more code.
- A new `session::Command` does not compile until `Demo::answer` says
  what the demo does with it.
- A change to the world or to an answer changes the films' takes too.
  Record the takes before and after and compare the files
  (`crates/tui/AGENTS.md`).
- The world and syntax data for it are in the binary: the release
  binary grows by the world's text.
- The header has ten cells less for the breadcrumb in demo mode.
