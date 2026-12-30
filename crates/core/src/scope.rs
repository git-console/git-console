//! The scope (NEX-320, NEX-321): one filter that every TUI view applies,
//! kept per account. It hides rows; it never changes what ngt syncs.
//!
//! A scope is a list of repos, orgs and people to show and to hide. A word
//! names a repo (`owner/name`, `repo:owner/name`, a GitHub URL) or an org
//! (`acme`, `acme/*`, `org:acme`); `-` before it hides it. A repo shows
//! when any word without `-` names it (or no word does: then all show)
//! and no word with `-` does: a hide always wins (the research's lesson
//! 2, NEX-320). `|` lists choices in one word. Names match whole and in
//! any case, as GitHub's do; a `repo:` value without `/` matches a part
//! (NEX-269). Named scopes come from `[[scopes]]` in the config; the user
//! can also type one. The view's own `/` filter applies on top of it.
//!
//! People and bots (NEX-320, part 3): `@login`, `author:`, `actor:` and
//! `author-kind:` are the `/` filter's fields and match as they do there
//! (a part of the login, smart case; the kind only as GitHub typed the
//! account). Words of one field add up, as repos do; each field written,
//! and the repos, must hold: `acme @lena` is Lena's rows in acme. What is not
//! known (no author, a kind not read) is not hidden by a hide and not
//! shown by a show. A term a view has no field for does not apply there
//! ([`Scope::not_here`]); repos and orgs apply in every view. A people
//! term never decides about a default branch: the red-main badge, its
//! alerts and the branches of `:ci` ask [`Scope::holds`], the repo alone
//! (founder, 2026-11-24).
//!
//! Labels (NEX-320, part 4): `label:` is the `/` filter's field and
//! matches as it does there: a part of the name, smart case, `|` for
//! either. A PR has many labels, so each `label:` word must hold, as in
//! `/`: `label:bug label:api` is both. The rules of the people terms
//! hold: a hide wins and hides no row whose labels may lack it, a show
//! leaves out a row that is not known to have it, a view with no stored
//! labels says that the term does not apply there, and no label decides
//! about a default branch.
//!
//! An explicit ask for a repo outside the scope wins (founder,
//! 2026-11-08): a `/` filter that names a full `repo:owner/name` the
//! scope does not hold shows that repo, and the view says it is outside
//! the scope.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ngt_proto::AuthorKind;
use serde::{Deserialize, Serialize};

use crate::cache::Label;
use crate::filter::{self, Query};

/// How to write a scope: the end of each error, so a wrong word always
/// says what a right one looks like.
const HOW: &str = "type owner/name, an org, @login, label:bug, or - before one to hide it";

/// The most labels one scope names, each `|` choice counted: a view asks
/// each of them of every label of its rows when the scope or `/` changes.
pub const LABELS: usize = 20;

/// What a word names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// Every repo of an owner, whole.
    Org,
    /// One repo when the value is `owner/name`, else repos whose name
    /// holds the value.
    Repo,
    /// `@login`: the view's own person, as in its `/` filter.
    At,
    /// `author:`.
    Author,
    /// `actor:`.
    Actor,
    /// `author-kind:`.
    Account,
    /// `label:`.
    Label,
}

impl Kind {
    /// A person, a kind of account or a label: it decides about a row,
    /// never about its repo.
    fn of_row(self) -> bool {
        !matches!(self, Self::Org | Self::Repo)
    }
}

/// Who a row is about, as the `/` filter's fields name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Person {
    Author,
    Actor,
    /// `author-kind:`, the kind of the view's own person.
    Kind,
}

/// The people fields a view's rows have, and whether their labels are
/// stored (NEX-320): a term on another field does not apply there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct People {
    author: bool,
    actor: bool,
    kind: bool,
    /// What `@login` stands for, as the `/` filter's `Fields::AT`.
    at: Option<Person>,
    label: bool,
}

impl People {
    /// PRs and issues: the list, `:next`, issues, search's PRs and my
    /// PRs on the `:ci` board.
    pub const PRS: Self = Self {
        author: true,
        actor: false,
        kind: true,
        at: Some(Person::Author),
        label: true,
    };
    /// Activity: who acted. Its `/` filter has no `author:`, and an event
    /// has no label.
    pub const EVENTS: Self = Self {
        author: false,
        actor: true,
        kind: true,
        at: Some(Person::Actor),
        label: false,
    };
    /// Landed commits. Their read holds no label: few of their PRs are
    /// stored, and the landed sync reads none.
    pub const LANDED: Self = Self {
        author: true,
        actor: true,
        kind: true,
        at: Some(Person::Author),
        label: false,
    };
    /// Checks of a branch, and the overlap map: no person and no label.
    pub const NONE: Self = Self {
        author: false,
        actor: false,
        kind: false,
        at: None,
        label: false,
    };
    /// Search: PRs and landed commits, by their author. Its PRs by their
    /// labels too; its commits have none, as [`People::LANDED`].
    pub const SEARCH: Self = Self::PRS;

    /// Whom a people term asks for; `None`: no field for it, or no people
    /// term.
    fn of(self, kind: Kind) -> Option<Person> {
        match kind {
            Kind::At => self.at,
            Kind::Author => self.author.then_some(Person::Author),
            Kind::Actor => self.actor.then_some(Person::Actor),
            Kind::Account => self.kind.then_some(Person::Kind),
            Kind::Org | Kind::Repo | Kind::Label => None,
        }
    }

    /// Whether a term about a row applies.
    fn applies(self, kind: Kind) -> bool {
        match kind {
            Kind::Label => self.label,
            kind => self.of(kind).is_some(),
        }
    }
}

/// The labels of a row, as the view or a tally holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Labels<'a> {
    Stored(&'a [Label]),
    Names(&'a [String]),
}

impl<'a> Labels<'a> {
    /// No label is known. Also a list ngt did not read whole matches only
    /// by the labels it holds, so a hide keeps it and a show leaves it
    /// out unless it holds the label.
    pub const NONE: Self = Self::Names(&[]);

    fn names(self) -> impl Iterator<Item = &'a str> {
        let (stored, names): (&'a [Label], &'a [String]) = match self {
            Self::Stored(labels) => (labels, &[]),
            Self::Names(names) => (&[], names),
        };
        (stored.iter().map(|l| l.name.as_str())).chain(names.iter().map(String::as_str))
    }
}

/// Who one row is about, and its labels. `None` and
/// [`AuthorKind::Unknown`] are not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Who<'a> {
    pub author: Option<&'a str>,
    pub actor: Option<&'a str>,
    /// Of the view's own person.
    pub kind: AuthorKind,
    pub labels: Labels<'a>,
}

impl<'a> Who<'a> {
    /// A PR's or an issue's author, with no label known.
    pub fn author(login: Option<&'a str>, kind: AuthorKind) -> Self {
        Self {
            author: login,
            actor: None,
            kind,
            labels: Labels::NONE,
        }
    }

    pub fn of_pr(pr: &'a crate::cache::PrSummary) -> Self {
        Self {
            labels: Labels::Stored(&pr.labels),
            ..Self::author(pr.author_login.as_deref(), pr.author_kind)
        }
    }

    pub fn of_issue(issue: &'a crate::cache::StoredIssue) -> Self {
        let r = &issue.record;
        Self {
            labels: Labels::Stored(&r.labels),
            ..Self::author(r.author_login.as_deref(), r.author_kind)
        }
    }
}

/// How many rows one author has in one repo with the same labels: what a
/// size or a tally counts a scope from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowsOf {
    /// `owner/name`.
    pub repo: String,
    pub author: Option<String>,
    pub kind: AuthorKind,
    /// The names of the labels they hold (host text).
    pub labels: Vec<String>,
    pub n: usize,
}

impl RowsOf {
    /// Rows whose author and labels are not known.
    pub fn of_repo(repo: impl Into<String>, n: usize) -> Self {
        Self {
            repo: repo.into(),
            author: None,
            kind: AuthorKind::Unknown,
            labels: Vec::new(),
            n,
        }
    }

    /// Of a PR list, under `scope` (`None`: no scope).
    pub fn held(&self, scope: Option<&Scope>) -> bool {
        scope.is_none_or(|s| {
            let who = Who {
                labels: Labels::Names(&self.labels),
                ..Who::author(self.author.as_deref(), self.kind)
            };
            s.holds(&self.repo) && s.holds_who(People::PRS, who)
        })
    }
}

/// One choice of a people term.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match<'a> {
    /// Lower-cased unless `case_sensitive`; for [`Person::Kind`], `bot` or
    /// `user`, whole.
    pub text: &'a str,
    pub case_sensitive: bool,
}

/// The people terms of one field in a view: a row passes when a show
/// matches it (or there is none) and no hide does. A value that is not
/// known matches nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group<'a> {
    pub person: Person,
    pub shows: Vec<Match<'a>>,
    pub hides: Vec<Match<'a>>,
}

/// One repo, org, person or label to show or hide.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Term {
    hide: bool,
    kind: Kind,
    /// A repo or an org in lower case: GitHub's names do not care about
    /// case. A login in lower case too, unless it was typed with an
    /// upper-case letter: then case matters, as in the `/` filter. A label
    /// as a login; a `label:` word that shows keeps its choices together
    /// (`bug|api`), since each such word must hold.
    value: String,
}

