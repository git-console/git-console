# CLI contract

The living contract of the headless CLI. ADR 0011 records why it looks like
this; this file says what it is now. Field names, codes and exit statuses are
additive-only after 1.0.

## Output

- Human text on a terminal. JSON when `--json` is given or stdout is not a
  terminal.
- Results go to stdout, errors to stderr. A closed stdout pipe
  (`ngt doctor | head -3`) is not an error.
- An error is one JSON object on stderr:
  `{"error":{"code":"auth","message":"…","remediation":"…"}}`.
  `remediation` is absent when there is no fix to suggest.
- Nothing prints a token. Host text (titles, bodies) is untrusted and has its
  control characters removed in human output.

## Exit statuses

| Status | Code | Meaning |
|---|---|---|
| 0 | | Success |
| 1 | `config`, `io`, `cache`, `network`, `host`, `not_implemented`, `internal` | Other error |
| 2 | `usage` | Bad command line |
| 3 | `auth` | No token, or the host refused it |
| 4 | `not_found` | |
| 5 | `rate_limited` | |
| 6 | `refused_write` | A write without `--confirm` |
| 101 | | Crash; the message names the log |
| 128 + n | | Stopped by signal n (TUI) |
| 130 | `interrupted` | |

## Command grammar

One grammar for the CLI and the TUI's `:` bar (brief, "Command grammar";
`crates/core/src/grammar.rs`). `ngt <command> --help` and `:<command> --help`
show the same text.

| Command | TUI `:` bar | CLI |
|---|---|---|
| `pr list [--needs-review \| --section <TITLE>]` | Shows the list: the section with that title (any case), or the one with the default review-request query | not implemented yet |
| `pr show <PR>` | Opens the PR. From the cache, else fetched from the host (1 GraphQL point) and stored | not implemented yet |
| `sync` | Syncs the section on screen now, like `r` | not implemented yet |
| `doctor [--online]` | Says to run it in a shell | see below |
| `activity [--repo R] [--actor LOGIN] [--type T]… [--since WHEN]` | Opens the feed of my world's events (also `a`). `T`: push, force-push, merge, branch (branch events show only when asked). `WHEN`: `30m`, `12h`, `7d` (default) or `last` (since I last looked), at most 90 days | not implemented yet |
| `landed [--repo R] [--since WHEN]` | Opens what landed on my world's default branches (also `L`): each commit with its PR (`#n`, `direct`, or unknown), its CI (pass, fail, running, cancelled, no runs, unknown) and the first release that holds it (a tag, `unreleased`, `no releases`, or unknown). Enter opens the commit's PR. On a red commit, a footer says per red workflow what changed since it was last green. `WHEN`: `30m`, `12h`, `1d` (default) up to `30d` | not implemented yet |

`<PR>` is `owner/repo#123` (the account's host), a PR URL
(`https://github.com/owner/repo/pull/123`, any tail such as `/files`), or a
stable ID (`pr:gh:<repo_id>:<number>`). A URL of another host is refused;
the account's token is never sent to it. A stable ID must be in the cache.

The TUI bar adds `q` and `quit`, and the aliases of `docs/specs/config.md`.
A command that does not parse shows the error under the bar, with clap's
suggestion when it has one; the text stays. Lines that ran are the bar's
history: per account, in `<state dir>/history/<host>-<user id>` (0600),
newest 500, no duplicates.

## `ngt doctor [--online]`

Checks the setup and prints what a bug report needs (NEX-23). It changes no
cache and no config: caches are opened read-only, never migrated or
rebuilt. Like every command, it writes its own lines to the log. Offline by
default. `--online` makes one small GraphQL call per token (the same call the
TUI makes at start) to learn whose token it is and its scopes.

Doctor runs even when the config file is broken, and reports it; every other
command stops at a broken config.

Exit status: 0 when no check failed, else the status of the first failed
check's `code`. Warnings never change the exit status.

JSON fields:

| Field | Meaning |
|---|---|
| `version`, `os`, `arch` | Build and platform |
| `paths` | `config_file`, `cache_dir`, `state_dir`, `log_dir` |
| `config` | `exists`, `error` (a problem), `unknown_keys` |
| `selected_account` | `--account` or `NGT_ACCOUNT`, as `login@host` |
| `last_account` | The account of the last TUI session |
| `gh` | `installed`, `version` |
| `hosts[]` | `host`, `token_source` (`GH_TOKEN`, …, or `gh`), `token_error`, `gh_active_login`, `check` |
| `accounts[]` | `account`, `cache` (`path`, `bytes`, `schema`, `sections[]`, `error`), `token_source`, `token_error`, `check` |
| `…sections[]` | `section`, `last_synced_at_ms`, `last_attempt_at_ms`, `last_error_code` (UTC ms, ADR 0004) |
| `…check` | With `--online`: `ok`, `login`, `scopes`, `error` |
| `online` | Whether the online checks ran |
| `checks[]` | `id`, `status` (`ok`, `warn`, `fail`), `message`, `remediation`, `code` (failed checks only) |
| `ok` | No check failed |

A problem is `{code, message, remediation}`, as in an error.

Check IDs: `config`, `token:<host>`, `gh`, `cache` (no accounts) or
`cache:<account>`, `online:<host>`, `online:<account>`.

Rules:
- A missing or rejected token fails only on the host a session would use:
  the selected account's host, else the last account's, else github.com.
  On other hosts it warns.
- A missing gh warns: environment variable tokens still work.
- An unreadable cache fails. A cache from an older or incompatible version,
  or a failed last sync, warns.
- A classic token without the `repo` scope warns: private repositories stay
  hidden. Fine-grained tokens list no scopes and are not judged.

The output holds the login and local paths. Human text shows the home
directory as `~`.
