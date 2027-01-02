//! The `/` filter over a list of rows (NEX-41, NEX-159).
//!
//! Local and in memory: it never asks the host or the cache. Research
//! (`docs/research/engineering/17-command-bar-filter-ux.md`): substring by
//! default, as lazygit chose after users found fuzzy matching too loose.
//!
//! One grammar for every list; each kind of row names its own fields
//! ([`Fields`]):
//!
//! - Terms are split on spaces; every term must match. Double quotes keep
//!   spaces in a term: `label:"good first issue"`.
//! - Smart case: a term with an upper-case letter matches case; otherwise
//!   case is ignored.
//! - A plain term matches the texts a row shows (for a PR: the title,
//!   `owner/repo`, `#number`, the author or a label).
//! - `name:value` matches one field; `@login` is the row's person field
//!   (`author:` or `actor:`). Text fields match a part of their text,
//!   except that a full `repo:owner/name` and `org:` match a whole
//!   name (NEX-269); state fields (`is:`, `ci:`, …) take a value
//!   from a fixed list.
//! - `|` inside a term is OR (`repo:api|web`, as in fzf; NEX-159).
//! - `-term` excludes.
//! - A value gic does not know (CI not read, a merge check GitHub has not
//!   finished, a PR not linked) matches neither a term nor its negation:
//!   `-is:conflict` never shows a PR as free of conflicts when that is
//!   not known, and `-ci:fail` never shows unknown CI as "not failing".
//!   `ci:unknown` and `review:unknown` find such rows.
//! - An unknown `name:` prefix or value is an error, not a silent literal.
//!   A view whose rows do not have a fact does not take its word, so
//!   `ci:pass` in activity is such an error.
//! - A word means the same in every view that takes it (#671): `@x` and
//!   `author-kind:` are the row's person, `is:bot` is `author-kind:bot`,
//!   `ci:pending` is CI that has not finished, and `is:released` and
//!   `is:unreleased` say whether a release holds the change. A view that
//!   has another word for one of these facts takes the shared word as an
//!   alias ([`Alias`]); no word is removed.
//! - A known `name:` or `@` with no value yet is no term: every row
//!   passes while a value is chosen (NEX-179).

use std::borrow::Cow;
use std::marker::PhantomData;

use gic_proto::{AuthorKind, CiState, Mergeable, PrState, ReviewDecision};

use crate::cache::PrSummary;
use crate::ci::CiNow;
use crate::complete::{Candidate, Completion};
use crate::review::ReviewNow;

/// What a field takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Any text; a term matches a part of it.
    Text,
    /// One of these values.
    Values(&'static [&'static str]),
}

/// One `name:` a kind of row takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
}

const fn text(name: &'static str) -> Field {
    Field {
        name,
        kind: Kind::Text,
    }
}

const fn values(name: &'static str, values: &'static [&'static str]) -> Field {
    Field {
        name,
        kind: Kind::Values(values),
    }
}

/// A kind of row the filter reads. Each answer is `None` when the row's
/// value is not known: the term then fails, negated or not.
pub trait Fields {
    /// The fields, in help order.
    const FIELDS: &'static [Field];
    /// The field `@login` stands for.
    const AT: &'static str;
    /// The whole line is one literal text (the diff's `/`, NEX-296): code
    /// holds `std::sync`, `@x`, `-1` and `a|b`, which are no terms there.
    /// Smart case still applies.
    const LITERAL: bool = false;
    /// A plain term: whether a text the row shows holds it.
    fn plain(&self, n: &Needle) -> bool;
    /// A text field (one of `FIELDS`).
    fn text(&self, field: &str, n: &Needle) -> Option<bool>;
    /// Stored text values the facet picker can offer.
    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>);
    /// Host text the facet picker shows beside the row's one value of
    /// `field`, and matches what is typed against: a PR's title beside
    /// its number (NEX-339). `None`: no note.
    fn facet_note(&self, _field: &str) -> Option<&str> {
        None
    }
    /// A state field has `value` (one of its values), as of `now_ms`.
    fn value(&self, field: &str, value: &str, now_ms: i64) -> Option<bool>;
    /// The row holds others, which a term tests one by one (By PR's
    /// groups, NEX-314): it can have a value and still stay without it.
    const GROUP: bool = false;
    /// Whether the row stays under the negated term of a text field
    /// (NEX-455). A row whose value is not known does not.
    fn lacks(&self, field: &str, n: &Needle) -> bool {
        self.text(field, n) == Some(false)
    }
    /// As `lacks`, for a state field.
    fn lacks_value(&self, field: &str, value: &str, now_ms: i64) -> bool {
        self.value(field, value, now_ms) == Some(false)
    }
    /// The words of `FIELDS` that stand for other words (#671). The
    /// filter reads them as the words they stand for, and the `f`
    /// picker does not offer them.
    const ALIASES: &'static [Alias] = &[];
}

/// A state word that stands for other words of the same view (#671): one
/// word means the same in every view, also where the view says the fact
/// with another word. The parse reads `field:value` as any of `means`,
/// so a key costs nothing more. `means` may name the word itself: the
/// row answers it, and the picker leaves it out because another word it
/// offers holds its rows (`ci:running` in the PR list is a part of
/// `ci:pending`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alias {
    pub field: &'static str,
    pub value: &'static str,
    pub means: &'static [(&'static str, &'static str)],
}

/// `is:bot`, in every view that knows the person's kind: the kind as
/// GitHub types the account (NEX-237). An unknown kind is on no side.
const IS_BOT: Alias = Alias {
    field: "is",
    value: "bot",
    means: &[("author-kind", "bot")],
};

/// `ci:running` and `ci:waiting` where `ci:pending` holds both (the PR
/// list, `:next`, `:overlap`, landed): the board's words, read from the
/// same CI (#671, #870). The picker offers `pending`.
const CI_RUNNING_PART: Alias = Alias {
    field: "ci",
    value: "running",
    means: &[("ci", "running")],
};
const CI_WAITING_PART: Alias = Alias {
    field: "ci",
    value: "waiting",
    means: &[("ci", "waiting")],
};

/// The issues view's `ship:` as landed says it (#671): `is:released`
/// and `is:unreleased`; `is:prereleased` as Shipped says it (#927).
const IS_RELEASED: Alias = Alias {
    field: "is",
    value: "released",
    means: &[("ship", "released")],
};
const IS_UNRELEASED: Alias = Alias {
    field: "is",
    value: "unreleased",
    means: &[("ship", "unreleased")],
};
const IS_PRERELEASED: Alias = Alias {
    field: "is",
    value: "prereleased",
    means: &[("ship", "prereleased")],
};

/// The PR list's aliases, also `:next`'s, `:overlap`'s and landed's (#870).
const PR_ALIASES: &[Alias] = &[IS_BOT, CI_RUNNING_PART, CI_WAITING_PART];

/// The PR list's fields, in help order (NEX-159).
pub const FIELDS: &[&str] = &[
    "author",
    "author-kind",
    "repo",
    "org",
    "label",
    "is",
    "ci",
    "review",
];
/// The values of `is:`, in the order `f` offers them (NEX-399).
pub const IS: &[&str] = &["open", "draft", "conflict", "merged", "closed", "bot"];
/// The values of `ci:`, worst first: the order `f` offers them
/// (NEX-399). Last, `running` and `waiting`: the parts of `pending`, as
/// the `:ci` board names them (#671); `f` does not offer them.
pub const CI: &[&str] = &[
    "fail", "pending", "pass", "none", "unknown", "running", "waiting",
];
/// The values of `review:`, the most to do first: the order `f`
/// offers them (NEX-399).
pub const REVIEW: &[&str] = &["changes", "required", "approved", "unknown"];
/// The values of `author-kind:` (NEX-237): the account's type as GitHub
/// gives it.
pub const AUTHOR_KIND: &[&str] = &["bot", "user"];

const PR_FIELDS: &[Field] = &[
    text("author"),
    values("author-kind", AUTHOR_KIND),
    text("repo"),
    text("org"),
    text("label"),
    values("is", IS),
    values("ci", CI),
    values("review", REVIEW),
];

/// A parsed filter over rows of `R`. `Query::default()` matches
/// everything.
pub struct Query<R: ?Sized> {
    terms: Vec<Term>,
    rows: PhantomData<fn(&R)>,
}

/// The PR list's filter.
pub type Filter = Query<PrSummary>;

impl<R: ?Sized> Default for Query<R> {
    fn default() -> Self {
        Self {
            terms: Vec::new(),
            rows: PhantomData,
        }
    }
}

impl<R: ?Sized> Clone for Query<R> {
    fn clone(&self) -> Self {
        Self {
            terms: self.terms.clone(),
            rows: PhantomData,
        }
    }
}

impl<R: ?Sized> PartialEq for Query<R> {
    fn eq(&self, other: &Self) -> bool {
        self.terms == other.terms
    }
}

impl<R: ?Sized> Eq for Query<R> {}

impl<R: ?Sized> std::fmt::Debug for Query<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Query").field("terms", &self.terms).finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    test: Test,
    negate: bool,
}

/// What one term tests; each holds its `|` choices.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Test {
    Plain(Vec<Needle>),
    Text(&'static str, Vec<Needle>),
    /// Each `field:value` an alias stands for, or the word itself.
    Values(Vec<(&'static str, &'static str)>),
}

/// One text a term looks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Needle {
    /// Lower-cased unless `case_sensitive`.
    text: String,
    case_sensitive: bool,
}

impl Needle {
    /// Whether `s` holds it.
    pub fn has(&self, s: &str) -> bool {
        if self.case_sensitive {
            s.contains(&self.text)
        } else {
            s.to_lowercase().contains(&self.text)
        }
    }

    /// `has`, with `s` already in lower case as `lower`.
    fn has_lower(&self, s: &str, lower: &str) -> bool {
        if self.case_sensitive {
            s.contains(&self.text)
        } else {
            lower.contains(&self.text)
        }
    }

    /// Whether `s` is it, whole (a number, a kind).
    pub fn is(&self, s: &str) -> bool {
        if self.case_sensitive {
            s == self.text
        } else {
            s.to_lowercase() == self.text
        }
    }
}

