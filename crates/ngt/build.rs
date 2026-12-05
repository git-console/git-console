//! Build facts for `ngt --version`: the commit and the target.
//!
//! The commit comes from git, only when this file is `crates/ngt/build.rs`
//! of the checkout that git finds: a copy vendored into another repo, or
//! a source archive with no git, says `unknown`, never another repo's
//! commit. The script runs again when HEAD moves, so a build never names
//! an older commit. It does not see uncommitted changes.

use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    // Cargo sets TARGET for every build script.
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".into());
    println!("cargo::rustc-env=NGT_BUILD_TARGET={target}");
    println!(
        "cargo::rustc-env=NGT_BUILD_COMMIT={}",
        commit().unwrap_or_else(|| "unknown".into())
    );
}

fn commit() -> Option<String> {
    // Our own checkout only: the path from its top to this crate.
    if git(&["rev-parse", "--show-prefix"])? != "crates/ngt/" {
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
