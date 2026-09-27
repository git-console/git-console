//! Diff syntax colour (NEX-72, ADR 0022): syntect with bat's syntaxes
//! (two-face) and the `ansi` theme, so the terminal's own 16 colours apply.
//!
//! A hunk alone is coloured wrongly when it starts inside a block comment
//! or a string (delta #117). So each side of a file is coloured from its
//! first line, and the hunk lines take their colours from there. Runs in a
//! worker, never on the render path.

use std::sync::LazyLock;

use syntect::easy::HighlightLines;
use syntect::highlighting::Theme;
use syntect::parsing::{SyntaxReference, SyntaxSet};
use two_face::theme::EmbeddedThemeName;

use crate::diff::{Hunk, LineKind, sides};

/// Lines longer than this, in chars, stay plain, and so does the rest of
/// their side: the colour after an uncoloured line is not known (doc 18).
pub const LINE_MAX: usize = 400;

/// Chars `start..end` of a line in colour `colour`, an index into the
/// terminal's palette (0–7 normal, 8–15 bright). Other chars keep the
/// terminal's own colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub start: u32,
    pub end: u32,
    pub colour: u8,
}

/// The colours of one line; `None` when the line stays plain.
pub type LineColours = Option<Vec<Run>>;

/// Loaded on the first use: about 12 ms (doc 23).
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
static THEME: LazyLock<Theme> = LazyLock::new(|| {
    two_face::theme::extra()
        .get(EmbeddedThemeName::Ansi)
        .clone()
});

/// The language of a file, by its name, its extension, then its first line
/// (`#!/bin/sh`). `None` for plain text.
fn language(path: &str, first_line: Option<&str>) -> Option<&'static SyntaxReference> {
    let set = &*SYNTAXES;
    let name = path.rsplit('/').next().unwrap_or(path);
    let found = set
        .find_syntax_by_extension(name)
        .or_else(|| {
            name.rsplit_once('.')
                .and_then(|(_, ext)| set.find_syntax_by_extension(ext))
        })
        .or_else(|| first_line.and_then(|l| set.find_syntax_by_first_line(l)))?;
    (found.name != set.find_syntax_plain_text().name).then_some(found)
}

/// The colours of every line of each hunk of a file, in order (the lines
/// of `parse_patch`). `new` is the file's text at the head; see
/// `diff::sides` for when it is needed. `Ok(None)`: no known language, so
/// the file stays plain. An error: `new` does not match the diff.
pub fn colour_file(
    path: &str,
    hunks: &[Hunk],
    new: Option<&str>,
) -> Result<Option<Vec<LineColours>>, String> {
    let sides = sides(hunks, new)?;
    let first = sides.new.first().or(sides.old.first()).copied();
    let Some(syntax) = language(path, first) else {
        return Ok(None);
    };
    let lines = || hunks.iter().flat_map(|h| &h.lines);
    // Colour each side only as far as the hunks reach.
    let reach = |pick: fn(&crate::diff::DiffLine) -> Option<u32>| {
        lines().filter_map(pick).max().map_or(0, |n| n as usize)
    };
    let old = colour_lines(syntax, &sides.old, reach(|l| l.old));
    let new = colour_lines(syntax, &sides.new, reach(|l| l.new));
    let at = |side: &[LineColours], n: Option<u32>| {
        n.and_then(|n| side.get((n as usize).checked_sub(1)?).cloned())
            .flatten()
    };
    Ok(Some(
        lines()
            .map(|l| match l.kind {
                LineKind::Removed => at(&old, l.old),
                LineKind::Context | LineKind::Added => at(&new, l.new),
                LineKind::NoNewline => None,
            })
            .collect(),
    ))
}

