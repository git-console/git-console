use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;

/// gh-dash's documented example config (its docs, read 2026-11-27).
const EXAMPLES: &str = include_str!("../../tests/fixtures/gh_dash_examples.yml");
/// The section forms of gh-dash's PR section docs.
const SECTIONS: &str = include_str!("../../tests/fixtures/gh_dash_sections.yml");

/// A refusal of hostile YAML must come at once. Debug builds on a busy
/// runner are slow: one second is still far from a hang.
const FAST: Duration = Duration::from_secs(1);

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gic-gh-dash-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn titles(rows: &[Row]) -> Vec<(&str, &str)> {
    rows.iter().map(|r| (r.title.as_str(), r.action)).collect()
}

fn names(skipped: &[Skipped]) -> Vec<&str> {
    skipped.iter().map(|s| s.name.as_str()).collect()
}

#[test]
fn the_documented_example_gives_its_sections_and_names_the_rest() {
    let found = read(EXAMPLES).unwrap();
    let sections: Vec<(&str, &str)> = found
        .sections
        .iter()
        .map(|s| (s.title.as_str(), s.key.as_str()))
        .collect();
    assert_eq!(
        sections,
        [
            (
                "My Pull Requests",
                "is:pr is:open author:@me archived:false"
            ),
            (
                "Needs My Review",
                "is:pr is:open review-requested:@me archived:false"
            ),
            (
                "Involved",
                "is:pr is:open involves:@me -author:@me archived:false"
            ),
        ]
    );
    let tabs: Vec<(&str, &str)> = found
        .tabs
        .iter()
        .map(|t| (t.title.as_str(), t.key.as_str()))
        .collect();
    assert_eq!(
        tabs,
        [
            ("My Issues", "is:issue is:open author:@me archived:false"),
            ("Assigned", "is:issue is:open assignee:@me archived:false"),
            (
                "Involved",
                "is:issue is:open involves:@me -author:@me archived:false"
            ),
        ]
    );
    // Every other top-level key, by name, with why: nothing in silence.
    assert_eq!(
        names(&found.skipped),
        [
            "defaults",
            "notificationsSections",
            "pager",
            "showAuthorIcons",
            "smartFilteringAtLaunch",
            "theme"
        ]
    );
    assert!(found.skipped.iter().all(|s| !s.why.is_empty()));
}

#[test]
fn a_go_template_a_limit_and_a_layout_are_named_with_why() {
    let found = read(SECTIONS).unwrap();
    let sections: Vec<(&str, &str)> = found
        .sections
        .iter()
        .map(|s| (s.title.as_str(), s.key.as_str()))
        .collect();
    assert_eq!(
        sections,
        [
            (
                "Team",
                "is:pr is:open team-review-requested:acme/core archived:false"
            ),
            // `archived:` in the filters: gh-dash adds no `archived:false`.
            ("Archived too", "is:pr is:open author:@me archived:true"),
        ]
    );
    let skipped: Vec<(&str, &str)> = found
        .skipped
        .iter()
        .map(|s| (s.name.as_str(), s.why.as_str()))
        .collect();
    assert_eq!(skipped.len(), 3, "{skipped:?}");
    assert_eq!(skipped[0].0, "prSections[0]");
    assert!(skipped[0].1.contains("Go template"), "{}", skipped[0].1);
    assert_eq!(skipped[1].0, "prSections[1].layout");
    assert_eq!(skipped[2].0, "prSections[1].limit");
}

#[test]
fn a_section_gic_cannot_take_is_named_with_its_reason() {
    let found = read(
        "prSections:\n  - title: Bugs\n    filters: is:issue label:bug\n  - filters: x\n  - title: T\n  - just text\nissuesSections: nope\n",
    )
    .unwrap();
    assert!(found.sections.is_empty());
    let skipped: Vec<(&str, &str)> = found
        .skipped
        .iter()
        .map(|s| (s.name.as_str(), s.why.as_str()))
        .collect();
    assert_eq!(
        names(&found.skipped),
        [
            "issuesSections",
            "prSections[0]",
            "prSections[1]",
            "prSections[2]",
            "prSections[3]"
        ]
    );
    assert!(skipped[1].1.contains("searches issues"), "{skipped:?}");
    assert!(skipped[2].1.contains("no title"), "{skipped:?}");
    assert!(skipped[3].1.contains("no filters"), "{skipped:?}");
}

