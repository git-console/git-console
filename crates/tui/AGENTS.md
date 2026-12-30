# Notes for agents: crates/tui

The rules are in the root `AGENTS.md`; read it first. These notes hold
for work in `crates/tui`. Add a note here when you learn something about
this part that the next agent needs. Keep it short, factual and
actionable.

## Learned so far
- Keep diff colours with one old-file path index. A path search for each
  incoming file is quadratic at 3,000 files. Keep the row-range length
  checks and kept paths: they also retain in-flight colour requests.
- Automatic preview host errors are separate from cache-read errors.
  Keep them through rereads of unchanged detail. Only host success or a
  newer complete-detail read proves recovery; a new summary does not.
  Without a prior detail time, cached data alone cannot prove recovery.
- Preview render caches compare content on accepted updates, not fetch
  times. Wrapped bodies depend on document, PR, width and theme; sorted
  check names depend on checks and `events_known`. Keep ages and the
  current-head gate outside those caches. Clear both on account changes.
- `Preview::refresh` is for background updates and keeps the host-fetch
  guard. Manual sync uses `retry`. Keep `sent` on Back: it identifies the
  selected item and preserves scroll. A pending cache read must finish
  before a host retry.
- `Preview::draw` reserves the refresh warning above the scrollable
  content. Do not put it in `Parts`, where scrolling hides it. Shared
  omission text gives counts or names folded content; action hints
  belong to the view, whose Enter and `C` can have other destinations.
- Activity and Landed call `Preview::refresh` when a feed arrives. It
  queues one cache read after a frame and keeps content, scroll and the
  host-fetch guard. Do not use `came_back` for a background refresh.
- CI-board and accepted search updates call `Pane::refresh` too: keys
  by commit or PR number have no row fetch stamp. A failed preview read
  keeps successful content with a keyed error and its stored age. Show
  `LandingRuns::ci_on` before CI facts; those facts can be the push tip's.
- The main red badge says `was red` in each stale form. If none fits,
  it hides whole; never show stale facts as `main red`.
