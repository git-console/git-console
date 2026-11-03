# NEX-251 design and navigation audit

Date: 2026-11-03. Code: `origin/main` at `fae2ffb5` (after NEX-278 #371–#378 and NEX-284).
Method: real frames from the `shots` test (`NGT_SHOTS=<dir> cargo test -p ngt-tui
--test render -- --ignored shots`: HTML pages in iTerm2 dark and Terminal.app light,
with text and tone rows), the text
snapshots under `crates/tui/tests/snapshots/`, the mockups in
`docs/research/engineering/39-mockups/`, `docs/specs/design.md`, `docs/specs/keys.md`,
and the key and render code. Quality bar: the landed view.

Tone codes in the notes below: body, muted, faint, rule, accent (as in `design.md`).

## 0. What the audit could not see

The `shots` test (`crates/tui/tests/render.rs:19363`) draws 10 screens: list (twice),
preview, diff, landed, palette, filtered, basic tier, failed sync, PR view. These views
have **no real frame with colour**: activity, `:next`, CI board, checks, job log, x-ray,
versions compare, path, search, overlap, doctor, help, write dialogs, pickers, theme
picker, and every empty or loading state. Their text snapshots exist; their tones were
checked in code only. Fix: add them to `shots` (fixtures exist in `render.rs`). Cost S.

NEX-278 findings hold: popups move by one key set, `q` goes back above the list, top
views keep their place, `r` syncs the board and overlap, `/` shows in every feed.

## 1. Per view: gaps against landed and the mockups

### Landed (the bar)
- Good: strip, hourly bar, red line, tabs, aligned faint heads, muted detail with a rule.
- At 120x35 the grid has no `esc back`: NAVIGATE is full, and ACT has 3 free cells but
  a 1-cell key column, so the fill rule (NEX-278) does not place `esc`. Same in the diff
  at 140x35 (shots, diff frame).
- The red line wraps inside a phrase: `… also Tests · 1` / `newer landing not settled`
  (`landed_120x35.snap`). Wrap at ` · ` instead.
- At 200 columns RELEASE cuts `gateway@v3⋯ᵖ` while TITLE has about 100 empty cells
  (`landed_200x50.snap`). See NEX-283.
- The grid label for Tab is `quick filter` at 120 columns and `tabs` at 200 columns: the
  wider screen shows the shorter word (two sub-columns from 192).

### PR list and preview
- Inactive tabs have no count: `1 Needs my review 7   2 My PRs   3 Failing checks`
  (shots, list frame). Landed and the round 2 mockup count every tab. Without colour the
  count is `(7)` (`pr_list.rs:850`), landed says `[1 All 5]`.
- The top line says only `ngt` at the list; landed says `ngt · landed`; the mockup says
  `ngt  PR list › Needs my review`.
- Preview: `── Description ──` is title case in muted (`preview.rs:298-307`). The
  contract says section heads are faint capitals everywhere (`design.md:272`); the PR
  view already says `DESCRIPTION`.
- Preview says `unknown` where every other fact view says `not known`
  (`preview.rs:171, 248, 476, 528`; `Size unknown · not read for this head yet`).
- Failed-sync banner says why and how old, not when ngt tries again
  (shots, failed-sync frame; contract `design.md:202`).

### PR view
- The title is not bold (`pr_detail.rs:960`, `t.title` is `Style::new()`,
  `theme.rs:610`). Only landed (`landed.rs:658`) and the preview (`preview.rs:162`) bold
  their title. Same gap in activity, `:next`, CI board, checks, overlap, x-ray.
- The ref line is body text (`pr_detail.rs:964`, `Line::raw`); the preview draws the
  same line muted.
- The rule under the facts is muted, not `rule` (`pr_detail.rs:1080-1083`). Also
  activity's detail rule (`activity.rs:1198-1200`) and the folded-block rule
  (`doc.rs:122-125`). Landed uses `rule` (`landed.rs:1906-1907`).
- CHECKS rows are one body span: `✗ test (linux) (CI) failing 2m ago`
  (`pr_detail.rs:1611-1618`). No columns, the state word is not in its tone, the
  workflow is not faint. The checks view has all three.
- REVIEWS is one inline line with no glyphs (`pr_detail.rs:1643-1650`), while CHECKS and
  THREADS list rows under their head.
- `Merge ? not known: not read…` uses a colon; the other facts use brackets
  (`core/src/merge.rs:315`; contract `design.md:308`). The string also feeds JSON, so
  the TUI needs its own text.
- `Updated` is 7 letters plus a space, so its value starts one cell right of the other
  facts (shots, PR view frame).
- At 200 columns the description runs the full width (`readable_pr__unfolded_body_200x50`).

### Diff
- The seen count is last on narrow lines and is cut: at 80 columns the header ends in a
  bare `· ` (`diff_80x24.snap` line 2; `diff.rs:2600-2611`). The user never sees it below
  about 130 columns.
- The header line repeats the PR ref that the crumb already shows (wide header).
- Help legend is stale: `✓ viewed on GitHub (diff file tree)` and `↻ changed since you
  viewed it` (`app.rs:347-348`). The pane draws `V` and a warn `V` (`diff.rs:3608`), and
  `↻` now also means "last commit" in the Life line (`pr_detail.rs:1254`).

### Activity
- CONTEXT shows only the account; landed shows showing, main, filter.
- The detail line is body text with an ISO date: `2026-09-24 11:51 · cli/cli ·
  refs/heads/trunk` (`activity.rs:657-671`, `feed.rs:14-22`). Landed says `Today 11:51`
  in muted, as its day heads.
- REF takes about 90 cells at 200 columns for `trunk`; WHO keeps 16.
- Enter on a force push opens the PR, not the change (NEX-281).

### `:next`
- Tabs keep brackets in colour, no underline, no accent count (`next.rs:1187-1195`;
  `next_painted.snap`). The code comment says "as landed's tabs"; the code does not do it.
  No rule after the tabs.
- The cursor sits in column 1 (` › `, `next.rs:920-922`); the list, landed, activity and
  the board use column 0. Same offset in the checks view (`ci.rs:447-452`) and overlap
  (`overlap.rs:555`).
- `[new activity]` goes before the title; landed puts tags after the title, which gives
  way. At 80 columns the tag eats the title (`next_80x24.snap`).
- CONTEXT shows only the account.

### CI board
- No column grid: each title starts where its ref ends, so titles zigzag
  (`ci_board_200x50.snap`; `ci_board.rs:702`, `:752`). State and age sit at column ~180.
- Crumb `ci`, then the checks view adds `ci #4812`: `ngt · ci › ci #4812 › log …`.

### Checks view and job log
- A running check shows a full bar but a blank TIME (`ci_200x50.snap`; `ci.rs:442-449`
  draws `dur` only when both times exist).
- The crumb says `ci #4812`; the key says `C checks`; the head says `CHECKS`.

### x-ray, path, overlap, search, doctor
- Path view says GitHub's words: `CI fail` (`xray_path.rs:508-510`,
  `ci_at(..).as_str()`). The contract forbids it (`design.md:283-287`, `:311-312`).