/// The colours of `lines[..upto]`, from the first line on.
fn colour_lines(syntax: &SyntaxReference, lines: &[&str], upto: usize) -> Vec<LineColours> {
    let mut h = HighlightLines::new(syntax, &THEME);
    let mut out = Vec::with_capacity(upto.min(lines.len()));
    for line in lines.iter().take(upto) {
        if line.chars().count() > LINE_MAX {
            break;
        }
        // The syntaxes expect each line with its end.
        let with_end = format!("{line}\n");
        let Ok(parts) = h.highlight_line(&with_end, &SYNTAXES) else {
            break;
        };
        let mut runs: Vec<Run> = Vec::new();
        let mut at = 0u32;
        for (style, text) in parts {
            let text = text.strip_suffix('\n').unwrap_or(text);
            let len = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
            let end = at.saturating_add(len);
            // The ansi theme keeps a palette index in `r` when alpha is 0;
            // alpha 1 is the terminal's default colour (bat's convention).
            let c = style.foreground;
            if c.a == 0 && len > 0 {
                match runs.last_mut() {
                    Some(last) if last.end == at && last.colour == c.r => last.end = end,
                    _ => runs.push(Run {
                        start: at,
                        end,
                        colour: c.r,
                    }),
                }
            }
            at = end;
        }
        out.push(Some(runs));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::parse_patch;

    /// The colours of `lines` coloured alone, as a hunk-only highlighter
    /// would.
    fn alone(path: &str, lines: &[&str]) -> Vec<LineColours> {
        let syntax = language(path, None).unwrap();
        colour_lines(syntax, lines, lines.len())
    }

    /// NEX-72, done-when: a hunk that starts inside a block comment, or
    /// inside a raw string, takes the colours of the whole file. Coloured
    /// alone, the same lines come out wrong.
    #[test]
    fn a_hunk_inside_a_comment_or_string_takes_the_files_colours() {
        let cases = [
            (
                "src/lib.rs",
                "/* a comment that\nspans lines\nfn not_code() {}\nstill comment */\nfn f() {}\n",
                // The hunk starts at line 3, inside the comment.
                "@@ -3,2 +3,2 @@\n-fn not_code() {}\n+fn not_code(x: u8) {}\n still comment */",
            ),
            (
                "src/lib.rs",
                "let s = r#\"\nraw text\nlet x = 1;\n\"#;\nlet y = 2;\n",
                "@@ -3,1 +3,1 @@\n-let x = 1;\n+let x = 2;",
            ),
        ];
        for (path, old_text, patch) in cases {
            let hunks = parse_patch(patch).unwrap();
            // The new text: the old one with the hunk applied.
            let old_lines: Vec<&str> = old_text.lines().collect();
            let removed: Vec<&str> = hunks[0]
                .lines
                .iter()
                .filter(|l| l.kind == LineKind::Removed)
                .map(|l| l.text.as_str())
                .collect();
            let added: Vec<&str> = hunks[0]
                .lines
                .iter()
                .filter(|l| l.kind == LineKind::Added)
                .map(|l| l.text.as_str())
                .collect();
            let new_text = old_text.replacen(&removed.join("\n"), &added.join("\n"), 1);
            let new_lines: Vec<&str> = new_text.lines().collect();
            let got = colour_file(path, &hunks, Some(&new_text)).unwrap().unwrap();
            let whole_old = alone(path, &old_lines);
            let whole_new = alone(path, &new_lines);
            let want: Vec<LineColours> = hunks[0]
                .lines
                .iter()
                .map(|l| match l.kind {
                    LineKind::Removed => whole_old[l.old.unwrap() as usize - 1].clone(),
                    _ => whole_new[l.new.unwrap() as usize - 1].clone(),
                })
                .collect();
            assert_eq!(got, want, "{path}: {patch}");
            // The hunk alone differs: that is the bug this avoids.
            let hunk_only: Vec<&str> = hunks[0].lines.iter().map(|l| l.text.as_str()).collect();
            assert_ne!(alone(path, &hunk_only), want, "{patch}");
        }
    }

    #[test]
    fn plain_text_and_unknown_files_stay_plain() {
        let hunks = parse_patch("@@ -0,0 +1,1 @@\n+hello").unwrap();
        assert_eq!(colour_file("notes.unknownext", &hunks, None), Ok(None));
        assert_eq!(colour_file("LICENSE", &hunks, None), Ok(None));
        // By the first line when the name says nothing.
        let hunks = parse_patch("@@ -0,0 +1,2 @@\n+#!/bin/sh\n+echo hi").unwrap();
        assert!(colour_file("script/run", &hunks, None).unwrap().is_some());
    }

    /// A long line leaves the rest of its side plain: its colour state is
    /// not known after it.
    #[test]
    fn after_a_long_line_the_side_stays_plain() {
        let long = format!("let s = \"{}\";", "x".repeat(LINE_MAX));
        let patch = format!("@@ -0,0 +1,3 @@\n+let a = 1;\n+{long}\n+let b = 2;");
        let hunks = parse_patch(&patch).unwrap();
        let got = colour_file("a.rs", &hunks, None).unwrap().unwrap();
        assert!(got[0].as_ref().is_some_and(|r| !r.is_empty()));
        assert_eq!(got[1..], [None, None]);
    }
}
