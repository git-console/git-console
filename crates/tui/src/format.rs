//! Text for counts, times and ages. The time helpers live in core, so
//! the CLI words ages the same way.

pub use gic_core::time::{age, ago};

/// The cells `ago` takes at most: `just now`, `11mo ago` (NEX-288). A
/// column of ages has this width, so a minute that adds a digit never
/// cuts it.
pub const AGO_W: usize = 8;

/// How long something took, cut, never rounded up: `40s`, `9m`,
/// `1h 5m` (NEX-262). An age's "now" is wrong for a duration.
pub fn duration(ms: i64) -> String {
    let s = ms.max(0) / 1_000;
    match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3_600 => format!("{}m", s / 60),
        s => format!("{}h {}m", s / 3_600, (s % 3_600) / 60),
    }
}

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
