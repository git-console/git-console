//! The `f` picker shared by lists. Its words use the `/` grammar.

use std::cell::RefCell;
use std::rc::Rc;

use crossterm::event::KeyEvent;
use gic_core::filter::{Facets, facet_word};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use super::popup::{Choice, Filter, Look, Memory, Step};
use super::text::clean;
use crate::theme::Theme;

const TITLE: &str = "filter by value";
/// The keys on its bottom border (NEX-259).
const KEYS: &[(&str, &str)] = &[
    ("type", "to find"),
    ("enter", "add or remove"),
    ("esc", "close"),
];
const ROWS: usize = 18;

/// A picker's last choice, shared by every view of one kind (NEX-270):
/// the app keeps it, so a view opened again finds it.
pub type Shared = Rc<RefCell<Memory<String>>>;

#[derive(Default)]
pub struct Picker {
    open: Option<(Facets, Filter)>,
    memory: Shared,
}

/// The picker's rows for what is typed: a value matches by its word or
/// by its note, so a PR is found by its title (NEX-339).
fn rows<'a>(facets: &'a Facets, query: &str) -> Vec<(&'static str, &'a str, usize)> {
    let query = query.to_lowercase();
    facets
        .fields()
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

fn words(facets: &Facets) -> impl Iterator<Item = String> + '_ {
    facets.fields().flat_map(|(field, values)| {
        values
            .iter()
            .map(move |(value, _)| facet_word(field, value))
    })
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
        let at = self
            .memory
            .borrow()
            .find(words(&facets))
            .unwrap_or_default();
        self.open = Some((facets, Filter::at(Choice::at(at))));
    }

    /// Keep the chosen value when a background update changes the rows.
    pub fn refresh(&mut self, facets: Facets, active: &str) {
        let Some((old, filter)) = &mut self.open else {
            return;
        };
        let facets = facets.narrowing(active);
        let before = rows(old, filter.query())
            .get(filter.chosen())
            .map(|(field, value, _)| facet_word(field, value));
        let after = rows(&facets, filter.query());
        if let Some(at) =
            before.and_then(|word| after.iter().position(|(f, v, _)| facet_word(f, v) == word))
        {
            filter.select(at);
        }
        filter.clamp(after.len());
        *old = facets;
    }

    /// The word to toggle when Enter chooses a value. Every close keeps
    /// the value and its place; the typed text is never kept.
    pub fn key(&mut self, key: KeyEvent) -> Option<String> {
        let (facets, mut filter) = self.open.take()?;
        let step = filter.key(key, |q| rows(&facets, q).len());
        match step {
            Step::Open => {
                self.open = Some((facets, filter));
                None
            }
            Step::Closed(row) | Step::Chosen(row) => {
                let word = row.and_then(|i| {
                    rows(&facets, filter.query())
                        .get(i)
                        .map(|(field, value, _)| facet_word(field, value))
                });
                if let Some(word) = &word {
                    let at = words(&facets).position(|w| w == *word).unwrap_or_default();
                    self.memory.borrow_mut().keep(word.clone(), at);
                }
                if matches!(step, Step::Chosen(_)) {
                    word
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
        for (i, (field, value, count)) in rows(facets, filter.query()).into_iter().enumerate() {
            if field != last {
                // A group head in faint capitals (NEX-259, founder
                // 2026-11-02); the term it adds stays as typed.
                let head = field.replace('-', " ").to_uppercase();
                lines.push((Line::styled(format!(" {head}"), theme.faint), None));
                last = field;
            }
            if !near.contains(&i) {
                lines.push((Line::default(), Some(i)));
                continue;
            }
            let mark = if active.contains(&facet_word(field, value)) {
                theme.icons.ok
            } else {
                " "
            };
            let mut spans = vec![
                Span::styled(format!("  {mark} "), theme.good),
                Span::raw(clean(value)),
                Span::styled(format!("  {count}"), theme.muted),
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
                title: TITLE,
                keys: KEYS,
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
