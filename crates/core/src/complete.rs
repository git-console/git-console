//! Completion for the `:` command bar (NEX-42).
//!
//! Candidates for the word at the end of the line come from the grammar's
//! own clap metadata, so completion cannot offer a command that does not
//! parse. Ranking (`docs/research/engineering/17-command-bar-filter-ux.md`):
//! exact, prefix, alias, substring; ties by recent use, then grammar order.
//! The recent lines that start with the typed text follow, newest first
//! (NEX-153); on an empty line the newest lines come first. Commands that
//! run only in a shell are not offered (`grammar::SHELL_ONLY`).
//!
//! Values (NEX-159): a flag's clap values (`--type`), presets for
//! `--since`, and repos, logins and PRs from `Values`, which the session
//! reads from the cache and sends; a key never reads the cache. Flags
//! already given are not offered again, unless they repeat.
//!
//! Paths (NEX-352): `xray path <repo> <path>` completes the path from
//! the paths the cache holds for that repo ([`RepoPaths`]), one folder
//! at a time, as zsh and fish do: the children of the folder typed so
//! far, folders first. The caller reads them when
//! [`Completion::paths_of`] names a repo it does not hold.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::grammar::{bar_command, bar_writes};

static BAR: LazyLock<clap::Command> = LazyLock::new(bar_command);

/// Commands the TUI bar knows that the shared grammar does not.
pub const TUI_ONLY: &[(&str, &str)] = &[
    ("theme", "Pick the colours, or set a mode or theme"),
    (
        "scope",
        "Show only some repos in every view: a name, owner/name, an org, label:bug, -owner/name, off",
    ),
    ("quit", "Leave the TUI"),
];

/// Recent lines the popup offers at most, newest first.
pub const RECENT: usize = 5;

/// The help of a recent line in the popup.
pub const RECENT_HELP: &str = "recent";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// What replaces the word, quoted if it has spaces.
    pub text: String,
    /// One line of help.
    pub help: String,
    /// A recent line: it replaces the whole line, not the word.
    pub whole_line: bool,
    /// A tag the popup shows before the help, such as `write` (NEX-153).
    pub tag: Option<&'static str>,
    /// The name of the argument to type next, such as `<PR>` (NEX-153):
    /// shown, never put in the line.
    pub placeholder: bool,
    /// A folder (NEX-352): accepting it adds no space after it, so the
    /// next completion lists what it holds.
    pub goes_on: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Completion {
    /// Byte offset of the word being completed.
    pub start: usize,
    /// The word as typed, without an opening quote.
    pub word: String,
    /// Best first.
    pub candidates: Vec<Candidate>,
    /// The repo whose stored paths complete this word (NEX-352): the
    /// caller reads them and passes them in [`Context::paths`].
    pub paths_of: Option<String>,
}

/// What completion knows beyond the grammar.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub aliases: &'a BTreeMap<String, String>,
    /// Section titles, for `--section`.
    pub sections: &'a [String],
    /// Earlier lines, newest first.
    pub history: &'a [String],
    /// Repos, logins and PRs from the cache (NEX-159).
    pub values: &'a Values,
    /// The PR the view has chosen, as `owner/name#123`, with its title:
    /// the first value for `<PR>`.
    pub chosen: Option<(&'a str, &'a str)>,
    /// The config's named scopes, for `:scope` (NEX-321).
    pub scopes: &'a [crate::scope::Scope],
    /// The stored paths of one repo, for `xray path` (NEX-352).
    pub paths: Option<&'a RepoPaths>,
}

/// The paths the cache holds for one repo (NEX-352), from the file lists
/// of its PRs and commits, at most [`PATHS_KEPT`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoPaths {
    /// The repo as the line named it: the answer names its request.
    pub repo: String,
    /// Each path once, in byte order. Host text: a path with a character
    /// `text::clean` changes is left out, as the bar could not show it as
    /// it is.
    pub paths: Vec<String>,
    /// The repo has more paths than [`PATHS_KEPT`]: `paths` holds the
    /// ones in the most file lists, and the popup says it shows part.
    pub cut: bool,
    /// The cache read failed: `paths` is empty and says nothing
    /// (NEX-393). The log says why.
    pub failed: bool,
    /// The cache holds the repo (NEX-393). Not known: a name the cache
    /// does not hold, such as a typo, or no cache is open.
    pub known: bool,
}

/// The row that says a repo's paths are cut (NEX-352): shown after the
/// paths, never put in the line.
pub const PATHS_CUT: &str = "more paths";
/// Its help.
pub const PATHS_CUT_HELP: &str = "only the 20,000 paths in the most file lists";

/// The row while the paths are read (NEX-393), as lazygit says it is
/// loading.
pub const PATHS_READING: &str = "reading paths";
/// The row for a repo with no stored paths (NEX-393), and its help: the
/// path view reads the merged PRs on `r`. The bar has no `--sync`.
pub const PATHS_NONE: &str = "no stored paths";
pub const PATHS_NONE_HELP: &str = "type a path and Enter · r there reads the merged PRs";
/// The row after a failed read (NEX-393), and its help.
pub const PATHS_FAILED: &str = "paths not read";
pub const PATHS_FAILED_HELP: &str = "the cache read failed; the log says why";
/// The help of the row that counts the children of a folder past
/// [`PATH_CANDIDATES`] (NEX-393), as fish says "…and N more rows".
pub const PATHS_MORE_HELP: &str = "type to narrow";

/// Paths of one repo the cache reads for completion at most (NEX-352):
/// the ones in the most stored file lists first.
pub const PATHS_KEPT: usize = 20_000;

/// Path candidates the popup gets at most (NEX-352).
pub const PATH_CANDIDATES: usize = 200;

