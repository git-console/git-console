//! A PR's description on screen (NEX-161): core's lines (`ngt_core::
//! markdown`), styled, folded and wrapped. Text lines wrap under their
//! lead (list bullets, quote marks); code lines never wrap and end in an
//! ellipsis when cut. A closed fold shows one line that says what it
//! hides; `full` opens every fold. A code line that held hidden
//! characters has the diff's mark before it, and its block a line that
//! counts them (NEX-243).

use ngt_core::markdown::{Doc, FoldKind, Kind, Mark, hidden_words};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::text::{width, wrap_line};
use crate::theme::Theme;

/// What the description shows at a width.
#[derive(Debug, Default)]
pub struct Shown {
    pub rows: Vec<Line<'static>>,
    /// Lines of the description after the cut, folded or not: 0 when the
    /// rows reach its end.
    pub left: usize,
}

fn style(mark: Mark, t: &Theme) -> Style {
    match mark {
        Mark::Plain => Style::new(),
        Mark::Strong | Mark::Heading => t.title,
        Mark::Emphasis => Style::new().add_modifier(Modifier::ITALIC),
        Mark::Struck => Style::new().add_modifier(Modifier::CROSSED_OUT),
        Mark::Link => Style::new().add_modifier(Modifier::UNDERLINED),
        Mark::Code | Mark::Dim | Mark::Comment => t.muted,
    }
}

/// `text` cut to `room` cells, with an ellipsis when cut.
fn clip(text: &str, room: usize, t: &Theme) -> (String, bool) {
    if width(text) <= room {
        return (text.to_owned(), false);
    }
    let room = room.saturating_sub(width(t.icons.ellipsis));
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = width(c.encode_utf8(&mut [0; 4]));
        if used + w > room {
            break;
        }
        out.push(c);
        used += w;
    }
    (out, true)
}

