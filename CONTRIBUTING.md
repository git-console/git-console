# Contributing

These rules apply to every change, from people and from agents.

## Before you start
- Every change is tied to an accepted issue. Open a GitHub issue first and
  wait until a maintainer accepts it. PRs without one are closed. The
  maintainers track their work in Linear (`NEX-` numbers); you need no
  access to it.
- Read `AGENTS.md` and `docs/handoff-brief.md`.
- Everyone in the project follows `CODE_OF_CONDUCT.md` (Contributor Covenant 3.0).
- Requests for local git features, deployment control or AI review quality are
  out of scope and are declined.

## Making a change
1. Branch from `main`.
2. Keep the change small and tied to one issue.
3. Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`.
4. Add or update tests that fail without your change.
5. Update the canonical doc if behaviour, contracts or setup changed.
6. Add an ADR in `docs/adr/` for any new dependency or architectural choice.
7. Open a PR. Fill in the template.

## AI assistance policy
- Disclose AI assistance in the PR description and add a `Co-authored-by:`
  trailer for the AI tool to each commit it helped with, for example
  `Co-authored-by: Claude <noreply@anthropic.com>`.
- You must be able to explain every line in your PR.
- Fully AI-generated PRs not tied to an accepted issue are closed without review.
- Repeat low-quality submissions are blocked.

## Licence of contributions
ngt is licensed under MIT OR Apache-2.0 ([ADR 0035](docs/adr/0035-licence.md)).
Unless you say otherwise, a contribution you submit is licensed the same way,
with no other terms. There is no CLA and no sign-off.

## Commit messages
`type(scope): imperative description`, under 72 characters, for example
`fix(sync): honour retry-after on 429 (#20)`, with the number of the GitHub
issue (maintainers: the `NEX-` number). A short body that says why.
Use plain, simple English. See the change workflow in `AGENTS.md`.

## Test a checkout

Pulling and building updates the code. It keeps your ngt files, so a normal
launch tests a returning user. Choose the setup you want to test:

| Mode | Use it to test | Config | Cached GitHub data | Saved local state |
|---|---|---|---|---|
| `cached` (default) | Normal use by a returning user | Your existing config | Your existing cache | Your existing state |
| `cold` | First fetch with your own settings | Your existing config | Starts empty | Starts empty |
| `fresh` | A first ngt run with the default config | Defaults; no config file | Starts empty | Starts empty |

Config includes your sections, extra repos, aliases and UI settings. The
cache holds fetched PRs, checks, activity and commits. Local state includes
command history, snoozes, read markers, the last account, logs and run times.
`cold` therefore resets more than the cache: it also starts with no saved
local state. `fresh` adds the default config and ignores `NGT_ACCOUNT`.
If you have no config file and no `NGT_ACCOUNT`, `cold` and `fresh` use the
same setup.

All three modes sync with GitHub as usual. `cached` can show saved rows at
once. `cold` and `fresh` must fetch data first, so lists can start empty
while the first sync runs.

For normal local use, run this from the root of your `main` checkout:

```sh
git pull --ff-only origin main && ./scripts/run-ngt cached
```

`cached` is the default: `./scripts/run-ngt` uses the same mode. To test a
different setup, run one of these commands instead:

```sh
./scripts/run-ngt cold     # first fetch: keep your config, start with no saved data
./scripts/run-ngt fresh    # first ngt run: default config and no saved data
```

Each command builds this checkout in release mode with `--locked` before
launching it. Cargo builds and launches the binary with `cargo run`, using
your Cargo output settings. A failed build stops the command. Run one mode
at a time. To update and test a fresh setup in one command, use:

```sh
git pull --ff-only origin main && ./scripts/run-ngt fresh
```

The helper does not update Git. Omit the pull to test local changes on a
branch. `cargo clean` is not needed to reset ngt data: it removes build
output, not config, cache or state.

Plain Cargo is sufficient. If you use `mbx`, keep its Cargo wrapper active
on `PATH`; no `mbx` prefix is needed. The helper leaves target placement
to Cargo and the wrapper, so `mbx` can restore a managed target after
collection. The helper also respects `CARGO_TARGET_DIR` and Cargo config;
it does not set `--target-dir` or assume that the binary is in `target/release`.

`cold` and `fresh` create a new private temporary folder on each run. They
leave your normal files unchanged. `cached` uses and updates your normal
cache and state. `cold` keeps `NGT_ACCOUNT`, but has no saved last account.
`fresh` ignores `NGT_ACCOUNT` and uses first-run account selection. You can
pass `--account login@host` in any mode.

All modes reuse your GitHub authentication: your gh sign-in or token
variables. They also keep other environment settings, including
`NGT_READ_ONLY` and `NGT_KITTY_KEYBOARD`. Thus `fresh` tests a new ngt setup
for your GitHub account, with any remaining environment overrides still
active. It does not create a new GitHub user or sign you out of gh.

The helper prints the temporary folder and keeps it after exit for logs
and cache checks. These files can hold private repo data. Delete the printed
folder when you no longer need it. To repeat a run with the data it saved,
use that folder's absolute path:

```sh
NGT_CONFIG_DIR=/absolute/path/to/ngt-fresh.XXXXXX/config \
NGT_CACHE_DIR=/absolute/path/to/ngt-fresh.XXXXXX/cache \
NGT_STATE_DIR=/absolute/path/to/ngt-fresh.XXXXXX/state \
./scripts/run-ngt cached
```

Arguments after the mode go to ngt. For example,
`./scripts/run-ngt fresh doctor --json` checks a fresh setup without opening
the TUI. It uses a new folder, separate from any earlier fresh run.
The helper requires a POSIX shell (Linux, macOS or WSL).
