//! The `/` filter over a list of PRs (NEX-41).
//!
//! Local and in memory: it never asks the host or the cache. Research
//! (`docs/research/engineering/17-command-bar-filter-ux.md`): substring by
//! default, as lazygit chose after users found fuzzy matching too loose.
//!
//! - Terms are split on spaces; every term must match.
//! - Smart case: a term with an upper-case letter matches case; otherwise
//!   case is ignored.
//! - A plain term matches the title, `owner/repo`, `#number`, the author or
//!   a label.
//! - `author:` (or `@`), `repo:` and `label:` match one field; `is:draft`,
//!   `is:open`, `is:closed`, `is:merged` and `is:bot` match a state.
//! - `-term` excludes.
//! - An unknown `name:` prefix is an error, not a silent literal.

use ngt_proto::PrState;

use crate::cache::PrSummary;

/// A parsed filter. `Filter::default()` matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    terms: Vec<Term>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    field: Field,
    /// Lower-cased unless `case_sensitive`.
    text: String,
    case_sensitive: bool,
    negate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Any,
    Author,
    Repo,
    Label,
    Is(Is),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Is {
    Draft,
    Open,
    Closed,
    Merged,
    Bot,
}

impl Filter {
    /// Parse a filter line. The error is one short line for the input.
    pub fn parse(line: &str) -> Result<Self, String> {
        let mut terms = Vec::new();
        for word in line.split_whitespace() {
            let (negate, word) = match word.strip_prefix('-') {
                Some(rest) if !rest.is_empty() => (true, rest),
                _ => (false, word),
            };
            let (field, text) = if let Some(rest) = word.strip_prefix('@').filter(|r| !r.is_empty())
            {
                (Field::Author, rest)
            } else if let Some((name, value)) = word.split_once(':').filter(|(n, v)| {
                !n.is_empty() && !v.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase())
            }) {
                match name {
                    "author" => (Field::Author, value),
                    "repo" => (Field::Repo, value),
                    "label" => (Field::Label, value),
                    "is" => (
                        Field::Is(match value {
                            "draft" => Is::Draft,
                            "open" => Is::Open,
                            "closed" => Is::Closed,
                            "merged" => Is::Merged,
                            "bot" => Is::Bot,
                            _ => {
                                return Err(format!(
                                    "unknown `is:{value}`; use is:draft, open, closed, merged or bot"
                                ));
                            }
                        }),
                        value,
                    ),
                    _ => {
                        return Err(format!(
                            "unknown filter `{name}:`; use author:, repo:, label: or is:"
                        ));
                    }
                }
            } else {
                (Field::Any, word)
            };
            let case_sensitive = text.chars().any(char::is_uppercase);
            terms.push(Term {
                field,
                text: if case_sensitive {
                    text.to_owned()
                } else {
                    text.to_lowercase()
                },
                case_sensitive,
                negate,
            });
        }
        Ok(Self { terms })
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    pub fn matches(&self, pr: &PrSummary) -> bool {
        self.terms.iter().all(|t| t.matches(pr) != t.negate)
    }

    /// The texts a view may highlight in a row: positive text terms, with
    /// whether case matters.
    pub fn highlights(&self) -> Vec<(&str, bool)> {
        self.terms
            .iter()
            .filter(|t| !t.negate && !matches!(t.field, Field::Is(_)))
            .map(|t| (t.text.as_str(), t.case_sensitive))
            .collect()
    }
}

