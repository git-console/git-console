//! CODEOWNERS (NEX-234): which rule of a repo's CODEOWNERS file matches
//! a path. GitHub has no API that names a file's owners, so gic matches
//! the rules itself, by GitHub's documented syntax:
//!
//! - One rule per line: a pattern, then its owners (`@login`,
//!   `@org/team` or an email). A rule without owners leaves its files
//!   without owners.
//! - `#` starts a comment at the start of a line or of a word; `\#` is a
//!   literal `#`. A backslash escapes any character, a space too.
//! - The last rule that matches wins. Paths are case-sensitive.
//! - Patterns follow `.gitignore`, with GitHub's exceptions: no `!`
//!   negation and no `[ ]` ranges. A line gic cannot take is skipped and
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
//! A file of 100,000 short patterns is still 100,000 matches for each
//! path: who matches many paths gives the matcher a budget (`Steps`).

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
    compiled: Compiled,
}

/// A parsed CODEOWNERS file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct File {
    pub rules: Vec<Rule>,
    /// Lines with a rule gic cannot take (a `!` or `[`), from 1.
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
        self.rule_within(path, &mut Steps(usize::MAX))
            .unwrap_or_default()
    }

    /// As `rule_for`, within a budget for all the paths of one question.
    pub fn rule_within(&self, path: &str, left: &mut Steps) -> Result<Option<&Rule>, TooMuch> {
        let mut work = Work::default();
        for rule in self.rules.iter().rev() {
            if matches(&rule.compiled, path, &mut work, left)? {
                return Ok(Some(rule));
            }
        }
        Ok(None)
    }
}

/// The rules that can decide the owners of files below a folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Below<'a> {
    /// The last rule that matches every file there can be below it. No
    /// rule before it decides anything there. `None`: none is known to, so
    /// a file there can have no owner.
    pub every: Option<&'a Rule>,
    /// The later rules that can match a file below it, in the file's
    /// order: the last that matches a file wins.
    pub some: Vec<&'a Rule>,
}

/// What a rule can match below a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Nothing,
    Some,
    Every,
}

impl File {
    /// The rules for files at any depth below `folder` (no `/` at its
    /// end), by the patterns alone: a rule can match a file that the
    /// folder does not hold. Within a budget, as `rule_within`.
    pub fn below(&self, folder: &str, left: &mut Steps) -> Result<Below<'_>, TooMuch> {
        let mut out = Below::default();
        let mut work = Work::default();
        let start = format!("{folder}/");
        for rule in self.rules.iter().rev() {
            match reach(&rule.compiled, &start, &mut work, left)? {
                Reach::Nothing => {}
                Reach::Some => out.some.push(rule),
                Reach::Every => {
                    out.every = Some(rule);
                    break;
                }
            }
        }
        out.some.reverse();
        Ok(out)
    }
}

/// The most sets of states that `reach` looks at to prove that a pattern
/// matches every file. Real patterns need 1 to 3.
const REACH_SETS: usize = 64;

/// What `pattern` can match of the paths that start with `start`, which
/// ends in `/`. Exact, but for a pattern built to need more than
/// `REACH_SETS`: that one is `Some`, which is true of it too.
fn reach(
    pattern: &Compiled,
    start: &str,
    work: &mut Work,
    left: &mut Steps,
) -> Result<Reach, TooMuch> {
    left.take()?;
    let Some(rest) = start.strip_prefix(pattern.head.as_str()) else {
        // The pattern names more than the folder: a file in it, or one
        // folder of it.
        return Ok(if pattern.head.starts_with(start) {
            Reach::Some
        } else {
            Reach::Nothing
        });
    };
    let states = pattern.states.as_slice();
    work.begin(states, pattern.start, left)?;
    for c in rest.chars() {
        work.read(states, c, left)?;
    }
    // A name comes next, so its first character is not a `/`. Every state
    // leads to a match: no part of a pattern is empty.
    let goes_on = |&s: &usize| match states[s] {
        State::Lit(c, _) => c != '/',
        State::NotSlash(_) | State::AnyChar(_) => true,
        State::Split(..) | State::Match => false,
    };
    if !work.now.iter().any(goes_on) {
        return Ok(Reach::Nothing);
    }
    // Every path is made of names and `/`. A character that the pattern
    // does not name takes the fewest states along: one it names takes the
    // same and more. So names of such a character are the hardest to
    // match, and it matches every file when it matches all of those.
    let unused = '\u{e000}'..='\u{f8ff}';
    let named: std::collections::HashSet<char> = (states.iter())
        .filter_map(|s| match s {
            State::Lit(c, _) if unused.contains(c) => Some(*c),
            _ => None,
        })
        .collect();
    let Some(other) = unused.clone().find(|c| !named.contains(c)) else {
        return Ok(Reach::Some);
    };
    let mut seen: Vec<Vec<usize>> = Vec::new();
    let mut open = vec![(work.sorted(), false)];
    while let Some((set, in_name)) = open.pop() {
        for c in [other, '/'] {
            if c == '/' && !in_name {
                continue;
            }
            work.now.clone_from(&set);
            work.read(states, c, left)?;
            let next = work.sorted();
            if c == other {
                if !next.iter().any(|&s| states[s] == State::Match) {
                    return Ok(Reach::Some);
                }
                if seen.contains(&next) {
                    continue;
                }
                if seen.len() == REACH_SETS {
                    return Ok(Reach::Some);
                }
                seen.push(next.clone());
            }
            open.push((next, c == other));
        }
    }
    Ok(Reach::Every)
}

