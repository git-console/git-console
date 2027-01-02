# Config

The living reference for `config.toml`. ADR 0011 records why the config
works this way. Keys are additive-only; a removal gets one release of
deprecation.

Where: `$XDG_CONFIG_HOME/gic/config.toml` (usually
`~/.config/gic/config.toml`), or `$GIC_CONFIG_DIR/config.toml`. `gic doctor`
prints the path.

- No file means defaults. Git Console never writes the file (only `:theme`
  saves its choice under `[ui]`).
- `gic config example` prints a commented example with every key and
  its default, and the default sections. It writes nothing:
  `gic config example > ~/.config/gic/config.toml` saves it. As printed,
  every key is commented out, so the file changes nothing until you
  edit it. The example is `crates/core/src/config.example.toml`; a test
  keeps its defaults true.
- An unknown key is a warning, never an error, so an older Git Console accepts a
  newer file. The log and `gic doctor` name it. A command on a terminal
  also prints one line on stderr (``warning: config: unknown key
  `ui.icon` is ignored; see `gic doctor` ``), and the TUI's header
  says it at start, until a key. An agent, a pipe and `gic mcp` get no such
  line: their stderr holds only the JSON error.
- A bad value is a config error: every command but `gic doctor` stops, with
  the file and line. A file TOML cannot read gives its first error. A
  file it reads gives every error of the checks after it (sections,
  aliases, scopes, `[changes] repos`, issue tabs), each with its line, in file order:
  `line 4: sections[0]: …; line 17: changes.repos: …`.
- Choices made in the TUI are not config: the draft switch (Ctrl-D),
  each section's order (`s`), the diff's files pane hidden
  with `t` on a wide screen and its whitespace choice (`_`)
  and the scope in use (`S`) live per account, with the count
  of first starts that say where to begin, in
  `<state dir>/prefs/<host>-<user id>.json`, which Git Console writes
  (`docs/specs/cli.md`). There is no config key for a default order.
  The diff's seen hunks live in
  `<state dir>/seen/<host>-<user id>.json`: a hash per hunk of the PR's
  diff as last seen, no host text, the 200 PRs seen or opened last. A file that
  cannot be read shows every hunk as not seen, and Git Console does not write
  over it. The same file keeps the head commit of each PR's diff when
  the user last opened it, and when: `:next` says "changed
  since you looked" and `i` compares the two heads. It also keeps the
  user's last visit of each PR's view: when they left it, how
  new the newest detail it showed was (`design.md`), and the head it
  showed,
  for the latest 500 PRs, apart from the 200 PRs of seen hunks. The PR
  view marks what came after it. A file from before keeps its marks and
  has no visits; an older Git Console reads a newer file and drops the visits
  when it next writes it.

## `[ui]`

| Key | Values | Default |
|---|---|---|
| `start` | `"queue"`, `"prs"` | `"queue"` |
| `icons` | `"unicode"`, `"nerd"`, `"ascii"` (ADR 0005) | `"unicode"` |
| `kitty_keyboard` | `true`, `false` | unset: on where the terminal speaks it, except VS Code on WSL |
| `mouse` | `true`, `false` | unset: on (not on Windows) |
| `palette` | `"default"`, `"colorblind"` | `"default"` |
| `cursor` | `"hidden"`, `"selection"` | `"hidden"` |
| `background` | `"auto"`, `"dark"`, `"light"` | `"auto"` |
| `motion` | `"full"`, `"reduced"`, `"none"` | `"full"` |
| `theme` | `"terminal"`, `"primer"`, `"kanagawa"`, `"everforest"`, `"catppuccin"`, `"cendre"`, `"cendre-medium"`, `"cendre-soft"` | `"terminal"` |
| `transparent` | `true`, `false` | `false` |

`start` is the view Git Console opens with. `"queue"` shows what needs
you, with the reasons; Esc goes from there to the PR list. `"prs"` opens
the PR list, and `Q` the queue. `q` quits at the PR list and at the queue
that Git Console started with.

The `unicode` set avoids glyphs that CJK terminals draw two cells wide; only the box-drawing borders are left. If your terminal draws
those wide too ("ambiguous width: wide"), use `icons = "ascii"`. The `?`
help lists what each symbol means.

`kitty_keyboard = false` turns off the kitty keyboard protocol, for example
when dead keys (é, ü) or other keys misbehave. `GIC_KITTY_KEYBOARD=0` does
the same and wins over the config. The terminal spec
(`docs/specs/terminals.md`) says when Git Console uses the protocol.

With `mouse` on, Git Console asks the terminal for the mouse wheel, so the wheel
scrolls inside tmux with `mouse on`. Clicks do nothing. To select
text, hold Shift (Option in iTerm2). `mouse = false` leaves the mouse to
the terminal (`docs/specs/terminals.md`).

`palette = "colorblind"` draws passing CI and added diff lines in blue,
not green; failing CI and removed lines stay red. Red and blue stay
apart for red-green colour blindness, as in GitHub's colour-blind
themes. Git Console uses the terminal's own named colours, so your terminal's
theme still applies. When the background is known, each takes the
variant that reads on it: light red and light blue on a dark
background; blue for cyan on a light one; on a light one with 24-bit
colour, GitHub's darker green and yellow, as ANSI green and yellow are
hard to read on white. Each state also has its own glyph, and
diff lines have `+` and `-`, so no state depends on colour alone.
`NO_COLOR` turns colour off; alerts are then bold.

