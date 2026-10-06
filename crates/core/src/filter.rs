//! The `/` filter over a list of PRs (NEX-41, NEX-159).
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
//! - `author:` (or `@`), `repo:`, `org:` (the owner in `owner/repo`) and
//!   `label:` match one field; `is:draft`, `is:open`, `is:closed`,
//!   `is:merged`, `is:bot` and `is:conflict` match a state; `ci:` and
//!   `review:` match the state the list shows (NEX-159).
//! - `|` inside a term is OR (`repo:api|web`, as in fzf; NEX-159).
//! - `-term` excludes.
//! - A value ngt does not know (CI not read, a merge check GitHub has not
//!   finished) matches neither a term nor its negation: `-is:conflict`
//!   never shows a PR as free of conflicts when that is not known, and
//!   `-ci:fail` never shows unknown CI as "not failing". `ci:unknown` and
//!   `review:unknown` find such rows.
//! - An unknown `name:` prefix or value is an error, not a silent literal.

use ngt_proto::{CiState, Mergeable, PrState, ReviewDecision};

use crate::cache::PrSummary;
use crate::ci::CiNow;
use crate::review::ReviewNow;

/// The field names, in help order (NEX-159).
pub const FIELDS: &[&str] = &["author", "repo", "org", "label", "is", "ci", "review"];
/// The values of `is:`.
pub const IS: &[&str] = &["draft", "open", "closed", "merged", "bot", "conflict"];
/// The values of `ci:`.
pub const CI: &[&str] = &["fail", "pass", "pending", "none", "unknown"];
/// The values of `review:`.
pub const REVIEW: &[&str] = &["approved", "changes", "required", "unknown"];

/// A parsed filter. `Filter::default()` matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    terms: Vec<Term>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    test: Test,
    negate: bool,
}

