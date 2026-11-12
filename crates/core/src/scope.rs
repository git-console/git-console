//! The scope (NEX-320, NEX-321): one filter that every TUI view applies,
//! kept per account. It hides rows; it never changes what ngt syncs.
//!
//! A scope is a list of repos and orgs to show and to hide. A word names
//! a repo (`owner/name`, `repo:owner/name`, a GitHub URL) or an org
//! (`acme`, `acme/*`, `org:acme`); `-` before it hides it. A repo shows
//! when any word without `-` names it (or no word does: then all show)
//! and no word with `-` does: a hide always wins (the research's lesson
//! 2, NEX-320). `|` lists choices in one word. Names match whole and in
//! any case, as GitHub's do; a `repo:` value without `/` matches a part
//! (NEX-269). Named scopes come from `[[scopes]]` in the config; the user
//! can also type one. The view's own `/` filter applies on top of it.
//!
//! An explicit ask for a repo outside the scope wins (founder,
//! 2026-11-08): a `/` filter that names a full `repo:owner/name` the
//! scope does not hold shows that repo, and the view says it is outside
//! the scope.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::filter::{self, Query};

/// How to write a scope: the end of each error, so a wrong word always
/// says what a right one looks like.
const HOW: &str = "type owner/name, an org, or -owner/name to hide one";

/// What a word names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// Every repo of an owner, whole.
    Org,
    /// One repo when the value is `owner/name`, else repos whose name
    /// holds the value.
    Repo,
}

