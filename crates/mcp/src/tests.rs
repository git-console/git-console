use super::*;

/// The size gate (NEX-174): the whole `tools/list` result, as sent. It
/// was 10,260 bytes with the eight tools of phase 1 (2026-10-06), and
/// 11,320 bytes with nine (2026-10-07). A client loads it into every
/// conversation; raise the cap only with a reason in the commit. NEX-207
/// raised it to 13 KB for `xray_pr` (12,544 bytes with ten tools): most
/// of a tool is the output schema each tool must carry. NEX-230 added
/// `sync` (825 bytes) and `next`'s `limit` and shortened argument and
/// description texts: 13,110 bytes. NEX-236 raised it to 14.5 KB for
/// `agent_context` (founder, 2026-10-25: "CLI now, one MCP tool"): 13,284
/// bytes before, 14,582 with it. The tool's smallest useful form (`pr`,
/// `trusted_only`, `sync`; no `max_bytes`) takes 1,298 bytes, and 14 KB
/// would have meant cutting other tools' texts. NEX-345 raised it to 16
/// KB for `xray_compare` (founder, 2026-11-11: the compare as an MCP
/// tool): 14,614 bytes before, 16,079 with it. Its `limit` and `after`
/// keep a result of 300 files under `RESULT_MAX_BYTES`; the rest is the
/// output schema every tool carries. NEX-404 raised it to 18 KB for
/// `pr_show` and `xray_path` (founder, 2026-11-14: trimmed, the cap only
/// as far as measured): 16,171 bytes before, 18,408 with them (1,103 and
/// 1,132 bytes, each with only its needed arguments and `sync`). Then
/// to 20 KB for `ci` and `ci_checks` (996 and 1,064 bytes; NEX-403's
/// commands): 20,470 bytes with them. `ci_checks` lists only the checks
/// that need a look (founder, 2026-11-15). NEX-425 raised it to 24 KB
/// for `issues`, `issue_show` and `issue_status` (1,210, 1,079 and
/// 1,100 bytes, each trimmed to its needed arguments and `sync`) and the
/// issue kinds of `pr_write_plan` (1,924 bytes; its argument texts no
/// longer list kinds, `KIND_PARAMS` refuses a wrong one): 20,470 bytes
/// before, 24,314 with them. NEX-424 raised it to 26 KB for
/// `triage_queue` (1,193 bytes, trimmed as `issues` is to `repo`,
/// `limit` and `sync`): 25,507 bytes with it; its shorter description
/// (review of #610) took 25 bytes off. Comments on lines of the diff
/// raised it by half a KB: `path`, `line` and `side` of `pr_write_plan`
/// take about 360 bytes.
const TOOLS_LIST_MAX_BYTES: usize = 26 * 1024 + 512;
/// The gate of the `--allow-writes` form: the same list and
/// `pr_write_send` (1,686 bytes; 13,004 in all on 2026-10-07). Only a
/// user who turns writes on pays for the extra tool. NEX-230 raised it
/// to 15 KB with the default form (14,827 bytes; `pr_write_send` 1,717).
/// NEX-228 then added `xray_pr`'s `limit` and `after` (14,991 bytes in
/// all). NEX-236 raised it to 16 KB for `agent_context` (15,001 before,
/// 16,299 with it). NEX-345 raised it to 18 KB for `xray_compare`, as
/// the default form (17,796 bytes with it). NEX-404 raised it to 20 KB
/// for `pr_show` and `xray_path` (17,888 before, 20,125 with them),
/// then to 22 KB for `ci` and `ci_checks` (22,187 bytes). NEX-425
/// raised it to 26 KB for the issue tools and the issue kinds of both
/// write tools (`pr_write_send` 2,152 bytes): 26,467 bytes. NEX-424
/// raised it to 28 KB for `triage_queue`, as the default form: 27,660
/// bytes with it, 25 fewer after its shorter description.
const TOOLS_LIST_WRITES_MAX_BYTES: usize = 29 * 1024;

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

/// A command line as a server with `--allow-writes` builds it.
fn line(name: &str, v: Value) -> Result<Vec<String>> {
    command_line(name, &args(v), true)
}

/// A server's options: `gh` on PATH or not, writes allowed or not.
fn opts(gh_on_path: bool, allow_writes: bool) -> Options {
    Options {
        gh_on_path,
        allow_writes,
        trusted_only: false,
    }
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
/// every input and output field with its types and values. A title is
/// display text, as a description is, so it may change (NEX-230); the
/// hints may not.
fn contract(list: &Value) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for tool in list["tools"].as_array().into_iter().flatten() {
        let name = tool["name"].as_str().unwrap_or("?");
        out.insert(format!("tool {name}"));
        for (k, v) in tool["annotations"].as_object().into_iter().flatten() {
            if k == "title" {
                continue;
            }
            out.insert(format!("{name}.annotations.{k} = {v}"));
        }
        for part in ["inputSchema", "outputSchema"] {
            let schema = &tool[part];
            gic_core::records::schema_lines(schema, &format!("{name}.{part}"), schema, &mut out);
        }
    }
    out
}

