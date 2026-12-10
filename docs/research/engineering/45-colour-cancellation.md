# Stop obsolete version-diff colour work

Update 2026-12-10 (#980): the ordinary PR diff's colour jobs now use the
same worker. `DiffLeft` drops the running job of that PR too, so its
syntax work stops and no colours of a left diff are sent.

Date: 2026-11-04. Baseline: `384bf025`.
Follow-up to finding P2 in [review 42](42-system-review.md).
The founder requested this work without a Linear issue.

## Finding

A new version-diff request drops `version_colour_pending`. This prevents
old colours from reaching the screen. It did not stop the blocking syntax
job that the future had started. Several quick requests could leave
several obsolete jobs running at once.

The release probe reproduced this with four Rust files of 8,000 lines.
Each old file has 421,780 bytes. Each newer file adds one short function.
All are below the provider's roughly 512 KB text limit. The probe starts
one job, waits for its worker to enter, waits 50 ms, drops its waiting
future, and starts the next job. A small final job remains wanted.
No host, credentials, private data, cache, or terminal is used.

On an Apple M3 Pro, the baseline jobs each took 2,959–3,165 ms. All four
completed their colouring after their results had been discarded. Four
workers were active together. The small final job took 0.847 ms. This
proves wasted work, not a visible navigation freeze.

Tokio 1.54.1, the pinned version, documents that a started `spawn_blocking`
task cannot be aborted. Dropping its handle does not stop its closure.
[Tokio's blocking-task contract](https://docs.rs/tokio/1.54.1/tokio/task/fn.spawn_blocking.html)

## Change

`ColourJob::run_async` keeps an interest receiver in the waiting future.
The blocking worker checks whether that receiver is still open. Dropping
the future closes it. Syntax work checks this before each line and before
starting another side or whole-file colouring. The patch-of-patches path
uses the same checks.

Partial syntax output does not become valid whole-file colour. The old
future has been dropped, so its result cannot be sent to the view. Normal
colour calls keep their existing output. Plain diff rows still arrive
first. There is no new dependency, global pool, cache write, or UI work.

The check does not interrupt one syntax-parser call. The existing
400-character line limit remains. Plain text preparation and destruction
of already-built data can still run after cancellation. This change is
limited to version-diff colours; it does not change the ordinary PR colour
queue or claim that every obsolete background operation now stops.

## Reproduce and interpret

```sh
cargo run --locked --release -p ngt-core --example colour_work -- --keep-running
cargo run --locked --release -p ngt-core --example colour_work
```

The first mode ignores lost interest, reproducing the previous lifecycle.
The second checks interest as the session does. The probe counts worker
entry and exit; it does not infer cancellation from a missing UI update.

Three alternating runs of each mode on the changed source gave:

| Measurement | Keep running | Stop when replaced |
|---|---:|---:|
| Obsolete worker duration, all 12 jobs | 3,094–3,779 ms | 51–52 ms |
| Peak active obsolete workers, each run | 4 | 2 |
| Small final job, each run | 0.919–1.745 ms | 0.410–0.597 ms |

These are elapsed worker times, not CPU-time samples. The machine also
ran a debug test build. A brief overlap can occur while an old worker
stops. The result establishes that obsolete work stops promptly in this
workload. It does not establish a hard concurrency cap, a general latency
improvement, a memory bound, or a speed lead over other tools.

## Validation

- A handshake test drops the waiting future after the worker starts, then
  lets that worker inspect its interest. It must see cancellation.
- A syntax test stops after two lines and rejects partial whole-file
  colour. A version-diff test also checks that later colour phases do not
  run after cancellation. A wanted-job test checks normal completion.
- Two mutation probes were compiled and executed. Removing the line check
  failed the syntax regression. Ignoring the closed receiver failed the
  running-worker regression. Removing the line check also failed the version-diff phase test. Closing
  interest too early failed the wanted-job test. All source files were
  restored from saved bytes, and the targeted tests passed again.
- `cargo fmt --all`, workspace clippy with warnings denied, and the full
  workspace tests with `--no-fail-fast` passed. The executed suites include
  831 core, 775 render, 25 terminal, and 21 MCP tests. Release-only frame
  tests were ignored in the debug run; CI runs those gates.
- The release probe is separate from the CI frame and instruction gates.
  It is an investigation tool, not a wall-clock test assertion.
