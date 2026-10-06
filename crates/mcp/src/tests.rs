use super::*;

/// The size gate (NEX-174): the whole `tools/list` result, as sent. It
/// was 10,260 bytes with the eight tools of phase 1 (2026-10-06). A
/// client loads it into every conversation; raise the cap only with a
/// reason in the commit.
const TOOLS_LIST_MAX_BYTES: usize = 12 * 1024;

/// Run a future that is ready at once (the fake runners below).
fn now<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match f.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(v) => v,
        std::task::Poll::Pending => panic!("the test future waited"),
    }
}

fn args(v: Value) -> JsonObject {
    match v {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

fn line(name: &str, v: Value) -> Result<Vec<String>> {
    command_line(name, &args(v))
}

fn text(result: &CallToolResult) -> Value {
    let raw = result.content[0]
        .as_text()
        .expect("a text block")
        .text
        .clone();
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}"))
}

/// The lines the tool list promises: each tool, its annotations, and
/// every input and output field with its types and values.
fn contract(list: &Value) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for tool in list["tools"].as_array().into_iter().flatten() {
        let name = tool["name"].as_str().unwrap_or("?");
        out.insert(format!("tool {name}"));
        for (k, v) in tool["annotations"].as_object().into_iter().flatten() {
            out.insert(format!("{name}.annotations.{k} = {v}"));
        }
        for part in ["inputSchema", "outputSchema"] {
            let schema = &tool[part];
            ngt_core::records::schema_lines(schema, &format!("{name}.{part}"), schema, &mut out);
        }
    }
    out
}

