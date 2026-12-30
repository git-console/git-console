//! Build facts for `gic --version`: the commit and the target.
//!
//! The commit comes from git, only when this file is `crates/gic/build.rs`
//! of the checkout that git finds: a copy vendored into another repo, or
//! a source archive with no git, says `unknown`, never another repo's
//! commit. The script runs again when HEAD moves, so a build never names
//! an older commit. It does not see uncommitted changes.
//!
//! It also gives the Windows binary the main stack that macOS and Linux
//! give (`main_stack`).

use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    // Cargo sets TARGET for every build script.
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".into());
    println!("cargo::rustc-env=GIC_BUILD_TARGET={target}");
    println!(
        "cargo::rustc-env=GIC_BUILD_COMMIT={}",
        commit().unwrap_or_else(|| "unknown".into())
    );
    main_stack();
}

/// 8 MiB for the main thread on Windows, as on macOS and Linux. The
/// default there is 1 MiB, and the futures of the CLI's commands take 2
/// to 3 MiB in a debug build: every command ended with "overflowed its
/// stack" (Windows run of 2026-12-28). The linker writes the size into
/// the binary, so `cargo install` and the release have it too. The test
/// `every_command_fits_in_half_the_main_stack` keeps the reserve.
fn main_stack() {
    let of = |key| std::env::var(key).unwrap_or_default();
    if of("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    let flag = match of("CARGO_CFG_TARGET_ENV").as_str() {
        "msvc" => "/STACK:8388608",
        _ => "-Wl,--stack,8388608",
    };
    println!("cargo::rustc-link-arg-bins={flag}");
}

fn commit() -> Option<String> {
    // Our own checkout only: the path from its top to this crate.
    if git(&["rev-parse", "--show-prefix"])? != "crates/gic/" {
        return None;
    }
    let dir = git(&["rev-parse", "--absolute-git-dir"])?;
    // HEAD names the branch; its log changes on each commit, checkout,
    // reset and merge, also when the branch's ref is packed.
    for file in ["HEAD", "logs/HEAD"] {
        let path = Path::new(&dir).join(file);
        if path.exists() {
            println!("cargo::rerun-if-changed={}", path.display());
        }
    }
    let commit = git(&["rev-parse", "HEAD"])?;
    // SHA-1 or SHA-256 object names.
    let full = matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit());
    full.then_some(commit)
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8(out.stdout).ok()?.trim().to_owned())
}
