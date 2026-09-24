# Security policy

The project is private and pre-alpha. No version is supported yet.

## Reporting a vulnerability
Do not open a public issue. Once the repository is public, use GitHub's
"Report a vulnerability" button (private vulnerability reporting). Until then,
contact the maintainer directly.

## What we treat as security issues
- Token exposure in logs, errors, config or crash reports.
- Host content (PR titles, bodies, comments, CI logs) that the tool executes,
  or passes to an agent without an untrusted-content tag.
- A write to a host without explicit confirmation, or a bulk write without
  a dry-run.
- Requests sent with the token to a host other than the configured one.
