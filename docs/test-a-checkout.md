# Test a checkout

Pulling and building updates the code. It keeps your Git Console files, so a
normal launch tests a returning user. Choose the setup you want to test:

| Mode | Use it to test | Config | Cached GitHub data | Saved local state |
|---|---|---|---|---|
| `cached` (default) | Normal use by a returning user | Your existing config | Your existing cache | Your existing state |
| `cold` | First fetch with your own settings | Your existing config | Starts empty | Starts empty |
| `fresh` | A first Git Console run with the default config | Defaults; no config file | Starts empty | Starts empty |

Config includes your sections, extra repos, aliases and UI settings. The
cache holds fetched PRs, checks, activity and commits. Local state includes
command history, snoozes, read markers, the last account, logs and run times.
`cold` therefore resets more than the cache: it also starts with no saved
local state. `fresh` adds the default config and ignores `GIC_ACCOUNT`.
If you have no config file and no `GIC_ACCOUNT`, `cold` and `fresh` use the
same setup.

All three modes sync with GitHub as usual. `cached` can show saved rows at
once. `cold` and `fresh` must fetch data first, so lists can start empty
while the first sync runs.

For normal local use, run this from the root of your `main` checkout:

```sh
git pull --ff-only origin main && ./scripts/run-gic cached
```

`cached` is the default: `./scripts/run-gic` uses the same mode. To test a
different setup, run one of these commands instead:

```sh
./scripts/run-gic cold     # first fetch: keep your config, start with no saved data
./scripts/run-gic fresh    # first gic run: default config and no saved data
```

Each command builds this checkout in release mode with `--locked` before
launching it. Cargo builds and launches the binary with `cargo run`, using
your Cargo output settings. A failed build stops the command. Run one mode
at a time. To update and test a fresh setup in one command, use:

```sh
git pull --ff-only origin main && ./scripts/run-gic fresh
```

The helper does not update Git. Omit the pull to test local changes on a
branch. `cargo clean` is not needed to reset Git Console data: it removes build
output, not config, cache or state.

Plain Cargo is sufficient. If you use `mbx`, keep its Cargo wrapper active
on `PATH`; no `mbx` prefix is needed. The helper leaves target placement
to Cargo and the wrapper, so `mbx` can restore a managed target after
collection. The helper also respects `CARGO_TARGET_DIR` and Cargo config;
it does not set `--target-dir` or assume that the binary is in `target/release`.

`cold` and `fresh` create a new private temporary folder on each run. They
leave your normal files unchanged. `cached` uses and updates your normal
cache and state. `cold` keeps `GIC_ACCOUNT`, but has no saved last account.
`fresh` ignores `GIC_ACCOUNT` and uses first-run account selection. You can
pass `--account login@host` in any mode.

All modes reuse your GitHub authentication: your gh sign-in or token variables.
They also keep other environment settings, including `GIC_READ_ONLY` and
`GIC_KITTY_KEYBOARD`. Thus `fresh` tests a new Git Console setup for your
GitHub account, with any remaining environment overrides still active. It does
not create a new GitHub user or sign you out of gh.

The helper prints the temporary folder and keeps it after exit for logs
and cache checks. These files can hold private repo data. Delete the printed
folder when you no longer need it. To repeat a run with the data it saved,
use that folder's absolute path:

```sh
GIC_CONFIG_DIR=/absolute/path/to/gic-fresh.XXXXXX/config \
GIC_CACHE_DIR=/absolute/path/to/gic-fresh.XXXXXX/cache \
GIC_STATE_DIR=/absolute/path/to/gic-fresh.XXXXXX/state \
./scripts/run-gic cached
```

Arguments after the mode go to Git Console. For example,
`./scripts/run-gic fresh doctor --json` checks a fresh setup without opening
the TUI. It uses a new folder, separate from any earlier fresh run.
The helper requires a POSIX shell (Linux, macOS or WSL).
