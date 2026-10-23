# Diff view and highlighting

Date: 2026-09-25. For NEX-29. Evidence: **H** primary source or code,
**M** reputable secondary, **L** unverified claim.

## 1. Diff source (checked on a sandbox PR with every shape)

- REST `GET /repos/{o}/{r}/pulls/{n}/files`: per file `status`,
  `previous_filename` (renames), `additions`, `deletions`, `patch` (unified
  hunks only). 100 per page, at most 3,000 files. ETags; REST `core`
  bucket. **H**
- No `patch` for binary files (0 changes) and for large ones (80,000
  changed lines in the sandbox). The counts tell which. **H**
- `Accept: application/vnd.github.diff` returned the whole 1.6 MB diff in
  one answer, without per-file structure. Not used. **H**
- GraphQL has no patches. **H**
- The diff depends on the head and base commits: store it per pair, fetch
  again only when the pair changes. Read the head before and after the
  pages; a moved head fails the fetch instead of mixing two versions.
- Requests of one diff (NEX-217, 2026-10-23): GraphQL
  `repository.pullRequest(number:) { headRefOid baseRefOid baseRefName
  changedFiles }` (1 point) before and after the file pages. It gave the
  same values as REST `GET pulls/{n}` and is faster: a whole diff of a
  small cli/cli PR took a median of 1,168 ms against 1,828 ms with two
  REST reads (32 interleaved runs, 4 PRs). The fields are on every host,
  GitHub Enterprise Server 3.19 to 3.22 too. **H**
- The open PR's diff is fetched ahead, in the background lane, after its
  detail read (or at once on open when the stored detail is fresh, as
  the list's prefetch leaves it), never while the user's own fetch of it
  runs, when it changes at most 100 files (one page) and no rate
  limit holds (NEX-217, founder 2026-10-23: "prefetch on open"). `d` then
  shows it in about 30 ms; a PR with more files (314 on cli/cli#14035)
  waits for its pages (3.3 s). **H**

## 2. How other tools highlight diffs

| Tool | Highlighter | Hunk context | Word-level changes |
|---|---|---|---|
| delta 0.19 | syntect (onig), bat assets | fresh state per hunk; wrong colours in multi-line strings (#117, open since 2020) | yes (Levenshtein pairing) |
| tuicr 0.27 (Rust, ratatui) | syntect + two-face | old and new streams per file; skips container grammars | no |
| octorus (Rust) | tree-sitter, syntect fallback | patch text only; plain view first, highlight in background | no |
| hunk (9.4k stars) | Shiki in a worker | full source when it has it | yes |
| difftastic | tree-sitter, structural | full files only | structural |
| gitui | plain red/green in diffs | — | requested since 2020 (#358, 40 reactions) |
| lazygit | none; pipes to delta or difftastic | — | via delta |
| Zed, GitHub | full-file highlighting | full file | yes |

**H** for all rows (source code or docs read on 2026-09-25).

## 3. What readers value

Word-level change highlighting is asked for more than syntax colour in
diffs (gitui #358: 40 reactions; diff syntax colour #2997: 1). git's
`diff-highlight` shows changed words in reverse video, which works without
colour. **H/M**

## 4. Measurements (release, Apple M-series)

- syntect 5 `default-fancy`: load 3 ms; about 70 µs per line; 50 visible
  lines about 3 ms. two-face (199 syntaxes): the same speed. **H**
- A 2,000-line PR takes about 140 ms to highlight: only in a worker, never
  on the render path. **H**
- two-face's fancy syntax dump is 0.96 MB; expect +1.5–2.5 MB on the 7.7 MB
  binary (measure in the ADR PR). **L**

## 5. Recommendation (founder: "proceed with the recommendation")

Stage 1, now:
1. `+`/`-` sign column always; colour only on the signs; no line
   backgrounds. Done in NEX-29.
2. Word-level changes with `similar` (`inline` feature; already in the
   lockfile through insta), in reverse video: works with `NO_COLOR`, in
   ASCII mode and on light and dark backgrounds. Pair lines only when they
   are similar; skip lines over 400 characters. Built (NEX-47, ADR 0021),
   with token diffs instead of the `inline` feature.
3. (Moved to NEX-71 on 2026-09-27; decided after doc 23: syntect +
   two-face, coloured from the file text, built in NEX-72, ADR 0022.) Syntax colour with syntect +
   two-face (fancy regex, no C), `Ansi` theme
   only: the terminal's own 16 colours, so no truecolor or background
   detection. A worker highlights visible hunks first and posts spans;
   syntaxes load on the first diff open; lines over 400 characters and
   container grammars stay plain.

Note, 2026-10-04 (NEX-155): "colour only on the signs" read badly once
syntax colour came (item 3): the code took the line's place, and the
`ansi` theme drew strings and comments in the diff's green. Now the line
numbers and the sign carry the line's red or green, code never uses red,
green or cyan, changed words are reversed in the line's colour, unequal
blocks pair by likeness, and a file is coloured on every line or on none.
Details in the notes of ADR 0021 and ADR 0022.

Note, 2026-10-05 (NEX-156): navigation. The file in view keeps its
header on the first line with "file i/N"; `]`/`[` hunks and `}`/`{`
files (as hunk and tuicr, doc 26 section 6); a file tree (`t`) with
GitHub's Viewed marks, read with `PullRequest.files` (1 point per 100
files, cache schema rule 34); `n` next unviewed. Generated files fold
by their names only (Linguist's `generated.rb` name rules plus common
lock files, `diff/generated.rs`); `linguist-generated` in
`.gitattributes` is not read yet: it needs a blob read and a
gitattributes pattern matcher. Core builds the tree and both layouts
(folded and open) with the rows, off the UI loop. Colour is asked for
the files in view in the user lane, and for the next two files in the
background lane. A split view, wrap and ignore-whitespace toggles wait
for a decision.

Stage 2, later: full-file context (blobs by SHA, cached for ever) for
correct multi-line colours; optional truecolor backgrounds with
terminal-colorsaurus; a blue/orange colour-blind palette. Not tree-sitter:
a hunk is a fragment, and grammars are C code per language.

## Sources

delta (`src/handlers/hunk_header.rs`, issue #117), tuicr (`src/syntax`),
octorus (`src/syntax`), hunk (`packages/hunk/src/ui/diff`), difftastic,
bat, gitui #358 and #2997, lazygit `docs/Custom_DiffRenderers.md`, Zed git
docs, syntect README, two-face docs, git `contrib/diff-highlight`,
no-color.org, GitHub changelog 2022-04-19 (colour-blind themes).