- Path section heads are sentence case (`▾ Open PRs on it`), not faint capitals.
- x-ray and path put counts at the right edge (column ~190 at 200 columns).
- Search has no freshness on the top line; rows say `read 2m ago` each. No column grid.
- Doctor is a top-level view (`app.rs:1401-1408`) but has no `view_key`, so its crumb
  keeps the list section: `Needs my review › doctor` (`app.rs:3590`).

### Empty and loading states
- The list says `Fetching from github.com⋯`; other views say `Reading …⋯` (`status::reading`).
- Indent differs: list and `:next` 3 cells, board and checks 1 cell.
- Keys that cannot act still show: see NEX-280 below.

### Large header (all views)
- Only `pr_list.rs` and `landed.rs` implement `facts`. In 11 views CONTEXT is one row
  (`account`) above three empty rows.
- The fill rule puts keys under groups that do not name them: `L landed` and `C checks`
  under NAVIGATE in the PR view, `T x-ray` under ACT (shots, PR view frame), `C checks`,
  `d diff`, `O overlap` under ACT in the list. This follows the founder's NEX-278 rule;
  the headings now lie.

## 2. Navigation friction

Flows walked through the key tables and dispatch:

1. **list → PR → diff → thread → back.** Smooth. Enter in the PR opens the diff at the
   thread; Esc returns with scroll and thread kept. From the diff, `C` is commit steps,
   not checks: the user must Esc to the PR first.
2. **landed → PR.** Enter opens the PR. On a direct push, Enter shows
   `no PR: this commit was pushed to the branch directly` (`landed.rs:1745-1749`), while
   the hint still says `enter open PR` (`landed.rs:1576`). A red direct push has no
   in-app path to its failing runs or logs: only `o`.
