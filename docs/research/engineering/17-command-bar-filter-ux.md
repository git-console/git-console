# Command bar, filter, help and navigation UX

Date: 2026-09-25. For NEX-28 (NEX-41 filter, NEX-44 help, NEX-42 command
bar, NEX-43 navigation). Sources: the source of tui-input 0.15.4,
ratatui-textarea 0.9.2, crossterm 0.29, lazygit, k9s, television, yazi,
codex and gh-dash; their issue trackers; a local benchmark.

## 1. Text input

- **tui-input 0.15.4** (2026-08-10, MIT): about 500 lines, depends only on
  `unicode-width` and `unicode-segmentation` (already in our tree).
  Grapheme-aware motion and deletion; a kill ring (Ctrl-Y). No history,
  completion or paste handling, which we need to own anyway.
- Its crossterm key map matches modifiers exactly and binds Alt-B/F/D only
  to `META`; crossterm reports Alt as `ALT` (ESC prefix, `parse.rs:82`;
  kitty META is bit 32, `parse.rs:322`). So Alt word motions never fire. Its
  Ctrl-W stops at punctuation, not at the previous space as in readline.
- **ratatui-textarea 0.9.2** (ratatui org fork; not a gitui fork): 5,700
  lines, multi-line; Ctrl-U is undo and Ctrl-R redo. Right for comment
  editing, wrong for a one-line bar.
- Pitfalls: bracketed paste must be handled (strip control characters and
  newlines, cap the length, never submit); place the real terminal cursor so
  IME text appears there; Ctrl-H is Backspace in legacy terminals; on macOS
  Alt-B/F work only when the terminal sends Option as Meta.

Decision (ADR 0018): tui-input without its backend; our own key map.

## 2. Filter

- lazygit moved from fuzzy to substring by default (#3373, PR #3376): fuzzy
  `sh-` matched about 800 of 4,000 branches; substring 3 ms vs fuzzy 21 ms;
  testers "much prefer" substring. atuin's fuzzy ranking draws complaints
  (#3618, #3702).
- k9s: users want field restriction (#4199) and combined terms (#1681); a
  filter hid marked rows from a bulk delete (#3939).
- Benchmark (1,000 rows of about 150 characters, release, M-series):
  substring with terms ANDed 37 µs per keystroke; nucleo score and sort
  0.94 ms. Both fit in 16 ms; substring is chosen for behaviour, not speed.
- Behaviour: live; smart case; terms ANDed; field prefixes; `-` excludes;
  unknown prefixes are errors; keep the list order; keep the selection by
  PR ID; "n of m"; a clear empty state; filter in memory only.

## 3. Command completion

Ghost text for the best match (Tab, → at the end, Ctrl-F accept) plus a
popup of up to 8 rows with one-line help (k9s `fish_buff.go`, Helix, Codex
`command_popup.rs`). Ranking: exact, prefix, alias, substring; ties by
recent use. Errors inline, text kept. History with prefix search, per
account.

## 4. Help and footer

One registry of key, label, context and priority feeds the `?` overlay, the
footer and completion. The overlay filters as you type and Enter runs the
action (lazygit #4846 asked for exactly this). The footer never wraps.

## 5. Navigation

Each view on the stack keeps view, filter, selected PR ID and scroll. Esc
backs out; `[`/`]` back and forward; `-` toggles the last two views. On back
the same PR is selected, or the nearest row with a note (k9s #3078).

## 6. Acceptance criteria

1. Each keystroke in `/` repaints within one frame at 1,000 PRs (speed gate).
2. The selection stays on the same PR while it matches; else the first match;
   clearing keeps it.
3. Filtered rows keep the list order; the header shows "n of m".
4. Smart case; terms ANDed; `author:x -label:wip` works.
5. No match: a message and the Esc hint, never blank rows.
6. Alt-B/F/D work with ALT and META; Ctrl-H and Shift-Backspace delete back.
7. A paste with newlines or control characters inserts one clean line and
   never submits.
8. The terminal cursor sits on the input cursor, also after wide characters.
9. An invalid `:` command shows an inline error and keeps the text; history
   survives a restart.
10. Tab accepts the ghost text; completions rank exact, prefix, substring.
11. `?` filters as you type; Enter runs; the footer never wraps at 80 columns.
12. Back restores view, filter, selection and scroll.
13. Rows hidden by the filter are never acted on by a bulk write.
