//! Text for counts, times and ages. The time helpers live in core, so
//! the CLI words ages the same way.

pub use ngt_core::time::{age, ago};

/// A count in at most 4 cells: `340`, `1.2k`, `56k`, `1.2M` (NEX-160).
/// It cuts, never rounds up, as ages do.
pub fn compact(n: u64) -> String {
    const UNITS: [&str; 6] = ["k", "M", "G", "T", "P", "E"];
    if n < 1_000 {
        return n.to_string();
    }
    let (mut base, mut unit) = (1_000u64, 0);
    while n / base >= 1_000 && unit + 1 < UNITS.len() {
        base *= 1_000;
        unit += 1;
    }
    let whole = n / base;
    if whole < 10 {
        format!("{whole}.{}{}", (n % base) / (base / 10), UNITS[unit])
    } else {
        format!("{whole}{}", UNITS[unit])
    }
}