- Styles come from roles in `Theme` (`docs/specs/design.md`, ADR 0030):
  `body` for values and row titles, `title` (bold) only for a view's own
  title (NEX-286; `title` was body text before), `muted` for labels and
  metadata (it was `dim`), `faint`, `rule`, `surface`, `accent`,
  `selected`. The one other use of `title` is the theme picker's chosen
  row (`App::render_theme_picker`), the selected row's title the design
  allows; the diff's files pane title while it has the keys is the
  next (NEX-298). Bold and tones do not show in `painted` snapshots in the full
  tier: assert cell styles, as `one_look` in `render.rs` does. Never a
  literal colour, never bold on an ANSI colour. Every role is computed
  in `Theme::apply` from four facts (colour, 24-bit colour, palette,
  background kind, the terminal's text and background colours); those
  fields are private, so change them through `truecolor`, `palette` and
  `set_background`/`with_background`. Snapshots draw without 24-bit
  colour (the basic tier: `DIM`, reverse video); test the full tier with
  `with_background(kind, Some(Colours { fg, bg }))`. A low-contrast pair
  (Solarized) stays in the basic tier on purpose.
- The header reads a failed sync by comparing span styles with
  `theme.alert` (`App::render_header`): `alert` must differ from plain
  text in every tier. Without colour it is bold; removing that once
  made every status line read as failed.
- Check the real screen with a terminal emulator (pyte in a scratch venv), not
  by searching the byte stream: ratatui redraws only changed cells.
- Unoptimized ratatui is about 13x slower than release. Time frames only
  in release builds.
- The diff's writes (`v`, `c`, the `a` thread menu; NEX-231) build the
  PR view's `Prepare` through `pr_detail::prepare` and `offered`; never
  a second copy. The diff needs the PR's node ID: the PR view passes it
  (`DiffView::with_node_id`); else it comes with the next `Update::Pr`
  (the x-ray's diff waits for it). The head a diff write names is the
  diff's, so a write from an old diff stops in the dialog.
- Keys live in one table per view (`Component::keymap`) plus `GLOBAL` in
  `app.rs` (NEX-44). Dispatch, the `?` help and the header hints all read
  these tables; a key outside them is a test failure
  (`keys_work_only_through_the_registry`). Add a key by adding an entry.
- A view gives its breadcrumb step in `Component::crumb` and the command
  that refreshes it after `]` in `Component::reopen` (NEX-43). A step
  is a `Crumb` (NEX-282): one short noun, the PR (`Crumb::of_pr`) and
  what it shows (`with`). `Crumb::words` drops a number or a `what` the
  step before says; never put the PR's number in the noun. The PR
  view's step (empty noun) always keeps its number. `Back` keeps
  the popped view for `]`; opening a view or switching account clears it.
- Top-level views (activity, landed, `:next`, `:ci`, search; NEX-158)
  return `Component::view_key` and open through `Action::Top`, never
  `Action::Push`: `App::open_top` replaces the stack above `App::base`
  (the list, and the start queue when it lies over it, NEX-453), or
  goes back to the same view. Their breadcrumb leaves out the list
  (`Component::top_level`: a `view_key`, or doctor, which has none).
  The views it replaces wait in `App::left` for `-`, and a top-level
  view that leaves waits in `App::tops` (by `view_key`, at most 8), so
  it opens again with its place (NEX-278). A view back on the stack
  goes through `App::revive`; an account switch clears all three.
  `revive` calls `Component::revived` before `reopen`: a view that
  holds marks from its first open (the feed's `pinned`, the PR view's
  visit) drops them there, since its leave saved new ones (NEX-354).
  Back and `A` on the open view do not leave, so they keep the marks.
  Every removal from the stack goes through `App::take_above` (from
  `pop_to` or `swap_left`), which sends
  each leaving view's `Component::on_leave` (the activity feed saves the
  look there, not when it reads). Activity's marks are per repo
  (NEX-336): `on_leave` sends `Feed::looked` with its `/` filter, so a
  mark never passes a new event `/` hid. Esc and `q` clear `/` first; a
  test that leaves with `/` on quits with Ctrl-C.
- The `:` bar parses with `gic_core::grammar` and completes from the same
  clap tree (`gic_core::complete`), so a new subcommand or flag appears in
  completion and help by itself. Run it in `App::run_command`; the CLI gets
  it through `gic_cli::run` (NEX-42).
- Overlays take keys and pastes in the order they are drawn, top
  first: a write dialog, the help, the bar, then the view (NEX-138).
- Popups that filter a list (help, file picker) use `popup::Filter`;
  a list with a chosen row uses `popup::Choice` (NEX-135). A new popup
  uses them too, so keys, paste, clamp and scroll stay the same. Move
  with `Choice::key` only (NEX-278), and put `("g/G", "ends")` after
  `j/k` in its border keys.
- The diff view scrolls the rows on screen (`Shown`, NEX-205): the
  layout's rows with thread rows, unfolded thread text, wrapped pieces
  and split pairs (NEX-177) between them. `top` (a `Cell`) is a place in
  it; a rebuild (after `reshow()`, or a new width) moves `top` to the
  same line (`place_of`), because wrapping changes the row count above
  it. Never measure a whole line on the UI loop: ASCII lines are one
  cell per byte, a line of at most `room` bytes takes one row (no text
  takes more cells than bytes, #688),
  and only longer non-ASCII lines are measured, up to `WRAP_ROWS`, at
  build, with byte offsets (`Starts`). A 4 MiB line took 2.5 s before.
  Lines around hunks (NEX-206) are `Item::Ctx` rows from the file's
  text at the head (`diff::FileText`: cleaned and coloured in core).
  Every line row draws through `Drawn`, so a new kind of line fills one
  instead of a second drawing path. A text shows only when each line
  the diff shows of the file matches it (`text_fits`).
- VHS screenshots can show a mix of two frames after a jump (rows of
  the old frame below the new one), while tmux and the frame buffer are
  right. Check positions in tmux; use VHS for colour only.
- The `:` bar is a box near the top (NEX-257); its line is the box's
  first row. `input_row` in `render.rs` finds it there. The palette's
  actions come from `App::palette_actions`, the same key tables and
  `keys::available` the header uses; `global_usable` is
  `global_available` without the typing rule (the bar is open while the
  palette lists them).
- Completion under a line input (ghost text, chosen row, popup) is
  `components/completion.rs`; the `:` bar and the `/` filter share it
  (NEX-179). A popup over a view's rows draws in
  `Component::render_over`, which the app calls after `render`. A view
  with `/` keeps the `Update::Values` it gets and passes them to its
  `FilterLine`; the app gives each pushed view the current ones.
- Text inputs use `components/input.rs` (ADR 0018), never tui-input's own
  crossterm key map. A view that captures keys returns `Action::Consumed`, so
  global keys (`q`) never fire while the user types.
- crossterm's `EventStream` reader thread holds crossterm's global reader
  lock while it waits. Drop the stream before `EventStream::new()` (the
  editor hand-off in `lib.rs`), or `new()` blocks until the next key.
- pyte has no alternate screen and does not answer cursor-position
  queries. Do not use ratatui's `Terminal::clear` outside the first frame;
  clear through the backend.
- ratatui's `Terminal` drop prints to stderr when it cannot show the
  cursor, and `eprintln!` panics when the terminal is gone. Exit through
  `terminal::release`; never print with `eprintln!` in exit or panic paths.
- Local times come from `jiff` (ADR 0020): the App loads the zone before
  the first frame; views take it at creation (the PR view through
  `with_zone`, #669: its fixtures without it say UTC). Core and the
  cache stay UTC.
  Tests use a fixed offset (`TimeZone::fixed`), with an event near
  midnight so a UTC day and a local day differ.
- ratatui's `Wrap` and a row count by cell width disagree: words move to
  the next row. Wrap with `text::wrap_line`, render without `Wrap`, and
  draw only the visible rows. Cache the wrapped text per width when it is
  large; the PR view missed the frame budget until it did.
- Glyphs: the unicode set must stay free of East Asian Ambiguous code
  points (`theme.rs` test). Never guess the width from the locale (k9s
  #1091).
- Measure text only with `text::width`, `span_width` and `line_width`
  (#688): the cells ratatui draws, from its own pieces (`pieces`).
  ratatui's `Span::width` and `Line::width` count with unicode-width
  (a halfwidth sound mark 0 cells, drawn 1; lam-alef 1, drawn 2), and
  a `Paragraph` drops what does not fit with no mark; clippy bans both.
  Cut, pad and wrap by `text::units` (`prefix`, `fit`, `wrap_line`),
  never char by char, and keep a piece in one span. ratatui draws no
  piece wider than the row, so `units` gives such a piece char by char.
- Name who wrote something only through `text::author` (a line) and
  `text::author_cell` (a column, measured with `columns::author_width`),
  with the viewer: `Ctx::me` in a frame; a view that measures its columns
  when its rows come keeps `me` from `Update::Account`, which the app
  sends to each view it pushes (NEX-441). Filter texts pass `None`: `/`
  takes the login.
- Draw a single row with `text::Row(line)`, never a bare `Line` (#732):
  ratatui's `Line` widget puts each span after the one before by
  unicode-width, so the next span covers the end of host text. A
  block's title goes through `Theme::block`, which pads it to its cells.
- Emoji sequences have no single width: terminals with grapheme
  clustering (Ghostty, WezTerm, iTerm2) draw 👋🏽 in 2 cells, tmux and
  Terminal.app in 4, while ratatui assumes 2. The TUI's `text::clean`
  drops skin tones and emoji variation selectors, so every terminal agrees
  (NEX-67). Test widths per code point, not only in ratatui's buffer.
- The header (NEX-253, NEX-450): one line and a footer of whole hints
  (`keys::fit`). After Ctrl-E (`Prefs::large_header`), from 120x35
  (`LARGE_HEADER`), a top line, a context block (`Component::facts`) and
  a grid of keys by `Entry::group`. `App::hints` is the one
  list both draw from: mode keys (view priority 0), others by priority,
  then the pinned `esc back`, `q quit` (at the list and at the start
  queue only: above them `q` does what Esc does, NEX-278, NEX-453), `? all keys`. The grid (NEX-293) puts
  each key under its own group or under MORE, never under another
  group; pinned keys always keep the bottom rows of their column's last
  sub-column. A key's short label must fit its group's column at 120
  cells (`grid_fits`, checked by `every_hint_has_a_short_label`), or
  the key drops out of the grid. Column widths come from
  `GRID_COLUMNS` and the terminal's width only, never from the keys.
  `header_size::every_key_sits_under_its_group_or_more` checks the
  headings; add a view there when its keys overflow. A new `Entry` needs
  a group and a short label of at most 14 cells
  (`every_hint_has_a_short_label`). The top line has no keys: where the
  user is, a message, the freshness (`WIDE_HEADER` = 120 still adds the
  account and the whole breadcrumb; narrower, its last two steps). A
  narrow header passes the account to views through `Ctx::account`.
  The keys leave out `A`/`L` inside the view they open
  (`App::opens_the_top`); the keys still work.
- Colour review: `GIC_SHOTS=<dir> cargo test -p gic-tui --test render
  -- --ignored shots` writes HTML pages of real frames with the
  terminal's tones (iTerm2 dark, Terminal.app light). Look at them
  against the mockups before a design PR: text snapshots show no colour.
  Every view, popup and empty or loading state has a frame there
  (NEX-287); a new one goes into `shots::views`. `in_theme` builds any
  fixture made with `Harness::new` in the terminal's tones.
  `GIC_SHOTS_THEME=<config name>` draws the pages in a built-in theme
  (NEX-306). `diff code` is the one screen with syntax colour: the
  others never get the colour worker's answer.
- Demo takes (NEX-390): `shots::demo` drives the app with keys and
  answers its commands as `gic demo` does (#673): through
  `gic_core::demo::Demo::answer`, from the demo world (`ochre_labs`,
  viewer `ana-oc`; `crates/core/src/demo/world.rs`). A change to the
  world or to an answer changes both: record the takes before and
  after, and compare the files. `docs/demo/README.md` turns the
  takes into the README GIFs and the launch videos. Cargo runs tests in
  the crate folder: give `GIC_DEMO` an absolute path. A change to a view
  the films show needs new takes and GIFs (`node docs/demo/record.mjs
  --takes`, then `--gif --publish`). The take labels are the contract
  with `docs/demo/films.js`. `shots::demo::takes_hold` runs every take
  in the normal suite and writes nothing: each named frame names text
  it must show, a request the world does not hold (`Answer::held` is
  false) fails, and no frame may show a text of `demo::DENIED`
  (`torben`, `github.com/`). Each world fact has one source (sizes from
  the patches, CI times from the runs, the queue from `next::derive`):
  derive a new fact, never type a second copy. A header message goes
  with `Take::wait`, not with extra keys. `wait` also polls the world
  again: 5 s later a film's read is past its limit, and Following and
  Shipped said `as of 1m ago` on every open row. A poll moves only the
  times of the reads: an event keeps its time (#994,
  `a_refresh_of_the_demo_marks_nothing_new`). A take starts from
  `Demo::start()`, as `gic demo` does: with a section alone, the other
  tabs showed `?` in the hero's first frame (NEX-227). The hand-drawn
  shell screen in `films.js` prints `:next` in its order (by WAIT): a
  world change that moves a wait can move its rows.
- A fact line wraps with `text::wrap_fact`, through `preview::fact`,
  `preview::padded`, `hang` or `labelled_rows` (NEX-251): it keeps a time
  (`ago`) with the word before it. Another phrase that must stay on one
  row joins its words with `GLUE` (U+00A0), which shows as plain spaces
  after the wrap (NEX-227). Host text never holds U+00A0 (`clean`,
  NEX-242); it wraps with `wrap_line` or `wrap_line_to`.
- The list's preview (NEX-254, `components/preview.rs`) draws its
  facts from the list's row and its description from
  `Update::Preview` (a cache read, `Command::Preview`, sent from
  `Component::wants_preview` after each frame). From 150x30 it narrows
  the list (from 120 to 149 columns it is below, #642): a test of the list's own columns at 200 columns uses
  `Harness::no_preview()`, and a test that reads a whole row cuts it at
  the `│` (the pane's text beside the row changes when the row moves).
  The list learns the terminal size only at its first frame: draw once
  before `p` in a test.
- Every view with a preview (founder, 2026-11-05: the list, landed,
  activity, `:next`, search, overlap, the CI board) uses
  `preview::Preview` and takes its place from `preview::place`. A view
  gives `render_top` a `Top` (its title and lines: the ref line with
  `padded` at `Cols::whole`, a blank row, then facts with
  `preview::fact` at `Cols::fact`; below the rows the facts take two
  columns, and a fact's later rows are known by its blank label; an age
  goes to `Parts::foot`, the last row, never among them) and a `Key`: `Number` (a PR by
  repo and number), `Commit` (no PR: its stored runs) or none. It calls
  `Preview::wants` from `wants_preview`, `next_frame_ms` and
  `came_back`, and passes `PreviewNumber*` and `LandingRuns*` answers
  to `Preview::update`. `p` and the size come from `preview::Shared`,
  which the app hands to each view (`share_preview`) and sizes before
  each frame; the list keeps its own size so its snapshots stay. The
  host read (`FetchPreview`) goes out from `wants` once the row stayed
  `DWELL_MS` (the wait label's 300 ms; its timer wakes the app), never
  from a frame. A test of a feed's columns or detail lines at 120x30 or
  more uses `Harness::no_preview()`; a test that reads a whole row cuts
  it at the `│`. The pane's `draw` clamps the scroll to the content: a
  test of "a new row starts at the top" answers the new row before its
  first frame, or the clamp resets the scroll and the test proves
  nothing. Landed and activity drop the footer while the pane shows;
  activity's heatmap still measures its rows as if the footer were
  there.
- `:next`, search, overlap and the CI board hold a `preview::Pane`
  (the preview, the shared `p` choice and `p`'s note). A row that holds
  its PR gives `Below::Row`: its facts from the row, the rest from the
  cache by ID (`Key::Id`), never from the host. A row without one gives
  `Below::Key`, as landed does. A view takes `Below::want()` while it
  borrows its row, then calls `Pane::wants`: no `PrSummary` clone per
  frame. Search reads nothing while its input has the keys until the
  hit stayed `DWELL_MS` (`Pane::settled`). The CI board has the same
  keys since NEX-441; `P` goes one release later. Where the pane has
  no room, `Component::no_room` gives the words (`preview::NO_ROOM`)
  for a key the view did not take: a view with `keys::PREVIEW` needs
  nothing more.
- `Preview::update` takes an answer only for the key it asked for, also
  `Update::Preview` (every view on the stack gets every answer). The
  harness does not call `ask_prefetch`: a test that answers a preview
  read calls `h.app.ask_prefetch()` after the frame first, as the main
  loop does, or the answer is dropped and the test proves nothing. A
  frame-budget test that answers does the same, builds the answer
  before the clock starts (`preview_times`), and asserts after the run
  that the pane shows the answer (`line 1: `): a dropped answer makes
  every frame cheap.
- The pane copies only the rows on screen (`Preview::draw` over
  `Parts`), shares the description's cached rows instead of copying
  them (`Parts::share`), and sorts the checks once per frame for the CI
  counts and the failing names (review of #433). It keeps no lines
  across frames: every input it shows is read again each frame.
- The asked check cannot tell two accounts apart: after a switch the
  new list asks for the same IDs. The session drops the old cache's
  preview answer (`preview_done` compares the shown cache); test that
  in core, not in `render.rs`.
- Built-in themes (NEX-256) are `themes.rs`. `App::render` ends with
  `Theme::paint`, which fills cells a view left at `Color::Reset` with
  the theme's text and background colours: a test that reads RGB
  colours must draw through `App::render` (the `Harness` does). A view
  never needs to know the theme. The mockup frames came from a scratch
  test that painted each role in a marker colour (`Color::Rgb(1, 2, n)`)
  and mapped markers to CSS variables: one set of real frames shows
  every palette. Rebuild it that way for the next palette mockup.
- A view that keeps styled rows across frames keys them on
  `Theme::stamp` (it changes with every theme or background change):
  `:theme` previews live, and a row cached under the old theme keeps
  its colours. `theme_picker::a_theme_change_rebuilds_cached_rows`
  checks that every RGB in a frame is the new theme's; a new cache adds
  its view there.
- The PR view builds its rows above and below the threads again each
  second, for their ages (`HeadKey::second`). Host text there that shows
  no age must not be built again each second. The review texts
  (`review_texts`) and each conversation comment (`comment_rows`) are
  kept per width, `Theme::stamp` and `generation`. A comment's head
  shows its age: it is built again when its age text changes, and the
  rest of the comment is kept. Before this, at the NEX-151 limit (100
  review texts of 64 KiB, 50 whole comments) each frame read and wrapped
  all of them: 5.6 ms median locally, and a p99 over 16 ms on CI
  runners. Now it is 0.6 ms. A new part there that holds host text gets
  the same cache.
- A theme colours code by `gic_core::syntax::Role`, not by palette index
  (NEX-306): the index says what the terminal draws, and once code
  avoids green two roles share yellow (types, strings). A role needs a
  scope: bat's Rust grammar gives a parameter's type none, so no theme
  colours it. `themes::scheme` builds each variant once (`OnceLock`),
  since `:theme` asks for all of them in every frame. A new theme adds
  its `ThemeName`, a `Table` (with `blind` and the code colours), and a
  row name in `App::render_theme_picker`. A theme with depths (Cendre)
  is one `ThemeName::FAMILIES` row; its config names come from
  `ThemeName::depths` (founder, 2026-11-05).
- `[ui] background` is `Theme::mode`; the terminal's answer is
  `Theme::heard`, kept in every mode, so `auto` takes it at once.
  `Theme::set_background` is the terminal's answer, not the mode: a
  test that needs a set mode calls `with_mode`. A set mode gives no
  colours, so no tones (as at start). `:theme` turning a set mode to
  auto asks the terminal through `App::take_ask_colours`. The e2e
  `selected` helper reads a row's background: with a painted theme
  every row has one, so a test of the selection uses the terminal
  theme.
- Motion (NEX-255) is `fx.rs`: a tint is a pure function of the time
  since the change (`fx::tint`), so tests move the clock with
  `App::set_now` and read cell colours; there is no animation state. A
  view that animates returns its next step from
  `Component::next_frame_ms`; the run loop asks for a frame then and
  for none when it returns `None`. Changes come from
  `gic_core::changes::of` between two reads of one section. Tints need
  the full colour tier (`Theme::tint`); tests use `with_background`
  with both colours.
  State keyed on `PrId` (marks, tints, picks, `changes::Merges`) is
  cleared in the list's `set_account`: two accounts on one host share
  a PR's ID (NEX-279). A view that calls `changes::of` or `changes::pr`
  keeps one `Merges` across its reads (NEX-412): GitHub's UNKNOWN sits
  between two `mergeable` answers, and the read before alone loses the
  known one. A read the view does not compare (a first read, another
  section, a search not synced yet) goes through `Merges::keep`, or a
  later compare meets an old answer (review of #596).
  Only marks on rows shown hold the order, count in the chip and keep
  a burst going (`marks_shown`, counted in `refilter`). The title row holds `sort updated`: a chip test
  looks for `✦`, not for the word.
- The list's count arrows (NEX-268, `Moved`) start only at a frame that
  shows CMT, so a narrow list runs no timer. `↑` and `↓` are East Asian
  Ambiguous: the icon set has `⇡` and `⇣`.
- The badge's pulse (NEX-268) is `fx::pulse`, from the first frame that
  shows the badge (`App::pulse_ms`): the app's time at an update can be
  as old as the last frame. The session says `MainTurnedRed`, after the
  `RedMains` with that repo, only when its last read knew the branch as
  passing; core keeps that (`ci::Mains`), the app compares nothing.
- The PR view's tints (NEX-409) are drawn into its cached rows
  (`build_head`): `HeadKey::tint` holds the next tint step, so each
  step builds the rows again, also within one second. A `Paragraph`
  puts a line's style only on cells with text: `tinted` pads each row
  to its column's width. A tint test reads cells by text, not by row
  index; `screen()` quotes each line.
- The checks view's rows (NEX-418): `Row::Passed` is the fold of a
  group's passing checks, and the cursor's key is `On`, not a check: a
  fold keeps the check it took in. A row index is no check index; a test
  that reads a passing check among failing ones presses `b` first. What
  is gone compares only whole reads of one known head (`note_gone`): the
  `with_detail` fixture has no head, `for_the_head` has one.
- `Fact::rest_on_screen` drops the parts of a context value that do not
  fit with no cut mark. Use it only when a fixed line of the same screen
  (a tab, the header) says them: a section's head can scroll away.
- `text::filled` fills a row to the width, so a background covers it: a
  `Paragraph` styles only cells with text. `Theme::marks_changes` says
  where a change has a static mark (no colour, ascii); `text::mark_lead`
  puts it in a blank first cell.
- "Reading …" labels come from `status::Wait` (NEX-255): blank for
  300 ms after the first frame that draws them. A test that looks for
  the label draws with `Harness::waited`. A view that keeps rows in a
  cache keys them on `Wait::step`, or the label stays blank until the
  next second. A view's `next_frame_ms` asks the `Wait` only while it
  still waits: a read no test answers (the preview) keeps a timer on.
- Tests: at 24 rows the keys are in the last line; from 120x35 the large
  header moves the view down by `LARGE_ROWS` (8). A test that reads a
  view's rows by index draws below 35 rows (200x34).
- An overlay that takes keys outside the `Entry` tables (dialogs, help,
  file picker) must name each key in its hints; the render test
  `every_key_an_overlay_takes_is_in_its_hints` presses every key and
  checks. A view with a text input returns `typing() == true`, so the
  footer and the grid hide the letter keys.
- Text snapshots do not show colour. Use `painted` (colour letters under
  each row) or `marked` (reverse video) in `crates/tui/tests/render.rs`.
  `painted` omits an empty colour row; search adjacent lines with `windows`,
  never assume text and colour rows always come in pairs.
- ratatui drops control characters (ESC, BEL) from cells, so a TUI
  screen test cannot catch a missing `clean`. Test `clean` itself, and
  test printed CLI output, where escape sequences do reach the terminal.
- Never call crossterm's `supports_keyboard_enhancement`: it waits 2 s when
  the terminal does not answer. `terminal::send_probe` and `read_probe`
  ask once per run, with a 250 ms limit, while the first frame draws; no
  `EventStream` may exist while `read_probe` reads (NEX-78). What gic
  sends to a terminal is in `docs/specs/terminals.md`.
- A complete key ends the startup probe at once. Keep the late-answer
  guard when handing stdin back; never start a second reader beside it.
- crossterm 0.29 does not read OSC (NEX-61): a late `ESC ] 11;rgb:…
  ESC \` arrives as Alt+`]`, plain keys and Alt+`\` (Ctrl-G after BEL),
  and the `:` opened the bar. `Probe::may_answer_late` (not in tmux
  for a missing colour answer alone, NEX-213) arms
  `Events::guard_late_reply`: a late attributes answer, a cut answer, or
  none at all (GNU screen answers DA1 itself). A read can stop between
  ESC and `]` or `\`: crossterm then sends Esc and a plain key.
  `GIC_DEBUG_PROBE_EXTRA_MS` sets a debug build's read-on time.
  The guard also reads the colours from those keys (NEX-284) and sends
  `Event::Background`; a focus-in asks again through
  `terminal::ask_colours` and `Events::colours_asked`. Never stop the
  `EventStream` to read an answer: keys typed meanwhile come as kitty
  `CSI u` sequences, which `read_probe` drops. Live check without a
  GUI: tmux 3.4+ answers OSC 10/11 from the pane's `window-style`, and
  `select-pane` sends the pane focus events. That needs `set -s
  focus-events on` (a server option), an attached client with `TERM` set
  (a pty), and a `CSI I` from that client first.
  Never send `CSI ? … n` queries (`996 n`):
  crossterm keeps an answer it does not know and drops every key until a
  `u` or a `c`. The pty harness answers on `CSI c` only; an e2e test
  that needs the background sets `COLORTERM=truecolor` (the sandbox has
  none, so the other tests never ask).
- Size bugs are integer underflows. Debug builds panic on them, release
  builds wrap: run size sweeps in debug. Most of a debug frame is ratatui's
  layout solver (`kasuari`); the dev profile builds ratatui and its caches
  at `opt-level = 1`, which keeps overflow checks. The 0x0 to 120x40 sweep
  still runs one thread per view. Measure a new slow test on CI before
  merging: the runner has fewer cores (the sweep took 111 s there at
  first, 133 s by 2026-12). PR runs draw about a quarter of its sizes
  (`scale::sizes`, #939); a new sweep over many sizes takes them from
  there too.
- tmux with `mouse on` (the default from 3.8) swallows the wheel in an
  alternate-screen app that asks for no mouse events. Check it with an
  attached client in a python pty and SGR wheel bytes (`\x1b[<64;10;5M`).
- A view's `update` runs on the UI loop. Work that grows with host data
  (parse, clean, word changes) belongs in the session's blocking worker;
  send the result in an `Arc`, so the view swaps it in without a clone
  (`diff::rows::DiffRows`, NEX-109). The frame-budget tests time the
  arrival too, not only keys on a ready view.
- A pushed view sends its `reopen()` command at once: a view that asks
  for data on its own must not ask again when it is pushed (the search
  view once sent two queries and dropped the answer to the first).
- A view built from cached rows (the `:ci` board) reads again through
  `Component::on_section_changed`: after each `Update::Section` and on
  Back to it. Otherwise it shows "not read yet" for a PR the next view
  just read. GitHub search's `status:` filter lags the real rollup (3
  vs 5 failing on cli/cli); compare with `statusCheckRollup` instead.
- Terminal links (NEX-84): views report `ctx.link(area, label, page)`;
  `App::render_linked` turns the first place each label shows into one
  OSC 8 cell (`ForcedWidth`, covered cells `Skip`). Snapshots use
  `App::render`, so they never hold escapes; the terminal and the speed
  gates use `render_linked`. Bytes are tested in `gic/tests/terminal.rs`.
- A view that draws a selected row (`t.selected`) also calls
  `ctx.select_row` there: `[ui] cursor = "selection"` puts the cursor on
  it for screen readers (NEX-85). Add a new view to
  `the_cursor_sits_on_the_selection`. `t.selected` is not the only
  reverse video: the diff's changed words use it too.
- A `:` bar command that needs a PR's node ID waits for `Update::Pr`:
  `Found` carries only the summary (`BarWrite` in `app.rs`).
- Messages and freshness are in the header row (NEX-157, founder
  2026-10-06: every body row stays the view's). Views never draw
  messages: they return them from `take_message` (`status::Message`
  info, success or failure). The app takes it only from the view on
  top; a view below keeps it until it is on top again (NEX-202). It shows
  one in place of the key
  hints, never over the freshness, and drops it at
  the next key or after `MESSAGE_MS` (a failure only at a key). A view
  says how fresh it is in `status()` with `status::Fresh` (synced,
  updating, STALE in warn, red when the last read failed); the app puts
  it at the right end in a room of fixed width (`STATUS_NARROW`;
  wide, by state, never by width: `STATUS_USUAL` for every line that is
  not in `alert`, `STATUS_WIDE` for a failure, NEX-231), so changing
  words never move a key. A new usual line must fit `STATUS_USUAL`
  after "updating · " or "connecting · ". A wide message too long for
  the rest takes the room of a breadcrumb that was placed, until the
  next key. Failure words are `status::SYNC_FAILED` (host)
  and `status::READ_FAILED` (cache); loading text is
  `status::reading`. `warn` (yellow) is for doubt only: running and
  waiting CI and open threads are `Theme::pending`. Keep it short and
  put the age first: the room cuts the end. Why a read failed goes in
  the view, not the header. "Updating" comes from `Update::Reading`,
  `Update::Syncing` or the view's own flag; the list says "connecting"
  while `Reading::connecting` holds (NEX-182). Warn (yellow) is only for
  data that may be incomplete or untrue: "new" is `Theme::new`,
  attention is `Theme::notable`.
- Frame fixtures must vary line length as well as total bytes. One 4 MiB
  ASCII line missed 16 ms while a log of short lines passed; one `✓`
  before it missed again (NEX-146). Never measure a whole line to draw
  part of it: cut it with `text::visible` (any text, any script), then
  `fit`. Ranges a row draws (changed words, colours) are sorted: walk
  them once per line, never once per char.
- An overlay whose keys depend on what the last frame showed (the bar's
  PgDn) must be drawn once in its opener in
  `every_key_an_overlay_takes_is_in_its_hints`, or the key changes
  nothing and the test passes without proving the hint.
- To check Cmd (SUPER) keys live, run gic in a python pty that answers
  the probe (`CSI ? 0 u` then `CSI ? 62 ; 22 c`), then send kitty
  sequences: `CSI 127 ; 9 u` is Cmd+Backspace. tmux cannot pass them.
- A view that reads on both `on_section_changed` and `on_events_changed`
  (the CI board) gets one read on Back: the app drops the same command
  twice. `:next`'s syncs reach other views through `on_next_changed`;
  never route `Update::Next` to `on_section_changed` (`:next` would ask
  again and again).
- Back (`App::came_back_to`) keeps the PR of the highest view for which
  `shows_a_pr` is true fresh (`App::kept_pr`). It sends `Close` when
  no such view stays and either the stack is back at the list or a
  view that showed a PR just left. It sends the kept PR's read when a
  view of another PR left, and nothing when only views of the kept PR
  left: `Open` of the same PR and `OpenDiff` keep the session's x-ray.
  The kept PR's read is `Open`, or the x-ray's read when an x-ray of
  that PR is on the stack: another PR's `Open` dropped its head
  follow-up. So the x-ray reads on Back only after another PR was above
  it. `resend` sends the same read (`kept_pr`) before the top view's
  `reopen`. `shows_a_pr` is the one list of views that show a PR. Do
  not add a second list. When neither `on_section_changed` nor
  `on_events_changed` asks, Back sends `Component::on_back` (by default
  `reopen`). Return `None` from `on_back` when the view gets its updates
  while hidden (the PR view, the checks, the diff, the x-ray, the
  compare, the list), or when `reopen` asks the host (the job log, the
  doctor). The compare never reads on Back: its `reopen` starts the
  count again and drops the budget note. Back never sends a
  `refresh: true` read.
- An answer names its request (NEX-149): `Searched` its query number
  (one counter per App, `App::queries`), `Activity`/`Landed` and their
  failures their filter. A view takes only answers for its own query or
  filter; a late answer for a replaced view with another filter is
  dropped (one with the same filter is the same data, a moment older).
  A new request/answer pair names its request too.
- A key that cannot act now returns `false` from `Component::available`,
  so the header, the palette and `?` leave it out (NEX-280). If its key
  says why when pressed (a message), also return `true` from
  `Component::answers`: `keys::runs` (dispatch, `shadowed`) still runs
  it. The registry test checks `runs`, not `available`. A key hidden
  only by the row under the cursor also returns `true` from
  `Component::reserved`: `App::hints` gives it `Hint::Blank`, which
  takes its cell in the grid and the footer, drawn empty, so no key
  moves (founder, 2026-11-03). The xray's `c` and `T` keep their cells
  too (NEX-349). A view's own keys that the footer must show take
  priority 2 or less: `A` and `L` are 2, and a view key of the same
  priority comes first (the sort is stable; view keys go in first).
- `d`, `C` and `T` on a row with a PR are `keys::DIFF`, `CHECKS` and
  `XRAY`, run once in `keys::dispatch` on the subject's PR (NEX-289,
  NEX-415, NEX-441). A row that knows its PR only by number returns
  `Action::Find(target, Goal)`, and the app opens that view when the PR
  is found. Never a second way to open a diff, checks or an x-ray. A view
  where a letter means something else (the diff's commit steps) keeps its
  own entry.
- A place in the palette's GO TO (NEX-441) says what its view holds
  (`Component::place_note`): a whole count with the age of its data, and
  nothing when either is not known. Whole: `status::whole` of every
  sync it counts, and read under the scope in use (`read_under`). It
  asks only views on the stack or kept (`left`, `tops`), never the
  cache; Activity only on the stack, as leaving it is looking at it.
- `Q` and `M` have priority 11 (`F`, Following: 12), after the row verbs
  (10): a global key
  before them takes `T`'s cell in a full MORE column.
- The header leaves out a global key that the top view runs itself
  (`keys::shadowed` in `global_available`): Esc says "clear filter",
  not "back", while a feed has a filter (NEX-159).
- Diff positions (NEX-156): the view scrolls a `diff::rows::Layout`
  (generated files folded or open), not `DiffRows::rows`. `top` is a
  place in `layout().rows`; threads and syntax colour stay keyed by the
  row index. The first line is the file's header when the top row is
  inside a file, so a jump to a hunk puts `top` one place before it.
- A view key wins over a `GLOBAL` key: the diff's `[`/`]` are hunks, not
  back and forward. The help leaves out a global entry the top view
  takes (`keys::shadowed`).
- The TUI never loses a command to a full session queue (NEX-145):
  `App::send` keeps what the user did (`Sent::Kept`, sent later in
  order) and marks a lost read, which `App::resend` asks again for the
  view on top. A new user-action `Command` goes into `Sent::of`'s kept
  list; anything else counts as a read. Cache reads use `Cache::read`,
  which skips a job whose caller left; writes use `call`.
- `Stdout` is a `LineWriter` of 1 KB: a 9 KB frame went out in about 9
  writes. `terminal::Out` keeps every byte until a flush and writes it
  in one write (NEX-218). ratatui flushes after its cursor commands,
  inside a frame; `draw_synced` marks the frame open, and `Out` holds
  those flushes until the end marker. A new write to the terminal must
  flush, or it waits for the next frame. Input asks for a frame with
  `Events::request_input_frame` (at once); updates and timers with
  `request_frame` (at most 120 a second). The first answer to a read
  that a key started draws at once too (`App::take_answered`): a new
  row's preview (#412) and an opened PR's stored body (#787).

- Work that grows with the diff's text belongs in `DiffRows`, built on a
  blocking thread, never in `set_diff` (NEX-275). Hashing each hunk for
  its seen mark on the UI loop took 9 ms of an 11 ms arrival for a
  4 MiB line, and the speed gate failed on CI runners.
- A column that sizes to its rows must measure them when the rows
  change (`refilter`), not in `render`. `:next`'s reasons, measured at
  each frame over 6,000 rows, took key to frame to 21.8 ms at p99;
  measured in `refilter`, it is 2.6 ms (NEX-261). A frame-budget
  fixture must hold the new path, or the gate times nothing.

- The diff's first column is the hunk rail (NEX-295, `HUNK_RAIL`):
  `render_rows` draws line rows `cols` wide and puts the rail cell in
  front; heads, file headers and notes draw over it, `cols + 1` wide.
  A test that reads diff rows by column counts it. A row counts toward
  a seen mark only after `SEEN_AFTER_MS` (300 ms) on screen: a test of
  seen marks draws twice, the second frame 300 ms later
  (`Harness::dwelt` in `render.rs`, or `now_ms` in `Ctx`). The current hunk's head
  sticks over the second row: a test that reads that row, or puts a
  line there (`n`, a goal), checks the sticky head first.
- The diff's `/` (NEX-296) is a `FilterLine<DiffText>`: `Fields::LITERAL`
  makes the line one literal text (code holds `::`, `@`, `-`, `|`). The
  search runs in the session's worker (`Command::DiffSearch`, sent from
  `Component::wants_search` after a frame); an answer applies only to
  the `Arc<DiffRows>` it searched (`Arc::ptr_eq`), so a new head shows
  unfiltered until its own answer comes; the same head with the same
  rows keeps it (`set_diff` points it at the new rows). While it filters,
  files it folds keep a place in `Shown::files` (the next file shown's,
  or the `NoMatch` row's): find a file with `partition_point`, and use
  `file_place`, which is `None` for them. A file with a thread is never
  folded. Comment text is copied for the search only while `/` is on
  (`wants_search`). A test answers a search with `answer_search` in
  `render.rs` (it calls `App::ask_prefetch`). `top` follows its row only
  when `shown()` rebuilds: read `items` before `top` in a test. A probe
  of a place needs rows that move: with nothing folded above, the old
  number is often the right one, and the test proves nothing.
- `Component::facts` (the large header's context block, NEX-291) is
  drawn before the view's `render`: a `Cell` that `render` sets (the
  diff's width and split layout, a page size) still holds the last
  frame's value there. Build facts from stored data only; the diff
  leaves its layout out for that reason. Count large lists when the
  data comes (`:next`'s oldest request, overlap's counts), not in
  `facts`; the diff's seen count changes as you scroll, so it counts
  each frame, as its header line does. A fact the view does not know
  is `status::NOT_KNOWN`.

- The PR view has two columns from `pr_detail::TWO_COLUMNS_FROM` (160,
  NEX-294): a test that reads PR view rows from the left edge at 200
  columns reads the facts column only. Split rows at the rule with
  `columns_apart` or `facts_column` in `render.rs`, or draw below 160.
  The view's own rows wrap per column in `build_head` (`Built`); a new
  part goes in the column the design spec names, wrapped at its width.
  Both layouts hold the same parts in the same order (`Shown::parts`):
  `same_place` carries a scroll across 160 columns by part index, so a
  new part goes into both, empty where it does not show. Each harness
  draw is a resize: a test at 159, then 160, crosses the threshold.

- A list's columns come from `columns::fit` (#643): a `Col` per column,
  in the order in which they drop and give cells (a `good` one goes for
  `TITLE_GOOD`, a `least` one for `TITLE_MIN`, a `last` one after
  those). Give it real widest values, measured over the rows the view
  holds under the scope (`Widest::of`, `Repos`, `Sizes`), not over what
  `/` shows. A view whose refilter runs at each key keeps `measured` and
  measures again only for new rows or a scope. Names show through
  `Repos` (`cell`, `numbered`, `shown`), never through `rsplit('/')`: the
  org drops for all rows or none, and is cut before the name; a REPO
  column is `Repos::col`. A link's label uses the same call and the same
  cells as its row, cut or not, or the link finds nothing. A test that reads `org/repo` in a
  row needs two orgs in its fixture.
  `columns/cuts.rs` finds the cuts in a frame, at each new width: one
  pass over the repos for each place, with hashes of their ends. Build no
  text per try there (it took 166 ms at 1,000 repos); the old search is
  its test, and `many_alike_repos_repaint_within_budget` its gate.
- A pane that shows a part of a host text wraps it with
  `text::wrap_line_to` (`preview::padded_to`): it reads no further than
  the rows it gives. `wrap_line` reads the whole text, and 65,536
  characters in one line took 3 ms (#735).
- `terminal::Out` drops a frame that changes nothing (doc 56): it knows
  it by the bytes. A test or a script that counts frames by the
  synchronized-output marker counts the written ones. The draw itself
  stays: `main_loop` asks for previews and sets timers after it.
- The other column grids (the x-ray, the runs; NEX-288) use
  `text::cell` and landed's `AUTHOR_W` and `TITLE_MIN`. Measure a
  column's widest value when the
  rows change (`build`, `update`); size an age column with
  `format::AGO_W`, so a minute that adds a digit never cuts it. A ref
  that has a terminal link stays one piece: the link finds its whole
  label, with the cut mark of a cut one, in the row's cells
  (`terminal::link`).
  From `landed::ROOMY` (160) a grid passes its title to `share_title`
  (NEX-283): the title stops at `TITLE_CAP`, and the row ends sooner,
  so a test must not read a value's place from the terminal's right
  edge at 200 columns: read it from the column's head. A column's
  widest value must be its real one: cap it in `columns`, not where
  you measure it, or the column cannot grow.

- The main red badge (NEX-292) is `status::RedBadge` in `App::red_badge`.
  `Update::RedMains` builds it when the facts change; a frame only picks
  a form. It takes the top line's last room (`App::render_header`):
  what it names must fit beside the freshness's fixed room, so
  `updating` cannot change it, and `✗ main red` takes what is free now.
  At 120 columns under 35 rows the account and a long breadcrumb leave
  no room beside `STATUS_USUAL`: a badge limited to that room vanished
  from the job log. It is `alert` (stale: `warn` with `alert`'s bold)
  but drawn apart from `top.status`: never push it into that line, or
  every view with a red main reads as a failed sync and takes
  `STATUS_WIDE`. `warn` is plain without colour: a new stale style
  keeps the bold, or the state reads only in its words.
  The session sends only changes (`ci::red_mains_news`): a test that
  expects `RedMains` needs a change in the cache, and the App drops the
  badge at an account switch, so `Session::red_mains` is cleared there
  too. `RedBadge::stale` reads the sync times the App holds, so a new
  time alone goes out once the held one is `FOCUSED` old: with no
  refresh, every healthy badge would turn stale 60 s after its last
  change. A quiet repo's fixture answers `RunsPage::NotModified`: an
  empty page after stored runs is an old copy, and the sync then does
  not count. A claim more than 15 minutes ahead is not trusted
  (`CLOCK_STEP_MS`), so a test's held world sync claims less.
- The diff's line card (NEX-234 part 2, `components/line_card.rs`) draws
  over blank rows that `render_rows` puts under its line: it is no
  `Item`, so seen marks, searches and places do not see it, and while it
  shows no row counts as seen. Links below it move by its height
  (`moved`). `DiffView::card` is anchored by the row (`line_card::At`),
  and `set_diff` closes it. While it is open, `subject` and `BROWSE`
  answer for the card, so `.`, `y` and `o` name its PR. A card closes
  only through `close_card`: the app then tells the session
  (`Component::stopped`), also when the key opened another view.
- The diff's files pane has the keys while `DiffView::pane` is `Some`
  (NEX-298). `keymap` then returns `PANE_KEYS`, so `available` and
  `run` read another table's indexes: check `self.pane` before a
  `KEYS` constant. Below `TREE_BESIDE` the tree draws only with the
  keys, so a test presses `t` after a first frame: with no frame
  `body_w` is 0, and `t` gives the keys to the tree. A cursor keeps its
  row by name (`stop_key`): rows move with the diff, `z` and the filter.
  A generated file folds into the group's stop (`fill_pane`).
  A key of `KEYS` that the pane does not take returns `Action::None`
  with a note, so the registry test still holds; a key `GLOBAL` also
  has (`[`, `]`) needs an entry in `PANE_KEYS`, or the global one runs.

- `Component::update` returns nothing. A view that opens another view
  when a read comes (the runs view's log, NEX-290) keeps the `Action`
  for `take_action`: the app asks the view on top after each update, and
  `came_back` drops what a hidden view held. Activity's `i` (NEX-314)
  sends `Command::Find` itself and opens the compare from
  `take_action` on `Update::Found`: `Goal` holds no data, and its
  `opening` words live in landed.
- The runs view (NEX-304) has three kinds of rows (`Row`): runs, their
  failing jobs, and a text row that says why a failing run shows none.
  It asks for jobs in `wants_read_next`; the harness does not call
  `ask_prefetch`, so a test calls it after the frame. A jobs answer is
  rows only when its list is `Final`, so the view and the cache agree; it
  names its attempt, and the run shown can have another one by then.
  `jobs = 0` on a stored run means "no run" only for a cancelled one.
- Activity's By PR tab (NEX-314) groups in core (`events::by_pr`) when
  the rows change; `chosen()` on a group is its newest event, so Enter,
  `d`, `C`, `o` and the preview's read need no group code. The `f`
  picker there counts groups through `filter::InGroup`: a value counts
  once per group, so its count is what the term keeps. A test of a
  facet count must also try values no group has: a broken count drops
  the value from the picker, and a test that only walks the picker's
  values passes. Activity keeps the picker's counts in `facet_counts`
  until the next `build` (#837): counting 5,000 rows took 5 to 6 ms of
  each `f`. Change the feed, the tab or `/` only through `build`, or the
  picker shows counts of rows that are gone. An `Entry`'s words are
  static: a view whose key means another thing on one row returns a
  second table from `keymap` (landed's `NO_PR_KEYS`), with a label of the
  same width, spaces too, or the footer moves the keys after it.

- The diff's `i` (NEX-299) is a scope like `C`: `DiffView::since`
  holds the PR's diff to go back to, and `narrowed()` is true while the
  range's rows show. Code that reads the PR's head (syntax colour, lines
  around hunks, seen marks, `O`) checks `narrowed()` as well as
  `shown_commit()`. A left-side thread shows in neither scope and counts
  as "not in this commit/range", never in the file's header.
  `Update::DiffLooked` comes once per `OpenDiff`; the view keeps the
  first, since `r` sends the head it shows now.

- The header's top line serves `gic`, then the freshness's room, then
  the scope (NEX-321), then the account (NEX-224): after an account switch at 40 columns
  `(was …)` and the account would push the age out. The account then
  gives way: its login is cut, never its host (review of #453). A test of a
  narrow header switches the account first
  (`status_row::the_age_stays_at_40_columns`).

- A list of a PR's checks that leaves some out (the PR view in one
  column, the preview, the CI board) keeps those with
  `Outcome::needs_look`, never its own set of outcomes (NEX-303,
  NEX-308): a set without cancelled showed a failing PR with no check
  that said why.

- An author GitHub gave no account for (NULL) is `(unknown)` in every
  view (NEX-311): take it from `text::author`, or from `author_cell` in
  an author column, never a literal. `ghost` is GitHub's real user for
  a deleted account. Group by the `Option` login, never by its text, and
  never merge two `None`s: they are not known to be one person.

- The PR view keeps its visit (NEX-315) through `saves()`, also on quit,
  from the newest detail `render` drew for `SEEN_AFTER_MS` (`dwell_on`),
  never from `update`: a detail that came while the view was hidden was
  not seen. A test draws twice with `Harness::dwelt`, and `LeftPr` is a
  kept command (`Sent::of`). `PrOpened::left` counts the `LeftPr` the
  session took; a view takes none below `App::left_sent` at its open, so
  a reopened view never takes the visit from before its own save. It
  keeps the first `Update::PrOpened`; Back sends `Open`, and so the
  visit, again. New marks are the word ` · new` (`new_mark`), not a
  glyph: the threads' `◉` already means an open thread.

- The scope (NEX-321) reaches views as `Update::Scope`, after
  `Update::Prefs`. A view that applies it keeps the `Active` and
  refilters; `revive` and `Action::Push` replay it, as they replay the
  prefs, or a view opened later shows everything. A view counts its rows
  per repo and author through `Component::scope_tally`, so the `S` picker can count
  any scope as the user types it, and says it shows a repo
  asked outside the scope through `Component::outside_scope`. The feeds,
  `:ci` and `:overlap` read under the session's copy of the scope
  (`Session::scoped_world`, never the CLI's world): they hold the
  `Active` only to say what it hides (`outside` in their data), and
  `Component::on_scope_changed` reads the view on top again; the views
  under it read again on Back. Search (NEX-325) reads under it too:
  core's `read::search` takes the scope, drops it when the query names
  a full `repo:` outside it (`search::Query::full_repos`), and counts
  the matches it hides (`Found::outside`). In a test, `:search` takes a
  term or qualifier that starts with `-` only after `--`. In a live
  check, the search input keeps the keys after `:search`: a `:` sent
  next goes into the query, not the bar. `S` has
  priority 9 in `GLOBAL`: at 3 it pushed `s sort` out of the list's
  grid.

- People terms of a scope (NEX-320): a view asks `Scope::holds_pr` or
  `holds_issue` for a row, never `holds`, which is the repo alone (right
  for a branch, the red badge and its alerts). Say a term that does not
  apply with `components::not_here` or `scope_line`, with the `People`
  of the view's rows. `outside_scope` takes what is hidden by kind
  (`Hidden`): repos, then rows. Label terms (part 4) go the same way:
  `Who::of_pr` and `of_issue` carry the labels. A view with two kinds of
  rows says each kind's note with `scope_line_of` (search: PRs have
  labels, landed commits do not).

- The x-ray (NEX-348) places its cursor once, when the first versions
  come (`XrayView::placed`): on my reviewed version, else the newest.
  Later reads keep the row by identity. A replaced version starts
  folded (`version_open`). A test that walks the tree from `g` with
  `j` counts a folded replaced version as one row; unfold it with `l`
  first to reach its gone commit.
  A base change (NEX-401) is a row between the versions, not a node:
  `/` leaves it out, and its key is the event's ID (`GroupKey::Base`).
  It says "from main to hook-impl" in words: the theme has no arrow,
  and `→` is East Asian Ambiguous.

- The versions diff (NEX-347) holds the whole compare: `DiffView`'s
  `compared` is the last `WholeDiff` step (per file: its kind, whether
  it is still read, its text). A file not read yet has one `Row::Note`
  from core; the view draws it as `status::reading` with the theme's
  ellipsis (`waiting`), never core's text. Counts of a file with no
  lines or not read are left out (`has_counts`) in the header, the
  pane and the large header. The compare learns the file the diff
  left on through `diff::FileAt` (`on_leave` writes it, `came_back`
  reads it). `whole` (the files shown whole by `E`) is another field.

- Landed's Health tab (NEX-316) lists checks, not landings: it keeps
  its own cursor (`health_sel`, by repo and name across reads), and
  `chosen()` is `None` there, so every landing key turns off by itself.
  Its pane is built from the feed (`render_top` with no key): nothing
  to read. Unicode text must not carry East Asian Ambiguous code
  points either: `→` and `×` from the mockup became ` · ` and words.
  A test that finds a row by its text at 120 columns or more cuts each
  line at the `│` first: the tab line holds the pane's title too.

- Landed's "since you looked" (NEX-380) follows activity's view rules:
  `pinned` from the first answer, dropped in `revived`, and `on_leave`
  sends `LandedLooked`. A row a tab hides counts as hidden there, and
  so does every row on Health. The row mark is the tag `new`, not `◉`:
  `◉` is running CI in Landed. Like every tag it goes when the title
  has under 12 cells left, so at 80 columns a row with three tags can
  lose it; the header still counts it.

- `:xray path` completion (NEX-352): the App asks for a repo's paths
  (`Command::RepoPaths`) when `Completion::paths_of` names a repo it did
  not ask for since the bar opened, and keeps only the answer for the
  repo asked last. Core also checks the repo, so a test of the App's
  guard sends the late answer after the good one; before it, core hides
  it and the test passes without the guard. The bar's line draws its
  text as typed (`render_with_ghost`): a completion that puts host text
  in the line offers only text `clean` leaves as it is. A folder
  candidate has `goes_on`: Tab puts no space after it.
- The frame-budget terminal writes to `io::sink`. To assert what a timed
  frame shows, draw once more into a `TestBackend` and read its text.
- `/` in a view whose rows have no fields (checks, path, x-ray;
  NEX-389) is `filter_line::Literal`, one literal text as the diff's.
  Clean and lower the texts when the data comes
  (`filter_line::Searched`), cast the query once per layout
  (`filter_line::literal`), and only compare on a key: cleaning and
  lowering 10,000 tree paths on each key took 11 ms median, and a
  `Query::cast` per row allocates. A key relays the rows only; group or
  count the data in `update`. `filter_budget` in `frame_budget.rs` times
  a view's `/` at its limit.
- The job log's `/` (NEX-413) searches core's joined texts once per key
  (`LogRows::rows_with`), not each row: `str::contains` sets up its
  searcher on each call, and a 50-char text took 8 ms on 30,000 rows.
  After a match it goes on at the next row: `/x` on a 4 MiB line of
  `x` visited 4 million matches. A new text puts the first match on
  top, as the diff's `take_found`; only Esc keeps the line on top.
  While it filters, `top` and `ends_at` count the rows shown
  (`row_at`, `place_of`), and `n`/`N` go between `shown_errors`.
  `typed_filter` keeps the typed text across rounds (`pkg12pkg12…`): a
  cost that grows with the text's length shows in its later rounds.

- The PR view's Journey line (NEX-385) draws core's `journey::of`, the
  same stages `pr status` prints. A new stage or wait goes into core;
  the view only words it. A note in a stage's place (a bot's review, a
  close) takes its wait from `Journey::wait_before`, never from a time
  the view picks. Most PR view snapshots show this line: the shared
  `with_detail` fixture has journey facts (opened ready, no approval,
  no queue); `life.journey = None` is the "not read yet" state.

- The `B` list (NEX-387, `components/drift.rs`) builds only the rows on
  screen: building all 2,000 rows each frame took 5.7 ms median (0.4 ms
  now). A popup over a long list does the same. `Memory<u64>` keeps its
  place by PR number, so a PR that moved down stays chosen.
  Its `/` (NEX-411) indexes `List::shown` into the PRs: `List::chosen`
  gives the PR's index in the whole list, which `Memory` keeps. A new
  read calls `List::refresh`, which reads the texts again.
- A fact made of parts (Journey, Base with drift; NEX-411) wraps with
  `labelled_rows`: rows break between parts and start with `·`. Give
  it parts, not one line: `hang` breaks inside a part.

- The issues view (NEX-422, `components/issues.rs`) words core's facts
  only: `issues::fix_of`, `ship_of`, `Standing` and `changes`. Put a new
  rule there, never in the view. Its pane is `Preview::render_top` with
  no key (the facts and the cached description as `Top` lines); call
  `Preview::to_top` when another row is chosen. The app pushes a view
  after `Update::Account`, which it does not replay: a view that needs
  the viewer gets it when built (`IssuesView::with_account`, as
  `PrDetailView::with_viewer`). A sync's pages come as separate
  `IssueTab` updates: the rows they change count together against
  `TINTS_AT_MOST` until a newer whole read (`IssuesView::walk`), or a
  big change in pages tints every row. The row tag, the preview's Ship
  line and `ship:` gate a release on `Ship::tagged` alike.
- A new global key changes every large-header snapshot (the grid) and
  can push a view's key out of a footer or a full grid at 120x35. Put
  it last in `GLOBAL` at priority 9, as `S` and `I`: it takes only free
  cells. Check the changed snapshots by their words (a diff whose only
  new words are the key and its label, or `MORE`), not one by one.

- ratatui's buffer drops control and bidi characters itself: a render
  test cannot see whether a view called `text::clean` (NEX-424 probe).
  Test cleaning on the records or the lines a view builds, not on the
  screen.
- The issues view's Triage tab (`components/triage.rs`) changes the
  view's keymap while it is on screen (`IssuesView::keymap`); its
  dialogs take every key and set `typing`, so the footer leaves its
  hints to the dialog's border.

- The issue view (NEX-423, `components/issue.rs`) words core's facts
  only: `fix_of`, the stored `ship`, `issue_journey::of`. It names its
  issue by `IssueTarget` (an ID, or a ref the cache may not hold), and
  every answer (`IssuePage`, `IssueRead`, `IssueOpened`) names that
  target. Its leave (`on_leave`: `IssueLeft` by target) stops the
  session's reads on every leave; `saves` (`LeftIssue`) only keeps the
  visit and is sent only after a detail was drawn (review of #611: a
  quick Esc kept the poll for ever). Its text column is `Parts`: the description and each comment's
  text are cached `Rc`s (keyed on width, `Theme::stamp` and `texts`,
  which moves only for a new page or `b`); a comment's head (its age,
  ` · new`) is built again only when those words change. A frame copies
  only the rows on screen. Its triage keys run an embedded
  `TriageTab::for_issue`: same staging, same send; its prepare names
  the issue (`TriagePrepare { only }`), so the batch holds it alone
  and the other staged decisions are neither read nor shown (review
  of #611: holding them read every staged issue for one decision).
- Test directory names are per crate: two `Dir::new("issues-page")`
  in one crate removed each other's cache mid-run.
- `:next`'s issue rows (NEX-426) are `Place::Issue` among the PR lanes;
  the cursor on one is `on_issue` (by `IssueId`), and `chosen()` is
  `None` there, so every PR key stays off an issue row. `available`
  lists the keys an issue row takes; `y` works through `o`'s
  `Page::Issue`. The issue preview is `Below::Key(None)`: no read.
- A move's head in the diff (NEX-300) is `Item::Moved(row)`, not a row
  of the diff: seen marks, searches and line counts do not see it. A
  code that matches on `Item` for the row on top takes its row too, or
  the place is lost when the layout changes.
- A terminal link's label may hold spaces (NEX-301): give it the one row
  it is on as its area, since the first place it shows there becomes the
  link. A row a sticky line covers gets none: the header's path can hold
  an author's name.
- An unfolded thread's wrapped lines are kept per width
  (`DiffView::wrapped`), since `b` unfolds them all. Clear it where
  `list` changes. A build wraps only `WRAP_SHARE` bytes of comments
  (#657); past that a thread waits in `Shown::waiting`, with its row
  and no text. `wrap_near` wraps the waiting threads on the screen and
  a page over and under it at once (after each key and in each frame),
  the others a share a frame, and shows them when all have lines.
  A key that puts a row a few lines under the top passes that row to
  `wrap_near` (`jump_thread`, `fold_threads`), or text that comes in
  over it moves it; `G` goes to the end again after the wrap. The test
  `thread_text_that_waits_moves_no_row_on_screen` plays keys in a view
  with a share of one byte and in one with no limit, and compares the
  screens: a new key that moves the diff goes into it.
  One thread also wraps over frames, comment by comment (#744,
  `text_step`): a thread near the screen takes `NEAR_SHARE` a frame
  (`near_left`), the others `WRAP_SHARE`. A near thread shows the lines
  that wrapped, then one more row (`Item::Text(k, len)`) that says the
  rest wraps; a far one shows no text until it is whole. Each call to
  `frame_at` in a test is a frame, with a new share: a test of the
  partial row reads one screen per frame. A test that sets
  `wrap_share` or `near_share` also sets `wrap_left` and `near_left`:
  the first frame uses them.
- Viewed marks that wait (NEX-297) live in the app's `WaitingMarks`, not
  in the diff view: a diff that left and comes back shows them. They are
  drawn per frame from that store, only at the head they were set on.
  `App::take_above` queues them (`ask_marks`) and `next_marks_ask` opens
  the question after each key and update, so every way out of the
  diff does; `leave_views` (quit) must not. A test that needs read-only
  mode sets it before the diff opens: `share_viewed` carries it.
- The contract of every view with rows (NEX-441, doc 73) is one table in
  `tests/support/contract.rs`: views, checks, and `KNOWN`, the breaks of
  today. A break that is not listed fails, and so does a listed one that
  passes: take it out in the PR that fixes it, never add one. A new view
  with rows adds a `View` there and to `every_view()`. `LETTERS` says what
  a letter means; `LETTER_EXCEPTIONS` can only shrink. A
  state check names the view's own words (`View::empty`) and the status
  place: words found anywhere in the frame also sit in a header, and the
  check cannot fail. A view with the shared preview is in `PANED` too:
  the checks run again at 120x30 and 120x35 with the pane below (#642,
  #735).
- A view that keeps its cursor by key reads the chosen key before it
  takes new data: the rows still index the old data (overlap read them
  over the new map and panicked).
- `components/rows.rs` (NEX-441) is the cursor and the scroll of a view
  with rows: after each layout `placed` then `put`, on a move key `moved`
  then `put`, in `render` `window`. The view's `go` does both and its own
  work on the chosen row (a change mark goes). A view says what a row is
  with `Kind`; it never keeps its own offset or page. A filter key uses
  `Gone::First`, everything else `Gone::Place`. Do not store a row's
  index across a read; a key moves, an index does not.
- A view with tabs keeps each tab's place in `rows::Places` (NEX-441):
  `leave` with `Rows::park` and what narrows the rows (`rows::under`)
  before the tab changes, `back` and `restore` after, then
  `placed` finds the item in the rows of now. The list and the issues
  keep `ListCursor` and `Viewport` and fill a `Place` from them; their
  rows come later, so they put it back when the rows come.
- Not connected (`Update::Blocked`, #774): the app holds it
  (`App::blocked`), draws the banner over every view (`form::Blocked::lines`)
  and sends `Command::Refresh` on `r` in every view (`App::retries`). A view
  never keeps it: it asks `Ctx::blocked`, shows a wait only through
  `form::waiting`, and `Fresh` says the header's words. The contract's
  `10 not connected` checks each view. `cache_read` is a failed read of the
  list's rows while the session can be connected: the list's alone
  (`PrListView::unread`); the code does not tell, as a connect that cannot
  open the cache has code `cache` too. Code `rate_limited` offers no `r`.
  With no account the session answers no read of the cache; the app asks
  the `reopen` of each view on the stack again at the first
  `Update::Account`. A view whose data is this machine's says so with
  `Component::local`.
- `Component::subject` (NEX-441, `subject.rs`) says what the cursor is
  on, from what the view holds; it is asked for in each frame, so it
  allocates nothing. A view whose rows name PRs lists its entries in
  `row_verbs` by index (`keys::DIFF`, `CHECKS` and `XRAY`, or the `ROW_`
  ones, which take only free cells): `keys::dispatch` opens them, and the
  view's `run` gets them only to say why it cannot (`answers`).
  `Action::Find` says "opening #n" and why it failed in the app: a view
  keeps no `finding` of its own. What opens late goes through
  `App::open_late`, which never opens over an input, a popup or a dialog.
- Go to (`.`, `components/goto.rs`, NEX-441) lists `entries(subject)`:
  a new link between things is a new `Kind` there, from a field of
  `Subject` that its view fills. `leads` answers the key's hint in each
  frame by the same rules without building the list; the contract's
  `4 go to` compares the two in every view. No entry for what is not
  known, none that needs a read, and none to a view under this one (Esc
  would not come back). A letter is a word to type, never a jump. A
  state word needs the time it was read: a landing's CI has none here.
- `LandedView::at` keeps `focus` until a read holds that commit or the
  user moves; until then the cursor is on no row (`Rows::put(None)`),
  so a key that needs no row (`MOVE`) is available by `passing`.
- What a view says in place of its rows goes through `components/form.rs`
  (NEX-441): never a `Line` of its own for an empty view, no match, a
  failed read or a rate limit. `/` is `FilterLine::render_row` in the last
  row. The contract's `10 no match` checks both in each view.
- Demo mode (#673, ADR 0038): `App::set_demo` puts `demo data` in the
  header's top line right after the name, turns read-only mode on for
  good, and stops the editor, the links and the copy menu. A new place
  that says "read-only" takes its words from `status::no_write(demo)`.
  A new key that starts a program, writes a link or shows a URL needs a
  demo guard and a step in `every_screen_of_the_demo_says_demo_data`
  (`tests/shots/demo.rs`, the `Live` harness: the app in demo mode with
  the live session's answers). `Harness::screen` quotes each line: trim
  the quotes before `starts_with`.
- The PR view's Checked block (#672, `components/checked.rs`) follows
  the Path in the facts and, as the Path, draws nothing while
  `PrView::checked` is `None` (only before the cache read): the PR view
  fixtures in `render.rs` leave it `None`, so their snapshots do not
  move. Facts of another head than the row's say one `not known` row.
  Reviews read before the PR's last update say `not known` (#856): a
  fixture meant to be current sets `pr_updated_at_ms` (as `mockup()`).
  At 71 cells (the facts column) a review row must fit: names are cut at
  14 cells and the words are short (`wants changes`, a 7-cell ID).
- `:next`'s approval facts (#672 part 2) are title tags (`[approval
  old]`, `[bot approval only]`), not parts of WHY: WHY is cut first at
  80 and 120 columns, and an added part there was never seen.
- The Shipped tab (NEX-440, `components/shipped.rs`) is tab 4 of
  `:next`. `tabs::line` numbers tabs by their place, so it shows only
  with tab 3 (Following); a `:shipped` that comes first is kept
  (`shipped_wanted`) and opens the tab when what is followed arrives.
  Its rows group by `shipped::Outcome` in core; pass `(index, &Row)` to
  `shipped::groups`, never look a row up by pointer per row (quadratic at
  5,000 rows). A view's text for the copy menu's last row comes from
  `Component::shared_text` (`CopyWhat::Text`).
- The heading over the path's cells is `follow::PATH_HEAD` (a column of
  cells alone) or `follow::MARK_HEAD` (a mark with its star): never a
  literal. A list draws it only with the column.
- The start view (NEX-453): `App::new` has the list alone, and
  `set_start(Start::Queue)` puts the queue over it. The list stays
  `stack[0]`. Use `App::base()` for the views that stay under a
  top-level view, never 1.
