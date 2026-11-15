# 0033. A media pipeline for the demo GIFs and films

Date: 2026-11-14
Status: Accepted 2026-11-14. The founder chose the pipeline, scripted
demo data, the Cendre theme, the backdrop, captions and key caps for
the launch README and videos (NEX-390).

## Context
The README needs GIFs and the launch needs videos that show ngt's views
with data that is not real. VHS (`docs/demo/demo.tape`) recorded a live
`ngt` in a terminal: it could show only what a real account holds, and
the founder's account holds private repos. A frame must never show a
real account, repo or person.

## Decision
- **Takes from the test harness.** `shots::demo` in
  `crates/tui/tests/render.rs` drives the real `App` with keys and
  answers each request from a scripted demo world. Each frame is
  written as JSON cells. This adds no Rust dependency. The takes also
  run, without writing, in the normal test suite, so a changed key or
  view fails a test.
- **A studio page and a recorder for media only.** `docs/demo/studio/`
  draws the frames in a window on a backdrop, with captions and key
  caps. `docs/demo/record.mjs` opens it in headless Chrome through
  `playwright-core` (pinned, with its lockfile, only under
  `docs/demo`), takes one picture per frame, and encodes GIFs with
  gifski and MP4s with ffmpeg. None of it is part of the build, the
  release or CI; only the person who records needs Node, Chrome, gifski
  and ffmpeg.
- **Local fonts.** JetBrains Mono 2.304 and Inter 4.1 (SIL OFL 1.1,
  licences beside them in `studio/fonts/`), so a recording sends no
  request and every box-drawing glyph has the cell width.
- **GIFs in the repo.** The README shows `docs/demo/media/*.gif`,
  1800 px wide (shown at 900), each well under GitHub's 10 MB limit.
  GitHub does not autoplay an MP4 in a README, so the README uses GIFs.
- **One dark GIF per film, in a plain `<img>`** (amended 2026-11-15).
  The README first chose a light or a dark GIF with `<picture>` and
  `prefers-color-scheme`. GitHub passes a `<picture>` through
  unprocessed, with its relative paths, and the GitHub iOS and Android
  apps did not show those GIFs. A plain `<img>` is rewritten and linked
  as any README image, and gets GitHub's pause button. The films draw
  their own backdrop, so the dark film fits a light page.
  Videos stay out of git.

## Consequences
- Each change to a view that a film shows needs the takes and media
  recorded again (`node record.mjs --takes`, then the films).
- The rename (NEX-7) needs every recording made again.
- Each recording adds about 15 MB of GIFs to the history.
- Chrome is the system's Chrome, not pinned: two machines can draw a
  pixel differently. The frames' text and colours come from the takes.
