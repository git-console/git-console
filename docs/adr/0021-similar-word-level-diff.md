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
  Levenshtein pairing is a possible later step. (Done in NEX-155; see the
  note.)

## Note, 2026-10-04 (NEX-155)

- Runs of unequal length now pair by likeness, as delta does: each
  removed line, in order, takes the first later added line that is at
  least half the same. Equal runs still pair line by line. The search
  compares at most as many line pairs as the block has lines.
- Spaces no longer count as the same: shared indent made a comment look
  like the code below it. A cheap bound (the tokens both lines hold)
  turns most unlike pairs away before the diff.
- Measured (release, Apple silicon), 20,000 changed lines in the worker:
  equal pairs 42 ms; blocks of 3 against 4, alike 39 ms, unlike 48 ms
  (168 ms without the bound).
- Changed words are reversed in the line's own red or green, not in the
  syntax colour of the token (ADR 0022 note).

## Note, 2026-10-25 (NEX-233): line counts between two versions

Founder decision (2026-10-24): line counts and line diffs between two
blobs use `similar`; no new crate.

- Compare two versions of a PR (part 2): when the history was rewritten
  (an amend or a squash) on one merge base, GitHub has no counts, so
  core counts each file's lines from its two blobs with
  `capture_diff_slices_deadline` (Myers) over lines with their newline,
  as git counts them. It runs on the blocking pool, in the session's
  background lane, five files (one blob query) a step.
- A pair that takes longer than 1 s is "too slow to count": a diff cut
  by its deadline is not the smallest, and its counts would be wrong.
  The time depends on the machine's load, so this is not stored: the
  next open counts the pair again (review of #277).
- Measured (release, Apple silicon, 2026-10-25): ratatui's `block.rs`
  (82 KB each side) took 69 µs and gave git's `--numstat` (+17 −8). A
  580 KB file with one line in ten changed took 39 ms; with every line
  changed it reached the 1 s deadline ("too slow to count").
- The line diff between versions (part 3). A plain push shows
  GitHub's patch of the file and its counts, the numbers the compare's
  row shows. An amend or a squash has no GitHub patch: it uses the same
  crate, Myers over lines with their newline, so its counts are the
  ones the compare stores for that file. The runs of changes are then
  moved as git's `xdl_change_compact` moves them (with its default
  indent heuristic); moving keeps the counts. Myers in `similar` breaks
  ties unlike git's xdiff, so on larger edits the hunks and counts can
  differ from `git diff`: the review of #283 found 8 of 14 real pairs
  equal, and the others equal to `git diff --minimal` (table.rs +365
  −283 against git's +366 −284). Hunks have 3 lines of context and
  git's `@@` ranges, without git's section text. A diff past 3 s is
  "too slow to diff". Measured (release, Apple silicon, 2026-10-26):
  two 512 KB files with one line in ten changed, 29 ms to rows; their
  syntax colour 3.5 s more, painted off the UI loop and sent after the
  rows.

## Note, 2026-10-27 (NEX-247): a patch of patches after a rebase

Founder decision (2026-10-27): after a rebase the versions diff shows the
PR's own change at each version as a patch of patches, like `git
range-diff`; no new crate.

- Each version's change is GitHub's patch of its merge base and its head
  (review of #294: GitHub's counts and renames, never a blob diff of a
  path that may be missing). The two patches are diffed with
  `capture_diff_slices_deadline` and git's compaction, over their lines
  as text with their mark (`+`, `-`, ` `). A hunk's start compares as
  `@@` and GitHub's section text, without its numbers: a new base moves
  them, and `git range-diff` drops them too. Three lines of context
  around each place where the two patches differ; the rest fold.
- That diff has the 3 s deadline; past it the file is "too slow to
  diff".
- The compare's counts after a new base are GitHub's counts of each
  patch, so they equal the patch of patches' own and never hold the
  base's lines.
- Checked against `git range-diff` 2.50 on cli/cli#14768 (four real
  blobs): the same lines, marks and function names, without git's file
  names. Measured (release, Apple silicon, 2026-10-27): the patches of
  four 512 KB texts with one line in ten changed, 36 ms to rows; their
  syntax colour 3.1 s more, off the UI loop.
