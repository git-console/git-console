# The review-queue list: UX research and decisions

Date: 2026-09-24. For NEX-11. Sources read at gh-dash `1b14dd9`, cli/cli
`b6770c8`, k9s `de93995`, lazygit `5fcbdad`.

## What other tools do
- gh-dash: sections with `is:open review-requested:@me`; columns state, title,
  comments, review, CI, lines, updated, created; Nerd Font glyph headers;
  users cannot decode the symbols (#44); refetch every 30 min; the age
  formatter rounded 12–23 h up to "1d" (#766). https://github.com/dlvhdr/gh-dash
- gh `pr status`: glyph plus word (`✓ Checks passing`, `× 2/5 checks failing`,
  `- Checks pending`, `No checks`). https://github.com/cli/cli/blob/trunk/pkg/cmd/pr/shared/display.go
- lazygit: plain Unicode CI glyphs with words; loads PR state from a cache file
  so it shows in the first frame. https://github.com/jesseduffield/lazygit
- k9s: `<none>` vs `<unknown>` placeholders; right-aligned ages; hides columns
  that carry no information; keeps the last rows when the connection drops.
  https://github.com/derailed/k9s
- None of the tools tells "empty after a good sync" from "never synced".

## Accessibility
- Colour is never the only cue (WCAG 1.4.1); `NO_COLOR` turns colour off
  (https://no-color.org); the 16 ANSI colours follow terminal themes (k9s #1234).
- `● ○ – ↓ …` are East Asian "Ambiguous" width; the ascii set avoids them.

## Decisions (founder, 2026-09-24)
- Layout: one-line rows. CI and review glyph columns, repo, `#`, title (grows),
  author, updated age; at 140+ columns also labels, comments and created age.
  Bots as `(renovate)`, drafts as `[draft]`, deleted authors as `(deleted)`.
- Sort: recently updated first.
- Stale mark: after two missed polls (2 min at 60 s) or any failed attempt.

## Accuracy rules applied
- `?` means not fetched; `–` means the host reported none.
- No count and no "nothing waiting" before a successful sync.
- After a failure, old rows stay with "STALE: data from … ago" and the status
  line names the failure, its time and the data's age.
- Ages truncate, never round up; "just now" under a minute.
- Host text is cleaned of control characters before it is drawn.

## Measured on the founder's account (2026-09-24)
- 21 PRs. The cache matched a fresh GitHub query on repo, number, state, CI,
  review decision and draft flag for every PR.
- First frame: warm start 16 ms with the full cached list; fresh start ~60 ms
  ("Fetching from github.com…"). A freshly built binary's first launch on
  macOS takes ~1.1 s for any command (OS scan), not counted.
