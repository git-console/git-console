//! Local full-text search over the cache (NEX-32, ADR 0010).
//!
//! Two FTS5 indexes cover each text: `*_fts` holds words (unicode61,
//! split on `-` and `_`) and `*_trigram` holds every three characters.
//! PRs are found by their title, body, review comments and commit
//! messages; landed commits
//! by their headline. A PR or commit matches when each typed term is found
//! in it, as a word or word prefix, or as text inside a word. Terms under
//! three characters use the word index only: trigrams cannot find them.
//!
//! Every term is quoted, so FTS5 syntax typed by the user (`OR`, `NEAR`,
//! `title:`, `*`, `"`) is text, never an operator.
//!
//! Qualifiers (NEX-159) use the `/` filter's words and test stored
//! columns, not the indexes: `author:`, `repo:`, `org:`, `is:pr|commit`,
//! `is:open|closed|merged|draft`, `#123` and `since:7d`, with `|` for OR
//! and `-` to exclude. A value the cache does not know (a landed commit's
//! PR state, a PR number GitHub did not link) matches neither a qualifier
//! nor its negation. Every other word is a term, as before.

use crate::cache::PrSummary;

/// A qualifier's text test: a part of the column, smart case as in the
/// `/` filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Needle {
    /// Lower-cased unless `case_sensitive`.
    pub text: String,
    pub case_sensitive: bool,
}

/// What a qualifier tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Test {
    /// The PR's author, or the landed commit's.
    Author(Vec<Needle>),
    /// `owner/name` whole when the value is a full name, else a part of
    /// it (NEX-269).
    Repo(Vec<Needle>),
    /// The owner, whole (NEX-269).
    Org(Vec<Needle>),
    /// `is:`: each of `IS`.
    Is(Vec<&'static str>),
    /// `#123`: the PR's number, or the PR a commit landed through.
    Number(u64),
    /// `since:7d`: updated (a PR) or landed (a commit) at this time or
    /// later, in UTC milliseconds.
    Since(i64),
}

/// One qualifier, maybe negated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Qualifier {
    pub test: Test,
    pub negate: bool,
}

/// The values of `is:` in a search.
pub const IS: &[&str] = &["pr", "commit", "open", "closed", "merged", "draft"];

/// A parsed search: its terms for the indexes, and its qualifiers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub terms: Vec<Term>,
    pub qualifiers: Vec<Qualifier>,
}

impl Query {
    /// Nothing to find: no term that can match, and no qualifier.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.qualifiers.is_empty()
    }

    /// The full `owner/name`s that positive `repo:` qualifiers ask for:
    /// an explicit ask wins over the scope (NEX-325), as in the `/`
    /// filter ([`crate::filter::Query::full_repos`]).
    pub fn full_repos(&self) -> impl Iterator<Item = &str> {
        self.qualifiers
            .iter()
            .filter(|q| !q.negate)
            .flat_map(|q| match &q.test {
                Test::Repo(needles) => needles.as_slice(),
                _ => &[],
            })
            .map(|n| n.text.as_str())
            .filter(|text| crate::filter::full_repo_name(text))
    }

    /// Parse `input` as of `now_ms`. Only the qualifier names above are
    /// qualifiers: any other `name:value` is a term, as before NEX-159.
    /// A qualifier with a value it does not take is an error.
    pub fn parse(input: &str, now_ms: i64) -> Result<Self, String> {
        let mut rest = Vec::new();
        let mut qualifiers = Vec::new();
        let mut choices = 0;
        for word in input.split_whitespace() {
            match qualifier(word, now_ms)? {
                Some(q) => {
                    choices += q.test.choices();
                    if choices > MAX_CHOICES {
                        return Err(format!(
                            "too many qualifiers: a search takes {MAX_CHOICES} at most, \
                             and each value between `|` counts"
                        ));
                    }
                    qualifiers.push(q);
                }
                None => rest.push(word),
            }
        }
        Ok(Self {
            terms: terms(&rest.join(" ")),
            qualifiers,
        })
    }
}

