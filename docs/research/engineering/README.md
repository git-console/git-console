# Engineering research

Focused reports written from 2026-09-20 on, to prepare each milestone and
the issues that follow. Each report cites a URL per claim and marks what it could not verify.
The "Conclusions" section of each file is what we act on. Decisions that need
the founder are tracked in Linear, not here.

| File | For | Linear |
|---|---|---|
| `01-schema-and-stable-ids.md` | SQLite schema, ID scheme, FTS5, pragmas, migrations | NEX-10 |
| `02-tui-architecture.md` | Event loop, component trait, widget crates, terminal support | NEX-13, NEX-11 |
| `03-speed-gates.md` | Enforcing the speed budgets in CI | NEX-12 |
| `04-github-sync.md` | Token, "needs my review" query, ETags, fields, HTTP crate | NEX-11 |
| `05-release-tooling.md` | dist, installers, Homebrew, binstall, CI budget, branch rules (first pass) | NEX-6 |
| `06-human-readable-ids.md` | Readable refs next to stable IDs | NEX-10 |
| `07-polling.md` | Poll intervals, focus, multi-process coordination | NEX-11, NEX-15 |
| `08-http-client.md` | Our own GitHub client on reqwest | NEX-14 |
| `09-release-ci-and-repo-hygiene.md` | Release, CI and security baseline (second pass, wins over 05) | NEX-6 |
| `10-schema-open-questions.md` | Membership, account scoping, file paths, permissions | NEX-10 |
| `11-binary-grammar-config-errors-logging.md` | One binary, clap grammar, config, errors, logs, runtime | NEX-16, NEX-13 |
| `12-multiple-accounts.md` | Several accounts: tools, user demand, market, security | NEX-10 |
| `13-dependency-vetting.md` | Health, alternatives and measurements for ADR 0011 dependencies | NEX-20 |
| `14-entrypoint.md` | Startup, agent output, first-run, crashes, logs, tests | NEX-20 |
| `15-pr-list-ux.md` | Review-queue list layout, states, accuracy rules, measurements | NEX-11 |
| `17-command-bar-filter-ux.md` | `:` bar, `/` filter, help | NEX-28 |
| `18-diff-view-and-highlighting.md` | Diff source, highlighting options, measurements | NEX-29, NEX-47, NEX-61 |
| `19-change-flow-and-correlation.md` | Change-flow direction, event sources | NEX-48 to NEX-51 |
| `20-flow-market-and-inbox.md` | Market update, `:landed` design, the inbox question | NEX-50, NEX-51, NEX-62 |
| `21-agent-interface-and-narrow-ui.md` | Agent output, cursor and skill; narrow header, comments, legend, glyphs | NEX-62, NEX-55 |
| `22-correlation-and-broke-main.md` | PR to landing, CI and release; "what broke main"; reverts; drill-down keys | NEX-51, NEX-68, NEX-69 |
| `23-syntax-colour-options.md` | Diff syntax colour: syntect, giallo, tree-sitter, arborium measured; a hunk needs the file | NEX-71, NEX-72 |
| `25-speed-and-accuracy-patterns.md` | How Codex, Claude Code, helix, yazi, lazygit, k9s, fzf, client-go, Replicache and others stay fast and true; ngt's gaps | NEX-90 to NEX-94 |
| `26-review-feedback-research.md` | The founder's review: speed, accuracy, command bar, navigation, filters, PR and diff views, CI, correlation, agents, platforms, hosts | NEX-87, NEX-151 to NEX-166 |
| `29-rename-rehearsal.md` | A rename of `ngt` rehearsed on a scratch copy: inventory, the script in `scripts/rename/`, name length and the TUI header, env-var compatibility, manual steps | NEX-7, NEX-19 |
| `30-diff-view-ux.md` | Diff views in other tools, what users ask for, split, wrap, whitespace, threads in the diff, a PR's structure; the founder's decisions | NEX-205, NEX-33, NEX-177, NEX-206, NEX-61 |
| `31-terminal-background.md` | How to learn whether the terminal's background is dark or light: OSC 11 and DA1, late answers as keys in crossterm 0.29, tmux and GNU screen, what ngt does | NEX-61 |
| `32-system-performance-and-reliability-review.md` | System review at `7406e64`: performance gates, accuracy, security, competitor source study, measured checks and follow-up benchmark plan | NEX-209 to NEX-213 |
| `34-xray-extensions.md` | X-ray extensions: what users, agents and the GitHub API support; ranked bets and anti-patterns; measured API costs and traps | NEX-232 to NEX-237 |
| `37-live-refresh.md` | Activity refresh gaps, focused watching, early event delivery, selection, API constraints | Founder request; no issue |
| `38-feed-history.md` | Feed windows, row and history bounds, cache evidence, on-demand older reads and speed gates | Founder request; no issue |
| `39-design-ui-ux.md` | Design refresh: k9s and peers, PR and agent TUIs, text tones, colour, motion, key hints, filters, live data, diffs, ratatui ecosystem (tachyonfx, ratcn, ratzilla) | NEX-251 |
| `39-mockups/` | The interactive design mockups the founder chose from (rounds 2 and 3, landed); their state per section is in `docs/specs/design.md` | NEX-251 |
| `40-design-navigation-audit.md` | Every view against landed and the mockups: tones, columns, headers, empty states, navigation flows, the backlog; founder decisions | NEX-251, NEX-280 to NEX-294 |
| `41-diff-stellar.md` | The diff against the NEX-258 scope; 17 diff and review tools; a current hunk, search, Viewed writes, resume, the files pane, since my review, moved code; a key model | NEX-258 |
| `42-system-review.md` | System review at `8191f636`: current speed and accuracy evidence, doctor drift fix, partial-detail retention, cancellation, MCP limits and peer assessment | Founder request; no issue |
| `43-mcp-work-limits.md` | Bound MCP work and cancel reads; transport regression evidence | Founder-requested review follow-up |
| `44-preview-dispatch.md` | Keep preview and routine schedule reads off command dispatch; held-reader regression | Founder-requested review follow-up |
| `45-colour-cancellation.md` | Measure and stop obsolete version-diff syntax work | Founder-requested review follow-up |
| `46-detail-snapshot-contract.md` | Separate failed detail reads from bounded windows; public-host and cache probes | Founder-requested review follow-up |
| `47-instruction-gate-diagnostics.md` | Retain failed instruction measurements; the probes that led to report 51 | #402, #410 |
| `48-review-thread-pages.md` | A2 not reproduced (threads come oldest first); read threads past the first 100, bounded by comments for the frame budget | #411 |
| `49-preview-latency.md` | Key to correct preview under syncs and prefetch: the frame limit was 70 % of the median; the preview a key asked for now draws at once; the read of a large PR is the next stage | #412 |
| `50-prefetch-pick.md` | The preview read waited behind the prefetch's whole-PR reads (about 10 a key); a three-column pick cuts reader work by 90 % when idle; bursts refresh the selected row more | #412 follow-up |
| `51-callgrind-symbol-loading.md` | Zero instruction counts: Valgrind 3.22 skipped a PIE's symbols when its RW segments merged (bug 492663); the bench links with one RW segment | #410 |
| `52-smart-fetching.md` | How ngt fetches against peers and research; ranked next changes; prefetch waits for the cursor to rest (detail reads −90 %); the journey's fake answered stale details; quiet timings favour busier builds | Founder request |
| `53-global-scope.md` | Global scope across views: what k9s, Kibana, Graphite, GitKraken, Gitify and GitHub do; user demand; founder decisions (show only, named scopes, whole TUI, exact names); `53-mockups/` holds the scope mockup | NEX-320, NEX-269 |
| `55-delta-walks.md` | Delta walks for large sections: what only the full walk reads (CI, read mark, stack), a design with a margin, a count check and by-ID reads for running CI, a cost model, the simpler choice of slowing the walk by size, and the decisions and evidence needed first | #461 |
| `56-recovery-soak.md` | Soaks with the CLI on the TUI's cache. 2026-11-11, 30 minutes: 60 CLI runs and the integrity checks pass. 2026-11-25, 40 minutes of main: no failed CLI run, no slow frame, memory settles at about 70 MB (the same as the first run's build on the same Mac), 85 % of idle frames change nothing; a fault test of the TUI and CLI on one cache; the FTS indexes of rewritten titles grow to about 5 times their live size and stay bounded | #413 |
| `57-preview-facts-and-cost.md` | Preserve force-push PR links, fix the shared sync hint, narrow preview reads and reuse unchanged render data; regression probes and latency measurements | Founder-requested follow-up |
| `59-pr-journey-and-base-drift.md` | PR journey and base drift: what the cache holds per stage, the missing timeline fields (1 point on the detail query), merge base by REST compare page 2, matching failed jobs on the base, how Graphite, LinearB, Swarmia, GitLab and release bots show it; the Life line's author-review bug; layout mockup in `59-mockups/`; founder decisions | NEX-235 |

