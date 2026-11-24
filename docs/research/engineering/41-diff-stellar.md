# The diff view: what makes it stellar (NEX-258 follow-up, 2026-11-03)

This is research and design only. The code facts are from `origin/main` at
`fae2ffb5`. Paths are relative to the repo. It builds on doc 30 (layout,
split, wrap, threads, context) and doc 39 §8 (look). It does not repeat
them. The section "New since doc 30 and 39" lists the new evidence.

## 1. Gap audit against the NEX-258 scope

| Scope item | State | Evidence |
|---|---|---|
| A rail marks the current hunk; other hunks dim | **Missing** | The view has no cursor and no "current hunk". It scrolls a top row only (`run`, `diff.rs:4511`). The gutter cell holds only the hidden-character or thread mark (`gutter`, `diff.rs:4096`). What is built is the *overview* rail in the last column (`rail`, `diff.rs:4050`), which is a different thing. The round 2 mockup drew a `▌` per line in the line's tone (`round2.html:184`). |
| Hunk heads: ranges, function context, `hunk 2/5`, never `@@` | **Built, with differences** | `hunk_head`, `diff.rs:2776-2850`. A head that does not parse still shows raw (`diff.rs:2791`). The section is GitHub's one line (`impl Session {`), not the mockup's `impl Session › fn refresh` breadcrumb (`diff-v2.html`, `diffRows`). GitHub sends one line only, so the breadcrumb needs a parse ngt does not have. The round 2 mockup drew the head as a rule (`── lines 81–86 … ──`); built is faint text. |
| File tree: status letters in colour, +/− counts, thread and viewed marks | **Built** | Files pane from 140 columns (`FILES_PANE`, `diff.rs:382`; `render`, `diff.rs:4928`), status tone `diff.rs:553`, `V` mark `diff.rs:3724`, legend `diff.rs:3608`. **Differs from mockup:** the mockup caption says "Enter in the pane jumps". The built pane never takes keys (`self.tree` and `hide_files` are only toggled, `diff.rs:4526-4537`). Below 100 columns, `t` puts the tree in place of the diff, and `j`/`k` then scroll the hidden diff. |
| Sticky header with viewed progress | **Built** | `· 2/7 viewed` (`diff.rs:2539-2552`); seen summary at the right edge (`diff.rs:2602-2613`); in the pane head when the pane shows (`diff.rs:3567`). |
| Sticky function context inside a long hunk | **Missing** | Only the file header sticks (`render_rows`, `diff.rs:3526-3531`). After a hunk head scrolls off, nothing says which hunk or function you are in. |
| Moved-line tint (research) | **Missing** | No code. Mockup F1 only. |
| Per-hunk full context | **Partly** | `e` adds 20 lines to the first gap on screen (`MORE_LINES`, `diff.rs:369`; `more_here`, `diff.rs:2077`). `E` shows the whole *file* (`diff.rs:2106`). Nothing opens one hunk's whole gap or its function. |
| OSC 8 links from stored IDs | **Missing in the diff** | The mechanism exists (`terminal::link`, `terminal.rs:692`; `ctx.link` in 5 views such as `pr_detail.rs:2595`). `diff.rs` never calls it. `web::Page` has no blob or line page (`web.rs:19`). |
| `{` `}` in keys.md | **Built** | `docs/specs/keys.md:140`. |
| Mockup F4 "resume where you stopped" | **Missing** | A diff opens at the top unless a thread asked for a line (`go_to_goal`, `diff.rs:905`). |

Also found:

- **No search in the diff.** The keymap has no `/` (`KEYS`, `diff.rs:74-327`). `f` filters file *names* only.
- **No Viewed write.** ngt reads GitHub's Viewed marks (`crates/github/src/viewed.rs`), but no `WriteKind` sets them. To mark a file Viewed, the user goes to the browser.
- **Actions act on "the first thing on screen".** Enter, `a` and `e` take the chosen thread, else the first thread or gap on screen (`enter`, `diff.rs:1946`; `thread_here`, `diff.rs:1991`; `on_screen`, `diff.rs:1922`). With two threads on screen, the user cannot tell which one acts.
- **Seen is "was on screen", not "was read".** Holding Space pages through the PR and marks every hunk seen (`note_seen`, `diff.rs:1733`). The spec says this (design.md "seen marks"). It is a trust risk, not a bug.

