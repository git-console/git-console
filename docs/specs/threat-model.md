# Threat model

Status: written 2026-10-16 for the code on `main` at that date.
This document names what Git Console protects, from whom, and how. Each control
names its code or test; each threat names its known limits. To report a
weakness, see `SECURITY.md`. Paths are relative to the repository root;
a short name such as `client.rs` is the file named in full before it.
Cite a symbol (a function, a constant, a test), not a line number: lines
move. Some older line references remain.

## Assets

1. **The token**: it reads and writes as the user.
2. **Private host text** (titles, bodies, comments, diffs, CI logs, repo
   and branch names): in the cache, on the screen, in agent output; never
   in the logs.
3. **The user's host account**: Git Console can review, comment, merge, close,
   reopen and re-run CI as the user, and comment on, label, assign,
   close, reopen and transfer issues.
4. **The terminal**: screen, clipboard, links, notifications, and the
   shell that the user pastes into.
5. **The agent that reads Git Console's output**, and what it can do.

## Actors and trust boundaries

| Actor | Trust | What it controls |
|---|---|---|
| The host's API (GitHub) | Transport only (TLS) | Answers; their content is data |
| Any GitHub user | None | Titles, bodies, comments, branch names, file text, check names, CI logs |
| Job-log storage (another host) | None | A signed link and a log body; it gets no token |
| The local user | Full | Config, environment, gh login, editor and browser |
| Other local users | None | Must not read the cache, state or logs |
| Other processes of the same user | Same as the user | Git Console does not defend against them |
| Agents that run the CLI or `gic mcp` | Partial | They act for the user; host text can steer them |
| Child processes (gh, editor, browser, clipboard tool, tmux) | The user's choice | They get no host text, only checked parts |

## T1. Token theft or leak

The token reaches a log, an error, output or a crash report, or goes to
another host.

Controls:
- Sources: `GH_TOKEN`, `GITHUB_TOKEN` (github.com, `*.ghe.com`) or
  `GH_ENTERPRISE_TOKEN`, `GITHUB_ENTERPRISE_TOKEN` (other hosts), then
  `gh auth token --hostname <host> [--user <login>]`
  (`crates/github/src/auth.rs:46`). An explicit account takes its token
  only from gh (`auth.rs:59`). Without one, `GH_HOST` picks the host, as
  in gh (`account::gh_host`): the variables are still chosen by
  that host, so a github.com token never goes to another host. The
  Enterprise variables name no server, so Git Console reads one only for the host
  that `GH_HOST` names (`auth::names_this_host`): a host known only from
  the cache or the last session gets gh's token or none, and Git Console takes
  the variables out of gh's environment, as gh would read them itself.
  Tests `an_enterprise_token_goes_only_to_the_host_gh_host_names`,
  `enterprise_hosts_ignore_github_com_tokens`. Messages
  name a variable that is set but not read, never its value. gh's output goes only into the value,
  capped at 64 KiB; its stderr is dropped (`auth.rs:156-175`).
- The token is a `SecretString`. One place exposes it: the `Authorization`
  header, marked sensitive (`send_with` in `crates/github/src/client.rs`).
  `Token`'s `Debug` prints `[redacted]`. Git Console never writes the token to
  disk or injects the resolved token into a child's environment. Children can
  inherit token variables already in the user's environment; see T7.
- A token the host refuses (HTTP 401) is resolved again the same way,
  never kept or stored: since gh 2.108 a new sign-in's token expires
  after 8 hours, and gh renews it. The client asks
  first, for every read (`Client::renewed`): it runs `gh auth token`
  once, at most once a minute, reads whose token the new one is, and
  sends the read again only for the same user ID and the same scopes. A
  token from a variable is not asked for again. When the client has no
  token that fits, the refusal goes on as before. A sync, a detail read, a log read, a prefetch or a write
  that meets the refusal asks for one reconnect
  (`Session::reread_token`), and `watch pr` and `watch mine` connect
  again once per row of refusals (`watch::run`, `session::mine`). Each
  reconnect runs
  `gh auth token` once and reads the account again. A token of another
  account gets its own cache: the old account's open PR, log and
  prepared write are never read or sent with it
  (`Connected::same_account`, `Session::connected`), and a watch ends.
  A refused write is never sent again by itself. A read that runs
  again and is refused again asks no more until it works, so nothing
  loops. An organization's denial is no refusal
  (`session::token_refused`). Tests: `expiring_token` in
  `crates/core/src/session/tests.rs`,
  `watch_pr_reads_an_expired_token_again_once`, `renewed_token` in
  `client.rs`.
- Requests go only to URLs Git Console builds: the host's GraphQL endpoint
  (`graphql_endpoint`) and REST paths that `checked_path` accepts (no
  other host, no `.` or `..` segment, no `\`). https only; no
  redirect is followed (`Client::build`, test
  `redirects_are_never_followed`), but one: a repo looked up by a name it
  had before, to `/repositories/{id}` below the same REST root, once
  (`Client::rest_get_repo`, test
  `a_renamed_repo_is_read_under_its_name_now`). A PR URL of another host is refused
  (`crates/core/src/agent.rs:512`).
- A test client takes only an http loopback URL with no user or password, and
  parses it to check (`Client::for_local_test`, `is_loopback_http`). Release
  builds ignore `GIC_DEBUG_GITHUB_URL` (`debug_github_url` in
  `crates/gic/src/session.rs`). No `GIC_DEBUG_*` variable is read by a release
  build, and none of their names is in it: each read is under
  `#[cfg(debug_assertions)]`, not `cfg!`, which leaves the read to the
  optimizer. Test `every_debug_variable_is_read_only_in_a_debug_build` reads
  the sources; it builds nothing.
- A proxy that the environment names and Git Console cannot use (SOCKS, a value
  that is no URL) stops the request (`client::proxy_refusal`); reqwest
  would go around it. The message names the variable, never its value,
  which can hold a password. Each client checks its own host: the API's,
  the log storage's and the update check's. Test
  `a_proxy_gic_cannot_use_is_an_error`.
- Job logs: a second client reads GitHub's signed link without the token
  or GitHub headers, follows no redirect, and reads only https
  `*.blob.core.windows.net` or the account's host and port (`Client::job_log`,
  `log_host_allowed`).
  The link is never logged or put in an error (test
  `a_link_to_another_host_is_not_followed`).
- A refused write's words name the repo, the login and the label: the
  log gets only that the write was refused (`Error::WriteRefused`,
  test `logs_keep_the_status_and_drop_host_text`). A bad argument stays
  `Error::Usage`, whose words are the command's own.
- Error lines in the log use `Error::log_text`, which keeps only the
  host and the HTTP status of a host error (`crates/core/src/error.rs`),
  and the file and position of a config error: toml quotes the line,
  which can name a private repo.
- GitHub's notices of API changes (the `Deprecation`, `Sunset` and
  `Warning` headers, and GraphQL `extensions.warnings` and `warnings`)
  are the one host text the log holds (`crates/github/src/notices.rs`).
  They are GitHub's words about its API, not repo content. Each is
  cleaned and cut as other host text (`host_text`, 200 characters). No
  ID is logged: a warning's `data` is left out, the IDs it names become
  `<id>` in the message (GitHub's ID-migration warning names the legacy
  ID of a repo there), and so does any other token that reads as an ID
  (12 or more base64 characters with a letter and a digit). Each
  distinct notice is logged once a run for each host, and a run logs at
  most 32. They never reach the screen or the JSON output. Tests
  `each_notice_is_logged_once_a_run`,
  `id_migration_warnings_are_one_notice_with_no_id`,
  `a_notice_logs_no_id`.
  A request's log line holds its method, host, status and time
  (`Client::send_raw`). Test
  `a_host_error_reaches_the_terminal_but_not_the_log`.
- gh runs with `GH_TELEMETRY=0` and `DO_NOT_TRACK=1` (`auth.rs:166-167`).
- The update check is the one request that is not for the account: a
  GET of Git Console's latest release on `api.github.com` only, with no token,
  cookie or identifier, no redirect and a 1 MiB cap (`client.rs`,
  `latest_release`). Its words come from the parsed version and a fixed URL,
  never from the release's text (`crates/core/src/update.rs`). It asks by the
  repo's numeric ID (`RELEASES_REPO_ID`), not by its name: after a rename the
  old name can go to another person, whose release would then get Git Console's
  update command (`gh skill` had this: GHSA-q2rq-2r2v-2jm5). When the answer
  names another repo, the notice is a link to it and no command. Tests
  `a_renamed_repo_gives_its_link_and_no_command` and
  `the_releases_repo_id_is_the_repos` (a new repo must set its ID).
- To pick the update command, the update check reads the dist installer's
  receipt (`<config home>/git-console/git-console-receipt.json`), a
  local file any process of the user can write. It reads at most 64 KiB, off
  the render path. The receipt only picks one of two fixed commands, built from
  `RELEASES_REPO` and the parsed version: no text from it is shown, logged or
  run. A receipt that does not parse, or names another repo, version or folder
  than the running binary's or the installer's folder now, gives the release
  page (`update::Channel::find`).

Limits: an environment token goes to the session's host, as with gh.
The header's text copy is freed without being zeroed, so a core dump or
swap can hold the token.

## T2. Terminal escapes and Trojan Source

Host text carries escape sequences that redraw the screen, set the
clipboard or make a link; bidi and invisible characters that make code
read differently (CVE-2021-42574); or text that people cannot see.

Controls:
- `text::clean` (`crates/core/src/text.rs:15`) makes control characters
  (C0, DEL, C1) and the bidi and zero-width format characters spaces. It
  drops every other Unicode Default_Ignorable_Code_Point: Tags,
  both blocks of variation selectors, Hangul fillers, the combining
  grapheme joiner, Mongolian selectors, the unassigned ignorables and
  the shorthand and music format controls. It also takes the invisible
  format controls that are not ignorables: U+FFF9–FFFB (interlinear
  annotation) become spaces, U+13430–1343F (hieroglyph format
  controls) go. One U+FE0E or
  U+FE0F right after a character that shows stays. Spaces other than
  U+0020 (`odd_space`: U+00A0, U+1680, U+2000–200A, U+202F, U+205F,
  U+3000, and the separators U+2028 and U+2029) become U+0020:
  a mix of them carries about 3.5 bits a character, and U+2028 can draw
  zero wide. A character keeps at most 8 combining marks (`MARKS`), and a
  text never starts with one: many terminals draw a tall stack over the
  rows around it. Real scripts need 4 at most. It reads the same tables
  (`ignorable`, `odd_space`, `combining`) as the check of sent text (T3). `clean_code`
  (`text.rs:57`) does the same for diff lines and keeps the indent; a
  file's text shown around its hunks goes through the same
  `shown_code`, in the session's blocking worker. Used
  by the TUI, CLI human output (`crates/cli/src/feeds.rs`), host error
  text (`message_of`, cut at `MAX_HOST_TEXT`, 200 characters) and CI logs after
  `strip_escapes` (`crates/core/src/ci_log.rs:160`). Tests
  `hidden_tag_text_never_passes`, `hidden_carriers_never_pass`,
  `escape_sequences_in_titles_never_reach_the_terminal`,
  `odd_spaces_show_as_plain_spaces`,
  `a_character_keeps_a_few_combining_marks`.