impl Term {
    fn names(&self, full_name: &str) -> bool {
        match self.kind {
            Kind::Org => full_name
                .split_once('/')
                .is_some_and(|(owner, _)| owner.eq_ignore_ascii_case(&self.value)),
            Kind::Repo if filter::full_repo_name(&self.value) => {
                full_name.eq_ignore_ascii_case(&self.value)
            }
            Kind::Repo => full_name.to_lowercase().contains(&self.value),
            Kind::At | Kind::Author | Kind::Actor | Kind::Account | Kind::Label => false,
        }
    }

    /// How the picker and the help show it: `acme/*`, `cli/cli`, `*api*`,
    /// `@lena`, `author-kind:bot`, `label:bug|api`.
    fn shown(&self) -> String {
        match self.kind {
            Kind::Org => format!("{}/*", self.value),
            Kind::Repo if filter::full_repo_name(&self.value) => self.value.clone(),
            Kind::Repo => format!("*{}*", self.value),
            Kind::At => format!("@{}", self.value),
            Kind::Author => format!("author:{}", self.value),
            Kind::Actor => format!("actor:{}", self.value),
            Kind::Account => format!("author-kind:{}", self.value),
            Kind::Label => filter::quote(&format!("label:{}", self.value)),
        }
    }
}

/// What a login holds: GitHub's letters, digits and `-`, `_` in a managed
/// account, and `[bot]` as REST writes an app's.
fn login_text(value: &str) -> bool {
    value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_[]".contains(c))
}

/// A choice as a term keeps it: in lower case unless case matters.
fn cased(choice: &str) -> String {
    if filter::case_matters(choice) {
        choice.to_owned()
    } else {
        choice.to_lowercase()
    }
}

/// The terms of a `label:` word. A label name is any text. Each choice of
/// a hide is a term; the choices of a show are one term (`Term::value`).
fn labels_of(word: &str, hide: bool, value: &str) -> Result<Vec<Term>, String> {
    let mut choices: Vec<String> = Vec::new();
    for choice in value.split('|').filter(|c| !c.is_empty()).map(cased) {
        if !choices.contains(&choice) {
            choices.push(choice);
        }
    }
    if choices.is_empty() {
        return Err(format!("`{word}` needs a label after it: {HOW}"));
    }
    if !hide {
        choices = vec![choices.join("|")];
    }
    Ok(choices
        .into_iter()
        .map(|value| Term {
            hide,
            kind: Kind::Label,
            value,
        })
        .collect())
}

/// A label term as a row is asked it: read once per scope, as a tab count
/// asks it of thousands of rows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LabelWord {
    hide: bool,
    /// Its choices, and whether case matters in each.
    any: Vec<(String, bool)>,
}

impl LabelWord {
    fn of(t: &Term) -> Self {
        let choices = t.value.split('|');
        Self {
            hide: t.hide,
            any: choices
                .map(|c| (c.to_owned(), filter::case_matters(c)))
                .collect(),
        }
    }
}