fn qualifier_needles(value: &str) -> Vec<Needle> {
    value
        .split('|')
        .filter(|v| !v.is_empty())
        .map(|v| {
            let case_sensitive = v.chars().any(char::is_uppercase);
            Needle {
                text: if case_sensitive {
                    v.to_owned()
                } else {
                    v.to_lowercase()
                },
                case_sensitive,
            }
        })
        .collect()
}

/// `30m`, `12h`, `7d` or `2w` back from `now_ms`.
fn since(value: &str, now_ms: i64) -> Result<i64, String> {
    let bad = || format!("`since:{value}` is not a time; use since:30m, 12h, 7d or 2w");
    let unit_at = value.char_indices().next_back().map_or(0, |(at, _)| at);
    let (n, unit) = value.split_at(unit_at);
    let n: i64 = n.parse().map_err(|_| bad())?;
    let ms = match unit {
        "m" => n.checked_mul(60_000),
        "h" => n.checked_mul(3_600_000),
        "d" => n.checked_mul(86_400_000),
        "w" => n.checked_mul(7 * 86_400_000),
        _ => None,
    }
    .filter(|ms| *ms > 0)
    .ok_or_else(bad)?;
    Ok(now_ms.saturating_sub(ms))
}

/// `word` as a qualifier; `None` when it is a term.
fn qualifier(word: &str, now_ms: i64) -> Result<Option<Qualifier>, String> {
    let (negate, bare) = match word.strip_prefix('-') {
        Some(rest) if !rest.is_empty() => (true, rest),
        _ => (false, word),
    };
    let has = |v: &str| v.split('|').any(|c| !c.is_empty());
    let test = if let Some(n) = bare.strip_prefix('#') {
        if !n.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        match n.parse::<u64>() {
            Ok(n) if n > 0 => Test::Number(n),
            _ => return Ok(None),
        }
    } else {
        let Some((name, value)) = bare.split_once(':').filter(|(_, v)| has(v)) else {
            return Ok(None);
        };
        match name {
            "author" => Test::Author(qualifier_needles(value)),
            "repo" => Test::Repo(qualifier_needles(value)),
            "org" => Test::Org(qualifier_needles(value)),
            "is" => Test::Is(
                value
                    .split('|')
                    .filter(|v| !v.is_empty())
                    .map(|v| {
                        IS.iter()
                            .find(|k| **k == v)
                            .copied()
                            .ok_or_else(|| format!("unknown `is:{v}`; use is:{}", IS.join("|")))
                    })
                    .collect::<Result<_, _>>()?,
            ),
            "since" => Test::Since(since(value, now_ms)?),
            _ => return Ok(None),
        }
    };
    Ok(Some(Qualifier { test, negate }))
}

impl Test {
    /// How many values it holds.
    fn choices(&self) -> usize {
        match self {
            Self::Author(v) | Self::Repo(v) | Self::Org(v) => v.len(),
            Self::Is(v) => v.len(),
            Self::Number(_) | Self::Since(_) => 1,
        }
    }
}

/// The most hits a search returns; `Found::total` counts them all.
pub const LIMIT: usize = 200;

/// The most qualifiers, with each value between `|` as one. Each becomes
/// a part of the SQL, which SQLite refuses past 1,000 levels (#1022).
pub const MAX_CHOICES: usize = 200;

/// At most this many terms count; the rest of the input is ignored.
pub const MAX_TERMS: usize = 16;
/// A longer term is cut to this many characters.
pub const MAX_TERM_CHARS: usize = 100;

/// Characters of context shown before the first match.
const BEFORE: usize = 30;
/// Characters a snippet shows at most.
const WINDOW: usize = 120;

/// One typed term as the two indexes read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    /// The term as typed, in lower case: the snippet looks for it.
    pub text: String,
    /// A quoted prefix query for the word index; `None` when the term has
    /// no letter or digit (the index has no word for it).
    pub words: Option<String>,
    /// A quoted query for the trigram index; `None` under 3 characters.
    pub trigram: Option<String>,
}