| `63-section-cache-writes.md` | Skip equal page/final row updates; optimized 2,000-PR measurements and accuracy proofs; full reads keep the 30-second target | Founder request; no issue |
| `64-preview-read-cost.md` | Repeated description parsing and complete preview reads; optimized samples, fact checks, and why no additional cache is added | Founder request; no issue |
| `65-diff-colour-lookup.md` | Remove quadratic path searches when a large diff refreshes; paired optimized measurements and unchanged frame gates | Founder-requested performance follow-up |
| `66-large-thread-reads.md` | Why a PR with many review threads read slowly: the thread's `startLine` (time) and `diffHunk` (size); before and after times on six public PRs; which start line is right | NEX-388 |
| `67-issues.md` | Issues: competitors (gh-dash, ghr up close, octo.nvim), triage practice (Triage Party, Linear, Kubernetes, Rust, VS Code, Neovim), maintainer pain, the API for triage, measured list and triage query cost; mockups in `67-mockups/` | NEX-420 |
| `73-one-ui.md` | Why views drift, the interaction contract, shared rows, key paths, one word per fact | Founder request 2026-11-24; #671 |
| `76-follow-soak.md` | 7 days of Follow events compared with GitHub: 467 events, none false; two gaps fixed; the claim | NEX-438 |
| `77-calm-screens.md` | A fresh reader of the demo and a study of peers: too many keys and repeated facts, places nobody finds; ranked changes | NEX-447 |
| `78-slow-and-lost-host.md` | `gic` with a slow, silent or lost host: keys stay fast; four faults in the recovery, three fixed, the wait after an outage is open | #934 |

## Corrections to the handoff brief found by this research
- Synchronized output is not automatic in ratatui 0.30. We wrap every draw in
  crossterm's `sync_update` ourselves (as Codex CLI does).
- tmux gained DEC 2026 pass-through in 3.7, not 3.6.
- `tui-textarea` is stuck on ratatui 0.29. Use gitui's `ratatui-textarea` fork
  or drop it. Settled: ADR 0018 (tui-input, our own key map).
- ADR 0002 says "contentless FTS5 table". An external-content table is the
  better fit because we store the text anyway. Settled: ADR 0010
  (external-content FTS5).
- The Search API sends no ETag, even authenticated, and finished CI does not
  change a PR's `updated_at` (found 2026-09-24). ADR 0007 replaces the polling
  part of ADR 0003.
- tmux 3.7 and 3.7a lose the redraw at the end of a synchronized update;
  use 3.7b or later (doc 24).