/// What one term tests; each holds its `|` choices.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Test {
    Text(Field, Vec<Needle>),
    Is(Vec<Is>),
    Ci(Vec<Ci>),
    Review(Vec<Review>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Needle {
    /// Lower-cased unless `case_sensitive`.
    text: String,
    case_sensitive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Any,
    Author,
    Repo,
    Org,
    Label,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Is {
    Draft,
    Open,
    Closed,
    Merged,
    Bot,
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ci {
    Fail,
    Pass,
    Pending,
    None,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Review {
    Approved,
    Changes,
    Required,
    Unknown,
}

/// Parse each `|` choice of `value` with `one`. An unknown choice is an
/// error that names it and the values the field takes.
fn choices<T>(
    name: &str,
    value: &str,
    known: &[&str],
    one: impl Fn(&str) -> Option<T>,
) -> Result<Vec<T>, String> {
    value
        .split('|')
        .filter(|v| !v.is_empty())
        .map(|v| {
            one(v).ok_or_else(|| format!("unknown `{name}:{v}`; use {name}:{}", known.join("|")))
        })
        .collect()
}

fn needles(value: &str) -> Vec<Needle> {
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

/// `value` has a choice that is not empty (`a|` has one, `|` none).
fn has_choice(value: &str) -> bool {
    value.split('|').any(|v| !v.is_empty())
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
            let test = if let Some(rest) = word.strip_prefix('@').filter(|r| has_choice(r)) {
                Test::Text(Field::Author, needles(rest))
            } else if let Some((name, value)) = word.split_once(':').filter(|(n, v)| {
                !n.is_empty() && has_choice(v) && n.bytes().all(|b| b.is_ascii_lowercase())
            }) {
                field(name, value)?
            } else if has_choice(word) {
                Test::Text(Field::Any, needles(word))
            } else {
                // Only bars: the text itself.
                Test::Text(
                    Field::Any,
                    vec![Needle {
                        text: word.to_owned(),
                        case_sensitive: false,
                    }],
                )
            };
            terms.push(Term { test, negate });
        }
        Ok(Self { terms })
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Whether the row passes every term, as of `now_ms` (CI history may
    /// have expired, NEX-75). A term whose answer is not known fails,
    /// negated or not.
    pub fn matches(&self, pr: &PrSummary, now_ms: i64) -> bool {
        self.terms
            .iter()
            .all(|t| t.test.check(pr, now_ms) == Some(!t.negate))
    }

    /// The texts a view may highlight in a row: positive text terms, with
    /// whether case matters.
    pub fn highlights(&self) -> Vec<(&str, bool)> {
        self.terms
            .iter()
            .filter(|t| !t.negate)
            .flat_map(|t| match &t.test {
                Test::Text(_, needles) => needles.as_slice(),
                Test::Is(_) | Test::Ci(_) | Test::Review(_) => &[],
            })
            .map(|n| (n.text.as_str(), n.case_sensitive))
            .collect()
    }
}

/// The test of `name:value`.
fn field(name: &str, value: &str) -> Result<Test, String> {
    Ok(match name {
        "author" => Test::Text(Field::Author, needles(value)),
        "repo" => Test::Text(Field::Repo, needles(value)),
        "org" => Test::Text(Field::Org, needles(value)),
        "label" => Test::Text(Field::Label, needles(value)),
        "is" => Test::Is(choices(name, value, IS, |v| {
            Some(match v {
                "draft" => Is::Draft,
                "open" => Is::Open,
                "closed" => Is::Closed,
                "merged" => Is::Merged,
                "bot" => Is::Bot,
                "conflict" => Is::Conflict,
                _ => return None,
            })
        })?),
        "ci" => Test::Ci(choices(name, value, CI, |v| {
            Some(match v {
                "fail" => Ci::Fail,
                "pass" => Ci::Pass,
                "pending" => Ci::Pending,
                "none" => Ci::None,
                "unknown" => Ci::Unknown,
                _ => return None,
            })
        })?),
        "review" => Test::Review(choices(name, value, REVIEW, |v| {
            Some(match v {
                "approved" => Review::Approved,
                "changes" => Review::Changes,
                "required" => Review::Required,
                "unknown" => Review::Unknown,
                _ => return None,
            })
        })?),
        _ => {
            let names: Vec<String> = FIELDS.iter().map(|f| format!("{f}:")).collect();
            return Err(format!(
                "unknown filter `{name}:`; use {}",
                names.join(", ")
            ));
        }
    })
}

/// `|`: true when a choice is true; else unknown when a choice is unknown.
fn any(answers: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    let mut out = Some(false);
    for a in answers {
        match a {
            Some(true) => return Some(true),
            None => out = None,
            Some(false) => {}
        }
    }
    out
}

impl Test {
    /// `None`: the row's value is not known.
    fn check(&self, pr: &PrSummary, now_ms: i64) -> Option<bool> {
        match self {
            Self::Text(field, needles) => Some(needles.iter().any(|n| n.in_field(*field, pr))),
            Self::Is(values) => any(values.iter().map(|v| is(*v, pr))),
            Self::Ci(values) => {
                let ci = pr.details.as_ref().map(|d| d.ci(now_ms));
                any(values.iter().map(|v| ci_is(*v, ci)))
            }
            Self::Review(values) => {
                let review = pr
                    .details
                    .as_ref()
                    .map_or(ReviewNow::Unknown, |d| d.review_now());
                any(values.iter().map(|v| review_is(*v, review)))
            }
        }
    }
}

impl Needle {
    fn has(&self, s: &str) -> bool {
        if self.case_sensitive {
            s.contains(&self.text)
        } else {
            s.to_lowercase().contains(&self.text)
        }
    }

    fn in_field(&self, field: Field, pr: &PrSummary) -> bool {
        let author = || pr.author_login.as_deref().is_some_and(|a| self.has(a));
        let label = || pr.labels.iter().any(|l| self.has(&l.name));
        match field {
            Field::Any => {
                self.has(&pr.title)
                    || self.has(&pr.pr_ref.full_name)
                    || self.has(&format!("#{}", pr.id.number))
                    || author()
                    || label()
            }
            Field::Author => author(),
            Field::Repo => self.has(&pr.pr_ref.full_name),
            Field::Org => pr
                .pr_ref
                .full_name
                .split_once('/')
                .is_some_and(|(owner, _)| self.has(owner)),
            Field::Label => label(),
        }
    }
}

fn is(value: Is, pr: &PrSummary) -> Option<bool> {
    Some(match value {
        Is::Draft => pr.is_draft,
        Is::Open => pr.state == PrState::Open,
        Is::Closed => pr.state == PrState::Closed,
        Is::Merged => pr.state == PrState::Merged,
        Is::Bot => pr.author_is_bot,
        // As the list marks it (NEX-160): only an open PR conflicts.
        Is::Conflict if pr.state != PrState::Open => false,
        Is::Conflict => match pr.details.as_ref().and_then(|d| d.mergeable) {
            Some((Mergeable::Conflicting, _)) => true,
            Some((Mergeable::Mergeable, _)) => false,
            // GitHub still checks, or ngt did not read it for this head.
            Some((Mergeable::Unknown, _)) | None => return None,
        },
    })
}

/// The CI the list shows (`PrDetailsView::ci`), never the stored field.
fn ci_is(value: Ci, ci: Option<CiNow>) -> Option<bool> {
    let known = match ci {
        None | Some(CiNow::Unknown(_)) => return (value == Ci::Unknown).then_some(true),
        Some(CiNow::Known(state)) => state,
    };
    Some(match value {
        Ci::Unknown => false,
        Ci::None => known.is_none(),
        Ci::Pass => known == Some(CiState::Success),
        Ci::Fail => matches!(known, Some(CiState::Failure | CiState::Error)),
        // Workflows that wait for approval: their checks did not run yet
        // (NEX-89).
        Ci::Pending => matches!(known, Some(CiState::Pending | CiState::Expected)),
    })
}

/// The review state the list shows (NEX-151). With no decision from
/// GitHub, what reviewers said counts, as `:next` reads it (NEX-168),
/// and whether a review is required is not known: GitHub also gave no
/// decision where a ruleset asks for an approval.
fn review_is(value: Review, review: ReviewNow) -> Option<bool> {
    use ReviewDecision as D;
    match review {
        ReviewNow::Unknown => (value == Review::Unknown).then_some(true),
        ReviewNow::Decision(d) => Some(matches!(
            (value, d),
            (Review::Approved, D::Approved)
                | (Review::Changes, D::ChangesRequested)
                | (Review::Required, D::ReviewRequired)
        )),
        ReviewNow::NoDecision(o) => match value {
            Review::Unknown => Some(false),
            Review::Changes => Some(o.changes_requested > 0),
            Review::Approved => Some(o.approved > 0 && o.changes_requested == 0),
            Review::Required => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{Label, PrDetailsView};
    use crate::ci::{DAY_MS, Retention};
    use crate::review::Opinions;
    use ngt_proto::{Host, PrId, PrRef};

    const NOW: i64 = 400 * DAY_MS;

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

    /// Details as read for the head, an hour before `NOW`.
    fn details(
        ci: Option<CiState>,
        review: Option<ReviewDecision>,
        mergeable: Option<Mergeable>,
    ) -> PrDetailsView {
        PrDetailsView {
            review_decision: review,
            review_known: true,
            ci_state: ci,
            ci_known: true,
            ci_at_ms: NOW - 3_600_000,
            waiting: None,
            checking_waiting: false,
            head_at_ms: Some(NOW - 3_600_000),
            retention: Retention::default(),
            head_sha: Some("a".repeat(40)),
            base_ref: None,
            fetched_at_ms: NOW - 3_600_000,
            my_review: None,
            stack: None,
            read_by_viewer: None,
            opinions: None,
            size: None,
            mergeable: mergeable.map(|m| (m, NOW - 3_600_000)),
            areas: None,
        }
    }

    fn rows() -> Vec<PrSummary> {
        vec![
            pr("org/api", 12, "Fix token refresh race", "lena", &["bug"]),
            pr("org/web", 34, "Add dark mode", "mkoenig", &["ui", "wip"]),
            pr("org/api", 56, "Bump serde", "dependabot[bot]", &["deps"]),
        ]
    }

    fn hits_in(rows: &[PrSummary], line: &str) -> Vec<u64> {
        let f = Filter::parse(line).unwrap();
        rows.iter()
            .filter(|p| f.matches(p, NOW))
            .map(|p| p.id.number)
            .collect()
    }

    fn hits(line: &str) -> Vec<u64> {
        hits_in(&rows(), line)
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

    /// NEX-159: `org:` looks only at the owner; `repo:` at the whole name.
    #[test]
    fn org_matches_the_owner_only() {
        let mut rows = rows();
        rows.push(pr("api-team/tools", 78, "Lint", "lena", &[]));
        assert_eq!(hits_in(&rows, "org:org"), [12, 34, 56]);
        assert_eq!(hits_in(&rows, "org:api"), [78], "not the repo name");
        assert_eq!(hits_in(&rows, "repo:api"), [12, 56, 78]);
        assert_eq!(hits_in(&rows, "-org:org"), [78]);
        assert_eq!(hits_in(&rows, "org:API"), Vec::<u64>::new(), "smart case");
    }

    /// NEX-159: `|` is OR inside one term, also negated and in states.
    #[test]
    fn a_bar_is_or_inside_a_term() {
        assert_eq!(hits("repo:web|bump"), [34]);
        assert_eq!(hits("author:lena|mkoenig"), [12, 34]);
        assert_eq!(hits("@lena|mkoenig"), [12, 34]);
        assert_eq!(hits("-author:lena|mkoenig"), [56]);
        assert_eq!(hits("token|dark"), [12, 34], "plain terms");
        assert_eq!(hits("label:bug|deps api"), [12, 56], "terms still AND");
        assert_eq!(hits("is:bot|draft"), [56]);
        assert_eq!(hits("author:lena|"), [12], "an empty choice is dropped");
        assert_eq!(hits("|"), Vec::<u64>::new(), "only bars: the text");
        assert_eq!(
            Filter::parse("Token|dark").unwrap().highlights(),
            [("Token", true), ("dark", false)]
        );
        assert!(
            Filter::parse("is:draft|ready")
                .unwrap_err()
                .contains("is:ready")
        );
    }

    /// NEX-159: `ci:` reads the CI the list shows. No checks on a head
    /// older than the repo keeps CI history is unknown (NEX-75), and
    /// unknown CI matches neither `ci:x` nor `-ci:x`.
    #[test]
    fn ci_uses_the_shown_state_and_unknown_matches_no_side() {
        let mut rows = Vec::new();
        for (n, ci) in [
            (1, Some(CiState::Failure)),
            (2, Some(CiState::Error)),
            (3, Some(CiState::Success)),
            (4, Some(CiState::Pending)),
            (5, Some(CiState::Expected)),
            (6, None),
        ] {
            let mut p = pr("o/r", n, "t", "lena", &[]);
            p.details = Some(details(ci, None, None));
            rows.push(p);
        }
        // Not read at all, the answer did not say, and an old head whose
        // "no checks" may be deleted history.
        rows.push(pr("o/r", 7, "t", "lena", &[]));
        let mut not_said = pr("o/r", 8, "t", "lena", &[]);
        let mut d = details(Some(CiState::Success), None, None);
        d.ci_known = false;
        not_said.details = Some(d);
        rows.push(not_said);
        let mut expired = pr("o/r", 9, "t", "lena", &[]);
        let mut d = details(None, None, None);
        d.head_at_ms = Some(NOW - 2 * DAY_MS);
        expired.details = Some(d);
        rows.push(expired);

        assert_eq!(hits_in(&rows, "ci:fail"), [1, 2]);
        assert_eq!(hits_in(&rows, "ci:pass"), [3]);
        assert_eq!(hits_in(&rows, "ci:pending"), [4, 5]);
        assert_eq!(hits_in(&rows, "ci:none"), [6]);
        assert_eq!(hits_in(&rows, "ci:unknown"), [7, 8, 9]);
        assert_eq!(
            hits_in(&rows, "-ci:fail"),
            [3, 4, 5, 6],
            "unknown is hidden"
        );
        assert_eq!(hits_in(&rows, "-ci:unknown"), [1, 2, 3, 4, 5, 6]);
        assert_eq!(hits_in(&rows, "ci:fail|unknown"), [1, 2, 7, 8, 9]);
        assert_eq!(hits_in(&rows, "-ci:pass|pending"), [1, 2, 6]);
    }

    /// NEX-159: `review:` reads `review_now` (NEX-151). With no decision
    /// from GitHub, what reviewers said counts; whether a review is
    /// required is then unknown, so such a PR is in neither
    /// `review:required` nor `-review:required`.
    #[test]
    fn review_uses_the_shown_state_and_unknown_matches_no_side() {
        let mut rows = Vec::new();
        let with = |n, review, opinions: Option<Opinions>, known: bool| {
            let mut p = pr("o/r", n, "t", "lena", &[]);
            let mut d = details(Some(CiState::Success), review, None);
            d.opinions = opinions;
            d.review_known = known;
            p.details = Some(d);
            p
        };
        let said = |approved, changes_requested| {
            Some(Opinions {
                approved,
                changes_requested,
            })
        };
        rows.push(with(1, Some(ReviewDecision::Approved), None, true));
        rows.push(with(2, Some(ReviewDecision::ChangesRequested), None, true));
        rows.push(with(3, Some(ReviewDecision::ReviewRequired), None, true));
        rows.push(with(4, None, said(2, 0), true));
        rows.push(with(5, None, said(1, 1), true));
        rows.push(with(6, None, said(0, 0), true));
        rows.push(with(7, None, None, true));
        rows.push(with(8, Some(ReviewDecision::Approved), None, false));
        rows.push(pr("o/r", 9, "t", "lena", &[]));

        assert_eq!(hits_in(&rows, "review:approved"), [1, 4]);
        assert_eq!(hits_in(&rows, "review:changes"), [2, 5]);
        assert_eq!(hits_in(&rows, "review:required"), [3]);
        assert_eq!(hits_in(&rows, "review:unknown"), [7, 8, 9]);
        assert_eq!(hits_in(&rows, "-review:required"), [1, 2], "4-6 unknown");
        assert_eq!(hits_in(&rows, "-review:approved"), [2, 3, 5, 6]);
        assert_eq!(hits_in(&rows, "review:approved|changes"), [1, 2, 4, 5]);
        assert!(
            Filter::parse("review:none")
                .unwrap_err()
                .contains("review:approved|changes|required|unknown")
        );
    }

    /// NEX-159: `is:conflict` reads GitHub's `mergeable` for the head
    /// (NEX-160). Still checking, or not read: neither side. A closed PR
    /// does not conflict, as the list marks it.
    #[test]
    fn conflicts_come_from_the_stored_mergeable_and_unknown_matches_no_side() {
        let mut rows = Vec::new();
        for (n, m) in [
            (1, Some(Mergeable::Conflicting)),
            (2, Some(Mergeable::Mergeable)),
            (3, Some(Mergeable::Unknown)),
            (4, None),
        ] {
            let mut p = pr("o/r", n, "t", "lena", &[]);
            p.details = Some(details(None, None, m));
            rows.push(p);
        }
        rows.push(pr("o/r", 5, "t", "lena", &[]));
        let mut merged = pr("o/r", 6, "t", "lena", &[]);
        merged.state = PrState::Merged;
        merged.details = Some(details(None, None, Some(Mergeable::Conflicting)));
        rows.push(merged);

        assert_eq!(hits_in(&rows, "is:conflict"), [1]);
        assert_eq!(hits_in(&rows, "-is:conflict"), [2, 6]);
        assert_eq!(hits_in(&rows, "is:conflict|merged"), [1, 6]);
        assert_eq!(hits_in(&rows, "-is:conflict|draft"), [2, 6]);
    }

    #[test]
    fn unknown_prefixes_are_errors_and_odd_input_is_text() {
        let err = Filter::parse("state:open").unwrap_err();
        assert!(err.contains("unknown filter `state:`"), "{err}");
        assert!(err.contains("org:, label:, is:, ci:, review:"), "{err}");
        assert!(Filter::parse("is:ready").unwrap_err().contains("is:ready"));
        assert!(
            Filter::parse("ci:red")
                .unwrap_err()
                .contains("ci:fail|pass")
        );
        // Not a prefix: text with a colon, a lone dash, an empty value.
        assert!(Filter::parse("fix(api): race").is_ok());
        assert!(Filter::parse("- author:").is_ok());
        assert!(Filter::parse("ci:|").is_ok(), "only bars: text");
        assert_eq!(hits("Fix: "), Vec::<u64>::new());
    }

    #[test]
    fn highlights_are_the_positive_text_terms() {
        let f = Filter::parse("Token -wip @lena is:draft ci:fail org:org").unwrap();
        assert_eq!(
            f.highlights(),
            [("Token", true), ("lena", false), ("org", false)]
        );
    }
}
