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
    Callgrind, EntryPoint, EventKind, LibraryBenchmarkConfig, library_benchmark,
    library_benchmark_group, main,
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
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    (app, term)
}

fn cap(ir: u64, entry: &str) -> LibraryBenchmarkConfig {
    let mut config = LibraryBenchmarkConfig::default();
    config.tool(
        Callgrind::with_args([
            "collect-atstart=no".to_string(),
            format!("toggle-collect={entry}"),
        ])
        .entry_point(EntryPoint::None)
        .hard_limits([(EventKind::Ir, ir)]),
    );
    config
}

#[library_benchmark]
#[bench::move_down(args = (), setup = queue::app_with_full_list, config = cap(MOVE_CAP, "frame::move_down::__gungraun_wrapper_mod::move_down"))]
fn move_down(state: (App, queue::Sink)) -> (App, queue::Sink) {
    black_box(key_and_frame(black_box(state), KeyCode::Char('j')))
}

#[library_benchmark]
#[bench::jump_to_end(args = (), setup = queue::app_with_full_list, config = cap(JUMP_CAP, "frame::jump_to_end::__gungraun_wrapper_mod::jump_to_end"))]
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
#[bench::filter_keystroke(args = (), setup = filtering, config = cap(FILTER_CAP, "frame::filter_keystroke::__gungraun_wrapper_mod::filter_keystroke"))]
fn filter_keystroke(state: (App, queue::Sink)) -> (App, queue::Sink) {
    black_box(key_and_frame(black_box(state), KeyCode::Char('k')))
}

/// `n` to the next thread in the PR view with 100 threads of 50 comments
/// and 100 checks (ADR 0017's limit; since #411 the frame budget tests
/// measure the larger one), then a frame (NEX-73). Only the
/// old and the new chosen thread are built again (NEX-88). Measured
/// 7,024,498 on 2026-10-01. Before NEX-88 the setup drew no frame, so this
/// measured the first frame too: 68,453,382 on 2026-09-27.
const THREAD_CAP: u64 = 10_600_000;

/// The PR view's first frame after its detail arrives with 100 threads: every
/// thread is built (NEX-88). Measured 68,573,408 on 2026-10-01.
const ARRIVAL_CAP: u64 = 102_900_000;

#[library_benchmark]
#[bench::next_thread(args = (), setup = queue::app_with_100_threads, config = cap(THREAD_CAP, "frame::next_thread::__gungraun_wrapper_mod::next_thread"))]
fn next_thread(state: (App, queue::Sink)) -> (App, queue::Sink) {
    black_box(key_and_frame(black_box(state), KeyCode::Char('n')))
}

#[library_benchmark]
#[bench::thread_arrival(
    args = (),
    setup = queue::app_with_100_threads_arrived,
    config = cap(ARRIVAL_CAP, "frame::thread_arrival::__gungraun_wrapper_mod::thread_arrival")
)]
fn thread_arrival(state: (App, queue::Sink)) -> (App, queue::Sink) {
    let (app, mut term) = black_box(state);
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    black_box((app, term))
}

library_benchmark_group!(
    name = frame,
    benchmarks = [
        move_down,
        jump_to_end,
        filter_keystroke,
        next_thread,
        thread_arrival
    ]
);
main!(library_benchmark_groups = frame);
