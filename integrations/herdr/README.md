# Git Console for herdr

A [herdr](https://herdr.dev) plugin. It puts Git Console's counts on each agent
pane, so the Agent sidebar shows what waits for you in that agent's
repo:

```
claude  api-gateway
  #4815 ci pending · 2 to review · 4m old
```

- `$gic`: the PR of the agent's branch with its CI (when the branch has
  an open PR of yours), the PRs in that repo that wait for your review,
  and how old Git Console's data is.
- `$gic_ci`: that PR's CI as one word (`success`, `failure`, `pending`,
  `error`, `unknown`), or `none` when the branch has no PR of yours. Use
  it in a style rule.

The counts are read again when herdr starts, when an agent starts or
ends a turn, and on the action "Git Console: read the counts again". Each count
goes away after 30 minutes without a new read. The popup `gic` opens
Git Console's TUI.

## What it needs

- Git Console, logged in through `gh auth` as usual, with a cache: run the
  Git Console TUI (or `gic sync`) to fill it and keep it fresh. The plugin
  reads the cache only.
- `jq` and `git` on `PATH`.
- herdr 0.9.5 or later, on Linux or macOS.

## Install

```sh
herdr plugin install git-console/git-console/integrations/herdr --ref v0.1.2-rc.1
```

From a checkout: `herdr plugin link integrations/herdr`.

Then add the tokens to the Agent sidebar in herdr's config, for example:

```toml
[ui.sidebar.agents]
rows = [["state_icon", "machine", "workspace", "tab"], ["agent"], ["$gic"]]
```

## What it sends, and what it does not

- **Counts and fixed words only.** A token holds numbers, Git Console's own CI
  words and fixed text. No PR title, body, comment, login, branch or
  repo name goes to herdr.
- **No token.** The plugin never reads or passes a GitHub token. Git Console
  finds its own, as always.
- **No GitHub API point.** It runs `gic next --json` and `gic pr list
  --mine --json` without `--sync`: cache reads.
- **No shell on data.** herdr runs the script without a shell (argv).
  The script passes every value to herdr and Git Console as an argument. It cuts
  `owner/name` from the folder's `origin` remote and runs nothing from
  it.
- **Unknown is not 0.** When Git Console cannot read its cache, the pane says
  "no data from Git Console", never "0 to review". A count whose list
  Git Console never synced is `?` (`PR ? · ? to review · age unknown`).
- **Pane IDs are checked.** An ID that is not letters, digits and
  `:_.-` (starting with a letter or digit) is skipped, so none can read
  as an option.

## How it finds the repo

For each pane that `herdr agent list` gives, it takes the folder of the
agent's process (`foreground_cwd`, else `cwd`), its `origin` remote
(`owner/name`, any host) and its branch. A pane whose folder has no
`origin` gets no counts.

## Limits

- Not checked in a live herdr: the tests run the script with a stand-in
  `herdr` and recorded `gic` output (`tests/`). The shape of `herdr agent
  list` follows herdr's docs (fields `pane_id`, `cwd`,
  `foreground_cwd`); the script reads every object with a `pane_id`,
  wherever the list is. The event name `pane.agent_status_changed` is
  herdr's socket event; that a plugin's `[[events]]` takes it was not
  checked.
- Git Console's counts are account-wide reads cut to one repo: a PR in a fork
  counts under the fork's name.
- One refresh at a time; another one that starts meanwhile does nothing.
  The lock is in herdr's state folder for the plugin, else in
  `XDG_RUNTIME_DIR`, else in a folder of your own in `TMPDIR`
  (`gic-herdr-<uid>`, 0700). A lock older than 2 minutes is taken over
  only when its run has ended.
- A folder whose path holds a tab or a `\` is not found: that pane's
  counts are cleared.