#[test]
fn a_preview_writes_nothing_and_keeps_the_defaults() {
    let d = dir("preview");
    let config = d.join("config.toml");
    let report = import(&config, Path::new("gh.yml"), EXAMPLES, false).unwrap();
    assert_eq!(report.outcome, "preview");
    assert_eq!(report.exit_status(), 6);
    assert!(!config.exists(), "a preview writes nothing");
    // gh-dash's PR sections are gic's defaults: already there, by query.
    assert_eq!(
        titles(&report.sections),
        [
            ("My Pull Requests", "already_there"),
            ("Needs My Review", "already_there"),
            ("Involved", "already_there"),
        ]
    );
    assert_eq!(report.sections[0].as_title.as_deref(), Some("My PRs"));
    assert_eq!(
        report.sections[1].as_title, None,
        "the same title in another case"
    );
    assert_eq!(
        titles(&report.issue_tabs),
        [
            ("My Issues", "add"),
            ("Assigned", "already_there"),
            ("Involved", "add"),
        ]
    );
    assert_eq!(
        report.defaults_added,
        DefaultsAdded {
            sections: false,
            issue_tabs: true
        }
    );
    assert_eq!(report.not_imported.len(), 6);
}

#[test]
fn a_confirmed_import_adds_after_the_defaults_and_keeps_the_users_text() {
    let d = dir("write");
    let config = d.join("config.toml");
    let before = "# my config\r\n[ui]\r\ntheme = \"cendre\" # kept\r\n\r\n[[sections]]\r\ntitle = \"Mine\"\r\nquery = \"is:pr author:@me\"\r\n";
    std::fs::write(&config, before).unwrap();
    let report = import(&config, Path::new("gh.yml"), SECTIONS, true).unwrap();
    assert_eq!(report.outcome, "written");
    assert_eq!(report.exit_status(), 0);
    let after = std::fs::read_to_string(&config).unwrap();
    assert!(after.starts_with(before), "{after}");
    assert!(
        !after.replace("\r\n", "").contains('\n'),
        "CRLF stays: {after:?}"
    );
    let loaded = crate::config::load(&config).unwrap();
    let got: Vec<&str> = loaded.sections.iter().map(|s| s.title.as_str()).collect();
    // The user's own sections replaced the defaults: none come back.
    assert_eq!(got, ["Mine", "Team", "Archived too"]);
    // No issue tab was imported: the tab defaults stay implicit.
    assert!(loaded.config.issues.tabs.is_none());
    // Again: everything is there, nothing more is written.
    let again = import(&config, Path::new("gh.yml"), SECTIONS, true).unwrap();
    assert_eq!(again.outcome, "nothing_to_add");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), after);
}

#[test]
fn a_config_without_sections_gets_the_defaults_written_first() {
    let d = dir("defaults");
    let config = d.join("config.toml");
    let report = import(&config, Path::new("gh.yml"), EXAMPLES, true).unwrap();
    assert_eq!(report.outcome, "written");
    let loaded = crate::config::load(&config).unwrap();
    let tabs: Vec<&str> = loaded.issue_tabs.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(
        tabs,
        ["Assigned", "Reported", "Mentioned", "My Issues", "Involved"]
    );
    // No PR section was added: `[[sections]]` stays out, the defaults hold.
    assert!(loaded.config.sections.is_none());
    assert_eq!(loaded.sections, Section::defaults());
}

