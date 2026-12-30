# 0043. The name: Git Console, command `gic`, package `git-console`

Date: 2026-12-30
Status: Accepted 2026-12-30 by the founder (NEX-7)

## Context
The product had a placeholder, `ngt`. Homebrew has another formula with
that name. A public release needs one name for the product, the
repository, the package and the command. The tool is used in a shell all
day, so the command must be short. Its length also counts on the screen:
the header prints it, and each letter over three takes room from the
keys.

## Decision
- The product is **Git Console**. Titles, the docs and the desktop alerts
  use these words.
- The command is **`gic`**. The library crates (`gic-core`), the
  variables (`GIC_LOG`), the folders (`~/.config/gic`), the MCP server and
  the skill have the same name.
- The package is **`git-console`**: the GitHub organization and
  repository, the crate of the binary, the Homebrew formula
  (`git-console/tap`), the release archives and the installers.
- **`git console`** works too. Homebrew and the installers add a second
  name, `git-console`, for the same binary, and git runs `git-<word>` from
  the PATH for `git <word>`.

## Why
- A long name for the package and a short one for the command is what
  people know: `ripgrep` and `rg`, `bottom` and `btm`, Jujutsu and `jj`.
  The long name is easy to find and says what the tool is; the short one
  is easy to type.
- `gic` was free on 2026-12-30: no Homebrew formula or binary, no crate,
  no file in Debian or Fedora, no AUR package, no alias of Oh My Zsh or
  Prezto. npm and PyPI have packages with that name, and we publish on
  neither.
- The founder asked for a second look the same day. `gic` stays. What was
  checked: Homebrew's formulas, casks and binaries, crates.io, npm, PyPI, the
  AUR, GitHub, and the git aliases of Oh My Zsh, Prezto and fish.
  - Two old tools have the command `gic`: one for GitHub issues (npm, last
    change 2015) and one for commit messages (2019, 7 stars). No package
    manager for the system has either.
  - `gic` is one letter from `git`. A slip does no harm: of git's commands,
    only `config`, `status` and `version` exist in both, and `gic` changes
    nothing on the host without `--confirm`. The README says once what the
    letters mean.
- One name for all, `git-console`: too long to type and for the header.
- `gcon`: another terminal UI, for Google Cloud, has that name. A command of
  four letters also takes a key hint from some headers.
- `gcx` (Grafana), `gk` (GitKraken), `gix` (gitoxide), `gcli` (another
  GitHub client): taken. `gcs`, `gcn`, `gcl` and `gcm` are git aliases of
  Oh My Zsh. `con` is a reserved name on Windows.
- `gtc`, `gcw`, `gkn`: free or nearly so, but nobody can guess what they mean.
- `gc` or `gco`: aliases of Oh My Zsh's git plugin.
- `NGT_*` variables and `~/.config/ngt` get no fallback: no release had
  them.

## Consequences
- `ngt` in older ADRs, research and reviews means `gic`. They stay as
  written.
- In the docs for people, prose says Git Console and code says `gic`. In
  the notes for people who work on the code, and in the tool's own short
  messages, `gic` is the name.
- "Git" is a trademark of Software Freedom Conservancy. The README says
  that this project is independent. We use no Git logo and no Git colours,
  and write nothing that suggests a link with the Git project.
- `crates/core/src/name.rs` holds the three names, and
  `scripts/rename/rename.py` changes them everywhere.
- `cargo install` gives `gic` only: cargo has no second name for a binary.
- `git console --help` opens a manual page, as for each git command, and
  there is none. `git console -h` and `gic --help` work.
