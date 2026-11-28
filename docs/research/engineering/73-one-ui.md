# One UI: contract, shared rows, words

Date: 2026-11-24. Baseline: `bc48a67c`. The founder: a stellar,
seamless, consistent and frictionless experience across all features.
Evidence: **V** read in the code, **I** judgment. Defects found on the
way are in #664. Doc 70, part 2 has the audit; decided there: the go-to
picker on the dot, `Q`, `M`, places first, the CI board's keys.

## 1. Why it drifts

`list_view` (the shared cursor and offset) came first and counts every
line as a row. Views with headings wrote their own, and later views
copied them. Three views use it; **eleven have their own cursor and
offset, and nine of those clamp it wrong** (V). 89 match arms move a
cursor; 12 `Columns` structs. What is shared well does not drift: the key
registry, ages, crumbs, the filter line.

`every_view()` in the tests left out next, issues, triage, checks, CI
board, search, log and doctor (V): the tiny-terminal and random-key tests
never started in them. Slice 0 added them. A test now fails when a view
of the contract is not there.

## 2. The contract

| # | Rule | Broken today |
| --- | --- | --- |
| 1 | New data: the cursor keeps its item | – (slice 1) |
| 2 | Item gone: the same place; while typing in `/`: the first match | – (slices 1 to 3) |
| 3 | No blank rows below while rows are hidden above | – (slices 1 to 3) |
| 4 | Back restores item, scroll, tab, filter | – |
| 5 | Tab away and back is exact | – (slice 4) |
| 6 | Enter opens the main thing, in ngt | – |
| 7 | A letter means one thing in row views; a write letter is never a toggle | `i`, `x`, `m`, `s` |
| 8 | `d` `C` `T` on every row with a PR | – (slice 5) |
| 9 | `/` is at the bottom | – (slice 6) |
| 10 | One form each for loading, stale, held, failed, empty, no match | lists: – (slice 6); see below |
| 11 | Every view has an age | – (slice 6) |
| 12 | Writes ask; only `y` sends | – |
| 13 | `?` and the footer come from one table | – |
| 14 | Resize keeps the cursor on screen and leaves no hole | – (slices 1 to 3) |

Slice 6 moved what a list says in place of its rows to `components/form.rs`.
Then compare, doctor, Health and Triage's facts under its empty text
(NEX-441): the contract's "10 empty" checks that a view's empty words open
a line under the form's indent. These still write their own lines: runs, a
log that loads or fails, the previews, the PR and issue views' parts and
the diff's bodies.

Rule 7's exceptions (the list's `m`, Triage's `c`, `i` and `l`, landed's
`C` and `i`, `T` in compare and the x-ray, `l` in checks and runs, `p` in
checks, activity's `i`; `LETTER_EXCEPTIONS` in the contract) are kept until
after launch (review of #842): no keys to learn again just before it.

Slice 0 measured it (`crates/tui/tests/support/contract.rs`, its list
`KNOWN`): overlap broke rule 1 too, and a map with fewer groups ended
ngt (fixed with slice 0); issues broke rule 2; rule 9 was broken in the
list and the issues once `/` was applied, not in the x-ray; the CI board
broke rule 10 (held: no word). Triage did not place the screen reader's
cursor (fixed). All are fixed; `KNOWN` can only shrink.

## 3. The shared part

State only: `Rows<K>` (selection by key, one offset rule, page and ends),
`Places<Tab, K>` (each tab's place), and one hook, `subject()` (the PR,
issue, commit, run, branch or path under the cursor). The app gives
go-to, `*`, `T` `d` `C`, copy and agent context from `subject()`: a new
view gets them for free. Drawing and columns stay in the views; their
rows really differ, and #643 owns the columns.

| # | Slice | The user gets | Size |
| --- | --- | --- | --- |
| 0 | a contract test over 16 views, with a list of known breaks | – | 3 d |
| 1 | `Rows`: overlap, path, compare, checks, runs | no hidden rows | 2 d |
| 2 | landed, Health, activity | no hidden rows | 1.5 d |
| 3 | next, search, CI board | the same | 2 d |
| 4 | `Places` in five views | tabs keep their place | 1 d |
| 5 | `subject()`, row verbs, go-to | no dead ends | 3 d |
| 6 | one empty and no-match form, `/` at the bottom, previews alike | one look | 3 d |

Slices 0 to 4 change no frame at rest. A full list widget (4 to 6 weeks,
most of 645 snapshots) is not worth it.

## 4. Where keys go

| Task | Today | Ideal |
| --- | --- | --- |
| What needs me | `:next` ⏎, 6 | `Q`, 1 |
| Main ok, and is it mine | `:ci` ⏎, 4; `L` `2` `/author:me…` | `M`, 1 |
| Has my fix shipped | `L` `/` words ⏎, about 10 | `F`, 1 |
| Follow a teammate's change | not possible | `*`, 1 |
| Context to an agent | copy, quit, type, paste, about 22 | copy menu, 2 |
| End of day | four screens, about 12 | `Q` `F`, 2 |
| Review and approve | two dialogs at the end | one dialog for both writes |
| Find an issue | search holds PRs and commits only | one search, three kinds |

`F` opens Following, tab 3 of `:next`; Shipped is tab 4
(`docs/specs/follow.md`, section 4).

## 5. One word per fact

| Fact | Wide | Narrow |
| --- | --- | --- |
| Age of a view | `synced 2m ago` | `2m ago` |
| Age of one fact | `as of 2m ago` | `(2m ago)` |
| No read yet | `not read yet` | same |
| Unknown | `not known`, with the reason | `?` |
| Not released | `not released` | `–` under a heading; never blank for unknown |
| Check, branch | a check is `failing`; a branch is `red` | `✗` |
| Bot | `dependabot (bot)` | `dependabot` with a muted `b` |
| You | `you` | `you` |
| New since your visit | `new` | `•` |
| Hidden by a filter, by the scope | `12 of 40`, `3 outside scope` | same |

Filter words keep all aliases. AGE is always "since opened". `:next`
shows WAIT: since your review was asked, or since the reply; `?` when
GitHub gave no ask time.

## 6. Decided (founder, 2026-11-24): the recommendations

| Question | Decision |
| --- | --- |
| Level | slices 0 to 6, in order; 0 to 4 can start now |
| Item gone while typing `/` | the first match; a sync keeps the place |
| `/` line | always at the bottom |
| Triage Enter on an undecided row | the issue view; `o` is the browser |
| `W` | stays draft/ready in the PR view; whitespace in the diff gets another key |
| `i` | keep, listed as exceptions, until go-to ships |
| Age words, AGE and WAIT | section 5 |
| Issues in search | first after launch |
| Approve with waiting Viewed marks | one dialog that names both writes |
| "Agent context" in the copy menu | copies the command, never host text |