/// The words of a filter line. Double quotes keep spaces in a word and
/// are dropped: `label:"good first issue"` is one word. A quote with no
/// closing one is text.
pub fn words(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for (i, &c) in chars.iter().enumerate() {
        if c == '"' && (quoted || chars[i + 1..].contains(&'"')) {
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// A word as it is typed: quoted when it holds a space
/// (`label:"good first issue"`), so [`words`] reads it back.
pub fn quote(word: &str) -> String {
    if !word.chars().any(char::is_whitespace) {
        return word.to_owned();
    }
    match word.split_once(':') {
        Some((name, value)) if !name.is_empty() && field_name(name.trim_start_matches('-')) => {
            format!("{name}:\"{value}\"")
        }
        _ => format!("\"{word}\""),
    }
}

/// A word before `:` that names a field: lower-case letters, and `-`
/// between them (`author-kind`, NEX-237).
fn field_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
}

/// Parse each `|` choice of `value` as one of `known`. An unknown choice
/// is an error that names it and the values the field takes.
fn choices(name: &str, value: &str, known: &[&'static str]) -> Result<Vec<&'static str>, String> {
    value
        .split('|')
        .filter(|v| !v.is_empty())
        .map(|v| {
            known
                .iter()
                .find(|k| **k == v)
                .copied()
                .ok_or_else(|| format!("unknown `{name}:{v}`; use {name}:{}", known.join("|")))
        })
        .collect()
}

fn needles(value: &str) -> Vec<Needle> {
    value
        .split('|')
        .filter(|v| !v.is_empty())
        .map(|v| {
            let case_sensitive = case_matters(v);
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

/// Smart case: a text with an upper-case letter matches case; otherwise
/// case is ignored. The diff's `/` (NEX-296) takes the same rule.
pub fn case_matters(text: &str) -> bool {
    text.chars().any(char::is_uppercase)
}

/// `value` has a choice that is not empty (`a|` has one, `|` none).
fn has_choice(value: &str) -> bool {
    value.split('|').any(|v| !v.is_empty())
}

/// One word of a filter line, as a front-end shows it (NEX-159): a field
/// term is a chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// As typed, quoted again when it holds a space.
    pub text: String,
    /// It names a field (`repo:x`, `@lena`, `-is:draft`).
    pub field: bool,
}

/// The words of `line` and which of them name a field of `R`.
pub fn shown_words<R: Fields + ?Sized>(line: &str) -> Vec<Word> {
    if R::LITERAL {
        return (!line.trim().is_empty())
            .then(|| Word {
                text: line.to_owned(),
                field: false,
            })
            .into_iter()
            .collect();
    }
    words(line)
        .into_iter()
        .map(|w| {
            let bare = w.strip_prefix('-').filter(|r| !r.is_empty()).unwrap_or(&w);
            let field = bare.strip_prefix('@').is_some_and(has_choice)
                || bare
                    .split_once(':')
                    .is_some_and(|(n, v)| has_choice(v) && R::FIELDS.iter().any(|f| f.name == n));
            Word {
                text: quote(&w),
                field,
            }
        })
        .collect()
}

impl<R: Fields + ?Sized> Query<R> {
    /// Parse a filter line. The error is one short line for the input.
    pub fn parse(line: &str) -> Result<Self, String> {
        let mut terms = Vec::new();
        if R::LITERAL {
            if !line.trim().is_empty() {
                let case_sensitive = case_matters(line);
                terms.push(Term {
                    test: Test::Plain(vec![Needle {
                        text: if case_sensitive {
                            line.to_owned()
                        } else {
                            line.to_lowercase()
                        },
                        case_sensitive,
                    }]),
                    negate: false,
                });
            }
            return Ok(Self {
                terms,
                rows: PhantomData,
            });
        }
        for word in words(line) {
            let (negate, word) = match word.strip_prefix('-') {
                Some(rest) if !rest.is_empty() => (true, rest),
                _ => (false, word.as_str()),
            };
            let test = if let Some(rest) = word.strip_prefix('@') {
                // A token with no value yet is no term: every row passes
                // while a value is chosen (NEX-179).
                if !has_choice(rest) {
                    continue;
                }
                Test::Text(R::AT, needles(rest))
            } else if let Some((name, value)) = word.split_once(':').filter(|(n, _)| field_name(n))
            {
                // An unknown name is an error, with a value or without.
                let test = field::<R>(name, value)?;
                if !has_choice(value) {
                    continue;
                }
                test
            } else if has_choice(word) {
                Test::Plain(needles(word))
            } else {
                // Only bars: the text itself.
                Test::Plain(vec![Needle {
                    text: word.to_owned(),
                    case_sensitive: false,
                }])
            };
            terms.push(Term { test, negate });
        }
        Ok(Self {
            terms,
            rows: PhantomData,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// The same filter over another type with the same fields: a row
    /// that borrows (`BoardItem<'a>`) from a filter kept as
    /// `Query<BoardItem<'static>>`.
    pub fn cast<S: Fields + ?Sized>(&self) -> Query<S> {
        debug_assert_eq!(R::FIELDS, S::FIELDS);
        Query {
            terms: self.terms.clone(),
            rows: PhantomData,
        }
    }

    /// Whether the row passes every term, as of `now_ms` (CI history may
    /// have expired, NEX-75). A term whose answer is not known fails,
    /// negated or not.
    pub fn matches(&self, row: &R, now_ms: i64) -> bool {
        self.terms
            .iter()
            .all(|t| t.test.check(row, now_ms) == Some(!t.negate))
    }

    /// The full `owner/name`s that positive `repo:` terms ask for, as
    /// typed (lower case unless case matters). An explicit ask for a
    /// repo wins over the scope (NEX-321).
    pub fn full_repos(&self) -> impl Iterator<Item = &str> {
        self.terms
            .iter()
            .filter(|t| !t.negate)
            .flat_map(|t| match &t.test {
                Test::Text("repo", needles) => needles.as_slice(),
                _ => &[],
            })
            .map(|n| n.text.as_str())
            .filter(|text| full_repo_name(text))
    }

    /// The texts a view may highlight in a row: positive text terms, with
    /// whether case matters.
    pub fn highlights(&self) -> Vec<(&str, bool)> {
        self.terms
            .iter()
            .filter(|t| !t.negate)
            .flat_map(|t| match &t.test {
                Test::Plain(needles) | Test::Text(_, needles) => needles.as_slice(),
                Test::Values(_) => &[],
            })
            .map(|n| (n.text.as_str(), n.case_sensitive))
            .collect()
    }
}

/// The test of `name:value` for rows of `R`.
fn field<R: Fields + ?Sized>(name: &str, value: &str) -> Result<Test, String> {
    match R::FIELDS.iter().find(|f| f.name == name) {
        Some(Field {
            name,
            kind: Kind::Text,
        }) => Ok(Test::Text(name, needles(value))),
        Some(Field {
            name,
            kind: Kind::Values(known),
        }) => {
            let mut tests = Vec::new();
            for v in choices(name, value, known)? {
                match R::ALIASES.iter().find(|a| a.field == *name && a.value == v) {
                    Some(alias) => tests.extend_from_slice(alias.means),
                    None => tests.push((*name, v)),
                }
            }
            Ok(Test::Values(tests))
        }
        None => {
            let names: Vec<String> = R::FIELDS.iter().map(|f| format!("{}:", f.name)).collect();
            Err(format!(
                "unknown filter `{name}:`; use {}",
                names.join(", ")
            ))
        }
    }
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
    fn check<R: Fields + ?Sized>(&self, row: &R, now_ms: i64) -> Option<bool> {
        match self {
            Self::Plain(needles) => Some(needles.iter().any(|n| row.plain(n))),
            Self::Text(field, needles) => any(needles.iter().map(|n| row.text(field, n))),
            Self::Values(words) => any(words.iter().map(|(f, v)| row.value(f, v, now_ms))),
        }
    }
}

/// The owner in `owner/name`.
fn owner(full_name: &str) -> Option<&str> {
    full_name.split_once('/').map(|(owner, _)| owner)
}

/// Whether a `repo:` value is a full `owner/name` (NEX-269): both
/// parts, so `owner/` and `/name` stay parts of a name.
pub fn full_repo_name(value: &str) -> bool {
    value
        .split_once('/')
        .is_some_and(|(owner, name)| !owner.is_empty() && !name.is_empty())
}

/// `repo:` (NEX-269): a full `owner/name` names one repo whole, so
/// `repo:org/api` does not keep `org/api-gateway`. A part of a name
/// (`repo:api`, `repo:org/`) matches as other text does.
fn repo_is(full_name: &str, n: &Needle) -> bool {
    if full_repo_name(&n.text) {
        n.is(full_name)
    } else {
        n.has(full_name)
    }
}

/// `org:` (NEX-269): the owner, whole.
fn org_is(full_name: &str, n: &Needle) -> bool {
    owner(full_name).is_some_and(|o| n.is(o))
}

/// A repo's `owner/name` as a row: what a scope tests (NEX-321).
impl Fields for str {
    const FIELDS: &'static [Field] = &[text("repo"), text("org")];
    const AT: &'static str = "repo";

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        match field {
            "repo" => out.push(self.into()),
            "org" => out.extend(owner(self).map(Cow::Borrowed)),
            _ => {}
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        n.has(self)
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        Some(match field {
            "repo" => repo_is(self, n),
            "org" => org_is(self, n),
            _ => return None,
        })
    }

    fn value(&self, _: &str, _: &str, _: i64) -> Option<bool> {
        None
    }
}

impl Fields for PrSummary {
    const FIELDS: &'static [Field] = PR_FIELDS;
    const AT: &'static str = "author";
    const ALIASES: &'static [Alias] = PR_ALIASES;

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        match field {
            "repo" => out.push(self.pr_ref.full_name.as_str().into()),
            "org" => out.extend(owner(&self.pr_ref.full_name).map(Cow::Borrowed)),
            "author" => out.extend(self.author_login.as_deref().map(Cow::Borrowed)),
            "label" => out.extend(self.labels.iter().map(|l| Cow::Borrowed(l.name.as_str()))),
            _ => {}
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        n.has(&self.title)
            || n.has(&self.pr_ref.full_name)
            || n.has(&format!("#{}", self.id.number))
            || self.text("author", n) == Some(true)
            || self.text("label", n) == Some(true)
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        Some(match field {
            "author" => self.author_login.as_deref().is_some_and(|a| n.has(a)),
            "repo" => repo_is(&self.pr_ref.full_name, n),
            "org" => org_is(&self.pr_ref.full_name, n),
            // Labels not read whole cannot say a label is missing (#931).
            "label" => match self.labels.iter().any(|l| n.has(&l.name)) {
                true => true,
                false if !self.labels_whole => return None,
                false => false,
            },
            _ => return None,
        })
    }

    fn value(&self, field: &str, value: &str, now_ms: i64) -> Option<bool> {
        match field {
            "is" => is(value, self),
            "author-kind" => kind_is(value, self.author_kind),
            "ci" => ci_is(
                value,
                self.details.as_ref().map(|d| d.ci(now_ms)),
                self.details.as_ref().and_then(|d| d.runs),
            ),
            "review" => review_is(
                value,
                self.details
                    .as_ref()
                    .map_or(ReviewNow::Unknown, |d| d.review_now()),
            ),
            _ => None,
        }
    }
}

fn is(value: &str, pr: &PrSummary) -> Option<bool> {
    Some(match value {
        "draft" => pr.is_draft,
        "open" => pr.state == PrState::Open,
        "closed" => pr.state == PrState::Closed,
        "merged" => pr.state == PrState::Merged,
        // As the list marks it (NEX-160): only an open PR conflicts.
        "conflict" if pr.state != PrState::Open => false,
        "conflict" => match pr.details.as_ref().and_then(|d| d.mergeable) {
            Some((Mergeable::Conflicting, _)) => true,
            Some((Mergeable::Mergeable, _)) => false,
            // GitHub still checks, or gic did not read it for this head.
            Some((Mergeable::Unknown, _)) | None => return None,
        },
        _ => return None,
    })
}

/// The author's kind as GitHub types the account (NEX-237). An unknown
/// kind fails the term and its negation: it is not "not a bot".
fn kind_is(value: &str, kind: AuthorKind) -> Option<bool> {
    match kind {
        AuthorKind::Unknown => None,
        known => AUTHOR_KIND
            .contains(&value)
            .then(|| known.as_str() == value),
    }
}

/// The CI the list shows (`PrDetailsView::ci`), never the stored field,
/// and what the head's stored checks say of it (`runs`, #876).
fn ci_is(value: &str, ci: Option<CiNow>, runs: Option<crate::checks::Runs>) -> Option<bool> {
    let (ci, known) = match ci {
        None | Some(CiNow::Unknown(_)) => return (value == "unknown").then_some(true),
        Some(ci @ CiNow::Known(state)) => (ci, state),
    };
    Some(match value {
        "unknown" => false,
        "none" => known.is_none(),
        "pass" => known == Some(CiState::Success),
        "fail" => matches!(known, Some(CiState::Failure | CiState::Error)),
        // The parts of `pending`, as the `:ci` board says them (#671),
        // and as landed does (#870, #876).
        "pending" | "running" | "waiting" => {
            return unfinished_is(value, crate::ci::unfinished(ci, runs));
        }
        _ => return None,
    })
}

/// `ci:pending`, `ci:running` or `ci:waiting` of CI that has not
/// finished as `ci::unfinished` says it (#876), in every view. Pending
/// is on neither side of `ci:running` and `ci:waiting`: gic does not
/// know which one is true.
fn unfinished_is(value: &str, ci: Option<crate::ci::Unfinished>) -> Option<bool> {
    use crate::ci::Unfinished;
    match (value, ci) {
        ("pending", ci) => Some(ci.is_some()),
        ("running" | "waiting", Some(Unfinished::Pending)) => None,
        ("running", ci) => Some(ci == Some(Unfinished::Running)),
        ("waiting", ci) => Some(ci == Some(Unfinished::Waiting)),
        _ => None,
    }
}

/// The review state the list shows (NEX-151). With no decision from
/// GitHub, what reviewers said counts, as `:next` reads it (NEX-168):
/// approvals by people when the kinds are known, so a bot's approval
/// alone is not "approved" (NEX-237). Whether a review is required is
/// not known then: GitHub also gave no decision where a ruleset asks
/// for an approval.
fn review_is(value: &str, review: ReviewNow) -> Option<bool> {
    use ReviewDecision as D;
    match review {
        ReviewNow::Unknown => (value == "unknown").then_some(true),
        ReviewNow::Decision(d) => Some(matches!(
            (value, d),
            ("approved", D::Approved)
                | ("changes", D::ChangesRequested)
                | ("required", D::ReviewRequired)
        )),
        ReviewNow::NoDecision(o) => match value {
            "unknown" => Some(false),
            "changes" => Some(o.changes_requested > 0),
            "approved" => Some(o.approved_counted() > 0 && o.changes_requested == 0),
            _ => None,
        },
    }
}

/// `:activity` (NEX-159): an event of my world.
const EVENT_FIELDS: &[Field] = &[
    text("actor"),
    values("author-kind", AUTHOR_KIND),
    text("repo"),
    text("org"),
    values(
        "kind",
        &[
            "push",
            "force-push",
            "merge",
            "queue-merge",
            "new-branch",
            "deleted-branch",
        ],
    ),
    text("ref"),
    text("pr"),
    // `bot`: the actor's kind, as `author-kind:bot` (#671).
    values("is", &["new", "bot"]),
];

/// An event's kind as `kind:` names it; `None` for a kind gic does not
/// know yet. The CLI's human output says it the same way (NEX-224).
pub fn event_kind(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "push" => "push",
        "force_push" => "force-push",
        "pr_merge" => "merge",
        "merge_queue_merge" => "queue-merge",
        "branch_creation" => "new-branch",
        "branch_deletion" => "deleted-branch",
        _ => return None,
    })
}

/// `refs/heads/main` as `main`, `refs/tags/v1` as `v1`.
pub fn short_ref(git_ref: &str) -> &str {
    git_ref
        .strip_prefix("refs/heads/")
        .or_else(|| git_ref.strip_prefix("refs/tags/"))
        .unwrap_or(git_ref)
}

/// `pr:` and `#n`: a PR number, whole. `None`: the row's PR is not known.
fn pr_is(pr: Option<u64>, n: &Needle) -> Option<bool> {
    pr.map(|p| {
        let p = p.to_string();
        n.is(&p) || n.is(&format!("#{p}"))
    })
}

impl Fields for crate::events::FeedRow {
    const FIELDS: &'static [Field] = EVENT_FIELDS;
    const AT: &'static str = "actor";
    const ALIASES: &'static [Alias] = &[IS_BOT];

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        match field {
            "repo" => out.push(self.repo.as_str().into()),
            "org" => out.extend(owner(&self.repo).map(Cow::Borrowed)),
            "actor" => out.extend(self.event.actor_login.as_deref().map(Cow::Borrowed)),
            "ref" => out.push(short_ref(&self.event.git_ref).into()),
            "pr" => out.extend(self.pr.map(|n| Cow::Owned(n.to_string()))),
            _ => {}
        }
    }

    fn facet_note(&self, field: &str) -> Option<&str> {
        match field {
            "pr" => self.pr.and(self.pr_title.as_deref()),
            _ => None,
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        let e = &self.event;
        n.has(&self.repo)
            || n.has(short_ref(&e.git_ref))
            || e.actor_login.as_deref().is_some_and(|a| n.has(a))
            || event_kind(&e.kind).is_some_and(|k| n.has(k))
            || self.pr.is_some_and(|p| n.has(&format!("#{p}")))
            // People think in titles (NEX-339).
            || self.pr_title.as_deref().is_some_and(|t| n.has(t))
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        let e = &self.event;
        Some(match field {
            "actor" => e.actor_login.as_deref().is_some_and(|a| n.has(a)),
            "repo" => repo_is(&self.repo, n),
            "org" => org_is(&self.repo, n),
            "ref" => n.has(short_ref(&e.git_ref)),
            // Not known: none, or not in the cache (NEX-162).
            "pr" => return pr_is(self.pr, n),
            _ => return None,
        })
    }

    fn value(&self, field: &str, value: &str, _now_ms: i64) -> Option<bool> {
        match (field, value) {
            ("kind", v) => Some(event_kind(&self.event.kind) == Some(v)),
            // NEX-376: as GitHub types the actor; unknown is neither.
            ("author-kind", v) => kind_is(v, self.event.actor_kind),
            ("is", "new") => Some(self.new),
            _ => None,
        }
    }
}

/// The issues view's fields (NEX-422), in help order: the issue's own
/// texts (with its status, #676), how it stands (`is:`), its fix as the FIX column shows it
/// (`fix:`), and whether that fix shipped (`ship:`).
const ISSUE_FIELDS: &[Field] = &[
    text("author"),
    values("author-kind", AUTHOR_KIND),
    text("repo"),
    text("org"),
    text("label"),
    text("assignee"),
    text("type"),
    text("status"),
    values(
        "is",
        &[
            "open",
            "closed",
            "done",
            "not-planned",
            "duplicate",
            "blocked",
            "moved",
            // As other views say them (#671): `author-kind:bot`,
            // `ship:released`, `ship:unreleased`, `ship:prereleased`.
            "bot",
            "released",
            "unreleased",
            "prereleased",
        ],
    ),
    values(
        "fix",
        &[
            "merged", "failing", "approved", "open", "draft", "closed", "none", "unknown",
        ],
    ),
    values("ship", &["released", "unreleased", "prereleased"]),
];

impl Fields for crate::cache::StoredIssue {
    const FIELDS: &'static [Field] = ISSUE_FIELDS;
    const AT: &'static str = "author";
    const ALIASES: &'static [Alias] = &[IS_BOT, IS_RELEASED, IS_UNRELEASED, IS_PRERELEASED];

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        let r = &self.record;
        match field {
            "repo" => out.push(r.repo.full_name.as_str().into()),
            "org" => out.extend(owner(&r.repo.full_name).map(Cow::Borrowed)),
            "author" => out.extend(r.author_login.as_deref().map(Cow::Borrowed)),
            "label" => out.extend(r.labels.iter().map(|l| Cow::Borrowed(l.name.as_str()))),
            "assignee" => out.extend(r.assignees.iter().map(|a| Cow::Borrowed(a.login.as_str()))),
            "type" => out.extend(
                r.issue_type
                    .as_ref()
                    .and_then(|t| t.as_deref())
                    .map(Cow::Borrowed),
            ),
            "status" => out.extend(
                self.status()
                    .flatten()
                    .map(|s| Cow::Borrowed(s.name.as_str())),
            ),
            _ => {}
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        let r = &self.record;
        n.has(&r.title)
            || n.has(&r.repo.full_name)
            || n.has(&format!("#{}", r.number))
            || self.text("author", n) == Some(true)
            || self.text("label", n) == Some(true)
            || self.text("type", n) == Some(true)
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        let r = &self.record;
        Some(match field {
            "author" => r.author_login.as_deref().is_some_and(|a| n.has(a)),
            "repo" => repo_is(&r.repo.full_name, n),
            "org" => org_is(&r.repo.full_name, n),
            // A list GitHub cut can hold more: a miss is not known.
            "label" => match r.labels.iter().any(|l| n.has(&l.name)) {
                true => true,
                false if r.labels_total > r.labels.len() as u64 => return None,
                false => false,
            },
            "assignee" => match r.assignees.iter().any(|a| n.has(&a.login)) {
                true => true,
                false if r.assignees_total > r.assignees.len() as u64 => return None,
                false => false,
            },
            // Not read (an older GitHub Enterprise Server): not known.
            "type" => r.issue_type.as_ref()?.as_deref().is_some_and(|t| n.has(t)),
            // Not read (a GitHub Enterprise Server, #676): not known.
            "status" => self.status()?.is_some_and(|s| n.has(&s.name)),
            _ => return None,
        })
    }

    fn value(&self, field: &str, value: &str, _now_ms: i64) -> Option<bool> {
        use crate::issues::{Fix, Ship, Standing};
        let r = &self.record;
        match field {
            "author-kind" => kind_is(value, r.author_kind),
            "is" => {
                let standing = self.standing();
                Some(match value {
                    // A later read says it is not among the open issues:
                    // closed or not is not known.
                    "open" | "closed" | "done" | "not-planned" | "duplicate"
                        if standing == Standing::NotKnown =>
                    {
                        return None;
                    }
                    "open" => standing == Standing::Open,
                    "closed" => standing != Standing::Open,
                    // A close whose reason GitHub did not give is none
                    // of the three, and not known.
                    "done" | "not-planned" | "duplicate" if standing == Standing::Closed => {
                        return None;
                    }
                    "done" => standing == Standing::Done,
                    "not-planned" => standing == Standing::NotPlanned,
                    "duplicate" => standing == Standing::Duplicate,
                    "blocked" => r.dependencies?.blocked_by_open > 0,
                    "moved" => self.moved_to.is_some(),
                    _ => return None,
                })
            }
            "fix" => match crate::issues::fix_of(r.fixes.as_ref()) {
                Fix::NotRead | Fix::Unread { .. } | Fix::Pr { sure: false, .. } => {
                    (value == "unknown").then_some(true)
                }
                Fix::None => Some(value == "none"),
                Fix::Pr { state, .. } => Some(value == state.key()),
            },
            "ship" => match &self.ship {
                // Not planned or a duplicate: the PR that links it did not
                // ship the issue, as the row's tag says (second review of
                // NEX-422).
                Ship::In { .. } | Ship::NotReleased if !self.ship.tagged(self.standing()) => {
                    Some(false)
                }
                // In a prerelease, no stable yet: on the way, not
                // released (#927, as Shipped's `is:prereleased`).
                ship if ship.on_the_way() => Some(value == "prereleased"),
                // Reverted before any stable release: none will hold it,
                // so it is on no way (review of #944).
                ship if ship.reverted_before_stable() => Some(false),
                // A stable release, or the prerelease that ends a repo
                // of prereleases only (#904).
                Ship::In { .. } => Some(value == "released"),
                Ship::NotReleased => Some(value == "unreleased"),
                // Reverted: before any release, so none shipped it (#662).
                Ship::NoFix | Ship::NotMerged | Ship::NoReleases | Ship::Reverted => Some(false),
                // A release may have shipped it before the issue opened
                // again: not known.
                Ship::MergedOpen | Ship::Unknown(_) => None,
            },
            _ => None,
        }
    }
}

/// A group of activity's "By PR" tab with the feed's rows (NEX-314): it
/// has a value when one of its events has it, so the `f` picker counts
/// the groups a term keeps, as the tab then shows them.
pub struct InGroup<'a> {
    pub group: &'a crate::events::by_pr::Group,
    pub rows: &'a [crate::events::FeedRow],
}

impl InGroup<'_> {
    fn events(&self) -> impl Iterator<Item = &crate::events::FeedRow> {
        self.group.rows.iter().filter_map(|&i| self.rows.get(i))
    }

    /// Any event's answer: a match wins, then a miss; `None` when no
    /// event knows.
    fn any(&self, f: impl Fn(&crate::events::FeedRow) -> Option<bool>) -> Option<bool> {
        let mut seen = None;
        for r in self.events() {
            match f(r) {
                Some(true) => return Some(true),
                Some(false) => seen = Some(false),
                None => {}
            }
        }
        seen
    }
}

impl Fields for InGroup<'_> {
    const FIELDS: &'static [Field] = EVENT_FIELDS;
    const AT: &'static str = "actor";
    const ALIASES: &'static [Alias] = &[IS_BOT];

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        // A value twice in one group still counts once: `text_facets`
        // counts each row (here each group) once per value.
        for r in self.events() {
            r.facet_texts(field, out);
        }
    }

    fn facet_note(&self, field: &str) -> Option<&str> {
        // The title the tab shows: a merge's before a push's.
        match field {
            "pr" => self.group.pr().and(self.group.title.as_deref()),
            _ => None,
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        self.events().any(|r| r.plain(n))
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        self.any(|r| r.text(field, n))
    }

    fn value(&self, field: &str, value: &str, now_ms: i64) -> Option<bool> {
        self.any(|r| r.value(field, value, now_ms))
    }

    const GROUP: bool = true;

    fn lacks(&self, field: &str, n: &Needle) -> bool {
        self.events().any(|r| r.lacks(field, n))
    }

    fn lacks_value(&self, field: &str, value: &str, now_ms: i64) -> bool {
        self.events().any(|r| r.lacks_value(field, value, now_ms))
    }
}

/// `:landed` (NEX-159): a commit on a default branch.
const LANDED_FIELDS: &[Field] = &[
    text("author"),
    values("author-kind", AUTHOR_KIND),
    text("actor"),
    text("repo"),
    text("org"),
    values("kind", &["merge", "queue-merge", "push", "force-push"]),
    text("pr"),
    values(
        "ci",
        // `pending`: not finished, as other views say it (#671). Last,
        // `running` and `waiting`: its parts, as the `:ci` board names
        // them (#870); `f` does not offer them. `retried`: as the board's.
        &[
            "fail",
            "pending",
            "pass",
            "retried",
            "cancelled",
            "none",
            "unknown",
            "running",
            "waiting",
        ],
    ),
    // NEX-316: a check its CI names, whole (Health's Enter).
    text("check"),
    values(
        "is",
        &[
            "released",
            "reverted",
            "revert",
            "direct",
            "bot",
            "unreleased",
            // NEX-380: mapped since I last looked, as activity's.
            "new",
            // NEX-438: I follow its PR.
            "followed",
            // #676: no person reviewed it. A filter, not a mark: in some
            // repos every row has it.
            "unreviewed",
        ],
    ),
];

impl crate::landed::LandedRow {
    /// Who wrote it: its PR's author when known (NEX-162), else the
    /// commit's.
    pub(crate) fn author(&self) -> Option<&str> {
        self.pr_facts
            .as_ref()
            .map_or(self.author_login.as_deref(), |f| f.author_login.as_deref())
    }

    /// Its PR author's kind (NEX-262); a commit without PR facts is not
    /// known.
    pub(crate) fn author_kind(&self) -> AuthorKind {
        self.pr_facts
            .as_ref()
            .map_or(AuthorKind::Unknown, |f| f.author_kind)
    }
}

impl Fields for crate::landed::LandedRow {
    const FIELDS: &'static [Field] = LANDED_FIELDS;
    const AT: &'static str = "author";
    const ALIASES: &'static [Alias] = PR_ALIASES;

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        match field {
            "repo" => out.push(self.repo.as_str().into()),
            "org" => out.extend(owner(&self.repo).map(Cow::Borrowed)),
            "author" => out.extend(self.author().map(Cow::Borrowed)),
            "actor" => out.extend(self.actor_login.as_deref().map(Cow::Borrowed)),
            "check" => out.extend(self.checks.iter().map(|c| Cow::Borrowed(c.as_str()))),
            "pr" => {
                if let crate::landed::PrLink::Pr(n) = self.pr {
                    out.push(Cow::Owned(n.to_string()));
                }
            }
            _ => {}
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        use crate::landed::PrLink;
        n.has(&self.repo)
            || n.has(&self.headline)
            || self.pr_facts.as_ref().is_some_and(|f| n.has(&f.title))
            || self.author().is_some_and(|a| n.has(a))
            || matches!(self.pr, PrLink::Pr(p) if n.has(&format!("#{p}")))
            || n.has(&self.oid.chars().take(7).collect::<String>())
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        use crate::landed::PrLink;
        Some(match field {
            "author" => self.author().is_some_and(|a| n.has(a)),
            "actor" => self.actor_login.as_deref().is_some_and(|a| n.has(a)),
            "repo" => repo_is(&self.repo, n),
            "org" => org_is(&self.repo, n),
            "pr" => match self.pr {
                PrLink::Pr(p) => return pr_is(Some(p), n),
                PrLink::None => false,
                PrLink::Unknown => return None,
            },
            // NEX-316: the whole name. A landing whose CI is not known
            // names none it may have had.
            "check" => match self.ci {
                _ if self.checks.iter().any(|c| n.is(c)) => true,
                crate::landed::Ci::Unknown => return None,
                _ => false,
            },
            _ => return None,
        })
    }

    fn value(&self, field: &str, value: &str, now_ms: i64) -> Option<bool> {
        use crate::landed::{Ci, Placement, PrLink, Release, RevertLink};
        match (field, value) {
            ("kind", v) => Some(event_kind(&self.kind) == Some(v)),
            // NEX-262: as GitHub types the PR's author; unknown is neither.
            ("author-kind", v) => kind_is(v, self.author_kind()),
            ("is", "new") => Some(self.new),
            ("ci", v) => {
                let ci = self.ci_at(now_ms);
                if ci == Ci::Unknown {
                    return (v == "unknown").then_some(true);
                }
                Some(match v {
                    "pass" => ci == Ci::Pass,
                    "fail" => ci == Ci::Fail,
                    // Not finished (#870): it runs, waits, or one of the
                    // two. Which of the two is known only where the stored
                    // runs say it: `pending` alone is on neither side of
                    // `running` and `waiting`.
                    "pending" => ci.not_finished(),
                    "running" | "waiting" if ci == Ci::Pending => return None,
                    "running" => ci == Ci::Running,
                    "waiting" => ci == Ci::Waiting,
                    // As the board's (#870): passed after a failed attempt.
                    "retried" => return self.retried(now_ms),
                    "cancelled" => ci == Ci::Cancelled,
                    "none" => ci == Ci::NoRuns,
                    _ => false,
                })
            }
            // By its placement (#662): a change reverted before any release
            // is in none, and waits for none; one reverted after its release
            // is in that release.
            ("is", "released") => match self.placement() {
                Placement::Release(Release::Tag { .. }) => Some(true),
                Placement::Release(Release::NotYet | Release::NoReleases) | Placement::Reverted => {
                    Some(false)
                }
                _ => None,
            },
            // Waits for a release (NEX-313): in none yet, in a repo that
            // makes them. A repo with no releases waits for none.
            ("is", "unreleased") => match self.placement() {
                Placement::Release(Release::NotYet) => Some(true),
                Placement::Release(Release::Tag { .. } | Release::NoReleases)
                | Placement::Reverted => Some(false),
                _ => None,
            },
            ("is", "reverted" | "revert") => {
                let link = if value == "reverted" {
                    &self.reverted_by
                } else {
                    &self.reverts
                };
                match link {
                    RevertLink::Commit { .. } => Some(true),
                    RevertLink::None => Some(false),
                    RevertLink::Unknown => None,
                }
            }
            // Reached the branch without a PR (NEX-162).
            ("is", "direct") => match self.pr {
                _ if self.no_pr() => Some(true),
                PrLink::Pr(_) => Some(false),
                _ => None,
            },
            // #676: a direct push matches; reviews not known: no side.
            ("is", "unreviewed") => self.unreviewed(),
            // NEX-438: what is followed not known: no side.
            ("is", "followed") => self.followed,
            _ => None,
        }
    }
}

/// `:next` (NEX-159): the PR fields, why it waits, and new activity.
const NEXT_FIELDS: &[Field] = &[
    text("author"),
    values("author-kind", AUTHOR_KIND),
    text("repo"),
    text("org"),
    text("label"),
    values("is", &["open", "draft", "conflict", "new", "bot"]),
    values("ci", CI),
    values("review", REVIEW),
    values(
        "reason",
        &[
            "review-requested",
            "re-review",
            "changes",
            "ci-failed",
            "blocked",
            "queue",
            "ready",
            "replies",
            // My unsent review (#676).
            "unsent",
            // I follow it, and it left its path (NEX-438).
            "off-track",
            // YOUR ISSUES (NEX-426).
            "fix-ci-failed",
            "fix-changes",
            "fix-review",
            "asked",
        ],
    ),
    // What approved the head (#672): `old` (approvals count, none of
    // the head), `bot` (the head's are bots' only).
    values("approval", APPROVAL),
];

/// The values of `approval:` (#672, doc 68 bet 3): every approval that
/// counts is on an older commit; the head's approvals are bots' only;
/// gic does not know.
pub const APPROVAL: &[&str] = &["old", "bot", "unknown"];

/// A row of `:next`'s YOUR ISSUES (NEX-426) under `:next`'s filter: the
/// issue's own fields as the issues view reads them, and its reasons. A
/// term a PR has and an issue does not (`ci:`, `review:`, `is:draft`)
/// has no answer, so it fails.
impl Fields for crate::next::IssueRow {
    const FIELDS: &'static [Field] = NEXT_FIELDS;
    const AT: &'static str = "author";
    const ALIASES: &'static [Alias] = PR_ALIASES;

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        if matches!(field, "author" | "repo" | "org" | "label") {
            self.issue.facet_texts(field, out);
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        self.issue.plain(n)
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        match field {
            "author" | "repo" | "org" | "label" => self.issue.text(field, n),
            _ => None,
        }
    }

    fn value(&self, field: &str, value: &str, now_ms: i64) -> Option<bool> {
        use crate::next::issues::FixNeed;
        match (field, value) {
            ("reason", "asked") => Some(self.asked.is_some()),
            ("reason", v) => Some(self.fixes.iter().any(|f| {
                v == match f.need {
                    FixNeed::CiFailed => "fix-ci-failed",
                    FixNeed::ChangesRequested => "fix-changes",
                    FixNeed::ReviewAsked => "fix-review",
                }
            })),
            ("author-kind", _) | ("is", "open") => self.issue.value(field, value, now_ms),
            _ => None,
        }
    }
}

/// A row of `:next`: a PR or an issue. The `f` picker counts both, as the
/// view's `/` tests both (NEX-455).
pub enum QueueRow<'a> {
    Pr(&'a crate::next::NextRow),
    Issue(&'a crate::next::IssueRow),
}

impl Fields for QueueRow<'_> {
    const FIELDS: &'static [Field] = NEXT_FIELDS;
    const AT: &'static str = "author";
    const ALIASES: &'static [Alias] = PR_ALIASES;

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        match self {
            Self::Pr(r) => r.facet_texts(field, out),
            Self::Issue(r) => r.facet_texts(field, out),
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        match self {
            Self::Pr(r) => r.plain(n),
            Self::Issue(r) => r.plain(n),
        }
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        match self {
            Self::Pr(r) => r.text(field, n),
            Self::Issue(r) => r.text(field, n),
        }
    }

    fn value(&self, field: &str, value: &str, now_ms: i64) -> Option<bool> {
        match self {
            Self::Pr(r) => r.value(field, value, now_ms),
            Self::Issue(r) => r.value(field, value, now_ms),
        }
    }
}

impl Fields for crate::next::NextRow {
    const FIELDS: &'static [Field] = NEXT_FIELDS;
    const AT: &'static str = "author";
    const ALIASES: &'static [Alias] = PR_ALIASES;

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        self.pr.facet_texts(field, out);
    }

    fn plain(&self, n: &Needle) -> bool {
        self.pr.plain(n)
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        self.pr.text(field, n)
    }

    fn value(&self, field: &str, value: &str, now_ms: i64) -> Option<bool> {
        use crate::next::Reason;
        match (field, value) {
            // GitHub's flag follows the notification thread (NEX-119):
            // only `false` says something, so `true` is "nothing new
            // known".
            ("is", "new") => self
                .pr
                .details
                .as_ref()
                .and_then(|d| d.read_by_viewer)
                .map(|read| !read),
            ("reason", v) => Some(self.reasons.iter().any(|r| {
                v == match r {
                    Reason::ReviewRequested => "review-requested",
                    Reason::ReReview => "re-review",
                    Reason::ChangesRequestedOnMine => "changes",
                    Reason::CiFailedOnMine => "ci-failed",
                    Reason::Blocked(_) => "blocked",
                    Reason::InMergeQueue(_) => "queue",
                    Reason::ReadyToMerge => "ready",
                    Reason::Replies(_) => "replies",
                    Reason::Asked(_) => "asked",
                    Reason::Unsent(_) => "unsent",
                    Reason::OffTrack(_) => "off-track",
                }
            })),
            // Not known fails the term and its negation (NEX-159).
            ("approval", "old") => self.approvals.old,
            ("approval", "bot") => self.approvals.bots_only,
            ("approval", "unknown") => Some(self.approvals.why.is_some()),
            _ => self.pr.value(field, value, now_ms),
        }
    }
}

/// What is followed (NEX-438): `is:off` and `is:arrived` are the Following
/// tab's groups; `is:unknown` finds the rows on neither side of them.
const FOLLOWED_FIELDS: &[Field] = &[
    text("author"),
    values("author-kind", AUTHOR_KIND),
    text("repo"),
    text("org"),
    values("is", &["off", "arrived", "unknown", "bot"]),
];

impl Fields for crate::followed::FollowedRow {
    const FIELDS: &'static [Field] = FOLLOWED_FIELDS;
    const AT: &'static str = "author";
    const ALIASES: &'static [Alias] = &[IS_BOT];

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        match field {
            "repo" => out.push(self.repo.as_str().into()),
            "org" => out.extend(owner(&self.repo).map(Cow::Borrowed)),
            "author" => out.extend(self.who().author.map(Cow::Borrowed)),
            _ => {}
        }
    }

    /// An issue's fix too: its row names it.
    fn plain(&self, n: &Needle) -> bool {
        self.title().is_some_and(|t| n.has(t))
            || n.has(&self.repo)
            || n.has(&format!("#{}", self.number()))
            || (self.fix_pr()).is_some_and(|p| n.has(&format!("#{}", p.number)))
            || self.text("author", n) == Some(true)
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        match field {
            // Not in the cache, or GitHub gave no account.
            "author" => self.who().author.map(|a| n.has(a)),
            "repo" => Some(repo_is(&self.repo, n)),
            "org" => Some(org_is(&self.repo, n)),
            _ => None,
        }
    }

    fn value(&self, field: &str, value: &str, _now_ms: i64) -> Option<bool> {
        match (field, value) {
            ("author-kind", v) => kind_is(v, self.who().kind),
            // Where it stands can be not known, and no guess is made.
            ("is", "off") if self.off() => Some(true),
            ("is", "arrived") if self.off() => Some(false),
            ("is", "arrived") if self.ended() => Some(true),
            ("is", "off" | "arrived") if self.not_known() => None,
            ("is", "off" | "arrived") => Some(false),
            // Every row whose track is not known, as the tab's `?` count
            // (review of #827): one that ended is arrived too.
            ("is", "unknown") => Some(self.not_known()),
            _ => None,
        }
    }
}

/// The values of the Shipped tab's `is:` (NEX-440): the count of each
/// row's outcome (`shipped::Outcome::is`), in the tab's order. `open`
/// and the waits hold my open PRs of the window and from before it.
pub const SHIPPED_IS: &[&str] = &[
    "released",
    "prereleased",
    "not-seen-in-release",
    "merged-elsewhere",
    "release-not-known",
    "waiting-on-you",
    "waiting-not-known",
    "open",
    "closed",
    "opened",
];

const SHIPPED_FIELDS: &[Field] = &[
    text("repo"),
    text("org"),
    text("label"),
    // The head branch: an agent's prefix (`codex/`).
    text("branch"),
    values("is", SHIPPED_IS),
];

/// A row of the Shipped tab (NEX-440): my PR, so no author field.
impl Fields for crate::shipped::Row {
    const FIELDS: &'static [Field] = SHIPPED_FIELDS;
    const AT: &'static str = "label";

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        let pr = &self.pr;
        match field {
            "repo" => out.push(pr.repo.full_name.as_str().into()),
            "org" => out.extend(owner(&pr.repo.full_name).map(Cow::Borrowed)),
            "label" => out.extend(pr.labels.iter().map(|l| Cow::Borrowed(l.as_str()))),
            "branch" => out.extend(pr.head_ref.as_deref().map(Cow::Borrowed)),
            _ => {}
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        self.title.as_deref().is_some_and(|t| n.has(t))
            || n.has(&self.pr.repo.full_name)
            || n.has(&format!("#{}", self.pr.number))
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        let pr = &self.pr;
        match field {
            "repo" => Some(repo_is(&pr.repo.full_name, n)),
            "org" => Some(org_is(&pr.repo.full_name, n)),
            // Labels not read whole cannot say a label is missing.
            "label" if pr.labels.iter().any(|l| n.has(l)) => Some(true),
            "label" => pr.labels_whole.then_some(false),
            // A deleted fork's branch has no name: not known.
            "branch" => pr.head_ref.as_deref().map(|h| n.has(h)),
            _ => None,
        }
    }

    fn value(&self, field: &str, value: &str, _now_ms: i64) -> Option<bool> {
        match field {
            "is" => Some(crate::shipped::Outcome::of(self).is() == value),
            _ => None,
        }
    }
}

/// One item of the `:ci` board (NEX-159).
#[derive(Debug, Clone, Copy)]
pub enum BoardItem<'a> {
    /// My PR whose CI fails, runs or waits.
    Mine(&'a crate::ci::BoardRow),
    /// A default branch that is red, or passed only on a retry.
    Branch {
        row: &'a crate::ci::BranchRow,
        red: bool,
    },
    /// My PR in a merge queue.
    Queue(&'a crate::ci::QueueRow),
}

const BOARD_FIELDS: &[Field] = &[
    text("author"),
    values("author-kind", AUTHOR_KIND),
    text("repo"),
    text("org"),
    values("kind", &["pr", "branch", "queue"]),
    // `pending`, `none`, `unknown`: as other views say them (#671).
    values(
        "ci",
        &[
            "fail", "pending", "running", "waiting", "pass", "retried", "none", "unknown",
        ],
    ),
    // `bot`: as `author-kind:bot` (#671).
    values("is", &["bot"]),
];

impl BoardItem<'_> {
    fn repo(&self) -> &str {
        match self {
            Self::Mine(r) => &r.pr.pr_ref.full_name,
            Self::Branch { row, .. } => &row.tip.repo,
            Self::Queue(q) => &q.pr.pr_ref.full_name,
        }
    }

    fn author(&self) -> Option<&str> {
        match self {
            Self::Mine(r) => r.pr.author_login.as_deref(),
            Self::Branch { row, .. } => row.tip.author(),
            Self::Queue(q) => q.pr.author_login.as_deref(),
        }
    }

    /// The kind of `author()` (NEX-376): a branch's tip without PR facts
    /// is not known, as in landed.
    fn author_kind(&self) -> AuthorKind {
        match self {
            Self::Mine(r) => r.pr.author_kind,
            Self::Branch { row, .. } => row.tip.author_kind(),
            Self::Queue(q) => q.pr.author_kind,
        }
    }
}

impl Fields for BoardItem<'_> {
    const FIELDS: &'static [Field] = BOARD_FIELDS;
    const AT: &'static str = "author";
    // `ci:pending` is no alias of `ci:running` and `ci:waiting` (#876):
    // a pending rollup no run status explains is neither.
    const ALIASES: &'static [Alias] = &[IS_BOT];

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        match field {
            "repo" => out.push(self.repo().into()),
            "org" => out.extend(owner(self.repo()).map(Cow::Borrowed)),
            "author" => out.extend(self.author().map(Cow::Borrowed)),
            _ => {}
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        match self {
            Self::Mine(r) => r.pr.plain(n),
            Self::Queue(q) => q.pr.plain(n),
            Self::Branch { row, .. } => {
                let tip = &row.tip;
                tip.plain(n)
            }
        }
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        Some(match field {
            "author" => self.author().is_some_and(|a| n.has(a)),
            "repo" => repo_is(self.repo(), n),
            "org" => org_is(self.repo(), n),
            _ => return None,
        })
    }

    fn value(&self, field: &str, value: &str, now_ms: i64) -> Option<bool> {
        use CiState::{Error, Expected, Failure, Pending, Success};
        // `pending`, `running` and `waiting` go by `ci::unfinished`
        // (#876).
        let state = |s: Option<CiState>| match s {
            Some(Failure | Error) => "fail",
            Some(Pending | Expected) => "pending",
            Some(Success) => "pass",
            None => "none",
        };
        match (field, self) {
            ("author-kind", _) => kind_is(value, self.author_kind()),
            ("kind", Self::Mine(_)) => Some(value == "pr"),
            ("kind", Self::Branch { .. }) => Some(value == "branch"),
            ("kind", Self::Queue(_)) => Some(value == "queue"),
            ("ci", Self::Mine(r)) => match value {
                "pending" | "running" | "waiting" => unfinished_is(value, r.unfinished()),
                _ => Some(state(Some(r.ci)) == value),
            },
            // Red now, or green on a retry that gic saw fail first.
            ("ci", Self::Branch { red: true, .. }) => Some(value == "fail"),
            ("ci", Self::Branch { red: false, .. }) => Some(matches!(value, "pass" | "retried")),
            ("ci", Self::Queue(q)) => match q.pr.details.as_ref().map(|d| d.ci(now_ms)) {
                Some(ci @ CiNow::Known(s)) => match value {
                    "pending" | "running" | "waiting" => unfinished_is(
                        value,
                        crate::ci::unfinished(ci, q.pr.details.as_ref().and_then(|d| d.runs)),
                    ),
                    _ => Some(state(s) == value),
                },
                // As the PR list's `ci:unknown` (#671).
                None | Some(CiNow::Unknown(_)) => (value == "unknown").then_some(true),
            },
            _ => None,
        }
    }
}

/// A quiet default branch of the `:ci` board (#908): a line, not an
/// item, filtered by the board's filter (`Query::cast`). It has a repo
/// and is a branch whose CI is not known; it has no author.
#[derive(Debug, Clone, Copy)]
pub struct QuietItem<'a>(pub &'a crate::ci::QuietBranch);