/// The terms of a people word: `@a|b`, `author:a`, `author-kind:bot`.
fn people_of(word: &str, hide: bool, kind: Kind, value: &str) -> Result<Vec<Term>, String> {
    let terms = value
        .split('|')
        .filter(|choice| !choice.trim_start_matches('@').is_empty())
        .map(|written| {
            let choice = written.trim_start_matches('@');
            if kind == Kind::Account {
                if !filter::AUTHOR_KIND.contains(&choice) {
                    let known = filter::AUTHOR_KIND.join("|");
                    return Err(format!(
                        "unknown `author-kind:{choice}`; use author-kind:{known}"
                    ));
                }
            } else if choice.eq_ignore_ascii_case("me") {
                // `@me` is the viewer on GitHub; a scope would read it as
                // every login that holds "me".
                let term = Term {
                    hide: false,
                    kind,
                    value: choice.to_owned(),
                };
                let said = term.shown();
                return Err(format!("`{said}` is you: type your login, as `@login`"));
            } else if !login_text(choice) {
                return Err(format!("`{choice}` is no login: {HOW}"));
            }
            Ok(Term {
                hide,
                kind,
                value: cased(choice),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if terms.is_empty() {
        return Err(format!("`{word}` needs a login after it: {HOW}"));
    }
    Ok(terms)
}

/// The terms of one word: `-a/b|c` hides `a/b` and the org `c`.
fn terms_of(word: &str) -> Result<Vec<Term>, String> {
    // `!` hides too, as in fzf, Helix and k9s; it is kept as `-`.
    let (hide, body) = match word.strip_prefix(['-', '!']) {
        Some(body) => (true, body),
        None => (false, word.strip_prefix('+').unwrap_or(word)),
    };
    if body.is_empty() {
        return Err(format!("`{word}` needs a repo or an org after it: {HOW}"));
    }
    if let Some(term) = from_url(body) {
        return Ok(vec![Term { hide, ..term? }]);
    }
    // `@login`; `@owner/name` is a repo, as GitHub's own links are.
    if let Some(logins) = body.strip_prefix('@')
        && !logins.contains('/')
    {
        return people_of(word, hide, Kind::At, body);
    }
    let (field, value) = match body.split_once(':') {
        Some(("repo", v)) => (Some(Kind::Repo), v),
        Some(("org", v)) => (Some(Kind::Org), v),
        Some(("author", v)) => return people_of(word, hide, Kind::Author, v),
        Some(("actor", v)) => return people_of(word, hide, Kind::Actor, v),
        Some(("author-kind", v)) => return people_of(word, hide, Kind::Account, v),
        Some(("label", v)) => return labels_of(word, hide, v),
        Some((name, _))
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '-') =>
        {
            return Err(format!("a scope takes no `{name}:`: {HOW}"));
        }
        _ => (None, body),
    };
    if value.is_empty() {
        return Err(format!("`{word}` needs a name after the `:`: {HOW}"));
    }
    value
        .split('|')
        .filter(|choice| !choice.is_empty())
        .map(|choice| {
            let (kind, value) = match field {
                Some(Kind::Org) => (Kind::Org, choice.trim_start_matches('@').to_owned()),
                Some(kind) => (kind, choice.to_owned()),
                None => bare(choice)?,
            };
            if kind == Kind::Org && value.contains('/') {
                return Err(format!("an org has no `/`: write {} for the repo", value));
            }
            if !value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
            {
                return Err(format!("`{choice}` is no repo or org name: {HOW}"));
            }
            Ok(Term {
                hide,
                kind,
                value: value.to_lowercase(),
            })
        })
        .collect()
}

/// A word with no `repo:` or `org:`: `owner/name` (also `@owner/name`,
/// `owner/name#123`, `owner/name.git`) is a repo; `owner`, `owner/` and
/// `owner/*` an org.
fn bare(choice: &str) -> Result<(Kind, String), String> {
    let name = choice.strip_prefix('@').unwrap_or(choice);
    if choice.starts_with('@') && !name.contains('/') {
        return Err(format!(
            "`{choice}` is a person: write it apart from a repo or an org"
        ));
    }
    let name = name.split('#').next().unwrap_or(name);
    let name = name.strip_suffix(".git").unwrap_or(name);
    if let Some(owner) = name.strip_suffix("/*") {
        return Ok((Kind::Org, owner.to_owned()));
    }
    let name = name.trim_end_matches('/');
    // `owner/name/pull/7`, a link without its host: the repo.
    let mut parts = name.splitn(3, '/');
    Ok(match (parts.next(), parts.next()) {
        (Some(owner), Some(repo)) if !owner.is_empty() => (Kind::Repo, format!("{owner}/{repo}")),
        (Some(_), Some(_)) => (Kind::Repo, name.to_owned()),
        _ => (Kind::Org, name.to_owned()),
    })
}

/// A word as the scope keeps and shows it: a pasted link, `@acme/api`,
/// `acme/api#7` or `acme/api.git` as `acme/api`, so the top line never
/// shows a URL; any other word as written.
fn tidy(word: &str, terms: &[Term]) -> String {
    // A label word: quoted whole, so a name with spaces reads back.
    if let Some(first) = terms.first().filter(|t| t.kind == Kind::Label) {
        let sign = if first.hide { "-" } else { "" };
        let names: Vec<&str> = terms.iter().map(|t| t.value.as_str()).collect();
        return filter::quote(&format!("{sign}label:{}", names.join("|")));
    }
    // A people word, as the terms read it: `!@Lena` as `-@Lena`.
    if let Some(first) = terms.first().filter(|t| t.kind.of_row()) {
        let sign = if first.hide { "-" } else { "" };
        let rest = terms[1..].iter().map(|t| format!("|{}", t.value));
        return format!("{sign}{}{}", first.shown(), rest.collect::<String>());
    }
    let body = word.trim_start_matches(['-', '!', '+']);
    let path = !body.contains(':') && body.matches('/').count() > 1;
    let pasted = word.starts_with('!')
        || word.contains("://")
        || body.starts_with('@')
        || word.contains('#')
        || word.ends_with(".git")
        || (word.ends_with('/') && !word.ends_with("*/"))
        || path;
    if !pasted {
        return filter::quote(word);
    }
    let sign = if word.starts_with(['-', '!']) {
        "-"
    } else {
        ""
    };
    let names: Vec<&str> = terms.iter().map(|t| t.value.as_str()).collect();
    format!("{sign}{}", names.join("|"))
}

/// A pasted link (`https://github.com/acme/api/pull/7`): its repo, or its
/// org when it has no repo. `None` when the word is no link.
fn from_url(word: &str) -> Option<Result<Term, String>> {
    // A host is a first part with a dot: an owner never has one.
    let rest = word
        .strip_prefix("https://")
        .or_else(|| word.strip_prefix("http://"))
        .or_else(|| {
            let (host, path) = word.split_once('/')?;
            (host.contains('.') && !path.is_empty() && !word.contains(':')).then_some(word)
        })?;
    let mut parts = rest.split('/').skip(1).filter(|p| !p.is_empty());
    let term = match (parts.next(), parts.next()) {
        (Some(owner), Some(name)) => Ok(Term {
            hide: false,
            kind: Kind::Repo,
            value: format!("{owner}/{}", name.strip_suffix(".git").unwrap_or(name)).to_lowercase(),
        }),
        (Some(owner), None) => Ok(Term {
            hide: false,
            kind: Kind::Org,
            value: owner.to_lowercase(),
        }),
        _ => Err(format!("`{word}` names no repo or org: {HOW}")),
    };
    Some(term)
}

/// A parsed scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// The name in the config; `None` for a typed scope.
    name: Option<String>,
    /// The filter as written, its spaces made single.
    filter: String,
    /// In the order written, each once.
    terms: Vec<Term>,
    /// The label terms of `terms`.
    labels: Vec<LabelWord>,
}

impl Scope {
    /// A scope from its filter. The error is one short line that says
    /// how to write it.
    pub fn parse(name: Option<String>, filter: &str) -> Result<Self, String> {
        let words = filter::words(filter);
        if words.is_empty() {
            return Err(format!(
                "a scope needs a repo, an org, a person or a label: {HOW}"
            ));
        }
        let mut terms: Vec<Term> = Vec::new();
        let mut written = Vec::new();
        for word in &words {
            let of = terms_of(word)?;
            written.push(tidy(word, &of));
            for term in of {
                if !terms.contains(&term) {
                    terms.push(term);
                }
            }
        }
        let labels = (terms.iter()).filter(|t| t.kind == Kind::Label);
        let labels: Vec<LabelWord> = labels.map(LabelWord::of).collect();
        let n: usize = labels.iter().map(|w| w.any.len()).sum();
        if n > LABELS {
            return Err(format!(
                "a scope takes at most {LABELS} labels, and this one names {n}"
            ));
        }
        Ok(Self {
            name,
            filter: written.join(" "),
            terms,
            labels,
        })
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// What the TUI calls it: the name, else the filter.
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.filter)
    }

    /// Whether the repo `owner/name` is in the scope: a word names it
    /// (or no word without `-` names a repo or an org), and no hide does.
    /// The people and label terms do not ask here: a default branch, its
    /// badge and its alerts follow this alone.
    pub fn holds(&self, full_name: &str) -> bool {
        let mut shows = None;
        for t in &self.terms {
            if t.kind.of_row() {
                continue;
            }
            if t.hide {
                if t.names(full_name) {
                    return false;
                }
            } else {
                shows = Some(shows.unwrap_or(false) || t.names(full_name));
            }
        }
        shows.unwrap_or(true)
    }

    /// Whether it names a label.
    pub fn has_labels(&self) -> bool {
        !self.labels.is_empty()
    }

    /// Whether the label terms keep a row with these labels: each word
    /// that shows has a choice some label holds, and no hide has one. What
    /// the row does not hold can be not known: a hide keeps it, a show
    /// does not claim it.
    pub fn holds_labels(&self, labels: Labels<'_>) -> bool {
        if self.labels.is_empty() {
            return true;
        }
        // One text to look in, not one per label. No choice holds a `|`,
        // so none matches over two names.
        let mut lower = String::new();
        for name in labels.names() {
            lower.push_str(&filter::lower(name));
            lower.push('|');
        }
        let mut written: Option<String> = None;
        self.labels.iter().all(|w| {
            let hit = w.any.iter().any(|(text, case_sensitive)| {
                if *case_sensitive {
                    written
                        .get_or_insert_with(|| labels.names().collect::<Vec<_>>().join("|"))
                        .contains(text)
                } else {
                    lower.contains(text)
                }
            });
            hit != w.hide
        })
    }

    /// Whether the people and label terms that apply in a view keep a row.
    /// The rule of [`Scope::people`], with no list of its groups: a tab
    /// count asks it for thousands of rows.
    pub fn holds_who(&self, people: People, who: Who<'_>) -> bool {
        (!people.label || self.holds_labels(who.labels)) && self.holds_people(people, who)
    }

    /// [`Scope::holds_who`], the people terms alone.
    fn holds_people(&self, people: People, who: Who<'_>) -> bool {
        [Kind::At, Kind::Author, Kind::Actor, Kind::Account]
            .into_iter()
            .all(|kind| {
                let Some(person) = people.of(kind) else {
                    return true;
                };
                let mut terms = self.terms.iter().filter(|t| t.kind == kind).peekable();
                if terms.peek().is_none() {
                    return true;
                }
                let text = match person {
                    Person::Author => who.author,
                    Person::Actor => who.actor,
                    Person::Kind if who.kind == AuthorKind::Unknown => None,
                    Person::Kind => Some(who.kind.as_str()),
                };
                let lower = text.map(str::to_lowercase);
                let hit = |t: &Term| match (text, &lower) {
                    (Some(text), _) if person == Person::Kind => text == t.value,
                    (Some(text), _) if filter::case_matters(&t.value) => text.contains(&t.value),
                    (_, Some(lower)) => lower.contains(&t.value),
                    _ => false,
                };
                let mut shows = None;
                for t in terms {
                    let hit = hit(t);
                    if t.hide && hit {
                        return false;
                    }
                    if !t.hide {
                        shows = Some(shows.unwrap_or(false) || hit);
                    }
                }
                shows.unwrap_or(true)
            })
    }

    /// Whether a PR is in the scope: its repo, its author and its labels.
    pub fn holds_pr(&self, pr: &crate::cache::PrSummary) -> bool {
        self.holds(&pr.pr_ref.full_name) && self.holds_who(People::PRS, Who::of_pr(pr))
    }

    /// Whether a label term alone keeps a PR out: its repo and its author
    /// are in the scope. Those never change on a PR and labels do, so it
    /// can come in under the same scope.
    pub fn only_labels_hide(&self, pr: &crate::cache::PrSummary) -> bool {
        let who = Who::of_pr(pr);
        self.holds(&pr.pr_ref.full_name)
            && self.holds_people(People::PRS, who)
            && !self.holds_labels(who.labels)
    }

    /// Whether an issue is in the scope: its repo, its author and its
    /// labels.
    pub fn holds_issue(&self, issue: &crate::cache::StoredIssue) -> bool {
        self.holds(&issue.record.repo.full_name)
            && self.holds_who(People::PRS, Who::of_issue(issue))
    }

    /// The people terms that apply in a view, by the field as written:
    /// every group must pass. Empty: no people term decides there.
    pub fn people(&self, people: People) -> Vec<Group<'_>> {
        let mut out: Vec<(Kind, Group<'_>)> = Vec::new();
        for t in &self.terms {
            let Some(person) = people.of(t.kind) else {
                continue;
            };
            let at = out.iter().position(|(kind, _)| *kind == t.kind);
            let at = at.unwrap_or_else(|| {
                let group = Group {
                    person,
                    shows: Vec::new(),
                    hides: Vec::new(),
                };
                out.push((t.kind, group));
                out.len() - 1
            });
            let m = Match {
                text: &t.value,
                case_sensitive: filter::case_matters(&t.value),
            };
            let side = if t.hide {
                &mut out[at].1.hides
            } else {
                &mut out[at].1.shows
            };
            side.push(m);
        }
        out.into_iter().map(|(_, group)| group).collect()
    }

    /// The people and label terms that do not apply in a view, as they are
    /// written (`-author-kind:bot`): the view says so, and they hide
    /// nothing there.
    pub fn not_here(&self, people: People) -> Vec<String> {
        self.terms
            .iter()
            .filter(|t| t.kind.of_row() && !people.applies(t.kind))
            .map(|t| format!("{}{}", if t.hide { "-" } else { "" }, t.shown()))
            .collect()
    }

    /// What it shows and hides, in words a person reads at a glance:
    /// `only acme/*, cli/cli · hide acme/dotfiles`; `all · hide noisy/*`.
    /// What shows adds up in one part, and each part must hold: `only
    /// acme/* · only @lena`. Each `label:` word is a part of its own.
    pub fn describe(&self) -> String {
        let list = |terms: &mut dyn Iterator<Item = &Term>| {
            terms.map(Term::shown).collect::<Vec<_>>().join(", ")
        };
        let field = |k: Kind| if k.of_row() { Some(k) } else { None };
        let mut fields: Vec<Option<Kind>> = Vec::new();
        let labels = |t: &&Term| !t.hide && t.kind == Kind::Label;
        for t in (self.terms.iter()).filter(|t| !t.hide && !labels(t)) {
            if !fields.contains(&field(t.kind)) {
                fields.push(field(t.kind));
            }
        }
        fields.sort();
        let mut parts: Vec<String> = fields
            .iter()
            .map(|f| {
                let mut of = (self.terms.iter()).filter(|t| !t.hide && field(t.kind) == *f);
                format!("only {}", list(&mut of))
            })
            .collect();
        let labels = self.terms.iter().filter(labels);
        parts.extend(labels.map(|t| format!("only {}", t.shown())));
        if parts.is_empty() {
            parts.push("all".to_owned());
        }
        let hide = list(&mut self.terms.iter().filter(|t| t.hide));
        if !hide.is_empty() {
            parts.push(format!("hide {hide}"));
        }
        parts.join(" · ")
    }

    /// The words that name no repo in `known`, as [`Scope::describe`]
    /// shows them: most likely a typo. None while nothing is known. A
    /// person or a label is never one: the cache does not know them all.
    pub fn unknown(&self, known: &[String]) -> Vec<String> {
        if known.is_empty() {
            return Vec::new();
        }
        self.terms
            .iter()
            .filter(|t| !t.kind.of_row())
            .filter(|t| !known.iter().any(|r| t.names(r)))
            .map(Term::shown)
            .collect()
    }

    /// The same scope with `full_name` hidden too, and no name: `S`'s
    /// "hide" row.
    pub fn hiding(&self, full_name: &str) -> Self {
        let mut out = Self::parse(None, &format!("{} -{full_name}", self.filter))
            .unwrap_or_else(|_| self.clone());
        out.name = None;
        out
    }

    /// Whether a view's `/` filter asks by full name for a repo this
    /// scope does not hold. The view then shows what was asked for.
    pub fn asked_outside<R: filter::Fields + ?Sized>(&self, filter: &Query<R>) -> bool {
        self.asks_outside(filter.full_repos())
    }

    /// Whether any of `repos`, full names asked for explicitly, is one
    /// this scope does not hold: then the scope does not apply.
    pub fn asks_outside<'a>(&self, mut repos: impl Iterator<Item = &'a str>) -> bool {
        repos.any(|repo| !self.holds(repo))
    }

    /// Whether it holds the same repos as `other`, however each is
    /// written.
    pub fn same_as(&self, other: &Self) -> bool {
        let sorted = |s: &Self| {
            let mut terms = s.terms.clone();
            // `label:a|b` is `label:b|a`.
            for t in terms.iter_mut().filter(|t| t.kind == Kind::Label) {
                let mut choices: Vec<&str> = t.value.split('|').collect();
                choices.sort_unstable();
                t.value = choices.join("|");
            }
            terms.sort();
            terms
        };
        sorted(self) == sorted(other)
    }

    /// What the user chose, to save in the prefs.
    pub fn saved(&self) -> Saved {
        match &self.name {
            Some(name) => Saved::Named(name.clone()),
            None => Saved::Typed(self.filter.clone()),
        }
    }
}

