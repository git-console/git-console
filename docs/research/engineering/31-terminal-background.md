# 31. The terminal's background: dark or light (2026-10-23)

For NEX-61, part 1. Part 2 (built) tints changed diff lines with GitHub's
Primer `diffBlob` colours (values on NEX-61); a tint needs to know
whether the background is dark or light. This doc records how other tools
find out, what goes wrong, and what ngt does. Evidence strength: **H** is
a primary source (code, docs, an issue with a reproduction), **M** a
secondary one. The crossterm and terminal-colorsaurus code was read again
on 2026-10-23.

## 1. How to ask

The terminal answers `OSC 11 ; ? ST` (or `BEL`) with its background,
`OSC 11 ; rgb:RRRR/GGGG/BBBB ST`. Each channel has 1 to 4 hex digits
(XParseColor); some terminals send `rgba:` with a fourth channel.

| Tool | Query | Wait | Late answers |
|---|---|---|---|
| terminal-colorsaurus | `OSC 11`, then DA1 (`CSI c`). If DA1's answer comes first, the terminal does not read OSC 11. Ends the query with `BEL`. Skips `TERM=dumb`, `screen*` and `Eterm`. **H** [xterm.rs](https://github.com/bash/terminal-colorsaurus/blob/main/crates/terminal-colorsaurus/src/xterm.rs), [quirks.rs](https://github.com/bash/terminal-colorsaurus/blob/main/crates/terminal-colorsaurus/src/quirks.rs), [feature-detection](https://github.com/bash/terminal-colorsaurus/blob/main/doc/feature-detection.md) | 1 s | Not handled; [caveats](https://github.com/bash/terminal-colorsaurus/blob/main/doc/caveats.md) say so. **H** |
| Neovim | `OSC 11` and a DSR; its own input parser makes a `TermResponse` event. **H** `runtime/lua/vim/_core/defaults.lua` | 100 ms | Its parser reads them as answers. **H** |
| Helix | Mode 2031 (the terminal reports theme changes). **H** `helix-tui/src/backend/termina.rs` | — | — |
| lazygit | Colour scheme detection in `pkg/gocui/color_scheme.go`. **H** | — | — |
| hunk | `OSC 10`, `OSC 11`, then DA1. **H** `packages/hunk/src/core/theme/detection.ts` | 150 ms | — |
| Codex CLI | A probe at start (`terminal_probe.rs`); keys read during it are replayed (`startup_replay.rs`). It forked crossterm to add `parse_osc` (openai-oss-forks/crossterm). **H** openai/codex#23489, #22761 | — | Its crossterm fork parses OSC. **H** |

Why `BEL`: rxvt-unicode ends its answer to an `ST`-ended query with a
lone ESC, so a reader that waits for `ESC \` hangs. Asked with `BEL`, it
answers with `BEL`. colorsaurus first used `BEL` for urxvt only, then for
every terminal, because urxvt users set many `TERM` values (delta#1897).
Terminal.app always answers with `BEL`. **H** (colorsaurus `quirks.rs`)

The order rule: terminals answer queries in the order they came. If the
DA1 answer has arrived, the OSC 11 answer came before it or never comes.
colorsaurus cites the terminal-wg discussion
(gitlab.freedesktop.org/terminal-wg/specifications/-/issues/8). **H**

Lightness: colorsaurus classifies by perceived lightness. ngt takes CIE
L* of the sRGB colour (linear light, relative luminance, then L*) and
calls a background dark at L* 50 or below.

## 2. Where it goes wrong

- **Late answers become keys.** A reader that stops waiting leaves the
  answer for the app's key parser. Reports: anthropics/claude-code#12910
  and #92658, anomalyco/opencode#57345 (an answer split across reads),
  fish-shell/fish-shell#12379, stablyai/orca#20820, dandavison/delta#1707.
  **H**
- **crossterm 0.29 does not read OSC** (crossterm#1037 is open). Read in
  `src/event/sys/unix/parse.rs`: `ESC` followed by a byte other than `[`,
  `O` or ESC parses the rest as a key with Alt. So `ESC ] 11;rgb:… ESC \`
  arrives as Alt+`]`, the plain keys `1`, `1`, `;`, `r`, `g`, `b`, `:`,
  the digits and `/`, then Alt+`\`. A `BEL` end arrives as Ctrl-G. When
  ESC is the last byte of a read, crossterm reports Esc, then `]`. In ngt
  the `:` of `rgb:` opens the command bar, and later keys go into it.
  **H**
- **crossterm 0.29 and `CSI ? … n`.** `CSI ? 996 n` asks for the theme
  (dark or light) directly. crossterm keeps an answer it does not know
  (`CSI ? 997 ; 1 n`) in its buffer: the `?` branch only ends on `u` or
  `c`. Every key after it is then lost until one of those. ngt does not
  send it. **H** (parse.rs)
- **tmux** 3.4 and later answers OSC 10 and 11 itself, from the outer
  terminal's colours, and answers DA1 itself. **H** (tmux CHANGES,
  `input.c`)
- **GNU screen** passes OSC 11 to the outer terminal but answers DA1
  itself, so the colour answer comes after DA1, out of order.
  colorsaurus skips `TERM=screen*`. **H**
- **Latency.** colorsaurus's benchmark (`benchmark/raw.tsv`): most local
  terminals answer in under 0.3 ms; iTerm2 26 ms median, 56 ms p95; VS
  Code 26 ms. Over SSH the answer takes a round trip. **H**
- **COLORFGBG** is set only by rxvt/urxvt, Konsole and iTerm2, and goes
  stale when the user changes the theme (bugs.kde.org 336849). Not used.
  **H**

## 3. What ngt does

- Asks only in the TUI, never in the CLI or `ngt mcp`; only with
  `[ui] background = "auto"` (the default); only when `COLORTERM` is
  `truecolor` or `24bit` (a tint needs 24-bit colour), `TERM` is set and
  not `dumb`, `STY` is unset and `TERM` does not start with `screen`
  outside tmux (GNU screen, also over SSH). The TUI already needs
  stdin and stdout on a terminal. Not on Windows (no probe there).
- Sends `OSC 11 ; ? BEL` first in the existing start probe, before
  `CSI ? u` and DA1. No new wait: the 250 ms deadline of the keyboard
  probe (NEX-78) covers it, and the first frame does not wait for it.
- Takes the answer only if it came before DA1's answer. Reads `rgb:` and
  `rgba:` with 1 to 4 digits per channel. Anything else is unreadable.
- Unknown (not asked, no answer, unreadable) is `None`: part 2 draws no
  tint. `[ui] background = "dark"` or `"light"` sets it and asks nothing.
- When the deadline comes in the middle of the answer, or just after an
  ESC that can start it, reads on for at most 100 ms more.
- When the background was asked and an answer can still come (DA1 was
  late, the bytes stop inside the answer, or no colour answer came
  before DA1's), the event layer watches for 10 s: it holds Alt+`]` (or
  Esc then `]`), and when the next keys spell `11;` it drops them up to
  Alt+`\`, Ctrl-G or Esc then `\` (at most 64 keys). A lone ESC at the
  end of the probe's bytes is its first held key. Keys that do not spell it go on unchanged. A held
  key goes on after 100 ms without a next key. A late answer does not
  set the background: crossterm reads a late DA1 answer internally, so
  ngt cannot tell whether the colour came before it.
- Bytes read during the probe that hold an OSC answer, whole or cut, are
  never replayed as keys.
- One log line says the result and why: `terminal background
  background="dark" why="the terminal answered"`.
