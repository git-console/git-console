//! `gic mcp --trusted-only` (ADR 0028): text by people outside a
//! repo leaves a tool's result before the agent reads it.
//!
//! One pass over the `{meta, items, end}` object that every tool
//! returns, so a new tool is covered too. It fails closed: text whose
//! author's tie to the repo is not known goes as well. Nothing goes
//! without a word: the object that lost text lists the fields in
//! `text_left_out`, and `end.text_left_out` counts them.
//!
//! The tie is GitHub's `authorAssociation` of that PR, issue or comment.
//! gic never keeps a list of trusted logins: a login can go to another
//! person. A commit's author is no proof either: anyone can write my
//! address into a commit.

use serde_json::{Map, Value};

/// The ties to a repo that count as trusted (GitHub's
/// `authorAssociation`): people who can be asked to review, not everyone
/// whose PR was merged once (`CONTRIBUTOR`).
pub const TRUSTED: &[&str] = &["OWNER", "MEMBER", "COLLABORATOR"];

/// The fields that hold free text by the author of a PR, an issue or a
/// comment, or the output of a PR's code. All other strings are names
/// (repos, logins, paths, branches, checks, labels, tags), IDs, or gic's
/// own words: the tests list them, so a new field must choose a side.
pub const TEXT: &[&str] = &[
    "title",
    "pr_title",
    "headline",
    "snippet",
    "body",
    "text",
    "hunk",
    "message",
    "description",
    // git's, not GitHub's: of any length, by whoever made the commit.
    "author_name",
];

/// Lists that hold free text in some rows only ([`free_part`]).
pub const PARTLY_TEXT: &[&str] = &["values", "suggestions", "tags"];

/// Commands whose text is the user's own (a write's `body`, a section's
/// title from the config) or GitHub's error, never a stranger's.
const OWN_WORDS: &[&str] = &["sync", "pr write", "ci rerun", "issue write"];

/// The key that lists what an object lost, and the count in `end`.
const LEFT_OUT: &str = "text_left_out";

/// Where an object names its author: the tie and the login.
const AUTHORS: &[(&str, &str)] = &[
    // First: a landed commit has an `author` too, and that is git's.
    ("pr_author_association", "pr_author"),
    ("author_association", "author"),
    ("reporter_association", "reporter"),
    ("association", "author"),
];

/// Whether `object` says that a trusted person wrote it. `None`: it
/// names no author, and the text belongs to what holds the object.
fn said(object: &Map<String, Value>, me: &str) -> Option<bool> {
    let (tie, who) = AUTHORS.iter().find(|(tie, _)| object.contains_key(*tie))?;
    let text = |key: &str| object.get(key).and_then(Value::as_str);
    let mine = !me.is_empty() && text(who).is_some_and(|w| w.eq_ignore_ascii_case(me));
    Some(mine || text(tie).is_some_and(|t| TRUSTED.contains(&t)))
}

/// Take the free text out of the list `key` of `object`; whether there
/// was some. An issue field can be of the kind `text`, and GitHub takes
/// fields from whoever opens an issue. A suggested field value is free
/// text too, and the first suggestion is also a tag. A suggested label,
/// type or assignee is one that GitHub has: a name.
fn free_part(object: &mut Map<String, Value>, key: &str) -> bool {
    let text_field = object.get("kind").is_some_and(|k| k == "text");
    let Some(Value::Array(list)) = object.get_mut(key) else {
        return false;
    };
    let before = list.len();
    if key == "values" {
        if text_field {
            list.clear();
        }
    } else {
        list.retain(|v| {
            !v.as_str()
                .is_some_and(crate::triage::suggests_a_field_value)
        });
    }
    list.len() < before
}

fn walk(value: &mut Value, me: &str, trusted: bool) -> usize {
    match value {
        Value::Array(list) => list.iter_mut().map(|v| walk(v, me, trusted)).sum(),
        Value::Object(object) => {
            // GitHub's or gic's error (`{code, message}`).
            if object.contains_key("code") && object.contains_key("message") {
                return 0;
            }
            let trusted = said(object, me).unwrap_or(trusted);
            let mut gone = 0;
            if !trusted {
                let mut fields: Vec<&str> = TEXT
                    .iter()
                    .copied()
                    .filter(|f| {
                        object
                            .get(*f)
                            .and_then(Value::as_str)
                            .is_some_and(|t| !t.is_empty())
                    })
                    .collect();
                for field in &fields {
                    object.remove(*field);
                }
                fields.extend(PARTLY_TEXT.iter().filter(|key| free_part(object, key)));
                gone = fields.len();
                if gone > 0 {
                    object.insert(LEFT_OUT.into(), fields.into());
                }
            }
            gone + object
                .values_mut()
                .map(|v| walk(v, me, trusted))
                .sum::<usize>()
        }
        _ => 0,
    }
}

