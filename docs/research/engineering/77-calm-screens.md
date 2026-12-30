# 77. Calm screens: what a new user sees (2026-12-30)

Status: research for NEX-447. Founder, 2026-12-30: "At times, our ui
feels kind of overwhelming and complex or hard to understand or grasp."

Two checks ran apart from each other: a fresh reader used
`ngt demo` at 80x24, 120x35 and 200x50 with 13 tasks and no docs, and a
second one read the code, issues and talk of peer tools. Both were
agents, not people. Three to five new users who try to find "what needs
me" would be stronger evidence; do that before launch.

## What the fresh reader found

| Element | First guess | True meaning |
| --- | --- | --- |
| `4 off track` | four late PRs | followed changes that fail or are blocked |
| `✶` | unread, starred | followed |
| `PATH ✗◦◦◦` | four steps of something | PR, merge, main CI, release |
| `◉` | running | running, but also "new" in Activity, and a thread |
| `Failing checks 0` | no PR fails | none of *my* PRs fails |
| `O overlap`, `f values`, `T x-ray` | no guess | |

- The queue (`Q`) answers "what do I review first?" with reasons. The
  first screen does not show its key at any size.
- The queue has four names: `next`, `:next`, "Waiting on me" and
  "Following" (a tab of it).
- One CI failure shows five times on one screen; "just now" four times.
- Liked most: the `Merge ✗ blocked: …` line, the queue's WHY column,
  Landed's red line, threads in the diff, `?` and `:` that filter as you
  type, Esc that goes back one level.
- The demo contradicted itself in six places and failed on `I`, on
  `O` and on the film's own CI log (NEX-448).

## What peers do

- **Few keys at rest, all of them one key away.** gh-dash shows only
  `? help` and a map of its places. ghui shows about five keys. lazygit
  tried almost all keys, and a maintainer found it "hard to find the
  relevant ones in all the noise" (lazygit #3203). jjui dropped its help
  page and brought it back a month later (#503, #578).
- **The common complaint is "what do I do next?"**, more than "too much
  data" (lazygit #3141, HN 46511523, 46284349).
- **Start on work.** GitHub's new pull request page groups by the action
  needed (July 2026), and drew complaints that it is "too busy,
  cluttered". Rows of one line keep us out of that.
- **Clips.** README clips of peers last 12 to 32 s. herdr's starts
  inside the running app. No source links length to success.

## What studies say

- Visible key labels teach little: people used hotkeys in 28.9 % of the
  trials with labels in menus, 72.8 % when the menu was off (Grossman
  2007). Those users had a mouse; ours do not, so it transfers in part.
- Folding costs awareness: in a minimal interface people were faster,
  but knew 3.1 of 20 advanced features against 7.1 (Findlater 2007, 30
  people). So what we fold must stay findable: `?`, `:` and Ctrl-E.
- Icons alone are much worse in the first session (Wiedenbeck 1999).
- Search stays fast with five colours, not with seven (Healey 1996).

## Decisions and proposals

| # | Change | State |
| --- | --- | --- |
| 1 | The top line shows the places with their keys, and marks the one on screen | NEX-450 |
| 2 | The place of `Q` is called "queue" on screen | NEX-450 |
| 3 | One line of keys at every size; Ctrl-E shows the grid | NEX-450; founder's yes needed (reverses NEX-253) |
| 4 | Each fact once in the PR view; an age only when it differs | NEX-449 |
| 5 | Landed's head shorter; names that say what is inside | NEX-451 |
| 6 | The demo holds issues and agrees with itself | NEX-448 |
| 7 | Start on the queue | founder's choice; the queue's cold read must fit the 100 ms start first |
| 8 | One hint for a first run that goes away after use | not started |

**Why not start on the queue now.** `:next` reads the whole world: 278
ms on the large cache of 2026-12-07 (#967). The PR list draws from the
cache in under 100 ms, which is a rule of the project. The place's key
on the first line gives most of the gain without the cost.