/// The terms of `input`, each quoted for FTS5. Empty when nothing in it
/// can match.
pub fn terms(input: &str) -> Vec<Term> {
    input
        .split_whitespace()
        .filter_map(|raw| {
            let raw: String = raw.chars().take(MAX_TERM_CHARS).collect();
            let quoted = format!("\"{}\"", raw.replace('"', "\"\""));
            let words = raw
                .chars()
                .any(char::is_alphanumeric)
                .then(|| format!("{quoted}*"));
            let trigram = (raw.chars().count() >= 3).then_some(quoted);
            (words.is_some() || trigram.is_some()).then(|| Term {
                text: raw.to_lowercase(),
                words,
                trigram,
            })
        })
        .take(MAX_TERMS)
        .collect()
}

/// Which text of a PR matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Title,
    Body,
    /// A review comment; `Hit::by` names its author.
    Comment,
    /// One of the PR's commit messages; `Hit::oid` names the commit.
    Commit,
}

/// A run of snippet text; `hit` marks the matched part. Host text, cleaned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub text: String,
    pub hit: bool,
}

/// A window of the text around the match. `cut_start` and `cut_end`
/// say the text goes on before or after it: each front-end marks that
/// with its own ellipsis (the TUI's icon set has an ascii one).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snippet {
    pub parts: Vec<Part>,
    pub cut_start: bool,
    pub cut_end: bool,
}

impl Snippet {
    /// The text, with `ellipsis` where it was cut.
    pub fn text(&self, ellipsis: &str) -> String {
        let mut out = String::new();
        if self.cut_start {
            out.push_str(ellipsis);
        }
        out.extend(self.parts.iter().map(|p| p.text.as_str()));
        if self.cut_end {
            out.push_str(ellipsis);
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub pr: PrSummary,
    /// `None` when no single index holds every term (each matched in a
    /// different way): the title then stands for the PR.
    pub field: Option<Field>,
    /// Around the match; empty when no term shows as typed.
    pub snippet: Snippet,
    /// Every term matched as a word or word prefix in the title or body.
    /// These hits come first; the rest matched some term only inside a
    /// word, or only in a comment.
    pub words: bool,
    /// The author of the comment the snippet is from, cleaned host text.
    pub by: Option<String>,
    /// The commit whose message the snippet is from.
    pub oid: Option<String>,
    /// When gic read the text this hit rests on (#693). A title or a body
    /// is as old as the PR row. A comment or a commit message is as old as
    /// the last detail read: a list sync moves the row's time and reads
    /// no comment. So a hit whose snippet is from one, or whose title and
    /// body do not hold every term, has the detail read's time.
    pub read_at_ms: i64,
}

/// A landed commit whose headline holds every term.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitHit {
    /// `owner/name`, cleaned host text.
    pub repo: String,
    pub oid: String,
    /// Cleaned host text.
    pub headline: String,
    pub snippet: Snippet,
    /// The stored PR link, including whether it is known.
    pub pr: crate::landed::PrLink,
    /// The commit's author, cleaned host text.
    pub author: Option<String>,
    /// Its PR's author (cleaned host text) and the account's kind, when
    /// the landed sync read the PR (NEX-162, NEX-376): who `:landed` and
    /// `author:` name. `None`: not read.
    pub pr_author: Option<(Option<String>, gic_proto::AuthorKind)>,
    /// The PR author's tie to the repo, verbatim; `None`: not
    /// known, or no PR.
    pub pr_author_association: Option<String>,
    pub landed_at_ms: i64,
    /// Every term matched as a word or word prefix.
    pub words: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// Best first, at most the limit asked for.
    pub hits: Vec<Hit>,
    /// Every PR that matched.
    pub total: usize,
    /// Landed commits, best first, at most the limit asked for.
    pub commits: Vec<CommitHit>,
    /// Every landed commit that matched.
    pub commits_total: usize,
    /// PRs that matched and the scope hides, by their repo or their author
    /// (NEX-325, NEX-320): not in `hits` or `total`.
    pub outside: usize,
    /// Landed commits that matched and the scope hides.
    pub commits_outside: usize,
    /// How old what it read is. Set by the session, which knows the
    /// sections and my world, from before the search reads.
    pub age: Age,
}

/// How old what a search reads is (doc 73, rule 11): the PRs of the
/// sections and the landed commits of my world. A PR in no section says
/// its own read on its row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Age {
    /// The oldest last good sync of all that was ever read; `None`: nothing
    /// was. Never newer than the oldest data.
    pub oldest_ms: Option<i64>,
    /// The sections, `:next`'s searches too, and those synced once.
    pub sections: usize,
    pub synced: usize,
    /// My world's repos, those whose landings were never read, and those
    /// whose last landed sync failed.
    pub repos: usize,
    pub unread: usize,
    pub failing: usize,
}

