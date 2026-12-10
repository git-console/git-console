// The films: each is a list of beats over the takes that
// `crates/tui/tests/render.rs` (`shots::demo`) records.
//
// A beat shows the frame named `at` for `hold` seconds. The frames
// between the previous beat's frame (or `from`) and this one play
// first, one key at a time, and their keys show as key caps. A beat on
// another take than the one before cuts to its frame. `cap` is the
// caption, `focus` ([row0, row1, col0, col1], in cells) marks a part of
// the screen. `card` and `end` beats are title and end cards; `hand`
// beats draw a screen from HANDS below.
//
// The words are drafts: the founder writes the final ones.

var FILMS = {
  // README hero: a loop of the main jobs. It opens on the PR sections
  // (what `ngt` opens), already drawn from the cache, and ends on the same frame, so the loop has
  // no jump.
  hero: {
    format: "readme",
    take: "hero",
    poster: "next",
    beats: [
      { at: "start", hold: 2.8, cap: "Your PR sections, drawn in milliseconds from the local cache  ·  <em>b</em> marks a bot" },
      { at: "next", hold: 3.4, cap: "<em>:next</em>  what waits on you, and why" },
      { at: "pr", hold: 3.0, cap: "One PR: checks, reviews, threads, what is new" },
      { at: "diff", hold: 3.0, cap: "The diff, with each thread under its line" },
      { at: "landed", hold: 3.4, cap: "<em>:landed</em>  what merged on main, its CI and release" },
      { at: "ci", hold: 3.0, cap: "<em>:ci</em>  what is red in your work, and since when" },
      { at: "search", hold: 2.8, cap: "<em>:search</em>  PRs, comments and commits in the cache, offline" },
      { at: "end", hold: 1.6 },
    ],
  },

  // README clip 1: what waits on you.
  next: {
    format: "readme",
    take: "next",
    poster: "next",
    beats: [
      { at: "start", hold: 1.8, cap: "Your PR sections  ·  <em>b</em> marks a bot" },
      { at: "next", hold: 3.4, cap: "<em>:next</em>  every PR that needs you, with the reason" },
      { at: "pr", hold: 3.0, cap: "Open one: CI, reviews, threads, what is new since you looked" },
      { at: "xray", hold: 2.2, cap: "<em>T</em>  the x-ray: every version of the PR" },
      { at: "xray2", hold: 3.2, cap: "<em>T</em>  the x-ray: every version of the PR" },
    ],
  },

  // README clip 2: what landed, and when main turned red.
  landed: {
    format: "readme",
    take: "landed",
    poster: "red",
    beats: [
      { at: "start", hold: 1.2 },
      { at: "landed", hold: 3.4, cap: "<em>L</em>  what landed on main, with its CI and release" },
      { at: "red", hold: 2.6, cap: "<em>n</em>  the next red landing: here Tests first failed" },
      { at: "runs", hold: 2.6, cap: "Its workflow runs" },
      { at: "log", hold: 3.6, cap: "The failed job's log, at its first error" },
    ],
  },

  // README clip 3: review without the browser.
  review: {
    format: "readme",
    take: "review",
    poster: "diff",
    beats: [
      { at: "start", hold: 1.0 },
      { at: "pr", hold: 2.2, cap: "One PR" },
      { at: "diff", hold: 3.2, cap: "<em>d</em>  the diff: word changes, syntax colour, threads" },
      { at: "thread", hold: 2.6, cap: "<em>n</em>  the next open thread" },
      { at: "approve", hold: 3.4, cap: "<em>v</em>  approve: ngt shows what it sends, and asks first" },
      { at: "cancelled", hold: 1.2, cap: "<em>v</em>  approve: ngt shows what it sends, and asks first" },
    ],
  },

  // The launch film: for the release post, YouTube and X. Problem, the
  // queue, the flow after the merge, agents, trust.
  film: {
    format: "film",
    beats: [
      { card: ["Agents open more pull requests", "than people can <em>review</em>."], hold: 2.8 },
      { card: ["<em>Follow</em> a change,", "from review to release."], hold: 2.6 },
      { take: "hero_wide", at: "start", hold: 3.2, cap: "Your PR sections, drawn in milliseconds from a local cache  ·  <em>b</em> marks a bot" },
      { take: "hero_wide", at: "next", hold: 3.6, focus: [9, 29, 0, 94], cap: "<em>:next</em>  what waits on you, and why" },
      { take: "hero_wide", at: "pr", hold: 3.2, focus: [8, 25, 0, 124], cap: "Checks, reviews, threads, and what is new since you looked" },
      { take: "next_wide", from: "pr", at: "xray2", hold: 3.2, focus: [8, 24, 0, 124], cap: "<em>T</em>  the author force pushed: the versions of the PR" },
      { take: "review_wide", at: "diff", hold: 3.0, focus: [8, 30, 36, 156], cap: "<em>d</em>  word changes, and threads under their lines" },
      { take: "review_wide", at: "approve", hold: 3.0, focus: [10, 28, 30, 130], cap: "<em>v</em>  ngt shows what it sends, and asks first" },
      { take: "tour_wide", at: "activity", hold: 3.0, cap: "<em>A</em>  what happened in your repos since you looked" },
      { take: "landed_wide", at: "landed", hold: 3.4, focus: [8, 28, 0, 94], cap: "<em>L</em>  merged: its CI, and the release that holds it" },
      { take: "follow_wide", from: "start", at: "chosen", hold: 3.2, focus: [9, 26, 0, 94], cap: "<em>F</em>  what you follow, off track first" },
      { take: "follow_wide", at: "pr", hold: 3.2, focus: [8, 31, 0, 106], cap: "Reviewed and merged. Its CI on main failed." },
      { take: "landed_wide", at: "red", hold: 2.4, focus: [11, 26, 0, 94], cap: "<em>n</em>  the first landing that failed after the last green run" },
      { take: "landed_wide", at: "log", hold: 3.2, focus: [8, 26, 0, 92], cap: "The failed job, opened at its first error" },
      { take: "hero_wide", at: "ci", hold: 3.0, focus: [8, 26, 0, 94], cap: "<em>:ci</em>  what is red in your work, and since when" },
      { take: "hero_wide", at: "search", hold: 3.0, focus: [8, 26, 0, 94], cap: "<em>:search</em>  PRs, comments and commits in the cache, offline" },
      { take: "tour_wide", at: "theme", hold: 2.6, cap: "Your terminal's colours, or a built-in theme" },
      { hand: "shell", at: "start", hold: 4.2, cap: "The same data for your scripts" },
      { hand: "agent", at: "start", hold: 4.6, cap: "<em>ngt mcp</em>  and for your agents" },
      { card: ["No telemetry. No config.", "Writes ask first."], hold: 3.0 },
      { end: true, sub: "Follow a change, from review to release. For you and your agents.", cmd: "gh auth login && ngt", hold: 3.6 },
    ],
  },

  // One question each, about 20 s, for a post on its own.
  red: {
    format: "film",
    take: "landed_wide",
    beats: [
      { at: "start", hold: 1.6, cap: "Main is red. Which landing broke it?" },
      { at: "landed", hold: 4.0, focus: [8, 28, 0, 94], cap: "<em>L</em>  what landed on main, with its CI" },
      { at: "red", hold: 4.2, focus: [11, 26, 0, 94], cap: "<em>n</em>  the first landing that failed after the last green run" },
      { at: "runs", hold: 2.6, focus: [8, 20, 0, 80], cap: "<em>C</em>  its workflow runs" },
      { at: "log", hold: 4.6, focus: [8, 26, 0, 92], cap: "<em>⏎</em>  the failed job, opened at its first error" },
      { end: true, sub: "From a red main to the first error. Six keys.", hold: 2.6 },
    ],
  },
  fresh: {
    format: "film",
    take: "next_wide",
    beats: [
      { at: "start", hold: 1.6, cap: "The author force pushed. What happened to your review?" },
      { at: "next", hold: 4.2, focus: [9, 29, 0, 94], cap: "<em>:next</em>  what waits on you, and why" },
      { at: "pr", hold: 3.0, cap: "<em>⏎</em>  one PR: checks, reviews, threads" },
      { at: "xray", hold: 2.4, cap: "<em>T</em>  every version of the PR" },
      { at: "xray2", hold: 4.6, focus: [8, 24, 0, 120], cap: "Your thread, on the version you read" },
      { end: true, sub: "A force push does not lose your review.", hold: 2.6 },
    ],
  },
  // One change after its merge: Following, its path, the failed run on
  // main, its log, and Shipped.
  follow: {
    format: "film",
    take: "follow_wide",
    beats: [
      { card: ["It merged.", "<em>Did it ship?</em>"], hold: 1.7 },
      { at: "start", hold: 2.6, cap: "Your review queue holds only open PRs" },
      { at: "chosen", hold: 4.0, focus: [9, 26, 0, 94], cap: "<em>F</em>  what you follow, off track first" },
      { at: "pr", hold: 4.0, focus: [8, 31, 0, 106], cap: "Reviewed and merged. Its CI on main failed." },
      { at: "runs", hold: 2.6, focus: [8, 20, 0, 80], cap: "<em>.</em>  go to its CI runs on main" },
      { at: "log", hold: 3.6, focus: [8, 26, 0, 92], cap: "<em>⏎</em>  the failed job, at its first error" },
      // Past the steps back: the PR view marks its review new there,
      // since the world's times moved with the take's clock.
      { from: "back", at: "shipped", hold: 3.4, cap: "<em>4</em>  Shipped: what is released, what is not" },
      // No close-up: the outcome, at the right, is what the words say.
      { at: "mine", hold: 3.2, cap: "This change is not in a release yet" },
      { end: true, sub: "Follow a change, from review to release.", hold: 2.6 },
    ],
  },
  // How it feels. Plays the keys at a steady pace; it measures nothing.
  // The numbers in its words are from the README.
  speed: {
    format: "film",
    take: "speed_wide",
    beats: [
      { at: "start", hold: 1.2, cap: "Every view comes from a local cache" },
      { at: "ci", step: 0.2, hold: 1.2, cap: "No spinners between views" },
      { at: "next", step: 0.12, hold: 2.4, cap: "A key is on the screen in under 5 ms (p95, release build)" },
      { end: true, sub: "Your pull requests, as fast as your keys.", hold: 2.4 },
    ],
  },

  // The social cut: 15 s, square or vertical (format=vertical).
  social: {
    format: "square",
    take: "social",
    beats: [
      { card: ["What waits on <em>you</em>,", "across every repo?"], hold: 2.0 },
      { at: "next", from: "start", hold: 3.4, cap: "Every PR that needs you, and why" },
      { at: "landed", hold: 3.2, cap: "What landed on main, and when it turned red" },
      { at: "diff", hold: 3.0, cap: "Review in the terminal" },
      { end: true, sub: "In the terminal.", hold: 2.8 },
    ],
  },
};