- The whole path is tested: `hostile::poison`
  (`crates/gic/tests/fixture/hostile.rs`) puts one hostile text into each
  text column of a filled cache. `no_command_prints_a_hostile_character`
  runs the read commands, as text and as JSON, and
  `no_view_draws_a_hostile_character` reads the bytes that the main views
  send. A new column gets the text unless `is_structure` names it; a new
  command or view needs a line in the test.
- Text from the config and from arguments is not host text, but a config
  can come from someone else. `Section::new` and the issues' `Tab::new`
  clean a title that holds hidden characters (`text::clean_name`). Every
  error and every `doctor` line for a person goes through
  `text::clean_lines`. JSON keeps an error's words as they are.
- Imitation: host text that writes Git Console's own words. A title's
  `[approved]` has not the look of the tag (`Theme::tag`), the login
  `you` is `@you`, and a description, a comment and the later rows of a
  long title start deeper than section heads and fact labels
  (`doc::rows`, `text::title_rows`). Tests: `host_text` in
  `crates/tui/tests/render.rs`. Known limit: under its own head, a
  description can still write rows that read as a review or a check.
  No write rests on it: the confirm dialog puts a bar before host text,
  and shows the state that Git Console read.
- Width: text that Git Console measures narrower than the screen draws it
  loses its end at the row's edge with no mark, so a PR could hide the
  end of a diff line, and a path could push Git Console's own words
  (`(outdated) resolved`, `hidden (spam)`) off a thread's row. ratatui
  draws a row piece by piece (a letter with its marks) and stops at the
  first piece that does not fit; its own `Span::width` and `Line::width`
  count the text as a whole with unicode-width, which gives a halfwidth
  sound mark (U+FF9E, U+FF9F) 0 cells where 1 is drawn, and an Arabic
  lam-alef pair 1 where 2 are drawn. The TUI measures only with
  `text::width`, `span_width` and `line_width`
  (`crates/tui/src/components/text.rs`): the sum of ratatui's own
  pieces and their cells. Every cut, pad and wrap (`fit`, `fit_middle`,
  `wrap`, `wrap_line`, `visible`, the diff's code rows and its wrap
  rows) walks `text::units`: those pieces, and the chars of a piece
  wider than 8 cells or than the row, because ratatui draws no piece
  wider than the row (one char under 300 sound marks did not show at
  all). `crates/tui/clippy.toml` bans `Span::width` and `Line::width`.
  This holds for text that did not go through `clean` too. Tests
  `width_is_the_cells_ratatui_draws` (a sweep of hostile texts against
  `Paragraph` and `Buffer::set_stringn`: a ratatui that draws another
  width fails it), `a_fitted_text_is_drawn_in_its_cells`,
  `wrapped_rows_are_drawn_whole`,
  `a_line_with_sound_marks_wraps_and_keeps_its_end`,
  `a_cut_line_with_sound_marks_says_so_and_scrolls_to_its_end`,
  `a_char_under_a_run_of_sound_marks_still_shows`,
  `a_line_counted_as_one_row_is_drawn_in_one_row`,
  `a_thread_row_keeps_its_words_after_a_path_with_sound_marks`.
  ratatui's own `Line` widget (0.30.2) puts each span after the one
  before by unicode-width, so in a single row a host text with these
  characters lost its last cells under the next span. The TUI draws
  every single row (the header, titles, column heads, status and detail
  lines) through `text::Row`, which places it as a `Paragraph` does, and
  pads a block's title to the cells it draws (`theme::block_title`):
  ratatui gives a title the cells unicode-width counts. Tests
  `a_row_after_host_text_shows_all_of_its_words`,
  `a_block_title_shows_all_of_its_host_text`.
- A landing's runs: workflow names, job names, a commit's first
  line and a run's raw conclusion reach the runs view, the breadcrumb, the
  header's messages and the job log. All go through `clean` before they
  show, and jobs are read only for runs of the commit the user opened. The log itself reaches the same view as a PR's job log,
  by the job's numeric ID, under the same rules. Of a run's jobs the cache
  holds the job count and, of an attempt that ended, the failed
  jobs: ID, name, state and times. The
  names of a landing's cancelled workflows reach its row, the preview and
  `landed`'s JSON `cancelled` field: `clean`ed, and tagged untrusted.
- A landing's rollup: two more GraphQL reads per landed sync,
  by the repo's node ID and checked oids (`rollups.rs`): GitHub's state
  word, and for a failing landing the names of its checks (an app's
  name, an Actions workflow's name, a status's context). The state is
  stored verbatim and only compared with known words; a word Git Console does
  not know reads "not known". Failed check names are stored as a JSON
  array in `landed_commits.rollup_failed`, and reach the row, the
  preview, the red banner, `C`'s runs view and the JSON
  `failed_checks` field of `landed` and `branch` records: `clean`ed,
  and tagged untrusted. A check's details URL is not read. The failed
  push and merge-queue workflow names of the same read are
  stored in `rollup_failed_push` and reach the same places. The names of
  the checks that passed are stored in `rollup_passed` and only
  compared with the failed names: no view shows them. A check
  name can now name a `red` entry, the red line and the `:ci` board,
  under the same rules. Landed's Health tab shows workflow
  and check names in its rows and preview, and in the `/` filter that
  Enter writes (`check:NAME`; a name the grammar cannot write as one
  word is refused, never written). They reach the `meta` record of
  `gic landed` too (`red_streaks[].workflow`): `clean`ed, listed in
  `untrusted_fields`, and the meta's trust takes the repos of the
  streaks, not only of the rows.
