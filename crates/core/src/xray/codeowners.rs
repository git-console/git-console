//! CODEOWNERS (NEX-234): which rule of a repo's CODEOWNERS file matches
//! a path. GitHub has no API that names a file's owners, so ngt matches
//! the rules itself, by GitHub's documented syntax:
//!
//! - One rule per line: a pattern, then its owners (`@login`,
//!   `@org/team` or an email). A rule without owners leaves its files
//!   without owners.
//! - `#` starts a comment at the start of a line or of a word; `\#` is a
//!   literal `#`. A backslash escapes any character, a space too.
//! - The last rule that matches wins. Paths are case-sensitive.
//! - Patterns follow `.gitignore`, with GitHub's exceptions: no `!`
//!   negation and no `[ ]` ranges. A line ngt cannot take is skipped and
//!   named, and the owners are then not known: GitHub may read it
//!   another way.
//! - A pattern with a `/` at its start or in its middle is anchored at
//!   the repo's root; any other pattern matches at any depth. A pattern
//!   ending in `/` matches everything below that folder. `*` matches
//!   within one path part, `?` one character of it; `**` matches any
//!   number of parts. A pattern whose last part is a bare `*` matches
//!   only the files directly in its folder (GitHub's `docs/*` example);
//!   any other pattern also matches everything below a folder it names.
//!
//! The matcher is a Thompson automaton over the pattern: linear in the
//! path's length whatever the pattern holds. The file is host text, so a
//! pattern built to make a backtracking matcher slow costs nothing here.

/// The places GitHub reads a CODEOWNERS file from, in its order: the
/// first that exists is the one that applies.
pub const PLACES: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];

/// One rule of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Its line, from 1.
    pub line: usize,
    /// The pattern as written (escapes kept): host text.
    pub pattern: String,
    /// The owners as written: host text. Empty: the rule leaves its
    /// files without owners.
    pub owners: Vec<String>,
    compiled: Vec<State>,
}

/// A parsed CODEOWNERS file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct File {
    pub rules: Vec<Rule>,
    /// Lines with a rule ngt cannot take (a `!` or `[`), from 1.
    pub skipped: Vec<usize>,
}

impl File {
    /// Parse the text of a CODEOWNERS file.
    pub fn parse(text: &str) -> Self {
        let mut file = Self::default();
        for (i, line) in text.lines().enumerate() {
            let words = words(line);
            let Some((pattern, owners)) = words.split_first() else {
                continue;
            };
            match compile(pattern) {
                Some(compiled) => file.rules.push(Rule {
                    line: i + 1,
                    pattern: pattern.clone(),
                    owners: owners.to_vec(),
                    compiled,
                }),
                None => file.skipped.push(i + 1),
            }
        }
        file
    }

    /// The rule that decides `path`'s owners: the last one that matches.
    /// `None`: no rule matches, so the path has no owner.
    pub fn rule_for(&self, path: &str) -> Option<&Rule> {
        self.rules.iter().rev().find(|r| matches(&r.compiled, path))
    }
}

/// A line's words: split on spaces and tabs that are not escaped, up to
/// a word that starts with an unescaped `#`. A word keeps its escapes.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                word.push('\\');
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            ' ' | '\t' | '\r' => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            '#' if word.is_empty() => break,
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// One part of a compiled pattern, in regular-expression terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Lit(char),
    /// `[^/]`
    NotSlash,
    /// `[^/]*`
    Star,
    /// `[^/]+`
    Plus,
    /// `.+`
    AnyPlus,
    /// `/.*`
    SlashAny,
    /// `(?:.*/)?`: any folders before.
    Folders,
    /// `(?:/.+)?`: any folders between.
    Between,
    /// `(?:/.*)?`: anything below.
    Below,
}

/// A state of the automaton. Indexes point into the same list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Lit(char, usize),
    NotSlash(usize),
    AnyChar(usize),
    Split(usize, usize),
    Match,
}