## 2. New since doc 30 and 39

Each tool gives one line: the idea for ngt, and the complaint.

| Tool | Idea for ngt | Complaint or praise |
|---|---|---|
| delta | `navigate` puts a label on each file and hunk head, and less's `n`/`N` search for it ([docs](https://dandavison.github.io/delta/navigation-keybindings-for-large-diffs.html)). `hyperlinks` links paths and line numbers (OSC 8). It has no move detection of its own: it styles git's `--color-moved`, and `zebra-dark` gives moved lines a faint background ([docs](https://dandavison.github.io/delta/color-moved-support.html)). | Syntax colour breaks in multi-line strings, because delta sees only the hunk ([#117](https://github.com/dandavison/delta/issues/117)). ngt colours from the whole blob (NEX-72), so it does not have this problem. |
| difftastic | Above 1 MB per file or 3 M graph nodes, it falls back to a line diff and says so ([README](https://github.com/Wilfred/difftastic)). | No function name in the hunk head ([#304](https://github.com/Wilfred/difftastic/issues/304)). Small changes are hard to find in large diffs ([#541](https://github.com/Wilfred/difftastic/issues/541)). |
| diffnav | A tree beside the diff. `Tab` moves focus between the panes, `t` jumps to a file by fuzzy name, and ascii icon sets need no Nerd Font ([README](https://github.com/dlvhdr/diffnav)). | A top-voted issue asks for `/` search inside the diff (#111). |
| hunk | Its `}`/`{` go to the next *annotated* hunk, and `scroll_off = 5` keeps context around the cursor ([config](https://hunk.dev/docs/reference/config/)). | No user feedback found. |
| critique | Hides lock files, and hides files with more than 6,000 changed lines "for performance" ([README](https://github.com/remorses/critique)). | Scrolling was slow at +831 −169 ([#2](https://github.com/remorses/critique/issues/2)). |
| tuicr | `r` marks a file reviewed and `R` a hunk. The marks persist. | After a mark, the cursor should go to the next unreviewed item ([#575](https://github.com/agavra/tuicr/issues/575)). A wrong highlight came from hunk-only parsing; the fix colours from the full files ([#547](https://github.com/agavra/tuicr/issues/547)). |
| lumen | `space` marks a file Viewed **and writes it to GitHub**; viewed state is kept per commit in stacked mode ([README](https://github.com/jnsahaj/lumen)). | Users ask for "a chunk overview": `{` `}` show one chunk, not several at once ([#129](https://github.com/jnsahaj/lumen/issues/129)). |
| lazygit, tig, gitui | `{` `}` (lazygit) and `[` `]` (tig) change the context size live. | gitui has had no word diff since 2020 ([#358](https://github.com/gitui-org/gitui/issues/358)). ngt has one. |
| kizu | It pins the hunk header when the header scrolls away ([source](https://docs.rs/crate/kizu/latest/source/src/ui/diff_view.rs)). | No tool found shows `hunk 2/5`, so ngt's head is unusual. |
| GitHub, new Files changed (default since 2026-01-22) | Inline comments fold by default and `i` shows them. A comment panel has its own search. A Viewed file folds, and "changed since last view" clears the mark ([changelog](https://github.blog/changelog/2026-01-22-improved-pull-request-files-changed-page-on-by-default/)). | Opening the page or marking Viewed takes 5–60 s on 70–100 files ([HN](https://news.ycombinator.com/item?id=43961329)). Virtualization breaks the browser's find. The whitespace choice is not saved (#163932, 32 votes); ngt saves it. Re-review after a force push is weak: 308 votes, no answer from GitHub ([#3478](https://github.com/orgs/community/discussions/3478)). |
| Graphite | Each push is a version. After you review, a banner offers "hide reviewed changes": your last reviewed version against the latest ([docs](https://graphite.com/docs/pull-request-versions)). Pure moves show in their own colour. | Praised as about 10x faster than GitHub on the same large PR ([blog](https://davidgomes.com/phabricator-code-review/)). |
| Reviewable | Each file has its own diff range. "Show Diffs to Review" moves every file to the part you have not read ([docs](https://docs.reviewable.io/files)). | Users praise how it handles rebases. |
| Gerrit | `M`: mark reviewed and go to the next unreviewed file. `X`: all context on or off. `h`: hide threads. `n`/`p` chunk, `N`/`P` thread ([shortcuts](https://gerrit.googlesource.com/gerrit/+/60ad2267976af1d7752498fb2e21923bdec93b56/polygerrit-ui/app/services/shortcuts/shortcuts-config.ts)). Syntax colour turns off above 20k lines or 500 KB. | Users find it good for reviewers and hard for authors. |
| Phabricator | Finds moved and copied code, in a light colour for a pure move and a dark one for a move with edits. It skips detection on huge diffs: one 2.5 M-line JSON diff took 20 s and 2.5 GB ([D19748](https://secure.phabricator.com/D19748?id=47177)). Old comments come with you to the new version as faded "ghosts" that link to where they first were. | Ghost comments make new diffs harder to read ([T7660](https://secure.phabricator.com/T7660)). |
| VS Code PR extension | Viewed checkboxes sync with GitHub, folders too. "Changes since last review" button. Move detection in the diff editor (`showMoves`). | Viewed is fragile. Marking a file on an old commit marked every version of it ([#8313](https://github.com/microsoft/vscode-pull-request-github/issues/8313)). ngt's rule "no Viewed in commit steps" avoids this. |
| JetBrains | Comment counts in the file list. `F7` moves between changes. | Users "keep GitHub open just to mark files viewed" ([forum](https://intellij-support.jetbrains.com/hc/zh-cn/community/posts/360010268240/comments/360002617140)). |
| Zed | All changes are excerpts in one buffer. Context grows by a fixed step (3 lines) per press. | No PR review mode. |

**What users complain about most, across all tools:** (1) slow large diffs; (2) poor re-review after a push or rebase; (3) threads lost or misplaced when code moves; (4) Viewed marks that are fragile or must be set in the browser; (5) basics missing after a redesign: find, deep links, saved whitespace choice. ngt already does well on (1) for rendering, on (5) for whitespace, and on (2) with versions (NEX-233/247). It is weak on (4), and has no in-diff search for (5).

## 3. Proposal

Every item follows the non-negotiables. Work is done in core or on the
session's blocking thread. A frame reads only the rows on screen. Glyphs
come from `Theme` and have an ascii fallback. The **D** items are visible
choices that the founder must make.

### P1

**P1.1 A current hunk: the reading line, a rail, and a sticky hunk head (M, low risk). D1.**
The hunk under the first row below the sticky file header is the *current
hunk*. Its lines get a rail in the line tone. Other hunks keep a faint
rail or none. When its head scrolls off, the head sticks under the file
header. Enter, `a` and `e` act on the current hunk's thread or gap first,
which removes the "first thing on screen" doubt. Evidence: the NEX-258
scope, hunk's 35% blend (doc 39 §8), kizu's pinned head, difftastic
#304. Cost: a binary search in `hunk_ids` per frame, so it fits the frame
budget. The sticky row is "covered" for seen marks, as the file header
already is (`diff.rs:3536-3538`).

```
 org/api-gateway#4812 · 7 files · +52 −18 · on 3f7d57f · 2/7 viewed · unified (auto)    1 of 7 files seen · 18 of 52 lines
─ M src/session.rs  +40 −12 · 2 threads · 1 of 3 hunks seen ──────────────────────────────────────────────── file 1/7 ──┃
      lines 82-140 · hunk 2/3 · impl Session {  ↑ 31 lines above                                                          ┃
▌ 112  113      let token = cache.get();                                                                                   ┃
▌ 113      -    let _guard = lock.lock();                                                                                  +
▌      114 +    let guard = lock.lock();                                                                                   ⋅
▌               ▸ ◉ lena-s · 1h ago: This lock is held across the await. · 1 reply                                        ◉
▌ 114  115      if token.expired() {                                                                                       ⋅
      ⋯ 54 unchanged lines · lines 196-201 · hunk 3/3 · impl Drop for Session · ◦ not seen                                 −
╎ 196  197      fn drop(&mut self) {                                                                                       ⋅
```

D1 options. (a) `▌` in the line tone on the current hunk and `╎` faint
on the others. ascii is `|` and `:`. Like the box lines ngt already
draws, both are East Asian Ambiguous: check them in the icon tests.
(b) No new column: the current hunk's line numbers are in full tone, and
other numbers are faint. This costs no width. (c) As (a), but the rail
shows on the current hunk only. Recommend (a). It is the mockup's look,
and the blend makes the eye go to one place.

**P1.2 `/` in the diff (M, low risk). D2.**
Search the shown text: code, file paths, and thread text. Show
`match 3/17` in the header and mark the matches. Each keystroke searches
the whole row list, so for 80,000 lines run it on the blocking thread
and send the hits back as an event. Add a frame-budget test at the
limit. Evidence: diffnav #111, GitHub's find that broke under
virtualization, and less with delta. D2 options for moving between
hits: (a) As in the list: `/` is a filter, and only the hunks with a hit
show (the rest fold to their heads). `n`/`N` stay for threads. This
matches the app's `/` (keys.md) and lumen's "chunk overview" ask. (b) As
in less: while a search is active, `n`/`N` go to hits, and Esc gives them
back to threads. (c) Hits on `;` and `,`. Recommend (a). It keeps one
meaning per key across views.

**P1.3 Mark Viewed on GitHub from the diff (M, medium risk: a new write). D3.**
Built in NEX-297; `docs/specs/design.md` and ADR 0019 hold what shipped.
Use GitHub's `markFileAsViewed` and `unmarkFileAsViewed`, through a new
provider capability. One key marks the file on top and goes to the next
unviewed file, as Gerrit's `M` does and as tuicr #575 asks. The pane's
`V` changes at once to "sending", then to the answer. A failure puts
the old mark back and says why. Not offered in commit steps or a
versions diff, as today (VS Code #8313 shows why). Evidence: lumen,
VS Code and Gerrit do it. JetBrains users complain that they cannot.
D3 options. (a) The usual dialog for every mark (ADR 0019): safe, but
one extra key per file. (b) No dialog: a Viewed mark is visible only to
you and can be undone. This needs a recorded exception to ADR 0019 and
a threat-model line. (c) Local marks while you read, then one dialog
when you leave: "Mark 4 files Viewed on GitHub? y". Key options: `V`
(pairs with the pane's `V`; it would be a new Shift exception in
keys.md), `x`, or `m` (unused in the diff). Recommend (c) with `V`.

```
 FILES 7 · 3 viewed                          order path
   src/
 ▌ M ✓ session.rs                 +40  −12 ◉2  V
   A ◦ lock.rs                     +3   −0     ⋯     ← sending
   ...
 status line:  lock.rs marked Viewed (sent with 3 others on leave) · V undoes
```

**P1.4 Resume where you stopped (S, low risk). D4.**
When a PR's diff opens with seen marks stored and no thread goal, go to
the first unseen hunk. Say `opened at hunk 4/9, the first not seen ·
g top` (mockup F4). Evidence: GitHub folds Viewed files, and
Reviewable's "Show Diffs to Review". D4 options: (a) always; (b) only
when at least one hunk is seen and one is not; (c) never: only a hint
`U resumes`. Recommend (b).

### P2

**P2.1 The files pane takes focus (M, low risk). D5.**
`Tab` moves focus to the pane and back. In the pane, `j`/`k` move, Enter
jumps, `z` folds the generated group, `/` filters names (this replaces
`f`, which stays one release as an alias). Below 100 columns, the tree
shown in place takes the keys. Today `j`/`k` scroll a diff you cannot
see. Evidence: the mockup caption ("Enter in the pane jumps"), and
`Tab` in diffnav, hunk.nvim and lumen. D5 options: (a) `Tab`; (b) `t`
cycles shown, focused, hidden; (c) no focus, keep `f`. Recommend (a).
`Tab` is free in the diff and means "next section" in the list.

**P2.2 "Since my review" inside the diff (M, medium risk). D6.** Built
in NEX-299; `docs/specs/design.md` holds what shipped.
A key narrows the diff to what changed since your last review (GitHub's
review commit to the head), or since the head you last looked at (the
head `:next` stores for `i`). It uses the versions compare (NEX-233) and
the patch of patches after a rebase (NEX-247), so rebase noise stays
out. When the chain cannot be told, the header says `since your review:
not known (force push)` and shows the whole PR. Evidence: GitHub #3478
(308 votes), Graphite "hide reviewed changes", the VS Code button,
Reviewable's ranges. D6 options for the key: (a) `i`, as in `:next`
(one meaning across views); (b) `S`; (c) only in the `:` palette.
Recommend (a).

```
 org/api-gateway#4812 · since your review (a1b2c3d..3f7d57f, 2 pushes) · 3 files · +9 −4 · i whole PR
```

**P2.3 Moved code (L, medium risk: accuracy). D7.** Built in NEX-300 with
the spike's anchor rule, not the rule below: 21% of its marks were false.
`docs/specs/design.md` holds what shipped.
In core, when the rows are built: use git's `--color-moved=blocks` rule.
A block of removed lines and a block of added lines that hold the same
text (at least 20 alphanumeric characters), in any file, are a move.
Use exact text, or whitespace-equal text while `W` hides whitespace. A
moved line that changed stays `+`/`−` with its word marks, so a move
never hides an edit. Skip detection above a size cap and say `moves not
checked (too large)` (Phabricator D19748). Evidence: Phabricator,
Graphite, VS Code `showMoves`. GitHub and GitLab lack it. D7 options:
(a) the sign becomes `⇄` (ascii `>`) in the "new" tone, and the hunk
head says `moved from src/session.rs 140-143`; (b) a faint zebra
background (delta), only with true colour; (c) only the head note.
Recommend (a), with (b) added on true colour.

```
      lines 12-15 · ⇄ moved from src/session.rs 140-143 · 1 line changed in it
   12 ⇄ fn release(&mut self) {
   13 ⇄     self.held = false;
   14 +     log::trace!("released");
   15 ⇄ }
```

**P2.4 OSC 8 links from stored IDs (S, low risk).** Built in NEX-301, with
the P3 gap steps and fold of all threads (`b`).
Link a hunk's `lines 82-86` to `blob/<head_oid>/<path>#L82-L86`. The oid
and path are stored. The path is host text: encode it and check it with
`web::is_built`. Link a thread's author row to its comment, if the
comment ID is stored. Add `Page::Blob` (`web.rs:19`). Evidence: delta
`hyperlinks`, and GitHub #163932 (79 votes: "a line number should link
to the line").

### P3

- **Gap steps (S).** Enter on a gap of 40 lines or fewer shows all of
  it. `e` keeps its 20 lines. Zed and Gerrit both grow context in steps.
- **Fold all threads (S).** One key folds or unfolds all thread text,
  like GitHub's `i` and Gerrit's `h`. Keys: `I` or `H`.
- **Seen needs time (S, D8).** Count a hunk as seen only when it was on
  screen for about 300 ms or more. Then Space held down does not "see"
  the PR. Options: a dwell time; leave as today; say `skimmed` instead
  of seen. This is a product call; I found no evidence from other tools.
- **Hunk head as a rule (S).** The round 2 mockup drew `── lines … ──`.
  Built is faint text. Look again with the shots tool.

## 4. Navigation

### Keys that move in the diff today (`KEYS`, `diff.rs:74`)

| Unit | Keys |
|---|---|
| line | `j` `k`, arrows |
| page | PgDn PgUp Space; Ctrl-D Ctrl-U half page |
| ends | `g` `G` Home End |
| sideways | `h` `l` `0` (only with wrap off) |
| hunk | `]` `[`; next unseen `U` |
| file | `}` `{`; next unviewed (GitHub) `u`; picker `f`; pane `t` |
| thread | `n` `N` open; Ctrl-N Ctrl-P all |
| commit | `C`, then `(` `)`; Esc leaves |
| view | `s` layout, `w` wrap, `W` whitespace, `O` order, `z` generated, `e` `E` context |

### Friction

1. **No cursor.** Enter, `a`, `e` and `T` act on "the first on screen"
   or "the file on top" (`diff.rs:1922-2006`). P1.1 fixes this.
2. **Jumps land on different rows.** `]` puts the head on row 2
   (`diff.rs:1868`). `U` and `n` put the line on row 3 (`diff.rs:1777`,
   `diff.rs:1888`). A long hunk's head is gone after a few `j`. P1.1
   fixes this: the sticky head makes the landing row matter less.
3. **No search** (P1.2).
4. **Two file keys.** `f` is the name picker and `t` is the pane. In
   lists, `f` is "filter by a value". P2.1 merges them into the pane.
5. **Same letter, different meaning between the PR view and the diff.**
   `e` replies in the PR view (`pr_detail.rs:169`) but shows more lines
   in the diff. `s` resolves in the PR view but splits in the diff. `t`
   is the thread outline in the PR view but the files pane in the diff.
   Ctrl-D is a full page in the PR view (`pr_detail.rs:54`) but a half
   page in the diff. Keys are additive, so do not move them. Make the
   `?` overlay and the palette say the difference, and do not add more.
6. **`[` `]` back and forward** work in every view but the diff
   (`keys.md:74`). `-` still works. Keep it so; the hunk keys are the
   common choice (doc 30).
7. **Two "next unread" keys from two sources.** `u` uses GitHub's Viewed
   and is gone while the marks are not known (`available`,
   `diff.rs:4458`). `U` uses ngt's seen. With P1.3 (c), `u` and `U` stay;
   the pane legend already names both.
8. **The narrow tree is passive.** `j`/`k` scroll a diff you cannot see
   (P2.1).
9. **Keys that are offered but do nothing.** None found. `available`
   hides each key that cannot act. That is good.

### A key model that holds together (additive only)

| Unit | Next / previous | "Next I still need" | Act on it |
|---|---|---|---|
| line | `j` `k` | none | none |
| hunk | `]` `[` | `U` (unseen) | Enter, `e` on the **current** hunk (P1.1) |
| file | `}` `{` | `u` (not Viewed) | `V` marks Viewed and goes on (P1.3) |
| thread | `n` `N` (open), Ctrl-N Ctrl-P (all) | `n` | `a` menu, Enter fold |
| commit | `)` `(` in `C` | none | none |
| match | P1.2 (a): `/` folds to the hunks with hits | none | none |
| pane | `Tab` focus; `j` `k` Enter inside (P2.1) | none | none |
| scope | `C` commits, `i` since my review (P2.2) | none | none |

The rule: a lowercase or bracket key moves; its Shift form finds the
next thing you still need. Most rows follow it. The thread row does not:
`n` is both the move and "the next I need". Every new key has a
`keys.md` row, a snapshot at 80x24 and 200x50, and an ascii snapshot.

## 5. Order of work

P1.1 and P1.4 first: they need no new data. Then P1.2. P1.3 waits for D3
and an ADR 0019 note. P2.2 reuses NEX-233/247. P2.3 is the largest. It
needs a short spike on real PRs (cli/cli) to measure false moves before
anything is built.

## 6. Decisions

The founder chose from an interactive mockup of real frames
(`39-mockups/diff-v3.html`) on 2026-11-03. Each choice is the recommended
option:

| Choice | Decision | Issue |
| --- | --- | --- |
| D1 current hunk | `▌` in the line tone on the current hunk, `╎` faint on the others (ascii: a bar and a colon); sticky hunk head | NEX-295 |
| D2 search | `/` filters to the hunks with a hit; `n`/`N` stay on threads | NEX-296 |
| D3 Viewed | `V` marks locally and goes on; one dialog sends the marks when you leave | NEX-297 |
| D4 resume | Only when part of the diff is read | NEX-295 |
| D5 files pane | `Tab` gives it focus; `f` stays one release as an alias | NEX-298 |
| D6 since my review | `i`, as in `:next` | NEX-299 |
| D7 moved code | `⇄` sign (ascii `>`) and a head note, plus a faint zebra on 24-bit colour; spike first | NEX-300 |
| D8 seen | A hunk counts as seen after about 300 ms on screen | NEX-295 |

Links, gap steps and fold-all-threads (P2.4, P3) are NEX-301.
