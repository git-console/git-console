//! Keystroke to repaint in CPU instructions (NEX-12, ADR 0014).
//!
//! Valgrind counts the instructions of one key plus one encoded frame on a
//! full list at 200x50. The count is the same on every run, so a fixed cap
//! gates without noise. Linux only; CI runs `cargo bench -p ngt-tui`.
//!
//! The caps are the counts measured on CI (ubuntu-24.04, x86_64) times 1.5.
//! When a change needs more, raise the cap in the same PR and say why.

#[path = "../tests/support/queue.rs"]
mod queue;

use std::hint::black_box;

use crossterm::event::{KeyCode, KeyEvent};
use gungraun::{
    Callgrind, EventKind, LibraryBenchmarkConfig, library_benchmark, library_benchmark_group, main,
};
use ngt_tui::app::App;
use ngt_tui::terminal::draw_synced;

/// One move: two rows change. Measured 8,242,692 on 2026-09-25.
const MOVE_CAP: u64 = 12_400_000;
/// One jump to the end: every row changes. Measured 8,799,885 on 2026-09-25.
const JUMP_CAP: u64 = 13_200_000;

fn key_and_frame(state: (App, queue::Sink), key: KeyCode) -> (App, queue::Sink) {
    let (mut app, mut term) = state;
    app.handle_key(KeyEvent::from(key));
    draw_synced(&mut term, |f| app.render(f)).unwrap();
    (app, term)
}

fn cap(ir: u64) -> LibraryBenchmarkConfig {
    let mut config = LibraryBenchmarkConfig::default();
    config.tool(Callgrind::default().hard_limits([(EventKind::Ir, ir)]));
    config
}

#[library_benchmark]
#[bench::move_down(args = (), setup = queue::app_with_full_list, config = cap(MOVE_CAP))]
fn move_down(state: (App, queue::Sink)) -> (App, queue::Sink) {
    black_box(key_and_frame(black_box(state), KeyCode::Char('j')))
}

#[library_benchmark]
#[bench::jump_to_end(args = (), setup = queue::app_with_full_list, config = cap(JUMP_CAP))]
fn jump_to_end(state: (App, queue::Sink)) -> (App, queue::Sink) {
    black_box(key_and_frame(black_box(state), KeyCode::Char('G')))
}

/// One letter typed into the `/` filter over the full list, then a frame
/// (NEX-41). Measured 9,420,125 on 2026-09-25.
const FILTER_CAP: u64 = 14_100_000;

fn filtering() -> (App, queue::Sink) {
    let (mut app, term) = queue::app_with_full_list();
    for c in ['/', 't', 'o'] {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    (app, term)
}

#[library_benchmark]
#[bench::filter_keystroke(args = (), setup = filtering, config = cap(FILTER_CAP))]
fn filter_keystroke(state: (App, queue::Sink)) -> (App, queue::Sink) {
    black_box(key_and_frame(black_box(state), KeyCode::Char('k')))
}

library_benchmark_group!(
    name = frame,
    benchmarks = [move_down, jump_to_end, filter_keystroke]
);
main!(library_benchmark_groups = frame);
