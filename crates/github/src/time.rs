//! GitHub timestamps (`2026-09-24T10:00:00Z`) to Unix milliseconds (ADR 0004).
//! Strict: anything else is an error, never a guessed time.

/// Unix milliseconds as `YYYY-MM-DDTHH:MM:SSZ`, UTC; the fraction is cut.
pub fn format_ms(ms: i64) -> String {
    let (day, start) = ngt_core::landed::utc_day(ms);
    let s = (ms - start) / 1000;
    format!("{day}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// Parse `YYYY-MM-DDTHH:MM:SS[.fff]Z` as UTC.
pub fn parse_ms(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let s = text.get(r)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    // Optional fraction, then `Z`.
    let rest = &text[19..];
    let (frac, tail) = match rest.strip_prefix('.') {
        Some(f) => {
            let digits = f.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            (&f[..digits], &f[digits..])
        }
        None => ("", rest),
    };
    if tail != "Z" {
        return None;
    }
    let days_in_month = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        _ => return None,
    };
    if d < 1 || d > days_in_month || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let ms: i64 = frac
        .bytes()
        .chain(std::iter::repeat(b'0'))
        .take(3)
        .fold(0, |acc, c| acc * 10 + i64::from(c - b'0'));
    let secs = days_from_civil(y, mo, d) * 86_400 + h * 3_600 + mi * 60 + s;
    Some(secs * 1_000 + ms)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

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