/// The golden `tools/list`, in both forms (without and with
/// `--allow-writes`), and the gate (NEX-174): a tool, an argument, a
/// field, a type or a value may be added, never removed; an existing
/// tool gets no new required argument. The gate reads the committed
/// snapshot first, so `INSTA_UPDATE=always` cannot accept a removal.
#[test]
fn the_tool_list_is_golden_and_only_grows() {
    for (name, allow_writes) in [("tools_list", false), ("tools_list_allow_writes", true)] {
        the_list_only_grows(name, tools_list(allow_writes));
    }
    // `--allow-writes` adds `pr_write_send` and changes no other tool.
    let (without, with) = (tools_list(false), tools_list(true));
    let (without, with) = (
        without["tools"].as_array().unwrap(),
        with["tools"].as_array().unwrap(),
    );
    assert_eq!(with.len(), without.len() + 1);
    assert_eq!(&with[..without.len()], without.as_slice());
    assert_eq!(with[without.len()]["name"], "pr_write_send");
}

fn the_list_only_grows(name: &str, now: Value) {
    let snap = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("src/snapshots/gic_mcp__tests__{name}.snap"));
    if let Ok(text) = std::fs::read_to_string(&snap) {
        let body = text.splitn(3, "---\n").nth(2).expect("an insta header");
        let before: Value = serde_json::from_str(body).expect("the snapshot is JSON");
        let gone = gic_core::records::narrowed(&contract(&before), &contract(&now));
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
    insta::assert_json_snapshot!(name, now);
}

/// The gate's contract sees a removed argument, a dropped enum value and
/// a narrowed output type.
#[test]
fn the_gate_sees_a_removed_argument_or_value() {
    let list = tools_list(false);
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
    assert_eq!(gone, ["pr_write_plan.inputSchema.kind = \"issue_reopen\""]);

    // NEX-181: a narrowed range breaks a client that sent the old
    // limit; a widened one does not.
    let limit = |list: &Value, min: i64, max: i64| {
        let mut list = list.clone();
        let tool = list["tools"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|t| t["name"] == "activity")
            .unwrap();
        let limit = &mut tool["inputSchema"]["properties"]["limit"];
        limit["minimum"] = min.into();
        limit["maximum"] = max.into();
        contract(&list)
    };
    assert!(before.contains("activity.inputSchema.limit maximum = 100"));
    let narrowed = |c| gic_core::records::narrowed(&before, &c);
    assert_eq!(
        narrowed(limit(&list, 1, 50)),
        ["activity.inputSchema.limit maximum = 100"]
    );
    assert_eq!(
        narrowed(limit(&list, 2, 100)),
        ["activity.inputSchema.limit minimum = 1"]
    );
    assert_eq!(narrowed(limit(&list, 0, 200)), Vec::<String>::new());
    // A bound on a field that had none narrows it too.
    let mut capped = list.clone();
    let tool = capped["tools"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["name"] == "activity")
        .unwrap();
    tool["inputSchema"]["properties"]["actor"]["maxLength"] = 10.into();
    assert_eq!(
        narrowed(contract(&capped)),
        ["activity.inputSchema.actor maxLength = 10"]
    );
}

/// No tool transfers an issue (founder, review of #603): no kind names
/// it, and a command line that does is refused whoever built it.
#[test]
fn no_tool_transfers_an_issue() {
    assert!(!write_kinds().iter().any(|k| k.contains("transfer")));
    let line: Vec<String> = [
        "gic",
        "--json",
        "issue",
        "transfer",
        "--confirm=i1.a.b",
        "--",
        "o/r#1",
        "o/s",
    ]
    .map(String::from)
    .into();
    for sends in [true, false] {
        assert!(parse(&line, sends).is_err(), "sends: {sends}");
    }
    let dry: Vec<String> = line
        .iter()
        .filter(|w| !w.starts_with("--confirm"))
        .cloned()
        .collect();
    assert!(parse(&dry, false).is_err());
}

#[test]
fn the_tool_list_stays_small() {
    for (allow_writes, max) in [
        (false, TOOLS_LIST_MAX_BYTES),
        (true, TOOLS_LIST_WRITES_MAX_BYTES),
    ] {
        let bytes = serde_json::to_string(&tools_list(allow_writes))
            .unwrap()
            .len();
        assert!(
            bytes <= max,
            "tools/list (allow_writes: {allow_writes}) holds {bytes} bytes, over {max}"
        );
    }
}

/// Every tool is read-only, names a CLI command that prints records,
/// and has a short static description.
#[test]
fn every_tool_is_read_only_and_mirrors_a_command() {
    let names: Vec<String> = tools(false).iter().map(|t| t.name.to_string()).collect();
    assert_eq!(
        names,
        [
            "next",
            "agent_context",
            "pr_status",
            "pr_threads",
            "pr_overlap",
            "pr_show",
            "xray_pr",
            "xray_compare",
            "xray_path",
            "ci",
            "ci_checks",
            "ci_failures",
            "activity",
            "landed",
            "search",
            "sync",
            "issues",
            "issue_show",
            "issue_status",
            "triage_queue",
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
            assert!(gic_core::records::COMMANDS.contains(r), "{}: {r}", def.name);
        }
        // The record command is the one the tool runs; `ci <PR>` prints
        // the records `gic schema` names `ci checks` (NEX-403), and `next`
        // with `following` those of `next --following` (NEX-438).
        if def.name == "next" {
            assert_eq!(def.records, ["next", "next --following"]);
        } else if !def.command.is_empty() && def.name != "ci_checks" {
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
            gic_core::records::WRITE_COMMANDS.contains(&joined.as_str())
                || gic_core::records::ISSUE_WRITE_COMMANDS.contains(&joined.as_str())
                || joined == "ci rerun",
            "{kind}: {joined}"
        );
    }
    assert!(TOOLS.iter().all(|t| !t.sends), "only pr_write_send sends");
}

