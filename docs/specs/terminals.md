# Terminals

What the TUI needs from a terminal, what it sends, and what we know about
each terminal. The code is in `crates/tui/src/terminal.rs`. Update this file
with every change to terminal set-up.

## What the TUI needs

- stdin and stdout are both terminals. Otherwise `ngt` without a command
  exits 2 (`usage`).
- `TERM` is set and is not `dumb`. Emacs shell-mode and some CI or editor
  consoles set `TERM=dumb`: they cannot move the cursor. There `ngt` without
  a command exits 2 and names a CLI command to run instead (NEX-78).
  Windows consoles set no `TERM`; the check does not apply there.
- No Nerd Font: the default glyphs are plain Unicode (ADR 0005).

## What the TUI sends

At start, in this order:

1. Raw mode, the alternate screen, bracketed paste, focus events.
2. The keyboard probe: `CSI ? u` (the kitty keyboard flags), then `CSI c`
   (device attributes, which every terminal answers). kitty's
   documentation recommends this pair.
3. The first frame, drawn from the cache. It does not wait for the probe.
4. When the answer comes, or after 250 ms: if the terminal reported its
   flags, ngt pushes `CSI > 5 u` (disambiguate escape codes and report
   alternate keys). Then ngt reads keys.

crossterm's own probe waits up to 2 s when nothing answers; Codex found the
same and reads the answer itself with a 250 ms limit. ngt probes once per
run. After the editor and after `fg` it uses the same answer.

Keys typed before the terminal answers are lost. The answer comes within one
round trip of the start. A late answer is harmless: crossterm reads it as a
reply, not as keys.

ngt never asks for `REPORT_EVENT_TYPES`: in Codex, key releases reached the
shell after exit (codex #24026).

Every frame sits between the synchronized-output markers (`CSI ? 2026 h` and
`CSI ? 2026 l`). A terminal without mode 2026 ignores them and draws each
frame as it arrives.

At exit, and before the editor or a Ctrl-Z stop: pop the keyboard flags,
turn off focus events and bracketed paste, leave the alternate screen, show
the cursor.

ngt does not send:

- Mouse reporting. The wheel is the terminal's (see tmux below).
- Colour or theme queries (OSC 10 and 11, mode 2031). ngt draws with the 16
  ANSI colours, so the terminal's theme applies. crossterm 0.29 cannot read
  the answers either.

## The kitty keyboard protocol

With the protocol, keys such as Esc and Ctrl-I reach ngt without ambiguity.
Every ngt key also works without it.

Turn it off with `[ui] kitty_keyboard = false` in the config
(`docs/specs/config.md`), or with `NGT_KITTY_KEYBOARD=0`. The variable wins
over the config. It takes `1`, `true`, `on`, `yes` or `0`, `false`, `off`,
`no`; any other value is a usage error (exit 2).

When neither is set, ngt uses the protocol if the terminal speaks it,
except in VS Code's terminal on WSL (`WSL_DISTRO_NAME` set and
`TERM_PROGRAM=vscode`). There the protocol breaks dead keys (é, ü), as Codex
found. Set `kitty_keyboard = true` to use it there anyway.

## Terminal notes

"Checked" means we ran ngt there. Other rows come from the sources in
`docs/research/engineering/25-speed-and-accuracy-patterns.md`.

| Terminal | Mode 2026 | Kitty keyboard | Notes | Checked |
|---|---|---|---|---|
| tmux | 3.7b and later. 3.7 and 3.7a lose the redraw at the end of an update | No: answers only `CSI c` | 3.8 turns `mouse` on by default; see below | 3.6b (local), 3.4 (CI): start, draw, quit |
| GNOME Terminal, Ptyxis (VTE) | No | | Frames are not atomic; nothing breaks | No |
| Terminal.app | | No | | No |
| VS Code terminal | | Yes | Off by default on WSL (dead keys). The slowest renderer (brief) | No |
| zellij | Asks the app with DECRQM | Partial | Turn the protocol off if keys misbehave | No |
| Windows Terminal (ConPTY) | | Not used: pushing the flags fails (crossterm #1022) | ConPTY merges cell-diff writes wrongly; Claude Code repaints fully there. Check before any Windows release | No |

**tmux and the mouse wheel.** With `mouse on` (the default from 3.8), tmux
passes the wheel to an app in the alternate screen, and ngt asks for no
mouse events, so the wheel does nothing in ngt. Checked on 2026-09-28 with
tmux 3.6b and `mouse on`: no keys reached the app and tmux stayed out of
copy mode. Outside the alternate screen the same wheel opened copy mode.
With `mouse off`, the outer terminal handles the wheel; most send arrow
keys in the alternate screen, which move the selection.

Claude Code guessed synchronized-output support from the terminal's name
and got it wrong several times. If a terminal draws ngt's frames badly,
ask it with DECRQM (`CSI ? 2026 $ p`) inside the start probe; never decide
by name.

## Tests

- `crates/ngt/tests/terminal.rs` runs the real binary on a pseudo-terminal:
  cold start, a terminal that never answers the probe, the kitty push and
  its switch, `TERM=dumb`, key to frame, Ctrl-Z, and the same app in tmux.
- `crates/tui/tests/render.rs`
  (`no_view_panics_at_any_size_or_under_random_keys`) draws every view at
  every size from 0x0 to 120x40, then under 300 seeded keys with the size
  changing between them. It runs in debug on purpose: overflow checks
  catch the size bugs a release build wraps silently.