/// The rows a [`Tally`] counts together: repo, author, kind, labels.
type TallyKey = (String, Option<String>, &'static str, Vec<String>);

/// How many rows a view shows per repo, author and labels before the
/// scope, so the picker can count any scope at once, as the user types it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    /// Rows under the view's `/` filter.
    rows: BTreeMap<TallyKey, usize>,
    /// Rows that show only when the scope leaves out one of the rows that
    /// say the same work: each with the keys of those rows (NEX-458).
    said: Vec<(TallyKey, Vec<TallyKey>)>,
    /// The full repos the `/` filter asks for: a scope that leaves one
    /// out does not apply ([`Scope::asked_outside`]).
    asked: Vec<String>,
}

impl Tally {
    pub fn new(asked: impl IntoIterator<Item = String>) -> Self {
        Self {
            rows: BTreeMap::new(),
            said: Vec::new(),
            asked: asked.into_iter().collect(),
        }
    }

    fn key(full_name: &str, who: Who<'_>) -> TallyKey {
        (
            full_name.to_owned(),
            who.author.map(str::to_owned),
            who.kind.as_str(),
            who.labels.names().map(str::to_owned).collect(),
        )
    }

    /// One row of `full_name`.
    pub fn add(&mut self, full_name: &str, who: Who<'_>) {
        *self.rows.entry(Self::key(full_name, who)).or_default() += 1;
    }

    /// A row whose work the rows `by` say: it counts only where the scope
    /// holds it and leaves one of them out.
    pub fn add_said<'a>(
        &mut self,
        (full_name, who): (&str, Who<'_>),
        by: impl IntoIterator<Item = (&'a str, Who<'a>)>,
    ) {
        let by = by.into_iter().map(|(r, w)| Self::key(r, w)).collect();
        self.said.push((Self::key(full_name, who), by));
    }

    /// The repos it counted rows of, by name.
    pub fn repos(&self) -> impl Iterator<Item = &str> {
        let said = self.said.iter().map(|((repo, ..), _)| repo.as_str());
        let repos: BTreeSet<&str> = (self.rows.keys().map(|(repo, ..)| repo.as_str()))
            .chain(said)
            .collect();
        repos.into_iter()
    }

    /// The rows the view shows with `scope` (`None`: no scope), and the
    /// rows the scope leaves out.
    pub fn counts(&self, scope: Option<&Scope>) -> (usize, usize) {
        let scope = scope.filter(|s| self.asked.iter().all(|r| s.holds(r)));
        let holds = |(repo, author, kind, labels): &TallyKey| {
            let kind = AuthorKind::parse(kind).unwrap_or(AuthorKind::Unknown);
            let who = Who {
                labels: Labels::Names(labels),
                ..Who::author(author.as_deref(), kind)
            };
            scope.is_none_or(|s| s.holds(repo) && s.holds_who(People::PRS, who))
        };
        let (held, out) = self.rows.iter().fold((0, 0), |(held, out), (key, n)| {
            if holds(key) {
                (held + n, out)
            } else {
                (held, out + n)
            }
        });
        let said = (self.said.iter()).filter(|(key, by)| holds(key) && !by.iter().all(holds));
        (held + said.count(), out)
    }
}

/// A repo or org to put in place of the word being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The whole word, with its `-`, `repo:` or `org:` and the choices
    /// before its last `|`.
    pub word: String,
    /// What it names, shown beside it: `repo`, `org · 12 repos`, with
    /// `hide` before it after a `-`.
    pub what: String,
}

/// Repos and orgs in `known` for the word being typed (NEX-321): an org
/// before its repos at the same rank; ranked whole, start (of the full or
/// the short name), then part. A word with `/` names only repos. A bare
/// org goes in as `owner/*`, so it reads as "all of it".
///
/// `logins` complete `@`, `author:` and `actor:`, and `labels` complete
/// `label:`, each in its own order at the same rank.
pub fn suggest(
    word: &str,
    known: &[String],
    logins: &[String],
    labels: &[String],
) -> Vec<Suggestion> {
    let (sign, body) = match word.strip_prefix(['-', '!']) {
        Some(body) => ("-", body),
        None => ("", word),
    };
    if let Some(people) = suggest_people(sign, body, logins) {
        return people;
    }
    if let Some(value) = body.strip_prefix("label:") {
        return suggest_labels(sign, value, labels);
    }
    let (field, rest) = match body.split_once(':') {
        Some(("repo", v)) => (Some(Kind::Repo), v),
        Some(("org", v)) => (Some(Kind::Org), v),
        Some(_) => return Vec::new(),
        None => (None, body),
    };
    let (before, typed) = rest.rsplit_once('|').map_or(("", rest), |(b, t)| (b, t));
    let head = format!(
        "{sign}{}{before}{}",
        match field {
            Some(Kind::Repo) => "repo:",
            Some(Kind::Org) => "org:",
            _ => "",
        },
        if before.is_empty() { "" } else { "|" }
    );
    let needle = typed.trim_start_matches('@').to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let hide = if sign.is_empty() { "" } else { "hide " };
    let rank = |text: &str| {
        let text = text.to_lowercase();
        if text == needle {
            Some(0)
        } else if text.starts_with(&needle) {
            Some(1)
        } else if text.contains(&needle) {
            Some(2)
        } else {
            None
        }
    };
    let mut out: Vec<(u8, Kind, Suggestion)> = Vec::new();
    if field != Some(Kind::Repo) && !needle.contains('/') {
        let mut owners: Vec<(&str, usize)> = Vec::new();
        for owner in known
            .iter()
            .filter_map(|r| r.split_once('/').map(|(o, _)| o))
        {
            match owners
                .iter_mut()
                .find(|(o, _)| o.eq_ignore_ascii_case(owner))
            {
                Some((_, n)) => *n += 1,
                None => owners.push((owner, 1)),
            }
        }
        out.extend(owners.into_iter().filter_map(|(owner, n)| {
            let tier = rank(owner)?;
            let word = if field.is_some() {
                owner.to_owned()
            } else {
                format!("{owner}/*")
            };
            let repos = if n == 1 {
                "1 repo".to_owned()
            } else {
                format!("{n} repos")
            };
            Some((
                tier,
                Kind::Org,
                Suggestion {
                    word: format!("{head}{word}"),
                    what: format!("{hide}org · {repos}"),
                },
            ))
        }));
    }
    if field != Some(Kind::Org) {
        out.extend(known.iter().filter_map(|repo| {
            let short = repo.split_once('/').map_or(repo.as_str(), |(_, n)| n);
            let tier = match (rank(repo), rank(short)) {
                (Some(0), _) => 0,
                (a, b) => a.into_iter().chain(b).min()?.max(1),
            };
            Some((
                tier,
                Kind::Repo,
                Suggestion {
                    word: format!("{head}{repo}"),
                    what: format!("{hide}repo"),
                },
            ))
        }));
    }
    // Nothing holds the word: a typo, most likely. Offer the names one
    // or two edits from it (two from five letters on), the nearest first.
    if out.is_empty() && needle.chars().count() >= 3 {
        let most = if needle.chars().count() >= 5 { 2 } else { 1 };
        let near = |text: &str| Some(edits(&text.to_lowercase(), &needle)).filter(|d| *d <= most);
        if field != Some(Kind::Repo) && !needle.contains('/') {
            let mut seen: Vec<&str> = Vec::new();
            for owner in known
                .iter()
                .filter_map(|r| r.split_once('/').map(|(o, _)| o))
            {
                if seen.iter().any(|o| o.eq_ignore_ascii_case(owner)) {
                    continue;
                }
                seen.push(owner);
                if let Some(d) = near(owner) {
                    let word = if field.is_some() {
                        owner.to_owned()
                    } else {
                        format!("{owner}/*")
                    };
                    out.push((
                        3 + d,
                        Kind::Org,
                        Suggestion {
                            word: format!("{head}{word}"),
                            what: format!("{hide}org · did you mean it?"),
                        },
                    ));
                }
            }
        }
        if field != Some(Kind::Org) {
            out.extend(known.iter().filter_map(|repo| {
                let short = repo.split_once('/').map_or(repo.as_str(), |(_, n)| n);
                let d = if needle.contains('/') {
                    near(repo)
                } else {
                    near(short)
                }?;
                Some((
                    3 + d,
                    Kind::Repo,
                    Suggestion {
                        word: format!("{head}{repo}"),
                        what: format!("{hide}repo · did you mean it?"),
                    },
                ))
            }));
        }
    }
    // Stable: each kind stays in the order of `known`.
    out.sort_by_key(|(tier, kind, _)| (*tier, *kind));
    out.into_iter().map(|(_, _, s)| s).collect()
}