#[test]
fn a_title_clash_refuses_the_import_and_writes_nothing() {
    let d = dir("clash");
    let config = d.join("config.toml");
    let before = "[[sections]]\ntitle = \"team\"\nquery = \"is:pr author:@me\"\n";
    std::fs::write(&config, before).unwrap();
    let report = import(&config, Path::new("gh.yml"), SECTIONS, true).unwrap();
    assert_eq!(report.outcome, "refused");
    assert_eq!(report.exit_status(), 1);
    assert_eq!(report.clashes.len(), 1);
    assert_eq!(report.clashes[0].title, "Team");
    assert_eq!(report.clashes[0].with_query, "is:pr author:@me");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), before);
}

#[test]
fn a_config_that_does_not_load_is_not_touched() {
    let d = dir("broken");
    let config = d.join("config.toml");
    let before = "[ui]\nicons = 7\n";
    std::fs::write(&config, before).unwrap();
    for confirm in [false, true] {
        let err = import(&config, Path::new("gh.yml"), SECTIONS, confirm).unwrap_err();
        assert!(matches!(err, Error::Config { .. }), "{err}");
    }
    assert_eq!(std::fs::read_to_string(&config).unwrap(), before);
}

/// A billion laughs: 10 to the 9th strings from 9 lines.
fn laughs(levels: usize) -> String {
    let mut s = String::from("a0: &a0 [lol, lol, lol, lol, lol, lol, lol, lol, lol, lol]\n");
    for i in 1..levels {
        let p = i - 1;
        let refs = vec![format!("*a{p}"); 10].join(", ");
        s += &format!("a{i}: &a{i} [{refs}]\n");
    }
    s
}

#[test]
fn hostile_yaml_is_refused_fast() {
    let big = "x".repeat(200 * 1024);
    // Each case, and the words of its refusal: each limit holds by itself.
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "block depth",
            format!("prSections:\n{}x", "- ".repeat(10_000)),
            "Depth",
        ),
        (
            "flow depth",
            format!("prSections: {}", "[".repeat(10_000)),
            "recursion limit",
        ),
        (
            "map depth",
            (0..100)
                .map(|i| format!("{}k{i}:\n", " ".repeat(i)))
                .collect(),
            "Depth",
        ),
        ("alias bomb", laughs(9), "RecordedAnchorEvents"),
        (
            "aliased long scalar",
            format!("a: &a \"{big}\"\nb: [{}]\n", vec!["*a"; 50].join(", ")),
            "ScalarBytes",
        ),
        (
            "many nodes",
            format!("theme: [{}]", "1,".repeat(100_000)),
            "Nodes",
        ),
        (
            "too large",
            format!("theme: \"{}\"", "x".repeat(MAX_BYTES)),
            "at most 256 KiB",
        ),
        ("two documents", "a: 1\n---\nb: 2\n".into(), "Documents"),
        (
            "duplicate key",
            "prSections: []\nprSections: []\n".into(),
            "duplicate mapping key: prSections",
        ),
    ];
    for (name, text, why) in &cases {
        let t = Instant::now();
        let got = read(text);
        let took = t.elapsed();
        let err = got.err().unwrap_or_else(|| panic!("{name}: not refused"));
        assert!(err.contains(why), "{name}: {err}");
        assert!(!err.contains("Options"), "{name}: {err}");
        assert!(took < FAST, "{name}: refused after {took:?}");
    }
}

#[test]
fn the_file_gh_dash_reads_is_found_as_gh_dash_finds_it() {
    let home = Path::new("/home/u");
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_owned())
        }
    };
    assert_eq!(
        default_path(env(&[]), Some(home)),
        Some(home.join(".config").join("gh-dash").join("config.yml"))
    );
    assert_eq!(
        default_path(env(&[("XDG_CONFIG_HOME", "/x")]), Some(home)),
        Some(Path::new("/x").join("gh-dash").join("config.yml"))
    );
    assert_eq!(
        default_path(
            env(&[("GH_DASH_CONFIG", "/c.yml"), ("XDG_CONFIG_HOME", "/x")]),
            None
        ),
        Some(PathBuf::from("/c.yml"))
    );
    // An empty variable counts as not set, as in gh-dash.
    assert_eq!(default_path(env(&[("GH_DASH_CONFIG", "")]), None), None);
}

