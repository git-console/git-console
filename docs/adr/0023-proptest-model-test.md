# 0023. proptest for a model-based test of section sync

Date: 2026-09-29
Status: Accepted 2026-09-29. The founder chose a model-based test in
NEX-92; this ADR picks the crate.

## Context
Section sync must keep the cache true under every fetch outcome: complete,
incomplete, hidden rows, 403, 429, timeout, a broken answer, and a clock
that steps back. Each case has a hand-written test (`cache/tests.rs`,
`session/tests.rs`), but only one order of events each. Bugs hide in
orders nobody wrote down: an incomplete walk after a clock step, a close
between two partial walks.

A model-based test draws random sequences of host changes and fetch
outcomes, runs them against the real sync code and a small model of what
the cache should hold, and checks the invariants after each step. When a
sequence fails, the tool shrinks it to the shortest one that still fails.

## Decision
Depend on `proptest` 1.11.0 as a dev-dependency of `crates/core` only,
with `default-features = false, features = ["std"]`.

- The steps name fixed PRs (1 to 6), so every step is valid in every
  state. A `Vec` of steps is then the state machine, and proptest shrinks
  a `Vec` by itself.
- No `proptest-state-machine`: it enables proptest's `fork` and `timeout`
  features, which add `rusty-fork` and `tempfile`, and we need neither
  preconditions nor its runner.
- The default features stay off: `fork` and `timeout` run each case in a
  child process, and `bit-set` is only for strategies we do not use.

What it adds to the dev build (new in `Cargo.lock`): `proptest`, `rand`
0.9 with `rand_core`, `rand_chacha`, `rand_xorshift`, `ppv-lite86`,
`zerocopy` and `getrandom`, and `unarray`. `getrandom` brings
`r-efi`, `wasip2` and `wit-bindgen` for other targets only.
`regex-syntax`, `num-traits` and `bitflags` were already in the lock.
Each one offers MIT or Apache-2.0 among its licences (cargo-deny checks). Nothing reaches the
shipped binary.

## Why
- proptest is the common choice in Rust (about 50 million downloads in 90
  days), maintained (1.11.0, 2026-03-24), and shrinks by structure, not by
  random bytes.
- quickcheck shrinks by type only and has no strategies for dependent
  values. bolero and `arbitrary` aim at fuzzing engines and add a build
  step.
- A hand-written random loop would find the same bugs, but prints a
  60-step sequence. Shrinking gives the 3 steps that matter.

## Consequences
- The test runs in `cargo test` with a fixed number of cases, so CI time
  stays bounded. Its time is noted in the test.
- A failing case prints the shrunk steps; proptest also saves the seed in
  `proptest-regressions/`, which we commit, so the case runs again on every
  build.
