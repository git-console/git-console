//! The facet count as it was before #845, kept for tests only: the
//! test `facets_count_as_the_reference_does` compares the new count with
//! it on many generated rows.

use std::borrow::Cow;

use super::{Facets, Fields, Kind, Needle, needles, picker_offers, writable};

/// The rows' facets, counted the old way.
pub(super) fn for_rows<'a, R: Fields + 'a>(
    rows: impl IntoIterator<Item = &'a R>,
    now_ms: i64,
) -> Facets {
    let rows: Vec<_> = rows.into_iter().collect();
    let keep: Vec<_> = R::FIELDS
        .iter()
        .map(|field| {
            let counts = match field.kind {
                Kind::Text => text_facets(&rows, field.name),
                Kind::Values(values) => values
                    .iter()
                    .filter(|value| picker_offers::<R>(field.name, value))
                    .filter_map(|value| {
                        let count = rows
                            .iter()
                            .filter(|r| r.value(field.name, value, now_ms) == Some(true))
                            .count();
                        (count > 0).then(|| ((*value).to_owned(), count))
                    })
                    .collect(),
            };
            (field.name, counts)
        })
        .collect();
    Facets {
        hide: R::FIELDS
            .iter()
            .zip(&keep)
            .map(|(field, (name, values))| {
                let stay = |value: &str| match field.kind {
                    Kind::Text => {
                        let word = &needles(value)[0];
                        rows.iter().filter(|r| r.lacks(name, word)).count()
                    }
                    Kind::Values(_) => rows
                        .iter()
                        .filter(|r| r.lacks_value(name, value, now_ms))
                        .count(),
                };
                let values = values.iter().map(|(v, _)| (v.clone(), stay(v)));
                (*name, values.collect())
            })
            .collect(),
        keep,
        notes: R::FIELDS
            .iter()
            .filter(|field| field.kind == Kind::Text)
            .map(|field| (field.name, text_notes(&rows, field.name)))
            .filter(|(_, notes)| !notes.is_empty())
            .collect(),
        all: rows.len(),
    }
}

fn text_notes<R: Fields>(rows: &[&R], field: &str) -> std::collections::HashMap<String, String> {
    let mut notes: std::collections::HashMap<String, Vec<&str>> = Default::default();
    let mut texts = Vec::new();
    for r in rows {
        let Some(note) = r.facet_note(field).filter(|n| !n.is_empty()) else {
            continue;
        };
        r.facet_texts(field, &mut texts);
        // A group gives its value once per event.
        if let Some(value) = texts.first().filter(|v| texts.iter().all(|t| t == *v)) {
            let seen = notes.entry(value.to_string()).or_default();
            if !seen.contains(&note) {
                seen.push(note);
            }
        }
        texts.clear();
    }
    notes
        .into_iter()
        .map(|(value, seen)| (value, seen.join(" · ")))
        .collect()
}

fn text_facets<R: Fields>(rows: &[&R], field: &str) -> Vec<(String, usize)> {
    let mut exact: std::collections::HashMap<Cow<'_, str>, Vec<usize>> = Default::default();
    let mut texts = Vec::new();
    for (row, r) in rows.iter().enumerate() {
        r.facet_texts(field, &mut texts);
        for value in texts.drain(..) {
            exact.entry(value).or_default().push(row);
        }
    }
    let (values, rows_of): (Vec<_>, Vec<_>) = exact.into_iter().unzip();
    let distinct: Vec<_> = values
        .iter()
        .map(|v| (v.as_ref(), v.to_lowercase()))
        .collect();
    let mut counted = vec![usize::MAX; rows.len()];
    let held = match field {
        // Unlike other text fields, `pr:` matches the whole number
        // (`pr_is`).
        "pr" => (0..distinct.len()).map(|i| vec![i]).collect(),
        // A stored repo is a full name, and `org:` takes the owner whole
        // (NEX-269), as `check:` takes a check's name (NEX-316): the word
        // written keeps only rows with that value.
        "repo" | "org" | "check" => whole_holders(&distinct),
        _ => holders(&distinct),
    };
    let mut out = held
        .into_iter()
        .enumerate()
        .filter(|(i, _)| writable(distinct[*i].0))
        .map(|(i, held)| {
            let mut count = 0;
            for row in held.iter().flat_map(|&j| &rows_of[j]) {
                if counted[*row] != i {
                    counted[*row] = i;
                    count += 1;
                }
            }
            (distinct[i].0.to_owned(), count)
        })
        .collect::<Vec<_>>();
    order(&mut out);
    out
}

