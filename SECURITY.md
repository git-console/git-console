# Security policy

Only the newest release gets security fixes. Update before you report, if
you can.

## Reporting a vulnerability
Do not open a public issue. Use the "Report a vulnerability" button on the
repository's Security tab: only the maintainers see the report. If you
cannot see the button, write to @torbenlabs97 on GitHub and ask for a
private way to send it.

Say what an attacker controls, what they gain, and how to see it: the
version (`ngt --version`), the system, and the steps. Use a repository of
your own to show it. Take tokens and private text out of logs and
screenshots.

One person maintains this project. You get an answer as soon as that
person can give one, a fix in a release, and credit in the advisory if you
want it. There is no bounty.

## What we treat as security issues
- A token in a log, an error, the config, the cache or a crash report.
- A token that goes to a host it is not for.
- Text from GitHub (titles, bodies, comments, branch names, CI logs) that
  ngt runs, that reaches the terminal as an escape sequence, that passes
  for ngt's own words, or that reaches an agent without the mark that says
  it is untrusted.
- A write to GitHub that nobody confirmed, or that does something other
  than the dialog or the dry run said.
- A file, a program or a config from a repository you look at that ngt
  runs or trusts.
- A release file that does not match its checksum or its signed
  provenance. `gh attestation verify` checks the second.

Not a security issue: what a process that already runs as you can do. It
can read your files and your `gh` login without ngt.

The threat model, with each control and its known limits, is in
`docs/specs/threat-model.md`.

## No telemetry

ngt sends no usage data, crash reports or analytics. It gets its token from
`gh`, and gh sends usage telemetry by default since v2.91; ngt runs every gh
command with `GH_TELEMETRY=0` and `DO_NOT_TRACK=1`, so gh sends none either
(see `gh help environment`).

The TUI asks GitHub once a day whether a newer ngt was released: one GET
with no token and no identifiers, off with `NGT_NO_UPDATE_NOTIFIER` or
`DO_NOT_TRACK`, never in the CLI or CI (`docs/specs/config.md`).

## Local data
- The cache stores titles and bodies of private repos you can read. It lives in
  `${XDG_CACHE_HOME:-~/.cache}/ngt` (Linux and macOS) or
  `%LOCALAPPDATA%\ngt\cache` (Windows). Logs live in the state directory:
  `${XDG_STATE_HOME:-~/.local/state}/ngt` or `%LOCALAPPDATA%\ngt\state`.
- Directories are created 0700 and database files 0600 on Unix.
- The cache is not encrypted. Anyone who can read these files already runs as
  you and can run `gh auth token`. Use disk encryption (FileVault, BitLocker,
  LUKS) to protect a lost or stolen device.
- The token is never written to the cache, config or logs.
- The cache belongs to your account, not to one token. A command that
  reads only the cache checks no token, and two tokens of one account
  can share a cache. A read-only agent (`ngt mcp` without
  `--allow-writes`) can read everything that your own sessions synced.
  To give an agent less, give it its own `NGT_CACHE_DIR`,
  `NGT_STATE_DIR` and `GH_TOKEN`. To protect against a process that
  runs as you, use another OS user. See T5 in
  `docs/specs/threat-model.md`.
