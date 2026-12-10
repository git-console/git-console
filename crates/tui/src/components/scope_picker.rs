//! The scope picker (`S`, NEX-321): the config's named scopes, no
//! scope, and a scope the user types, with the repos, orgs, people and
//! labels of the cache completed as they type. Counts are for the view
//! under it, and follow the typed line at once.

use std::cell::RefCell;
use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::scope::{self, Active, Scope, Tally};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use super::popup::{Choice, Filter, Look, Step};
use super::text::{clean, width};
use crate::theme::Theme;

const TITLE: &str = "scope";
/// The keys on its bottom border (NEX-259).
const KEYS: &[(&str, &str)] = &[
    ("type", "owner/name, an org, @login, -hides"),
    ("tab", "complete"),
    ("enter", "use"),
    ("esc", "close"),
];
const ROWS: usize = 14;
/// Wider than other popups: a name, its words and its counts side by
/// side.
const MAX_WIDTH: u16 = 96;
/// Completions it lists at most, so the named scopes stay in sight.
const SUGGESTED: usize = 6;

/// What Enter chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Off,
    On(Scope),
}

#[derive(Debug)]
enum Row<'a> {
    /// The typed line, or the typed scope in use.
    Typed(Scope),
    /// The typed line with its last word completed.
    Suggest {
        /// The whole line it makes.
        line: String,
        /// That line as a scope, when it reads as one.
        scope: Option<Scope>,
        /// The completed word, and what it names.
        word: String,
        what: String,
    },
    Named(&'a Scope),
    /// Hide the repo of the PR under the cursor, in the scope in use.
    Hide(Scope, String),
    /// Only the repo of the PR under the cursor.
    Only(Scope, String),
    Off,
}

impl Row<'_> {
    fn scope(&self) -> Option<&Scope> {
        match self {
            Self::Typed(s) | Self::Hide(s, _) | Self::Only(s, _) => Some(s),
            Self::Named(s) => Some(s),
            Self::Suggest { scope, .. } => scope.as_ref(),
            Self::Off => None,
        }
    }

    /// The line Tab puts in the box: a completion, or a scope's own
    /// words, to change from there.
    fn fill(&self) -> Option<String> {
        match self {
            Self::Suggest { line, .. } => Some(format!("{line} ")),
            Self::Off => None,
            row => row.scope().map(|s| format!("{} ", s.filter())),
        }
    }
}

pub struct ScopePicker {
    filter: Filter,
    named: Vec<Scope>,
    /// Scopes typed before, the newest first, but the one in use and any
    /// a name already lists.
    recent: Vec<Scope>,
    active: Active,
    /// The view's rows per repo: every count comes from it.
    tally: Option<Tally>,
    /// The counts of each scope drawn so far, by its filter: `tally` does
    /// not change while the picker is open, and each scope asks every row.
    counted: RefCell<HashMap<String, (usize, usize)>>,
    /// The repos the cache and the view know, by name: completion.
    known: Vec<String>,
    /// The people the cache knows, the newest first: completion.
    logins: Vec<String>,
    /// The labels the cache knows, the newest first: completion.
    labels: Vec<String>,
    /// The repo of the PR under the cursor.
    here: Option<String>,
    /// Why the typed line is no scope, after Enter.
    error: Option<String>,
}

impl ScopePicker {
    /// Open on the scope in use. `recent` are the scopes typed before,
    /// newest first; `known` the repos the cache and the view know, by
    /// name; `values` the people and the labels; `here` the repo of the PR
    /// under the cursor.
    pub fn open(
        named: &[Scope],
        recent: &[String],
        active: &Active,
        tally: Option<Tally>,
        known: &[String],
        values: &ngt_core::complete::Values,
        here: Option<&str>,
    ) -> Self {
        let recent = recent
            .iter()
            .filter_map(|f| Scope::parse(None, f).ok())
            .filter(|s| {
                !active
                    .scope()
                    .is_some_and(|a| a.name().is_none() && a.same_as(s))
                    && !named.iter().any(|n| n.same_as(s))
            })
            .collect();
        let mut picker = Self {
            filter: Filter::default(),
            named: named.to_vec(),
            recent,
            active: active.clone(),
            tally,
            counted: RefCell::default(),
            known: known.to_vec(),
            logins: values.logins.clone(),
            labels: values.labels.clone(),
            here: here.map(str::to_owned),
            error: None,
        };
        let at = picker
            .rows("")
            .iter()
            .position(|r| picker.in_use(r))
            .unwrap_or_default();
        picker.filter = Filter::at(Choice::at(at));
        picker
    }

