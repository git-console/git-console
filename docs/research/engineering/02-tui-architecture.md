# TUI architecture in ratatui 0.30

Date: 2026-09-20. For NEX-13 and NEX-11.

## 1. OpenAI Codex CLI (`codex-rs/tui`)

- Deps: ratatui 0.30.2 (`default-features = false`, features `crossterm`, `layout-cache`, `underline-color`, plus `scrolling-regions`, `unstable-backend-writer`, `unstable-widget-ref`), crossterm 0.29 (openai fork, `bracketed-paste`, `event-stream`), insta 1.46.
  https://github.com/openai/codex/blob/main/codex-rs/Cargo.toml , https://github.com/openai/codex/blob/main/codex-rs/tui/Cargo.toml
- Event loop: `Tui::event_stream()` merges crossterm events, a `broadcast::channel(1)` draw channel and focus/suspend into one stream of `TuiEvent { Key, Paste, Mouse, Resize, Draw, Resume, FocusGained, FocusLost }`. Main loop is `select!` over app events (`mpsc::UnboundedSender`) and terminal events. Key events filtered to `Press | Repeat`.
  https://github.com/openai/codex/blob/main/codex-rs/tui/src/tui.rs , https://github.com/openai/codex/blob/main/codex-rs/tui/src/app/startup.rs
- No periodic tick. `FrameRequester::schedule_frame()` emits a `Draw`, rate-limited to a 120 FPS cap (`MIN_FRAME_INTERVAL = 8_333_334 ns`).
  https://github.com/openai/codex/blob/main/codex-rs/tui/src/tui/frame_rate_limiter.rs
