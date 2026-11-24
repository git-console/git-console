# Rename rehearsal: `ngt` to a real name (NEX-7, NEX-19 item 6)

The rehearsal ran on a scratch copy on 2026-10-21; nothing was pushed. Kept in the repo: `scripts/rename/` (the script, `snapdiff.py`, `lengths.sh`, and the env-var compatibility sketch in `compat/`). Run logs and the full scratch diff were not kept. Run every step again on launch day.

Date: 2026-10-21. Base: `origin/main` at `069b625` (scratch worktree,
detached). Stand-in name: `zzrename`, brand "Zzrename", repo
`torbenlabs97/zzrename`. Nothing was pushed. The real working tree was not
changed.

Script: `scripts/rename/rename.py` (stdlib Python).
Helpers: `scripts/rename/snapdiff.py`, `scripts/rename/compat.py`,
`scripts/rename/lengths.sh` and `scripts/rename/compat/` (the run logs and the
scratch diff were not kept).

## Result

- The mechanical rename builds, passes `cargo fmt --check`, `clippy -D
  warnings` (with `--locked`), `cargo shear`, `dist plan` and
  `dist generate` (no change to `release.yml`).
- Tests: 1,340 of 1,345 pass with the 8-letter stand-in, after two small test
  fixes and the accepted snapshots. The 5 failures:
  - 3 header-layout tests. They fail because the name is 8 letters, not
    because of a rename error. Names of 3 to 6 letters pass them.
  - 1 failure from the stand-in only: a test pastes `zz` and checks that `zz`
    is not on the screen.
  - 1 wall-clock flake under load. It passed 3 times out of 3 on a rerun.
- Size of the change: 384 files. 38 are moved, 345 are changed and 1 is new
  (`env.rs`). Of these, 232 are insta snapshots. Code and docs:
  3,049 lines added and 2,741 removed.
- Baseline on the same commit before the rename: 1,343 passed, 0 failed,
  34 ignored.

## 1. Inventory

Counts are occurrences (files in brackets), from `rename.py --inventory` on
`main`. A token matches only when it is not part of a longer word. `_` and
`-` separate words, so `ngt_core`, `NGT_LOG` and `CARGO_BIN_EXE_ngt` match,
and `length` does not.

| Class | src | test | snap | fixture | build/ci | skill | doc | history | total (files) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Crate and package names (`ngt-core`, `name = "ngt"`) | 34 | 4 | 0 | 0 | 33 | 0 | 4 | 6 | 81 (27) |
| Rust paths (`ngt_core::`, `use ngt_proto`) | 713 | 376 | 0 | 0 | 0 | 0 | 10 | 5 | 1,104 (99) |
| Env var names `NGT_*` | 64 | 44 | 0 | 0 | 12 | 2 | 53 | 12 | 187 (41) |
| `CARGO_BIN_EXE_ngt` | 0 | 6 | 0 | 0 | 0 | 0 | 1 | 1 | 8 (4) |
| Crate dir `crates/ngt` | 1 | 1 | 16 | 0 | 1 | 0 | 14 | 14 | 47 (28) |
| Data dirs (`.config/ngt`, `.cache/ngt`, `state/ngt`, `AppData\ngt`, `paths::APP`) | 21 | 5 | 16 | 0 | 0 | 0 | 1 | 0 | 43 (12) |
| Skill paths and files (`skills/ngt`, `.ngt-install.json`, `.ngt-tmp`) | 26 | 6 | 12 | 0 | 0 | 0 | 23 | 4 | 71 (13) |
| Log files and threads (`ngt.<day>.log`, `ngt-log`, `ngt-cache`) | 15 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 16 (4) |
| User agent (`ngt/<version>`, `ngt-schema-check`) | 2 | 1 | 0 | 0 | 1 | 0 | 0 | 0 | 4 (3) |
| MCP server name and setup lines | 7 | 0 | 6 | 0 | 0 | 0 | 9 | 0 | 22 (6) |
| Homebrew (`brew upgrade ngt`, `Cellar/ngt`) | 6 | 7 | 0 | 0 | 0 | 0 | 1 | 0 | 14 (4) |
| Temp dir prefixes in tests | 23 | 6 | 0 | 0 | 2 | 0 | 3 | 3 | 37 (24) |
| Real repos (`ngt-sandbox`, `ngt-write-sandbox`): keep | 1 | 3 | 0 | 18 | 0 | 0 | 0 | 0 | 22 (4) |
| Working title "next-gen tui" | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 5 | 10 (4) |
| Repo slug `torbenlabs97/next-gen-tui` | 3 | 2 | 0 | 0 | 1 | 1 | 1 | 4 | 12 (7) |
| **Every `ngt`/`NGT` token** | 1,419 | 535 | 292 | 20 | 70 | 105 | 573 | 177 | **3,191 (404)** |

