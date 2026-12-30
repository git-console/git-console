//! Diff syntax colour (NEX-72, ADR 0022): syntect with bat's syntaxes
//! (two-face) and the `ansi` theme, so the terminal's own 16 colours apply.
//!
//! A hunk alone is coloured wrongly when it starts inside a block comment
//! or a string (delta #117). So each side of a file is coloured from its
//! first line, and the hunk lines take their colours from there. Runs in a
//! worker, never on the render path.
//!
//! Code never takes the diff's own colours (NEX-155): red and green mark
//! removed and added lines, cyan the hunk header. The theme is changed
//! once, when it loads (`code_colour`).
//!
//! Each run also says what it is (`Role`, NEX-306): a built-in theme
//! colours the roles, as the palette's 16 colours cannot tell a type from
//! a string once green is gone.

use std::cell::Cell;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use syntect::easy::HighlightLines;
use syntect::highlighting::Theme;
use syntect::parsing::{SyntaxReference, SyntaxSet};
use two_face::theme::EmbeddedThemeName;

use crate::diff::{Hunk, LineKind, sides};

/// A file with a line longer than this, in chars, before or in its hunks
/// stays plain: the colour after an uncoloured line is not known (doc 18),
/// and one file never mixes two looks (NEX-155).
pub const LINE_MAX: usize = 400;

/// The time to colour one file; past it the file stays plain. The
/// syntaxes are regular expressions that can go back over a line, and a
/// file is host text: one line of 400 chars built for it took 0.8 s
/// (SystemVerilog, release build), and a file can have 1,300 of them. A
/// file of 512 KB takes about 2 s. A debug build colours many times slower:
/// with the same limit, a test on a busy machine lost its colours (#1030).
pub const COLOUR_MAX: Duration = Duration::from_secs(if cfg!(debug_assertions) { 300 } else { 10 });

/// Palette indexes code never takes (NEX-155): red and green (normal and
/// bright) mark removed and added lines, cyan the hunk header.
pub const DIFF_COLOURS: [u8; 6] = [1, 2, 6, 9, 10, 14];

/// What a run of code is (NEX-306): the roles a built-in theme colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Comment,
    Keyword,
    Function,
    Type,
    /// Strings, numbers and other values.
    Literal,
    /// Parameters, attribute names, escapes and regular expressions.
    Field,
}

impl Role {
    const ALL: [Self; 6] = [
        Self::Comment,
        Self::Keyword,
        Self::Function,
        Self::Type,
        Self::Literal,
        Self::Field,
    ];
}

/// The colour of a run: `index` in the terminal's palette (0–7 normal,
/// 8–15 bright; `None`: the terminal's own text colour), and its `role`
/// for a built-in theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour {
    pub index: Option<u8>,
    pub role: Role,
}

/// Chars `start..end` of a line in colour `colour`. Other chars keep the
/// text colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub start: u32,
    pub end: u32,
    pub colour: Colour,
}

/// The colours of one line; `None` when the line stays plain.
pub type LineColours = Option<Vec<Run>>;

/// `Color::r` of a run in the terminal's own text colour.
const NO_INDEX: u8 = u8::MAX;

/// Loaded on the first use: about 12 ms (doc 23).
static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
static THEME: LazyLock<Theme> = LazyLock::new(|| {
    let mut theme = two_face::theme::extra()
        .get(EmbeddedThemeName::Ansi)
        .clone();
    for item in &mut theme.scopes {
        let scope = item
            .scope
            .selectors
            .first()
            .and_then(|s| s.path.as_slice().first())
            .map(|s| s.build_string())
            .unwrap_or_default();
        // Alpha 0: `r` is a palette index and `g` a role (see
        // `colour_lines`).
        if let Some(c) = item.style.foreground.as_mut().filter(|c| c.a == 0) {
            c.g = code_role(&scope, c.r) as u8;
            c.r = code_colour(&scope, c.r).unwrap_or(NO_INDEX);
        }
    }
    theme
});