- Synchronized output: every draw runs inside `stdout().sync_update(|_| terminal.draw_with_size(...))`.
- Panic hook: restore terminal, then call the previous hook. `restore()` pops keyboard enhancement flags and disables raw mode.
- Kitty keyboard: pushes `DISAMBIGUATE_ESCAPE_CODES | REPORT_ALTERNATE_KEYS`, probes support with a timeout, honours an env var to disable, reads tmux `extended-keys-format` first (issue #23820: Ctrl-C dead in tmux).
  https://github.com/openai/codex/blob/main/codex-rs/tui/src/tui/keyboard_modes.rs
- Tests: ~1,280 `.snap` files. Pattern: `Terminal::new(TestBackend::new(w,h))`, draw the view, `insta::assert_snapshot!(terminal.backend().to_string())`. Keys injected via `handle_key_event`. A `VT100Backend` wraps `CrosstermBackend` plus `vt100::Parser` for scrollback tests.
  https://github.com/openai/codex/blob/main/codex-rs/tui/src/test_backend.rs

## 2. gitui

- Traits: `DrawableComponent { draw(&self, f, rect) }` and `Component { commands(...) -> CommandBlocking; event(&mut self, ev) -> Result<EventState>; focus/visible }`. `EventState { Consumed, NotConsumed }`.
  https://github.com/gitui-org/gitui/blob/master/src/components/mod.rs
- Loop: synchronous crossbeam `Select` over input, git, app, ticker, notify and spinner receivers. Input runs on its own thread with `event::poll` (100 ms active, 10 s idle).
- Async git: `AsyncSingleJob` keeps one `next` job (overwritten by newer requests) and one `last` result; UI reads the cached result and never blocks.
  https://github.com/gitui-org/gitui/blob/master/asyncgit/src/asyncjob/mod.rs
- Uses `ratatui-textarea 0.8` (fork) because `tui-textarea` is stuck on ratatui 0.29.

## 3. rootle

- Seven crates: `rootle` (components, actions, workers, headless driver), `provider`, `stdio`, `github`, `manager`, `diff`, `trace`.
  https://github.com/rootledev/rootle/blob/main/doc/development.md
- Component trait: `handle_key(&mut self, key) -> Action; update(&mut self, &Action); render(&mut self, frame, area, &Theme)`. Siblings never call each other; everything routes through `App::handle_action`. Worker results arrive as `AppEvent`s tagged with a request generation so stale replies are dropped.
  https://github.com/rootledev/rootle/blob/main/doc/house-style.md
- Loop: single thread, `event::poll(250 ms)` plus `std::sync::mpsc` for worker results; providers block on worker threads.
- Lists: `ListCursor` (selection), `Viewport { offset, height, total }` and an incremental, reversible `ListFilter`. Selection is kept by entity, not index, on refresh.
  https://github.com/rootledev/rootle/blob/main/crates/rootle/src/components/list_view/viewport.rs
- Tests: TestBackend frame tests, a `--headless` script driver (`keys`, `settle`, `frame`, `state`), PTY smoke tests.
- Nerd Font glyphs are opt-in (`[ui] nerd_font = true`, default false).

## 4. atuin, television, bottom, oxker

- atuin: `tokio::select!` over `spawn_blocking(event::poll)` and DB queries; re-queries on every input change, no debounce.
  https://github.com/atuinsh/atuin/blob/main/crates/atuin/src/command/client/search/interactive.rs
- television: `select!` with `recv_many` batching; the matcher is a background worker publishing a snapshot the UI reads per frame; tick 50 Hz.
  https://github.com/alexpasmantier/television/blob/main/television/app.rs
- bottom: tables compute visible rows and slice `data[start..end]`; only visible rows become ratatui rows.
  https://github.com/ClementTsang/bottom/blob/main/src/canvas/components/data_table/draw.rs
- oxker: `Arc<Mutex<AppData>>` shared between docker task, input task and render.

## 5. ratatui 0.30 specifics

- ratatui 0.30.2 (2026-06-19). Crates: `ratatui-core`, `ratatui-widgets`, `ratatui-crossterm`, `ratatui-macros`. Widget crates depend on `ratatui-core`. `TestBackend` error type is `Infallible`.
  https://ratatui.rs/highlights/v030/
- Default features: `all-widgets`, `crossterm`, `layout-cache`, `macros`, `underline-color`. `crossterm_0_28`/`crossterm_0_29` select the crossterm major.
- `ratatui::init()` installs a panic hook that calls `restore()` then the previous hook. https://github.com/ratatui/ratatui/blob/main/ratatui/src/init.rs
- Synchronized output is not automatic. No `2026` in `ratatui/src` or `ratatui-crossterm/src`. Use crossterm's `SynchronizedUpdate::sync_update` around `terminal.draw`.
  https://docs.rs/crossterm/latest/crossterm/trait.SynchronizedUpdate.html
- Templates (`cargo generate ratatui/templates`): the async template uses `Event { Tick, Crossterm, App }`, `mpsc::unbounded_channel`, `TICK_FPS = 30`, `select!` over `EventStream` and an interval.
  https://github.com/ratatui/templates/blob/main/event-driven-async/template/src/event.rs
- crossterm 0.29.0 (2025-04-05) is latest. `PushKeyboardEnhancementFlags` always fails on Windows (#1022). Windows emits Press and Release; filter `KeyEventKind::Press`.
  https://github.com/crossterm-rs/crossterm/issues/1022

## 6. Widget crates (crates.io, 2026-09-20)

| Crate | Version | Works with ratatui 0.30 |
|---|---|---|
| tui-tree-widget | 0.24.1 (2026-08) | yes |
| tui-textarea | 0.7.0 (2024-10) | no, requires 0.29. gitui uses fork `ratatui-textarea 0.8` |
| tui-input | 0.15.4 (2026-08) | yes |
| tui-scrollview | 0.6.7 (2026-06) | yes |
| tui-markdown | 0.3.9 (2026-07) | yes |
| throbber-widgets-tui | 0.11.1 (2026-06) | yes |

## 7. Terminal details

- DEC 2026: `CSI ? 2026 h/l`; query `CSI ? 2026 $ p`. Supported by kitty, Alacritty ≥ 0.13, Ghostty ≥ 1.0, WezTerm, iTerm2, foot, Contour, Warp, Zellij, mintty.
  https://gist.github.com/christianparpart/d8a62cc1ab659194337d73e399004036
- tmux: app-side DECSET 2026 pass-through added in 3.7 (PR #4744, merged 2025-12-17). tmux below 3.7 lacks it.
  https://github.com/tmux/tmux/pull/4744
- VS Code: xterm.js PR #5453 merged 2025-12-20; shipped in VS Code December 2025 milestone.
  https://github.com/xtermjs/xterm.js/pull/5453
- Windows Terminal 1.24 stable (2026-03-05) adds synchronized output.
- Nerd Font: nobody auto-detects. k9s `ui.noIcons`, rootle `[ui] nerd_font` (default off), gh-dash requires a Nerd Font.
  https://k9scli.io/topics/config/ , https://www.gh-dash.dev/getting-started/

## Conclusions

Modules for `crates/tui/src`: `main.rs`, `terminal.rs` (init, restore, panic hook, kitty probe, `sync_update` wrapper), `event.rs` (one `Event` enum merging crossterm stream, worker channel, frame requests), `action.rs` (the command grammar), `app.rs` (state store, drill stack, `handle_action`), `components/` (`pr_list`, `pr_detail`, `command_bar`, `list_view/{cursor,viewport,filter}`), `workers.rs`, `theme.rs` (icon sets: nerd, unicode, ascii), `tests/render/`.

Event loop (Codex plus the ratatui async template):
```rust
loop {
    tokio::select! {
        Some(Ok(ev)) = term_events.next() => match ev {
            Event::Key(k) if matches!(k.kind, Press | Repeat) => {
                let action = app.focused().handle_key(k);
                app.dispatch(action, &app_tx);   // may push or pop the drill stack
                frame.request();
            }
            Event::Resize(..) => frame.request(),
            _ => {}
        },
        Some(ev) = app_rx.recv() => { app.apply(ev); frame.request(); }
        _ = frame.due() => {
            stdout().sync_update(|_| terminal.draw(|f| app.render(f)))?;
        }
    }
    if app.should_quit { break }
}
```
Workers: `tokio::spawn` for HTTP, `spawn_blocking` for SQLite. Each result carries a request generation; stale replies are dropped. One in-flight job per kind, latest wins.

Component trait (rootle style, minimal):
```rust
pub trait Component {
    fn handle_key(&mut self, key: KeyEvent, ctx: &Ctx) -> Action;
    fn update(&mut self, event: &AppEvent);
    fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme);
    fn keybindings(&self) -> &[Binding] { &[] }   // header hints
}
```
Views form a `Vec<Box<dyn Component>>` drill stack. Enter pushes, Esc pops. Lists build rows only for the visible slice. `/` filters the cached `Vec` on every keystroke.

Testing: `TestBackend` plus insta snapshots at 80x24 and 200x50; keys injected through `handle_key`; a headless script driver later. `render` takes `&self`, so it cannot start work.

Corrections to the brief: tmux threshold is 3.7; we must wrap synchronized output ourselves; tui-textarea needs the fork; kitty keyboard must be probed with a timeout and disabled on Windows and on tmux without extended keys.
