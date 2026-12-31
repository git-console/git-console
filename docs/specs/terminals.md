# Terminals

What the TUI needs from a terminal, what it sends, and what we know about
each terminal. The code is in `crates/tui/src/terminal.rs`. Update this file
with every change to terminal set-up.

## What the TUI needs

- stdin and stdout are both terminals. Otherwise `gic` without a command
  exits 2 (`usage`).
- `TERM` is set and is not `dumb`. Emacs shell-mode and some CI or editor
  consoles set `TERM=dumb`: they cannot move the cursor. There `gic` without
  a command exits 2 and names a CLI command to run instead.
  Windows consoles set no `TERM`; the check does not apply there.
- No Nerd Font: the default glyphs are plain Unicode (ADR 0005).

## What the TUI sends

At start, in this order:

1. Raw mode, the alternate screen, bracketed paste, focus events, and
   mouse buttons and the wheel (`CSI ? 1000 h`, `CSI ? 1006 h`; see
   below).
2. The terminal probe: `OSC 11 ; ? BEL` (the background colour, only
   when Git Console may ask; see below), `CSI ? u` (the kitty keyboard flags),
   then `CSI c` (device attributes, which every terminal answers).
   kitty's documentation recommends the last pair.
3. The first frame, drawn from the cache. It does not wait for the probe.
   It waits up to 50 ms for the cached rows, so it never shows an empty
   list first; only the rows or a key draw it sooner.
4. When the answer or a complete key comes, or after 250 ms: if the terminal
   reported its flags, Git Console pushes `CSI > 5 u` (disambiguate escape
   codes and report alternate keys). Then Git Console reads keys. A complete
   key avoids the probe timeout. When the 250 ms end in the middle of the
   background answer, or just after an ESC that can start it, Git Console reads
   on for at most 100 ms.

crossterm's own probe waits up to 2 s when nothing answers; Codex found the
same and reads the answer itself with a 250 ms limit. Git Console probes once
per run. After the editor and after `fg` it uses the same answer. Only the
colours are asked again, on focus (below).

Keys typed before the terminal answers are kept: the probe
reader returns the keys among the bytes it read, and the app handles them
first, in order. Over SSH the answer takes a round trip, and a key typed
at the first frame was lost every time before. Kept: printable ASCII,
Enter, Tab, Backspace, Esc, the arrows, Home, End and Ctrl+letter; other
sequences and non-ASCII text read in that time are dropped, and so is
the text of a paste. A late keyboard or attributes answer is
harmless: crossterm reads it as a reply, not as keys. A late background
answer is not; see below.

### The background

The diff tints changed lines (part 2); a tint needs to know
whether the background is dark or light. The quiet tones of labels and
the selection come from the terminal's text and background colours
(`docs/specs/design.md`). Git Console asks with `OSC 10 ; ? BEL` and
`OSC 11 ; ? BEL`, in that order, only when all of these hold:

- `[ui] background` is `"auto"`, the default (`docs/specs/config.md`).
  `"dark"` and `"light"` set it and ask nothing.
- `COLORTERM` is `truecolor` or `24bit`: tints need 24-bit colour.
- `TERM` is set and is not `dumb`.
- `STY` is not set, and `TERM` does not start with `screen` outside tmux
  (`TMUX` unset), as terminal-colorsaurus does. GNU screen answers the
  attributes query itself and passes the colour answer on late, out of
  order; over SSH `STY` is not set.
- Not on Windows, and only in the TUI: the CLI and `gic mcp` never ask.

The query ends with `BEL`: rxvt-unicode ends its answer to a query ended
with `ST` with a lone ESC. Terminals answer in order, so Git Console takes the
answer (`OSC 11 ; rgb:R/G/B`, or `rgba:`, 1 to 4 hex digits a channel)
only if it came before the attributes answer. A background with a CIE
lightness (L*) of 50 or less is dark. No answer, an answer after the
attributes and an answer Git Console cannot read leave it unknown: then the diff
draws no tint, never a guess. The text colour answer (`OSC 10`) is read
on the same terms; without it, or without the background's, the tones
stay dim text and reverse video. The log says what Git Console found and why,
and whether the tones are on (`terminal background`, `tones=`). tmux
3.4 and later answers the queries itself.