`motion` says how a row that a sync changed shows it. Every
mode marks the row with `✦` (ascii `$`) until you select it. With
`"full"`, the row also gets a tint (alert for CI turned red, changes
requested or a new conflict; the accent for a new push, comment or row)
that holds for 2 s or 1.5 s and fades in 8 steps over 1 s. `"reduced"`
keeps the tint, still, for 2.5 s. `"none"` shows no tint. Tints need
24-bit colour and the terminal's own colours (OSC 10 and 11); without
them, only the marks show. When a sync changes more than 8 rows at
once, no row is tinted and a chip says how many changed. While a row
you can see has a mark, the rows keep their place. A row that the `/`
filter or Ctrl-D hides keeps its mark, and shows it when it shows again;
until then it does not count in the chip and does not keep the rows in
place. The chip goes when no row you can see has a mark. A change of
account removes all marks. A comment count that a sync moved has an arrow
(`⇡` `⇣`, ascii `^` `v`) in every mode; its cell's tint follows `motion`. The main red badge pulses twice in 1.2 s when
a default branch turns red; with `"reduced"` and `"none"`, and
without those colours, it does not. Nothing else moves:
navigation, popups and tabs never animate.

`cursor = "selection"` puts the terminal's cursor at the start of the
selected row, so a screen reader or a magnifier follows the selection.
A text input (the `:` bar, a filter) keeps the cursor while you type.
Git Console draws no spinner and nothing blinks. For a screen reader, the CLI
is often the better way: `gic next`, `gic pr list` and the other
commands print plain text in a terminal and JSON when piped
(`docs/specs/cli.md`).

`background` tells Git Console whether the terminal's background is dark or
light. The diff uses it to tint changed lines: with 24-bit
colour, an added or removed line's code sits on a dim tint, and its
changed words on a stronger one (GitHub's diff colours; added lines blue
with `palette = "colorblind"`). With
`"auto"`, the TUI asks the terminal at start (OSC 11), only when
`COLORTERM` says 24-bit colour and not inside GNU screen. It asks again
when the window gains focus, so it follows a terminal that switches
between dark and light with the OS. When the
terminal does not answer, the background is unknown and the diff draws
no tint: changed words show in reverse video, as without colour. `"dark"` or `"light"` asks nothing; set it when your terminal
does not answer, or answers wrongly. The terminal spec
(`docs/specs/terminals.md`) has the details.

With `"auto"`, Git Console also asks the terminal's text colour (OSC 10). When
the terminal answers both, Git Console takes its quiet tones from them: labels and metadata, the least important text, separators,
and the selected row's background. Each tone meets its contrast target
on the background and on the selected row (4.5:1 for labels, 3:1 for
the rest) and stays quieter than your text. `"dark"` or `"light"` gives
no colour, so the tones stay dim text and reverse video, as with no
answer. So does a low-contrast terminal theme (Solarized), where even
your text cannot meet 4.5:1 on a selection (`docs/specs/design.md`).

`theme` sets the colours. `"terminal"` uses your terminal's
own colours, as described above. The others are built-in palettes,
each with a dark and a light variant:

| Theme | Dark | Light |
|---|---|---|
| `primer` | GitHub dark dimmed | GitHub light |
| `kanagawa` | dragon | lotus |
| `everforest` | dark (medium) | light (medium) |
| `catppuccin` | mocha | latte |
| `cendre` | hard | hard: Git Console's own, derived from Cendre |
| `cendre-medium` | medium | medium: Git Console's own |
| `cendre-soft` | soft | soft: Git Console's own |

Cendre is dark only upstream. Its three dark depths change only the
background steps. Its light variants are Git Console's own: each upstream hue
on warm paper. Light hard has the brightest paper and the strongest
ink; medium and soft have warmer, darker paper, with pigments darkened
to meet the same contrast.

`background` picks the variant: with `"auto"`, the one that matches
the terminal's answer; dark until it answers, or when it does not.
`"dark"` or `"light"` picks that variant. A built-in theme paints the
whole screen in its own colours. With `transparent = true`, it leaves
the background to the terminal and paints only text, tones and the
selected row; it then needs to know whether the background is dark
or light (the terminal's answer, or `background` set by hand), and
uses your terminal's colours until it does. Where an upstream colour
does not meet its contrast target on the theme's background (4.5:1
for text and states, 3:1 for the least important text), Git Console moves it
toward white (dark variants) or black (light ones) until it does, so
it keeps its hue. Diff code takes each theme's own syntax colours. A built-in theme needs 24-bit colour (`COLORTERM=truecolor`);
without it, or with `NO_COLOR`, Git Console uses the terminal's colours. The
palettes are MIT; their notices are in `THIRD-PARTY-NOTICES.md`.