/// The labels for what is typed after `label:`, as the `/` filter offers
/// them: the case kept, and quoted when a name has a space.
fn suggest_labels(sign: &str, value: &str, labels: &[String]) -> Vec<Suggestion> {
    let value = value.replace('"', "");
    let (before, typed) = value.rsplit_once('|').unwrap_or(("", value.as_str()));
    let bar = if before.is_empty() { "" } else { "|" };
    let hide = if sign.is_empty() { "" } else { "hide " };
    let needle = typed.to_lowercase();
    let mut out: Vec<(u8, &String)> = labels
        .iter()
        // A name the grammar writes as one value, and shows as it is.
        .filter(|l| filter::writable(l) && crate::text::clean(l) == **l)
        .filter_map(|l| {
            let lower = filter::lower(l);
            let tier = if *lower == needle {
                0
            } else if lower.starts_with(&needle) {
                1
            } else if lower.contains(&needle) {
                2
            } else {
                return None;
            };
            Some((tier, l))
        })
        .collect();
    out.sort_by_key(|(tier, _)| *tier);
    out.into_iter()
        .map(|(_, l)| Suggestion {
            word: filter::quote(&format!("{sign}label:{before}{bar}{l}")),
            what: format!("{hide}label"),
        })
        .collect()
}

/// The people for a word that asks for one; `None` for any other word.
fn suggest_people(sign: &str, body: &str, logins: &[String]) -> Option<Vec<Suggestion>> {
    let (field, rest) = match body.split_once(':') {
        Some((field @ ("author" | "actor" | "author-kind"), rest)) => (format!("{field}:"), rest),
        Some(_) => return None,
        None => match body.strip_prefix('@') {
            Some(rest) if !rest.contains('/') => ("@".to_owned(), rest),
            _ => return None,
        },
    };
    let (before, typed) = rest.rsplit_once('|').map_or(("", rest), |(b, t)| (b, t));
    let bar = if before.is_empty() { "" } else { "|" };
    let hide = if sign.is_empty() { "" } else { "hide " };
    let mut needle = typed.trim_start_matches('@').to_lowercase();
    // REST's suffix, whole or half typed: the names below have none.
    if let Some(at) = needle.rfind('[')
        && "[bot]".starts_with(&needle[at..])
    {
        needle.truncate(at);
    }
    let made = |value: &str, what: &str| Suggestion {
        word: format!("{sign}{field}{before}{bar}{value}"),
        what: format!("{hide}{what}"),
    };
    if field == "author-kind:" {
        let kinds = filter::AUTHOR_KIND.iter();
        return Some(
            kinds
                .filter(|k| k.starts_with(&needle))
                .map(|k| made(k, "kind of account"))
                .collect(),
        );
    }
    if needle.is_empty() {
        return Some(Vec::new());
    }
    // In lower case: case matters in a login with an upper-case letter,
    // and GitHub's logins do not care. Without REST's `[bot]`: GraphQL
    // gives the same app with no suffix, and the part matches both.
    let mut names: Vec<String> = Vec::new();
    for l in logins.iter().filter(|l| login_text(l)) {
        let low = l.to_lowercase();
        let name = low.strip_suffix("[bot]").unwrap_or(&low);
        if !name.is_empty() && !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    let mut out: Vec<(u8, &String)> = names
        .iter()
        .filter_map(|name| {
            let tier = if *name == needle {
                0
            } else if name.starts_with(&needle) {
                1
            } else if name.contains(&needle) {
                2
            } else {
                return None;
            };
            Some((tier, name))
        })
        .collect();
    out.sort_by_key(|(tier, _)| *tier);
    Some(
        out.into_iter()
            .map(|(_, name)| {
                // A login is a part: `@lena` is `lena-s` too.
                let n = names.iter().filter(|m| m.contains(name.as_str())).count();
                match n {
                    1 => made(name, "person"),
                    n => made(name, &format!("{n} people")),
                }
            })
            .collect(),
    )
}

/// Whether `name` can name a scope: one word that `:scope` cannot read as
/// a filter or as `off`.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        Err("a scope needs a name".into())
    } else if name
        .chars()
        .any(|c| c.is_whitespace() || c == ':' || c == '"')
    {
        Err(format!(
            "scope name `{name}` must be one word without `:` or `\"`"
        ))
    } else if name == OFF {
        Err(format!("`{OFF}` turns the scope off; it cannot name one"))
    } else {
        Ok(())
    }
}

/// Typed scopes the prefs keep at most (`Prefs::recent_scopes`).
pub const RECENT: usize = 5;

/// Put a typed scope first in `recent`, once, and keep [`RECENT`].
pub fn remember(recent: &mut Vec<String>, filter: &str) {
    recent.retain(|f| f != filter);
    recent.insert(0, filter.to_owned());
    recent.truncate(RECENT);
}

/// The word that turns the scope off (`:scope off`).
pub const OFF: &str = "off";

/// The scope the user chose, as the prefs keep it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Saved {
    /// A `[[scopes]]` entry, by name: its filter is read from the config.
    Named(String),
    /// A scope the user typed.
    Typed(String),
}

/// The scope in use now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Active {
    /// No scope: every view shows all it reads.
    #[default]
    Off,
    On(Arc<Scope>),
    /// The saved scope cannot apply: its name is no longer in the config,
    /// or its filter no longer parses. Views show all they read and say
    /// so; this is never read as "no scope" in silence.
    Broken {
        label: String,
        why: String,
    },
}

impl Active {
    /// The saved choice, with the config's named scopes.
    pub fn of(saved: Option<&Saved>, named: &[Scope]) -> Self {
        match saved {
            None => Self::Off,
            Some(Saved::Named(name)) => named.iter().find(|s| s.name() == Some(name)).map_or_else(
                || Self::Broken {
                    label: name.clone(),
                    why: "not in the config".into(),
                },
                |s| Self::On(Arc::new(s.clone())),
            ),
            Some(Saved::Typed(filter)) => match Scope::parse(None, filter) {
                Ok(scope) => Self::On(Arc::new(scope)),
                Err(why) => Self::Broken {
                    label: filter.clone(),
                    why,
                },
            },
        }
    }

    pub fn scope(&self) -> Option<&Scope> {
        match self {
            Self::On(scope) => Some(scope),
            Self::Off | Self::Broken { .. } => None,
        }
    }

    /// The scope in use, to keep beyond a borrow.
    pub fn shared(&self) -> Option<Arc<Scope>> {
        match self {
            Self::On(scope) => Some(Arc::clone(scope)),
            Self::Off | Self::Broken { .. } => None,
        }
    }

    /// Whether the repo shows: always, unless a scope is on and leaves
    /// it out.
    pub fn holds(&self, full_name: &str) -> bool {
        self.scope().is_none_or(|s| s.holds(full_name))
    }

    /// The scope a view applies under its `/` filter: none while the
    /// filter asks for a repo outside it.
    pub fn under<R: filter::Fields + ?Sized>(&self, filter: &Query<R>) -> Option<&Scope> {
        self.scope().filter(|s| !s.asked_outside(filter))
    }
}

/// What `:scope <word>` or the picker's typed line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Off,
    On(Scope),
}

/// How many single-letter edits (insert, delete, change) turn `a` into
/// `b`: a typo's distance.
fn edits(a: &str, b: &str) -> u8 {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let here = row[j + 1];
            row[j + 1] = if ca == *cb {
                prev
            } else {
                1 + prev.min(row[j]).min(here)
            };
            prev = here;
        }
    }
    u8::try_from(row[b.len()]).unwrap_or(u8::MAX)
}

/// The word for no scope in the picker; `:scope none` reads as `off`
/// unless a scope has that name.
pub const NONE: &str = "none";

