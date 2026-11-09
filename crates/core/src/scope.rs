//! The scope (NEX-320, NEX-321): one filter that every TUI view applies,
//! kept per account. It hides rows; it never changes what ngt syncs.
//!
//! A scope uses the `/` grammar over a repo's `owner/name`: `repo:` and
//! `org:` terms, `-` to exclude, `|` for OR. A full `repo:owner/name`
//! and `org:` match whole (NEX-269). Named scopes come from
//! `[[scopes]]` in the config; the user can also type one. The view's own
//! `/` filter applies on top of it.
//!
//! An explicit ask for a repo outside the scope wins (founder,
//! 2026-11-08): a `/` filter that names a full `repo:owner/name` the
//! scope does not hold shows that repo, and the view says it is outside
//! the scope.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::filter::{self, Query};

/// A parsed scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// The name in the config; `None` for a typed scope.
    name: Option<String>,
    /// The filter as written.
    filter: String,
    query: Query<str>,
}

impl Scope {
    /// A scope from its filter. The error is one short line.
    pub fn parse(name: Option<String>, filter: &str) -> Result<Self, String> {
        let words = filter::words(filter);
        if words.is_empty() {
            return Err("a scope needs a repo: or org: term".into());
        }
        for word in &words {
            let term = word.strip_prefix('-').unwrap_or(word);
            if !matches!(term.split_once(':'), Some(("repo" | "org", v)) if !v.is_empty()) {
                return Err(format!("a scope takes repo: and org: terms, not `{word}`"));
            }
        }
        Ok(Self {
            name,
            filter: filter.trim().to_owned(),
            query: Query::parse(filter)?,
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

    /// Whether the repo `owner/name` is in the scope.
    pub fn holds(&self, full_name: &str) -> bool {
        self.query.matches(full_name, 0)
    }

    /// Whether a view's `/` filter asks by full name for a repo this
    /// scope does not hold. The view then shows what was asked for.
    pub fn asked_outside<R: filter::Fields + ?Sized>(&self, filter: &Query<R>) -> bool {
        filter.full_repos().any(|repo| !self.holds(repo))
    }

    /// What the user chose, to save in the prefs.
    pub fn saved(&self) -> Saved {
        match &self.name {
            Some(name) => Saved::Named(name.clone()),
            None => Saved::Typed(self.filter.clone()),
        }
    }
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

/// Read `:scope`'s argument: `off`, a configured name, or a filter.
pub fn choose(text: &str, named: &[Scope]) -> Result<Choice, String> {
    let text = text.trim();
    if text == OFF {
        return Ok(Choice::Off);
    }
    if let Some(scope) = named.iter().find(|s| s.name() == Some(text)) {
        return Ok(Choice::On(scope.clone()));
    }
    if !text.contains(':') {
        let names: Vec<&str> = named.iter().filter_map(Scope::name).collect();
        return Err(if names.is_empty() {
            format!("no scope `{text}`: add [[scopes]] to the config, or type repo: and org: terms")
        } else {
            format!("no scope `{text}`; the config has {}", names.join(", "))
        });
    }
    Scope::parse(None, text).map(Choice::On)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(filter: &str) -> Scope {
        Scope::parse(None, filter).unwrap()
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
        // A part of a name matches a part, as in `/`.
        assert!(scope("repo:api").holds("org/api-gateway"));
        assert!(scope("-org:noisy").holds("org/api"));
    }

    #[test]
    fn a_scope_takes_only_repo_and_org_terms() {
        for bad in [
            "",
            "  ",
            "author:me",
            "-label:x",
            "api",
            "@me",
            "repo:",
            "is:open",
        ] {
            assert!(Scope::parse(None, bad).is_err(), "{bad:?} parsed");
        }
        let err = Scope::parse(None, "org:org author:me").unwrap_err();
        assert!(err.contains("`author:me`"), "{err}");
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
        assert_eq!(choose("off", &named), Ok(Choice::Off));
        assert!(matches!(choose(" work ", &named), Ok(Choice::On(s)) if s.name() == Some("work")));
        assert!(matches!(choose("org:acme", &named), Ok(Choice::On(s)) if s.name().is_none()));
        let err = choose("wrok", &named).unwrap_err();
        assert!(err.contains("work"), "{err}");
        assert!(choose("org:acme author:x", &named).is_err());
    }

    #[test]
    fn names_are_one_word() {
        assert!(check_name("work").is_ok());
        for bad in ["", "my work", "org:x", "off", "a\"b"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }
}