3. **`:ci` board → red branch → landed → ?** Enter pushes landed at the commit
   (`ci_board.rs:1075-1082`), Esc returns well. Then the chain ends: the most urgent case
   ("main is red") leaves the app for the browser.
4. **activity → PR.** Enter on a push to trunk says `this event's PR is not known`
   (`activity.rs:1068`), but the row's SIZE says `-` (no PR). Two words for one fact.
   Enter on a force push opens the PR view, not the before..after change.
5. **`:next` → PR → diff.** Two steps. The list has `d diff` and `C checks` on a row;
   `:next`, landed, activity, the board, search and overlap do not. The review queue is
   the view where `d` matters most.
6. **CI board → checks → log → back.** Smooth. Crumb doubles `ci`.
7. **Keys with two meanings across views** (beyond the accepted `m`, `p`, `l`): `C`
   checks (list, PR) vs commit steps (diff); `T` x-ray (PR) vs path (diff, x-ray); `s`
   sort (list) vs split (diff) vs resolve, a write (PR); `W` ready/draft, a write (PR) vs
   whitespace (diff). Writes ask first, so these are muscle-memory costs, not data risks.
8. **Keys shown that do nothing:** list `enter open`, `j/k move` with no rows
   (`pr_list.rs:1460-1474`, `_ => true`; `list_first_run…`, `list_empty…` snapshots);
   checks `enter log`, `j/k` before load (`ci.rs:520-528`); landed and activity Enter on
   rows without a PR.
9. **Narrow headers lose the place.** Below 120 columns the crumb is the last part only;
   the PR view and the diff show none (`shows_its_ref`), so the diff's top line is `ngt`.

## 3. Known backlog

| Issue | Still valid? | Evidence | Size |
| --- | --- | --- | --- |
| NEX-280 hide hints that cannot act | Yes | `pr_list.rs:1460-1474`, `landed.rs:1576`, `activity.rs:926`, `ci.rs:520-528` | S–M |
| NEX-281 activity Enter on a force push | Yes | `activity.rs:1062-1078` opens the PR; the row holds before and after oids | M |
| NEX-282 crumb depth and names | Yes, wider | `ci › ci #4812`; doctor crumb (`app.rs:3590`); narrow diff and PR show `ngt` only | S–M |
| NEX-283 wider columns at 200 | Yes | landed RELEASE cut, AUTHOR 15; activity REF ~90 cells; board, x-ray, path facts at column ~180 | M |
| NEX-268 count marks, pulse, OS motion | Yes; split it | `[ui] motion` exists (`config.md:40`); no OS setting. The static "main red" badge from `landed.html` and `round3.html` §3 is not built at all; only an OS notice (`app.rs:4632`) | badge M, rest S–M |
| NEX-269 exact `repo:` | Yes | `filter.rs:1163-1165`: `repo:cli/cli` keeps `cli/cli-extra`; the palette's `@repo` uses it | S–M |

## 4. Proposal

### P1: feels broken or rough today

1. **Help legend tells the wrong glyphs.** Fix `app.rs:347-348`: `V viewed on GitHub`,
   warn `V` changed since viewed; give the Life line's last commit its own mention. S.
2. **Path view prints `CI fail`.** Use `pr_detail::ci_word` as line 439 does
   (`xray_path.rs:508-510`). S.
3. **Hints for keys that cannot act (NEX-280).** Make `available` false for Enter and
   moves on empty lists, unloaded checks and rows without a PR. Say "no PR" once. S–M.
4. **Diff seen count lost when narrow.** Drop the separator when cut; at 80 columns
   show the short form (`3/7 seen`) before the layout word. S.
5. **"Main is red" ends in the browser.** Choice for the founder:
   ```
   A  Enter/C on a red landing: its workflow runs from the cache, o per run
      ✗ Tests   failing  12m   push  · o open run
   B  As A, plus Enter on a run: its failing job's log (new jobs read)
   C  Keep o only; the hint says "o open the failing run"
   ```
   A is M, B is L, C is S.

### P2: clear polish

6. **One tab style.** `:next` takes landed's tabs and rule (`next.rs:1187-1195`); the
   list counts every tab from the cache and drops `(7)`. Extract one helper for the
   three. S (next), M (list counts).
7. **Title in bold everywhere.** Put bold into `Theme::title` (`theme.rs:610`) once;
   drop the two local bolds. Check snapshots. S.
8. **Tones.** PR ref line muted (`pr_detail.rs:964`); rules in `rule`
   (`pr_detail.rs:1080`, `activity.rs:1198`, `doc.rs:122`); activity detail muted with
   `Today 11:51` (`activity.rs:657-671`). S.
