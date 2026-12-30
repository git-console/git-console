//! Reproduce discarded version-diff colour work without a host or cache.
//! Run with `cargo run --release -p gic-core --example colour_work`.
#![allow(clippy::print_stdout)]

use gic_core::diff::{Blob, FileStatus};
use gic_core::xray::compare::{CompareFile, Lines};
use gic_core::xray::version_diff::{self, ColourJob, Text};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

fn job(lines: usize) -> ColourJob {
    let old: String = (0..lines)
        .map(|i| format!("fn f{i}() -> u32 {{ let x = {i}; x * 2 }} // comment\n"))
        .collect();
    let new = format!("{old}fn end() {{}}\n");
    let file = CompareFile {
        path: "sample.rs".into(),
        previous_path: None,
        status: FileStatus::Modified,
        dir: false,
        a_blob: Some("a".repeat(40)),
        b_blob: Some("b".repeat(40)),
        lines: Lines::NotCounted,
        from_base: None,
    };
    version_diff::build(
        &file,
        &"a".repeat(40),
        &"b".repeat(40),
        &Text::Blob(Blob::Text(old)),
        &Text::Blob(Blob::Text(new)),
        None,
        0,
        Duration::from_secs(3),
    )
    .1
    .expect("colour job")
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let keep_running = std::env::args().any(|arg| arg == "--keep-running");
    // Load syntax definitions before measuring.
    tokio::task::spawn_blocking(|| job(1).run()).await.unwrap();
    let jobs: Vec<_> = (0..4).map(|_| job(8_000)).collect();
    let latest = job(1);
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let (done, mut finished) = tokio::sync::mpsc::unbounded_channel();
    let start = Instant::now();
    for (i, job) in jobs.into_iter().enumerate() {
        let (started, running) = tokio::sync::oneshot::channel();
        let (active, peak, done) = (active.clone(), peak.clone(), done.clone());
        let task = tokio::spawn(async move {
            // Same interest lifetime as the session's run_async method.
            let (needed, interest) = tokio::sync::oneshot::channel::<()>();
            tokio::task::spawn_blocking(move || {
                let n = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(n, Ordering::SeqCst);
                let began = Instant::now();
                let _ = started.send(());
                let colours = job.run_while(&|| keep_running || !needed.is_closed());
                active.fetch_sub(1, Ordering::SeqCst);
                let _ = done.send((
                    i,
                    began.elapsed(),
                    start.elapsed(),
                    colours.painted.is_some(),
                ));
            })
            .await
            .unwrap();
            drop(interest);
        });
        running.await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        task.abort();
        let _ = task.await;
        println!("dropped={i} at_ms={}", start.elapsed().as_millis());
    }
    let began = Instant::now();
    tokio::task::spawn_blocking(move || latest.run())
        .await
        .unwrap();
    println!("latest_ms={:.3}", began.elapsed().as_secs_f64() * 1000.0);
    drop(done);
    while let Some((i, elapsed, ended, painted)) = finished.recv().await {
        println!(
            "finished={i} worker_ms={} at_ms={} painted={painted}",
            elapsed.as_millis(),
            ended.as_millis()
        );
    }
    println!("peak_workers={}", peak.load(Ordering::SeqCst));
}
