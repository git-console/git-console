# The demos

The README's GIFs and the launch videos are recorded from the real app
with demo data (NEX-390). No frame shows a real account, repo or person.

## How it works

1. **Takes.** `shots::demo` (`crates/tui/tests/shots/demo.rs`) drives the
   real `App` with keys, at a fixed time. The scripted session of
   `ngt demo` (`crates/core/src/demo/`) answers each request from a
   demo world in the org `ochre-labs`. Each key
   press writes a frame as JSON cells, in the Cendre theme, dark and
   light. Named frames are the ones the films show. The normal test
   suite runs the takes too, without writing, and checks each named
   frame: a changed key or view fails a test.
   Each take is 120x35; `<take>_wide` is the same at 156x35, with the
   preview beside the rows, for the 16:9 films.
2. **Films.** `films.js` lists each film as beats: a named frame of a
   take, how long it stays, its caption. The frames on the way to it
   play one key at a time, and their keys show as key caps. A beat's
   `focus` is where the camera goes, and its `spot` stays bright while
   the rest dims. Both name rows by the words in them, so a moved row
   does not break a film, and lost words stop the recording.
3. **Studio.** `studio/` draws a film at any time `t`: the frame in a
   window on a backdrop, the key caps and the caption. Its fonts are in
   `studio/fonts/` (SIL OFL 1.1), so it sends no request.
4. **Recording.** `record.mjs` opens the studio in headless Chrome,
   takes one picture per frame, and encodes GIFs with gifski and MP4s
   with ffmpeg.

| Film | For | Format |
|---|---|---|
| `hero` | the README, at the top | GIF, 1800×1140 (shown at 900), about 25 s, loops |
| `next`, `landed`, `review` | the README, one per job | GIF, 1800×1140, 13 to 17 s |
| `follow` | the lead film: "It merged. Did it ship?" | 1920×1080 MP4, about 30 s |
| `film` | the release post, YouTube, X: review, merge, follow, agents | 1920×1080 MP4, about 43 s |
| `red`, `fresh` | a post on its own: one question, one answer | 1920×1080 MP4, 16 to 19 s |
| `preview` | the repository's social preview (Settings > General) | 1280×640 PNG, one picture |
| `social` | X, Bluesky, Mastodon | 1080×1080 MP4 (`--extra format=vertical`: 1080×1920) |

## Record

You need Rust (for the takes), Google Chrome (or
`CHROME=<path to a Chromium>`), Node 20 or later, ffmpeg and gifski
(`brew install ffmpeg gifski`).

```sh
cd docs/demo
npm install                        # playwright-core, pinned
node record.mjs --takes            # the takes, then the label and privacy checks
node record.mjs hero next landed review --gif --publish
node record.mjs preview --png --publish
node record.mjs film follow --stills   # one picture per beat, on one sheet
node record.mjs film follow --mp4 --mode dark
node record.mjs social --mp4 --mode dark
node record.mjs social --mp4 --mode dark --extra format=vertical
```

`--publish` copies the GIFs and the picture to `media/`, which the
README shows. The films record dark unless you pass `--mode light` (or
`dark,light`). Videos and frames stay in `out/` (not in git). Record
again after each change to a view the films show, and after the rename
(NEX-7).

To watch a film while you edit it:

```sh
node record.mjs --serve
# http://127.0.0.1:5173/studio/index.html?film=hero&mode=dark&play
```

Add `&nocaptions` or `&nokeys` to see a film without them.

## Rules

- Demo data only. The demo world uses logins that do not exist on
  GitHub. `record.mjs` stops when a take or `films.js` shows an
  `owner/repo` outside `ochre-labs`, a `repo#N` of another repo, a
  `github.com/` path, or a name from `NGT_DEMO_DENY` (comma-separated)
  or your git user. Set `NGT_DEMO_DENY` to your login before you
  record. The check is a last guard, not a proof: read the frames.
- Captions say what a viewer sees, in a few words. They are drafts
  until the founder writes them.
- One film tells one story, and each beat makes one point. Do not tour
  the views. Open on the question a viewer has, not on the tool.
- Text must read on a phone. Use `view`, `focus` and the 120 column take
  where the wide one is too small. Look at the `--stills` sheet first.
- Hold each screen long enough to read: 2.5 to 3.5 s for a view, more
  for a busy one. Readers' most common complaint about demo GIFs is
  "too fast".
- The README shows each film once, dark, in a plain `<img>` with a
  repo-relative `src`. No `<picture>` with a light and a dark source:
  GitHub rewrites and links a plain `<img>` (and adds its pause button
  for animated images) but passes a `<picture>` through as written, and
  its iOS and Android apps did not show those GIFs. The films draw their
  own backdrop, so a dark film reads on a light page too.
- Keep each README GIF well under 10 MB (GitHub's limit). Check the
  sizes after `--publish`.
- The words in `HANDS` (the agent screen) show only what the
  demo world holds. Change one, change the other.
- A new view in a film needs a take label in `shots::demo` and a beat
  in `films.js`. The labels are the contract between the two.
