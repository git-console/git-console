# Design

The look, tone and motion rules of the TUI. This page is the contract
for NEX-251 and its children (NEX-252 to NEX-259). Evidence is in
`docs/research/engineering/39-design-ui-ux.md`. Glyphs are in
`crates/tui/src/theme.rs` (ADR 0005); keys are in `docs/specs/keys.md`.

Status: decided 2026-10-31 by the founder; themes 2026-11-01. Built (NEX-252): the roles,
tones and hues below, bold off, key labels muted. Built (NEX-253): the
large header with its context block and grid, the small header with its
footer, whole hints, Ctrl-E. The API budget in the context block is not
built: the TUI has no rate-limit data yet. Built (NEX-254): the
PR list's row hierarchy, tabs, chips, banner, cursor and preview pane
below. The roles
faint, rule, surface and accent exist, but views take them up in NEX-253,
NEX-254 and NEX-259. Each child issue marks its part as built here when
it merges.

## Mockups

The founder chose the look from interactive mockups (open them in a
browser; buttons switch terminal palettes and options). They are in
`docs/research/engineering/39-mockups/`. A built part follows this
contract where the two differ; the table says where.

| Mockup | Section | Issue | State |
| --- | --- | --- | --- |
| `round2.html` | 1 Large header | NEX-253 | built; the API budget on the top line waits for rate-limit data in the TUI |
| `round2.html` | 2 Live change indication | NEX-255 | built in the PR list and landed: marks, tints and fades, the "N updated" chip, rows that keep their place |
| `round2.html` | 3 Command palette | NEX-257 | built: the box with the line on top, this view's actions with their keys, go to, recent PRs, commands, recent lines, ranking, Enter presses the key, `#123` from the cache, `@repo` filters the list, the merge key's verdict beside it |
| `round2.html` | 4 Preview pane | NEX-254 | built; below 120x30 `p` is not offered, so no hint says why |
| `round2.html` | 5 Diff: files, seen marks, overview rail | NEX-258 | heads, the overview rail, seen marks (`U`), the file order (`O`) and the files pane built |
| `diff-v2.html` | Diff v2: the files pane, its marks, next features | NEX-258 | the files pane built (from 140 columns, B1 marks), whitespace (`W`) and commit steps (`C`, `(` `)`) built |
| `diff-v3.html` | Diff v3: current hunk, search, Viewed writes, resume, the files pane's focus, since my review, moved code, seen time (D1 to D8; real frames) | NEX-295 to NEX-301 | chosen 2026-11-03 (each recommended option, doc 41 §6); building; the pane's focus (D5) built, with `tab/esc` as a mode key first in the hints, not `tab` last and `esc back`; moved code (D7) built, with the rule of the spike, not git's; Viewed writes (D3) built: the dialog opens after the diff left, so Esc keeps the marks, not `esc stay` |
| `round3.html` | 1 Built-in themes, dark and light | NEX-256 | built: the palettes, `[ui] theme`, `[ui] transparent` and the `:theme` picker. The founder chose from `themes.html` (real frames in each palette; switches for theme, variant, background, contrast and the picker's place) |
| `round3.html` | 2 Review queue for the agent era (`:next`) | NEX-261 | built: lanes, column heads, CI and review glyphs, who, waits, the gates (workflows wait, approved by bots only, dismissed reviews, re-review asked, commits and force pushes since your review), duplicates (`≃`, not `≈`: East Asian Ambiguous; Enter lists the PRs, as `o` already opens the browser), "since you looked" (`i`) |
| `round3.html` | 3 Effects that earn their place | NEX-255, NEX-268 | built: the ✓ tint after a write, the wait label, the main red badge (NEX-292) its pulse and the count arrows (NEX-268); the OS motion setting is NEX-268 |
| `round3.html` | 4 Calm data views | NEX-262 (landed per hour: built), NEX-263 (the others) | built: people and bots apart under the PR view's Review line, the activity heatmap, CI bars against a 30-day median, the PR life line (since NEX-385 the Journey line) |
| `themes.html` | Themes and the `:theme` picker | NEX-256 | built: palettes and picker A (docked); its variant and background rows name the config keys instead of `tab` and `b` keys |
| `cendre.html` | Cendre in real frames: hard, medium, soft, and light hard, medium, soft | NEX-306 | built: written by the shots test (`GIC_SHOTS_THEME`), not by hand. The founder checks it, then the theme in a real terminal |
| `landed.html` | Landed at 120x35 | NEX-262, NEX-255 | built: strip, hourly bar, red line, tabs, rows, `n`/`N`, change marks |
| `landed-health.html` | Landed: main health over the window (options A, B, C) | NEX-316 | built: option B, the Health tab (founder 2026-11-12). A pass on retry ends a streak, not the frames' NEX-335 rule. `→` and `×` are East Asian Ambiguous: the rows count streaks with a number (`2`, not `2×`), the preview says `red 2 times`, and a streak reads `#16722 · fixed by #16729`. Enter lists the check's landings through a new `/` term, `check:` |
| `launch-ux.html` | 1 The preview at 120 to 149 columns (real frames at 120x35) | #642 | built: option B, the pane below the rows, also in the issues view. The pane keeps two facts the frames leave out: the failing checks by name, and how old the data is, in its last row. The Merge words are the PR view's, at the whole width when long. From 120 columns, not 100 |
| `launch-ux.html` | 2 Column widths in lists (Landed at 120x35) | #643 | built: option B for every list. As in the frame, Landed's CI is the glyph alone and the author follows the title. A title has 40 cells before a column that only adds to the row shows |
| `67-mockups/issues.html` | Issues: the `I` view, the Flow row, the issue view (v2), triage (v2), links in the PR view and Landed | NEX-420 | chosen 2026-11-16: own view, Flow row, all in phase 1; triage v2 (decide fast, send once) chosen; the issue view v2 proposed |
| `68-mockups/bets.html` | Checked on this commit: the block in the PR view | #672 | built: the block under the Path, `CHECKED ON <head>`. Versions are short commit IDs, not `v4`: the PR view reads no version numbers (the x-ray does). No footer line. At most 10 reviewers (REVIEWS lists all). `:next` says the approval facts as row tags (`[approval old]`, `[bot approval only]`) and `/` terms (`approval:old`, `approval:bot`, `approval:unknown`), not as the mockup's CHECKED ON HEAD column: `:next` reads no tests, owners or runs, and a tag stays at 80 columns |
| `last-changes.html` | A Checks, B CI board (today and proposed) | NEX-418 | built (founder 2026-12-10): passing checks fold, the CHECKS line, no bar without a median, the cursor's whole row, checks that are gone, counts on the board. The CHECKS line counts all 42 passed checks, a commit status too; `1 check gone` follows the skipped ones as in the frame. The counts stand in the STATE column |
| `last-changes.html` | C Queue, D Viewed marks, E `gic landed` | NEX-251 | see their own issues |

Real frames of built views, with the terminal's tones, come from the
shots tool (`crates/tui/AGENTS.md`); compare them with these mockups
before a design PR.

## Principles

- Calm and matte. Most text is in the terminal's own foreground. Colour
  marks only what is not normal: a failure, a doubt, a change.
- The data is the interface. Show what the host said, or say that it is
  unknown. Every view shows the age of its data.
- One look and one navigation model in every view. Enter goes in, Esc
  goes out, `:` finds any action, `?` lists every key.
- Navigation is instant. No key waits for an animation.
- Motion is for escalation and for results of the user's own actions.
  Healthy live state is static.
- Every state has a glyph or a word, so nothing depends on colour alone
  (WCAG 1.4.1). `NO_COLOR` and the ascii icon set still show every state.

## Text roles

Views take every style from a role in `Theme`, never a literal colour.

| Role | Use | Target contrast on bg |
| --- | --- | --- |
| body | values, row titles, code | the terminal's own |
| title | a view's title, the title of a pane that has the keys: body in bold | the terminal's own |
| muted | group names (`Theme::head`), labels, repo, number, author, age | 4.5:1 |
| faint | column heads, hints' separators, bots and unknown authors | 3:1 |
| rule | separators and borders | none (decoration) |
| surface | chips, panels | none |
| selection | the selected row | body, muted on it: 4.5:1; faint 3:1 |
| accent | the one accent: active tab, cursor, links, the update tint | 4.5:1 |
| good | CI passed, added lines | 4.5:1 |
| alert | CI failed, removed lines, errors, the escalation tint | 4.5:1 |
| warn | stale, unknown, cut, a narrowed list's count | 4.5:1 |
| pending | running, waiting, open thread | 4.5:1 |
| new | new since you looked, notable | 4.5:1 |

Rules:

- Bold marks only the one element in focus (a view title or the
  selected row's title). Never bold with an ANSI colour: many terminals
  then draw the bright variant. Without colour, alerts are bold. The
  `title` role holds it (NEX-286): each view draws its title with it
  (`Landed`, `Activity`, `CI`, `Overlap`, the PR's title in the PR view,
  checks, x-ray and compare, the check in the job log, the path, the
  doctor's command); `:next`, search, the diff and the PR list have no
  title line. A section head inside a view is not a title.
  Exceptions until their view is redone: a suggestion with hidden
  characters (NEX-243, a security cue) and thread author heads in the
  diff (NEX-258).
- Rules (separators) use the `rule` tone, as landed's: the
  PR view's rule under its facts, the rule above activity's and
  landed's detail, and a rule in a description (NEX-286).
- Muted and faint text meet their targets on the selection too, so the
  selected row needs no other text colour. (A built-in theme whose
  muted tone fails on its selection draws muted text in body there.)
- Without colour, the selected row uses reverse video.

## Colour tiers

The default theme `terminal` follows the terminal's colours. Git Console reads
the text and background colours (OSC 10 and 11) at start, without
waiting on the first frame (doc 31), and again when the window gains
focus, so a switch of the OS between dark and light shows when you come
back (NEX-284).

| Tier | When | Tones |
| --- | --- | --- |
| Full | 24-bit colour and both colours from the terminal | muted, faint, rule, surface and selection blend the text colour into the background; muted and faint start at a share of the text colour and move toward it until they meet their target on the selection |
| Basic | 256 or 16 colours, no answer, `[ui] background` set by hand, or a terminal whose own text does not meet 4.5:1 on a selection (Solarized, mid-grey backgrounds) | `DIM` for muted and faint; reverse video for the selection |
| None | `NO_COLOR` | glyphs, words, reverse video, underline; alerts bold |

Shares of the text colour: muted from 0.62, faint from 0.45, rule 0.22,
surface 0.07 (dark) or 0.05 (light), selection 0.16 (dark) or 0.11
(light). Targets: muted 4.5:1, faint 3:1, with a small margin. A tone
is never louder than the terminal's own text.

Hues are the terminal's own named colours. On a known background each
takes the variant that reads on vanilla defaults (doc 39 §9):

| Role | Unknown | Dark | Light |
| --- | --- | --- | --- |
| alert, removed | red | light red | red |
| good, added | green | green | green; GitHub `#1a7f37` with 24-bit colour |
| good (colour-blind) | blue | light blue | blue; GitHub `#0969da` with 24-bit colour |
| warn | yellow | yellow | yellow; GitHub `#9a6700` with 24-bit colour |
| matched | yellow, underlined | yellow, underlined | underlined only; GitHub `#9a6700` with 24-bit colour |
| accent, pending, new, hunk | cyan | cyan | blue (cyan with the colour-blind palette); GitHub teal `#006a80` with 24-bit colour |
| notable | magenta | light magenta | magenta |

Hue targets hold on the background; on the selection a hue can fall
under 4.5:1, and its glyph or word still says the state. Code in a diff
never takes a shade of the added or removed colour.
A 256-colour tier (the nearest index that meets the target) is not
built: it needs the background answer without 24-bit colour.

## Themes

`terminal` is the default. Built-in themes (NEX-256, founder
2026-11-01) are fixed palettes for 24-bit colour, each a dark and a
light variant under one name: `primer` (GitHub dark dimmed and light),
`kanagawa` (dragon and lotus), `everforest` (dark and light, medium),
`catppuccin` (mocha and latte). Cendre (NEX-306, founder 2026-11-05)
has three depths under upstream's names, `cendre` (hard),
`cendre-medium` and `cendre-soft`. Its dark depths are upstream's; its
light depths are Git Console's own: the same hues on ash paper, derived in
OKLCH. Light hard is the brightest paper with the strongest ink;
medium and soft are warmer, darker paper. Values and sources
are in `crates/tui/src/themes.rs`; the MIT notices are in
`THIRD-PARTY-NOTICES.md`.

- `[ui] background` picks the variant: `auto` follows the terminal's
  answer (dark until it answers, or when it does not).
- A theme paints every cell: the views draw roles, and after each frame
  `Theme::paint` puts the theme's text colour where a view left the
  terminal's, and its background where a cell has none. Popups clear
  their area, so the paint runs over the whole frame. `[ui]
  transparent = true` leaves the background to the terminal; then the
  theme draws only once the background's kind is known (config or the
  terminal's answer), never on a guess.
- Contrast: where an upstream colour misses its target (text and hues
  4.5:1, faint 3:1, with the tones' margin), it moves toward white on a
  dark theme and toward black on a light one, in 2% steps, until it
  meets it. So it keeps its hue (NEX-306; before, it moved toward the
  text colour and could lose it). Muted and faint meet their targets on
  the background and the surface (chips, banners). A state also meets
  its target on the selected row, and pass and fail on their own diff
  tint. Code meets it on the background and on both line tints. A diff
  tint gives way toward the background until code on it reads at
  4.5:1; the tint of moved code until every colour of code does
  (NEX-300). On the selected row, a muted or faint tone that misses its
  target there draws in the next stronger one (text, or muted).
- Roles: the accent is the theme's UI colour (blue in most; Cendre's
  ember); pending, new and hunk share one colour (new and pending share
  a glyph); notable is its purple. The colour-blind palette draws passes
  and added lines in the theme's blue, also where the accent is no blue.
- Syntax colour (NEX-306): core gives each run of code a role (comment,
  keyword, function, type, literal, field; `gic_core::syntax::Role`)
  besides its palette index. A built-in theme colours the roles with
  upstream's own syntax colours; comments take muted. Code never takes
  the pass, fail or hunk colour: where upstream's colour for a role is
  one of those, the role takes the next of upstream's own (noted at
  each table). The terminal theme keeps the palette index.
- Without 24-bit colour, or with `NO_COLOR`, a theme does not draw: the
  terminal's colours stay. No 256-colour quantising.
- `:theme` (built; founder 2026-11-05) opens a box at the lower right
  without dimming the view. It has one row per family: terminal,
  primer, kanagawa, everforest, catppuccin, cendre. Each row shows its
  theme's pass, fail, running and unknown glyphs in that theme's
  colours. Cendre's row shows its depths as chips, `‹hard› medium
  soft`, the chosen one marked (ascii `<hard>`). Keys: `j`/`k` preview
  a family live; `h`/`l` (and `←`/`→`) change the depth on a row with
  depths and do nothing elsewhere, and the border offers them only
  there; moving onto Cendre's row shows its last chosen depth, or the
  configured one. `b` cycles the mode, auto → dark → light (`[ui]
  background`); `t` switches the background between the theme's and
  the terminal's (`[ui] transparent`). Each previews live. A fact row
  shows the modes as chips and what auto takes now (`auto: dark now`,
  or `auto: dark until the terminal answers`); one more shows the
  background. Enter keeps all three and writes the keys that differ
  from what the file holds (comments kept, ADR 0031); with none, it
  says so. The file's look changes only when a write succeeds, so a
  failed write is tried again by the next Enter. Writes run one at a
  time, in order. A depth kept with Enter shows again the next time
  `:theme` opens in the run. Esc or `q` restores all three. Where the
  terminal may not be asked (`terminal::may_ask_background`), auto
  says so instead of "until the terminal answers". When the config set the mode, auto asks the
  terminal then. Without 24-bit colour or with `NO_COLOR` it says
  which, and Enter still saves; a transparent theme whose background is
  not known yet shows no theme's colours and says so. A short terminal
  drops the facts first, then scrolls the list; the border keeps its
  keys (`g/G` gives way first where it is narrow). `:theme <mode>` and
  `:theme <name>` set and save one key at once. Views that keep styled
  rows key them on `Theme::stamp`, which every theme, mode and
  background change renews, so a preview never shows old colours.
- `:doctor` shows a Theme section before its checks: the theme, the
  mode, what the terminal answered (or `no answer`, `not asked`),
  whether the theme draws and why not, and transparent.

## Words

One fact has one word in every view, the CLI's human output and the
help (founder, 2026-11-24; doc 73, section 5; GitHub #671 item 4). A
view never makes its own word for a fact that is in this table. Narrow
is the form for a column or a cut line; wide is the form for text.

| Fact | Wide | Narrow |
| --- | --- | --- |
| Age of a view | `synced 2m ago` | `2m ago` |
| Age of one fact | `as of 2m ago` | `(2m ago)` |
| No read yet | `not read yet` | same |
| Unknown | `not known`, with the reason | `?` |
| Not released | `not released` | `–` under a heading; never blank for unknown |
| Commits that wait for a release (NEX-407) | `not released (3 commits since v2.101.4)` | `not released` |
| In a prerelease (#904) | `in v4.2.0-rc.1 (pre) · no stable yet` | `in rc.1 (pre)` |
| Check, branch | a check is `failing`; a branch is `red` | `✗` |
| Checks counted on the CHECKS line | `2 failed, 1 running · 41 passed` | `✗ 2 ◉ 1 ✓ 41` |
| Bot | `dependabot (bot)` | `dependabot` with a muted `b`, never cut off |
| You | `you` | `you` |
| New since your visit, or changed by a read | `new` | `✦` (ascii `$`), in every view |
| Hidden by a filter, by the scope | `12 of 40`, `3 outside scope` | same |
| First stage of a path (NEX-449) | `PR` (JSON keeps `review`) | same |
| Approved, its merge waits (NEX-449) | `approved, not merged yet`; `ready to merge` when GitHub says it can merge (the PR view alone reads that) | `approved` |
| Approved by bots alone, its merge waits (NEX-449) | `approved by bots only`, also when GitHub says it can merge | `approved by bots` |

- One age, said once (NEX-449, `status::ViewAge`). A view says the age
  of its data one time: the PR view in its header, the preview in its
  last row (`data from`). A fact says its own age (`as of 2m ago`) only
  when that is another one, as `ago` rounds it. So an older fact always
  says it. When the PR view's data is past its limit (`STALE`), or its
  last read failed, each fact of it says its age, also while a new read
  runs and the header says `updating`: until the read ends no fact is
  newer (`Fresh::past_due`). A fact Git Console does not know says so and why.
  The CI fact is as old as the older of its state and its counts.
- AGE is always the time since the PR or issue was opened.
- `:next` shows WAIT: since your review was asked, or since the reply.
  `?` when GitHub gave no time. One cause with no known time gives `?`,
  never a shorter wait. WORKING and MERGING rows show no wait (#797).
- Times come from `gic_core::time::ago`. Words for a standing come from
  core (`gic_core::standing`), never from a view.
- Filter words keep all their aliases. The same term means the same in
  every view (#868).

## Layout

- The top line, on a place, lists the places with their keys (NEX-450):
  the PR list, the queue, issues, landed, CI, activity. A fresh reader
  found neither the queue nor the CI board without it (doc 77). The one
  on screen is marked as a tab is: underlined, in brackets without
  colour, and without its key.
  ```
  gic  PRs  Q queue  I issues  L landed  M CI  A activity   F 4 off track · synced 3m ago
  ```
  The places take only what the rest of the line leaves: the demo mark,
  the scope, the account, the freshness's room, the red branch and what
  is off track all come first. From 120 columns the line names the
  account beside the places only when that tells accounts apart
  (NEX-462): this machine has a cache of two or more on the host, the
  host is not github.com, or the account just changed. Before, the name
  took the room of CI and activity from 120 to 139 columns. In that room stand the PR list, the queue
  and the place on screen, or none of them; then the other places in
  their order while each fits whole. A place that is not there has its
  key in the hints when they have room, and always in `?`. With no room,
  in a view above a place, or in one with a filter of its own
  (`:landed --repo x`), the breadcrumb stands there. A message stands
  beside the places when it fits, else in their room, until the next key.
  While letters go to an input, a dialog or the help, the cells of the
  keys are blank and nothing moves. In Following opened with `F` the line
  says `Q queue`, marked: `Q` opens the queue as it was left.
- One line of keys at every size, the footer (NEX-450). From 35 rows a
  blank row stands under the top line. The hints say first what to do
  with the row, then the queue, then the row's diff and checks, then the
  other places.
- Git Console starts on the queue (NEX-453, founder 2026-12-30): it says what
  needs the user, with the reason. The PR list lies under it. The hints
  say `esc PR list`, not `esc back`, as the user never was there; `q`
  quits at both. A place opened from the start queue goes back to it.
  `[ui] start = "prs"` starts on the list. The first frame waits for the
  queue's rows for at most 50 ms. In a first run the queue says `Reading
  your PRs and issues from GitHub`.
- With `start = "prs"`, in the first three starts of an account the PR list ends with one line
  that says where to begin (NEX-452): `Q shows what needs you, with
  reasons · ? lists all keys`. It goes for good when the queue (also at
  its Following tab, `F`) or the help opens. It takes a row only where the
  view keeps 11, and never beside a problem that stops every read. A start
  counts when a frame showed the line. The count is in the prefs file; with
  a file that cannot be read the line does not show. `gic demo` has no
  such line.
- After Ctrl-E, on large terminals (120x35 and up): a context block and
  a hint grid grouped by purpose (navigate, act, view, go to), then a
  last column, MORE (founder, 2026-11-03, NEX-293). Each heading names
  only its own keys. A key its group has no room for goes to MORE, the
  most used first; what still does not fit is in `?`. The headings are
  faint, MORE too. A heading shows only over a column that holds keys
  (NEX-394); a blank cell (below) counts, so the heading does not blink
  as the cursor moves. An empty column keeps its cells.
  The view's own keys come first; `esc back`, `q quit` (at the list and the start queue)
  and `? all keys` always show, on the bottom rows of their column's
  last sub-column, so they are in one place at every width.
  ```
  NAVIGATE              ACT             VIEW             GO TO           MORE
  j/k scroll            v approve       r      sync      : command       L landed
                        c comment       t      outline   d diff          C checks
                        o browser       b      fold      A activity      T x-ray
  esc back                              ctrl-e header    ? all keys
  ```
  The columns have fixed widths for each terminal width, so a heading
  never moves while the terminal keeps its size. At 120 columns
  NAVIGATE is 22 cells (it holds the mode keys and long keys such as
  `tab/1-4`), the others 16 or 17; a wider terminal shares its extra
  cells equally. From 160 columns the context block takes 38 cells and
  the five columns share the rest equally, 32 each at 200 columns
  (NEX-283). A column of 32 cells or more holds two sub-columns of
  keys (8 keys), but only when that shows every key one column shows,
  and more. A label that does not fit takes its short form; a key
  whose short label does not fit goes to MORE. Every short label fits
  its group's column at 120 cells (`every_hint_has_a_short_label`).
  A key that cannot act on the row under the cursor but can on other
  rows keeps its cell, blank, in the grid and the footer: moving the
  cursor moves no key. A key that cannot act in the view drops out
  (founder, 2026-11-03, NEX-280).
  Ctrl-E hides the grid again; the choice is saved per account.
- The breadcrumb (NEX-282, founder 2026-11-03) is on the top line,
  after `gic`: one step per view, joined by `›`. Each step names its
  view with one short noun (`queue`, `ci`, `x-ray`, `diff`, `doctor`);
  the list's step is its section's title. A step that shows a PR adds
  the PR's number before its noun (`#4812 checks`), unless the step
  before it shows the same PR; the PR view's step is the number alone.
  The issue view's step is `issue #4788`: a number alone is a PR's.
  A step names what it shows when the noun does not (`log Tests`,
  `path src/a.rs`, `compare v1..v5`), once: after `compare v1..v5` the
  diff is `diff`. A top-level view starts the breadcrumb, without the
  list's section. So does a PR that the section does not list, such as
  one `:xray pr` or `:pr` opens: the breadcrumb does not say it came
  from there (NEX-349).
  ```
  wide:   gic · queue › #4812 › diff
          gic · ci › #4812 checks › log Tests
          gic · ci › landed › a1b2c3d runs › log Tests
          gic · doctor
  narrow: gic · #4812 › diff
  ```
  From 120 columns it shows every step. When the room is short, it
  leaves out whole steps from the start and puts `⋯ ›` in their place
  (`gic · ⋯ › #4812 x-ray › compare v2..v3 › diff`); it never cuts a
  word (NEX-349). Only the last step alone is cut in the middle, when
  even it does not fit. Narrower, it shows the last two steps, else the
  last one, each whole; the first step shown keeps its PR's number. A message
  takes the breadcrumb's room the same way. The PR view's step always
  keeps its number (`#4812 checks › #4812` after `p` in the checks). A
  thread has no step: it opens inline in the diff, so the founder's
  example `diff › thread` does not occur.
- Back (Esc, `[`; NEX-278) shows the view under as it is now. The PR of
  the highest view on the stack that shows a PR (the PR view, its
  checks, its diff, its x-ray, a compare) stays fresh: its 15 s refresh
  and the x-ray's head follow-up continue. When no such view stays, no
  PR stays fresh. The path view reads its rows again as stored, and
  keeps its old rows until the answer comes. GitHub gets a request only
  under the open rule, when the stored copy is due. The x-ray reads
  again only after a view of another PR was above it: that PR's open
  stopped its head follow-up. Else the follow-up shows a new head, and
  Back costs nothing. A view that gets its PR's updates while hidden
  (the PR view, the checks, the diff) reads nothing. The compare, the
  job log and the doctor never read on Back: the compare's read counts
  again from the start, and the job log and the doctor ask GitHub.
- The main red badge (NEX-292, founder 2026-11-03) is on the top line
  of every view, beside the freshness. It says that a default branch of
  my world is red now, with the repo and how long. More than one: how
  many, with no repo and no time.
  ```
  gic · queue                    ✗ main red · org/api-gateway 2h · synced 3m ago
  gic · queue                              ✗ main red · 3 repos · synced 3m ago
  gic · #4812 checks › log Tests                  ✗ main red · synced 3m ago
  ```
  My world is every repo with a PR in my sections or in `:next`'s
  searches, and those in `[changes] repos` (`config.md`).
  The facts are the `:ci` board's: `ci::branches` over the same stored
  rows, for the same repos. A branch is red when its newest settled
  commit failed CI. A commit whose CI runs, that has no run, or whose CI
  is not known settles nothing: Git Console looks at the commit before it. So an
  older red stays until a newer commit passes, and a branch with no
  settled commit in reach shows no badge.
  How long comes from when the first red commit landed, of the workflow
  red the longest. With no stored start for a red workflow, it may be
  the oldest, so the badge shows no time. So too when no green run is
  stored. The session reads after each world sync and at each account's
  start, from the cache only, and tells the app when the facts changed.
  A green branch takes the badge away at that read; a failed read or
  sync changes nothing. Another account's badge goes at once.
  Each red repo's last good landed sync comes with the facts. The badge
  is stale by the `:ci` board's rule: its stalest red repo synced more
  than 60 s ago, or a red repo never had a good sync. A running read
  does not change that. At start the badge comes from the cache and keeps the age of its
  last successful sync. The session sends a newer sync
  time alone once the time the app holds is 30 s old, not at each sync,
  and only while a branch is red. The first known sync time goes out
  at once.
  A stale badge (founder, 2026-11-05) says `main was red`, in `warn`
  with the same glyph. Its time is when Git Console last saw the branch red,
  the age of that sync, not how long it is red. With no good sync it
  shows no time. A count shows none either.
  ```
  gic · queue                ✗ main was red · org/api 14h ago · synced 3m ago
  gic · queue                      ✗ main was red · 3 repos · synced 3m ago
  gic · #4812 checks › log Tests        ✗ main was red · synced 3m ago
  ```
  It turns stale as time passes, with no new read: the frame compares
  the sync time with the limit. A newer sync takes it back.
  Every form of a stale badge says `was red`. If none fits, the badge
  hides whole: it never shows stale facts as `main red`.
  The tone is `alert`, the role of landed's red line; stale, `warn`.
  Without colour both are bold, and the glyph and words say what; ascii
  says `x main red` and `x main was red`.
  It pulses once when a main turns red (NEX-268): two cycles of 600 ms,
  each in 8 eased steps of the `alert` tint behind its words, then it is
  static. The words are in the body colour while they have a tint: `alert`
  does not read on its own tint. The peak is the escalation's 30%, or the
  most at which the body colour keeps 4.5:1 in that theme. No text moves. A main turns red when it passed at the session's
  last read and is red at this one: never from the cache at the start (the
  first sync after a start compares with the stored read), at a repo's
  first sync, when a scope shows a repo again, or at the commit it was
  last red at: while that commit's CI runs again, the commit before it
  decides the branch and can pass. The pulse starts at the
  first frame that shows the badge; a badge with no room then does not
  pulse later. A green main ends it. It draws 16 frames more than the
  first, and the app asks for none after. Only `motion = "full"` with
  24-bit colour and the terminal's own colours has it.
  The app draws it apart from the view's `status` line, so it never
  reads as a failed sync: only that line sets the wide room.
  Room on the top line, first served first:
  1. `gic`.
  2. The freshness: its room is fixed, and the badge never takes from
     it. A failed sync keeps its words and its wide room. Every view
     says how old its data is, also at 40 columns (NEX-224). With no
     sync time yet it says `updating · not synced yet`, never "no data":
     a first sync shows the rows of its first pages before it ends.
     STALE (NEX-338) means: no read of this view's data runs, and it
     is past due. Past due counts from the end of the last good read
     when the view knows it (the PR list, Activity and Landed), else
     from the data's age. It is two missed polls: 30 s for the feeds
     and the PR view, 60 s for the PR list. Data under a
     minute old is never STALE, in any view: its age says `just now`,
     and ages repaint by the minute. The age shown is always the
     data's: a feed's stalest repo read, a section's sync start.
  3. The scope (NEX-321), after `gic`: whole, or cut at the end when
     more than 8 cells are free, or not at all.
  4. The account where it shows. After an account switch on a narrow
     terminal, `(was old@host)` goes first, then the login is cut; the
     host stays whole (`· torb⋯@github.com`), so the same login on two
     hosts never looks the same.
  5. A message, then the breadcrumb, by their own rules. The badge
     never shortens them. The places, which stand where the breadcrumb
     does, come last of all (NEX-450, see "Layout"). A long message hides it until the next key.
     A message at start must fit whole at 80 columns, about 50 cells
     (the cache rebuild's, NEX-431, in `cache-schema.md`).
  6. The badge: what is left. It shows whole, or as `✗ main red`, or
     not at all. A name or a number is never cut. Each form is measured
     as it shows: stale words are 4 cells longer, and `ago` 4 more, so
     a stale badge drops to its short form sooner.

  The whole form must fit beside the freshness's room, not only its
  words: `updating` moves the badge, and it still says the same. The
  short form takes what is free now, so a long breadcrumb hides it less
  often. It can still go for the length of a read: with a breadcrumb of
  51 cells or more at 120 columns, `updating · data from 1m ago` leaves
  9 cells, and it needs 10. The badge has no key: `:ci` lists the
  branches.
  7. What is off track (#670): `F 3 off track`, with the key that opens
     it, before the badge. It takes
     what the badge leaves beside the freshness's room, whole or not at
     all, so it goes first, and it never moves or shortens the badge, or
     stands where the badge found no room. Old, it says its age, `3 off
     track (2h ago)`, in `warn` with `alert`'s bold, as a stale badge.
     In Following it has no key: it is open.
  ```
  gic · queue  3 off track · ✗ main red · org/api-gateway 2h · synced 3m ago
  ```
  It is in `alert`, bold without colour, and has no glyph: the words say
  it. `F` opens the changes. Which ones count: `follow.md`, section 4.
- The scope (NEX-321, founder 2026-11-08) is on the top line, right
  after `gic`, so a long breadcrumb never hides it. It names the scope
  in `accent`; while the views on screen show what the user asked for
  outside it, it says `outside scope` in `warn`. A saved scope that
  cannot apply (its name left the config) says `scope work?` in
  `alert`, and a message says why: views then show all they read.
  ```
  gic · scope work · queue › #4812 › diff         synced 3m ago
  gic · outside scope work · #9001 › diff        synced 3m ago
  ```
  Outside means: a `/` filter with a full `repo:owner/name` the scope
  does not hold, or a PR view, its checks or its diff for a PR outside
  it, from the top view down to the list or the top-level view it
  opened from.
  A view with a scope counts what it hides, in three places: a muted
  line under the rows (`12 PRs outside scope work · S changes the
  scope`; `:next`: `3 more wait on you outside scope work`, `1 more waits`), the
  `showing` fact (`5 of 7 PRs, 12 outside`), and the empty state (`No
  PR in scope work.` and the line). Tab counts count only the rows in
  the scope.
  Activity, landed, `:ci` and `:overlap` read my world under the scope
  in the session, so their counts, heatmap and summary lines follow it.
  They say what it hides at the end of the status line, muted (`· 3
  repos outside scope work`; `:ci`: `· 3 repos, 2 PRs outside scope
  work`), and an empty feed says why: `No repo of yours is in scope oss
  (3 repos outside it) · S changes the scope`, never "nothing yet".
  People terms (NEX-320) hide rows in the same places: the feeds say
  `· 1 repo, 12 events outside scope work` (Landed: `commits`), the
  heatmap's title names the scope, and the heatmap and every count
  follow them in SQL. A red main, its badge, Landed's releases and
  Health follow the repos alone; beside a release's own count, the
  rows listed say `· 4 in this window and scope` while people are hidden.
  Landed whose people hide every landing keeps its tabs, and Health its
  checks. While the people stop a mark, the look says `✦ 10 new, or not
  seen without the scope` (`nothing new in the scope`), with no time,
  and `--since last` names its window by the mark (`since the last mark,
  3h ago`) in the header, on the By PR tab and in the fact. A term the view has no field for is
  said, muted, two by name and more as a count (`author:kim and 19 more
  do not apply here`): on the line under the rows (`actor:lena does not
  apply here · S changes the scope`, after the count of what is outside,
  if any; shorter, `actor:lena not here`, where the key would not fit),
  last in Activity's and Landed's notes, under Health's rows, under the overlap
  map's title, and on the head of the part of `:ci` (`DEFAULT BRANCHES ·
  -author-kind:bot does not apply here`).
  Label terms (NEX-320) follow the people terms: they hide rows in the
  lists, `:next`, issues, search's PRs and `:ci`'s MY PRS, and are said as
  above in the other views (the table is in `config.md`). Search has both kinds of
  rows: while landed commits match, its line says `label:bug does not
  apply to commits` (shorter, `label:bug not on commits`).
  Search reads the cache under the scope in the session too (NEX-325).
  The matches it hides go on a muted line under the hits, as the
  list's (`1 PR, 2 landed commits outside scope work · S changes the
  scope`), and in the `PRs` and `commits` facts (`41, 1 outside`). When
  the scope hides every match, the status line says `No cached PR or
  landed commit in scope work matches.`, never "no match". A full
  `repo:owner/name` outside the scope is an explicit ask.
  The `S` picker shows each scope in words a person reads at a glance,
  not in filter syntax: `only acme/*, cli/cli · hide acme/dotfiles`,
  `all · hide noisy/*` (`acme/*` is the whole org, `*api*` a part of a
  name). Words that add up share one `only`, and each part must hold:
  `only acme/* · only @lena · hide author-kind:bot`; each `label:`
  word is a part of its own (`only label:bug|ui · only label:p1`). Each row counts what it would show and hide in the view under
  it, and the counts never give way: the words are cut first. While the
  user types, the line itself is a row with its own counts, and the
  word being typed lists up to six repos, orgs, people and labels Git Console
  knows (`org · 12 repos`, `repo`, `hide repo`, `person`, `label`, or
  `hide 2 people` when the login is a part of another); when no name holds the word, the names
  an edit or two from it (`org · did you mean it?`). With nothing typed,
  `none` is the first row, then the named scopes, the last typed ones
  and the hide and only rows of the PR under the cursor; the picker
  opens on the row in use. A word still being typed puts its
  completions above the line, so Enter takes a real repo; a line whose
  words all name a known repo comes first. Under the rows, in `warn`,
  it says why a line is no scope, or which word names no repo you know
  (`no repo you know matches acme/ap · tab completes`); a failed Enter
  says it in `alert`.
  ```
  ┌ scope ───────────────────────────────────────────────────────────┐
  │ S acme -acme/dot▏                                                │
  │                                                                  │
  │› -acme/dotfiles     hide repo               41 in, 160 outside   │
  │  acme -acme/dot     only acme/* · hide acm⋯ 43 in, 158 outside   │
  │  no repo you know matches acme/dot · tab completes               │
  └ type owner/name, an org, @login, -hides · tab complete · enter use ┘
  ```
- The context block (NEX-291, founder 2026-11-03: "fill it per view",
  as landed does): the account, then up to three facts of the view on
  top, a muted label of at most 8 cells and a value of at most 19
  cells, 27 from 160 columns (NEX-283). Two blank cells at least stand
  between the value and the first key (NEX-251, founder 2026-12-10), as
  between two columns of keys: with one, `1 snoozed enter open` read as
  one text. The value gives way, never a key, and no column moves. A longer value is cut between its parts (`, `), else between
  words, so a count stays whole or goes (`6 rows: 3 PRs⋯`); only one word
  too long (a name) is cut in the middle. A part that is on the same
  screen goes with no `⋯` (founder, 2026-12-10): `:next`'s snoozed count
  is on its tab, the issues' order on the tabs' row, what is not known on
  the CI board's and overlap's header, what a scope hides on its own
  line, the older head, the cut list and the lines in the header of the
  checks, the diff and the x-ray. Facts come from what the view holds; a fact
  the view does not know says `not known`, never 0 or a likely value.
  Inside a count, a part Git Console does not know is `?` (`1 red, 2 green,
  1 ?`). Data for an older head, which the view warns about, says
  `old head` after its first part, in warn (`3, old head`); an x-ray
  commit list for an older base says `old base` (NEX-382). The block
  never repeats the top line's freshness. Per view:
  - PR list: `showing` (`5 of 7 PRs`), `sort`, `filter`.
  - Landed: `showing` (`41 commits`), `main` (`1 red, 2 green, 1 ?`),
    `filter` (the tab and the `/` filter).
  - Activity: `showing` (`7 events`; in By PR `6 rows: 3 PRs, 3 refs`),
    `window` (the feed's: `last 7 days`, `since you looked`), `filter`
    (in By PR the tab first, as landed).
  - `:next`: `showing` (`6 in queue, 1 snoozed`, under 160 columns
    `6 in queue`, as the Snoozed tab has its count; filtered `3 of 6
    in queue`; `?` while a search never synced), `oldest` (`waits 17h`,
    the oldest known review request of the whole queue, `waits 17h, 1
    ?` when some requests have no time; `none`), `filter`.
  - CI board: `main` (as landed), `my PRs` (`2 of 7 failing, 1 ?`),
    `filter`.
  - PR view: `state` (`open, draft`), `CI` (the PR view's CI word),
    `updated` (`12m ago`).
  - Diff: `files` (`5, +40 −12`; `300 of 3000` when GitHub lists only
    some), `seen` (files seen whole here, as the header), `viewed` (GitHub's
    marks for this head: `2 of 7, 1 ?`; `at least 2 of 7` when the marks
    are not whole, #977). A commit step or a versions
    diff shows only `files`.
  - Checks: `checks` (the newest run of each; `, more not read` when
    the host cut the list), `failing`, `running`.
  - A landing's runs: `runs`, `failing`, `running`. All three say `not
    known` until a complete runs list says: a list that does not reach
    the landing can miss runs.
  - Job log: `job`, `lines` (`, start cut` when only the end was read),
    `errors` (`3 marked`).
  - x-ray: `commits` (`3`, or `250 of 300`), `versions` (numbered
    pushes; `2 + ?` with a group whose pushes are not known; `not
    known` when none has a number), `threads` (`3, 2 open`, or `3 of
    5, 2 open`).
  - Path: `path` (`file`, `folder`, `not on main`), `open` (`2 PRs, 1
    ?`), `merged` (`4 in 30d`, with `not whole` or `cut` as the section
    says).
  - Search: `query` (of the results shown), `PRs`, `commits`.
  - Overlap: `overlap` (`4 of 9 PRs, 2 ?`), `groups`, `files` (`5
    shared`).
  - Doctor: `result` (`all ok`, `1 warning`, `1 failed`), `checks`,
    `flags`.
- Smaller terminals: one context line on top, one footer line of whole
  hints joined by `·`. A hint is never cut; `? all keys` always shows,
  except while the user types: then the hints are the input's keys, as
  `?` types a character (`enter apply · esc clear · tab complete`; `esc
  undo` while an applied filter is refined; founder 2026-11-02,
  NEX-259).
- Lists: section tabs with counts; the active tab underlined, its count
  in the accent (brackets without colour). Landed's, Activity's, `:next`'s
  and the PR list's tabs draw through one helper (`components/tabs.rs`,
  NEX-286, NEX-405): the others a
  faint number, a muted name and the count; what the view adds (`· 2 not
  known`) after them; then a rule to the end of the line when it fits.
  When the tabs do not fit, the other tabs' names give way one at a
  time from the right (NEX-340): `[1 All 45]  2 Red 14   3 Reverts 0
  4 2   5 24   6 45`. A tab with no count (Landed's Health) gives its
  name last: `7` alone says nothing.
  Each PR list tab counts its section as stored, the PRs in the scope
  but not under the `/` filter (the filter has its own count): `[1 Needs
  my review 7]  2 My PRs 3   3 My failing PRs (2 of 5)   4 Involved ?`.
  `?` (muted) is a section that never synced; `(2 of 5)` or `(2+)` (in
  warn, on screen too) a section whose last read stopped short or that
  the list cuts at its limit. Under a scope a short count is the PRs in
  the scope with `+` (`(0+)`): the host's total counts every repo. A
  sync of any section updates its tab. The tabs never pass the room
  the hidden drafts and the order leave (`tabs::spans`): after the names
  of the other tabs, their counts go, all together (`2  3  4`; next to
  a bare number, `2 3   3  4` reads as "tab 2 has 3"), then whole tabs
  from the right (`⋯`). A count is never cut. When the tab on screen would
  lose its name, the order goes first. The title column takes the free
  width; status columns are glyphs. The title is the strongest text;
  repo, number, author, age and counts are muted; a bot's name or
  an author GitHub gave no account for (`(unknown)`, in every view and
  the CLI's text; never `ghost`, GitHub's real user for a deleted
  account; NEX-311) faint and italic; a tag on the title (`draft`, `merged`,
  `re-review`, `new activity`) in its own tone, in brackets and
  bold without colour (`Theme::tag`; on a title as muted as the tag, bold
  wherever it has brackets); a draft's title muted. A title that writes
  `[approved]` itself so never looks like a tag. A description's rows
  start one cell deeper than a section head, and the later rows of a
  long title deeper than the fact labels (NEX-456). Tags and chips lose their brackets only with the
  terminal's tones (in the basic tier `faint` and `muted` are both
  `DIM`), and a row the last sync did not see keeps them. The selected
  row: the cursor `›` in the accent on the selection tone (`▌` is East
  Asian Ambiguous, ADR 0005). Column heads and rules faint.
- Who wrote something reads one way in every view (NEX-441, doc 73):
  the viewer is `you` (whatever the case of the login; never a bot of
  that name; the login `you` of somebody else is `@you`, NEX-456), a bot
  is `renovate (bot)` in a line of text and `renovate b`
  in a column; a name that is cut keeps its
  mark, or goes with it, so a bot never reads as a person. A git name is
  never `you`. Columns are measured
  with these words. The login stays where it is the point: copies, filter
  terms and their values, the go-to menu, the reviewers to ask, JSON and
  the CLI. A landing's merger keeps GitHub's own `[bot]`. A view with
  an author column says what the `b` is in its `?`, under its own keys.
- A followed change has the star before its title in a list, `✶` (ascii
  `&`, as `*` is CI running there), and the PR view says `✶ following`
  (NEX-438, follow.md section 4): only once the session sent the whole
  set; before that the star's cells are not there, so no blank says "not
  followed". `?` names it in its legend.
- The path's four cells have the heading `PATH` in each list that draws
  them (NEX-251, founder 2026-12-10): the PR list, `:next`, Following,
  Shipped, landed, the issues, search and both Activity tabs. It stands
  over the cells, with blanks over the star, and shows only with their
  column. Every view takes it from `follow.rs` (`PATH_HEAD`,
  `MARK_HEAD`).
- A time never stands alone on a wrapped row (NEX-251, founder
  2026-12-10): it keeps the word before it, over the `·` and `as of`, so
  the Merge line breaks before `threads · just now`. `text::wrap_fact`
  holds the rule for the fact lines of the previews, the PR view, the
  issue view and triage; a view never joins a time to its word itself.
  Where a word and its time are wider than the row, the time goes alone.
- Words that say who did something speak to the viewer (NEX-441):
  `your review`, `you (lena)`, `since you last looked`; never `my`, `me`
  or `I`. Names of places keep theirs: `Needs my review`, `Waiting on
  me`, `My PRs`, `my world`; so do the built-in searches' titles
  (`Next: reviewed or commented by me`), which JSON prints.
- A filter shows as chips on the surface tone with "N of M" in warn, in
  the row at the bottom of the view (doc 73, rule 9). While it is typed,
  what passes is at the right end of that row, also with an error: the
  error, then `last good filter · 2 of 7`. Too long for the row, it loses
  its words, never its count.
- A filter word means the same in every view that takes it (#671; the
  table in `cli.md`): `@x` and `author-kind:` are the row's person,
  `is:bot` is `author-kind:bot`, `ci:pending` is CI that has not
  finished (`ci:running` and `ci:waiting` its parts where a view can
  tell them apart), `ci:unknown` is CI not known, and `is:released` and
  `is:unreleased` say whether a release holds the change. A view with
  its own word for a fact takes the shared word as an alias; no word is
  removed. A view whose rows do not have the fact does not take its
  word, so the term is an error, never a guess.
- One form each (`components/form.rs`, doc 73 rule 10). In place of rows:
  one muted line at three cells, what is so, then the keys that help
  (`No PR matches /fix · esc clears the filter`). Loading: `Reading …⋯`.
  Failed: the mark and why in alert, under a header that says failed; a
  failed sync says when, why and the next try. Held: `rate limited: next
  sync in 5m`, once, and no key that it holds. A list with no rows never
  says "none" without a good sync. A line breaks between its keys, never
  between a key and what it does.
- Search's age is the oldest of what it read: its sections, `:next`'s
  searches too, and my world's landings; never the newest. `synced 2m ago
  · 2 of 4 searches` (the sections and `:next`'s own) when some were never read, and the line of its counts
  says whose landings were not read or failed to sync. A PR in no section
  says its own `read 3d ago`. A query that does not parse is no failed
  read: the header says nothing of it.
- A failed sync: a banner over the rows says why the sync failed, when
  it tries again and how old the rows are; the rows stay. It is in warn
  (the rows may be out of date); a list that cannot be read at all is
  in alert. The rows move down a line while it shows. The row under the
  list shows only what makes the list incomplete (and the account when
  narrow); the count is in the tab.
- No connection (not logged in, refused, no network; NEX-224, #774): one
  banner, the app's, over every view but doctor, above its tabs: the one place
  that says the cause and what helps. With no rows in the view it shows whole,
  on the lines it needs; the view says only the key (`Not read yet · r
  retries`; no key after a rate limit: Git Console connects by itself when it
  ends, and `r` waits for it too), never that it reads. With rows it takes at
  most three lines; if it needs more, the cause is cut to the first line and
  what helps has the others. A wide header says `not connected`, a narrow one
  `failed`, beside the age. `r` connects again in every view, and a view opened
  before the account came reads then. A failed read of the cache while
  Git Console is connected has the banner in the list alone, and the header
  says `read failed`; a connect that cannot open the cache is not connected.
  The banner never takes more than half of the view.
- An empty list says why and names the keys that help.
- Where the preview is (founder, 2026-11-24, #642): one rule for every
  view with a pane (`preview::place`), by the terminal's width. From 150
  columns it is at the right: the rows keep 80 columns, the pane takes
  two fifths, at most 100, after a rule. From 120 to 149 columns it is
  below the rows, after one rule line, so the titles keep their width:
  ```
  ────────────────────────────────────────────────────────────────────
   Fix token refresh race   org/api-gateway#4812 · mkoenig · open · …
   Why     re-review asked · 1 thread     CI      ✗ 1 failing · 4 passing
   Merge   ✗ blocked: 1 approval                  ✗ test (linux)
   Size    +74 −16 · 5 files              Review  ◦ review required
   Two requests that see an expired token at once both call the IdP.
   updated 12m ago · 1 comment · data from 1m ago
  ```
  It takes a third of the rows, its rule too, at least 8; the rows keep
  8. It takes no room under 30 terminal rows: measured on every view,
  30 is the least at which a pane of 8 leaves the rows 10 or more
  (Landed with all its notes), and at 28 Landed keeps 8. The title and
  the ref line share a row when both fit. The facts take two columns: at
  the left what the row says, at the right CI, the checks that need a
  look in one line, Merge and Review, so CI has one place in every view;
  then Size and Labels under the shorter column. A long merge state that
  would make the facts higher comes first, at the whole width under the
  title, so no block puts it under the last row. A row with no facts of
  its own (the PR list's) always has Merge there, then CI with its
  checks at the left, Review, Size and Labels at the right (NEX-449):
  what blocks the merge comes first. Until a title is known the ref has
  its row, and one that comes with the read takes the room beside the ref,
  cut: no fact moves. Activity's title is the row's stored one. `:next` leaves Lane out here: the lane's
  head is in the list above, and WAIT says how long my review waits;
  a reply's and a word's wait stay, as Waits. A block with no PR below
  it takes two columns of the same height. Then the description at the
  whole width, with no head, after a blank row where the pane has 9 rows
  or more. How old the data is stays in the pane's last row, faint: it
  does not scroll (a commit's runs and an issue row of `:next` the same
  way). When more rows follow
  than the pane shows (founder, 2026-11-25), one faint `▾` (ascii `v`)
  is at its edge, where no text is: the end of the foot's row, of the
  rule above a pane with no foot (Health), or of the rule beside it. A resize over 150 columns keeps the cursor and the
  list's first row (it moves only as far as the cursor needs), and the
  pane's place: the same share of the facts or of the text, and the same
  row again at the first width. The Triage tab (#735) leaves its
  WHO SPOKE head and the words "after it opened" out here, and has Type
  and Assign in one row: with eight rows of facts or fewer, one row of
  the issue's text shows in the smallest pane. What Git Console does not know of
  the issue is a row above its facts. Its WHY takes its widest value
  here, up to half of what it shares with the title.
- Preview pane on the PR list from 120 columns and 30 rows: the
  selected PR beside the list or below it, as in gh-dash. The
  title in bold, then the ref, author, state and age (muted); facts
  with faint labels: merge (open PRs), CI with its counts, under it the
  failing, running, not known and cancelled checks by name (three, then
  a count), review, size and open threads, labels, and how old the data
  is; then
  the description, folded as in the PR view. The facts come from the
  list's row, so pane and row agree; the description, checks and merge
  state come from one cache read, never from the host. Check counts
  and names show only for a detail of the row's head that is at least
  as new as the row's CI; a list the host cut says so, and an older
  detail shows its own age. A newer
  selection replaces a pending preview read. Routine refresh-schedule
  reads also run without holding command dispatch. A cache read that has
  already started can finish, but a superseded result is not sent. Until
  the selected read answers, the row's facts show and the
  description says it is being read. A PR missing from the cache names
  the global `:sync` command, which syncs the current section from every
  view. Preview reads load the summary, description and detail in one
  account-scoped transaction. They skip full file lists, overlap,
  since-review comparisons, landing history and comment-code parsing.
  An unchanged description keeps its wrapped rows across refreshes.
  Newest-check grouping and sorting are reused until checks or their
  event knowledge change. Content changes invalidate these caches even
  when timestamps do not change; width and theme changes rebuild wrapped
  rows. Ages and head checks are evaluated on each frame.
  Focus stays on the list: `J` `K`
  scroll the pane, `p` hides it (kept per account), Enter opens the PR.
  Below 120x30 neither the pane nor `p` shows.
- The preview in other views (founder, 2026-11-05: landed and activity,
  then `:next`, search, overlap and the CI board). One pane for all
  (`components/preview.rs`), with the list's rules: from 120x30, the
  same place, `p` (one choice per account for every view),
  `J` `K`, it follows the selected row and starts at its top, and the
  wait label. While it shows, it takes the place of the detail lines
  under the rows; below 120x30, or with `p` off, they come back. The
  pane has two parts:
  ```
  │ Fix the lock in refresh
  │ cli/cli#14437 · sam-k · merged by lena-s · Today 11:51
  │
  │ Landed  ✓ passing · Actions 12m (median 6m) · waited 2m
  │ Release not yet
  │ Reverted by #14462
  │
  │ PR CI   ✓ 5 passing
  │ Review  ✓ approved
  │ Size    +120 −30 · 4 files
  │ Labels  bug · auth
  │ updated 3h ago · 3 comments · data from 2m ago
  │
  │ ── DESCRIPTION ────────────────
  │ The refresh held the lock across the await …
  ```
  The top block comes from the row and shows at once: the title in
  bold, a muted ref line, then facts with faint labels. Below it, the
  row's PR as the list's preview shows it (merge for open PRs, CI,
  labelled `PR CI` as it is the PR head's checks, not the row's
  (NEX-340), review, size, labels, age, the description). The PR is read from the
  cache by repo and number. A PR the cache does not hold is read from
  GitHub once the row stayed selected for 300 ms, when the wait label
  shows (`Reading the PR⋯`): in the user's lane, through the same fetch
  as `:pr show`, which stores it. One such read runs at a time; a newer
  one waits, and replaces one that waits; a new selection drops a
  waiting read of another PR. Moving through the rows reads nothing
  from GitHub, and a frame never reads. A failed read says why in the
  pane (`✗ cannot read the PR from GitHub: …`) and the top block stays.
  Until the PR is read, and when its read fails, the top block ends with
  the size the row holds (`Size  +8 −5 · 2 files`), so the pane gives it
  at once and offline. Once the PR is read, the PR's own Size fact
  replaces it, so the size shows once.
  A row with no PR shows its commit below the top block: `── COMMIT`,
  then its stored runs, worst first, as the runs view lists them, or
  why none show. For a stored landing it says `Only its first line is
  stored.`: the landing store holds a headline. A commit outside stored default-branch history says
  `Not in stored default-branch history.` This does not prove that it
  never landed. The preview reads headlines from stored PR commits and
  workflow runs for the exact repository and commit ID too. It keeps
  overall CI unknown and the run list incomplete without a landing.
  A missing headline says `Message not cached`; missing runs say
  `not known · no runs cached for this commit`. Activity keeps the
  event as its title until a stored headline is available, and offers
  `o opens on GitHub` when the event has a page. These reads use the
  cache worker only; selecting a commit sends no host request.
  Each Activity or Landed feed update requests one new cache read for
  the selected preview after a frame. It keeps the old content and
  scroll until the answer comes. Frames alone do not read again, and
  feed updates do not repeat a missing PR's host fetch.
  The CI board and search also request one cache read after new rows
  arrive, even when the selected commit or PR number did not change.
  A late answer to an old search does not refresh the preview.
  A failed preview refresh keeps its last successful content and scroll.
  It shows `Refresh failed`, the error, and the stored preview's age;
  an unknown age stays unknown. A successful read clears the warning.
  A missing cache result keeps a prior GitHub fetch error visible. A
  background feed update does not retry that failed host fetch. Manual
  sync in Activity, Landed or the CI board permits one retry after a
  cache read; a PR now in the cache needs no host fetch. Returning to
  the item also permits a retry and keeps the same item's preview
  scroll. A different item starts at the top.
  The warning stays above the scrolling preview content. Scrolling does
  not hide it. On a short pane, the warning keeps one content row when
  there is room for both; the rest of a long error is clipped.
  With no successful content to keep, it shows the read error alone.
  The commit block shows failed checks outside workflow runs by name,
  even when no workflow ran. A failed sync and the runs' age show for
  empty lists too; an unknown age says `runs age not known`. Older runs
  say `+2 older runs not shown`. The view's key hints give the available
  actions; the shared preview does not promise that `C` opens runs.
  When a commit uses CI from the push's tip, `CI from push tip eeeeeee`
  names that tip before the CI facts. The selected commit stays the same.
  Shared preview text describes what it leaves out: `+2 more checks
  not shown`, `+10 lines not shown`, or `folded content not shown`.
  It does not promise that `C` or Enter opens that content. Each view's
  key hints name the actions available on its selected row.
- The preview in `:next`, search, overlap and the CI board (founder,
  2026-11-05, part 2). Their rows hold their PR, read from the cache:
  the pane shows the top block, then the PR as the list's pane shows
  it, its facts from the row at once (so pane and row agree) and its
  description, checks and merge state from one cache read by ID. GitHub
  is never read for such a row. These views have no detail lines under
  the rows: the rows give the pane its room, and take the whole width
  again with `p` off. The ref line is the list pane's (`org/api-gateway#4812
  · mkoenig · open · opened 5d ago`).
  ```
  │ Fix token refresh race in session middleware
  │ org/api-gateway#4812 · mkoenig · open · opened 5d ago
  │
  │ Why     2 workflows wait for approval · re-review asked
  │ Lane    waiting on me · your review asked 17h ago
  │ New     activity you have not read
  │
  │ Merge   ✗ blocked: …
  │ CI      ✗ 1 failing · 4 passing
  │         ✗ test (linux)
  │ Review  ◦ review required
  │ Size    +120 −30 · 4 files · 1 open thread
  │ updated 12m ago · 3 comments · data from 2m ago
  │
  │ ── DESCRIPTION ────────────────
  ```
  - `:next`: the top block says why the row is next. Why: its reasons
    and gates, whole, in their tones (the row's column cuts them). Lane:
    the lane, and when my review was asked. Snoozed (in the snoozed
    tab): until its head, CI or review changes, `z` wakes it. Seen: the
    last sync did not see it, in warn. Facts: merge facts older than a
    refresh, in warn. New: activity not read. Looked: when I opened its
    diff, and `changed since · i shows what` in the `new` tone.
  - Search: Match says where the terms are (`in the title`, `in the
    description`, `in a comment`, `in a commit`) and the whole snippet,
    wrapped, with who wrote a comment and the terms marked as the hit's
    line marks them. A landed commit's hit has its headline as the
    title, `org/api-gateway c0ffeec · mkoenig · landed 3d ago · #4790`
    (the PR's author when the landed sync read it, as landed names it,
    a bot `renovate (bot)`; else the commit's author; NEX-376),
    its Match, then its PR by number as landed shows it (from GitHub
    after the dwell when the cache does not hold it), or with no PR its
    commit and runs. While the input has the keys, the pane reads
    nothing until the selected hit stayed 300 ms: typing never reads.
  - Overlap: Base, GitHub's conflict state against the base and its
    age, in the PR view's words (`↯ conflicts with main · 2m ago`,
    `✓ no conflicts with main`, `? GitHub is still checking for
    conflicts`, `? not known (not read for this head yet)`; the stored
    detail of the row's head answers when the row holds no state; Git Console
    does not guess a conflict between two PRs); With, the other PRs of the row's group (three,
    then a count); Shared, how many files and the first three, then a
    count; then when the files were read. A PR whose files are not
    known says why, and that it may overlap.
  - The CI board: a PR says Board (its state on the board, from the
    row's own CI facts as the CI line below reads them, so the two
    agree; none when those facts no longer put it on the board), Checks (the
    checks that need a look, as in the PR view: failing, running, not
    known and cancelled, since GitHub's rollup can count a cancelled
    check as failing (NEX-308); with their workflow and since when, five,
    then a count; then how old they are, that they are for an older
    commit, or that they were not read) and Waits (workflows that wait
    for approval). A PR in a merge queue says Queue (its place, state,
    estimate and when it was read). A branch shows its landing: the
    PR's title or the headline, `org/infra#1 · sam-k · landed 16h ago`
    (a bot that wrote the PR `renovate (bot)`, as the list's preview;
    NEX-376),
    Branch (since when it is red, or that it passed on a retry), Failing
    or Retried (the names), After (landings whose CI is not settled
    yet), and the size the landing holds; then its PR by number as
    landed shows it (from GitHub after the dwell), or its commit's
    runs. `p` shows or hides the pane and `J` `K` scroll it, as in
    the other views (NEX-441; before, `p` was the PR and `P` the pane).
- A landing's runs (NEX-290, founder 2026-11-03: "runs, then logs"):
  Enter or `C` on a landed commit with no PR number, or `C` on a red
  landing with a PR, whose failing `push` run sits on the merge commit.
  The hints say `enter CI runs` and `C runs` on those rows, in the cells
  of `open PR` and `checks`. A red landing ends in Git Console, not in the
  browser: one path from the CI board to the failing log.
  ```
  gic · ci › landed › a1b2c3d runs

    a1b2c3d Fix the header · org/web-app
    RUNS 1 failing, 2 passing

      RUN              STATE      TIME  EVENT
    ✗ Tests            failing     12m  push
  ›    ✗ test (linux)  failing     11m
       ✗ e2e           timed out   12m
    ✓ Lint             passing      2m  push
    ✓ Build            passing      6m  push

    enter log · o open run · esc back
  ```
  The rows are the newest run of each workflow on the commit, from the
  cache, worst first, then by name: the runs the landing's CI counts,
  so a row and the landing agree. Older runs are counted in the head.
  RUN and STATE size to the rows; the event goes first when room is
  short, then the time. TIME is the run's own, up to the last read while
  it runs, and blank when the host gave no times. A conclusion Git Console does
  not know says what the host sent (`not known (action_required)`). The
  age on the top line is the repo's last landed sync; when that sync
  failed the top line says so, the view says the rows may be old, and
  the rows stay. Rows from a list that does not reach the landing can
  miss runs: the head adds `runs list not whole` in warn. With no row the view says which
  it is, and never `passing`: `Reading the runs` (the first read), `Runs
  not read yet · r syncs` (no sync reached it yet), `The runs list does
  not reach this commit · o opens it` (a newer sync did not reach it,
  and `r` would change nothing: the walk stops at its page cap), `No
  workflow ran on this commit.` (the list reaches it and holds none),
  `No run yet · runs can start for 10 minutes after the landing` (the lists
  were read, but not since; after the 10 minutes `No run when last read · not
  read since · r syncs`, #663),
  `Not known: this commit's CI history may have expired.` (no run on a
  commit past the repo's retention), `cannot read the runs` (the cache
  read failed; rows
  read before stay). Enter on a run that did not pass opens the first
  failing job's log. A failed jobs read says why above the rows. A run
  whose attempt has no failing job, or that has no job, opens nothing
  and says so.
- The failing jobs of a landing's run (NEX-304, founder 2026-11-24: both
  forms). Under a failing run are its failing jobs, in the host's order,
  three cells further right, with the job's state (`timed out` and the
  like as GitHub says it) and its own time. The cursor goes through runs
  and jobs; Enter on a job opens its log, and `o` the job's page. The
  rows come from the cache: the failed jobs of the attempt it holds,
  when that attempt had ended before they were read, and each job too.
  Where they are not stored the row says `failing jobs not known: not
  read yet`, `the read failed · enter reads again`, or `read, not final ·
  enter reads again` (a job of an ended run had not ended, or the run
  ended while its jobs were read), never an empty list; where they are, `no job ran` or `no failing job in this
  attempt`. The view reads the jobs of the failing runs that are not
  stored by itself, after a frame. The bound: one run at a time, worst
  first, at most 10 a visit, none after a read that failed, and once for
  each attempt. These reads go in the background lane. Enter on such a
  run reads them in the user lane, also when the background read is on
  its way. A sync can bring another attempt while Enter reads, to the rows or only
  to the cache: then no log opens, the header says the run ran again, and
  the view reads its rows again when they are behind. Rows of final jobs
  stay when a cache read that started earlier lacks them. The jobs of a run
  that still runs are read on Enter, never stored, and never rows.
  In the log, `}` and `{` go to the next failing job's log and the one
  before. The log is read after the frame, so a burst of keys reads one;
  the log read before shows again without a read. The head says `failing
  job 2 of 3 · next: e2e`, with the name cut to the room left; of a run
  that still runs `failing job 1 of 2 so far`, and of an ended run whose
  list is not final `failing job 1 of 2 so far · the list is not final`. At an end the key says
  so, and of such a run `no later failing job read yet: the run still
  runs`. The `/` filter stays, with no count until the log comes. A run
  with one failing job has no such keys and no count; a PR's job log has
  none either. An error wider than the screen stands whole under the
  head, at most 3 lines: its end names the file and the line. For an
  ended job without a log (404) the view says
  `GitHub has no log for this job`.
- Landed (NEX-262, founder 2026-10-31 from the landed mockup): a
  summary strip over the whole window, not only the rows read: `Landed`
  (bold, the view's title), the scope (`last 24 hours · 41 commits in 7
  repos`), then `✗ N failed CI` (alert), `N reverted` (notable), and how
  long Actions took, in a feed of one repo only (#663: `Actions median 6m
  · p90 11m (12 commits)`: median from 3 green first attempts, p90 from
  10, with the count; `took_ms`, so the wait counts; `Actions median of 5
  days 19m` when the stored runs do not reach the window's start, in hours
  under two days (`of under 1 hour`), in the pane and the detail too: `(median of 5 days
  19m)`). Under it, only while a default branch
  is red now (the `:ci` board's rule): `✗ main red in <repo> for 2h`,
  what broke it (`Tests first failed at #14437 · one of 3 changes after
  green 9a8b7c6`, or `the only change after green 9a8b7c6`, from the
  workflow red the longest; `(yours)` or `(you
  follow it)` after the number of a change that you follow, #670; the
  other failing
  workflows after `also`), newer landings not settled, and how many
  more are red. Wrapped header lines and the detail keep their margin
  (a hanging indent).
  Healthy state stays quiet: no line when all are green. Under the
  summary, the window's commits per hour (`▁` to `█`, the one exception
  to ADR 0005's width rule; ascii ` .:-=+*#`): red where one failed CI,
  with a `✗` row under red hours so colour is not needed; `⋅` (ascii
  `?`) for an hour not read whole, never a bar of 0; blank for a read
  hour with none. It shows from a view of about 45 rows (NEX-451): in a
  shorter one those two rows go to the landings, and the summary, the red
  line and the rows still say what is red. A window wider than the
  terminal merges hours (per 2, 3, 6, 12 hours or per day) and says so;
  a legend follows when it fits.
  The row under the bar names where it starts (`−24h`, `−7d`) and holds
  the `✗` marks.
  An hour is read only when every repo synced after its end, the event
  history reaches back to it and none of its landings waits to be
  mapped or lies too deep. The large
  header's context says showing, main (`1 red, 2 green, 1 ?`) and
  filter. Rows: the cursor, CI glyph (and its word from 160 cells of
  list, #643; under it `cancelled` is a tag, as its glyph is also "no
  runs"), time, repo, PR, title, author, release, short ID (from
  160) and size under faint column heads; a bot that wrote the PR as
  in the PR list; day heads muted; tags (`new`, `retry`, `force push`,
  `reverts`, `reverted`) in their own tone after the title, which gives way so the
  tags stay; a change without a PR has no size (`-`), not an unknown one
  (`?`). The size is the merged PR's, as the landed sync reads it
  (founder report 2026-11-05), or the cached PR's at its head. `?`
  stays only while the read is not done or failed, or when GitHub gives
  no size. `n`/`N` go to the next and previous failed landing. The
  detail below (part 4, from the mockup): when (`Today 11:51`, as the
  day heads), repo, commit, author, who merged it when not the author,
  release, and the size in its tones; then the CI state in its tone,
  its Actions time against its repo's median (#663), the wait, a retry, and the revert links
  in the notable tone (`reverted by #14462 at 10:15, 1h 36m later` when
  the revert is among the rows read; a squash of several reverts names
  each, `reverts #14 · reverts #12`, #831); then why a red commit is red;
  the title last, as the row shows it too. From 120x30 the preview
  takes the detail's place (founder, 2026-11-05): its top block is the
  landing. The title (the PR's, else the headline), the ref line
  (`cli/cli#14437 · sam-k · merged by lena-s · Today 11:51`; the short
  commit for a change with no PR; `force push` in the notable tone),
  then Landed (the CI state in its tone, `Actions 12m (median 6m)`, `waited
  2m`; with no such time, why: `Actions time not known: re-run`, `cancelled`,
  `runs may still start` (for 10 minutes after the landing), `not read since
  it landed`, `not read that far back`, `no Actions run`, `runs may be
  deleted`, `running`, `skipped`, `ran in the merge queue only`, `not given
  by the host`; not where the CI state says the same; the detail and the
  journeys' CI on main say it too, a row never does, #663; `passed on retry
  (Tests)` under it; NEX-335: `CI ran on the
  push's tip 1a2b3c4` for a commit inside a push, `workflow Rebase
  conflicted pull requests` for a cancelled one, also in the detail;
  a red line says `passed on retry at da84b72` for a pass that came only
  on a re-run, never `green again`), Release, `Reverts` and
  `Reverted by` in the notable tone, Failed (failed workflows no red
  streak explains) and Red (each red workflow, as the detail says it).
  The Release fact says `not yet` for a landing in no release yet
  (NEX-340: the label already says "release"), `none: the repo has no
  releases or tags`, or `? not known yet`. An empty window says when
  the newest stored landing of its repos was and the next step:
  `Nothing landed in this window · last landing 9d ago · m reads older
  landings` (no time when the cache holds none). For one repo with no
  landing stored, it says how old the default branch's tip is, when a
  quiet landed sync read it in the last 2 days and did not fail (#908):
  `Nothing landed in this window · last commit 5w ago` (the tip's
  commit time, not a push's).
  Above the column heads, the quick filters as tabs, as the PR
  list's sections: All, Red (`ci:fail`), Reverts (`is:revert|reverted`),
  Direct (`is:direct`), Bots (`is:bot`), Unreleased (`is:unreleased`,
  NEX-313, added last), each with how many rows it
  shows with the `/` filter on top; Red's count in alert; Tab and
  `1`-`7` switch; an empty tab says so and names `1`. The seventh tab,
  Health (NEX-316), lists checks, not landings: see below. A new read of the
  same window marks (`✦`) and tints a new landing (the accent) and CI
  that failed since (alert), as the PR list does; a branch that newly
  turned red tints the red line. A wider read (`m`) marks nothing.
  "New since you looked" (NEX-380, founder 2026-11-13, option B): a
  landing Git Console mapped after your last look has the tag `new`, in the
  `new` tone. `◉` never means new, and `✦` is on the rows that a read
  changed (NEX-451). No column moves. The header says it in
  activity's words, first after the title: `3 new since you looked
  2h ago`, or `nothing new since you looked 2h ago` (muted); `--since
  last` says its window there only, and an empty one says `Nothing new
  since you looked · :landed shows the last 24 hours`. A look from
  another cache says `the cache was rebuilt since you last looked:
  nothing is marked new` (warn).
- Landed's Health tab (NEX-316, founder 2026-11-12, option B of
  `landed-health.html`): how often and how long each default branch was
  red in the window, and which landing fixed it. One row per check in
  the window: an Actions workflow (`push` or `merge_group`) with a run
  on a landing in the window, or a check outside Actions (another app,
  a commit status) that failed in the window, and any check with a
  streak that reaches into it. Columns: NOW (`✓ green`, `✗ red`, `? not
  known`: the check at its newest result), REPO (left out when the feed
  reads one repo), CHECK, RED (its streaks in the window), RED FOR (their
  time in the window), RETRY (landings in the window that passed on a
  re-run; `?` outside Actions: Git Console reads re-runs of Actions only, never
  0) and LAST FIX (the newest landing that passed again after a streak,
  never a re-run, with its age). Red now first, then the most streaks,
  then the longest red, then by repo and name. The tab counts the rows;
  `/` does not apply to them. Under the rows, as room allows, what the
  marks mean: `+ red before the window: at least this long` (a time
  with `+` counts from the window's start), `+ at least: the stored data
  does not reach every landing` (a count with `+`, or a time not known),
  `? not known: gic reads re-runs of Actions only`, how many landings in
  the window are not settled (`at least` when the rows read stop at the
  row limit), and the repos the scope hides. The preview (or the detail
  below the rows) says where the check stands (`Now ✓ green since
  #16729, 4h ago`), the window's sum (`Window red 3 times · 1h 42m in
  all`, `retry 1`), then each streak, newest first: its time, where it
  started (`red before the window` when before it) and how it ended
  (`fixed by #16729`, `passed on retry at #16727`, `still red`, `end not
  known`, `stopped running on push: not known now` (#907), `not named
  since: not known now` (#905)), its red landings, `start not known`, and the landings inside
  it that settled nothing (`#16719 cancelled, skipped`, `#16720 not
  named, skipped`, `3 without a run, skipped`). Enter lists the check's
  landings on the All tab through `/` (`repo:astral-sh/uv check:CI`); Esc
  clears it, `7` goes back to the same check. `m` widens the window as
  in the other tabs (7, 14, 30 days). No summary line: the red line
  already says since when a branch is red now (founder 2026-11-12: an
  open streak alone shows no summary).
  The streak rule, from stored data only (`workflow_runs`, the stored
  rollups and `main_chain`; no new read). Per check along the
  first-parent chain, oldest first, each landing's mark: an Actions
  workflow by its newest run on the commit (a run cancelled before any
  job ran is no run), a check outside Actions by GitHub's stored rollup
  (a pass passes every check before a streak, NEX-356; inside one it
  does not say that the check ran, #905; a failure fails the checks it
  names as failed; a check it names only as cancelled is skipped, as a
  cancelled run: no failure, founder, 2026-11-30 (#900). A check list
  stored before #900 does not tell the two apart: its commit is not
  known for every check outside Actions).
  - A streak opens at the first failure after a pass and closes at the
    next pass. A pass on a re-run of the same commit also closes it
    (`how: retry`; this replaced the NEX-335 note's rule: a re-run that
    passed is no fix, but main was green again).
  - A commit with no run of that workflow (a `paths` filter, a commit
    inside a push), only a cancelled run, a run still going, or a
    failed rollup that does not name the check is skipped: it settles
    nothing, never ends a streak and is never green.
  - A commit the stored results do not reach (older than both runs
    lists' reach with no run stored, a rollup not read) makes a streak
    across it not known: its start, or its end, and so its time. A
    stored rollup that names a push workflow as failed still marks it
    red there (NEX-356). Not known at the newest end only waits, as a
    running one. A landing in reach that is stored below the stored
    chain's oldest commit (the chain does not reach it yet; live check on
    oven-sh/bun, 2026-11-12) cannot be placed: it counts as one landing
    not reached before the chain, so every check's counts there are
    "at least" and `red_ms` is not known.
  - A red counts only while it is current (#905, #907; review of the
    #905/#907 plan). An open streak of an Actions workflow is stale
    when its newest result is red, its newest run (of any end) landed
    more than 7 days ago, and a newer landing was read with no run of it: it stopped running on push. An open
    streak of a check outside Actions ends its red when a newer read
    rollup does not name it (it passed, or failed for other checks): it
    passed there or did not run. Either way the check is not known now,
    never green; the streak is not still red, its time is not known,
    and it stays in the window only up to its last red landing. The
    `:ci` board, the badge and the alert count a branch whose newest
    settled landing is red only by such reds as not known.
  - A streak whose first red landing is before the window's start says
    `red before the window`; its time in the window counts from the
    window's start, and its true start stays in the JSON.
  - Time red is from the first red landing to the landing that passed
    again, by landing times (the end of a run is stored for Actions
    only).
  The walk reads the whole chain in reach (30 days), so a streak open
  at the window's start knows where it began.
- Landed's releases (NEX-313): what waits to ship, from the stored
  list of releases and the stored first-parent chain, with no new read.
  - Under the summary (and the red line), one line. With one repo in
    scope (`--repo`, or a world of one repo, synced or not): `Unreleased
    18 commits since v2.103.3 (13d ago) · 17 in this window · oldest
    12d`, the label and the words muted, the count and the tag as
    values. The count is the first-parent commits on the stored chain
    above the newest release, up to the tip: each merge counts once, as
    each row does, and it can count commits older than the window (rows
    the window leaves out, and commits whose landing GitHub's activity
    never listed). GitHub's compare counts more: its `ahead_by` also
    counts the commits inside each merged PR (cli/cli, 2026-11-08: 18
    against 71). `17 in this window` is how many rows read wait for a
    release, the Unreleased tab's count without a `/` filter; it shows
    only when it differs from the count, so the two numbers never read
    as one (review of #472: on cli/cli the chain held 18, the rows 17).
    When the read stops at its row limit, older rows are not read: it
    says `at least 17 in this window`, and nothing when none read waits.
    `(13d ago)` is the GitHub Release's publish time; a pre-release adds
    `pre` (`(pre, 3h ago)`); a repo with tags only has no time there, as
    a tag's commit time is no release time. `oldest` is how long the
    oldest of the commits has waited, when its landing is stored. A
    failed last read of releases adds `releases read 2h ago` in warn: a
    release since then is missing.
  - The newest release is the one placed highest on the chain (its
    `base_seq`), then the latest published, then the name: never the
    newest by name or by date, since a patch cut from an older line is
    newer by date but holds less. A moving tag (no digit in its name,
    or seen at another commit: `nightly`, `stable`, `latest`) never
    counts.
  - `? not known · why` when a count could be false: `releases not read
    yet`; `releases not read since the last landing` (the newest landing
    in reach is not on the stored chain, or Git Console fetched its event after
    the last good read of releases, both on Git Console's clock: a read failed
    after it, or a walk below the chain moved the chain without a read);
    `v2.104.0 not placed on main yet` (a release not placed, and
    published after the oldest waiting commit landed, may hold more);
    `the list of releases may miss an older one` (the list is cut and
    the oldest waiting commit landed before its end, or that landing is
    not stored: pruned, or never listed by GitHub, while the list never
    holds a release from before the reach); `no release in 30 days holds
    a commit of main` (no release in reach holds a commit of the chain:
    the newest that does is older than Git Console reads, as on neovim). A repo
    with no release and no tag, or where nothing landed in 30 days (Git Console
    no longer reads its releases then), has no line.
  - With more repos in scope: `Unreleased cli/cli 18 commits since
    v2.103.3 (13d ago), 17 in this window, oldest 12d · org/api 2
    commits since v1.4.0, oldest 3h · ? not known in 1 repo`: the repos
    that wait, the oldest wait first, at most three and `N more`; then
    how many are not known. With none, no line: healthy state stays
    quiet.
  - Among the rows, a faint head where a release falls: `── v2.103.3 ·
    released Mon 26 Oct 20:20 ──` (the rule in the rule tone, the words
    faint; the day as the day heads name it), right above the newest
    row it holds, below the row of its repo shown before, which it does
    not hold. A filter that hides that row keeps the head where the
    release falls. Above the first row of a repo shown, a head shows
    only when the release sits on that row. The repo's name comes first
    when the rows span repos; `(pre)` after a pre-release; a tag of a
    repo without releases shows its name only. A row off the stored
    chain places nothing.
    A head also names the issues its release fixed (NEX-426): `·
    fixes #1190 #1204 +2`, `· fixes #1190, more not known`, `· fixes ?
    not known`; a whole list with none says nothing. The rules are in
    `docs/specs/issues.md`, "Issues per release".
  - The preview's Release fact and the detail add how long the change
    waited for its first release: `Release v2.103.3 · 1h 17m after
    landing` (`2d 3h` from a day), from a GitHub Release's publish time
    only; never for a tag, and never for a release published before the
    change landed (one cut on another line).
- Section and group heads in muted capitals everywhere (NEX-259, founder
  2026-11-02; muted since #29, founder 2027-01-02: 3:1 was too weak for a
  name that says what the rows are): the PR view's DESCRIPTION, CHECKS, REVIEWS, THREADS,
  CONVERSATION and SINCE YOUR REVIEW (NEX-286; their counts or details
  after them; a key that leads on ends the line when it has room: `C
  opens the log` after a failed check, `D its diff` after SINCE YOUR
  REVIEW), the preview's `── DESCRIPTION ──` (NEX-285), and the `f`
  picker's field groups (AUTHOR KIND, REPO; the terms it adds stay as
  typed, `author-kind:bot`). Keys that mean one thing per view stay so
  (`m`, `p`, `l`): the hints and `?` say what they do.
- Doctor's sections (PATHS, ACCOUNTS) are muted capitals, as the
  other views' heads (NEX-259); the report `y` copies keeps its text.
  The x-ray shows the `›` cursor on its chosen row. An empty `:next`
  tab, the overlap map and search name what helps (`z`, `tab`, `r`,
  fewer words).
- CI words (NEX-259, founder 2026-11-02): every view says passing,
  failing, running, and "not known" when Git Console cannot tell; "expected"
  stays for checks that never reported; cancelled and skipped are
  their own. GitHub's words (SUCCESS, FAILURE) appear only as the raw
  state of a check Git Console cannot read: `not known (COMPLETED/X)`. The
  CHECKS line counts what the checks did (founder, 2026-12-10): `2
  failed`, `41 passed`; a check's own row says its state, `failing`,
  `passing`.
- The CHECKS line (founder, 2026-12-10), in the checks view and the PR
  view, leads with the checks that need a look, each count in its tone
  (failed in alert, running, waiting and pending in pending, not known
  and cancelled muted), then the rest, muted:
  ```
   CHECKS 2 failed (1 required), 1 running · 41 passed · 1 skipped · 1 check gone · as of 1m ago
  ```
  Replaced runs and workflows that wait for approval come before what
  is gone. With no check that needs a look it starts with `41 passed`.
- Passing checks fold (founder, 2026-12-10), in the checks view: the
  checks of a group that passed are one row, `✓ 38 passed · b shows
  them`; only the first such row names the key. `b` opens and folds them
  all, and that choice stays while the view is open, also when the PR is
  read again. Without a choice they are folded while a check of the PR
  needs a look (`Outcome::needs_look`: it failed, was cancelled, is not
  known or has not finished). When none does, every check has its row: a
  list of folds alone says nothing that the CHECKS line does not.
  - One passing check of a group keeps its row: it says more than `1
    passed`. A skipped check keeps its row too, all of it muted. Only a
    check that passed is ever in a fold, so a required check that has
    not passed never is.
  - The cursor can be on a fold. A chosen check that a fold takes in
    stays chosen: the cursor is on the fold, and `b` gives the check
    back. Enter on a fold says that `b` shows the checks.
  - `/` with a text looks into the folds and shows what it finds. While
    `/` takes the keys, no fold names `b`: it is a letter then.
  - When no check of the chosen fold passes any more, the cursor goes to
    the first row of its group, never to another workflow's.
  - A check in a fold that a read marked (`✦`) marks the fold.
- Checks that are gone (founder, 2026-12-10), in the checks view: a
  check that the newest read of the same head no longer holds is counted
  on the CHECKS line and named under the list, in warn, for the rest of
  the visit: `gone since you opened this: deploy-preview`. Names that do
  not fit the row are counted (`+3 more`). A name that another check of
  the head has too comes with its workflow (`build · Nightly`). Two apps'
  checks of one name are two checks. When the check comes back, it
  is not gone. A new head starts again: its checks come over time. A
  read whose head is not known, a list that GitHub cut and a failed read
  make no check gone.
- The CI view and the CI board (NEX-259, part 1) take the list's look:
  the `›` cursor in the accent on the chosen row; Git Console's own group heads
  in muted capitals (`COMMIT STATUSES`, `OTHER CHECKS`, `MY PRS`,
  `DEFAULT BRANCHES`, `MERGE QUEUE`), a workflow's name faint as GitHub
  has it; in the CI view faint column heads (NAME, STATE, TIME, AGAINST
  THE MEDIAN from 110 columns when a check has one, WHEN, EVENT when it
  fits) and Enter for
  the job log (`l` too). A running check's TIME is its time from its
  start to the read, as its bar says; blank for a commit status (its
  start resets at each post), and when the start is not known or comes
  after the end (NEX-285).
  A header line that wraps goes on under its own indent.
- Activity, search and overlap (NEX-259, part 2) take the list's look
  too: the `›` cursor in the accent on the chosen row (activity's new
  mark comes after it); activity's faint column heads (TIME, REPO,
  KIND, REF, WHO, COMMITS, PR, TITLE, SIZE) and muted day heads, as landed;
  TITLE (NEX-339, founder 2026-11-10) is the PR's stored title, from
  100 columns when some row has one, and when it has `TITLE_MIN` cells
  (#643). A PR whose title Git Console did not store says `title not
  known`, muted; a row with no PR known has none. Without the column, a
  merge row says its PR's title in REF's cell (its ref is the default
  branch); the detail still names the ref, as the row says it (`trunk`,
  `tag v1.4.0`, never `refs/heads/`; NEX-340);
  with one repo read by name (`--repo`; NEX-340, founder 2026-11-10)
  the summary names it, so the rows (and By PR's) have no REPO, WHO
  takes its place from 60 columns (as wide as its widest login, at most
  16 cells), and `f` offers no `repo:` or `org:`; landed does the same,
  with AUTHOR in REPO's place below 120 columns;
  `--since last` says its window once, in the look (`nothing new since
  you looked 3m ago · repo cli/cli · 0 events`), and an empty feed says
  `Nothing new since you looked · :activity shows the last 7 days`;
  SIZE says `?` for a size not known, also when the event's PR is not
  known (NEX-280: activity cannot tell "no PR" from "not known");
  SIZE is the whole PR's size at the event (founder report 2026-11-06):
  a landing's merged PR, as the landed sync reads it; a push's PR at
  the push's head, as the PR list or the events sync read it. When Git Console
  read the PR only at a later head, SIZE gives that size muted and the
  detail says `PR later +12 −3 · 2 files`: the newest size Git Console read,
  not a live one; the preview's Size fact says `later` and is muted
  too. GitHub's size is a three-dot diff from the base: at
  one head it stays while the base branch moves on, but it changes when
  the PR gets another base (a stack's parent is squash-merged and the
  child moves to main). A size at a push's head is the size under the
  base the PR had at the read. `?` stays only while the read is not done
  or failed, or when GitHub gives no PR or no size. A read that failed
  for GitHub's fault (down, slow, or another push in the same query) is
  tried again an hour later, also through a long outage, and counts
  nothing against the push; only a push that fails alone three times
  is not read again, until a PR on its branch is first found;
  `9999999..aaaaaaa` between commits (git's notation; `›` reads as the
  cursor). WHO marks a bot as the list does (NEX-376): `name b`, as
  GitHub types the account (the activity answer's `type`). It drops REST's `[bot]` from the login (`dependabot[bot]`
  reads `dependabot b`), as GraphQL names the same account. A person,
  and an actor of an event stored before Git Console read kinds, keep the
  plain login: not known is never marked as a person or a bot. The
  detail's `by`, the preview's Actor, By PR's Who and its WHAT HAPPENED
  say `dependabot (bot)`. Activity's detail is muted and names the day as landed's
  does (`Today 11:51`, the year when it is not this year's; NEX-286).
  From 120x30 the preview takes the detail's place (founder,
  2026-11-05): the top block is the event. Its title is the PR's, or
  the commit's headline, once read; with neither to read, the event
  (`deleted branch · fix-race`). The ref line holds the repo and PR, the
  ref and when; the facts are Event (the kind as the row says it, and
  the ref), Before and After (`none` for all zeros), Commits (when
  known) and Actor, then `Compare  i shows what changed` on a push or
  force push to the head branch of a PR Git Console knows (NEX-314), the key in
  the key tone. A push to another branch whose commit a PR holds (a
  landing, a fast-forward of main) is no step between two versions:
  no `i`. `i` sits below `o` in the footer: a key that works never
  gives way to `i`'s blank cell. The
  heatmap keeps its rule: it shows when the body has its rows with the
  detail there, so the pane does not bring it to a 30-row terminal. A
  pane below the rows takes its rows from that body, so there the heat
  needs a taller terminal: the events come first.
- Activity's tabs (NEX-314): under the summary, `1 Events 7   2 By PR
  6`, drawn by `tabs::line` as landed's. By PR's tab line goes on with
  muted `· counts in the last 7 days` (`since you looked` for that
  window), then in warn `· history not whole` while a repo's history
  starts after the window's start, and `· of the newest 2000 events`
  when the feed holds fewer rows than match. By PR has muted day heads
  by each PR's newest event and faint column heads REPO, PR, TITLE,
  WHAT HAPPENED and SIZE. A row: the `›` cursor, the new mark when an
  event of it is new, the repo, `#14437`, the stored title (`title not
  known`, muted, when Git Console stored none; a merge's stored title first),
  then muted `sam-k · 4 pushes (1 force) · merged 11:51` (who acted,
  newest first, `+1` for more; the merge's day when it is not the
  row's; `3 merges`, with no time, when a row holds more than one, as a
  ref whose PR is not known such as trunk does; a PR's landing pushed
  to the default branch is its merge, not a push), and SIZE as the
  Events tab has it, from the newest event that has one. A ref whose PR is not known
  has `?` in PR and `trunk · PR not known` as its title. The title
  keeps half the row, at least 16 cells, and stops at 72 from 160
  columns; what happened gives way. The detail under the rows (or the
  preview's top: Who, Events, Merged, Heads, Compare) says when, the
  PR and title, the events, the heads in the window and the size. The
  context block's `showing` counts rows, as a ref holds many changes
  (`6 rows: 3 PRs, 3 refs`), and `filter` names the tab (`By PR`). `o`
  opens the PR's page; on a ref, its newest event's. `i` compares the
  heads from all of the PR's pushes to its branch in the window, also
  those `/` hides, and names how many pushes it holds (`3 pushes (1
  force) 1414141..1616161`); a push that made the branch starts the
  compare at its head, so it is not one of them. A feed read with
  `--actor`, or with a `--type` that leaves out pushes or force pushes,
  lacks pushes between the heads: the range then claims no count
  (`pushes 1414141..1616161 (every push between, by anyone)`). A PR's
  push to its repo's default branch (as the landed sync names it) is
  its merge in By PR's words once the landed sync mapped it or the PR
  is stored as merged; a push of an open PR's commit is not. A force
  push there is never a merge: it is mostly a rollback. `kind:` filters
  by the event's kind as GitHub gives it: `kind:merge` keeps GitHub's
  merge events, `kind:push` such a landing (review of #477). While `/`
  is typed the cursor keeps its group while the group shows. Groups,
  their words and widths are built when the rows change, never in a
  frame.
- What a push changed (NEX-314): `i` on such a push opens "Versions
  compared" over the feed, from the head before the push to the head
  after it, as the x-ray's `c` compares two versions: base changes
  fold, counts are GitHub's. Its range names the push by short oids
  (`force-push 7777777..8888888`); the line diffs say the same two
  oids. While the PR is found the header says `comparing the force-push
  to #4812`. A head GitHub collected says `the old head is gone from
  GitHub (collected after a force push)` in alert, with no `r tries
  again`: a read again finds nothing.
  Overlap's NOT KNOWN head is muted capitals with its count; a failed
  read while the map stays is in warn. Landed says passing,
  failing and not known; its `ci:` filter keeps its values
  (`ci:pass`), which are grammar.
- Column grids (NEX-288): the CI board, search and the x-ray line up
  their rows as landed does. The `›` cursor is in the first column of
  every list (`:next`, the checks view and overlap too), and of the PR
  view's thread rows (NEX-302; with two columns, the first column of
  theirs), and of the diff's chosen thread row, in the hunk rail's
  cell; a group head starts in column 2. The cursor's background goes to
  the end of the row in every list, also in the checks view, the landing
  runs, overlap and the path view (founder, 2026-12-10).
- The columns of the lists (founder 2026-11-24, #643): one rule for the
  PR list, `:next`, Landed, Activity, the issues view, search, overlap
  and the CI board (`components/columns.rs`). A column takes the width
  of its longest value, at least its head and at most its cap; the title
  takes the rest. The values are those of the rows the view holds under
  the scope, also the rows `/` or a tab hides. They are measured when
  the rows or the scope change, never at a frame: scrolling and typing a
  filter move no column. An age column is as wide as the widest age
  (`just now`, `11mo ago`), so a minute moves nothing; `:next`'s WAIT
  has 4 cells, and the cells of `facts 2h` while a row warns of old facts,
  with one more only while such facts are 10 or 11 months old.
  - When space is short, in this order: the columns that only add to a
    row drop until the title has 40 cells (`TITLE_GOOD`; in `:next` 35 %
    of a narrower row, as its reasons count as much); then the others
    give their cells over their minimum, a repo of two orgs only those
    of its org; then, until the title has 20 (`TITLE_MIN`), its name is
    cut, and the others drop. A number and a ref never drop, and
    `:next`'s WAIT, which can warn of old facts, only when the row cannot
    hold it whole.

    | List | Add to a row, in the order they drop | Give cells first | Drop for `TITLE_MIN` |
    | --- | --- | --- | --- |
    | PR list | AREA, FILES, CMT, AGE, LABELS, SIZE (from 140 columns; FILES 200, AREA 220) | AUTHOR, REPO | AUTHOR, REPO |
    | `:next` | WHO | PR (its org), WHY IT IS HERE; with one org WHY IT IS HERE, PR | the PR's name is cut, WHY IT IS HERE is cut to its head, then drops |
    | Landed | OID (from 160), AUTHOR, RELEASE (with one repo read by name: RELEASE, AUTHOR) | RELEASE, REPO | SIZE, REPO, TIME, PR |
    | Activity, Events | COMMITS (from 160); the PR column's commit count | REF, REPO | REPO, WHO, SIZE, PR |
    | Activity, By PR | | WHAT HAPPENED, REPO | WHAT HAPPENED, SIZE, REPO |
    | Issues | | REPO | REPO |
    | Search | | REF (its org) | STATE, WHEN |
    | Overlap | | author | author, age |
    | CI board | | REPO (its name too, founder 2026-11-04), STATE | REPO, WHEN, then STATE |

  - The org drops from a repo's name only when every row of the view has
    the same one. When two orgs show, every row shows `org/repo`. The
    org is cut first (`o⋯/web-app`, then `⋯web-app`); a name that does
    not fit keeps both ends (`infra-te⋯modules`). A text without its org
    always has the mark. A repo is cut where no other repo of the rows
    has the same two ends; where no place does that, where the most of
    them read apart. A cut ref keeps
    its terminal link. This holds for a
    ref (`api-gateway#4812`), a group head of overlap and an issue's ship
    tag too. The preview, the copies, the filters and their values keep
    the full name.
  - A narrow list of one repo leaves REPO out (NEX-160): when every row
    held under the scope has the same repo, so neither scrolling nor `/`
    moves it.
- Wide terminals (NEX-283, founder 2026-11-03): from 160 columns a
  title stops at 72 cells and is cut with `⋯`. Its other cells go to
  the columns beside it, each up to its widest value. What no column
  needs is a right margin, so the values stay near the title. Below
  160 columns no column passes its cap. In the lists (#643) the columns
  that a cap cut take them in the order they drop. Without a TITLE
  column, Activity's REF is as wide as its widest ref, at most 72 cells.
  The PR list's threshold follows the terminal, also beside the preview.
  The other views:
  - X-ray: the author. The thread counts stay at the right end, as they
    line up with the rows of files and threads.
  - The path view (NEX-349): its open and merged PRs share one grid:
    number, title, facts, author, age. The facts column is as wide as
    the widest facts, so titles, facts and authors each start in one
    column. The author gives way to keep the title; the facts never do.
    Facts that grew since the rows came (CI that waits too long) take
    cells from their row's title.
  - Overlap: the title stops at 72 cells, and the note ends in one
    place, so the author starts in one place. A longer note takes cells
    from the title.
  - The CI view, the runs view and the PR view's check rows have no
    title that takes the rest, so they do not change.
  The board has one grid for its three parts, under faint heads: REPO,
  REF (the PR's number or the commit), TITLE, STATE (at most 40
  cells; a long value is cut) and WHEN. WHEN names what its time
  is: `updated 12m ago` for a PR, `landed 2h ago` for a branch's
  commit, `read 3m ago` for a PR in a merge queue (its place is as old
  as that read). WHEN shows at every width from 80 columns. Below 120
  columns (founder 2026-11-04) it holds the bare age and each part's
  head says what the time is, muted (`MY PRS · updated`, `DEFAULT
  BRANCHES · landed`, `MERGE QUEUE · read`; the branches' head ends with
  how many more pass, `· 3 more pass`); the repo gives its cells
  down to 10, so the title has about 28 at 80 columns. STATE gives its
  cells first, down to 16; REF never does.
  After a PR's state come the counts of its checks (founder,
  2026-12-10), worst first, each mark in its tone: `failing  ✗ 2 ◉ 1
  ✓ 41`. `✗` failed, `◉` runs, waits or is pending, `?` not known, `-`
  cancelled, `✓` passed; a skipped check has no result and no number.
  They are the numbers of `gic ci <PR>`, from the stored detail: no new
  read. They show only for checks of the head and the CI state that the
  row shows (as the preview's counts), and never for a list that GitHub
  cut. While CI is pending, a read older than the row's CI counts
  nothing, as it does not make the row say `running`. The counts of a
  read older than a minute say its age in warn, `failing  ✗ 1 ◉ 40 ✓ 2
  (1h ago)`: GitHub can finish checks without a change that makes Git Console
  read the detail again. Where the age does not fit, the counts go with
  it. STATE grows to 37 cells for them, else to 26 (no age), only where
  no other column gives a cell and the title keeps 40; under that, no
  row shows counts. New counts wider than that end in `⋯`.
  The names of the checks that passed on a retry
  are on a note line, as the failing names are.
  Search has REF (`org/repo#12` or `org/repo c0ffeec`, without an org
  that every hit has), TITLE, STATE (a
  commit's PR there) and WHEN. REF is never cut, so its terminal link
  stays; STATE, then WHEN give way to keep the title. The x-ray's commit
  rows have no heads (the tree mixes kinds of rows): title, author,
  age, size and files, then the thread counts at the right end.
- The PR view and the path view (NEX-259, part 4): the PR view's fact
  labels (Merge, Base, CI, Review, Stack, Path or Journey, Fixes, Size,
  Areas, Shared, Labels, Head, Looked, Landed) are faint, as the preview's; the size line
  has its label too. A value
  Git Console does not know says "not known", with why in brackets, in every
  fact, also the preview's and the Merge line's (`not known (not read
  for this head yet)`; NEX-285: the JSON keeps core's words). A bot is
  `name (bot)` in the PR line and the reviews, and `name b` in the path
  view's columns. The path view's CI says the PR view's words, never GitHub's
  (`CI passing`, not `CI success`), also for merged PRs (landed's
  words: `CI failing`, not `CI fail`).
- The PR view's facts (NEX-449): each fact once, in the order to act
  on it. What blocks the merge is the first line.
  ```
   Fix token refresh race in session middleware
   org/api-gateway#4812 · open · by mkoenig · opened 2d ago, updated 16m ago · ✶ following

   Merge   ✗ blocked: 1 required check failing (test (linux)), review required (1 approval)
   CI      ✗ 1 failing · 4 passing
   Review  ◦ review required
   Path    ✗ PR ─ ◦ merge ─ ◦ main CI ─ ◦ release
   Size    +74 −16 in 5 files · src/ 3 · tests 1 · 1 file shared with #4815
  ```
  The order: Merge, Base, CI, Review, Stack, Path, Fixes, Size, Labels,
  Looked, then Checked. A merged or closed PR has no Merge
  line: its Path comes first, with its words and stage times. A fact
  that has nothing to say has no line.
  - The PR's line names the branch it merges into, `open · into
    release/2 · by mkoenig`, when that is not the repo's default branch,
    or when Git Console does not know the default yet (the drift read of an open
    PR and Landed's read of a merged one give it). It says how old the PR
    is and when it changed last, with
    `(as of 3h ago)` when the PR's row was read at another time than the
    view's data. A push that comes while the view is open adds the new
    head (`· head 46ac2005182e`) to the marked line.
  - CI is its state and its counts in one text. The count of the state
    comes first and says it (`✗ 1 failing · 4 passing`); when no count
    has the state's word, the word is first (`✗ failing · 2 cancelled`).
    Without counts of this head and state it is the word alone. The same
    text is in the preview (`checks::ci_spans`).
  - Review has the glyphs of people and bots in its row when they fit.
  - Base shows when GitHub says the PR conflicts, when it has not said
    yet or Git Console has not read it, when the merge waits for an update
    from the base, when a PR that landed since touches the PR's files or
    may (a file list is cut), and when a read of what landed failed
    (`drift::matters`).
  - Path is the track. For an open PR its words show only when they add
    to Merge, CI and Review: auto-merge is on, it left the queue, a
    track not known, or old facts with their age. While auto-merge is on
    they always show and start with it, also off its path (`auto-merge
    on · 1 check fails`): an approval can then merge the PR.
  - Size has the areas and the files shared with other open PRs. No file
    in common is not said. What was not read or compared always is: `?
    areas, shared files not known (not read for this head yet)`, `only
    the first 100 of 300 files read`, `files of 2 open PRs not known`.
  - Checked has what the Checked block (below) adds to the facts above
    it, under one label, and no line when it adds nothing: each approval
    or change request that is not on the head or is by an account without
    write access, and then who approved the head; a required check that
    never reported when Merge does not name it; `e2e failed, then passed
    on attempt 2`; `no test file changed` (Size counts the ones that
    did); the code owners (how many files have none is in the fold). What Git Console does not know, and no other fact
    says, is one muted row with why: `? not known: required checks (the
    base's rules not read whole) · what landed since (not read for this
    head)`. A CODEOWNERS that was never read is on most PRs: only the
    fold says it.
    So is `what landed in the last 3h`, when the base was read more than
    an hour ago and the Base line does not show: no Base line then does
    not mean that nothing landed on the PR's files. Facts read for
    another head show nothing here: Merge and Size say that they are not
    read for this one, and CI shows its state with no counts.
  - The fold, `b` ("show all"), says every fact whole: the Checked block,
    Base with its drift, the Path's words, its usual wait and its stage times, Size,
    Areas and Shared each on its line, and Head: the head commit, the
    number of comments, and when the PR's row was read. `b` also unfolds
    the texts, as before. `B` lists the PRs that moved the base, also
    while Base is folded. The conversation's head counts the comments.
    The write confirmation names the head (ADR 0019), and `T` lists the
    commits.
- The PR view's Checked block (#672, doc 68 bet 3) is in the fold (`b`,
  NEX-449), after the other facts: the muted head `CHECKED ON <head>`, then Review (one row
  per reviewer: who, state, the commit (`head`, or a short ID in the
  notable tone) and what came since, `no write access` for an account
  GitHub does not count; then who approved the head, people apart from
  bots and from accounts without write access), CI (required checks that
  reported, those that never did; `e2e failed, then passed on attempt 2`
  only when the read holds the failed run of that check, else `their run
  ran again: build (attempt 2)`: every job of a run shares its attempt),
  Tests, Owners (with the CODEOWNERS read's age, and the lines GitHub
  reports errors on left out, as GitHub does) and Base (in the Base
  line's words: `merged branches' commits too` for GitHub's count, and
  the read's age; `no PR that landed since changed its files` only when
  each of their file lists is whole, else `1 PR that landed since may
  have changed its files`). Facts only, no score. A fact Git Console did not read says
  `not known (why)`; facts read for an older head say only that. The
  Review facts need the detail read at or after the PR's last update
  (#856): a newer review can be missing from an older read, so they say
  `not known (read before the PR's last update)` until the next read,
  never `no person approved the head`. The owners' approvals are then
  not known too. No
  block before a read fills it, as the Path. A known limit: GitHub lists
  at most 100 latest reviews, and Git Console keeps no count of them, so a
  reviewer past 100 is not flagged.
- The PR view's layout (NEX-294, founder 2026-11-03: facts left, text
  right). Every fact label takes 9 cells (` Journey `, the longest), as
  in the preview, so each value starts in one column; a fact too long
  for its row wraps under its value, not under its label. From 160
  columns the view has two columns:
  ```
   Fix token refresh race in session middleware
   org/api-gateway#4812 · open · by mkoenig · opened 5d ago, updated 2m ago

   Merge   ✗ blocked: 1 required check … │ DESCRIPTION
   CI      ✗ 1 failing · 1 passing       │ Adds a mutex around the refresh.
   Review  ◦ review required             │
   CHECKS 1 failed · 1 passed            │ THREADS 1 open · 0 waiting on you
     ✗ test (linux)  failing  CI  2m ago │ › ◉ src/session.rs:84
   REVIEWS                               │     lena-s · 1h ago: This lock ⋯
     ✗ lena-s  changes requested  1h ago │
  ```
  The title and the PR's line stay over both columns and do not
  scroll. The left column holds the facts (Merge to Checked), then CHECKS
  and REVIEWS. The right column holds the description, SINCE YOUR
  REVIEW, THREADS and the conversation, in the order one column shows
  them. The right column is 100 cells and its lead space. The left
  column takes what is left, 72 cells at most (58 at 160 columns, 72
  from 174). A wider screen has a right margin, so the text stays near
  the facts. A rule in the rule tone is between the columns, as at the
  list's preview. Below 160 columns the view is one column, in the same
  order as before: facts, description, checks, reviews, threads.
  Keys: one scroll position for the page. `j`/`k`, pages and `g`/`G`
  move it, up to the end of the longer column; each column scrolls
  with it until its last row is on screen, then stays. So a short facts
  column stays in view while you read the threads, and every row of
  both columns can be reached. `n`/`N`, Ctrl-n/Ctrl-p, `t` and Enter
  act on the threads in the right column as in one column, and the
  cursor (`[ui] cursor = "selection"`) sits on the chosen thread there.
  A resize across 160 columns keeps the place: the row at the top
  stays at the top of its column. A row of the facts, when the whole
  facts column is on screen, moves the text to what comes after that
  row. The top of the view stays the top. A key always moves what is on
  screen, also after the end of the view came closer.
  CHECKS has rows in columns, as the checks view: the mark, the name,
  the state in its tone, the workflow faint, and when (muted). The
  worst come first: failing, running, not known, cancelled, then
  passing and skipped. In two columns every check has a row. In one
  column only the checks that need a look have a row: failing,
  running, not known and cancelled; the CHECKS line counts the others.
  Both show at most 12 rows (founder, 2026-11-04); the rest say `+6
  more · C lists all`. A matrix with fail-fast cancels its other jobs,
  so one failure can come with many cancelled checks. A cancelled
  check has its row in both layouts: GitHub's rollup can count it as
  failing (NEX-303).
  Each column is as wide as its widest value. When a row does not fit,
  the name gets shorter first, then the workflow column is removed. A
  name is cut in the middle, so a matrix job keeps its end
  (`integration te⋯buntu-latest, 3.11)`). Rows whose cut names still
  read the same show the whole name under them. A state Git Console does not
  know shows `not known`, and what the host sent after the row
  (`(COMPLETED/X)`), or under the name when the row has no room.
  Under the first failing check of an Actions workflow, one muted line
  says how often that workflow's runs on the default branch failed on
  their first attempt and then passed when run again on the same commit
  (#669, doc 72 §3): `CI on main: failed, then passed on the same commit
  46 of 65 (30 days, Actions run attempts; 3 cancelled not counted)`.
  The checks view puts the same words on the workflow's own row; at 80
  columns the source goes first, then the window, and the count stays.
  The rule is `core::run_again`: the push runs of the repo's default
  branch in the 30 days before Git Console last read that list (fewer when the
  stored list starts later); only runs whose first attempt Git Console saw end
  (schema step 98); of those that failed first and ran again, the ones
  whose latest attempt passed, of those that passed or failed. A
  cancelled re-run is counted apart. Under 10, two workflows of the
  name, a list never read, or a check of another app (no attempts): no
  line. A ratio of one repo's runs, never "flaky", never about a
  person. Read with the detail, off the frame, only when a workflow
  fails.
  REVIEWS has one row per reviewer: a glyph from the theme (`✓`
  approved in good, `✗` changes requested in alert, `-` commented or
  dismissed, muted; `◦` pending, muted; `?` for a state Git Console does not
  know), the name (a bot `name (bot)`, cut in the middle when it does not
  fit), the state in the glyph's tone, and the age. Their text shows
  under their row. Each reviewer still asked has a row with `◦` and
  `requested`. With no review and no request, the head says `none`. A
  list the host cut says so, also under `none`: GitHub can count a
  reviewer and send no node for it (`showing 0 of 1 requested
  reviewers`).
- `:next` (NEX-261, part 1, from round 3 mockup 2): the rows in lanes
  by what they ask of you, in this order (names NEX-341, founder
  2026-11-10): WAITING ON ME (a review asked of me, or asked again),
  YOUR ISSUES (issues: assigned to me with a fix that needs me, or
  where someone asked me since my last reply; NEX-426, its rules in
  `docs/specs/issues.md`, "The `:next` issue lane"),
  YOUR MOVE (changes requested, CI failed, or a blocker you can fix;
  GitHub's decision stays until the reviewer looks again, so WHY says
  `changes requested, pushed since` when each such review is on an
  older commit, and `asked again` when each reviewer is asked again;
  or your unsent review on any PR that does not ask your review, #676:
  WHY says `your unsent review · 3 comments`, from the stored detail,
  as the PR view says it; with no stored detail, or one read before
  Git Console asked, Git Console does not know and says nothing;
  or a PR you follow that is off track after its merge or left the merge
  queue, #670: WHY is its standing, `main is red since it landed`),
  RETURNED TO YOU (review threads wait on your reply, NEX-343, or a
  comment asks you since your last word, NEX-372),
  WORKING (a draft that nothing else blocks: founder, 2026-11-01),
  MERGING (in the merge queue), READY TO MERGE. A lane's head is muted
  capitals with its count (the accent for WAITING ON ME); a lane with
  no row folds. Within a lane, core's order (`next::derive`, NEX-341):
  in YOUR MOVE failed CI and changes requested come before a blocker
  alone (NEX-355, founder 2026-11-11); then, as the WAIT column reads,
  the oldest first, a time not known last. In WAITING ON ME a known
  ask time comes first, by when my review was asked; then the rows
  without one (a re-review, or an ask time not known: cache rule 51),
  by the PR's last update; ties by the PR's ID. No ask time is ever
  guessed. A request is stale when the PR's stored last update
  (`updated_at_ms`, GitHub's `updatedAt`) is 14 days or more before
  the queue's read time: it goes after the lane's other rows. The
  queue tab folds the stale rows into one muted line at the lane's
  end, `stale · 2 · no activity for 14 days · l shows them`; the
  lane's head still counts them and its oldest wait speaks for them.
  `l` shows them under the same line (`· h folds them`), `h` folds
  them again; the cursor stays on its PR, and on a row that folds it
  goes to the row before them (or after, when none is before). The
  snoozed tab never folds. A draft says `[draft]` before its title, as
  in the list (NEX-341). Faint column heads: PR (the repo without its owner, and the
  number), TITLE, WHY IT IS HERE, WHO (from 120 columns, as
  in the list), WAIT. WAIT
  says since when a row waits on me, `12m`, with no word before it
  (NEX-441, founder 2026-11-25):

  | Lane | WAIT counts from | `?` |
  | --- | --- | --- |
  | WAITING ON ME | when my review was asked | a re-review, or the time of the request is not known (cache rule 51) |
  | YOUR ISSUES | the oldest of: the first word that asked me, and what the row of each closing PR that needs me counts from | one of them is not known, or the PR has no row |
  | YOUR MOVE | the oldest of its causes: the oldest change request whose reviewer is not asked again, the end of the first check that failed, when I started my unsent review (#676), when a PR I follow landed and turned main red, left the merge queue or was reverted (#670), the oldest reply or word that waits on me | one cause has no known time; a blocker (conflicts, behind the base, unresolved threads, ...) and a failure on a main not known as green never have one |
  | RETURNED TO YOU | the oldest reply, or the first word that asks me, the older of the two (NEX-343, NEX-372) | never |
  | READY TO MERGE | the newest of: the newest approval by a person, the end of its last check, when it left draft, when a review was dismissed | one of them is not read, or its list is cut |
  | WORKING, MERGING | blank: nobody waits on me | never |

  A time counts only when the stored detail gives it whole. Reviews, the
  reviewers asked and events count when the detail is as new as the PR's
  last update and their list is not cut. Checks count when they are of the
  row's head and gave its CI state, and the row's CI was seen at most 5
  minutes after them. Of several causes one that is not known makes it
  `?`: it can be the oldest, and a shorter time would be wrong. Limit: a
  conflict or a thread that was just resolved has no stored time, so a PR
  that became ready by it counts from the facts before it. The heads of
  WAITING ON ME, YOUR ISSUES and RETURNED TO YOU say `· oldest waits 17h`.
  Merge facts older than a refresh say `facts 2h` there in warn, in place
  of the wait of my own PR.
  The tabs read `[1 Queue 6]  2 Snoozed 1` (NEX-461: the tab counts every
  lane, so it does not take the name of one),
  as landed's. Each row starts with
  the cursor, then CI and review glyphs, as in the list. The reason's
  tone follows its lane: failing in alert, a blocker notable, returned
  in the body tone, working and merging muted, ready good.
  RETURNED TO YOU (NEX-343, founder 2026-11-10, Graphite's "Returned to
  you"): review threads that wait on my reply, from stored threads only
  (`review::waits_on_me`, the PR view's rule): open, held whole, and
  another account wrote the last sent comment; my pending comments do
  not count. On my PR every thread counts; on another's PR (the
  search for PRs I reviewed or commented on), only a thread I wrote in.
  A thread GitHub cut
  is not known, never "no". A bot's thread counts too (Copilot,
  CodeRabbit), by the host's account type. The lane takes a row only
  when no reason of the lanes before it holds; it comes before WORKING,
  MERGING and READY TO MERGE. In another lane the threads show as a
  second reason. WHY says `1 thread waits on you` or `3 threads wait on
  you, 1 from a bot`; the preview's Lane line adds `· oldest reply 2d
  ago`.
  Words that ask me (NEX-372, option A, 2026-11-18): a conversation
  comment or a review's text that names `@me` outside code, written by
  another account after my last word on the PR (my last comment or
  review; a reply in a thread is a review), and not hidden. It is the
  issue lane's rule (`next::asks`). The PR's description is no word. A
  bot's word counts, by the host's account type. The words are the
  detail's last 50 comments and last 50 sent reviews with their text;
  the rule runs when the detail is written, and `:next` reads its
  answer (cache rule 83). They count only when the detail was read at
  or after the PR's last update. Else, or with no reviews' text stored
  (a read from before NEX-372), the PR is "not known" (`asks` in the
  header, `· r syncs`): a sync reads it. When a list GitHub cut holds
  no word of mine (more than 50 comments or 50 reviews since my last
  word), the PR is "not known" too, never "no", but a sync cannot tell
  more while the list stays cut: the header counts it without offering
  `r`, and JSON says `asks_cut`. The reason code is `asked`; it goes in
  the lane as threads do, and in another lane it is a second reason.
  WHY says `lena mentioned you`, `lena and 2 more mentioned you`, or a
  bot's `copilot (bot) mentioned you`; the preview's Lane line adds `·
  asked you 2d ago`; an issue row's says its WAIT, `waits since 2d ago` or
  `wait not known` (NEX-441). A PR whose words ask me is read again at each full
  sync (within the 20 details of others' PRs), so its facts stay fresh
  and a hidden asking word leaves. Any other later comment ("LGTM", a
  bot's report), and a review's text that does not name me, stay out: a
  rule for them would guess.
  Known limits of the rule, in both lanes (YOUR ISSUES too): a word
  counts at the time it was written, so a comment edited after my last
  word to add `@me` asks nothing; `@me` in a quote of someone else, or
  inside an HTML comment, asks me (Git Console leaves out only code). On a PR,
  GitHub lists reviews by when they were started: when the reviews are
  cut, a review started before every held one and sent later is not
  seen.
  The built-in search for others' PRs is `(commenter:@me OR
  reviewed-by:@me) -author:@me`: one search, not two, but it reads
  every page, 1 point for each 25 PRs, so its cost grows with the union
  (Kobzol: 1 page to 5; workingjubilee: 3 to 6). It needs GitHub's
  `ISSUE_ADVANCED` search: GHES 3.19 is the floor for this lane
  (github.com, GHE.com and GHES 3.19 to 3.22 have it; schemas of
  2026-11-18). On an older host the basic search would answer 0 rows
  with no error, so Git Console refuses the query there with an error that says
  the host does not support it. That failure is stored with the search,
  and the rest of the `:next` sync goes on. A PR I only commented on
  gives no re-review and no thread reason (a thread comment makes a
  review, so such PRs are already in `reviewed-by:`); only `asked` can
  show it.
  The cursor starts on the first row of the first read, as `g`, also when
  that is an issue: the lanes are in the order of priority (founder,
  2026-11-25). Rows that come later move no cursor. On an issue the view
  prefetches the PR rows below it.
  YOUR ISSUES (NEX-426) holds issues, after WAITING ON ME (the issues
  mockup's lane frame). Its rows start with the issue's S and FIX
  glyphs, as the issues view's Flow row, in place of CI and review;
  the ref is the issue's (`billing#1219`), WHO is the reporter, WHY
  says the rule (`assigned · your PR #4812 fails CI`, `lena mentioned
  you`) in the body tone, a failing fix in alert, and WAIT
  (the table above). The `/`
  filter reads an issue row as the issues view does (title, ref,
  `repo:`, `author:`), and `reason:` with `fix-ci-failed`,
  `fix-changes`, `fix-review` and `asked`; a term an issue has no
  answer for fails. The preview shows the row's Lane and Why and the
  issue's Fix and Ship from the row; Enter opens the issue view. `z`
  snoozes an issue as a PR, `d`, `C` and `T` act on the closing PR the row
  shows (NEX-441), and `i` is for PRs only. An issue whose closing PR has
  its own row takes no row: that PR's preview names it (NEX-458). The
  issue rules, the snooze and what is not known are in
  `docs/specs/issues.md`.
  A row that waits on my review says its gates in place of "review
  requested" (NEX-261, part 2, founder 2026-11-02), warnings first and
  in the warn tone, ` · ` faint between parts: `2 workflows wait for
  approval`, `approved by bots only`, then `your approval dismissed by
  a push` (or `your review was dismissed`), `re-review asked` (my
  review was asked again after my latest one), and what changed since
  my review: `force-pushed 2 times since your review` in the notable
  tone, as the PR view says it (NEX-38, NEX-231), else `3 commits since
  your review` (founder 2026-11-02; GitHub has no event for a plain
  push, so commits are counted, and `times` stands for the mockup's
  `2×`, whose width terminals do not agree on). A gate that says what
  changed stands for the head's `re-review`.
  What approved the head (#672, doc 68 bet 3) is a tag before the
  title, as `[draft]`, on any PR row: `[approval old]` when approvals
  count and none is of the head (each is on an older commit, also one
  no longer in the PR), `[bot approval only]` when the head's approvals
  are bots' only. The mockup's CHECKED ON HEAD column also holds tests,
  owners and runs again, which `:next` does not read; a tag keeps the
  two approval facts at 80 columns, where a column would push WHY out.
  Only an approval GitHub counts counts (an account with write access,
  not dismissed), from the stored detail `:next` reads already, read
  for the head at or after the PR's last update. Only facts known true
  get a tag: a row whose approvals are not known has none, and
  `/approval:unknown` finds it. Where GitHub says approved and every
  approval is a bot's, the review mark and `approved by bots only` say
  it already: no second tag. The help's legend lists both tags.
  WHY IT IS HERE is as wide as
  its widest reason, at most 80 cells, while the title keeps 40 (#643).
  Where a reason does not fit, `re-review asked` goes first when another
  part says more, then `waits on you` is `waits` and `since your review`
  is `since`;
  the org of a long PR ref gives its cells first, then the reasons, then
  the repo's name, and WHO shows only with room for
  both. The tabs line counts the PRs Git Console could not
  tell, each once, in warn, with what it could not tell in brackets
  (`1 not known (merge, CI or review)`, also `your review`, and
  `threads` when a PR's threads were not read since its last update,
  NEX-343; `asks`: words not read since the PR's last update, or a list
  GitHub cut, NEX-372), then `· r syncs` when a merge state, threads or
  words were not
  read: CI or a review GitHub did not give, and a list GitHub cut, stay
  unknown after a sync. While a stored rate limit holds
  the searches, `r` is not offered, and an empty queue says `Rate
  limited: wait 1m.` When every search was read whole and GitHub gave no
  PR at all, the empty queue names `gic demo` in a second line (NEX-452).
  A row whose issue other open PRs also close has a line under it per
  such issue (founder 2026-11-02): `≃ 3 open PRs link issue #4402 · 1
  by bots`, the glyph in the accent under the PR column, the words
  muted; the repo shows when the issue is in another one, `+` after the
  count when GitHub holds more than were read, and the bots only when
  every PR's kind is known. `≃`, not the mockup's `≈`, which is East
  Asian Ambiguous; ascii `~`. The cursor steps onto the line; Enter
  opens a popup over the dimmed view, titled `3 open PRs link
  org/repo#4402 · read 5m ago`: each PR's CI and review glyphs, its
  ref, `[this PR]` and `[draft]` tags before the title, who wrote
  it, as in the list, and its age. Enter opens the PR;
  the popup opens again on the PR chosen last.
  A row that waits on my review and whose head moved since I last
  opened its diff says `changed since you looked` after its gates and
  before its other reasons, in the `new` tone (founder 2026-11-02).
  Only a diff on screen counts: its stored head, then its fetched one,
  also during `O`; a fetch that ends after I left counts not. A row
  read before I opened the diff says nothing until its next read: the
  diff can hold a newer head than the row. My own PRs never say it.
  `i` (ACT, offered only on such a row) opens the versions compare from
  the head seen to the head now, titled `since you looked 2h ago`; its
  line diffs say `seen..now`. No versions are read for it, so it places
  no threads.
- Since you looked in the PR view (NEX-315): the view marks what came
  since the user last left this PR's view, in the `new` tone and in
  words, so it reads without colour and in ascii. The fact `Looked`
  counts it in Activity's words: `4 new since you looked
  40m ago`, `· the head changed` when the PR's head is not
  the one shown then, `the head changed since you looked 40m ago` with
  nothing else new, and `nothing new since you looked 40m ago` (muted).
  With nothing new shown while GitHub cut the conversation, the
  threads or a thread's comments, it never says "nothing new": `none
  shown new since you looked 40m ago · a cut list may hide new ones`
  (warn), and after the head line `· a cut list may hide more`.
  `4+ new` when the count may be short: GitHub cut the conversation and
  its oldest comment shown came after the visit (the viewer's own too:
  they can push a new one out), or cut the threads or a thread's
  comments. Each new item ends its head with ` · new`: a conversation
  comment and a thread's reply after their age (`nina · 10m ago · new:
  Ran it…`), a review after its age, a thread that started since after
  its place (`◉ src/retry.rs:84 · new`; its comments then have no mark
  of their own), and under SINCE YOUR REVIEW each commit after the head
  seen. A resolved thread draws one line, so it counts its new replies
  there (`✓ src/client.rs:12 resolved · 1 new`): the marks add up to the
  count. The open thread's `◉` is not a new mark: the mark is a word.
  ```
   Looked  4 new since you looked 40m ago · the head changed
   ...
     ✓ jdoe          approved           20m ago · new
   ...
     mkoenig · 30m ago · new: Good catch, moving it.
   ◉ src/retry.rs:84 · new
  ```
  The rules, so "new" is always true:
  - New is what GitHub dates (a conversation comment's `createdAt`, a
    review's `submittedAt`, a review comment's `publishedAt`) after the data the
    last visit showed. A review comment is drafted first (`createdAt`)
    and others see it only when its review is sent (`publishedAt`;
    cli/cli#14796: 6 minutes later), so one drafted before the visit and
    sent after it is new (NEX-318). Its age, here and in every view,
    says when it was sent: the later of `publishedAt` and `createdAt`,
    as GitHub can date `publishedAt` before the comment was written
    (MeshMC#9). A comment stored before Git Console read `publishedAt`, or a
    pending one, counts by `createdAt`. The data
    the last visit showed is the newest
    detail drawn then, as of the start of its fetch, or of the newest
    time GitHub gave an item in it, if later (GitHub reads its answer
    after the request starts; review of #468). GitHub had every older
    item then. A detail counts as drawn after it stayed on screen for
    300 ms, as the diff's seen lines do: Enter and a quick Esc see
    nothing, and the view asks for a frame when the time is up. A
    detail that came while the view was hidden, or after it left, was
    not drawn; after Back, the 300 ms start again. Nothing is new
    without a known time, and nothing the viewer wrote.
  - The visit is kept when the view leaves (Back, another top-level
    view, quit), not when it opens: the marks stay while the user
    reads, also when a newer detail comes, and the next visit marks
    only what was not drawn. A view that drew no detail keeps no visit.
    A view keeps the first visit the session sends it, also after Back
    to it. A view brought back with `-` or `]` after it left is a new
    visit, as a new open is (NEX-354): it takes the visit its leave
    kept, so what it marked before counts as seen. Each answer counts the saves the session took before it; a
    view opened after a save takes no answer that counts fewer (Esc and
    Enter again before the first answer came). A visit never moves the
    mark back: another window that showed older data later keeps the
    newer data. The session sends the visit after the stored PR: reading
    the seen file can take 20 ms or more (2,000 seen hunks in each of
    200 PRs), and the PR does not wait for it. The marks come a moment
    after the PR.
  - Commits are placed by the head, never by their dates (an author
    sets those): the commits after the head seen are new, when that
    head is the reviewed commit or one of the commits listed since; a
    force push leaves it out of the list, and then no commit is called
    new.
  - A first visit, or one Git Console no longer keeps, marks nothing. The visit
    is local state (`config.md`), one file per account; Git Console keeps the
    500 latest visits apart from the diffs' seen hunks.
  - Not `:next`'s rule: `:next`'s `changed since you looked` compares
    with the head of the diff the user last opened (NEX-261).
- The PR view's Review line (NEX-263, part 1, founder 2026-11-01): GitHub's
  decision, then in its row, or under it when they do not fit
  (NEX-449), each reviewer's latest opinion as a glyph
  (`✓` approved in good, `✗` changes requested in alert), people and
  bots apart (`people ✓ ✓ ✗  bots ✓`), at most 8 per group and then
  `+N`, and the counts in words for screen readers and no colour. No
  such line when no one gave an opinion, or when the kinds are not
  known: a guess would split them wrong.
- The PR view's Journey line (NEX-385; founder 2026-11-14: layout A of
  doc 59's mockup, `docs/research/engineering/59-mockups/journey.html`).
  It took the place of the life line (NEX-263); for an open PR that has
  a Path, the stages in words are in the fold (`b`, NEX-449):
  `Journey`, then a faint track from when the PR opened to when it
  ended or now, and under it the stages in words. The stages and their
  waits are core's (`journey::of`), the same as `pr status`'s
  `journey`. A mark sits at each stage's place in time, at least one
  cell after the one before: `◦` opened and ready (muted), `◉` the first
  review and the merge queue (accent), `☑` the first approval (good),
  `✓` merged and the release (good), `✓`/`✗` CI on the default branch
  (good/alert; cancelled `-` muted), `✗` closed (muted). The track is at
  most 48 cells. An open PR's track runs to now. A merged PR whose
  release has not come runs to now in `╌` (not the mockup's `┄`, which
  is East Asian Ambiguous) and ends in `◦` (pending): it waits.
  ```
   Journey ◦─◦──────◉──────☑◉✓✓──────────────────✓
           ready +5h · first review +2d (bot +9h) · approved +1d · queued +20m
           · merged +42m by alice · CI on main ✓ +18m · v2.102.0 +3d
  ```
  Each stage says its wait since the stage before it with a time no
  later (`+5h`); a release counts from the merge. The stage names are
  muted, the waits body text. Rows break between stages, and the next
  row starts with the dot, so a stage stays with its wait. The first
  review is the first review by a person who is not the PR's author
  (NEX-383); a bot's earlier review or approval is a note with its own
  wait by the same rule: `(bot +9h)`. Words for what did not happen: an
  open PR says `no review yet` (with only a bot's: `no review by a
  person yet (bot +9h)`), `no GitHub approval` (muted; with only a
  bot's: `no approval by a person (bot +2h)`), `not queued`, and
  `draft` for a draft. A repo can approve by labels, so it is never
  "not approved". An open PR that GitHub took out of the merge queue
  says `left the queue 5m ago (checks failed)` in warn in the queue's
  place (NEX-411): GitHub's reason, cleaned and cut to 32 cells, as
  GitHub shows it; the track has no queue mark then. It ends with `in
  queue 18m` (pending) while it is in
  the merge queue (the current entry's time; `pr status` gives the sum
  of every entry), then `last commit 2m ago` from the stored head
  commit's date, left out when that is not known; the PR's line says
  when it opened (founder 2026-11-14). The founder asked for the last
  push; GitHub's search answer gives the commit's date, which can be
  days before its push, so the words say "commit" (review of #577). A merged PR with no GitHub approval says
  so in warn: a merge without one is a signal. "Yet"
  is only for an open PR: an ended PR says it on its merge or close,
  so "merged" shows once: `merged +3d by alice with no review by a
  person (bot +9h)`, `closed +3d with no review` (NEX-393). A merged
  PR adds who merged it (a bot as `name (bot)`), `CI on <default branch>`
  with its mark and wait (`◉ running` in pending, `no CI on master`;
  the ascii set says `passed`, `failed` and `running` in words, as its
  `+` reads as a wait); only a Landed sync knows the default branch,
  and until then it is `CI on the default branch`, never the base,
  and the release (`v2.102.0 +3d` in good, `not released yet` in
  pending, `no releases`). A PR merged into another branch says
  `merged into <base>, not <default branch>`. A stage Git Console does not know
  says so with why, once per reason, where its last stage is, so the
  words keep the track's order: `first review +1d · ? ready,
  approved, queued not known (not read yet)`, `? first review not
  known (more than 50 reviews)`, `? CI on main, release not known (not
  in :landed, which holds 30 days)`, `? CI on main not known (:landed
  has not read it yet)`. A detail read before Git Console read these facts says
  `? not read yet`. The help (`?`) names the stages.
  While no release holds the PR, the line says how many commits wait on
  the default branch since the last release (NEX-407, the mockup's own
  words): `not released (3 commits since v2.101.4)`. The count is the
  one of Landed's "Unreleased" line, by the same rule
  (`landed::unreleased`), from stored data only: every commit that
  waits, the PR's among them. When the last read of releases failed, it
  adds `releases read 2h ago` in warn, as Landed does. Where Landed says
  `? not known`, the words stay `not released yet`: never a guess. So
  too when the newest release on the branch is a prerelease, also in a
  repo that makes stable releases: the count would be since
  `v2.102.0-rc.1`, and only a stable release ends the path (#904).
  Landed shows that count with its `pre` mark, and `pr status` gives it
  with `prerelease` `true`. A change that
  a prerelease holds, a reverted one, one whose commit a rewrite of the
  branch dropped, and a repo with no releases keep their own words.
- The PR view's Path block takes the place of the Journey's track and of
  the Landed line where the PR's standing is known (NEX-438, `follow.md`,
  section 4). An open PR shows the track alone, and its words where they
  add to the facts above it; the rest is in the fold (`b`, NEX-449).
  Under its words, the number of the stage that waits, on
  its own muted row (#669, doc 69's "Stats in place"): in `review`, how
  long the repo's merged PRs waited for a first review (#891); at
  `main_ci` when CI on main is usually done, while `unreleased` how
  often the repo releases. No number, too few, any reason it is not known, or
  another stage: no row. Both come with the PR's read; the frame reads
  nothing. On its path and `unreleased`, the words themselves say how
  many commits wait (NEX-407): `not released (3 commits since v2.101.4)
  · 14m ago`; else the stages under them do. Never both.
- Base drift on the Base line (NEX-387; founder 2026-11-14, doc 59's
  mockup A and its "Base-moved list" tab; words: founder 2026-11-15;
  one line: founder 2026-11-15, NEX-411): what landed on the base since
  the PR's merge base, after the conflicts part, in the same line.
  ```
   Base    ✓ no conflicts with main · moved 12 PRs · 2 touch your files,
           1 not sure · 3 not checked yet · B
  ```
  With no conflict, nothing that blocks, no PR that touches the files or
  may, and no failed read, the line is in the fold (`b`, NEX-449).
  When the base did not move, the line shows nothing more. The line
  breaks between parts, as the Journey line: the next row starts with
  the dot. `moved 12 PRs` counts the PRs merged since the merge base;
  when they are not known, the commits: first-parent commits from
  Landed's stored history (`moved 34 commits`), else GitHub's count
  with `, merged branches' commits too`. `N touch your
  files` in warn (`1 touches your files` for one). When none does:
  `none touch your files` once every PR is read, `none of 9 checked
  touch your files` while some are not, and `none known to touch your
  files` when only some are not sure. `, N not sure` counts PRs whose
  file list (or the PR's) is cut; `N not checked yet` the merged PRs
  not read yet. "Touch" means the same files, not a conflict check (the
  `?` help says so). Other states:
  `? base moved: not read yet`, `? base moved: not known (read failed 2m
  ago: rate limited)`, `PRs not known (merge base older than 30 days)`, `PRs
  not known (base is not the default branch)`, `PRs not checked yet`,
  `your file list not read yet`, and `last read failed 2m ago (rate
  limited)` in warn after facts read before (then also for a base that
  did not move: `not moved since your merge base`); `PRs: last read
  failed 1m ago (rate limited)` when only the read of the merged PRs
  failed after fresh commit facts (NEX-410). The moved part says its
  age (`moved 9 PRs (as of 3h ago)`) when it is not the view's. `B` shows when there are PRs
  to list. `B` opens them in a box over the dimmed view. Its title puts
  the counts first, so they show at 80 columns: `12 PRs · 2 touch your
  files · 34 commits (GitHub: 197) · since 3f2a91c, 4d ago` for first
  parents (GitHub's behind count in brackets), `197 commits, merged
  branches' commits too` for GitHub's count. Touching PRs come first
  with `✦` (the mark glyph, as the mockup; ascii `$`) and the first
  shared file at the right (`+1` for more), then the not sure ones with
  `?`, then the rest, newest first: number, merge age, author (as
  in the PR list), title. The last row: `⋯ 3 not checked
  yet · 22 commits without a PR · ? not sure: a file list is cut`, cut
  with the ellipsis. `/` filters the box as the checks' `/` (NEX-411):
  its row at the bottom counts what it hides. A read that ends while
  the box is open keeps it on its PR. Only the rows on screen are
  built (2,000 PRs repaint in under 1 ms).
- The diff's seen marks (NEX-258, part 3, round 2 mockup 5; founder
  2026-11-01: `U`): local only, never sent to GitHub. A hunk is seen once
  its lines have been on screen from its first to its last without a gap,
  in one frame or over a scroll; a jump past its middle (`]`, `U`, a
  search) does not see it, and neither do the rows under the sticky
  file header and hunk head or a row under the diff's own popups. A
  line counts only after it stayed on screen for 300 ms without a break
  (NEX-295, founder 2026-11-03: D8): paging fast (Space held) sees
  nothing, and the page you stop at turns seen 300 ms later. The view
  asks for a frame then, and asks for none when no hunk on screen waits.
  A frame shows what was seen before it, so the hunk on screen turns
  seen at the next repaint. Generated files have no marks: they are
  folded and not reviewed.
  A diff that opens with stored marks, some hunks seen and some not,
  opens with the first hunk not seen on the second row and says
  `resumed at hunk 4/9 · g top` (NEX-295, D4; hunks of the whole diff
  in its order). A first open, a diff with every hunk seen, a thread's
  line to show, or a key pressed before the marks came keeps the top;
  a resume that does not move says nothing. Until a key, each new head
  (the fresh diff after a stored one a push replaced) is decided again;
  when the new head does not resume, a view the old one moved goes back
  to the top.
  A hunk is known by a hash of its file's path and its lines: one that
  changes is new again, one that only moves stays seen. The hunk's head
  ends `· ✓ seen` (faint) or `· ◦ not seen` (accent); a file's header
  says `· seen`, `· 2 of 5 hunks seen` or `· not seen`; the header
  line ends `1 of 7 files seen · 18 of 52 lines` at its right edge
  (files whose every hunk was seen, of the files with hunks; changed
  lines). When the line is too narrow for it, the short form `1/7 seen`
  (files) goes before the layout word, and the parts after it show
  whole or not at all: never a cut word or a bare ` · ` (NEX-285). At
  80 columns the layout word can give way. `U` goes to the next unseen
  hunk, round at the end, and says when every hunk is seen. In the files
  tree (`t`), each file shows `✓` (good) when all its hunks are seen,
  `◒` (notable) when some are, `◦` (accent) when none is (ascii `+`, `~`,
  `o`). A versions diff has no marks.
- Version-diff rows arrive before syntax colours. A newer version-diff
  request drops the old colour future; its running worker checks this
  between syntax lines and stops. Cancelled colour output is not shown.
  This does not interrupt a syntax parser while it processes one line.
- The diff's file order (NEX-258, round 2 mockup 5; founder 2026-11-01:
  `O`, since `o` opens the browser and `s` splits): path (GitHub's
  order), largest first (most changed lines), tests last. Generated
  files go last in both other orders: a lock file is often the largest
  and is seldom read. A test file is known by its path only: a folder
  such as `tests/`, `spec/`, `__tests__/` or `testdata/`, or a name such
  as `tests.rs`, `_test.go`, `.test.ts`, `_spec.rb`, `FooTest.java`, `test_x.py` or
  `.snap`. The session builds the rows again in the order, so every key
  (`}`, `u`, `U`, `file 2/7`) follows it, and the line on top stays; at the very top, the new
  first file shows. Syntax colour moves with its file, and a failed
  fetch of a new head still shows its reason.
  The tree's head row says `FILES 7` and `order path`; in another order
  the tree is a flat list of whole paths in that order. The order is
  kept per account with the other view choices.
- The diff's files pane (NEX-258, diff v2 mockup; founder 2026-11-02): from 140
  columns it shows on the left of a PR's diff, a third of the width (24 to 48
  cells); `t` hides it, says so, and the choice is kept per account, also for
  the next diff. Narrower, `t` opens it as before: beside the diff from 100
  columns; below that it shows in place of the diff, and only while it has the
  keys (see below). A versions diff has no pane; `t` opens its tree as before.
  With the pane, the header line keeps the PR, the head and the layout; the
  pane holds the file count, the Viewed count and each file's counts. Its head:
  `FILES 7 · 2 viewed, 1 not known`, then `order path` when it fits (a fact
  before a mode, which `O`'s note says). GitHub's Viewed marks say their age
  (#977, founder 2026-12-10), in the pane's head and, without the pane, in the
  header: `1/5 viewed (as of 2h ago)`, the age in `warn`. It shows when the
  oldest mark is more than a minute older than the diff (the limit of the PR
  list's rows), and after a failed read of the marks, whatever their age. `at
  least 1/5 viewed` says that the marks are not whole (GitHub's list was cut,
  or holds a state new to Git Console); then no `not known` count follows.
  Where the row is short, the age is `(2h ago)`, then `1 not known` is `1 ?`. A
  fresh, whole set says neither. Each file: its status letter in the file
  header's tone, its seen mark (B1: `✓` good, `◒` notable, `◦` accent; none for
  a file with no hunk), the name, `+N` `−N`, `◉N` threads, then GitHub's Viewed
  as `V` (faint; warn when the file changed since it was viewed; `?` when the
  marks for this head do not say). Folders are quiet: a muted name, no sums.
  Generated files leave their folders for one faint group at the end, `▸
  generated · 2 files` with their counts; `z` opens it (`▾`) and lists them by
  whole path. While the group is folded, a generated file in view chooses the
  group. A faint legend closes the pane: `✓ seen  ◒ partly  ◦ not yet  V
  viewed`. The auto split needs 160 columns for the diff itself: with the pane,
  a 200-column screen shows unified lines until `t` hides the pane or `s`
  splits.
- The pane's focus (NEX-298, D5; diff v3 mockup): Tab gives the pane
  the keys. `FILES` goes from faint to bold, the chosen row has the
  `›` cursor in its first cell and the selection, and the header
  offers `tab/esc back to the diff` first, as a mode key, then `j/k
  move`, `enter jump`, `/ filter names`, `z generated`. Without the
  keys the selection marks the file in view. The cursor stops at files
  and at the generated group, not at folders. Enter jumps and gives
  the keys back; Tab, Esc and `q` give them back and the diff stays
  where it was. A hidden pane shows while it has the keys, and that
  changes no account choice. A terminal that narrows below 100 columns
  with the tree open and no keys shows the diff. `/` puts its input in
  the head row, ` /lock` and `3 of 7` in muted text at the right, and
  the rows narrow to the files with the text and their folders: the
  group opens as a heading (`▾`) for the generated files it finds, and
  takes no cursor. No match says `No file matches.` The text goes when
  the pane gives the keys back. Esc leaves the cursor on a row the text
  chose; with no text or no row it goes back to where `/` found it. The
  pane remembers a row only after a move or Enter: a cursor that never
  moved leaves the file in view to lead. A key of the diff in the pane,
  `[` and `]` too, does nothing and notes `tab goes back to the diff`.
  `f` is Tab and `/` for one release; the file picker popup is gone.
- Whitespace (NEX-258, diff v2 F2; founder 2026-11-02; `_` since
  NEX-441, before `W`; hunks and
  lines). A changed line whose paired line differs from it only in
  whitespace is found by git's `-w` rule: whitespace is ASCII only
  (space, tab, CR, LF, VT, FF), so a no-break or other odd space is a
  change (review of #369); in each run of removed lines and the added
  lines after it, the k-th removed pairs with the k-th added; an added
  blank line is a change. A hunk whose every change is
  such a line says `· whitespace only` in its head, and its file's
  header says `· whitespace only` (every hunk) or `· 1 of 3 hunks
  whitespace only`. `_` hides them, says so with the count, and the
  account keeps the choice: such a hunk folds to its head, which ends
  `· whitespace only, hidden (_ shows)`, and the threads on its lines
  show under the head; in other hunks such a line keeps its sign and
  numbers but is faint, with no tint, word marks or syntax colour. Seen
  marks do not change: a folded hunk is not seen, and `U` says when
  only folded ones are left. The line on top that `_` folds leaves its
  hunk's head on top; a thread opened on a folded line opens at its
  hunk's head and says why. With the lines above it all shown (`E`),
  they come before the head. A file's header keeps its own name whole
  when the line is narrow (`⋯/session.rs`); its end gives way.
- Commit steps (NEX-258, diff v2 F3; founder 2026-11-02: `C`, then `(`
  `)`, kept in the cache, merges labelled and skipped, threads in their
  own commit). `C` asks for the PR's commits; the PR's diff stays, its
  header ending `· reading the commits⋯`, until the first comes: the
  chosen thread's commit, else the first that is not a merge (a line has
  no commit Git Console knows). Then the header is the commit's: `commit 1/3`
  in the accent, its short oid, its headline as the title, then author,
  age, file count and `+N −N`; `reading⋯ ·` after the place while the
  next comes; `· 2 threads not in this commit` when the PR has threads
  this commit's diff does not hold; `commit 3/250 of 300` when GitHub
  lists only the first 250. The rows are the commit's own change, with
  the files pane of its files. A thread shows in the commit it was
  written on (GitHub's original commit: the head when it was written),
  on its original line, when that commit touches its file; a left-side
  thread's line is in the PR's base, so it shows in the whole PR only. `(` `)`
  go to the previous and next commit that is not a merge, and say when
  there is none. A merge, when shown, says `a merge, 3 files not shown:
  mostly the base's changes · ( ) skip it` and has no rows. Not offered
  in commit steps, since they act on the PR or read its head: approve,
  line writes, the thread menu, Viewed (no `V`, also on the last commit,
  which has the head's oid), lines around hunks (`e`, `E`, Enter on a
  gap), `O`; syntax colour stays off. No seen marks: a save keeps the
  PR's own, from `C` on. A commit still on its way is asked again when
  the view comes back. `C` again or Esc
  goes back to the whole PR at the same file; a PR diff that came
  meanwhile shows then.
- Since your review (NEX-299; doc 41 P2.2, founder 2026-11-03: D6, `i`
  as in `:next`). `i` narrows the diff to what changed from the commit
  of my latest review on GitHub to the head of the diff on screen. With
  no review of mine, the range starts at the head of this diff I opened
  last, before this open (the head `:next` keeps, NEX-261; a `r` in the
  same diff does not move it). The diff of the PR stays until the
  answer comes, its header ending `· reading the change since your
  review⋯`. The range is read as the versions compare reads two
  versions (NEX-233), in the session's worker, so the base's work stays
  out: after a plain push, GitHub's compare of the two heads with its
  patches and counts; after a rewritten history or a new base, the PR's
  own change at each head as a patch of patches per file (NEX-247), and
  a file only the new base changed is left out, as is one that only
  moved with it (the same at both heads, or a rebase only, NEX-346). The compare is stored;
  the patches are not. The header then says: `org/api-gateway#4812 ·
  since your review (e1e28e4..3f7d57f, 2 commits) · 3 files · +9 −4 · i
  whole PR`, where the start is in the accent; `since you looked 2h
  ago` without a review; `3 commits` or `force-pushed 2 times` only when
  GitHub's read of my review's changes is for this range (NEX-38; GitHub
  has no event for a plain push); `history rewritten` or `new base`
  after a patch of patches, whose counts are the lines its rows mark
  new and dropped; `· 2 threads not in this range` when threads do not
  show; `the PR has moved` when a newer diff of the PR came meanwhile.
  When GitHub no longer has the older head (collected after a force
  push), or a head is in the base, the whole PR stays and its header
  says `· since your review: not known (force push)` (or `(a head is in
  the base)`) after the PR, in warn, until `i` again. A failed read says
  why as a message, and the whole PR stays. With no review and no
  earlier look, `i` is not offered (NEX-280) and says so when pressed; a
  review on the head shown says `no change since your review: the head
  is still 3f7d57f`. One scope at a time: `C` leaves the range for
  commit steps, and `i` leaves commit steps. In the range, as in commit
  steps: no seen marks (a save keeps the PR's own), no lines around
  hunks (`e`, `E`, Enter on a gap), no `O`, no syntax colour; a thread
  shows on its line at the head, and a thread on the left side (a line
  of the PR's base) in the whole PR only. Approve, comment and the
  thread menu stay: the range ends at the PR's head. `i` again or Esc
  goes back to the whole PR at the same file; a PR diff that came
  meanwhile shows then.
- The line card (NEX-234 part 2; founder 2026-11-24, launch-ux mockup
  5 A): `p` in the PR's diff opens it under the first line below the
  sticky rows, with the line on the selection; the rows after it move
  down, and the diff scrolls when the card has no room. From the code's
  column, at most 93 cells wide, from the left edge where that leaves
  under 60. Under a wrapped line it stands below the last row that
  leaves room for it; a new size scrolls so that the line and the card
  stay on screen. Closing it, or leaving the diff, stops its read; back
  on a diff with a card that still reads, it asks again. Its rows, as they are read:
  1. `#4311 Allow 30 s clock skew · by jo-ochre · merged 5mo ago`. The
     title gives way, the number does not; under the title when they do
     not fit. The PR is GitHub's answer, or the stored merged PR whose
     merge commit the commit is; a stored landing's link is one choice of
     several. When GitHub's answer was not read, a row says `gic's landed
     history links #7 …` (or `links no PR`) ` · it can miss some` and its
     age; Enter then opens nothing.
  2. `a41c9e2 · in v2.9.0 · blame at 46ac200 (this PR's merge base) ·
     read just now`, broken between parts. Where the commit stands is the
     stored landing's placement, by the one rule of every view (#662):
     `in v2.9.0`, `in no release yet`, `the repo has no release`,
     `reverted by #4400`, `in v2.9.0 · reverted by #4400`, `? reverted by
     #4400`, `release not known: a later commit may revert it`, or
     `release not known` (also for every commit older than the landed
     history Git Console stores). A landing keeps the release that shipped it
     for the 90 days it is stored. A commit with no landing of its own takes that
     of its PR's merge commit, said of the PR: `#4311 in v2.9.0` (a squash
     puts another commit on the branch). No word while a part that can
     name it is still read.
  3. `1 thread under this path: "Why not use the IdP's leeway?"
     lena-ochre, resolved`: the first three, open ones first, then `and
     2 more in #4311`. Under the path, with the old path named in a
     renamed file: in that PR the file can have had another name. Not on
     the lines: GitHub's blame gives no line number of the PR. `the first 100 of 140 threads read`
     when GitHub listed fewer.
  4. `enter open the PR   y copy   . go to   esc close`: only keys that
     act.
  A part on its way is a wait label (blank for 300 ms); a failed one
  says `… was not read:` and why, in warn, and the parts read before it
  stay. A fact read at another time than the blame says its own age. A
  line the PR adds, no blame (`not known why: a binary file, a
  submodule, or not there`), a line the blame leaves out, no PR
  (`GitHub links no PR to a41c9e2`, never "pushed directly": GitHub
  links none to some commits that came in one), PRs not merged, and
  several merged PRs each have their own words, with the commit's
  headline, author and time where no one PR is known.
- `/` in the diff (NEX-296, founder 2026-11-03: D2 a, diff v3 mockup)
  works as the list's `/`: the same input, keys and Esc. It searches
  the text the diff shows: each line's code, each hunk head's section,
  the file paths (both of a rename) and the review threads (authors and
  comments; a comment GitHub hid is not searched). The line is one
  literal text with the
  list's smart case, so `std::sync` and `@x` find code. The search runs
  in the session's worker (80,000 lines take about 4 ms there): each key
  draws at once, and the answer comes as an update. An answer for an
  older query or other rows is dropped. The same head again (the stored
  copy, then the fetched one, or `r`) has the same rows: the answer
  stays and nothing moves. A push shows every hunk until its answer
  comes, with `searching⋯`. While you type, the header line
  is the input, with `searching⋯` or what was found at its right.
  Applied, the header shows the query as a chip and `3 matches in 1 of
  5 hunks, 1 of 5 files` in warn, in place of the file counts (without
  colour: `/guard (3 matches …)`); `no match` when none. A hunk with a
  match shows whole. A hunk without one folds to its head, which ends
  `· no match, folded`; its lines and the lines around it are not
  shown, `e` and Enter do not offer them, and its head does not stick.
  No thread is ever hidden: the threads on its lines show under the
  head, and a file without a match keeps its header and folded heads
  while it has a thread. Other files without a match fold into one last
  row: `─ 2 files have no match, 2 no lines to search, folded · esc shows
  them`. A file with no lines (binary, too large) counts apart: only
  its path was searched, so that it has no match is not known. It stays
  in `of 5 files`, which counts the whole diff. A file's header adds `·
  3 matches`. A thread whose text matches unfolds; Esc folds it again.
  Matches are underlined in the warn tone (without colour, underlined
  only), never in reverse video, which marks changed words. Paths and
  thread text take the marks by the rule that counts them. Two matches
  count but show no underline: one that a thread's wrap cuts in two
  rows, and one in the part of a path or of a folded thread's first
  words that the row cuts. A new query puts the first match on top, its hunk's head on the
  second row as `]` puts it; the same query on new rows (a push, `C`)
  keeps the line on top when it still shows. `]` `[` go to hunks with a
  match and `}` `{` to files shown; Enter in the files pane on a folded file says so, and
  `u` goes to the next unviewed file shown, or says that the others
  have no match. `n` `N` stay on threads and reach every thread. Esc
  clears the filter, and the line on top stays on top: a folded head
  whose lines above are open gives way to the first of them, and the
  last row to the end of the diff. A folded hunk is not seen, and `U` says when only folded
  ones are left. Lines shown around hunks (`e`, `E`) are not searched.
- The activity heatmap (NEX-263, part 2, founder 2026-11-01): above the
  events when the view has 24 body rows or more (a terminal of about 40
  rows, also under the large header); below that every row stays for
  events. A faint title with the scope (`your repos` or a repo, `by
  login`, the kinds asked; not the `/` filter, which works on the rows
  read) and how many hours were not read, when any; then a row per
  weekday (Monday first) of 24 hours in local time, two cells an hour
  when they fit, and a faint hour axis (0, 6, 12, 18) with the legend
  after it. Only the repos synced now count. A cell is
  the events per read hour of its four weeks, in four steps against the
  busiest cell, in the accent (`░▒▓█`, ascii ` .oO@`); blank when read
  with none; `⋅` (ascii `?`) when none of its hours was read, never
  blank. The counts come from core, in the feed's transaction, over the
  last 28 days whatever window the feed shows; an hour is read as
  landed's are.
  No hour read at all (a repo not read yet, or one Git Console does not read):
  no heatmap (NEX-337); a grid of `⋅` says nothing. Landed's hour bar
  follows the same rule.
- Feeds whose repos are not read (NEX-337). An empty Activity or Landed
  says what waits and what Git Console reads first, in two muted lines at most,
  each within 80 columns:
  ```
     Nothing read yet: 3 repos wait.
     gic reads the newest events of each repo first, then their history.

     Nothing stored for this window yet: 2 of 9 repos wait to be read.

     No repo to read yet. gic reads the repos of your pull requests.
     Any other repo · :activity --repo owner/name shows what happened there
  ```
  The last form is for an account with no pull request, as on a first day.
  It never says that a read is to come. The Queue and the CI board name the
  same way to a repo.
  Landed says `then what landed` in place of `then their history`. A
  `--repo` that the feed covers no repo of says why, and the header
  says `not read` in place of `not all synced`, with no history line
  (never `reading history: 0 of 0 repos`):
  ```
     gic does not read astral-sh/uv yet · r reads it now
     It then stays for 14 days. To keep it, add it to [changes] repos in the config (:doctor shows where).

     astral-sh/uv was not read yet: the next sync reads it.

     GitHub did not find org/gone, or this account cannot see it.
     Check the name. If it is in [changes] repos, correct it in the config (:doctor shows where), then start gic again.
  ```
  The summary counts the repos that wait: `Activity · 3 repos`, not
  `0 repos`. A scope that hides repos keeps its own line (NEX-321).
- The checks view's bars (NEX-263, part 3, founder 2026-11-01): from 110
  columns, after a run's duration, a bar of whole cells (`█`, ascii `#`)
  in the check's tone, against the longest time or median of the checks
  with a bar, then `median 4m 12s`. A bar needs a median (founder,
  2026-12-10): under 3 passing runs the row has no bar and says `median
  not known`, and when no check of the PR has one, the column and its
  head go. A running check's bar is its time up to the read, so it grows
  only when data arrives. A commit status and a skipped check have
  neither. The median is over the repo's
  runs of the same name and workflow that passed on other heads in the
  last 30 days (`check_history`, cache rule 50), by nearest rank
  (`stats::Measure`, #669).
- Time left for a PR's checks (#669 item 4, doc 70 part 1): while
  checks run, the checks view's header and the PR view's checks block
  say, under the counts, which running check the PR waits on and when
  its passing runs usually end, as the "Stats in place" mockup says
  main CI's time:
  ```
   CHECKS 1 running · 14 passed · as of 1m ago
     ends last: e2e, 4m so far · half end by 7m, 9 of 10 by 10m (23 runs, 30 days, PRs you opened in gic)
  ```
  It is the running check whose 90th percentile ends last, or one that
  runs longer than 9 of 10 runs (`… 14m so far · longer than 9 of 10
  runs (10m)`); never a negative time left. The time so far is as of
  the read; a time "by" rounds up to the minute. The runs are the
  check's passing runs on other heads in 30 days, from the PRs whose
  detail Git Console read: the words say "PRs you opened in Git Console". At 80
  columns the source goes first, then the window; the count stays. No
  line while any running check has no number (under 10 runs, a 90th
  percentile over 3 times the median, a commit status, a run with no
  start), while a workflow waits for approval, while GitHub cut the
  list, or for checks of an older head. `time_left` in `core` is the
  rule; `gic ci <PR>` and `pr status` give the same numbers.
- Expected main CI time (#669 item 1, doc 72 section 3): when a PR has
  merged and its stage is `main_ci`, the PR view says when CI on the
  default branch is usually done, beside the thing that waits, with its
  count, window and source: a muted row under the Path's words.
  ```
   Path    ✓ PR ─ ✓ merge ─ ◉ main CI ─ ◦ release
           CI on main runs · 14m ago · landed as bbbbbbb
           CI on main usually done by 12:23 (20 landings, 10 days, Actions first attempts)
  ```
  The PR view says a clock time in the local zone (`done_by_ms`, as doc
  72 words it), with its day when that is not today (`Fri 25 Sep
  00:07`): it counts from the waiting commit's first run, which the
  view does not show, and the Path's age counts from the merge, so a
  duration (`usually done by 24m`, `pr status`'s `within_ms`) beside
  it reads from the wrong start. No commit waits (`done_by_ms` is
  `null`): no row. At 80 columns the source goes first, then the
  window; the count stays. The rule is `core::main_ci_time`: the repo's push runs of the
  default branch in the 30 days before Git Console last read that list, one
  landing per commit, its time as #663's (`landed::CiTiming::of`, from
  its first run's creation to its last workflow's end) over the first
  attempts that Git Console saw (schema step 98). Only landings whose first
  attempts all passed are samples; the newest 20 count (`stats::Measure`,
  nearest rank), and "usually done by" is 1.25 times their 90th
  percentile, from the commit's first run (doc 72: true for 90 to 98%
  of later runs in six repos). A run whose first attempt Git Console did not
  see leaves its landing out, as not known; it is never filled in with
  a re-run. When the cache's 30 days hold under 20, the history file
  answers by the same rule (ADR 0037, `docs/specs/history.md`): its
  landings of the last 90 days, in the newest span of hours read
  whole, and the source says `history`
  (`(20 landings, 40 days, history)`). No line under 20
  in both, when the file cannot be read, for a 90th percentile over 3
  times the median, for a repo with no Actions push run (another app's checks
  have no time here), or before the push runs list was read. A number
  about one repo's CI, never about a person. Read with the PR in
  `get_pr`, off the frame, only at `main_ci`; `pr status` gives it as
  `standing.main_ci_usual`. The PR view shows it (#669). The Following
  tab says it in the preview of a row at `main_ci`, on a muted row under
  the Path, in the PR view's words: a clock time in the local zone, with
  its day when that is not today.
  ```
   Path    ✓✓◉◦  CI on main runs
           CI on main usually done by 10:23 (20 landings)
   When    since 14m ago · as of 3m ago
  ```
  The tab's row says nothing: its words cell is often too narrow even
  for the count. Under 120x30 there is no preview; the
  PR view says it. `Cache::followed` reads it in the session's read of
  what is followed, never in a frame: it groups the rows by the repo
  they wait in (an issue's fix's), measures each repo once for all its
  rows at `main_ci`, and gives each row its own commit's time
  (`main_ci_time::Expected::waiting`). A muted row, a row whose path
  ended, and a row at another stage have none. The log's pass and the
  sync's list of followed repos do not read it.
- Release rhythm beside "not released" (#669 item 2, doc 70 part 1, doc
  72 section 3): how often the repo starts a new line of stable
  releases (#879, founder 2026-12-08), as the mockup's `last gaps 7 7 6
  7 d · about every 7 d`:
  ```
  new release lines about every 7d · last one 4d before the read (4 gaps, 31 days, GitHub Releases)
  ```
  The words say "new release lines" (founder, 2026-12-08): the number is
  the gap between line starts, and a repo can ship patches more often.
  A line, by one rule for the whole repo: when every stable release in
  the part read whole that does not move has a name that parses as
  semver (`v1.35.8`, `1.35.8`, an optional `v`), each is in the line of
  its `major.minor`. Else each, semver or not, is in the line of its
  branch point, where it left the default branch (yt-dlp's `2025.09.26`
  is not semver and its `2025.10.14` is; grafana/loki's
  `operator/v0.12.0` stands among `v3.x`): GitHub's count of the
  branch commits it holds (the tip's count less `aheadBy`, one query,
  kept while the release stays at its commit), in the 31 days of the
  reach and before them alike (final review of #979). The stored chain
  is never a line key: the prune removes its rows after 30 days, while a
  release on them is in the window for one more day, and its places are
  not GitHub's counts. Rows stay keyed on stable IDs; the name only
  decides the line. A line starts at its first stable release. The gaps
  are between line starts, by publish time, in the part of the list Git Console
  read whole. A line whose first release may be before that part is
  not known and is left out, never guessed: a semver line whose first
  release there is not its `.0`, and a branch point dated up to the
  start of that part (`history(until:)`). A semver line seen first at a patch above the lowest line
  start started inside the window at a time not known (its `.0` is
  only a prerelease, or was deleted): no number, never a gap stretched
  over it. A lower line (a backport) started before the window. So
  kubernetes counts its minors, vscode its `.0`s, fzf its minors, and
  neovim v0.12.0, never v0.12.1. A repo whose stable names are all
  semver asks GitHub nothing more. A repo with a name that is not
  semver asks for the branch point of every stable release in the
  whole part: one query of at most 25, 1 point, newest first, only for
  a release with no stored answer (or when the start of the whole part
  moved). A window with more gets the rest in the next reads; until
  then the rhythm says `unplaced`, never a guess. The read goes on past the 31 days
  until the list holds 6 batches of releases that can start a line (a
  semver `.0` while every name is semver, else any stable release, and
  then 7: the oldest line is not known), whatever their age, at most 4 pages
  of 50: the window comes from the releases, not the calendar, and says
  how far back they go (`5 gaps, 9 months`; days under 60 days, months
  under a year, then years). A list cut by the page cap counts only its
  whole part, never "no older release": next.js's canaries fill 4 pages
  before its 6th line, so it has too few. The median, by nearest rank
  (`stats::Measure`, rule `release_gap`), from 4 gaps (5 line starts).
  Prereleases are left out and counted apart: a line starts at its
  first stable release; Git Console never stores a draft. A moving tag is left out too.
  Line starts within an hour of the one before are one batch (doc 70:
  grafana's "16 m" was patch batches).
  The time since the last line start is as of the read, never now. No
  line: under 5 line starts, gaps not even (a 75th percentile over 3
  times the 25th), a release in the window whose line is not known yet
  (its branch point not read), a semver line that
  started inside the window at a time not known, a list
  never read (never "no releases"), and a repo with only git tags (a
  tag's time is its commit's, not a release's). A repo with no release
  and no tag says nothing. At 80 columns the source goes first, then
  the window; the count stays. `release_rhythm` in `core` is the rule;
  `pr status` and `gic landed`'s `branch` records give the same
  numbers. Landed says it on its "Unreleased" line. The PR view says it
  on a muted row under the Path's words, only while the stage is
  `unreleased`:
  ```
   Path    ✓ PR ─ ✓ merge ─ ✓ main CI ─ ◉ release
           not released · 14m ago · landed as bbbbbbb
           new release lines about every 7d · last one 2d before the read (4 gaps, 31 days, GitHub Releases)
  ```
  The Following tab says it in the preview of a row whose stage is
  `unreleased`, on a muted row under the Path, as main CI's usual time;
  the row says nothing. The read measures each repo once for all its
  rows that wait on a release.
  Where the row is too long even with the count alone, it breaks between
  its two parts (#983): `· last one 2d before the read (4 gaps)` starts
  the next row, and is never cut inside.
- Review wait in place (#891 item 5, #669 item 5, doc 70 part 1; the
  rule is from the coordinating agents' review of #891, founder review
  pending): beside a PR that waits for review, how long the repo's
  merged PRs waited for a first review, with the spread:
  ```
   Path    ◉ PR ─ ◦ merge ─ ◦ main CI ─ ◦ release
           in review · 14m ago
           merged PRs here: half within 6h, 1 in 4 over 9h (93 of 101, 8 had no person review, 30 d, merged PRs here)
  ```
  The wait runs from ready for review (the creation of a PR opened
  ready, else its first "ready for review": `journey`'s rule) to the
  first review by a person who is not the author (`life::first_of`; a
  bot never counts, NEX-237). Only merged PRs: that is survivorship
  (doc 72 section 4 dropped "merges within X" for it), so the words say
  whose waits these are and promise nothing: no 90th percentile, no
  "you will get a review by". A PR merged with no person review, and a
  PR a person reviewed while it was a draft, are left out and counted
  apart (never "no wait", never "waited forever"); `93 of 101` says how
  many of the merged PRs were measured. A PR whose events or reviews
  GitHub holds more of than the read lists is cut: not known, left out.
  The median and the 25th and 75th percentiles by nearest rank
  (`stats::Measure`, rule `review_wait`), from 40 waits (doc 72 section
  3, n ≥ 40). It is the repo's number: no reviewer names, no ranking,
  no score. "Waits for review": stage `review`, neither approved nor
  sent back with changes requested.
  The samples come from one background read per repo of my world, at
  most once a day, after a PR that waits for review is shown in the
  PR view: the newest 100 PRs merged into its base in the 30 days
  before the read (a search of 50 a page, 1 point a page; a busier repo
  narrows to the newest days). Never in the frame, never in `get_pr`,
  which reads only what is stored. A read that fails or gets a partial
  page leaves the window not whole: no line until a whole read. Too
  few, not read, not whole, or another stage: no line. At 80 columns
  the source goes first, then the window, then the count with no
  person review; `93 of 101` stays. `pr status` gives the same number
  (`standing.review_wait_usual`). The Following tab says it in the
  preview of a row that waits for review (#903), on a muted row under
  the Path, as main CI's usual time; the row says nothing.
  `Cache::followed` reads it once per repo and base for all its rows,
  from what is stored: it starts no read of the host.
- Popups: a box over a statically dimmed view, at once, with no
  transition (built, NEX-259; the theme picker does not dim, since the
  view is its preview). The title names the popup (`copy`, `sort`,
  `confirm · nothing is sent without y`); its keys go on the bottom
  border as the hint line gives them, each key in the key tone and what
  it does muted (`j/k move · enter copy · esc/q close`; founder
  2026-11-02). A list's chosen row has the `›` cursor in the accent.
- The `?` help (NEX-257): the view's keys by purpose (navigate, act,
  view, go to, as the header's grid), then the keys that work
  everywhere, then the symbols; heads in muted capitals. It flows into
  columns of 58 cells, up to three, when every line fits at once
  (k9s), a section never split; else one column that scrolls. A line
  wider than its column ends in an ellipsis. Esc clears typed text
  first, then closes.
- The `:` bar and palette (NEX-257, founder 2026-11-01 from round 2
  mockup 3): a box up to 80 columns wide, centred, one row under the
  top of the view; the line is its first row and the list follows, so
  the line never moves while the list grows or shrinks. Section heads
  in muted capitals; an action's key at the box's right edge, so the
  palette teaches the keys; the chosen row has the cursor glyph on the
  selection. A help the row cuts shows whole under a rule. GO TO lists
  the places first, in one order, each with what its view holds and how
  old that is, muted (NEX-441).
- The diff (NEX-258, part 1, from round 2 mockup 5): a file's header is
  a faint rule, the status letter in its tone (`A` good, `D` alert, `M`
  warn, `R` notable; the letter says it without colour), the path as
  the title, `+N` and `−N` in their tones, then threads, generated,
  viewed and `file i/n` muted. A hunk's head says where it is in words,
  not as `@@ -a,b +c,d @@`: `lines 82-86` on the new side, `removed
  lines 3-9`, `new file · 12 lines`, then `hunk 2/5` when the file has
  more than one, then the section (`impl Session {`) muted.
  The lines it skips come first, muted: `⋯ 81 unchanged lines`. A head
  that does not parse shows as is.
  The line cursor (`J` `K`, founder 2027-01-02) is the cursor of every
  list: `›` in the first column and the selection tone over the chosen
  lines, a range with the cursor at the end that moves. In the split view
  only the chosen side has the tone, so the side is seen and not told.
  Three rows stay between it and the screen's edge. While it is on, the
  current hunk is the cursor's, the footer starts with `esc leave`,
  `j/k move`, `c comment` and `J/K more lines`, and a range says its
  length in the header (`12 lines chosen`).
  The current hunk (NEX-295, founder 2026-11-03: D1 a, diff v3 mockup)
  is the one under the first row below the sticky file header; when
  that row is in no hunk (a file header, the generated files' fold), the
  first hunk whose head is on screen. Each of its lines, wrapped pieces,
  split rows, lines around it and thread rows has `▌` in the first
  column (the chosen thread's row has the `›` cursor there instead,
  NEX-302), in the line's tone (`added`, `removed`, muted for context; a
  split row of a removal beside an addition is muted, a side alone takes
  its tone); the lines of other hunks have `╎` in faint (ascii `|`,
  `:`). Heads and file headers keep the column; the rail costs one
  column of code. When the current hunk's head is above the screen, it
  sticks under the file header with its words, without the seen mark,
  then `· 31 lines above` faint (code lines of the hunk above the first
  row shown; no arrow, founder 2026-11-03). It does not stick when it
  would cover the hunk's last row, or for a hunk `_` folds. The sticky
  head covers its row: Enter, `a` and `e` act on the rows below it, so
  they act in the current hunk first. `n`, `N`, Ctrl-N and Ctrl-P put
  the thread a row lower under a sticky head, so its line shows; a page
  (PgDn, Space, PgUp) moves a row less when the sticky head covers the
  second row, so no row is skipped between two pages. `▌` is East Asian
  Ambiguous: the founder chose it (ADR 0005 exception, as `bars`).
  The overview rail (part 2) maps the whole diff in the last column
  while the rows do not fit on one screen: one cell per screen row, each
  for an equal stretch of all rows. `┃` (accent) where the screen is,
  then `◉` a thread, then `+` added, `−` removed, `~` both, `⋅` nothing
  (ascii `#`, `*`, `+`, `-`, `~`, `.`). A file that shows no lines
  (folded, too large) marks what GitHub counts for it. Its column does
  not switch the split view: the width for that counts it.
- Viewed marks in the diff (NEX-297, founder 2026-11-03: D3 c, diff v3
  mockup). `V` marks the file on top here and goes to the next file not
  viewed; the note is `marked here · sent on leave`. In the pane a mark
  that waits is `V` in the pending tone (`-` for one taken off), and its
  head counts `2 to send` after the viewed count, in the pending tone.
  Without the pane the header says it before GitHub's count, so a narrow
  header keeps it. The file's header says `· viewed, to send`. The count
  `N viewed` stays GitHub's. When the diff leaves, a dialog opens over the
  view the user goes to: `Mark 2 files Viewed on GitHub?`, who sends, the
  PR and the commit, at most 8 files and `and 4 more`, `Only you see
  Viewed marks.` Its keys: `y yes · n/q/esc/enter keep local`. The mockup
  drew the dialog over the diff with `esc stay`: the diff has left here,
  and Esc keeps the marks, so going back to the diff shows them again.
  After the send: `Viewed marks sent for 2 files`, or a report that
  groups the files not marked by why, with the first five names of each
  and at most five whys (3,000 refused files are one line). A refused
  mark goes back to the old one; a file not sent, or not known, waits for
  the next leave. An approve of the same commit names the marks that wait
  in its own dialog (NEX-441, doc 73), from its first frame: after the
  title `Then, once GitHub has the approval: mark 2 files Viewed.`, and
  the files, a row each, below the approve's own text. Its keys: `y send
  both · n/q/esc/enter cancel both`. Where that line, a file, the text or
  the keys do not fit, the dialog is the approve's alone. The approve goes
  first; a refused or lost approve sends no mark: they wait, and if the
  diff left meanwhile their own question comes. New commits while the
  question is open take the marks out. The report names both writes. In
  the change since my review the header says `· 1 to send` too, and `V`
  keeps its cell, blank, on a file that is not the PR's.
- Every write's dialog (a review write, a merge, a re-run, the marks' own
  question, Triage's send; NEX-441, ADR 0019):
  - `y` works only after a frame that showed all of what it sends, as it
    is now. A key that changes what `y` sends takes that back.
  - A list longer than the screen scrolls (`j`, `k`, the arrows, the wheel,
    pages). `y` is offered once each of its rows was on the screen, wrapped
    as it is now. The count of writes, the account and the age of the read
    stay above it. `k` is "keep" while a decision changed; Up scrolls then.
  - The last row says how many lines are below, or, when all below was
    read, `N lines above not read`. The border names a key that scrolls to
    them, never one that does nothing.
  - `k` and `d` act on the changed issue with the cursor. Each scroll keeps
    it on the screen: when it leaves, the nearest changed issue that is
    fully shown takes the cursor; with none, the two keys do nothing and
    are not offered. An issue taller than the screen counts as shown by the
    rows that name it and say that it changed. Both wait for a frame that
    showed the cursor there.
  - Only the end of a long text the user wrote or chose can be cut (a saved
    reply and a staged text too): a review's after up to 8 rows, fewer on a
    short screen, Triage's comment after 3. The dialog says how many more
    lines there are, and a cut text goes without the Viewed marks.
  - On a screen too small for it the title says `too small: enlarge`, and
    `y` does nothing.
  - `y` and `Y` send. `n`, `q`, Esc, Enter and Ctrl-C close. No other key
    closes it, but Triage's `d`: it drops the decision, so the question
    ends (`w` asks again for the rest).
  - One dialog at a time: a question of the app waits while the view under
    it has a dialog open or takes typed keys. What covers a view leaves its
    dialog not armed.
- The diff's links, gap steps and thread text (NEX-301). A hunk's
  `lines 82-86` is a terminal link to `blob/<head>/<path>#L82-L86`, the
  sticky head's too; not for a hunk that only removes, a new file's
  count, or a patch of patches. A thread's author and each comment's
  author link to the comment by its stored ID. Enter on a gap of 40
  hidden lines or fewer shows all of it; `e` keeps its 20. `b` shows the
  text of every thread, and again none (`b` is "all text, or folded" in
  the PR view and the issue view).
- Moved code in the diff (NEX-300, founder 2026-11-03: D7, diff v3
  mockup; `diff::moves` in core). The rule is the spike's anchor rule,
  not git's `--color-moved` (21% of its marks were false, against 8%).
  An anchor is an added line with letters or digits whose trimmed text
  occurs once among all removed lines and once among all added lines.
  The block grows up and down from it while both sides hold the same
  text, each side inside its own run of lines; a line is in one block at
  most. Its space at a line's end counts as text. A block stays when it
  has 20 letters and digits or more, one indent change in the same
  characters, is not next to its own removal (a change in place), comes
  from another hunk when its indent changed, and is not only imports.
  Blocks of the same two runs, in order and with the same indent, are
  one move when at most as many lines changed between them as the
  smaller block holds. Generated files take no part. The rows are built
  off the UI loop; the cost is linear.
  A moved line has `⇄` (ascii `>`) in the `new` tone in place of its
  sign, faint numbers, its rail in the `new` tone, and no word marks;
  with 24-bit colour and a known background its code is on a faint tint
  (13% of `new`, 8% on light; a neutral one with the colour-blind palette, whose blue
  is the added lines'), and without one it keeps its line's colour. A
  changed line is never in a block: it stays `+` or `-` with its word
  marks. Before a block's first line, on both sides, a head: `lines 6-11
  · ⇄ moved from src/session.rs 135-139 · indent +4 · 1 line changed in
  it`, and at the old place `lines 135-139 · ⇄ moved to src/lock.rs
  6-11`; in the same file `moved from lines 140-141`. The path is
  cleaned, and cut in its middle first. The head counts no line and
  marks no hunk.
  Above 20,000 changed lines nothing is checked and the header says
  `moves not checked (too large)`. When a file's lines are not here or
  GitHub cut the file list, the header says `moves partial`, last and
  only where it fits whole; each file GitHub counts and sends no lines
  for says `not checked for moves`. Git Console never says that nothing moved. A
  patch of patches has no moves. The mockup counted the line that closes
  the block (`}`) as moved and said `added` for the edit; the rule marks
  it only next to a line that is not repeated, and the edit is
  `changed`, as the issue says.
- The issues view (NEX-422, `docs/specs/issues.md`, mockup
  `67-mockups/issues.html`): the Flow row is ` S FIX REPO # TITLE UPD`.
  S in its tone: open `◦` body, done `✓` good, not planned `-` and
  duplicate `=` muted, a close reason not known `?` muted (ascii `o`,
  `+`, `-`, `=`, `?`). FIX: merged `✓` and approved `☑` good, CI failing
  `✗` alert, open `◉` pending, draft `◦` and closed `-` muted, not known
  `?` muted; the PR's number muted, `+N` faint, blank when no PR links
  the issue. The REPO column takes the widest name of the rows (#643).
  Tags end the title cell: `in v3.8.0` good, `not released`, `moved`
  and `blocked` notable, `not planned` and `duplicate` faint, `agent`
  muted; they give way, the last first, to a title under 12 cells. The
  pane is the shared one (`preview::place`): the ref line, then Fix,
  Ship, Labels, Type, Assign, Reply, Blocked, Subs as labelled facts,
  the update line, and DESCRIPTION.

## Change and motion

| Event | What the user sees |
| --- | --- |
| Escalation (CI turned red, changes requested, conflict) | alert tint on the row: 2.0 s hold, 1.0 s fade; a static mark until the row is seen |
| Update (new push, comment, new row) | accent tint: 1.5 s hold, 1.0 s fade; a static mark until seen |
| Healthy change (CI green, approved) | the glyph changes; no tint |
| More than about 8 rows change at once | no tints; a static "N updated" chip; marks stay |
| A write succeeds | ✓ with an accent tint for 150 ms, then a 600 ms fade |
| A wait the user started | nothing for 300 ms, then a static label with the elapsed time |
| Data gets old or a sync fails | the age label turns warn, then alert with the reason; no motion |
| Navigation, popups, tabs, scrolling | no animation |

- Built in `:next` and the CI board too (NEX-259, founder 2026-11-02),
  with the list's rules (`changes::of`): a new read marks and tints a
  PR new to the queue, a push, a comment, and CI turned red, changes
  requested or a conflict; on the board also a PR new to a merge queue
  and a default branch newly red (an escalation). The mark goes when
  the row is chosen; more than 8 at once give the `✦ N new` count
  instead of tints. `:next` keeps its lanes' order.
- Built in the PR view and the checks view too (NEX-409), with the
  list's rules (`changes::pr`, `changes::checks`), between two reads of
  the same PR while the view is open; the view's first read marks
  nothing. The PR view tints the fact that changed, by what it is,
  never by its row: the PR's line (a push), CI (turned red), Review
  (changes requested), Base (a new conflict, also after GitHub's
  UNKNOWN for the same head as the list, which tints every row of the
  fact; new base drift alone is none), Merge (newly blocked: an
  escalation; newly queued: an update), the Journey (a new removal from
  the merge queue that the line shows as `left the queue`, so the PR is
  open and out of the queue now: an escalation, NEX-417; a stage known
  before came or moved, also a removal the line does not show because
  the PR was queued again or merged: an update; one not known before,
  such as landed data that comes later, is none), the threads' counts, a reviewer's row (a new or changed
  review; changes requested escalate) and a conversation comment new
  to the view (also the first one). The tint fills the row
  to its column's width. Its fade starts at the first frame after the
  read. The PR view has no `✦` marks in colour: its facts say their state
  in words, and a review or comment that came while the view is open
  says `new` for the rest of the visit, as one since the last visit does
  (NEX-315). Without colour (`NO_COLOR`) and in the ascii set, where a
  tint does not show or may not, a static mark (`✦`, ascii `$`) is in the
  first cell of each fact that the tint would cover, for the rest of the
  visit (founder, 2026-12-10); no text moves for it. The checks view
  does the same: there a changed check keeps its mark after the cursor
  was on it. More than 8 changed checks have no tints, so their marks go
  as before. The checks view marks and tints
  a check by what makes runs the same check (kind, name, workflow,
  event; `checks::same`): a re-run keeps its row's tint. A check that
  failed from a known state escalates; a check the view never showed
  since it opened is an update (a new head lists its checks over time,
  and a check that leaves a read and comes back is not new); reads
  before any check was seen are none. The cursor stays on its check
  across a re-run. Its mark is `✦` in
  the cursor cell until the cursor reaches the check; more than 8 at
  once give the `✦ N new` count on the CHECKS line instead of tints.
- Built (NEX-255, part 1) in the PR list: the static mark is `✦`
  (ascii `$`, as `*` is CI running there; `●` is East Asian Ambiguous)
  in the cursor cell, until the
  row is selected; the tint and fade below; the "N updated" chip; the
  motion setting. A tint starts at the first frame that draws the row,
  so a change that arrives while the user looks elsewhere still fades
  in front of them. The selected row is tinted over its selection
  tone. A change counts only between two reads of stored data (never on
  a first load, never from a fact not read before); a healthy change
  changes only the glyph. A new conflict compares with the last known
  answer for the same head (NEX-412): GitHub answers `mergeable:
  UNKNOWN` while it checks a moved base, so MERGEABLE, UNKNOWN,
  CONFLICTING escalates at the conflict. A new head starts fresh: a
  push changes the answer. Own code in `fx.rs`, not tachyonfx (evaluated at
  the founder's request, 2026-11-01): a tint is a pure function of the time since
  the change, so a late frame, a scrolled row and the test clock agree,
  and the view knows the selection and where a row moved; the planned
  effects are all colour over time on known cells.
- Built in the PR list (NEX-268): a comment count (CMT) that a sync moved
  has `⇡` or `⇣` after it (ascii `^` `v`), in the accent, until the user
  chose the row with the arrow on screen; the next key takes it. Not the
  mockup's `↑` and `↓`, which are East Asian Ambiguous. Core compares two
  stored reads of the section by the PR's ID (`changes::comments`): a
  first load, another section, a row new to the list, the scope, the
  filter and another account move no count, and a count that one read does
  not know has no arrow (`changes::count`). Its cell has the update tint,
  which starts at the first frame that draws it; a row's own tint covers
  it, and more than 8 counts at once have none. Reduced motion holds the
  tint and drops it; with `"none"`, or without the colours, the arrow
  alone stays. The column keeps a cell for the arrow, so no column moves;
  a count that needs that cell keeps its digits and shows no arrow. A list
  too narrow for CMT shows none. An arrow does not hold the rows' order:
  only the marks do. No other list shows comments, failed checks, open
  threads or reactions as a count of a row. The PR view and the preview
  show such counts in words, and have no marks (NEX-409).
- A fade has 8 eased steps and draws about 8 frames. A frame timer runs
  only while an effect runs. The last step is the row's normal style.
- Rows do not re-sort under the user while marks are pending (built,
  NEX-255): after a sync, rows already shown keep their place. A row new
  to the list goes above the first of them that the list's order puts
  after it (#761), so the pages of one sync stay in that order, below
  each other. The list's own order returns at a sync
  once every mark is seen, or at the user's own sort, filter, drafts
  switch or section.
- A first load lasts until the view's first whole sync (NEX-278): the
  pages of a section's first sync, and `:next` before each of its
  searches synced once, mark nothing and keep the list's own order. The
  board marks its PRs and merge queue once the author search synced,
  and its branches once every repo had a landed sync: a repo read for
  the first time is not newly red.
- Effects run only with 24-bit colour and the terminal's own colours
  (OSC 10 and 11). Without them only the marks show: a tint needs both
  colours as RGB and is never guessed.
- Built (NEX-255, part 3): a write or a copy that went through tints
  its `✓` message in the accent for 150 ms, then fades in 600 ms. A
  view's first read, the PR view's description and detail, and the
  preview of the selected row show nothing for 300 ms, then
  `Reading the checks⋯` (`:next`, the CI board and the overlap map too,
  NEX-259), and from 1 s on the whole seconds so far
  (`⋯ 2s`). The empty row is there from the first frame, so nothing
  moves when the words appear. The clock starts at the first frame
  that draws the wait; in the preview each row the cursor reaches
  starts its own, so `j` held down shows no label. A frame comes when
  the label next changes, and none after the data came.
- Reduced motion: the tint stays for 2.5 s (or as long as its full
  effect, if that is shorter) with no fade; marks stay. The wait label
  is static text and shows in every motion setting.
- No looping animation while the data is healthy. No blink, no shake.
- Effects come through one module, `crates/tui/src/fx.rs` (NEX-255).
