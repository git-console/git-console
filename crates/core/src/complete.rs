//! Completion for the `:` command bar (NEX-42).
//!
//! Candidates for the word at the end of the line come from the grammar's
//! own clap metadata, so completion cannot offer a command that does not
//! parse. Ranking (`docs/research/engineering/17-command-bar-filter-ux.md`):
//! exact, prefix, alias, substring; ties by recent use, then grammar order.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::grammar::bar_command;

static BAR: LazyLock<clap::Command> = LazyLock::new(bar_command);

/// Commands the TUI bar knows that the shared grammar does not.
pub const TUI_ONLY: &[(&str, &str)] = &[("quit", "Leave the TUI")];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// What replaces the word, quoted if it has spaces.
    pub text: String,
    /// One line of help.
    pub help: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Completion {
    /// Byte offset of the word being completed.
    pub start: usize,
    /// The word as typed, without an opening quote.
    pub word: String,
    /// Best first.
    pub candidates: Vec<Candidate>,
}

/// What completion knows beyond the grammar.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub aliases: &'a BTreeMap<String, String>,
    /// Section titles, for `--section`.
    pub sections: &'a [String],
    /// Earlier lines, newest first.
    pub history: &'a [String],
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

/// Candidates for the word at the end of `line`.
pub fn complete(line: &str, ctx: Context<'_>) -> Completion {
    let (mut typed, open) = words(line);
    let (start, word) = if open {
        typed.pop().expect("an open word exists")
    } else {
        (line.len(), String::new())
    };

    let mut cmd: &clap::Command = &BAR;
    let mut at_root = true;
    let mut value_of: Option<&clap::Arg> = None;
    for (_, w) in &typed {
        if value_of.take().is_some() {
            continue;
        }
        if at_root && (ctx.aliases.contains_key(w) || TUI_ONLY.iter().any(|(n, _)| n == w)) {
            // An alias is a whole line of its own; so is `quit`.
            return Completion {
                start,
                word,
                candidates: Vec::new(),
            };
        }
        if let Some(sub) = cmd.find_subcommand(w) {
            cmd = sub;
        } else if let Some(long) = w.strip_prefix("--") {
            value_of = cmd
                .get_arguments()
                .find(|a| a.get_long() == Some(long))
                .filter(|a| a.get_action().takes_values());
        }
        at_root = false;
    }

    // (text, help, is_alias), in grammar order.
    let mut offered: Vec<(String, String, bool)> = Vec::new();
    let help_of = |s: Option<&clap::builder::StyledStr>| {
        s.map(|h| h.to_string().lines().next().unwrap_or_default().to_owned())
            .unwrap_or_default()
    };
    if let Some(arg) = value_of {
        if arg.get_id() == "section" {
            offered.extend(
                ctx.sections
                    .iter()
                    .map(|t| (quoted(t), "section".to_owned(), false)),
            );
        }
    } else {
        let flags = word.starts_with('-') || (word.is_empty() && !cmd.has_subcommands());
        if !word.starts_with('-') {
            offered.extend(
                cmd.get_subcommands()
                    .filter(|c| !c.is_hide_set())
                    .map(|c| (c.get_name().to_owned(), help_of(c.get_about()), false)),
            );
            if at_root {
                offered.extend(
                    TUI_ONLY
                        .iter()
                        .map(|(n, h)| ((*n).to_owned(), (*h).to_owned(), false)),
                );
                offered.extend(
                    ctx.aliases
                        .iter()
                        .map(|(n, line)| (n.clone(), format!("alias: {line}"), true)),
                );
            }
        }
        if flags {
            offered.extend(
                cmd.get_arguments()
                    .filter(|a| !a.is_hide_set())
                    .filter_map(|a| {
                        a.get_long()
                            .map(|l| (format!("--{l}"), help_of(a.get_help()), false))
                    }),
            );
        }
    }

    let needle = word.to_lowercase();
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
        .filter_map(|(order, (text, help, alias))| {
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
            Some((tier, recency(&text), order, Candidate { text, help }))
        })
        .collect();
    ranked.sort_by_key(|(tier, recent, order, _)| (*tier, *recent, *order));
    Completion {
        start,
        word,
        candidates: ranked.into_iter().map(|(.., c)| c).collect(),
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
                "pr", "doctor", "sync", "activity", "landed", "next", "ci", "search", "schema",
                "watch", "quit", "mine", "sh"
            ]
        );
        // Prefix, then alias prefix; substring last.
        assert_eq!(texts("s", &[]), ["sync", "search", "schema", "sh"]);
        assert_eq!(texts("sh", &[]), ["sh"], "exact");
        assert_eq!(
            texts("i", &[]),
            ["activity", "ci", "quit", "mine"],
            "substring"
        );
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
            texts("pr ", &["pr show o/r#1", "pr list"]),
            [
                "show",
                "list",
                "status",
                "threads",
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
            [
                "ci", "doctor", "sync", "activity", "search", "schema", "watch"
            ]
        );
        assert_eq!(
            texts("c", &["sync"]),
            [
                "ci", "sync", "doctor", "activity", "search", "schema", "watch"
            ]
        );
        // Recency never lifts a match over a better tier.
        assert_eq!(texts("s", &["sh"]), ["sync", "search", "schema", "sh"]);
    }

    #[test]
    fn flags_and_values() {
        assert_eq!(
            texts("pr list --", &[]),
            ["--needs-review", "--section", "--help"]
        );
        assert_eq!(
            texts("pr list ", &[]),
            ["--needs-review", "--section", "--help"]
        );
        assert_eq!(texts("pr list --section ", &[]), ["'My PRs'", "Involved"]);
        assert_eq!(texts("pr list --section 'my", &[]), ["'My PRs'"]);
        assert_eq!(texts("pr list --section inv", &[]), ["Involved"]);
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
            },
        );
        assert_eq!((c.start, c.word.as_str()), (18, "My"));
    }
}