/// `xray path <repo> <word>` (NEX-352): the folders and files directly in
/// the folder `word` names up to its last `/`, whose name holds the rest:
/// by prefix, then by part; folders first in each; by name. One folder at
/// a time, as zsh and fish complete paths.
fn path_words(word: &str, stored: &RepoPaths) -> Vec<Candidate> {
    // NEX-393: a failed read and a repo with no stored paths say so.
    if stored.failed {
        return vec![note(PATHS_FAILED.to_owned(), PATHS_FAILED_HELP.to_owned())];
    }
    // A repo the cache does not hold, as zsh says "no matches for": a
    // typo shows.
    if !stored.known {
        return vec![note(
            format!("{} is not in the cache", stored.repo),
            String::new(),
        )];
    }
    if stored.paths.is_empty() {
        return vec![note(PATHS_NONE.to_owned(), PATHS_NONE_HELP.to_owned())];
    }
    let (paths, cut) = (&stored.paths, stored.cut);
    let folder = word.rfind('/').map_or("", |at| &word[..=at]);
    let needle = word[folder.len()..].to_lowercase();
    // `paths` is in byte order, so the paths in `folder` are one run, and
    // so are the paths in each folder in it.
    let from = paths.partition_point(|p| p.as_str() < folder);
    let mut found: Vec<(u8, bool, &str)> = Vec::new();
    let mut last_folder: Option<&str> = None;
    for path in paths[from..].iter().take_while(|p| p.starts_with(folder)) {
        let rest = &path[folder.len()..];
        let (name, is_file) = match rest.find('/') {
            Some(at) => (&rest[..at], false),
            None => (rest, true),
        };
        if name.is_empty() || (!is_file && last_folder == Some(name)) {
            continue;
        }
        if !is_file {
            last_folder = Some(name);
        }
        let low = name.to_lowercase();
        let tier = if low.starts_with(&needle) {
            0
        } else if low.contains(&needle) {
            1
        } else {
            continue;
        };
        found.push((tier, is_file, name));
    }
    found.sort_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
    let more = found.len().saturating_sub(PATH_CANDIDATES);
    let mut words: Vec<Candidate> = found
        .into_iter()
        .take(PATH_CANDIDATES)
        .map(|(_, is_file, name)| {
            let text = if is_file {
                format!("{folder}{name}")
            } else {
                format!("{folder}{name}/")
            };
            Candidate {
                text: quoted(&text),
                help: if is_file { "file" } else { "folder" }.to_owned(),
                whole_line: false,
                tag: None,
                placeholder: false,
                goes_on: !is_file,
            }
        })
        .collect();
    // NEX-393: a folder with more children than the popup gets counts
    // the rest.
    if more > 0 {
        words.push(note(format!("{more} more"), PATHS_MORE_HELP.to_owned()));
    }
    // A cut list can lack a folder or a file: say so, never put it in
    // the line (AGENTS.md: say what is not known).
    if cut {
        words.push(note(PATHS_CUT.to_owned(), PATHS_CUT_HELP.to_owned()));
    }
    words
}

/// A dim row that is shown and never put in the line.
fn note(text: String, help: String) -> Candidate {
    Candidate {
        text,
        help,
        whole_line: false,
        tag: None,
        placeholder: true,
        goes_on: false,
    }
}

/// Values the session read from the cache for completion (NEX-159),
/// with `cache::read::completion_values`'s limits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Values {
    /// `owner/name` of every repo the cache knows, by name.
    pub repos: Vec<String>,
    /// PR authors and event actors, the newest first.
    pub logins: Vec<String>,
    /// PRs as `owner/name#123` with their titles (host text): the ones
    /// opened last first, then the newest updated.
    pub prs: Vec<(String, String)>,
    /// Label names of stored PRs (host text), the ones on the newest
    /// updated PRs first: the `/` filter's `label:` (NEX-179).
    pub labels: Vec<String>,
}

/// `--since` presets with their help: `:activity` and `:landed` also
/// take `last` (NEX-380).
fn since_presets(command: &str) -> Vec<(&'static str, &'static str)> {
    let mut out = vec![
        ("30m", "30 minutes"),
        ("12h", "12 hours"),
        ("1d", "1 day"),
        ("7d", "7 days"),
        ("30d", "30 days"),
    ];
    if matches!(command, "activity" | "landed") {
        out.push(("last", "since you last looked"));
    }
    out
}

/// The words of `line` with their byte offsets. Quotes group words; an open
/// quote runs to the end. The flag says whether the line ends inside the
/// last word (no space after it).
fn words(line: &str) -> (Vec<(usize, String)>, bool) {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut quote: Option<char> = None;
    let mut current: Option<(usize, String)> = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.get_or_insert((i, String::new())).1.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                current.get_or_insert((i, String::new()));
            }
            (None, c) if c.is_whitespace() => out.extend(current.take()),
            (None, c) => current.get_or_insert((i, String::new())).1.push(c),
        }
    }
    let open = current.is_some();
    out.extend(current);
    (out, open)
}

/// Quote a value so the bar's parser (`shlex::split`) reads it back as
/// the same word, spaces and apostrophes included (NEX-52).
fn quoted(text: &str) -> String {
    // Only a NUL byte cannot be quoted; config text has none.
    shlex::try_quote(text).map_or_else(|_| text.to_owned(), |q| q.into_owned())
}

/// `:theme <word>` (founder, 2026-11-05): the modes, then the themes,
/// by prefix, then by substring.
fn theme_words(word: &str) -> Vec<Candidate> {
    use crate::config::{Background, ThemeWord};
    let needle = word.to_lowercase();
    let mut out: Vec<(u8, Candidate)> = ThemeWord::all()
        .filter_map(|w| {
            let tier = match w.name() {
                name if name.starts_with(&needle) => 0,
                name if name.contains(&needle) => 1,
                _ => return None,
            };
            let help = match w {
                ThemeWord::Mode(Background::Auto) => "mode: the terminal's background",
                ThemeWord::Mode(_) => "mode",
                ThemeWord::Theme(_) => "theme",
            };
            let c = Candidate {
                text: w.name().to_owned(),
                help: help.to_owned(),
                whole_line: false,
                tag: None,
                placeholder: false,
                goes_on: false,
            };
            Some((tier, c))
        })
        .collect();
    out.sort_by_key(|(tier, _)| *tier);
    out.into_iter().map(|(_, c)| c).collect()
}

/// `:scope <word>` (NEX-321): as the first word `off` and the named
/// scopes, by prefix then part; then, for any word, the repos, orgs,
/// people and labels of the cache ([`crate::scope::suggest`]).
fn scope_words(word: &str, first: bool, ctx: Context<'_>) -> Vec<Candidate> {
    let candidate = |text: &str, help: String| Candidate {
        text: text.to_owned(),
        help,
        whole_line: false,
        tag: None,
        placeholder: false,
        goes_on: false,
    };
    let mut out = Vec::new();
    if first {
        let needle = word.to_lowercase();
        let mut names: Vec<(u8, Candidate)> = ctx
            .scopes
            .iter()
            .filter_map(|s| Some((s.name()?, s)))
            .filter_map(|(name, s)| {
                let low = name.to_lowercase();
                let tier = if low.starts_with(&needle) {
                    0
                } else if low.contains(&needle) {
                    1
                } else {
                    return None;
                };
                Some((tier, candidate(name, s.describe())))
            })
            .collect();
        if crate::scope::OFF.starts_with(&needle) {
            names.push((0, candidate(crate::scope::OFF, "show all repos".to_owned())));
        }
        names.sort_by_key(|(tier, _)| *tier);
        out.extend(names.into_iter().map(|(_, c)| c));
    }
    out.extend(
        crate::scope::suggest(
            word,
            &ctx.values.repos,
            &ctx.values.logins,
            &ctx.values.labels,
        )
        .into_iter()
        .map(|s| candidate(&s.word, s.what)),
    );
    out
}

