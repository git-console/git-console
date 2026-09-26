# 0020. jiff for local times in views

Date: 2026-09-26
Status: Accepted 2026-09-26 by the founder (NEX-49).

## Context
`:activity` groups events by local day and shows local clock times
("Today 10:42"). Every time ngt stores is UTC (ADR 0004); a view must
convert to the user's time zone, correctly across daylight saving. Rust's
standard library has no local time zone.

## Decision
Depend on `jiff` 0.2.37 with its default features, in `crates/tui` only.
The TUI loads the system time zone once, off the render path, before the
first frame; views convert UTC milliseconds with it. Core and the cache
stay in UTC.

## Why
- It reads the system time-zone database (`/etc/localtime` and
  `/usr/share/zoneinfo` on Unix; bundled on Windows) and applies DST
  rules, so a time is right in March and in October.
- Pure Rust, `Unlicense OR MIT`, maintained by the author of ripgrep.
- `time` is already in the build through a dependency, but its local
  offset lookup refuses to run in multi-threaded programs, and a fixed
  offset read at start is wrong after a DST change.
- Relative ages alone ("3h ago") cannot say which day an event was on.

## Consequences
- One new crate (plus `jiff-tzdb-platform` on Windows).
- `landed` and CI views reuse it.
