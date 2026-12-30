//! How much of the slow tests to run (#939). PR runs in CI set
//! `GIC_TEST_SCALE=quarter`; the daily run on `main`, the weekly run and
//! a local `cargo test` leave it unset and run every case. The TUI's
//! size sweep reads the same variable (`crates/tui/tests/support/scale.rs`).

/// The cases a property test runs: all of `full`, or a quarter of it
/// (at least 32) on a light run. `PROPTEST_CASES` would give every test
/// one count; this keeps each at a quarter of its own. A set
/// `PROPTEST_CASES` still wins (proptest reads it after the config).
pub(crate) fn cases(full: u32) -> u32 {
    if light() { (full / 4).max(32) } else { full }
}

/// `GIC_TEST_SCALE`: unset, empty or `full` is the whole suite;
/// `quarter` is the light one. Another value fails the test: a typo
/// must not run a scale nobody chose.
fn light() -> bool {
    match std::env::var("GIC_TEST_SCALE").as_deref() {
        Err(_) | Ok("" | "full") => false,
        Ok("quarter") => true,
        Ok(other) => panic!("GIC_TEST_SCALE={other:?}: use full or quarter"),
    }
}