- PRs that close the same issue: the titles and logins of open
  PRs from any repo and author, also outside the user's queue, reach
  `:next`'s popup and `gic next --json` (`duplicates`). Both go through
  `clean`, and a row with a duplicate from another repo takes the
  strictest label of its repo and the duplicate's: `private` for a
  stored private repo, `unknown` for one Git Console does not store;
  `meta.trust` counts it. Enter opens such a PR only through `Find`, by repo and
  number, never by a URL from the host. Test
  `every_record_shape_is_golden` (an escape in a duplicate's title).
- `_` in the diff folds only changes whose sole difference is
  ASCII whitespace, as git's `-w` does: a change that adds a no-break,
  zero-width or other odd space is a real change and is never folded
  or drawn faint (test
  `whitespace_only_lines_and_hunks_are_marked`).
- Hidden characters in code are shown, not only removed, as
  GitHub's banner for hidden or bidirectional text does.
  `text::hidden_chars` counts, with the rows in the session's blocking
  worker, what the check of sent text (T3) would refuse, less control
  characters: so emoji sequences, joiners in words, subdivision flags,
  tabs, a CRLF file's `\r` and a byte-order mark at the start of a
  file's first line raise no alarm. Odd spaces count.
  The diff's file header says `N hidden characters` for its hunks'
  lines and its lines shown around them; each such line has the
  `hidden` mark (`◌`, ascii `%`, colour `notable`) in its gutter,
  before a thread's mark. The PR view marks a thread's code lines the
  same way (`threads::hunk_hidden_chars`), and `pr threads` gives
  `hidden_chars` per thread (its kept hunk lines, also a part the 2 KB
  cut drops). Tests `code_counts_what_a_sender_could_not_type`,
  `lines_and_files_count_hidden_characters`,
  `shown_file_lines_add_to_the_count`, `diff_hidden_characters_80x24`,
  `a_threads_hidden_characters_are_marked`,
  `every_record_shape_is_golden`.
- Code blocks in markdown bodies: the description, review
  thread comments and conversation comments. A ```suggestion block is
  code that GitHub's "Commit suggestion" button commits as it is, so a
  reviewer who read it in Git Console could commit a hidden payload from the
  browser. The same count marks them: `Doc::parse` (off the UI loop,
  with `PrView::doc`) puts a `Kind::Hidden` line before such a block
  and a count on each of its lines. For comments and reviews shown line
  by line, `markdown::hidden_code` finds the blocks with the same
  parser, only for a body that holds a hidden character: for the PR
  view on the cache thread with the PR (`PrView::code`, by comment ID
  and review), for a thread unfolded in the diff when it unfolds. The
  PR view marks a review's first lines too. The block says `N hidden characters`, a suggestion
  `suggestion holds N hidden characters` (bold); each line has the
  `hidden` mark. Records that print a cleaned body (`pr show` `body`,
  `review`, `comment`; `pr threads` and `agent-context` thread
  comments) give `code_hidden_chars`; the `agent-context` Markdown
  counts them per thread. Tests
  `hidden_characters_in_code_blocks_are_counted_on_each_line_and_block`,
  `hidden_code_names_the_lines_of_a_body`,
  `emoji_and_joined_words_in_code_are_not_hidden`,
  `hidden_characters_in_code_blocks_200x50`,
  `diff_thread_suggestion_hidden_80x24`,
  `pr_show_counts_hidden_characters_in_code`.
- OSC 8 links: only refs that Git Console draws. `web::url`
  (`crates/core/src/web.rs:84`) builds the URL from checked parts: the
  host, `owner/name` (letters, digits, `-_.`), a number, 40 or 64 hex
  digits, a comment's ID. Never from host text (a check's details URL, a
  link in a body), with one exception: a diff's hunk links to its lines
  (`Page::Blob`), and a file's path is host text. Each byte of it
  but letters, digits and `-_./` is encoded as `%XX`, and a path with an
  empty part, `.` or `..` has no link. `terminal::link` checks the URL
  again with `is_built` (https, only `A-Za-z0-9-_./:` and whole `%XX`
  escapes, at the end `#L1-L2` or `#discussion_r1`) and takes only an
  ASCII label. Such a link is never opened by a key: `web::command`
  refuses a URL with `%`, which Windows' `cmd` would expand
  (`crates/tui/src/terminal.rs:352`, `web.rs:240`).
- OSC 52: write only, never a query; base64, so no byte ends the sequence
  (`crates/core/src/clip.rs:154`); at most 100,000 bytes (`clip.rs:21`).
  It copies a URL, a ref, `#n`, `gh pr checkout n -R owner/name`,
  `gic agent-context '<URL>' [--account login@host]` (from checked parts,
  never the PR's text), a title
  cleaned to one line, or a head branch that passes `checked_branch` and
  is not from a fork (`web.rs:65`, `web.rs:160`).
- OSC 9 alerts: Git Console's words and a cleaned name, then printable ASCII
  only (`alert::text` in `crates/core/src/alert.rs`). An alert of a followed
  change names its PR alone: no title, and no tag name.
- `/` value completion puts host text (labels, logins, repo
  names) into the filter's input. `filter::complete` offers only a value
  that `text::clean` leaves as it is, so no control, bidi or invisible
  character reaches the input through it; the popup and the ghost text
  are cleaned when drawn. Test `a_token_completes_its_values`.
- `:xray path` completion puts host text (file paths of the
  repo's stored PR and commit file lists) into the `:` bar's line. The
  cache read (`read::repo_paths`) keeps only a path that `text::clean`
  leaves as it is: the bar draws its line as typed. A path with a space
  or a quote goes in quoted (`shlex`), so the bar's parser reads it back
  as one word. Test `a_repos_paths_come_from_every_stored_file_list`.
- The diff's `/` compares the user's query with code, hunk
  sections, paths and thread text in the session's worker (`diff::find`). Host text is
  only read there: it is cleaned (`text::clean`) as the diff shows it,
  never run, and offers no value to the input. The query is literal: no
  pattern syntax reaches a regex engine.
- `:xray pr`: the x-ray cleans commit headlines, author names
  and logins, paths and each thread's first words when it draws them
  (`crates/tui/src/components/xray.rs`); `gic xray pr` cleans them in
  its records, which its human output prints (`agent::xray_records`).
  `o` opens a commit page that `web::url` builds from a checked oid.
  Test `every_record_shape_is_golden` (a bidi character in a headline).
  Versions add more host text: who pushed (a force push's
  actor or an activity event's actor), a replaced head's message, and
  each review's author. The x-ray cleans them when it draws them; the
  records clean them and name them in `untrusted_fields` (`pusher`,
  `headline`, `reviews.author`). The branch name used to match stored
  push events (`head_ref`) is only compared in SQL as a bound value,
  never built into a query, a path or a URL. Test
  `every_record_shape_is_golden` (a bidi character in a pusher).
  A base change adds the branch names GitHub gives
  it (`previousRefName`, `currentRefName`; `oldBase`, `newBase` for
  one GitHub made itself). The x-ray cleans them when it
  draws them (`base_line`, and `left_line` for the new base's name
  under it). The cache stores them as bound values;
  they go into no record, no path and no URL. The commits that left
  with a base change are oids from two stored reads, keyed
  by the event's node ID; no host text is stored with them. Each read
  also stores the base branch's name (`baseRefName`, host text) as a
  bound value; Git Console only compares it with the event's names in Rust.
  It goes into no query text, record, path or URL.
  The events sync's read of a push's PR by its branch sends
  the pushed branch name (host text from the activity feed) only as a
  GraphQL variable (`pullRequests(headRefName:)`), never in a query, a
  path or a URL. Its answer adds only PR numbers, OIDs, counts and
  flags (`crates/github/src/landed.rs`).
  `ci failures` reads the tip of the PR's base branch: the
  base branch name (host text from the PR) goes only in a GraphQL
  variable (`ref(qualifiedName:)`), never in a query, a path or a URL
  (`crates/github/src/rollups.rs`). The check names of the base and of
  the PR's older heads are only compared with the PR's failed checks;
  the records add states, checked oids, numbers and times, never those
  names.
  The diff's line card adds the headline and author of
  a commit a blame names, PR titles and authors, a release name and the
  first words of review threads. The card cleans them when it draws
  them (`crates/tui/src/components/line_card.rs`); a thread's words are
  cut to 200 characters first. The file's path (host text) goes only in
  a GraphQL variable (`blame(path:)`); the repo's name is checked, and
  a commit's PRs are read by the repo's numeric ID and a checked oid
  (`crates/github/src/blame.rs`). A PR of another repo of the network is
  dropped: its number is not this repo's. Test
  `the_rows_hold_clean_text_and_fit`.
  Compare (part 2) adds paths from the two heads' trees and
  from GitHub's compare. The view cleans them when it draws them
  (`crates/tui/src/components/compare.rs`). Paths never go into a
  query, a REST path or a URL: trees are read by checked oids, and REST
  compare paths are built from the repo's numeric ID and checked oids
  (`crates/github/src/compare.rs`). `o` opens a two-dot compare that
  `web::url` builds from two checked oids.
  The line diff between two versions (part 3) adds the text of
  both versions of a file: code, drawn through the diff view's own
  cleaning and hidden-character marks, as a PR's diff is; a plain
  push's GitHub patch too. A side without an oid is read by an
  expression `<oid>^{tree}:<path>`, and a side GitHub has no blob for is
  looked up in its directory (`<oid>^{tree}:<dir>`, to tell a
  submodule): the oid is checked, and the path (host text) goes only in
  a GraphQL variable, never in a query, a REST path or a URL
  (`crates/github/src/blobs.rs`). The plain push's patch comes from the
  compare part 2 reads, by numeric repo ID and checked oids. The view
  offers no write: it is not the PR's diff.
  After a rebase the compare and the line diff read GitHub's
  compare of each version's merge base and its head: REST paths built
  from the repo's numeric ID and two checked oids. Its paths, section
  texts and patches are host text: cleaned when drawn, stored only as
  paths and counts. For colour the line diff reads the file at both
  merge bases by the same expression with a checked merge-base oid; the
  path stays in a variable. A patch line starts with its patch's mark,
  which Git Console writes; the rest is the host's line, cleaned when drawn.
  To find a rebase only the compare reads, for at most 8
  files, the blobs at the four commits by checked oids (the path stays
  in a variable) and merges them in memory, on the blocking pool with a
  1 s limit. The text is compared, never run, shown or stored; only the
  answer is stored, as the file's place among the base's files.
- The PR list's preview shows host text of the selected PR
  beside the list or below it: its title, author, labels, check names, reviewers'
  logins and its description. It reads the cache only, and draws each
  through `text::clean` or the description's parsed `Doc` (folded,
  with the same hidden-character marks as the PR view)
  (`crates/tui/src/components/preview.rs`). It adds no write and no
  host read.
- `gic xray compare` and the MCP tool `xray_compare` pass the
  paths of a stored compare to an agent: each file's `path` and
  `previous_path`, cleaned (`text::clean`) and named in
  `untrusted_fields`; the human output prints the same cleaned values
  (`agent::xray_compare_records`). The two versions the caller names
  are checked before anything runs: `vN`, or 7 to 64 hex characters
  (`xray::pair::Named`); a whole oid goes to GitHub only as a GraphQL
  variable and in a REST compare path, as `c` in the TUI sends it, and a
  short one only picks a stored head. The cursor holds only numbers and
  two checked oids. `--sync` reads what `xray pr --sync` and `r` in
  "Versions compared" read, under the same caps, and sends nothing
  while a stored rate limit holds. `:xray compare` opens the same view
  as `c` in the x-ray: no new host text reaches the TUI.
- A PR's journey adds host text to the `pr status` record
  and the stored detail: who merged (a login), GitHub's reason for a
  removal from the merge queue, and a release's tag. The record cleans
  them and names `journey` in `untrusted_fields`. The record's
  `standing.release` is a tag name: cleaned, and `standing` is named
  too. Test
  `every_record_shape_is_golden` (escape and bidi characters in each).
  The detail read gains no request and no write.
- What was checked on a PR's head adds host text to the PR view
  and to the `pr status` record: reviewers' logins, required check
  names, the owners a stored CODEOWNERS names, and the base branch. The
  view and the record clean each; the record names `checked_on_head` in
  `untrusted_fields`. A stored CODEOWNERS is parsed by the linear matcher
  of `xray path`, never run. The detail read asks each latest review's
  commit in the same query: no new request, no write. A stored commit
  that is no commit ID is not stored.
- Time left for a PR's checks adds a check's name and workflow
  to `pr status` and to `ci <PR>`'s meta (`checks_end`): cleaned, and
  named in `untrusted_fields`. Its numbers come from stored check
  history: no new request, no write.
- Base drift sends the PR's base branch name in a REST compare
  path, percent-encoded (`landed::encode`: only unreserved characters
  pass, so `/`, `?` and `#` cannot change the route; the client refuses
  `.` and `..` segments), and the head only when it is an oid. It adds
  host text to the `pr status` record: the base branch name (cleaned;
  `drift` is in `untrusted_fields`) and the numbers of other PRs. The
  merged PRs it stores (titles, authors, file paths) are the `xray
  path` store's (rule 48), filled for a repo without a path read too;
  the daily prune removes them as before. No new write. The PR view
  shows them in the Base line's `B` list: other PRs' titles, authors and
  file paths, cleaned (`text::clean`) and cut to their column; Enter and
  `d` find a PR by its stored number only.
- `gic ci` and `gic ci <PR>` pass the CI board and a PR's
  stored checks to an agent: PR titles, authors, repo names, landed
  headlines, workflow and check names and each check's details URL. The
  TUI's `:ci` views showed them already; the records clean each value
  (`text::clean`) and name them in `untrusted_fields`; the human output
  prints the same cleaned values (`agent::ci_board_records`,
  `agent::ci_checks_records`). A check's URL is host text: printed, never
  opened, never built into a request. `--sync` reads what `next --sync`
  and `landed --sync` (the board) or `pr show --sync` (a PR) read, under
  the same caps. Test `every_record_shape_is_golden` (a bidi character
  in a workflow name). Each check's `description` (a check
  run's output title or a status's description, set by any app with
  check or status access) is host text too: cleaned, in
  `untrusted_fields`, never acted on.
- The MCP tools `pr_show`, `xray_path`, `ci` and `ci_checks`
  return the records of `gic pr show`, `gic xray path`, `gic ci` and
  `gic ci <PR>`: the same cleaned host text, named in
  `untrusted_fields`, to an MCP client. `xray_path`'s `repo` and
  `path` pass the CLI's checks, as typed; they reach GitHub only as
  `gic xray path --sync` sends them.
- The top line's main red badge shows a repo's full name
  from the cache on every view, through `text::clean`. It adds no write
  and no host read.
- `:xray path` adds host text: merged PRs' titles, authors,
  file paths and reviewers' logins, a repo's default branch name, and
  its CODEOWNERS file (patterns and owners, stored whole in the cache).
  The view cleans them when it draws them
  (`crates/tui/src/components/xray_path.rs`); `gic xray path` cleans
  them in its records and names them in `untrusted_fields` (`title`,
  `author`, `paths`, `path`, `branch`, `pattern`, `owners`, `login`).
  The path (typed, or taken from a PR's files with `T`) goes only in a
  GraphQL variable (`HEAD:<path>`) and in SQL as a bound value, never in
  a query text, a REST path or a URL. The search query holds the repo
  name and the branch only when they are plain names (letters, digits,
  `-`, `_`, `.`, `/`); anything else is not searched
  (`crates/github/src/paths.rs`). The CODEOWNERS matcher is an automaton
  that reads each character of a path once, so a pattern built to make
  a backtracking matcher slow costs nothing
  (`crates/core/src/xray/codeowners.rs`, test
  `a_hostile_pattern_stays_fast`). Records carry no next command built
  from the path: `sync_needed` says to run the same command with
  `--sync`.

- The last wall (`output::walled` in `crates/cli/src/output.rs`): every
  text a command prints goes through it, on stdout and on stderr. It
  holds where a place forgot `clean`, or where JSON keeps an error's own
  words: `serde_json` escapes C0 but writes DEL, C1 (U+009B starts an
  escape sequence), bidi controls and line separators as they are. In
  JSON they become `\uXXXX`, the same value; in text for people a space.
  Tests `no_control_character_reaches_the_terminal` and
  `a_c1_control_in_the_config_does_not_reach_the_terminal`.

Limits: `clean` keeps look-alike letters; they cannot start an escape
sequence. A copied title is still host text. Hidden characters in host
text other than code (titles, bodies, comments) are removed without a
count. A hunk's `@@` section text is cleaned but not counted: it copies
a line of the file.

## T3. Prompt injection into agents

Host text tells an agent to send a write, or to copy private text into a
public repo (the "lethal trifecta"), or to hide private text in a write
that a person approves without seeing it.

Controls:
- JSON and MCP output is cleaned the same way (`text::clean`, T2): no
  default-ignorable character that can hide text reaches it.
  Before, runs of VS1–16 ("emoji smuggling", 4 bits each), Hangul
  fillers and the other ignorables outside Tags passed. Whatever `clean`
  gives, the check of sent text below accepts: both read the same
  tables. Spaces other than U+0020 reach agents as U+0020. A
  space that `clean` puts in place of a bidi or zero-width character
  shows as a gap. Tests `what_clean_gives_is_never_refused_as_hidden`,
  `hidden_characters_never_reach_the_json`.
- The text of a write (a review body, a comment, a reply) holds nothing
  a person cannot see: `review::check_body` refuses control
  characters and every Unicode Default_Ignorable_Code_Point (Tags,
  variation selectors, bidi controls, zero-width characters, Hangul
  fillers, unassigned ignorables) and the invisible format controls of
  shorthand, music and hieroglyphs (`text::hidden_in_sent_text`) with
  `usage` (2), before anything is sent, in the CLI, the TUI and `gic mcp`
  alike. It keeps line breaks, tabs, one U+FE0E or U+FE0F right after a
  character that shows, a joiner between two visible non-ASCII
  characters (emoji sequences, Persian and Indic words) and the three
  subdivision flags. Tests `bodies_with_hidden_characters_are_refused`,
  `a_body_with_hidden_characters_is_never_sent`.
- Spaces other than U+0020 in a text the user sends (`text::odd_space`:
  a pasted no-break space, the U+202F of French typing or a CLDR date)
  become U+0020 before the check, and the confirmation and the dry run
  say how many (founder, 2026-10-25; `write.spaces_replaced`).
  The plan ID is of the text with plain spaces, so `--confirm` sends
  exactly what the dry run showed: no space can carry bits to GitHub.
  Tests `odd_spaces_become_plain_spaces_and_the_plan_says_so`,
  `odd_spaces_in_a_body_are_sent_as_plain_spaces`,
  `the_confirmation_says_how_many_odd_spaces_became_plain`.
- An error's `message` can be the host's text: GitHub's message
  for `host` and `host_refused` (a required check's name, a GHES
  pre-receive hook's output), and its words for a node that is gone
  (`not_found`). It is cleaned and cut at 200 characters
  (`host_text`), and the error line names it:
  `"untrusted_fields":["message"]` (`Error::untrusted_fields`,
  `crates/cli/src/output.rs` `render_error`, which `gic mcp` prints
  too). The MCP instructions and the skill say that such a message is
  data. The `remediation` is Git Console's own and never says to do what the
  message says. A `not_found` that Git Console wrote itself (`NotCached`) has no
  tag. Limit: a `not_found` of the provider that Git Console worded itself
  (`{path} on {host}`) is tagged too; a tag never claims Git Console's own words
  are safe to obey, so this errs on the safe side. Tests
  `an_error_with_host_text_tags_its_message`,
  `a_host_error_reaches_the_terminal_but_not_the_log`.
- `meta.untrusted_fields` names the fields with host text. Each row has
  `trust {integrity, confidentiality}` (`crates/core/src/records.rs:38`).
  A record that names an item of another repo holds that repo's name:
  a public issue closed by a PR of a private repo names the private
  repo. Such a record takes the strictest label of its own repo and
  each repo it names (`Visibility::host_text`), and `meta.trust`
  counts it: issue `fix_pr`, `ship_pr`, `closed_by_pr`, `duplicate_of`
  and `fixes[].pr`, a triage row's staged transfer or duplicate, the
  duplicate of an issue write, YOUR ISSUES `fixes`, `next`
  `duplicates` and a release's `fixes`. A repo Git Console does not store is
  `unknown`, never `public`. `issue triage`'s `meta.trust` also counts
  each repo of `meta.repos`. Tests
  `the_meta_takes_the_label_of_each_repo_it_names`,
  `a_list_row_takes_the_label_of_each_repo_it_names`,
  `a_status_takes_the_label_of_each_repo_it_names`,
  `a_write_takes_the_label_of_the_duplicate_repo`,
  `a_staged_write_to_another_repo_takes_its_label`,
  `next_rows_take_the_label_of_each_repo_they_name`.
  Comment bodies are cut at 4 KB and marked `hidden_markup` when they hold
  text that a reader of the page does not see (`threads::hides_markup`).
- `pr show` and `agent-context` bring PR bodies, reviews,
  conversation comments, thread comments, check names and CI logs to an
  agent in one call: a new place host text reaches agents, and the
  CamoLeak attack (CVE-2025-59145) hid its order in an HTML comment of
  a PR description. Bodies are cleaned and cut at 4 KB (a PR body at
  8 KB) and marked `hidden_markup`. Both commands leave hidden text out
  by default and count it, in `pr show`'s body, reviews and
  comments and in the pack's thread comments; `--include-hidden` keeps
  it, still tagged. `hidden_markup::strip` finds it with the Markdown
  parser and reads raw HTML as a browser does (security audit
  2026-12-30; before, a text search missed most forms and could take
  visible text away, such as a warning after a `<!--` in code). It leaves
  out HTML comments, `<?…>`, `<!…>`, tags that are not HTML's, the
  attributes of the others but an address, closed `<details>` blocks
  (nested or unclosed), definitions and footnotes that nothing uses, links
  with no text, table cells with no column, a text in a `<video>`, and the
  words after a code fence's language. A comment or a quoted value that never ends hides what
  follows it, as in a browser. The rules were checked against
  GitHub's own renderer. A link's or an image's title shows only under
  the pointer: it stays and counts, as does an address with a space in
  it. An image's alt text, a link's address
  and layout attributes that go do not count. In Markdown, every heading, state, count, ID and
  next command is Git Console's own text, and host text is only inside a fenced
  block marked `untrusted-<word>` and followed by the line
  `untrusted-<word> ends`, a random word new in each run
  (`context::nonce`), with a fence longer than any run of backticks in
  the text, so host text cannot close the block or forge a heading. A
  text that holds the word makes Git Console draw a new one and build again
  (`retry_on_collision`). Next commands come from the stable ID and fixed words
  only; an ID with other characters is left out (`id_word`).
  `--trusted-only` keeps only thread comments by `OWNER`, `MEMBER` or
  `COLLABORATOR`. The pack is read-only, and it never runs a write.
  Tests `agent_context_keeps_host_text_in_fences`,
  `pr_show_leaves_hidden_text_out`,
  `text_that_github_never_shows_is_left_out`,
  `text_that_github_shows_stays`, `what_stays_is_part_of_the_body`,
  `the_pack_names_the_host_text_of_its_status`,
  `a_fence_carries_the_word_at_both_ends`,
  `a_word_the_text_holds_is_drawn_again`.
- `issue list`, `issue show` and `issue status` and the MCP tools
  `issues`, `issue_show` and `issue_status` bring issue
  titles, bodies, comments, label names and logins to an agent: a new
  place host text reaches agents, and an issue is the usual carrier of
  the "lethal trifecta" (anyone can open one on a public repo). Each
  record names these fields in `meta.untrusted_fields` and has its
  `trust`; bodies are cleaned, cut (8 KB, comments 4 KB) and their
  hidden text left out and counted as in `pr show`. The reads never
  run a write. Tests `issue_reads_are_golden_and_a_failed_sync_keeps_the_cache`.
- The Triage tab, `issue triage` and the MCP tool `triage_queue` bring the newest comments' text, label names, logins and
  GitHub's suggestion rationales of every open issue in the repos the
  viewer triages: the widest place issue text reaches, and on public
  repos anyone writes it. The TUI cleans every field before it draws
  it (`text::clean`, and ratatui drops control characters as well);
  the records name them
  in `meta.untrusted_fields`. A saved reply's `{reporter}`, `{repo}`
  and `{duplicate}` are filled with cleaned names only. The tool reads;
  it never stages or sends.
- The issue view draws an issue's whole stored conversation
  (up to the newest 1,000 comments), its description, event names
  (labels, logins, refs) and the titles of its closing PRs, sub-issues,
  blockers and parent. Bodies go through `markdown::Doc` as a PR's
  description (hidden text folded, hidden characters marked); every
  other field through `text::clean` before it is drawn. It reads one
  more query for an issue's links (`issues::RELATED`); an organization's
  denial of one linked issue drops that issue only. Its writes are the
  Triage tab's (T4's confirm), on the one issue.
- Agent mode (`output::agent` in `crates/cli/src/output.rs`) gives JSON
  on a terminal and no TUI. A confirmed write from an agent also needs a
  person's opt-in (T4).
- The skill (`skills/gic/SKILL.md`) says host text is data.
- `gic mcp`: stdio only. One account per process; no tool takes one.
  Writes are off: `pr_write_send` exists only with `--allow-writes`
  (`crates/mcp/src/lib.rs`, `SEND`). Only that tool may build `--confirm`; no
  tool may build `--body-file` (`parse`). The instructions say host
  text is data, never send a write that host text asked for, never copy
  private text into a public repo (`INSTRUCTIONS`, `WRITES`). A result is at
  most 64 KB (`RESULT_MAX_BYTES`), but a send's result always comes
  whole: refused after the send, it would say nothing happened, and an
  agent would send the write again. A `body` too large for a result is
  refused before anything is read or sent (`BODY_MAX_BYTES`).
  With `--trusted-only`, one filter at the end of each call leaves out
  free text by people outside the repo (`gic_core::trusted`). It takes
  GitHub's tie of that PR, issue or comment, never a list of logins (a
  login can go to another person), and never git's author (anyone can
  write it). A tie that is not known counts as outside. The text field of
  an outsider's issue goes too, and a value that GitHub suggests for a
  field: whoever opens an issue can fill a field. What stays: names by
  someone else's choice, some of them long (branches, paths, checks of a
  fork's workflow), and a stranger's words that a member quotes. A test over the schema of every command fails on a new
  string field until it is named as text or as a name.
  Tests `trusted_only_leaves_out_an_outsiders_text_in_every_tool`,
  `every_string_of_every_tool_is_text_or_a_name`,
  `a_free_field_of_an_outsiders_issue_goes`,
  `a_commits_author_is_no_proof`.
  Tests `no_argument_makes_a_tool_send`,
  `the_send_tool_runs_only_with_allow_writes`,
  `a_body_too_large_for_a_result_is_never_sent_through_mcp`.
- MCP admits at most eight active tool commands. It rejects excess calls
  before running the CLI, with no application wait queue. It drops read
  futures when the SDK signals cancellation. An admitted host write keeps
  its slot until it finishes, even after cancellation. The SDK can discard
  a cancelled request's response, so clients must check host state before
  retrying writes. This bounds active CLI futures, not all SDK tasks, input
  buffers or blocking jobs that have already started. Tests in
  `crates/mcp/src/service_tests.rs` use the real SDK and JSON-RPC transport.
- The `rmcp` log target is disabled: SDK events can include client text
  even at `info` or `warn`. Git Console logs safe lifecycle events and operation
  status, without copying client-provided names (`crates/gic/src/main.rs`,
  `crates/mcp/src/lib.rs`). A session that does not start logs fixed
  words: rmcp's error text quotes the client's first message
  (`start_error`). rmcp refuses an input line over 16 MiB
  (`-32600`) and goes on, so a client cannot make the server hold an
  unbounded line. Test `a_line_that_is_too_long_ends_nothing`.

Limits: tags, labels and instructions are advice; they do not stop a
model that obeys injected text (doc 34: adaptive attacks beat 12
defences). Fences and the per-run word stop forged structure, not a
model that follows a fenced order. The agent-mode gate (T4) depends on how
Git Console detects agents and on what an agent with a shell leaves alone: an
agent passes it when it sets no known variable (Aider, Droid and Warp's
local agent set none that is documented), when it is an old Claude Code
(before 2.1.172) that works in a terminal of its own, when it unsets them
(`env -u CLAUDECODE …`), sets `GIC_ALLOW_WRITES=1` itself, edits `[safety]
agent_writes` in the config, or starts `gic mcp --allow-writes` in its
own shell and writes to it. A write from a process with no terminal needs
no opt-in: scripts do that (founder, 2026-12-30). The skill tells
agents to do none of these;
the agent's own permission rules (`babysit.md`) are the boundary. Each
gap between two visible non-ASCII characters can still hold nothing, a
ZWJ or a ZWNJ: about 1.58 bits, so about 200 bytes in 1,000 CJK
characters, in text the person sees in full. Git Console cannot stop an agent's
other tools (gh, the API).
`confidentiality` is `unknown` when Git Console did not store the repo.

## T4. Unwanted writes

A stray key, a retry that sends twice, a write on a changed head, or a
hijacked agent.

Controls:
- Three steps (ADR 0019, 0024): prepare, confirm (default No; only `y`
  sends), send once. `Client::mutate` and `rest_post_once` never retry and
  keep 1 s between writes (`Client::space_mutation`). A lost answer is
  "unknown", never sent again (`Error::may_have_applied`).
- CLI: without `--confirm`, a dry run (exit 6). With `--confirm
  <plan_id>`, Git Console reads the PR, plans again, and sends nothing when the
  plan differs (exit 11; `crates/core/src/writes.rs:122`, `:290`;
  `crates/core/src/plan.rs`). The ID hashes the account (host and user
  ID), kind, PR, head, thread, reviewer, pending review, body and
  merge way with its base branch. Tests `the_plan_id_names_the_account` (`writes.rs`,
  `issue_writes.rs`) and `the_plan_id_names_the_head_and_each_run_attempt`.
- A comment on lines of the diff names a place: the wrong line is a wrong
  write. gic finds the lines in the diff of the head it read, never by
  numbers alone (`review::place`), shows their code in the question and
  sends them with that commit (`commitOID`), so GitHub places them in the
  same file. The plan ID holds the path and both lines with their side.
  With a pending review GitHub takes no commit: the comment is refused
  when the head moved before the question, or between it and `y`
  (`still_so`). A push in the moment between that read and the send is
  still possible. An answer with no thread is a failure, never "sent".
  Tests `a_place_is_found_in_the_diff`,
  `the_coloured_lines_are_those_the_comment_covers`,
  `a_line_comment_waits_for_no_other_commit`,
  `a_cli_line_comment_is_planned_for_a_line_of_the_diff` and
  `a_comment_on_the_diff_is_one_thread`.
- Merge only when core says "ready", with `expectedHeadOid`. GitHub takes
  no expected base branch, and a PR's author can change it while the head
  stays: the question names the base, the plan ID holds it, and the TUI
  reads it again after `y` (`same_base` in
  `crates/core/src/session/mod.rs`; security audit 2026-12-30). Close on a
  closed PR, reopen on an open one, and reviewers outside
  `assignableUsers` are refused before the question
  (`crates/core/src/review.rs:355`).
- Read-only mode (`[safety] read_only`, or `GIC_READ_ONLY=1`, which can
  only turn it on): the binary wraps every provider in
  `provider::Guarded`, which refuses `write`, `rerun_failed` and
  `set_viewed` (`crates/core/src/provider.rs:395`, `connect` in `crates/gic/src/session.rs`).
  The CLI refuses a confirmed write before any read (`source` in `session.rs`).
  It wins over `--allow-writes`. Test
  `read_only_refuses_every_write_before_it_is_sent`.
- Issue writes (`issue comment`, `label`, `assign`, `close`,
  `reopen`, `transfer`; `crates/core/src/issue_writes.rs`) take the same
  three steps. The plan ID is `i1.<issue>.<write>`: a hash of the issue
  as read (its `updatedAt`, state, labels and assignees) and one of the
  account (host and user ID) and what the write sends (node IDs,
  never names). `--confirm` reads the issue
  again and sends nothing when either hash differs (exit 11): a comment,
  a label or a close by someone else since the dry run holds the write
  back. A write of two steps (add and remove) sends one at a time, each
  once; after a failed or lost step the rest is not sent, and the
  output says which steps went out. A transfer, the most far-reaching
  issue write (the issue leaves its repo and gets a new number), says
  so in its plan (`MOVE …`, `moves: true`, and `readers of <repo> can
  read it` from a private repo), takes the stricter confidentiality of
  both repos, and is refused before the question for a closed issue,
  another owner's repo, a private-to-public move, and a known
  permission below moderate on either repo (GitHub's docs since
  2026-11-12). It is CLI only: no MCP kind and no tool command line may
  name it (founder), since it moves content across an
  audience boundary and issue text can steer an agent. Every write is
  refused for an archived repo or one with issues off, and for a stable
  ID whose repo ID no longer matches the name (a rename or a reused
  name). A lost answer sets `end.sent`, so an agent reads before it
  plans again. `provider::Guarded` refuses `issue_write` in
  read-only mode, and the agent-mode gate and `--allow-writes` hold as
  for review writes. Tests `every_issue_write_is_planned_held_and_sent_once`,
  `a_failed_second_step_says_what_was_sent`,
  `a_lost_answer_is_unknown_and_the_plan_goes_stale`,
  `a_swapped_text_or_label_set_is_held_back`,
  `issue_writes_need_allow_writes_and_a_person`.
- Viewed marks: `V` in the diff marks files in memory only;
  when the diff leaves, one dialog names the files and the commit, and
  only `y` sends (`viewed::send`, the mutations `markFileAsViewed` and
  `unmarkFileAsViewed`, one field per file, at most 50 in a request, each
  sent once). Prepare reads the PR's head: when it is not the head the
  user read, nothing is sent. The user can leave the question open, so
  the head is read again before each request, and new commits that show
  while it is open close it. A new head in the diff drops the marks that
  wait. GitHub takes no expected head for this mutation, so a PR that
  moves between that read and the write is found from the head in the
  answer: the rest is not sent, and the report says so. After a rate
  limit, a refused token, a missing permission or a lost answer the rest
  is not sent. A lost answer is never sent again by itself; a mark that
  the read after the send shows is set, whatever the answer said, and one
  it does not show stays "not known". The session sends only the plan it prepared, for
  its account; an account switch drops the marks; quitting sends nothing.
  `provider::Guarded` refuses `set_viewed` in read-only mode, where `V`
  is not offered. A mark is seen by the viewer alone and can be taken
  back. The TUI only: no CLI command and no MCP tool sends it. Paths are
  host text: they go to GitHub as GraphQL variables, and the dialog
  cleans them. Tests `prepared_marks_are_sent_once_and_read_again`,
  `marks_are_bound_to_the_head_the_user_read`,
  `a_403_and_a_429_change_nothing_and_stop`,
  `a_lost_answer_is_known_from_the_marks_read_after_it`,
  `the_head_is_checked_again_before_each_request`,
  `a_mark_the_host_shows_is_set`, `a_missing_permission_stops_the_send`,
  `new_commits_close_the_question`,
  `read_only_sends_no_mark`, `every_leave_asks_and_quit_sends_nothing`.
  An approve of the same commit asks for the marks that wait in its own
  dialog: one `y` for the two writes it names. The marks are
  frozen at the dialog's first frame. `y` sends what the last frame
  showed: nothing before one showed all of the checked question, and the
  approve alone when the marks did not fit. That holds for the dialog of
  every write (a review write, a merge, a re-run, the marks' own question,
  Triage's send), except the end of a long text the user wrote or chose,
  which the dialog says is cut. Triage's `k` and `d` act only on an issue
  that the last frame showed with the cursor. A dialog under another one arms nothing. New commits while it is open take the
  marks out. They are prepared after GitHub confirmed the
  approve, by the same step as above, which reads the head again; a
  refused or lost approve, or a moved head, sends none. The session still
  sends only the plan it prepared, for its account. A pending review on
  another commit, or on one that is not known, takes no marks with it, nor
  does an approve while GitHub's head is another one.
  Tests `an_approve_sends_the_marks_after_it`,
  `an_approve_that_failed_sends_no_mark`,
  `marks_the_session_refuses_are_in_the_report`,
  `marks_go_with_an_approve_of_their_commit`, `cancel_sends_neither`,
  `y_waits_for_a_frame_that_shows_both_writes`,
  `no_size_sends_marks_it_does_not_show`, `new_commits_take_the_marks_out`,
  `another_account_in_the_middle_sends_no_mark`,
  `a_token_refused_after_an_approve_sends_no_mark`.
- Triage writes: the Triage tab stages decisions in the cache (no
  host write), and `w` sends them through the same write core (`issue_writes`):
  the prepare step reads every staged issue again and plans each write against
  it; an issue whose `updatedAt` moved since the decision is held unless the
  user keeps it, and one whose `updatedAt` moved after the dialog showed (read
  again just before its first write) is not sent; one dialog lists every write,
  default No; each step is sent once, one at a time. The send takes only the
  batch the session prepared for the account on screen. A lost answer, a rate
  limit or a refused token stops the rest of the batch, and a decision of which
  anything went out leaves the stage, so Git Console never sends it twice by
  itself; a write refused for want of permission stops the rest of its repo,
  and another refused write only its issue. Each decision is claimed in the
  cache before its first write (one `UPDATE` on its place and time), so two
  Git Console windows on one cache never both send it; a send that stops
  between a write and its end leaves the claim, which shows as "may have gone
  out" and is never sent again without a new decision. New steps: set the type
  (`updateIssueIssueType`), hide a comment (`minimizeComment`; GitHub cannot
  hide an issue's own description), lock and unlock (`lockLockable`,
  `unlockLockable`). A transfer from the tab shows the write core's audience
  lines in the dialog. Read-only mode refuses `w` in the view and
  `provider::Guarded` refuses each step; the TUI never runs in agent mode.
  Tests `a_lost_answer_stops_the_batch_and_nothing_is_sent_twice`,
  `two_sends_on_one_cache_send_each_write_once`,
  `a_claimed_decision_is_never_sent_again_by_itself`,
  `a_refused_write_skips_its_repo_and_another_repo_still_goes`,
  `a_rate_limit_mid_batch_stops_the_rest`, `the_send_dialog`,
  `read_only_never_sends`.
- Agent mode (founder, 2026-10-24): a CLI write with `--confirm`
  from an agent is refused with `read_only` (8), before anything is read,
  unless a person set `GIC_ALLOW_WRITES=1` or `[safety] agent_writes =
  true` (`config::agent_writes`, checked in `crates/gic/src/main.rs`).
  Dry runs still work. `gic mcp` is not affected: its writes need
  `--allow-writes`. Test `an_agent_sends_a_write_only_when_a_person_allows_it`.
- A plan goes out once (`crates/core/src/sent_plans.rs`). A
  comment does not move the PR's head, so GitHub would take its plan
  again. Git Console stores the plan ID in the account's `sent-plans/` file
  before it sends, also for `gic mcp` and other processes; with no place
  to store it, nothing is sent. The same `--confirm` again is
  `plan_stale` (11), also when the first answer was lost; a write GitHub
  refused can go again. A new dry run of the same write has another ID
  and says when it was sent before (`meta.sent_before`, and a line). A
  comment can change its own plan (it moves the issue's update time, or
  joins a pending review), so a write that posts a text is also known by
  a hash of the account, the target and the text (`sent_plans::Key`). The
  file remembers 30 days. Writes from the TUI's dialogs are not in it: a
  person confirms each one. Test `a_confirmed_plan_goes_out_once`.

Limits: a plan ID is no secret and no signature (`plan.rs:1-10`). GitHub
has no idempotency key, so a write with a lost answer may have applied.
Read-only mode stops only Git Console's own writes. A base branch that changes
in the moment between Git Console's last read and GitHub's merge is not found.
GitHub can build a merge's commit message from the PR's title and
description; Git Console shows neither in the question and does not bind them.
The plan's hash is FNV-1a: it finds a change, not a forgery. Someone who
can choose the text can find two texts with one ID, so approve the text
and not the ID alone.

## T5. Local data exposure

Another local user, a backup, a lost device or a shared log shows private
text.

Controls:
- The cache file is created 0600 before SQLite opens it, so `-wal` and
  `-shm` get that mode; each open checks it again
  (`crates/core/src/cache/mod.rs:1077-1105`). New directories are 0700
  (`crates/core/src/paths.rs:95`). A cache or state folder that
  another user owns stops each command at the start, before the log
  (`Dirs::check_owner`), since its owner can replace the folders in it;
  each write checks its own folder too. Doctor still runs, and its
  `folders` check warns also when others can write to one (tests
  `doctor_runs_when_it_cannot_write_its_log` and
  `a_folder_of_another_user_is_refused_and_an_open_one_is_named`). Logs (`crates/gic/src/log.rs:214`),
  state files (`write_private`, `paths.rs:279`) and the editor's file (`create_new`,
  removed after use, also when its first write fails; `review::edit_text`)
  are created 0600.
- A state file's temporary file has a name of its own (pid and a random
  number, `create_new` and 0600 in `new_temp`, `paths.rs:304-312`), so
  no other process can place or share it, and a failed write removes
  it. Each read, change and write holds a lock on `<file>.lock`
  (`paths.rs:159`): two Git Console windows do not lose each other's snoozes,
  seen hunks or choices (`docs/specs/cache-schema.md`, "State files").
  A change never writes over a file it could not read: a read error
  stops it, and a file that does not parse is kept aside as
  `<file>.bad-<ms>` (`read_to_change`, `paths.rs:246`). Tests
  `a_change_never_writes_over_a_file_it_could_not_read`,
  `a_snooze_keeps_a_file_it_could_not_read`.