    fn in_use(&self, row: &Row<'_>) -> bool {
        match (row, self.active.scope()) {
            (Row::Off, None) => matches!(self.active, Active::Off),
            (Row::Named(s), Some(a)) => s.name().is_some() && s.name() == a.name(),
            (Row::Typed(s), Some(a)) => a.name().is_none() && s.same_as(a),
            _ => false,
        }
    }

    fn rows(&self, query: &str) -> Vec<Row<'_>> {
        let text = query.trim();
        let low = text.to_lowercase();
        let mut out = Vec::new();
        if text.is_empty() {
            // No scope first, then the scopes: off and back on is one
            // move each way from the row in use.
            out.push(Row::Off);
            if let Some(typed) = self.active.scope().filter(|s| s.name().is_none()) {
                out.push(Row::Typed(typed.clone()));
            }
            out.extend(self.named.iter().map(Row::Named));
            out.extend(self.recent.iter().cloned().map(Row::Typed));
            out.extend(self.here_rows());
            return out;
        }
        // A scope found by its name is what the user asked for; one found
        // only by a word of its filter comes after the completions, so a
        // half-typed repo is never taken for a scope that hides it.
        let by_name = |s: &Scope| s.name().is_some_and(|n| n.to_lowercase().contains(&low));
        let by_words = |s: &Scope| !by_name(s) && s.filter().to_lowercase().contains(&low);
        let named: Vec<Row<'_>> = self
            .named
            .iter()
            .filter(|s| by_name(s))
            .map(Row::Named)
            .collect();
        let mut worded: Vec<Row<'_>> = self
            .named
            .iter()
            .filter(|s| by_words(s))
            .map(Row::Named)
            .chain(
                self.recent
                    .iter()
                    .filter(|s| by_words(s))
                    .cloned()
                    .map(Row::Typed),
            )
            .collect();
        let mut named = named;
        let typed = match scope::choose(text, &self.named, &self.known) {
            Ok(scope::Choice::On(s))
                if s.name().is_none() && !self.recent.iter().any(|r| r.same_as(&s)) =>
            {
                Some(s)
            }
            // The line is the words of a named scope: that scope, first.
            Ok(scope::Choice::On(s)) => {
                if let Some(n) = self.named.iter().find(|n| n.name() == s.name())
                    && !named
                        .iter()
                        .any(|r| matches!(r, Row::Named(x) if x.name() == n.name()))
                {
                    named.insert(0, Row::Named(n));
                }
                None
            }
            _ => None,
        };
        let listed = |x: &Scope| {
            named
                .iter()
                .any(|r| matches!(r, Row::Named(y) if y.name() == x.name()))
        };
        worded.retain(|r| !matches!(r, Row::Named(x) if listed(x)));
        // The word being typed: none after a space outside quotes.
        let suggested: Vec<Row<'_>> = ngt_core::filter::last_word(query)
            .map(|at| {
                let (head, word) = query.split_at(at);
                let before = Scope::parse(None, head).ok();
                scope::suggest(word, &self.known, &self.logins, &self.labels)
                    .into_iter()
                    .filter_map(|s| {
                        let line = format!("{}{}", head.trim_start(), s.word);
                        let scope = Scope::parse(None, &line).ok();
                        // The completion the line already is, or one the
                        // words before it already hold.
                        let same = |other: Option<&Scope>| {
                            scope.as_ref().zip(other).is_some_and(|(a, b)| a.same_as(b))
                        };
                        if same(typed.as_ref()) || same(before.as_ref()) {
                            return None;
                        }
                        Some(Row::Suggest {
                            line,
                            scope,
                            word: s.word,
                            what: s.what,
                        })
                    })
                    .take(SUGGESTED)
                    .collect()
            })
            .unwrap_or_default();
        // A line whose words all name a known repo comes first; one with
        // a word still being typed comes after its completions.
        let whole = typed
            .as_ref()
            .is_some_and(|s| s.unknown(&self.known).is_empty());
        let typed = typed.map(Row::Typed);
        if whole {
            out.extend(typed);
            out.extend(named);
            out.extend(worded);
            out.extend(suggested);
        } else {
            out.extend(named);
            out.extend(suggested);
            out.extend(typed);
            out.extend(worded);
        }
        if scope::NONE.contains(&low) || scope::OFF.contains(&low) {
            out.push(Row::Off);
        }
        out
    }

    /// Hide, or show only, the repo of the PR under the cursor: the one
    /// noisy repo, for now (NEX-320's lesson 3).
    fn here_rows(&self) -> Vec<Row<'_>> {
        let Some(repo) = self.here.as_deref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let hide = match self.active.scope() {
            Some(s) if s.holds(repo) => Some(s.hiding(repo)),
            Some(_) => None,
            None => Scope::parse(None, &format!("-{repo}")).ok(),
        }
        // Not a scope that would show nothing: the repo was all it held.
        .filter(|s| self.known.iter().any(|r| s.holds(r)));
        out.extend(hide.map(|s| Row::Hide(s, repo.to_owned())));
        if let Ok(only) = Scope::parse(None, repo)
            && !self.active.scope().is_some_and(|a| a.same_as(&only))
        {
            out.push(Row::Only(only, repo.to_owned()));
        }
        out
    }

    fn counts(&self, row: &Row<'_>) -> Option<(usize, usize)> {
        let tally = self.tally.as_ref()?;
        match row {
            Row::Off => Some(tally.counts(None)),
            row => row.scope().map(|s| {
                let mut counted = self.counted.borrow_mut();
                if let Some(counts) = counted.get(s.filter()) {
                    return *counts;
                }
                let counts = tally.counts(Some(s));
                counted.insert(s.filter().to_owned(), counts);
                counts
            }),
        }
    }

    /// A key. `Some` when Enter chose; `close` is set when it closes.
    pub fn key(&mut self, key: KeyEvent, close: &mut bool) -> Option<Pick> {
        if matches!(key.code, KeyCode::Tab) {
            let rows = self.rows(self.filter.query());
            if let Some(line) = rows.get(self.filter.chosen()).and_then(Row::fill) {
                self.filter.set(&line);
                self.error = None;
            }
            return None;
        }
        let rows = |q: &str| self.rows(q).len();
        let rows = rows(self.filter.query());
        let step = self.filter.key(key, |_| rows);
        // The text changed: the rows did too.
        let n = self.rows(self.filter.query()).len();
        self.filter.clamp(n);
        match step {
            Step::Open => {
                self.error = None;
                None
            }
            Step::Closed(_) => {
                *close = true;
                None
            }
            Step::Chosen(row) => {
                let rows = self.rows(self.filter.query());
                match row.and_then(|i| rows.get(i)) {
                    Some(Row::Off) => {
                        *close = true;
                        Some(Pick::Off)
                    }
                    Some(row) if row.scope().is_some() => {
                        *close = true;
                        row.scope().cloned().map(Pick::On)
                    }
                    Some(row) => {
                        // A completion that is no scope yet: put it in
                        // the line, and say why.
                        let line = row.fill().unwrap_or_default();
                        self.error = Scope::parse(None, &line).err();
                        self.filter.set(&line);
                        None
                    }
                    None => {
                        // Say why, and stay open to fix it.
                        let query = self.filter.query().trim();
                        self.error = Some(match scope::choose(query, &self.named, &self.known) {
                            Err(why) => why,
                            Ok(_) => format!("no scope matches `{query}`"),
                        });
                        None
                    }
                }
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        self.filter.paste(text);
        self.error = None;
    }

    /// The line under the rows: why Enter failed; else, as the user
    /// types, why the line is no scope, or which words name no repo.
    fn hint(&self, rows: &[Row<'_>]) -> Option<(String, bool)> {
        if let Some(why) = &self.error {
            return Some((why.clone(), true));
        }
        let text = self.filter.query().trim();
        if text.is_empty() || rows.iter().any(|r| matches!(r, Row::Named(_) | Row::Off)) {
            return None;
        }
        let suggests = rows.iter().any(|r| matches!(r, Row::Suggest { .. }));
        match Scope::parse(None, text) {
            Err(why) if !suggests => Some((why, false)),
            Err(_) => None,
            Ok(s) => {
                let unknown = s.unknown(&self.known);
                if unknown.is_empty() {
                    return None;
                }
                let tab = if suggests { " · tab completes" } else { "" };
                Some((
                    format!("no repo you know matches {}{tab}", unknown.join(", ")),
                    false,
                ))
            }
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, t: &Theme) {
        let rows = self.rows(self.filter.query());
        let parts = |row: &Row<'_>| match row {
            Row::Named(s) => (clean(s.label()), s.describe()),
            Row::Typed(s) => (clean(s.filter()), s.describe()),
            Row::Suggest { word, what, .. } => (clean(word), what.clone()),
            Row::Hide(_, repo) => (
                format!("hide {}", clean(repo)),
                match self.active.scope() {
                    Some(s) => format!("the chosen PR's repo, in {}", clean(s.label())),
                    None => "the chosen PR's repo".to_owned(),
                },
            ),
            Row::Only(_, repo) => (
                format!("only {}", clean(repo)),
                "the chosen PR's repo".to_owned(),
            ),
            Row::Off => (scope::NONE.to_owned(), "all of my world".to_owned()),
        };
        let parts: Vec<(String, String)> = rows.iter().map(parts).collect();
        let counts: Vec<String> = rows
            .iter()
            .map(|row| match (row, self.counts(row)) {
                (Row::Off, Some((n, _))) => format!("  {n} shown"),
                (_, Some((n, out))) => format!("  {n} in, {out} outside"),
                (_, None) => String::new(),
            })
            .collect();
        // The counts never give way: the words are cut first, the name
        // to two fifths of the box. The box is as `Filter::render` makes
        // it, less its borders, the mark and the cell it keeps free.
        let inner = usize::from(area.width.saturating_sub(4).min(MAX_WIDTH)).saturating_sub(3);
        let name_w = parts
            .iter()
            .map(|(n, _)| width(n))
            .max()
            .unwrap_or(0)
            .min(inner * 2 / 5);
        let counts_w = counts.iter().map(|c| width(c)).max().unwrap_or(0);
        let room = inner.saturating_sub(4 + name_w + 2 + counts_w);
        let what_w = parts
            .iter()
            .map(|(_, w)| width(w))
            .max()
            .unwrap_or(0)
            .min(room);
        let mut lines: Vec<(Line<'static>, Option<usize>)> = rows
            .iter()
            .zip(parts)
            .zip(counts)
            .enumerate()
            .map(|(i, ((row, (name, what)), counts))| {
                let mark = if self.in_use(row) { t.icons.ok } else { " " };
                let name = super::text::fit(&name, name_w, t.icons.ellipsis);
                let pad = name_w.saturating_sub(width(&name));
                let what = super::text::fit(&what, what_w, t.icons.ellipsis);
                let fill = what_w.saturating_sub(width(&what));
                let mut spans = vec![
                    Span::styled(format!("  {mark} "), t.good),
                    Span::raw(name),
                    Span::raw(" ".repeat(pad + 2)),
                    Span::styled(format!("{what}{}", " ".repeat(fill)), t.muted),
                ];
                if !counts.is_empty() {
                    spans.push(Span::styled(counts, t.muted));
                }
                (Line::from(spans), Some(i))
            })
            .collect();
        if let Some((why, failed)) = self.hint(&rows) {
            let style = if failed { t.alert } else { t.warn };
            lines.push((Line::styled(format!("  {}", clean(&why)), style), None));
        }
        self.filter.render(
            frame,
            area,
            t,
            &Look {
                title: TITLE,
                keys: KEYS,
                prefix: " S ",
                max_width: MAX_WIDTH,
                max_rows: ROWS,
                empty: " No scope matches; type owner/name or an org.",
                column: 0,
            },
            lines,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named() -> Vec<Scope> {
        vec![
            Scope::parse(Some("work".into()), "org:org").unwrap(),
            Scope::parse(Some("oss".into()), "repo:cli/cli").unwrap(),
        ]
    }

    fn known() -> Vec<String> {
        [
            "awlab-io/app",
            "awlab-io/app-legacy",
            "awlab-io/web",
            "cli/cli",
            "org/api",
            "org/web",
        ]
        .map(String::from)
        .to_vec()
    }

    fn values() -> ngt_core::complete::Values {
        ngt_core::complete::Values {
            labels: ["bug", "good first issue", "bug-report"]
                .map(String::from)
                .to_vec(),
            ..Default::default()
        }
    }

    fn open(active: &Active, here: Option<&str>) -> ScopePicker {
        let mut tally = Tally::new([]);
        for repo in [
            "awlab-io/app",
            "awlab-io/app",
            "awlab-io/web",
            "cli/cli",
            "org/api",
        ] {
            tally.add(
                repo,
                scope::Who::author(None, ngt_proto::AuthorKind::Unknown),
            );
        }
        ScopePicker::open(
            &named(),
            &[],
            active,
            Some(tally),
            &known(),
            &values(),
            here,
        )
    }

    fn typed(p: &mut ScopePicker, text: &str) {
        for c in text.chars() {
            p.key(KeyEvent::from(KeyCode::Char(c)), &mut false);
        }
    }

    fn press(p: &mut ScopePicker, code: KeyCode) -> (Option<Pick>, bool) {
        let mut close = false;
        let pick = p.key(KeyEvent::from(code), &mut close);
        (pick, close)
    }

    fn enter(p: &mut ScopePicker) -> (Option<Pick>, bool) {
        press(p, KeyCode::Enter)
    }

    fn chosen(p: &mut ScopePicker) -> Scope {
        match enter(p) {
            (Some(Pick::On(s)), true) => s,
            other => panic!("no scope: {other:?}, {:?}", p.error),
        }
    }

    #[test]
    fn it_opens_on_the_scope_in_use_and_enter_uses_it() {
        let named = named();
        let active = Active::On(std::sync::Arc::new(named[1].clone()));
        let mut p = open(&active, None);
        assert_eq!(enter(&mut p), (Some(Pick::On(named[1].clone())), true));
        let mut p = open(&Active::Off, None);
        assert_eq!(enter(&mut p), (Some(Pick::Off), true));
    }

    #[test]
    fn typing_finds_a_name_or_adds_a_typed_scope() {
        let named = named();
        let mut p = open(&Active::Off, None);
        typed(&mut p, "wor");
        assert_eq!(enter(&mut p).0, Some(Pick::On(named[0].clone())));
        let mut p = open(&Active::Off, None);
        typed(&mut p, "org:acme");
        let s = chosen(&mut p);
        assert!(s.name().is_none() && s.holds("acme/x"));
        // A term a scope does not take: it says why and stays open.
        let mut p = open(&Active::Off, None);
        typed(&mut p, "author:me");
        assert_eq!(enter(&mut p), (None, false));
        assert!(
            p.error
                .as_deref()
                .is_some_and(|e| e.contains("`author:me` is you"))
        );
    }

    /// The case from the field: `awlab-io/app` is a repo, not an error.
    #[test]
    fn a_path_is_a_repo() {
        let mut p = open(&Active::Off, None);
        typed(&mut p, "awlab-io/app");
        let s = chosen(&mut p);
        assert!(s.holds("awlab-io/app") && !s.holds("awlab-io/app-legacy"));
        assert_eq!(s.filter(), "awlab-io/app");
    }

    /// A word still being typed: its completions come first, so Enter
    /// never takes a repo that does not exist.
    #[test]
    fn a_half_word_completes_and_tab_fills_it_in() {
        let mut p = open(&Active::Off, None);
        typed(&mut p, "awlab-io/ap");
        assert!(chosen(&mut p).same_as(&Scope::parse(None, "awlab-io/app").unwrap()));
        // Tab puts the completion in the line, to add another word.
        let mut p = open(&Active::Off, None);
        typed(&mut p, "awlab");
        press(&mut p, KeyCode::Tab);
        assert_eq!(p.filter.query(), "awlab-io/* ");
        typed(&mut p, "-leg");
        press(&mut p, KeyCode::Tab);
        assert_eq!(p.filter.query(), "awlab-io/* -awlab-io/app-legacy ");
        let s = chosen(&mut p);
        assert!(s.holds("awlab-io/app") && !s.holds("awlab-io/app-legacy"));
        assert_eq!(s.describe(), "only awlab-io/* · hide awlab-io/app-legacy");
    }

    /// A half-typed repo that a scope's words also hold: the repo comes
    /// first; a scope found by its name still does.
    #[test]
    fn a_name_outranks_the_words_of_a_scope() {
        let mut p = open(&Active::Off, None);
        typed(&mut p, "cli/c");
        assert!(
            matches!(&p.rows(p.filter.query())[0], Row::Suggest { word, .. } if word == "cli/cli")
        );
        let mut p = open(&Active::Off, None);
        typed(&mut p, "os");
        assert!(matches!(p.rows(p.filter.query())[0], Row::Named(s) if s.name() == Some("oss")));
    }

    /// Typed words that are a named scope's choose that scope.
    #[test]
    fn the_words_of_a_named_scope_choose_it() {
        let mut p = open(&Active::Off, None);
        typed(&mut p, "repo:cli/cli");
        assert_eq!(chosen(&mut p).name(), Some("oss"));
    }

    /// A completion the words before it already hold is not offered.
    #[test]
    fn a_word_already_in_the_line_is_not_offered_again() {
        let mut p = open(&Active::Off, None);
        typed(&mut p, "awlab-io/* -awlab-io/web !web");
        let rows = p.rows(p.filter.query());
        assert!(
            !rows
                .iter()
                .any(|r| matches!(r, Row::Suggest { word, .. } if word == "-awlab-io/web")),
            "{rows:?}"
        );
    }

    /// Tab on a scope puts its words in the line: change it from there.
    #[test]
    fn tab_on_a_scope_edits_it() {
        let named = named();
        let active = Active::On(std::sync::Arc::new(named[0].clone()));
        let mut p = open(&active, None);
        press(&mut p, KeyCode::Tab);
        assert_eq!(p.filter.query(), "org:org ");
        typed(&mut p, "cli/cli");
        let s = chosen(&mut p);
        assert!(s.name().is_none() && s.holds("org/api") && s.holds("cli/cli"));
    }

    #[test]
    fn the_chosen_prs_repo_can_be_hidden_or_shown_alone() {
        let named = named();
        let mut p = open(&Active::Off, Some("awlab-io/web"));
        let rows = p.rows("");
        let at = rows
            .iter()
            .position(|r| matches!(r, Row::Hide(..)))
            .unwrap();
        p.filter.select(at);
        let s = chosen(&mut p);
        assert!(!s.holds("awlab-io/web") && s.holds("cli/cli"));
        // In a scope: hide it there too.
        let active = Active::On(std::sync::Arc::new(named[0].clone()));
        let p = open(&active, Some("org/api"));
        let rows = p.rows("");
        let Some(Row::Hide(s, _)) = rows.iter().find(|r| matches!(r, Row::Hide(..))) else {
            panic!("no hide row");
        };
        assert!(!s.holds("org/api") && s.holds("org/web"));
        assert!(
            rows.iter()
                .any(|r| matches!(r, Row::Only(s, _) if s.holds("org/api")))
        );
        // The scope's only repo: hiding it would show nothing.
        let only = Active::On(std::sync::Arc::new(named[1].clone()));
        let p = open(&only, Some("cli/cli"));
        assert!(!p.rows("").iter().any(|r| matches!(r, Row::Hide(..))));
    }

    /// A scope typed before is listed, so one turned off comes back.
    #[test]
    fn recent_scopes_come_back() {
        let recent = [
            "awlab-io/app -awlab-io/web".to_owned(),
            "org:org".to_owned(),
        ];
        let mut p = ScopePicker::open(
            &named(),
            &recent,
            &Active::Off,
            None,
            &known(),
            &values(),
            None,
        );
        let rows = p.rows("");
        // `org:org` is the scope `work`: listed once, by its name.
        let listed: Vec<&str> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Typed(s) => Some(s.filter()),
                _ => None,
            })
            .collect();
        assert_eq!(listed, ["awlab-io/app -awlab-io/web"]);
        let at = rows
            .iter()
            .position(|r| matches!(r, Row::Typed(_)))
            .unwrap();
        p.filter.select(at);
        let s = chosen(&mut p);
        assert!(s.holds("awlab-io/app") && !s.holds("awlab-io/web"));
    }

    /// NEX-320, part 4: a label completes, quoted when its name has a
    /// space, also inside an open quote; the counts follow it.
    #[test]
    fn a_label_completes_and_counts() {
        let mut p = open(&Active::Off, None);
        let names = ["bug".to_owned(), "api".to_owned()];
        let mut tally = Tally::new([]);
        for (labels, n) in [(&names[..], 2), (&names[..1], 1), (&names[..0], 3)] {
            for _ in 0..n {
                let who = scope::Who {
                    labels: scope::Labels::Names(labels),
                    ..scope::Who::author(None, ngt_proto::AuthorKind::Unknown)
                };
                tally.add("org/api", who);
            }
        }
        p.tally = Some(tally);
        typed(&mut p, "label:bug");
        let rows = p.rows(p.filter.query());
        assert!(matches!(rows[0], Row::Typed(_)), "{rows:?}");
        assert_eq!(p.counts(&rows[0]), Some((3, 3)));
        assert!(p.hint(&rows).is_none(), "a label is no unknown repo");
        typed(&mut p, " label:api");
        let rows = p.rows(p.filter.query());
        assert_eq!(p.counts(&rows[0]), Some((2, 4)), "each word holds");
        let mut p = open(&Active::Off, None);
        typed(&mut p, "-label:first");
        // The line itself is the first row, then its completion.
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Tab);
        assert_eq!(p.filter.query(), "-label:\"good first issue\" ");
        let mut p = open(&Active::Off, None);
        typed(&mut p, "org label:\"good fi");
        press(&mut p, KeyCode::Tab);
        assert_eq!(p.filter.query(), "org label:\"good first issue\" ");
        assert_eq!(
            chosen(&mut p).describe(),
            "only org/* · only label:\"good first issue\""
        );
    }

    #[test]
    fn counts_follow_the_typed_line() {
        let mut p = open(&Active::Off, None);
        typed(&mut p, "-awlab-io/app");
        let rows = p.rows(p.filter.query());
        assert!(matches!(rows[0], Row::Typed(_)), "{rows:?}");
        assert_eq!(p.counts(&rows[0]), Some((3, 2)));
        // A word no known repo has: said, under the completions.
        let mut p = open(&Active::Off, None);
        typed(&mut p, "cli/x");
        let rows = p.rows(p.filter.query());
        assert_eq!(
            p.hint(&rows),
            Some(("no repo you know matches cli/x".to_owned(), false))
        );
    }
}