/// The rows of `doc` at `cols`, at most `max` rows (`None`: all). Folded
/// (`full` false), a closed fold shows its header only.
pub fn rows(doc: &Doc, cols: usize, full: bool, max: Option<usize>, t: &Theme) -> Shown {
    let mut out: Vec<Line<'static>> = Vec::new();
    let skip = repeated_label(doc);
    let mut flagged = false;
    for (i, l) in doc.lines.iter().enumerate().skip(skip) {
        if !full && l.hidden_by.is_some() {
            continue;
        }
        let room_rows = match max {
            Some(m) if out.len() >= m => {
                return Shown {
                    rows: out,
                    left: doc.lines.len() - i,
                };
            }
            Some(m) => Some(m - out.len()),
            None => None,
        };
        // Code lines after a `Kind::Hidden` line are its block's.
        flagged &= l.kind == Kind::Code;
        let lead = format!(" {}", l.lead);
        let hang = format!(" {}", l.hang);
        let room = cols.saturating_sub(width(&lead)).max(1);
        let text: Line<'static> = match l.kind {
            Kind::Code => {
                let raw: String = l.spans.iter().map(|s| s.text.as_str()).collect();
                let mut spans = vec![Span::raw(lead)];
                let mut room = room;
                // A block that holds hidden characters has a gutter: the
                // diff's mark on each line that held some (NEX-243).
                if flagged {
                    spans.push(if l.hidden > 0 {
                        Span::styled(t.icons.hidden, t.notable)
                    } else {
                        Span::raw(" ")
                    });
                    spans.push(Span::raw(" "));
                    room = room.saturating_sub(2).max(1);
                }
                let (shown, cut) = clip(&raw, room, t);
                spans.push(Span::styled(shown, t.muted));
                if cut {
                    spans.push(Span::styled(t.icons.ellipsis, t.muted));
                }
                out.push(Line::from(spans));
                continue;
            }
            Kind::Hidden { chars, suggestion } => {
                flagged = true;
                // A suggestion is code GitHub commits as it is: louder.
                let mut look = t.notable;
                if suggestion {
                    look = look.add_modifier(Modifier::BOLD);
                }
                let room = room.saturating_sub(2).max(1);
                let (words, _) = clip(&hidden_words(chars, suggestion), room, t);
                out.push(Line::from(vec![
                    Span::raw(lead),
                    Span::styled(t.icons.hidden, t.notable),
                    Span::raw(" "),
                    Span::styled(words, look),
                ]));
                continue;
            }
            Kind::Rule => {
                let rule = t.icons.rule.repeat(room.min(40));
                out.push(Line::from(vec![
                    Span::raw(lead),
                    Span::styled(rule, t.muted),
                ]));
                continue;
            }
            Kind::Fold(n) => {
                let f = &doc.folds[n];
                let open = full || f.open;
                let glyph = if open {
                    t.icons.unfolded
                } else {
                    t.icons.folded
                };
                let (name, look) = match f.kind {
                    FoldKind::Details if f.summary.is_empty() => ("Details".to_owned(), t.title),
                    FoldKind::Details => (f.summary.clone(), t.title),
                    FoldKind::Comment => ("hidden comment".to_owned(), t.muted),
                };
                let mut spans = vec![
                    Span::styled(glyph, t.muted),
                    Span::raw(" "),
                    Span::styled(name, look),
                ];
                if !open {
                    let n = f.lines;
                    spans.push(Span::styled(
                        format!(" ({n} {})", if n == 1 { "line" } else { "lines" }),
                        t.muted,
                    ));
                }
                Line::from(spans)
            }
            Kind::Text => Line::from(
                l.spans
                    .iter()
                    .map(|s| match (s.mark, full) {
                        (Mark::Comment, false) => Span::styled("[hidden comment]", t.muted),
                        (Mark::Comment, true) => {
                            Span::styled(format!("<!-- {} -->", s.text), t.muted)
                        }
                        _ => Span::styled(s.text.clone(), style(s.mark, t)),
                    })
                    .collect::<Vec<_>>(),
            ),
        };
        // Only the rows that can show are wrapped: a 64 KB line wraps
        // into a dozen rows, not a thousand (frame budget).
        let text = match room_rows {
            Some(r) => clip_chars(&text, (r + 1) * (room + 1) * 2),
            None => text,
        };
        let wrapped = wrap_line(&text, room);
        for (k, mut row) in wrapped.into_iter().enumerate() {
            let pre = if k == 0 { lead.clone() } else { hang.clone() };
            row.spans.insert(0, Span::raw(pre));
            out.push(row);
        }
        if let Some(m) = max
            && out.len() > m
        {
            out.truncate(m);
            return Shown {
                rows: out,
                left: doc.lines.len() - i,
            };
        }
    }
    Shown { rows: out, left: 0 }
}

/// `line` with at most `n` chars.
fn clip_chars(line: &Line<'static>, n: usize) -> Line<'static> {
    let mut left = n;
    let mut spans = Vec::new();
    for s in &line.spans {
        if left == 0 {
            break;
        }
        let count = s.content.chars().count();
        if count <= left {
            spans.push(s.clone());
            left -= count;
        } else {
            let text: String = s.content.chars().take(left).collect();
            spans.push(Span::styled(text, s.style));
            left = 0;
        }
    }
    Line::from(spans)
}

/// How many first lines say only what the view's own label says: a body
/// that starts with a "Description" heading (PR templates do), and the
/// blank lines after it (NEX-194). The view draws that label already.
/// The doc itself keeps the lines, so its folds stay as they are.
fn repeated_label(doc: &Doc) -> usize {
    let Some(first) = doc.lines.first() else {
        return 0;
    };
    let text: String = first.spans.iter().map(|s| s.text.as_str()).collect();
    let label = matches!(first.kind, Kind::Text)
        && first.hidden_by.is_none()
        && !first.spans.is_empty()
        && first.spans.iter().all(|s| s.mark == Mark::Heading)
        && text
            .trim()
            .trim_end_matches(':')
            .eq_ignore_ascii_case("description");
    if !label {
        return 0;
    }
    1 + doc.lines[1..].iter().take_while(|l| l.is_blank()).count()
}
