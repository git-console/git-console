//! Keystroke to repaint (NEX-12, ADR 0014), in wall-clock time: a key
//! through the app, then one frame drawn and encoded, on a full list at
//! 200x50. The instruction-count gate (`benches/frame.rs`) catches small
//! regressions; this test is the backstop against the 16 ms budget itself.
//!
//! Release builds only: unoptimized ratatui is about 13x slower. CI runs it
//! with `cargo test --release`.

#[path = "support/queue.rs"]
mod queue;

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use ngt_tui::terminal::draw_synced;

const BUDGET: Duration = Duration::from_millis(16);

#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_repaints_within_budget() {
    let (mut app, mut term) = queue::app_with_full_list();
    // Moves repaint two rows; jumps repaint the whole list.
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let mut times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render(f)).unwrap();
            start.elapsed()
        })
        .collect();
    times.sort();
    let median = times[times.len() / 2];
    let p99 = times[times.len() * 99 / 100];
    eprintln!("key to frame: median {median:?}, p99 {p99:?}");
    assert!(median < BUDGET, "median {median:?} ≥ {BUDGET:?}");
    assert!(p99 < BUDGET, "p99 {p99:?} ≥ {BUDGET:?}");
}

/// NEX-41: each letter typed into `/` filters 1,000 rows and repaints within
/// the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_filter_keystroke_repaints_within_budget() {
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Char('/')));
    let text = "refresh path retries 12";
    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..20 {
        for c in text.chars() {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(KeyCode::Char(c)));
            draw_synced(&mut term, |f| app.render(f)).unwrap();
            times.push(start.elapsed());
        }
        for _ in text.chars() {
            app.handle_key(KeyEvent::from(KeyCode::Backspace));
        }
    }
    times.sort();
    let median = times[times.len() / 2];
    let p99 = times[times.len() * 99 / 100];
    eprintln!("filter key to frame: median {median:?}, p99 {p99:?}");
    assert!(median < BUDGET, "median {median:?} ≥ {BUDGET:?}");
    assert!(p99 < BUDGET, "p99 {p99:?} ≥ {BUDGET:?}");
}

/// NEX-42: each letter typed into the `:` bar completes, ranks by a full
/// history (500 lines) and repaints within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_bar_keystroke_repaints_within_budget() {
    let (mut app, mut term) = queue::app_with_full_list();
    let history = (0..ngt_core::history::MAX_LINES)
        .map(|n| format!("pr show org/repo-{n}#{n} --section 'My PRs'"))
        .collect();
    app.update(&ngt_core::session::Update::History(history));
    app.handle_key(KeyEvent::from(KeyCode::Char(':')));
    let text = "pr list --section my";
    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..20 {
        for c in text.chars() {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(KeyCode::Char(c)));
            draw_synced(&mut term, |f| app.render(f)).unwrap();
            times.push(start.elapsed());
        }
        for _ in text.chars() {
            app.handle_key(KeyEvent::from(KeyCode::Backspace));
        }
    }
    times.sort();
    let median = times[times.len() / 2];
    let p99 = times[times.len() * 99 / 100];
    eprintln!("bar key to frame: median {median:?}, p99 {p99:?}");
    assert!(median < BUDGET, "median {median:?} ≥ {BUDGET:?}");
    assert!(p99 < BUDGET, "p99 {p99:?} ≥ {BUDGET:?}");
}

/// NEX-29: with a 5,000-line diff open, a scroll or a jump repaints within
/// the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_large_diff_repaints_within_budget() {
    use ngt_core::diff::{FileDiff, FileStatus, PrDiff};
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    // 50 files of 100 lines each: 5,000 lines.
    let patch: String = std::iter::once("@@ -1,100 +1,100 @@".to_owned())
        .chain((0..100).map(|i| {
            let m = if i % 3 == 0 { '+' } else { ' ' };
            format!("{m}    let value_{i} = compute(input, {i}); // a line of ordinary width")
        }))
        .collect::<Vec<_>>()
        .join("\n")
        .replace(
            "@@ -1,100 +1,100 @@",
            &format!("@@ -1,{} +1,100 @@", 100 - 34),
        );
    let files = (0..50)
        .map(|i| FileDiff {
            path: format!("src/module_{i}/file.rs"),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 34,
            deletions: 0,
            patch: Some(patch.clone()),
        })
        .collect();
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    let id = queue::pr(0).id;
    app.update(&ngt_core::session::Update::Diff {
        id,
        diff: Box::new(PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            files,
            files_total: 50,
            fetched_at_ms: 0,
        }),
        current: true,
    });
    // The diff is on screen, not "Loading": the timing measures real rows.
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    assert!(check.backend().to_string().contains("src/module_0/file.rs"));
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('}'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let mut times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render(f)).unwrap();
            start.elapsed()
        })
        .collect();
    times.sort();
    let median = times[times.len() / 2];
    let p99 = times[times.len() * 99 / 100];
    eprintln!("diff key to frame: median {median:?}, p99 {p99:?}");
    assert!(median < BUDGET, "median {median:?} ≥ {BUDGET:?}");
    assert!(p99 < BUDGET, "p99 {p99:?} ≥ {BUDGET:?}");
}
