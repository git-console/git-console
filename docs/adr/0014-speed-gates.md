# 0014. Speed gates: gungraun, a pseudo-terminal test and vt100

Date: 2026-09-25
Status: Accepted 2026-09-25 by the founder (NEX-12). Amended 2026-09-30 (NEX-74): the cold start's p95 is a coarse stall gate, see the note at the end. Amended 2026-11-11 (NEX-357): on a PR the gates run only with the `speed` label (`.github/workflows/speed.yml`), and daily on `main`, to cut CI cost (doc 54). Amended 2026-11-11 (NEX-359): the speed job builds the wall-time tests in the bench profile, see the note at the end.

## Context
The brief makes two budgets non-negotiable: cold start from cache under
100 ms, and keystroke to repaint under 16 ms. It also asks for synchronized
output on every frame, no I/O on the render path, and terminal smoke tests.
These gates must run in CI on every PR. Research:
`docs/research/engineering/03-speed-gates.md`.

Measured on 2026-09-25 (M-series Mac, fixture with 2,000 PRs; the list loads 1,000):
- Cold start to the frame that shows the list: 20 ms release, 25 ms debug.
- Key and frame (draw plus encode, 200x50): 0.39 ms release, 5 ms debug.
  ratatui is about 13x slower unoptimized.

Shared CI runners vary by 10 to 20 % in wall time. None of ratatui, helix,
zellij, yazi, gitui or Codex gate speed in CI, so there is no template to copy.

## Decision
| Gate | How | Where |
|---|---|---|
| Keystroke to repaint | gungraun counts the instructions of one key plus one frame under Valgrind. A fixed cap per bench (measured on CI times 1.5) fails the job | `crates/tui/benches/frame.rs` |
| Same, wall time | Release-only test: median and p99 under 16 ms | `crates/tui/tests/frame_budget.rs` |
| Cold start | The optimized binary (bench profile, NEX-359) on a pseudo-terminal in CI's speed job (debug in the check job, NEX-147), 30 runs: median < 100 ms, p95 < 500 ms (a stall gate, NEX-74), from spawn to the first frame that shows the cached list | `crates/ngt/tests/terminal.rs` |
| Sync markers | The same run checks that every frame sits between the DEC 2026 markers; `render.rs` also checks them on a byte buffer | both |
| Terminal smoke | The same run checks the screen, a clean `q` exit and the restored screen. The same app runs inside apt's tmux too | `crates/ngt/tests/terminal.rs` |
| Key to frame | Added 2026-09-28 (NEX-78). The binary on a pseudo-terminal: from `j` to the end of the frame that shows it, 60 keys, p95 under 16 ms in release, in CI's speed job since NEX-147. The debug run in the check job uses 50 ms, a coarse gate | `crates/ngt/tests/terminal.rs` |
| Key right after a frame | Added 2026-10-23 (NEX-218). The same pseudo-terminal: `j` and `k` in turn, each 1 ms after the frame before it, 60 keys, each until the selection is on the expected row; p95 under 6 ms, release only (with the limit on keys it was 9.8 to 11.2 ms). The frame limit (120 a second) holds only update frames, so a key never waits for it | `crates/ngt/tests/terminal.rs` |
| Key under CPU load | Added 2026-10-24 (NEX-221). The same pseudo-terminal while two threads per core spin in the test: `j` and `k` in turn, 60 keys, each until the selection is on the expected row; median under 8 ms, release only (through the frame timer it was 16 to 26 ms; fixed 1.5 to 1.7 ms). The p95 is printed, not gated: the test's own threads wait for the CPU too | `crates/ngt/tests/terminal.rs` |
| One write per frame | Added 2026-10-23 (NEX-218). A frame of more than 20 KB, with and without the cursor shown, reaches a `LineWriter` of 1 KB (as in `Stdout`) in one write, markers included | `crates/tui/src/terminal.rs` |
| No I/O on the render path | clippy `disallowed-methods` | `crates/tui/clippy.toml` |

New dev-dependencies:
- `gungraun` 0.20.0 (was 0.19.4, 25 crates). `gungraun-runner` must be the
  same version; CI installs it with `cargo install` on each run, which skips
  the version rust-cache kept and replaces another.
- `vt100` 0.18.1 (7 crates, also used by Codex): turns terminal output into a
  screen grid.
- `rustix` (already in the tree through crossterm): the `pty` and `termios`
  features, in dev builds only.

The `speed gates` CI job runs on `ubuntu-24.04`, not `ubuntu-latest`.

## Why
- Instruction counts are the same on every run, so a tight cap does not flake.
  A wall-time gate at 16 ms only catches a slowdown of about 40x.
- A fixed cap, not "+5 % vs main": a feature that legitimately adds a few
  percent does not need an override, and no baseline has to move between runs.
  The cap still sits far below the 16 ms budget.
- The pseudo-terminal test measures what a user sees: process start, cache
  read, terminal set-up and the drawn list. It replaces the planned
  `--exit-after-first-frame` flag and hyperfine: no hidden flag in the
  product, and no extra tool.