impl Fields for QuietItem<'_> {
    const FIELDS: &'static [Field] = BOARD_FIELDS;
    const AT: &'static str = "author";
    const ALIASES: &'static [Alias] = &[IS_BOT];

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        match field {
            "repo" => out.push(self.0.repo.as_str().into()),
            "org" => out.extend(owner(&self.0.repo).map(Cow::Borrowed)),
            _ => {}
        }
    }

    fn plain(&self, n: &Needle) -> bool {
        n.has(&self.0.repo)
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        Some(match field {
            "repo" => repo_is(&self.0.repo, n),
            "org" => org_is(&self.0.repo, n),
            // No author: as a branch tip without one.
            "author" => false,
            _ => return None,
        })
    }

    fn value(&self, field: &str, value: &str, _now_ms: i64) -> Option<bool> {
        match field {
            "kind" => Some(value == "branch"),
            "ci" => Some(value == "unknown"),
            _ => None,
        }
    }
}

/// A row with no fields, as the checks view, the path view and the
/// x-ray tree show it (NEX-389): the texts it shows, cleaned. `/` there
/// is one literal text, as the diff's (NEX-296): a check's name holds
/// `/`, `:` and `(`, a path `-`, which are no terms there.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    texts: &'a [String],
    /// Each text in lower case, made once by a view that tests many
    /// rows on each key.
    lower: Option<&'a [String]>,
}

impl<'a> Shown<'a> {
    pub fn new(texts: &'a [String]) -> Self {
        Self { texts, lower: None }
    }

    /// `lower` holds each of `texts` in lower case (`str::to_lowercase`).
    pub fn lowered(texts: &'a [String], lower: &'a [String]) -> Self {
        debug_assert_eq!(texts.len(), lower.len());
        Self {
            texts,
            lower: Some(lower),
        }
    }
}

impl Fields for Shown<'_> {
    const FIELDS: &'static [Field] = &[];
    const AT: &'static str = "";
    const LITERAL: bool = true;

    fn plain(&self, n: &Needle) -> bool {
        match self.lower {
            Some(lower) => self.texts.iter().zip(lower).any(|(s, l)| n.has_lower(s, l)),
            None => self.texts.iter().any(|s| n.has(s)),
        }
    }

    fn text(&self, _: &str, _: &Needle) -> Option<bool> {
        None
    }

    fn facet_texts<'b>(&'b self, _: &str, _: &mut Vec<Cow<'b, str>>) {}

    fn value(&self, _: &str, _: &str, _: i64) -> Option<bool> {
        None
    }
}

/// An open PR of `:overlap` (NEX-389): the PR list's fields, and a plain
/// term also finds a file its group shares, as the view shows them under
/// the group. A PR whose files are not known shares none.
#[derive(Debug, Clone, Copy)]
pub struct OverlapPr<'a> {
    pub pr: &'a PrSummary,
    pub paths: &'a [String],
    /// Each of `paths` in lower case, made once per map.
    pub lower: &'a [String],
}

impl Fields for OverlapPr<'_> {
    const FIELDS: &'static [Field] = PR_FIELDS;
    const AT: &'static str = "author";
    const ALIASES: &'static [Alias] = PR_ALIASES;

    fn facet_texts<'a>(&'a self, field: &str, out: &mut Vec<Cow<'a, str>>) {
        self.pr.facet_texts(field, out);
    }

    fn plain(&self, n: &Needle) -> bool {
        self.pr.plain(n)
            || self
                .paths
                .iter()
                .zip(self.lower)
                .any(|(p, l)| n.has_lower(p, l))
    }

    fn text(&self, field: &str, n: &Needle) -> Option<bool> {
        self.pr.text(field, n)
    }

    fn value(&self, field: &str, value: &str, now_ms: i64) -> Option<bool> {
        self.pr.value(field, value, now_ms)
    }
}