/// The pattern as pieces; `None` for a pattern GitHub does not take.
fn pieces(pattern: &str) -> Option<Vec<Piece>> {
    if pattern.starts_with('!') {
        return None;
    }
    // Split into parts on unescaped `/`, each part with its escapes.
    let mut parts: Vec<String> = vec![String::new()];
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let last = parts.last_mut().expect("one part");
                last.push('\\');
                last.push(chars.next()?);
            }
            '[' => return None,
            '/' => parts.push(String::new()),
            c => parts.last_mut().expect("one part").push(c),
        }
    }
    let leading = parts.first().is_some_and(String::is_empty) && parts.len() > 1;
    if leading {
        parts.remove(0);
    }
    let trailing = parts.len() > 1 && parts.last().is_some_and(String::is_empty);
    if trailing {
        parts.pop();
    }
    // Anchored: a `/` at the start or in the middle.
    let anchored = leading || parts.len() > 1;
    if parts.iter().any(String::is_empty) {
        // `a//b` or a bare `/`: not a pattern ngt reads the same as GitHub.
        return None;
    }
    if trailing {
        parts.push("**".into());
    }
    // `**/` and `a/**/` (a `**` before a trailing `/`): gitignore reads
    // them as folders only, and GitHub documents neither. Not read, so
    // the owners are not known.
    if parts.windows(2).any(|w| w[0] == "**" && w[1] == "**") {
        return None;
    }
    let mut out = Vec::new();
    if !anchored && parts[0] != "**" {
        out.push(Piece::Folders);
    }
    let last = parts.len() - 1;
    let mut slash = false;
    for (i, part) in parts.iter().enumerate() {
        match part.as_str() {
            "**" => match i {
                0 if i == last => out.push(Piece::AnyPlus),
                0 => {
                    out.push(Piece::Folders);
                    slash = false;
                }
                _ if i == last => out.push(Piece::SlashAny),
                _ => {
                    out.push(Piece::Between);
                    slash = true;
                }
            },
            "*" => {
                if slash {
                    out.push(Piece::Lit('/'));
                }
                out.push(Piece::Plus);
                slash = true;
            }
            _ => {
                if slash {
                    out.push(Piece::Lit('/'));
                }
                let mut chars = part.chars();
                while let Some(c) = chars.next() {
                    out.push(match c {
                        '\\' => Piece::Lit(chars.next()?),
                        '*' => Piece::Star,
                        '?' => Piece::NotSlash,
                        c => Piece::Lit(c),
                    });
                }
                if i == last {
                    out.push(Piece::Below);
                }
                slash = true;
            }
        }
    }
    Some(out)
}

/// Build the automaton, from its end to its start: each piece knows
/// what follows it.
fn compile(pattern: &str) -> Option<Vec<State>> {
    let pieces = pieces(pattern)?;
    let mut states = vec![State::Match];
    let mut next = 0;
    // `.*` that goes on to `out`.
    fn any(states: &mut Vec<State>, out: usize) -> usize {
        let split = states.len();
        states.push(State::Split(0, out));
        states.push(State::AnyChar(split));
        states[split] = State::Split(split + 1, out);
        split
    }
    // `[^/]*` that goes on to `out`.
    fn star(states: &mut Vec<State>, out: usize) -> usize {
        let split = states.len();
        states.push(State::Split(0, out));
        states.push(State::NotSlash(split));
        states[split] = State::Split(split + 1, out);
        split
    }
    let push = |states: &mut Vec<State>, s: State| {
        states.push(s);
        states.len() - 1
    };
    for piece in pieces.into_iter().rev() {
        next = match piece {
            Piece::Lit(c) => push(&mut states, State::Lit(c, next)),
            Piece::NotSlash => push(&mut states, State::NotSlash(next)),
            Piece::Star => star(&mut states, next),
            Piece::Plus => {
                let rest = star(&mut states, next);
                push(&mut states, State::NotSlash(rest))
            }
            Piece::AnyPlus => {
                let rest = any(&mut states, next);
                push(&mut states, State::AnyChar(rest))
            }
            Piece::SlashAny => {
                let rest = any(&mut states, next);
                push(&mut states, State::Lit('/', rest))
            }
            Piece::Folders => {
                let slash = push(&mut states, State::Lit('/', next));
                let body = any(&mut states, slash);
                push(&mut states, State::Split(next, body))
            }
            Piece::Between => {
                let rest = any(&mut states, next);
                let one = push(&mut states, State::AnyChar(rest));
                let slash = push(&mut states, State::Lit('/', one));
                push(&mut states, State::Split(next, slash))
            }
            Piece::Below => {
                let rest = any(&mut states, next);
                let slash = push(&mut states, State::Lit('/', rest));
                push(&mut states, State::Split(next, slash))
            }
        };
    }
    // The start goes first, so `matches` knows where to begin.
    states.push(State::Split(next, next));
    Some(states)
}

/// Add `s` and every state it reaches without reading a character.
fn close(states: &[State], s: usize, on: &mut [bool], list: &mut Vec<usize>) {
    let mut stack = vec![s];
    while let Some(s) = stack.pop() {
        if on[s] {
            continue;
        }
        on[s] = true;
        #[cfg(test)]
        tests::step();
        match states[s] {
            State::Split(a, b) => {
                stack.push(b);
                stack.push(a);
            }
            _ => list.push(s),
        }
    }
}