`:theme` in the TUI picks the theme with a live preview: `j` and `k`
show each theme at once, `h` and `l` pick Cendre's depth, `b` cycles
`background` (auto, dark, light) and `t` switches `transparent`. Enter
keeps them and writes the keys that differ from this file under `[ui]`,
in one write; a key that did not change is not written, so an absent
`background` stays absent while it stays auto. Esc or `q` puts all
three back. `:theme dark`, `:theme light` or `:theme auto` sets and
saves `background`; `:theme <name>` (any name in the table, such as
`cendre-soft`) sets and saves `theme`. When this file set the mode,
`auto` asks the terminal at that moment. The write keeps
the rest of the file as it is (comments, order, other keys, line ends),
follows a symlink to its target, and writes nothing if the result would
not load, the file is read-only, or the symlink points to nothing. The
file is then private (0600 on Unix). A message says where it was saved
(your home folder as `~`), or why not.

## `[[sections]]`

The lists the TUI shows, in this order. `1`–`9` and `Tab` switch between
them. When the file has `[[sections]]`, these replace the defaults (founder,
2026-09-25): to keep a default, copy it (`gic config example` lists
them). The first time Git Console loads sections that differ from the
defaults, it says so once: in the TUI's header until a key,
or on a terminal's stderr for a command. A file in the state folder
(`told-custom-sections`) records that it was said.

| Key | Meaning |
|---|---|
| `title` | The tab name. Required, not empty. |
| `query` | A GitHub search query. Required. `is:pr` is added when the query has neither `is:pr` nor `type:pr`; without it the host's total would count issues too. `OR` and parentheses work (`is:pr (author:a OR author:b)`): Git Console uses GitHub's advanced search. Several `repo:`, `org:` or `user:` terms list the PRs of any of them (`repo:cli/cli repo:astral-sh/uv`), as in GitHub's plain search; so do several `author:` or `status:` terms. Any other term given twice must hold twice (`label:a label:b`, `involves:a involves:b`): write `(involves:a OR involves:b)` for either. A host without it (an older GitHub Enterprise Server) refuses such a query with an error, never 0 rows. |

A `repo:` with a name from before a rename lists the repo's pull requests.
GitHub's search follows no rename: it gives 0 rows and no error. So the
first page of each search also asks for the repos its query names, in the
same request, and searches by their names now. When GitHub knows none of
them and finds no row, the sync fails with `not_found` and keeps the stored
rows: a wrong name, or a repo this token cannot see. Issue tabs do the same.
The first 50 repos of a query are checked.

A query with `is:issue` or `type:issue` is a config error: a section lists
pull requests. Two sections with the same title (in any case) are a config
error, so `:pr list --section <title>` names one. Two sections with the same query (after whitespace is
collapsed) are a config error. Git Console sends `sort:updated-desc` with a query
that has no `sort:`, so a fetch of several pages sees one stable order; the
key does not include it. The normalized query is the section's cache key: changing a
query starts that section's cache afresh.

Which PRs a section lists comes from GitHub's search index, which can lag
behind by minutes. What each row says (state, CI, review) is read live in
the same answer. So "My failing PRs" can briefly list a PR whose row
already shows green. A sync that is incomplete (over 1,000
results, or pages that moved while read) removes no row: a row it did
not see stays, dim, with how long ago a sync saw it (`[not seen 3h]`).

Defaults:

```toml
[[sections]]
title = "Needs my review"
query = "is:pr is:open review-requested:@me archived:false"

[[sections]]
title = "My PRs"
query = "is:pr is:open author:@me archived:false"

[[sections]]
title = "My failing PRs"
query = "is:pr is:open author:@me status:failure archived:false"

[[sections]]
title = "Involved"
query = "is:pr is:open involves:@me -author:@me archived:false"
```

`gic config import-gh-dash` adds gh-dash's PR and issue sections here
and in `[[issues.tabs]]` (`docs/specs/cli.md`). It never changes a
section, and writes the defaults first into a file that has none.

The section on screen syncs on the schedule of ADR 0015. Another section
shows its cached rows at once when chosen, and syncs then if its data is
older than one interval.

## `[[issues.tabs]]`

The issue tabs (`docs/specs/issues.md`). When the file has
`[[issues.tabs]]`, these replace the default tabs, in this order, as
sections do: to keep a default, copy it.

| Key | Meaning |
|---|---|
| `title` | The tab name. Required, not empty. |
| `query` | A GitHub search query. Required. `is:issue` is added when no word of the query is `is:issue` or `type:issue` (a word in parentheses does not count). `OR`, parentheses and several `repo:`, `org:`, `user:` or `author:` terms work as in sections. `@today` and `@today-<n>d` are read as UTC dates (`closed:>@today-30d`): GitHub's issue search finds no issue for them. |

A query with `is:pr` or `type:pr`, or with `-is:issue` or `-type:issue`,
in parentheses too, is a config error: a tab lists issues. `-is:pr` is
allowed. A read whose answer holds a pull request fails with an error
and changes nothing.
Two tabs with the same title (in any case), or with the same query
(after whitespace is collapsed), are a config error. Git Console sends
`sort:updated-desc` with a query that has no `sort:`. The normalized
query, with `@today` as written, is the tab's cache key: changing a query
starts that tab's cache afresh. `[[sections]]` still refuses an issue
query: a section lists pull requests.