/// Read `:scope`'s argument: `off`, a configured name, or a filter.
/// `known` are the repos the cache knows: one word that is neither a name
/// nor an org in them is a typo of a name, not an empty org.
pub fn choose(text: &str, named: &[Scope], known: &[String]) -> Result<Choice, String> {
    let text = text.trim();
    if text == OFF {
        return Ok(Choice::Off);
    }
    if let Some(scope) = named.iter().find(|s| s.name() == Some(text)) {
        return Ok(Choice::On(scope.clone()));
    }
    if text == NONE {
        return Ok(Choice::Off);
    }
    let scope = Scope::parse(None, text)?;
    // The words of a named scope, however written: that scope, by name.
    if let Some(named) = named.iter().find(|n| n.same_as(&scope)) {
        return Ok(Choice::On(named.clone()));
    }
    let one_word = !text.contains(|c: char| c.is_whitespace() || c == ':' || c == '/' || c == '|')
        && !text.starts_with(['-', '+', '@']);
    if one_word && !scope.unknown(known).is_empty() {
        let names: Vec<&str> = named.iter().filter_map(Scope::name).collect();
        return Err(if names.is_empty() {
            format!("no scope or org `{text}` in your repos: {HOW}")
        } else {
            format!("no scope or org `{text}`; scopes: {}", names.join(", "))
        });
    }
    Ok(Choice::On(scope))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(filter: &str) -> Scope {
        Scope::parse(None, filter).unwrap()
    }

    fn known() -> Vec<String> {
        [
            "acme/api",
            "acme/api-gateway",
            "acme/dotfiles",
            "awlab-io/app",
            "cli/cli",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn a_scope_includes_and_excludes_repos_and_orgs() {
        let work = scope("org:org -repo:org/dotfiles");
        assert!(work.holds("org/api"));
        assert!(!work.holds("org/dotfiles"));
        assert!(!work.holds("other/api"));
        // A full name is exact (NEX-269): it does not hide its longer twin.
        assert!(work.holds("org/dotfiles-shared"));
        let oss = scope("repo:cli/cli|rust-lang/rust");
        assert!(oss.holds("cli/cli") && oss.holds("rust-lang/rust"));
        assert!(!oss.holds("cli/cli-extra"));
        // A `repo:` part matches a part.
        assert!(scope("repo:api").holds("org/api-gateway"));
        assert!(scope("-org:noisy").holds("org/api"));
    }

    /// The words a person types: a path, an org, a link, a PR, `@`.
    #[test]
    fn a_path_an_org_or_a_link_names_what_it_says() {
        let app = scope("awlab-io/app");
        assert!(app.holds("awlab-io/app") && !app.holds("awlab-io/app-legacy"));
        assert_eq!(app.describe(), "only awlab-io/app");
        for org in [
            "awlab-io",
            "awlab-io/*",
            "awlab-io/",
            "org:awlab-io",
            "org:@awlab-io",
        ] {
            let s = scope(org);
            assert!(s.holds("awlab-io/web") && !s.holds("other/web"), "{org}");
            assert_eq!(s.describe(), "only awlab-io/*", "{org}");
        }
        for repo in [
            "https://github.com/awlab-io/app/pull/12",
            "https://github.com/awlab-io/app.git",
            "awlab-io/app#12",
            "@awlab-io/app",
            "repo:awlab-io/app",
        ] {
            assert!(scope(repo).same_as(&app), "{repo}");
        }
        assert!(scope("https://github.com/awlab-io").same_as(&scope("awlab-io")));
        // A pasted word is kept as a person writes it: no URL on top.
        assert_eq!(
            scope("https://github.com/Awlab-io/app/pull/12 -@acme/api.git").filter(),
            "awlab-io/app -acme/api"
        );
        // `!` hides, as in fzf; a link without its scheme, a path with
        // more after the repo and a trailing `/` name the repo.
        assert!(scope("!acme/api").same_as(&scope("-acme/api")));
        for repo in [
            "github.com/awlab-io/app/pull/12",
            "awlab-io/app/pull/12",
            "awlab-io/app/",
        ] {
            assert!(scope(repo).same_as(&app), "{repo}");
        }
        assert_eq!(
            scope("!acme github.com/awlab-io/app/").filter(),
            "-acme awlab-io/app"
        );
        // GitHub's names do not care about case.
        assert!(scope("Awlab-IO/App").holds("awlab-io/app"));
        assert!(scope("awlab-io/app").holds("Awlab-io/App"));
    }

    /// Shows join with OR, hides win (NEX-320's lesson 2): two repos show
    /// both, never neither.
    #[test]
    fn shows_add_up_and_a_hide_wins() {
        let two = scope("awlab-io/app cli/cli");
        assert!(two.holds("awlab-io/app") && two.holds("cli/cli"));
        assert!(!two.holds("acme/api"));
        let work = scope("acme -acme/dotfiles awlab-io");
        assert!(work.holds("acme/api") && work.holds("awlab-io/app"));
        assert!(!work.holds("acme/dotfiles"));
        assert_eq!(
            work.describe(),
            "only acme/*, awlab-io/* · hide acme/dotfiles"
        );
        // Only hides: all else shows.
        let quiet = scope("-noisy -acme/dotfiles");
        assert!(quiet.holds("acme/api") && !quiet.holds("noisy/x"));
        assert_eq!(quiet.describe(), "all · hide noisy/*, acme/dotfiles");
        // A hide wins over the same repo shown.
        assert!(!scope("acme/api -acme/api").holds("acme/api"));
        assert_eq!(scope("repo:api").describe(), "only *api*");
    }

    #[test]
    fn a_wrong_word_says_how_to_write_one() {
        for bad in [
            "",
            "  ",
            "-",
            "repo:",
            "author:",
            "@",
            "-@|",
            "@lena!",
            "author:a/b",
            "actor:[x y]",
            "label:",
            "-label:|",
            "is:open",
            "a b/c!",
        ] {
            let err = Scope::parse(None, bad).unwrap_err();
            assert!(err.contains("owner/name"), "{bad:?}: {err}");
        }
        let err = |line: &str| Scope::parse(None, line).unwrap_err();
        assert_eq!(
            err("org:org is:open"),
            "a scope takes no `is:`: type owner/name, an org, @login, label:bug, or - before \
             one to hide it"
        );
        assert_eq!(
            err("author-kind:app"),
            "unknown `author-kind:app`; use author-kind:bot|user"
        );
        for (me, said) in [
            ("@me", "@me"),
            ("author:me", "author:me"),
            ("-actor:@Me", "actor:Me"),
            ("author:lena|me", "author:me"),
        ] {
            assert_eq!(
                err(&format!("org:org {me}")),
                format!("`{said}` is you: type your login, as `@login`")
            );
        }
        assert!(
            Scope::parse(None, "author:mena").is_ok(),
            "a part of a name"
        );
        // One word names repos or people, never both.
        for mixed in ["acme|@lena", "@acme/api|@lena", "repo:api|@lena"] {
            assert!(Scope::parse(None, mixed).is_err(), "{mixed}");
        }
        assert!(Scope::parse(None, "org:a/b").unwrap_err().contains("a/b"));
    }

    fn pr_by<'a>(login: Option<&'a str>, kind: AuthorKind) -> Who<'a> {
        Who::author(login, kind)
    }

    /// NEX-320: people words are the `/` filter's, in a scope: a part of
    /// the login, smart case, `|` is OR, `-` hides. They never decide
    /// about a repo.
    #[test]
    fn people_words_match_as_the_filter_does() {
        use AuthorKind::{Bot, Unknown, User};
        let holds = |line: &str, login: &str, kind| {
            scope(line).holds_who(People::PRS, pr_by(Some(login), kind))
        };
        assert!(holds("@lena", "Lena-S", User) && !holds("@lena", "sam", User));
        assert!(!holds("-@lena", "lena-s", User) && holds("-@lena", "sam", User));
        assert!(!holds("@Lena", "lena-s", User), "smart case");
        assert!(holds("@Lena", "Lena-S", User));
        assert!(holds("author:lena|sam", "sam", User));
        // Words of one field add up; a hide always wins.
        assert!(holds("@lena @sam", "sam", User));
        assert!(!holds("@sam -@sam", "sam", User));
        assert!(!holds("@dependa -author-kind:bot", "dependabot", Bot));
        // Each field must hold.
        assert!(!holds("@lena author-kind:bot", "lena", User));
        assert!(!holds("@lena author:sam", "lena", User));
        // The kind is what GitHub said, never the login's shape.
        assert!(holds("author-kind:user", "renovate-bot", User));
        assert!(!holds("-author-kind:bot", "copilot", Bot));
        // `@owner/name` is a repo; a person decides about no repo.
        assert!(scope("@acme/api").holds("acme/api"));
        for people in ["@lena", "-@lena", "-author-kind:bot", "actor:x"] {
            assert!(scope(people).holds("acme/api"), "{people}");
        }
        let both = scope("acme -author-kind:bot");
        assert!(both.holds("acme/api") && !both.holds("cli/cli"));
        assert!(!both.holds_who(People::PRS, pr_by(Some("x"), Bot)));
        // A deleted account is GitHub's `ghost` user.
        assert!(holds("@ghost author-kind:user", "ghost", User));
        assert!(holds("-author-kind:bot", "ghost", Unknown));
    }

    /// NEX-320: what is not known is not hidden by a hide, and not shown
    /// by a show: a hide of bots keeps a row whose kind ngt did not read.
    #[test]
    fn an_unknown_author_or_kind_is_never_claimed() {
        use AuthorKind::Unknown;
        let unknown = Who {
            author: None,
            actor: None,
            kind: Unknown,
            labels: Labels::NONE,
        };
        for people in [People::PRS, People::EVENTS, People::LANDED] {
            for hide in ["-@lena", "-author:lena", "-actor:lena"] {
                assert!(scope(hide).holds_who(people, unknown), "{hide}");
            }
            for kind in ["bot", "user"] {
                assert!(scope(&format!("-author-kind:{kind}")).holds_who(people, unknown));
                assert!(!scope(&format!("author-kind:{kind}")).holds_who(people, unknown));
            }
            assert!(!scope("@lena").holds_who(people, unknown));
        }
        // With a known login and an unknown kind, each term asks its own.
        let typed = pr_by(Some("lena"), Unknown);
        assert!(scope("@lena -author-kind:bot").holds_who(People::PRS, typed));
        assert!(!scope("@lena author-kind:user").holds_who(People::PRS, typed));
    }

    /// NEX-320: a term a view has no field for does not apply there, and
    /// is named; `@login` is the view's own person.
    #[test]
    fn a_term_applies_only_where_the_view_has_its_field() {
        let s = scope("acme author:lena -actor:sam @kim -author-kind:bot|user");
        assert_eq!(s.not_here(People::PRS), ["-actor:sam"]);
        assert_eq!(s.not_here(People::EVENTS), ["author:lena"]);
        assert!(s.not_here(People::LANDED).is_empty());
        assert_eq!(
            s.not_here(People::NONE),
            [
                "author:lena",
                "-actor:sam",
                "@kim",
                "-author-kind:bot",
                "-author-kind:user"
            ]
        );
        let sam = Who {
            author: Some("lena"),
            actor: Some("sam"),
            kind: AuthorKind::Unknown,
            labels: Labels::NONE,
        };
        assert!(scope("@lena").holds_who(People::LANDED, sam));
        assert!(scope("@sam").holds_who(People::EVENTS, sam));
        assert!(!scope("-actor:sam").holds_who(People::LANDED, sam));
        assert!(scope("-actor:sam").holds_who(People::PRS, sam), "no actor");
        assert!(scope("author:kim").holds_who(People::EVENTS, sam));
        assert!(scope("-@lena -author-kind:bot").holds_who(People::NONE, sam));
    }

    /// NEX-320: a people word is kept and said as it reads back: `@lena`
    /// never turns into the org `lena`.
    #[test]
    fn a_people_word_is_kept_as_it_reads_back() {
        for (typed, kept) in [
            ("@lena", "@lena"),
            ("!@lena|@sam", "-@lena|sam"),
            ("author:@Lena", "author:Lena"),
            ("+actor:sam", "actor:sam"),
            ("-author-kind:bot", "-author-kind:bot"),
            ("@dependabot[bot]", "@dependabot[bot]"),
        ] {
            let s = scope(typed);
            assert_eq!(s.filter(), kept, "{typed}");
            assert!(scope(s.filter()).same_as(&s), "{typed}");
        }
        assert_eq!(
            scope("acme @lena @sam cli/cli author-kind:user -@kim -acme/x").describe(),
            "only acme/*, cli/cli · only @lena, @sam · only author-kind:user \
             · hide @kim, acme/x"
        );
        assert_eq!(scope("-@kim").describe(), "all · hide @kim");
        assert!(scope("@nobody acme").unknown(&known()).is_empty());
        assert!(matches!(
            choose("@nobody", &[], &known()),
            Ok(Choice::On(_))
        ));
    }

    /// NEX-320: people complete from the logins the cache knows.
    #[test]
    fn suggest_completes_people() {
        let logins = ["Lena-S", "sam", "dependabot[bot]", "bad login"].map(String::from);
        let words = |w: &str| -> Vec<String> {
            let found = suggest(w, &known(), &logins, &[]);
            found.into_iter().map(|s| s.word).collect()
        };
        assert_eq!(words("@le"), ["@lena-s"]);
        // REST's suffix goes: the part matches both forms.
        assert_eq!(words("-author:sam|depen"), ["-author:sam|dependabot"]);
        for typed in ["depen[", "depen[b", "dependabot[bot", "dependabot[bot]"] {
            assert_eq!(words(&format!("@{typed}")), ["@dependabot"], "{typed}");
        }
        assert!(words("@[bot]").is_empty() && words("@[b").is_empty());
        assert!(words("@depen[x").is_empty(), "no suffix");
        assert_eq!(words("actor:sa"), ["actor:sam"]);
        assert_eq!(
            words("author-kind:"),
            ["author-kind:bot", "author-kind:user"]
        );
        assert!(words("@").is_empty() && words("@bad").is_empty());
        assert_eq!(words("@acme/d"), ["acme/dotfiles"], "a repo, as before");
        assert_eq!(
            suggest("-@sam", &known(), &logins, &[])[0].what,
            "hide person"
        );
        // A login is a part: the word takes every one that holds it.
        let more = ["lena", "Lena-S", "dependabot", "dependabot[bot]"].map(String::from);
        let what = |w: &str| suggest(w, &known(), &more, &[])[0].what.clone();
        assert_eq!(what("-@lena"), "hide 2 people");
        assert_eq!(what("@lena-s"), "person");
        assert_eq!(what("@dependabot"), "person", "one app, two forms");
    }

    fn with(labels: &[String]) -> Who<'_> {
        Who {
            labels: Labels::Names(labels),
            ..Who::author(Some("lena"), AuthorKind::User)
        }
    }

    /// NEX-320, part 4: a label word is the `/` filter's: a part of a
    /// name, smart case, `|` for either, and each word must hold. A hide
    /// wins. It never decides about a repo.
    #[test]
    fn label_words_match_as_the_filter_does() {
        let holds = |line: &str, labels: &[&str]| {
            let labels: Vec<String> = labels.iter().map(|l| (*l).to_owned()).collect();
            scope(line).holds_who(People::PRS, with(&labels))
        };
        assert!(holds("label:bug", &["ui", "Bug-report"]) && !holds("label:bug", &["ui"]));
        assert!(!holds("label:Bug", &["bug"]) && holds("label:Bug", &["Bug"]));
        assert!(holds("label:bug|ui", &["ui"]));
        // Each word holds: a row has many labels, as in `/`.
        assert!(holds("label:bug label:ui", &["ui", "bug"]));
        assert!(!holds("label:bug label:ui", &["ui"]));
        // A hide wins, over a show and for each of its choices.
        assert!(!holds("label:bug -label:wip|old", &["bug", "old"]));
        assert!(holds("label:bug -label:wip|old", &["bug"]));
        assert!(holds("label:\"good first issue\"", &["good first issue"]));
        // No choice matches over the end of one name and the start of
        // the next.
        assert!(!holds("label:gwi", &["bug", "wip"]) && !holds("label:Gwi", &["buG", "wip"]));
        // With the people and the repos: each must hold.
        assert!(holds("@lena label:bug", &["bug"]) && !holds("@kim label:bug", &["bug"]));
        for line in ["label:bug", "-label:bug", "@lena label:nothing"] {
            assert!(scope(line).holds("acme/api"), "{line}: a red main");
        }
        assert!(!scope("acme label:bug").holds("cli/cli"));
        // Not known (none read, or a list that was cut): a hide keeps the
        // row, a show does not claim it.
        assert!(holds("-label:bug", &[]) && !holds("label:bug", &[]));
    }

    /// NEX-320, part 4: labels apply where the view stores them; another
    /// view names the term, and it hides nothing there.
    #[test]
    fn a_label_applies_only_where_the_view_has_labels() {
        let s = scope("acme label:bug|ui -label:\"on hold\"");
        let bare = with(&[]);
        for has in [People::PRS, People::SEARCH] {
            assert!(s.not_here(has).is_empty());
            assert!(!s.holds_who(has, bare));
        }
        for has in [People::EVENTS, People::LANDED, People::NONE] {
            assert_eq!(s.not_here(has), ["label:bug|ui", "-label:\"on hold\""]);
            assert!(s.holds_who(has, bare));
        }
        // A label alone names no field of a person.
        assert!(s.people(People::PRS).is_empty());
        assert!(scope("label:nobody").unknown(&known()).is_empty());
    }

    /// NEX-320, part 4: a label word is kept and said as it reads back,
    /// with spaces and with `|`.
    #[test]
    fn a_label_word_is_kept_as_it_reads_back() {
        for (typed, kept) in [
            ("label:Bug", "label:Bug"),
            ("!label:BUG|wip", "-label:BUG|wip"),
            ("+label:bug|bug", "label:bug"),
            (
                "-label:\"on hold\"|\"do not merge\"",
                "-label:\"on hold|do not merge\"",
            ),
        ] {
            let s = scope(typed);
            assert_eq!(s.filter(), kept, "{typed}");
            assert!(scope(s.filter()).same_as(&s), "{typed}");
        }
        assert_eq!(
            scope("acme @lena label:bug|ui label:p1 -label:wip").describe(),
            "only acme/* · only @lena · only label:bug|ui · only label:p1 · hide label:wip"
        );
        assert_eq!(scope("-label:wip").describe(), "all · hide label:wip");
        assert!(scope("label:a|b").same_as(&scope("label:b|a")));
        assert!(!scope("label:a|b").same_as(&scope("label:a label:b")));
    }

    /// NEX-320, part 4: the labels of one scope are bounded, in one word
    /// or in many.
    #[test]
    fn a_scope_takes_at_most_so_many_labels() {
        let names: Vec<String> = (0..=LABELS).map(|i| format!("l{i}")).collect();
        let most = names[..LABELS].join("|");
        assert!(Scope::parse(None, &format!("label:{most}")).is_ok());
        for line in [
            format!("label:{}", names.join("|")),
            format!("-label:{}", names.join(" -label:")),
        ] {
            assert_eq!(
                Scope::parse(None, &line).unwrap_err(),
                "a scope takes at most 20 labels, and this one names 21"
            );
        }
    }

    /// NEX-320, part 4: labels complete from those the cache knows, as
    /// `/` offers them.
    #[test]
    fn suggest_completes_labels() {
        let labels = [
            "debug",
            "Bug-report",
            "bug",
            "good first issue",
            "a|b",
            "x\u{202e}y",
        ]
        .map(String::from);
        let words = |w: &str| -> Vec<String> {
            let found = suggest(w, &known(), &[], &labels);
            found.into_iter().map(|s| s.word).collect()
        };
        assert_eq!(
            words("label:bu"),
            ["label:Bug-report", "label:bug", "label:debug"]
        );
        assert_eq!(
            words("-label:wip|first"),
            ["-label:\"wip|good first issue\""]
        );
        assert_eq!(words("label:\"good fi"), ["label:\"good first issue\""]);
        assert_eq!(words("label:").len(), 4, "only names the grammar writes");
        assert_eq!(
            suggest("!label:debug", &known(), &[], &labels)[0].what,
            "hide label"
        );
    }

    /// NEX-320, part 4: a tally and a size count under a label.
    #[test]
    fn a_tally_counts_a_label_scope() {
        let names = ["bug", "ui"].map(String::from);
        let mut tally = Tally::new([]);
        for labels in [&names[..], &names[..1], &names[1..], &names[..0]] {
            tally.add("acme/api", with(labels));
        }
        assert_eq!(tally.counts(Some(&scope("label:bug"))), (2, 2));
        assert_eq!(tally.counts(Some(&scope("label:bug label:ui"))), (1, 3));
        assert_eq!(tally.counts(Some(&scope("acme -label:ui"))), (2, 2));
        let size = RowsOf {
            labels: names.to_vec(),
            ..RowsOf::of_repo("acme/api", 3)
        };
        assert!(size.held(Some(&scope("label:ui"))));
        assert!(!size.held(Some(&scope("-label:ui"))));
    }

    #[test]
    fn two_ways_to_write_one_scope_are_the_same() {
        assert!(scope("cli/cli acme").same_as(&scope("org:acme  repo:cli/cli acme/*")));
        assert!(!scope("acme").same_as(&scope("-acme")));
        assert_eq!(scope("  acme   cli/cli ").filter(), "acme cli/cli");
    }

    #[test]
    fn unknown_words_are_named() {
        let known = known();
        assert_eq!(
            scope("awlab-io/ap acme -nobody").unknown(&known),
            ["awlab-io/ap", "nobody/*"]
        );
        assert!(
            scope("awlab-io/ap").unknown(&[]).is_empty(),
            "nothing known yet"
        );
    }

    #[test]
    fn hiding_adds_a_repo_and_drops_the_name() {
        let work = Scope::parse(Some("work".into()), "acme").unwrap();
        let less = work.hiding("acme/dotfiles");
        assert_eq!(less.name(), None);
        assert!(less.holds("acme/api") && !less.holds("acme/dotfiles"));
        assert_eq!(less.filter(), "acme -acme/dotfiles");
    }

    #[test]
    fn suggest_completes_orgs_then_repos() {
        let known = known();
        let words = |w: &str| {
            suggest(w, &known, &[], &[])
                .into_iter()
                .map(|s| s.word)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            words("ac"),
            ["acme/*", "acme/api", "acme/api-gateway", "acme/dotfiles"]
        );
        // The short name counts as a start; a whole name ranks first.
        assert_eq!(words("api"), ["acme/api", "acme/api-gateway"]);
        assert_eq!(words("cli/cli"), ["cli/cli"]);
        // A `/` names repos only.
        assert_eq!(words("acme/d"), ["acme/dotfiles"]);
        // `-`, `repo:`, `org:` and earlier choices stay.
        assert_eq!(words("-dot"), ["-acme/dotfiles"]);
        assert_eq!(words("org:aw"), ["org:awlab-io"]);
        assert_eq!(words("repo:cli/cli|aw"), ["repo:cli/cli|awlab-io/app"]);
        assert!(words("").is_empty() && words("-").is_empty() && words("author:x").is_empty());
        let org = &suggest("acme", &known, &[], &[])[0];
        assert_eq!(
            (org.word.as_str(), org.what.as_str()),
            ("acme/*", "org · 3 repos")
        );
        assert_eq!(suggest("-cli/", &known, &[], &[])[0].what, "hide repo");
        assert_eq!(words("!dot"), ["-acme/dotfiles"]);
        // A typo: the names an edit or two away.
        assert_eq!(words("awalb-io"), ["awlab-io/*"]);
        assert_eq!(words("awlab-io/apq"), ["awlab-io/app"]);
        assert_eq!(words("dotfils"), ["acme/dotfiles"]);
        assert!(words("zzzzzz").is_empty());
        assert_eq!(
            suggest("acmr", &known, &[], &[])[0].what,
            "org · did you mean it?"
        );
    }

    #[test]
    fn a_tally_counts_any_scope() {
        let mut tally = Tally::new([]);
        for repo in ["acme/api", "acme/api", "acme/dotfiles", "cli/cli"] {
            tally.add(repo, Who::author(None, AuthorKind::Unknown));
        }
        assert_eq!(tally.counts(None), (4, 0));
        assert_eq!(tally.counts(Some(&scope("acme"))), (3, 1));
        assert_eq!(tally.counts(Some(&scope("-acme/api"))), (2, 2));
        // The `/` filter asks for a repo outside: the scope does not apply.
        let mut asked = Tally::new(["cli/cli".to_owned()]);
        asked.add("cli/cli", Who::author(None, AuthorKind::Unknown));
        assert_eq!(asked.counts(Some(&scope("acme"))), (1, 0));
    }

    #[test]
    fn an_explicit_full_repo_outside_the_scope_wins() {
        let work = scope("org:org");
        let asks = |line: &str| work.asked_outside(&Query::<str>::parse(line).unwrap());
        assert!(asks("repo:other/x"));
        assert!(asks("repo:org/api|other/x"));
        assert!(!asks("repo:org/api"));
        // A part of a name or an exclusion asks for no repo.
        assert!(!asks("repo:other"));
        assert!(!asks("-repo:other/x"));
        let on = Active::On(Arc::new(work.clone()));
        let filter = Query::<str>::parse("repo:other/x").unwrap();
        assert!(on.under(&filter).is_none());
        assert_eq!(on.under(&Query::<str>::default()), Some(&work));
    }

    #[test]
    fn a_saved_scope_resolves_or_says_why_not() {
        let named = [Scope::parse(Some("work".into()), "org:org").unwrap()];
        assert_eq!(Active::of(None, &named), Active::Off);
        let on = Active::of(Some(&Saved::Named("work".into())), &named);
        assert_eq!(on.scope().and_then(Scope::name), Some("work"));
        let gone = Active::of(Some(&Saved::Named("old".into())), &named);
        assert!(matches!(&gone, Active::Broken { label, .. } if label == "old"));
        // A broken scope hides nothing, and says so through `Broken`.
        assert!(gone.holds("any/repo"));
        let typed = Active::of(Some(&Saved::Typed("repo:a/b".into())), &named);
        assert!(typed.holds("a/b") && !typed.holds("a/c"));
        assert!(matches!(
            Active::of(Some(&Saved::Typed("is:x".into())), &named),
            Active::Broken { .. }
        ));
        assert_eq!(on.scope().unwrap().saved(), Saved::Named("work".into()));
    }

    #[test]
    fn choose_reads_off_a_name_or_a_filter() {
        let named = [Scope::parse(Some("work".into()), "org:org").unwrap()];
        let known = known();
        let choose = |t: &str| choose(t, &named, &known);
        assert_eq!(choose("off"), Ok(Choice::Off));
        assert_eq!(choose("none"), Ok(Choice::Off));
        assert!(matches!(choose(" work "), Ok(Choice::On(s)) if s.name() == Some("work")));
        assert!(matches!(choose("org:acme"), Ok(Choice::On(s)) if s.name().is_none()));
        // The case from the field: a path is a repo.
        assert!(matches!(choose("awlab-io/app"), Ok(Choice::On(s)) if s.holds("awlab-io/app")));
        // One word that is an org of a known repo.
        assert!(matches!(choose("acme"), Ok(Choice::On(s)) if s.holds("acme/api")));
        // One word that is neither: a typo of a name.
        assert_eq!(
            choose("wrok").unwrap_err(),
            "no scope or org `wrok`; scopes: work"
        );
        assert!(choose("org:acme is:x").is_err());
        // The words of a named scope choose it, by its name.
        assert!(matches!(choose("org/*"), Ok(Choice::On(s)) if s.name() == Some("work")));
        // Nothing known yet: the word is taken as an org.
        assert!(super::choose("wrok", &named, &[]).is_ok());
    }

    #[test]
    fn recent_scopes_keep_the_newest_once() {
        let mut recent = Vec::new();
        for f in ["a", "b", "a", "c", "d", "e", "f"] {
            remember(&mut recent, f);
        }
        assert_eq!(recent, ["f", "e", "d", "c", "a"]);
    }

    #[test]
    fn names_are_one_word() {
        assert!(check_name("work").is_ok());
        for bad in ["", "my work", "org:x", "off", "a\"b"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }
}