fn whole_holders(values: &[(&str, String)]) -> Vec<Vec<usize>> {
    use std::collections::HashMap;
    let needles: Vec<Option<Needle>> = values
        .iter()
        .map(|(v, _)| writable(v).then(|| needle(v)))
        .collect();
    let mut by_text: HashMap<(&str, bool), Vec<usize>> = HashMap::new();
    for (i, n) in needles.iter().enumerate() {
        if let Some(n) = n {
            by_text
                .entry((n.text.as_str(), n.case_sensitive))
                .or_default()
                .push(i);
        }
    }
    let mut out = vec![Vec::new(); values.len()];
    for (j, (w, low)) in values.iter().enumerate() {
        for key in [(*w, true), (low.as_str(), false)] {
            for &i in by_text.get(&key).into_iter().flatten() {
                out[i].push(j);
            }
        }
    }
    out
}

fn holders(values: &[(&str, String)]) -> Vec<Vec<usize>> {
    use std::collections::HashMap;
    let needles: Vec<Option<Needle>> = values
        .iter()
        .map(|(v, _)| writable(v).then(|| needle(v)))
        .collect();
    let d = values.len();
    let parts: usize = values
        .iter()
        .map(|(v, _)| {
            let l = v.chars().count();
            l * (l + 1)
        })
        .sum();
    if d.saturating_mul(d) <= parts {
        return needles
            .iter()
            .map(|n| match n {
                None => Vec::new(),
                Some(n) => (0..d)
                    .filter(|&j| n.has_lower(values[j].0, &values[j].1))
                    .collect(),
            })
            .collect();
    }
    let mut by_text: HashMap<(&str, bool), Vec<usize>> = HashMap::new();
    let mut lengths: [Vec<usize>; 2] = Default::default();
    for (i, n) in needles.iter().enumerate() {
        if let Some(n) = n {
            lengths[usize::from(n.case_sensitive)].push(n.text.len());
            by_text
                .entry((n.text.as_str(), n.case_sensitive))
                .or_default()
                .push(i);
        }
    }
    for sizes in &mut lengths {
        sizes.sort_unstable();
        sizes.dedup();
    }
    let mut out = vec![Vec::new(); d];
    for (j, (w, low)) in values.iter().enumerate() {
        let mut seen: Vec<usize> = Vec::new();
        // A needle with an upper-case letter matches case; others match
        // the lower-case text. Try only the byte lengths held by needles:
        // other parts cannot match. `get` keeps UTF-8 boundaries intact.
        for (text, case_sensitive) in [(*w, true), (low.as_str(), false)] {
            let sizes = &lengths[usize::from(case_sensitive)];
            for (from, _) in text.char_indices() {
                for &size in sizes {
                    let to = from + size;
                    if to > text.len() {
                        break;
                    }
                    if let Some(part) = text.get(from..to)
                        && let Some(found) = by_text.get(&(part, case_sensitive))
                    {
                        for &i in found {
                            if !seen.contains(&i) {
                                seen.push(i);
                                out[i].push(j);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// The needle that `field:v` parses to.
fn needle(v: &str) -> Needle {
    needles(v).pop().expect("a writable value has one choice")
}

/// The most rows first, then by name.
fn order(v: &mut [(String, usize)]) {
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
}