Paths that hold the token: 38. These are `crates/ngt/**` (10 files),
`skills/ngt/**` (3), `scripts/run-ngt`, and 24 insta snapshots named after
the crate (`ngt_cli__*.snap`, `ngt_core__*.snap`, `ngt_mcp__*.snap`). Insta
looks up snapshots by module path, so it does not find these files unless
they are renamed.

Cross-check with `git grep -c` (lines, not occurrences):
`ngt_(core|…)` 1,097 lines in 100 files; `ngt-(core|…)` 77 in 26;
`NGT_*` 171 in 40; `CARGO_BIN_EXE_ngt` 8 in 4.

Env vars (17 names):
- For users (8): `CONFIG_DIR`, `CACHE_DIR`, `STATE_DIR`, `ACCOUNT`,
  `READ_ONLY`, `KITTY_KEYBOARD`, `NO_UPDATE_NOTIFIER`, `LOG`.
- Debug builds only (6): `DEBUG_PANIC`, `DEBUG_HOST_ERROR`,
  `DEBUG_GITHUB_URL`, `DEBUG_RELEASES_URL`, `DEBUG_FRAME_BUDGET_MS`,
  `DEBUG_GH_TIMEOUT_MS`.
- Tests and CI only (3): `CONTRACT_REPORT`, `QUERY_DIR`, `REQUIRE_TMUX`.

JSON contracts:
- No JSON field name holds the name. `docs/specs/schema.json` has `ngt` only
  in 27 descriptions.
- `plan_id` has no name prefix.
- These values carry the name: the MCP `serverInfo` name and title, the
  `"ngt": <version>` key of the skill manifest `.ngt-install.json`, the skill
  name (`skill`, paths) in `skill install --json`, and the MCP setup command
  strings.
- The Cursor deeplink holds the binary name in base64
  (`eyJjb21tYW5kIjoibmd0Ii…` = `{"command":"ngt",…}`). A text replace cannot
  change it. It appears in 4 files.
- The cache schema stores no name. No migration is needed.

### What must change, and what is history

- **Change at launch:** everything in `crates/`, `skills/`, `scripts/` and
  `.github/`, plus `Cargo.toml`, `Cargo.lock`, `README.md`, `AGENTS.md`,
  `CONTRIBUTING.md`, `SECURITY.md`, `docs/specs/*`, `docs/handoff-brief.md`
  and `docs/demo/*`.
- **`CHANGELOG.md`: change it.** There is no release or tag yet, so all 139
  occurrences are in `## Unreleased`, which becomes the notes of the first
  release. The script renames only the part above the first released
  section, so it is still correct after a release.
- **History, keep as written (26 files with the token, 177 occurrences):**
  `docs/adr/*`, `docs/research/**`, `docs/reviews/*` and
  `docs/founder-notes.md`. A new ADR records the name and says "`ngt` in
  older ADRs and research means <name>".
- **Keep, because the data is real:** `crates/*/tests/fixtures/**` (host
  answers), and `ngt-sandbox` and `ngt-write-sandbox`. These are real GitHub
  repos that the fixtures and the weekly contract name. If you rename them,
  the contract replays against repos that do not exist.

## 2. The script

```
rename.py --from ngt --to <name> --brand "<Brand>" [--repo owner/repo]
          [--root DIR] [--dry-run] [--inventory] [--allow-dirty]
```

1. It lists tracked files (`git ls-files`). It skips history, fixtures and
   binary files. It refuses a dirty tree unless you give `--allow-dirty`.
