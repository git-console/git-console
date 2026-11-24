# Notes for agents: crates/cli

The rules are in the root `AGENTS.md`; read it first. These notes hold
for work in `crates/cli`. Add a note here when you learn something about
this part that the next agent needs. Keep it short, factual and
actionable.

## Learned so far
- `--after` and `--limit` are global flags (`Cli` in
  `crates/cli/src/lib.rs`): a command that pages (`pr threads`, `xray
  pr`) reads them in `ngt_cli::run` and refuses the ones it does not
  take. An MCP read that can pass 64 KiB needs a paging argument; the
  refusal names only the tool's own arguments (`too_large_remediation`,
  NEX-228). `xray pr` cursors bind to the head, the last oid printed and the
  detail's read time: positions shift under one head after a retarget.
- `serde_json::Value`'s `Display` ignores width and alignment:
  `format!("{:>3}", v["n"])` does not pad. Take the number out first.
- Every command of the grammar runs in the shell since `ci` and `ci
  <PR>` did (NEX-403): no CLI command returns `not_implemented` now.
  A test that needs a command that fails without a cache uses `ngt ci
  <PR>` (no cache and no token: `auth`, 3).
- The feed flags live in `FeedFlags` (flattened into `Cli`, global and
  hidden on the root). `place_feed_flags` gives every command its own
  copy, shown only where `feed_flags_of` says it takes the flag (NEX-224).
  A new command or a new feed flag on a command: add it to
  `feed_flags_of` and to `COMMANDS` in the tests. The copies are not
  `global`, so a group's copy hides the root's flag from the commands
  under it: each command needs its own copy, or it stops parsing the
  flag (`every_command_still_parses_every_feed_flag` catches it).
- `Source::config_not_found` comes from the cache in every run
  (`config_repos_not_found`, NEX-312), never only from this run's world
  sync: a run without `--sync` must know what an earlier sync learned.
  A fact a later run needs goes into the cache, not into `Source` alone.
- Whether a feed's `--repo` is read comes from `RepoAsked::of` in core
  (NEX-362), the rule the TUI's feeds use too (NEX-337). `repo_scope`
  only turns it into `meta` fields and words: change the rule in core,
  never in the CLI.
- `xray compare` (NEX-345) parses its two versions and its cursor in
  `run`, before `source`: a bad argument is `usage` (2) and reads
  nothing, also with `--sync`.
- A new command gets 1 to 3 examples in `after_long_help` (NEX-245):
  `every_command_has_examples_that_parse` parses each one. A review
  write shows the dry run, then `--confirm PLAN_ID`. Never `after_help`:
  the TUI bar's short help would show `ngt …` lines.
- A new command that names one PR goes into `Command::pr_arg_mut`
  (bare numbers take their repo from `GH_REPO` or the folder, NEX-245),
  and its meta gets `repo_from` (`feeds::note_repo_from`). One that
  names one issue goes into `IssueCommand::issue_arg_mut` (NEX-425).
- A flag that takes a filter line needs `allow_hyphen_values = true`
  (NEX-414: `--filter -is:bot`). Parse it in `run`, before `source`, so a
  bad line is `usage` (2) and reads nothing, also with `--sync`. A feed
  page with a filter reads on in core, in one transaction
  (`read::picked_events`): a filter over a page already cut gives empty
  pages. `cli.rs`'s `filter_keeps_the_rows_the_view_keeps` compares the
  shell with the TUI's screen: add a new field's line there.
- A person's stderr may get a `warning:` line before the command runs
  (an unknown config key, NEX-245); an agent's or a pipe's never does:
  agents parse stderr as one JSON error.
