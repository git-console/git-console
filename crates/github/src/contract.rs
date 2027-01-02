//! The fixture contract (NEX-92): our tests read recorded GitHub answers
//! (`tests/fixtures`). GraphQL has no versions, so GitHub can change a
//! shape and the tests would still pass. This replays the query behind
//! each fixture and compares the shapes: keys, JSON types and
//! `errors[].type`. Values differ from week to week and are never
//! compared or printed.
//!
//! `scheduled.yml` runs it weekly and opens a GitHub issue from the
//! report; it never runs in PR CI. By hand (the token comes from `GH_TOKEN`,
//! `GITHUB_TOKEN` or gh):
//! `cargo test -p gic-github --lib -- --ignored --exact contract::tests::fixtures_match_github`

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::{Value, json};

/// How to ask GitHub again for the answer behind some fixtures. Several
/// fixtures can share one replay: the pages of one query have one shape.
enum Replay {
    Graphql(String, Value),
    Rest(&'static str),
}

struct Case {
    fixtures: &'static [&'static str],
    replay: Replay,
}

/// Fixtures the weekly job cannot replay, and why.
const SKIPPED: &[(&str, &str)] = &[
    (
        "history_revert_short_id.json",
        "one real commit (cli/cli 5a46c1c, #726) read with object(expression:), put alone on a history page; the page is not GitHub's, and history_cli_revert.json replays its shape",
    ),
    (
        "history_revert_pr_body.json",
        "one real commit (microsoft/vscode 503e5dc, #726) read with object(expression:), put alone on a history page; the page is not GitHub's, and history_cli_revert.json replays its shape",
    ),
    (
        "history_revert_squash.json",
        "one real commit (microsoft/vscode 9269826, #726) read with object(expression:), put alone on a history page; the page is not GitHub's, and history_cli_revert.json replays its shape",
    ),
    (
        "reverts_by_pr_history.json",
        "real commits of sveltejs/svelte (2026-12) read with HISTORY_FROM, put together on one page; the page is not GitHub's, and history_cli_revert.json replays its shape",
    ),
    (
        "reverts_by_title_history.json",
        "real commits of home-assistant/core (2026-12) read with HISTORY_FROM, put together on one page; the page is not GitHub's, and history_cli_revert.json replays its shape",
    ),
    (
        "reverts_by_number_history.json",
        "real commits of microsoft/playwright (2026-12) read with HISTORY_FROM, put together on one page; the page is not GitHub's, and history_cli_revert.json replays its shape",
    ),
    (
        "issue_fields_forbidden.json",
        "GitHub's answer for a field the token may not read (#614, organization.auditLog on github.com, 2026-11-26, the login cut); no replay can make GitHub refuse the issue fields",
    ),
    (
        "issue_fields_undefined.json",
        "GitHub's answer for a field it does not have, in a fragment (#614, github.com, 2026-11-26); no replay can make GitHub lack the issue fields",
    ),
    (
        "triage_issues_uv.json",
        "astral-sh/uv's open issues updated this month (NEX-424): the set changes daily; the parse tests and the CLI golden read its shape",
    ),
    (
        "triage_repos.json",
        "a batch with one node that does not exist (NEX-424): GitHub answers NOT_FOUND for the whole batch, which the replay cannot keep",
    ),
    (
        "drift_compare_bun_48955_stacked.json",
        "a stacked PR's base branch goes when that PR merges (NEX-387); the shape is replayed by drift_compare_bun_38458.json",
    ),
    (
        "since_my_reviews_five_prs.json",
        "the viewer's own reviews of private PRs, IDs and oids cut (NEX-261)",
    ),
    (
        "my_teams_cut.json",
        "the viewer's own teams, names cut (NEX-273); another token has other teams",
    ),
    (
        "pr_files_sandbox_2.json",
        "a private repo that the Actions token cannot read; REST answers are versioned",
    ),
    (
        "pr_detail_sandbox_9_resolved_thread.json",
        "a private repo that the Actions token cannot read (NEX-199); each comment's publishedAt was set to its createdAt, not read live (NEX-318)",
    ),
    (
        "compare_answers_ratatui_v2_v3.json",
        "every tree answer of one compare (NEX-233); their shape is replayed by compare_trees_ratatui_v2_v3.json",
    ),
    (
        "compare_answers_ratatui_v3_group.json",
        "every answer of one walk of four trees (NEX-233); their shape is replayed by compare_trees4_ratatui_v3_group.json",
    ),
    (
        "pr_life_rust_163731.json",
        "cut to the life line's fields (NEX-383); their shape is replayed by pr_detail_kyverno_18298_life.json",
    ),
    (
        "pr_journey_bevy_23491.json",
        "cut to the journey's fields (NEX-384); their shape is replayed by pr_detail_rust_158734_journey.json",
    ),
    (
        "pr_journey_bun_36087.json",
        "cut to the journey's fields (NEX-384); their shape is replayed by pr_detail_rust_158734_journey.json",
    ),
    (
        "pr_journey_cli_14181.json",
        "cut to the journey's fields (NEX-384); their shape is replayed by pr_detail_rust_158734_journey.json",
    ),
    (
        "pr_journey_k8s_137050.json",
        "cut to the journey's fields (NEX-384); their shape is replayed by pr_detail_rust_158734_journey.json",
    ),
    (
        "pr_journey_vscode_348236.json",
        "cut to the journey's fields with a dismissed approval (NEX-384); their shape is replayed by pr_detail_rust_158734_journey.json",
    ),
    (
        "pr_journey_rust_158734.json",
        "cut to the journey's fields (NEX-384); their shape is replayed by pr_detail_rust_158734_journey.json",
    ),
    (
        "pr_detail_meshmc_9_ghost_author.json",
        "Project-Tick/MeshMC turned its pull requests off (#1053), so GitHub says NOT_FOUND; its shape is replayed by pr_detail_kyverno_18298_bot_approval.json",
    ),
    (
        "write_sandbox_answers.json",
        "mutation answers: a write is never replayed (NEX-167)",
    ),
    (
        "issue_comments_cli_14090_2.json",
        "an older comment page needs the cursor of the page after it (NEX-421); its shape is replayed by the conversation of issue_detail_cli_14090.json",
    ),
    (
        "issue_comments_cli_14090_3.json",
        "an older comment page needs the cursor of the page after it (NEX-421); its shape is replayed by the conversation of issue_detail_cli_14090.json",
    ),
    (
        "pr_commits_prek_3014_main.json",
        "the answer before a base change, rebuilt from the answer after it (NEX-239), with baseRefName main (NEX-427); its shape is replayed by pr_commits_prek_3014.json",
    ),
    (
        "pr_commits_prek_3014_hook_impl.json",
        "the answer on 2026-11-13, after the first base change (NEX-239), before GitHub moved the PR back to main and it merged; its shape is replayed by pr_commits_prek_3014.json",
    ),
];

/// The detail fixtures were recorded before #634 asked `isRequired`:
/// their replays do not ask it either (`required: false`), so the shapes
/// compare.
///
/// #666: the fixtures with review threads were recorded with each
/// comment's `databaseId`. On 2026-11-24 GitHub's `fullDatabaseId` of
/// each comment was read by thread ID (`nodes(ids:)`, 153 comments in 21
/// fixtures): each was the same number as a string, and it took the
/// place of `databaseId` in the file. hol-guard is gone: its 6 were set
/// from `databaseId`, not read live.
/// `threads_page_cli_14952_full_database_id.json` is a whole answer to
/// the query as sent since.
fn by_number(owner: &str, name: &str, number: u64) -> Replay {
    Replay::Graphql(
        crate::detail::BY_NUMBER.into(),
        json!({ "owner": owner, "name": name, "number": number, "required": false }),
    )
}

fn by_id(id: &str) -> Replay {
    Replay::Graphql(
        crate::detail::QUERY.into(),
        json!({ "id": id, "required": false }),
    )
}

/// cli/cli's node ID. Old-format IDs still resolve.
const CLI_REPO: &str = "MDEwOlJlcG9zaXRvcnkyMTI2MTMwNDk=";