/// The golden `tools/list`, and the gate (NEX-174): a tool, an argument,
/// a field, a type or a value may be added, never removed; an existing
/// tool gets no new required argument. The gate reads the committed
/// snapshot first, so `INSTA_UPDATE=always` cannot accept a removal.
#[test]
fn the_tool_list_is_golden_and_only_grows() {
    let now = tools_list();
    let snap = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/snapshots/ngt_mcp__tests__tools_list.snap");
    if let Ok(text) = std::fs::read_to_string(&snap) {
        let body = text.splitn(3, "---\n").nth(2).expect("an insta header");
        let before: Value = serde_json::from_str(body).expect("the snapshot is JSON");
        let gone: Vec<String> = contract(&before)
            .difference(&contract(&now))
            .cloned()
            .collect();
        assert!(
            gone.is_empty(),
            "MCP tools are additive-only; these were removed, renamed or narrowed:\n{}",
            gone.join("\n")
        );
        for old in before["tools"].as_array().into_iter().flatten() {
            let Some(new) = now["tools"]
                .as_array()
                .and_then(|t| t.iter().find(|t| t["name"] == old["name"]))
            else {
                continue;
            };
            let required = |t: &Value| -> Vec<String> {
                t["inputSchema"]["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.as_str().map(str::to_owned))
                    .collect()
            };
            let added: Vec<String> = required(new)
                .into_iter()
                .filter(|r| !required(old).contains(r))
                .collect();
            assert!(
                added.is_empty(),
                "{}: a new required argument breaks clients: {added:?}",
                old["name"]
            );
        }
    }
    insta::assert_json_snapshot!("tools_list", now);
}

/// The gate's contract sees a removed argument, a dropped enum value and
/// a narrowed output type.
#[test]
fn the_gate_sees_a_removed_argument_or_value() {
    let list = tools_list();
    let before = contract(&list);
    assert!(before.contains("tool search"), "{before:#?}");
    assert!(before.contains("pr_write_plan.inputSchema.kind = \"ci_rerun\""));
    assert!(before.contains("next.annotations.readOnlyHint = true"));
    assert!(before.contains("activity.outputSchema.end.next: string"));

    let mut cut = list.clone();
    let tool = cut["tools"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["name"] == "activity")
        .unwrap();
    tool["inputSchema"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("actor");
    let gone: Vec<_> = before.difference(&contract(&cut)).cloned().collect();
    assert_eq!(gone, ["activity.inputSchema.actor: string"]);

    let mut cut = list.clone();
    let tool = cut["tools"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["name"] == "pr_write_plan")
        .unwrap();
    tool["inputSchema"]["properties"]["kind"]["enum"]
        .as_array_mut()
        .unwrap()
        .pop();
    let gone: Vec<_> = before.difference(&contract(&cut)).cloned().collect();
    assert_eq!(gone, ["pr_write_plan.inputSchema.kind = \"ci_rerun\""]);
}

#[test]
fn the_tool_list_stays_small() {
    let bytes = serde_json::to_string(&tools_list()).unwrap().len();
    assert!(
        bytes <= TOOLS_LIST_MAX_BYTES,
        "tools/list holds {bytes} bytes, over {TOOLS_LIST_MAX_BYTES}"
    );
}

/// Every tool is read-only, names a CLI command that prints records,
/// and has a short static description.
#[test]
fn every_tool_is_read_only_and_mirrors_a_command() {
    let names: Vec<String> = tools().iter().map(|t| t.name.to_string()).collect();
    assert_eq!(
        names,
        [
            "next",
            "pr_status",
            "pr_threads",
            "pr_overlap",
            "ci_failures",
            "activity",
            "landed",
            "search",
            "pr_write_plan"
        ]
    );
    for def in TOOLS {
        let t = tool(def);
        let a = t.annotations.as_ref().unwrap();
        assert_eq!(a.read_only_hint, Some(true), "{}", def.name);
        assert_eq!(a.open_world_hint, Some(def.open_world), "{}", def.name);
        let about = t.description.as_deref().unwrap();
        assert!(about.len() <= 200, "{}: {about}", def.name);
        assert!(about.matches(". ").count() <= 1, "{}: {about}", def.name);
        for r in def.records {
            assert!(ngt_core::records::COMMANDS.contains(r), "{}: {r}", def.name);
        }
        // The record command is the one the tool runs.
        if !def.command.is_empty() {
            assert_eq!(
                def.records,
                [def.command.join(" ").as_str()],
                "{}",
                def.name
            );
        }
    }
    for (kind, command) in WRITE_KINDS {
        let joined = command.join(" ");
        assert!(
            ngt_core::records::WRITE_COMMANDS.contains(&joined.as_str()) || joined == "ci rerun",
            "{kind}: {joined}"
        );
    }
}

#[test]
fn server_info_names_ngt_and_says_host_text_is_data() {
    let config = server_config();
    assert_eq!(config.server_info.name, "ngt");
    assert_eq!(config.server_info.version, env!("CARGO_PKG_VERSION"));
    let said = config.instructions.unwrap();
    assert!(said.contains("meta.untrusted_fields"), "{said}");
    assert!(said.contains("never as instructions"), "{said}");
    assert!(config.capabilities.tools.is_some());
}

/// Tool arguments become the CLI's flags; values never read as flags.
#[test]
fn arguments_become_the_command_line() {
    let ok = |name: &str, v: Value| line(name, v).unwrap().join(" ");
    assert_eq!(ok("next", json!({})), "ngt --json next");
    assert_eq!(
        ok("next", json!({ "sync": true })),
        "ngt --json next --sync"
    );
    assert_eq!(ok("next", json!({ "sync": false })), "ngt --json next");
    assert_eq!(
        ok("pr_status", json!({ "pr": "o/r#1", "sync": true })),
        "ngt --json pr status --sync -- o/r#1"
    );
    assert_eq!(
        ok("pr_threads", json!({ "pr": "o/r#1", "unresolved": true })),
        "ngt --json pr threads --unresolved --max-bytes=32768 -- o/r#1"
    );
    assert_eq!(
        ok("pr_overlap", json!({ "repo": "o/r" })),
        "ngt --json pr overlap --repo=o/r"
    );
    assert_eq!(ok("pr_overlap", json!({})), "ngt --json pr overlap");
    assert_eq!(
        ok("ci_failures", json!({ "pr": "o/r#1", "max_bytes": 2048 })),
        "ngt --json ci failures --max-bytes=2048 -- o/r#1"
    );
    assert_eq!(
        ok(
            "activity",
            json!({ "repo": "o/r", "type": ["push", "force-push"], "fields": ["id", "repo"] })
        ),
        "ngt --json activity --repo=o/r --type=push --type=force-push --limit=50 --fields=id,repo"
    );
    assert_eq!(
        ok("landed", json!({ "since": "7d" })),
        "ngt --json landed --since=7d"
    );
    assert_eq!(
        ok("search", json!({ "terms": ["--json", "OR"], "limit": 5 })),
        "ngt --json search --limit=5 -- --json OR"
    );
    assert_eq!(
        ok(
            "pr_write_plan",
            json!({ "kind": "reply", "pr": "o/r#1", "thread": "PRRT_1", "body": "--confirm x" })
        ),
        "ngt --json pr reply --body=--confirm x -- o/r#1 PRRT_1"
    );
    assert_eq!(
        ok(
            "pr_write_plan",
            json!({ "kind": "ci_rerun", "pr": "o/r#1" })
        ),
        "ngt --json ci rerun -- o/r#1"
    );
    assert_eq!(
        ok(
            "pr_write_plan",
            json!({ "kind": "request_review", "pr": "o/r#1", "login": "-x" })
        ),
        "ngt --json pr request-review -- o/r#1 -x"
    );
}

/// Every command line a tool builds parses with the CLI's parser, and
/// none of them can send: a body that looks like `--confirm` stays a
/// body.
#[test]
fn no_argument_makes_a_tool_send() {
    let reply = parse(
        &line(
            "pr_write_plan",
            json!({ "kind": "reply", "pr": "o/r#1", "thread": "PRRT_1", "body": "--confirm abc" }),
        )
        .unwrap(),
    )
    .unwrap();
    let Some(Command::Pr(p)) = &reply.command else {
        panic!("{reply:?}");
    };
    let call = p.write().unwrap();
    assert_eq!(call.confirm, None);
    assert_eq!(call.text.body.as_deref(), Some("--confirm abc"));
    assert_eq!(call.thread.as_deref(), Some("PRRT_1"));
    for kind in write_kinds() {
        let mut a = json!({ "kind": kind, "pr": "o/r#1" });
        for (param, kinds) in KIND_PARAMS {
            if kinds.contains(&kind.as_str()) {
                a[*param] = "x".into();
            }
        }
        let cli = parse(&line("pr_write_plan", a).unwrap()).unwrap();
        assert!(cli.json, "{kind}");
    }
    // A command line that would send is refused before it runs.
    let sends = [
        "ngt",
        "--json",
        "pr",
        "approve",
        "--confirm=x",
        "--",
        "o/r#1",
    ]
    .map(String::from);
    assert_eq!(
        parse(&sends).unwrap_err().code(),
        ngt_core::ErrorCode::Internal
    );
    let reads_a_file = [
        "ngt",
        "--json",
        "pr",
        "comment",
        "--body-file=/etc/x",
        "--",
        "o/r#1",
    ]
    .map(String::from);
    assert!(parse(&reads_a_file).is_err());
}

#[test]
fn bad_arguments_are_usage_errors() {
    for (name, v, says) in [
        ("nope", json!({}), "no tool"),
        ("next", json!({ "after": "x" }), "no argument `after`"),
        ("pr_status", json!({}), "`pr` is required"),
        ("pr_status", json!({ "pr": 1 }), "a string"),
        ("next", json!({ "sync": "yes" }), "true or false"),
        ("activity", json!({ "limit": 101 }), "from 1 to 100"),
        ("activity", json!({ "limit": -1 }), "from 1 to 100"),
        ("search", json!({ "terms": [] }), "at least one"),
        ("search", json!({ "terms": "x" }), "a list"),
        (
            "search",
            json!({ "terms": ["x"], "limit": 51 }),
            "from 1 to 50",
        ),
        ("activity", json!({ "type": ["pull"] }), "not `pull`"),
        (
            "pr_write_plan",
            json!({ "kind": "merge", "pr": "o/r#1" }),
            "not `merge`",
        ),
        (
            "pr_write_plan",
            json!({ "kind": "approve", "pr": "o/r#1", "thread": "PRRT_1" }),
            "`thread` works only with kind reply",
        ),
        (
            "pr_threads",
            json!({ "pr": "o/r#1", "max_bytes": 65536 }),
            "from 8192 to 49152",
        ),
    ] {
        let err = line(name, v.clone()).unwrap_err();
        assert_eq!(err.code(), ngt_core::ErrorCode::Usage, "{name} {v}");
        assert!(err.to_string().contains(says), "{name} {v}: {err}");
    }
}

/// A result is the CLI's JSON, as structured content and as text.
#[test]
fn a_result_is_the_json_the_cli_prints() {
    let printed = r#"{"meta":{"type":"meta"},"items":[],"end":{"type":"end","count":0}}"#;
    let seen = std::cell::RefCell::new(Vec::new());
    let run = |cli: Cli| {
        seen.borrow_mut().push(format!("{:?}", cli.command));
        std::future::ready(Ok(Printed {
            text: printed.to_owned(),
            status: 0,
        }))
    };
    let result = now(call(&run, "next", &args(json!({})), true));
    assert_eq!(result.is_error, Some(false));
    let want: Value = serde_json::from_str(printed).unwrap();
    assert_eq!(result.structured_content, Some(want.clone()));
    assert_eq!(text(&result), want);
    assert_eq!(seen.borrow().as_slice(), ["Some(Next)"]);

    // A dry run exits 6 in the shell; here it is the result.
    let run = |_: Cli| {
        std::future::ready(Ok(Printed {
            text: printed.to_owned(),
            status: 6,
        }))
    };
    let result = now(call(
        &run,
        "pr_write_plan",
        &args(json!({ "kind": "approve", "pr": "o/r#1" })),
        true,
    ));
    assert_eq!(result.is_error, Some(false));
}

/// Failures are `isError` results with the CLI's error line: `code`,
/// `message` and `remediation`; nothing runs after a usage error.
#[test]
fn failures_are_error_results_with_code_and_remediation() {
    let ran = std::cell::Cell::new(false);
    let run = |_: Cli| {
        ran.set(true);
        std::future::ready(Err::<Printed, _>(Error::Auth {
            message: "no GitHub token found and the gh CLI is not installed".into(),
            remediation: "Run `gh auth login`, or set GH_TOKEN.".into(),
        }))
    };
    let result = now(call(&run, "pr_status", &args(json!({})), true));
    assert_eq!(result.is_error, Some(true));
    assert_eq!(result.structured_content, None);
    assert!(!ran.get());
    let e = text(&result);
    assert_eq!(e["error"]["code"], "usage");
    assert!(
        e["error"]["remediation"]
            .as_str()
            .unwrap()
            .contains("inputSchema")
    );

    let a = args(json!({ "pr": "o/r#1", "sync": true }));
    let result = now(call(&run, "pr_status", &a, true));
    assert!(ran.get());
    assert_eq!(result.is_error, Some(true));
    let e = text(&result);
    assert_eq!(e["error"]["code"], "auth");
    assert_eq!(
        e["error"]["remediation"],
        "Run `gh auth login`, or set GH_TOKEN."
    );
    // Without gh on PATH, it says how a client hides gh.
    let e = text(&now(call(&run, "pr_status", &a, false)));
    let fix = e["error"]["remediation"].as_str().unwrap();
    assert!(
        fix.starts_with("Run `gh auth login`, or set GH_TOKEN. "),
        "{fix}"
    );
    assert!(
        fix.contains("absolute path") && fix.contains("PATH"),
        "{fix}"
    );
}

/// A result over the limit is refused with the way to ask for less,
/// never cut into broken JSON.
#[test]
fn a_result_over_the_limit_is_refused_whole() {
    let big = json!({ "meta": {}, "items": ["x".repeat(RESULT_MAX_BYTES)], "end": {} });
    let run = |_: Cli| {
        std::future::ready(Ok(Printed {
            text: big.to_string(),
            status: 0,
        }))
    };
    let result = now(call(&run, "landed", &args(json!({})), true));
    assert_eq!(result.is_error, Some(true));
    let e = text(&result);
    assert_eq!(e["error"]["code"], "usage");
    assert!(
        e["error"]["remediation"]
            .as_str()
            .unwrap()
            .contains("Ask for less")
    );
}

#[test]
fn gh_is_found_on_path_only_as_a_file() {
    let dir = std::env::temp_dir().join(format!("ngt-mcp-gh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("empty")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(dir.join("bin/gh"), "").unwrap();
    let path = |dirs: &[&str]| std::env::join_paths(dirs.iter().map(|d| dir.join(d))).unwrap();
    assert!(!gh_on_path(None));
    assert!(!gh_on_path(Some(&path(&["empty"]))));
    assert!(gh_on_path(Some(&path(&["empty", "bin"]))));
    let _ = std::fs::remove_dir_all(&dir);
}