/// Candidates for the word at the end of `line`.
pub fn complete(line: &str, ctx: Context<'_>) -> Completion {
    if let Some(rest) = line.trim_start().strip_prefix("scope")
        && rest.starts_with(char::is_whitespace)
    {
        // A scope is read as `/` is, not as a shell line: a `'` is text
        // (`label:won't-fix`), and only `"` quotes.
        let at = crate::filter::last_word(rest).unwrap_or(rest.len());
        let (before, word) = rest.split_at(at);
        return Completion {
            candidates: scope_words(word, before.trim().is_empty(), ctx),
            start: line.len() - word.len(),
            word: word.to_owned(),
            paths_of: None,
        };
    }
    let (mut typed, open) = words(line);
    let (start, word) = if open {
        typed.pop().expect("an open word exists")
    } else {
        (line.len(), String::new())
    };

    let mut cmd: &clap::Command = &BAR;
    let mut at_root = true;
    let mut value_of: Option<&clap::Arg> = None;
    // The arguments typed after the command's name (NEX-153).
    let mut given = 0;
    // The flags typed after it (NEX-159).
    let mut used: Vec<&str> = Vec::new();
    // The first argument typed after it: the repo of `xray path`.
    let mut first: Option<&str> = None;
    for (_, w) in &typed {
        if value_of.take().is_some() {
            continue;
        }
        if at_root && w == "theme" && typed.len() == 1 {
            return Completion {
                candidates: theme_words(&word),
                start,
                word,
                paths_of: None,
            };
        }
        if at_root && (ctx.aliases.contains_key(w) || TUI_ONLY.iter().any(|(n, _)| n == w)) {
            // An alias is a whole line of its own; so is `quit`.
            return Completion {
                start,
                word,
                candidates: Vec::new(),
                paths_of: None,
            };
        }
        if let Some(sub) = cmd.find_subcommand(w) {
            cmd = sub;
            given = 0;
            used.clear();
            first = None;
        } else if let Some(long) = w.strip_prefix("--") {
            used.push(long);
            value_of = cmd
                .get_arguments()
                .find(|a| a.get_long() == Some(long))
                .filter(|a| a.get_action().takes_values());
        } else if !w.starts_with('-') {
            given += 1;
            first.get_or_insert(w);
        }
        at_root = false;
    }
    // Subcommands offered here are under `cmd`: "" at the root.
    let parent = if std::ptr::eq(cmd, &*BAR) {
        String::new()
    } else {
        cmd.get_name().to_owned()
    };
    // The argument to type next, named in the popup (NEX-153).
    let next_arg = (value_of.is_none() && word.is_empty())
        .then(|| cmd.get_positionals().nth(given))
        .flatten()
        .map(|a| {
            let name = a
                .get_value_names()
                .and_then(|v| v.first())
                .map_or_else(|| a.get_id().as_str().to_uppercase(), |v| v.to_string());
            Candidate {
                text: format!("<{name}>"),
                help: a
                    .get_help()
                    .map(|h| h.to_string().lines().next().unwrap_or_default().to_owned())
                    .unwrap_or_default(),
                whole_line: false,
                tag: None,
                placeholder: true,
                goes_on: false,
            }
        });

    // (text, help, is_alias, tag), in grammar order.
    let mut offered: Vec<(String, String, bool, Option<&'static str>)> = Vec::new();
    let help_of = |s: Option<&clap::builder::StyledStr>| {
        s.map(|h| h.to_string().lines().next().unwrap_or_default().to_owned())
            .unwrap_or_default()
    };
    let value = |text: &str, help: &str| (text.to_owned(), help.to_owned(), false, None);
    if let Some(arg) = value_of {
        match arg.get_id().as_str() {
            "section" => offered.extend(
                ctx.sections
                    .iter()
                    .map(|t| (quoted(t), "section".to_owned(), false, None)),
            ),
            "repo" => offered.extend(ctx.values.repos.iter().map(|r| value(r, "repo"))),
            "actor" => offered.extend(ctx.values.logins.iter().map(|l| value(l, "login"))),
            "since" => offered.extend(
                since_presets(cmd.get_name())
                    .into_iter()
                    .map(|(t, h)| value(t, h)),
            ),
            // clap's own values (`--type`, `--until`).
            _ => offered.extend(
                arg.get_possible_values()
                    .into_iter()
                    .filter(|v| !v.is_hide_set())
                    .map(|v| (v.get_name().to_owned(), help_of(v.get_help()), false, None)),
            ),
        }
    } else {
        let flags = word.starts_with('-') || (word.is_empty() && !cmd.has_subcommands());
        if !word.starts_with('-') {
            offered.extend(cmd.get_subcommands().filter(|c| !c.is_hide_set()).map(|c| {
                let tag = bar_writes(&parent, c.get_name()).then_some("write");
                (c.get_name().to_owned(), help_of(c.get_about()), false, tag)
            }));
            if at_root {
                offered.extend(
                    TUI_ONLY
                        .iter()
                        .map(|(n, h)| ((*n).to_owned(), (*h).to_owned(), false, None)),
                );
                offered.extend(
                    ctx.aliases
                        .iter()
                        .map(|(n, line)| (n.clone(), format!("alias: {line}"), true, None)),
                );
            }
        }
        if flags {
            offered.extend(
                cmd.get_arguments()
                    .filter(|a| !a.is_hide_set())
                    // A flag given once is not offered again, unless it
                    // repeats (`--type`).
                    .filter(|a| {
                        matches!(a.get_action(), clap::ArgAction::Append)
                            || a.get_long().is_none_or(|l| !used.contains(&l))
                    })
                    .filter_map(|a| {
                        a.get_long()
                            .map(|l| (format!("--{l}"), help_of(a.get_help()), false, None))
                    }),
            );
        }
    }

    let needle = word.to_lowercase();
    // Values of the argument typed now (NEX-159), in their own order: the
    // chosen PR first. Exact, prefix, then substring; never by history.
    let mut pinned: Vec<(u8, Candidate)> = Vec::new();
    if value_of.is_none() && !word.starts_with('-') {
        let arg = cmd
            .get_positionals()
            .nth(given)
            .map(|a| a.get_id().as_str());
        let rows: Vec<(String, String)> = match arg {
            Some("pr") => ctx
                .chosen
                .map(|(r, t)| (r.to_owned(), t.to_owned()))
                .into_iter()
                .chain(
                    ctx.values
                        .prs
                        .iter()
                        .filter(|(r, _)| ctx.chosen.is_none_or(|(c, _)| c != r))
                        .cloned(),
                )
                .collect(),
            Some("login") => ctx
                .values
                .logins
                .iter()
                .map(|l| (l.clone(), "login".to_owned()))
                .collect(),
            // `xray path <repo>` (NEX-352).
            Some("repo") => ctx
                .values
                .repos
                .iter()
                .map(|r| (r.clone(), "repo".to_owned()))
                .collect(),
            _ => Vec::new(),
        };
        for (text, help) in rows {
            let bare = text.to_lowercase();
            let tier = if bare == needle {
                0
            } else if bare.starts_with(&needle) {
                1
            } else if bare.contains(&needle) {
                3
            } else if arg == Some("pr") && help.to_lowercase().contains(&needle) {
                4
            } else {
                continue;
            };
            pinned.push((
                tier,
                Candidate {
                    text,
                    help,
                    whole_line: false,
                    tag: None,
                    placeholder: false,
                    goes_on: false,
                },
            ));
        }
        pinned.sort_by_key(|(tier, _)| *tier);
    }
    let recency = |text: &str| {
        let bare = text.trim_matches('\'');
        ctx.history
            .iter()
            .position(|line| words(line).0.iter().any(|(_, w)| w == bare))
            .unwrap_or(usize::MAX)
    };
    let mut ranked: Vec<(u8, usize, usize, Candidate)> = offered
        .into_iter()
        .enumerate()
        .filter_map(|(order, (text, help, alias, tag))| {
            let bare = text.trim_matches('\'').to_lowercase();
            let tier = if bare == needle {
                0
            } else if bare.starts_with(&needle) {
                if alias { 2 } else { 1 }
            } else if bare.contains(&needle) {
                3
            } else {
                return None;
            };
            Some((
                tier,
                recency(&text),
                order,
                Candidate {
                    tag,
                    text,
                    help,
                    whole_line: false,
                    placeholder: false,
                    goes_on: false,
                },
            ))
        })
        .collect();
    ranked.sort_by_key(|(tier, recent, order, _)| (*tier, *recent, *order));
    // The history walk by prefix, as rows (NEX-153): ↑ and ↓ move in the
    // popup, so older lines are reached here.
    let empty = line.trim().is_empty();
    let typed = if empty { "" } else { line };
    let mut recent: Vec<Candidate> = Vec::new();
    for l in ctx.history {
        if recent.len() == RECENT {
            break;
        }
        if l.starts_with(typed) && l != line && !recent.iter().any(|c| c.text == *l) {
            recent.push(Candidate {
                text: l.clone(),
                help: RECENT_HELP.to_owned(),
                whole_line: true,
                tag: None,
                placeholder: false,
                goes_on: false,
            });
        }
    }
    // `xray path <repo> <path>` (NEX-352): the repo's stored paths, as
    // the caller read them for this repo.
    let paths_of = (value_of.is_none()
        && !word.starts_with('-')
        && cmd.get_name() == "path"
        && cmd
            .get_positionals()
            .nth(given)
            .map(|a| a.get_id().as_str())
            == Some("path"))
    .then(|| first.map(str::to_owned))
    .flatten();
    let paths = match (ctx.paths, &paths_of) {
        (Some(p), Some(repo)) if p.repo == *repo => path_words(&word, p),
        // NEX-393: the caller asks for them; until they come, say so.
        (_, Some(_)) => vec![note(PATHS_READING.to_owned(), String::new())],
        (_, None) => Vec::new(),
    };
    let words = pinned
        .into_iter()
        .map(|(_, c)| c)
        .chain(paths)
        .chain(ranked.into_iter().map(|(.., c)| c));
    // An empty line lists the recent lines first (founder, NEX-153). A
    // typed word keeps its completion first, so the ghost text and Tab
    // complete the word; the history rows follow.
    // The argument to type next comes first: what to type now.
    let candidates = if empty {
        recent.into_iter().chain(next_arg).chain(words).collect()
    } else {
        next_arg.into_iter().chain(words).chain(recent).collect()
    };
    Completion {
        start,
        word,
        candidates,
        paths_of,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(line: &str, history: &[&str]) -> Vec<String> {
        let aliases = [
            ("mine".to_owned(), "pr list --section 'My PRs'".to_owned()),
            ("sh".to_owned(), "pr show".to_owned()),
        ]
        .into();
        let sections = ["My PRs".to_owned(), "Involved".to_owned()];
        let history: Vec<String> = history.iter().map(|s| (*s).to_owned()).collect();
        complete(
            line,
            Context {
                aliases: &aliases,
                sections: &sections,
                history: &history,
                values: &Values::default(),
                chosen: None,
                scopes: &[],
                paths: None,
            },
        )
        .candidates
        .into_iter()
        .map(|c| c.text)
        .collect()
    }

    #[test]
    fn root_offers_commands_then_aliases() {
        assert_eq!(
            texts("", &[]),
            [
                "pr", "doctor", "sync", "activity", "landed", "next", "shipped", "issues", "ci",
                "search", "xray", "theme", "scope", "quit", "mine", "sh"
            ]
        );
        // Prefix, then alias prefix; substring last.
        // NEX-440: `shipped` opens the Shipped tab.
        assert_eq!(
            texts("s", &[]),
            ["sync", "shipped", "search", "scope", "sh", "issues"]
        );
        assert_eq!(texts("sh", &[]), ["sh", "shipped"], "exact first");
        assert_eq!(
            texts("i", &[]),
            ["issues", "activity", "shipped", "ci", "quit", "mine"],
            "substring"
        );
    }

    /// Founder, 2026-11-05: `:theme ` offers the modes, then every
    /// theme by its config name; a word narrows them. Nothing after it.
    #[test]
    fn theme_offers_the_modes_and_the_themes() {
        assert_eq!(
            texts("theme ", &[]),
            [
                "auto",
                "dark",
                "light",
                "terminal",
                "primer",
                "kanagawa",
                "everforest",
                "catppuccin",
                "cendre",
                "cendre-medium",
                "cendre-soft"
            ]
        );
        assert_eq!(
            texts("theme cen", &[]),
            ["cendre", "cendre-medium", "cendre-soft"]
        );
        assert_eq!(texts("theme soft", &[]), ["cendre-soft"]);
        assert_eq!(texts("theme li", &[]), ["light"]);
        assert!(texts("theme dark ", &[]).is_empty());
    }

    #[test]
    fn recent_use_breaks_ties_within_a_tier() {
        assert_eq!(
            texts("pr ", &[]),
            [
                "list",
                "show",
                "status",
                "threads",
                "overlap",
                "approve",
                "request-changes",
                "comment",
                "reply",
                "resolve",
                "unresolve",
                "ready",
                "draft",
                "request-review",
                "merge",
                "close",
                "reopen"
            ]
        );
        assert_eq!(
            texts("pr ", &["pr show o/r#1", "pr list"])[..14],
            [
                "show",
                "list",
                "status",
                "threads",
                "overlap",
                "approve",
                "request-changes",
                "comment",
                "reply",
                "resolve",
                "unresolve",
                "ready",
                "draft",
                "request-review"
            ]
        );
        assert_eq!(
            texts("c", &[]),
            ["ci", "doctor", "sync", "activity", "search", "scope"]
        );
        assert_eq!(
            texts("c", &["activity"]),
            ["ci", "activity", "doctor", "sync", "search", "scope"]
        );
        // Recency never lifts a match over a better tier.
        // (The recent line itself follows, as a whole line.)
        // NEX-422: `issues` holds an `s` too, in a lower tier.
        assert_eq!(
            texts("s", &["sh"]),
            ["sync", "shipped", "search", "scope", "sh", "issues", "sh"]
        );
    }

    /// NEX-153: an empty line offers the newest lines first. A typed
    /// word keeps its completions first (the ghost text and Tab complete
    /// the word); then come the recent lines that start with the typed
    /// text, newest first, at most `RECENT`, each once, never the typed
    /// text itself.
    #[test]
    fn recent_lines_that_start_with_the_text_follow_the_word() {
        let history = [
            "pr show o/r#1",
            "next",
            "sync",
            "ci",
            "search x",
            "activity",
        ];
        let all = texts("", &history);
        assert_eq!(
            all[..RECENT + 1],
            ["pr show o/r#1", "next", "sync", "ci", "search x", "pr"]
        );
        let history = [
            "pr show o/r#2",
            "sync",
            "pr list",
            "pr show o/r#2",
            "pr s",
            "pr show o/r#1",
        ];
        assert_eq!(
            texts("pr s", &history),
            [
                "show",
                "status",
                "list",
                "threads",
                "request-changes",
                "resolve",
                "unresolve",
                "request-review",
                "close",
                "pr show o/r#2",
                "pr show o/r#1"
            ],
            "the word first; history each once, not the typed text"
        );
        assert_eq!(
            texts("pr ", &history)[17..],
            ["pr show o/r#2", "pr list", "pr s", "pr show o/r#1"]
        );
        assert_eq!(
            texts("pr show o/", &history),
            ["pr show o/r#2", "pr show o/r#1"],
            "no word completion: only the history"
        );
        let many: Vec<String> = (1..=9).map(|n| format!("pr show o/r#{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            texts("pr show ", &many),
            [&["<PR>", "--help"], &many[..RECENT]].concat(),
            "at most RECENT, newest first"
        );
        let c = complete(
            "pr s",
            Context {
                aliases: &BTreeMap::new(),
                sections: &[],
                history: &["pr show o/r#2".to_owned()],
                values: &Values::default(),
                chosen: None,
                scopes: &[],
                paths: None,
            },
        );
        assert!(!c.candidates[0].whole_line);
        assert!(c.candidates.last().is_some_and(|c| c.whole_line));
    }

    /// NEX-153: commands that run only in a shell, and the flags the bar
    /// refuses, are not offered; they still parse.
    #[test]
    fn shell_only_commands_and_flags_are_not_offered() {
        for name in crate::grammar::SHELL_ONLY {
            assert!(!texts("", &[]).iter().any(|t| t == name), "{name}");
            // `issue` is the start of `issues`, a view the bar offers.
            let offered = texts(name, &[]);
            assert!(
                offered
                    .iter()
                    .all(|t| t != name && !t.starts_with(&format!("{name} "))),
                "{name}: {offered:?}"
            );
        }
        assert_eq!(texts("issue", &[]), ["issues"]);
        assert_eq!(texts("pr approve o/r#1 --", &[]), ["--body", "--help"]);
        assert_eq!(texts("ci rerun o/r#1 --", &[]), ["--help"]);
    }

    /// NEX-153: write subcommands carry a `write` tag; the argument to
    /// type next is named, and accepting it puts nothing in the line.
    #[test]
    fn writes_are_tagged_and_the_next_argument_is_named() {
        let ctx = Context {
            aliases: &BTreeMap::new(),
            sections: &[],
            history: &[],
            values: &Values::default(),
            chosen: None,
            scopes: &[],
            paths: None,
        };
        let c = complete("pr ", ctx);
        let tag = |name: &str| {
            c.candidates
                .iter()
                .find(|k| k.text == name)
                .unwrap_or_else(|| panic!("{name}"))
                .tag
        };
        assert_eq!(tag("approve"), Some("write"));
        assert_eq!(tag("request-review"), Some("write"));
        assert_eq!(tag("show"), None);
        assert_eq!(tag("list"), None);
        assert!(c.candidates.iter().all(|k| !k.help.contains("A write")));
        assert_eq!(complete("ci ", ctx).candidates[0].text, "<PR>");
        let c = complete("pr approve ", ctx);
        assert_eq!(c.candidates[0].text, "<PR>");
        assert!(c.candidates[0].placeholder);
        assert!(
            c.candidates[0].help.contains("the selected PR"),
            "{}",
            c.candidates[0].help
        );
        let c = complete("pr reply o/r#1 ", ctx);
        assert_eq!(c.candidates[0].text, "<THREAD>");
        assert!(
            complete("pr approve o/r#1 ", ctx)
                .candidates
                .iter()
                .all(|k| !k.placeholder),
            "nothing left to name"
        );
        assert!(
            complete("pr approve o", ctx)
                .candidates
                .iter()
                .all(|k| !k.placeholder),
            "not while the word is typed"
        );
        assert!(complete("", ctx).candidates.iter().all(|k| k.tag.is_none()));
    }

    #[test]
    fn flags_and_values() {
        assert_eq!(
            texts("pr list --", &[]),
            ["--needs-review", "--mine", "--section", "--help"]
        );
        assert_eq!(
            texts("pr list ", &[]),
            ["--needs-review", "--mine", "--section", "--help"]
        );
        assert_eq!(texts("pr list --section ", &[]), ["'My PRs'", "Involved"]);
        assert_eq!(texts("pr list --section 'my", &[]), ["'My PRs'"]);
        assert_eq!(texts("pr list --section inv", &[]), ["Involved"]);
    }

    fn values() -> Values {
        Values {
            repos: vec!["cli/cli".into(), "org/api".into(), "org/web".into()],
            logins: vec!["lena".into(), "mkoenig".into()],
            prs: vec![
                ("org/api#12".into(), "Fix token refresh".into()),
                ("cli/cli#7".into(), "Add a flag".into()),
            ],
            labels: vec!["bug".into(), "good first issue".into()],
        }
    }

    /// `xray path <repo> <word>` with `paths` stored for `org/api`: the
    /// candidates as (text, help), and the repo the line asks paths of.
    fn path_rows(line: &str, paths: &[&str]) -> (Vec<(String, String)>, Option<String>) {
        let values = values();
        let paths = RepoPaths {
            repo: "org/api".into(),
            paths: paths.iter().map(|p| (*p).to_owned()).collect(),
            cut: false,
            failed: false,
            known: true,
        };
        let c = complete(
            line,
            Context {
                aliases: &BTreeMap::new(),
                sections: &[],
                history: &[],
                values: &values,
                chosen: None,
                scopes: &[],
                paths: Some(&paths),
            },
        );
        let rows = c
            .candidates
            .iter()
            .filter(|k| !k.placeholder && !k.text.starts_with('-'))
            .map(|k| (k.text.clone(), k.help.clone()))
            .collect();
        (rows, c.paths_of)
    }

    /// NEX-352: a repo whose paths were cut at [`PATHS_KEPT`] says so
    /// after its paths, as a row that never goes into the line; a whole
    /// list says nothing.
    #[test]
    fn a_cut_path_list_says_so() {
        let values = values();
        let rows = |cut: bool| {
            let paths = RepoPaths {
                repo: "org/api".into(),
                paths: vec!["src/a.rs".into(), "src/b.rs".into()],
                cut,
                failed: false,
                known: true,
            };
            complete(
                "xray path org/api src/",
                Context {
                    aliases: &BTreeMap::new(),
                    sections: &[],
                    history: &[],
                    values: &values,
                    chosen: None,
                    scopes: &[],
                    paths: Some(&paths),
                },
            )
            .candidates
            .into_iter()
            .filter(|k| !k.text.starts_with('-'))
            .map(|k| (k.text, k.placeholder))
            .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(true),
            [
                ("src/a.rs".to_owned(), false),
                ("src/b.rs".to_owned(), false),
                (PATHS_CUT.to_owned(), true),
            ]
        );
        assert_eq!(
            rows(false),
            [
                ("src/a.rs".to_owned(), false),
                ("src/b.rs".to_owned(), false)
            ]
        );
        assert!(PATHS_CUT_HELP.contains("20,000"));
        assert_eq!(PATHS_KEPT, 20_000);
    }

    /// The dim rows of `xray path org/api <word>` (not the `<PATH>`
    /// row), as (text, help), with `paths` as the caller holds them.
    fn path_notes(line: &str, paths: Option<&RepoPaths>) -> Vec<(String, String)> {
        let values = values();
        complete(
            line,
            Context {
                aliases: &BTreeMap::new(),
                sections: &[],
                history: &[],
                values: &values,
                chosen: None,
                scopes: &[],
                paths,
            },
        )
        .candidates
        .into_iter()
        .filter(|k| k.placeholder && !k.text.starts_with('<'))
        .map(|k| (k.text, k.help))
        .collect()
    }

    /// NEX-393: the popup says why it lists no paths: they are on their
    /// way, the repo has none stored, or the read failed. Never as a
    /// path, never in the line.
    #[test]
    fn the_path_popup_says_why_it_lists_none() {
        let stored = |paths: Vec<String>, failed: bool| RepoPaths {
            repo: "org/api".into(),
            paths,
            cut: false,
            failed,
            known: true,
        };
        let reading = [(PATHS_READING.to_owned(), String::new())];
        assert_eq!(path_notes("xray path org/api ", None), reading);
        // An answer for another repo is not this repo's.
        let other = RepoPaths {
            repo: "org/web".into(),
            ..stored(vec!["a.rs".into()], false)
        };
        assert_eq!(path_notes("xray path org/api ", Some(&other)), reading);
        assert_eq!(
            path_notes("xray path org/api src/", Some(&stored(Vec::new(), false))),
            [(PATHS_NONE.to_owned(), PATHS_NONE_HELP.to_owned())]
        );
        // The help names keys the bar and the path view take: the bar
        // has no `--sync` (review of #566).
        assert!(!PATHS_NONE_HELP.contains("--sync"));
        assert!(
            crate::grammar::parse_bar("xray path org/api src --sync").is_err(),
            "if the bar takes --sync, the help can name it"
        );
        // A repo the cache does not hold: a typo shows.
        let unknown = RepoPaths {
            repo: "org/apu".into(),
            ..Default::default()
        };
        assert_eq!(
            path_notes("xray path org/apu ", Some(&unknown)),
            [("org/apu is not in the cache".to_owned(), String::new())]
        );
        assert_eq!(
            path_notes("xray path org/api ", Some(&stored(Vec::new(), true))),
            [(PATHS_FAILED.to_owned(), PATHS_FAILED_HELP.to_owned())]
        );
        // Stored paths that the word does not match: no row says why.
        assert!(
            path_notes(
                "xray path org/api zz",
                Some(&stored(vec!["a.rs".into()], false))
            )
            .is_empty()
        );
        // Not at the path: no paths, no row.
        assert!(path_notes("xray path ", None).is_empty());
    }

    /// NEX-393: a folder with more children than the popup gets counts
    /// the rest in a dim row, as fish says "…and N more rows".
    #[test]
    fn a_folder_past_the_popup_counts_the_rest() {
        let mut paths: Vec<String> = (0..PATH_CANDIDATES + 34)
            .map(|i| format!("src/f{i:04}.rs"))
            .collect();
        paths.push("README.md".into());
        paths.sort_unstable();
        let stored = RepoPaths {
            repo: "org/api".into(),
            paths,
            cut: false,
            failed: false,
            known: true,
        };
        assert_eq!(
            path_notes("xray path org/api src/", Some(&stored)),
            [("34 more".to_owned(), PATHS_MORE_HELP.to_owned())]
        );
        // Fewer than the popup gets: no row.
        assert!(path_notes("xray path org/api ", Some(&stored)).is_empty());
        assert!(path_notes("xray path org/api src/f00", Some(&stored)).is_empty());
    }

    /// NEX-352: `:xray path <repo> ` completes the path from the repo's
    /// stored paths, one folder at a time (zsh, fish): the folder's
    /// folders first, then its files, narrowed by the word after the
    /// last `/`, by prefix, then by part. A folder ends in `/` and takes
    /// no space, so the next completion lists what it holds. A name with
    /// a space is quoted for the bar's parser.
    #[test]
    fn xray_path_completes_one_folder_at_a_time() {
        let stored = [
            "Cargo.toml",
            "README.md",
            "crates/core/src/lib.rs",
            "crates/core/src/complete.rs",
            "crates/core-macros/lib.rs",
            "crates/tui/src/app.rs",
            "docs/a b/c.md",
            "docs/keys.md",
        ];
        let mut sorted = stored;
        sorted.sort_unstable();
        let rows = |line: &str| path_rows(line, &sorted).0;
        let texts =
            |line: &str| -> Vec<String> { rows(line).into_iter().map(|(t, _)| t).collect() };
        assert_eq!(
            rows("xray path org/api "),
            [
                ("crates/".to_owned(), "folder".to_owned()),
                ("docs/".to_owned(), "folder".to_owned()),
                ("Cargo.toml".to_owned(), "file".to_owned()),
                ("README.md".to_owned(), "file".to_owned()),
            ]
        );
        assert_eq!(
            path_rows("xray path org/api ", &sorted).1.as_deref(),
            Some("org/api")
        );
        assert_eq!(
            texts("xray path org/api crates/"),
            ["crates/core/", "crates/core-macros/", "crates/tui/"]
        );
        assert_eq!(
            texts("xray path org/api crates/co"),
            ["crates/core/", "crates/core-macros/"]
        );
        assert_eq!(
            texts("xray path org/api crates/core/src/"),
            ["crates/core/src/complete.rs", "crates/core/src/lib.rs"]
        );
        // By part after prefix, folders first in each; any case.
        assert_eq!(
            texts("xray path org/api r"),
            ["README.md", "crates/", "Cargo.toml"]
        );
        assert_eq!(
            texts("xray path org/api docs/"),
            ["'docs/a b/'", "docs/keys.md"]
        );
        assert_eq!(texts("xray path org/api 'docs/a b/"), ["'docs/a b/c.md'"]);
        assert!(texts("xray path org/api nothing").is_empty());
        let folder = complete(
            "xray path org/api c",
            Context {
                aliases: &BTreeMap::new(),
                sections: &[],
                history: &[],
                values: &Values::default(),
                chosen: None,
                scopes: &[],
                paths: Some(&RepoPaths {
                    repo: "org/api".into(),
                    paths: vec!["crates/a.rs".into(), "c.rs".into()],
                    cut: false,
                    failed: false,
                    known: true,
                }),
            },
        );
        let goes_on: Vec<(&str, bool)> = folder
            .candidates
            .iter()
            .map(|k| (k.text.as_str(), k.goes_on))
            .collect();
        assert_eq!(goes_on, [("crates/", true), ("c.rs", false)]);
        // Paths of another repo are never offered; the line asks again.
        let (other, asks) = path_rows("xray path org/web ", &sorted);
        assert!(other.is_empty());
        assert_eq!(asks.as_deref(), Some("org/web"));
        // Only the path argument asks: not the repo, a flag or its value.
        assert_eq!(path_rows("xray path org/api src --since ", &sorted).1, None);
        assert_eq!(path_rows("xray path org/api src ", &sorted).1, None);
        assert_eq!(path_rows("xray path ", &sorted).1, None);
        assert_eq!(path_rows("xray pr ", &sorted).1, None);
        // The repo argument completes from the cache's repos.
        assert_eq!(
            path_rows("xray path org", &sorted).0,
            [
                ("org/api".to_owned(), "repo".to_owned()),
                ("org/web".to_owned(), "repo".to_owned())
            ]
        );
    }

    /// NEX-352: a folder with more children than the popup gets offers
    /// `PATH_CANDIDATES`, folders first.
    #[test]
    fn path_candidates_are_bounded() {
        let mut stored: Vec<String> = (0..300).map(|n| format!("f{n:03}.rs")).collect();
        stored.extend((0..5).map(|n| format!("z{n}/a.rs")));
        stored.sort_unstable();
        let stored: Vec<&str> = stored.iter().map(String::as_str).collect();
        let (rows, _) = path_rows("xray path org/api ", &stored);
        assert_eq!(rows.len(), PATH_CANDIDATES);
        assert_eq!(rows[0].0, "z0/");
        assert_eq!(rows[5].0, "f000.rs");
    }

    /// `:scope` (NEX-321): `off` and the names first, then repos and
    /// orgs, for every word.
    #[test]
    fn scope_completes_names_then_repos_and_orgs() {
        let values = values();
        let scopes = [crate::scope::Scope::parse(Some("work".into()), "org -org/web").unwrap()];
        let of = |line: &str| -> Vec<(String, String)> {
            complete(
                line,
                Context {
                    aliases: &BTreeMap::new(),
                    sections: &[],
                    history: &[],
                    values: &values,
                    chosen: None,
                    scopes: &scopes,
                    paths: None,
                },
            )
            .candidates
            .into_iter()
            .map(|c| (c.text, c.help))
            .collect()
        };
        let texts = |line: &str| of(line).into_iter().map(|(t, _)| t).collect::<Vec<_>>();
        assert_eq!(
            of("scope "),
            [
                ("work".to_owned(), "only org/* · hide org/web".to_owned()),
                ("off".to_owned(), "show all repos".to_owned()),
            ]
        );
        assert_eq!(
            texts("scope o"),
            ["off", "work", "org/*", "org/api", "org/web"]
        );
        assert_eq!(texts("scope org/api -w"), ["-org/web"]);
        assert_eq!(texts("scope cli"), ["cli/*", "cli/cli"]);
        // Labels (NEX-320), quoted, and read as `/` reads them: a `'` is
        // text, so the word after one completes too.
        assert_eq!(texts("scope -label:fi"), ["-label:\"good first issue\""]);
        assert_eq!(
            texts("scope label:\"good f"),
            ["label:\"good first issue\""]
        );
        assert_eq!(texts("scope label:won't-fix org/api -w"), ["-org/web"]);
        let mut values = values.clone();
        values.labels.push("won't-fix".into());
        let line = " scope org label:won'";
        let ctx = Context {
            aliases: &BTreeMap::new(),
            sections: &[],
            history: &[],
            values: &values,
            chosen: None,
            scopes: &scopes,
            paths: None,
        };
        let found = complete(line, ctx);
        assert_eq!(found.candidates[0].text, "label:won't-fix");
        assert_eq!(&line[found.start..], "label:won'");
    }

    /// Completions with values and a chosen PR, as `(text, help)`.
    fn with_values(line: &str, chosen: Option<(&str, &str)>) -> Vec<(String, String)> {
        let values = values();
        complete(
            line,
            Context {
                aliases: &BTreeMap::new(),
                sections: &[],
                history: &[],
                values: &values,
                chosen,
                scopes: &[],
                paths: None,
            },
        )
        .candidates
        .into_iter()
        .map(|c| (c.text, c.help))
        .collect()
    }

    fn texts_of(rows: Vec<(String, String)>) -> Vec<String> {
        rows.into_iter().map(|(t, _)| t).collect()
    }

    /// NEX-159: clap's values at once; `--since` presets, `last` only
    /// where it works.
    #[test]
    fn enum_values_and_since_presets() {
        assert_eq!(
            texts("activity --type ", &[]),
            ["push", "force-push", "merge", "branch"]
        );
        assert_eq!(texts("activity --type f", &[]), ["force-push"]);
        assert_eq!(
            texts("watch pr o/r#1 --until ", &[]),
            ["checks", "failure", "ready", "merged", "review"]
        );
        assert_eq!(
            texts("activity --since ", &[]),
            ["30m", "12h", "1d", "7d", "30d", "last"]
        );
        assert_eq!(
            texts("landed --since ", &[]),
            ["30m", "12h", "1d", "7d", "30d", "last"]
        );
        let rows = with_values("activity --since l", None);
        assert_eq!(rows, [("last".into(), "since you last looked".into())]);
    }

    /// NEX-159: repos and logins from the session's values.
    #[test]
    fn repos_and_logins_come_from_the_values() {
        assert_eq!(
            texts_of(with_values("activity --repo ", None)),
            ["cli/cli", "org/api", "org/web"]
        );
        assert_eq!(
            texts_of(with_values("landed --repo api", None)),
            ["org/api"]
        );
        assert_eq!(
            texts_of(with_values("sync --full --repo org/", None)),
            ["org/api", "org/web"]
        );
        assert_eq!(
            texts_of(with_values("activity --actor ", None)),
            ["lena", "mkoenig"]
        );
        assert_eq!(
            texts_of(with_values("pr request-review o/r#1 ", None)),
            ["<LOGIN>", "lena", "mkoenig", "--help"]
        );
        assert!(texts("activity --repo ", &[]).is_empty(), "no values yet");
    }

    /// NEX-159: `<PR>` is named, then the chosen PR, then the others,
    /// each with its title; the chosen PR is not offered twice.
    #[test]
    fn pr_refs_come_chosen_first_with_their_titles() {
        let chosen = Some(("cli/cli#7", "Add a flag"));
        let rows = with_values("pr show ", chosen);
        assert_eq!(rows[0].0, "<PR>");
        assert_eq!(
            rows[1..3],
            [
                ("cli/cli#7".into(), "Add a flag".into()),
                ("org/api#12".into(), "Fix token refresh".into()),
            ]
        );
        assert_eq!(
            texts_of(with_values("pr show ", chosen)).len(),
            4,
            "+ --help"
        );
        assert_eq!(
            texts_of(with_values("ci org", None)),
            ["org/api#12"],
            "a typed word: only matches"
        );
        assert_eq!(texts_of(with_values("pr approve 12", None)), ["org/api#12"]);
        assert!(
            texts_of(with_values("pr approve o/r#1 ", chosen))
                .iter()
                .all(|t| !t.contains('#')),
            "no PR after the PR"
        );
    }

    #[test]
    fn pr_titles_find_refs_in_every_pr_argument() {
        for line in [
            "xray pr refresh",
            "pr show TOKEN",
            "ci token",
            "pr approve refresh",
        ] {
            let rows = with_values(line, None);
            assert_eq!(
                rows,
                [("org/api#12".into(), "Fix token refresh".into())],
                "{line}"
            );
        }
        assert_eq!(
            texts_of(with_values("xray pr \"token refresh", None)),
            ["org/api#12"]
        );
        assert_eq!(
            texts_of(with_values(
                "xray pr flag",
                Some(("cli/cli#7", "Add a flag"))
            )),
            ["cli/cli#7"]
        );
        assert!(with_values("pr request-review org/api#12 refresh", None).is_empty());
    }

    /// NEX-159: a flag given once is not offered again; one that repeats
    /// is.
    #[test]
    fn used_flags_are_dropped() {
        assert_eq!(
            texts("activity --repo o/r ", &[]),
            ["--actor", "--type", "--since", "--help"]
        );
        assert_eq!(
            texts("activity --type push --", &[]),
            ["--repo", "--actor", "--type", "--since", "--help"]
        );
        assert_eq!(
            texts("pr list --section Involved --", &[]),
            ["--needs-review", "--mine", "--help"]
        );
    }

    /// NEX-52: a completed title reads back as itself, apostrophes and all.
    #[test]
    fn titles_are_quoted_for_the_bar_parser() {
        for title in ["Lena's PRs", "Lena's", "My PRs", "say \"hi\"", "plain"] {
            let q = quoted(title);
            assert_eq!(shlex::split(&q), Some(vec![title.to_owned()]), "{q}");
        }
        assert_eq!(quoted("plain"), "plain");
    }

    #[test]
    fn nothing_after_an_alias_or_quit() {
        assert!(texts("mine ", &[]).is_empty());
        assert!(texts("quit ", &[]).is_empty());
        assert!(texts("zzz", &[]).is_empty());
    }

    #[test]
    fn the_word_starts_where_it_was_typed() {
        let c = complete(
            "pr list --section 'My",
            Context {
                aliases: &BTreeMap::new(),
                sections: &[],
                history: &[],
                values: &Values::default(),
                chosen: None,
                scopes: &[],
                paths: None,
            },
        );
        assert_eq!((c.start, c.word.as_str()), (18, "My"));
    }
}
