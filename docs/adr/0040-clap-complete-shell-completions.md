# 0040. clap_complete for shell completions

Date: 2026-12-05
Status: Accepted 2026-12-05 by the founder (NEX-225): `clap_complete`,
and no man page (`clap_mangen` is not taken). This ADR records how it is
used.

## Context
Launch needs install channels that feel complete (NEX-225). People who
install a CLI with Homebrew or from an archive expect their shell to
complete its commands and flags. ngt's grammar is clap's derive
(ADR 0011), with about 50 commands and their flags. Writing scripts for
five shells by hand would go out of date with each new flag.

## Options
Facts from crates.io and the crate's source, read 2026-12-05.

| Option | What it gives | Cost |
|---|---|---|
| `clap_complete` 4.6.12 (clap's own project) | Static scripts for bash, zsh, fish, PowerShell and elvish from the `clap::Command` | 1 new crate: it needs only `clap` (`std`), which is in the tree. No default features. MIT OR Apache-2.0. MSRV 1.85 |
| `clap_complete` with `unstable-dynamic` | The shell asks the binary at each Tab: could complete PRs and repos from the cache | 3 more crates, an unstable API, one `unsafe` block (`env::remove_var`), and a cache read at each Tab |
| Scripts by hand | Full control | Five scripts to keep in step with every flag; they go stale |
| None | Nothing | Users of `gh`, `rg`, `jj` expect completions |

## Decision
Use `clap_complete` with no features (`clap_complete = "4"`), in the
binary crate `crates/ngt` only.

- `ngt completions <bash|zsh|fish|powershell|elvish>` prints the script
  to stdout. It runs before the account, the log, the config and the
  cache: it reads and writes nothing of the user's. Output flags are
  usage errors.
- The script holds only what the help shows. clap_complete offers hidden
  arguments and commands too (none of its five generators filters them):
  the feed flags a command does not take, and the TUI's `issues`. The
  binary builds a copy of the grammar without them first (`visible` in
  `main.rs`).
- The release archives carry the five scripts in `completions/`. The
  release workflow's build jobs write them before `dist build`, with the
  commit that is released (`.github/release-build-setup.yml`, dist's
  `github-build-setup`), and dist's `include` puts them in each archive.
- The shell's own enum lives in the grammar (`CompletionShell`), so
  `ngt-core` does not depend on `clap_complete`.

## Why
- clap's own project, versioned with clap; the scripts follow the
  grammar with no work of ours.
- One small crate, no unsafe code with no features, no new licence.
- Static scripts are enough for launch: commands, flags and their fixed
  values (`--type`, `--until`).

## Consequences
- 1 new crate in the lock; `cargo deny` and `cargo shear` pass.
- dist 0.33 has no completion support of its own, and its Homebrew
  formula installs files other than the binary, README, LICENSE and
  CHANGELOG into the formula's `pkgshare`. So a Homebrew install puts
  the scripts in `$(brew --prefix)/share/ngt/completions`, which no shell
  reads by itself. The tap's formula can install them on launch day (by
  hand, or with `generate_completions_from_executable`).
- Each build job of a release compiles ngt once more (a debug build of
  the runner's own target) to print the scripts: some minutes per job,
  on tags only.
- The completion of PRs, repos and logins from the cache
  (`unstable-dynamic`) is not done; it would need its own decision.
- A script is a snapshot of the grammar: the help says to print it again
  after an update.
