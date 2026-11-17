# 0016. Ctrl-Z through rustix's `process` feature

Date: 2026-09-25
Status: Accepted 2026-09-25 by the founder (NEX-22)

## Context
In raw mode Ctrl-Z arrives as a key, so the TUI must suspend itself: give
the terminal back, stop the job, and take the terminal again after `fg`.
Stopping the job means sending SIGTSTP. Codex does it with
`libc::kill(0, SIGTSTP)` in `unsafe`; the workspace forbids `unsafe`.

## Decision
The TUI depends on `rustix` (unix only) with the `process` feature and calls
`kill_current_process_group(Signal::TSTP)`. The workspace entry keeps only
`std`; each crate adds the features it uses (`process` here, `pty` and
`termios` in the terminal tests of ADR 0014).

Amended 2026-09-28 (NEX-78): the TUI also uses the `event` feature, for
`poll` while it reads the answer to the keyboard probe. It adds no crate.

Amended 2026-11-17 (NEX-245): `ngt-core` uses the same `process` feature
for `geteuid`: as git does, a bare PR number never reads a checkout whose
`.git` another user owns. It adds no crate and no feature to the build.

On Ctrl-Z the main loop restores the terminal, stops the process group, and,
once continued, builds a new terminal, which repaints every cell. Windows
has no job control; Ctrl-Z does nothing there.

## Why
- rustix is already in the build through crossterm. The `process` feature
  adds no crate.
- The whole process group stops, as it would for a program the terminal
  stops: `ngt | tee log` stops as one job. `signal_hook::low_level::raise`
  (also in the tree) stops only our process and leaves a pipeline half
  stopped.
- The call is a safe function; no `unsafe` block.

## Consequences
- The terminal tests spawn ngt in its own process group
  (`CommandExt::process_group(0)`), as a shell does; otherwise Ctrl-Z would
  stop the test runner.
- A stop from outside (`kill -TSTP` from another shell) is not handled: the
  terminal stays in raw mode while stopped. Rare; not in scope.