/// The colour code in `scope` takes instead of the theme's `index`
/// (NEX-155). Code keeps yellow, blue, magenta and bright black; `None`
/// is the terminal's own colour.
fn code_colour(scope: &str, index: u8) -> Option<u8> {
    let is = |prefix: &str| scope.starts_with(prefix);
    match index {
        // Comments in bright black, as most themes dim them.
        2 | 10 if is("comment") || is("punctuation.definition.comment") => Some(8),
        // Strings, and the rest of the green.
        2 | 10 => Some(3),
        // Tags (JSX, HTML) and links.
        1 | 9 => Some(4),
        // Built-in functions, as other functions.
        6 | 14 if is("support.function") => Some(4),
        6 | 14 if is("constant.character.escape") => Some(5),
        6 | 14 if is("string.regexp") || is("constant.other.color") => Some(3),
        // Labels and parameters.
        6 | 14 => None,
        other => Some(other),
    }
}

/// What code in `scope` is; `index` is the theme's own colour for it. The
/// roles follow Cendre's map: tags as keywords; attribute names, escapes
/// and regular expressions as fields; links as types.
fn code_role(scope: &str, index: u8) -> Role {
    let is = |prefix: &str| scope.starts_with(prefix);
    match index {
        _ if is("comment") || is("punctuation.definition.comment") => Role::Comment,
        _ if is("entity.name.tag") => Role::Keyword,
        _ if is("keyword.other.unit") => Role::Literal,
        _ if is("entity.name.label")
            || is("entity.other.attribute-name")
            || is("string.regexp")
            || is("constant.character.escape") =>
        {
            Role::Field
        }
        _ if is("string.other.link") || is("meta.link") => Role::Type,
        _ if is("string") || is("constant") || is("markup.raw") => Role::Literal,
        2 | 10 => Role::Literal,
        3 | 11 => Role::Type,
        1 | 5 | 9 | 13 => Role::Keyword,
        _ => Role::Function,
    }
}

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
        // The first line of a file without a known name can be the file.
        .or_else(|| {
            let l = first_line?;
            set.find_syntax_by_first_line(&l[..l.floor_char_boundary(LINE_MAX)])
        })?;
    (found.name != set.find_syntax_plain_text().name).then_some(found)
}

/// The colours of every line of each hunk of a file, in order (the lines
/// of `parse_patch`). `new` is the file's text at the head; see
/// `diff::sides` for when it is needed. `Ok(None)`: the file stays plain,
/// because its language is not known or a line could not be coloured
/// (one look per file, NEX-155). An error: `new` does not match the diff.
pub fn colour_file(
    path: &str,
    hunks: &[Hunk],
    new: Option<&str>,
) -> Result<Option<Vec<LineColours>>, String> {
    colour_file_while(path, hunks, new, &|| true)
}

/// As `colour_file`, but stop between lines when the caller has left.
pub(crate) fn colour_file_while(
    path: &str,
    hunks: &[Hunk],
    new: Option<&str>,
    wanted: &dyn Fn() -> bool,
) -> Result<Option<Vec<LineColours>>, String> {
    colour_hunks(path, hunks, new, &timed(path, wanted, COLOUR_MAX))
}

/// `wanted`, for at most `most` from now. When the time ends, the log has
/// the syntax, so a slow one can be found (#1027); never the file's name,
/// which is host text.
fn timed<'a>(
    path: &'a str,
    wanted: &'a dyn Fn() -> bool,
    most: Duration,
) -> impl Fn() -> bool + 'a {
    let until = Instant::now() + most;
    let said = Cell::new(false);
    move || {
        if !wanted() {
            return false;
        }
        let in_time = Instant::now() < until;
        if !in_time && !said.replace(true) {
            let syntax = language(path, None).map_or("found by the first line", |s| &s.name);
            tracing::warn!("a file stays plain: its colours took over {most:?} ({syntax})");
        }
        in_time
    }
}

/// `colour_file_while` with no limit but `wanted`.
fn colour_hunks(
    path: &str,
    hunks: &[Hunk],
    new: Option<&str>,
    wanted: &dyn Fn() -> bool,
) -> Result<Option<Vec<LineColours>>, String> {
    if !wanted() {
        return Ok(None);
    }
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
    let old = colour_lines(syntax, &sides.old, reach(|l| l.old), wanted);
    if !wanted() {
        return Ok(None);
    }
    let new = colour_lines(syntax, &sides.new, reach(|l| l.new), wanted);
    let at = |side: &[LineColours], n: Option<u32>| {
        n.and_then(|n| side.get((n as usize).checked_sub(1)?).cloned())
            .flatten()
    };
    let colours: Vec<LineColours> = lines()
        .map(|l| match l.kind {
            LineKind::Removed => at(&old, l.old),
            LineKind::Context | LineKind::Added => at(&new, l.new),
            LineKind::NoNewline => None,
        })
        .collect();
    // A line without colour (one too long, or after one) would mix two
    // looks in one file: then the whole file stays plain.
    let whole = lines()
        .zip(&colours)
        .all(|(l, c)| l.kind == LineKind::NoNewline || c.is_some());
    Ok(whole.then_some(colours))
}

