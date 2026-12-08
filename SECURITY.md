# Security policy

The project is private and pre-alpha. No version is supported yet.

## Reporting a vulnerability
Do not open a public issue. Once the repository is public, use GitHub's
"Report a vulnerability" button (private vulnerability reporting). Until then,
only collaborators can read this repository: send the report to the
maintainer, @torbenlabs97 on GitHub, directly, not in a shared channel.

## What we treat as security issues
- Token exposure in logs, errors, config or crash reports.
- Host content (PR titles, bodies, comments, CI logs) that the tool executes,
  or passes to an agent without an untrusted-content tag.
- A write to a host without explicit confirmation, or a bulk write without
  a dry-run.
- Requests sent with the token to a host other than the configured one.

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