fn cases() -> Vec<Case> {
    let blobs = [
        "e2d5ae54e7d03ea4268e2536ecd9cf3a08efdf47", // README.md: text
        "351859b0fc8955f18b162056fb3095ffce95fc13", // a PNG: binary
        "0000000000000000000000000000000000000000", // missing: null
        "d793bd80f1384120ccc0d99e036a0da2c4026f8b", // a tree: {}
        "e49624a622f0815134aaaa271e7a697a5c040e71", // a 12 MB zip
    ]
    .map(String::from);
    let (blob_query, blob_vars) = crate::blobs::batch_query("cli", "cli", &blobs);
    // NEX-365: twenty files of cli/cli#14356's head by path, in one
    // query.
    let twenty = [
        ".github/codeql/queries/examples/UnsanitizedResponseToTerminalBad.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/hits_base64_after_json.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/hits_iocopy_crossfunc.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/hits_readall_intraproc.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/hits_scanner_crossfunc.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/hits_untrusted_raw.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/misses_contentout.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/misses_decoder_decode.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/misses_disk_roundtrip.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/misses_file_sink.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/misses_untrusted_string.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/pkg/iostreams/iostreams.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/vendor/github.com/cli/go-gh/v2/pkg/asciisanitizer/sanitizer.go",
        ".github/codeql/tests/unsanitized-response-to-terminal/vendor/golang.org/x/text/transform/reader.go",
        "cmd/gen-docs/main_test.go",
        "git/errors.go",
        "git/test.go",
        "internal/browser/stub.go",
        "internal/build/build.go",
        "internal/ci/ci.go",
    ];
    let mut twenty_vars = json!({ "owner": "cli", "name": "cli" });
    for (i, path) in twenty.iter().enumerate() {
        twenty_vars[format!("e{i}")] =
            format!("10d0a4591217edf0fb74d8a73c393645b87c6c17^{{tree}}:{path}").into();
    }
    let issue_search = |q: &str| {
        Replay::Graphql(
            crate::issues::SEARCH.into(),
            json!({ "q": q, "first": 25, "after": null }),
        )
    };
    let issue = |owner: &str, name: &str, number: u64| {
        Replay::Graphql(
            crate::issues::BY_NUMBER.into(),
            json!({ "owner": owner, "name": name, "number": number }),
        )
    };
    vec![
        // NEX-421: issue tabs and an issue's detail.
        Case {
            fixtures: &["issue_search_uv_closed_linked.json"],
            replay: issue_search(
                "repo:astral-sh/uv is:issue is:closed linked:pr sort:updated-desc",
            ),
        },
        Case {
            fixtures: &["issue_search_cli_parent.json"],
            replay: issue_search("repo:cli/cli is:issue has:parent-issue sort:updated-desc"),
        },
        Case {
            fixtures: &["issue_search_cli_reopened.json"],
            replay: issue_search("repo:cli/cli is:issue is:open reason:reopened sort:updated-desc"),
        },
        Case {
            fixtures: &["issue_search_cli_closed.json"],
            replay: issue_search("repo:cli/cli is:issue is:closed sort:updated-desc"),
        },
        Case {
            fixtures: &["issue_detail_uv_23202.json"],
            replay: issue("astral-sh", "uv", 23202),
        },
        Case {
            fixtures: &["issue_detail_uv_22579.json"],
            replay: issue("astral-sh", "uv", 22579),
        },
        Case {
            fixtures: &["issue_detail_cli_14090.json"],
            replay: issue("cli", "cli", 14090),
        },
        // NEX-423: what an issue names, by node ID: sub-issues and a
        // parent (cli/cli#14529), blockers (astral-sh/ty#3556).
        Case {
            fixtures: &["issue_related_cli_14529.json"],
            replay: Replay::Graphql(
                crate::issues::RELATED.into(),
                json!({ "id": "I_kwDODKw3uc8AAAABTSoO1A" }),
            ),
        },
        Case {
            fixtures: &["issue_related_ty_3556.json"],
            replay: Replay::Graphql(
                crate::issues::RELATED.into(),
                json!({ "id": "I_kwDOOje-Bs8AAAABDkaUEQ" }),
            ),
        },
        // NEX-425: the prepare step of an issue write and its lookups.
        Case {
            fixtures: &["issue_write_context_uv_22579.json"],
            replay: Replay::Graphql(
                crate::issue_write::CONTEXT.into(),
                json!({ "owner": "astral-sh", "name": "uv", "number": 22579 }),
            ),
        },
        Case {
            fixtures: &["issue_write_label_uv_bug.json"],
            replay: Replay::Graphql(
                crate::issue_write::LABEL.into(),
                json!({ "owner": "astral-sh", "name": "uv", "label": "bug" }),
            ),
        },
        Case {
            fixtures: &["issue_write_label_uv_missing.json"],
            replay: Replay::Graphql(
                crate::issue_write::LABEL.into(),
                json!({ "owner": "astral-sh", "name": "uv", "label": "no-such-label-gic" }),
            ),
        },
        Case {
            fixtures: &["issue_write_assignable_uv.json"],
            replay: Replay::Graphql(
                crate::issue_write::ASSIGNABLE.into(),
                json!({ "owner": "astral-sh", "name": "uv", "login": "charliermarsh" }),
            ),
        },
        Case {
            fixtures: &["issue_write_duplicate_uv_23202.json"],
            replay: Replay::Graphql(
                crate::issue_write::DUPLICATE.into(),
                json!({ "owner": "astral-sh", "name": "uv", "number": 23202 }),
            ),
        },
        Case {
            fixtures: &["issue_write_target_ruff.json"],
            replay: Replay::Graphql(
                crate::issue_write::TARGET.into(),
                json!({ "owner": "astral-sh", "name": "ruff" }),
            ),
        },
        Case {
            fixtures: &["pr_detail_cli_13788.json"],
            replay: by_id("PR_kwDODKw3uc7tijZP"),
        },
        Case {
            fixtures: &["pr_detail_cli_14318.json"],
            replay: by_id("PR_kwDODKw3uc8AAAABB3lxFw"),
        },
        Case {
            fixtures: &["pr_detail_k8s_142412.json"],
            replay: by_id("PR_kwDOAToIks8AAAABFGvQpg"),
        },
        Case {
            fixtures: &["pr_detail_cli_14474.json"],
            replay: by_number("cli", "cli", 14474),
        },
        // NEX-388: threads whose range moved; each comment's start line.
        Case {
            fixtures: &["pr_detail_cli_14952_moved_threads.json"],
            replay: by_number("cli", "cli", 14952),
        },
        // NEX-318: a thread comment sent 6 minutes after it was drafted.
        Case {
            fixtures: &["pr_detail_cli_14796_published_later.json"],
            replay: by_number("cli", "cli", 14796),
        },
        // NEX-39: a layer of a native stack, with the stack's layers.
        Case {
            fixtures: &["pr_detail_cli_13953_stack.json"],
            replay: by_number("cli", "cli", 13953),
        },
        // NEX-131: a stacked layer, and its stack base and layers.
        Case {
            fixtures: &["pr_detail_cli_14453_stack.json"],
            replay: by_number("cli", "cli", 14453),
        },
        Case {
            fixtures: &["stack_base_cli_14457.json"],
            replay: Replay::Graphql(
                crate::detail::STACK_BASE.into(),
                json!({
                    "owner": "cli", "name": "cli", "base": "refs/heads/trunk",
                    "stack": "PRS_kwDODKw3uc4AESU_",
                }),
            ),
        },
        // NEX-151: an approval and a later comment; a `null` decision
        // with an approval; an approval with open threads.
        Case {
            fixtures: &["pr_detail_cli_14475_opinions.json"],
            replay: by_number("cli", "cli", 14475),
        },
        // NEX-388: the repo is gone, so the comments' `startLine` was
        // set from the thread's old `startLine` (one range: 19 to 28;
        // equal to `line` became `null`), not read live. NEX-318: and
        // each comment's `publishedAt` was set to its `createdAt`.
        // #666: and each comment's `fullDatabaseId` from its `databaseId`.
        Case {
            fixtures: &["pr_detail_hol_guard_3537_no_decision.json"],
            replay: by_number("hashgraph-online", "hol-guard", 3537),
        },
        // NEX-237: a Copilot approval alone (a bot), and an app's PR
        // (Dependabot).
        Case {
            fixtures: &[
                "pr_detail_kyverno_18298_bot_approval.json",
                "pr_detail_kyverno_18298_life.json",
            ],
            replay: by_number("kyverno", "kyverno", 18298),
        },
        Case {
            fixtures: &["pr_detail_cli_14766_app_author.json"],
            replay: by_number("cli", "cli", 14766),
        },
        Case {
            fixtures: &["pr_detail_abacus_8074_open_threads.json"],
            replay: by_number("deepmodeling", "abacus-develop", 8074),
        },
        // NEX-95: a head whose CI history GitHub deleted.
        Case {
            fixtures: &["pr_detail_cli_11149_expired.json"],
            replay: by_number("cli", "cli", 11149),
        },
        // NEX-384: the journey's events, approvals and who merged (a bot).
        Case {
            fixtures: &["pr_detail_rust_158734_journey.json"],
            replay: by_number("rust-lang", "rust", 158_734),
        },
        Case {
            fixtures: &["pr_detail_pytorch_196435.json"],
            replay: by_number("pytorch", "pytorch", 196_435),
        },
        Case {
            fixtures: &["pr_detail_zephyr_105183.json"],
            replay: by_number("zephyrproject-rtos", "zephyr", 105_183),
        },
        // NEX-161: the conversation, with comments GitHub hid, and a
        // hidden review comment.
        Case {
            fixtures: &["pr_detail_node_65794_conversation.json"],
            replay: by_number("nodejs", "node", 65794),
        },
        Case {
            fixtures: &["pr_detail_node_66524_minimized_thread.json"],
            replay: by_number("nodejs", "node", 66524),
        },
        // NEX-372: the reviews' text (a person's, a bot's and a thread
        // reply's), and comments that name people after their last word.
        Case {
            fixtures: &["pr_detail_cli_13899_asked.json"],
            replay: by_number("cli", "cli", 13899),
        },
        // #676: the viewer's unsent review, asked as a single read sends
        // the query. The account that recorded it had none there.
        Case {
            fixtures: &["pr_detail_cli_15152_pending_asked.json"],
            replay: Replay::Graphql(
                crate::detail::BY_NUMBER.into(),
                json!({ "owner": "cli", "name": "cli", "number": 15_152 }),
            ),
        },
        // #411: the threads after the first 100. The cursor names the
        // 100th thread by its creation time and ID; it holds while that
        // thread does.
        // NEX-388: its threads changed after the cut, so the comments'
        // `startLine` was set from the thread's old `startLine` (one
        // range: 171 to 182), not read live.
        Case {
            fixtures: &["threads_page_k8s_140665.json"],
            replay: Replay::Graphql(
                crate::detail::THREADS_PAGE.into(),
                json!({
                    "id": "PR_kwDOAToIks7yyMpU",
                    "after": "Y3Vyc29yOnYyOpK0MjAyNi0xMS0wM1QxMzoxMDowM1rOsyKv3Q==",
                }),
            ),
        },
        // #666: threads 2 to 7 of a merged PR, as GitHub answers the
        // page with `fullDatabaseId` (read 2026-11-24). The cursor names
        // the first thread.
        Case {
            fixtures: &["threads_page_cli_14952_full_database_id.json"],
            replay: Replay::Graphql(
                crate::detail::THREADS_PAGE.into(),
                json!({
                    "id": "PR_kwDODKw3uc8AAAABNL0qrw",
                    "after": "Y3Vyc29yOnYyOpK0MjAyNi0xMS0wNVQyMjo0MzowOVrOtE2c9A==",
                }),
            ),
        },
        Case {
            fixtures: &["merge_behind_servo_48468.json"],
            replay: by_number("servo", "servo", 48468),
        },
        Case {
            fixtures: &["pr_detail_wip_744_auto_merge.json"],
            replay: by_number("motlin", "wip", 744),
        },
        Case {
            fixtures: &["merge_clean_servo_48224.json"],
            replay: by_number("servo", "servo", 48224),
        },
        Case {
            fixtures: &["merge_queued_servo_48441.json"],
            replay: by_number("servo", "servo", 48441),
        },
        Case {
            fixtures: &["merge_dirty_cli_13798.json"],
            replay: by_number("cli", "cli", 13798),
        },
        Case {
            fixtures: &["merge_draft_cli_13894.json"],
            replay: by_number("cli", "cli", 13894),
        },
        Case {
            fixtures: &["merge_rulesets_zephyr_120221.json"],
            replay: by_number("zephyrproject-rtos", "zephyr", 120_221),
        },
        Case {
            fixtures: &["base_rules_grafana_main.json"],
            replay: Replay::Graphql(
                concat!(
                    "query { repository(owner: \"grafana\", name: \"grafana\") {\n",
                    "  ref(qualifiedName: \"refs/heads/main\") { ...BaseRules }\n",
                    "} }\n",
                    include_str!("base_rules.graphql")
                )
                .into(),
                json!({}),
            ),
        },
        // #634: the base rules behind the `isRequired` pages below:
        // home-assistant/core's dev (rulesets bound to apps) and cpython's
        // main (branch protection only).
        Case {
            fixtures: &["base_rules_home_assistant_dev.json"],
            replay: Replay::Graphql(
                concat!(
                    "query { repository(owner: \"home-assistant\", name: \"core\") {\n",
                    "  ref(qualifiedName: \"refs/heads/dev\") { ...BaseRules }\n",
                    "} }\n",
                    include_str!("base_rules.graphql")
                )
                .into(),
                json!({}),
            ),
        },
        Case {
            fixtures: &["base_rules_cpython_main.json"],
            replay: Replay::Graphql(
                concat!(
                    "query { repository(owner: \"python\", name: \"cpython\") {\n",
                    "  ref(qualifiedName: \"refs/heads/main\") { ...BaseRules }\n",
                    "} }\n",
                    include_str!("base_rules.graphql")
                )
                .into(),
                json!({}),
            ),
        },
        // Review of #636: the detail's first page of checks with
        // `isRequired` asked, as a single read sends it.
        Case {
            fixtures: &["pr_detail_home_assistant_193367_required.json"],
            replay: Replay::Graphql(
                crate::detail::BY_NUMBER.into(),
                json!({ "owner": "home-assistant", "name": "core", "number": 193_367 }),
            ),
        },
        // #634: each check's `isRequired` for its PR (a status and check
        // runs). The head can move; a new head has the same shape.
        Case {
            fixtures: &["checks_page_home_assistant_193367.json"],
            replay: Replay::Graphql(
                crate::checks::PAGE.into(),
                json!({
                    "id": "C_kwDOAMSrodoAKDUyMzkwOTcyMDEzNWY0Yzc4MGFlNDliYzM2MDI0Y2YzMDNmZDhhOGM",
                    "after": "MA==",
                    "pr": "PR_kwDOAMSroc8AAAABQVRljw",
                }),
            ),
        },
        Case {
            fixtures: &["checks_page_cpython_162252.json"],
            replay: Replay::Graphql(
                crate::checks::PAGE.into(),
                json!({
                    "id": "C_kwDOBN0Z8doAKDViY2M3MjdmMTcyOTBiY2ViZmE3ZmYxYTZjNWMwOWI5ZDQwNDgwZjk",
                    "after": "MA==",
                    "pr": "PR_kwDOBN0Z8c8AAAABQRK0dA",
                }),
            ),
        },
        Case {
            fixtures: &[
                "checks_page_pytorch_196435_2.json",
                "checks_page_pytorch_196435_3.json",
                "checks_page_pytorch_196435_4.json",
            ],
            replay: Replay::Graphql(
                crate::checks::PAGE.into(),
                json!({
                    "id": "C_kwDOA-j9z9oAKDY1ODhlOGY0M2E1MDgxNjY4NGU1NzBmMzc0NzU1OTFkNjhlYmNlMjg",
                    "after": "MTAw",
                    // Recorded before #634: no `isRequired`.
                    "required": false,
                }),
            ),
        },
        // NEX-406: check-run titles and status descriptions (grafana), and
        // runs on their second attempt (uv; the page is cut to 6 checks).
        Case {
            fixtures: &["checks_page_grafana_137900.json"],
            replay: Replay::Graphql(
                crate::checks::PAGE.into(),
                json!({
                    "id": "C_kwDOAOaWjdoAKDM5NzIzMzRjOTk0ODIxNTI3OGM4MWMwNjRjNjFhZjZhNTgyZDQyNGY",
                    "after": "MA==",
                    // Recorded before #634: no `isRequired`.
                    "required": false,
                }),
            ),
        },
        Case {
            fixtures: &["checks_page_uv_23223.json"],
            replay: Replay::Graphql(
                crate::checks::PAGE.into(),
                json!({
                    "id": "C_kwDOKbIFZdoAKDBjODA2YTMyMjNkMjA1NGRmYzliODFjODI3MGU1YmIwZDBjYjA4MjQ",
                    "after": "MA==",
                    // Recorded before #634: no `isRequired`.
                    "required": false,
                }),
            ),
        },
        Case {
            fixtures: &["waiting_three_prs.json"],
            replay: Replay::Graphql(
                crate::checks::WAITING.into(),
                json!({ "ids": [
                    "PR_kwDODKw3uc8AAAABEKH9eQ",
                    "PR_kwDOA5AKIc7JRgFI",
                    "PR_kwDOA5AKIc8AAAABFYcbaw",
                ] }),
            ),
        },
        Case {
            fixtures: &["review_asks_cli_four_prs.json"],
            replay: Replay::Graphql(
                crate::asks::QUERY.into(),
                json!({ "ids": [
                    "PR_kwDODKw3uc8AAAABJwiFQg",
                    "PR_kwDODKw3uc6K9Q9r",
                    "PR_kwDODKw3uc8AAAABLE_4eQ",
                    "PR_kwDODKw3uc8AAAABLKVR8g",
                ] }),
            ),
        },
        // NEX-261: two groups of two, an issue alone, an issue a merged
        // PR also closes, and a PR that closes none.
        Case {
            fixtures: &["issue_links_cli_five_prs.json"],
            replay: Replay::Graphql(
                crate::links::QUERY.into(),
                json!({ "ids": [
                    "PR_kwDODKw3uc7uRzzA",
                    "PR_kwDODKw3uc7tijZP",
                    "PR_kwDODKw3uc8AAAABLE_4eQ",
                    "PR_kwDODKw3uc6jcF1R",
                    "PR_kwDODKw3uc8AAAABJwiFQg",
                ] }),
            ),
        },
        Case {
            fixtures: &["issue_links_ci_cli_four_prs.json"],
            replay: Replay::Graphql(
                crate::links::ROLLUPS.into(),
                json!({ "ids": [
                    "PR_kwDODKw3uc7YJqVF",
                    "PR_kwDODKw3uc7uRzzA",
                    "PR_kwDODKw3uc7sNeYY",
                    "PR_kwDODKw3uc7tijZP",
                ] }),
            ),
        },
        Case {
            fixtures: &["states_cli.json"],
            replay: Replay::Graphql(
                crate::states::STATES.into(),
                json!({ "ids": ["PR_kwDODKw3uc8AAAABEKVfxA", "PR_kwDODKw3uc6AVDMZ"] }),
            ),
        },
        Case {
            fixtures: &["states_missing_cli.json"],
            replay: Replay::Graphql(
                crate::states::STATES.into(),
                json!({ "ids": ["PR_kwDODKw3uc8AAAABEKVfxA", "PR_kwDODKw3uc4AAAAAAAAAAA"] }),
            ),
        },
        // #645: a repo with 747 labels, and the known names past 100.
        Case {
            fixtures: &["triage_repos_vscode.json"],
            replay: Replay::Graphql(
                crate::triage::REPOS.into(),
                json!({ "ids": ["MDEwOlJlcG9zaXRvcnk0MTg4MTkwMA=="] }),
            ),
        },
        // #645: an open issue, one that does not exist, a closed one, and
        // one that moved from microsoft/vscode, asked by its old repo's ID.
        Case {
            fixtures: &["issue_states_cli.json"],
            replay: Replay::Graphql(
                crate::states::ISSUES.into(),
                json!({ "ids": [
                    "I_kwDODKw3uc8AAAABh2_q0g",
                    "I_kwDODKw3uc4AAAAB",
                    "I_kwDODKw3uc8AAAABh6kXxg",
                    "I_kwDOAn8RLM7JnR-V",
                ] }),
            ),
        },
        // NEX-160: the list's fields of PRs that are MERGEABLE,
        // CONFLICTING and UNKNOWN (GitHub still checking).
        Case {
            fixtures: &["list_mergeable_states.json"],
            replay: Replay::Graphql(
                crate::search::BY_IDS.into(),
                json!({ "ids": [
                    "PR_kwDODKw3uc8AAAABGhmklA",
                    "PR_kwDODKw3uc7ydmf8",
                    "PR_kwDOAEVQ_M6Y3A71",
                ] }),
            ),
        },
        Case {
            fixtures: &["history_cli_revert.json"],
            replay: Replay::Graphql(
                crate::landed::HISTORY.into(),
                json!({ "id": CLI_REPO, "after": null }),
            ),
        },
        // #908: the default branch and its tip's time alone.
        Case {
            fixtures: &["default_branch_tip_cli.json"],
            replay: Replay::Graphql(crate::landed::DEFAULT_TIP.into(), json!({ "id": CLI_REPO })),
        },
        // NEX-175: the history below a stored commit, cut to 3, and the
        // PRs merged in a past window. Neither answer changes.
        Case {
            fixtures: &["history_from_cli.json"],
            replay: Replay::Graphql(
                crate::landed::HISTORY_FROM.into(),
                json!({
                    "id": CLI_REPO,
                    "oid": "1863cb7c0f1d27e9479a95edb30ba97fcc6c01b1",
                    "after": null,
                }),
            ),
        },
        Case {
            fixtures: &["merged_search_cli.json"],
            replay: Replay::Graphql(
                crate::landed::MERGED_SEARCH.into(),
                json!({
                    "q": "repo:cli/cli is:pr is:merged base:trunk merged:2026-09-29T12:00:00Z..2026-09-30T18:00:00Z",
                    "after": null,
                }),
            ),
        },
        // The size of a merged PR and of an open one, and of a
        // number that is no PR.
        Case {
            fixtures: &["landed_pr_sizes_cli.json"],
            replay: Replay::Graphql(
                crate::landed::pr_sizes_query(2),
                json!({ "id": CLI_REPO, "n0": 14918, "n1": 9847 }),
            ),
        },
        Case {
            fixtures: &["landed_pr_sizes_missing_cli.json"],
            replay: Replay::Graphql(
                crate::landed::pr_sizes_query(1),
                json!({ "id": CLI_REPO, "n0": 999_999 }),
            ),
        },
        // What a revert reverts: the PRs that brought the reverts, and the
        // merge commits of the PRs they name.
        Case {
            fixtures: &["reverts_by_title_own.json"],
            replay: Replay::Graphql(
                crate::reverts::own_query(2),
                json!({ "id": "MDEwOlJlcG9zaXRvcnkxMjg4ODk5Mw==", "n0": "15d0c2c14b6f0ea4538d2c3b965e94affc3e3c74", "n1": "0afdbe2b9b72e1fafd693d49d1e348baf878c841" }),
            ),
        },
        Case {
            fixtures: &["reverts_by_number_own.json"],
            replay: Replay::Graphql(
                crate::reverts::own_query(2),
                json!({ "id": "MDEwOlJlcG9zaXRvcnkyMjE5ODE4OTE=", "n0": "0462c49637a149cbbff85274b0485078d9feb73e", "n1": "09bb9d060ead2e668c9cb45af0498571e924c08f" }),
            ),
        },
        Case {
            fixtures: &["reverts_by_pr_prs.json"],
            replay: Replay::Graphql(
                crate::reverts::prs_query(3),
                json!({ "id": "MDEwOlJlcG9zaXRvcnk3NDI5MzMyMQ==", "n0": 19013, "n1": 19691, "n2": 19974 }),
            ),
        },
        Case {
            fixtures: &["reverts_by_title_prs.json"],
            replay: Replay::Graphql(
                crate::reverts::prs_query(2),
                json!({ "id": "MDEwOlJlcG9zaXRvcnkxMjg4ODk5Mw==", "n0": 197523, "n1": 197618 }),
            ),
        },
        Case {
            fixtures: &["reverts_by_number_prs.json"],
            replay: Replay::Graphql(
                crate::reverts::prs_query(2),
                json!({ "id": "MDEwOlJlcG9zaXRvcnkyMjE5ODE4OTE=", "n0": 43363, "n1": 44010 }),
            ),
        },
        Case {
            fixtures: &["reverts_rebased_pr.json"],
            replay: Replay::Graphql(
                crate::reverts::prs_query(1),
                json!({ "id": "MDEwOlJlcG9zaXRvcnkzMjI0ODQ3MDA=", "n0": 11042 }),
            ),
        },
        // The closing links of merged PRs (#613): one with an issue, one
        // with none, an open PR, and a number that is no PR.
        Case {
            fixtures: &["landed_pr_closes_cli.json"],
            replay: Replay::Graphql(
                crate::landed::pr_closes_query(3),
                json!({ "id": CLI_REPO, "n0": 15009, "n1": 14918, "n2": 9847 }),
            ),
        },
        Case {
            fixtures: &["landed_pr_closes_missing_cli.json"],
            replay: Replay::Graphql(
                crate::landed::pr_closes_query(1),
                json!({ "id": CLI_REPO, "n0": 999_999 }),
            ),
        },
        // The PRs of pushed commits (founder report 2026-11-06): a stack,
        // a merged PR at a later head, none, and an unknown commit.
        Case {
            fixtures: &["push_prs_cli.json"],
            replay: Replay::Graphql(
                crate::landed::push_prs_query(4),
                json!({
                    "id": CLI_REPO,
                    "o0": "7ab99285057425a0b4bd3838dbea45f5cb2ad0e4",
                    "o1": "287907632527bf0a138569cb0eaa8f744d6f336d",
                    "o2": "62fc54050596d4eb9dc37559786268fabec93a54",
                    "o3": "0000000000000000000000000000000000000001",
                }),
            ),
        },
        // NEX-319: pushes to a stack's branches. The commits give only
        // the PR of the layer below; the branches' own PRs give each
        // push's PR: by its head, by a force push, and in a reused branch.
        Case {
            fixtures: &["push_prs_stack_cli.json"],
            replay: Replay::Graphql(
                crate::landed::push_prs_query(3),
                json!({
                    "id": CLI_REPO,
                    "o0": "0f95a906f44f80ce4c718d664bc238e4e8cee8b6",
                    "o1": "810eba8083328420293efab653503c506dd76dc7",
                    "o2": "3138921e9d0854c84d1b7d96001f48df9b7d7bea",
                }),
            ),
        },
        Case {
            fixtures: &["push_branch_prs_stack_cli.json"],
            replay: Replay::Graphql(
                crate::landed::branch_prs_query(2),
                json!({
                    "id": CLI_REPO,
                    "h0": "bagtoad/triage-ghmock-schema",
                    "h1": "bagtoad/triage-ghmock-skill",
                }),
            ),
        },
        // NEX-367: the branches of the pushes in `push_prs_cli.json`. A
        // PR whose force push replaced the pushed commit, a branch with no
        // PR, and a PR at a later head after a plain push.
        Case {
            fixtures: &["push_branch_prs_cli.json"],
            replay: Replay::Graphql(
                crate::landed::branch_prs_query(4),
                json!({
                    "id": CLI_REPO,
                    "h0": "bagtoad/triage-ghmock-scaffolding",
                    "h1": "gone",
                    "h2": "tidy-dev-merge-blocker",
                    "h3": "williammartin-git-real-repo-test-harness",
                }),
            ),
        },
        // NEX-358: pushes to oven-sh/bun, where GitHub takes about 0.4 s
        // per commit: three PRs by their commits and two pushes with none.
        // NEX-367: those five branches' PRs, which name one push as a head.
        Case {
            fixtures: &["push_prs_bun.json"],
            replay: Replay::Graphql(
                crate::landed::push_prs_query(5),
                json!({
                    "id": "R_kgDOFVKCyQ",
                    "o0": "4ac64575accd51420eb4c83bfe2dc8903822ac7b",
                    "o1": "b62d00014ab191c33533347f75dc79a4a5c725be",
                    "o2": "6e067f36ae76d4ded1dc4bf43f05fa072f996c67",
                    "o3": "0d9f82062cfffc841b59d02e9677e5be43b7a7cb",
                    "o4": "bd765e81b3071e8b225e35df80516821ac7e2fa4",
                }),
            ),
        },
        Case {
            fixtures: &["push_branch_prs_bun.json"],
            replay: Replay::Graphql(
                crate::landed::branch_prs_query(5),
                json!({
                    "id": "R_kgDOFVKCyQ",
                    "h0": "robobun/306902d5/jest-snapshot-cause-instanceof-error",
                    "h1": "robobun/48cec0f4/preload-stubs-follow-environment",
                    "h2": "robobun/86391600/codegen-sources-list",
                    "h3": "robobun/a4c80bea/npmrc-certfile-keyfile",
                    "h4": "robobun/bbdd64b4/restored-spy-under-fake-timers",
                }),
            ),
        },
        // NEX-319: a closed PR and a new one from the same branch.
        Case {
            fixtures: &["push_branch_prs_uv.json"],
            replay: Replay::Graphql(
                crate::landed::branch_prs_query(1),
                json!({ "id": "R_kgDOKbIFZQ", "h0": "konsti/variant-json-fetch" }),
            ),
        },
        // NEX-333: GitHub's rollup of landed commits: a state failing in
        // Buildkite, a passing one, an unknown commit; the contexts of a
        // commit status, of another app's check run, and two pages.
        Case {
            fixtures: &["landed_rollups_bun.json"],
            replay: Replay::Graphql(
                crate::rollups::states_query(3),
                json!({
                    "id": "MDEwOlJlcG9zaXRvcnkzNTc3Mjg5Njk=",
                    "o0": "750f232afe545b1f63c1e5adbf76fb6b38717279",
                    "o1": "89452d2ac13773aee8a6d632c4c30074bd1bb4fa",
                    "o2": "0000000000000000000000000000000000000001",
                }),
            ),
        },
        // The number of their checks by state: a failed status; and two
        // cancelled jobs, a failed job and an unknown commit.
        Case {
            fixtures: &["landed_rollup_counts_bun.json"],
            replay: Replay::Graphql(
                crate::rollups::counts_query(1),
                json!({
                    "id": "MDEwOlJlcG9zaXRvcnkzNTc3Mjg5Njk=",
                    "o0": "750f232afe545b1f63c1e5adbf76fb6b38717279",
                }),
            ),
        },
        Case {
            fixtures: &["landed_rollup_counts_uv.json"],
            replay: Replay::Graphql(
                crate::rollups::counts_query(3),
                json!({
                    "id": "R_kgDOKbIFZQ",
                    "o0": "b492c3c59a1a2fb403ea25774dd1bcf0c3df1715",
                    "o1": "eecb251e6d665098df4f97824567f218ac347efa",
                    "o2": "0000000000000000000000000000000000000001",
                }),
            ),
        },
        Case {
            fixtures: &["landed_rollup_contexts_bun.json"],
            replay: Replay::Graphql(
                crate::rollups::contexts_query(1),
                json!({
                    "id": "MDEwOlJlcG9zaXRvcnkzNTc3Mjg5Njk=",
                    "o0": "750f232afe545b1f63c1e5adbf76fb6b38717279",
                }),
            ),
        },
        Case {
            fixtures: &["landed_rollup_contexts_ruff.json"],
            replay: Replay::Graphql(
                crate::rollups::contexts_query(1),
                json!({
                    "id": "R_kgDOHy0BzQ",
                    "o0": "b9959a107fb16eedc4a601abd80b066c45e03f0f",
                }),
            ),
        },
        Case {
            fixtures: &["landed_rollup_contexts_uv.json"],
            replay: Replay::Graphql(
                crate::rollups::contexts_query(1),
                json!({
                    "id": "R_kgDOKbIFZQ",
                    "o0": "b492c3c59a1a2fb403ea25774dd1bcf0c3df1715",
                }),
            ),
        },
        Case {
            fixtures: &["landed_rollup_page_uv.json"],
            replay: Replay::Graphql(
                crate::rollups::page_query(),
                json!({
                    "id": "C_kwDOKbIFZdoAKGI0OTJjM2M1OWExYTJmYjQwM2VhMjU3NzRkZDFiY2YwYzNkZjE3MTU",
                    "after": "MTAw",
                    // Recorded before #634: no `isRequired`.
                    "required": false,
                }),
            ),
        },
        // NEX-356: a uv commit whose failure is a push workflow job, in
        // two pages.
        Case {
            fixtures: &["landed_rollup_contexts_uv_push.json"],
            replay: Replay::Graphql(
                crate::rollups::contexts_query(1),
                json!({
                    "id": "R_kgDOKbIFZQ",
                    "o0": "eecb251e6d665098df4f97824567f218ac347efa",
                }),
            ),
        },
        Case {
            fixtures: &["landed_rollup_page_uv_push.json"],
            replay: Replay::Graphql(
                crate::rollups::page_query(),
                json!({
                    "id": "C_kwDOKbIFZdoAKGVlY2IyNTFlNmQ2NjUwOThkZjRmOTc4MjQ1NjdmMjE4YWMzNDdlZmE",
                    "after": "MTAw",
                    // Recorded before #634: no `isRequired`.
                    "required": false,
                }),
            ),
        },
        // NEX-386: the tip of a base branch now: checks on every push
        // (cli/cli), only `auto` jobs (rust-lang/rust), no rollup at all
        // (kubernetes), and more than one page (astral-sh/uv).
        Case {
            fixtures: &["branch_tip_cli.json"],
            replay: Replay::Graphql(
                crate::rollups::tip_query(),
                json!({ "id": CLI_REPO, "ref": "refs/heads/trunk" }),
            ),
        },
        Case {
            fixtures: &["branch_tip_rust.json"],
            replay: Replay::Graphql(
                crate::rollups::tip_query(),
                json!({ "id": "MDEwOlJlcG9zaXRvcnk3MjQ3MTI=", "ref": "refs/heads/main" }),
            ),
        },
        Case {
            fixtures: &["branch_tip_k8s.json"],
            replay: Replay::Graphql(
                crate::rollups::tip_query(),
                json!({ "id": "MDEwOlJlcG9zaXRvcnkyMDU4MDQ5OA==", "ref": "refs/heads/master" }),
            ),
        },
        Case {
            fixtures: &["branch_tip_uv.json"],
            replay: Replay::Graphql(
                crate::rollups::tip_query(),
                json!({ "id": "R_kgDOKbIFZQ", "ref": "refs/heads/main" }),
            ),
        },
        Case {
            fixtures: &["branch_tip_bun_running.json"],
            replay: Replay::Graphql(
                crate::rollups::tip_query(),
                json!({ "id": "MDEwOlJlcG9zaXRvcnkzNTc3Mjg5Njk=", "ref": "refs/heads/main" }),
            ),
        },
        Case {
            fixtures: &["rollup_contexts_bun_below_tip.json"],
            replay: Replay::Graphql(
                crate::rollups::contexts_query(4),
                json!({
                    "id": "MDEwOlJlcG9zaXRvcnkzNTc3Mjg5Njk=",
                    "o0": "e0c9596ca5e530876f1b10cef450909174fbe542",
                    "o1": "0554db8758a855230b7e573680d723adf87756bb",
                    "o2": "c7b1ba42a382c6327b56bd7ffa785ef95ca2c352",
                    "o3": "4bf0ef99dfed292cf12a664a57eee4aa31a2ead1",
                }),
            ),
        },
        // NEX-334: a stacked PR merged into the layer below whose merge
        // commit landed on main, and a PR merged into main.
        Case {
            fixtures: &["commit_prs_ratatui_stack.json"],
            replay: Replay::Graphql(
                crate::landed::commit_prs_query(2),
                json!({
                    "id": "R_kgDOI9DLBw",
                    "o0": "314aa5f332a8108d53109e022d2101429e68536b",
                    "o1": "d5ec4369b59f37eb703a2f8f3efd6563e254612b",
                }),
            ),
        },
        // Two commits that one push landed, and what closed the issue and
        // the PR their messages name.
        Case {
            fixtures: &["commit_prs_curl_closed.json"],
            replay: Replay::Graphql(
                crate::landed::commit_prs_query(2),
                json!({
                    "id": "R_kgDOAAiu0Q",
                    "o0": "826fa546f0ae33a8d52d8f0c56d0b26bba64a3c5",
                    "o1": "d7d2ddffbb78aa77baeda65e804f56e5f5292972",
                }),
            ),
        },
        Case {
            fixtures: &["closed_prs_curl.json"],
            replay: Replay::Graphql(
                crate::landed::closed_prs_query(2),
                json!({ "id": "R_kgDOAAiu0Q", "n0": 24660, "n1": 24664 }),
            ),
        },
        // The same for a PR that a person closed after the push. The
        // e-mail addresses are cut from the messages.
        Case {
            fixtures: &["commit_prs_node_by_hand.json"],
            replay: Replay::Graphql(
                crate::landed::commit_prs_query(2),
                json!({
                    "id": "R_kgDOAZ7xsw",
                    "o0": "b251f4503fa9313bb37ac3e0f441edeaec716e69",
                    "o1": "d42beaf1b3e77ba7c8c303676b155a5db9cc4a6b",
                }),
            ),
        },
        Case {
            fixtures: &["closed_prs_node_by_hand.json"],
            replay: Replay::Graphql(
                crate::landed::closed_prs_query(1),
                json!({ "id": "R_kgDOAZ7xsw", "n0": 68672 }),
            ),
        },
        // NEX-162: merged PRs with their title and author, cut to 5.
        Case {
            fixtures: &["merged_cli_trunk.json"],
            replay: Replay::Graphql(
                crate::landed::MERGED.into(),
                json!({ "id": CLI_REPO, "branch": "trunk", "after": null }),
            ),
        },
        // #676: merged PRs with their last reviews (bots, the author's
        // own, people, more than the page), cut to 7. The two fixtures
        // above are older than the reviews in the queries.
        Case {
            fixtures: &["merged_reviews_kyverno.json"],
            replay: Replay::Graphql(
                crate::landed::MERGED.into(),
                json!({ "id": "MDEwOlJlcG9zaXRvcnkxNjkxMDg4NTg=", "branch": "main", "after": null }),
            ),
        },
        // NEX-234 part 2: a blame at a fixed commit (with an author GitHub
        // links no account to), a submodule's (no range), and the PRs of
        // a commit inside a merged PR.
        Case {
            fixtures: &["blame_cli_utils_go.json"],
            replay: Replay::Graphql(
                crate::blame::QUERY.into(),
                json!({ "owner": "cli", "name": "cli", "path": "utils/utils.go",
                        "oid": "42d52b4c1a70bd2f8ec34cb1533df2487a2165d9" }),
            ),
        },
        Case {
            fixtures: &["blame_git_submodule.json"],
            replay: Replay::Graphql(
                crate::blame::QUERY.into(),
                json!({ "owner": "git", "name": "git", "path": "sha1collisiondetection",
                        "oid": "77904e546de3bd940621092ecec47a88d0cede5d" }),
            ),
        },
        Case {
            fixtures: &["commit_pulls_cli_b8ecbe7.json"],
            replay: Replay::Rest(
                "/repositories/212613049/commits/b8ecbe748fac1d3fc475a8d26eb80d60145c5433/pulls?per_page=100",
            ),
        },
        // An app's PR: REST writes its login with `[bot]`.
        Case {
            fixtures: &["commit_pulls_cli_dependabot.json"],
            replay: Replay::Rest(
                "/repositories/212613049/commits/b7d38765850266766f6f4662808dca6f84789afd/pulls?per_page=100",
            ),
        },
        // NEX-234: a path's facts (CODEOWNERS with a team and globs; a
        // repo without one, and a folder), and merged PRs with their
        // files in a past window.
        Case {
            fixtures: &["path_facts_cli.json"],
            replay: Replay::Graphql(
                crate::paths::FACTS.into(),
                json!({ "owner": "cli", "name": "cli", "path": "HEAD:pkg/cmd/pr/list/list.go" }),
            ),
        },
        Case {
            fixtures: &["path_facts_kubernetes.json"],
            replay: Replay::Graphql(
                crate::paths::FACTS.into(),
                json!({ "owner": "kubernetes", "name": "kubernetes", "path": "HEAD:pkg/kubelet" }),
            ),
        },
        Case {
            fixtures: &["merged_files_cli.json"],
            replay: Replay::Graphql(
                crate::paths::MERGED_FILES.into(),
                json!({
                    "q": "repo:cli/cli is:pr is:merged base:trunk merged:2026-10-20T00:00:00Z..2026-10-22T00:00:00Z",
                    "after": null,
                }),
            ),
        },
        // NEX-440: Shipped's census, on a public repo (the command asks
        // `author:@me`; the fields are the same).
        Case {
            fixtures: &["census_cli_merged.json"],
            replay: Replay::Graphql(
                crate::census::QUERY.into(),
                json!({
                    "q": "repo:cli/cli is:pr is:merged merged:2026-10-20T00:00:00Z..2026-10-22T00:00:00Z sort:created-asc",
                    "after": null,
                }),
            ),
        },
        // #891: merged PRs with their ready events and first reviews.
        Case {
            fixtures: &["review_waits_cli.json"],
            replay: Replay::Graphql(
                crate::review_waits::QUERY.into(),
                json!({
                    "q": "repo:cli/cli is:pr is:merged base:trunk merged:2026-11-10T00:00:00Z..2026-11-24T00:00:00Z",
                    "after": null,
                }),
            ),
        },
        // NEX-156: the viewer's Viewed marks of a PR's files.
        Case {
            fixtures: &["viewed_cli_14578.json"],
            replay: Replay::Graphql(
                crate::viewed::QUERY.into(),
                json!({ "owner": "cli", "name": "cli", "number": 14578, "after": null }),
            ),
        },
        // NEX-217: the head and base a diff is for, read before and after
        // its file pages.
        Case {
            fixtures: &["diff_head_cli_14727.json"],
            replay: Replay::Graphql(
                crate::files::HEAD.into(),
                json!({ "owner": "cli", "name": "cli", "number": 14727 }),
            ),
        },
        // NEX-173: the first page of files of open PRs: one cut at 100
        // of 195 files, two whole.
        Case {
            fixtures: &["file_lists_cli.json"],
            replay: Replay::Graphql(
                crate::file_lists::QUERY.into(),
                json!({ "ids": [
                    "PR_kwDODKw3uc7M9TOv",
                    "PR_kwDODKw3uc8AAAABGI1NyQ",
                    "PR_kwDODKw3uc6k7B-q",
                ] }),
            ),
        },
        // NEX-33: a PR's commits; its detail, whose threads name their
        // commit, 3 of them one a force push removed; a commit's files.
        Case {
            fixtures: &["pr_commits_ratatui_1997.json"],
            replay: Replay::Graphql(
                crate::commits::QUERY.into(),
                json!({ "id": "PR_kwDOI9DLB86fmbyr", "after": null, "first": true }),
            ),
        },
        // NEX-233: versions. Force pushes whose commits GitHub collected
        // (kubernetes, 2022); a branch in the base repo with its pushes.
        Case {
            fixtures: &["pr_commits_k8s_108639.json"],
            replay: Replay::Graphql(
                crate::commits::QUERY.into(),
                json!({ "id": "PR_kwDOAToIks40Qc1k", "after": null, "first": true }),
            ),
        },
        Case {
            fixtures: &["pr_commits_cli_14781.json"],
            replay: Replay::Graphql(
                crate::commits::QUERY.into(),
                json!({ "id": "PR_kwDODKw3uc8AAAABJwiFQg", "after": null, "first": true }),
            ),
        },
        Case {
            fixtures: &["pr_detail_cli_14781.json"],
            replay: by_number("cli", "cli", 14781),
        },
        // NEX-239: a base change with no push shortened the list under
        // the same head; NEX-428: base changes by hand and by GitHub.
        Case {
            fixtures: &["pr_commits_prek_3014.json"],
            replay: Replay::Graphql(
                crate::commits::QUERY.into(),
                json!({ "id": "PR_kwDOM8kB-88AAAABNW7tnQ", "after": null, "first": true }),
            ),
        },
        Case {
            fixtures: &["pr_detail_prek_3014.json"],
            replay: by_number("j178", "prek", 3014),
        },
        Case {
            fixtures: &["activity_cli_14781.json"],
            replay: Replay::Rest(
                "/repos/cli/cli/activity?ref=refs/heads/williammartin-global-feature-flags&per_page=100",
            ),
        },
        Case {
            fixtures: &["pr_detail_ratatui_1997.json"],
            replay: by_number("ratatui", "ratatui", 1997),
        },
        Case {
            fixtures: &["commit_files_ratatui_d383856.json"],
            replay: Replay::Rest(
                "/repos/ratatui/ratatui/commits/d383856fdf7fca8583bfcc551182a88ed8cbfdfa?page=1",
            ),
        },
        // NEX-244: a commit of binary files: no patch, 0/0 each.
        Case {
            fixtures: &["commit_files_vscode_d412f89.json"],
            replay: Replay::Rest(
                "/repos/microsoft/vscode/commits/d412f89baf2563df5740a0b979d5775ca03f364a?page=1",
            ),
        },
        // NEX-233: two versions compared. Both heads' trees; each head's
        // merge base from the undocumented page 2 of a REST compare (no
        // files); a push's files with GitHub's counts (one with a binary);
        // a tree pair, four trees of a new base, and the blobs gic counts.
        Case {
            fixtures: &["compare_start_ratatui_v2_v3.json"],
            replay: Replay::Graphql(
                crate::compare::START.into(),
                json!({ "pr": "PR_kwDOI9DLB86fmbyr",
                        "a": "9428c2a438aad89269e7be3b8d254f57aca92dad",
                        "b": "de5cbc7ac9d5cdc5e1b68c88d7eae39c6b51a46d" }),
            ),
        },
        Case {
            fixtures: &["compare_start_ratatui_v3_group.json"],
            replay: Replay::Graphql(
                crate::compare::START.into(),
                json!({ "pr": "PR_kwDOI9DLB86fmbyr",
                        "a": "de5cbc7ac9d5cdc5e1b68c88d7eae39c6b51a46d",
                        "b": "1c3c9cff55ab8acfbbe6cbb02a7718f6b4df028d" }),
            ),
        },
        Case {
            fixtures: &["compare_page2_ratatui_v3.json"],
            replay: Replay::Rest(
                "/repositories/600886023/compare/2b0a044cedfc3f58c99ef8ac21f83d20432c2144...de5cbc7ac9d5cdc5e1b68c88d7eae39c6b51a46d?per_page=1&page=2",
            ),
        },
        Case {
            fixtures: &["compare_page2_ratatui_group.json"],
            replay: Replay::Rest(
                "/repositories/600886023/compare/2b0a044cedfc3f58c99ef8ac21f83d20432c2144...1c3c9cff55ab8acfbbe6cbb02a7718f6b4df028d?per_page=1&page=2",
            ),
        },
        Case {
            fixtures: &["compare_page2_ratatui_v2_v3.json"],
            replay: Replay::Rest(
                "/repositories/600886023/compare/9428c2a438aad89269e7be3b8d254f57aca92dad...de5cbc7ac9d5cdc5e1b68c88d7eae39c6b51a46d?per_page=1&page=2",
            ),
        },
        Case {
            fixtures: &["compare_files_cli_14781.json"],
            replay: Replay::Rest(
                "/repositories/212613049/compare/2fc237757b18c4ad69e8068693614feceaf2cd58...2e734c0e0a194e9b323e1b2aea98aea16b0f49d7?per_page=1",
            ),
        },
        // NEX-247: each version's own change after a new base (page 1
        // of its merge base against its head). cli/cli and rust-lang/rust
        // answers are cut to a few files; ratatui's are whole.
        Case {
            fixtures: &["compare_own_ratatui_v3.json"],
            replay: Replay::Rest(
                "/repositories/600886023/compare/98f85b86502fca754ec25698298684e9acbda746...de5cbc7ac9d5cdc5e1b68c88d7eae39c6b51a46d?per_page=1",
            ),
        },
        Case {
            fixtures: &["compare_own_ratatui_group.json"],
            replay: Replay::Rest(
                "/repositories/600886023/compare/a89d3d62ffc3d38e6967a3b1a7a2ac975338c48c...1c3c9cff55ab8acfbbe6cbb02a7718f6b4df028d?per_page=1",
            ),
        },
        Case {
            fixtures: &["compare_own_cli_14768_v1.json"],
            replay: Replay::Rest(
                "/repositories/212613049/compare/2761962e6aefc7436f2cf947958bead70e60cb87...04b392947395d0fc415e8fc028b358707f4df18c?per_page=1",
            ),
        },
        Case {
            fixtures: &["compare_own_cli_14768_v2.json"],
            replay: Replay::Rest(
                "/repositories/212613049/compare/b593e2156abaf47e9d52e7f64566e0bffe051f1a...831b9343fa77c2f11f521a49fd01da2d2d007b8e?per_page=1",
            ),
        },
        Case {
            fixtures: &["compare_own_rust_161457_a068654.json"],
            replay: Replay::Rest(
                "/repositories/724712/compare/3cabe36ceb022e2f56d4d330b1e2886f31117f18...a0686548786c8ac731844dfa86833dd653b14394?per_page=1",
            ),
        },
        Case {
            fixtures: &["compare_own_rust_161457_c51c5c0.json"],
            replay: Replay::Rest(
                "/repositories/724712/compare/824336ad4127ce295849937a24c08a4aeff6ada7...c51c5c0c18644d72d5501daf13f794aacb46074b?per_page=1",
            ),
        },
        // Review of #294: a file GitHub counts but sends no patch for
        // (too large), and binaries renamed and changed (no patch, 0/0).
        Case {
            fixtures: &["compare_own_ts_2407979.json"],
            replay: Replay::Rest(
                "/repositories/20929025/compare/70c5fcaaa26043672ef0b3d6fe79d57405f92197...2407979f6a2f18c9a99dc71eacb1a1f3864cc9a4?per_page=1",
            ),
        },
        Case {
            fixtures: &["compare_own_berry_3ad9e35.json"],
            replay: Replay::Rest(
                "/repositories/148228732/compare/0474e54de1aa29640d9c260a8e3a5b437626030e...3ad9e35026e514632a5ff8551d8308852094befd?per_page=1",
            ),
        },
        Case {
            fixtures: &["commit_files_berry_3ad9e35.json"],
            replay: Replay::Rest(
                "/repos/yarnpkg/berry/commits/3ad9e35026e514632a5ff8551d8308852094befd?page=1",
            ),
        },
        Case {
            fixtures: &["compare_files_vscode_binary.json"],
            replay: Replay::Rest(
                "/repositories/41881900/compare/64c551a9efec8b6bafa1cf63c029d72e612660e2...d412f89baf2563df5740a0b979d5775ca03f364a?per_page=1",
            ),
        },
        Case {
            fixtures: &["compare_trees_ratatui_v2_v3.json"],
            replay: Replay::Graphql(
                crate::since::trees_query(1),
                json!({ "repo": "R_kgDOI9DLBw",
                        "a0": "23d2c072cd17f5af2ff2c677434b914361beb783",
                        "b0": "5c0cf49833737ce227994321566bf4d452125925" }),
            ),
        },
        Case {
            fixtures: &["compare_trees4_ratatui_v3_group.json"],
            replay: Replay::Graphql(
                crate::compare::trees_query(4),
                json!({ "repo": "R_kgDOI9DLBw",
                        "t0": "5c0cf49833737ce227994321566bf4d452125925",
                        "t1": "78f1db4bf4843c85acd110e0558303f66603b1b7",
                        "t2": "c2ae912764053ce20f13709856ed90c1748c7894",
                        "t3": "c48bf8cdd1ee36a5196f1a5ce137dbb5c2aedd55" }),
            ),
        },
        Case {
            fixtures: &["compare_blobs_ratatui_block.json"],
            replay: {
                let oids = [
                    "499ba0b5a86918d54696fac10d334393db4480a7",
                    "a6cc9e1ba749ef22b78da7707c33e534c470b34e",
                ]
                .map(String::from);
                let (q, v) = crate::blobs::batch_query("ratatui", "ratatui", &oids);
                Replay::Graphql(q, v)
            },
        },
        // NEX-233 part 3: a version's file, the older side by its path at
        // a commit (cli/cli#14781's cache.go), the newer by its oid.
        Case {
            fixtures: &["blobs_at_cli_cache_go.json"],
            replay: Replay::Graphql(
                crate::blobs::at_query(2),
                json!({ "owner": "cli", "name": "cli",
                        "e0": "2fc237757b18c4ad69e8068693614feceaf2cd58^{tree}:internal/globalflags/cache.go",
                        "e1": "837cb98007bf8d9031a51579a54d2f0211f12409" }),
            ),
        },
        // Both sides by oid, with their sizes (ratatui#1997 block.rs v2
        // and v3).
        Case {
            fixtures: &["blobs_at_ratatui_block.json"],
            replay: Replay::Graphql(
                crate::blobs::at_query(2),
                json!({ "owner": "ratatui", "name": "ratatui",
                        "e0": "499ba0b5a86918d54696fac10d334393db4480a7",
                        "e1": "a6cc9e1ba749ef22b78da7707c33e534c470b34e" }),
            ),
        },
        // NEX-247: a file across a force push that moved the base
        // (cli/cli#14768 v1 → v2): both heads by oid, both merge bases by
        // path, in the order counting and the patch of patches ask.
        Case {
            fixtures: &["blobs_at_cli_client_test_rebase.json"],
            replay: Replay::Graphql(
                crate::blobs::at_query(4),
                json!({ "owner": "cli", "name": "cli",
                        "e0": "2358f1e616c3dcf7b616ff110ea9646b1a7e8b43",
                        "e1": "0f3a6c9525f4d80d7bed7ce4cbd2c98f6d941dd8",
                        "e2": "2761962e6aefc7436f2cf947958bead70e60cb87^{tree}:internal/attachments/client_test.go",
                        "e3": "b593e2156abaf47e9d52e7f64566e0bffe051f1a^{tree}:internal/attachments/client_test.go" }),
            ),
        },
        // A Latin-1 file (GitHub sends changed text: 15 bytes, 24 of
        // text) and a submodule (`null`), and the root tree that names
        // the submodule as a `commit` entry (git/git at v2.50.0).
        Case {
            fixtures: &["blobs_at_cli_twenty.json"],
            replay: Replay::Graphql(crate::blobs::at_query(twenty.len()), twenty_vars),
        },
        Case {
            fixtures: &["blobs_at_git_latin1_submodule.json"],
            replay: Replay::Graphql(
                crate::blobs::at_query(2),
                json!({ "owner": "git", "name": "git",
                        "e0": "16bd9f20a403117f2e0d9bcda6c6e621d3763e77^{tree}:t/t3900/ISO8859-1.txt",
                        "e1": "16bd9f20a403117f2e0d9bcda6c6e621d3763e77^{tree}:sha1collisiondetection" }),
            ),
        },
        Case {
            fixtures: &["blobs_at_entries_git.json"],
            replay: Replay::Graphql(
                crate::blobs::entries_query(2),
                json!({ "owner": "git", "name": "git",
                        "e0": "16bd9f20a403117f2e0d9bcda6c6e621d3763e77^{tree}:",
                        "e1": "16bd9f20a403117f2e0d9bcda6c6e621d3763e77^{tree}:ci" }),
            ),
        },
        Case {
            fixtures: &["blobs_cli.json"],
            replay: Replay::Graphql(blob_query, blob_vars),
        },
        Case {
            fixtures: &["activity_cli_3.json"],
            replay: Replay::Rest("/repositories/212613049/activity?per_page=3"),
        },
        // NEX-376: actors of each type (`Bot`, `User`), cut from a page.
        Case {
            fixtures: &["activity_cli_bots.json"],
            replay: Replay::Rest("/repositories/212613049/activity?per_page=100"),
        },
        // NEX-162: an older page, read with a stored cursor. The cursor
        // holds a time and an event ID, so it gives the same page later.
        Case {
            fixtures: &["activity_cli_3_older.json"],
            replay: Replay::Rest(
                "/repositories/212613049/activity?per_page=3&after=Y3Vyc29yOnYyOpK7MjAyNi0xMC0wMlQxNjoxNjowMi4wMDAwMDBazwAAAAqKUGv8",
            ),
        },
        // NEX-152: the runs list, now and as it stood on 2026-09-20.
        Case {
            fixtures: &["runs_cli_trunk.json"],
            replay: Replay::Rest(
                "/repositories/212613049/actions/runs?event=push&per_page=3&page=1&created=%3E%3D2026-09-04&branch=trunk",
            ),
        },
        Case {
            fixtures: &["runs_cli_trunk_2026_09_20.json"],
            replay: Replay::Rest(
                "/repositories/212613049/actions/runs?event=push&per_page=3&page=1&created=2026-09-04..2026-09-20&branch=trunk",
            ),
        },
        // NEX-290: a run's jobs, five passed and one failed. GitHub
        // deletes runs after the repo's retention: record a new one when
        // this goes.
        Case {
            fixtures: &["run_jobs_cli_cli.json"],
            replay: Replay::Rest(
                "/repos/cli/cli/actions/runs/41720844033/attempts/1/jobs?per_page=100&page=1",
            ),
        },
        // NEX-81. GitHub deletes check runs after the repo's retention
        // (90 days by default): record new ones when these go.
        Case {
            fixtures: &["annotations_servo_clippy.json"],
            replay: Replay::Rest(
                "/repos/servo/servo/check-runs/109862428211/annotations?per_page=50",
            ),
        },
        // NEX-335: an earlier attempt of a re-run that passed.
        Case {
            fixtures: &["run_attempt_uv_f4dc197.json"],
            replay: Replay::Rest("/repos/astral-sh/uv/actions/runs/42696859945/attempts/1"),
        },
        // NEX-335: the job count of a cancelled run: none (a helper
        // workflow cancelled before it started), and many.
        Case {
            fixtures: &["attempt_jobs_uv_none.json"],
            replay: Replay::Rest(
                "/repos/astral-sh/uv/actions/runs/42730816480/attempts/1/jobs?per_page=1",
            ),
        },
        Case {
            fixtures: &["attempt_jobs_uv_some.json"],
            replay: Replay::Rest(
                "/repos/astral-sh/uv/actions/runs/40752187332/attempts/1/jobs?per_page=1",
            ),
        },
        // NEX-387: base drift. A base branch's tip and its merge base
        // with a PR's head from page 2 of a REST compare, and the repo's
        // default branch.
        Case {
            fixtures: &["drift_compare_rust_161950.json"],
            replay: Replay::Rest(
                "/repositories/724712/compare/main...44927e567a0b359bba9467368ccb97da4a9d7ddb?per_page=1&page=2",
            ),
        },
        Case {
            fixtures: &["drift_compare_k8s_137568.json"],
            replay: Replay::Rest(
                "/repositories/20580498/compare/master...55ec966ac1291bed0d6f36b19c4c460f0ba57096?per_page=1&page=2",
            ),
        },
        Case {
            fixtures: &["drift_compare_bun_38458.json"],
            replay: Replay::Rest(
                "/repositories/357728969/compare/main...547a8fec2a5cf65354f8ba79cff0abc112b87af5?per_page=1&page=2",
            ),
        },
        Case {
            fixtures: &["drift_merged_rust_main.json"],
            replay: Replay::Graphql(
                crate::paths::MERGED_FILES.into(),
                json!({
                    "q": "repo:rust-lang/rust is:pr is:merged base:main merged:2026-11-12T11:25:24Z..2026-11-14T22:13:27Z",
                    "after": null,
                }),
            ),
        },
        Case {
            fixtures: &["drift_repo_rust.json"],
            replay: Replay::Rest("/repositories/724712"),
        },
        Case {
            fixtures: &["drift_repo_k8s.json"],
            replay: Replay::Rest("/repositories/20580498"),
        },
        Case {
            fixtures: &["drift_repo_bun.json"],
            replay: Replay::Rest("/repositories/357728969"),
        },
        Case {
            fixtures: &["annotations_pytest_generic.json"],
            replay: Replay::Rest(
                "/repos/pytest-dev/pytest/check-runs/107020279639/annotations?per_page=50",
            ),
        },
    ]
}

