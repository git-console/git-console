//! Files a tool writes, not a person (NEX-156). The diff folds them by
//! default, as GitHub and Reviewable do, and never drops them.
//!
//! The names come from GitHub Linguist's `lib/linguist/generated.rb`
//! (commit 7678534, 2026-07-27): only its rules that look at the path.
//! Linguist also reads the file (`// Code generated`, minified lines,
//! protobuf headers); gic has only the path, so those rules are left out,
//! except for the name conventions marked "gic" below. A repo's own
//! `linguist-generated` marks in `.gitattributes` are not read.

/// Whole file names (the last part of the path).
const NAMES: &[&str] = &[
    // Linguist.
    "Cargo.lock",
    "Cargo.toml.orig",
    "composer.lock",
    "deno.lock",
    "flake.lock",
    "MODULE.bazel.lock",
    "Gopkg.lock",
    "glide.lock",
    "Package.resolved",
    "poetry.lock",
    "pdm.lock",
    "uv.lock",
    "pixi.lock",
    "Pipfile.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
    ".terraform.lock.hcl",
    ".secrets.baseline",
    "mise.lock",
    "gradlew",
    "gradlew.bat",
    "mvnw",
    "mvnw.cmd",
    // gic: lock files Linguist does not list, written by their tools.
    "yarn.lock",
    "Gemfile.lock",
    "go.sum",
    "go.work.sum",
];

/// Ends of file names.
const ENDS: &[&str] = &[
    // Linguist: Xcode files, source maps, Zephir output.
    ".nib",
    ".xcworkspacedata",
    ".xcuserstate",
    ".js.map",
    ".css.map",
    ".zep.c",
    ".zep.h",
    ".zep.php",
    // gic: minified files (Linguist's `vendor.yml`) and protobuf output
    // by its usual names (Linguist reads the header instead).
    ".min.js",
    ".min.css",
    "-min.js",
    "-min.css",
    ".pb.go",
    "_pb2.py",
];

/// Folders whose files are all generated (Linguist).
const FOLDERS: &[&str] = &["node_modules", ".idea", "Pods", "Godeps"];

/// Whether `path` names a generated file.
pub fn generated(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    NAMES.contains(&name)
        || ENDS.iter().any(|e| name.len() > e.len() && name.ends_with(e))
        // Yarn Plug'n'Play files: `.pnp.cjs`, `.pnp.loader.mjs`.
        || name.starts_with(".pnp.")
        // `esy.lock`, `x.esy.lock`; `mise.local.lock`.
        || name == "esy.lock"
        || name.ends_with(".esy.lock")
        || (name.starts_with("mise.") && name.ends_with(".lock"))
        || path.contains("Carthage/Build/")
        || path.split('/').rev().skip(1).any(|f| FOLDERS.contains(&f))
}

#[cfg(test)]
mod tests {
    use super::generated;

    #[test]
    fn lock_files_and_generated_names_are_generated() {
        for path in [
            "Cargo.lock",
            "crates/x/Cargo.lock",
            "web/package-lock.json",
            "pnpm-lock.yaml",
            "yarn.lock",
            "go.sum",
            "bun.lockb",
            "uv.lock",
            "app/assets/app.min.js",
            "api/v1/service.pb.go",
            "proto/msg_pb2.py",
            "web/node_modules/react/index.js",
            "ios/Pods/Alamofire/Source/AF.swift",
            ".pnp.cjs",
            "gradlew",
            "Carthage/Build/iOS/X.framework/X",
            "x.esy.lock",
        ] {
            assert!(generated(path), "{path}");
        }
        for path in [
            "src/lock.rs",
            "Cargo.toml",
            "package.json",
            "docs/yarn.lock.md",
            "min.js",
            "src/pods/view.rs",
            "go.mod",
            "README.md",
        ] {
            assert!(!generated(path), "{path}");
        }
    }
}
