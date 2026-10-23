# 30. The diff view: layout, colour, navigation, threads (2026-10-23)

For NEX-205, NEX-33, NEX-177, NEX-206 and NEX-61. Evidence strength: **H**
is a primary source (docs, code, or an issue with counts), **M** a
secondary one, **L** an opinion. Counts are GitHub's reaction totals,
read on 2026-10-23.

## 1. How the best diff views work

| Tool (stars) | Layout | Colour | Keys |
|---|---|---|---|
| hunk (9.7k) | `auto` picks split at 160 or more diff columns, measured after side panes; file sidebar; notes beside their rows. **H** [layout](https://github.com/modem-dev/hunk/blob/main/website/src/content/docs/docs/configure/layout-and-display.md), [responsive.ts](https://github.com/modem-dev/hunk/blob/main/packages/hunk/src/ui/lib/responsive.ts) | Shiki themes; a `terminal` theme reads the 16-colour palette. **H** | `[` `]` hunk, `,` `.` file, `0`/`1`/`2` auto, unified, split, `w` wrap, `/` search. **H** [keys](https://raw.githubusercontent.com/modem-dev/hunk/main/docs/keybindings.md) |
| tuicr (3.4k) | Side-by-side or unified (`:diff`); file tree with filters. | 24 themes. | `[` `]` hunk, `{` `}` file, `r` file reviewed, `m`/`M` comment, Enter expands context, `:o{N}` old line. **H** [README](https://github.com/agavra/tuicr) |
| revdiff (936) | Tree and diff; a collapsed mode. | Line backgrounds; word changes a brighter overlay. | `[` `]` hunk, `n`/`p` file, `Space` reviewed, `w` wrap with `↪`. **H** [README](https://github.com/umputun/revdiff) |
| delta (32.6k) | Unified; side-by-side on a flag only. | A line background behind syntax colour on added lines; emphasised changed words; `true-color auto`. **H** [help](https://dandavison.github.io/delta/full---help-output.html) | `n`/`N` with `--navigate`. |
| difftastic (26k) | Side-by-side; one column for add-only or remove-only files. **H** [man](https://man.archlinux.org/man/difft.1.en) | Foreground only, bold new tokens. | Not interactive. |
| critique (1.3k) | Split from 100 columns; pure add or delete stays unified. **H** [getViewMode](https://github.com/remorses/critique/blob/main/cli/src/diff-utils.ts) | Theme picker. | `p` fuzzy file switch. |
| lazygit (83k) | Unified; wraps focused diffs by default. **H** [Config.md](https://github.com/jesseduffield/lazygit/blob/master/docs/Config.md) | git's colours. | `{` `}` context −/+, `Ctrl-W` whitespace. **H** |
| Gerrit | File list with comment counts and a reviewed box. **H** [review UI](https://gerrit-review.googlesource.com/Documentation/user-review-ui.html) | | `Shift+N` next thread, also into the next file; `Shift+M` reviewed, next file. **H** |
| Reviewable | Revisions × files matrix. **H** [files](https://docs.reviewable.io/files.html) | | `j` next unreplied, `⇧J` next unresolved discussion. **H** [reviews](https://docs.reviewable.io/reviews.html) |

`[`/`]` for hunks is the common choice (hunk, tuicr, revdiff), and ngt
uses it. Every review-first tool has a "next comment" key and a "mark
reviewed" key.

## 2. What users ask for

| Ask | Evidence |
|---|---|
| Hide whitespace as a user default | GitHub discussion [#5486](https://github.com/orgs/community/discussions/5486): 449 votes. **H** |
| Comment marks on files; a comments panel with a filter | "Files changed" feedback [#163932](https://github.com/orgs/community/discussions/163932): 99 and 210 votes. **H** |
| Light and dark detection | delta [#447](https://github.com/dandavison/delta/issues/447): 51. **H** |
| Wrap long lines | delta [#299](https://github.com/dandavison/delta/issues/299): 40; lazygit [#1113](https://github.com/jesseduffield/lazygit/issues/1113): 43. **H** |
| Split by width | delta [#359](https://github.com/dandavison/delta/issues/359): 32 (most users pick 160 columns); [#2083](https://github.com/dandavison/delta/issues/2083): 18; Zed [#40014](https://github.com/zed-industries/zed/pull/40014): 124; gitui [#1294](https://github.com/gitui-org/gitui/issues/1294): 25. **H** |
| Unified in split-only tools | diffview [#39](https://github.com/sindrets/diffview.nvim/issues/39): 43; octo [#315](https://github.com/pwntester/octo.nvim/issues/315): 22. **H** |
| Threads in the review tool | tuicr [#337](https://github.com/agavra/tuicr/issues/337): 31; vscode-pr [#339](https://github.com/microsoft/vscode-pull-request-github/issues/339): 42. **H** |
| Changes since my last review | vscode-pr [#363](https://github.com/microsoft/vscode-pull-request-github/issues/363): 28. **H** |
| Continuation rows keep the gutter blank | tuicr [#446](https://github.com/agavra/tuicr/issues/446): 3. **H** |

## 3. Split, wrap and whitespace (NEX-177)

- **Split:** hunk splits at 160 diff columns, critique at 100; difftastic
  and critique keep add-only or remove-only files unified. delta wraps
  split lines at most twice (`↵`, `↴`). tuicr places comments wrongly in
  split ([#118](https://github.com/agavra/tuicr/issues/118)): keep threads
  under their row across the full width. **H**
- **Wrap:** off in hunk, tuicr, revdiff, tig; on in lazygit and in delta's
  split mode. `↪` (U+21AA) is not East Asian Ambiguous; `…` is. **H**
- **Whitespace:** GitHub `?w=1`, remembered per PR. Gerrit moved its
  default from "all" to "leading and trailing", because "all" treats `abc`
  and `a b c` as equal. GitLab hid comments on whitespace-only files
  ([#419266](https://gitlab.com/gitlab-org/gitlab/-/issues/419266)).
  difftastic users complain that hidden whitespace hid real Python changes
  ([#587](https://github.com/Wilfred/difftastic/issues/587)). **H** REST
  `pulls/{n}/files` has no whitespace option, so ngt would have to re-diff
  both sides itself: a diff crate, so an ADR. **L**

## 4. A PR's structure (NEX-33)

Reviewable counts files to review and unresolved discussions; Gerrit
counts comments per file; GitHub's file tree marks comments (99 votes).
No request for a commits → files → threads tree was found, and force
pushes make per-commit views unreliable. **M**

## Decisions (founder, 2026-10-23)

1. **Threads in the diff (NEX-205):** each thread folded under its line,
   Enter opens it; `n`/`N` next and previous open thread across files, as
   in the PR view; "next unviewed file" moves to `u`.
2. **`:xray pr` (NEX-33):** the full tree as planned: PR → commits → files
   → threads, with open-thread counts.
3. **Split and wrap (NEX-177):** split from 160 diff columns, add-only or
   remove-only files unified, `s` cycles auto, unified, split. Wrap on by
   default, `w` toggles, saved per account; `↪` and a blank gutter on
   continuation rows.
4. **Context (NEX-206):** a row per gap ("⋯ 39 unchanged lines · fn
   name"); Enter on it, or `e`, shows 20 more lines; `E` the whole file.
5. **Line colour (NEX-61):** a dim background behind changed lines and a
   stronger one on changed words, only with true colour and a known
   background; else the NEX-155 look.
6. **Whitespace:** not now. If built: show by default, a toggle and a
   config default, Gerrit's "leading and trailing" mode, and a note of
   what is hidden; never hide a thread.
