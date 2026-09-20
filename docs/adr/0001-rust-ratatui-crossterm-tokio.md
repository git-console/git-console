# 0001. Rust with ratatui, crossterm and tokio

Date: 2026-09-20
Status: Accepted

## Context
The tool is a long-running, data-heavy interactive terminal UI. It must start
in under 100 ms from cache and repaint in under 16 ms on a keystroke. It must
not flicker in tmux or the VS Code terminal.

## Decision
Build in Rust. Render with ratatui on the crossterm backend. Run background
work on a tokio multi-thread runtime. The main thread owns the terminal and
never awaits I/O.

## Why
- Precedent: OpenAI's Codex CLI and rootle use this exact stack for the same
  class of app.
- ratatui's immediate-mode diff renderer emits minimal output and supports
  synchronized output (DEC mode 2026), which removes the flicker class of bugs
  that Ink-based tools (Claude Code before its renderer rewrite) fought for months.
- ratatui ships `TestBackend`, which gives snapshot tests for every view.
- Bubble Tea (Go) was the closest alternative. It is mature and powers gh-dash,
  but the founder prefers Rust and Rust avoids GC pauses in the render loop.

## Consequences
- We own list virtualization, scroll offsets and focus state (immediate mode).
- We write a small internal component trait early to limit composability pain.
- A `tokio::select!` loop multiplexes crossterm events, worker results and a
  render tick.