2. It applies these text rules in order:
   1. It protects the real repo names.
   2. It decodes each base64 blob. If the JSON in it names `"ngt"`, the
      script renames it and encodes it again.
   3. It changes "next-gen tui (working title)", "ngt (working title)" and
      "next-gen tui" to the brand.
   4. It changes the MCP `.with_title("ngt")` to the brand.
   5. With `--repo`, it changes the repo slug.
   6. It changes `NGT` to `<NAME>`, `ngts` to `<name>s` and `ngt` to
      `<name>`, but only where the token is not part of a longer word.
3. It moves the paths (`git mv`), including the insta snapshot files.
4. It prints a summary: files changed, paths moved and replacements per rule.

`--to` must be lowercase letters and digits. A hyphenated name needs two
more rules: a `_` form for Rust identifiers, and the `_` form again for env
vars.

The rehearsal run made 2,810 `ngt` and 175 `NGT` replacements, 3 plurals,
6 working titles, 4 base64 re-encodes and 1 MCP title, in 376 files. It moved
38 paths. A second run with `--repo` changed 8 repo slugs in 5 files.

## 3. Run log

| Step | Result | What was needed |
|---|---|---|
| Baseline `cargo test --workspace --locked` | 1,343 passed, 0 failed | — |
| `rename.py --to zzrename --brand Zzrename` | 376 files changed, 38 moved | — |
| `cargo metadata --locked` | Passes on the text-edited `Cargo.lock` | — |
| `cargo update -w --offline` | "Locking 0 packages". It only sorts the renamed entries again (218 lines). Without this step, the first cargo run without `--locked` makes a diff. | Run it once after the script. No version changes. |
| `cargo fmt --all` | Changes 70 files: import order (`zzrename_*` now sorts after `tokio`) and new line wraps | Mechanical |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Pass | — |
| `INSTA_UPDATE=no cargo test --workspace --locked` | 177 failures: 172 in `render.rs`, 1 in `cli.rs`, 1 in the binary's `log.rs`, plus summary lines | See below |
| Fix `log::tests::prune_keeps_newest_seven` | It sorts the directory and expects `ngt.…log` before `other.txt`. A name after "other" in the alphabet breaks it. | Not mechanical. Make the test independent of the name (drop `other.txt` before indexing). |
| Fix `the_agent_skill_is_valid_and_names_real_commands` | `line[i + 4..]` is the length of `"ngt "` | Not mechanical. Use `line[i + "ngt ".len()..]`; then the script renames it. |
| `INSTA_UPDATE=always cargo test -p zzrename-tui --test render` | 208 render snapshots rewritten, 0 `.snap.new` left. 4 tests still fail. | Read every changed snapshot (next section) |
| Second pass with `--repo torbenlabs97/zzrename --allow-dirty` | 8 slugs. The update check and its fake release server stay consistent. | — |
| Env compatibility change (section 4) | `clippy` passes. `old_variable_names_still_work_for_one_release` passes, and it fails when either part of the fix is removed. | Written by hand, not by the script |
| Full suite again | 1,340 passed, 5 failed | Listed below |
| `cargo shear`, `cargo fmt --check` | Pass | — |
| `cargo deny check` | Advisories fail: RUSTSEC-2026-0382 (`rustls-webpki`) and one more on `webpki-roots` certificates. **These also fail on `main` at `87a9f33`; the rename did not cause them.** | Already tracked as NEX-198 (a worktree exists for it) |
| `dist plan` | `zzrename-installer.sh`, `zzrename-installer.ps1`, `zzrename-<target>.tar.gz` and `.zip`, binary `zzrename` / `zzrename.exe` | — |
| `dist generate` | No change to `.github/workflows/release.yml`. The workflow does not name the binary. | — |
| Final grep (section 5) | Clean | — |

### The 5 failures that are left (8-letter stand-in)

1. `a_narrow_header_keeps_keys_and_counts_the_rest`: at 80 columns the PR
   view header loses `<j/k> scroll`.
2. `every_view_draws_on_tiny_terminals`: at 40x10 the PR view header cuts
   `<q> quit` to `<q> qu`.