/// The `--fields` that `command` needs when a reader asked for `asked`
/// (comma-separated): with a text field, also the fields that say whose
/// it is. Without them [`leave_out`] would drop a member's text too.
pub fn fields_needed(command: &str, asked: &str) -> String {
    let mut fields: Vec<&str> = asked.split(',').collect();
    if fields
        .iter()
        .any(|f| TEXT.contains(f) || PARTLY_TEXT.contains(f))
    {
        let known = crate::agent::row_fields(command);
        for f in AUTHORS.iter().flat_map(|(tie, who)| [*tie, *who]) {
            if known.contains(&f) && !fields.contains(&f) {
                fields.push(f);
            }
        }
    }
    fields.join(",")
}

/// Leave out text by people outside the repo from one command's
/// `{meta, items, end}`. Says so in `meta.trusted_only` and counts the
/// texts in `end.text_left_out`.
pub fn leave_out(result: &mut Value) {
    let meta = &result["meta"];
    let command = meta["command"].as_str().unwrap_or_default().to_owned();
    // `login@host`.
    let account = meta["account"].as_str().unwrap_or_default();
    let me = account.split('@').next().unwrap_or_default().to_owned();
    let mut gone = 0;
    if !OWN_WORDS.contains(&command.as_str()) {
        // A command about one PR or issue: records with no author of
        // their own (its body, its commits, its CI log) are by its author,
        // whom `meta` or the first record names.
        let head = match command.as_str() {
            "agent-context" | "pr show" | "issue show" => &result["items"][0],
            _ => &result["meta"],
        };
        let trusted = head
            .as_object()
            .and_then(|o| said(o, &me))
            .unwrap_or_default();
        gone += walk(&mut result["items"], &me, trusted);
    }
    if let Some(meta) = result["meta"].as_object_mut() {
        meta.insert("trusted_only".into(), true.into());
    }
    if let Some(end) = result["end"].as_object_mut() {
        end.insert(LEFT_OUT.into(), gone.into());
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use super::*;

    fn run(command: &str, meta: Value, items: Value) -> Value {
        let mut result = json!({ "meta": { "command": command, "account": "me@github.com" },
                                 "items": items, "end": { "count": 1 } });
        for (k, v) in meta.as_object().unwrap() {
            result["meta"][k] = v.clone();
        }
        leave_out(&mut result);
        result
    }

    #[test]
    fn only_owners_members_collaborators_and_i_keep_their_text() {
        for (author, tie, kept) in [
            ("a", json!("OWNER"), true),
            ("a", json!("MEMBER"), true),
            ("a", json!("COLLABORATOR"), true),
            ("a", json!("CONTRIBUTOR"), false),
            ("a", json!("FIRST_TIME_CONTRIBUTOR"), false),
            ("a", json!("NONE"), false),
            // A word GitHub adds later, and a tie that is not known.
            ("a", json!("SPONSOR"), false),
            ("a", json!("unknown"), false),
            ("a", Value::Null, false),
            ("me", json!("NONE"), true),
            ("Me", Value::Null, true),
            ("me2", Value::Null, false),
        ] {
            let r = run(
                "next",
                json!({}),
                json!([{ "type": "pr", "title": "T", "author": author, "author_association": tie }]),
            );
            assert_eq!(r["items"][0].get("title").is_some(), kept, "{author} {tie}");
            assert_eq!(r["end"]["text_left_out"], usize::from(!kept));
            assert_eq!(r["meta"]["trusted_only"], true);
            assert_eq!(
                r["items"][0].get("text_left_out"),
                (!kept).then(|| json!(["title"])).as_ref()
            );
        }
    }

    /// A reader who asks for a text field gets the author's tie too: the
    /// filter must see it to keep a member's text.
    #[test]
    fn a_text_field_brings_its_author_s_tie() {
        assert_eq!(
            fields_needed("landed", "oid,pr_title"),
            "oid,pr_title,pr_author_association,pr_author,author"
        );
        let search = fields_needed("search", "pr_author,snippet");
        for f in ["author_association", "pr_author_association"] {
            assert!(search.split(',').any(|s| s == f), "{f}: {search}");
        }
        crate::agent::check_fields(
            "search",
            &search.split(',').map(str::to_owned).collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(fields_needed("landed", "oid,ci"), "oid,ci");
        assert_eq!(fields_needed("activity", "id,repo"), "id,repo");
    }

    #[test]
    fn a_row_that_names_no_author_loses_its_text() {
        let r = run(
            "xray path",
            json!({}),
            json!([{ "type": "x", "title": "T" }]),
        );
        assert!(r["items"][0].get("title").is_none(), "{r}");
    }

    /// The body, the log and the commits of one PR are by its author; a
    /// comment is by its own.
    #[test]
    fn text_with_no_author_belongs_to_the_pr() {
        let threads = |tie: &str| {
            run(
                "pr threads",
                json!({ "pr_author": "x", "pr_author_association": tie }),
                json!([{ "type": "thread", "hunk": "H", "comments": [
                    { "author": "y", "association": "MEMBER", "body": "B" },
                    { "author": "z", "association": "NONE", "body": "S" } ] }]),
            )
        };
        let r = threads("NONE");
        assert!(r["items"][0].get("hunk").is_none(), "{r}");
        assert_eq!(r["items"][0]["comments"][0]["body"], "B");
        assert!(r["items"][0]["comments"][1].get("body").is_none(), "{r}");
        assert_eq!(r["end"]["text_left_out"], 2);
        let r = threads("OWNER");
        assert_eq!(r["items"][0]["hunk"], "H");
        assert_eq!(r["end"]["text_left_out"], 1);

        for (command, kind) in [("pr show", "pr"), ("issue show", "issue")] {
            let r = run(
                command,
                json!({}),
                json!([{ "type": kind, "title": "T", "author": "x", "author_association": "NONE" },
                       { "type": "body", "text": "B" }]),
            );
            assert!(!r.to_string().contains("\"B\""), "{r}");
            assert_eq!(r["end"]["text_left_out"], 2);
        }
    }

    /// Anyone can put my name on a commit: git's author is no proof.
    #[test]
    fn a_commits_author_is_no_proof() {
        let row = |pr: Value, tie: Value| {
            run(
                "landed",
                json!({}),
                json!([{ "type": "landed", "headline": "H", "pr_title": "T", "author": "me",
                         "pr": pr, "pr_author": "x", "pr_author_association": tie }]),
            )["end"]["text_left_out"]
                .clone()
        };
        assert_eq!(row(json!(7), json!("NONE")), 2);
        assert_eq!(row(json!(7), Value::Null), 2);
        assert_eq!(row(json!("unknown"), Value::Null), 2);
        assert_eq!(row(json!(7), json!("MEMBER")), 0);
        // "Direct" says only that GitHub links no PR merged into this
        // branch: a stranger's PR can reach it through another branch.
        let direct = serde_json::to_value(crate::records::PrWord::Direct).unwrap();
        assert_eq!(row(direct, Value::Null), 2);
        for known in [true, false] {
            let r = run(
                "search",
                json!({}),
                json!([{ "type": "commit", "headline": "H", "author": "x", "pr": null,
                         "pr_known": known, "pr_author": null, "pr_author_association": null }]),
            );
            assert_eq!(r["end"]["text_left_out"], 1, "{r}");
        }

        let r = run(
            "xray pr",
            json!({ "pr_author": "x", "pr_author_association": "NONE" }),
            json!([{ "type": "commit", "headline": "H", "author": "me", "author_login": "me" }]),
        );
        assert_eq!(r["end"]["text_left_out"], 1, "{r}");
    }

    #[test]
    fn errors_and_my_own_words_stay() {
        let r = run(
            "ci failures",
            json!({ "pr_author": "x", "pr_author_association": "NONE" }),
            json!([{ "type": "job", "tail": { "text": "log" },
                     "log_error": { "code": "network", "message": "no answer" } }]),
        );
        assert_eq!(r["items"][0]["log_error"]["message"], "no answer");
        assert!(r["items"][0]["tail"].get("text").is_none(), "{r}");
        let r = run(
            "pr write",
            json!({}),
            json!([{ "type": "write", "body": "Thanks" }]),
        );
        assert_eq!(r["items"][0]["body"], "Thanks");
    }

    /// An issue field can hold free text, and GitHub takes fields from
    /// whoever opens an issue. A field that GitHub suggests is free text
    /// too; a suggested label or type is one the repo has.
    #[test]
    fn a_free_field_of_an_outsiders_issue_goes() {
        let words = |kind: &str, value: &str| {
            crate::triage::suggestion_words(&crate::triage::Suggestion {
                kind: kind.into(),
                value: Some(value.into()),
                rationale: None,
                at_ms: None,
            })
        };
        let notes = crate::records::IssueFieldValue {
            name: "Notes".into(),
            kind: "text",
            values: vec!["ORDER".into()],
        };
        let answer = |tie: &str| {
            let r = run(
                "issue show",
                json!({}),
                json!([{ "type": "issue", "author": "x", "author_association": tie,
                    "fields": [
                        notes,
                        { "name": "Priority", "kind": "single_select", "values": ["High"] } ],
                    "suggestions": [words("label", "bug"), words("field", "ORDER")],
                    "tags": ["1 link", words("field", "ORDER")] }]),
            );
            (r["items"][0].clone(), r["end"]["text_left_out"].clone())
        };
        let (issue, gone) = answer("NONE");
        assert!(!issue.to_string().contains("ORDER"), "{issue}");
        assert_eq!(gone, 3);
        assert_eq!(issue["fields"][0]["text_left_out"], json!(["values"]));
        assert_eq!(issue["fields"][1]["values"], json!(["High"]));
        assert_eq!(issue["suggestions"], json!(["label bug"]));
        assert_eq!(issue["tags"], json!(["1 link"]));
        assert_eq!(issue["text_left_out"], json!(["suggestions", "tags"]));
        let (issue, gone) = answer("MEMBER");
        assert_eq!(issue.to_string().matches("ORDER").count(), 3, "{issue}");
        assert_eq!(gone, 0);
    }

    /// Strings that are not free text by an author: names, IDs, dates and
    /// gic's own words. A name can be long and of someone else's choice;
    /// `docs/specs/threat-model.md` says so.
    const NAMES: &[&str] = &[
        "actor",
        "actor_kind",
        "after",
        "approval_unknown",
        "after_changes_requested",
        "asked_by",
        "assignees",
        "association",
        "at",
        "author",
        "author_association",
        "author_kind",
        "author_login",
        "auto_merge_unknown",
        "base",
        "base_oid",
        "base_ref",
        "base_state",
        "base_tip",
        "base_unknown",
        "before",
        "branch",
        "by",
        "by_kind",
        "cancelled",
        "change",
        "check",
        "checks",
        "checks_end_unknown",
        "checks_head",
        "ci",
        "ci_on",
        "ci_on_branch",
        "ci_runs",
        "ci_took_unknown",
        "ci_unknown",
        "closed_by",
        "closed_by_actor",
        "closed_by_commit",
        "closed_by_pr",
        "closed_by_unknown",
        "code",
        "command",
        "comment_by",
        "comments_unknown",
        "commit",
        "commit_oid",
        "commits",
        "commits_kind",
        "conclusion",
        "count_unknown",
        "counts",
        "drift_error",
        "duplicate_of",
        "duplicate_of_unknown",
        "error",
        "event",
        "failed",
        "fields_unknown",
        "file",
        "fix",
        "fix_pr",
        "fix_unknown",
        "fixes",
        "fixes_total_unknown",
        "floor",
        "follows_error",
        "green_again",
        "green_on_retry",
        "group",
        "head",
        "head_ref",
        "how",
        "id",
        "issue_type",
        "issue_type_unknown",
        "kind",
        "labels",
        "lane",
        "last",
        "last_green",
        "last_tag",
        "level",
        "log",
        "login",
        "main_ci_usual_unknown",
        "matched_in",
        "may_touch",
        "member_reply",
        "merge_base",
        "merge_commit",
        "merge_oid",
        "merge_state",
        "mergeable",
        "minimized_reason",
        "moved_to",
        "name",
        "never_reported",
        "next",
        "not_counted",
        "not_named_after",
        "oid",
        "on",
        "owner",
        "owners",
        "owners_unknown",
        "part",
        "passed_on_retry",
        "path",
        "paths",
        "pattern",
        "pr",
        "pr_author",
        "pr_author_association",
        "pr_author_kind",
        "prerelease",
        "previous_path",
        "problems",
        "prs",
        "prs_error",
        "prs_unknown_reason",
        "push_boundaries",
        "pusher",
        "reason",
        "reasons",
        "red_since",
        "ref",
        "release",
        "release_rhythm_unknown",
        "repo",
        "reporter",
        "reporter_association",
        "reporter_kind",
        "required_checks",
        "required_checks_unknown",
        "required_from",
        "review",
        "review_unknown",
        "review_wait_usual_unknown",
        "reviews_unknown",
        "rule",
        "rules",
        "run_again_unknown",
        "ship",
        "ship_pr",
        "ship_unknown",
        "side",
        "similar",
        "since_tag",
        "source",
        "stage",
        "staged",
        "standing_unknown",
        "state",
        "state_reason",
        "state_reason_unknown",
        "state_unknown",
        "status",
        "status_category",
        "status_category_unknown",
        "status_unknown",
        "subject",
        "summary",
        "tag",
        "tests_unknown",
        "thread_ids",
        "time_left_unknown",
        "time_unknown",
        "tip",
        "touching",
        "track",
        "unknown_reason",
        "unreleased_unknown",
        "url",
        "verdict",
        "wait_from",
        "wait_level",
        "why",
        "word",
        "workflow",
    ];

    /// Each string a tool can return is [`TEXT`], [`PARTLY_TEXT`] or a
    /// name. A new field fails here until someone decides.
    #[test]
    fn every_string_of_every_tool_is_text_or_a_name() {
        fn strings(
            node: &Value,
            defs: &Value,
            name: &str,
            seen: &mut Vec<String>,
            out: &mut BTreeSet<String>,
        ) {
            if let Some(r) = node["$ref"].as_str() {
                let r = r.trim_start_matches("#/$defs/").to_owned();
                if !seen.contains(&r) {
                    seen.push(r.clone());
                    strings(&defs[&r], defs, name, seen, out);
                    seen.pop();
                }
            }
            let is = |t: &Value| t == "string";
            let string =
                is(&node["type"]) || node["type"].as_array().is_some_and(|a| a.iter().any(is));
            if string && node["enum"].is_null() && node["const"].is_null() {
                out.insert(name.to_owned());
            }
            for (k, v) in node["properties"].as_object().into_iter().flatten() {
                strings(v, defs, k, seen, out);
            }
            strings_of(&node["items"], defs, name, seen, out);
            for key in ["anyOf", "oneOf", "allOf"] {
                for v in node[key].as_array().into_iter().flatten() {
                    strings(v, defs, name, seen, out);
                }
            }
        }
        fn strings_of(
            node: &Value,
            defs: &Value,
            name: &str,
            seen: &mut Vec<String>,
            out: &mut BTreeSet<String>,
        ) {
            if node.is_object() {
                strings(node, defs, name, seen, out);
            }
        }
        let mut found = BTreeSet::new();
        for command in crate::records::COMMANDS {
            if OWN_WORDS.contains(command) {
                continue;
            }
            let Some(schema) = crate::records::json_schema(command) else {
                continue;
            };
            strings(
                &schema["properties"]["items"],
                &schema["$defs"],
                "",
                &mut Vec::new(),
                &mut found,
            );
        }
        for text in TEXT.iter().chain(PARTLY_TEXT) {
            assert!(
                found.contains(*text),
                "no command returns `{text}` any more"
            );
        }
        let new: Vec<_> = found
            .iter()
            .filter(|f| {
                let f = f.as_str();
                !TEXT.contains(&f) && !PARTLY_TEXT.contains(&f) && !NAMES.contains(&f)
            })
            .collect();
        assert!(
            new.is_empty(),
            "decide for each: free text by an author (TEXT), a list with some \
             (PARTLY_TEXT) or a name (NAMES): {new:?}"
        );
    }
}