Defaults (the Triage tab comes later):

```toml
[[issues.tabs]]
title = "Assigned"
query = "is:issue is:open assignee:@me archived:false"

[[issues.tabs]]
title = "Reported"
query = "is:issue author:@me archived:false (is:open OR closed:>@today-30d)"

[[issues.tabs]]
title = "Mentioned"
query = "is:issue is:open mentions:@me archived:false"
```

The issues view (`I`, `:issues`) shows these tabs, numbered
from 1 in this order. The tab on screen syncs when the view shows it and
its data is older than a focused poll, on `r`, and on the poll while the
view is on screen; the others sync once when the view opens, so each
tab counts its issues. A rate limit on a tab holds every tab and
section of the account, and the other way round.

## `[issues.triage]`

The issues view's Triage tab (`docs/specs/issues.md`
"Triage"). No key is needed: without them the tab reads my world.

| Key | Meaning |
| --- | --- |
| `repos` | Repos to add (`owner/name`), also outside my world. A repo GitHub does not find is left out, and the log says so |
| `skip` | Repos to leave out |
| `warn_days`, `alert_days` | WAIT warns from this many days (3) and alerts from this many (7). 1 to 3650; `alert_days` not below `warn_days` |
| `window_days` | Rule 3's window (30): someone who is not a member wrote after the last member, and the issue was updated in the last N days. The read itself has no window: it reads the newest 100 open issues a repo, and the newest 100 with the intake label |
| `[issues.triage.repo."owner/name"]` | One repo's rules: `maintainers` (logins that count as members: a private org member can show as `CONTRIBUTOR` or `NONE`), `intake_label` and `needs_info_label` (when the repo's labels do not show them; Git Console looks for `needs-triage`, `triage-needed`, `status: needs triage` and similar, and for `needs-info`, `info-needed`, `more-info-needed`, `needs:response` and similar) |
| `[[issues.triage.replies]]` | Saved replies for `i`, `x`, `c`: `title` and `body`. `{reporter}`, `{repo}` and `{duplicate}` are filled with cleaned names. GitHub's saved replies come after them |

```toml
[issues.triage]
repos = ["ochre_labs/billing"]
skip = ["ochre_labs/sandbox"]
warn_days = 3
alert_days = 7

[issues.triage.repo."ochre_labs/billing"]
maintainers = ["lena-ochre"]
intake_label = "triage"

[[issues.triage.replies]]
title = "Needs a reproduction"
body = "Thanks, {reporter}! Can you share the smallest steps that show it?"
```

## `[aliases]`

Short names for `:` command-bar lines. The first word of a bar line
is replaced by its alias, then the line is parsed as usual:

```toml
[aliases]
mine = "pr list --section 'My PRs'"
rr = "pr list --needs-review"
```

`:mine` runs `pr list --section 'My PRs'`; `:rr --help` shows the help of
`pr list`. Two aliases are built in: `resync` runs `sync --full`,
and `overlap` runs `pr overlap`; an alias of your own with
either name replaces it. Rules, each a config error
when broken:

- A name uses lower-case letters, digits, `-` and `_`.
- A name cannot hide a command (`pr`, `doctor`, `sync`) or `q`/`quit`.
- The line is not empty, and its first word is not another alias: one level
  only, so an alias never loops.

Aliases work in the TUI bar only. The CLI does not read them: a script must
mean the same on every machine.

## `[[scopes]]`

Named scopes. A scope is one filter that every TUI view
applies: the PR list, `:next`, activity, landed, `:ci`, `:overlap`,
`:search`, the views that open from them, the red-main badge and the alerts. Use it to
see only the repos you care about, wherever you go. `S` or
`:scope <name>` chooses one; `:scope off` turns it off.

```toml
[[scopes]]
name = "work"
filter = "acme -acme/dotfiles"

[[scopes]]
name = "oss"
filter = "cli/cli rust-lang/rust"
```

| Key | Meaning |
|---|---|
| `name` | One word, for `:scope <name>` and the top line |
| `filter` | The repos, orgs, people and labels to show, and with `-` to hide |

- Each word names a repo or an org, as you would write it on GitHub:
  `owner/name` is one repo; `acme` (also `acme/*`) is every repo of
  the org or user `acme`. `repo:owner/name` and `org:acme` mean the
  same. A link (`https://github.com/acme/api/pull/7`, with or without
  `https://`), `@acme/api`, `acme/api#7` and `acme/api.git` name the
  repo too, so a pasted one works; the scope keeps it as `acme/api`.
- A repo shows when a word names it and no word with `-` does (`!`
  works as `-`, as in fzf, and is kept as `-`). Words
  without `-` add up: `cli/cli rust-lang/rust` shows both. A scope of
  only `-` words shows everything else: `-noisy-org -acme/dotfiles`.
  A hide always wins.
- Names match whole and in any case, as GitHub's do: `-acme/api` does
  not hide `acme/api-gateway`. `repo:api`, with no `/`,
  matches every repo whose name holds `api`. `|` lists choices in one
  word: `repo:cli/cli|rust-lang/rust`.
