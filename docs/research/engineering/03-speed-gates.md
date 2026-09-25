# Enforcing the speed budgets in CI

Date: 2026-09-20. For NEX-12.

> Historical. The gates as built are in ADR 0014. Changed since this report:
> no `--exit-after-first-frame` flag and no hyperfine (a pseudo-terminal test
> measures instead); fixed instruction caps instead of +5 % against `main`;
> no `debug_assert!` in `render()`; apt's tmux cannot pass the sync markers.

## 1. Benchmarking on noisy runners

- Criterion's FAQ: GitHub Actions "introduces a great deal of noise"; it recommends instruction counting. https://bheisler.github.io/criterion.rs/book/faq.html
- github-action-benchmark reports ±10–20 % noise on hosted runners. https://github.com/benchmark-action/github-action-benchmark
- iai-callgrind was renamed gungraun (0.19.4, 2026-07-10). It counts Valgrind instructions (`Ir`), supports `--callgrind-limits='ir=5%'`, baselines via `--save-baseline` / `--baseline`, exits 3 on regression. Linux only.
  https://gungraun.github.io/gungraun/latest/html/regressions.html
- CodSpeed: Valgrind-based, PR status checks, free for private repos up to 5 users. https://codspeed.io/pricing
- Bencher: free for open source only; private needs Pro (100 USD/month). https://bencher.dev/pricing/
- hyperfine: `--warmup`, `--runs`, `--export-json`, `-N` for sub-5 ms commands. https://github.com/sharkdp/hyperfine
- None of ratatui, ripgrep, helix, atuin, zellij, television or gitui gate performance in CI. ratatui has criterion benches but never runs them in CI.
  https://github.com/ratatui/ratatui/blob/main/.github/workflows/ci.yml

## 2. Time to first frame

- No prior art found in Codex CLI, helix or yazi for a first-frame timer. Codex has had startup regressions filed by users instead. https://github.com/openai/codex/issues/26992
- Practical approach: a flag or env var that exits after the first `Terminal::draw` and prints elapsed microseconds; drive it with hyperfine. Alternative: open the fixture DB and draw to `TestBackend` inside a test and assert the `Instant` delta.

## 3. Keystroke to repaint

- ratatui's own benches use criterion over List, Table, Paragraph and Buffer. https://github.com/ratatui/ratatui/tree/main/ratatui/benches
- Method: 2,000-PR fixture, apply a key through the reducer, `terminal.draw()` on `TestBackend::new(200, 50)`. Bench reducer plus draw with gungraun (deterministic) and assert a wall-time bound in a `#[test]` as backstop.

## 4. No I/O on the render path

- clippy `disallowed-methods` / `disallowed-types` in `clippy.toml` take `{path, reason, replacement}`. clippy.toml resolves per crate (`CARGO_MANIFEST_DIR`, walking up), so `crates/tui/clippy.toml` can deny `Runtime::block_on`, `Handle::block_on`, `task::block_in_place`, `std::fs::*`, `rusqlite::Connection::*` for the whole TUI crate.
  https://doc.rust-lang.org/clippy/lint_configuration.html
- Runtime guard: `tokio::runtime::Handle::try_current()` never panics; a `debug_assert!` at the top of `render()`.
- dylint `blocking_in_async` and `arch-lint` exist but are niche.

## 5. Synchronized output markers

- ratatui 0.30.2 does not emit the markers. crossterm 0.29 `BeginSynchronizedUpdate` / `EndSynchronizedUpdate` write `CSI ?2026h` / `CSI ?2026l`. Codex wraps writes with `sync_update`.
  https://github.com/openai/codex/blob/main/codex-rs/tui/src/tui.rs
- Test: `CrosstermBackend::new(Vec<u8>)`, draw twice, assert each frame's bytes are enclosed in the marker pair.
- tmux supports it from 3.7. The brief said 3.6; corrected.

## 6. Terminal smoke tests

- portable-pty (from wezterm) gives cross-platform openpty and spawn. https://docs.rs/portable-pty/latest/portable_pty/
- Codex tests with `vt100` plus insta. rexpect and expectrl drive PTYs.
- VHS needs ttyd and ffmpeg; official `charmbracelet/vhs-action`. tmux is not in the Ubuntu 24.04 image; `apt-get install tmux`.
- `ubuntu-latest` moves to 26.04 between 2026-10-19 and 2026-11-19.

## 7. GitHub Actions cost, private repo

- Free plan: 2,000 minutes/month, 500 MB artifacts, 10 GB cache. Multipliers: Linux 1x, Windows 2x, macOS 10x. Overage: 0.006 / 0.010 / 0.062 USD per minute.
  https://docs.github.com/en/billing/concepts/product-billing/github-actions
- Private `ubuntu-latest` is 2 vCPU, 8 GB.
- `Swatinem/rust-cache` caches `~/.cargo` and `target`.

## Conclusions

| Gate | Tool | Where | Noise handling |
|---|---|---|---|
| Cold start < 100 ms | binary flag `--exit-after-first-frame` printing µs; hyperfine `-N --warmup 5 --runs 30`; script asserts median < 100 ms and p95 < 150 ms | `crates/tui/tests/startup.sh`, fixture `fixtures/prs-2000.sqlite` | median of 30 runs, retry job once |
| Keystroke < 16 ms | gungraun `Ir` bench of reducer plus `draw` on TestBackend 200x50, `ir=5%` against a baseline from `main`; plus a `#[test]` wall bound | `crates/tui/benches/frame.rs`, `tests/frame_budget.rs` | Ir is deterministic; wall time is a backstop |
| No I/O on render path | `crates/tui/clippy.toml` disallowed methods; `debug_assert!(Handle::try_current().is_err())` in `render()` | clippy job, `-D warnings` | deterministic |
| DEC 2026 per frame | `CrosstermBackend<Vec<u8>>` test asserting marker pairs | `crates/tui/tests/sync_output.rs` | deterministic |
| Terminal smoke | portable-pty plus vt100 run of the binary; also inside `tmux -f /dev/null` | `crates/tui/tests/pty.rs` | Ubuntu only |

Pipeline: one `ubuntu-latest` job (fmt, clippy, test, sync and PTY tests, gungraun, hyperfine) with rust-cache and `apt-get install valgrind tmux`. macOS and Windows build only on `main` pushes and tags. Estimate: 8–12 Linux minutes per PR after cache warm-up, so about 150 PRs per month inside the free 2,000 minutes. CodSpeed's free tier is an optional second opinion. Bencher is out (100 USD/month for private).