/// Each path with the JSON types seen there. An object with `__typename`
/// adds `<Type>` to its path, so the members of a union stay apart; an
/// array's elements share `[]`.
type Shape = BTreeMap<String, BTreeSet<&'static str>>;

fn shape(v: &Value) -> Shape {
    fn walk(v: &Value, path: &str, out: &mut Shape) {
        let kind = match v {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        out.entry(path.to_owned()).or_default().insert(kind);
        match v {
            Value::Object(map) => {
                let path = match map.get("__typename").and_then(Value::as_str) {
                    Some(t) => {
                        let typed = format!("{path}<{t}>");
                        out.entry(typed.clone()).or_default().insert("object");
                        typed
                    }
                    None => path.to_owned(),
                };
                for (key, value) in map {
                    walk(value, &format!("{path}.{key}"), out);
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, &format!("{path}[]"), out);
                }
            }
            _ => {}
        }
    }
    let mut out = Shape::new();
    walk(v, "", &mut out);
    out
}

/// The path that holds `path`: its object, its array or its untyped self.
fn parent(path: &str) -> &str {
    if let Some(array) = path.strip_suffix("[]") {
        return array;
    }
    if path.ends_with('>') {
        return path.rfind('<').map_or("", |i| &path[..i]);
    }
    path.rfind('.').map_or("", |i| &path[..i])
}