/// Whether the whole of `path` matches.
fn matches(states: &[State], path: &str) -> bool {
    let n = states.len();
    let mut on = vec![false; n];
    let mut now = Vec::new();
    close(states, n - 1, &mut on, &mut now);
    for c in path.chars() {
        on.iter_mut().for_each(|o| *o = false);
        let mut next = Vec::new();
        for &s in &now {
            let to = match states[s] {
                State::Lit(l, to) if l == c => to,
                State::NotSlash(to) if c != '/' => to,
                State::AnyChar(to) => to,
                _ => continue,
            };
            close(states, to, &mut on, &mut next);
        }
        if next.is_empty() {
            return false;
        }
        now = next;
    }
    now.iter().any(|&s| states[s] == State::Match)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(file: &File, path: &str) -> Option<(usize, Vec<String>)> {
        file.rule_for(path).map(|r| (r.line, r.owners.clone()))
    }

    fn m(pattern: &str, path: &str) -> bool {
        matches(&compile(pattern).expect("a pattern"), path)
    }

    /// The example file of GitHub's docs ("About code owners",
    /// "Example of a CODEOWNERS file"), line by line, with the paths its
    /// comments name.
    #[test]
    fn githubs_documented_examples() {
        // Each pattern alone, as its comment in the docs says.
        assert!(m("*", "README.md"));
        assert!(m("*", "a/b/c.txt"));
        assert!(m("*.js", "app.js"));
        assert!(m("*.js", "src/deep/app.js"));
        assert!(!m("*.js", "app.jsx"));
        // `/build/logs/`: the folder at the root and below.
        assert!(m("/build/logs/", "build/logs/a.log"));
        assert!(m("/build/logs/", "build/logs/old/a.log"));
        assert!(!m("/build/logs/", "x/build/logs/a.log"));
        assert!(!m("/build/logs/", "build/logs"));
        // `docs/*`: files directly in docs, not nested ones.
        assert!(m("docs/*", "docs/getting-started.md"));
        assert!(!m("docs/*", "docs/build-app/troubleshooting.md"));
        assert!(!m("docs/*", "x/docs/getting-started.md"));
        // `apps/`: an apps folder anywhere.
        assert!(m("apps/", "apps/a.rb"));
        assert!(m("apps/", "x/y/apps/z/a.rb"));
        assert!(!m("apps/", "apps"));
        // `/docs/`: the root docs folder and below.
        assert!(m("/docs/", "docs/a/b.md"));
        assert!(!m("/docs/", "src/docs/b.md"));
        // `**/logs`: a logs folder anywhere.
        for p in [
            "build/logs/a",
            "scripts/logs/a",
            "deeply/nested/logs/a",
            "logs/a",
        ] {
            assert!(m("**/logs", p), "{p}");
        }
        assert!(!m("**/logs", "build/logsx/a"));
    }

    /// GitHub's two examples of a rule that changes an earlier one: a
    /// later rule with no owners leaves a subfolder without owners; one
    /// with owners gives it others. The last match wins.
    #[test]
    fn the_last_match_wins_and_a_rule_may_leave_no_owner() {
        let file = File::parse("/apps/ @octocat\n/apps/github\n");
        assert_eq!(
            owner(&file, "apps/x.rb"),
            Some((1, vec!["@octocat".into()]))
        );
        assert_eq!(owner(&file, "apps/github/x.rb"), Some((2, vec![])));
        let file = File::parse("/apps/ @octocat\n/apps/github @doctocat\n");
        assert_eq!(
            owner(&file, "apps/github/x.rb"),
            Some((2, vec!["@doctocat".into()]))
        );
        assert_eq!(owner(&file, "lib/x.rb"), None);
        // Order decides, not how specific a rule is.
        let file = File::parse("docs/a.md @one\n* @all\n");
        assert_eq!(owner(&file, "docs/a.md"), Some((2, vec!["@all".into()])));
    }

    /// Comments, inline comments, blank lines, escapes, tabs and CRLF.
    #[test]
    fn comments_and_escapes() {
        let text = "# a comment\r\n\r\n*.js    @js-owner #This is an inline comment.\r\n\
                    \\#notes.md @hash\n\
                    docs\\ dir/ @space\n\
                    *.go\tdocs@example.com\n\
                    *.txt @octo-org/octocats # team\n\
                    lit\\*.md @star\n";
        let file = File::parse(text);
        assert!(file.skipped.is_empty());
        assert_eq!(owner(&file, "a/b.js"), Some((3, vec!["@js-owner".into()])));
        assert_eq!(owner(&file, "#notes.md"), Some((4, vec!["@hash".into()])));
        assert_eq!(owner(&file, "docs dir/x"), Some((5, vec!["@space".into()])));
        assert_eq!(
            owner(&file, "main.go"),
            Some((6, vec!["docs@example.com".into()]))
        );
        assert_eq!(
            owner(&file, "x.txt"),
            Some((7, vec!["@octo-org/octocats".into()]))
        );
        assert_eq!(owner(&file, "lit*.md"), Some((8, vec!["@star".into()])));
        assert_eq!(owner(&file, "litx.md"), None);
        // A `#` inside a word is part of it.
        let file = File::parse("a#b @x\n");
        assert_eq!(owner(&file, "a#b"), Some((1, vec!["@x".into()])));
    }

    /// `!` and `[ ]` do not work in CODEOWNERS, and `**/` (a `**` before
    /// a trailing `/`) is not documented: ngt skips such a line and names
    /// it, so the owners read as not known, never as a rule that drops.
    #[test]
    fn lines_github_does_not_take_are_skipped_and_named() {
        let file = File::parse("* @all\n!keep.txt @none\n[ab].md @x\n**/ @y\nsrc/**/ @z\n");
        assert_eq!(file.skipped, vec![2, 3, 4, 5]);
        assert_eq!(file.rules.len(), 1);
    }

    /// `*`, `?` and `**` in the middle, anchoring, case.
    #[test]
    fn wildcards_and_anchoring() {
        assert!(m("a/*/b", "a/x/b"));
        assert!(m("a/*/b", "a/x/b/c"));
        assert!(!m("a/*/b", "a/x/y/b"));
        assert!(m("a/**/b", "a/b"));
        assert!(m("a/**/b", "a/x/y/b/c"));
        assert!(m("a/**", "a/x/y"));
        assert!(!m("a/**", "a"));
        assert!(m("**", "any/thing"));
        assert!(m("file?.rs", "src/file1.rs"));
        assert!(!m("file?.rs", "src/file/.rs"));
        // A middle slash anchors; a pattern without one matches anywhere.
        assert!(m("pkg/cmd/codespace/", "pkg/cmd/codespace/x.go"));
        assert!(!m("pkg/cmd/codespace/", "a/pkg/cmd/codespace/x.go"));
        assert!(m("Makefile", "sub/Makefile"));
        assert!(m("/Makefile", "Makefile"));
        assert!(!m("/Makefile", "sub/Makefile"));
        // A pattern also matches everything below a folder it names.
        assert!(m(
            "test/integration/attestation-cmd",
            "test/integration/attestation-cmd/run.sh"
        ));
        // Case-sensitive.
        assert!(!m("*.md", "README.MD"));
    }

    /// cli/cli's file (read 2026-10-27): a team on everything, then
    /// folders that add teams.
    #[test]
    fn cli_clis_file() {
        let text = include_str!("../../tests/fixtures/codeowners_cli.txt");
        let file = File::parse(text);
        assert!(file.skipped.is_empty());
        let rule = file.rule_for("pkg/cmd/pr/list/list.go").unwrap();
        assert_eq!((rule.line, rule.pattern.as_str()), (1, "*"));
        assert_eq!(rule.owners, ["@cli/code-reviewers"]);
        let rule = file.rule_for("pkg/cmd/codespace/ssh.go").unwrap();
        assert_eq!(rule.line, 3);
        assert_eq!(rule.owners, ["@cli/codespaces", "@cli/code-reviewers"]);
        let rule = file
            .rule_for("pkg/cmd/attestation/verification/embed/tuf-repo.github.com/root.json")
            .unwrap();
        assert_eq!(rule.owners[0], "@cli/tuf-root-reviewers");
        let rule = file
            .rule_for("test/integration/attestation-cmd/a.sh")
            .unwrap();
        assert_eq!(rule.owners[0], "@cli/package-security");
    }

    std::thread_local! {
        /// The states `close` may still visit on this thread; `None`: no
        /// limit.
        static STEPS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }

    /// Count one state that `close` visits; panic past the budget.
    pub(super) fn step() {
        STEPS.with(|left| {
            if let Some(n) = left.get() {
                assert!(n > 0, "the matcher passed its step budget");
                left.set(Some(n - 1));
            }
        });
    }

    /// A pattern built to make a backtracking matcher slow: the automaton
    /// visits each state at most once per character. Counted, not timed:
    /// a time limit failed under heavy load (NEX-366).
    #[test]
    fn a_hostile_pattern_stays_fast() {
        let pattern = "*a".repeat(200) + "*b";
        let path = "a".repeat(5_000);
        let states = compile(&pattern).expect("a pattern");
        // The start's closure, then one closure per character.
        let linear = (path.chars().count() + 1) * states.len();
        STEPS.with(|left| left.set(Some(linear)));
        let matched = matches(&states, &path);
        STEPS.with(|left| left.set(None));
        assert!(!matched);
    }
}
