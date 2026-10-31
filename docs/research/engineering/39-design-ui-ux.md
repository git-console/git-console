# 39. Design, UI and UX refresh (2026-10-31)

Research for NEX-251. It covers what other tools do with layout, colour,
type, motion, key hints, filters, live data and diffs. It records evidence
only. The founder makes the decisions on NEX-251. Claims marked
**unverified** come from secondary sources or from code that was only read.

## 1. What is wrong today

- Every title and key hint is bold (`Theme::title`, `Theme::key`). Bold
  text and bright white together read as "heavy". This is the "strong
  font" the founder reports. A TUI cannot choose a font; it can choose
  weight and tone.
- Colour is the 16 ANSI colours only. There is no muted grey for labels,
  no surface tone and no selection tone. Hierarchy has to come from bold
  and `DIM`, and `DIM` looks different in each terminal (Codex
  `style.rs` says the same).
- The header is one row. It shows priority keys, then a "+13" count for
  the rest. The count tells the user nothing.
- Each row has the same weight. Repo, number, author and age compete
  with the title.

## 2. k9s, kdash, ku

Source: k9s at `e30d604` (2026-10-31), kdash and ku `main`.

- **k9s header**: 7 rows. Left: a context table (context, cluster, user,
  versions, CPU and MEM with ↑/↓). Middle: hints in a grid of 6 rows and
  as many columns as needed (`internal/ui/menu.go`). Right: logo. There
  is no "+N": tview cuts the last column with `…` and drops the rest. At
  80 columns almost no hints show (k9s #2556). Collapse is manual only
  (`headless`, `logoless`, `crumbsless`, Ctrl-e).
- **k9s hint order**: alphabetical by description, not by importance
  (`internal/model/menu_hint.go`).
- **k9s colour**: skins in YAML; 43 skins ship. Every name becomes
  truecolor RGB, so k9s ignores the terminal's palette (#1234). Light
  terminals are a common complaint (#1290, #3164). No in-app picker, no
  light/dark switch.
- **k9s change marks**: a row's whole foreground shows its last event:
  added, modified, error, deleted, pending. The mark lasts one refresh
  (2 s), no blink, no fade (`internal/model1/table_data.go`). A changed
  cell gets `↑`, `↓` or `Δ`; time columns are skipped
  (`internal/ui/deltas.go`). First load paints every row "added", a bug
  users notice.
- **k9s other**: table title ` pods(ns)[count] </filter>`; crumbs as
  chips; a flash line that clears after 6 s; emoji in prompts, which
  users dislike (#1860, #2648).
- **ku**: a one-row header of chips (context, namespace, resource,
  filter, item count). A filter chip is in the warn colour "so a
  narrowed list never looks like the whole set". Chips that do not fit
  are skipped, not cut. One footer row of hints joined by `·`, cut whole.
  Default theme uses the terminal's ANSI colours with light/dark
  detection; 37 more themes with a live preview picker (Ctrl+K).
- **kdash** (ratatui): one accent title bar with all hints right-aligned,
  then tabs. Five truecolor themes, cycled with `t`. It paints its own
  background, so a transparent terminal loses its look.

## 3. PR and git TUIs

- **gh-dash** (closest competitor): section tabs with counts, a table
  with 3-cell state, review and CI icon columns, a preview pane (`p`)
  with five tabs. Complaints: needs a Nerd Font, no cache so search is
  slow, icons have no legend (#44, open since 2021), logo too large.
- **drydock**: one table, chosen columns, fleet counts in the header,
  clean rows dimmed, every unknown shown as `?` "so they aren't mistaken
  for in sync", a `?` legend for every mark.
- **cooldeck**: one-line header ("● connected · 12 apps · refreshed just
  now"), three panes at 150+ columns, one at narrow widths. Status is
  glyph plus word. Worst rows first. A failed refresh keeps the last good
  data behind a STALE banner with its age. Palette (`:`/Ctrl+K) says why
  a command is disabled.
- **late-sh** `DESIGN_GUIDE.md`: text roles (emphasis, accent, body,
  metadata, quiet) with measured contrast; `…` only while text is cut;
  hint lines drop whole actions and always keep exit and help.
- **gitpane**: branch dimmed on `main`, "so only deviations stand out".
- **lazygit, gitui**: fixed panel sets, hidden modes, keys that act while
  the user thinks they type (lazygit #1712, #2659, #4627). gitui's
  always-visible footer is the part users praise.
- **abtop** (architecture only): data tick 2 s, input poll 500 ms, skip a
  tick while keys arrive; incremental reads from a byte offset.
- **Review tools**: tuicr and lumen mark files or hunks reviewed; critique
  hides lock files; octo.nvim `]u` goes to the next unviewed file.
  Graphite's inbox groups by reason: needs your review, returned to you,
  approved, merging.

Common to the tools users call clear: dim the normal case and colour only
the exception; narrow fixed status columns; title takes the rest; unknown
is explicit; glyph plus word where room allows; a legend for every glyph.

## 4. Agent TUIs

- **Codex CLI** (ratatui), `codex-rs/tui/styles.md` and `style.rs`:
  default foreground for most text; one accent; green and red for success
  and error only; avoid ANSI blue, yellow, black and white as text.
  Secondary text is `blend(fg, bg, 0.6)` from the terminal's own colours
  (OSC 10/11 probe, 250 ms limit), "a measured foreground instead of
  terminal-dependent dimming". A muted amber for warnings. All motion in
  one module with `Animated` and `Reduced` modes; reads the OS
  reduce-motion setting. `/theme` previews live, Esc restores.
- **Claude Code**: themes `auto`, dark, light, daltonized, ANSI-only;
  `prefersReducedMotion`.
- **opencode**: `system` theme builds greys from the terminal background
  and uses ANSI 0–15; tokens `text`, `textMuted`, `accent`, `error`.
- **Crush**: one helper sizes and cuts hints; spinners from one clock, so
  snapshot tests stay stable.
- Shared pattern: terminal defaults, one accent, secondary text for
  ambient facts, colour only for state, motion only while a task the
  user started runs.

## 5. Key hints, palette, filters

- **Fit, never cut**: Codex keeps ranked whole hint lines and shows the
  first that fits (`footer_hint.rs`). Zellij has a long and a short label
  per hint and tries long, then short, then fills with a "more" marker.
  lazygit shows a binding only if it is flagged for the bar; mode keys go
  first in colour.
- **Three layers work best**: a short bar of 3–6 keys that matter now; a
  `?` overlay of every key, filtered as you type; a fuzzy palette over
  every action that shows each action's key, so it teaches the keys
  (Zed, Amp, helix `space ?`).
- **Filters**: fzf shows matches over total and highlights matched
  characters; k9s puts the filter and count in the table title; lazygit
  "5 of 20"; Linear shows each filter as an editable formula chip.
  An empty result names the filter and the key that clears it.

## 6. Live data

- k9s: one-refresh row colour and cell `Δ`/`↑`/`↓`. htop
  `--highlight-changes` (5 s). `watch -d`.
- lazygit and Codex: a spinner only during an action, after a short
  delay. Background refresh has no motion.
- This matches the founder's rule (`founder-notes.md`): "Reserve motion
  for escalation; healthy live state must be static."

## 7. ratatui ecosystem

- **tachyonfx** 0.25.2 (MIT, ratatui 0.30, crossterm 0.29): effects run
  after render on the `Buffer` (`fade_from`, `hsl_shift`, `sweep_in`,
  `dissolve`, …). No clock of its own: the app passes elapsed time each
  frame, so a frame timer runs only while `EffectManager::is_running()`.
  Measured in release on an M3 Pro: about 2 µs per 200-cell row, 97 µs
  for a full 200x50 screen. Mid-fade colours use a fixed RGB table:
  `Reset` becomes black, so a fade on a light terminal flashes dark
  unless we pass the real background. New crates: bon, bon-macros,
  prettyplease, micromath, a second compact_str. A single "flash then
  fade" is about 50 lines of our own code.
- **ratcn** 0.0.6 (MIT): shadcn-style copy-in components and themes with
  semantic roles; `Theme::adaptive(bg, fg, palette16)` builds a theme
  from the terminal's colours. Too young to depend on; the role names
  and the adaptive idea are worth copying.
- **ratzilla** 0.3.1: ratatui in the browser through WASM. A web demo
  needs a render crate without core, cache and crossterm, plus fixture
  data: several days and a second build target (**unverified** effort).
  VHS GIFs first.
- **Palettes**: catppuccin, ratatui-themes, opaline are only hex tables
  (opaline also pulls `toml 0.8`). Copy values with credit (MIT); no
  crate needed.
- **Light/dark**: mode 2031 (`CSI ? 2031 h`) pushes theme changes in
  Ghostty, kitty, VTE, tmux, Zellij; not WezTerm or Windows Terminal.
  ngt must not send `CSI ? 996 n` (crossterm drops keys after an unknown
  answer; `crates/tui/AGENTS.md`).

## 8. Diffs

- **delta**: tints with syntax colour on top (`#3f0001`/`#901011` minus,
  `#002800`/`#006000` plus on dark); file and hunk decorations; `n`/`N`
  between files and hunks; OSC 8 links. Users like the GitHub-like look
  and dislike "a kaleidoscope" when it is too busy.
- **hunk**: a `▌` rail per row in the line's colour; the selected hunk's
  rail is full colour, others blended 35% to the panel; cursor lifts
  luminance, not hue. Sidebar status letters `A M D R`. `z` shows full
  context for one hunk.
- **difftastic, jj**: real line numbers instead of `@@`; dim context
  numbers; `hunk 2/3` counters.
- **GitHub Files changed**: viewed files collapse; a progress bar counts
  viewed files; a file changed after viewing loses its mark.
- **diffnav, critique**: file tree with +/− and status letters; fuzzy
  file jump (`t`, `p`).
- ngt already: dim context numbers, coloured changed numbers, word pairs
  only for alike lines, sticky file header, folds. `{` `}` next/previous
  file exists in the diff but is missing from `docs/specs/keys.md`.

## 9. Vanilla terminals (round 2)

Most users keep the default profile. Terminal.app "Basic" and iTerm2
follow the system appearance, so the default is often **light**.

| Terminal | fg / bg | Light by default |
|---|---|---|
| Terminal.app Basic | `#000000`/`#ffffff`; dark `#ffffff`/`#1e1e1e` | follows system |
| iTerm2 | `#101010`/`#fafafa`; dark `#dcdcdc`/`#15191f` | follows system |
| Ghostty | `#ffffff`/`#282c34` | no |
| Windows Terminal (Campbell) | `#cccccc`/`#0c0c0c` | no |
| VS Code (Dark/Light 2026) | `#cccccc`/`#191a1b`; `#3b3b3b`/`#fafafd` | follows OS |

Sources: Terminal.app 2.15 on macOS 26.5 (read on this Mac); iTerm2
`plists/DefaultBookmark.plist`; Ghostty `src/config/Config.zig`; Windows
Terminal `defaults.json`; VS Code `terminalColorRegistry.ts`.

- No ANSI hue reaches 4.5:1 on every default. Yellow, cyan and green
  fail on light defaults (iTerm2 light yellow 1.8:1); blue fails on dark
  ones (iTerm2 dark 2.3:1, Campbell 2.4:1).
- Bold brightens ANSI 0–7 by default in iTerm2, VS Code, WezTerm and
  Windows Terminal. Never combine bold with an ANSI colour.
- Terminal.app has 24-bit colour from macOS 26; 256 colours before.
  Windows Terminal has 24-bit colour but does not set `COLORTERM`.
- Codex derives tones with a contrast floor: muted starts at
  `blend(fg, bg, 0.62)` and moves toward fg until it reaches 4.5:1; every
  hue moves toward fg until 4.5:1. With 256 colours it picks the nearest
  index 16–255 that still passes. With 16 colours or no answer it uses
  `DIM` and plain ANSI, and shows yellow only on a known dark background.
- ngt asks OSC 11 only when `COLORTERM` says truecolor (doc 31). The
  new tiers need the answer with 256 colours too, and the RGB value must
  be kept (today `terminal.rs` keeps only dark or light).

## 10. Change fades (round 2)

- References: 37signals Yellow Fade (1–2 s), AG Grid cell flash (0.5 s
  hold, 1 s fade), htop `-H` (5 s static), k9s (one refresh, static).
  Every reference tints the background, not the text.
- WCAG: a colour fade is not "motion" (2.3.3 excludes colour changes);
  under 3 flashes per second (2.3.1). Apple: with reduce motion, keep a
  status change as a highlight or colour shift; do not remove it.
- A subtle tint is only 4 to 8 just-noticeable steps from the background
  (CIE76 ΔE 9–15 for ngt's diff tints). 8 quantised steps over 1 s need
  about 8 frames, not 60. Estimated cost: about 6 KB per frame for 10
  rows of 200 cells.
- With 256 colours, the first cube step from a dark background is too
  large: show a static tint, then remove it. Without a known background
  RGB, no fade.
- The last step draws `Color::Reset`, so the row ends on the terminal's
  own colour exactly. tachyonfx maps `Reset` to black mid-fade.
- Keep time from an absolute `Instant` per row (Codex, Textual), not
  from fixed frame deltas (harmonica).
- Many changes: no stagger; one batch on one clock; above a cap (about 8
  rows) no tints, a static "N updated" chip instead. Keep the user's
  place: rows do not re-sort under the user while marks are pending.

Proposed spec (mockup round 2):

| Class | Example | Tint | Hold | Fade |
|---|---|---|---|---|
| Escalation | CI turned red, changes requested, conflict | alert | 2.0 s | 1.0 s |
| Update | new push, new comment, new row | accent | 1.5 s | 1.0 s |
| Healthy | CI turned green, approved | none: the glyph changes | — | — |

A static mark stays on the row until the user selects or opens it.
Reduced motion: the same tint for 2.5 s, then off.

## 11. Diff reviewers (round 2)

- Each extra file lowers the odds that a file gets a comment by about
  8.7%; a defect in the last file has 64% lower odds of being found than
  in the first (arXiv 2609.22610; "First come first served", Fregnan et
  al.). Alphabetical order is not neutral.
- 44.6% of reviewers leave path order: largest diff first 20.6%, tests
  first in 29% of PRs with tests (arXiv 2506.10654).
- Agent PRs get less review: 50.2% had no review comments, against
  37.9% for human PRs (arXiv 2607.07980, one sample).
- Gerrit and Reviewable keep reviewed marks private and per revision;
  Bitbucket and GitLab clear a mark when the file changes; a rename must
  not lose the mark (BCLOUD-23186).
- GitHub hides `linguist-generated` files; users ask for collapsed
  generated files and lockfiles (t3code discussion 14082).
- Moved code and whitespace noise are open requests on GitLab and
  Bitbucket (gitlab#517156).

Ranked ideas with no host write: local seen marks per hunk, "next
unseen", order modes (path, largest, tests last), folded generated
files, resume where I stopped, seen progress in the header, an overview
rail, moved blocks, a saved whitespace toggle, rule-based risk tags,
stepping through commits.

## 12. Palette and preview (round 2)

- Palette: one widget with modes is the main pattern (GitHub Ctrl+K
  with `>` `#` `@`; Amp replaced its slash menu with a palette;
  Superhuman's palette teaches shortcuts). k9s and lazygit have no
  palette. cooldeck and KBorg show why an action is disabled.
- Proposal: `:` with empty input lists this view's actions (from the key
  registry, so palette, `?` and hints agree), views, recent PRs and
  history. A known verb and a space switch to today's grammar. `#123`
  goes to a PR in the cache; `@repo` to a repo. Ranking: exact, prefix,
  fuzzy; recency only breaks ties (Raycast).
- Preview: gh-dash opens it by default at 45% width and moves it to the
  bottom when narrow; lazygit scrolls its main panel with Shift+J/K
  while focus stays on the list and cancels stale loads. Hold-to-peek
  needs key-release events (kitty protocol only).
- Proposal: `p` toggles; auto from 120 columns and 30 rows; right side
  only; the list keeps at least 80 columns. Cache reads only; the latest
  selection wins; first lines from the row data already in memory.

## 13. Motion and effects (round 3)

- Design systems agree: keyboard-driven navigation gets no animation.
  Atlassian: anything "triggered dozens of times a day" stays under
  150 ms, exits faster than entrances, reduced motion means instant.
  Carbon productive motion: 70–240 ms; "if users frequently notice a
  motion, remove it or reduce it". Kowalski (Linear): never animate
  keyboard-initiated actions. Raycast has no open animation on purpose.
- Looping idle motion costs real resources: a Codex issue measured
  10.7 KB/s of terminal writes, terminal CPU at 60–85% and package
  power from about 0.9 W to 4 W for the shimmer (openai/codex#11877);
  Codex added `tui.animations=false`. Claude Code users asked to turn
  off the shimmer (anthropics/claude-code#6038).
- Glim (a tachyonfx app) fades popups in over 320 ms plus a delayed
  title: too slow for a keyboard tool. It also plays a 1 s effect on
  every table refresh: motion in healthy state.
- Loading: show nothing for 300 ms, then a static label with elapsed
  time; keep it at least 300–500 ms so it does not flash.
- Escalation without motion: Claude Code is reported to turn its
  spinner amber, then red, when a wait stalls (**unverified**).
- Reduced motion has no terminal standard. Textual uses
  `TEXTUAL_ANIMATIONS=none|basic|full`.

Ranked for ngt: row change tints; stall escalation by colour; delayed
loading; write confirmation (✓ tint, 150 ms, then a 600 ms fade); count
change tint; popups and views at 0 ms with a static dimmed background;
one escalation badge pulse (600 ms, at most 2 cycles, then static);
calm visualizations (throughput sparkline, PR timeline, CI duration
bars, review mini-bar, activity heatmap); lanes by what the user must
do. Never: animated navigation, looping idle motion, shake or blink,
effects that hide data (dissolve, glitch), zero-filled unknown buckets.

## 14. tachyonfx check (round 3, spike in a worktree)

- 0.25.2, MIT, ratatui org, one main maintainer; five breaking minors
  from 0.20 to 0.25 (Oct 2025 to Feb 2026), none in the 8 months since.
  Targets `ratatui-core` 0.1.2, as ngt. No MSRV issue (`bon` needs
  1.88).
- New crates: bon, bon-macros (proc-macro), prettyplease, micromath, a
  second compact_str (0.10). All MIT or Apache-2.0. `cargo deny check`
  passes with one duplicate warning.
- Release binary +152,288 bytes (+0.72%); release wall time unchanged
  (the new crates build in parallel with ngt-core).
- Per frame: a background fade over 8 rows x 200 cells takes about
  10 µs with our own `effect_fn`; `fade_from` in its default HSL space
  takes 84–119 µs and turns greys purple mid-fade.
- Faults for our use: `Color::Reset` becomes white (fg) and black (bg)
  in its colour cache, so the last frame and every mid-fade frame are
  wrong on a light terminal; named ANSI colours map to fixed xterm RGB;
  no colour reduction for 256 colours. Random effects seed from the
  clock unless given a seed.
- Fit: effects render in the draw closure inside `draw_synced`;
  `dynamic_area` follows a row that moves; `add_unique_effect` replaces
  an effect per key; time comes only from the `Duration` passed in.
- Verdict: adopt behind one `fx` module, with our own background fade
  (`effect_fn`, RGB space, the probed terminal background, ends on
  `Reset`). Effects only with 24-bit colour, never with `NO_COLOR`.

## 15. Themes (round 3)

All four palettes are MIT (Primer primitives © GitHub; kanagawa.nvim ©
Tommaso Laurenzi; Everforest © sainnhe; Catppuccin © Catppuccin). Keep
each notice in a third-party notices file and in the theme source.
"GitHub" is a trademark: naming the theme "primer" avoids the question
(**not legal advice**).

- Primer v11 dimmed values differ from older ports: bg `#212830`, fg
  `#d1d7e0` (old ports: `#22272e`, `#adbac7`).
- Upstream pairs: kanagawa.nvim defaults to wave (dark) and lotus
  (light); dragon is the matte dark. Catppuccin: mocha and latte.
  Everforest: dark and light, each in hard, medium and soft.
- Contrast with upstream values (targets: muted 4.5, faint 3):
  everything passes in GitHub dark, GitHub light and Catppuccin mocha.
  GitHub dimmed faint is 2.81. Kanagawa samuraiRed is 4.04 (use
  waveRed `#e46876`). Kanagawa lotus muted is 4.26 and warn 2.16.
  Everforest light fails most roles (muted 3.08, ok 2.69, warn 2.12):
  low contrast is its design. Catppuccin latte needs subtext1, overlay2
  and darker ok and warn.
- Muted text on the selection row stays under 4.5 in every light theme:
  draw muted text in fg on the selected row when needed.
- Users want: one name for a dark and light pair that follows the
  terminal (Ghostty `light:X,dark:Y`, Zed `mode: system`, Helix,
  yazi), a live preview picker, a "terminal background" option (an app
  background that differs from the terminal's shows a frame in the
  padding), and single-role overrides in config.

The full role tables (bg, fg, muted, faint, rule, surface, selection,
accent, ok, bad, warn, run, new, diff tints, syntax) with sources and
contrast are on NEX-256.

## 16. The agent era (round 3)

- Volume: more than 40% of merged PRs began as an agent draft in the
  year to September 2026 (**secondary**). LinearB (8.1M PRs): agentic
  PRs wait 17.6 h for pickup at P75 against 3.4 h unassisted, are about
  twice the size, and merge within 30 days 32.7% of the time against
  84.4%.
- Force pushes: 37.1% of before/after pairs mix the PR's change with
  base updates (Sun et al., ASE 2026). GitHub's "since last review"
  breaks after a rewrite; ngt's interdiff (NEX-247) does not.
- Human gates: Actions do not run on Copilot pushes until a person
  approves the run; Copilot approvals can count toward required
  approvals (preview, September 2026); an approval is dismissed on new
  commits.
- Duplicates: one `transformers` issue drew 39 near-identical PRs.
  Maintainers close external PRs by policy (tldraw, Ghostty vouch).
- Products: GitHub's 2026 PR dashboard groups review requests, PRs to
  fix, and PRs ready to merge; Graphite's inbox sections; Linear agent
  sessions (working, awaiting input, error, done); Copilot commits carry
  an `Agent-Logs-Url` trailer.
- Gaps ngt can own: one view across repos and agent vendors from host
  facts; a correct interdiff after a force push; duplicate and overlap
  clusters; conflict risk between open PRs; every human gate in one
  list; inert, offline, keyboard-first triage; provenance from host
  facts only.

Ranked features: "waiting on you" gates (workflow approval, ready for
review, re-review, approval dismissed); "changed since you looked" on
every row; provenance (author kind, co-author trailer, agent log link);
bot-only approval warning; duplicate clusters by linked issue; ageing
columns; stale PRs with a bulk close (a write); a merge-state board;
main-green and flake evidence; folded bot noise; batch triage; agent
session state (Agent tasks API: preview, paid plans only).

## 17. Moved code, commit steps, seen marks: fit in ngt (round 3)

- Moved code: a pure pass in core at the end of `DiffRows::with_rows`
  (blocking pool), over every file's added and removed lines, as git's
  `--color-moved=blocks` (20 alphanumeric characters). A field on
  `LineRow`, not a new line kind. Bounded by a per-line candidate cap
  and a deadline. If a patch is missing or the list is cut, say "moved
  detection partial". Effort M.
- Commit steps: commit lists are stored (`pr_commit_lists`, 250 max);
  `commit_files` already calls REST `commits/{oid}` but drops the
  patch. Keeping it needs a schema step (patches keyed by repo and oid)
  or an in-memory cache; one request per 300 files per commit. Merge
  commits from the base need a label. Effort L.
- Seen marks: local only, one state file per account (the cache is
  rebuilt on purpose). Key: PR, commit and a hunk fingerprint without
  line numbers. A glyph that differs from GitHub's Viewed ✓. Effort S–M.

## Sources

k9s https://github.com/derailed/k9s · kdash https://github.com/kdash-rs/kdash ·
ku https://github.com/bjarneo/ku · gh-dash https://github.com/dlvhdr/gh-dash ·
drydock https://github.com/yetidevworks/drydock ·
cooldeck https://github.com/Resetnak/cooldeck ·
late-sh https://github.com/mpiorowski/late-sh/blob/main/DESIGN_GUIDE.md ·
gitpane https://github.com/affromero/gitpane · abtop https://github.com/graykode/abtop ·
lazygit #1712 #2659 #4627 https://github.com/jesseduffield/lazygit ·
Codex https://github.com/openai/codex/blob/main/codex-rs/tui/styles.md ·
Claude Code https://code.claude.com/docs/en/settings-reference ·
opencode https://opencode.ai/docs/themes/ · Crush https://github.com/charmbracelet/crush ·
Zellij `default-plugins/bars/src/status_bar/second_line.rs` ·
tachyonfx https://github.com/ratatui/tachyonfx · ratcn https://github.com/kristoferlund/ratcn ·
ratzilla https://github.com/ratatui/ratzilla ·
mode 2031 https://contour-terminal.org/vt-extensions/color-palette-update-notifications/ ·
delta https://github.com/dandavison/delta · hunk https://hunk.dev/docs/ ·
difftastic https://github.com/Wilfred/difftastic · diffnav https://github.com/dlvhdr/diffnav ·
GitHub Files changed https://github.blog/changelog/2026-01-22-improved-pull-request-files-changed-page-on-by-default/