- People and bots: `@login`, `author:login`, `actor:login` and
  `author-kind:bot|user`. They mean what they mean in a view's `/`
  filter: `author:` wrote the PR, the issue or the landed commit (the
  PR's author when Git Console knows it, else the commit's), `actor:` acted (an
  event of Activity, the landing in Landed), `author-kind:` is the
  account's type as GitHub gives it, never read from the login, and
  `@login` is the view's own person: who acted in Activity, the author
  elsewhere. A login matches a part, in any case unless you type an
  upper-case letter: `-@dependabot` hides `dependabot[bot]` too.
  `@owner/name` is a repo. `@me`, and `me` whole in `author:` or
  `actor:`, is refused: write your login.
- Labels: `label:bug` means what it means in `/`. It matches a
  part of the name, in any case unless you type an upper-case letter;
  `label:bug|ui` is either; quotes keep spaces: `label:"good first
  issue"`. A scope names 20 labels at most.
- Words of one field add up (`@lena @sam`). Each field, and the repos,
  must hold: `acme @lena -author-kind:bot` shows Lena's rows in acme.
  A row can have many labels, so each `label:` word must hold too, as in
  `/`: `label:bug label:ui` shows the rows with both. A hide always wins.
- What Git Console does not know is not hidden by a hide, and not shown by a
  show: `-author-kind:bot` keeps a row whose author's kind GitHub did
  not give (in Landed: a commit with no PR), `author-kind:user` leaves
  it out and counts it, and so do `-@lena` and `@lena` with a row whose
  author is not known. A deleted account is GitHub's user `ghost`. The
  same holds for a label that is not in a list Git Console did not read whole:
  `-label:wip` keeps the row (`/` leaves it out), `label:wip` leaves it
  out and counts it.
- A term a view has no field for does not apply there, hides nothing,
  and the view says so (`actor:lena does not apply here`): `actor:` in
  the PR lists, `:next`, issues, `:search` and my PRs on `:ci`;
  `author:` in Activity; every people term in the overlap map, in
  Landed's Health and on the default branches of `:ci`.
- `label:` applies where the rows hold their labels:

  | View | `label:` in a scope |
  |---|---|
  | PR list and its tab counts | applies |
  | `:next`, Snoozed, YOUR ISSUES | applies |
  | `:next`, Following | applies: the stored PR's or issue's labels; a change Git Console did not store has none known |
  | Issues and their tab counts | applies |
  | `:ci`, MY PRS and MERGE QUEUE | applies |
  | `:search`, PRs | applies |
  | PR alerts, and those of a change you follow; `outside scope` on a PR you open | applies |
  | `:search`, landed commits | does not apply: `label:bug does not apply to commits` |
  | Activity | does not apply: an event has no labels |
  | Landed, its releases and Health | does not apply: Git Console stores no labels with a landing, and few of their PRs |
  | `:ci`, DEFAULT BRANCHES; the red-main badge and its alerts | does not apply: a label never hides a red main |
  | `:overlap` | does not apply, as `author:`: the map is of PRs that meet, and a label would hide one of them |
  | `:next`, Shipped; Triage | no term of a scope applies, also no repo: Shipped is the count of your own PRs, Triage is one repo |

- A people or label term never hides a red main (founder, 2026-11-24): the
  red-main badge, its alerts, the branches of `:ci`, and Landed's main,
  releases and Health follow the repos and orgs alone.
- A scope only hides rows. It never changes what Git Console syncs, so a scope
  you change shows its rows at once, from the cache.
- An explicit ask wins: a `/` filter with a full `repo:owner/name` (or
  `@owner/name`) the scope does not hold shows that repo, and so does a
  PR opened by number. A `:search` with a full `repo:owner/name` (not
  `-repo:`) searches that repo whatever the scope. The top line then
  says `outside scope <name>`. `:activity --actor LOGIN` shows that
  person whatever the people terms say, and is marked when they leave
  the person out. For a repo outside the scope no term applies; a repo
  in it keeps the people terms. A person in `/` is a part of a name, so
  it is no explicit ask: the scope applies, and the view counts what it
  hides.
- Each view counts what the scope hides (`12 PRs outside scope work`;
  activity, landed and `:ci`: `3 repos outside scope work`; search: `1
  PR, 2 landed commits outside scope work`; under people terms also
  `12 events` and `5 commits`), so a hidden
  PR that waits on you is never lost in silence. Activity's heatmap and
  landed's counts, release lines and red line count only the repos in
  the scope; the heatmap and the counts of events and landings follow
  the people too. `--repo` names one repo, read whatever the scope, and
  marked `outside scope`.
- The red-main badge counts only the default branches in the scope,
  and alerts come only for PRs (by repo, author and labels) and branches
  (by repo) in it. One outside it never alerts, also when the scope later
  grows to hold it. One exception: a PR's labels change, and its repo and
  its author do not. A PR that only a `label:` term keeps out alerts
  once, when a change of its labels lets it into the scope: under
  `-label:wip`, a review request alerts when `wip` goes. When you change
  the scope or turn it off, the PRs it held out count as seen.