/// Where the terms show in a PR: the title when one is in it, else the
/// body, as a window around the first match with every term marked.
/// Found in the text, not the index: FTS5's `snippet()` reads each body
/// again and took 30 to 70 ms for 200 rows. `None` when no term shows as
/// typed (a word that differs by accents, say): the title stands in.
pub fn snippet(title: &str, body: &str, terms: &[Term]) -> (Option<Field>, Snippet) {
    let needles = needles(terms);
    if let Some(parts) = window(title, &needles) {
        return (Some(Field::Title), parts);
    }
    match window(&without_tags(body), &needles) {
        Some(parts) => (Some(Field::Body), parts),
        None => (None, Snippet::default()),
    }
}

/// A window of a body or comment around the first term in it, if one
/// shows.
pub fn snippet_of(text: &str, terms: &[Term]) -> Option<Snippet> {
    window(&without_tags(text), &needles(terms))
}

/// `text` without HTML tags (`<p>`, `</summary>`, `<a href="…">`), each
/// one a space: bot bodies are full of them, and a snippet showed
/// `<details> <summary>` (NEX-194). Comments (`<!-- … -->`) stay: hidden
/// text is shown as hidden, never as if it were visible. A `<` that
/// starts no tag (`a < b`, `Vec<T>`) stays too.
fn without_tags(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('<') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let name = after.strip_prefix('/').unwrap_or(after);
        // `Vec<T>`: right after a word, an opening `<` is code, not a tag.
        let after_word = rest[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        // A closing tag often follows a word (`notes</summary>`).
        let closing = after.starts_with('/');
        let starts_tag =
            (closing || !after_word) && name.starts_with(|c: char| c.is_ascii_alphabetic());
        let end = after
            .char_indices()
            .take_while(|&(_, c)| c != '<' && c != '\n')
            .find(|&(_, c)| c == '>')
            .map(|(j, _)| j);
        match end.filter(|_| starts_tag) {
            Some(j) => {
                if !out.is_empty() && !out.ends_with(char::is_whitespace) {
                    out.push(' ');
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.trim().to_owned().into()
}

/// Each term and, for `refresh_token`, its words: the index split them.
fn needles(terms: &[Term]) -> Vec<Vec<char>> {
    let mut needles: Vec<Vec<char>> = Vec::new();
    for t in terms {
        needles.push(t.text.chars().collect());
        let words: Vec<&str> = t
            .text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        // `refresh_token` has two words; `release?` one that is not the
        // term: the index matched the word without the `?` (NEX-194).
        if words.len() > 1 || words.first().is_some_and(|w| *w != t.text) {
            needles.extend(words.iter().map(|w| w.chars().collect()));
        }
    }
    needles
}

fn window(text: &str, needles: &[Vec<char>]) -> Option<Snippet> {
    let chars: Vec<char> = text.chars().collect();
    // One lower-case char per char, so positions stay the same.
    let low: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let find = |n: &[char], from: usize| -> Option<usize> {
        (from..=low.len().checked_sub(n.len())?).find(|&i| low[i..i + n.len()] == *n)
    };
    let first = needles.iter().filter_map(|n| find(n, 0)).min()?;
    let start = first.saturating_sub(BEFORE);
    let end = (start + WINDOW).min(chars.len());
    // Every match inside the window, merged where they touch.
    let mut marks: Vec<(usize, usize)> = Vec::new();
    for n in needles.iter().filter(|n| !n.is_empty()) {
        let mut at = start;
        while let Some(i) = find(n, at).filter(|&i| i < end) {
            marks.push((i, (i + n.len()).min(end)));
            at = i + n.len();
        }
    }
    marks.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in marks {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let mut parts = Vec::new();
    let push = |from: usize, to: usize, hit: bool, parts: &mut Vec<Part>| {
        if from < to {
            let raw = crate::text::clean(&chars[from..to].iter().collect::<String>());
            let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            // Keep the space at a cut: `the token` must not read `thetoken`.
            let text = match (
                raw.starts_with(char::is_whitespace),
                raw.ends_with(char::is_whitespace),
            ) {
                _ if text.is_empty() => " ".to_owned(),
                (true, true) => format!(" {text} "),
                (true, false) => format!(" {text}"),
                (false, true) => format!("{text} "),
                (false, false) => text,
            };
            parts.push(Part { text, hit });
        }
    };
    let mut at = start;
    for (a, b) in merged {
        push(at, a, false, &mut parts);
        push(a, b, true, &mut parts);
        at = b;
    }
    push(at, end, false, &mut parts);
    Some(Snippet {
        parts,
        cut_start: start > 0,
        cut_end: end < chars.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(input: &str) -> Vec<Option<String>> {
        terms(input).into_iter().map(|t| t.words).collect()
    }

    fn trigrams(input: &str) -> Vec<Option<String>> {
        terms(input).into_iter().map(|t| t.trigram).collect()
    }

    /// Typed FTS5 syntax is text: every term is one quoted phrase.
    #[test]
    fn every_term_is_quoted() {
        assert_eq!(
            words(r#"token OR "a NEAR(b) title:x"#),
            [
                Some(r#""token"*"#.into()),
                Some(r#""OR"*"#.into()),
                Some(r#""""a"*"#.into()),
                Some(r#""NEAR(b)"*"#.into()),
                Some(r#""title:x"*"#.into()),
            ]
        );
        assert_eq!(trigrams("gh token")[0], None, "under 3 characters");
        assert_eq!(trigrams("gh token")[1], Some(r#""token""#.into()));
    }

    /// A term with no letter or digit has no word; one under 3 characters
    /// has no trigram either, and is dropped.
    #[test]
    fn terms_that_cannot_match_are_dropped() {
        assert!(terms("").is_empty());
        assert!(terms("  \t ").is_empty());
        assert!(terms("-- **").is_empty());
        let t = terms("+++");
        assert_eq!(t.len(), 1);
        assert_eq!(
            (t[0].words.as_deref(), t[0].trigram.as_deref()),
            (None, Some(r#""+++""#))
        );
    }

    /// NEX-159: only the known names are qualifiers; every other word
    /// stays a quoted term, `-` included.
    #[test]
    fn qualifiers_are_known_names_and_the_rest_are_terms() {
        let q = Query::parse(
            "token -author:lena repo:a|b #12 -is:draft since:2h title:x --json -x",
            10_000_000,
        )
        .unwrap();
        let texts: Vec<&str> = q.terms.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["token", "title:x", "--json", "-x"]);
        assert_eq!(
            q.qualifiers,
            [
                Qualifier {
                    test: Test::Author(vec![Needle {
                        text: "lena".into(),
                        case_sensitive: false
                    }]),
                    negate: true,
                },
                Qualifier {
                    test: Test::Repo(vec![
                        Needle {
                            text: "a".into(),
                            case_sensitive: false
                        },
                        Needle {
                            text: "b".into(),
                            case_sensitive: false
                        },
                    ]),
                    negate: false,
                },
                Qualifier {
                    test: Test::Number(12),
                    negate: false,
                },
                Qualifier {
                    test: Test::Is(vec!["draft"]),
                    negate: true,
                },
                Qualifier {
                    test: Test::Since(10_000_000 - 2 * 3_600_000),
                    negate: false,
                },
            ]
        );
        assert_eq!(q.terms[1].words.as_deref(), Some(r#""title:x"*"#));
        assert!(
            Query::parse("author: #x #0", 0)
                .unwrap()
                .qualifiers
                .is_empty()
        );
        assert!(
            Query::parse("is:ready", 0)
                .unwrap_err()
                .contains("is:pr|commit")
        );
        assert!(Query::parse("since:last", 0).is_err());
        assert!(Query::parse("author:lena", 0).unwrap().terms.is_empty());
    }

    /// #1022: 40,000 values ended as a cache error with wrong advice.
    #[test]
    fn too_many_qualifiers_are_a_clear_error() {
        let values = |n: usize| format!("repo:{}", vec!["a"; n].join("|"));
        assert!(Query::parse(&values(MAX_CHOICES), 0).is_ok());
        assert!(Query::parse(&"#1 ".repeat(MAX_CHOICES), 0).is_ok());
        for bad in [
            values(MAX_CHOICES + 1),
            "#1 ".repeat(MAX_CHOICES + 1),
            format!("{} author:x", values(MAX_CHOICES)),
        ] {
            let e = Query::parse(&bad, 0).unwrap_err();
            assert!(e.starts_with("too many qualifiers"), "{e}");
        }
    }

    #[test]
    fn terms_are_bounded() {
        assert_eq!(terms(&"ab ".repeat(100)).len(), MAX_TERMS);
        let long = "x".repeat(500);
        let t = &terms(&long)[0];
        assert_eq!(t.trigram.as_ref().unwrap().len(), MAX_TERM_CHARS + 2);
    }

    fn shown(s: &Snippet) -> String {
        let marked = Snippet {
            parts: s
                .parts
                .iter()
                .map(|p| Part {
                    text: if p.hit {
                        format!("[{}]", p.text)
                    } else {
                        p.text.clone()
                    },
                    hit: p.hit,
                })
                .collect(),
            ..s.clone()
        };
        marked.text("...")
    }

    /// The title when a term is in it, else a window of the body, with
    /// each term marked in any case; host text is cleaned.
    #[test]
    fn a_snippet_marks_the_terms_where_they_show() {
        let t = terms("token Refresh");
        let (field, parts) = snippet("Fix Token refresh", "body", &t);
        assert_eq!(field, Some(Field::Title));
        assert_eq!(shown(&parts), "Fix [Token] [refresh]");
        let body = format!(
            "{} the\ntoken\u{1b}[31m path {}",
            "x ".repeat(40),
            "y ".repeat(80)
        );
        let (field, parts) = snippet("Session cleanup", &body, &t);
        assert_eq!(field, Some(Field::Body));
        let s = shown(&parts);
        assert!(s.starts_with("...") && s.ends_with("..."), "cut: {s}");
        assert!(s.contains(" the [token] [31m path "), "{s}");
        assert!(parts.parts.iter().all(|p| !p.text.contains('\u{1b}')));
    }

    /// NEX-194: a body snippet shows text, not HTML tags; a comment and
    /// a `<` that starts no tag stay. A term with punctuation (`release?`)
    /// still finds its word, as the index did.
    #[test]
    fn a_snippet_shows_text_not_tags_and_finds_a_word_with_punctuation() {
        let body = "<details> <summary>Release notes</summary> <p><em>Sourced from \
                    <a href=\"https://example.com/x\">dep</a></em></p>";
        let (field, parts) = snippet("Bump dep", body, &terms("release"));
        assert_eq!(field, Some(Field::Body));
        assert_eq!(shown(&parts), "[Release] notes Sourced from dep");
        let (_, parts) = snippet(
            "Bump dep",
            "a <!-- note --> if a < b, Vec<T>",
            &terms("note"),
        );
        assert_eq!(shown(&parts), "a <!-- [note] --> if a < b, Vec<T>");
        let (field, parts) = snippet("Fix it", "the release notes", &terms("release?"));
        assert_eq!(field, Some(Field::Body));
        assert_eq!(shown(&parts), "the [release] notes");
    }

    /// `refresh_token` also marks `refresh-token`: the index matched its
    /// words. No term shown: no field.
    #[test]
    fn a_snippet_finds_the_words_of_an_identifier() {
        let (_, parts) = snippet("Rename refresh-token", "", &terms("refresh_token"));
        assert_eq!(shown(&parts), "Rename [refresh]-[token]");
        assert_eq!(
            snippet("Café", "", &terms("cafe")),
            (None, Snippet::default())
        );
        let (_, whole) = snippet("Fix it", "", &terms("fix"));
        assert!(!whole.cut_start && !whole.cut_end, "a short title is whole");
    }
}