9. **Preview words.** `DESCRIPTION` in faint capitals; `not known` (`preview.rs`). S.
10. **PR view CHECKS and REVIEWS as rows.** Columns as the checks view (name, state in
    tone, workflow faint, time); one reviewer per row with `✓`/`✗`. M.
11. **Column grids** for the CI board, search and x-ray rows; cursor in column 0 in
    `:next`, checks and overlap. M.
12. **CONTEXT facts in every view.** Choice:
    ```
    A  fill it                       B  hide CONTEXT when it has only the account
       account  torben@…                NAVIGATE        ACT           VIEW   GO TO
       showing  6 waiting, 1 snoozed    j/k  move       z snooze      …
       oldest   waits 17h
       filter   none
    ```
    A is M (per view `facts`); B is S and gives the grid 32 more cells.
13. **Crumbs (NEX-282).** Name the checks view `checks #4812`; give doctor a view key;
    narrow PR and diff show `#4812` and `#4812 diff`. S–M.
14. **Width at 200 columns (NEX-283).** Choice:
    ```
    A  cap TITLE at 72; widen REPO, AUTHOR, RELEASE to their widest value
       ✗ failing 10:11 org/api-gateway #4812 (renovate) Bump the TLS…  gateway@v3.1.0-rc1 bbbbbbb
    B  keep TITLE flexible; secondary columns grow by fixed steps at 160 and 200
    C  from 160 columns, a detail pane at the right (as the list's preview)
    ```
    A is M; C is L.
15. **Go-to keys on every PR row.** `d` and `C` in `:next`, landed, activity, the board,
    search, overlap (rows with a PR). S per view.
16. **Activity Enter on a force push (NEX-281):** open the versions compare of before
    and after. M.
17. **Checks view:** show the running time in TIME (`ci.rs:442-449`). S.
18. **Main-red badge on the top line** (part of NEX-268). Choice:
    ```
    A  ngt · next                    ✗ main red · org/api-gateway 2h · synced 3m ago
    B  only in each view's CONTEXT:   main  1 red, 2 green
    ```
    A is M (room rules of the top line); B is S after item 12.
19. **Shots for every view** (section 0). S.

### P3: nice

20. `esc back` hidden in landed and the diff at 120–191 columns; let `esc` take a free
    cell of any column with a key width of 3 or more, or keep the founder's rule. S.
21. Group headings after the fill rule: show filled keys under a faint `MORE` cell. S.
    Founder choice, since NEX-278 set the rule.
22. Landed red line: wrap at ` · `. S.
23. PR view at 200 columns: wrap the description at 100 cells, or facts left and text
    right. Founder choice. M.
24. Search: freshness on the top line; list: `Reading from github.com⋯`; one indent for
    empty states. S.
25. Key conflicts `C`, `T`, `s` (section 2.7): document in `?` now; decide before 1.0. S.
26. `Merge ? not known (not read for this head yet)` in the TUI. S.
27. NEX-269 exact `repo:` (`repo:=cli/cli`, or exact when the value has `/`). S–M.
28. NEX-268 pulse, count marks and the OS motion setting. M.

## 5. Founder decisions (2026-11-03) and issues

| Item | Decision | Issue |
| --- | --- | --- |
| 1, 2, 4, 17, 9, 26 | Fix as proposed | NEX-285 |
| 3 | Fix as proposed | NEX-280 |
| 5 Main is red | B: runs, then the failing job's log in ngt | NEX-290 |
| 6, 7, 8 | Fix as proposed (list tab counts later) | NEX-286 |
| 10, 23 PR view | Facts left, text right from about 160 columns; checks and reviews as rows | NEX-294 |
| 11 | Fix as proposed | NEX-288 |
| 12 CONTEXT | A: fill it per view | NEX-291 |
| 13 Crumbs | Short nouns plus the PR number; narrow keeps the last two steps | NEX-282 |
| 14 Width at 200 | A: cap TITLE at about 72 cells, widen the others | NEX-283 |
| 15 | `d` and `C` on every PR row | NEX-289 |
| 16 | Versions compare of before and after | NEX-281 |
| 18 Main red badge | A: top line, every view | NEX-292 |
| 19 | Shots for every view | NEX-287 |
| 20, 21 Grid | A faint MORE column; `esc back` always shows | NEX-293 |
| 27, 28 | Unchanged backlog | NEX-269, NEX-268 |