/// One repo or org to show or hide.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Term {
    hide: bool,
    kind: Kind,
    /// In lower case: GitHub's names do not care about case.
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
        }
    }

    /// How the picker and the help show it: `acme/*`, `cli/cli`, `*api*`.
    fn shown(&self) -> String {
        match self.kind {
            Kind::Org => format!("{}/*", self.value),
            Kind::Repo if filter::full_repo_name(&self.value) => self.value.clone(),
            Kind::Repo => format!("*{}*", self.value),
        }
    }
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
    let (field, value) = match body.split_once(':') {
        Some(("repo", v)) => (Some(Kind::Repo), v),
        Some(("org", v)) => (Some(Kind::Org), v),
        Some((name, _))
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '-') =>
        {
            return Err(format!("`{word}` picks PRs, not repos: {HOW}"));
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
                Some(Kind::Repo) => (Kind::Repo, choice.to_owned()),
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
    if choice.starts_with('@') && name.eq_ignore_ascii_case("me") {
        return Err(format!("`{choice}` is you, not a repo: {HOW}"));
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
}

impl Scope {
    /// A scope from its filter. The error is one short line that says
    /// how to write it.
    pub fn parse(name: Option<String>, filter: &str) -> Result<Self, String> {
        let words = filter::words(filter);
        if words.is_empty() {
            return Err(format!("a scope needs a repo or an org: {HOW}"));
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
        Ok(Self {
            name,
            filter: written.join(" "),
            terms,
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
    /// (or only hides are written), and no hide does.
    pub fn holds(&self, full_name: &str) -> bool {
        let mut shows = None;
        for t in &self.terms {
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

    /// What it shows and hides, in words a person reads at a glance:
    /// `only acme/*, cli/cli · hide acme/dotfiles`; `all · hide noisy/*`.
    pub fn describe(&self) -> String {
        let list = |hide: bool| {
            self.terms
                .iter()
                .filter(|t| t.hide == hide)
                .map(Term::shown)
                .collect::<Vec<_>>()
                .join(", ")
        };
        match (list(false), list(true)) {
            (show, hide) if hide.is_empty() => format!("only {show}"),
            (show, hide) if show.is_empty() => format!("all · hide {hide}"),
            (show, hide) => format!("only {show} · hide {hide}"),
        }
    }

    /// The words that name no repo in `known`, as [`Scope::describe`]
    /// shows them: most likely a typo. None while nothing is known.
    pub fn unknown(&self, known: &[String]) -> Vec<String> {
        if known.is_empty() {
            return Vec::new();
        }
        self.terms
            .iter()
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

/// How many rows a view shows per repo before the scope, so the picker
/// can count any scope at once, as the user types it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    /// Rows under the view's `/` filter, per `owner/name`.
    repos: BTreeMap<String, usize>,
    /// The full repos the `/` filter asks for: a scope that leaves one
    /// out does not apply ([`Scope::asked_outside`]).
    asked: Vec<String>,
}

impl Tally {
    pub fn new(asked: impl IntoIterator<Item = String>) -> Self {
        Self {
            repos: BTreeMap::new(),
            asked: asked.into_iter().collect(),
        }
    }

    /// One row of `full_name`.
    pub fn add(&mut self, full_name: &str) {
        match self.repos.get_mut(full_name) {
            Some(n) => *n += 1,
            None => {
                self.repos.insert(full_name.to_owned(), 1);
            }
        }
    }

    /// The repos it counted rows of, by name.
    pub fn repos(&self) -> impl Iterator<Item = &str> {
        self.repos.keys().map(String::as_str)
    }

    /// The rows the view shows with `scope` (`None`: no scope), and the
    /// rows the scope leaves out.
    pub fn counts(&self, scope: Option<&Scope>) -> (usize, usize) {
        let scope = scope.filter(|s| self.asked.iter().all(|r| s.holds(r)));
        self.repos.iter().fold((0, 0), |(held, out), (repo, n)| {
            if scope.is_none_or(|s| s.holds(repo)) {
                (held + n, out)
            } else {
                (held, out + n)
            }
        })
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
pub fn suggest(word: &str, known: &[String]) -> Vec<Suggestion> {
    let (sign, body) = match word.strip_prefix(['-', '!']) {
        Some(body) => ("-", body),
        None => ("", word),
    };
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
            None => "",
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
            "@awlab-io",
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
            "author:me",
            "-label:x",
            "@me",
            "is:open",
            "a b/c!",
        ] {
            let err = Scope::parse(None, bad).unwrap_err();
            assert!(err.contains("owner/name"), "{bad:?}: {err}");
        }
        let err = Scope::parse(None, "org:org author:me").unwrap_err();
        assert_eq!(
            err,
            "`author:me` picks PRs, not repos: type owner/name, an org, or -owner/name to hide one"
        );
        assert!(Scope::parse(None, "org:a/b").unwrap_err().contains("a/b"));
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
            suggest(w, &known)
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
        let org = &suggest("acme", &known)[0];
        assert_eq!(
            (org.word.as_str(), org.what.as_str()),
            ("acme/*", "org · 3 repos")
        );
        assert_eq!(suggest("-cli/", &known)[0].what, "hide repo");
        assert_eq!(words("!dot"), ["-acme/dotfiles"]);
        // A typo: the names an edit or two away.
        assert_eq!(words("awalb-io"), ["awlab-io/*"]);
        assert_eq!(words("awlab-io/apq"), ["awlab-io/app"]);
        assert_eq!(words("dotfils"), ["acme/dotfiles"]);
        assert!(words("zzzzzz").is_empty());
        assert_eq!(suggest("acmr", &known)[0].what, "org · did you mean it?");
    }

    #[test]
    fn a_tally_counts_any_scope() {
        let mut tally = Tally::new([]);
        for repo in ["acme/api", "acme/api", "acme/dotfiles", "cli/cli"] {
            tally.add(repo);
        }
        assert_eq!(tally.counts(None), (4, 0));
        assert_eq!(tally.counts(Some(&scope("acme"))), (3, 1));
        assert_eq!(tally.counts(Some(&scope("-acme/api"))), (2, 2));
        // The `/` filter asks for a repo outside: the scope does not apply.
        let mut asked = Tally::new(["cli/cli".to_owned()]);
        asked.add("cli/cli");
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
            Active::of(Some(&Saved::Typed("author:x".into())), &named),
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
        assert!(choose("org:acme author:x").is_err());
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