impl Term {
    fn matches(&self, pr: &PrSummary) -> bool {
        let has = |s: &str| {
            if self.case_sensitive {
                s.contains(&self.text)
            } else {
                s.to_lowercase().contains(&self.text)
            }
        };
        let author = || pr.author_login.as_deref().is_some_and(has);
        let label = || pr.labels.iter().any(|l| has(&l.name));
        match self.field {
            Field::Any => {
                has(&pr.title)
                    || has(&pr.pr_ref.full_name)
                    || has(&format!("#{}", pr.id.number))
                    || author()
                    || label()
            }
            Field::Author => author(),
            Field::Repo => has(&pr.pr_ref.full_name),
            Field::Label => label(),
            Field::Is(Is::Draft) => pr.is_draft,
            Field::Is(Is::Open) => pr.state == PrState::Open,
            Field::Is(Is::Closed) => pr.state == PrState::Closed,
            Field::Is(Is::Merged) => pr.state == PrState::Merged,
            Field::Is(Is::Bot) => pr.author_is_bot,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::Label;
    use ngt_proto::{Host, PrId, PrRef};

    fn pr(repo: &str, number: u64, title: &str, author: &str, labels: &[&str]) -> PrSummary {
        PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: repo.into(),
                number,
            },
            title: title.into(),
            author_login: Some(author.into()),
            author_is_bot: author.ends_with("[bot]"),
            state: PrState::Open,
            is_draft: false,
            labels: labels
                .iter()
                .map(|l| Label {
                    name: (*l).into(),
                    color: "000000".into(),
                })
                .collect(),
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            fetched_at_ms: 0,
            details: None,
            seen_ms: None,
        }
    }

    fn rows() -> Vec<PrSummary> {
        vec![
            pr("org/api", 12, "Fix token refresh race", "lena", &["bug"]),
            pr("org/web", 34, "Add dark mode", "mkoenig", &["ui", "wip"]),
            pr("org/api", 56, "Bump serde", "dependabot[bot]", &["deps"]),
        ]
    }

    fn hits(line: &str) -> Vec<u64> {
        let f = Filter::parse(line).unwrap();
        rows()
            .iter()
            .filter(|p| f.matches(p))
            .map(|p| p.id.number)
            .collect()
    }

    #[test]
    fn plain_terms_match_any_field_and_all_must_match() {
        assert_eq!(hits(""), [12, 34, 56]);
        assert_eq!(hits("token"), [12]);
        assert_eq!(hits("api"), [12, 56], "repo");
        assert_eq!(hits("#34"), [34], "number");
        assert_eq!(hits("lena"), [12], "author");
        assert_eq!(hits("wip"), [34], "label");
        assert_eq!(hits("api bump"), [56], "every term");
    }

    #[test]
    fn smart_case() {
        assert_eq!(hits("fix"), [12]);
        assert_eq!(hits("Fix"), [12]);
        assert_eq!(hits("FIX"), Vec::<u64>::new(), "upper case matches case");
    }

    #[test]
    fn fields_negation_and_states() {
        assert_eq!(hits("author:lena"), [12]);
        assert_eq!(hits("@mkoenig"), [34]);
        assert_eq!(hits("repo:web"), [34]);
        assert_eq!(hits("label:bug"), [12]);
        assert_eq!(hits("-label:wip"), [12, 56]);
        assert_eq!(hits("-api"), [34]);
        assert_eq!(hits("is:bot"), [56]);
        assert_eq!(hits("-is:bot api"), [12]);
        // "api" is not in lena's name, so author: does not look at the title.
        assert_eq!(hits("author:api"), Vec::<u64>::new());
    }

    #[test]
    fn unknown_prefixes_are_errors_and_odd_input_is_text() {
        assert!(
            Filter::parse("state:open")
                .unwrap_err()
                .contains("unknown filter `state:`")
        );
        assert!(Filter::parse("is:ready").unwrap_err().contains("is:ready"));
        // Not a prefix: text with a colon, a lone dash, an empty value.
        assert!(Filter::parse("fix(api): race").is_ok());
        assert!(Filter::parse("- author:").is_ok());
        assert_eq!(hits("Fix: "), Vec::<u64>::new());
    }

    #[test]
    fn highlights_are_the_positive_text_terms() {
        let f = Filter::parse("Token -wip @lena is:draft").unwrap();
        assert_eq!(f.highlights(), [("Token", true), ("lena", false)]);
    }
}