/// A key, not an array element or a type variant: only keys can be missing.
fn is_key(path: &str) -> bool {
    !path.is_empty() && !path.ends_with("[]") && !path.ends_with('>')
}

fn has_object(shape: &Shape, path: &str) -> bool {
    shape.get(path).is_some_and(|t| t.contains("object"))
}

#[derive(Debug, Default, PartialEq)]
struct Differences {
    /// Keys in the fixture that GitHub no longer sends.
    missing: Vec<String>,
    /// Keys whose non-null types do not overlap: (path, fixture, GitHub).
    changed: Vec<(String, String, String)>,
    /// `errors[].type`, when they differ: (fixture, GitHub).
    errors: Option<(Vec<String>, Vec<String>)>,
    /// Keys the query asks for that the fixture lacks: the tests do not
    /// see them. Only for GraphQL; REST sends fields we never read.
    not_in_fixture: Vec<String>,
}

impl Differences {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// GitHub changed a shape our code reads. Only this opens an issue: a
    /// fixture older than its query is known and covered by newer ones.
    fn github_changed(&self) -> bool {
        !self.missing.is_empty() || !self.changed.is_empty() || self.errors.is_some()
    }
}

///
/// An app of a check that its owner keeps from this token does not count:
/// `Client` passes over it (`withholds_app`), and it depends on the token
/// and on the runner's address, not on GitHub's schema.
fn error_types(answer: &Value) -> Vec<String> {
    let hidden_app = |e: &Value| {
        let path = e.get("path").and_then(Value::as_array);
        e["type"] == "FORBIDDEN"
            && path.is_some_and(|p| p.ends_with(&["checkSuite".into(), "app".into()]))
    };
    let mut types: Vec<String> = answer
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|e| !hidden_app(e))
        .map(|e| {
            e.get("type")
                .and_then(Value::as_str)
                .unwrap_or("(none)")
                .to_owned()
        })
        .collect();
    types.sort();
    types
}