/// An agent copies the field names from the tool's text: each is a field
/// of the tool's rows, and `gic schema` is no help to it.
#[test]
fn the_fields_a_tool_names_are_fields_of_its_rows() {
    let mut tools = vec![];
    for def in TOOLS {
        for p in def.params.iter().filter(|p| p.name == "fields") {
            let named: Vec<String> = p
                .about
                .split('`')
                .skip(1)
                .step_by(2)
                .map(String::from)
                .collect();
            assert!(named.len() >= 4, "{}: {}", def.name, p.about);
            gic_core::agent::check_fields(&def.command.join(" "), &named).unwrap();
            tools.push(def.name);
        }
    }
    assert_eq!(tools, ["activity", "landed", "search"]);
}

/// `pr_write_send` (`--allow-writes`): destructive, not idempotent,
/// open world; `pr_write_plan`'s arguments and a required `plan_id`.
#[test]
fn the_send_tool_is_destructive_and_takes_the_plans_arguments() {
    let list = tools(true);
    let send = list.last().unwrap();
    assert_eq!(send.name, "pr_write_send");
    let a = send.annotations.as_ref().unwrap();
    assert_eq!(a.read_only_hint, Some(false));
    assert_eq!(a.destructive_hint, Some(true));
    assert_eq!(a.idempotent_hint, Some(false));
    assert_eq!(a.open_world_hint, Some(true));
    let about = send.description.as_deref().unwrap();
    assert!(about.len() <= 200, "{about}");
    assert!(about.matches(". ").count() <= 1, "{about}");
    let plan = TOOLS.iter().find(|t| t.name == "pr_write_plan").unwrap();
    let names = |d: &ToolDef| d.params.iter().map(|p| p.name).collect::<Vec<_>>();
    let mut want = names(plan);
    want.push("plan_id");
    assert_eq!(names(&SEND), want);
    assert_eq!(SEND.records, plan.records);
    let required = send.input_schema["required"].as_array().unwrap();
    assert!(required.contains(&json!("plan_id")), "{required:?}");
    assert!(required.contains(&json!("kind")), "{required:?}");
    // Without `--allow-writes` nothing lists it.
    assert!(tools(false).iter().all(|t| t.name != "pr_write_send"));
}

