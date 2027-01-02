//! The `f` picker shared by lists. Its words use the `/` grammar.

use std::cell::RefCell;
use std::rc::Rc;

use crossterm::event::{KeyCode, KeyEvent};
use gic_core::filter::{Facets, facet_word};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use super::popup::{Choice, Filter, Look, Memory, Step};
use super::text::clean;
use crate::theme::Theme;

const TITLE: &str = "filter by value";
const HIDE_TITLE: &str = "hide by value";
/// The keys on its bottom border (NEX-259).
const KEYS: &[(&str, &str)] = &[
    ("type", "to find"),
    ("enter", "add or remove"),
    ("tab", "hide"),
    ("esc", "close"),
];
const HIDE_KEYS: &[(&str, &str)] = &[
    ("type", "to find"),
    ("enter", "add or remove"),
    ("tab", "keep"),
    ("esc", "close"),
];
const ROWS: usize = 18;

/// A picker's last choice, shared by every view of one kind (NEX-270):
/// the app keeps it, so a view opened again finds it.
pub type Shared = Rc<RefCell<Memory<String>>>;

#[derive(Default)]
pub struct Picker {
    open: Option<(Facets, Filter)>,
    /// Tab: the rows hide their value (`-is:bot`) and count what stays
    /// (NEX-455). Each opening starts with the words that keep.
    hide: bool,
    memory: Shared,
}

/// The picker's rows for what is typed: a value matches by its word or
/// by its note, so a PR is found by its title (NEX-339). `hide`: with
/// the count that stays without the value (NEX-455).
fn rows<'a>(facets: &'a Facets, query: &str, hide: bool) -> Vec<(&'static str, &'a str, usize)> {
    let query = query.to_lowercase();
    facets
        .side(hide)
        .flat_map(|(field, values)| {
            values
                .iter()
                .map(move |(value, n)| (field, value.as_str(), *n))
        })
        .filter(|(field, value, _)| {
            query.is_empty()
                || format!("{field}:{value}").to_lowercase().contains(&query)
                || facets
                    .note(field, value)
                    .is_some_and(|note| note.to_lowercase().contains(&query))
        })
        .collect()
}

/// The word that a row adds or removes.
fn word_of(field: &str, value: &str, hide: bool) -> String {
    signed(facet_word(field, value), hide)
}

fn signed(word: String, hide: bool) -> String {
    if hide { format!("-{word}") } else { word }
}

/// The words of the rows the picker opens with.
fn words(facets: &Facets) -> impl Iterator<Item = String> + '_ {
    rows(facets, "", false)
        .into_iter()
        .map(|(field, value, _)| facet_word(field, value))
}

impl Picker {
    /// Keep the choice in `memory`, the app's for this kind of view.
    pub fn share(&mut self, memory: &Shared) {
        self.memory = Rc::clone(memory);
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Open on `facets`, without the values that narrow nothing, except
    /// those in `active`, the `/` text (NEX-399).
    pub fn open(&mut self, facets: Facets, active: &str) {
        let facets = facets.narrowing(active);
        self.hide = false;
        let at = self
            .memory
            .borrow()
            .find(words(&facets))
            .unwrap_or_default();
        self.open = Some((facets, Filter::at(Choice::at(at))));
    }

    /// Keep the chosen value when a background update changes the rows.
    pub fn refresh(&mut self, facets: Facets, active: &str) {
        let hide = self.hide;
        self.show(Some(facets.narrowing(active)), hide);
    }

    /// Show `facets` (`None`: the same), to keep or to `hide` a value; the
    /// chosen value stays chosen.
    fn show(&mut self, facets: Option<Facets>, hide: bool) {
        let was = std::mem::replace(&mut self.hide, hide);
        let Some((old, filter)) = &mut self.open else {
            return;
        };
        let before = rows(old, filter.query(), was)
            .get(filter.chosen())
            .map(|(field, value, _)| facet_word(field, value));
        if let Some(facets) = facets {
            *old = facets;
        }
        let after = rows(old, filter.query(), hide);
        if let Some(at) =
            before.and_then(|word| after.iter().position(|(f, v, _)| facet_word(f, v) == word))
        {
            filter.select(at);
        }
        filter.clamp(after.len());
    }

    /// The word to toggle when Enter chooses a value. Every close keeps
    /// the value and its place; the typed text is never kept.
    pub fn key(&mut self, key: KeyEvent) -> Option<String> {
        if key.code == KeyCode::Tab {
            let hide = !self.hide;
            self.show(None, hide);
            return None;
        }
        let hide = self.hide;
        let (facets, mut filter) = self.open.take()?;
        let step = filter.key(key, |q| rows(&facets, q, hide).len());
        match step {
            Step::Open => {
                self.open = Some((facets, filter));
                None
            }
            Step::Closed(row) | Step::Chosen(row) => {
                let word = row.and_then(|i| {
                    rows(&facets, filter.query(), hide)
                        .get(i)
                        .map(|(field, value, _)| facet_word(field, value))
                });
                if let Some(word) = &word {
                    let at = words(&facets).position(|w| w == *word).unwrap_or_default();
                    self.memory.borrow_mut().keep(word.clone(), at);
                }
                if matches!(step, Step::Chosen(_)) {
                    word.map(|w| signed(w, hide))
                } else {
                    None
                }
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        if let Some((_, filter)) = &mut self.open {
            filter.paste(text);
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme, active: &str) {
        let Some((facets, filter)) = &self.open else {
            return;
        };
        let active: Vec<_> = gic_core::filter::words(active)
            .iter()
            .map(|w| gic_core::filter::quote(w))
            .collect();
        let mut lines = Vec::new();
        let mut last = "";
        // Format only rows that can show.
        // Empty rows keep the full list's scroll positions and headings.
        let near = filter.chosen().saturating_sub(ROWS)..filter.chosen() + ROWS;
        for (i, (field, value, count)) in rows(facets, filter.query(), self.hide)
            .into_iter()
            .enumerate()
        {
            if field != last {
                // A group head in muted capitals (NEX-259, founder
                // 2026-11-02); the term it adds stays as typed.
                let head = field.replace('-', " ").to_uppercase();
                lines.push((Line::styled(format!(" {head}"), theme.head()), None));
                last = field;
            }
            if !near.contains(&i) {
                lines.push((Line::default(), Some(i)));
                continue;
            }
            let mark = if active.contains(&word_of(field, value, self.hide)) {
                theme.icons.ok
            } else {
                " "
            };
            let mut spans = vec![
                Span::styled(format!("  {mark} "), theme.good),
                Span::raw(format!(
                    "{}{}",
                    if self.hide { "-" } else { "" },
                    clean(value)
                )),
                Span::styled(
                    format!("  {count}{}", if self.hide { " stay" } else { "" }),
                    theme.muted,
                ),
            ];
            // A PR's title after its count (NEX-339); the popup cuts it.
            if let Some(note) = facets.note(field, value) {
                spans.push(Span::styled(format!("  {}", clean(note)), theme.muted));
            }
            lines.push((Line::from(spans), Some(i)));
        }
        filter.render(
            frame,
            area,
            theme,
            &Look {
                title: if self.hide { HIDE_TITLE } else { TITLE },
                keys: if self.hide { HIDE_KEYS } else { KEYS },
                prefix: " f ",
                max_width: 72,
                max_rows: ROWS,
                empty: " Nothing to filter by.",
                column: 0,
            },
            lines,
        );
    }
}
