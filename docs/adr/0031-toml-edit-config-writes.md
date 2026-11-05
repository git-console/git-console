# 0031. toml_edit to write the user's config

Date: 2026-11-01
Status: Accepted. Amended 2026-11-05 (NEX-306): the same write also
sets `[ui] background` and `transparent`, only the keys that changed.

## Context
The `:theme` picker (NEX-256) previews the built-in themes live. The
founder decided that Enter keeps the theme and writes `[ui] theme` to
`config.toml` (2026-11-01). Until now ngt only read the config: the
`toml` crate parses it into `Config` and cannot write it back with the
user's comments, order and spacing.

## Decision
Use `toml_edit` (MIT OR Apache-2.0) with its default features (`parse`,
`display`), at the major used by `toml` (`0.25`). One function in core,
`config::set_theme`, edits the file:

- It reads the file through a symlink to its target, so a config kept
  in a dotfiles repository stays a symlink. A link to nothing and a
  read-only file are left alone, with a message.
- It changes or adds only `theme` under `[ui]`, and keeps every other
  byte: comments (also those on the `theme` line), order, spacing,
  unknown keys, Windows line ends and a byte-order mark. toml_edit
  itself writes `\n` and drops the mark, so ngt puts both back.
- It parses the result with the normal config parser before it writes,
  and refuses to write a file that would not load.
- It writes a temporary file and renames it (`paths::write_private`), so
  a crash never leaves half a file.
- A missing file becomes `[ui]` with `theme`.

## Why
- `toml_edit` is the format-preserving half of the `toml` project, by
  the same maintainers. Every crate it needs (`toml_parser`,
  `toml_writer`, `toml_datetime`, `winnow`, `indexmap`) is already in
  `Cargo.lock`: the dependency adds one crate. Cargo also moved six
  crates to `windows-sys` 0.61.2 and gave `winnow` its `memchr`; both
  were in the lock already.
- Writing the line by hand (find `[ui]`, replace `theme = …`) breaks on
  inline tables, dotted keys (`ui.theme = …`), quoted keys and
  multi-line arrays. A TOML-aware edit handles them.
- The other options were to save the pick in the per-account view
  choices (prefs), with the config winning on change, or to save
  nothing and show the line to paste. The founder chose the config: one
  place for the theme, and the file the user already edits.

## Consequences
- ngt now writes a file the user owns. The write runs only on Enter in
  the picker, on the session's blocking pool, and reports success or the
  reason it failed in the status line. The log gets only the kind of
  error: the config can name private repos. The threat model lists it.
- The written file is private (0600 on Unix), as every file ngt writes.
- Add an entry to `[workspace.dependencies]` with the minor version
  (`toml_edit = "0.25"`); `Cargo.lock` holds the exact version.
