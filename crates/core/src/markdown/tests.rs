use super::*;

/// The lines as plain text: a fold's header as `[fold …]`; an inline
/// comment as `[comment: …]`. `folded`: without the lines folds hide.
fn plain(doc: &Doc, folded: bool) -> Vec<String> {
    doc.lines
        .iter()
        .filter(|l| !folded || l.hidden_by.is_none())
        .map(|l| {
            let text: String = match l.kind {
                Kind::Fold(n) => {
                    let f = &doc.folds[n];
                    format!(
                        "[fold {:?} {:?} open={} lines={}]",
                        f.kind, f.summary, f.open, f.lines
                    )
                }
                Kind::Rule => "---".into(),
                _ => l
                    .spans
                    .iter()
                    .map(|s| match s.mark {
                        Mark::Comment => format!("[comment: {}]", s.text),
                        _ => s.text.clone(),
                    })
                    .collect(),
            };
            format!("{}{text}", l.lead)
        })
        .collect()
}

#[test]
fn an_html_comment_is_a_closed_fold_that_keeps_its_text() {
    let doc =
        Doc::parse("<!--\nThank you for your PR.\nFill in the form.\n-->\n\n## Summary\nIt works.");
    assert_eq!(
        plain(&doc, true),
        [
            "[fold Comment \"\" open=false lines=2]",
            "",
            "Summary",
            "",
            "It works.",
        ]
    );
    // Nothing is dropped: the comment's text is in the fold.
    assert_eq!(
        plain(&doc, false)[1..3],
        ["  Thank you for your PR.", "  Fill in the form."]
    );
    assert_eq!(doc.lines[1].hidden_by, Some(0));
    assert!(doc.has_folds());
    let heading = doc
        .lines
        .iter()
        .find(|l| l.spans.iter().any(|s| s.text == "Summary"));
    assert_eq!(heading.unwrap().spans[0].mark, Mark::Heading);
}

#[test]
fn a_comment_inside_a_line_is_marked_where_it_was() {
    let doc = Doc::parse("Fixes #12 <!-- the issue --> today.");
    assert_eq!(
        plain(&doc, false),
        ["Fixes #12 [comment: the issue] today."]
    );
    assert!(doc.has_folds());
}

#[test]
fn details_fold_to_their_summary_and_open_stays_open() {
    let body = "<details>\n<summary>Logs <b>here</b></summary>\n\n```\nline 1\nline 2\n```\n\n</details>\n\n<details open><summary>Shown</summary>\n\nVisible.\n\n</details>\nAfter.";
    let doc = Doc::parse(body);
    assert_eq!(
        plain(&doc, true),
        [
            "[fold Details \"Logs here\" open=false lines=2]",
            "",
            "[fold Details \"Shown\" open=true lines=1]",
            "  Visible.",
            "",
            "After.",
        ]
    );
    let code: Vec<&Line> = doc.lines.iter().filter(|l| l.kind == Kind::Code).collect();
    assert_eq!(code.len(), 2);
    assert!(code.iter().all(|l| l.hidden_by == Some(0)));
}

#[test]
fn task_lists_are_counted_and_shown_as_boxes() {
    let doc = Doc::parse("- [x] tests\n- [ ] docs\n- [x] changelog\n  - [ ] nested\n- plain");
    assert_eq!(doc.tasks, Some(Tasks { done: 2, total: 4 }));
    assert_eq!(
        plain(&doc, false),
        [
            "- [x] tests",
            "- [ ] docs",
            "- [x] changelog",
            "  - [ ] nested",
            "- plain"
        ]
    );
    assert_eq!(Doc::parse("no tasks").tasks, None);
    // A task in a comment is no task.
    assert_eq!(Doc::parse("<!--\n- [ ] hidden\n-->").tasks, None);
}

#[test]
fn images_show_their_alt_text_and_their_address() {
    let doc = Doc::parse(
        "![screen shot](https://example.com/a.png)\n\n<img width=\"300\" alt=\"after\" src=\"https://example.com/b.png\">",
    );
    assert_eq!(
        plain(&doc, false),
        [
            "[image: screen shot] https://example.com/a.png",
            "",
            "[image: after] https://example.com/b.png",
        ]
    );
}

#[test]
fn code_blocks_keep_their_indent_and_are_marked_as_code() {
    let doc = Doc::parse("```rust\nfn main() {\n\tlet x = 1;\n}\n```");
    assert!(doc.lines.iter().all(|l| l.kind == Kind::Code));
    assert_eq!(plain(&doc, false), ["fn main() {", "    let x = 1;", "}"]);
}

