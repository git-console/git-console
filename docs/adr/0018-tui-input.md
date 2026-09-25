# 0018. tui-input for one-line inputs, with our own key map

Date: 2026-09-25
Status: Accepted 2026-09-25 by the founder (NEX-41, research requested
first: `docs/research/engineering/17-command-bar-filter-ux.md`).

## Context
The `/` filter and the `:` command bar need a one-line input: grapheme-aware
editing, readline keys, paste, and the terminal cursor at the input cursor.

## Decision
Depend on `tui-input` 0.15.4 with `default-features = false`: its editing
core only (`Input::handle`, `value`, `cursor`, `visual_cursor`,
`visual_scroll`), in `crates/tui`. Our own key map and rendering live in
`components/input.rs`.

## Why
- About 500 lines, MIT, maintained (2026-08), made for ratatui 0.30. Its
  only dependencies, `unicode-width` and `unicode-segmentation`, are already
  in the build through ratatui: no new crate beyond itself.
- Its own crossterm map is not used: it binds Alt only as META, which
  crossterm does not report for Alt, so Alt-B/F/D never fire; its Ctrl-W
  stops at punctuation. Our map accepts ALT or META and deletes to the
  previous space.
- ratatui-textarea is multi-line, 5,700 lines, and binds Ctrl-U to undo:
  kept in mind for comment editing, not for this.
- Our own full input would repeat grapheme handling tui-input already gets
  right. If upstream stalls, vendoring its core (MIT) is the fallback, as
  television did.

## Consequences
- Pasted text is cleaned (control characters become spaces), capped at
  1,024 characters, and never submits.
- The real terminal cursor is placed at the input cursor, for IME.