/// One field's values among the rows shown, each with how many of them
/// the word it writes would keep (NEX-159). A text field's values come
/// the most first, then by name; a state field's in its fixed order
/// (NEX-399), so a value does not move between opens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facets {
    /// Each value with how many rows its word keeps.
    keep: Vec<Values>,
    /// The same values in the same order, with how many rows stay when
    /// the negated word hides them (NEX-455).
    hide: Vec<Values>,
    notes: Notes,
    /// How many rows were counted.
    all: usize,
}

/// One field's values, each with a count of rows.
type Values = (&'static str, Vec<(String, usize)>);

/// Whether the picker offers `field:value` of `R` (NEX-399): an alias
/// keeps the rows of words it does offer, so `is:bot` is not offered
/// beside `author-kind:bot` (#671).
fn picker_offers<R: Fields + ?Sized>(field: &str, value: &str) -> bool {
    !R::ALIASES
        .iter()
        .any(|a| a.field == field && a.value == value)
}

/// Each field's notes by value (NEX-339): the distinct notes of the
/// rows with that value, joined. A PR number can name a PR in each of
/// several repos, so one value can have several titles.
type Notes = std::collections::HashMap<&'static str, ValueNotes>;

/// One field's notes by value.
type ValueNotes = std::collections::HashMap<String, String>;

impl Facets {
    /// Values of the rows shown, counted with the same rules as `/`.
    /// Unknown states count only when the grammar names them explicitly.
    pub fn for_rows<'a, R: Fields + 'a>(
        rows: impl IntoIterator<Item = &'a R>,
        now_ms: i64,
    ) -> Self {
        let rows: Vec<_> = rows.into_iter().collect();
        let mut out = Self {
            all: rows.len(),
            ..Self::default()
        };
        for field in R::FIELDS {
            let (keep, hide) = match field.kind {
                Kind::Text => {
                    let (counts, notes) = text_field(&rows, field.name);
                    if !notes.is_empty() {
                        out.notes.insert(field.name, notes);
                    }
                    counts
                }
                Kind::Values(values) => values
                    .iter()
                    .filter(|value| picker_offers::<R>(field.name, value))
                    .filter_map(|value| {
                        let has = |r: &&&R| r.value(field.name, value, now_ms) == Some(true);
                        let count = rows.iter().filter(has).count();
                        let stay = |r: &&&R| r.lacks_value(field.name, value, now_ms);
                        (count > 0).then(|| {
                            let stay = rows.iter().filter(stay).count();
                            (((*value).to_owned(), count), ((*value).to_owned(), stay))
                        })
                    })
                    .unzip(),
            };
            out.keep.push((field.name, keep));
            out.hide.push((field.name, hide));
        }
        out
    }

    /// Only the values that narrow the rows (NEX-399): a value every row
    /// has keeps them all, so it filters nothing, and one that every row
    /// has leaves none when it is hidden (NEX-455). A value stays when its
    /// word is in `active`, the `/` text, so Enter can take it out again.
    pub fn narrowing(mut self, active: &str) -> Self {
        let active: Vec<String> = words(active).iter().map(|w| quote(w)).collect();
        let all = self.all;
        for (field, values) in &mut self.keep {
            values.retain(|(value, n)| *n < all || active.contains(&facet_word(field, value)));
        }
        for (field, values) in &mut self.hide {
            let head = format!("-{field}:");
            let hidden = words_hidden(&active, &head);
            values.retain(|(value, n)| (1..all).contains(n) || hidden.contains(value));
            // No row shown has a value that the `/` text hides, or only
            // beside others in its group: all of them stay.
            for value in hidden {
                if !values.iter().any(|(v, _)| *v == value) {
                    values.push((value, all));
                }
            }
        }
        self
    }

    /// The note beside `field:value` (NEX-339): a PR's title, or the
    /// titles of the PRs that share its number, joined by ` · `.
    pub fn note(&self, field: &str, value: &str) -> Option<&str> {
        self.notes.get(field)?.get(value).map(String::as_str)
    }

    /// Without `names`: a field with one value for every row says
    /// nothing (NEX-340: `repo:` and `org:` in a feed of one repo).
    pub fn without(mut self, names: &[&str]) -> Self {
        for side in [&mut self.keep, &mut self.hide] {
            side.retain(|(field, _)| !names.contains(field));
        }
        self
    }

    pub fn fields(&self) -> impl Iterator<Item = (&'static str, &[(String, usize)])> {
        self.side(false)
    }

    /// The values to keep, or to `hide` (NEX-455), each with the rows
    /// that show with its word.
    pub fn side(&self, hide: bool) -> impl Iterator<Item = (&'static str, &[(String, usize)])> {
        let side = if hide { &self.hide } else { &self.keep };
        side.iter()
            .map(|(field, values)| (*field, values.as_slice()))
    }

    #[cfg(test)]
    fn field(&self, name: &str) -> &[(String, usize)] {
        self.fields().find(|(field, _)| *field == name).unwrap().1
    }

    /// The rows that stay without `field:value`.
    #[cfg(test)]
    pub(crate) fn stay(&self, field: &str, value: &str) -> Option<usize> {
        let (_, values) = self.side(true).find(|(name, _)| *name == field)?;
        values.iter().find(|(v, _)| v == value).map(|(_, n)| *n)
    }
}

/// One field's values to keep and to hide.
type Sides = (Vec<(String, usize)>, Vec<(String, usize)>);

/// One text field's facets: each writable value with how many rows its
/// word keeps, the most first, then by name. Also each value's notes:
/// the distinct notes of the rows with that value alone, joined, in the
/// order of the rows (NEX-339). A row counts once for a value, also when
/// several of its texts match the value's word.
/// A section of 1,000 PRs can have 1,000 authors, and a feed 5,000
/// branches; the popup opens on a key (NEX-159, #845). So the count
/// keeps its lists in flat buffers, not in one list per value.
/// The second list has the rows that stay without each value (NEX-455).
fn text_field<R: Fields>(rows: &[&R], field: &str) -> (Sides, ValueNotes) {
    // Each distinct value once, numbered in the order the rows give them,
    // each (value, row) pair in the order of the rows, and each row's note
    // with its value.
    let mut index: std::collections::HashMap<Cow<'_, str>, usize> = Default::default();
    let mut rows_of = Vec::new();
    let mut noted = Vec::new();
    let mut texts = Vec::new();
    for (row, r) in rows.iter().enumerate() {
        r.facet_texts(field, &mut texts);
        // A group gives its value once per event: a note goes with a
        // row that has one value only.
        let note = r
            .facet_note(field)
            .filter(|n| !n.is_empty() && texts.iter().all(|t| *t == texts[0]));
        for value in texts.drain(..) {
            let next = index.len();
            let i = *index.entry(value).or_insert(next);
            rows_of.push((i, row));
            if let Some(note) = note {
                noted.push((i, note));
            }
        }
    }
    let mut values = vec![""; index.len()];
    for (value, &i) in &index {
        values[i] = value.as_ref();
    }
    let rows_of = Lists::new(values.len(), &rows_of);
    let held = match field {
        // Unlike other text fields, `pr:` matches the whole number
        // (`pr_is`): each value holds itself only.
        "pr" => None,
        // A stored repo is a full name, and `org:` takes the owner whole
        // (NEX-269), as `check:` takes a check's name (NEX-316): the word
        // written keeps only rows with that value.
        "repo" | "org" | "check" => Some(whole_holders(&values)),
        _ => Some(holders(&values)),
    };
    // The rows that stay without a value that none has. The others do not
    // know: a list GitHub cut can hold any value.
    let none = Needle {
        text: NO_VALUE.to_owned(),
        case_sensitive: true,
    };
    let sure: Vec<bool> = rows.iter().map(|r| r.lacks(field, &none)).collect();
    let all_sure = sure.iter().filter(|s| **s).count();
    let mut counted = vec![usize::MAX; rows.len()];
    let mut out = Vec::new();
    for (i, value) in values.iter().enumerate() {
        if !writable(value) {
            continue;
        }
        let held = held.as_ref().map_or(std::slice::from_ref(&i), |h| h.of(i));
        let (mut count, mut gone) = (0, 0);
        let word = R::GROUP
            .then(|| needles(value))
            .and_then(|n| n.into_iter().next());
        for row in held.iter().flat_map(|&j| rows_of.of(j)) {
            if counted[*row] != i {
                counted[*row] = i;
                count += 1;
                let stays = word.as_ref().is_some_and(|n| rows[*row].lacks(field, n));
                gone += usize::from(sure[*row] && !stays);
            }
        }
        out.push(((*value).to_owned(), count, all_sure - gone));
    }
    // Values are distinct, so no two entries are equal.
    out.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let out = (out.into_iter())
        .map(|(value, count, stay)| ((value.clone(), count), (value, stay)))
        .unzip();
    let noted = Lists::new(values.len(), &noted);
    let notes = (0..values.len())
        .filter(|&i| !noted.of(i).is_empty())
        .map(|i| {
            let mut seen: Vec<&str> = Vec::new();
            for note in noted.of(i) {
                if !seen.contains(note) {
                    seen.push(note);
                }
            }
            (values[i].to_owned(), seen.join(" · "))
        })
        .collect();
    (out, notes)
}

/// A text that no value holds.
const NO_VALUE: &str = "\u{10ffff}";

/// Lists of items by key, in one buffer: no allocation per key.
struct Lists<T> {
    /// Key `k`'s items are `items[starts[k]..starts[k + 1]]`.
    starts: Vec<usize>,
    items: Vec<T>,
}

impl<T: Copy + Default> Lists<T> {
    /// From (key, item) pairs; each key's items keep their order.
    fn new(keys: usize, pairs: &[(usize, T)]) -> Self {
        let mut starts = vec![0; keys + 1];
        for (k, _) in pairs {
            starts[k + 1] += 1;
        }
        for k in 0..keys {
            starts[k + 1] += starts[k];
        }
        let mut next = starts.clone();
        let mut items = vec![T::default(); pairs.len()];
        for &(k, item) in pairs {
            items[next[k]] = item;
            next[k] += 1;
        }
        Self { starts, items }
    }

    fn of(&self, k: usize) -> &[T] {
        &self.items[self.starts[k]..self.starts[k + 1]]
    }
}

/// A facet value the grammar can write as one word.
pub fn writable(v: &str) -> bool {
    !v.is_empty() && !v.contains(['|', '"'])
}

/// `v` in lower case; borrowed when it is ASCII with no upper-case
/// letter, as most logins and branches are.
pub(crate) fn lower(v: &str) -> Cow<'_, str> {
    if v.is_ascii() && !v.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Borrowed(v)
    } else {
        Cow::Owned(v.to_lowercase())
    }
}

/// The text of the needle that `field:v` parses to, for a writable `v`,
/// and whether it matches case (`needles`): `v`, or `v` in lower case.
fn needle_text<'a>(v: &'a str, low: &'a str) -> (&'a str, bool) {
    if case_matters(v) {
        (v, true)
    } else {
        (low, false)
    }
}

/// For each value, the values its word matches whole (`repo:`, `org:`;
/// NEX-269), with the same smart case as `/`.
fn whole_holders(values: &[&str]) -> Lists<usize> {
    let low: Vec<_> = values.iter().map(|v| lower(v)).collect();
    let mut by_text: std::collections::HashMap<(&str, bool), Vec<usize>> = Default::default();
    for (i, v) in values.iter().enumerate() {
        if writable(v) {
            by_text.entry(needle_text(v, &low[i])).or_default().push(i);
        }
    }
    let mut pairs = Vec::new();
    for (j, v) in values.iter().enumerate() {
        for key in [(*v, true), (low[j].as_ref(), false)] {
            for &i in by_text.get(&key).into_iter().flatten() {
                pairs.push((i, j));
            }
        }
    }
    Lists::new(values.len(), &pairs)
}

/// For each value, the values whose text holds its word's needle, itself
/// too: what the filter would match. A needle with an upper-case letter
/// matches case; others match the lower-case text. The needles are in a
/// tree of their bytes, one tree for each case rule, and each value's
/// text walks the tree from each byte: the walk stops where no needle
/// goes on, so a text costs about its length, not its length squared.
fn holders(values: &[&str]) -> Lists<usize> {
    let low: Vec<_> = values.iter().map(|v| lower(v)).collect();
    // [ignore case, match case]
    let mut trees = [Tree::default(), Tree::default()];
    let mut same = vec![NONE; values.len()];
    for (i, v) in values.iter().enumerate() {
        if writable(v) {
            let (text, case_sensitive) = needle_text(v, &low[i]);
            trees[usize::from(case_sensitive)].add(text.as_bytes(), i, &mut same);
        }
    }
    let mut pairs = Vec::new();
    let mut last = vec![usize::MAX; values.len()];
    for (j, v) in values.iter().enumerate() {
        for (text, tree) in [(low[j].as_ref(), &trees[0]), (*v, &trees[1])] {
            tree.find(text.as_bytes(), |i| {
                let mut i = i;
                while i != NONE {
                    if last[i] != j {
                        last[i] = j;
                        pairs.push((i, j));
                    }
                    i = same[i];
                }
            });
        }
    }
    Lists::new(values.len(), &pairs)
}

/// No node, no value.
const NONE: usize = usize::MAX;

/// A tree of needles by their bytes (a trie). A node's children are a
/// list through `sibling`; the first byte has a table.
struct Tree {
    first: Box<[usize; 256]>,
    nodes: Vec<Node>,
}

struct Node {
    byte: u8,
    child: usize,
    sibling: usize,
    /// The first value whose needle ends here; the next ones follow
    /// `same`.
    end: usize,
}

impl Default for Tree {
    fn default() -> Self {
        Self {
            first: Box::new([NONE; 256]),
            nodes: Vec::new(),
        }
    }
}

impl Tree {
    /// The child of `node` (the root for `NONE`) for `byte`.
    fn child(&self, node: usize, byte: u8) -> usize {
        if node == NONE {
            return self.first[usize::from(byte)];
        }
        let mut at = self.nodes[node].child;
        while at != NONE && self.nodes[at].byte != byte {
            at = self.nodes[at].sibling;
        }
        at
    }

    /// Add value `i`'s needle, which is not empty.
    fn add(&mut self, needle: &[u8], i: usize, same: &mut [usize]) {
        let mut node = NONE;
        for &byte in needle {
            let mut next = self.child(node, byte);
            if next == NONE {
                next = self.nodes.len();
                let sibling = if node == NONE {
                    self.first[usize::from(byte)] = next;
                    NONE
                } else {
                    std::mem::replace(&mut self.nodes[node].child, next)
                };
                self.nodes.push(Node {
                    byte,
                    child: NONE,
                    sibling,
                    end: NONE,
                });
            }
            node = next;
        }
        same[i] = std::mem::replace(&mut self.nodes[node].end, i);
    }

    /// Call `found` with the first value of each needle that `text`
    /// holds, once for each place it starts.
    fn find(&self, text: &[u8], mut found: impl FnMut(usize)) {
        if self.nodes.is_empty() {
            return;
        }
        for from in 0..text.len() {
            let mut node = NONE;
            for &byte in &text[from..] {
                node = self.child(node, byte);
                if node == NONE {
                    break;
                }
                let end = self.nodes[node].end;
                if end != NONE {
                    found(end);
                }
            }
        }
    }
}

/// The values that words of `active` (quoted) hide by `head`, such as
/// `-repo:`. A word with several choices is not one value.
fn words_hidden(active: &[String], head: &str) -> Vec<String> {
    (active.iter())
        .filter_map(|w| w.strip_prefix(head))
        .map(|v| v.trim_matches('"'))
        .filter(|v| !v.is_empty() && !v.contains('|'))
        .map(str::to_owned)
        .collect()
}

/// The word that hides what `word` keeps, or the other way round.
fn opposite(word: &str) -> String {
    match word.strip_prefix('-') {
        Some(keeps) => keeps.to_owned(),
        None => format!("-{word}"),
    }
}

/// The word a facet writes: `repo:cli/cli`, `label:"good first issue"`.
/// Text fields match a part of their text, so `repo:cli/cli` also keeps
/// `cli/cli-extra`; the facet's count says how many rows it keeps.
pub fn facet_word(field: &str, value: &str) -> String {
    quote(&format!("{field}:{value}"))
}

/// `line` with `word` added, or removed when it is there (NEX-159): the
/// filter text stays the truth, and a second choice undoes the first. It
/// takes the place of its opposite: both together keep no row (NEX-455).
pub fn toggle_word(line: &str, word: &str) -> String {
    let mut ws: Vec<String> = words(line).iter().map(|w| quote(w)).collect();
    let other = opposite(word);
    if let Some(at) = ws.iter().position(|w| *w == other) {
        ws[at] = word.to_owned();
        return ws.join(" ");
    }
    match ws.iter().position(|w| w == word) {
        Some(at) => {
            ws.remove(at);
        }
        None => ws.push(word.to_owned()),
    }
    ws.join(" ")
}

/// Where the word being typed starts: after the last space outside
/// quotes; an open quote runs to the end. `None`: no word is being typed.
pub fn last_word(line: &str) -> Option<usize> {
    let mut start = None;
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        if c == '"' {
            quoted = !quoted;
        }
        if c.is_whitespace() && !quoted {
            start = None;
        } else if start.is_none() {
            start = Some(i);
        }
    }
    start
}

/// Values for the word at the end of a `/` line (NEX-179), as the `:`
/// bar completes them: only after a field's `name:` or `@`, from the
/// values the session sent, never from the cache. `repo:` takes repos,
/// `org:` their owners, `author:`, `actor:` and `@` logins, `label:`
/// labels; a state field (`is:`, `ci:`, …) its fixed values. A `-`
/// before the term and the choices before the last `|` stay. Ranked
/// exact, prefix, then part, each in the order of its list. A value
/// with a space is quoted, as [`quote`] writes it. A value with a
/// character that `text::clean` changes, or that the grammar cannot write
/// as one literal value, is not offered.
pub fn complete<R: Fields + ?Sized>(line: &str, values: &crate::complete::Values) -> Completion {
    let none = Completion::default();
    if R::LITERAL {
        return none;
    }
    let Some(start) = last_word(line) else {
        return none;
    };
    let word = &line[start..];
    let bare = word.strip_prefix('-').unwrap_or(word);
    let (field, value) = if let Some(rest) = bare.strip_prefix('@') {
        (R::AT, rest)
    } else {
        match bare.split_once(':') {
            Some((name, rest)) => match R::FIELDS.iter().find(|f| f.name == name) {
                Some(f) => (f.name, rest),
                None => return none,
            },
            None => return none,
        }
    };
    // The choice being typed is after the last `|`.
    let typed = value.rsplit('|').next().unwrap_or(value);
    let at = line.len() - typed.len();
    let needle = typed.trim_matches('"').to_lowercase();
    let kind = R::FIELDS
        .iter()
        .find(|f| f.name == field)
        .map_or(Kind::Text, |f| f.kind);
    let offered: Vec<&str> = match (kind, field) {
        (Kind::Values(known), _) => known.to_vec(),
        (Kind::Text, "repo") => values.repos.iter().map(String::as_str).collect(),
        (Kind::Text, "org") => {
            let mut owners: Vec<&str> = Vec::new();
            for o in values.repos.iter().filter_map(|r| owner(r)) {
                if !owners.contains(&o) {
                    owners.push(o);
                }
            }
            owners
        }
        (Kind::Text, "author" | "actor") => values.logins.iter().map(String::as_str).collect(),
        (Kind::Text, "label") => values.labels.iter().map(String::as_str).collect(),
        _ => Vec::new(),
    };
    let mut ranked: Vec<(u8, Candidate)> = offered
        .into_iter()
        // Use the facet picker's rule: a value must stay one literal.
        // Host text that cleaning changes never goes into the line either.
        .filter(|v| writable(v) && crate::text::clean(v) == *v)
        .filter_map(|v| {
            let lower = v.to_lowercase();
            let tier = if lower == needle {
                0
            } else if lower.starts_with(&needle) {
                1
            } else if lower.contains(&needle) {
                2
            } else {
                return None;
            };
            let text = if v.chars().any(char::is_whitespace) {
                format!("\"{v}\"")
            } else {
                v.to_owned()
            };
            Some((
                tier,
                Candidate {
                    text,
                    help: field.to_owned(),
                    whole_line: false,
                    tag: None,
                    placeholder: false,
                    goes_on: false,
                },
            ))
        })
        .collect();
    ranked.sort_by_key(|(tier, _)| *tier);
    Completion {
        start: at,
        word: typed.to_owned(),
        candidates: ranked.into_iter().map(|(_, c)| c).collect(),
        paths_of: None,
    }
}

