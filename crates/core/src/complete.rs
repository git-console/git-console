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

use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::grammar::{bar_command, bar_writes};

static BAR: LazyLock<clap::Command> = LazyLock::new(bar_command);

/// Commands the TUI bar knows that the shared grammar does not.
pub const TUI_ONLY: &[(&str, &str)] = &[
    ("theme", "Pick the colours, or set a mode or theme"),
    (
        "scope",
        "Show only some repos in every view: a name, owner/name, an org, -owner/name, off",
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
    /// Repos, logins and PRs from the cache (NEX-159).
    pub values: &'a Values,
    /// The PR the view has chosen, as `owner/name#123`, with its title:
    /// the first value for `<PR>`.
    pub chosen: Option<(&'a str, &'a str)>,
    /// The config's named scopes, for `:scope` (NEX-321).
    pub scopes: &'a [crate::scope::Scope],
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
        out.push(("last", "since I last looked"));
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
            };
            Some((tier, c))
        })
        .collect();
    out.sort_by_key(|(tier, _)| *tier);
    out.into_iter().map(|(_, c)| c).collect()
}

/// `:scope <word>` (NEX-321): as the first word `off` and the named
/// scopes, by prefix then part; then, for any word, the repos and orgs of
/// the cache ([`crate::scope::suggest`]).
fn scope_words(word: &str, first: bool, ctx: Context<'_>) -> Vec<Candidate> {
    let candidate = |text: &str, help: String| Candidate {
        text: text.to_owned(),
        help,
        whole_line: false,
        tag: None,
        placeholder: false,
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
        crate::scope::suggest(word, &ctx.values.repos)
            .into_iter()
            .map(|s| candidate(&s.word, s.what)),
    );
    out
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
    // The flags typed after it (NEX-159).
    let mut used: Vec<&str> = Vec::new();
    for (_, w) in &typed {
        if value_of.take().is_some() {
            continue;
        }
        if at_root && w == "theme" && typed.len() == 1 {
            return Completion {
                candidates: theme_words(&word),
                start,
                word,
            };
        }
        if at_root && w == "scope" {
            return Completion {
                candidates: scope_words(&word, typed.len() == 1, ctx),
                start,
                word,
            };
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
            used.clear();
        } else if let Some(long) = w.strip_prefix("--") {
            used.push(long);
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
    let words = pinned
        .into_iter()
        .map(|(_, c)| c)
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
                "pr", "doctor", "sync", "activity", "landed", "next", "ci", "search", "xray",
                "theme", "scope", "quit", "mine", "sh"
            ]
        );
        // Prefix, then alias prefix; substring last.
        assert_eq!(texts("s", &[]), ["sync", "search", "scope", "sh"]);
        assert_eq!(texts("sh", &[]), ["sh"], "exact");
        assert_eq!(
            texts("i", &[]),
            ["activity", "ci", "quit", "mine"],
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
        assert_eq!(texts("s", &["sh"]), ["sync", "search", "scope", "sh", "sh"]);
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
            values: &Values::default(),
            chosen: None,
            scopes: &[],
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
        assert_eq!(rows, [("last".into(), "since I last looked".into())]);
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
            },
        );
        assert_eq!((c.start, c.word.as_str()), (18, "My"));
    }
}
