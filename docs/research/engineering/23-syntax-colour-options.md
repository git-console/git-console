# Diff syntax colour: options measured

Date: 2026-09-27. For NEX-71; built in NEX-72. Evidence: **H** own
measurement or primary source; **M** secondary.

Method: a release build of `ngt` (lto thin, stripped; Apple M3 Pro) with a
small function per option, called only when an environment variable is
set. Baseline 8,997,360 bytes. Timings on `crates/tui/src/app.rs` cycled
to 5,000 lines, one warm-up and 3 runs. **H** for every number here.

## 1. Results

| Option | Size | cargo deny | C compiler | First highlight | Per line | Languages |
|---|---|---|---|---|---|---|
| syntect 5.3 + two-face 0.5.2 | +2.62 MB | fails RUSTSEC-2025-0141 | no | 12–14 ms | 57 µs | 213 |
| syntect 5.3 alone (default syntaxes) | +1.96 MB | fails the same | no | 10–12 ms | 52 µs | 75 (no TypeScript, TSX, TOML, Dockerfile, Kotlin, Swift, Zig) |
| giallo 0.5.2 | +2.26 MB | licence fails (EUPL-1.2) | yes (Oniguruma, zstd) | 14–15 ms | 23 µs | 220+ |
| tree-sitter-highlight 0.27, 5 grammars | +4.63 MB | passes | yes | 1–15 ms per language | 3.9 µs | the grammars added (Rust 1.1 MB, TypeScript 1.4 MB, Python 0.45 MB, Go 0.22 MB) |
| arborium 2.18.2, 5 languages | +5.56 MB | passes | yes | 3–25 ms | 9 µs | the grammars added |

- RUSTSEC-2025-0141: bincode 1.x is unmaintained. syntect uses it only to
  read the syntax and theme data built into the binary. syntect PR #694
  (serde-wincode) would drop it; open since 2026-06-26, and the last
  syntect release is 5.3.0 (2025-09-27).
- Start time (`ngt --version`, about 4.4 ms) did not change for any
  option: the data loads on the first highlight.
- Out: inkjet and synoptic (no release since 2024), syntastica and
  tree-house (MPL-2.0), lumis (needs `anyhow`, banned in `deny.toml`).

## 2. A hunk needs the file

A hunk that starts inside a block comment or a raw string (lines 2–6 of a
file whose line 1 opens `/*`) is coloured wrongly by every engine when it
sees only the hunk. Seeded from the file start, every engine is right.
tree-sitter is worse than syntect on a hunk alone: an unterminated string
loses all colour.

## 3. What comparable tools do

- delta: syntect on the hunk only; issue #117 ("Syntax highlighting
  sometimes incorrect with multiline constructs") open since 2020.
- bat: syntect on whole files; two-face packages bat's syntaxes.
- tuicr: syntect + two-face, old and new sides of each hunk.
- gitui: syntect + two-face (file and blame views).
- difftastic, Helix, Zed: tree-sitter on whole files.
- lazygit: no highlighter; it hands diffs to delta or difftastic.

## 4. Decisions (founder, 2026-09-27)

- syntect + two-face. Accept RUSTSEC-2025-0141 in `deny.toml` with the
  reason and a review date; drop the ignore when syntect ships PR #694.
- Colour from the file text from the start: read the old and new blob of
  each opened file by SHA, cache it for ever, highlight in a worker.
- Built in NEX-72 (ADR 0022). Word-level changes (NEX-47, ADR 0021) stay on top.
  The build reads only the new blob: the old side is the new text with the
  hunks undone, so no merge base is needed (measured in NEX-72).

## Sources

syntect, two-face, giallo, tree-sitter-highlight, arborium, lumis crates
and repositories; RUSTSEC-2025-0141; syntect PR #694; delta issues #117
and #886; bat, tuicr (`src/syntax/mod.rs`), gitui
(`src/ui/syntax_text.rs`), difftastic, lazygit
(`docs/Custom_DiffRenderers.md`), Helix and Zed sources.