3. `navigation::landed_from_a_pr_view_starts_the_breadcrumb`: at 200
   columns the crumb is cut (`la⋯ed`).
4. `writes::a_dialog_over_the_help_or_the_bar_takes_the_keys`: the test
   pastes `zz` and checks that `zz` is not on the screen. This comes from the
   stand-in name only.
5. `a_terminal_that_never_answers_still_starts_at_once`: the median was
   120 ms against a 100 ms budget while the whole suite ran. It passed 3 times
   out of 3 alone. This is a flake under load, and the rename did not cause
   it.

### Snapshots and name length

The header starts with ` <name> `, and the header gives its room to keys
first. Each letter over 3 takes room from key hints. To find the limit, the
rename and the render tests were run again with names of 3, 4, 5 and 6
letters (`scripts/rename/lengths.sh`). `scripts/rename/snapdiff.py` sorts each changed
snapshot into one of two groups: snapshots where only the name and spacing
changed, and snapshots that need a look.

| Name length | Snapshots changed | Name or spacing only | Need a look | Layout tests |
|---:|---:|---:|---:|---|
| 3 (`qvx`) | 227 | 225 | 2 (the base64 deeplink in the skill install output) | pass |
| 4 | 227 | 208 | 19 (for example, `<L> landed` leaves one header) | pass |
| 5 | 227 | 188 | 39 (`<c> comment` ×10, `<o> open in browser` ×3, crumb cut ×11) | pass |
| 6 | 227 | 183 | 44 | pass |
| 8 (`zzrename`) | 227 | 121 | 106 (`<j/k> scroll` ×30, `<:> command` ×20, crumb cut ×11, …) | 3 fail |

A real name of 3 letters gives a rename that is fully mechanical: there is
no visible change except the name. A name of 4 to 6 letters passes every
test, but some header hints drop at 80 and 200 columns. The founder must
accept this as a UX change. A name of 7 letters or more needs a header
decision. For example, the header could show the name only on wide screens.

## 4. Env var compatibility (one release with the old names)

### Where the environment is read today

User variables:
- `crates/core/src/paths.rs:24`: `Dirs::from_env` (`std::env::var_os`). It
  resolves `NGT_CONFIG_DIR`, `NGT_CACHE_DIR` and `NGT_STATE_DIR` at
  `paths.rs:51-73`.
- `crates/ngt/src/main.rs:81`: `NGT_ACCOUNT`.
- `main.rs:104`: `config::read_only(…, |k| std::env::var(k).ok())`. It reads
  `NGT_READ_ONLY` at `config.rs:129`.
- `main.rs:213`: `config::kitty_keyboard` (`NGT_KITTY_KEYBOARD`,
  `config.rs:106`).
- `main.rs:218`: `update::enabled` (`NGT_NO_UPDATE_NOTIFIER`,
  `update.rs:29`).
- `main.rs:294` and `main.rs:321`: doctor `World { env }`. Doctor reads
  `NGT_READ_ONLY` through it (`doctor.rs:177`).
- `main.rs:370`: `NGT_LOG`. This runs **before** logging starts, as do the
  account and the dirs.

Debug and test variables need no compatibility:
- `main.rs:441` and `main.rs:452`
- `session.rs:381` and `session.rs:538`
- `core/src/timing.rs:67`
- `github/src/auth.rs:182`
- `github/src/contract.rs:738` and `github/src/documents.rs:158`
- `ngt/tests/terminal.rs:887`
- the workflows `ci.yml:94` and `scheduled.yml:60` and `:65`

### The change (tested in the scratch copy)

The code is in `scripts/rename/compat/`. It is applied by
`scripts/rename/compat.py`. Write it after the mechanical pass, in the same PR: the
script would rename the `NGT_` it contains.

- A new `crates/core/src/env.rs` (63 lines). `var(key)` and `var_os(key)`
  read `<NAME>_X` first, then `NGT_X`. `old_name(key)` maps a new name to its
  old name. `old_names_used()` returns the old names this process read.
- 9 call sites change. Each `|k| std::env::var(k).ok()` and each
  `std::env::var("…").ok()` above becomes `env::var`. `Dirs::from_env` uses
  `env::var_os`.
