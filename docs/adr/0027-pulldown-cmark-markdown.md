# 0027. pulldown-cmark for PR descriptions

Date: 2026-10-05
Status: Accepted 2026-10-05 by the founder (NEX-161).

## Context
The PR view showed a description as raw markdown, cleaned and wrapped.
PR templates fill it with HTML comments, `<details>` blocks, image links
and checklists, so the text a reviewer wants is hard to find (NEX-87:
"make a PR description easier to read and quicker to check"). GitHub
reads a description as GitHub-flavoured markdown (GFM). A correct reader
of CommonMark and GFM is a large piece of work: emphasis rules, nested
lists, HTML blocks, tables and task lists.

Host text is untrusted. Hidden text (HTML comments, closed `<details>`)
can carry prompt-injection payloads (NEX-77), so ngt must never drop it
silently.

## Decision
Depend on `pulldown-cmark` 0.13.5 or newer in the 0.13 series with `default-features = false`, in
`crates/core` only. That leaves out the HTML writer
(`pulldown-cmark-escape`) and `getopts` (its command-line tool); ngt
uses only the event parser. The patch floor excludes RUSTSEC-2026-0414
and malformed Markdown panics fixed in 0.13.5. ngt does not enable
wikilinks, the option affected by the advisory. See the
[upstream report](https://github.com/pulldown-cmark/pulldown-cmark/issues/1179).
It brings `bitflags` and `memchr` (already
in the tree) and `unicase` (new; MIT OR Apache-2.0).

Core's own writer (`ngt_core::markdown`) turns the events into lines
of marked text. It turns on tables, task lists, strikethrough and GFM
alerts. Every text goes through `text::clean` there. An HTML comment and
a `<details>` block become a fold whose header says what it holds; the
lines in it stay in the document, so `b` in the PR view shows them. Raw
HTML tags are markup: `<br>`, `<p>` and the like break lines, `<img>`
shows as `[image: alt] src`, other tags go and their text stays. The
session parses the description in the cache's worker thread, with the
PR (`cache::PrView::doc`); the TUI only styles, folds and wraps.

## Why
- pulldown-cmark is the CommonMark parser that rustdoc and mdBook use:
  MIT licensed, maintained, pure Rust (no C). 0.13 reads GFM task lists
  and alerts (`> [!NOTE]`).
- A pull parser gives events, not HTML: our writer decides what each
  element looks like in cells, and keeps hidden text in folds.
- Measured (release, Apple silicon): a 65,536-character template body
  (GitHub's limit) parses in about 1 ms in the worker; the PR view at
  its limit (100 threads, 50 comments) with that body keeps every key
  under 8 ms (`frame_budget.rs`).
- Binary size: see the note below.

Alternatives:
- **Our own renderer.** Correct emphasis, nested lists and HTML blocks
  take the most code and the most tests; the cost is not worth it.
- **tui-markdown.** Builds on pulldown-cmark, but its author calls it a
  proof of concept; it makes ratatui text directly (core cannot use it)
  and has no folds for hidden text.
- **termimad.** Its own parser (minimad), not CommonMark, so GitHub's
  rules for lists, tables and HTML do not hold; it writes to the
  terminal itself, not into lines for ratatui.
- **comrak.** Full GFM, but much bigger (an arena AST and more
  dependencies) for the same events ngt needs.

## Consequences
- One new crate (`unicase`) beside pulldown-cmark. cargo-deny checks
  both licences.
- What ngt shows can differ from github.com where GitHub's HTML
  sanitizer differs from our tag rules. Unknown tags keep their text,
  so nothing goes missing.
- Conversation and review comments stay plain text (first line, or all
  with `b`); a later issue can run them through the same writer, in the
  worker.

## Note, 2026-10-05 (binary size)

Release build of `ngt` on macOS (Apple silicon), main and this change
in separate target directories: 14,406,400 to 14,740,720 bytes
(+334 KB, +2.3%). This counts the crate and the new code of NEX-161.
