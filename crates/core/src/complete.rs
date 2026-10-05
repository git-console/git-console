//! Completion for the `:` command bar (NEX-42).
//!
//! Candidates for the word at the end of the line come from the grammar's
//! own clap metadata, so completion cannot offer a command that does not
//! parse. Ranking (`docs/research/engineering/17-command-bar-filter-ux.md`):
//! exact, prefix, alias, substring; ties by recent use, then grammar order.
//! The recent lines that start with the typed text follow, newest first
//! (NEX-153); on an empty line the newest lines come first. Commands that
//! run only in a shell are not offered (`grammar::SHELL_ONLY`).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::grammar::{bar_command, bar_writes};

static BAR: LazyLock<clap::Command> = LazyLock::new(bar_command);

/// Commands the TUI bar knows that the shared grammar does not.
pub const TUI_ONLY: &[(&str, &str)] = &[("quit", "Leave the TUI")];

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
    // The arguments typed after the command's name (NEX-153).
    let mut given = 0;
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
            given = 0;
        } else if let Some(long) = w.strip_prefix("--") {
            value_of = cmd
                .get_arguments()
                .find(|a| a.get_long() == Some(long))
                .filter(|a| a.get_action().takes_values());
        } else if !w.starts_with('-') {
            given += 1;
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
            }
        });

    // (text, help, is_alias, tag), in grammar order.
    let mut offered: Vec<(String, String, bool, Option<&'static str>)> = Vec::new();
    let help_of = |s: Option<&clap::builder::StyledStr>| {
        s.map(|h| h.to_string().lines().next().unwrap_or_default().to_owned())
            .unwrap_or_default()
    };
    if let Some(arg) = value_of {
        if arg.get_id() == "section" {
            offered.extend(
                ctx.sections
                    .iter()
                    .map(|t| (quoted(t), "section".to_owned(), false, None)),
            );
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
                    .filter_map(|a| {
                        a.get_long()
                            .map(|l| (format!("--{l}"), help_of(a.get_help()), false, None))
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
            });
        }
    }
    let words = ranked.into_iter().map(|(.., c)| c);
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
                "pr", "doctor", "sync", "activity", "landed", "next", "ci", "search", "quit",
                "mine", "sh"
            ]
        );
        // Prefix, then alias prefix; substring last.
        assert_eq!(texts("s", &[]), ["sync", "search", "sh"]);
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
            texts("pr ", &["pr show o/r#1", "pr list"])[..13],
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
            ["ci", "doctor", "sync", "activity", "search"]
        );
        assert_eq!(
            texts("c", &["activity"]),
            ["ci", "activity", "doctor", "sync", "search"]
        );
        // Recency never lifts a match over a better tier.
        // (The recent line itself follows, as a whole line.)
        assert_eq!(texts("s", &["sh"]), ["sync", "search", "sh", "sh"]);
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
                "pr show o/r#2",
                "pr show o/r#1"
            ],
            "the word first; history each once, not the typed text"
        );
        assert_eq!(
            texts("pr ", &history)[13..],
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
            assert!(texts(name, &[]).is_empty(), "{name}");
        }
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