/// A title or filters with a control character, a bidi control or a
/// zero-width character stay out, named with why: such a section could
/// pass for another (`My PRs` with a zero-width space). A real emoji
/// sequence is plain text.
#[test]
fn a_hidden_or_control_character_keeps_a_section_out() {
    let text = concat!(
        "prSections:\n",
        "  - title: \"My\\u200B PRs\"\n    filters: is:open author:@me label:x\n",
        "  - title: \"Mine\\e]8;;http://x\\a\"\n    filters: is:open author:@me\n",
        "  - title: Bidi\n    filters: \"is:open \\u202Eauthor:@me\"\n",
        "  - title: \"Tab\\there\"\n    filters: is:open\n",
        "  - title: \"Nul\\0\"\n    filters: is:open\n",
        "  - title: \"\\U0001F469\\u200D\\U0001F4BB Mine\"\n    filters: \"is:open\\n  author:@me draft:false\"\n",
    );
    let found = read(text).unwrap();
    let titles: Vec<&str> = found.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["\u{1F469}\u{200D}\u{1F4BB} Mine"]);
    let skipped: Vec<(&str, &str)> = found
        .skipped
        .iter()
        .map(|s| (s.name.as_str(), s.why.as_str()))
        .collect();
    let want = [
        ("prSections[0]", "title holds", "U+200B"),
        ("prSections[1]", "title holds", "U+001B"),
        ("prSections[2]", "filters hold", "U+202E"),
        ("prSections[3]", "title holds", "U+0009"),
        ("prSections[4]", "title holds", "U+0000"),
    ];
    assert_eq!(skipped.len(), want.len(), "{skipped:?}");
    for ((name, why), (n, what, code)) in skipped.iter().zip(want) {
        assert_eq!(*name, n);
        assert!(why.contains(what) && why.contains(code), "{name}: {why}");
        // The reason never quotes the text it refuses.
        assert!(!why.chars().any(|c| c.is_control()), "{why:?}");
    }

    // Through the import: the lookalike is not added next to `My PRs`.
    let d = dir("hidden");
    let config = d.join("config.toml");
    let report = import(&config, Path::new("gh.yml"), text, true).unwrap();
    assert_eq!(report.outcome, "written");
    let loaded = crate::config::load(&config).unwrap();
    assert!(
        loaded
            .sections
            .iter()
            .all(|s| !s.title.contains('\u{200B}')),
        "{:?}",
        loaded.sections
    );
    assert_eq!(report.not_imported.len(), 5);
}

#[test]
fn archived_in_any_form_keeps_gh_dash_from_adding_it() {
    for filters in [
        "is:open archived:true",
        "is:open -archived:true",
        "is:open (archived:true OR author:@me)",
        "is:open (author:@me archived:true)",
        "is:open ARCHIVED:true",
    ] {
        assert_eq!(query(filters), filters, "{filters}");
    }
    assert_eq!(query("is:open"), "is:open archived:false");
}

#[test]
fn a_file_that_is_not_a_gh_dash_config_is_an_import_error() {
    let d = dir("import-error");
    let config = d.join("config.toml");
    for text in ["just text", "a: [", "theme: [1, 2]\ntheme: 3\n"] {
        let err = import(&config, Path::new("gh.yml"), text, true).unwrap_err();
        assert!(matches!(err, Error::Import { .. }), "{err}");
        let hint = err.remediation().unwrap();
        assert!(hint.contains("import-gh-dash"), "{hint}");
        assert!(!hint.contains("defaults"), "{hint}");
        // The log keeps none of the file's words.
        assert!(!err.log_text().contains("theme"), "{}", err.log_text());
    }
    assert!(!config.exists());
}