- You can also type a scope that has no name: `:scope acme/api`, or the same in
  the `S` picker. Both complete the repos, orgs, people and labels Git Console
  knows, and offer the nearest names for a typo. The last five typed scopes are
  kept per account, and `S` lists them.
- The scope in use is kept per account in the prefs file (above), by
  name for a named scope. If its name leaves the config, or a typed
  scope no longer reads, views show everything and the top line says
  why, in red.
- The CLI and `gic mcp` ignore the scope: a script and an agent must
  mean the same on every machine.

Rules, each a config error when broken: a name is one word without `:`
or `"`, is not `off`, and comes once; a filter is not empty, and each
word names a repo, an org, a person or a label (`is:open` filters PRs,
not your world; `author:me` is refused, write your login).

## `[changes]`

The change flow. Git Console reads the activity (pushes, force pushes,
merges, branch creation and deletion) of the repos in "my world": every
repo with a PR in one of my sections or in the three built-in `:next`
searches, and the repos of what you follow, until it ends (`docs/specs/follow.md`, section 2), plus these:

```toml
[changes]
repos = ["cli/cli", "org/service"]
```

| Key | Meaning |
|---|---|
| `repos` | More repos, as `owner/name`. Anything else is a config error. A repo that was renamed is read, and Git Console says its new name: write it here. GitHub is asked about an old name once a day, since another repo can take it. |

Events are checked every 15 seconds while the terminal is focused, also
without keys. Without focus events, Git Console assumes it is focused. An
unfocused terminal checks every 15 minutes and stops after 30 minutes
without activity. Returning brings old data forward at once. The PR list
sync remains on a 30-second focused schedule. Open PR detail refreshes every
15 seconds while focused. A host delay, a long sync or a rate limit can make
an update take longer.

One world sync reads three repos of my world at a time. At most
three of its requests go at once, and one at a time after a busy minute or
a rate limit (ADR 0008). Its events are a conditional read (about 0.35 s); a repo with
Actions also reads its runs list (about 0.5 to 1 s when GitHub answers "not
modified"; up to 5 pages of about 2 s when it changed, fewer where the rest
stands as stored), and a merge queue's, in a repo that has one. With a dozen repos a quiet sync takes 20 to
45 s; the next one starts as soon as it ends. Activity and Landed show
"updating" while it runs, and STALE only when no world sync started
within two polls (30 s) of the last one's end. Run with
`GIC_LOG=gic_core=debug` to log each repo's reads and their times.

The order of one world sync:

1. The newest events page of every repo. A repo never read goes first,
   then the others by repo ID.
2. For each repo in the same order: the rest of its new pages (at most
   ten in all), then what landed on its default branch and its runs.
   Of a repo never read, first only what landed. Its runs, releases and
   sizes come after every new repo has its landings. Until then
   its CI is not known, and the repo counts as not synced.
   Of a repo never read with more than one new page, the landings of the
   newest page come before its other pages: the first rows show within
   seconds, also in a busy repo.
3. How long each repo keeps CI history (once a day), then the PRs of
   pushes, then older events (the history). A repo's push PRs take at most about 10 s of a sync,
   newest pushes first; the rest wait for the next sync.

The repo that the feed on screen asks for (`--repo`) goes before all
others, with its new pages and its landings, also when you open the feed
while the sync runs. So a repo you just added shows its first events
within seconds, not after the landings of every other repo. A feed on
screen also starts the first sync at once when a repo of
`[changes] repos` was never read; otherwise the first sync starts 20 s
after Git Console connects.

A `--repo` that is not in my world shows no rows: the feed says that Git Console
does not read it. `r` reads it now, with no config and no restart. The repo
then stays in my world for 14 days from that read; to keep it, add it to
`[changes] repos`. A repo that GitHub did not find, or that this account
cannot see, says so, and `r` looks it up again. This is for the terminal only:
a command or an agent does not add a repo to my world.

The newest events show as soon as their page is stored; the rest of a
sync can continue. The sync timestamp and ETag move only after the whole
read succeeds. An unchanged conditional REST read costs no primary rate
limit. Events are kept for 90 days.

