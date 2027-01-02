# 0022. syntect and two-face for diff syntax colour

Date: 2026-09-27
Status: Accepted 2026-09-27 by the founder (NEX-71, doc 23); built in
NEX-72.

## Context
A diff reads faster with syntax colour. A hunk coloured alone is wrong
when it starts inside a block comment or a string (delta #117, open since
2020); only the file from its first line gives the right colours. Doc 23
measured five engines on this binary.

## Decision
Depend on `syntect` 5.3.0 (`parsing`, `regex-fancy`; no default features)
and `two-face` 0.5.2 (`syntect-fancy`; no default features), in
`crates/core` only. two-face adds bat's syntaxes (213 languages, among
them TypeScript, TOML, Dockerfile, Kotlin, Swift). The theme is two-face's
`ansi`: colours are palette indexes, so the terminal's own 16 colours and
its theme apply.

- Core colours each side of a file from its first line, in a blocking
  worker, and sends the colours of the hunk lines only. Nothing runs on
  the render path. The syntaxes load on the first use (about 12 ms).
- Only the new text is read: GitHub's `pulls/{n}/files` gives each file's
  blob at the head. The old side is the new text with the hunks undone,
  checked line by line against the diff. Added and removed files need no
  read: the hunk is the file.
- Blobs come over GraphQL, 10 per query, 1 point each query (REST needs
  one request per file). They are cached by object ID while a stored diff
  names them.
- A line over 400 characters, and the rest of its side, stays plain. No
  colour with `NO_COLOR` or the ascii icon set. The `+` and `-` signs keep
  green and red (doc 18); word-level changes (ADR 0021) stay on top.
  (Changed in NEX-155; see the note at the end.)

## Why
- Pure Rust (fancy-regex): no C compiler, unlike giallo (Oniguruma),
  tree-sitter and arborium. MIT licences. syntect is what bat, gitui and
  tuicr use; two-face is maintained with bat.
- Measured on this build (release, stripped, Apple M3 Pro): 9,030,608 →
  11,720,048 bytes (+2.69 MB). `ngt --version` median 4.1 ms before, 4.5 ms
  after (within noise; nothing loads at start).
- A 5,000-line diff: taking in the colours of every line costs 1.6 ms on
  the UI thread; a keystroke with a frame stays at 0.3 ms.

## Consequences
- `cargo deny` reports RUSTSEC-2025-0141 (bincode 1.x unmaintained).
  syntect uses bincode only to read the syntax and theme data built into
  the binary, never host data. `deny.toml` ignores it with that reason;
  review by 2027-03-27. syntect closed its PR #694 and merged #705
  (serde-wincode) in its place. No release has it yet (5.3.0 is the
  newest): drop the ignore with the first one that does.
- +2.7 MB of binary for 213 languages. syntect alone would save 0.7 MB but
  lacks TypeScript and TOML.
- A file whose text GitHub cuts (about 512 KB) stays plain, as does a
  file in a language syntect does not know.

## Note, 2026-10-04 (NEX-155)

The founder's review found the diff hard to read; live captures of three
PRs showed why. The decision stands; these parts of it changed:

- The `ansi` theme drew strings and comments green and JSX tags red: the
  diff's own colours, also on removed and context lines. Core now changes
  the theme once, when it loads (`syntax::code_colour`): code uses
  yellow, blue, magenta and bright black only. Comments are bright black,
  strings yellow, tags blue, built-in functions blue, escapes magenta;
  parameters and labels take the terminal's own colour, so cyan is left
  to the hunk header. A test checks every theme rule and real Go, Rust
  and TSX code. In the colour-blind palette, where blue marks added
  lines, the TUI draws blue code in the terminal's own colour.
- Syntax colour still replaces the line's colour in the code, but a
  changed line is now marked outside it: its line numbers and sign take
  the line's red or green. Changed words are reversed in that colour, not
  in the token's.
- One look per file: a line too long to colour (over 400 characters,
  before or in the hunks) leaves the whole file plain, not only the rest
  of its side. Until a file's colour arrives, all its lines keep the
  plain diff colours.

Bright black is the background on some themes (Solarized dark), so
comments can be faint there. Truecolor backgrounds stay in NEX-61.
