//! Environment variables. The rename to zzrename (NEX-7) keeps the old
//! `NGT_*` names for one release: `var("ZZRENAME_X")` reads `ZZRENAME_X`,
//! then `NGT_X`. Remove the fallback one release after the rename.

use std::ffi::OsString;
use std::sync::Mutex;

const PREFIX: &str = "ZZRENAME_";
const OLD_PREFIX: &str = "NGT_";

/// The old names this process read, in the order it read them.
static OLD_USED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The old name of `key`: `NGT_X` for `ZZRENAME_X`; none for other keys.
pub fn old_name(key: &str) -> Option<String> {
    key.strip_prefix(PREFIX)
        .map(|rest| format!("{OLD_PREFIX}{rest}"))
}

/// `std::env::var(key).ok()`, or the value of its old name.
pub fn var(key: &str) -> Option<String> {
    std::env::var(key).ok().or_else(|| {
        let old = old_name(key)?;
        let value = std::env::var(&old).ok()?;
        note(old);
        Some(value)
    })
}

/// `std::env::var_os(key)`, or the value of its old name.
pub fn var_os(key: &str) -> Option<OsString> {
    std::env::var_os(key).or_else(|| {
        let old = old_name(key)?;
        let value = std::env::var_os(&old)?;
        note(old);
        Some(value)
    })
}

fn note(old: String) {
    let mut used = OLD_USED.lock().unwrap_or_else(|e| e.into_inner());
    if !used.contains(&old) {
        used.push(old);
    }
}

/// The old names read so far. The binary logs one line for each after
/// logging starts: most are read before it can log.
pub fn old_names_used() -> Vec<String> {
    OLD_USED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_own_names_have_an_old_name() {
        assert_eq!(old_name("ZZRENAME_LOG").as_deref(), Some("NGT_LOG"));
        assert_eq!(old_name("NGT_LOG"), None);
        assert_eq!(old_name("HOME"), None);
    }
}
