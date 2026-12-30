// The films: each is a list of beats over the takes that
// `crates/tui/tests/render.rs` (`shots::demo`) records.
//
// A beat shows the frame named `at` for `hold` seconds. The frames
// between the previous beat's frame (or `from`) and this one play
// first, one key at a time, and their keys show as key caps. A beat on
// another take than the one before cuts to its frame. `cap` is the
// caption, `focus` is the part of the screen the camera goes to, and
// `spot` the part that stays bright (areas: see studio.js). Name areas
// by the words in their rows, so a moved row does not break a film.
// `card` and `end` beats are title and end cards; `hand` beats draw a
// screen from HANDS below.
//
// One film tells one story. Each beat makes one point, and its spot shows
// where to look.
//
// The words are drafts: the founder writes the final ones.

// The rows of the Following tab, and of a wide take without its header.
var FOLLOWING = { from: "OFF TRACK", to: "ARRIVED", less: 1, more: 3, cols: [0, 94] };
var WIDE = { cols: 156, rows: 28, top: 0 };

var FILMS = {
  // README hero: a loop of the main jobs. It opens on the PR sections
  // (what `gic` opens), already drawn from the cache, and ends on the same frame, so the loop has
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
      { at: "approve", hold: 3.4, cap: "<em>v</em>  approve: gic shows what it sends, and asks first" },
      { at: "cancelled", hold: 1.2, cap: "<em>v</em>  approve: gic shows what it sends, and asks first" },
    ],
  },

  // The launch film: for the release post, YouTube and X. One change:
  // review it, merge it, learn that it did not ship, and why. Then agents
  // and trust.
  film: {
    format: "film",
    view: WIDE,
    beats: [
      { card: ["Agents open more pull requests", "than people can <em>review</em>."], hold: 2.6 },
      { take: "hero_wide", from: "start", at: "next", hold: 4.6, focus: { from: "WAITING ON ME  6", to: "READY TO MERGE", less: 1, more: 1, cols: [0, 94] }, spot: { from: "WHY IT IS HERE", more: 7, cols: [66, 94] }, cap: "What waits on you, and <em>why</em>" },
      { take: "review_wide", at: "diff", hold: 3.6, focus: { from: "refresh.acquire()", less: 9, more: 6, cols: [48, 146] }, spot: { from: "refresh.acquire()", more: 1, cols: [50, 142] }, cap: "The diff, with each thread under its line" },
      { take: "review_wide", at: "approve", hold: 3.6, focus: { from: "confirm · nothing", to: "y send", less: 5, more: 5, cols: [36, 124] }, spot: { from: "confirm · nothing", to: "y send", cols: [43, 115] }, cap: "Approve: it shows what it sends, and asks first" },
      { card: ["It merged.", "<em>Did it ship?</em>"], hold: 1.8 },
      { take: "follow_wide", from: "start", at: "following", hold: 4.0, focus: FOLLOWING, spot: { from: "OFF TRACK", to: "web-app#9935", cols: [0, 94] }, cap: "Every change you follow, off track first" },
      { take: "follow_wide", at: "log", close: true, hold: 4.0, focus: { from: "test (linux) ochre", to: "RUST_BACKTRACE", cols: [0, 98] }, spot: { from: "✗ thread", to: "right: Ok", cols: [0, 92] }, cap: "The failed job, opened at its first error" },
      { take: "follow", from: "back", at: "shipped", hold: 4.2, spot: { from: "released in v2.14.0", to: "billing#1207", cols: [0, 120] }, cap: "What reached a release, and what did not" },
      { hand: "agent", at: "start", hold: 5.6, spot: { from: "Not yet", to: "not in a release", cols: [0, 90] }, cap: "The same answers for your agents, over MCP" },
      { card: ["No config. No telemetry.", "<em>Writes ask first.</em>"], hold: 2.4 },
      { end: true, sub: "Follow every change, from review to release.", cmd: "brew install git-console/tap/git-console", hold: 3.4 },
    ],
  },

  // One question each, about 20 s, for a post on its own.
  red: {
    format: "film",
    take: "landed_wide",
    view: WIDE,
    beats: [
      { card: ["Main is red.", "<em>Which change broke it?</em>"], hold: 1.8 },
      { at: "landed", from: "start", hold: 4.2, focus: { from: "Landed ·", to: "#9910", cols: [0, 94] }, spot: { from: "main red in", cols: [0, 92] }, cap: "What landed on main, with its CI" },
      { at: "red", close: true, hold: 4.2, focus: { from: "Landed ·", to: "#9910", cols: [0, 94] }, spot: { from: "10:08", to: "09:47", cols: [0, 92] }, cap: "The first failure after the last green run" },
      { at: "log", close: true, hold: 4.6, focus: { from: "test (linux) ochre", to: "RUST_BACKTRACE", cols: [0, 98] }, spot: { from: "✗ thread", to: "right: Ok", cols: [0, 92] }, cap: "The failed job, opened at its first error" },
      { end: true, sub: "From a red main to the first error. Six keys.", hold: 2.8 },
    ],
  },
  fresh: {
    format: "film",
    take: "next_wide",
    view: WIDE,
    beats: [
      { card: ["The author force pushed.", "<em>What happened to your review?</em>"], hold: 2.4 },
      { from: "start", at: "next", hold: 3.8, focus: { from: "WAITING ON ME  6", to: "READY TO MERGE", less: 1, more: 1, cols: [0, 94] }, spot: { from: "re-review asked", more: 1, cols: [0, 94] }, cap: "What waits on you, and why" },
      { at: "xray2", hold: 5.0, focus: { from: "#4812 · 4 commits", to: "4 46ac200", more: 1, cols: [0, 118] }, spot: { from: "▾ v1 291f83f", more: 4, cols: [0, 116] }, cap: "Your thread, on the version you read" },
      { end: true, sub: "A force push does not lose your review.", hold: 2.8 },
    ],
  },
  // The lead film: one change after its merge. It did not ship; the film
  // finds out why, to the line of the log.
  follow: {
    format: "film",
    take: "follow_wide",
    view: WIDE,
    beats: [
      { card: ["It merged.", "<em>Did it ship?</em>"], hold: 1.8 },
      { from: "start", at: "following", hold: 3.8, focus: FOLLOWING, spot: { from: "OFF TRACK", to: "web-app#9935", cols: [0, 94] }, cap: "Every change you follow, off track first" },
      { at: "chosen", close: true, hold: 2.8, focus: FOLLOWING, spot: { from: "api-gateway#4809", cols: [0, 94] }, cap: "This one merged. It did not ship." },
      { at: "pr", hold: 4.0, focus: { from: "Tighten CORS", to: "DESCRIPTION", cols: [0, 114] }, spot: { from: "Path  ", more: 1, cols: [0, 108] }, cap: "PR, merge, main CI, release: it stopped here" },
      { at: "log", close: true, hold: 4.2, focus: { from: "test (linux) ochre", to: "RUST_BACKTRACE", cols: [0, 98] }, spot: { from: "✗ thread", to: "right: Ok", cols: [0, 92] }, cap: "The failed job, opened at its first error" },
      // Past the steps back: the PR view marks its review new there,
      // since the world's times moved with the take's clock.
      { take: "follow", from: "back", at: "shipped", hold: 4.0, spot: { from: "released in v2.14.0", to: "billing#1207", cols: [0, 120] }, cap: "What reached a release, and what did not" },
      { hand: "agent", at: "start", hold: 5.4, spot: { from: "Not yet", to: "not in a release", cols: [0, 90] }, cap: "The same answers for your agents, over MCP" },
      { end: true, sub: "Follow every change, from review to release.", hold: 2.8 },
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

  // One picture, not a film: the repository's social preview.
  preview: {
    format: "preview",
    take: "follow_wide",
    words: { line: "Follow every change, from&nbsp;review to&nbsp;release.", small: "For you and your agents: a terminal UI, a&nbsp;CLI and an MCP&nbsp;server for GitHub." },
    beats: [{ at: "following", hold: 1, focus: { from: "OFF TRACK", less: 1, cols: [0, 94] } }],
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

// Screens drawn by hand for the films: an agent. They show
// only what the demo world (`crates/core/src/demo/world.rs`) holds: change one, and
// change the other.
var HANDS = {
  // Wide text on few rows: a film shows it whole.
  agent: {
    cols: 90,
    rows: 18,
    lines: [
      [["faint", "── agent session ─────────────────────────────────────────────────────────────────────────"]],
      [],
      [["accent", "> "], ["fg", "Did my CORS change ship?"]],
      [],
      [["muted", "  tool  "], ["accent", "pr_status"], ["faint", "  { pr: \"ochre_labs/api-gateway#4809\" }"]],
      [["muted", "  tool  "], ["accent", "landed"], ["faint", "     { repo: \"ochre_labs/api-gateway\" }"]],
      [],
      [["alert", "  Not yet."], ["fg", " It merged as ae19e1d, but "], ["alert", "Tests"], ["fg", " fails on main."]],
      [["fg", "  It is not in a release."]],
      [],
      [["fg", "  Main has been red since "], ["accent", "#4790"], ["fg", " \"Bump the TLS crate to 0.24\" landed,"]],
      [["fg", "  2 h ago. Your change landed after that."]],
      [],
      [["faint", "  Read-only. Writes need --allow-writes and a plan you confirm."]],
      [],
      [["accent", "> "], ["fg", "█"]],
    ],
  },
};
