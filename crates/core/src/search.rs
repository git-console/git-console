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

use crate::cache::PrSummary;

/// The most hits a search returns; `Found::total` counts them all.
pub const LIMIT: usize = 200;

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
    /// The PR it landed through, if GitHub named one.
    pub pr: Option<u64>,
    pub author: Option<String>,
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
}

/// Where the terms show in a PR: the title when one is in it, else the
/// body, as a window around the first match with every term marked.
/// Found in the text, not the index: FTS5's `snippet()` reads each body
/// again and took 30 to 70 ms for 200 rows. `None` when no term shows as
/// typed (a word that differs by accents, say): the title stands in.
pub fn snippet(title: &str, body: &str, terms: &[Term]) -> (Option<Field>, Snippet) {
    let needles = needles(terms);
    for (field, text) in [(Field::Title, title), (Field::Body, body)] {
        if let Some(parts) = window(text, &needles) {
            return (Some(field), parts);
        }
    }
    (None, Snippet::default())
}

/// A window of one text around the first term in it, if one shows.
pub fn snippet_of(text: &str, terms: &[Term]) -> Option<Snippet> {
    window(text, &needles(terms))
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
        if words.len() > 1 {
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