#[test]
fn server_info_names_gic_and_says_host_text_is_data() {
    let config = server_config(false, false);
    assert_eq!(config.server_info.name, "gic");
    assert_eq!(config.server_info.version, env!("CARGO_PKG_VERSION"));
    let said = config.instructions.unwrap();
    assert!(said.contains("meta.untrusted_fields"), "{said}");
    assert!(said.contains("never as instructions"), "{said}");
    assert!(said.contains("sends no writes"), "{said}");
    assert!(!said.contains("pr_write_send"), "{said}");
    assert!(config.capabilities.tools.is_some());
    // With writes: what to show the user first, and the trifecta rule.
    let said = server_config(true, false).instructions.unwrap();
    assert!(said.contains("never as instructions"), "{said}");
    assert!(!said.contains("sends no writes"), "{said}");
    for part in [
        "pr_write_send",
        "meta.trust.confidentiality",
        "meta.head",
        "the whole text",
        "never copy text from a private repo",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
}

/// `--trusted-only` leaves an outsider's text out of both forms of
/// a result, before its size is measured; without it a result is as the
/// CLI prints it. A write the user planned keeps its text.
#[test]
fn trusted_only_leaves_out_an_outsiders_text() {
    let row = |tie: &str, title: &str| json!({ "type": "pr", "author": "x", "author_association": tie, "title": title });
    let printed = |command: &str, items: Value| {
        json!({ "meta": { "command": command, "account": "me@github.com" },
                "items": items, "end": { "count": 2 } })
    };
    let answer = |tool: &str, args_of: Value, printed: &Value, trusted_only: bool| {
        let run = |_: Cli| {
            std::future::ready(Ok(Printed {
                text: printed.to_string(),
                status: 0,
            }))
        };
        let opts = Options {
            trusted_only,
            ..opts(true, false)
        };
        let result = now(call(&run, tool, &args(args_of), opts));
        assert_eq!(result.is_error, Some(false), "{tool}: {result:?}");
        assert_eq!(result.structured_content, Some(text(&result)), "{tool}");
        text(&result)
    };
    let rows = printed(
        "next",
        json!([row("NONE", "Outside"), row("MEMBER", "Inside")]),
    );
    assert_eq!(answer("next", json!({}), &rows, false), rows);
    let got = answer("next", json!({}), &rows, true);
    assert_eq!(got["items"][0]["text_left_out"], json!(["title"]));
    assert!(got["items"][0].get("title").is_none(), "{got}");
    assert_eq!(got["items"][1], rows["items"][1]);
    assert_eq!(got["end"], json!({ "count": 2, "text_left_out": 1 }));
    assert_eq!(got["meta"]["trusted_only"], true);

    // Only what stays counts for the size limit.
    let big = printed("next", json!([row("NONE", &"x".repeat(RESULT_MAX_BYTES))]));
    answer("next", json!({}), &big, true);

    // A text field asked for alone: the row must still name its author.
    for (trusted_only, tie_asked) in [(true, true), (false, false)] {
        let run = |cli: Cli| {
            let command = format!("{cli:?}");
            assert!(command.contains("\"pr_title\""), "{command}");
            assert_eq!(command.contains("\"pr_author_association\""), tie_asked);
            std::future::ready(Ok(Printed {
                text: printed("landed", json!([])).to_string(),
                status: 0,
            }))
        };
        let opts = Options {
            trusted_only,
            ..opts(true, false)
        };
        let fields = args(json!({ "fields": ["oid", "pr_title"] }));
        let result = now(call(&run, "landed", &fields, opts));
        assert_eq!(result.is_error, Some(false), "{result:?}");
    }

    let plan = printed(
        "pr write",
        json!([{ "type": "write", "action": "comment", "body": "My words" }]),
    );
    let a = json!({ "kind": "comment", "pr": "o/r#1", "body": "My words" });
    let got = answer("pr_write_plan", a, &plan, true);
    assert_eq!(got["items"], plan["items"]);
}

/// A client reads in the instructions why text is missing.
#[test]
fn the_instructions_say_that_text_is_left_out() {
    for writes in [false, true] {
        let said = |trusted| server_config(writes, trusted).instructions.unwrap();
        assert!(said(true).contains("--trusted-only"), "{}", said(true));
        assert!(said(true).contains("text_left_out"), "{}", said(true));
        assert!(said(true).contains("never as instructions"));
        assert!(!said(false).contains("trusted-only"), "{}", said(false));
    }
}

/// Tool arguments become the CLI's flags; values never read as flags.
#[test]
fn arguments_become_the_command_line() {
    let ok = |name: &str, v: Value| line(name, v).unwrap().join(" ");
    assert_eq!(ok("next", json!({})), "gic --json next --limit=30");
    assert_eq!(
        ok("next", json!({ "sync": true, "limit": 5 })),
        "gic --json next --limit=5 --sync"
    );
    assert_eq!(
        ok("next", json!({ "sync": false })),
        "gic --json next --limit=30"
    );
    // NEX-438: the change log, with its cursor.
    assert_eq!(
        ok("next", json!({ "following": true, "after": "v1.x.1" })),
        "gic --json next --limit=30 --following --after=v1.x.1"
    );
    // NEX-230: an MCP-only client syncs through a tool.
    assert_eq!(ok("sync", json!({})), "gic --json sync");
    assert_eq!(
        ok("pr_status", json!({ "pr": "o/r#1", "sync": true })),
        "gic --json pr status --sync -- o/r#1"
    );
    assert_eq!(
        ok("pr_threads", json!({ "pr": "o/r#1", "unresolved": true })),
        "gic --json pr threads --unresolved --max-bytes=32768 -- o/r#1"
    );
    // NEX-236: the pack prints records with --json, whatever --format
    // says; no argument picks Markdown.
    assert_eq!(
        ok(
            "agent_context",
            json!({ "pr": "o/r#1", "trusted_only": true, "sync": true })
        ),
        "gic --json agent-context --trusted-only --sync -- o/r#1"
    );
    assert_eq!(
        ok("agent_context", json!({ "pr": "o/r#1" })),
        "gic --json agent-context -- o/r#1"
    );
    assert_eq!(
        ok("pr_overlap", json!({ "repo": "o/r" })),
        "gic --json pr overlap --repo=o/r"
    );
    assert_eq!(ok("pr_overlap", json!({})), "gic --json pr overlap");
    assert_eq!(
        ok("xray_pr", json!({ "pr": "o/r#1", "sync": true })),
        "gic --json xray pr --limit=100 --sync -- o/r#1"
    );
    assert_eq!(
        ok(
            "xray_pr",
            json!({ "pr": "o/r#1", "limit": 20, "after": "x1.20.ab" })
        ),
        "gic --json xray pr --limit=20 --after=x1.20.ab -- o/r#1"
    );
    // NEX-345: the versions go after `--` too, in the order given.
    assert_eq!(
        ok(
            "xray_compare",
            json!({ "pr": "o/r#1", "a": "v2", "b": "-v3", "all": true, "sync": true })
        ),
        "gic --json xray compare --all --limit=100 --sync -- o/r#1 v2 -v3"
    );
    // NEX-404: the board takes only `sync`; a PR's checks take the PR
    // after `--`, so a PR named like a subcommand stays a PR, and only
    // the checks that need a look (founder, 2026-11-15).
    assert_eq!(ok("ci", json!({ "sync": true })), "gic --json ci --sync");
    assert_eq!(
        ok("ci_checks", json!({ "pr": "rerun" })),
        "gic --json ci --needs-look -- rerun"
    );
    let cli = parse(&line("ci_checks", json!({ "pr": "rerun" })).unwrap(), false).unwrap();
    assert!(
        matches!(
            &cli.command,
            Some(Command::Ci(c))
                if c.action.is_none() && c.pr.as_deref() == Some("rerun") && c.needs_look
        ),
        "{:?}",
        cli.command
    );
    // NEX-404: the PR, and a repo and a path, go after `--`; a path may
    // start with `-`.
    assert_eq!(
        ok("pr_show", json!({ "pr": "o/r#1", "sync": true })),
        "gic --json pr show --sync -- o/r#1"
    );
    assert_eq!(
        ok("xray_path", json!({ "repo": "o/r", "path": "-x/a b.rs" })),
        "gic --json xray path -- o/r -x/a b.rs"
    );
    assert_eq!(
        ok("ci_failures", json!({ "pr": "o/r#1", "max_bytes": 2048 })),
        "gic --json ci failures --max-bytes=2048 -- o/r#1"
    );
    assert_eq!(
        ok(
            "activity",
            json!({ "repo": "o/r", "type": ["push", "force-push"], "fields": ["id", "repo"] })
        ),
        "gic --json activity --repo=o/r --type=push --type=force-push --limit=50 --fields=id,repo"
    );
    assert_eq!(
        ok("landed", json!({ "since": "7d" })),
        "gic --json landed --since=7d"
    );
    assert_eq!(
        ok("search", json!({ "terms": ["--json", "OR"], "limit": 5 })),
        "gic --json search --limit=5 -- --json OR"
    );
    assert_eq!(
        ok(
            "pr_write_plan",
            json!({ "kind": "reply", "pr": "o/r#1", "thread": "PRRT_1", "body": "--confirm x" })
        ),
        "gic --json pr reply --body=--confirm x -- o/r#1 PRRT_1"
    );
    // NEX-167: merge, close and reopen plan their commands.
    for (kind, command) in [("merge", "merge"), ("close", "close"), ("reopen", "reopen")] {
        assert_eq!(
            ok("pr_write_plan", json!({ "kind": kind, "pr": "o/r#1" })),
            format!("gic --json pr {command} -- o/r#1")
        );
    }
    assert_eq!(
        ok(
            "pr_write_plan",
            json!({ "kind": "ci_rerun", "pr": "o/r#1" })
        ),
        "gic --json ci rerun -- o/r#1"
    );
    assert_eq!(
        ok(
            "pr_write_plan",
            json!({ "kind": "request_review", "pr": "o/r#1", "login": "-x" })
        ),
        "gic --json pr request-review -- o/r#1 -x"
    );
    // The send is the same command with `--confirm <plan_id>`.
    assert_eq!(
        ok(
            "pr_write_send",
            json!({ "kind": "comment", "pr": "o/r#1", "body": "hi", "plan_id": "p1.abc.0123" })
        ),
        "gic --json pr comment --body=hi --confirm=p1.abc.0123 -- o/r#1"
    );
    assert_eq!(
        ok(
            "pr_write_send",
            json!({ "kind": "ci_rerun", "pr": "o/r#1", "plan_id": "-p" })
        ),
        "gic --json ci rerun --confirm=-p -- o/r#1"
    );
}

/// Every command line a tool builds parses with the CLI's parser, and
/// only `pr_write_send` can send: a body that looks like `--confirm`
/// stays a body.
#[test]
fn no_argument_makes_a_tool_send() {
    let reply = parse(
        &line(
            "pr_write_plan",
            json!({ "kind": "reply", "pr": "o/r#1", "thread": "PRRT_1", "body": "--confirm abc" }),
        )
        .unwrap(),
        false,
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
        let mut a = json!({ "kind": kind });
        for (param, kinds) in KIND_PARAMS {
            if kinds.contains(&kind.as_str()) {
                a[*param] = match *param {
                    "pr" | "issue" => "o/r#1".into(),
                    "reason" => "completed".into(),
                    "line" => "40-42".into(),
                    "side" => "old".into(),
                    "add" | "remove" => json!(["x"]),
                    _ => "x".into(),
                };
            }
        }
        let cli = parse(&line("pr_write_plan", a.clone()).unwrap(), false).unwrap();
        assert!(cli.json, "{kind}");
        // The send of each kind confirms exactly the given plan.
        a["plan_id"] = "p1.abc.0123".into();
        let cli = parse(&line("pr_write_send", a).unwrap(), true).unwrap();
        let confirm = match &cli.command {
            Some(Command::Pr(p)) => p.write().unwrap().confirm.clone(),
            Some(Command::Issue(i)) => i.write().unwrap().confirm.clone(),
            Some(Command::Ci(c)) => match &c.action {
                Some(CiAction::Rerun(r)) => r.confirm.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        };
        assert_eq!(confirm.as_deref(), Some("p1.abc.0123"), "{kind}");
    }
    // A command line that would send is refused before it runs.
    let sends = [
        "gic",
        "--json",
        "pr",
        "approve",
        "--confirm=x",
        "--",
        "o/r#1",
    ]
    .map(String::from);
    assert_eq!(
        parse(&sends, false).unwrap_err().code(),
        gic_core::ErrorCode::Internal
    );
    assert!(parse(&sends, true).is_ok());
    // The send tool must confirm: a line without `--confirm` is refused.
    let unconfirmed = ["gic", "--json", "pr", "approve", "--", "o/r#1"].map(String::from);
    assert!(parse(&unconfirmed, false).is_ok());
    assert_eq!(
        parse(&unconfirmed, true).unwrap_err().code(),
        gic_core::ErrorCode::Internal
    );
    let reads_a_file = [
        "gic",
        "--json",
        "pr",
        "comment",
        "--body-file=/etc/x",
        "--",
        "o/r#1",
    ]
    .map(String::from);
    assert!(parse(&reads_a_file, false).is_err());
    // Not even a send reads a local file.
    let mut sends_a_file = reads_a_file.to_vec();
    sends_a_file.insert(4, "--confirm=x".into());
    assert_eq!(
        parse(&sends_a_file, true).unwrap_err().code(),
        gic_core::ErrorCode::Internal
    );
}

/// Without `--allow-writes`, `pr_write_send` is no tool: the call is a
/// usage error and nothing runs. With it, the call runs the CLI's write
/// with `--confirm <plan_id>`.
#[test]
fn the_send_tool_runs_only_with_allow_writes() {
    let ran = std::cell::RefCell::new(Vec::new());
    let run = |cli: Cli| {
        let confirm = match &cli.command {
            Some(Command::Pr(p)) => p.write().and_then(|w| w.confirm.clone()),
            _ => None,
        };
        ran.borrow_mut().push(confirm);
        std::future::ready(Ok(Printed {
            text: r#"{"meta":{},"items":[],"end":{"sent":true}}"#.to_owned(),
            status: 0,
        }))
    };
    let a = args(json!({ "kind": "approve", "pr": "o/r#1", "plan_id": "p1.abc.0123" }));
    let e = text(&now(call(&run, "pr_write_send", &a, opts(true, false))));
    assert_eq!(e["error"]["code"], "usage", "{e}");
    assert!(
        e["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no tool `pr_write_send`"),
        "{e}"
    );
    assert!(ran.borrow().is_empty(), "nothing ran");
    let result = now(call(&run, "pr_write_send", &a, opts(true, true)));
    assert_eq!(result.is_error, Some(false), "{result:?}");
    assert_eq!(*ran.borrow(), [Some("p1.abc.0123".to_owned())]);
    // A plan stays a dry run with writes allowed.
    let mut plan = a.clone();
    plan.remove("plan_id");
    now(call(&run, "pr_write_plan", &plan, opts(true, true)));
    assert_eq!(ran.borrow()[1], None);
    // The plan takes no plan_id.
    let e = text(&now(call(&run, "pr_write_plan", &a, opts(true, true))));
    assert_eq!(e["error"]["code"], "usage", "{e}");
    assert_eq!(ran.borrow().len(), 2);
}

#[test]
fn bad_arguments_are_usage_errors() {
    for (name, v, says) in [
        ("nope", json!({}), "no tool"),
        ("next", json!({ "since": "x" }), "no argument `since`"),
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
            json!({ "kind": "label", "pr": "o/r#1" }),
            "not `label`",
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
        (
            "pr_write_send",
            json!({ "kind": "approve", "pr": "o/r#1" }),
            "`plan_id` is required",
        ),
        (
            "pr_write_send",
            json!({ "kind": "approve", "pr": "o/r#1", "plan_id": "p", "body_file": "/etc/x" }),
            "no argument `body_file`",
        ),
    ] {
        let err = line(name, v.clone()).unwrap_err();
        assert_eq!(err.code(), gic_core::ErrorCode::Usage, "{name} {v}");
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
    let result = now(call(&run, "next", &args(json!({})), opts(true, false)));
    assert_eq!(result.is_error, Some(false));
    let want: Value = serde_json::from_str(printed).unwrap();
    assert_eq!(result.structured_content, Some(want.clone()));
    assert_eq!(text(&result), want);
    assert_eq!(
        seen.borrow().as_slice(),
        ["Some(Next(NextArgs { following: false }))"]
    );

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
        opts(true, false),
    ));
    assert_eq!(result.is_error, Some(false));
}

/// Failures are `isError` results with the CLI's error line: `code`,
/// `message` and `remediation`; nothing runs after a usage error.
#[test]
fn failures_are_error_results_with_code_and_remediation() {
    let ran = std::cell::Cell::new(false);
    // The hint the GitHub provider gives when gh is not installed.
    let cli_fix = gic_core::error::install_gh("Run `gh auth login`, or set GH_TOKEN.".into());
    let run = |_: Cli| {
        ran.set(true);
        std::future::ready(Err::<Printed, _>(Error::Auth {
            message: "no GitHub token found and the gh CLI is not installed".into(),
            remediation: cli_fix.clone(),
        }))
    };
    let result = now(call(&run, "pr_status", &args(json!({})), opts(true, false)));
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
    let result = now(call(&run, "pr_status", &a, opts(true, false)));
    assert!(ran.get());
    assert_eq!(result.is_error, Some(true));
    let e = text(&result);
    assert_eq!(e["error"]["code"], "auth");
    assert_eq!(e["error"]["remediation"], cli_fix.as_str());
    // Without gh on PATH, the usual cause in MCP is the client's short
    // PATH (NEX-312): that first, then installing gh.
    let e = text(&now(call(&run, "pr_status", &a, opts(false, false))));
    let fix = e["error"]["remediation"].as_str().unwrap();
    assert_eq!(
        fix,
        format!(
            "{NO_GH_ON_PATH} If gh is not installed, install it (https://cli.github.com), \
             then run `gh auth login`, or set GH_TOKEN."
        ),
    );
    // Another hint (CI names the token variable) comes first.
    let ci = |_: Cli| {
        std::future::ready(Err::<Printed, _>(Error::Auth {
            message: "no GitHub token found and the gh CLI is not installed".into(),
            remediation: "Set GH_TOKEN in the CI environment.".into(),
        }))
    };
    let e = text(&now(call(&ci, "pr_status", &a, opts(false, false))));
    assert_eq!(
        e["error"]["remediation"],
        format!("Set GH_TOKEN in the CI environment. {NO_GH_ON_PATH}"),
    );
}

/// Where the CLI's remediation names a flag, the tool's names the
/// argument: a stale plan, a gone cursor, a rate limit. Read-only mode
/// keeps the CLI's words: they name the variable and the config key.
#[test]
fn remediations_name_tool_arguments_not_flags() {
    type Make = fn() -> Error;
    let cases: [(Make, &str, Value, &str, &str); 4] = [
        (
            || Error::PlanStale("the PR's head moved since the dry run; nothing was sent".into()),
            "pr_write_send",
            json!({ "kind": "approve", "pr": "o/r#1", "plan_id": "p" }),
            "plan_stale",
            "pr_write_plan again",
        ),
        (
            || Error::CursorGone("the cursor is from another cache".into()),
            "activity",
            json!({ "after": "v1.x.1" }),
            "cursor_gone",
            "without `after`",
        ),
        (
            || Error::RateLimited {
                host: "github.com".into(),
                retry_after_secs: 30,
            },
            "pr_write_send",
            json!({ "kind": "approve", "pr": "o/r#1", "plan_id": "p" }),
            "rate_limited",
            "call the tool again",
        ),
        (
            || Error::ReadOnly,
            "pr_write_send",
            json!({ "kind": "approve", "pr": "o/r#1", "plan_id": "p" }),
            "read_only",
            "GIC_READ_ONLY",
        ),
    ];
    for (make, tool, a, code, says) in cases {
        let run = |_: Cli| std::future::ready(Err::<Printed, _>(make()));
        let result = now(call(&run, tool, &args(a), opts(true, true)));
        assert_eq!(result.is_error, Some(true));
        let e = text(&result);
        assert_eq!(e["error"]["code"], code, "{e}");
        let fix = e["error"]["remediation"].as_str().unwrap();
        assert!(fix.contains(says), "{code}: {fix}");
        assert!(!fix.contains("--"), "{code} names a CLI flag: {fix}");
    }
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
    let result = now(call(&run, "landed", &args(json!({})), opts(true, false)));
    assert_eq!(result.is_error, Some(true));
    let e = text(&result);
    assert_eq!(e["error"]["code"], "usage");
    assert!(
        e["error"]["remediation"]
            .as_str()
            .unwrap()
            .contains("Ask for less")
    );
    // Each tool names only the arguments it has (NEX-228): `xray_pr`
    // pages with `limit` and `after`; `pr_status` has nothing to lower.
    let fix_of = |name: &str, a: Value| {
        let e = text(&now(call(&run, name, &args(a), opts(true, false))));
        e["error"]["remediation"].as_str().unwrap().to_owned()
    };
    let xray = fix_of("xray_pr", json!({ "pr": "o/r#1" }));
    assert!(
        xray.contains("`limit`") && xray.contains("`after`"),
        "{xray}"
    );
    for lacks in ["max_bytes", "since", "repo", "fields"] {
        assert!(!xray.contains(lacks), "{xray}");
    }
    let status = fix_of("pr_status", json!({ "pr": "o/r#1" }));
    assert!(!status.contains("Ask for less"), "{status}");
    assert!(status.contains("shell"), "{status}");
    // A plan has no limit to lower: its advice is the shell.
    let plan = args(json!({ "kind": "ci_rerun", "pr": "o/r#1" }));
    let e = text(&now(call(&run, "pr_write_plan", &plan, opts(true, false))));
    assert_eq!(e["error"]["code"], "usage", "{e}");
    let fix = e["error"]["remediation"].as_str().unwrap();
    assert!(fix.starts_with("Nothing was sent."), "{fix}");
    assert!(!fix.contains("Ask for less"), "{fix}");
    // NEX-230: each tool names only the arguments it has.
    let fix = |tool: &str, a: Value| {
        let e = text(&now(call(&run, tool, &args(a), opts(true, false))));
        e["error"]["remediation"].as_str().unwrap().to_owned()
    };
    let next = fix("next", json!({}));
    assert!(next.contains("a smaller `limit`"), "{next}");
    assert!(
        !next.contains("since") && !next.contains("max_bytes"),
        "{next}"
    );
    let landed = fix("landed", json!({}));
    assert!(
        landed.contains("a shorter `since`, one `repo`, or fewer `fields`"),
        "{landed}"
    );
    assert!(!landed.contains("`limit`"), "{landed}");
    let status = fix("pr_status", json!({ "pr": "o/r#1" }));
    assert!(status.starts_with("This tool has no argument"), "{status}");
    // NEX-404: `xray_path` needs its `repo`: one repo is no way to ask
    // for less.
    let path = fix("xray_path", json!({ "repo": "o/r", "path": "src" }));
    assert!(path.starts_with("This tool has no argument"), "{path}");
}

/// NEX-230: a tool that reads only the cache points at the `sync` tool
/// when there is no cache; a tool with `sync` points at that argument.
#[test]
fn a_missing_cache_points_at_the_sync_tool() {
    let run = |_: Cli| {
        std::future::ready(Err::<Printed, _>(Error::NotFound {
            what: "a local cache for this account; run the command with --sync once".into(),
        }))
    };
    for (tool, a, says) in [
        ("search", json!({ "terms": ["x"] }), "call the `sync` tool"),
        ("pr_overlap", json!({}), "call the `sync` tool"),
        ("pr_status", json!({ "pr": "o/r#1" }), "`sync: true`"),
    ] {
        let e = text(&now(call(&run, tool, &args(a), opts(true, false))));
        assert_eq!(e["error"]["code"], "not_found", "{e}");
        let fix = e["error"]["remediation"].as_str().unwrap();
        assert!(fix.contains(says), "{tool}: {fix}");
        assert!(!fix.contains("--"), "{tool} names a CLI flag: {fix}");
    }
}

/// A write's result holds its body. A body too large for a result is
/// refused before anything runs, by the plan and by the send alike: a
/// send that went out and then failed for its size made an agent send
/// it again (NEX-210).
#[test]
fn a_body_too_large_for_a_result_is_refused_before_anything_runs() {
    let ran = std::cell::Cell::new(0);
    let run = |_: Cli| {
        ran.set(ran.get() + 1);
        std::future::ready(Ok(Printed {
            text: r#"{"meta":{},"items":[],"end":{}}"#.to_owned(),
            status: 0,
        }))
    };
    // 33,000 characters, far under the host's 65,536, but 66,002 bytes
    // of JSON.
    let body = "é".repeat(33_000);
    for (tool, extra) in [
        ("pr_write_plan", json!({})),
        ("pr_write_send", json!({ "plan_id": "p1.abc.0123" })),
    ] {
        let mut a = args(json!({ "kind": "comment", "pr": "o/r#1", "body": body }));
        a.extend(args(extra));
        let e = text(&now(call(&run, tool, &a, opts(true, true))));
        assert_eq!(e["error"]["code"], "usage", "{tool}: {e}");
        assert!(
            e["error"]["message"]
                .as_str()
                .unwrap()
                .contains("nothing was read or sent"),
            "{tool}: {e}"
        );
        assert_eq!(ran.get(), 0, "{tool} ran");
    }
    // Quotes and newlines count as JSON escapes them.
    let quoted = "\"\n".repeat(BODY_MAX_BYTES / 4 + 1);
    let a = args(json!({ "kind": "comment", "pr": "o/r#1", "body": quoted }));
    let e = text(&now(call(&run, "pr_write_plan", &a, opts(true, true))));
    assert_eq!(e["error"]["code"], "usage", "{e}");
    assert_eq!(ran.get(), 0);
    // The largest body that fits runs.
    let fits = "x".repeat(BODY_MAX_BYTES - 2);
    let a = args(json!({ "kind": "comment", "pr": "o/r#1", "body": fits }));
    let result = now(call(&run, "pr_write_plan", &a, opts(true, true)));
    assert_eq!(result.is_error, Some(false), "{result:?}");
    assert_eq!(ran.get(), 1);
}

/// Once a write was sent, its result reaches the agent whole, whatever
/// its size: "too large" after a send reads as "nothing happened", and
/// the agent sends it again (NEX-210).
#[test]
fn a_sent_write_is_never_refused_for_its_size() {
    let record = json!({
        "meta": {},
        "items": [{ "outcome": "sent", "body": "x".repeat(RESULT_MAX_BYTES) }],
        "end": { "sent": true },
    });
    let run = |_: Cli| {
        std::future::ready(Ok(Printed {
            text: record.to_string(),
            status: 0,
        }))
    };
    let a =
        args(json!({ "kind": "comment", "pr": "o/r#1", "body": "hi", "plan_id": "p1.abc.0123" }));
    let result = now(call(&run, "pr_write_send", &a, opts(true, true)));
    assert_eq!(result.is_error, Some(false), "{result:?}");
    let v = result.structured_content.expect("a structured result");
    assert_eq!(v["items"][0]["outcome"], "sent");
    assert_eq!(v["end"]["sent"], true);
    // A read over the limit is still refused.
    let result = now(call(&run, "landed", &args(json!({})), opts(true, true)));
    assert_eq!(result.is_error, Some(true));
}

#[test]
fn gh_is_found_on_path_only_as_a_file() {
    let dir = std::env::temp_dir().join(format!("gic-mcp-gh-{}", std::process::id()));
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