/// Compare shapes. A null on either side hides what is below it: a PR's
/// state changes from week to week, its shape should not.
fn differences(fixture: &Value, live: &Value) -> Differences {
    // A GraphQL answer: compare `data`; messages and locations in
    // `errors` change, so only their types count.
    let graphql = fixture.get("data").is_some();
    let (f, l) = if graphql {
        (shape(&fixture["data"]), shape(&live["data"]))
    } else {
        (shape(fixture), shape(live))
    };
    let types = |t: &BTreeSet<&str>| -> BTreeSet<String> {
        t.iter()
            .filter(|k| **k != "null")
            .map(|k| (*k).to_owned())
            .collect()
    };
    let mut d = Differences::default();
    for (path, f_types) in &f {
        match l.get(path) {
            None if is_key(path) && has_object(&l, parent(path)) => d.missing.push(path.clone()),
            None => {}
            Some(l_types) => {
                let (a, b) = (types(f_types), types(l_types));
                if !a.is_empty() && !b.is_empty() && a.is_disjoint(&b) {
                    let join =
                        |s: &BTreeSet<String>| s.iter().cloned().collect::<Vec<_>>().join("|");
                    d.changed.push((path.clone(), join(&a), join(&b)));
                }
            }
        }
    }
    for path in l.keys().filter(|_| graphql) {
        if is_key(path) && !f.contains_key(path) && has_object(&f, parent(path)) {
            d.not_in_fixture.push(path.clone());
        }
    }
    if graphql {
        let (a, b) = (error_types(fixture), error_types(live));
        if a != b {
            d.errors = Some((a, b));
        }
    }
    d
}

