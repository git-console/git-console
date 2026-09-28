# 0021. similar for word-level changes in diffs

Date: 2026-09-27
Status: Accepted 2026-09-27 by the founder (NEX-47). Syntax colour is a
separate decision (NEX-71).

## Context
Readers ask for word-level changes in a diff more than for syntax colour
(gitui #358: 40 reactions, against 1 for #2997; doc 18). A changed line
shows as a removed and an added line; the reader has to find the
difference by eye. git's `diff-highlight` marks the changed words in
reverse video, which needs no colour.

## Decision
Depend on `similar` 2.7.0 with no default features, in `crates/core`
only. Core pairs a run of removed lines with a following run of added
lines of the same length, splits code into tokens (identifier runs and
single signs), and diffs the tokens with Myers. A pair that is less than
half the same, or a line over 400 characters, marks nothing. The TUI
finds the changes once, when a diff arrives, and draws them in reverse
video.

Amended (NEX-109): core finds the changes, in `diff::rows::DiffRows`,
which the session builds in a blocking worker when it reads the diff. A
20,000-line diff took about 21 ms on the UI loop, more than a frame; the
view now only swaps the rows in (microseconds).

## Why
- Already in `Cargo.lock` (through insta): no new code to vet. Measured on
  this binary (release, stripped): +68 KB (9.00 → 9.06 MB); start time
  unchanged. Apache-2.0; maintained by the author of insta.
- Reverse video works with `NO_COLOR`, in the ascii icon set, and on light
  and dark backgrounds.
- A worst-case diff (5,000 lines, two in three changed in place) builds
  in about 6 ms on arrival; keystrokes stay at 0.4 ms (release frame
  budget test).

## Consequences
- One crate. similar 3.x exists; staying on 2.7 keeps one version, the one
  insta uses.
- Runs of unequal length do not pair (as in diff-highlight); delta's
  Levenshtein pairing is a possible later step.
