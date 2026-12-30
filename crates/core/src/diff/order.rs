//! The order of a diff's files (NEX-258, round 2 mockup 5). The host's
//! order is by path, and path order is not neutral: a defect in the last
//! file of a review is found less often than in the first (doc 39 §11).
//! A reviewer can put the largest files first, or the tests last.
//!
//! Generated files (`generated::generated`) go last in both other orders:
//! a lock file is often the largest file and is seldom read.

use super::FileDiff;
use super::generated::generated;

/// How the diff orders its files. The default is the host's order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Order {
    /// As the host sends them: by path.
    #[default]
    Path,
    /// Most changed lines first; equal files by path.
    Largest,
    /// By path, with the test files after the others.
    TestsLast,
}

impl Order {
    /// The order `O` goes to next.
    pub fn next(self) -> Self {
        match self {
            Self::Path => Self::Largest,
            Self::Largest => Self::TestsLast,
            Self::TestsLast => Self::Path,
        }
    }

    /// The name the view choices file keeps (`prefs`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Largest => "largest",
            Self::TestsLast => "tests_last",
        }
    }

    /// The order of a kept name. A newer gic's name reads as path.
    pub fn parse(name: &str) -> Self {
        [Self::Largest, Self::TestsLast]
            .into_iter()
            .find(|o| o.name() == name)
            .unwrap_or_default()
    }

    /// The order's name as a view shows it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Largest => "largest first",
            Self::TestsLast => "tests last",
        }
    }
}

/// Put `files`, in the host's order, into `order`. The sort is stable: the
/// host's order breaks ties.
pub fn arrange(files: &mut [FileDiff], order: Order) {
    arrange_by(files, order, |f| f);
}

/// As `arrange`, for items that each hold a file (NEX-299: a file and
/// its rows).
pub fn arrange_by<T>(items: &mut [T], order: Order, file: impl Fn(&T) -> &FileDiff) {
    match order {
        Order::Path => {}
        Order::Largest => items.sort_by_key(|x| {
            let f = file(x);
            (
                generated(&f.path),
                std::cmp::Reverse(f.additions + f.deletions),
            )
        }),
        Order::TestsLast => items.sort_by_key(|x| {
            let f = file(x);
            (generated(&f.path), is_test(&f.path))
        }),
    }
}

/// Folders that hold tests and their data, in any part of the path.
const TEST_DIRS: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "__mocks__",
    "__snapshots__",
    // Ruby's; not `specs`, which more often holds documents.
    "spec",
    "testdata",
    "e2e",
    "fixtures",
];

/// Ends of file names before the extension, as each language's test tools
/// name test files: Go and Elixir `_test`, Ruby `_spec`, Jest and Vitest
/// `.test` and `.spec`, JUnit and NUnit `Test` and `Tests`.
const TEST_ENDS: &[&str] = &[
    "_test", "_tests", "_spec", ".test", ".spec", "Test", "Tests",
];

/// The path is a test file, or a file that only tests read, by the names
/// test tools use. A file named only `test.rs` or `Test.java` is not one:
/// it is often the code under test.
pub fn is_test(path: &str) -> bool {
    let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
    if dirs
        .split('/')
        .any(|d| TEST_DIRS.contains(&d.to_ascii_lowercase().as_str()))
    {
        return true;
    }
    // insta snapshots, and pytest's shared fixtures.
    if name.ends_with(".snap") || name == "conftest.py" {
        return true;
    }
    // `app.test.ts` ends in `.test` before its extension.
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    // Rust's `tests.rs` module and Django's `tests.py`.
    stem == "tests"
        || stem.starts_with("test_")
        || TEST_ENDS
            .iter()
            .any(|end| stem.len() > end.len() && stem.ends_with(end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::FileStatus;

    fn file(path: &str, lines: u64) -> FileDiff {
        FileDiff {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: lines,
            deletions: 0,
            patch: None,
            blob_oid: None,
        }
    }

    fn arranged(order: Order) -> Vec<String> {
        let mut files = vec![
            file("Cargo.lock", 900),
            file("src/a.rs", 3),
            file("src/a_test.go", 40),
            file("src/b.rs", 40),
            file("tests/render.rs", 12),
            file("web/app.ts", 3),
        ];
        arrange(&mut files, order);
        files.into_iter().map(|f| f.path).collect()
    }

    /// The host's order stays for path. Largest first breaks ties by the
    /// host's order; tests go after the other files by path. Generated
    /// files go last in both, though the lock file is the largest.
    #[test]
    fn each_order_arranges_the_files() {
        assert_eq!(
            arranged(Order::Path),
            [
                "Cargo.lock",
                "src/a.rs",
                "src/a_test.go",
                "src/b.rs",
                "tests/render.rs",
                "web/app.ts",
            ]
        );
        assert_eq!(
            arranged(Order::Largest),
            [
                "src/a_test.go",
                "src/b.rs",
                "tests/render.rs",
                "src/a.rs",
                "web/app.ts",
                "Cargo.lock",
            ]
        );
        assert_eq!(
            arranged(Order::TestsLast),
            [
                "src/a.rs",
                "src/b.rs",
                "web/app.ts",
                "src/a_test.go",
                "tests/render.rs",
                "Cargo.lock",
            ]
        );
        assert_eq!(Order::Path.next().next().next(), Order::Path);
        for o in [Order::Path, Order::Largest, Order::TestsLast] {
            assert_eq!(Order::parse(o.name()), o);
        }
        assert_eq!(Order::parse("risk"), Order::Path, "a newer name");
    }

    #[test]
    fn test_files_are_known_by_their_names() {
        for path in [
            "tests/cli.rs",
            "crates/tui/tests/render.rs",
            "pkg/server/handler_test.go",
            "spec/models/user_spec.rb",
            "src/__tests__/App.tsx",
            "src/app.test.ts",
            "src/app.spec.js",
            "src/test/java/org/FooTest.java",
            "Foo.Tests/BarTests.cs",
            "test_parse.py",
            "pkg/conftest.py",
            "lib/parser_test.exs",
            "src/snapshots/render__list.snap",
            "internal/testdata/big.json",
            "Src/Tests/a.cs",
            "crates/core/src/session/tests.rs",
            "shop/tests.py",
        ] {
            assert!(is_test(path), "{path}");
        }
        for path in [
            "src/test.rs",
            "src/Test.java",
            "src/latest.rs",
            "src/contest.ts",
            "src/attestation.go",
            "docs/testing.md",
            "src/protest_spec_helper.rs",
            "README.md",
            "docs/specs/keys.md",
        ] {
            assert!(!is_test(path), "{path}");
        }
    }
}