A late answer is a problem: crossterm 0.29 does not read OSC, so an
answer that comes after the probe ends arrives as keys (Alt+`]`, `11;rgb:…` or `10;rgb:…`,
Alt+`\` or Ctrl-G), and the `:` opened the command bar. Git Console watches for
10 s whenever such an answer can still come: the attributes answer was
late, the probe's bytes stop inside the answer, or no background answer
came before the attributes answer (a layer such as GNU screen over SSH
answers the attributes itself and relays the colour later). Inside tmux
(`TMUX` set) a missing colour answer arms no watch: tmux answers the
attributes itself and never passes the colour query on, so none can come
late; without this Esc waited 100 ms for the first 10 s in tmux 3.2 and
3.3a. It holds
Alt+`]` (or Esc then `]`) and drops the keys after it when they spell
`11;` or `10;`, up to Alt+`\`, Ctrl-G or Esc then `\` (a read cut between the two
bytes of `ESC \`), at most 64 keys. Keys that do not spell it go on,
unchanged and in order; a held key goes on after 100 ms without a next
key. The guard reads the colours from the keys it drops: a
late answer sets the background as an answer in time does. An answer it
cannot read, or one the probe read the start of, sets nothing. Bytes of an answer read
during the probe are never replayed as keys. When those bytes end on a
lone ESC, that ESC is held as the guard's first key, not replayed: it is
the start of an answer, or the Esc key.

Git Console does not send `CSI ? 996 n` (the theme report): crossterm 0.29 keeps
its answer in its buffer and drops every key until a `u` or a `c`.

### Dark and light while Git Console runs

Some terminals change their colours when the OS switches between dark and
light: Ghostty with `theme = light:…,dark:…`, iTerm2 with colours per mode,
Terminal.app's Basic profile. Git Console asks again with `OSC 10 ; ? BEL` and
`OSC 11 ; ? BEL` each time the terminal says the window gained focus (`CSI I`),
only when the probe asked them and the terminal has answered once with a
colour. No attributes query goes with them: crossterm reads that answer itself,
so Git Console cannot see it. The answer comes as keys, and the guard above
reads it, for 10 s from the last question. When every question has its
background answer, the guard ends at once, so Esc is not held after it. A new
colour redraws every view with it; the same colour changes nothing. No answer,
or one Git Console cannot read, keeps the colours Git Console has. Git Console
does not follow a switch while its window has focus: the theme change reports
(mode 2031) that would say so are `CSI ? 997 ; n n`, which crossterm 0.29
cannot read (above).

Research: `docs/research/engineering/31-terminal-background.md`.

Git Console never asks for `REPORT_EVENT_TYPES`: in Codex, key releases reached
the shell after exit (codex #24026).

The cursor is hidden while Git Console runs, except in a text input. With
`[ui] cursor = "selection"` each frame shows it (`CSI ? 25 h`)
at the start of the selected row, so screen readers and magnifiers
follow the selection. Git Console draws no spinner and nothing blinks.

Every frame sits between the synchronized-output markers (`CSI ? 2026 h` and
`CSI ? 2026 l`). A terminal without mode 2026 ignores them and draws each
frame as it arrives. Git Console writes each frame, both markers included, to
the terminal in one write call: its writer (`Out`) keeps the bytes
until the end marker. Every other write (the probe, the keyboard flags,
OSC 52, an alert) is written at once, in its own write.

A key, a paste or a resize draws a frame at once. Session updates draw
at most 120 frames a second; an update that comes while a frame for
input is due draws in that frame.

At exit, after a panic, and before the editor or a Ctrl-Z stop: pop the
keyboard flags, turn off the mouse (`CSI ? 1006 l`, `CSI ? 1000 l`), focus
events and bracketed paste, leave the alternate screen, show the cursor.

Refs Git Console draws are links (OSC 8): a PR's `#number` in the list,
its `owner/name#n` in the PR view, in `:next` and in `:search`, a
commit's short ID in `:landed` and in `:search`, and in the
diff a hunk's `lines 82-86` (the file at the diff's head) and a comment's
author (the comment). The link is `OSC 8 ;; <url> ST <label> OSC 8 ;; ST`, put in the
label's first cell, which counts as the label's width; ratatui skips the
cells it covers. The URL comes only from `web::url` and is checked again
(https, letters, digits, `-_./:`, an encoded path, a line or a comment);
the label is the ref it points to. A
label in two styles, under an overlay, or in a view without an account
is not linked. Terminals without OSC 8 show the label. tmux 3.4+ keeps
links for iTerm2, WezTerm, Ghostty, foot, mintty and Rio by itself; for
others it needs `set -as terminal-features '*:hyperlinks'`. Snapshots
are drawn without links (`App::render`); the terminal gets
`App::render_linked`, and so do the speed gates.