Activity opens with the last seven days and at most 2,000 events. Landed
opens with the last 24 hours and at most 500 commits. `G` goes to the
oldest loaded row; its full local date shows in the details below the list.
`m` reads older cached data. If the window has more rows than loaded,
it doubles the row budget, up to 5,000 Activity events or 2,000 landed
commits. Otherwise it extends the window to the next step: one, seven,
14 or 30 days. The selection and `/` filter stay in place. At the row
cap, use `:activity --repo OWNER/NAME --since 30d` or the same flags
with `:landed` to narrow the read. `f` and `/` filter the loaded rows
only; `--repo`, `--actor` and `--type` filter Activity before its row cap.
"New since you looked" has one mark per repo. Leaving Activity
moves the mark only for the repos it showed, up to the newest event
stored when it was read, and never past an event of its window that it
hid (`--actor`, `--type`, `/`, or the scope's people). Events older than
the window, or past the row cap, count as seen, hidden or not. While the
scope's people stop a mark, rows after it stay marked new also when you
saw them, and `gic activity --since last` reads the same marks: the view
then says `10 new, or not seen without the scope` in place of `10 new
since you looked 2h ago`. A look without the scope moves the marks on.
A filter or a scope does not clear new events in other repos.
A feed that comes back after you left it reads the saved marks again.
Landed marks new landings the same way, with its own marks:
a landing is new when Git Console mapped it after you last looked, also when it
landed long before. Leaving Landed moves its marks only for the repos it
showed, and never past a landing that `/`, a tab, Health or the scope's
people hid.
`:landed --since last` shows the landings mapped since you looked, and
`/is:new` keeps the new ones.

Background syncs fetch 30 days of event history. A new cache can need
several syncs: each repo reads at most ten newest pages, then 20 older
pages per sync, with 100 events per page. Older reads continue after a
minute while history is incomplete. The view shows the gap while it
fills. `m` reads the cache; it does not start a separate host fetch.
Activity also accepts `--since 90d` to read retained events. Retention
does not mean that a new cache has fetched all 90 days.

The same sync reads what landed on each repo's default branch (`:landed`): 1 GraphQL point per 100 commits of history when new landings
arrive, 1 point for their PRs, and the Actions runs list (REST, free when
unchanged) while commits landed in the last 30 days; the merge queue's list
too in a repo with queue runs, else every 15 minutes and after a landing. For the release that
holds each commit it reads the repo's releases (1 point; 2 for a repo
without releases) after new landings and every 15 minutes, 1 history
page when a release is new, and one REST compare per new release whose
commit is not on the default branch.


## `[safety]`

```toml
[safety]
read_only = true
agent_writes = false
```

| Key | Values | Default |
|---|---|---|
| `read_only` | `true`, `false` | `false` |
| `agent_writes` | `true`, `false` | `false` |

Read-only mode refuses every write before it is sent: the review
actions (approve, request changes, comment, reply, resolve or unresolve,
re-request a review, draft or ready), merge, close, reopen and CI re-runs. The CLI stops with
`read_only` (exit 8); the TUI says "read-only mode" and opens no dialog.
Reads and dry runs work as before.

`GIC_READ_ONLY=1` does the same (`1`, `true`, `on`, `yes`; `0`, `false`,
`off`, `no` or empty leave it to the config; any other value is a usage
error). The variable can only turn read-only on: `GIC_READ_ONLY=0` does
not unlock a config that says `read_only = true`. `gic doctor` shows
whether writes are off.

Use it for agents that run without a person watching. It stops Git Console's own
writes; it does not stop an agent that has other tools (`gh`, the API)
and a token.

`agent_writes` (founder 2026-10-24): in agent mode
(`docs/specs/cli.md`, "Output"), a CLI write with `--confirm` is refused
with `read_only` (exit 8) before anything is read, unless
`agent_writes = true` or `GIC_ALLOW_WRITES=1`. Dry runs work either way.
`GIC_ALLOW_WRITES` wins over the key in both directions (`1`, `true`,
`on`, `yes`; `0`, `false`, `off`, `no`; empty leaves it to the config;
any other value is a usage error), so `GIC_ALLOW_WRITES=0` turns the key
off for one run. A person in a terminal (no agent variable) is not
asked, and `gic mcp` is not affected: its writes need `--allow-writes`.
Read-only mode wins over both. Set it yourself, never from an agent: an
agent with a shell can set the variable too, so this stops agents that
follow the skill and accidents, not an agent that ignores it.

## `[alerts]`

```toml
[alerts]
on = ["review_requested", "ci_failed_on_mine", "main_red",
      "main_failed", "left_queue", "reverted", "released"]
```

| Key | Values | Default |
|---|---|---|
| `on` | a list of `review_requested`, `ci_failed_on_mine`, `main_red`, `main_failed`, `left_queue`, `reverted`, `released` | all. A list you wrote stays as it is: add the new names to it |

Alerts tell you that something needs you while you are away:
the terminal is unfocused. `on = []`
turns them off. A name this Git Console does not know is a warning, not an
error.

- `review_requested`: a PR asks for your review that did not before.
- `ci_failed_on_mine`: CI fails on one of your PRs that did not fail
  before.
- `main_red`: the newest landed commit of a repo in your world turned
  from green to red (settled CI only; running or unknown CI says
  nothing).
- Of a change you follow (`follow.md`):
  - `main_failed`: main was green, and is red since the change landed.
    Only where the stored runs prove both: when the landing before it has
    no finished run, or main was red by another check, `main_red` alone
    rings for the branch.
  - `left_queue`: it left the merge queue.
  - `reverted`: a commit on main reverted it.
  - `released`: the first stable release holds it, or a prerelease in a
    repo that has only ever published prereleases.

The four of a change you follow come from the log of what you follow
(`follow.md`, section 3), not from what one Git Console remembers: a restart
neither repeats nor loses one. Two Git Console windows on one account share
that log: each event goes to one of them, which judges it by its own scope, its
own `on` and whether you are at its terminal. So with two windows that have
different scopes, an alert can be lost: the one that takes the event stays
quiet, and the other never sees it. What came while Git Console was closed is
one alert at most, which names the first change and counts the rest:
`Git Console: org/api#4809: CI on main fails since it landed, and 2 more`. A
muted or snoozed change, one outside the scope, and one that is on its path
again never alert, and nor does what Git Console does not know. When a change
you follow turns a branch red, the alert names the change, and `main_red` says
nothing of that branch.