/// How many steps the matcher may still take: one for each rule it tries
/// and one for each state it visits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Steps(pub usize);

/// The budget of steps is spent: what matches is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooMuch;

impl Steps {
    fn take(&mut self) -> Result<(), TooMuch> {
        self.0 = self.0.checked_sub(1).ok_or(TooMuch)?;
        Ok(())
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

/// A pattern ready to match.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Compiled {
    /// The text every match starts with. Most rules end here, and to
    /// compare it at once is 50 times faster than a state per character.
    head: String,
    /// The state after `head`.
    start: usize,
    states: Vec<State>,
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
        // `a//b` or a bare `/`: not a pattern gic reads the same as GitHub.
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
fn compile(pattern: &str) -> Option<Compiled> {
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
    let mut head = String::new();
    while let State::Lit(c, to) = states[next] {
        head.push(c);
        next = to;
    }
    Some(Compiled {
        head,
        start: next,
        states,
    })
}

/// The matcher's lists, kept from one rule to the next: a file can have
/// 100,000 rules, and most match no path.
#[derive(Default)]
struct Work {
    /// The round in which each state was last visited.
    seen: Vec<usize>,
    round: usize,
    now: Vec<usize>,
    next: Vec<usize>,
    stack: Vec<usize>,
}

impl Work {
    /// Add `s` and every state it reaches without reading a character to
    /// `next`.
    fn close(&mut self, states: &[State], s: usize, left: &mut Steps) -> Result<(), TooMuch> {
        self.stack.push(s);
        while let Some(s) = self.stack.pop() {
            if self.seen[s] == self.round {
                continue;
            }
            self.seen[s] = self.round;
            left.take()?;
            match states[s] {
                State::Split(a, b) => {
                    self.stack.push(b);
                    self.stack.push(a);
                }
                _ => self.next.push(s),
            }
        }
        Ok(())
    }

    /// Start at `s`: `now` holds the states before the first character.
    fn begin(&mut self, states: &[State], s: usize, left: &mut Steps) -> Result<(), TooMuch> {
        self.stack.clear();
        self.next.clear();
        if self.seen.len() < states.len() {
            self.seen.resize(states.len(), 0);
        }
        self.round += 1;
        self.close(states, s, left)?;
        std::mem::swap(&mut self.now, &mut self.next);
        Ok(())
    }

    /// Read one character: `now` holds the states after it.
    fn read(&mut self, states: &[State], c: char, left: &mut Steps) -> Result<(), TooMuch> {
        self.round += 1;
        self.next.clear();
        for k in 0..self.now.len() {
            let to = match states[self.now[k]] {
                State::Lit(l, to) if l == c => to,
                State::NotSlash(to) if c != '/' => to,
                State::AnyChar(to) => to,
                _ => continue,
            };
            self.close(states, to, left)?;
        }
        std::mem::swap(&mut self.now, &mut self.next);
        Ok(())
    }

    /// `now` in an order of its own, to compare it with another.
    fn sorted(&self) -> Vec<usize> {
        let mut set = self.now.clone();
        set.sort_unstable();
        set
    }
}

/// Whether the whole of `path` matches.
fn matches(
    pattern: &Compiled,
    path: &str,
    work: &mut Work,
    left: &mut Steps,
) -> Result<bool, TooMuch> {
    left.take()?;
    let Some(rest) = path.strip_prefix(pattern.head.as_str()) else {
        return Ok(false);
    };
    let states = pattern.states.as_slice();
    work.begin(states, pattern.start, left)?;
    for c in rest.chars() {
        work.read(states, c, left)?;
        if work.now.is_empty() {
            return Ok(false);
        }
    }
    Ok(work.now.iter().any(|&s| states[s] == State::Match))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(file: &File, path: &str) -> Option<(usize, Vec<String>)> {
        file.rule_for(path).map(|r| (r.line, r.owners.clone()))
    }

    fn m(pattern: &str, path: &str) -> bool {
        let states = compile(pattern).expect("a pattern");
        matches(&states, path, &mut Work::default(), &mut Steps(usize::MAX)).unwrap()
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
    /// a trailing `/`) is not documented: gic skips such a line and names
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

    /// A pattern built to make a backtracking matcher slow: the automaton
    /// visits each state at most once per character. Counted, not timed:
    /// a time limit failed under heavy load (NEX-366).
    #[test]
    fn a_hostile_pattern_stays_fast() {
        let pattern = "*a".repeat(200) + "*b";
        let path = "a".repeat(5_000);
        let states = compile(&pattern).expect("a pattern");
        // The start's closure, then one closure per character.
        let linear = (path.chars().count() + 1) * states.states.len();
        let matched = matches(&states, &path, &mut Work::default(), &mut Steps(linear));
        assert_eq!(matched, Ok(false));
    }

    /// 5,000 rules of `/aaa…ab` against 3,000 paths of `aaa…` took 6 s and
    /// a small part of the budget: the start is one comparison.
    #[test]
    fn the_start_of_a_pattern_is_compared_at_once() {
        let head = |p: &str| compile(p).expect("a pattern").head;
        assert_eq!(head("/src/a\\ b/*.rs"), "src/a b/");
        assert_eq!(head("/docs/é"), "docs/é");
        assert_eq!(head("docs"), "", "in any folder");
        assert!(m("/docs/é", "docs/é/a.md") && !m("/docs/é", "docs/e"));
    }

    /// The budget is for the whole question: rules that end at their
    /// first char cost one step each, and a spent budget is no answer.
    #[test]
    fn a_long_file_spends_the_budget() {
        let file = File::parse(&"/src/x @a\n".repeat(1_000));
        let mut left = Steps(1_500);
        assert_eq!(file.rule_within("docs/a.md", &mut left), Ok(None));
        assert_eq!(left, Steps(500));
        assert_eq!(file.rule_within("docs/b.md", &mut left), Err(TooMuch));
    }

    /// Each rule and each state costs a step below a folder too, and a
    /// pattern that names every character `reach` can take for its proof
    /// is looked at once, not once for each of them.
    #[test]
    fn a_folder_spends_the_budget() {
        let file = File::parse(&"/src/x @a\n".repeat(1_000));
        let mut left = Steps(1_500);
        let below = file.below("docs", &mut left).expect("within the budget");
        assert_eq!((below, left), (Below::default(), Steps(500)));
        assert_eq!(file.below("docs", &mut left), Err(TooMuch));
        let file = File::parse(&"*a\n".repeat(1_000));
        assert_eq!(file.below("docs", &mut Steps(1_500)), Err(TooMuch));
        let every: String = ('\u{e000}'..='\u{f8ff}').collect();
        let file = File::parse(&format!("*{every}* @a"));
        let below = file.below("docs", &mut Steps(1_000)).expect("a few steps");
        assert_eq!((below.every, below.some.len()), (None, 1));
    }

    fn reaches(pattern: &str, folder: &str) -> Reach {
        let p = compile(pattern).expect("a pattern");
        let left = &mut Steps(usize::MAX);
        reach(&p, &format!("{folder}/"), &mut Work::default(), left).unwrap()
    }

    /// What a pattern can match below a folder, for each kind of pattern.
    #[test]
    fn a_rule_reaches_nothing_some_or_every_file_below_a_folder() {
        for (pattern, folder, want) in [
            ("*", "docs", Reach::Every),
            ("**", "docs", Reach::Every),
            ("/docs/", "docs/api", Reach::Every),
            ("docs", "docs", Reach::Every),
            ("docs", "a/docs/b", Reach::Every),
            ("apps/", "x/apps", Reach::Every),
            ("/docs/**/*", "docs", Reach::Every),
            // Some files only.
            ("*.md", "docs", Reach::Some),
            ("docs/*", "docs", Reach::Some),
            ("/pkg/x/*.go", "pkg", Reach::Some),
            ("/pkg/x/*.go", "pkg/x", Reach::Some),
            ("/pkg/x/", "pkg", Reach::Some),
            ("apps/", "x", Reach::Some),
            ("/docs/*/", "docs", Reach::Some),
            ("/docs/a?", "docs", Reach::Some),
            // None.
            ("/pkg/x/*.go", "pkg/x/y", Reach::Nothing),
            ("docs/*", "docs/api", Reach::Nothing),
            ("/docs/", "doc", Reach::Nothing),
            ("/docs/", "docs2", Reach::Nothing),
            ("/docs", "src/docs", Reach::Nothing),
            ("/Makefile", "src", Reach::Nothing),
        ] {
            assert_eq!(reaches(pattern, folder), want, "{pattern} below {folder}");
        }
    }

    /// Each pattern of up to three parts against each path of up to three
    /// short names: `reach` says what trying every path says.
    #[test]
    fn reach_is_what_every_path_says() {
        let parts = ["a", "b", "*", "**", "a*", "*b", "?", "a?", "??"];
        let mut patterns: Vec<String> = Vec::new();
        for a in parts {
            patterns.push(a.into());
            for b in parts {
                patterns.push(format!("{a}/{b}"));
                patterns.extend(parts.iter().map(|c| format!("{a}/{b}/{c}")));
            }
        }
        for p in patterns.clone() {
            patterns.extend([format!("/{p}"), format!("{p}/")]);
        }
        // `x` stands for a character no pattern names.
        let names: Vec<String> = (["a", "b", "x"].iter())
            .flat_map(|a| ["", "a", "b", "x"].map(|b| format!("{a}{b}")))
            .chain(["xxx".into()])
            .collect();
        let mut below = names.clone();
        for a in &names {
            for b in &names {
                below.push(format!("{a}/{b}"));
                below.extend(names.iter().map(|c| format!("{a}/{b}/{c}")));
            }
        }
        let mut seen = [0; 3];
        for pattern in &patterns {
            let Some(compiled) = compile(pattern) else {
                continue;
            };
            let mut work = Work::default();
            for folder in ["a", "x", "a/b", "b/x"] {
                let hits = (below.iter())
                    .filter(|f| {
                        let path = format!("{folder}/{f}");
                        matches(&compiled, &path, &mut work, &mut Steps(usize::MAX)).unwrap()
                    })
                    .count();
                let want = match hits {
                    0 => Reach::Nothing,
                    n if n == below.len() => Reach::Every,
                    _ => Reach::Some,
                };
                let left = &mut Steps(usize::MAX);
                let got = reach(&compiled, &format!("{folder}/"), &mut work, left).unwrap();
                assert_eq!(
                    got,
                    want,
                    "{pattern} below {folder}: {hits} of {}",
                    below.len()
                );
                seen[want as usize] += 1;
            }
        }
        assert!(seen.iter().all(|n| *n > 100), "{seen:?}");
    }

    /// Real files (`GIC_CODEOWNERS_DIR`: `<repo>.txt` and the repo's file
    /// list `<repo>.paths`): the rule that decides each file is among the
    /// rules of every folder above it.
    #[test]
    #[ignore = "needs real files: see its comment"]
    fn the_rule_of_each_real_file_is_among_its_folders_rules() {
        let dir = std::env::var("GIC_CODEOWNERS_DIR").expect("GIC_CODEOWNERS_DIR");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "txt") {
                continue;
            }
            let file = File::parse(&std::fs::read_to_string(&path).unwrap());
            let files = std::fs::read_to_string(path.with_extension("paths")).unwrap();
            let mut folders = std::collections::BTreeMap::<&str, Vec<usize>>::new();
            for f in files.lines() {
                let line = file.rule_for(f).map_or(0, |r| r.line);
                for (i, _) in f.match_indices('/') {
                    folders.entry(&f[..i]).or_default().push(line);
                }
            }
            let mut sizes = Vec::new();
            let (mut slowest, mut all_by_one) = (std::time::Duration::ZERO, 0);
            for (folder, lines) in &folders {
                let began = std::time::Instant::now();
                let b = file.below(folder, &mut Steps(usize::MAX)).unwrap();
                slowest = slowest.max(began.elapsed());
                for line in lines {
                    let named = b.every.iter().chain(&b.some).any(|r| r.line == *line);
                    assert!(
                        named || *line == 0 && b.every.is_none(),
                        "{folder}: line {line}"
                    );
                }
                all_by_one += usize::from(b.some.is_empty());
                sizes.push(b.some.len() + usize::from(b.every.is_some()));
            }
            sizes.sort_unstable();
            let at = |p: usize| sizes.get(sizes.len() * p / 100).copied().unwrap_or(0);
            eprintln!(
                "{}: {} rules, {} skipped, {} folders, one answer for the whole folder {}%, rules per folder \
                 median {} p90 {} p99 {} max {}, slowest {slowest:?}",
                path.file_stem().unwrap().to_string_lossy(),
                file.rules.len(),
                file.skipped.len(),
                folders.len(),
                100 * all_by_one / folders.len().max(1),
                at(50),
                at(90),
                at(99),
                sizes.last().unwrap_or(&0),
            );
        }
    }
}