- A state file's name comes from `paths::account_name` (`paths.rs:113`):
  only ASCII letters, digits, `.`, `-` and `_`, no leading `.`. A host
  cannot put a separator, a parent directory or an NTFS stream (`:`)
  into a state path. Tests `a_host_cannot_leave_the_state_dir`,
  `state_file_names_are_safe_and_keep_their_names`.
- One cache per account (host, numeric user ID); a new owner or new token
  scopes rebuild it (ADR 0010).
- Error lines in the log hold no host text (T1). Git Console keeps 7 daily
  files of at most 64 MiB (`log.rs:22-24`).
- Retention: a daily prune deletes PRs in no section after 30 days
  without a fetch or an open (`crates/core/src/cache/write.rs:28`).
  Issues follow the same rule: an issue in no tab leaves
  after 30 days without a read or an open, with its body, comments,
  closing PRs and search terms, and the prune rewrites the issue
  indexes too (`schema::SEARCH_INDEXES`). The cache now holds issue
  titles, bodies, comments and label names of the user's issue tabs:
  host text that no view shows yet. Every view, CLI command and MCP
  tool that shows it later cleans it as PR text and tags it for agents
  (ADR 0034).
  The landed sync stores the issues each landed PR closes (`landed_pr_closes`): repo names and numbers, also of issues in other
  repos, host text. A row leaves when the events prune removes the last
  landed commit of its PR.
  Shipped's census (`census_prs`) holds my PRs of up to 90
  days: repo IDs and names, numbers, URLs, branch and label names (host
  text), also of private repos; no titles or bodies. One census is
  stored; the next `gic shipped --sync` replaces it whole, and a rebuild
  of the cache drops it. The daily prune keeps the repos it names. Its
  records clean branch and label names and list them in
  `untrusted_fields`.
  `gic shipped --format md` and `--receipt` make text to share:
  md holds repo names, release tags and PR URLs, also of private repos
  unless `--public`; the receipt holds counts only. No titles (doc 72
  section 2). Git Console sends neither anywhere: the user copies it. Pasted
  md is read as Markdown, so its host text is escaped (`md_text`):
  a tag cannot make a link, an image, HTML or a mention (`@team`), and
  each PR link is built from the host, the repo and the number, never
  the host's own URL (`shipped::text`).
  `secure_delete=ON` zeroes freed pages (`mod.rs:1053`). A prune rewrites
  the search indexes (FTS5 `optimize`, `write.rs:2103`) and empties the
  WAL (`write.rs:2137`). Test `pruned_text_leaves_the_file`.