#[cfg(test)]
mod reference;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{Label, PrDetailsView};

    /// A line of code, searched as the diff's `/` searches (NEX-296).
    struct Code(&'static str);

    impl Fields for Code {
        const FIELDS: &'static [Field] = &[];
        const AT: &'static str = "author";
        const LITERAL: bool = true;
        fn plain(&self, n: &Needle) -> bool {
            n.has(self.0)
        }
        fn text(&self, _: &str, _: &Needle) -> Option<bool> {
            None
        }
        fn facet_texts<'a>(&'a self, _: &str, _: &mut Vec<Cow<'a, str>>) {}
        fn value(&self, _: &str, _: &str, _: i64) -> Option<bool> {
            None
        }
    }

    /// NEX-296: a literal line is one text with smart case. `::`, `@`,
    /// `-`, `|` and quotes are code, never terms or errors; no values are
    /// offered.
    #[test]
    fn a_literal_line_is_one_text() {
        let q = Query::<Code>::parse("std::sync -x @y a|b").expect("no error");
        assert!(q.matches(&Code("use STD::sync -x @y a|b;"), 0));
        assert!(!q.matches(&Code("std::sync"), 0));
        assert_eq!(q.highlights(), vec![("std::sync -x @y a|b", false)]);
        let q = Query::<Code>::parse("Guard").expect("no error");
        assert_eq!(q.highlights(), vec![("Guard", true)]);
        assert!(!q.matches(&Code("guard"), 0));
        assert!(Query::<Code>::parse("   ").expect("no error").is_empty());
        assert_eq!(
            shown_words::<Code>("repo:x \"y\""),
            vec![Word {
                text: "repo:x \"y\"".into(),
                field: false
            }]
        );
        assert!(
            complete::<Code>("@", &crate::complete::Values::default())
                .candidates
                .is_empty()
        );
    }

    /// NEX-179: what `/` offers for the word at the end, as `(start, texts)`.
    fn offered<R: Fields + ?Sized>(line: &str) -> (usize, Vec<String>) {
        let values = crate::complete::Values {
            repos: vec!["cli/cli".into(), "org/api".into(), "org/web".into()],
            logins: vec!["lena".into(), "mkoenig".into()],
            prs: vec![],
            labels: vec![
                "wip".into(),
                "good first issue".into(),
                "bug".into(),
                // A bidi override: host text that is never offered.
                "fix\u{202e}gub".into(),
            ],
        };
        let c = complete::<R>(line, &values);
        (c.start, c.candidates.into_iter().map(|c| c.text).collect())
    }

    /// NEX-179: values come only after a field's token, from the lists the
    /// session sent: repos, their owners once each, logins, labels (quoted
    /// when they hold a space; none that cleaning changes) and the fixed
    /// values of a state field.
    /// Exact, then prefix, then part; each in its list's order.
    #[test]
    fn a_token_completes_its_values() {
        assert_eq!(
            offered::<PrSummary>("fix repo:"),
            (
                9,
                vec!["cli/cli".into(), "org/api".into(), "org/web".into()]
            )
        );
        assert_eq!(
            offered::<PrSummary>("repo:w").1,
            ["org/web"],
            "a part of the name"
        );
        assert_eq!(offered::<PrSummary>("org:").1, ["cli", "org"]);
        assert_eq!(offered::<PrSummary>("author:m").1, ["mkoenig"]);
        assert_eq!(offered::<PrSummary>("@le").1, ["lena"], "@ is the author");
        assert_eq!(
            offered::<PrSummary>("label:").1,
            ["wip", "\"good first issue\"", "bug"],
            "never a label that cleaning changes"
        );
        assert_eq!(offered::<PrSummary>("ci:").1, CI);
        // Exact first, then prefix, then part.
        assert_eq!(
            offered::<PrSummary>("is:dr").1,
            ["draft"],
            "a state field's values"
        );
        assert_eq!(offered::<PrSummary>("ci:pass").1, ["pass"]);
        assert_eq!(
            offered::<PrSummary>("ci:n").1,
            ["none", "pending", "unknown", "running", "waiting"]
        );
    }

    /// NEX-179: `-` and the choices before `|` stay; only the last choice
    /// is replaced. An open quote is part of the value being typed.
    #[test]
    fn completion_replaces_only_the_choice_being_typed() {
        assert_eq!(offered::<PrSummary>("-repo:a").0, 6);
        assert_eq!(
            offered::<PrSummary>("repo:cli/cli|or"),
            (13, vec!["org/api".into(), "org/web".into()])
        );
        assert_eq!(
            offered::<PrSummary>("x label:\"good f"),
            (8, vec!["\"good first issue\"".into()])
        );
    }

    /// A stored label must remain one literal value when completed.
    /// The grammar cannot quote a pipe or a double quote in a value.
    #[test]
    fn completion_omits_labels_that_change_the_filter_grammar() {
        let values = crate::complete::Values {
            labels: vec![
                "bug|security".into(),
                "needs \"review\"".into(),
                "".into(),
                "good first issue".into(),
                "bug".into(),
            ],
            ..Default::default()
        };
        for line in ["label:", "-label:", "label:docs|"] {
            let completion = complete::<PrSummary>(line, &values);
            let offered: Vec<_> = completion
                .candidates
                .iter()
                .map(|c| c.text.as_str())
                .collect();
            assert_eq!(offered, ["\"good first issue\"", "bug"], "{line}");
        }
    }

    /// NEX-179: no values for a plain word, a word after a space, an
    /// unknown field or a field of another kind of row; the feeds take
    /// their own fields (`actor:`, `kind:`; `@` is the actor there).
    #[test]
    fn only_a_known_token_completes() {
        for line in ["fix", "repo:x ", "nope:", "kind:", "reason:", ""] {
            assert_eq!(
                offered::<PrSummary>(line).1,
                Vec::<String>::new(),
                "{line:?}"
            );
        }
        assert_eq!(offered::<crate::events::FeedRow>("@m").1, ["mkoenig"]);
        assert_eq!(offered::<crate::events::FeedRow>("actor:l").1, ["lena"]);
        assert_eq!(
            offered::<crate::events::FeedRow>("kind:force").1,
            ["force-push"]
        );
        assert_eq!(
            offered::<crate::events::FeedRow>("label:").1,
            Vec::<String>::new()
        );
        // YOUR ISSUES' `fix-ci-failed` holds `ci` too (NEX-426).
        assert_eq!(
            offered::<crate::next::NextRow>("reason:ci").1,
            ["ci-failed", "fix-ci-failed"]
        );
    }
    use crate::ci::{DAY_MS, Retention};
    use crate::review::Opinions;
    use gic_proto::{Host, PrId, PrRef};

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
            author_kind: if author.ends_with("[bot]") {
                AuthorKind::Bot
            } else {
                AuthorKind::User
            },
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: labels
                .iter()
                .map(|l| Label {
                    name: (*l).into(),
                    color: "000000".into(),
                })
                .collect(),
            labels_whole: true,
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
            runs: None,
            review_decision: review,
            review_known: true,
            ci_state: ci,
            ci_known: true,
            ci_at_ms: NOW - 3_600_000,
            waiting: None,
            waiting_not_known: None,
            asked_at_ms: None,
            since: None,
            links: None,
            head_at_ms: Some(NOW - 3_600_000),
            retention: Retention::default(),
            head_sha: Some("a".repeat(40)),
            base_ref: None,
            head_ref: None,
            fetched_at_ms: NOW - 3_600_000,
            my_review: None,
            stack: None,
            read_by_viewer: None,
            opinions: None,
            size: None,
            mergeable: mergeable.map(|m| (m, NOW - 3_600_000)),
            areas: None,
            auto_merge: None,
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

    /// NEX-389: a row with no fields is one literal text over each text
    /// it shows; no text holds the line across two of them.
    #[test]
    fn a_shown_row_is_searched_text_by_text() {
        let owned = |t: &[&str]| t.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let hit = |line: &str, texts: &[&str]| {
            let texts = owned(texts);
            let lower = texts.iter().map(|t| t.to_lowercase()).collect::<Vec<_>>();
            let q = Query::<Shown<'_>>::parse(line).expect("no error");
            let plain = q.matches(&Shown::new(&texts), 0);
            assert_eq!(plain, q.matches(&Shown::lowered(&texts, &lower), 0));
            plain
        };
        assert!(hit("ci / test", &["CI / test (linux)", "failed"]));
        assert!(!hit("ci / test", &["CI /", "test"]));
        assert!(hit("Lint:", &["Lint: rust"]));
        assert!(!hit("Lint:", &["lint: rust"]), "smart case");
    }

    /// NEX-389: overlap takes the PR list's fields, and a plain term also
    /// finds a file the group shares.
    #[test]
    fn an_overlap_pr_matches_its_fields_and_shared_files() {
        let rows = rows();
        let paths = vec!["src/Auth/token.rs".to_owned()];
        let lower = vec!["src/auth/token.rs".to_owned()];
        let row = OverlapPr {
            pr: &rows[1],
            paths: &paths,
            lower: &lower,
        };
        let hit = |line: &str| {
            Query::<OverlapPr<'_>>::parse(line)
                .unwrap()
                .matches(&row, NOW)
        };
        assert!(hit("auth/token"));
        assert!(hit("Auth/") && !hit("AUTH"), "smart case");
        assert!(hit("@mkoenig label:ui"));
        assert!(!hit("-auth"));
        assert!(!hit("repo:org/api"));
        let none = OverlapPr {
            pr: &rows[1],
            paths: &[],
            lower: &[],
        };
        assert!(
            !Query::<OverlapPr<'_>>::parse("auth")
                .unwrap()
                .matches(&none, NOW)
        );
        assert!(Query::<OverlapPr<'_>>::parse("nope:x").is_err());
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

    /// #931: labels not read whole cannot say that a label is missing:
    /// neither `label:` nor `-label:` holds such a row without it, as for
    /// an issue. A label the row holds still matches.
    #[test]
    fn labels_not_read_whole_do_not_say_a_label_is_missing() {
        let mut rows = rows();
        for r in &mut rows {
            r.labels_whole = false;
        }
        assert_eq!(hits_in(&rows, "label:bug"), [12]);
        assert_eq!(hits_in(&rows, "-label:wip"), Vec::<u64>::new());
        assert_eq!(hits_in(&rows, "wip"), [34], "plain text");
        rows[0].labels_whole = true;
        assert_eq!(hits_in(&rows, "-label:wip"), [12]);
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

    /// NEX-269: a repo name with a `/` and `org:` take the whole name,
    /// so a repo chosen in the picker or with `@repo` is that repo only.
    #[test]
    fn a_full_repo_name_and_an_org_match_whole() {
        let mut rows = rows();
        rows.push(pr("org/api-gateway", 78, "Gateway", "lena", &[]));
        rows.push(pr("organic/api", 90, "Other owner", "lena", &[]));
        assert_eq!(hits_in(&rows, "repo:org/api"), [12, 56]);
        assert_eq!(hits_in(&rows, "-repo:org/api"), [34, 78, 90]);
        assert_eq!(hits_in(&rows, "repo:org/api|org/web"), [12, 34, 56]);
        assert_eq!(hits_in(&rows, "repo:Org/api"), Vec::<u64>::new(), "case");
        assert_eq!(hits_in(&rows, "repo:api"), [12, 56, 78, 90], "a part");
        assert_eq!(hits_in(&rows, "repo:org/"), [12, 34, 56, 78], "no name");
        assert_eq!(hits_in(&rows, "repo:/api"), [12, 56, 78, 90], "no owner");
        assert_eq!(hits_in(&rows, "org:org"), [12, 34, 56, 78]);
        assert_eq!(hits_in(&rows, "-org:org"), [90]);
        assert_eq!(hits_in(&rows, "org:or"), Vec::<u64>::new(), "no part");
        let facets = Facets::for_rows(&rows, NOW);
        assert!(facets.field("repo").contains(&("org/api".to_owned(), 2)));
        assert!(facets.field("org").contains(&("org".to_owned(), 4)));
    }

    /// NEX-237: `author-kind:` reads the type GitHub gives the author.
    /// An unknown kind fails the term and its negation (NEX-159), and so
    /// does `is:bot`: unknown is not "not a bot".
    #[test]
    fn author_kind_is_three_valued() {
        let mut rows = rows();
        let mut unknown = pr("org/api", 78, "Old fix", "someone", &[]);
        unknown.author_kind = AuthorKind::Unknown;
        rows.push(unknown);
        assert_eq!(hits_in(&rows, "author-kind:bot"), [56]);
        assert_eq!(hits_in(&rows, "author-kind:user"), [12, 34]);
        assert_eq!(hits_in(&rows, "-author-kind:bot"), [12, 34]);
        assert_eq!(hits_in(&rows, "-author-kind:user"), [56]);
        assert_eq!(hits_in(&rows, "author-kind:bot|user"), [12, 34, 56]);
        assert_eq!(hits_in(&rows, "is:bot"), [56]);
        assert_eq!(hits_in(&rows, "-is:bot"), [12, 34]);
        assert!(
            Filter::parse("author-kind:agent")
                .unwrap_err()
                .contains("author-kind:bot|user")
        );
        assert_eq!(offered::<PrSummary>("author-kind:b").1, ["bot"]);
        assert_eq!(offered::<crate::next::NextRow>("author-kind:u").1, ["user"]);
    }

    /// NEX-159: `org:` looks only at the owner; `repo:` at the whole name.
    #[test]
    fn org_matches_the_owner_only() {
        let mut rows = rows();
        rows.push(pr("api-team/tools", 78, "Lint", "lena", &[]));
        assert_eq!(hits_in(&rows, "org:org"), [12, 34, 56]);
        assert_eq!(hits_in(&rows, "org:api-team"), [78], "not the repo name");
        assert_eq!(
            hits_in(&rows, "org:api"),
            Vec::<u64>::new(),
            "whole (NEX-269)"
        );
        assert_eq!(hits_in(&rows, "repo:api"), [12, 56, 78]);
        assert_eq!(hits_in(&rows, "-org:org"), [78]);
        assert_eq!(hits_in(&rows, "org:ORG"), Vec::<u64>::new(), "smart case");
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
                bots: None,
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
        // NEX-237: with no decision, a bot's approval alone is not
        // "approved"; with a person's it is.
        let by = |approved, bots| {
            Some(Opinions {
                approved,
                changes_requested: 0,
                bots: Some(crate::review::Bots {
                    approved: bots,
                    changes_requested: 0,
                }),
            })
        };
        rows.push(with(10, None, by(1, 1), true));
        rows.push(with(11, None, by(2, 1), true));

        assert_eq!(hits_in(&rows, "review:approved"), [1, 4, 11]);
        assert_eq!(hits_in(&rows, "review:changes"), [2, 5]);
        assert_eq!(hits_in(&rows, "review:required"), [3]);
        assert_eq!(hits_in(&rows, "review:unknown"), [7, 8, 9]);
        assert_eq!(hits_in(&rows, "-review:required"), [1, 2], "4-6 unknown");
        assert_eq!(hits_in(&rows, "-review:approved"), [2, 3, 5, 6, 10]);
        assert_eq!(hits_in(&rows, "review:approved|changes"), [1, 2, 4, 5, 11]);
        assert!(
            Filter::parse("review:none")
                .unwrap_err()
                .contains("review:changes|required|approved|unknown")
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
                .contains("ci:fail|pending|pass")
        );
        // Not a prefix: text with a colon, a lone dash, an empty value.
        assert!(Filter::parse("fix(api): race").is_ok());
        assert!(Filter::parse("- author:").is_ok());
        assert!(Filter::parse("ci:|").is_ok(), "only bars");
        assert_eq!(hits("Fix: "), Vec::<u64>::new());
    }

    /// NEX-179 (founder): a known token with no value yet is no term, so
    /// the list stays while the popup offers values. An unknown name is
    /// an error with no value too, not a search for its text.
    #[test]
    fn a_token_with_no_value_yet_matches_every_row() {
        for line in ["repo:", "@", "-is:", "ci:|", "-@"] {
            assert_eq!(hits(line), [12, 34, 56], "{line:?}");
        }
        assert_eq!(hits("label: api"), hits("api"));
        let err = Filter::parse("nope:").unwrap_err();
        assert!(err.contains("unknown filter `nope:`"), "{err}");
    }

    #[test]
    fn highlights_are_the_positive_text_terms() {
        let f = Filter::parse("Token -wip @lena is:draft ci:fail org:org").unwrap();
        assert_eq!(
            f.highlights(),
            [("Token", true), ("lena", false), ("org", false)]
        );
    }

    /// NEX-159: quotes keep spaces in a value, and only when they close.
    #[test]
    fn quotes_keep_spaces_and_words_read_back() {
        assert_eq!(
            words(r#"label:"good first issue" fix "#),
            ["label:good first issue", "fix"]
        );
        assert_eq!(words(r#"say "hi"#), ["say", "\"hi"], "no closing quote");
        assert_eq!(words(r#""a b" """#), ["a b"], "empty quotes are nothing");
        let mut rows = rows();
        rows[1].labels.push(Label {
            name: "good first issue".into(),
            color: "000000".into(),
        });
        assert_eq!(hits_in(&rows, r#"label:"good first issue""#), [34]);
        assert_eq!(hits_in(&rows, r#"-label:"first issue""#), [12, 56]);
        assert_eq!(
            quote("label:good first issue"),
            r#"label:"good first issue""#
        );
        assert_eq!(quote("-label:a b"), r#"-label:"a b""#);
        assert_eq!(quote("a b"), r#""a b""#);
        assert_eq!(quote("repo:x"), "repo:x");
        let shown = shown_words::<PrSummary>(r#"fix -is:draft @lena label:"a b" state:x"#);
        let chips: Vec<(&str, bool)> = shown.iter().map(|w| (w.text.as_str(), w.field)).collect();
        assert_eq!(
            chips,
            [
                ("fix", false),
                ("-is:draft", true),
                ("@lena", true),
                (r#"label:"a b""#, true),
                ("state:x", false),
            ]
        );
    }

    /// NEX-159: a facet's count is how many shown rows the word it writes
    /// keeps, as the filter reads it; choosing it again removes it.
    #[test]
    fn facet_counts_are_what_their_word_keeps() {
        let mut rows = rows();
        rows.push(pr("org/api-v2", 78, "Port", "lenab", &["bugfix", "bug"]));
        rows.push(pr("other/web", 90, "Docs", "Lena", &["good first issue"]));
        let mut gone = pr("org/web", 91, "Old", "x", &["a|b"]);
        gone.author_login = None;
        gone.is_draft = true;
        rows.push(gone);
        rows[0].details = Some(details(
            Some(CiState::Failure),
            Some(ReviewDecision::Approved),
            Some(Mergeable::Conflicting),
        ));
        rows[1].details = Some(details(
            Some(CiState::Success),
            Some(ReviewDecision::ReviewRequired),
            None,
        ));
        rows[2].author_kind = AuthorKind::Unknown;
        let f = Facets::for_rows(&rows, NOW);
        // NEX-399: every field the list's `/` takes, in help order.
        let names: Vec<&str> = f.fields().map(|(name, _)| name).collect();
        assert_eq!(names, FIELDS);
        // CI and review not read yet are their own value, never a known
        // one. A state field keeps its fixed order, not the counts'.
        assert_eq!(
            f.field("ci"),
            [
                ("fail".to_owned(), 1),
                ("pass".to_owned(), 1),
                ("unknown".to_owned(), 4),
            ]
        );
        assert_eq!(
            f.field("review"),
            [
                ("required".to_owned(), 1),
                ("approved".to_owned(), 1),
                ("unknown".to_owned(), 4),
            ]
        );
        // An unknown kind counts under neither value.
        assert_eq!(f.field("author-kind"), [("user".to_owned(), 5)]);
        // `is:bot` is `author-kind:bot`: not offered twice.
        assert_eq!(
            f.field("is"),
            [
                ("open".to_owned(), 6),
                ("draft".to_owned(), 1),
                ("conflict".to_owned(), 1),
            ]
        );
        assert_eq!(
            f.field("repo"),
            [
                // Not `org/api-v2` (NEX-269).
                ("org/api".to_owned(), 2),
                ("org/web".to_owned(), 2),
                ("org/api-v2".to_owned(), 1),
                ("other/web".to_owned(), 1),
            ]
        );
        assert_eq!(
            f.field("org"),
            [("org".to_owned(), 5), ("other".to_owned(), 1)]
        );
        assert_eq!(
            f.field("author")[0],
            ("lena".to_owned(), 3),
            "lena, lenab, Lena"
        );
        assert!(
            f.field("author").contains(&("Lena".to_owned(), 1)),
            "smart case"
        );
        assert!(!f.field("author").iter().any(|(a, _)| a == "x"), "deleted");
        assert!(
            f.field("label").contains(&("bug".to_owned(), 2)),
            "a PR counts once"
        );
        assert!(
            !f.field("label").iter().any(|(l, _)| l == "a|b"),
            "not writable"
        );
        for (field, values) in f.fields() {
            for (value, count) in values {
                let word = facet_word(field, value);
                assert_eq!(hits_in(&rows, &word).len(), *count, "{word}");
                // NEX-455: and what stays when the word hides them. A
                // value not known is on neither side.
                let left = hits_in(&rows, &format!("-{word}")).len();
                assert_eq!(f.stay(field, value), Some(left), "-{word}");
            }
        }
        assert_eq!(
            facet_word("label", "good first issue"),
            r#"label:"good first issue""#
        );
        let line = toggle_word("fix  @lena", "repo:org/api");
        assert_eq!(line, "fix @lena repo:org/api");
        assert_eq!(toggle_word(&line, "repo:org/api"), "fix @lena");
        let line = toggle_word("", r#"label:"good first issue""#);
        assert_eq!(hits_in(&rows, &line), [90]);
        assert_eq!(toggle_word(&line, r#"label:"good first issue""#), "");
        // NEX-455: a word and the one that hides the same rows take each
        // other's place.
        let line = toggle_word("fix is:bot", "-is:bot");
        assert_eq!(line, "fix -is:bot");
        assert_eq!(toggle_word(&line, "-is:bot"), "fix");
        assert_eq!(toggle_word(&line, "is:bot"), "fix is:bot");
    }

    /// NEX-399: a value that every counted row has filters nothing, so
    /// `f` does not offer it, unless its word is in the filter: Enter
    /// takes it out there. `is:bot` is never offered: `author-kind:bot`
    /// keeps the same rows.
    #[test]
    fn facets_offer_only_values_that_narrow() {
        let mut rows = rows();
        rows[2].author_kind = AuthorKind::User;
        rows[0].details = Some(details(Some(CiState::Failure), None, None));
        let offered = |f: &Facets, field: &str| -> Vec<String> {
            f.fields()
                .find(|(name, _)| *name == field)
                .map(|(_, values)| values.iter().map(|(v, _)| v.clone()).collect())
                .unwrap_or_default()
        };
        let all = Facets::for_rows(&rows, NOW);
        assert_eq!(offered(&all, "is"), ["open"]);
        assert_eq!(offered(&all, "org"), ["org"]);
        let f = all.clone().narrowing("");
        assert!(offered(&f, "is").is_empty(), "every row is open");
        assert!(offered(&f, "org").is_empty(), "every row is in org");
        assert!(
            offered(&f, "author-kind").is_empty(),
            "every author is a user"
        );
        assert_eq!(offered(&f, "ci"), ["fail", "unknown"]);
        assert_eq!(offered(&f, "repo"), ["org/api", "org/web"]);
        // In the filter: kept, so it can be taken out.
        let f = all.clone().narrowing("fix is:open @lena");
        assert_eq!(offered(&f, "is"), ["open"]);
        assert!(offered(&f, "org").is_empty());
        // NEX-455: a value the filter hides has no row, and stays too.
        let offered = |f: &Facets, field: &str| -> Vec<String> {
            f.side(true)
                .find(|(name, _)| *name == field)
                .map(|(_, values)| values.iter().map(|(v, _)| v.clone()).collect())
                .unwrap_or_default()
        };
        let f = all
            .clone()
            .narrowing(r#"-is:draft -label:"good first issue" -org:a|b"#);
        assert_eq!(offered(&f, "is"), ["draft"]);
        assert!(offered(&f, "label").contains(&"good first issue".to_owned()));
        assert!(offered(&f, "org").is_empty(), "two choices are no value");
        // Without a row too: Enter takes the word out again.
        let f = Facets::for_rows(&rows[..0], NOW).narrowing("-author:sam -is:bot");
        assert_eq!(offered(&f, "author"), ["sam"]);
        assert_eq!(offered(&f, "is"), ["bot"]);
        assert_eq!(f.stay("author", "sam"), Some(0));
        let offered = |f: &Facets, field: &str| -> Vec<String> {
            f.field(field).iter().map(|(v, _)| v.clone()).collect()
        };
        let mut bots = rows.clone();
        for r in &mut bots {
            r.author_kind = AuthorKind::Bot;
        }
        bots[0].author_kind = AuthorKind::User;
        let f = Facets::for_rows(&bots, NOW);
        assert_eq!(offered(&f, "author-kind"), ["bot", "user"]);
        assert!(!offered(&f, "is").contains(&"bot".to_owned()));
        assert!(Filter::parse("is:bot").is_ok(), "the grammar keeps it");
    }

    /// #845: the facet count gives the same values, counts, order and
    /// notes as the count before it (`reference`), on many generated rows
    /// of each kind: few and many distinct values, values inside other
    /// values, mixed case, letters that change length in lower case, and
    /// values the grammar cannot write.
    #[test]
    fn facets_count_as_the_reference_does() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        const PARTS: &[&str] = &[
            "a", "ab", "fix", "Fix", "FIX", "x", "-", "/", "1", "12", "ü", "Ü", "İ", "ǅ", "ß", "é",
            " ", "|", "\"", "feature-", "main", "Main", "bot[bot]",
        ];
        let word = |next: &mut dyn FnMut(usize) -> usize, kinds: usize| -> String {
            let len = next(4);
            (0..len)
                .map(|_| PARTS[next(PARTS.len())])
                .collect::<String>()
                + &next(kinds).to_string()
        };
        for round in 0..60 {
            // Few distinct values (each pair tried, in the old count) and
            // many (each part looked up).
            let rows_n = [1, 3, 20, 200, 1500][round % 5];
            let kinds = [2, 10, 50, 5000][round % 4];
            let prs: Vec<PrSummary> = (0..rows_n)
                .map(|i| {
                    let repo = ["org/api", "Org/api", "org/api-v2", "o/ü", "x/Y"][next(5)];
                    let author = word(&mut next, kinds);
                    let labels: Vec<String> =
                        (0..next(4)).map(|_| word(&mut next, kinds)).collect();
                    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                    let mut p = pr(repo, i as u64, "t", &author, &labels);
                    if next(9) == 0 {
                        p.author_login = None;
                    }
                    p.labels_whole = next(6) > 0;
                    p
                })
                .collect();
            assert_eq!(
                Facets::for_rows(&prs, NOW),
                reference::for_rows(&prs, NOW),
                "PRs, round {round}"
            );
            let mut feed: Vec<FeedRow> = (0..rows_n)
                .map(|i| {
                    let git_ref = format!("refs/heads/{}", word(&mut next, kinds));
                    let actor = (next(5) > 0).then(|| word(&mut next, kinds));
                    let repo = ["org/api", "Org/web", "other/web"][next(3)];
                    let mut e = event(i as u64, repo, "push", &git_ref, actor.as_deref());
                    e.pr = (next(4) > 0).then(|| next(kinds.min(300)) as u64);
                    e.pr_title = match next(4) {
                        0 => None,
                        1 => Some(String::new()),
                        n => Some(format!("title {}", n + next(3))),
                    };
                    e
                })
                .collect();
            feed.sort_by_key(|e| e.pr);
            assert_eq!(
                Facets::for_rows(&feed, NOW),
                reference::for_rows(&feed, NOW),
                "feed, round {round}"
            );
            let groups = crate::events::by_pr::group(&feed, 0..feed.len());
            let views: Vec<_> = groups
                .iter()
                .map(|group| InGroup { group, rows: &feed })
                .collect();
            assert_eq!(
                Facets::for_rows(&views, NOW),
                reference::for_rows(&views, NOW),
                "groups, round {round}"
            );
            let landed: Vec<LandedRow> = (0..rows_n)
                .map(|i| {
                    let link = match next(3) {
                        0 => PrLink::Unknown,
                        _ => PrLink::Pr(next(kinds.min(300)) as u64),
                    };
                    let ci = match next(2) {
                        0 => LandedCi::Unknown,
                        _ => LandedCi::Pass,
                    };
                    let mut l = landed(i as u64, "org/api", link, ci);
                    l.checks = (0..next(3)).map(|_| word(&mut next, kinds)).collect();
                    l.actor_login = Some(word(&mut next, kinds));
                    l
                })
                .collect();
            assert_eq!(
                Facets::for_rows(&landed, NOW),
                reference::for_rows(&landed, NOW),
                "landed, round {round}"
            );
        }
    }

    /// NEX-159: many values take the other way of counting (each part of
    /// each value looked up); it counts as the filter does too.
    #[test]
    fn many_facets_count_as_the_filter_does() {
        let rows: Vec<PrSummary> = (0..300u64)
            .map(|i| {
                let author = match i % 3 {
                    0 => format!("a-{i}"),
                    1 => format!("A-{}", i / 7),
                    _ => format!("ü-{}", i % 11),
                };
                let mut p = pr("o/r", i, "t", &author, &[]);
                p.labels = [format!("l-{}", i % 40), format!("L-{}", i % 9)]
                    .into_iter()
                    .map(|name| Label {
                        name,
                        color: "000000".into(),
                    })
                    .collect();
                p
            })
            .collect();
        let mut values: Vec<&str> = rows
            .iter()
            .map(|p| p.author_login.as_deref().unwrap())
            .collect();
        values.sort_unstable();
        values.dedup();
        let d = values.len();
        let parts: usize = values
            .iter()
            .map(|v| v.chars().count() * (v.chars().count() + 1))
            .sum();
        assert!(d * d > parts, "this test takes the parts way");
        let f = Facets::for_rows(&rows, NOW);
        assert!(f.field("author").len() > 100 && f.field("label").len() > 40);
        for field in ["author", "label"] {
            let values = if field == "author" {
                f.field("author")
            } else {
                f.field("label")
            };
            for (value, count) in values {
                let word = facet_word(field, value);
                assert_eq!(hits_in(&rows, &word).len(), *count, "{word}");
            }
        }
    }

    use crate::events::{EventRecord, FeedRow};
    use crate::landed::{Ci as LandedCi, LandedRow, PrLink, Release, RevertLink};

    fn event(n: u64, repo: &str, kind: &str, git_ref: &str, actor: Option<&str>) -> FeedRow {
        FeedRow {
            event: EventRecord {
                key: format!("activity:{n}"),
                repo_db_id: 1,
                kind: kind.into(),
                git_ref: git_ref.into(),
                before_oid: None,
                after_oid: Some("a".repeat(40)),
                actor_login: actor.map(str::to_owned),
                actor_db_id: None,
                actor_kind: gic_proto::AuthorKind::Unknown,
                occurred_at: String::new(),
                occurred_at_ms: 0,
            },
            repo: repo.into(),
            seq: n as i64,
            new: false,
            pr: None,
            commits: None,
            pr_size: None,
            pr_size_later: false,
            pr_title: None,
            pr_branch: false,
            on_default: false,
            pr_merged: false,
        }
    }

    fn query<R: Fields>(rows: &[R], line: &str, key: impl Fn(&R) -> u64) -> Vec<u64> {
        let f = Query::<R>::parse(line).unwrap();
        rows.iter().filter(|r| f.matches(r, NOW)).map(key).collect()
    }

    #[test]
    fn feed_facets_count_exact_pr_numbers_and_unknown_states() {
        fn assert_counts<R: Fields>(rows: &[R]) {
            for (field, values) in Facets::for_rows(rows, NOW).fields() {
                for (value, count) in values {
                    let word = facet_word(field, value);
                    let filter = Query::<R>::parse(&word).unwrap();
                    assert_eq!(
                        rows.iter().filter(|r| filter.matches(r, NOW)).count(),
                        *count,
                        "{word}"
                    );
                }
            }
        }
        let mut events = vec![
            event(1, "org/api", "push", "refs/heads/main", Some("lena")),
            event(
                2,
                "org/api-v2",
                "pr_merge",
                "refs/heads/main",
                Some("lenab"),
            ),
            event(3, "other/web", "force_push", "refs/heads/fix x", None),
        ];
        events[0].pr = Some(1);
        events[1].pr = Some(12);
        assert_counts(&events);
        let mut commits = vec![
            landed(1, "org/api", PrLink::Pr(1), LandedCi::Fail),
            landed(2, "org/api", PrLink::Pr(12), LandedCi::Pass),
            landed(3, "other/web", PrLink::Unknown, LandedCi::Unknown),
        ];
        commits[2].release = Release::Unknown;
        // NEX-316: a check's name is taken whole.
        commits[0].checks = vec!["CI".into()];
        commits[1].checks = vec!["CI".into(), "CI extra".into()];
        let facets = Facets::for_rows(&commits, NOW);
        assert_eq!(
            facets.field("ci"),
            [
                ("fail".into(), 1),
                ("pass".into(), 1),
                ("unknown".into(), 1)
            ]
        );
        assert_counts(&commits);
    }

    /// NEX-339: the `f` picker shows each PR's title beside its number,
    /// for events and for "By PR" groups; values with no title have none.
    #[test]
    fn feed_facets_note_each_pr_title() {
        let mut rows = vec![
            event(1, "org/api", "push", "refs/heads/fix", Some("lena")),
            event(2, "org/api", "pr_merge", "refs/heads/main", Some("lena")),
            event(3, "org/api", "push", "refs/heads/wip", Some("lena")),
        ];
        rows[0].pr = Some(12);
        rows[1].pr = Some(12);
        rows[1].pr_title = Some("Fix the race".into());
        rows[2].pr = Some(34);
        let facets = Facets::for_rows(&rows, NOW);
        assert_eq!(facets.note("pr", "12"), Some("Fix the race"));
        assert_eq!(facets.note("pr", "34"), None, "no title stored");
        assert_eq!(facets.note("actor", "lena"), None);
        let groups = crate::events::by_pr::group(&rows, 0..rows.len());
        let views: Vec<_> = groups
            .iter()
            .map(|group| InGroup { group, rows: &rows })
            .collect();
        let facets = Facets::for_rows(&views, NOW);
        assert_eq!(facets.note("pr", "12"), Some("Fix the race"));
    }

    /// NEX-159: the activity feed's own fields. An event whose PR is not
    /// known is in neither `pr:12` nor `-pr:12`.
    #[test]
    fn activity_rows_filter_by_their_own_fields() {
        let mut rows = vec![
            event(1, "org/api", "push", "refs/heads/main", Some("lena")),
            event(
                2,
                "org/web",
                "force_push",
                "refs/heads/fix-x",
                Some("mkoenig"),
            ),
            event(3, "other/api", "pr_merge", "refs/heads/main", None),
            event(
                4,
                "org/api",
                "branch_creation",
                "refs/heads/wip",
                Some("lena"),
            ),
            event(5, "org/api", "some_new_kind", "refs/tags/v1", Some("bot")),
        ];
        rows[0].pr = Some(12);
        rows[1].pr = Some(34);
        rows[1].pr_title = Some("Surface the Race".into());
        rows[3].new = true;
        let ids = |line: &str| query(&rows, line, |r: &FeedRow| r.seq as u64);
        // NEX-339: a plain term finds the PR's title, with smart case.
        assert_eq!(ids("race"), [2], "the PR title");
        assert_eq!(ids("Race"), [2]);
        assert_eq!(ids("RACE"), Vec::<u64>::new(), "smart case");
        assert_eq!(ids("@lena"), [1, 4]);
        assert_eq!(ids("actor:lena"), [1, 4]);
        assert_eq!(ids("-actor:lena"), [2, 3, 5], "a deleted user is not lena");
        assert_eq!(ids("org:org"), [1, 2, 4, 5]);
        assert_eq!(ids("-org:org"), [3]);
        assert_eq!(ids("kind:force-push|merge"), [2, 3]);
        assert_eq!(ids("-kind:push"), [2, 3, 4, 5], "a new kind is not push");
        assert_eq!(ids("ref:main"), [1, 3]);
        assert_eq!(ids("ref:v1"), [5], "tags too");
        assert_eq!(ids("pr:12"), [1]);
        assert_eq!(ids("pr:#34"), [2]);
        assert_eq!(ids("-pr:12"), [2], "unknown PRs match no side");
        assert_eq!(ids("is:new"), [4]);
        assert_eq!(ids("-is:new"), [1, 2, 3, 5]);
        assert_eq!(ids("#12 api"), [1], "plain terms");
        assert_eq!(ids("force-push"), [2], "the kind as text");
        assert!(
            Query::<FeedRow>::parse("label:x")
                .unwrap_err()
                .contains("actor:, author-kind:, repo:, org:, kind:, ref:, pr:, is:")
        );
        assert!(
            Query::<FeedRow>::parse("kind:pushed")
                .unwrap_err()
                .contains("kind:push|force-push")
        );
    }

    fn landed(n: u64, repo: &str, pr: PrLink, ci: LandedCi) -> LandedRow {
        LandedRow {
            closes: Vec::new(),
            followed: None,
            reverted_at_ms: None,
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            seq: None,
            rewritten: false,
            released_after_ms: None,
            fetched_at_ms: 0,
            repo: repo.into(),
            oid: format!("{n:0>40}"),
            headline: format!("commit {n}"),
            author_login: Some("lena".into()),
            landed_at_ms: NOW - 3_600_000,
            kind: "pr_merge".into(),
            actor_login: Some("merger".into()),
            position: 0,
            pr,
            ci,
            failed: vec![],
            release: Release::Unknown,
            red: vec![],
            reverts: RevertLink::None,
            reverts_also: Vec::new(),
            reverted_by: RevertLink::None,
            revert: crate::landed::RevertState::None,
            retention: Retention { days: Some(90) },
            pr_facts: None,
            size: None,
            ci_on: None,
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec![],
            retry_not_known: false,
            timing: Default::default(),
            failed_checks: Vec::new(),
            stable: None,
        }
    }

    /// NEX-159: landed commits' own fields: CI as shown (an old "no runs"
    /// is unknown, NEX-75), releases, reverts and direct pushes, each
    /// unknown on neither side.
    #[test]
    fn landed_rows_filter_by_their_own_fields() {
        let mut rows = vec![
            landed(1, "org/api", PrLink::Pr(12), LandedCi::Fail),
            landed(2, "org/web", PrLink::None, LandedCi::Pass),
            landed(3, "org/api", PrLink::Unknown, LandedCi::NoRuns),
            landed(4, "org/api", PrLink::Pr(40), LandedCi::NoRuns),
        ];
        rows[3].landed_at_ms = NOW - 200 * DAY_MS;
        rows[0].release = Release::Tag {
            name: "v1".into(),
            prerelease: false,
        };
        rows[1].release = Release::NotYet;
        rows[0].reverted_by = RevertLink::Commit {
            oid: "b".repeat(40),
            pr: PrLink::Unknown,
        };
        rows[2].reverted_by = RevertLink::Unknown;
        rows[0].pr_facts = Some(crate::landed::PrFacts {
            title: "Fix the race".into(),
            author_login: Some("mkoenig".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            person_reviewed: None,
        });
        rows[2].kind = "merge_queue_merge".into();
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("@mkoenig"), [1], "the PR's author when known");
        assert_eq!(ids("author:lena"), [2, 3, 4]);
        assert_eq!(ids("actor:merger"), [1, 2, 3, 4]);
        assert_eq!(ids("kind:queue-merge"), [3]);
        assert_eq!(ids("ci:fail"), [1]);
        assert_eq!(ids("ci:none"), [3]);
        assert_eq!(ids("ci:unknown"), [4], "no runs on an old commit");
        assert_eq!(ids("-ci:fail"), [2, 3], "unknown on no side");
        assert_eq!(ids("pr:12"), [1]);
        assert_eq!(ids("-pr:12"), [2, 4], "an unknown PR on no side");
        assert_eq!(ids("is:released"), [1]);
        assert_eq!(ids("-is:released"), [2], "unknown releases on no side");
        // NEX-313: waits for a release; a repo with none waits for none.
        rows[3].release = Release::NoReleases;
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("is:unreleased"), [2]);
        assert_eq!(ids("-is:unreleased"), [1, 4], "unknown releases on no side");
        rows[3].release = Release::Unknown;
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("is:reverted"), [1]);
        assert_eq!(ids("-is:reverted"), [2, 4]);
        // #662: a reverted change is in no release and waits for none; one
        // that may be reverted is on no side.
        use crate::landed::RevertState;
        for (revert, not_released) in [
            (RevertState::Reverted, vec![1, 2]),
            (RevertState::NotKnown, vec![2]),
        ] {
            let mut rows = rows.clone();
            rows[0].revert = revert;
            let ids = |line: &str| -> Vec<u64> {
                query(&rows, line, |r: &LandedRow| {
                    r.oid.trim_start_matches('0').parse().unwrap()
                })
            };
            assert!(ids("is:released").is_empty());
            assert_eq!(ids("-is:released"), not_released);
            assert_eq!(ids("is:unreleased"), [2]);
        }
        assert_eq!(ids("is:direct"), [2]);
        assert_eq!(ids("-is:direct"), [1, 4], "an unknown PR on no side");
        assert_eq!(ids("race"), [1], "the PR title");
        // NEX-380: mapped since I last looked, as activity's `is:new`.
        rows[2].new = true;
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("is:new"), [3]);
        assert_eq!(ids("-is:new"), [1, 2, 4]);
        // NEX-438: I follow its PR; not known on no side.
        (rows[0].followed, rows[1].followed) = (Some(true), Some(false));
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("is:followed"), [1]);
        assert_eq!(ids("-is:followed"), [2]);
        assert_eq!(ids("#40"), [4]);
        // NEX-262: the PR author's kind; a row without it is neither.
        let mut bot = rows[0].pr_facts.clone().unwrap();
        bot.author_kind = gic_proto::AuthorKind::Bot;
        rows[3].pr_facts = Some(bot);
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("is:bot"), [4]);
        assert_eq!(ids("-is:bot"), [1], "unknown kinds on no side");
        assert_eq!(ids("author-kind:user"), [1]);
        assert_eq!(ids("author-kind:bot|user"), [1, 4]);
    }

    /// NEX-438: `is:off` and `is:arrived` are the Following tab's groups.
    /// A row whose standing is not known, and an author not known, are on
    /// neither side; an end stays an end. `is:unknown` finds every row
    /// whose track is not known, an ended one too. A plain term also finds
    /// an issue's fix by its number.
    #[test]
    fn followed_rows_filter_by_where_they_stand() {
        use crate::followed::{FollowedRow, What};
        use crate::standing::{Follow, MainCi, Off, Stage, Standing, Track, Unknown};
        let row = |n: u64, author: &str, at: Option<(Stage, Track)>| {
            let mut p = pr("org/api", n, "Split it", author, &[]);
            p.author_kind = AuthorKind::User;
            FollowedRow {
                what: What::Pr(p.id.clone(), Some(Box::new(p))),
                repo: "org/api".into(),
                follow: Follow::Auto,
                past_end: false,
                title: None,
                standing: at.map(|(stage, track)| Standing {
                    stage,
                    track,
                    ci: MainCi::Passed,
                    ci_unknown: None,
                    since_ms: None,
                    as_of_ms: None,
                    old_ms: None,
                    old_after_ms: None,
                    release: None,
                    via: None,
                    prerelease: None,
                }),
                waits: None,
                fix_row: None,
            }
        };
        let red = || Track::Off(Off::MainRedSince);
        let hidden = || Track::Unknown(Unknown::Hidden);
        let mut rows = vec![
            row(1, "lena", Some((Stage::Unreleased, red()))),
            row(2, "ana", Some((Stage::Review, Track::On))),
            row(3, "ana", Some((Stage::Review, hidden()))),
            row(4, "ana", Some((Stage::Released, Track::On))),
            // An end stays an end, its track not known (#821: whether a
            // commit reverted it later); off track it is not arrived.
            row(
                5,
                "ana",
                Some((Stage::Released, Track::Unknown(Unknown::RevertNotKnown))),
            ),
            row(6, "ana", Some((Stage::Released, red()))),
            row(7, "ana", None),
        ];
        // Not in the cache: no author, no title.
        rows[6].what = What::Pr(pr("org/api", 7, "", "", &[]).id, None);
        rows[6].repo = "org/web".into();
        let ids = |line: &str| query(&rows, line, FollowedRow::number);
        assert_eq!(ids("is:off"), [1, 6]);
        assert_eq!(ids("-is:off"), [2, 4], "not known: on neither side");
        assert_eq!(ids("is:arrived"), [4, 5]);
        assert_eq!(ids("-is:arrived"), [1, 2, 6]);
        assert_eq!(ids("-is:off -is:arrived"), [2], "on the way");
        assert_eq!(ids("is:unknown"), [3, 5, 7], "the track not known");
        assert_eq!(ids("is:arrived is:unknown"), [5], "ended, track not known");
        assert_eq!(ids("is:off is:unknown"), [] as [u64; 0]);
        assert_eq!(ids("-is:unknown"), [1, 2, 4, 6]);
        assert_eq!(ids("-is:off -is:arrived -is:unknown"), [2]);
        assert_eq!(ids("@lena"), [1]);
        assert_eq!(ids("-author:lena"), [2, 3, 4, 5, 6], "7 has no author");
        assert_eq!(ids("author-kind:user"), [1, 2, 3, 4, 5, 6]);
        assert_eq!(ids("repo:org/web"), [7]);
        assert_eq!(ids("split"), [1, 2, 3, 4, 5, 6]);
        assert_eq!(ids("#7"), [7]);
        let facets = Facets::for_rows(&rows, NOW);
        let is: Vec<_> = facets.field("is").to_vec();
        let want = [("off", 2), ("arrived", 2), ("unknown", 3)];
        assert_eq!(is, want.map(|(v, n)| (v.to_owned(), n)));
        assert_eq!(facets.field("author")[0], ("ana".to_owned(), 5));
    }

    /// #676: `is:unreviewed` keeps a PR no person reviewed, and a change
    /// with no PR (a direct push, a force push). A PR whose reviews were
    /// not read, or not read whole, and a PR link not known are on
    /// neither side.
    #[test]
    fn landed_rows_filter_by_whether_a_person_reviewed_them() {
        let facts = |person_reviewed| crate::landed::PrFacts {
            title: "Fix the race".into(),
            author_login: Some("mkoenig".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            person_reviewed,
        };
        let mut rows = vec![
            landed(1, "org/api", PrLink::Pr(1), LandedCi::Pass),
            landed(2, "org/api", PrLink::Pr(2), LandedCi::Pass),
            landed(3, "org/api", PrLink::Pr(3), LandedCi::Pass),
            landed(4, "org/api", PrLink::Pr(4), LandedCi::Pass),
            landed(5, "org/api", PrLink::None, LandedCi::Pass),
            landed(6, "org/api", PrLink::Unknown, LandedCi::Pass),
            landed(7, "org/api", PrLink::Pr(7), LandedCi::Pass),
        ];
        rows[0].pr_facts = Some(facts(Some(true)));
        rows[1].pr_facts = Some(facts(Some(false)));
        rows[2].pr_facts = Some(facts(None));
        // Row 4 has no facts: they come from a stored PR, or none.
        // A force push skipped review, also with a PR link.
        rows[6].kind = "force_push".into();
        rows[6].pr_facts = Some(facts(Some(true)));
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("is:unreviewed"), [2, 5, 7]);
        assert_eq!(ids("-is:unreviewed"), [1], "not known on no side");
    }

    /// NEX-316: `check:` takes a check's whole name, as Health's Enter
    /// writes it; a landing whose CI is not known is on neither side,
    /// and the `f` picker counts what the term keeps.
    #[test]
    fn landed_rows_filter_by_a_check_by_its_whole_name() {
        let mut rows = vec![
            landed(1, "org/api", PrLink::Pr(1), LandedCi::Fail),
            landed(2, "org/api", PrLink::Pr(2), LandedCi::Pass),
            landed(3, "org/api", PrLink::Pr(3), LandedCi::Unknown),
            landed(4, "org/api", PrLink::Pr(4), LandedCi::Pass),
        ];
        rows[0].checks = vec!["CI".into(), "buildkite/bun".into()];
        rows[1].checks = vec!["CI".into(), "Lint".into()];
        rows[3].checks = vec!["CI extra".into()];
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("check:CI"), [1, 2], "never a part of a name");
        assert_eq!(ids("check:ci"), [1, 2], "smart case");
        assert_eq!(ids("-check:CI"), [4], "CI not known: on neither side");
        assert_eq!(ids(r#"check:"CI extra""#), [4]);
        assert_eq!(ids("check:buildkite/bun"), [1]);
        let facets = Facets::for_rows(&rows, NOW);
        assert_eq!(
            facets.field("check"),
            [
                ("CI".into(), 2),
                ("CI extra".into(), 1),
                ("Lint".into(), 1),
                ("buildkite/bun".into(), 1)
            ]
        );
    }

    /// NEX-159: `:next` takes the PR fields, why it waits and new
    /// activity; "read" from GitHub is not known to be "nothing new".
    #[test]
    fn next_rows_filter_by_reason_and_new_activity() {
        use crate::next::{NextRow, Reason};
        let row = |n: u64, reasons: Vec<Reason>, read: Option<Option<bool>>| {
            let mut p = pr("org/api", n, "t", "lena", &[]);
            if let Some(read) = read {
                let mut d = details(Some(CiState::Failure), None, None);
                d.read_by_viewer = read;
                p.details = Some(d);
            }
            NextRow {
                gates: Vec::new(),
                pr: p,
                reasons,
                facts_at_ms: None,
                not_seen_since_ms: None,
                looked: None,
                stale: false,
                reply_mark: None,
                ask_mark: None,
                unsent_mark: None,
                off_mark: None,
                move_since_ms: None,
                standing: None,
                approvals: Default::default(),
            }
        };
        let rows = vec![
            row(1, vec![Reason::ReviewRequested], Some(Some(false))),
            row(2, vec![Reason::ReReview], Some(Some(true))),
            row(3, vec![Reason::CiFailedOnMine], Some(None)),
            row(4, vec![Reason::ReadyToMerge], None),
            // #676.
            row(
                5,
                vec![Reason::Unsent(crate::cache::PendingReviewRecord {
                    id: "PRR_1".into(),
                    comments: 1,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })],
                None,
            ),
        ];
        let ids = |line: &str| query(&rows, line, |r: &NextRow| r.pr.id.number);
        assert_eq!(ids("reason:unsent"), [5]);
        assert_eq!(ids("reason:review-requested|re-review"), [1, 2]);
        assert_eq!(ids("-reason:ready"), [1, 2, 3, 5]);
        assert_eq!(ids("is:new"), [1]);
        assert_eq!(ids("-is:new"), [2], "not read: no side");
        assert_eq!(ids("ci:fail"), [1, 2, 3]);
        assert_eq!(ids("ci:unknown"), [4, 5]);
        assert_eq!(ids("@lena #3"), [3]);
    }

    /// #672 part 2: `approval:old` and `approval:bot` read the row's head
    /// approvals. Not known fails the term and its negation, as `ci:`
    /// does; `approval:unknown` finds such rows. An issue row has no
    /// approvals: every term fails there.
    #[test]
    fn next_rows_filter_by_the_heads_approvals() {
        use crate::checked::{HeadApprovals, Why};
        use crate::next::{NextRow, Reason};
        let row = |n: u64, old, bots_only, why| NextRow {
            gates: Vec::new(),
            pr: pr("org/api", n, "t", "lena", &[]),
            reasons: vec![Reason::ReviewRequested],
            facts_at_ms: None,
            not_seen_since_ms: None,
            looked: None,
            stale: false,
            reply_mark: None,
            ask_mark: None,
            unsent_mark: None,
            off_mark: None,
            move_since_ms: None,
            standing: None,
            approvals: HeadApprovals {
                old,
                bots_only,
                why,
                after_request: None,
            },
        };
        let rows = vec![
            row(1, Some(true), Some(false), None),
            row(2, Some(false), Some(true), None),
            row(3, Some(false), Some(false), None),
            row(4, None, None, Some(Why::Cut)),
            // An approver of the head of a type gic does not know.
            row(5, Some(false), None, Some(Why::KindNotKnown)),
        ];
        let ids = |line: &str| query(&rows, line, |r: &NextRow| r.pr.id.number);
        assert_eq!(ids("approval:old"), [1]);
        assert_eq!(ids("-approval:old"), [2, 3, 5], "4 not known");
        assert_eq!(ids("approval:bot"), [2]);
        assert_eq!(ids("-approval:bot"), [1, 3], "4 and 5 not known");
        assert_eq!(ids("approval:old|bot"), [1, 2]);
        assert_eq!(ids("approval:unknown"), [4, 5]);
        assert_eq!(ids("-approval:unknown"), [1, 2, 3]);
        assert!(
            Query::<NextRow>::parse("approval:new")
                .unwrap_err()
                .contains("approval:old|bot|unknown")
        );
        // The PR list has no such term.
        assert!(Filter::parse("approval:old").is_err());
    }

    /// NEX-159: the `:ci` board's items: kind, CI, and the PR author or
    /// the branch tip's.
    #[test]
    fn board_items_filter_by_kind_and_ci() {
        use crate::ci::{BoardRow, BranchRow, QueueRow, RedSince};
        let mine = BoardRow {
            pr: pr("org/api", 1, "Fix", "lena", &[]),
            ci: CiState::Pending,
            detail: None,
        };
        let mut tip = landed(2, "org/web", PrLink::Pr(9), LandedCi::Fail);
        tip.author_login = Some("mkoenig".into());
        let red = BranchRow {
            tip,
            newer: 0,
            red_since: RedSince::Unknown,
        };
        let queued = QueueRow {
            pr: pr("other/api", 3, "Queue me", "lena", &[]),
            entry: crate::merge::QueueEntry {
                position: 1,
                state: "QUEUED".into(),
                eta_secs: None,
            },
            read_at_ms: NOW,
        };
        let items = vec![
            BoardItem::Mine(&mine),
            BoardItem::Branch {
                row: &red,
                red: true,
            },
            BoardItem::Queue(&queued),
        ];
        let ids = |line: &str| {
            query(&items, line, |i: &BoardItem| match i {
                BoardItem::Mine(_) => 1,
                BoardItem::Branch { .. } => 2,
                BoardItem::Queue(_) => 3,
            })
        };
        assert_eq!(ids("kind:branch|queue"), [2, 3]);
        assert_eq!(ids("ci:pending"), [1]);
        // #876: GitHub's PENDING rollup, and no run status read.
        assert_eq!(ids("ci:running|waiting"), [] as [u64; 0]);
        assert_eq!(ids("-ci:fail"), [1], "the queued PR's CI is not read");
        assert_eq!(ids("@mkoenig"), [2]);
        assert_eq!(ids("org:org"), [1, 2]);
        assert_eq!(ids("queue"), [3], "plain: the title");
    }

    /// NEX-376: the board's `author-kind:` is its PR author's kind as
    /// GitHub types the account; a branch tip without PR facts is on
    /// neither side.
    #[test]
    fn board_items_filter_by_author_kind() {
        use crate::ci::{BoardRow, BranchRow, QueueRow, RedSince};
        let mine = BoardRow {
            pr: pr("org/api", 1, "Fix", "lena", &[]),
            ci: CiState::Pending,
            detail: None,
        };
        let red = BranchRow {
            tip: landed(2, "org/web", PrLink::Pr(9), LandedCi::Fail),
            newer: 0,
            red_since: RedSince::Unknown,
        };
        let mut bot = pr("other/api", 3, "Bump", "renovate", &[]);
        bot.author_kind = AuthorKind::Bot;
        let queued = QueueRow {
            pr: bot,
            entry: crate::merge::QueueEntry {
                position: 1,
                state: "QUEUED".into(),
                eta_secs: None,
            },
            read_at_ms: NOW,
        };
        let items = vec![
            BoardItem::Mine(&mine),
            BoardItem::Branch {
                row: &red,
                red: true,
            },
            BoardItem::Queue(&queued),
        ];
        let ids = |line: &str| {
            query(&items, line, |i: &BoardItem| match i {
                BoardItem::Mine(_) => 1,
                BoardItem::Branch { .. } => 2,
                BoardItem::Queue(_) => 3,
            })
        };
        assert_eq!(ids("author-kind:bot"), [3]);
        assert_eq!(ids("author-kind:user"), [1]);
        assert_eq!(ids("-author-kind:user"), [3], "the tip's kind is not known");
        assert_eq!(offered::<BoardItem<'static>>("author-kind:b").1, ["bot"]);
    }

    /// NEX-376: activity's `author-kind:` is the actor's kind as GitHub
    /// types the account; an event stored before gic read it is on
    /// neither side, also in a "By PR" group.
    #[test]
    fn events_filter_by_actor_kind() {
        let mut rows = vec![
            event(1, "org/api", "push", "refs/heads/a", Some("lena")),
            event(
                2,
                "org/api",
                "push",
                "refs/heads/b",
                Some("dependabot[bot]"),
            ),
            event(3, "org/api", "push", "refs/heads/c", Some("old")),
        ];
        rows[0].event.actor_kind = AuthorKind::User;
        rows[1].event.actor_kind = AuthorKind::Bot;
        let ids = |line: &str| query(&rows, line, |r: &FeedRow| r.seq as u64);
        assert_eq!(ids("author-kind:bot"), [2]);
        assert_eq!(ids("author-kind:user"), [1]);
        assert_eq!(ids("-author-kind:bot"), [1], "an unknown kind on no side");
        assert_eq!(ids("-author-kind:user"), [2]);
        assert_eq!(ids("author-kind:bot|user"), [1, 2]);
        assert_eq!(offered::<FeedRow>("author-kind:u").1, ["user"]);
        // The bot's push and the old one, to one PR.
        rows[1].pr = Some(7);
        rows[2].pr = Some(7);
        let groups = crate::events::by_pr::group(&rows, [1, 2]);
        assert_eq!(groups.len(), 1);
        let one = InGroup {
            group: &groups[0],
            rows: &rows,
        };
        let f = Query::<InGroup<'_>>::parse("author-kind:bot").unwrap();
        assert!(f.matches(&one, NOW), "a group with a bot's event");
        let f = Query::<InGroup<'_>>::parse("-author-kind:bot").unwrap();
        assert!(!f.matches(&one, NOW), "a group with a bot's event");
        let f = Query::<InGroup<'_>>::parse("author-kind:user").unwrap();
        assert!(!f.matches(&one, NOW), "no person's event in it");
    }

    /// The rows that `a` keeps are the rows that `b` keeps.
    fn same_rows<R: Fields>(rows: &[R], a: &str, b: &str) {
        let (fa, fb) = (Query::<R>::parse(a).unwrap(), Query::<R>::parse(b).unwrap());
        for (i, r) in rows.iter().enumerate() {
            assert_eq!(
                fa.matches(r, NOW),
                fb.matches(r, NOW),
                "row {i}: {a} and {b}"
            );
        }
    }

    /// The `f` picker counts each value it offers as its word filters,
    /// and offers no alias (#671).
    fn facets_hold_no_alias<R: Fields>(rows: &[R]) {
        for (field, values) in Facets::for_rows(rows, NOW).fields() {
            for (value, count) in values {
                assert!(
                    picker_offers::<R>(field, value),
                    "{field}:{value} is an alias"
                );
                let filter = Query::<R>::parse(&facet_word(field, value)).unwrap();
                let kept = rows.iter().filter(|r| filter.matches(r, NOW)).count();
                assert_eq!(kept, *count, "{field}:{value}");
            }
        }
    }

    /// PRs with each CI and each author kind, for the views that show
    /// PRs (#671): 1 runs, 2 waits for approval, 3 passed, 4 failed,
    /// 5 has no checks, 6 has CI not read.
    fn prs_of_each_ci() -> Vec<PrSummary> {
        let ci = [
            Some(Some(CiState::Pending)),
            Some(Some(CiState::Expected)),
            Some(Some(CiState::Success)),
            Some(Some(CiState::Failure)),
            Some(None),
            None,
        ];
        let kinds = [
            AuthorKind::User,
            AuthorKind::Bot,
            AuthorKind::Unknown,
            AuthorKind::User,
            AuthorKind::User,
            AuthorKind::Bot,
        ];
        let authors = ["lena", "renovate", "ana", "lena", "mkoenig", "bob"];
        (0..6)
            .map(|i| {
                let mut p = pr("org/api", i as u64 + 1, "t", authors[i], &[]);
                p.author_kind = kinds[i];
                p.details = ci[i].map(|c| details(c, None, None));
                p
            })
            .collect()
    }

    /// #671, #876: the PR list, `:next` and `:overlap` take the board's
    /// `ci:running` and `ci:waiting`, the parts of `ci:pending`, from a
    /// check run's own status (`PrDetailsView::runs`). A workflow that
    /// waits for approval (`expected`) waits. A pending rollup no run
    /// status explains is `ci:pending` only: on neither side of the
    /// other two, as CI not read. `f` offers `pending` only.
    #[test]
    fn pr_rows_take_the_boards_ci_words() {
        use crate::checks::Runs;
        let mut prs = prs_of_each_ci();
        let none: [u64; 0] = [];
        // 1: GitHub's PENDING rollup, and no run status read.
        assert_eq!(hits_in(&prs, "ci:running"), none);
        assert_eq!(hits_in(&prs, "ci:waiting"), [2]);
        assert_eq!(
            hits_in(&prs, "-ci:running"),
            [2, 3, 4, 5],
            "1 neither, 6 not read"
        );
        assert_eq!(
            hits_in(&prs, "-ci:waiting"),
            [3, 4, 5],
            "1 neither, 6 not read"
        );
        assert_eq!(hits_in(&prs, "ci:running|waiting"), [2]);
        assert_eq!(hits_in(&prs, "ci:pending"), [1, 2]);
        assert_eq!(hits_in(&prs, "-ci:pending"), [3, 4, 5]);
        // 1: a check run is in progress.
        prs[0].details.as_mut().unwrap().runs = Some(Runs::Running);
        assert_eq!(hits_in(&prs, "ci:running"), [1]);
        assert_eq!(hits_in(&prs, "-ci:running"), [2, 3, 4, 5], "6 not read");
        assert_eq!(hits_in(&prs, "ci:waiting"), [2]);
        same_rows(&prs, "ci:pending", "ci:running|waiting");
        same_rows(&prs, "-ci:pending", "-ci:running|waiting");
        // 1: each check that has not finished is a queued run.
        prs[0].details.as_mut().unwrap().runs = Some(Runs::Waiting);
        assert_eq!(hits_in(&prs, "ci:running"), none);
        assert_eq!(hits_in(&prs, "ci:waiting"), [1, 2]);
        let facets = Facets::for_rows(&prs, NOW);
        let ci: Vec<&str> = facets.field("ci").iter().map(|(v, _)| v.as_str()).collect();
        assert_eq!(ci, ["fail", "pending", "pass", "none", "unknown"]);
        facets_hold_no_alias(&prs);
        let number = |r: &crate::next::NextRow| r.pr.id.number;
        let next: Vec<_> = prs.iter().cloned().map(next_row).collect();
        assert_eq!(query(&next, "ci:running", number), none);
        assert_eq!(query(&next, "ci:waiting", number), [1, 2]);
        let overlap: Vec<_> = prs.iter().map(overlap_pr).collect();
        assert_eq!(query(&overlap, "ci:running", |r| r.pr.id.number), none);
        assert_eq!(query(&overlap, "ci:waiting", |r| r.pr.id.number), [1, 2]);
    }

    fn next_row(pr: PrSummary) -> crate::next::NextRow {
        crate::next::NextRow {
            gates: Vec::new(),
            pr,
            reasons: Vec::new(),
            facts_at_ms: None,
            not_seen_since_ms: None,
            looked: None,
            stale: false,
            reply_mark: None,
            ask_mark: None,
            unsent_mark: None,
            off_mark: None,
            move_since_ms: None,
            standing: None,
            approvals: Default::default(),
        }
    }

    fn overlap_pr(pr: &PrSummary) -> OverlapPr<'_> {
        OverlapPr {
            pr,
            paths: &[],
            lower: &[],
        }
    }

    fn queued(pr: PrSummary) -> crate::ci::QueueRow {
        crate::ci::QueueRow {
            pr,
            entry: crate::merge::QueueEntry {
                position: 1,
                state: "QUEUED".into(),
                eta_secs: None,
            },
            read_at_ms: NOW,
        }
    }

    /// #671: the `:ci` board takes `ci:pending` (CI that has not
    /// finished), `ci:none`, `ci:unknown` and `is:bot`, as the PR list
    /// does. A queued PR whose CI is not read is on no side of the other
    /// words. #876: `ci:pending` is no alias of `ci:running|waiting`: a
    /// pending rollup no run status explains is neither.
    #[test]
    fn board_items_take_the_shared_words() {
        use crate::ci::{BoardRow, BranchRow, RedSince};
        let prs = prs_of_each_ci();
        let mine: Vec<BoardRow> = [(1, CiState::Pending), (2, CiState::Expected)]
            .map(|(n, ci)| BoardRow {
                pr: prs[n - 1].clone(),
                ci,
                detail: None,
            })
            .into();
        let red = BranchRow {
            tip: landed(7, "org/web", PrLink::Pr(9), LandedCi::Fail),
            newer: 0,
            red_since: RedSince::Unknown,
        };
        let queue: Vec<_> = prs[2..].iter().cloned().map(queued).collect();
        let mut items: Vec<BoardItem> = mine.iter().map(BoardItem::Mine).collect();
        items.push(BoardItem::Branch {
            row: &red,
            red: true,
        });
        items.extend(queue.iter().map(BoardItem::Queue));
        let ids = |line: &str| {
            query(&items, line, |i: &BoardItem| match i {
                BoardItem::Mine(r) => r.pr.id.number,
                BoardItem::Branch { .. } => 7,
                BoardItem::Queue(q) => q.pr.id.number,
            })
        };
        assert_eq!(ids("ci:pending"), [1, 2]);
        assert_eq!(ids("-ci:pending"), [7, 3, 4, 5], "6 not read");
        assert_eq!(ids("ci:running|waiting"), [2], "1: pending only");
        assert_eq!(ids("ci:none"), [5]);
        assert_eq!(ids("ci:unknown"), [6]);
        assert_eq!(ids("-ci:unknown"), [1, 2, 7, 3, 4, 5]);
        assert_eq!(ids("is:bot"), [2, 6]);
        assert_eq!(ids("-is:bot"), [1, 4, 5], "3 and the tip: kind not known");
        same_rows(&items, "is:bot", "author-kind:bot");
        same_rows(&items, "-is:bot", "-author-kind:bot");
        let facets = Facets::for_rows(&items, NOW);
        assert!(facets.field("is").is_empty(), "`is:bot` is not offered");
        facets_hold_no_alias(&items);
    }

    /// #870: landed takes `ci:running` and `ci:waiting` with the board's
    /// meanings, read from the stored runs, and `ci:pending` is any CI
    /// that has not finished. A landing whose CI has not finished where
    /// gic does not know whether it runs or waits is `pending` only: on
    /// neither side of `running` and `waiting`. `f` offers `pending`.
    #[test]
    fn landed_rows_take_the_boards_ci_words() {
        let rows = vec![
            landed(1, "org/api", PrLink::Pr(1), LandedCi::Running),
            landed(2, "org/api", PrLink::Pr(2), LandedCi::Waiting),
            landed(3, "org/api", PrLink::Pr(3), LandedCi::Pending),
            landed(4, "org/api", PrLink::Pr(4), LandedCi::Pass),
            landed(5, "org/api", PrLink::Pr(5), LandedCi::Unknown),
        ];
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("ci:pending"), [1, 2, 3]);
        assert_eq!(ids("-ci:pending"), [4], "5 not known");
        assert_eq!(ids("ci:running"), [1]);
        assert_eq!(ids("-ci:running"), [2, 4], "3: runs or waits, not known");
        assert_eq!(ids("ci:waiting"), [2]);
        assert_eq!(ids("-ci:waiting"), [1, 4], "3: runs or waits, not known");
        assert_eq!(ids("ci:running|waiting"), [1, 2]);
        let facets = Facets::for_rows(&rows, NOW);
        let ci: Vec<&str> = facets.field("ci").iter().map(|(v, _)| v.as_str()).collect();
        assert_eq!(ci, ["pending", "pass", "unknown"]);
        facets_hold_no_alias(&rows);
    }

    /// #870: landed takes the board's `ci:retried`: it passes, and a
    /// workflow's newest attempt passed after a failed attempt on the
    /// same commit. CI not known, or a re-run that passed whose earlier
    /// attempt gic has not read, is on neither side. A branch tip says
    /// the same on the board.
    #[test]
    fn landed_rows_take_ci_retried() {
        use crate::ci::{BranchRow, RedSince};
        let mut rows = vec![
            landed(1, "org/api", PrLink::Pr(1), LandedCi::Pass),
            landed(2, "org/api", PrLink::Pr(2), LandedCi::Pass),
            landed(3, "org/api", PrLink::Pr(3), LandedCi::Pass),
            landed(4, "org/api", PrLink::Pr(4), LandedCi::Unknown),
            landed(5, "org/api", PrLink::Pr(5), LandedCi::Fail),
            landed(6, "org/api", PrLink::Pr(6), LandedCi::Running),
        ];
        rows[0].passed_on_retry = vec!["Tests".into()];
        rows[2].retry_not_known = true;
        rows[3].passed_on_retry = vec!["Tests".into()];
        // Another workflow fails: the commit did not pass.
        rows[4].passed_on_retry = vec!["Tests".into()];
        let ids = |line: &str| {
            query(&rows, line, |r: &LandedRow| {
                r.oid.trim_start_matches('0').parse().unwrap()
            })
        };
        assert_eq!(ids("ci:retried"), [1]);
        assert_eq!(ids("-ci:retried"), [2, 5, 6], "3 and 4 not known");
        assert_eq!(ids("ci:pass"), [1, 2, 3], "a retried pass still passes");
        assert_eq!(ids("ci:retried|fail"), [1, 5]);
        // The board's branch part holds a tip green on a retry.
        let tip = BranchRow {
            tip: rows[0].clone(),
            newer: 0,
            red_since: RedSince::Unknown,
        };
        let item = [BoardItem::Branch {
            row: &tip,
            red: false,
        }];
        for line in ["ci:retried", "-ci:retried", "ci:pass", "ci:pending"] {
            assert_eq!(
                query(&item, line, |_| 1u64),
                query(&rows[..1], line, |_| 1u64),
                "{line}"
            );
        }
    }

    /// #870, #876: the same CI facts under the parsers of the PR list,
    /// the board, `:next`, `:overlap` and landed give the same rows for
    /// `ci:running`, `ci:waiting` and `ci:pending`, and their negations.
    /// A pending rollup no run status explains (4) is `ci:pending` alone
    /// in each, as a landing whose runs do not say (#870).
    #[test]
    fn ci_running_waiting_and_pending_mean_the_same_in_every_view() {
        use crate::checks::Runs;
        use crate::ci::BoardRow;
        // The same facts in each view: a check run in progress; runs
        // that all wait; a workflow that waits for approval; GitHub's
        // PENDING rollup with no run status (#876); a pass; a failure.
        let facts = [
            (CiState::Pending, Some(Runs::Running), LandedCi::Running),
            (CiState::Pending, Some(Runs::Waiting), LandedCi::Waiting),
            (CiState::Expected, None, LandedCi::Waiting),
            (CiState::Pending, None, LandedCi::Pending),
            (CiState::Success, None, LandedCi::Pass),
            (CiState::Failure, None, LandedCi::Fail),
        ];
        let prs: Vec<PrSummary> = facts
            .iter()
            .enumerate()
            .map(|(i, (ci, runs, _))| {
                let mut p = pr("org/api", i as u64 + 1, "t", "lena", &[]);
                let mut d = details(Some(*ci), None, None);
                d.runs = *runs;
                p.details = Some(d);
                p
            })
            .collect();
        let mine: Vec<BoardRow> = facts
            .iter()
            .zip(&prs)
            .map(|((ci, ..), pr)| BoardRow {
                pr: pr.clone(),
                ci: *ci,
                detail: None,
            })
            .collect();
        let board: Vec<_> = mine.iter().map(BoardItem::Mine).collect();
        let next: Vec<_> = prs.iter().cloned().map(next_row).collect();
        let overlap: Vec<_> = prs.iter().map(overlap_pr).collect();
        let landed_rows: Vec<LandedRow> = facts
            .iter()
            .enumerate()
            .map(|(i, (.., ci))| {
                let n = i as u64 + 1;
                landed(n, "org/api", PrLink::Pr(n), *ci)
            })
            .collect();
        let number = |r: &BoardItem| match r {
            BoardItem::Mine(r) => r.pr.id.number,
            _ => 0,
        };
        let oid = |r: &LandedRow| r.oid.trim_start_matches('0').parse().unwrap();
        for (line, want) in [
            ("ci:running", vec![1]),
            ("-ci:running", vec![2, 3, 5, 6]),
            ("ci:waiting", vec![2, 3]),
            ("-ci:waiting", vec![1, 5, 6]),
            ("ci:pending", vec![1, 2, 3, 4]),
            ("-ci:pending", vec![5, 6]),
            ("ci:running|waiting", vec![1, 2, 3]),
        ] {
            assert_eq!(hits_in(&prs, line), want, "list {line}");
            assert_eq!(query(&board, line, number), want, "board {line}");
            let n = |r: &crate::next::NextRow| r.pr.id.number;
            assert_eq!(query(&next, line, n), want, ":next {line}");
            assert_eq!(
                query(&overlap, line, |r| r.pr.id.number),
                want,
                ":overlap {line}"
            );
            assert_eq!(query(&landed_rows, line, oid), want, "landed {line}");
        }
    }

    /// #671: activity takes `is:bot`, as `author-kind:bot`: the actor's
    /// kind, as GitHub types the account. Unknown is on no side, also
    /// in a "By PR" group.
    #[test]
    fn events_take_is_bot() {
        let mut rows = vec![
            event(1, "org/api", "push", "refs/heads/a", Some("lena")),
            event(2, "org/api", "push", "refs/heads/b", Some("app[bot]")),
            event(3, "org/api", "push", "refs/heads/c", Some("old")),
        ];
        rows[0].event.actor_kind = AuthorKind::User;
        rows[1].event.actor_kind = AuthorKind::Bot;
        let ids = |line: &str| query(&rows, line, |r: &FeedRow| r.seq as u64);
        assert_eq!(ids("is:bot"), [2]);
        assert_eq!(ids("-is:bot"), [1], "3: kind not known");
        assert_eq!(ids("is:new|bot"), [2]);
        same_rows(&rows, "is:bot", "author-kind:bot");
        same_rows(&rows, "-is:bot", "-author-kind:bot");
        facets_hold_no_alias(&rows);
        rows[1].pr = Some(7);
        rows[2].pr = Some(7);
        let groups = crate::events::by_pr::group(&rows, 0..rows.len());
        let views: Vec<_> = groups
            .iter()
            .map(|group| InGroup { group, rows: &rows })
            .collect();
        same_rows(&views, "is:bot", "author-kind:bot");
        same_rows(&views, "-is:bot", "-author-kind:bot");
        assert_eq!(
            views
                .iter()
                .filter(|v| Query::<InGroup<'_>>::parse("is:bot")
                    .unwrap()
                    .matches(v, NOW))
                .count(),
            1
        );
    }

    /// #671: a word means the same in every view that shows the row. A
    /// PR answers each `ci:` word, `is:bot` and `@x` the same in the PR
    /// list, `:next`, `:overlap` and the `:ci` board; a landing the same
    /// in landed and as a branch tip on the board; and `is:bot` is
    /// `author-kind:bot` in every view.
    #[test]
    fn a_word_means_the_same_in_every_view() {
        use crate::ci::{BoardRow, BranchRow, RedSince};
        let prs = prs_of_each_ci();
        let next: Vec<_> = prs.iter().cloned().map(next_row).collect();
        let overlap: Vec<_> = prs.iter().map(overlap_pr).collect();
        let queue: Vec<_> = prs.iter().cloned().map(queued).collect();
        let on_board: Vec<_> = queue.iter().map(BoardItem::Queue).collect();
        // The board holds my PRs whose CI is known and not done.
        let mine: Vec<BoardRow> = prs
            .iter()
            .filter_map(|p| match p.details.as_ref()?.ci(NOW) {
                CiNow::Known(Some(ci)) => Some(BoardRow {
                    pr: p.clone(),
                    ci,
                    detail: None,
                }),
                _ => None,
            })
            .collect();
        let mine_items: Vec<_> = mine.iter().map(BoardItem::Mine).collect();
        let lines = [
            "ci:pending",
            "-ci:pending",
            "ci:running",
            "-ci:running",
            "ci:waiting",
            "-ci:waiting",
            "ci:pass",
            "-ci:pass",
            "ci:fail",
            "-ci:fail",
            "ci:none",
            "-ci:none",
            "ci:unknown",
            "-ci:unknown",
            "ci:pending|pass",
            "is:bot",
            "-is:bot",
            "author-kind:bot",
            "@lena",
            "-@lena",
            "author:lena",
        ];
        for line in lines {
            let list = hits_in(&prs, line);
            let number = |r: &crate::next::NextRow| r.pr.id.number;
            assert_eq!(query(&next, line, number), list, ":next {line}");
            assert_eq!(
                query(&overlap, line, |r| r.pr.id.number),
                list,
                "overlap {line}"
            );
            let board = |i: &BoardItem| match i {
                BoardItem::Mine(r) => r.pr.id.number,
                BoardItem::Queue(q) => q.pr.id.number,
                BoardItem::Branch { .. } => 0,
            };
            assert_eq!(query(&on_board, line, board), list, "queue {line}");
            let known: Vec<u64> = mine.iter().map(|r| r.pr.id.number).collect();
            let list_known: Vec<u64> = list.iter().copied().filter(|n| known.contains(n)).collect();
            assert_eq!(query(&mine_items, line, board), list_known, "mine {line}");
        }
        // A landing in landed and as the board's branch tip.
        let facts = |kind| crate::landed::PrFacts {
            title: "Fix".into(),
            author_login: Some("lena".into()),
            author_kind: kind,
            author_association: None,
            person_reviewed: None,
        };
        let mut tips = vec![
            landed(1, "org/api", PrLink::Pr(1), LandedCi::Fail),
            landed(2, "org/api", PrLink::Pr(2), LandedCi::Fail),
            landed(3, "org/api", PrLink::Pr(3), LandedCi::Fail),
        ];
        tips[0].pr_facts = Some(facts(AuthorKind::Bot));
        tips[1].pr_facts = Some(facts(AuthorKind::User));
        tips[1].author_login = Some("mkoenig".into());
        let branches: Vec<_> = tips
            .iter()
            .cloned()
            .map(|tip| BranchRow {
                tip,
                newer: 0,
                red_since: RedSince::Unknown,
            })
            .collect();
        let red: Vec<_> = branches
            .iter()
            .map(|row| BoardItem::Branch { row, red: true })
            .collect();
        let oid = |r: &LandedRow| r.oid.trim_start_matches('0').parse().unwrap();
        let tip = |i: &BoardItem| match i {
            BoardItem::Branch { row, .. } => oid(&row.tip),
            _ => 0,
        };
        for line in [
            "is:bot",
            "-is:bot",
            "author-kind:bot",
            "@lena",
            "-@lena",
            "ci:fail",
        ] {
            assert_eq!(query(&red, line, tip), query(&tips, line, oid), "{line}");
        }
        for (a, b) in [
            ("is:bot", "author-kind:bot"),
            ("-is:bot", "-author-kind:bot"),
        ] {
            same_rows(&prs, a, b);
            same_rows(&next, a, b);
            same_rows(&overlap, a, b);
            same_rows(&on_board, a, b);
            same_rows(&tips, a, b);
            same_rows(&red, a, b);
        }
    }
}