On a copy (`y` and a row of its menu, or `Y`), only when no clipboard tool took the text:
OSC 52 (`OSC 52 ; c ; <base64> BEL`) just before the next frame. That is
over SSH outside tmux, or where no tool is installed. On this machine
Git Console runs the tool (pbcopy, wl-copy, xclip, xsel, clip.exe); in tmux it
runs `tmux load-buffer -w -`, which sends the text on to the terminal:
tmux drops an app's own OSC 52 unless `set-clipboard on`. Only text Git Console
builds is copied (a URL, `#123`, `owner/name#123`, `gh pr checkout 123
-R owner/name`), at most 100 KB. Two exceptions are host text. A PR's
title: Git Console removes control and invisible characters and joins its lines
first. A PR's head branch, offered only when the branch is in
the PR's own repo (not a fork) and the name holds nothing but ASCII
letters, digits and `/ . _ -`, does not start with `-`, has no `..`, no
part that is empty or starts with `.`, and does not end in `/`, `.` or
`.lock`: it is copied as it is, and a name that fails the check gets no
row, never a changed one. The status
line says "copied" after a tool or tmux, and "sent … to the terminal's
clipboard" after OSC 52: no terminal answers it, and some ignore it
(Terminal.app; xterm and iTerm2 by default).

An alert (`[alerts]` in `docs/specs/config.md`): `OSC 9 ; <text>
BEL` in Ghostty, iTerm2, kitty and WezTerm (`TERM_PROGRAM`,
`KITTY_WINDOW_ID`, `TERM=xterm-kitty`), which show it as a desktop
notification; `BEL` elsewhere, which rings or marks the tab. Inside tmux
always `BEL`: tmux drops OSC 9 unless `allow-passthrough on`, and passes
`BEL` on. The text is Git Console's own, plain ASCII, at most 200 characters,
written just before the next frame. iTerm2 shows OSC 9 only with
"Send escape sequence-generated alerts" on.

Git Console does not send:

- An OSC 52 query (`?`): Git Console never reads the clipboard.

- Mouse motion (`CSI ? 1002 h`, `CSI ? 1003 h`). crossterm's
  `EnableMouseCapture` asks for every move; Git Console does not use it.
- The theme report (`CSI ? 996 n`) or theme change reports (mode 2031).
  Git Console draws hues with the terminal's named colours, so its theme
  applies, and asks only for the text and background colours (OSC 10 and 11,
  above).

## The kitty keyboard protocol

With the protocol, keys such as Esc and Ctrl-I reach Git Console without
ambiguity. Every Git Console key also works without it.

Turn it off with `[ui] kitty_keyboard = false` in the config
(`docs/specs/config.md`), or with `GIC_KITTY_KEYBOARD=0`. The variable wins
over the config. It takes `1`, `true`, `on`, `yes` or `0`, `false`, `off`,
`no`; any other value is a usage error (exit 2).

When neither is set, Git Console uses the protocol if the terminal speaks it,
except in VS Code's terminal on WSL (`WSL_DISTRO_NAME` set and
`TERM_PROGRAM=vscode`). There the protocol breaks dead keys (é, ü), as Codex
found. Set `kitty_keyboard = true` to use it there anyway.

## Editing keys in text inputs

Every text input (the `:` bar, `/`, the `?` filter, the search input)
takes the readline keys: Ctrl-U deletes to the start of the line, Ctrl-K
to the end, Ctrl-W and Alt+Backspace the word before the cursor, Ctrl-A
and Ctrl-E go to the start and the end. With the kitty keyboard protocol
it also takes Cmd (SUPER) keys: Cmd+Backspace deletes to the
start of the line, Cmd+Delete to the end, Cmd+Left and Cmd+Right go to
the start and the end.

What Cmd+Backspace sends depends on the terminal
(`docs/research/engineering/26-review-feedback-research.md`, section 3):

| Terminal | Cmd+Backspace (Ctrl+Backspace on Windows) | To delete the line |
|---|---|---|
| Ghostty | Ctrl-U | Works as is |
| kitty, WezTerm | SUPER+Backspace, with the kitty protocol | Works as is; WezTerm needs `enable_kitty_keyboard = true` |
| iTerm2 | Nothing by default | Map Cmd+Backspace to "Send Hex Codes" `0x15` (Ctrl-U), or turn on its kitty keyboard reporting |
| Terminal.app | Nothing | Use Ctrl-U |
| Windows Terminal | Ctrl+Backspace sends `0x08`; over SSH and WSL Git Console reads it as Ctrl-H, which deletes one character | Use Ctrl-U |

