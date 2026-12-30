//! The names of the product, each in one place (NEX-7).
//!
//! The command is what a person types. The folders, the `GIC_*`
//! variables, the MCP server and the skill have the same name. The
//! package is what a person installs: the Homebrew formula, the release
//! archives and dist's installers. The two can differ, as `ripgrep` and
//! `rg` do.

/// The command, and the folder in the config, cache and state folders.
pub const COMMAND: &str = "gic";

/// The package, as dist and Homebrew name it.
pub const PACKAGE: &str = "git-console";

/// The product, in words.
pub const BRAND: &str = "Git Console";

/// The variable that dist's installers read for this package, such as
/// `GIT_CONSOLE_INSTALL_DIR`: the package in capitals, with `_` for `-`.
pub(crate) fn installer_var(what: &str) -> String {
    format!("{}_{what}", PACKAGE.to_uppercase().replace('-', "_"))
}