/// The colours of every line of a whole file (NEX-206): `None` when its
/// language is not known or a line cannot be coloured (one too long, or
/// one after it), so the file keeps one look (NEX-155).
pub fn colour_text(path: &str, lines: &[&str]) -> Option<Vec<LineColours>> {
    colour_text_upto(path, lines, lines.len())
}

/// The colours of the first `upto` lines of a whole file (NEX-247: a
/// patch of patches needs a text only as far as its lines reach). `None`
/// as for `colour_text`, or when the file has fewer lines.
pub fn colour_text_upto(path: &str, lines: &[&str], upto: usize) -> Option<Vec<LineColours>> {
    colour_text_upto_while(path, lines, upto, &|| true)
}

/// As `colour_text_upto`, with a check before each syntax line, for at
/// most `COLOUR_MAX`.
pub(crate) fn colour_text_upto_while(
    path: &str,
    lines: &[&str],
    upto: usize,
    wanted: &dyn Fn() -> bool,
) -> Option<Vec<LineColours>> {
    colour_start(path, lines, upto, &timed(path, wanted, COLOUR_MAX))
}

/// `colour_text_upto_while` with no limit but `wanted`.
fn colour_start(
    path: &str,
    lines: &[&str],
    upto: usize,
    wanted: &dyn Fn() -> bool,
) -> Option<Vec<LineColours>> {
    if !wanted() {
        return None;
    }
    let syntax = language(path, lines.first().copied())?;
    if upto > lines.len() {
        return None;
    }
    let colours = colour_lines(syntax, lines, upto, wanted);
    (colours.len() == upto && colours.iter().all(Option::is_some)).then_some(colours)
}

/// Syntax colour runs of `raw` moved onto the chars of `text`, the line as
/// shown (a tab shows as four chars). `None` if `text` is not `raw`
/// cleaned: then the colours would land on the wrong chars.
pub fn paint(raw: &str, text: &str, runs: &[Run]) -> Option<Vec<(usize, usize, Colour)>> {
    // Most lines: no tab and no dropped char, so each char stays in place.
    let from: Vec<usize> = if !raw.contains('\t') && raw.chars().count() == text.chars().count() {
        (0..raw.chars().count()).collect()
    } else {
        let (shown, from) = crate::text::clean_code_from(raw);
        if shown != text {
            return None;
        }
        from
    };
    let mut out: Vec<(usize, usize, Colour)> = Vec::new();
    // Runs come in order and `from` only grows: one walk (NEX-146).
    let mut runs = runs.iter().peekable();
    for (k, i) in from.into_iter().enumerate() {
        while runs.next_if(|r| r.end as usize <= i).is_some() {}
        let Some(run) = runs.peek().filter(|r| r.start as usize <= i) else {
            continue;
        };
        match out.last_mut() {
            Some(last) if last.1 == k && last.2 == run.colour => last.1 = k + 1,
            _ => out.push((k, k + 1, run.colour)),
        }
    }
    Some(out)
}

