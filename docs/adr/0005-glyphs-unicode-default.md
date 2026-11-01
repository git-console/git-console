# 0005. Unicode glyphs by default, Nerd Font opt-in

Date: 2026-09-24
Status: Accepted. Amended by NEX-55 (glyphs without ambiguous width) and
NEX-262 (the hourly bar's blocks).

## Context
The brief requires the tool to work without a Nerd Font. Broken glyphs are
the top-ranked anti-pattern in report 3. Terminals give no reliable way to
detect which font is installed.

## Decision
Ship three icon sets: `unicode` (default, symbols such as ✓ ✗ ◉ ›), `nerd`
(opt-in through `icons = "nerd"`), and `ascii` (for limited consoles and
ssh sessions).

Amended by NEX-55 (founder, 2026-09-26): the `unicode` set uses no East
Asian Ambiguous glyphs, which terminals set to "ambiguous = wide" (common
with CJK) draw two cells wide. `●○–↓…▶` became `◉◦-▾⋯›`. Box-drawing borders
stay, as in every TUI. A test guards it (`theme.rs`).

Amended by NEX-262 (founder, 2026-10-31): landed's hourly bar uses the
block glyphs `▁▂▃▄▅▆▇█` (ambiguous width) as the one exception: braille
bars keep the width safe but looked too light. A terminal that draws
them two cells wide gets the ascii set (`[ui] icons = "ascii"`, the ramp
` .:-=+*#`). "Not read" is `⋅` (neutral), not `·` (ambiguous).

Amended by NEX-263 (founder, 2026-11-01): the activity heatmap uses the
shades `░▒▓█` (ambiguous width) as a second exception, for the same
reason; the ascii set has ` .oO@`. The diff's overview rail (NEX-258)
uses `⋅` for a stretch with nothing to mark, and the box-drawing `┃`
where the screen is, as the borders.

## Why
- gh-dash requires a Nerd Font and users complain. k9s (`noIcons`), yazi
  and rootle (`nerd_font = false` by default) all use a config flag. None
  auto-detects fonts.
- Plain Unicode symbols render in every modern terminal font.

Details: `docs/research/engineering/02-tui-architecture.md`, section 7.

## Consequences
- Every glyph comes from the icon set in `theme.rs`, never a literal in a view.
- At least one snapshot test per view runs with the `ascii` set, so layout
  never depends on glyph width.
