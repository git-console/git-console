"""Apply the env compatibility call-site edits to a renamed checkout (zzrename)."""
import sys
root = sys.argv[1]
def edit(path, old, new, count=1):
    p = f"{root}/{path}"
    t = open(p).read()
    n = t.count(old)
    assert n == count, f"{path}: {n} x {old!r}"
    open(p, "w").write(t.replace(old, new))
edit("crates/core/src/lib.rs", "pub mod doctor;\npub mod error;", "pub mod doctor;\npub mod env;\npub mod error;")
edit("crates/core/src/paths.rs", "Self::resolve(|key| std::env::var_os(key), cfg!(windows))", "Self::resolve(crate::env::var_os, cfg!(windows))")
m = "crates/zzrename/src/main.rs"
edit(m, 'let env_account = std::env::var("ZZRENAME_ACCOUNT").ok();', 'let env_account = env::var("ZZRENAME_ACCOUNT");')
edit(m, "config::read_only(loaded.config.safety.read_only, |k| std::env::var(k).ok())?", "config::read_only(loaded.config.safety.read_only, env::var)?")
edit(m, "config::kitty_keyboard(loaded.config.ui.kitty_keyboard, |k| std::env::var(k).ok())?", "config::kitty_keyboard(loaded.config.ui.kitty_keyboard, env::var)?")
edit(m, "zzrename_core::update::enabled(|k| std::env::var(k).ok())", "zzrename_core::update::enabled(env::var)")
edit(m, "env: |k: &str| std::env::var(k).ok(),", "env: env::var,", count=2)
edit(m, 'let filter: Targets = std::env::var("ZZRENAME_LOG")\n        .ok()\n', 'let filter: Targets = env::var("ZZRENAME_LOG")\n')
# One log line per old name, once logging runs.
edit(m, "    start_logging(&dirs)?;\n", "    start_logging(&dirs)?;\n    for old in env::old_names_used() {\n        tracing::warn!(\"{old} is an old name; it stops working in the next release\");\n    }\n")
# Read-only can only be turned on: either name turns it on.
c = "crates/core/src/config.rs"
edit(c, "    let on = match env(VAR).as_deref().map(str::trim) {\n", "    let on_by = |var: &str| -> Result<bool> {\n        Ok(match env(var).as_deref().map(str::trim) {\n")
edit(c, """        None | Some("") => false,
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => true,
            "0" | "false" | "off" | "no" => false,
            _ => {
                return Err(Error::Usage(format!(
                    "{VAR} must be 1 or 0 (or true, false, on, off, yes, no)"
                )));
            }
        },
    };
    Ok(config || on)""", """        None | Some("") => false,
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => true,
            "0" | "false" | "off" | "no" => false,
            _ => {
                return Err(Error::Usage(format!(
                    "{var} must be 1 or 0 (or true, false, on, off, yes, no)"
                )));
            }
        },
        })
    };
    // The old name too (NEX-7): `ZZRENAME_READ_ONLY=0` must not undo `NGT_READ_ONLY=1`.
    let old = crate::env::old_name(VAR).unwrap_or_default();
    Ok(config || on_by(VAR)? || on_by(&old)?)""")