/// Parts of the answers our code reads that only fixtures with live CI
/// hold (NEX-130). GitHub deletes CI history after a repo's retention (at
/// most 90 days on public repos); deleted history reads `null`, and a
/// `null` hides what was below it. Each week some replay must compare
/// each part, in the fixture and in GitHub's answer; else the report asks
/// for a fresh fixture.
const MUST_COVER: &[(&str, &str)] = &[
    ("<CheckRun>", "check runs"),
    ("<StatusContext>", "commit statuses"),
    ("checkSuites.nodes[]", "check suites"),
];

/// The parts of `MUST_COVER` this fixture and answer both hold.
fn covered(fixture: &Value, live: &Value) -> BTreeSet<&'static str> {
    let data = |v: &Value| v.get("data").cloned().unwrap_or_else(|| v.clone());
    let (f, l) = (shape(&data(fixture)), shape(&data(live)));
    let holds = |s: &Shape, part: &str| s.keys().any(|p| p.contains(part));
    MUST_COVER
        .iter()
        .filter(|(part, _)| holds(&f, part) && holds(&l, part))
        .map(|(part, _)| *part)
        .collect()
}

/// What no replay compared this week: this goes into the issue.
fn write_uncovered(out: &mut String, covered: &BTreeSet<&'static str>) {
    let missing: Vec<&str> = MUST_COVER
        .iter()
        .filter(|(part, _)| !covered.contains(part))
        .map(|(_, what)| *what)
        .collect();
    if missing.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "### CI shapes not checked\n\n- No replay compared the shape of {} this week: \
         the fixtures' CI history is gone (GitHub keeps it at most 90 days on public \
         repos). Record a fixture of a PR with CI younger than that, and add its case.\n",
        missing.join(", ")
    );
}