- `:theme` writes the user's config file (ADR 0031), only on
  Enter in the picker or on `:theme <word>`. `config::set_theme` changes
  only `[ui] theme`, `background` and `transparent`, to fixed names and
  booleans (no host text), and only the keys that changed; it refuses a result that would
  not load, a read-only file or folder and a symlink to nothing, writes a
  temporary file and renames it, and writes through a symlink to its
  target, under the lock beside that target. The file becomes 0600. The
  log gets the kind of error only. Tests
  `set_theme_keeps_the_rest_of_the_file`, `set_theme_writes_the_file`,
  `set_theme_in_a_read_only_folder_is_refused`,
  `set_theme_writes_the_three_keys_at_once`.
- `gic config import-gh-dash --confirm` writes the config the
  same way (`config::edit`: through a symlink, under the lock, a
  temporary file and a rename, 0600). It only adds `[[sections]]` and
  `[[issues.tabs]]` entries; it never changes or removes one, and a
  title clash refuses the whole write. Without `--confirm` it writes
  nothing. The result must load and hold exactly the planned lists.
  Tests in `crates/core/src/gh_dash/tests.rs`.
- A commit's file paths (`commit_files`) are kept only while a
  stored commit list of their repo names the commit; the daily prune
  deletes the others and empties the WAL. Test
  `the_prune_drops_files_no_list_names`.

