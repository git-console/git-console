//! The `frame` bench links with `-z norelro` on Linux (#410, report 51).
//!
//! lld gives a binary two RW segments: RELRO, then data. When RELRO ends
//! on a page boundary, the two lie end to end in memory and in the file,
//! and Valgrind's loader maps them as one. Valgrind 3.22, the speed job's,
//! then loads no symbols for a PIE (bug 492663, fixed in 3.24): no entry
//! point matches and every count is 0. A binary with one RW segment
//! cannot hit it. Only the bench: `gic` keeps RELRO.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo::rustc-link-arg-benches=-Wl,-z,norelro");
    }
}