// Screens drawn by hand for the film: the CLI and an agent. They show
// only what the demo world (`crates/core/src/demo/world.rs`) holds: change one, and
// change the other.
var HANDS = {
  shell: {
    cols: 120,
    rows: 35,
    // The demo world's queue, exactly as this jq prints it (field names
    // as in `ngt schema next`). The snoozed PR is left out, as in the tab.
    lines: [
      [["muted", "$ "], ["fg", "ngt next | jq -r '.items[] | select(.snoozed|not) | \"\\(.repo)#\\(.number)  \\(.lane)  \\(.reasons|map(.code)|join(\",\"))\"'"]],
      [["fg", "ochre-labs/api-gateway#4812  "], ["warn", "waiting_on_me  "], ["muted", "review_requested,re_review,threads_wait_on_me"]],
      [["fg", "ochre-labs/billing#1204  "], ["warn", "waiting_on_me  "], ["muted", "review_requested,re_review"]],
      [["fg", "ochre-labs/infra#311  "], ["warn", "waiting_on_me  "], ["muted", "review_requested"]],
      [["fg", "ochre-labs/api-gateway#4807  "], ["warn", "waiting_on_me  "], ["muted", "review_requested"]],
      [["fg", "ochre-labs/mobile-ios#2210  "], ["warn", "waiting_on_me  "], ["muted", "review_requested"]],
      [["fg", "ochre-labs/web-app#9921  "], ["warn", "waiting_on_me  "], ["muted", "review_requested"]],
      [["fg", "ochre-labs/web-app#9935  "], ["alert", "your_move  "], ["muted", "changes_requested_on_mine"]],
      [["fg", "ochre-labs/api-gateway#4790  "], ["alert", "your_move  "], ["muted", "main_red_since"]],
      [["fg", "ochre-labs/api-gateway#4809  "], ["alert", "your_move  "], ["muted", "main_failing"]],
      [["fg", "ochre-labs/infra#318  "], ["accent", "merging  "], ["muted", "in_merge_queue"]],
      [["fg", "ochre-labs/billing#1212  "], ["good", "ready_to_merge  "], ["muted", "ready_to_merge"]],
      [],
      [["faint", "# The grammar of the : bar. JSON when piped, stable IDs, host text tagged untrusted."]],
      [],
      [["muted", "$ "], ["fg", "█"]],
    ],
  },
  agent: {
    cols: 120,
    rows: 35,
    lines: [
      [["faint", "── agent session ─────────────────────────────────────────────────────────────────────────────────────────────────────"]],
      [],
      [["accent", "> "], ["fg", "What broke main in api-gateway today, and is anything waiting on me?"]],
      [],
      [["muted", "  tool  "], ["accent", "landed"], ["faint", "  { repo: \"ochre-labs/api-gateway\", since: \"1d\" }"]],
      [["muted", "  tool  "], ["accent", "next"], ["faint", "    { limit: 10 }"]],
      [],
      [["fg", "  Main has been red for 2 h. "], ["alert", "Tests"], ["fg", " first failed at the landing of "], ["accent", "#4790"], ["fg", " \"Bump the TLS crate to 0.24\"."]],
      [["fg", "  It is the only change between the last green commit, ae3511d, and the first red run."]],
      [],
      [["fg", "  6 PRs wait on your review. Two have news since you looked:"]],
      [["fg", "   • "], ["accent", "api-gateway#4812"], ["fg", "  re-review asked · 1 thread waits on you · CI fails on test (linux)"]],
      [["fg", "   • "], ["accent", "billing#1204"], ["fg", "      re-review asked · 3 commits since your review"]],
      [],
      [["faint", "  ngt mcp is read-only. Writes need --allow-writes and a plan you confirm."]],
      [],
      [["accent", "> "], ["fg", "█"]],
    ],
  },
};