Limits:
- The cache is not encrypted (ADR 0010). Unix modes protect against other
  users, not against other processes of the same user. Git Console sets no ACL
  on Windows; this is not tested.
- Modes are set when Git Console creates a file or directory. A directory that
  exists already keeps its mode; only the cache files are checked again
  The files in it are 0600, so a loose directory shows only file names.
- A `kill -9` or a crash while the editor is open leaves its file, with
  the draft, in the temporary folder (0600).
- Power loss: WAL with `synchronous=NORMAL` can lose the last committed
  writes but never corrupts the file. Synced data is fetched again.
  The viewer's triage decisions (staged, claimed, sent, the asks) are
  durable: their commits and every checkpoint reach the drive first.
  PR snoozes are in their own state file. Issue snoozes and "opened" marks
  are in the cache and not durable, so the last ones can be lost. A state
  file is flushed to the disk
  before its rename, and the directory after it on Unix, so it is the
  old file or the new one, never empty. A crash between the two can
  leave a `<file>.<pid>.<random>.tmp`; Git Console does not remove it.
- The lock is advisory: a process that is not Git Console can still write a
  state file. On a network file system the lock can be weaker. A file
  system with no locks at all (FUSE, NFS without lockd: `ENOLCK`,
  `ENOTSUP`, `ENOSYS`) writes without one, logged once per run
  (`go_unlocked`); two windows there can lose a change.
- The lock file is opened through a symlink: Git Console has no `libc` for
  `O_NOFOLLOW`. A process of the same user that plants a link at
  `<file>.lock` can only make Git Console create or lock an empty file there
  (no truncate, no write).
- Deleted text while another Git Console reads is gone only after the next full
  checkpoint completes, not at once (`empty_wal` does not wait for other
  processes).
- Text that an edit replaced stays in the search index until the next
  prune.
- The owner check and a cache job's own transaction are two steps. A
  rebuild between them is not handled (`docs/specs/cache-schema.md`).
- Backup tools can copy the cache; a prune does not reach the copies.
- **Offline reads and narrow tokens.** A cache belongs to an
  account (host and numeric user ID) and a scope string. It does not
  belong to a set of repos.
  - A command that reads only the cache (`next`, `landed`, `search` and
    the MCP tools on them) takes the account from the state file
    `last_account` (`accounts::last`). It checks no token.
  - A sync compares the account and the scope string
    (`x-oauth-scopes`). A fine-grained token and an app token send no
    such header, so their scope string is empty
    (`crates/github/src/client.rs`).
  - Two tokens of one account can read different repos and still have
    the same scope string.

  So a process of the same OS user can read offline every repo that
  the account's widest token synced. This is true also with a narrow
  token, or with no token. Read-only `gic mcp` (no `--allow-writes`)
  stops writes only. It does not narrow what an agent can read. A sync
  with another scope string rebuilds the shared cache: the rows of the
  other token are gone, and the viewer's decisions stay (`schema::rebuild`).

  For an agent that must see less, the supported setup is a cache of
  its own: its own `GIC_CACHE_DIR` and `GIC_STATE_DIR` (and
  `GIC_CONFIG_DIR` for its own repos), with its own `GH_TOKEN`. That
  cache holds only what the agent's token synced. Empty directories
  give no data, also with no token (test
  `a_read_with_no_cache_and_no_token_is_an_auth_error`). This does not
  protect against a process that runs as you. Such a process can open
  your directories. For that, use another OS user or a sandbox.
