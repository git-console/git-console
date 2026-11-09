//! The scope picker (`S`, NEX-321): the config's named scopes, no
//! scope, and a scope the user types. Counts are for the view under it.

use crossterm::event::KeyEvent;
use ngt_core::scope::{Active, Scope};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use super::popup::{Choice, Filter, Look, Step};
use super::text::{clean, width};
use crate::theme::Theme;

const TITLE: &str = "scope";
/// The keys on its bottom border (NEX-259).
const KEYS: &[(&str, &str)] = &[
    ("type", "a name, or org:x -repo:y"),
    ("enter", "use"),
    ("esc", "close"),
];
const ROWS: usize = 14;
const MAX_WIDTH: u16 = 76;
/// The row that turns the scope off.
const NONE: &str = "none";

/// What Enter chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Off,
    On(Scope),
}

/// How many rows the view under the picker shows with a scope, and how
/// many it leaves out (`Component::scope_counts`).
pub type Counts = Option<(usize, usize)>;

enum Row<'a> {
    /// A scope the user typed, or the typed scope in use.
    Typed(Scope),
    Named(&'a Scope),
    Off,
}

impl Row<'_> {
    fn pick(&self) -> Pick {
        match self {
            Self::Typed(s) => Pick::On(s.clone()),
            Self::Named(s) => Pick::On((*s).clone()),
            Self::Off => Pick::Off,
        }
    }
}

pub struct ScopePicker {
    filter: Filter,
    named: Vec<Scope>,
    active: Active,
    /// Per named scope, then for a typed scope in use, then for no scope.
    counts: Vec<Counts>,
    /// Why the typed text is no scope, after Enter.
    error: Option<String>,
}

impl ScopePicker {
    /// Open on the scope in use. `count` gives the view's counts for a
    /// scope (`None`: no scope).
    pub fn open(
        named: &[Scope],
        active: &Active,
        count: impl Fn(Option<&Scope>) -> Counts,
    ) -> Self {
        let mut counts: Vec<Counts> = named.iter().map(|s| count(Some(s))).collect();
        counts.push(
            active
                .scope()
                .filter(|s| s.name().is_none())
                .and_then(|s| count(Some(s))),
        );
        counts.push(count(None));
        let mut picker = Self {
            filter: Filter::default(),
            named: named.to_vec(),
            active: active.clone(),
            counts,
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
            (Row::Typed(s), Some(a)) => a.name().is_none() && s.filter() == a.filter(),
            _ => false,
        }
    }

    fn rows(&self, query: &str) -> Vec<Row<'_>> {
        let query = query.trim();
        let low = query.to_lowercase();
        let mut out = Vec::new();
        let named = |q: &str| self.named.iter().any(|s| s.name() == Some(q));
        if query.is_empty() {
            if let Some(typed) = self.active.scope().filter(|s| s.name().is_none()) {
                out.push(Row::Typed(typed.clone()));
            }
        } else if !named(query)
            && let Ok(scope) = Scope::parse(None, query)
        {
            out.push(Row::Typed(scope));
        }
        out.extend(
            self.named
                .iter()
                .filter(|s| {
                    low.is_empty()
                        || s.label().to_lowercase().contains(&low)
                        || s.filter().to_lowercase().contains(&low)
                })
                .map(Row::Named),
        );
        if low.is_empty() || NONE.contains(&low) || ngt_core::scope::OFF.contains(&low) {
            out.push(Row::Off);
        }
        out
    }

    fn counts(&self, row: &Row<'_>) -> Counts {
        let n = self.named.len();
        match row {
            Row::Named(s) => self
                .named
                .iter()
                .position(|x| x.name() == s.name())
                .and_then(|i| self.counts[i]),
            Row::Typed(s) if self.in_use(row) || self.active.scope().is_some_and(|a| a == s) => {
                self.counts[n]
            }
            Row::Typed(_) => None,
            Row::Off => self.counts[n + 1],
        }
    }

    /// A key. `Some` when Enter chose; `close` is set when it closes.
    pub fn key(&mut self, key: KeyEvent, close: &mut bool) -> Option<Pick> {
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
                    Some(row) => {
                        *close = true;
                        Some(row.pick())
                    }
                    None => {
                        // Say why, and stay open to fix it.
                        let query = self.filter.query().trim();
                        self.error = Some(match Scope::parse(None, query) {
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

    pub fn render(&self, frame: &mut Frame, area: Rect, t: &Theme) {
        let rows = self.rows(self.filter.query());
        let parts = |row: &Row<'_>| match row {
            Row::Named(s) => (clean(s.label()), clean(s.filter())),
            Row::Typed(s) => (clean(s.filter()), "(typed)".to_owned()),
            Row::Off => (NONE.to_owned(), "all of my world".to_owned()),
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
        let name_w = parts.iter().map(|(n, _)| width(n)).max().unwrap_or(0);
        // The counts never give way: the filter is cut first. The box is
        // as `Filter::render` makes it, less its borders, the mark and
        // the cell it keeps free.
        let inner = usize::from(area.width.saturating_sub(4).min(MAX_WIDTH)).saturating_sub(3);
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
        if let Some(why) = &self.error {
            lines.push((Line::styled(format!("  {}", clean(why)), t.alert), None));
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
                empty: " No scope matches; type org:x or repo:owner/name.",
                column: 0,
            },
            lines,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode;

    fn named() -> Vec<Scope> {
        vec![
            Scope::parse(Some("work".into()), "org:org").unwrap(),
            Scope::parse(Some("oss".into()), "repo:cli/cli").unwrap(),
        ]
    }

    fn typed(p: &mut ScopePicker, text: &str) {
        for c in text.chars() {
            p.key(KeyEvent::from(KeyCode::Char(c)), &mut false);
        }
    }

    fn enter(p: &mut ScopePicker) -> (Option<Pick>, bool) {
        let mut close = false;
        let pick = p.key(KeyEvent::from(KeyCode::Enter), &mut close);
        (pick, close)
    }

    #[test]
    fn it_opens_on_the_scope_in_use_and_enter_uses_it() {
        let named = named();
        let active = Active::On(std::sync::Arc::new(named[1].clone()));
        let mut p = ScopePicker::open(&named, &active, |_| None);
        assert_eq!(enter(&mut p), (Some(Pick::On(named[1].clone())), true));
        let mut p = ScopePicker::open(&named, &Active::Off, |_| None);
        assert_eq!(enter(&mut p), (Some(Pick::Off), true));
    }

    #[test]
    fn typing_finds_a_name_or_adds_a_typed_scope() {
        let named = named();
        let mut p = ScopePicker::open(&named, &Active::Off, |_| None);
        typed(&mut p, "wor");
        assert_eq!(enter(&mut p).0, Some(Pick::On(named[0].clone())));
        let mut p = ScopePicker::open(&named, &Active::Off, |_| None);
        typed(&mut p, "org:acme");
        let Some(Pick::On(s)) = enter(&mut p).0 else {
            panic!("no typed scope");
        };
        assert!(s.name().is_none() && s.holds("acme/x"));
        // A term a scope does not take: it says why and stays open.
        let mut p = ScopePicker::open(&named, &Active::Off, |_| None);
        typed(&mut p, "author:me");
        assert_eq!(enter(&mut p), (None, false));
        assert!(p.error.as_deref().is_some_and(|e| e.contains("author:me")));
    }
}