#[test]
fn escape_sequences_and_bidi_characters_never_reach_the_lines() {
    let doc = Doc::parse(
        "# Title\u{1b}[31m red\n\nText \u{202e}evil\u{2066} and \u{200b}more\u{7}\n\n```\ncode\u{1b}]8;;x\u{7}\n```\n<!-- \u{1b}[2J hidden -->",
    );
    for l in &doc.lines {
        for s in &l.spans {
            assert!(
                !s.text.chars().any(|c| c.is_control()
                    || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200b}')),
                "{:?}",
                s.text
            );
        }
    }
    let shown = plain(&doc, false).join("\n");
    assert!(
        shown.contains("evil") && shown.contains("hidden"),
        "{shown}"
    );
}

#[test]
fn tables_alerts_and_quotes_read_as_plain_rows() {
    let doc = Doc::parse(
        "| a | b |\n|---|---|\n| 1 | 2 |\n\n> [!WARNING]\n> Careful.\n\n> quoted\n\n---",
    );
    assert_eq!(
        plain(&doc, false),
        [
            "a | b",
            "1 | 2",
            "",
            "> Warning",
            "> Careful.",
            "",
            "> quoted",
            "",
            "---"
        ]
    );
    assert_eq!(doc.lines[0].spans[0].mark, Mark::Strong);
}

#[test]
fn line_breaks_stay_and_links_show_their_text() {
    let doc = Doc::parse("one\ntwo [docs](https://example.com) **bold**");
    assert_eq!(plain(&doc, false), ["one", "two docs bold"]);
    let marks: Vec<Mark> = doc.lines[1].spans.iter().map(|s| s.mark).collect();
    assert_eq!(marks, [Mark::Plain, Mark::Link, Mark::Plain, Mark::Strong]);
}

#[test]
fn an_unclosed_comment_or_details_keeps_the_rest_in_a_fold() {
    let doc = Doc::parse("Before.\n\n<!-- never closed\nsecret");
    assert_eq!(
        plain(&doc, true),
        ["Before.", "", "[fold Comment \"\" open=false lines=2]"]
    );
    assert!(plain(&doc, false).iter().any(|l| l == "  secret"));
    let doc = Doc::parse("<details><summary>S</summary>\n\nInside.");
    assert_eq!(
        plain(&doc, true),
        ["[fold Details \"S\" open=false lines=1]"]
    );
}

#[test]
fn an_empty_body_has_no_lines() {
    assert_eq!(Doc::parse(""), Doc::default());
    assert_eq!(Doc::parse("  \n\n"), Doc::default());
}

/// NEX-243: a comment that suggests code with a variation-selector run
/// (3) and a bidi override (1), and a plain block with a zero-width
/// space. `clean_code` drops them, so they are counted.
const SUGGESTS: &str = "Use this:\n\n```suggestion\nlet ok = true;\u{FE01}\u{FE02}\u{FE03}\nlet s = \"\u{202E}eurt\";\n```\n\nAnd:\n\n```rust\nlet a\u{200B} = 1;\nlet b = 2;\n```\nBye \u{200B}.";

/// NEX-243: each code line with hidden characters counts them, and a
/// line before its block says how many; a suggestion says it is one.
#[test]
fn hidden_characters_in_code_blocks_are_counted_on_each_line_and_block() {
    let doc = Doc::parse(SUGGESTS);
    let shown: Vec<(Kind, usize, String)> = doc
        .lines
        .iter()
        .filter(|l| l.kind != Kind::Text)
        .map(|l| {
            let text: String = l.spans.iter().map(|s| s.text.as_str()).collect();
            (l.kind, l.hidden, text)
        })
        .collect();
    assert_eq!(
        shown,
        [
            (
                Kind::Hidden {
                    chars: 4,
                    suggestion: true
                },
                0,
                String::new()
            ),
            (Kind::Code, 3, "let ok = true;".into()),
            (Kind::Code, 1, "let s = \" eurt\";".into()),
            (
                Kind::Hidden {
                    chars: 1,
                    suggestion: false
                },
                0,
                String::new()
            ),
            (Kind::Code, 1, "let a  = 1;".into()),
            (Kind::Code, 0, "let b = 2;".into()),
        ]
    );
    // Text outside code is not counted (NEX-240 cleans it as before).
    assert!(
        doc.lines
            .iter()
            .filter(|l| l.kind == Kind::Text)
            .all(|l| l.hidden == 0)
    );
    assert_eq!(
        hidden_words(4, true),
        "suggestion holds 4 hidden characters"
    );
    assert_eq!(hidden_words(1, false), "1 hidden character");
}

