# 0030. Theme roles and tones from the terminal's background

Date: 2026-10-31
Status: Accepted

## Context
The TUI drew every title and key bold and used only the 16 ANSI
colours. It had no tone for labels, no surface and no selection colour:
hierarchy came from bold and `DIM`, and `DIM` looks different in each
terminal. The founder found the screen heavy and hard to read (NEX-251).
Most users keep their terminal's default profile, which is often light
(Terminal.app and iTerm2 follow the system appearance). No ANSI hue reads
at 4.5:1 on every default (doc 39 §9). ngt already asks the terminal for
its background colour (OSC 11, doc 31) but kept only "dark" or "light".

## Decision
Views take every style from a role in `Theme` (`docs/specs/design.md`).
The default theme keeps the terminal's named colours for hues and takes
its neutral tones (muted, faint, rule, surface, selection) from the text
and background colours the terminal reports (OSC 10 and 11), blending
the text colour into the background until each tone meets its contrast
target on the selection. Without 24-bit colour, without both colours,
or when the terminal's own text cannot meet 4.5:1 on a selection, the
tones fall back to `DIM` and reverse video. Bold is off except for
alerts without colour.

## Why
- Built-in fixed palettes as the default (k9s, kdash) break on light and
  transparent terminals: k9s #1290, #3164. They stay opt-in (NEX-256).
- Plain ANSI with `DIM` (the old way) gives no hierarchy that holds
  across terminals.
- Codex CLI measures its tones from the terminal's colours with a
  contrast floor; the approach is proven in a ratatui app.
- The text colour is the ink, as in Codex. Blending white or black
  instead (the first draft of this ADR) made labels louder than the text
  on low-contrast themes: Solarized dark text is 4.75:1, muted came out
  at 7.6:1 (review of PR #309). The second query shares the first's
  guard: answers come in order before the attributes, and a late one is
  dropped as `10;` or `11;` (`event.rs`).
- A background no tone can meet its target on (mid-grey, Solarized) keeps
  the basic tier: a tone that fails its target is worse than `DIM`.
- Named hues keep the user's terminal theme. On a known background,
  ngt picks the named variant that reads (light red on dark; blue for
  cyan on light), and only on light with 24-bit colour uses fixed GitHub
  green and yellow, as no ANSI green or yellow reads on white.

## Consequences
- `App::set_background` takes the kind and both colours; `[ui] background`
  set by hand gives the kind only, so no tones. The log says which tier
  is on (`tones=`).
- The roles that feed `apply` are private, so no role goes stale.
- Snapshot tests draw without 24-bit colour and keep the basic tier; a
  render test draws the full tier (`the_list_takes_its_tones_from_the_background`).
- The header reads a failed sync by `alert`'s style: `alert` must stay
  distinct from plain text in every tier (bold without colour).
- A 256-colour tier is not built: it needs the background answer, which
  ngt asks only with 24-bit colour.
- Built-in themes (NEX-256) fill the same roles with fixed colours.
