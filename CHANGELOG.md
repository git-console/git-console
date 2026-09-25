# Changelog

All notable changes are listed here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Each PR that changes behaviour adds a line under "Unreleased". The release
tool copies the matching section into the GitHub release notes.

## Unreleased

### Added
- Project skeleton: Cargo workspace, CI, docs and ADRs.
- One `ngt` binary: headless commands, or the TUI on a terminal.
- TUI app shell: a placeholder list view, Enter to open, Esc to go back, `q` or
  Ctrl-C to quit. The header shows the active keys. `icons = "ascii"` also
  draws ASCII borders. SIGTERM, SIGHUP and SIGINT quit and restore the terminal.
- JSON errors with stable codes and exit statuses; XDG paths; `config.toml` with
  unknown-key warnings; daily log files; crash handling that points to the log.
- Local cache per account (SQLite): stable PR IDs, section membership, review
  and CI details with their age, full-text index, 30-day retention.
- GitHub client: token from GH_TOKEN or the gh CLI, one GraphQL search per
  section page with review and CI state, strict mapping, rate-limit waits,
  retries on server errors, never follows redirects.
- The review queue: `ngt` on a terminal lists the pull requests that request
  your review, with CI and review state, ages and sync freshness. Enter opens
  one, Esc goes back, r syncs. The cached list paints before any network call;
  a failed sync keeps the data on screen, marked stale, with its age.
- `ngt doctor [--online]`: checks the config, token source, gh, and every
  cached account with its sync age; runs even with a broken config. JSON when
  piped. Never prints a token and never changes a cache.
- A section larger than the list shows "1000 of 2000", not "1000".
- Speed gates in CI: cold start, keystroke to repaint (instruction caps and
  wall time), sync markers, and a terminal smoke test, also inside tmux.
- The review queue syncs every 60 s while the TUI runs. `r` also retries a
  failed connect. Presses of `r` during a sync add only one more sync.