Option+Backspace arrives as Alt+Backspace and deletes a word in every
terminal above. Inside tmux, which does not speak the kitty protocol, Cmd
keys reach Git Console only as what the terminal maps them to (Ghostty: Ctrl-U).

## The mouse

Git Console asks for mouse buttons and the wheel in SGR form (modes 1000 and
1006), never for motion. The wheel moves the selection or the text as
the up and down keys do. Clicks do nothing.

Why: tmux with `mouse on` (the default from 3.8) gives the wheel only to an
app that asks for mouse events. It ignores alternate scroll (mode 1007),
which makes other terminals send arrow keys for the wheel.

To select text while Git Console has the mouse, hold Shift (Option in iTerm2).

Turn the mouse off with `[ui] mouse = false` in the config
(`docs/specs/config.md`). Then the terminal keeps the wheel and selection;
most terminals send the up and down keys for the wheel. Inside tmux with
`mouse on`, the wheel then does nothing.

Windows: crossterm reads input there through the console API, not as
escape codes, and turns the mouse on through a console mode instead. Git Console
does not ask for the mouse on Windows; not checked there.

## Terminal notes

"Checked" means we ran Git Console there. Other rows come from the sources in
`docs/research/engineering/25-speed-and-accuracy-patterns.md`.

| Terminal | Mode 2026 | Kitty keyboard | Notes | Checked |
|---|---|---|---|---|
| tmux | 3.7b and later. 3.7 and 3.7a lose the redraw at the end of an update | No: answers only `CSI c` | 3.8 turns `mouse` on by default; see below | 3.6b (local), 3.4 (CI): start, draw, quit |
| GNOME Terminal, Ptyxis (VTE) | No | | Frames are not atomic; nothing breaks | No |
| Terminal.app | | No | | No |
| VS Code terminal | | Yes | Off by default on WSL (dead keys). The slowest renderer (brief) | No |
| zellij | Asks the app with DECRQM | Partial | Turn the protocol off if keys misbehave | No |
| Windows Terminal (ConPTY) | | Not used: pushing the flags fails (crossterm #1022) | Claude Code repaints fully there: ConPTY merged its cell-diff writes wrongly. Git Console does not need it, see below | ConPTY only (Server 2022 and 2025): start, 23 steps, quit |

**ConPTY.** Checked on 2026-12-31 with the release build on GitHub's
Windows Server 2022 and 2025: `gic demo` at 120x35, with keys through the
queue, a pull request, its diff, landed, the CI board, activity, help, a
filter and the palette, and a resize to 90x28 and back. After each step the
text of the screen was the same as on macOS and Linux. Colours, the window
of Windows Terminal itself and a real keyboard were not checked.

**tmux and the mouse wheel.** With `mouse on` (the default from 3.8), tmux
passes the wheel to an app in the alternate screen only when the app asked
for mouse events. Checked on 2026-09-28 with tmux 3.6b, `mouse on`, an
attached client and SGR wheel bytes: an app that asked for nothing, or only
for mode 1007, got no bytes, and tmux stayed out of copy mode; an app that
asked for modes 1000 and 1006 got the wheel events. tmux's `input.c` has no
case for mode 1007. With `mouse off`, the outer terminal handles the wheel.

Claude Code guessed synchronized-output support from the terminal's name
and got it wrong several times. If a terminal draws Git Console's frames badly,
ask it with DECRQM (`CSI ? 2026 $ p`) inside the start probe; never decide
by name.

## Tests

- `crates/gic/tests/terminal.rs` runs the real binary on a pseudo-terminal:
  cold start, a terminal that never answers the probe, the kitty push and its
  switch, the background from the answer or the config, a late background
  answer that must not become keys (after a late or an early attributes
  answer), an answer cut at the deadline (inside it or after its first ESC; a
  debug build takes the read-on time from `GIC_DEBUG_PROBE_EXTRA_MS`),
  `TERM=dumb`, key to frame, Ctrl-Z, the wheel and its switch, the OSC 52 bytes
  of `y` and `Y` over SSH, the OSC 8 link of the first row, and the same app in
  tmux (tmux sees that Git Console wants the wheel).
- `crates/tui/tests/render.rs`
  (`no_view_panics_at_any_size_or_under_random_keys`) draws every view at
  every size from 0x0 to 120x40, then under 300 seeded keys with the size
  changing between them. It runs in debug on purpose: overflow checks
  catch the size bugs a release build wraps silently.
