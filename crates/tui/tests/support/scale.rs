//! How much of the size sweep to run (#939). PR runs in CI set
//! `GIC_TEST_SCALE=quarter`; the daily run on `main`, the weekly run and
//! a local `cargo test` leave it unset and draw every size. gic-core's
//! property tests read the same variable (`crates/core/src/test_scale.rs`).

use std::ops::RangeInclusive;

/// Each size of `widths` x `heights`. A light run keeps about a quarter,
/// the same ones each run so that a failure comes back: the three smallest
/// and the largest of each side, 80x24 and 200x50, and between them a
/// fixed spread that still meets every width and every height.
pub fn sizes(widths: RangeInclusive<u16>, heights: RangeInclusive<u16>) -> Vec<(u16, u16)> {
    let light = light();
    let (w0, w1) = (*widths.start(), *widths.end());
    let (h0, h1) = (*heights.start(), *heights.end());
    let mut kept = Vec::new();
    for w in widths {
        for h in heights.clone() {
            let edge = w <= w0.saturating_add(2) || h <= h0.saturating_add(2) || w == w1 || h == h1;
            let named = matches!((w, h), (80, 24) | (200, 50));
            // One height in 7 for each width, a different one for the next.
            let spread = (u32::from(w) + 2 * u32::from(h)).is_multiple_of(7);
            if !light || edge || named || spread {
                kept.push((w, h));
            }
        }
    }
    kept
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