/// What GitHub changed: this goes into the issue.
fn write_changes(out: &mut String, fixture: &str, d: &Differences) {
    let _ = writeln!(out, "### `{fixture}`\n");
    for path in &d.missing {
        let _ = writeln!(out, "- GitHub no longer sends `{path}`");
    }
    for (path, was, now) in &d.changed {
        let _ = writeln!(out, "- `{path}` was {was}, is now {now}");
    }
    if let Some((was, now)) = &d.errors {
        let _ = writeln!(out, "- `errors[].type` was {was:?}, is now {now:?}");
    }
    out.push('\n');
}

/// Keys the query asks for that an older fixture lacks: only for the log.
fn write_notes(out: &mut String, fixture: &str, d: &Differences) {
    for path in &d.not_in_fixture {
        let _ = writeln!(out, "- `{fixture}` lacks `{path}`");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_names() -> BTreeSet<String> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with(".json"))
            .collect()
    }

    fn read_fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// A new fixture joins the weekly contract, or says why it cannot.
    #[test]
    fn every_fixture_is_replayed_or_skipped() {
        let mut listed: Vec<&str> = cases()
            .iter()
            .flat_map(|c| c.fixtures.iter().copied())
            .collect();
        listed.extend(SKIPPED.iter().map(|(name, _)| *name));
        let set: BTreeSet<String> = listed.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(set.len(), listed.len(), "a fixture is listed twice");
        assert_eq!(set, fixture_names());
    }

    /// NEX-130: today's fixtures hold every CI part, so a week without
    /// one is GitHub's deletion, not a wrong name here.
    #[test]
    fn the_fixtures_hold_every_ci_part() {
        let mut seen = BTreeSet::new();
        for name in fixture_names() {
            let f = read_fixture(&name);
            seen.extend(covered(&f, &f));
        }
        let mut report = String::new();
        write_uncovered(&mut report, &seen);
        assert_eq!(report, "", "{seen:?}");
    }

    /// NEX-130: when GitHub deleted a head's CI history, the replay says
    /// `null`; a week where every replay did is reported.
    #[test]
    fn deleted_ci_history_everywhere_is_reported() {
        let f = read_fixture("pr_detail_k8s_142412.json");
        let mut live = f.clone();
        let node = &mut live["data"]["node"]["commits"]["nodes"][0]["commit"];
        assert!(node.get("ci").is_some(), "the fixture's shape");
        node["ci"] = Value::Null;
        assert!(differences(&f, &live).is_empty(), "a null is no change");
        let mut report = String::new();
        write_uncovered(&mut report, &covered(&f, &live));
        assert!(report.contains("commit statuses"), "{report}");
    }

    #[test]
    fn the_same_shape_with_other_values_matches() {
        let fixture = json!({ "data": { "node": { "__typename": "PullRequest", "number": 1,
            "labels": { "nodes": [{ "name": "a" }] } } } });
        let live = json!({ "data": { "node": { "__typename": "PullRequest", "number": 2,
            "labels": { "nodes": [{ "name": "b" }, { "name": "c" }] } } } });
        assert!(differences(&fixture, &live).is_empty());
    }

    #[test]
    fn a_dropped_key_a_new_type_and_a_new_key_are_found() {
        let fixture = json!({ "data": { "pr": { "number": 1, "merged": true, "title": "t" } } });
        let live = json!({ "data": { "pr": { "number": "1", "title": "t", "draft": false } } });
        assert_eq!(
            differences(&fixture, &live),
            Differences {
                missing: vec![".pr.merged".into()],
                changed: vec![(".pr.number".into(), "number".into(), "string".into())],
                errors: None,
                not_in_fixture: vec![".pr.draft".into()],
            }
        );
    }

    /// A fixture older than its query is a note, not a change at GitHub.
    /// REST sends every field, also those we never read: no note either.
    #[test]
    fn only_a_change_at_github_asks_for_an_issue() {
        let older = json!({ "data": { "pr": { "number": 1 } } });
        let live = json!({ "data": { "pr": { "number": 2, "mergeable": "MERGEABLE" } } });
        let d = differences(&older, &live);
        assert_eq!(d.not_in_fixture, [".pr.mergeable"]);
        assert!(!d.github_changed());
        let rest = differences(&json!([{ "id": 1 }]), &json!([{ "id": 2, "url": "u" }]));
        assert!(rest.is_empty());
        assert!(differences(&live, &older).github_changed());
    }

    /// A PR that closed since the fixture has a null where an object was.
    #[test]
    fn a_null_on_either_side_hides_what_is_below_it() {
        let fixture = json!({ "data": { "pr": { "queue": { "position": 1 }, "ci": null } } });
        let live = json!({ "data": { "pr": { "queue": null, "ci": { "state": "SUCCESS" } } } });
        assert!(differences(&fixture, &live).is_empty());
    }

    /// A check run and a status are two members of one union. A week
    /// without statuses is not a missing key.
    #[test]
    fn union_members_are_compared_apart() {
        let fixture = json!({ "data": { "nodes": [
            { "__typename": "CheckRun", "name": "a", "conclusion": "SUCCESS" },
            { "__typename": "StatusContext", "context": "b", "state": "SUCCESS" },
        ] } });
        let live = json!({ "data": { "nodes": [
            { "__typename": "CheckRun", "name": "c", "conclusion": null },
        ] } });
        assert!(differences(&fixture, &live).is_empty());
        let renamed = json!({ "data": { "nodes": [
            { "__typename": "CheckRun", "title": "c", "conclusion": null },
        ] } });
        let d = differences(&fixture, &renamed);
        assert_eq!(d.missing, [".nodes[]<CheckRun>.name"]);
        assert_eq!(d.not_in_fixture, [".nodes[]<CheckRun>.title"]);
    }

    #[test]
    fn error_types_count_and_messages_do_not() {
        let fixture = json!({ "data": { "nodes": [null] },
            "errors": [{ "type": "NOT_FOUND", "message": "Could not resolve 'a'" }] });
        let same = json!({ "data": { "nodes": [null] },
            "errors": [{ "type": "NOT_FOUND", "message": "Could not resolve 'b'" }] });
        assert!(differences(&fixture, &same).is_empty());
        let gone = json!({ "data": { "nodes": [null] } });
        assert_eq!(
            differences(&fixture, &gone).errors,
            Some((vec!["NOT_FOUND".into()], vec![]))
        );
        let app = json!({ "data": { "nodes": [null] }, "errors": [
            { "type": "NOT_FOUND", "message": "Could not resolve 'a'" },
            { "type": "FORBIDDEN", "path": ["node", "nodes", 6, "checkSuite", "app"] },
        ] });
        assert!(differences(&fixture, &app).is_empty(), "a hidden app");
        let suite = json!({ "data": { "nodes": [null] }, "errors": [
            { "type": "NOT_FOUND", "message": "Could not resolve 'a'" },
            { "type": "FORBIDDEN", "path": ["node", "nodes", 6, "checkSuite"] },
        ] });
        assert!(!differences(&fixture, &suite).is_empty(), "any other field");
    }

    /// The weekly job. It fails only when it cannot run; differences go to
    /// the report (`GIC_CONTRACT_REPORT`), which the workflow turns into a
    /// GitHub issue.
    #[tokio::test]
    #[ignore = "asks GitHub; run weekly by scheduled.yml"]
    async fn fixtures_match_github() {
        use gic_proto::Host;
        let token = crate::auth::resolve(
            &Host::github_com(),
            None,
            |k| std::env::var(k).ok(),
            crate::auth::run_gh,
        )
        .expect("a token: GH_TOKEN, GITHUB_TOKEN or gh");
        let client = crate::Client::new(Host::github_com(), token.secret).unwrap();
        let (mut report, mut notes) = (String::new(), String::new());
        let mut seen = BTreeSet::new();
        for case in cases() {
            let live = match &case.replay {
                Replay::Graphql(query, vars) => client.envelope(query, vars.clone()).await,
                Replay::Rest(path) => client.rest_get::<Value>(path).await.map(|(v, _)| v),
            };
            for name in case.fixtures {
                match &live {
                    // Our own text only: host messages stay out (ADR 0008).
                    Err(e) => {
                        let _ = writeln!(
                            report,
                            "### `{name}`\n\n- could not ask GitHub: {}\n",
                            e.log_text()
                        );
                    }
                    Ok(live) => {
                        seen.extend(covered(&read_fixture(name), live));
                        let d = differences(&read_fixture(name), live);
                        if d.github_changed() {
                            write_changes(&mut report, name, &d);
                        }
                        write_notes(&mut notes, name, &d);
                    }
                }
            }
        }
        write_uncovered(&mut report, &seen);
        if !notes.is_empty() {
            println!("Notes: the query asks for more than these fixtures hold.\n{notes}");
        }
        if report.is_empty() {
            println!("GitHub's shapes match every replayed fixture.");
            return;
        }
        let mut text = String::from(
            "The weekly fixture contract found answers whose shape differs from \
             `crates/github/tests/fixtures` (NEX-92). Paths only; no values.\n\n",
        );
        text.push_str(&report);
        text.push_str("Not replayed:\n\n");
        for (name, why) in SKIPPED {
            let _ = writeln!(text, "- `{name}`: {why}");
        }
        println!("{text}");
        if let Ok(path) = std::env::var("GIC_CONTRACT_REPORT") {
            std::fs::write(path, text).unwrap();
        }
    }
}