/// The colours of `lines[..upto]`, from the first line on.
fn colour_lines(
    syntax: &SyntaxReference,
    lines: &[&str],
    upto: usize,
    wanted: &dyn Fn() -> bool,
) -> Vec<LineColours> {
    let mut h = HighlightLines::new(syntax, &THEME);
    let mut out = Vec::with_capacity(upto.min(lines.len()));
    for line in lines.iter().take(upto) {
        if !wanted() || line.chars().count() > LINE_MAX {
            break;
        }
        // The syntaxes expect each line with its end.
        let with_end = format!("{line}\n");
        let parts = match h.highlight_line(&with_end, &SYNTAXES) {
            Ok(parts) => parts,
            // The error is about the syntax's own rules (#1030); it holds
            // no text of the file.
            Err(e) => {
                tracing::warn!("a file stays plain: {e} ({})", syntax.name);
                break;
            }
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
                let colour = Colour {
                    index: Some(c.r).filter(|i| *i != NO_INDEX),
                    role: Role::ALL[usize::from(c.g)],
                };
                match runs.last_mut() {
                    Some(last) if last.end == at && last.colour == colour => last.end = end,
                    _ => runs.push(Run {
                        start: at,
                        end,
                        colour,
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

    #[test]
    fn cancelled_syntax_stops_between_lines_and_never_returns_partial_colour() {
        let lines = vec!["fn item() {}"; 100];
        let syntax = language("a.rs", lines.first().copied()).unwrap();
        let calls = std::cell::Cell::new(0);
        let wanted = || {
            calls.set(calls.get() + 1);
            calls.get() <= 2
        };
        assert_eq!(colour_lines(syntax, &lines, lines.len(), &wanted).len(), 2);
        assert_eq!(calls.get(), 3, "stop before parsing the third line");
        calls.set(0);
        assert!(colour_text_upto_while("a.rs", &lines, lines.len(), &wanted).is_none());
        assert_eq!(calls.get(), 3);
    }

    /// A file that takes longer than its time stays plain (a hostile line
    /// takes most of a second), and a long first line is not read whole to
    /// find the language.
    #[test]
    fn a_slow_file_stays_plain() {
        let hunks = parse_patch("@@ -1 +1 @@\n-fn a() {}\n+fn b() {}").unwrap();
        let new = Some("fn b() {}\n");
        let file =
            |most| colour_hunks("a.rs", &hunks, new, &timed("a.rs", &|| true, most)).unwrap();
        let text = |most| colour_start("a.rs", &["fn b() {}"], 1, &timed("a.rs", &|| true, most));
        assert!(file(COLOUR_MAX).is_some() && text(COLOUR_MAX).is_some());
        assert!(file(Duration::ZERO).is_none() && text(Duration::ZERO).is_none());

        // Cut at a char's start, before what a longer search would find.
        let shell = |gap: usize| format!("#!{}é bash", " ".repeat(gap));
        assert!(language("run", Some(&shell(0))).is_some());
        assert!(language("run", Some(&shell(LINE_MAX - 3))).is_none());
    }

    /// The colours of `lines` coloured alone, as a hunk-only highlighter
    /// would.
    fn alone(path: &str, lines: &[&str]) -> Vec<LineColours> {
        let syntax = language(path, None).unwrap();
        colour_lines(syntax, lines, lines.len(), &|| true)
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

    /// A long line leaves the whole file plain: its colour state is not
    /// known after it, and one file never mixes two looks (NEX-155).
    #[test]
    fn a_long_line_leaves_the_file_plain() {
        let long = format!("let s = \"{}\";", "x".repeat(LINE_MAX));
        let patch = format!("@@ -0,0 +1,3 @@\n+let a = 1;\n+{long}\n+let b = 2;");
        let hunks = parse_patch(&patch).unwrap();
        assert_eq!(colour_file("a.rs", &hunks, None), Ok(None));
        // At the limit, the file takes colour.
        let fits = format!("let s = \"{}\";", "x".repeat(LINE_MAX - 11));
        let patch = format!("@@ -0,0 +1,3 @@\n+let a = 1;\n+{fits}\n+let b = 2;");
        let hunks = parse_patch(&patch).unwrap();
        assert!(colour_file("a.rs", &hunks, None).unwrap().is_some());
    }

    /// NEX-155: code never takes red or green, which mark removed and
    /// added lines, nor cyan, the hunk header's colour. Checked on the
    /// theme and on real code: comments, strings, JSX tags, escapes.
    #[test]
    fn code_never_takes_the_diff_colours() {
        for item in &THEME.scopes {
            if let Some(c) = item.style.foreground.filter(|c| c.a == 0) {
                assert!(!DIFF_COLOURS.contains(&c.r), "{:?}: {}", item.scope, c.r);
            }
        }
        let samples = [
            (
                "a.go",
                "// A comment.\nfunc f(w int) string {\n\treturn fmt.Sprintf(\"%d\\n\", len(\"x\"))\n}",
            ),
            (
                "a.rs",
                "/* block */\nfn f(area: Rect) -> &'static str {\n    let re = r\"\\d+\"; // note\n    \"text\"\n}",
            ),
            (
                "a.tsx",
                "// A view.\nexport const V = ({ name }: Props) => <div className=\"x\">{`hi ${name}`}</div>;",
            ),
        ];
        for (path, text) in samples {
            let lines: Vec<&str> = text.lines().collect();
            let colours = alone(path, &lines);
            let used: Vec<u8> = colours
                .iter()
                .flatten()
                .flatten()
                .filter_map(|r| r.colour.index)
                .collect();
            assert!(!used.is_empty(), "{path}");
            for c in &used {
                assert!(!DIFF_COLOURS.contains(c), "{path}: colour {c}");
            }
        }
        // Comments in bright black, strings in yellow.
        let go = alone("a.go", &["// A comment.", "var s = \"x\""]);
        assert_eq!(go[0].as_ref().unwrap()[0].colour.index, Some(8));
        let string = go[1].as_ref().unwrap().iter().find(|r| r.start == 8);
        assert_eq!(string.and_then(|r| r.colour.index), Some(3));
    }

    /// NEX-306: each run says what it is, so a built-in theme can tell a
    /// type from a string, though the terminal draws both in yellow. A
    /// parameter has a role and keeps the terminal's own colour.
    #[test]
    fn each_run_says_what_it_is() {
        let lines = [
            "// note",
            "fn call(area: Rect) -> u8 {",
            "    let n = 42; let s = \"a\\n\";",
            "}",
            "struct Rect;",
        ];
        let colours = alone("a.rs", &lines);
        let role_at = |line: usize, text: &str| {
            let at = lines[line].find(text).unwrap() as u32;
            let runs = colours[line].as_ref().unwrap();
            let run = runs.iter().find(|r| r.start <= at && at < r.end);
            run.map(|r| (r.colour.role, r.colour.index))
        };
        assert_eq!(role_at(0, "note"), Some((Role::Comment, Some(8))));
        assert_eq!(role_at(1, "fn"), Some((Role::Keyword, Some(5))));
        assert_eq!(role_at(1, "call"), Some((Role::Function, Some(4))));
        assert_eq!(role_at(1, "area"), Some((Role::Field, None)));
        // Bat's Rust grammar gives a parameter's type no scope.
        assert_eq!(role_at(1, "Rect"), None);
        assert_eq!(role_at(4, "Rect"), Some((Role::Type, Some(3))));
        assert_eq!(role_at(2, "42"), Some((Role::Literal, Some(3))));
        assert_eq!(role_at(2, "a"), Some((Role::Literal, Some(3))));
        assert_eq!(role_at(2, "\\n"), Some((Role::Field, Some(5))));
    }

    /// The header of `THIRD-PARTY-NOTICES-SYNTAXES.md`; two-face's own
    /// listing follows it.
    const SYNTAX_NOTICES_HEAD: &str = "\
# Third-party notices: syntaxes and themes

<!-- Generated by the test `syntax::tests::the_syntax_notices_are_current`
in crates/core from two-face's listing (ADR 0042). Do not edit this file:
run `UPDATE_NOTICES=1 cargo test -p gic-core --lib syntax::tests`. -->

Git Console colours code in diffs with the syntax definitions and themes of the
bat project, which the two-face crate puts into the binary. This file
gives the licences and copyright notices of the definitions and themes
whose licences ask for them. The licence of two-face itself is in
THIRD-PARTY-NOTICES.md.

";

    /// The syntaxes and themes in the binary (`two_face::syntax::extra_*`,
    /// `two_face::theme::extra`) carry their own licences (ADR 0042), and
    /// cargo-about sees only two-face's. The release archives carry this
    /// file; it must follow two-face's listing, which changes with a
    /// two-face update.
    #[test]
    fn the_syntax_notices_are_current() {
        // Some licence files have CRLF line ends; git stores LF
        // (.gitattributes), as for THIRD-PARTY-NOTICES.md.
        let listing = two_face::acknowledgement::listing().to_md();
        let now = format!("{SYNTAX_NOTICES_HEAD}{}", listing.replace("\r\n", "\n"));
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../THIRD-PARTY-NOTICES-SYNTAXES.md");
        let before = std::fs::read_to_string(&path).unwrap_or_default();
        if before != now {
            if std::env::var_os("UPDATE_NOTICES").is_some() {
                std::fs::write(&path, &now).unwrap();
            } else {
                panic!(
                    "THIRD-PARTY-NOTICES-SYNTAXES.md is not current: run `UPDATE_NOTICES=1 \
                     cargo test -p gic-core --lib syntax::tests` and commit the file"
                );
            }
        }
    }
}
