# 0020. jiff for local times in views

Date: 2026-09-26
Status: Accepted 2026-09-26 by the founder (NEX-49).
Amended 2026-11-27: jiff 1, see the note at the end.

## Context
`:activity` groups events by local day and shows local clock times
("Today 10:42"). Every time ngt stores is UTC (ADR 0004); a view must
convert to the user's time zone, correctly across daylight saving. Rust's
standard library has no local time zone.

## Decision
Depend on `jiff` 1 (first 0.2.37) with its default features, in
`crates/tui` only.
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

## Amended 2026-11-27: jiff 1 (#810)
ngt moves to jiff 1.0.1, the newest 1.x release more than 7 days old
(the cooldown in `.github/dependabot.yml`). The features stay the
defaults. The breaking changes that touch ngt:
- `Zoned` is now `ZonedDateTime`, and `Timestamp::to_zoned` is now
  `Timestamp::to_zoned_datetime`. Only the names change.
- `Timestamp - Timestamp` gives a `SignedDuration`, not a `Span`.
  ngt does not subtract timestamps; it calls `duration_since`, which
  did not change.
- MSRV is Rust 1.85. The pinned toolchain is newer.

The other breaking changes (`ToSpan` is sealed, `Offset::saturating_add`
and the conversion to `SystemTime` can fail, `iso_week_date` takes
`&self`, strftime's `Custom` is a trait object) touch no code in ngt.

The time-zone lookup (`TimeZone::try_system`), the RFC 3339 parser and
printer, and the strftime directives ngt uses (`%H %M %S %-d %b %Y %a`)
give the same output. A probe printed 112 million cases with both
versions: every 7 minutes from 1990 to 2060 and around every DST change,
in 15 IANA zones, the system zone and 6 fixed offsets, plus GitHub-style
timestamps. No value differed.

On Windows, jiff reads a bundled time-zone database. It moves from
IANA 2026c to 2026f, so Windows gets the newer rules. Unix reads the
system database, as before.