- Debug stays within about 25 % of release on the cold path (SQLite is always
  optimized), so the gate runs in the normal debug `cargo test` too. Key to
  frame is not: a regression between 16 and 50 ms passed the debug run, so
  the speed job runs this file in release, in one `cargo test` call with
  `frame_budget` (NEX-147).
- The app finds its terminal through stdin and stdout, so the test does not
  make the pty its controlling terminal. That needs no `unsafe`, which the
  workspace forbids.
- portable-pty would add about 26 crates, including a second syscall crate
  (nix). rustix is already in the tree.
- apt's tmux (3.4 on 24.04) cannot pass through the sync markers; that needs
  tmux 3.7b (3.7 and 3.7a lose the redraw at the end of an update;
  corrected 2026-09-28). The tmux run checks start, draw and quit only.
- A `debug_assert!` that no tokio runtime is present in `render()` was
  planned. It is dropped: the TUI renders inside the runtime by design, so the
  assertion would always fire. `render(&self)` has no handle to I/O, and
  clippy bans the blocking calls.
- Valgrind instruction counts depend on the OS, libc and the Valgrind
  version. Pinning the runner image keeps the counts stable when
  `ubuntu-latest` moves to 26.04 (2026-10-19 to 2026-11-19). The `check`
  job is pinned to `ubuntu-24.04` too (NEX-141): its wall-clock cache
  gates also depend on the image. Both move together, on purpose.

## Consequences
- A change that needs more instructions must raise the cap in
  `benches/frame.rs` in the same PR and say why.
- Moving the job to a new image means measuring and resetting the caps.
- The gungraun gate runs on Linux only; local runs on macOS use the wall-time
  test.
- The CI job adds about 2 billed minutes per PR (Valgrind, tmux, an
  optimized build).
- The one wall-clock cache test (`opening_and_listing_two_thousand_prs_is_fast`,
  20 ms) is ignored by `cargo test`; the check job runs it alone, after the
  other tests, so no other test shares the CPU (NEX-54).

## Amended 2026-09-30 (NEX-74): the cold start's p95

The cold start test failed on CI three times in about 30 runs (PRs #110
and #114, the second in both the debug and the release job) with no
change in ngt: median 24 to 35 ms, p95 172 to 256 ms, against 150 ms.
Locally the same branch and `main` both gave a median of 27 ms and a p95
under 40 ms. Of 30 starts the p95 is the second slowest, so one hiccup of
a shared runner sets it; research doc 25 found only regressions of 50%
or more reliable in wall time on shared runners.

The founder chose to gate the median at the budget (100 ms) and keep the
p95 as a coarse stall gate at 500 ms. A real regression moves the median;
a stall of the app still fails. Precision stays with the instruction
counts of the frame bench.

## Amended 2026-11-08 (#410): one RW segment for the bench

The bench binary links with `-z norelro` (`crates/tui/build.rs`), and the
speed job checks that it has exactly one RW segment. Ubuntu 24.04's
Valgrind 3.22 loads no symbols for a PIE whose two RW segments it maps as
one (KDE bug 492663, fixed in 3.24). lld makes those two segments, and
they lie end to end whenever RELRO ends on a page. #402 hit that, and
all five counts were 0. Report 51 has the evidence. The caps do not
change.

## Amended 2026-11-11 (NEX-359): one optimized build

The speed job built the workspace twice with optimizations: in the bench
profile for the instruction counts, and in the release profile for the
wall-time tests (`frame_budget.rs`, `terminal.rs`). Now both steps use
the bench profile: `cargo test --profile bench`. The bench step selects
`-p ngt-tui -p ngt`, as the wall-time step does, so Cargo gives the
dependencies the same features and the second step reuses `ngt-core`,
`ngt-tui` and every dependency. The rust-cache key is `bench-symbols`.

The bench profile no longer has `debug = true`; it is release with
`strip = false`. gungraun finds each case by its exact symbol in
`.symtab` (doc 47), not by debug info. With debug info, the first CI
run of this change was slower, not faster: linking `ngt` and the test
binaries (thin LTO, one codegen unit) took 6.7 minutes against 4.3 in
release, and the job billed 13 minutes against a median of 11. Without
debug info it billed 8 (doc 54).

Without debug info the machine code is all but the same as release: on
macOS the `__text` of `ngt` is 17,731,256 bytes in bench and 17,731,640
in release (384 bytes apart; the profile changes the symbol hashes).
With debug info it was 17,750,716. Three runs of each profile from the
same commit (macOS, Apple silicon, load average 9 to 18 from other
work) all passed; over the 46 measures that print a median, bench over
release has a median ratio of 0.998, and no median differs by more
than 0.61 ms. Cold start: 13.2, 14.7, 13.7 ms in release; 12.8, 12.7,
13.4 ms in bench.
A probe of 20 ms of busy work in `App::handle_key`, built as the job
builds it, failed 6 `terminal` gates and 49 of the 50 `frame_budget`
gates.
The release profile that ships does not change.