/// NEX-243: a body shown line by line (a comment) gets the same counts,
/// by line of the body: the fence opens the block. The same in a list.
#[test]
fn hidden_code_names_the_lines_of_a_body() {
    assert_eq!(
        hidden_code(SUGGESTS),
        [
            HiddenCode {
                start: 2,
                lines: vec![(3, 3), (4, 1)],
                chars: 4,
                suggestion: true,
            },
            HiddenCode {
                start: 9,
                lines: vec![(10, 1)],
                chars: 1,
                suggestion: false,
            },
        ]
    );
    let blocks = hidden_code("- item\n\n  ```suggestion\n  x\u{FE00}\u{FE01}\n  ```");
    assert_eq!(blocks.len(), 1);
    assert_eq!(
        (blocks[0].start, blocks[0].on(3), blocks[0].on(2)),
        (2, 2, 0)
    );
    // Hidden characters outside code, or none: no block.
    assert_eq!(hidden_code("Bye \u{200B}.\n\n```\nplain\n```"), []);
    assert_eq!(hidden_code("```suggestion\nlet x = 1;\n```"), []);
}

/// NEX-242's false-alarm rule holds in code blocks: emoji sequences,
/// joiners in words and one emoji selector are what they look like.
#[test]
fn emoji_and_joined_words_in_code_are_not_hidden() {
    let body = "```suggestion\nlet who = \"👩\u{200D}💻 ❤\u{FE0F} 👋🏽\";\nlet fa = \"می\u{200C}خواهم\";\n```";
    assert_eq!(hidden_code(body), []);
    let doc = Doc::parse(body);
    assert!(doc.lines.iter().all(|l| l.hidden == 0));
    assert!(
        !doc.lines
            .iter()
            .any(|l| matches!(l.kind, Kind::Hidden { .. }))
    );
}

/// Each line holds its indent, and the body is host text: 4 KB of `>`
/// before 4,000 short lines made 32 MB. The text of every line stays.
/// These bodies are just not `too_deep`.
#[test]
fn deep_nesting_does_not_multiply_the_text() {
    let lazy = "\na".repeat(4_000);
    for deep in [
        ">".repeat(LINE_MARKS),
        "- ".repeat(LINE_MARKS),
        "1. ".repeat(LINE_MARKS),
        "<details open>\n".repeat(300) + "\n",
    ] {
        let body = format!("{deep}a{lazy}");
        let doc = Doc::parse(&body);
        let held: usize = doc.lines.iter().map(|l| l.lead.len() + l.hang.len()).sum();
        assert!(held < 250 * doc.lines.len(), "{} {held}", &deep[..3]);
        let shown = doc.lines.iter().flat_map(|l| &l.spans);
        assert_eq!(shown.filter(|s| s.text.ends_with('a')).count(), 4_001);
    }
    // A bullet shows once, also for the item after a deep one.
    let doc = Doc::parse("- a\n  - b\n    c\n  - d\n- e");
    let leads: Vec<&str> = doc.lines.iter().map(|l| l.lead.as_str()).collect();
    assert_eq!(leads, ["- ", "  - ", "    ", "  - ", "- "]);
}

/// The parser walks every open quote and list on each line: 64 KB of
/// this took 0.7 s. Such a body is text, not markdown, and nothing in it
/// gets lost or passes as visible.
#[test]
fn a_body_nested_too_deep_is_not_parsed() {
    for deep in [
        ">".repeat(4_000),
        "- ".repeat(4_000),
        "+\t".repeat(4_000),
        "12) ".repeat(4_000),
        "> - ".repeat(4_000),
    ] {
        let body = format!("{deep}a\n\n<!-- b -->{}", "\nc\u{200B}".repeat(4_000));
        assert!(too_deep(&body), "{}", &deep[..4]);
        let doc = Doc::parse(&body);
        assert_eq!((doc.lines.len(), doc.folds.len()), (4_003, 0));
        assert!(doc.lines[1].is_blank());
        assert_eq!(doc.lines[2].spans[0].text, "<!-- b -->");
        assert_eq!(crate::hidden_markup::strip(&body), (String::new(), 1));
        let code = hidden_code(&body);
        assert_eq!((code.len(), code[0].chars), (1, 4_000));
        assert_eq!((code[0].on(2), code[0].on(3), code[0].on(4_002)), (0, 1, 1));
    }
    // What people write is parsed: a long list, a rule, a log's line.
    for real in [
        "- a\n  1. b\n     > c\n".repeat(3_000),
        "- ".repeat(2_000) + &"\na".repeat(4_000),
        format!("```\n{}\n```", ">".repeat(120)) + &"\na".repeat(4_000),
        "-1 -2 -3 ".repeat(1_000) + &"\na".repeat(4_000),
    ] {
        assert!(!too_deep(&real), "{}", &real[..9]);
    }
}