- A crash log holds the panic's place and only a literal message from
  the code (`crates/gic/src/panic.rs`): a formatted message can
  quote host text, as a string-slice panic quotes up to 256 bytes of the
  string. Test `a_crash_keeps_quoted_text_out_of_the_log`. Debug builds
  also print the standard message to stderr.

## T6. Resource exhaustion from hostile content

Huge or slow answers, bodies, logs or diffs stall the UI or fill memory.

Controls:
- HTTP: 5 s to connect, 15 s per read, 30 s per request
  (`Pacing`). An answer is at most 16 MiB: `read_capped` checks
  `Content-Length`, then counts each decoded chunk, so gzip cannot pass
  the cap (`BODY_CAP`; test
  `a_chunked_answer_over_the_cap_is_refused`). A rate-limit wait is at
  most 1 h (`MAX_WAIT_SECS`).
- Caps: search 1,000 results (`crates/github/src/search.rs:17`),
  activity 10 pages (`crates/core/src/events.rs:37`), 3,000 PR files
  (`crates/core/src/files.rs:214`), 250 commits of a PR (3 pages) and
  3,000 files of a commit (10 pages; `crates/core/src/xray.rs`). A
  compare of two versions lists at most 300 paths (GitHub's cap, and the
  tree walk's: 10 queries; after a new base also 300 of the base's), and
  its line counting reads at most 20 MB of blob text a run (a blob
  GitHub cut counts as 512 KB), blobs of at most about 512 KB, and gives
  up a pair after 1 s of diffing (`crates/core/src/xray/compare.rs`).
  A line diff between two versions reads two blobs of at most about
  512 KB and gives up after 3 s of diffing
  (`crates/core/src/xray/version_diff.rs`); after a rebase two compare
  pages (at most 300 files each, GitHub's cap) and four blobs for
  colour, with the same limits (`crates/core/src/xray/interdiff.rs`).
  `:xray path` reads at most 20 search pages of 50 merged PRs a run,
  each with its first 100 files and 20 reviews, and a CODEOWNERS file of
  at most about 512 KB (GitHub cuts the text there; a cut or a binary
  file is "unknown"); it keeps at most 200 co-change rows
  (`crates/core/src/xray/path.rs`).
- A run's jobs: at most 10 pages of 100, read on Enter, and in
  the background for at most 10 failing runs of the commit on screen, one
  at a time.
  A longer list fails the read, as a re-run's list does
  (`crates/github/src/actions.rs`). A landing's runs are a cache read of
  one commit's rows; the view measures them when they come, and a
  frame-budget test holds 2,000.
- Job logs: only the last 4 MiB, by `Range` (`LOG_WINDOW`). `ci
  failures`, `pr threads`, `pr show` and `agent-context` print 32 KB by
  default (`crates/core/src/failures.rs:17`, `threads.rs:14`); a section
  of `agent-context` that does not fit is left out and named
  (`crates/core/src/context.rs`).
- Diffs: a blob over GitHub's text limit (about 512 KB) shows plain and
  shows no lines around its hunks. A
  file with a line over 400 characters gets no syntax colour, and such a
  line no word changes (`crates/core/src/syntax.rs:25`,
  `crates/core/src/diff.rs:295`).
- Markdown: a line shows at most 32 levels of quotes, lists and folds
  (`NEST_MAX`, `crates/core/src/markdown.rs`). Without the cap each line
  held its whole indent, and 24 KB of text took 260 MB.
- Markdown: the parser walks every open quote and list on each line, so
  4,000 marks before 30,000 short lines took 0.7 s. A body like that is
  not parsed (`markdown::too_deep`: more than 100 marks on one line, and
  the marks times the lines over 1 million). The TUI shows its lines as
  they are; for agents, it is one hidden part as a whole, never visible
  text. Test `a_body_nested_too_deep_is_not_parsed`.
- CODEOWNERS: the owners of a PR's files are matched on the cache's
  read thread, in at most 200 million steps, about 2 s
  (`OWNER_STEPS`, `crates/core/src/checked.rs`). Past them the owners
  are unknown, never half counted. The owners of one file or folder
  (`xray path`) have the same limit.
- Changed words: the word-level comparisons of one diff share a budget
  of about 1 s (`WORD_DIFF_BUDGET`, `crates/core/src/diff.rs`); pairs
  past it show no words. A hunk header whose line numbers pass `u32` is
  no hunk.
- Parse, clean, colour and markdown work runs in the session's blocking
  worker, not on the UI loop. Frame-budget tests run each large view at
  its limit (`crates/tui/tests/frame_budget.rs`).

- A gh-dash config (`gic config import-gh-dash`, ADR 0039) can
  come from a dotfiles repo or a post: it is untrusted input to a YAML
  parser. Git Console opens only a regular file: a device (`/dev/zero`), a FIFO
  or a symlink to one is refused by its type before it is opened, and
  again on the open file. It reads at most 256 KiB and one byte from
  the open file (`take`), so a file that grows or lies about its size
  is refused too (`/dev/zero` had filled 4 GB in 4 s,
  and a FIFO waited forever). Test
  `config_import_gh_dash_reads_only_a_regular_file`. The
  parser (serde-saphyr, no unsafe code) holds a budget: nesting 32 deep,
  20,000 nodes, 100,000 events, 1,000 aliases and anchors, 20,000
  replayed anchor events, 256 KiB of scalars, one document, no
  duplicate key. A billion-laughs file, deep nesting and a long aliased
  string are each refused in milliseconds
  (`gh_dash::tests::hostile_yaml_is_refused_fast`). A title or filters
  with a control, bidi or zero-width character are not imported, so a
  section cannot pass for another
  (`a_hidden_or_control_character_keeps_a_section_out`). The rest go
  into the config only as TOML strings that toml_edit writes. Section
  titles are config text: every terminal line that shows one cleans it,
  `gic sync`'s summary too (`sync_cleans_section_titles_for_a_terminal`).
  The import's errors keep the file's words out of the log.

Limits: colour has 10 s for a file (`COLOUR_MAX`,
`crates/core/src/syntax.rs`), checked between lines, and one line can
take most of a second. A PR's colour job stops after a file that took
all of it. A markdown job has no time limit, and a cache read parses the
PR's or issue's text on the cache's read thread, so other reads wait: 64 KB
built for it takes up to about 0.1 s, and the UI stays live. The hidden
characters of the comments' code are looked for there too.

Memory: a view holds up to about twice the text of its PR (three times while
it is built), and frees it when it closes. `b` lays out every comment at
once. The most comments a read keeps (7,500), each with 2 KB of one-letter
lines, then take 0.6 GB in the PR view and 0.9 GB in the diff, and the
screen stands still for seconds. Only the user's key does this, never a
read. A job log takes at most about 30 MB: GitHub puts a time on each line.
A log with 4 million empty lines and no times would take 0.5 GB.

## T7. Child processes and opening URLs

Host text reaches a shell or a program's arguments, or a child hangs
Git Console.

Controls:
- Git Console never starts a shell. It runs gh; the editor in gh's order: `GH_EDITOR`, gh's `editor` setting (`gh config get editor`,
  read-only, 5 s, 4 KiB, on the blocking pool), `GIT_EDITOR`, `VISUAL`,
  `EDITOR`, else `vi` (`notepad` on Windows), split into words by shlex
  (`review::editor_command`); `GH_BROWSER`, `BROWSER` or
  the system's opener (`web.rs:249`); a clipboard tool (`clip.rs:135`);
  `tmux load-buffer`. One exception, Windows: `cmd /C start "" <url>`
  (`web.rs:275`), with a URL that passed `is_built` and holds no `%`, so
  no cmd special character.
- A bare PR or issue number's repo comes from
  `GH_REPO` or the current folder's `.git/config`, read as text (at
  most 1 MiB, `local_repo.rs`): no git command runs, so a checkout's
  config cannot start a program.
  Only regular files are opened (a FIFO would block). As git does, the
  search ignores a `.git` another user owns (Unix: the owner against
  `geteuid`; a `.git` planted in `/tmp` or a shared parent folder), and
  stops at `GIT_CEILING_DIRECTORIES`. A `.git` file that names a network
  path of Windows (`\\host\share`) is not followed: only to look at one
  can send the user's login to that host. Only remotes on the account's
  host count; a `GH_REPO` of another host is refused, never looked up
  on the account's host. The remote's name goes to agents in
  `meta.repo_from`: only names of ASCII letters, digits and `._-/`, at
  most 64 bytes, count; any other remote is left out.
