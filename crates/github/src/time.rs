//! GitHub timestamps (`2026-09-24T10:00:00Z`) to Unix milliseconds (ADR 0004).
//! Strict: anything else is an error, never a guessed time.

/// Unix milliseconds as `YYYY-MM-DDTHH:MM:SSZ`, UTC; the fraction is cut.
pub fn format_ms(ms: i64) -> String {
    let (day, start) = ngt_core::landed::utc_day(ms);
    let s = (ms - start) / 1000;
    format!("{day}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

pub use ngt_core::time::parse_ms;

#[cfg(test)]
mod tests {
    use super::parse_ms;

    #[test]
    fn known_instants() {
        assert_eq!(parse_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_ms("2000-02-29T00:00:00Z"), Some(951_782_400_000));
        assert_eq!(parse_ms("2026-09-24T00:00:00Z"), Some(1_790_208_000_000));
        assert_eq!(parse_ms("2026-09-24T10:11:12Z"), Some(1_790_244_672_000));
        assert_eq!(parse_ms("2026-09-24T10:11:12.5Z"), Some(1_790_244_672_500));
        assert_eq!(
            parse_ms("2026-09-24T10:11:12.123456Z"),
            Some(1_790_244_672_123)
        );
    }

    #[test]
    fn rejects_anything_else() {
        for bad in [
            "",
            "2026-09-24",
            "2026-09-24T10:11:12",
            "2026-09-24T10:11:12+02:00",
            "2026-09-24 10:11:12Z",
            "2026-02-30T00:00:00Z",
            "2025-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-09-24T24:00:00Z",
            "2026-09-24T10:11:12.Z",
            "2026-09-24T10:11:12ZZ",
            "+026-09-24T10:11:12Z",
        ] {
            assert_eq!(parse_ms(bad), None, "{bad}");
        }
    }
}