For the other three, the first read after Git Console starts, or after an account switch, is the
baseline: nothing alerts until a later read shows something new. A
snoozed PR never alerts, and one that wakes is not new. A PR is known by
its stable ID, so a renamed repo alerts nothing. One alert per read: the first item and how
many more, in Git Console's words, with refs only (no titles: lock screens show
the text).

To see a new review request while away, Git Console reads `:next`'s three
searches on its own every 10 minutes when `review_requested` or
`ci_failed_on_mine` is on: three searches per round (about 3 GraphQL
points, a little more when the list reads workflows that wait for
approval), no PR details. A rate-limit hold or a backoff waits the round
as it waits the sections. Each kind is judged by its own search: a
search that is never complete (an SSO org hides some PRs) still alerts
on new PRs, and a PR one read left out does not alert again when it is
back. A search that read every page and missed only the PRs that an
organization hides (SAML SSO, OAuth-app rules, an IP allow list) counts as complete here:
a PR asked again after it left alerts. `r` in `:next` while such a round runs syncs with details right
after it, and an open `:next` refreshes its searches at the focused
30-second target, with the details that can have changed (ADR 0015).
Each round keeps the existing cap of 30 PR details. `main_red` reads what the red-main badge and
`:ci` read, by their rule: the newest landed commit with settled CI
among each repo's newest 20 of the last 30 days (200 when all 20 still
run), so a quiet repo's first red alerts too. A commit that is red again
after its CI ran again does not alert again. With `main_red` or one of
the four of a change you follow on, my world keeps syncing at the away pace
(every 15 minutes). Both go on until no key came for 8 hours; then Git Console
waits for you, as it does without alerts after 30 minutes.

How the terminal is told is in `docs/specs/terminals.md`.

## Update notice (no key)

Once a day, the TUI asks GitHub whether a newer Git Console was released: one GET of
`https://api.github.com/repositories/1518239607/releases/latest` (the ID of
Git Console's repo, which a rename keeps),
with no token, no cookie and no identifiers. The result and its time are
in `<state dir>/update-check.json`; a start within 24 hours sends nothing.
A failed check also waits a day.

A newer release shows in the header for a few seconds (never over a failure),
and as a line on the terminal after the TUI quits. Pre-releases are never
offered. Git Console never updates itself. The words follow how Git Console was
installed:

| Install | Git Console knows it from | After quit |
|---|---|---|
| Homebrew | the binary is below a `Cellar` | `brew upgrade git-console` |
| Shell installer (macOS, Linux) | the installer's receipt | `curl --proto '=https' --tlsv1.2 -LsSf https://github.com/git-console/git-console/releases/download/v<new>/git-console-installer.sh \| sh` |
| An installer on Windows | the installer's receipt | `powershell -ExecutionPolicy Bypass -c "irm https://github.com/git-console/git-console/releases/download/v<new>/git-console-installer.ps1 \| iex"` |
| Anything else, or Git Console cannot tell | | the release page |
| Any, when Git Console's repo has another name now | GitHub's answer | the release page under the new name |

These are the commands that the release notes give. The header says
"quit to see the update command" for an installer, as the command does
not fit in 80 columns.

The receipt is the file the installer writes:
`${XDG_CONFIG_HOME:-~/.config}/git-console/git-console-receipt.json`, or
`%LOCALAPPDATA%\git-console\git-console-receipt.json` on Windows
(`%XDG_CONFIG_HOME%` first, if set). It counts only if it names Git Console's
repository, the running version, and the folder the running binary is in. So a
`cargo install` or an archive copy of another version over the same path, an
older receipt, or an install with `GIT_CONSOLE_DISABLE_UPDATE=1` or
`GIT_CONSOLE_UNMANAGED_INSTALL` (no receipt) gets the release page. Both
installers write the same receipt, so on Windows Git Console cannot tell them
apart; it gives the PowerShell command, which works on every Windows.

The command installs where the installer would install now:
`GIT_CONSOLE_INSTALL_DIR`, else `CARGO_DIST_FORCE_INSTALL_DIR`, else
`CARGO_HOME`, else `~/.cargo` (`%USERPROFILE%\.cargo` on Windows). It
never reads the old receipt, and Git Console never puts a folder from the
receipt into the command. So the command is given only when that folder
is the receipt's folder. An install to another folder (for example with
`GIT_CONSOLE_INSTALL_DIR=/opt/gic`, or with a `CARGO_HOME` that is not set now)
gets the release page: the command would install a second copy, and
this one would keep running. Set the same variable again, and the
command is given.

Off with `GIC_NO_UPDATE_NOTIFIER` or `DO_NOT_TRACK` (any value but empty
or `0`), and in CI (`CI`, `BUILD_NUMBER` or `RUN_ID` set). The CLI, JSON,
`gic mcp` and agent mode never check.