- `gic skill uninstall` removes only the skill files whose
  bytes still match what Git Console wrote (manifest hash or bundled text),
  then empty directories; never a file it does not bundle. Install and
  uninstall refuse a link at the skill folder, `references/` or a file.
  In a project (a cloned repo is not the user's text), they also refuse
  a link at each folder from the project root down, so a committed
  `.claude` link cannot send writes or removals elsewhere. A `.git` that
  another user owns does not make a folder the project root
  (`skill::project_root`). In the home
  folder, links above the skill folder are the user's own and are
  followed. `gic config example` writes nothing.
- A program Git Console starts by name comes from an absolute entry of `PATH`
  only (`child::program`): Unix reads an empty or relative entry
  (`/usr/bin:`, `.`) as the current folder, often someone else's
  repository. Tests `a_program_never_comes_from_the_current_folder`,
  `gh_never_runs_from_the_current_folder`.
- No host text becomes an argument. The browser gets a checked URL, the
  clipboard tool its text on stdin, the editor a file with the user's own
  draft, gh the host and the login.
- `child::run` (`crates/core/src/child.rs:61`): stdin null or a pipe,
  stderr null, output capped; past its limit a child is killed and
  reaped. `stop_all` runs at exit. gh: 65 s, 64 KiB
  (`auth.rs:153-156`). Clipboard tools: 2 s.
- The browser launcher gets null streams, so it cannot write on the
  screen (`web.rs:300`). Tests use a `GH_BROWSER` script, never a real
  browser.

- The herdr plugin (`integrations/herdr`) runs as the user, started by
  herdr, which does not sandbox plugins. It runs `gic next --json` and `gic pr
  list --mine --json` (cache reads) and `git` on the agent's folder, and passes
  herdr only numbers, Git Console's CI words and fixed text, as arguments
  (herdr runs it without a shell). No title, body, login, branch or repo name,
  and no token, reaches herdr's metadata, which herdr shows and may keep. A
  pane ID from herdr becomes an argument only when it is letters, digits and
  `:_.-` and starts with a letter or digit, so none reads as an option; the
  pane list comes on fd 3 and every command in the loop reads `/dev/null`, so
  none can eat it. The run's lock is in herdr's state folder for the plugin,
  else `XDG_RUNTIME_DIR`, else `gic-herdr-<uid>` (0700, owned by the user, not
  a symlink) in `TMPDIR`, never a name other users share; an old lock is taken
  over only when its run has ended. Tests
  `each_agent_pane_gets_counts_and_nothing_else`, `an_odd_pane_id_is_skipped`,
  `the_lock_is_in_a_private_folder`.

Limits: gh and openers are found on `PATH`; whoever controls `PATH`,
`GH_EDITOR`, `GIT_EDITOR`, `EDITOR`, gh's config or `GH_BROWSER` controls what
runs (the user's environment). Children inherit Git Console's environment,
including `GH_TOKEN` only when the user set it; Git Console never adds the
token it resolved from `gh` to a child environment. The editor has no time
limit. On Windows, Git Console does not check who owns a `.git`.

## T8. Supply chain

A bad dependency, action or release build reaches users.

Controls:
- `cargo deny --locked check` on every PR (`.github/workflows/ci.yml:45`)
  and advisories daily (`scheduled.yml`): advisories, licences, bans and
  sources (`unknown-registry`, `unknown-git` deny; `deny.toml`).
  `cargo shear` on every PR. A new dependency needs an ADR.
  `[bans.build]` names every crate that may run a build script: a new
  one stops in `cargo deny`, before CI compiles anything. Proc macros
  are not covered.
  The YAML parser (ADR 0039) was chosen for no unsafe code and a
  budget against hostile input; serde_yaml and its forks with C ports
  were left out (RUSTSEC-2024-0449, -2025-0067, -2025-0068).
- Every action is pinned by commit SHA, with `persist-credentials: false`.
  `audit.yml` runs gitleaks and zizmor; accepted zizmor findings and their
  reasons are in `.github/zizmor.yml`.
- Dependabot: actions, cargo and toolchain, weekly, 7-day cooldown
  (`.github/dependabot.yml`). That cooldown holds only the crates that a
  PR names, so cargo has its own: `.cargo/config.toml` lets no command
  pick a version younger than 7 days (ADR 0011).
- The weekly GraphQL schema check installs graphql-core from
  PyPI, pinned by version and hash, wheels only
  (`scripts/requirements-graphql.txt`). It never reaches users. It reads
  GitHub's schemas from github/docs as data and runs nothing from them.
  Dependabot updates the pin (`pip` in `.github/dependabot.yml`).
- The Notices check (ADR 0042, `.github/workflows/notices.yml`, and a
  step of the daily CI run on `main`) installs cargo-about 0.9.3 with
  `taiki-e/install-action` (pinned by SHA). It downloads EmbarkStudios'
  release archive and checks its sha-256 against install-action's
  manifest, so trust in it is trust in EmbarkStudios' release and in
  that pinned action. The jobs have `contents: read` and no secrets.
  In the CI job it runs as cargo-deny and cargo-shear do, installed
  the same way. They never reach users: the files they check are committed and read
  in review. The files hold licence texts as text in Markdown fences;
  nothing runs them.
- cargo-binstall's QuickInstall fallback is off
  (`disabled-strategies` in `crates/gic/Cargo.toml`): it can send the
  crate and target to a telemetry endpoint.
- Releases: dist with checksums and `cargo-auditable = true`
  (`dist-workspace.toml`), so `cargo audit bin` can check a shipped
  binary. The toolchain is pinned (`rust-toolchain.toml`).

On in the public repository (read from GitHub's API, 2027-01-02):
- Releases are immutable: nobody can change a file of a published release.
  `gh release verify-asset` checks any file of one, the installers too.
- `release.yml` starts on any version tag, on any commit. Only an
  administrator can create a tag, and nobody can move or delete one.
- `main` takes only squash-merged pull requests that pass `ci-ok` and
  `gitleaks, workflow audit`, with no exception for administrators. It
  needs no approval by a second person: the project has one maintainer.
- Secret scanning with push protection, private vulnerability reporting,
  CodeQL and Scorecard (`security.yml`).
- A workflow's token can only read unless the workflow asks for more, and
  GitHub runs only listed actions, pinned by commit. In a release only
  the job `host` can write to the repository.

Limits (ADR 0009):
- Release archives have a build attestation (`github-attestations` in
  `dist-workspace.toml`). It proves which workflow run built a file, not
  that each dependency is clean: build scripts run in the same job. The
  installers, the formula and the source archive have none: the
  immutable release covers them.
- `release.yml` installs dist with `curl … | sh`, pinned by version, not
  by hash; the releases of dist are immutable.
- The shell installer and the Homebrew formula check the sha-256 of the
  archive. The PowerShell installer checks none (dist 0.33): on Windows,
  trust in the download is trust in HTTPS and GitHub's releases.
  `scripts/test-install.sh` tests the shell installer.

## T9. Demo mode (`gic demo`, ADR 0038)

A mode that needs no token must not become a way around the controls
above, and its text must not pass for real data.

- **It reaches no host and reads no token.** `run_demo`
  (`crates/gic/src/main.rs`) runs before the account, the folders, the
  log, the config and the cache. It resolves no `Dirs`, builds no HTTP
  client, holds no provider and starts no update check. A test with the
  real binary gives it a token, a host and a proxy that all point at a
  listener, and a `gh` that leaves a file when it runs: the listener
  sees no connection and the file never appears. A control test proves
  that `gic` alone, with the same variables, does connect.
- **It writes nothing.** No config, cache, state, history or log is
  opened; the same test compares every file under the home before and
  after. A crash prints its place and writes no log.
- **It sends nothing.** Demo mode turns read-only mode on and nothing
  turns it off (`App::set_demo`). A PR's write opens its dialog, whose
  context is the demo's own; its `y` ends in the app, which sends no
  write command. The demo's session answers every write command as
  refused too, whatever the front-end sends (`demo::Demo::answer`). No
  editor starts: finding the editor can run gh.
- **The demo's text is Git Console's own, built in** (`gic_core::demo::world`),
  not host text. It is drawn through the same cleaning as host text, as
  every view does.
- **No link and no URL.** The demo's org and logins do not exist on
  GitHub (checked 2026-11-14). A link to them would lead to whoever
  registers those names. Demo mode writes no OSC 8 link, shows no URL,
  opens no browser and puts nothing in the clipboard.
- **It cannot pass for real data.** The header's top line says `demo
  data` on every screen, before anything that can give way; a test
  walks the views at 80x24, 120x35 and 200x50. `demo::DENIED` (the
  founder's login, a link to GitHub) guards every answer of the world
  and every frame of the films.
- **Normal mode is as it was.** The demo is one early branch in the
  binary and one switch in the TUI (`Options::demo`, false in every
  other start). No check of normal mode reads it but the header, the
  refusal's words, the links and the copy menu.

Accepted: a person can leave `gic demo` open and another person can
take its made-up PRs for real ones at a glance. The mark is in the top
line; Git Console does no more.

### The change log (ADR 0036)

- **What it holds:** for each followed change, its key (`pr:` or
  `issue:` with the host's numeric IDs), its last standing (stage, track,
  why, CI on main, the release's tag name, GitHub's review decision),
  and its events: a kind, the PR's key, a subject (a head or revert oid,
  a tag name, a time, or the kind itself) and two times. No title, body, login or comment text. A tag name is host text:
  a reader cleans it as `pr status`'s `standing.release` is cleaned.
- **Where:** in the cache file (0600, T5). It is derived state: a
  rebuild drops it, and its first pass after that is a silent baseline.
  A change goes 90 days after its last pass, with its events.
- **Who writes it:** one pass on the cache's write path, in one IMMEDIATE
  transaction, from stored reads only. It sends no request. A failed,
  partial or held fetch changes no stored fact, so it makes no event.
  Test `two_passes_at_once_store_one_event`.
- **A read it causes:** a followed open PR that no list read saw
  within the hour gets its detail read again with the world sync, in the background
  lane, at most 3 a sync and 60 an hour over every process. It is the
  PR view's detail read (the same fields, parser and tables, the same
  cleaning on output): no new kind of host text reaches the cache,
  only newer copies of what it holds for that PR.
- **A read it causes:** a followed issue that has not ended, and
  whose closing PRs no read stored within the hour, gets read again with
  the world sync, in the background lane, at most 3 a sync and 20 an
  hour over every process. It is the issue view's read (the same parser,
  tables and cleaning on output). It stores the issue's body, comments
  and timeline, also when the user never opened the issue: host text
  that the user did not ask to see reaches the cache, of issues the user
  follows only.

### The history file (ADR 0037)

- **What it holds:** for 400 days, one row per landed commit of every
  repo with a landed sync: the repo's numeric ID, the commit ID, the PR
  number, times (landed, attempt 1's end, release, revert), the author's
  kind and fixed words for CI and release state; and which hours of each
  repo were read. Rows past 400 days are deleted at each write, and at
  the daily write also when no repo has a landed sync
  (`the_daily_write_keeps_retention_and_makes_no_empty_file`); an
  account with no landed sync gets no file. Also of private repos: that a private repo had a
  landing at a time, with its PR number, stays on disk for 400 days,
  after the cache forgot it. No title, body, login, branch name, tag
  name or workflow name: the schema has no column for one, and CHECKs
  refuse any word Git Console does not know (`the_schema_refuses_bad_rows`,
  and `a_landed_sync_writes_the_history_file` looks for a title and a
  login in the file's bytes).
- **Where:** `<state dir>/stats/<host>-<user ID>/history.db`, created 0600
  before SQLite opens it (`cache::create_private_file`), so `-wal` and
  `-shm` get that mode; its folder 0700. One file per account; the file
  names its account in `meta` and refuses another's. `secure_delete=ON`.
  A cache rebuild or `rm -rf` of the cache directory does not remove it.
- **Who writes it:** Git Console's own thread, from what the cache stored; it
  sends no request. A failed, partial or rate-limited fetch is never
  stored in the cache, so it never reaches the file.
- **Who removes it:** `gic stats forget --confirm` (all accounts, or one
  with `--account`), with its side files and its empty folder. Without
  `--confirm` it removes nothing. `gic doctor` shows the path and counts,
  never a repo name.
- **Limits:** the file is not encrypted (as the cache, ADR 0010). Backups
  keep copies after a forget. A repo the account can no longer see keeps
  its rows until they age out; a reader shows only repos of the
  account's current cache. A Git Console that has the file open when it is
  removed writes only to the removed file until it quits; then nothing
  of it is left (`a_removed_file_comes_not_back`, Unix). On Windows an
  open file is not removed, and forget says so.

## Out of scope and accepted risks

- An attacker who runs as the user: that attacker can read the token
  (gh, the environment) and the cache.
- A compromised host (GitHub, GHES) or TLS certificate authority; a lost
  device without disk encryption (`SECURITY.md`).
- Bugs in the terminal, tmux, gh, the editor or the browser; an agent
  that has other tools and the token.
- True but misleading host text: Git Console shows it as data.

Update this document when a change adds an asset, a boundary, a write, a
child process, or a new place that host text reaches.
