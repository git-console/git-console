# Security policy

Only the newest release gets security fixes. Update before you report, if
you can.

## Reporting a vulnerability
Do not open a public issue. Use the
[private report form](https://github.com/git-console/git-console/security/advisories/new):
only the maintainers see the report. If it does not open, write to
@torbenlabs97 on GitHub and ask for a private way to send it.

Say what an attacker controls, what they gain, and how to see it: the
version (`gic --version`), the system, and the steps. Use a repository of
your own to show it. Take tokens and private text out of logs and
screenshots.

One person maintains this project. You get an answer as soon as that
person can give one, a fix in a release, and credit in the advisory if you
want it. There is no bounty.

## What we treat as security issues
- A token in a log, an error, the config, the cache or a crash report.
- A token that goes to a host it is not for.
- Text from GitHub (titles, bodies, comments, branch names, CI logs) that
  Git Console runs, that reaches the terminal as an escape sequence, that
  passes for Git Console's own words, or that reaches an agent without the mark
  that says it is untrusted.
- A write to GitHub that nobody confirmed, or that does something other
  than the dialog or the dry run said.
- A file, a program or a config from a repository you look at that Git Console
  runs or trusts.
- A release file that does not match its checksum or its signed
  provenance. `gh attestation verify` checks the second.

Not a security issue: what a process that already runs as you can do. It
can read your files and your `gh` login without Git Console.

The [threat model](docs/specs/threat-model.md) has each control and its known
limits.

## No telemetry

Git Console sends no usage data, crash reports or analytics. It gets its token
from `gh`, and gh sends usage telemetry by default since v2.91; Git Console
runs every gh command with `GH_TELEMETRY=0` and `DO_NOT_TRACK=1`, so gh sends
none either (see `gh help environment`).

The TUI asks GitHub once a day whether a newer Git Console was released: one GET
with no token and no identifiers, off with `GIC_NO_UPDATE_NOTIFIER` or
`DO_NOT_TRACK`, never in the CLI or CI (`docs/specs/config.md`).

## Local data
- The cache stores titles and bodies of private repos you can read. It lives in
  `${XDG_CACHE_HOME:-~/.cache}/gic` (Linux and macOS) or
  `%LOCALAPPDATA%\gic\cache` (Windows). Logs live in the state directory:
  `${XDG_STATE_HOME:-~/.local/state}/gic` or `%LOCALAPPDATA%\gic\state`.
- Directories are created 0700 and database files 0600 on Unix.
- The cache is not encrypted. Anyone who can read these files already runs as
  you and can run `gh auth token`. Use disk encryption (FileVault, BitLocker,
  LUKS) to protect a lost or stolen device.
- The token is never written to the cache, config or logs.
- The cache belongs to your account, not to one token. A command that
  reads only the cache checks no token, and two tokens of one account
  can share a cache. A read-only agent (`gic mcp` without
  `--allow-writes`) can read everything that your own sessions synced.
  To give an agent less, give it its own `GIC_CACHE_DIR`,
  `GIC_STATE_DIR` and `GH_TOKEN` (next section). To protect against a
  process that runs as you, use another OS user. See T5 in
  `docs/specs/threat-model.md`.

## A token for an agent
Use a fine-grained token (GitHub: Settings, Developer settings, Personal
access tokens). Then GitHub itself limits what the agent can read and
refuses every write, also with `--allow-writes`.

- **Repository access:** "Only select repositories", and only those the
  agent works on. "Public repositories" shows it no private repo.
- **Permissions:** Contents, Issues, Pull requests, Actions and Commit
  statuses, each "Read-only". Add nothing else.
- **Expiration:** a short one.

Give it to the agent in `GH_TOKEN`, with its own `GIC_CACHE_DIR` and
`GIC_STATE_DIR`: two empty folders that only the agent uses. Set the
three variables where the agent starts, for example from a password
manager, and make sure that the MCP client passes them on to its server.
Do not write the token in the client's config file.

When the agent works on public repos, start its server with `gic mcp
--trusted-only` (new after 0.1.0). Then it gets no title, description, comment, commit
message or log by people outside the repo: such a text can hold an order
to the agent. Names (branches, paths, logins) stay.

GitHub offers no permission to read check runs with such a token. In a
private repo, Git Console shows the state of the CI, but not the single
checks: it marks them as not known. Public repos are not affected.