- After `start_logging`, `main.rs` writes one `warn` log line for each old
  name it read: "NGT_X is an old name; it stops working in the next
  release". Most names are read before the log can write, so the lines come
  after it starts.
- **A safety rule:** "new name first" would let `<NAME>_READ_ONLY=0` undo a
  user's `NGT_READ_ONLY=1`. The rule is that the variable can turn
  read-only on, never off. So `config::read_only` reads both names and turns
  it on if either says on.
- A new test: `old_variable_names_still_work_for_one_release` in
  `tests/cli.rs`. Old dir names work, a new name wins over its old name,
  `NGT_READ_ONLY=1` holds against `<NAME>_READ_ONLY=0`, and the log names the
  old variable. When each part of the fix was removed (`paths.rs`, then the
  read-only rule), the test failed.
- Docs to add: `config.md` and `cli.md` get one line ("`NGT_*` names work
  until <next version>"), and `CHANGELOG.md` gets one line.
- Optional: one `doctor` check line. Users do not read the log.
- Removal, one release later: delete `env.rs`'s fallback and the test.

### The data directories (not in the founder's compatibility plan; flag)

After the rename, the binary looks in `~/.config/<name>`,
`~/.cache/<name>` and `~/.local/state/<name>`
(`%APPDATA%`/`%LOCALAPPDATA%\<name>`). An existing user then gets default
sections, loses snoozes, history and prefs, and gets a new cache. **The old
`~/.cache/ngt` still holds private repo data.**

There is no release yet, so the only users are the founder and the testers.
The smallest safe choice is to keep the code unchanged and to add a release
note: move `~/.config/ngt` and `~/.local/state/ngt`, and delete
`~/.cache/ngt`.

If old users must keep working: for one release, when the new config or
state directory does not exist and the old one does, use the old one, and
let `doctor` and the log say "move it". Never move or reuse the cache: it
rebuilds itself.

## 5. Final grep

```
git grep -n -I -P '(?<![A-Za-z0-9])(ngt|NGT)(?![A-Za-z0-9])' -- . \
  ':!docs/adr' ':!docs/research' ':!docs/reviews' ':!docs/founder-notes.md' \
  ':!crates/*/tests/fixtures' | grep -v -E 'ngt-(write-)?sandbox'
```

After the mechanical pass, this finds nothing. After the compatibility
change, it finds only the intentional old names: `core/src/env.rs`, one
comment in `config.rs` and the compatibility test. Allow-list: history docs,
fixtures, `ngt-sandbox` and `ngt-write-sandbox`, and the old names in
`env.rs`, its test and the docs line about the old names.

## 6. Manual steps (the script cannot do these)

These are prose and decisions:
- `AGENTS.md:38` "placeholder prefix … until the name is decided": remove it.
- `docs/handoff-brief.md:7` and the Decisions table row `Name | Open`: set it
  to Decided, with the date.
- `README.md:7` (the GIF comment) and the title.
- The comment at `update.rs:16`.
- A new ADR for the name.
- Re-record the demo GIF (`docs/demo`, NEX-19 item 8).

The two tests that depend on the name:
- `log::tests::prune_keeps_newest_seven`
- `the_agent_skill_is_valid_and_names_real_commands` (`i + 4`)

Fix them on `main` **before** launch day: then the rename stays mechanical.

Snapshots:
- Run `INSTA_UPDATE=always`, then `scripts/rename/snapdiff.py`, and read every
  snapshot that "needs a look".
- With a name of 4 letters or more, accept or fix the lost header hints.

GitHub:
- The history rewrite goes into a new public repo (NEX-19 step 10). Then run
  the script with `--repo <owner>/<repo>` so that `RELEASES_REPO`, the
  `repository` field in `Cargo.toml`, the `gh skill install` line and the
  docs point to it.
- The update check calls `api.github.com/repos/<slug>/releases/latest`. A
  build with the wrong slug gets no update notices.
- Linear's GitHub link and the branch names stay on the private archive
  repo.

Homebrew:
- Create the tap `homebrew-<name>` and its token, and set
  `installers = [..., "homebrew"]` and `tap` in `dist-workspace.toml`. Then
  run `dist generate`.
- The update notice says `brew upgrade <name>`. That works only if no
  homebrew-core formula has the same name; otherwise it needs
  `brew upgrade <owner>/<tap>/<name>`. Check this when you choose the name.
  `ngt` itself is taken in homebrew-core.

crates.io (only if published; the workspace says `publish = false`):
- Order: `<name>-proto`, then `<name>-core`, then `<name>-github`,
  `<name>-cli` and `<name>-tui` (any order), then `<name>-mcp`, then
  `<name>` (the binary).
- Blockers found:
  - the path dependencies in `[workspace.dependencies]` have no `version`;
  - `core/src/skill.rs` has `include_str!("../../../skills/…")` from outside
    the crate, so `cargo publish` cannot package it (move `skills/` or copy it
    into the crate);
  - the licence was open then (NEX-8); ADR 0035 decides it.
- Reserve all seven names at the same time.

MCP clients:
- Users who ran `claude mcp add … ngt -- ngt mcp` (or the Codex, VS Code or
  Cursor lines) must remove that server and add the new one.
- The old `ngt` binary stays in `~/.cargo/bin` when users built it from
  source.
- Say this in the release notes.
- The `skill install` output prints the new lines.

Agent skill:
- Old installs stay in `~/.claude/skills/ngt` and `~/.agents/skills/ngt`, so
  agents see two skills. The release notes must say to remove them.
- Optional: `<name> skill install` could find an old `ngt` directory that
  holds our `.ngt-install.json`, and offer to remove it.
- Publish with `gh skill publish`. Users install with
  `gh skill install <owner>/<repo> <name>@TAG`. The frontmatter `name` must
  equal the directory name, and a test checks this.

Logs and tracing:
- `NGT_LOG=ngt_core=trace` filters by crate target. After the rename, the
  target is `<name>_core`, and an old filter matches nothing without any
  error. Document this next to the old-names line.
- Old `ngt.<day>.log` files are not pruned in the new state directory. They
  stay only if the user moves the old directory.

Local:
- In each checkout or worktree: `cargo clean` or a new target directory.
  Open worktrees under `.claude/worktrees/` must merge the rename. Shell
  aliases or habits that call `scripts/run-ngt` must change to the new
  script name.

## 7. Effort

| Work | Estimate |
|---|---|
| Prep PR on `main` before launch: the 2 tests that depend on the name, and this procedure as a doc or script | 1 h |
| Launch day: script, `cargo update -w`, fmt, clippy, tests | 20 min (build and test about 8 min) |
| Snapshot review: about 5 min for 3 letters; 30 to 60 min for 5 to 6 letters | 5–60 min |
| Env compatibility code, test, docs (copy from `compat/`) | 1 h |
| Prose edits, ADR, CHANGELOG line | 45 min |
| PR, CI, merge | 1 h |
| Manual steps outside the repo (repo, tap, skill publish, crates.io names, release notes) | 2–4 h |
| **Total** | **about 1 working day**, plus a header decision if the name has 7 letters or more |

## Risky parts

1. **Name length changes the TUI header.** This is the only part that is not
   mechanical. It costs 0 hints at 3 letters, and hints and the crumb at 5 to
   6 letters. At 8 letters, 3 layout tests fail.
2. **The data directories move with the name.** Without a fallback or a
   release note, users lose their config and state, and a private cache stays
   on disk.
3. **`READ_ONLY` with two names.** The rule "new name first" would unlock
   writes. Read both names and turn read-only on if either is on.
4. **Base64 in the Cursor deeplink.** A text replace does not change it. The
   script handles it. The tests and the 2 snapshots catch a miss.
5. **Real repo names that hold `ngt`** (`ngt-sandbox`). If you rename them,
   the fixtures and the weekly contract break. The script protects them.
6. **Insta snapshot files are named after the crate.** If you do not move
   them, all 24 count as new and fail.
7. **`NGT_LOG` crate targets** stop matching without any error.
8. **MCP client configs and skills already installed** are outside the repo.
   Only the release notes reach them.
9. **Not from the rename:** `cargo deny` advisories fail on `main` today
   (RUSTSEC-2026-0382). NEX-198 already tracks it.
