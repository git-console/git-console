//! The GitHub client against a local mock server. Answers follow the shape of
//! real GitHub answers; all content is made up.

use std::time::Duration;

use gic_core::ErrorCode;
use gic_core::provider::Provider;
use gic_github::{Client, GitHub, Pacing};
use gic_proto::{CiState, PrState, ReviewDecision};
use httpmock::{HttpMockRequest, HttpMockResponse, Mock, MockServer, Then, When};
use secrecy::SecretString;
use serde_json::{Value, json};

/// Two object IDs: the provider takes no other text as one (#1027).
const OID: &str = "abc1230000000000000000000000000000000000";
const OID_2: &str = "def4560000000000000000000000000000000000";

const TOKEN: &str = "gho_testtoken123";

/// A budget for a read of push PRs that never runs out (NEX-358).
const ALL: Duration = Duration::MAX;

/// An answer a mock sends, built on the mock's `Then`: status, headers,
/// body and delay. A value, so a list of cases or a helper can hold one.
type Answer = Box<dyn Fn(Then) -> Then>;

fn answer(build: impl Fn(Then) -> Then + 'static) -> Answer {
    Box::new(build)
}

fn fast() -> Pacing {
    Pacing {
        min_gap: Duration::ZERO,
        retries: 2,
        backoff_base: Duration::from_millis(1),
        mutation_gap: Duration::ZERO,
        ..Pacing::default()
    }
}

async fn setup() -> (MockServer, GitHub) {
    let server = MockServer::start_async().await;
    let client = Client::for_local_test(
        &format!("{}/graphql", server.base_url()),
        SecretString::from(TOKEN.to_owned()),
        fast(),
    )
    .unwrap();
    (server, GitHub::new(client))
}

/// The commits each commit query of a push PR read asked for, in order.
type Asked = std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>;

/// A mock that answers the queries of a push PR read from real answers:
/// a commit query (`o{i}`) from `commits`, a branch query (`h{i}`) from
/// `branches` (NEX-367). It keeps the commits each commit query asked.
async fn push_answers<'a>(
    server: &'a MockServer,
    commits: std::collections::BTreeMap<String, Value>,
    branches: std::collections::BTreeMap<String, Value>,
) -> (Mock<'a>, Asked) {
    let asked = Asked::default();
    let log = asked.clone();
    let mock = server
        .mock_async(|when, then| {
            when.method("POST");
            then.respond_with(move |req| {
                let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                let vars = body["variables"].as_object().unwrap();
                let mut oids = Vec::new();
                let node: serde_json::Map<String, Value> = vars
                    .iter()
                    .filter(|(k, _)| *k != "id")
                    .map(|(k, v)| {
                        let v = v.as_str().unwrap();
                        let (name, found) = match &k[..1] {
                            "o" => {
                                oids.push(v.to_owned());
                                ("c", commits[v].clone())
                            }
                            _ => ("b", branches[v].clone()),
                        };
                        (format!("{name}{}", &k[1..]), found)
                    })
                    .collect();
                if !oids.is_empty() {
                    log.lock().unwrap().push(oids);
                }
                HttpMockResponse::builder()
                    .status(200)
                    .body(json!({ "data": { "node": node } }).to_string())
                    .build()
            });
        })
        .await;
    (mock, asked)
}

fn pr_node(number: u64, overrides: Value) -> Value {
    let mut node = json!({
        "__typename": "PullRequest",
        "id": format!("PR_node{number}"),
        "number": number,
        "title": format!("Fix bug {number}"),
        "body": "Body text",
        "isDraft": false,
        "state": "OPEN",
        "createdAt": "2026-09-20T08:00:00Z",
        "updatedAt": "2026-09-24T10:11:12Z",
        "author": { "login": "octocat", "__typename": "User" },
        "repository": { "databaseId": 4242, "id": "R_kgDO", "nameWithOwner": "org/app", "isPrivate": true },
        "labels": { "totalCount": 1, "nodes": [ { "name": "bug", "color": "d73a4a" } ] },
        "comments": { "totalCount": 3 },
        "reviewDecision": "REVIEW_REQUIRED",
        "headRefOid": OID,
        "commits": { "nodes": [ { "commit": { "oid": OID, "statusCheckRollup": { "state": "FAILURE" } } } ] }
    });
    if let (Some(n), Some(o)) = (node.as_object_mut(), overrides.as_object()) {
        for (k, v) in o {
            n.insert(k.clone(), v.clone());
        }
    }
    node
}

fn page(count: u64, nodes: Vec<Value>, next: Option<&str>) -> Value {
    json!({ "data": { "search": {
        "issueCount": count,
        "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
        "nodes": nodes
    } } })
}

#[tokio::test]
async fn maps_a_search_answer_exactly() {
    let (server, gh) = setup().await;
    let nodes = vec![
        pr_node(1, json!({})),
        pr_node(
            2,
            json!({ "author": null, "state": "MERGED", "reviewDecision": null,
                           "commits": { "nodes": [ { "commit": { "oid": OID, "statusCheckRollup": null } } ] } }),
        ),
        pr_node(
            3,
            json!({ "author": { "login": "dependabot", "__typename": "Bot" } }),
        ),
        json!({ "__typename": "Issue" }),
        Value::Null,
    ];
    let mock = server
        .mock_async(|when, then| {
            when.method("POST")
                .path("/graphql")
                .header("authorization", format!("Bearer {TOKEN}").as_str())
                .header("x-github-next-global-id", "1")
                .json_body_includes(
                    json!({ "variables": { "q": "is:pr review-requested:@me" } }).to_string(),
                );
            then.status(200).json_body(page(3, nodes, None));
        })
        .await;

    let r = gh.search_prs("is:pr review-requested:@me").await.unwrap();
    assert!(r.complete && r.read_all);
    assert_eq!((r.total, r.prs.len()), (3, 3));

    let p = &r.prs[0];
    assert_eq!(
        (p.repo.db_id, p.repo.full_name.as_str(), p.repo.is_private),
        (4242, "org/app", true)
    );
    assert_eq!(
        (p.number, p.node_id.as_str(), p.state),
        (1, "PR_node1", PrState::Open)
    );
    assert_eq!(p.author_login.as_deref(), Some("octocat"));
    assert_eq!(p.author_kind, gic_proto::AuthorKind::User);
    assert_eq!(p.comments_count, 3);
    assert_eq!(p.labels[0].name, "bug");
    assert_eq!(p.created_at_ms, 1_789_891_200_000); // 2026-09-20T08:00:00Z
    assert_eq!(p.host_updated_at, "2026-09-24T10:11:12Z");
    let d = p.details.as_ref().unwrap();
    assert_eq!(d.review_decision, Some(ReviewDecision::ReviewRequired));
    assert_eq!(d.ci_state, Some(CiState::Failure));
    assert_eq!(d.head_sha.as_deref(), Some(OID));

    // Deleted author, merged, no review policy, no checks: real answers, not unknown.
    let p = &r.prs[1];
    assert_eq!(
        (p.author_login.as_deref(), p.state),
        (None, PrState::Merged)
    );
    let d = p.details.as_ref().unwrap();
    assert_eq!((d.review_decision, d.ci_state), (None, None));

    assert_eq!(r.prs[2].author_kind, gic_proto::AuthorKind::Bot);
    mock.assert_async().await;
}

/// A list read asks for each author's tie to the repo and keeps
/// GitHub's word; no word, or an empty one, is not known.
#[tokio::test]
async fn a_list_read_keeps_the_author_s_tie() {
    let (server, gh) = setup().await;
    let nodes = vec![
        pr_node(1, json!({ "authorAssociation": "MEMBER" })),
        pr_node(2, json!({ "authorAssociation": "NONE" })),
        pr_node(3, json!({ "authorAssociation": "" })),
        pr_node(4, json!({})),
    ];
    server
        .mock_async(|when, then| {
            when.method("POST")
                .path("/graphql")
                .body_includes("author { login __typename } authorAssociation");
            then.status(200).json_body(page(4, nodes, None));
        })
        .await;
    let r = gh.search_prs("is:pr author:@me").await.unwrap();
    let ties: Vec<_> = (r.prs.iter())
        .map(|p| p.author_association.as_deref())
        .collect();
    assert_eq!(ties, [Some("MEMBER"), Some("NONE"), None, None]);
}

/// #931: a body or a label list the answer did not give is not known,
/// never "" or "no labels". A `null` label, fewer labels than GitHub
/// counts, or no count makes the list not whole. A full page of 100 is
/// whole when GitHub counts 100. Only a real empty body and an empty
/// list are known empty.
#[tokio::test]
async fn a_missing_body_or_label_list_is_not_known_empty() {
    let (server, gh) = setup().await;
    let hundred: Vec<Value> = (0..100)
        .map(|i| json!({ "name": format!("l{i}"), "color": "ededed" }))
        .collect();
    let nodes = vec![
        pr_node(1, json!({})),
        pr_node(2, json!({ "body": null, "labels": null })),
        pr_node(
            3,
            json!({ "labels": { "totalCount": 2,
                "nodes": [ { "name": "bug", "color": "d73a4a" }, null ] } }),
        ),
        pr_node(
            4,
            json!({ "body": "", "labels": { "totalCount": 0, "nodes": [] } }),
        ),
        pr_node(
            5,
            json!({ "labels": { "totalCount": 120, "nodes": hundred } }),
        ),
        pr_node(
            6,
            json!({ "labels": { "totalCount": 100, "nodes": hundred } }),
        ),
        pr_node(
            7,
            json!({ "labels": { "nodes": [ { "name": "bug", "color": "d73a4a" } ] } }),
        ),
    ];
    server
        .mock_async(|when, then| {
            when.method("POST")
                .path("/graphql")
                .body_includes("labels(first: 100) { totalCount nodes");
            then.status(200).json_body(page(7, nodes, None));
        })
        .await;
    let r = gh.search_prs("is:pr author:@me").await.unwrap();
    let facts: Vec<_> = r
        .prs
        .iter()
        .map(|p| {
            (
                p.body.as_str(),
                p.body_known,
                p.labels.len(),
                p.labels.first().map(|l| l.name.as_str()),
                p.labels_known,
                p.labels_whole,
            )
        })
        .collect();
    assert_eq!(
        facts,
        [
            ("Body text", true, 1, Some("bug"), true, true),
            ("", false, 0, None, false, false),
            ("Body text", true, 1, Some("bug"), true, false),
            ("", true, 0, None, true, true),
            ("Body text", true, 100, Some("l0"), true, false),
            ("Body text", true, 100, Some("l0"), true, true),
            ("Body text", true, 1, Some("bug"), true, false),
        ]
    );
}

/// A value new to us leaves only that field unknown. NEX-52: the rest of
/// the answer, such as the viewer's review, stays.
#[tokio::test]
async fn unknown_enum_values_leave_only_that_field_unknown() {
    let (server, gh) = setup().await;
    let reviewed = json!({ "submittedAt": "2026-09-25T17:36:04Z", "commit": { "oid": "e1e28e4fbeb92c8201c578cc3cb00877c4d0fad7" } });
    let nodes = vec![
        pr_node(
            1,
            json!({ "reviewDecision": "SOMETHING_NEW", "viewerLatestReview": reviewed }),
        ),
        pr_node(
            2,
            json!({
                "commits": { "nodes": [ { "commit": { "oid": OID, "statusCheckRollup": { "state": "SOMETHING_NEW" } } } ] },
                "viewerLatestReview": null
            }),
        ),
    ];
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(2, nodes, None));
        })
        .await;
    let r = gh.search_prs("q").await.unwrap();
    let first = r.prs[0].details.as_ref().expect("details");
    assert_eq!(first.review_decision, None);
    assert!(
        !first.review_known,
        "a decision new to gic is unknown, not none"
    );
    let review = first.my_review.clone().flatten().expect("the review stays");
    assert_eq!(
        review.commit_oid,
        "e1e28e4fbeb92c8201c578cc3cb00877c4d0fad7"
    );
    let second = r.prs[1].details.as_ref().expect("details");
    assert_eq!(second.ci_state, None);
    assert!(
        !second.ci_known,
        "an unknown rollup is unknown, not no checks"
    );
    assert_eq!(second.my_review, Some(None), "never reviewed stays known");
}

/// NEX-75: the head's date comes with its CI; no rollup is "no checks";
/// a last commit that is not the head says nothing, and is unknown.
#[tokio::test]
async fn ci_of_the_head_is_dated_and_unknown_when_not_the_head() {
    let (server, gh) = setup().await;
    let nodes = vec![
        pr_node(
            1,
            json!({ "commits": { "nodes": [ { "commit": {
                "oid": OID, "committedDate": "2026-06-01T00:00:00Z", "statusCheckRollup": null
            } } ] } }),
        ),
        pr_node(
            2,
            json!({ "commits": { "nodes": [ { "commit": {
                "oid": OID_2, "committedDate": "2026-06-01T00:00:00Z",
                "statusCheckRollup": { "state": "SUCCESS" }
            } } ] } }),
        ),
    ];
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(2, nodes, None));
        })
        .await;
    let r = gh.search_prs("q").await.unwrap();
    let first = r.prs[0].details.as_ref().unwrap();
    assert_eq!(
        (first.ci_state, first.ci_known, first.head_at_ms),
        (None, true, Some(1_780_272_000_000))
    );
    let second = r.prs[1].details.as_ref().unwrap();
    assert_eq!((second.ci_state, second.ci_known), (None, false));
}

/// NEX-75: a repo's CI retention; a token that may not read it gets
/// `None` (the caller falls back), other failures are errors, a refused
/// token too.
#[tokio::test]
async fn ci_retention_is_read_or_left_to_the_fallback() {
    use gic_core::ci::Retention;
    let (now, unknown) = (1_790_000_000_000, Retention::default());
    let (server, gh) = setup().await;
    let url = |r: &str| format!("/repos/{r}/actions/permissions/artifact-and-log-retention");
    server
        .mock_async(|when, then| {
            when.method("GET").path(url("me/mine"));
            then.status(200)
                .json_body(json!({ "days": 30, "maximum_allowed_days": 400 }));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method("GET").path(url("cli/cli"));
            then.status(403).json_body(json!({
                "message": "You must have repository read permissions or have the repository Actions policies fine-grained permission.",
                "status": "403"
            }));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method("GET").path(url("o/odd"));
            then.status(200).json_body(json!({ "days": 0 }));
        })
        .await;
    // GitHub's words for an organization with SAML single sign-on.
    server
        .mock_async(|when, then| {
            when.method("GET").path(url("org/sso"));
            then.status(403)
                .header("x-github-sso", "required; url=https://example.test/sso")
                .json_body(json!({
                    "message": "Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization.",
                    "status": "403"
                }));
        })
        .await;
    // #987: a refused token is no answer about the repo.
    server
        .mock_async(|when, then| {
            when.method("GET").path(url("me/revoked"));
            then.status(401)
                .json_body(json!({ "message": "Bad credentials", "status": "401" }));
        })
        .await;
    let refused = gh.ci_retention("me/revoked", now).await.unwrap_err();
    assert_eq!(refused.code(), ErrorCode::Auth);
    assert!(!refused.is_org_denial());
    assert_eq!(gh.ci_retention("org/sso", now).await.unwrap(), unknown);
    assert_eq!(
        gh.ci_retention("me/mine", now).await.unwrap(),
        Retention::of(30)
    );
    assert_eq!(gh.ci_retention("cli/cli", now).await.unwrap(), unknown);
    assert_eq!(gh.ci_retention("gone/repo", now).await.unwrap(), unknown);
    assert!(gh.ci_retention("o/odd", now).await.is_err());
    assert!(gh.ci_retention("../x", now).await.is_err());
}

/// Where the setting cannot be read, the age of a run proves how long the
/// repo keeps CI history at least: 89 days, else 31, else nothing. An
/// answer with a younger run than asked proves nothing, and a failure is
/// an error, so what is stored stays.
#[tokio::test]
async fn an_old_run_proves_how_long_ci_history_is_kept() {
    use gic_core::ci::Retention;
    let (server, gh) = setup().await;
    // 2026-09-21T14:13:20Z.
    let now = 1_790_000_000_000;
    let (long_ago, a_month_ago) = ("<2026-06-24", "<2026-08-21");
    server
        .mock_async(|when, then| {
            when.method("GET")
                .path_matches(r"/actions/permissions/artifact-and-log-retention$");
            then.status(403)
                .json_body(json!({ "message": "Forbidden", "status": "403" }));
        })
        .await;
    let answer = async |repo: &str, before: &str, status: u16, created: Option<&str>| {
        let runs: Vec<_> = (created.iter())
            .map(|at| json!({ "id": 1, "created_at": at }))
            .collect();
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(format!("/repos/{repo}/actions/runs"))
                    .query_param("created", before)
                    .query_param("per_page", "1");
                then.status(status)
                    .json_body(json!({ "total_count": runs.len(), "workflow_runs": runs }));
            })
            .await
    };
    let first = answer("o/old", long_ago, 200, Some("2026-06-23T23:59:59Z")).await;
    let second = answer("o/old", a_month_ago, 200, Some("2026-08-20T10:00:00Z")).await;
    assert_eq!(
        gh.ci_retention("o/old", now).await.unwrap(),
        Retention::at_least(89)
    );
    assert_eq!(
        (first.calls_async().await, second.calls_async().await),
        (1, 0),
        "one proof is enough"
    );

    answer("o/young", long_ago, 200, None).await;
    answer("o/young", a_month_ago, 200, Some("2026-08-20T10:00:00Z")).await;
    assert_eq!(
        gh.ci_retention("o/young", now).await.unwrap(),
        Retention::at_least(31)
    );

    // A host that ignores the filter answers with its newest run.
    answer("o/new", long_ago, 200, Some("2026-09-21T10:00:00Z")).await;
    answer("o/new", a_month_ago, 200, None).await;
    assert_eq!(
        gh.ci_retention("o/new", now).await.unwrap(),
        Retention::default()
    );

    answer("o/closed", long_ago, 403, None).await;
    assert_eq!(
        gh.ci_retention("o/closed", now).await.unwrap(),
        Retention::default()
    );
    answer("o/revoked", long_ago, 401, None).await;
    let refused = gh.ci_retention("o/revoked", now).await.unwrap_err();
    assert_eq!(refused.code(), ErrorCode::Auth);
}

#[tokio::test]
async fn a_missing_required_field_fails_the_whole_fetch() {
    let (server, gh) = setup().await;
    let nodes = vec![
        pr_node(1, json!({})),
        pr_node(
            2,
            json!({ "repository": { "databaseId": null, "id": "R", "nameWithOwner": "o/r", "isPrivate": false } }),
        ),
    ];
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(2, nodes, None));
        })
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Host);
    assert!(err.to_string().contains("repository ID"), "{err}");
}

#[tokio::test]
async fn follows_pages_and_marks_capped_results_incomplete() {
    let (server, gh) = setup().await;
    let mock1 = server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({ "variables": { "after": null } }).to_string());
            then.status(200)
                .json_body(page(2, vec![pr_node(1, json!({}))], Some("c1")));
        })
        .await;
    let mock2 = server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({ "variables": { "after": "c1" } }).to_string());
            then.status(200)
                .json_body(page(2, vec![pr_node(2, json!({}))], None));
        })
        .await;
    let r = gh.search_prs("q").await.unwrap();
    assert_eq!(r.prs.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2]);
    assert!(r.complete);

    // More matches than GitHub will return: never complete.
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200)
                .json_body(page(1_500, vec![pr_node(1, json!({}))], None));
        })
        .await;
    let r = gh.search_prs("q").await.unwrap();
    assert!(!r.complete && !r.read_all);
    assert_eq!(r.total, 1_500);
    mock1.assert_async().await;
    mock2.assert_async().await;
}

/// A terminal cursor alone cannot prove that an uncapped search is whole.
#[tokio::test]
async fn a_short_search_does_not_remove_members_it_did_not_return() {
    use gic_core::cache::{Cache, Owner, SectionFetch};
    use gic_proto::{AccountId, Host};
    let (server, gh) = setup().await;
    let root = std::env::temp_dir().join(format!("gic-short-search-{}", std::process::id()));
    let owner = Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: 1,
        },
        login: "reader".into(),
        scopes: "repo".into(),
    };
    let cache = Cache::open(&root, &owner).unwrap();
    let head = "a".repeat(40);
    let node = |n| {
        pr_node(
            n,
            json!({"headRefOid":head,
        "commits":{"nodes":[{"commit":{"oid":head,"statusCheckRollup":null}}]}}),
        )
    };
    let store = |found: gic_core::provider::SearchResult, at| {
        let cache = cache.clone();
        async move {
            cache
                .record_section_fetch(SectionFetch {
                    section_key: "short".into(),
                    started_ms: at,
                    finished_ms: at + 1,
                    complete: found.complete,
                    total: found.total,
                    prs: found.prs,
                    hidden: found.hidden,
                    read_all: found.read_all,
                })
                .await
                .unwrap();
        }
    };
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200)
                .json_body(page(2, vec![node(1), node(2)], None));
        })
        .await;
    let whole = gh.search_prs("is:pr").await.unwrap();
    assert!(whole.complete && whole.read_all);
    store(whole, 100).await;
    for (nodes, at) in [(vec![node(1)], 200), (vec![], 300)] {
        server.reset_async().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(page(2, nodes, None));
            })
            .await;
        let short = gh.search_prs("is:pr").await.unwrap();
        let (complete, read_all) = (short.complete, short.read_all);
        store(short, at).await;
        let after = cache.section("short".into(), 100).await.unwrap();
        let mut numbers: Vec<_> = after.prs.iter().map(|pr| pr.id.number).collect();
        numbers.sort_unstable();
        assert_eq!(
            numbers,
            [1, 2],
            "a short answer must not prune the missing member"
        );
        assert!(!complete && !read_all, "the reported count was not reached");
        assert_eq!(after.sync.unwrap().complete, Some(false));
    }
    server.reset_async().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(0, vec![], None));
        })
        .await;
    let empty = gh.search_prs("is:pr").await.unwrap();
    assert!(
        empty.complete && empty.read_all,
        "a whole empty result is still complete"
    );
    store(empty, 400).await;
    assert!(
        cache
            .section("short".into(), 100)
            .await
            .unwrap()
            .prs
            .is_empty()
    );
    drop(cache);
    let _ = std::fs::remove_dir_all(root);
}

/// Explicit hidden rows account for a count only at their own null positions.
#[tokio::test]
async fn access_denials_cannot_hide_a_short_search() {
    for (total, path, expected) in [
        (2, json!(["search", "nodes", 1]), true),
        (3, json!(["search", "nodes", 1]), false),
        (2, Value::Null, false),
    ] {
        let (server, gh) = setup().await;
        let mut body = page(total, vec![pr_node(1, json!({})), Value::Null], None);
        body["errors"] = json!([{
            "type":"FORBIDDEN", "path":path, "message":"SAML enforcement",
            "extensions":{"saml_failure":true}
        }]);
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(body);
            })
            .await;
        let result = gh.search_prs("is:pr").await.unwrap();
        assert_eq!(result.read_all, expected, "total {total}, path {path}");
        assert!(!result.complete && result.hidden.is_some());
    }
}

/// NEX-169: a paged search reads a small first page, then pages of 25,
/// and tells each page's PRs as it comes. The result still holds them all.
#[tokio::test]
async fn a_paged_search_reads_a_small_first_page_and_tells_each_page() {
    let (server, gh) = setup().await;
    let asked = |first: u64, after: Option<&str>| {
        json!({ "variables": { "first": first, "after": after } }).to_string()
    };
    let mock1 = server
        .mock_async(|when, then| {
            when.method("POST").json_body_includes(asked(10, None));
            then.status(200).json_body(page(
                3,
                vec![pr_node(1, json!({})), pr_node(2, json!({}))],
                Some("c1"),
            ));
        })
        .await;
    let mock2 = server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(asked(25, Some("c1")));
            then.status(200)
                .json_body(page(3, vec![pr_node(3, json!({}))], None));
        })
        .await;
    let told = std::sync::Mutex::new(Vec::new());
    let each = |prs: &[gic_core::cache::PrRecord]| {
        told.lock()
            .unwrap()
            .push(prs.iter().map(|p| p.number).collect::<Vec<_>>());
    };
    let paging = gic_core::provider::Paging {
        first: Some(10),
        pages: None,
        each: Some(&each),
    };
    let r = gh.search_prs_paged("q", paging).await.unwrap();
    assert_eq!(*told.lock().unwrap(), [vec![1, 2], vec![3]]);
    assert_eq!(r.prs.len(), 3);
    assert!(r.complete);
    mock1.assert_async().await;
    mock2.assert_async().await;
}

#[tokio::test]
async fn graphql_errors_are_failures_even_with_data() {
    let (server, gh) = setup().await;
    let mut body = page(1, vec![pr_node(1, json!({}))], None);
    body["errors"] = json!([ { "message": "Something went wrong\u{1b}[31m", "path": ["search"] } ]);
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(body);
        })
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Host);
    assert!(!err.to_string().contains('\u{1b}'), "host text is cleaned");
}

#[tokio::test]
async fn rate_limits_are_reported_with_the_wait_and_not_retried() {
    let (server, gh) = setup().await;
    let mock = server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(403)
                .header("retry-after", "42")
                .json_body(json!({ "message": "You have exceeded a secondary rate limit." }));
        })
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::RateLimited);
    assert!(matches!(
        err,
        gic_core::Error::RateLimited {
            retry_after_secs: 42,
            ..
        }
    ));

    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(json!({ "errors": [ { "type": "RATE_LIMITED", "message": "API rate limit exceeded" } ] }));
        })
        .await;
    assert_eq!(
        gh.search_prs("q").await.unwrap_err().code(),
        ErrorCode::RateLimited
    );
    mock.assert_async().await;
}

/// #459: the provider tells the GraphQL budget its last answer named.
#[tokio::test]
async fn the_provider_tells_the_last_graphql_budget() {
    let (server, gh) = setup().await;
    assert_eq!(gh.graphql_budget(), None, "no answer yet");
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200)
                .header("x-ratelimit-resource", "graphql")
                .header("x-ratelimit-remaining", "480")
                .header("x-ratelimit-limit", "5000")
                .header("x-ratelimit-reset", "1800000000")
                .json_body(json!({ "data": { "viewer": { "login": "me", "databaseId": 7 } } }));
        })
        .await;
    gh.viewer().await.unwrap();
    let budget = gh.graphql_budget().expect("named");
    assert_eq!((budget.remaining, budget.limit), (480, 5000));
    assert_eq!(budget.reset_ms, 1_800_000_000_000);
    assert!(
        !budget.allows_background(1_799_999_000_000),
        "under a tenth"
    );
}

#[tokio::test]
async fn bad_tokens_and_sso_are_auth_errors() {
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(401)
                .json_body(json!({ "message": "Bad credentials" }));
        })
        .await;
    let err = gh.viewer().await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Auth);
    assert!(
        !format!("{err:?} {err}").contains(TOKEN),
        "the token never appears in errors"
    );

    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(403)
                .header("x-github-sso", "required; url=https://example.test/sso");
        })
        .await;
    let err = gh.viewer().await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Auth);
    assert!(err.remediation().unwrap().contains("authorize"));
}

mod search_type {
    //! NEX-76: `ISSUE` returns 0 rows, with no error, for a query with `OR`
    //! or parentheses; `ISSUE_ADVANCED` reads them.

    use super::*;

    /// GitHub's answer to a `SearchType` it does not have (the shape of
    /// github.com's answer to an unknown type, 2026-09-27).
    fn no_such_type() -> Value {
        json!({ "errors": [{
            "path": ["query", "search", "type"],
            "extensions": { "code": "argumentLiteralsIncompatible", "typeName": "Field", "argumentName": "type" },
            "locations": [{ "line": 2, "column": 3 }],
            "message": "Argument 'type' on Field 'search' has an invalid value (ISSUE_ADVANCED). Expected type 'SearchType!'."
        }] })
    }

    #[tokio::test]
    async fn a_boolean_query_is_sent_with_the_advanced_search() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("type: ISSUE_ADVANCED");
                then.status(200)
                    .json_body(page(1, vec![pr_node(1, json!({}))], None));
            })
            .await;
        let r = gh.search_prs("is:pr (author:a OR author:b)").await.unwrap();
        assert_eq!(r.prs.len(), 1);
        mock.assert_async().await;
    }

    /// The advanced search reads `repo:a repo:b` as both repos and finds
    /// nothing, with no error: the section was empty. A host that falls
    /// back gets the query as written, which its search reads as either.
    #[tokio::test]
    async fn two_repos_are_sent_as_either_of_them() {
        let (server, gh) = setup().await;
        let advanced = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("type: ISSUE_ADVANCED")
                    .json_body_includes(
                        r#"{ "variables": { "q": "is:pr (repo:a/b OR repo:c/d) is:open" } }"#,
                    );
                then.status(200)
                    .json_body(page(1, vec![pr_node(1, json!({}))], None));
            })
            .await;
        let r = gh.search_prs("is:pr repo:a/b is:open repo:c/d").await;
        assert_eq!(r.unwrap().prs.len(), 1);
        advanced.assert_async().await;

        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("type: ISSUE_ADVANCED");
                then.status(200).json_body(no_such_type());
            })
            .await;
        let basic = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("type: ISSUE,")
                    .json_body_includes(
                        r#"{ "variables": { "q": "is:pr repo:a/b is:open repo:c/d" } }"#,
                    );
                then.status(200)
                    .json_body(page(1, vec![pr_node(1, json!({}))], None));
            })
            .await;
        let r = gh.search_prs("is:pr repo:a/b is:open repo:c/d").await;
        assert_eq!(r.unwrap().prs.len(), 1);
        basic.assert_async().await;
    }

    /// #54: GitHub's search follows no rename. It gives 0 rows and no error
    /// for a repo's old name, as for a repo that does not exist. So the
    /// first page asks for the repos it names too: a renamed one is
    /// searched for by its name now, from the next search on in one
    /// request. Another repo that takes the old name is found at once.
    /// What GitHub says of a repo never makes a row look denied.
    #[tokio::test]
    async fn a_renamed_repo_is_searched_for_by_its_name_now() {
        let (server, gh) = setup().await;
        let query = "is:pr (repo:facebook/rocksdb OR repo:Cli/cli) -repo:a/gone";
        let ask = |q: &str| json!({ "variables": { "q": q } }).to_string();
        let old = query.to_owned();
        let new = query.replace("facebook/rocksdb", "meta/rocksdb");
        let answer = |rocks: &str, rows: Value| {
            let mut a = rows;
            a["data"]["named0"] = json!({ "nameWithOwner": rocks });
            a["data"]["named1"] = json!({ "nameWithOwner": "cli/cli" });
            a["data"]["named2"] = Value::Null;
            a["errors"] = json!([
                { "type": "NOT_FOUND", "path": ["named2"],
                  "message": "Could not resolve to a Repository with the name 'a/gone'." },
            ]);
            a
        };
        let cli = || page(1, vec![pr_node(1, json!({}))], None);
        let both = || {
            let rows = vec![pr_node(1, json!({})), pr_node(2, json!({}))];
            page(2, rows, Some("C"))
        };
        let by_old = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes(r#"named0: repository(owner: \"facebook\", name: \"rocksdb\")"#)
                    .body_includes(r#"named2: repository(owner: \"a\", name: \"gone\")"#)
                    .json_body_includes(ask(&old));
                then.status(200).json_body(answer("meta/rocksdb", cli()));
            })
            .await;
        // The second page asks for no repo again.
        let more = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_excludes("named0")
                    .json_body_includes(
                        json!({ "variables": { "q": new, "after": "C" } }).to_string(),
                    );
                then.status(200).json_body(page(2, vec![], None));
            })
            .await;
        let by_new = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes(r#"named0: repository(owner: \"facebook\", name: \"rocksdb\")"#)
                    .json_body_includes(ask(&new));
                then.status(200).json_body(answer("meta/rocksdb", both()));
            })
            .await;
        for times in 1..=2 {
            let r = gh.search_prs(query).await.unwrap();
            assert_eq!((r.prs.len(), r.total, r.complete), (2, 2, true));
            by_old.assert_calls_async(1).await;
            by_new.assert_calls_async(times).await;
            more.assert_calls_async(times).await;
        }
        by_old.delete_async().await;
        by_new.delete_async().await;
        let none = page(0, vec![], None);
        let stale = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(ask(&new));
                then.status(200).json_body(answer("facebook/rocksdb", none));
            })
            .await;
        let taken = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(ask(&old));
                then.status(200)
                    .json_body(answer("facebook/rocksdb", cli()));
            })
            .await;
        assert_eq!(gh.search_prs(query).await.unwrap().prs.len(), 1);
        stale.assert_async().await;
        taken.assert_async().await;
    }

    /// #54: a query whose repos GitHub does not know is an error, not 0
    /// rows: a wrong name, or a repo this token cannot see. A repo that
    /// GitHub knows with no row is 0 rows.
    #[tokio::test]
    async fn a_search_in_no_known_repo_is_not_found() {
        for (query, known, rows, want) in [
            (
                "is:pr repo:a/gone repo:b/gone",
                None,
                0,
                Some("a/gone, b/gone"),
            ),
            ("is:pr repo:a/gone repo:b/gone", Some(1), 0, None),
            ("is:pr (repo:a/gone OR author:me)", None, 1, None),
            ("is:pr -repo:a/gone", None, 0, None),
        ] {
            let (server, gh) = setup().await;
            let nodes = (0..rows).map(|n| pr_node(n + 1, json!({}))).collect();
            let mut answer = page(rows, nodes, None);
            let mut errors = Vec::new();
            for i in 0..2 {
                answer["data"][format!("named{i}")] = if known == Some(i) {
                    json!({ "nameWithOwner": "b/gone" })
                } else {
                    errors.push(json!({ "type": "NOT_FOUND", "path": [format!("named{i}")],
                                        "message": "Could not resolve to a Repository" }));
                    Value::Null
                };
            }
            answer["errors"] = json!(errors);
            server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(200).json_body(answer);
                })
                .await;
            match (gh.search_prs(query).await, want) {
                (Ok(r), None) => assert_eq!(r.total, rows, "{query}"),
                (Err(e), Some(names)) => {
                    assert_eq!(e.code(), ErrorCode::NotFound);
                    assert!(e.to_string().contains(names), "{e}");
                }
                (got, _) => panic!("{query}: {got:?}"),
            }
        }
    }

    #[test]
    fn only_terms_that_cannot_both_hold_are_grouped() {
        use gic_github::search::advanced;
        for (query, sent) in [
            ("repo:a/b org:c user:d", "(repo:a/b OR org:c OR user:d)"),
            ("is:pr author:a Author:b", "is:pr (author:a OR Author:b)"),
            (
                "is:pr status:failure status:pending repo:a/b",
                "is:pr (status:failure OR status:pending) repo:a/b",
            ),
            (
                "repo:a/b repo:c/d (label:x OR label:y)",
                "(repo:a/b OR repo:c/d) (label:x OR label:y)",
            ),
        ] {
            assert_eq!(advanced(query), sent);
        }
        for same in [
            "is:pr is:open repo:a/b author:@me",
            // Both can hold.
            "label:x label:y involves:a involves:b",
            "is:issue status:a status:b",
            // Excluded, joined, in parentheses or in quotes.
            "-repo:a/b -repo:c/d",
            "NOT repo:a/b repo:c/d",
            "repo:a/b OR repo:c/d",
            "(repo:a/b is:open) (repo:c/d is:draft)",
            "\"repo:a/b repo:c/d\" label:\"x repo:e/f\"",
            "repo:a/b \"not closed repo:c/d",
        ] {
            assert_eq!(advanced(same), same);
        }
    }

    /// A host without it: the basic search from then on; a boolean query
    /// there is an error, never 0 rows.
    #[tokio::test]
    async fn a_host_without_it_falls_back_once_and_refuses_or() {
        let (server, gh) = setup().await;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("type: ISSUE_ADVANCED");
                then.status(200).json_body(no_such_type());
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("type: ISSUE,");
                then.status(200)
                    .json_body(page(1, vec![pr_node(1, json!({}))], None));
            })
            .await;
        assert_eq!(gh.search_prs("is:pr author:a").await.unwrap().prs.len(), 1);
        assert_eq!(gh.search_prs("is:pr author:b").await.unwrap().prs.len(), 1);
        let err = gh
            .search_prs("is:pr author:a OR author:b")
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Usage, "{err}");
        // NEX-372: it says the host does not support the search, which
        // fits `:next`'s built-in search as well as a section's query.
        assert!(
            err.to_string()
                .starts_with("this host does not support a search with OR or parentheses"),
            "{err}"
        );
        assert!(!err.to_string().contains("change the section"), "{err}");
        mock1.assert_async().await;
        mock2.assert_calls_async(2).await;
    }

    /// A query GitHub stops for its resource limits (since 2025-09): an
    /// error that says so, and nothing of its partial data.
    #[tokio::test]
    async fn resource_limits_are_named_and_nothing_is_kept() {
        let (server, gh) = setup().await;
        let mut answer = page(2, vec![pr_node(1, json!({})), Value::Null], None);
        answer["errors"] = json!([{
            "type": "RESOURCE_LIMITS_EXCEEDED",
            "message": "Resource limits for this query exceeded."
        }]);
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        let err = gh.search_prs("is:pr").await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host);
        assert!(err.to_string().contains("resource limits"), "{err}");
    }
}

mod access {
    //! NEX-63: organizations that keep data from the token. Shapes from
    //! GitHub's docs, cli/cli#5587 (SAML) and cli/cli#507 (OAuth apps).

    use super::*;

    const SAML: &str = "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization.";
    const OAUTH: &str = "Although you appear to have the correct authorization credentials, the `acme` organization has enabled OAuth App access restrictions, meaning that data access to third-parties is limited. For more information on these restrictions, including how to enable this app, visit https://docs.github.com/articles/restricting-access-to-your-organization-s-data/";
    const ALLOW_LIST: &str = "Although you appear to have the correct authorization credentials, the `acme` organization has an IP allow list enabled, and your IP address is not permitted to access this resource.";
    const LINK: &str = "https://github.com/orgs/acme/sso?authorization_request=A1B2C3";

    /// A search where SAML hides one PR: the other PR stays, the result is
    /// incomplete, and it says why with the authorize link.
    #[tokio::test]
    async fn a_search_keeps_what_sso_did_not_hide() {
        let (server, gh) = setup().await;
        let mut answer = page(2, vec![pr_node(7, json!({})), Value::Null], None);
        answer["errors"] = json!([{
            "type": "FORBIDDEN", "path": ["search", "nodes", 1],
            "extensions": { "saml_failure": true },
            "locations": [{ "line": 4, "column": 5 }], "message": SAML
        }]);
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .header("x-github-sso", format!("required; url={LINK}").as_str())
                    .json_body(answer);
            })
            .await;
        let r = gh.search_prs("is:pr").await.unwrap();
        assert_eq!(r.prs.len(), 1);
        assert!(!r.complete, "a hidden PR makes the result incomplete");
        assert!(r.read_all, "but every page was read (NEX-140)");
        let h = r.hidden.unwrap();
        assert_eq!(h.count, 1);
        assert!(h.why.contains("SAML single sign-on"), "{}", h.why);
        assert!(h.hint.contains(LINK), "{}", h.hint);
        assert!(
            !h.why.contains("acme"),
            "no host text in what reaches the log"
        );
    }

    /// A link to another host is never shown; the hint says what to run.
    #[tokio::test]
    async fn an_sso_link_to_another_host_is_left_out() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(403)
                    .header("x-github-sso", "required; url=https://evil.example/sso");
            })
            .await;
        let err = gh.viewer().await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Auth);
        let hint = err.remediation().unwrap();
        assert!(!hint.contains("evil"), "{hint}");
        assert!(hint.contains("gh auth refresh"), "{hint}");
    }

    /// An org's OAuth-app restriction, over GraphQL and over REST: named,
    /// with the org in the hint and not in the message.
    #[tokio::test]
    async fn an_oauth_app_restriction_is_named() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({
                    "data": { "node": null },
                    "errors": [{ "type": "FORBIDDEN", "path": ["node"], "message": OAUTH }]
                }));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET");
                then.status(403).json_body(json!({
                    "message": OAUTH,
                    "documentation_url": "https://docs.github.com/articles/restricting-access-to-your-organization-s-data/",
                    "status": "403"
                }));
            })
            .await;
        let graphql = gh.pr_detail("PR_x").await.unwrap_err();
        let rest = gh.repo("acme/app").await.unwrap_err();
        for err in [graphql, rest] {
            assert_eq!(err.code(), ErrorCode::Auth, "{err}");
            assert!(
                err.to_string().contains("OAuth app access restrictions"),
                "{err}"
            );
            assert!(!err.log_text().contains("acme"), "{}", err.log_text());
            assert!(err.remediation().unwrap().contains("`acme`"));
        }
    }

    /// An organization that lets only some IP addresses in, for a user who
    /// is not on its network: a search keeps its other rows, and a read of
    /// that organization alone names the cause and what to do.
    #[tokio::test]
    async fn an_ip_allow_list_hides_only_its_own_rows() {
        let (server, gh) = setup().await;
        let mut answer = page(2, vec![pr_node(7, json!({})), Value::Null], None);
        answer["errors"] = json!([{
            "type": "FORBIDDEN", "path": ["search", "nodes", 1],
            "extensions": { "saml_failure": false, "ip_allow_list_failure": true },
            "locations": [{ "line": 4, "column": 5 }], "message": ALLOW_LIST
        }]);
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET");
                then.status(403).json_body(json!({ "message": ALLOW_LIST }));
            })
            .await;
        let r = gh.search_prs("is:pr").await.unwrap();
        assert_eq!((r.prs.len(), r.complete, r.read_all), (1, false, true));
        let h = r.hidden.unwrap();
        assert_eq!(h.count, 1);
        assert!(h.why.contains("IP addresses"), "{}", h.why);
        assert!(!h.why.contains("acme"), "no host text in the log");
        assert!(h.hint.contains("`acme`"), "{}", h.hint);

        let err = gh.repo("acme/app").await.unwrap_err();
        assert!(err.is_org_denial(), "{err}");
        assert!(err.remediation().unwrap().contains("VPN"));
    }

    /// Every REST call asks for the API version whose shapes gic reads.
    #[tokio::test]
    async fn rest_calls_pin_the_api_version() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("GET")
                    .header("x-github-api-version", "2022-11-28");
                then.status(404)
                    .json_body(json!({ "message": "Not Found" }));
            })
            .await;
        let err = gh.repo("acme/app").await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::NotFound, "{err}");
        mock.assert_async().await;
    }
}

#[tokio::test]
async fn server_errors_are_retried_then_reported() {
    let (server, gh) = setup().await;
    let mock1 = server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(502).up_to_n_times(1);
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200)
                .json_body(page(1, vec![pr_node(1, json!({}))], None));
        })
        .await;
    assert_eq!(gh.search_prs("q").await.unwrap().prs.len(), 1);

    let (server, gh) = setup().await;
    let mock2 = server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(503);
        })
        .await;
    assert_eq!(
        gh.search_prs("q").await.unwrap_err().code(),
        ErrorCode::Host
    );
    mock1.assert_async().await;
    mock2.assert_calls_async(3).await;
}

#[tokio::test]
async fn redirects_are_never_followed() {
    let (server, gh) = setup().await;
    let target = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(307)
                .header("location", format!("{}/steal", target.base_url()));
        })
        .await;
    let mock = target
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200);
        })
        .await;
    assert!(gh.viewer().await.is_err());
    mock.assert_calls_async(0).await;
}

/// Review of #795: a config repo's old name. GitHub answers 301 with the
/// repo's `/repositories/{id}` (docs.github.com, "Best practices for using
/// the REST API"): followed once, on this host alone.
#[tokio::test]
async fn a_renamed_repo_is_read_under_its_name_now() {
    use gic_core::provider::Provider as _;
    let (server, gh) = setup().await;
    let other = MockServer::start_async().await;
    let moved = |from: &'static str, to: String| {
        server.mock_async(move |when, then| {
            when.method("GET").path(from);
            then.status(301)
                .header("location", to)
                .json_body(json!({ "message": "Moved Permanently" }));
        })
    };
    let repo = json!({ "id": 42, "node_id": "R_42", "full_name": "new/name", "private": false });
    let by_id = server
        .mock_async(|when, then| {
            when.method("GET").path("/repositories/42");
            then.status(200).json_body(repo.clone());
        })
        .await;
    moved("/repos/old/name", server.url("/repositories/42")).await;
    let r = gh.repo("old/name").await.unwrap();
    assert_eq!((r.db_id, r.full_name.as_str()), (42, "new/name"));
    by_id.assert_calls_async(1).await;

    // Another host, another path, and a second redirect are not followed.
    let elsewhere = other
        .mock_async(|when, then| {
            when.method("GET");
            then.status(200).json_body(repo.clone());
        })
        .await;
    moved("/repos/to/other", other.url("/repositories/42")).await;
    moved("/repos/to/path", server.url("/repositories/42/hooks")).await;
    moved("/repos/to/loop", server.url("/repositories/43")).await;
    let twice = server
        .mock_async(|when, then| {
            when.method("GET").path("/repositories/43");
            then.status(301)
                .header("location", server.url("/repositories/42"));
        })
        .await;
    for name in ["to/other", "to/path", "to/loop"] {
        let e = gh.repo(name).await.unwrap_err();
        assert!(e.to_string().contains("HTTP 301"), "{name}: {e}");
    }
    twice.assert_calls_async(1).await;
    elsewhere.assert_calls_async(0).await;
    by_id.assert_calls_async(1).await;
}

#[tokio::test]
async fn oversized_answers_are_errors_not_truncated() {
    let (server, gh) = setup().await;
    let huge = "x".repeat(17 * 1024 * 1024);
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).body(huge);
        })
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert!(err.to_string().contains("larger than"), "{err}");
}

#[tokio::test]
async fn viewer_reports_account_and_normalized_scopes() {
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200)
                .header("x-oauth-scopes", "repo, read:org, gist")
                .json_body(
                    json!({ "data": { "viewer": { "login": "octocat", "databaseId": 583231 } } }),
                );
        })
        .await;
    let v = gh.viewer().await.unwrap();
    assert_eq!(
        (v.login.as_str(), v.account.user_db_id),
        ("octocat", 583231)
    );
    assert_eq!(v.scopes, "gist,read:org,repo");
}

#[tokio::test]
async fn requests_are_serial() {
    // Two concurrent calls with a 100 ms minimum gap: the second must wait
    // for the first, so both together take at least the gap.
    let server = MockServer::start_async().await;
    let client = Client::for_local_test(
        &format!("{}/graphql", server.base_url()),
        SecretString::from(TOKEN.to_owned()),
        Pacing {
            min_gap: Duration::from_millis(100),
            ..fast()
        },
    )
    .unwrap();
    let gh = GitHub::new(client);
    let mock = server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200)
                .json_body(json!({ "data": { "viewer": { "login": "o", "databaseId": 1 } } }));
        })
        .await;
    let start = std::time::Instant::now();
    let (a, b) = tokio::join!(gh.viewer(), gh.viewer());
    assert!(a.is_ok() && b.is_ok());
    assert!(
        start.elapsed() >= Duration::from_millis(100),
        "{:?}",
        start.elapsed()
    );
    mock.assert_calls_async(2).await;
}

/// Records when a request reached the server, and its `n` variable.
fn arrived(
    seen: &std::sync::Mutex<Vec<(std::time::Instant, String)>>,
    req: &HttpMockRequest,
) -> HttpMockResponse {
    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
    let n = body["variables"]["n"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    seen.lock().unwrap().push((std::time::Instant::now(), n));
    HttpMockResponse::builder()
        .status(200)
        .body(json!({ "data": { "ok": true } }).to_string())
        .build()
}

/// A test server that answers each request after `delay`, and a client
/// with `min_gap` between starts and a serial background lane.
async fn arrivals(
    delay: Duration,
    min_gap: Duration,
) -> (
    MockServer,
    std::sync::Arc<Client>,
    std::sync::Arc<std::sync::Mutex<Vec<(std::time::Instant, String)>>>,
) {
    arrivals_wide(delay, min_gap, 1).await
}

/// `arrivals` with at most `background_wide` background requests in
/// flight (#1009).
async fn arrivals_wide(
    delay: Duration,
    min_gap: Duration,
    background_wide: usize,
) -> (
    MockServer,
    std::sync::Arc<Client>,
    std::sync::Arc<std::sync::Mutex<Vec<(std::time::Instant, String)>>>,
) {
    let server = MockServer::start_async().await;
    let seen: std::sync::Arc<std::sync::Mutex<Vec<(std::time::Instant, String)>>> =
        std::sync::Arc::default();
    let arrivals = std::sync::Arc::clone(&seen);
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.respond_with(move |req| arrived(&arrivals, req))
                .delay(delay);
        })
        .await;
    let client = Client::for_local_test(
        &format!("{}/graphql", server.base_url()),
        SecretString::from(TOKEN.to_owned()),
        Pacing {
            min_gap,
            background_wide,
            ..fast()
        },
    )
    .unwrap();
    (server, std::sync::Arc::new(client), seen)
}

fn ask(client: &std::sync::Arc<Client>, n: &str) -> impl Future<Output = ()> + use<> {
    let (client, n) = (std::sync::Arc::clone(client), n.to_owned());
    async move {
        client
            .graphql::<Value>("query($n: String) { ok }", json!({ "n": n }))
            .await
            .unwrap();
    }
}

/// NEX-169: a request the user waits for starts while a background
/// request is in flight; it never waits for one. Each lane is serial: the
/// next background request starts only after the answer before it.
#[tokio::test]
async fn a_user_request_does_not_wait_for_background_ones() {
    // Long, so a CI runner that stalls between two requests does not read
    // as a wait for the answer (200 ms failed once).
    let delay = Duration::from_millis(800);
    let gap = Duration::from_millis(50);
    let (_server, client, seen) = arrivals(delay, gap).await;
    let pause = || tokio::time::sleep(Duration::from_millis(20));
    let a = tokio::spawn(ask(&client, "a"));
    pause().await;
    let b1 = tokio::spawn(ask(&client, "b1"));
    pause().await;
    let b2 = tokio::spawn(ask(&client, "b2"));
    pause().await;
    // Task-locals do not cross `spawn`: the lane is set inside the task.
    let u = tokio::spawn(gic_core::provider::as_user(ask(&client, "u")));
    pause().await;
    let u2 = tokio::spawn(gic_core::provider::as_user(ask(&client, "u2")));
    for task in [a, b1, b2, u, u2] {
        task.await.unwrap();
    }
    let seen = seen.lock().unwrap().clone();
    let at = |n: &str| seen.iter().find(|(_, m)| m == n).unwrap().0;
    let order: Vec<&str> = seen.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(order, ["a", "u", "b1", "u2", "b2"]);
    assert!(at("u") - at("a") < delay, "u waited for a's answer");
    // Each lane is serial: the next request starts after the answer.
    for (x, y) in [("a", "b1"), ("b1", "b2"), ("u", "u2")] {
        let between = at(y) - at(x);
        assert!(between >= delay, "{between:?} between {x} and {y}");
    }
}

/// #1009: while the last minute was light, three background requests are
/// in flight at once. The fourth waits for a place, and a request the
/// user waits for needs none.
#[tokio::test]
async fn background_requests_go_three_at_a_time() {
    let delay = Duration::from_millis(300);
    let (_server, client, seen) = arrivals_wide(delay, Duration::ZERO, 3).await;
    tokio::join!(
        ask(&client, "a"),
        ask(&client, "b"),
        ask(&client, "c"),
        ask(&client, "d"),
        gic_core::provider::as_user(ask(&client, "u")),
    );
    let seen = seen.lock().unwrap().clone();
    let at = |n: &str| seen.iter().find(|(_, m)| m == n).unwrap().0;
    for n in ["b", "c", "u"] {
        let after = at(n).saturating_duration_since(at("a"));
        assert!(after < delay, "{n} waited for an answer: {after:?}");
    }
    let after = at("d") - at("a").min(at("b")).min(at("c"));
    assert!(after >= delay, "d did not wait for a place: {after:?}");
}

/// #1009: after a rate limit the background lane is serial again, also
/// when GitHub says it in a GraphQL answer with HTTP 200.
#[tokio::test]
async fn a_rate_limit_makes_background_requests_serial() {
    // A REST read's rate limit counts as well (review of #1009).
    for (method, status, body) in [
        ("GET", 429, json!({ "message": "slow down" })),
        ("POST", 429, json!({ "message": "slow down" })),
        (
            "POST",
            200,
            json!({ "errors": [ { "type": "RATE_LIMITED", "message": "API rate limit exceeded" } ] }),
        ),
    ] {
        let delay = Duration::from_millis(200);
        let (server, client, seen) = arrivals_wide(delay, Duration::ZERO, 3).await;
        server.reset_async().await;
        let refusal = server
            .mock_async(|when, then| {
                when.method(method);
                then.status(status).json_body(body);
            })
            .await;
        let refused = if method == "GET" {
            client.rest_get::<Value>("/rate").await.map(|_| ())
        } else {
            client
                .graphql::<Value>("query { ok }", json!({}))
                .await
                .map(|_| ())
        };
        assert!(
            matches!(refused, Err(gic_core::Error::RateLimited { .. })),
            "{refused:?}"
        );
        refusal.delete_async().await;
        let arrivals = std::sync::Arc::clone(&seen);
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.respond_with(move |req| arrived(&arrivals, req))
                    .delay(delay);
            })
            .await;
        tokio::join!(ask(&client, "a"), ask(&client, "b"));
        let seen = seen.lock().unwrap().clone();
        let between = seen[1].0 - seen[0].0;
        assert!(
            between >= delay,
            "{method} {status}: {between:?} between the two"
        );
    }
}

/// NEX-169: in the user lane the newest ask goes first. A request of an
/// older ask that still waits goes after it: the user waits for what they
/// asked last.
#[tokio::test]
async fn the_newest_user_ask_goes_first() {
    use gic_core::provider::as_user;
    let (_server, client, seen) = arrivals(Duration::from_millis(200), Duration::ZERO).await;
    let pause = || tokio::time::sleep(Duration::from_millis(20));
    let first = tokio::spawn(as_user(ask(&client, "first")));
    pause().await;
    let older = tokio::spawn(as_user(ask(&client, "older")));
    pause().await;
    let newer = tokio::spawn(as_user(ask(&client, "newer")));
    for task in [first, older, newer] {
        task.await.unwrap();
    }
    let seen = seen.lock().unwrap().clone();
    let order: Vec<&str> = seen.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(order, ["first", "newer", "older"]);
}

/// NEX-220: in the background lane the next page of the walk on screen
/// goes before a background request that waits. A prefetch queued while
/// a page was in flight went between two pages before: arrival order.
#[tokio::test]
async fn the_walks_next_page_goes_before_a_queued_background_request() {
    let (_server, client, seen) = arrivals(Duration::from_millis(200), Duration::ZERO).await;
    let pages = {
        let client = std::sync::Arc::clone(&client);
        // Task-locals do not cross `spawn`: the walk is set inside the task.
        let walk = gic_core::provider::Walk::new();
        tokio::spawn(gic_core::provider::as_walk(&walk, async move {
            for n in ["page 1", "page 2", "page 3"] {
                ask(&client, n).await;
            }
        }))
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    let prefetch = tokio::spawn(ask(&client, "prefetch"));
    pages.await.unwrap();
    prefetch.await.unwrap();
    let seen = seen.lock().unwrap().clone();
    let order: Vec<&str> = seen.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(order, ["page 1", "page 2", "page 3", "prefetch"]);
}

/// NEX-220 review: a walk's priority ends (after its first pages, or
/// when its section leaves the screen); then its pages take turns with
/// background requests that waited.
#[tokio::test]
async fn a_walk_that_ended_its_priority_takes_turns() {
    let (_server, client, seen) = arrivals(Duration::from_millis(200), Duration::ZERO).await;
    let walk = gic_core::provider::Walk::new();
    let pages = {
        let (client, walk2) = (std::sync::Arc::clone(&client), walk.clone());
        tokio::spawn(gic_core::provider::as_walk(&walk, async move {
            for n in ["page 1", "page 2", "page 3"] {
                ask(&client, n).await;
                if n == "page 2" {
                    walk2.end();
                }
            }
        }))
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    let prefetch = tokio::spawn(ask(&client, "prefetch"));
    pages.await.unwrap();
    prefetch.await.unwrap();
    let seen = seen.lock().unwrap().clone();
    let order: Vec<&str> = seen.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(order, ["page 1", "page 2", "prefetch", "page 3"]);
}

/// The gap holds between starts in each lane, also for requests that all
/// wait at once.
#[tokio::test]
async fn starts_keep_the_minimum_gap() {
    let gap = Duration::from_millis(100);
    let (_server, client, seen) = arrivals(Duration::ZERO, gap).await;
    let user = |n: &str| gic_core::provider::as_user(ask(&client, n));
    tokio::join!(
        ask(&client, "a"),
        user("b"),
        ask(&client, "c"),
        user("d"),
        ask(&client, "e")
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 5);
    let at = |n: &str| seen.iter().find(|(_, m)| m == n).unwrap().0;
    // The server sees arrivals, not starts: the way there varies by a
    // few ms (99 ms once on a CI runner). Without the gap they come
    // about 1 ms apart.
    let slack = Duration::from_millis(20);
    for (x, y) in [("a", "c"), ("c", "e"), ("b", "d")] {
        let between = at(y) - at(x);
        assert!(between >= gap - slack, "{between:?} between {x} and {y}");
    }
}

/// A request dropped while it waits (a newer one replaced it) leaves the
/// queue: the requests after it still go.
#[tokio::test]
async fn a_dropped_waiting_request_does_not_block_the_next() {
    let (_server, client, seen) = arrivals(Duration::from_millis(100), Duration::ZERO).await;
    let a = tokio::spawn(ask(&client, "a"));
    tokio::time::sleep(Duration::from_millis(20)).await;
    let dropped = tokio::time::timeout(Duration::from_millis(20), ask(&client, "b")).await;
    assert!(dropped.is_err(), "b waited behind a and was dropped");
    tokio::time::timeout(Duration::from_secs(5), ask(&client, "c"))
        .await
        .expect("c is not stuck behind b");
    a.await.unwrap();
    let order: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|(_, n)| n.clone())
        .collect();
    assert_eq!(order, ["a", "c"]);
}

#[tokio::test]
async fn graphql_rate_limits_use_the_reset_header() {
    let (server, gh) = setup().await;
    let reset = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 1_800;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).header("x-ratelimit-remaining", "0").header("x-ratelimit-reset", reset.to_string().as_str()).json_body(json!({ "errors": [ { "type": "RATE_LIMITED", "message": "API rate limit exceeded" } ] }));
        })
        .await;
    let gic_core::Error::RateLimited {
        retry_after_secs, ..
    } = gh.search_prs("q").await.unwrap_err()
    else {
        panic!("expected a rate limit");
    };
    assert!(
        (1_790..=1_800).contains(&retry_after_secs),
        "{retry_after_secs}"
    );
}

#[tokio::test]
async fn pages_that_shift_while_read_are_incomplete() {
    // The total changes between pages.
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({ "variables": { "after": null } }).to_string());
            then.status(200)
                .json_body(page(2, vec![pr_node(1, json!({}))], Some("c1")));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({ "variables": { "after": "c1" } }).to_string());
            then.status(200)
                .json_body(page(3, vec![pr_node(2, json!({}))], None));
        })
        .await;
    let r = gh.search_prs("q").await.unwrap();
    assert!(!r.complete && !r.read_all);

    // A PR repeats across pages: kept once, result incomplete.
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({ "variables": { "after": null } }).to_string());
            then.status(200)
                .json_body(page(2, vec![pr_node(1, json!({}))], Some("c1")));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({ "variables": { "after": "c1" } }).to_string());
            then.status(200)
                .json_body(page(2, vec![pr_node(1, json!({}))], None));
        })
        .await;
    let r = gh.search_prs("q").await.unwrap();
    assert_eq!(r.prs.len(), 1);
    assert!(!r.complete && !r.read_all);
}

#[tokio::test]
async fn a_page_of_long_bot_bodies_fits() {
    let (server, gh) = setup().await;
    let long = "x".repeat(60_000);
    let nodes: Vec<Value> = (1..=100)
        .map(|n| pr_node(n, json!({ "body": long })))
        .collect();
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(100, nodes, None));
        })
        .await;
    assert_eq!(gh.search_prs("q").await.unwrap().prs.len(), 100);
}

#[tokio::test]
async fn ci_of_a_commit_other_than_the_head_is_unknown() {
    let (server, gh) = setup().await;
    let nodes = vec![pr_node(
        1,
        json!({
            "headRefOid": OID,
            "commits": { "nodes": [ { "commit": { "oid": OID_2, "statusCheckRollup": { "state": "SUCCESS" } } } ] }
        }),
    )];
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(1, nodes, None));
        })
        .await;
    let d = gh.search_prs("q").await.unwrap().prs[0]
        .details
        .clone()
        .unwrap();
    assert_eq!(d.ci_state, None, "CI of another commit is not the head's");
    assert_eq!(d.head_sha.as_deref(), Some(OID));
}

#[tokio::test]
async fn a_missing_comment_count_fails_instead_of_reading_zero() {
    let (server, gh) = setup().await;
    let nodes = vec![pr_node(1, json!({ "comments": null }))];
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(1, nodes, None));
        })
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert!(err.to_string().contains("comment count"), "{err}");
}

/// NEX-35: GitHub answers a PR that is gone (or invisible to this token)
/// with a GraphQL `NOT_FOUND` error and `node: null`. That must be
/// `not_found`, so the session stops asking for it (ADR 0017). The body is
/// the exact shape GitHub sent on 2026-09-25.
#[tokio::test]
async fn a_pr_that_is_gone_is_not_found() {
    let (server, gh) = setup().await;
    let mock = server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(json!({
                "data": { "node": null },
                "errors": [{
                    "type": "NOT_FOUND",
                    "path": ["node"],
                    "locations": [{ "line": 1, "column": 19 }],
                    "message": "Could not resolve to a node with the global id of 'PR_x'."
                }]
            }));
        })
        .await;
    let err = gh.pr_detail("PR_x").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::NotFound, "{err}");
    mock.assert_async().await;
}

/// NEX-40: a 429 without rate-limit headers is still a rate limit, with
/// GitHub's minimum wait of a minute.
#[tokio::test]
async fn a_bare_429_is_a_rate_limit_of_a_minute() {
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(429).body("slow down");
        })
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert!(
        matches!(
            err,
            gic_core::Error::RateLimited {
                retry_after_secs: 60,
                ..
            }
        ),
        "{err}"
    );
}

/// NEX-42: a PR by owner, name and number: the variables GitHub gets, and
/// the same mapping as a fetch by node ID (fixture cut from a real answer).
#[tokio::test]
async fn a_pr_by_number_is_fetched_and_mapped() {
    let (server, gh) = setup().await;
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/pr_detail_cli_13788.json")).unwrap();
    let node = fixture["data"]["node"].clone();
    let mock = server
        .mock_async(|when, then| {
            when.method("POST").json_body_includes(
                json!({
                    "variables": { "owner": "cli", "name": "cli", "number": 13788 }
                })
                .to_string(),
            );
            then.status(200)
                .json_body(json!({ "data": { "repository": { "pullRequest": node } } }));
        })
        .await;
    let d = gh.pr_by_number("cli/cli", 13788).await.unwrap();
    assert_eq!(
        (d.pr.repo.full_name.as_str(), d.pr.number),
        ("cli/cli", 13788)
    );
    // NEX-170: a fork's branch (`fix-percent-encoded-url`) is not stored.
    assert_eq!(d.pr.details.and_then(|x| x.head_ref), None);
    mock.assert_async().await;
}

/// #411: a PR with more than 100 review threads. The detail holds the
/// first 100; the pages after it come by the PR's node ID and cursor.
mod thread_pages {
    use super::*;

    const CURSOR: &str = "Y3Vyc29yOnYyOpK0MjAyNi0xMS0wM1QxMzoxMDowM1rOsyKv3Q==";

    fn thread(n: usize) -> Value {
        thread_of(n, 1)
    }

    fn thread_of(n: usize, comments: usize) -> Value {
        let comment = |c: usize| {
            json!({
                "fullDatabaseId": (100 * n + c + 1).to_string(),
                "author": { "login": "octocat", "__typename": "User" },
                "body": format!("Comment {c} on thread {n}"), "createdAt": "2026-11-01T10:00:00Z",
                "publishedAt": "2026-11-01T10:00:00Z",
                "diffHunk": "@@ -1 +1 @@", "authorAssociation": "MEMBER", "state": "SUBMITTED",
                "isMinimized": false, "minimizedReason": null,
                "originalCommit": { "oid": "0123456789abcdef0123456789abcdef01234567" }
            })
        };
        json!({
            "id": format!("PRRT_t{n}"), "isResolved": false, "isOutdated": false,
            "path": "src/main.rs", "line": 1, "originalLine": 1, "startLine": null,
            "diffSide": "RIGHT", "viewerCanResolve": true, "viewerCanUnresolve": false,
            "comments": {
                "totalCount": comments,
                "nodes": (0..comments).map(comment).collect::<Vec<_>>()
            }
        })
    }

    fn threads(total: u64, ids: std::ops::Range<usize>, next: Option<&str>) -> Value {
        json!({
            "totalCount": total,
            "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
            "nodes": ids.map(thread).collect::<Vec<_>>()
        })
    }

    /// A real detail answer (cli/cli#13788) with the given threads: the
    /// PR's node ID, and the mock, to assert it was asked once.
    async fn detail(server: &MockServer, threads: Value) -> (String, Mock<'_>) {
        let mut fixture: Value =
            serde_json::from_str(include_str!("fixtures/pr_detail_cli_13788.json")).unwrap();
        fixture["data"]["node"]["reviewThreads"] = threads;
        let id = fixture["data"]["node"]["id"].as_str().unwrap().to_owned();
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "id": "PR_x" } }).to_string());
                then.status(200).json_body(fixture);
            })
            .await;
        (id, mock)
    }

    /// The request for the page of threads after `after`.
    fn page(when: When, id: &str, after: &str) -> When {
        when.method("POST")
            .body_includes("reviewThreads(first: 100, after: $after)")
            .json_body_includes(json!({ "variables": { "id": id, "after": after } }).to_string())
    }

    /// The second page is GitHub's answer for kubernetes/kubernetes#140665
    /// (115 threads; read 2026-11-07).
    #[tokio::test]
    async fn more_than_100_threads_are_read_page_by_page() {
        let (server, gh) = setup().await;
        let (id, detail) = detail(&server, threads(115, 0..100, Some(CURSOR))).await;
        let second: Value =
            serde_json::from_str(include_str!("fixtures/threads_page_k8s_140665.json")).unwrap();
        let last = second["data"]["node"]["reviewThreads"]["nodes"][14]["id"].clone();
        let page2 = server
            .mock_async(|when, then| {
                page(when, &id, CURSOR);
                then.status(200).json_body(second);
            })
            .await;
        let d = gh.pr_detail("PR_x").await.unwrap();
        assert_eq!((d.threads.len(), d.threads_total), (115, 115));
        assert_eq!(d.threads[0].node_id, "PRRT_t0");
        assert_eq!(Some(d.threads[114].node_id.as_str()), last.as_str());
        assert_eq!(d.thread_commits.len(), 115);
        detail.assert_async().await;
        page2.assert_async().await;
    }

    /// A page that fails fails the read: the cache keeps the threads of
    /// the read before, never a first page alone.
    #[tokio::test]
    async fn a_thread_page_that_fails_fails_the_read() {
        let (server, gh) = setup().await;
        let (id, detail) = detail(&server, threads(115, 0..100, Some(CURSOR))).await;
        let page2 = server
            .mock_async(|when, then| {
                page(when, &id, CURSOR);
                then.status(200)
                    .json_body(json!({ "data": { "node": null } }));
            })
            .await;
        let err = gh.pr_detail("PR_x").await.unwrap_err();
        assert!(err.to_string().contains("review threads page"), "{err}");
        detail.assert_async().await;
        page2.assert_async().await;
    }

    /// At most `THREAD_PAGES` pages after the first; a thread a page
    /// repeats counts once, and the read stays cut against GitHub's total.
    #[tokio::test]
    async fn thread_pages_stop_at_the_cap() {
        let (server, gh) = setup().await;
        let (id, detail) = detail(&server, threads(5000, 0..100, Some("c1"))).await;
        let pages = server
            .mock_async(|when, then| {
                page(when, &id, "c1");
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "PullRequest",
                    "reviewThreads": threads(5000, 50..150, Some("c1"))
                } } }));
            })
            .await;
        let d = gh.pr_detail("PR_x").await.unwrap();
        assert_eq!((d.threads.len(), d.threads_total), (150, 5000));
        detail.assert_async().await;
        pages
            .assert_calls_async(gic_github::detail::THREAD_PAGES)
            .await;
    }

    /// No page after threads that hold `MORE_THREADS_BELOW` comments: the
    /// PR view stays within the size its frame budget is measured at. The
    /// read stays cut against GitHub's total.
    #[tokio::test]
    async fn thread_pages_stop_once_the_comments_fill_the_budget() {
        let (server, gh) = setup().await;
        let per = gic_github::detail::MORE_THREADS_BELOW / 100;
        let mut first = threads(150, 0..0, Some(CURSOR));
        first["nodes"] = (0..100).map(|n| thread_of(n, per)).collect();
        let (id, detail) = detail(&server, first).await;
        let page2 = server
            .mock_async(|when, then| {
                page(when, &id, CURSOR);
                then.status(500);
            })
            .await;
        let d = gh.pr_detail("PR_x").await.unwrap();
        assert_eq!((d.threads.len(), d.threads_total), (100, 150));
        detail.assert_async().await;
        page2.assert_calls_async(0).await;
    }
}

/// A repo or PR that does not exist (answers as GitHub sends them).
#[tokio::test]
async fn a_missing_pr_by_number_is_not_found() {
    let (server, gh) = setup().await;
    let mock = server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(json!({
                "data": { "repository": null },
                "errors": [{
                    "type": "NOT_FOUND",
                    "path": ["repository"],
                    "locations": [{ "line": 2, "column": 3 }],
                    "message": "Could not resolve to a Repository with the name 'cli/nope'."
                }]
            }));
        })
        .await;
    let err = gh.pr_by_number("cli/nope", 1).await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::NotFound, "{err}");
    mock.assert_async().await;
}

/// #634: GitHub's `isRequired` needs one PR. A detail read asks it for
/// its PR on the first answer and on every checks page; a batch of PRs
/// does not ask (`$required` is false there).
mod required_checks {
    use super::*;

    #[tokio::test]
    async fn a_detail_read_asks_each_check_page_for_its_pr() {
        let (server, gh) = setup().await;
        let mut first: Value =
            serde_json::from_str(include_str!("fixtures/pr_detail_cli_13788.json")).unwrap();
        let id = first["data"]["node"]["id"].as_str().unwrap().to_owned();
        let commit = &mut first["data"]["node"]["commits"]["nodes"][0]["commit"];
        commit["id"] = json!("C_head");
        commit["ci"]["contexts"]["totalCount"] = json!(1000);
        commit["ci"]["contexts"]["pageInfo"] = json!({ "hasNextPage": true, "endCursor": "MA==" });
        let page: Value = serde_json::from_str(include_str!(
            "fixtures/checks_page_home_assistant_193367.json"
        ))
        .unwrap();
        let detail = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("$required: Boolean = true")
                    .json_body_includes(
                        json!({ "variables": { "id": "PR_x", "pr": "PR_x" } }).to_string(),
                    );
                then.status(200).json_body(first);
            })
            .await;
        let checks = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("contexts(first: 100, after: $after)")
                    .json_body_includes(
                        json!({ "variables": { "id": "C_head", "after": "MA==", "pr": id } })
                            .to_string(),
                    );
                then.status(200).json_body(page);
            })
            .await;
        let d = gh.pr_detail("PR_x").await.unwrap();
        detail.assert_async().await;
        checks.assert_async().await;
        let bot = d.checks.iter().find(|c| c.name == "ha-bot").unwrap();
        assert_eq!(bot.is_required, Some(true));
    }

    /// The batch has no single PR to ask for: its documents switch the
    /// field off, and every single-PR read switches it on.
    #[test]
    fn only_a_read_of_one_pr_asks() {
        use gic_github::detail;
        for q in [
            detail::QUERY,
            detail::QUERY_NO_STACK,
            detail::BY_NUMBER,
            detail::BY_NUMBER_NO_STACK,
        ] {
            assert!(q.contains("$required: Boolean = true"), "{q}");
            assert!(q.contains("isRequired(pullRequestId: $pr, pullRequestNumber: $number)"));
        }
        for q in [detail::BATCH, detail::BATCH_NO_STACK] {
            assert!(q.contains("$required: Boolean = false"), "{q}");
        }
    }
}

mod writes {
    use super::*;
    use gic_core::review::{PendingReview, Reviewer, Write, WriteContext, WriteKind, WriteTarget};
    use gic_proto::{Host, PrId, PrRef};

    fn write(kind: WriteKind, pending: Option<PendingReview>) -> Write {
        Write {
            target: WriteTarget {
                pr: PrId {
                    host: Host::github_com(),
                    repo_db_id: 1,
                    number: 1,
                },
                pr_ref: PrRef {
                    host: Host::github_com(),
                    full_name: "o/r".into(),
                    number: 1,
                },
                node_id: "PR_1".into(),
                thread: Some("PRRT_1".into()),
                place: None,
                seen_head: None,
            },
            kind,
            context: WriteContext {
                head_oid: OID.into(),
                viewer_is_author: false,
                is_draft: false,
                pending,
                reviewers: vec![],
                ..WriteContext::default()
            },
            body: Some("looks good".into()),
            spaces_replaced: 0,
            reviewer: Some(Reviewer {
                login: "lena".into(),
                id: "U_1".into(),
            }),
        }
    }

    /// The context as GitHub sends it (shape from the sandbox PR, 2026-09-25):
    /// the viewer's pending review, and reviewers without the viewer, the
    /// author and bots.
    #[tokio::test]
    async fn the_write_context_is_mapped() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({ "data": {
                    "viewer": { "login": "me" },
                    "node": {
                        "__typename": "PullRequest", "headRefOid": OID, "isDraft": false,
                        "viewerDidAuthor": false, "author": { "login": "octocat" },
                        "reviews": { "nodes": [ { "id": "PRR_9", "viewerDidAuthor": true, "comments": { "totalCount": 2 }, "commit": { "oid": OID_2 } } ] },
                        "latestReviews": { "nodes": [
                            { "author": { "__typename": "User", "login": "lena", "id": "U_1" } },
                            { "author": { "__typename": "User", "login": "me", "id": "U_me" } },
                            { "author": { "__typename": "User", "login": "octocat", "id": "U_oc" } },
                            { "author": { "__typename": "Bot", "login": "copilot" } }
                        ] },
                        "state": "OPEN", "baseRefName": "trunk",
                        "isMergeQueueEnabled": false, "isInMergeQueue": false,
                        "viewerCanEnableAutoMerge": false, "autoMergeRequest": null,
                        "repository": {
                            "autoMergeAllowed": false, "viewerDefaultMergeMethod": "MERGE",
                            "mergeCommitAllowed": true, "squashMergeAllowed": true, "rebaseMergeAllowed": true,
                            "assignableUsers": { "totalCount": 120, "nodes": [
                                { "login": "lena", "id": "U_1" },
                                { "login": "me", "id": "U_me" },
                                { "login": "octocat", "id": "U_oc" },
                                { "login": "mona", "id": "U_mo" }
                            ] }
                        }
                    }
                } }));
            })
            .await;
        let ctx = gh.write_context("PR_1", None).await.unwrap();
        assert_eq!(ctx.head_oid, OID);
        assert_eq!(ctx.merge.as_ref().unwrap().base, "trunk");
        assert_eq!(
            ctx.pending,
            Some(PendingReview {
                id: "PRR_9".into(),
                comments: 2,
                commit_oid: Some(OID_2.into()),
            })
        );
        assert_eq!(
            ctx.reviewers,
            [Reviewer {
                login: "lena".into(),
                id: "U_1".into()
            }]
        );
        // NEX-167: others the repo can assign, without the viewer, the
        // author and past reviewers; the host's count says it was cut.
        assert_eq!(
            ctx.candidates,
            [Reviewer {
                login: "mona".into(),
                id: "U_mo".into()
            }]
        );
        assert_eq!(ctx.candidates_more, 116);
    }

    /// An approval names the commit the user saw; with a pending review,
    /// that review is submitted instead of a second one.
    #[tokio::test]
    async fn an_approval_is_for_the_seen_commit_or_submits_the_pending_review() {
        let (server, gh) = setup().await;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(json!({ "variables": { "id": "PR_1", "event": "APPROVE", "commit": OID } }).to_string());
                then.status(200).json_body(json!({ "data": { "addPullRequestReview": { "pullRequestReview": { "id": "PRR_2" } } } }));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(json!({ "variables": { "id": "PRR_9", "event": "APPROVE" } }).to_string());
                then.status(200).json_body(json!({ "data": { "submitPullRequestReview": { "pullRequestReview": { "id": "PRR_9" } } } }));
            })
            .await;
        gh.write(&write(WriteKind::Approve, None)).await.unwrap();
        let pending = PendingReview {
            id: "PRR_9".into(),
            comments: 1,
            commit_oid: None,
        };
        gh.write(&write(WriteKind::Approve, Some(pending)))
            .await
            .unwrap();
        mock1.assert_async().await;
        mock2.assert_async().await;
    }

    /// A comment on the diff is one review with one thread, for the
    /// commit the user saw. With a pending review the thread joins it.
    /// The answers are GitHub's (sandbox PR, 2027-01-02): with a pending
    /// review, a line outside the diff answers `thread: null` and no
    /// error, which is no comment.
    #[tokio::test]
    async fn a_comment_on_the_diff_is_one_thread() {
        use gic_core::web::DiffLine;
        let on = |start, line, pending| {
            let mut w = write(WriteKind::LineComment, pending);
            w.target.thread = None;
            w.target.place = Some(gic_core::review::Place {
                path: "lc.txt".into(),
                start,
                line,
                code: vec![],
                lines: 1,
            });
            w
        };
        let pending = || {
            Some(PendingReview {
                id: "PRR_9".into(),
                comments: 1,
                commit_oid: None,
            })
        };
        let sent = |variables: serde_json::Value, answer: serde_json::Value, w: Write| async move {
            let (server, gh) = setup().await;
            let mock = server
                .mock_async(|when, then| {
                    when.method("POST")
                        .json_body_includes(json!({ "variables": variables }).to_string());
                    then.status(200).json_body(json!({ "data": answer }));
                })
                .await;
            let said = gh.write(&w).await;
            mock.assert_async().await;
            said
        };
        let review = json!({ "addPullRequestReview": { "pullRequestReview": { "id": "PRR_2" } } });
        let one = json!({ "id": "PR_1", "event": "COMMENT", "commit": OID, "threads": [
            { "path": "lc.txt", "line": 12, "side": "LEFT", "body": "looks good" }] });
        sent(one, review.clone(), on(None, DiffLine::Old(12), None))
            .await
            .unwrap();
        let range = json!({ "event": "COMMENT", "threads": [
            { "path": "lc.txt", "startLine": 10, "startSide": "LEFT", "line": 11, "side": "RIGHT" }] });
        let w = on(Some(DiffLine::Old(10)), DiffLine::New(11), None);
        sent(range, review, w).await.unwrap();

        let joins = json!({ "review": "PRR_9", "path": "lc.txt", "line": 11, "side": "RIGHT" });
        let thread = json!({ "addPullRequestReviewThread": { "thread": { "id": "PRRT_kwDOU-ySdc7LT_eh" } } });
        let w = on(None, DiffLine::New(11), pending());
        sent(joins, thread, w).await.unwrap();
        let none = json!({ "addPullRequestReviewThread": { "thread": null } });
        let w = on(None, DiffLine::New(30), pending());
        let err = sent(json!({ "line": 30 }), none, w).await.unwrap_err();
        assert!(err.to_string().contains("made no change"), "{err}");
    }

    /// A write is sent once: a 502 or a timeout is reported, never retried
    /// (the host may have applied it).
    #[tokio::test]
    async fn writes_are_never_retried() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(502);
            })
            .await;
        let err = gh
            .write(&write(WriteKind::Comment, None))
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host, "{err}");
        mock.assert_async().await;
    }

    /// The sandbox's answers (NEX-167, 2026-10-07): one per write.
    fn sandbox(name: &str) -> Value {
        let all: Value =
            serde_json::from_str(include_str!("fixtures/write_sandbox_answers.json")).unwrap();
        all[name].clone()
    }

    /// A ready PR whose repo merges as `queue` says, for `merge_how`.
    fn merge_write(
        queue: bool,
        verdict: gic_core::merge::Verdict,
        blockers: Vec<gic_core::merge::Blocker>,
    ) -> Write {
        use gic_core::review::{MergeContext, MergeLine, MergeMethod};
        let mut w = write(WriteKind::Merge, None);
        w.body = None;
        w.reviewer = None;
        w.target.thread = None;
        w.context.state = Some(gic_proto::PrState::Open);
        w.context.merge = Some(MergeContext {
            base: "trunk".into(),
            queue,
            auto_merge_allowed: true,
            can_auto_merge: true,
            default_method: Some(MergeMethod::Squash),
            allowed: vec![MergeMethod::Squash],
            ..MergeContext::default()
        });
        w.context.line = Some(MergeLine {
            head: Some(OID.into()),
            verdict,
            blockers,
            sees_all: true,
            in_stack: Some(false),
        });
        w
    }

    /// NEX-167: the context as GitHub sent it for a sandbox PR on a repo
    /// that allows squash only: the state, how it merges, and whom the
    /// repo can assign (the viewer is the only one, so nobody is left).
    #[tokio::test]
    async fn the_merge_context_is_mapped() {
        use gic_core::review::{MergeContext, MergeMethod};
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "id": "PR_2", "login": "lena" } }).to_string(),
                );
                then.status(200).json_body(sandbox("context_squash_only"));
            })
            .await;
        let ctx = gh.write_context("PR_2", Some("lena")).await.unwrap();
        assert_eq!(ctx.state, Some(gic_proto::PrState::Open));
        assert_eq!(
            ctx.merge,
            Some(MergeContext {
                base: "main".into(),
                queue: false,
                in_queue: false,
                auto_merge_on: false,
                auto_merge_allowed: false,
                can_auto_merge: false,
                default_method: Some(MergeMethod::Squash),
                allowed: vec![MergeMethod::Squash],
                no_stacks: false,
            })
        );
        assert!(ctx.candidates.is_empty(), "{:?}", ctx.candidates);
        assert_eq!(ctx.candidates_more, 0);
        assert_eq!(ctx.line, None, "core sets the merge line");
        mock.assert_async().await;
    }

    /// NEX-167: a merge names the head the user saw (`expectedHeadOid`)
    /// and the method; the queue and auto-merge get their own mutation.
    #[tokio::test]
    async fn a_merge_is_bound_to_the_head_and_takes_the_repos_way() {
        use gic_core::merge::{Blocker, Verdict};
        let (server, gh) = setup().await;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("mergePullRequest(")
                    .json_body_includes(
                        json!({ "variables": { "id": "PR_1", "head": OID, "method": "SQUASH" } })
                            .to_string(),
                    );
                then.status(200).json_body(sandbox("merge_ok"));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("enqueuePullRequest(").json_body_includes(json!({ "variables": { "id": "PR_1", "head": OID } }).to_string());
                then.status(200).json_body(json!({ "data": { "enqueuePullRequest": { "mergeQueueEntry": { "id": "MQE_1" } } } }));
            })
            .await;
        let mock3 = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("enablePullRequestAutoMerge(").json_body_includes(json!({ "variables": { "id": "PR_1", "head": OID, "method": "SQUASH" } }).to_string());
                then.status(200).json_body(json!({ "data": { "enablePullRequestAutoMerge": { "pullRequest": { "id": "PR_1" } } } }));
            })
            .await;
        gh.write(&merge_write(false, Verdict::Ready, vec![]))
            .await
            .unwrap();
        gh.write(&merge_write(true, Verdict::Ready, vec![]))
            .await
            .unwrap();
        let running = vec![Blocker::RequiredChecksPending(vec!["build".into()])];
        gh.write(&merge_write(false, Verdict::Blocked, running))
            .await
            .unwrap();
        mock1.assert_async().await;
        mock2.assert_async().await;
        mock3.assert_async().await;
    }

    /// NEX-167: GitHub's refusals of a merge, close and reopen, cut from
    /// the sandbox: the host's words reach the user. A refused merge is
    /// never sent. Each is `UNPROCESSABLE`: `host_refused`, whose advice
    /// is not "again later" (NEX-196).
    #[tokio::test]
    async fn merge_close_and_reopen_refusals_carry_the_hosts_words() {
        use gic_core::merge::{Blocker, Verdict};
        for (kind, answer, words) in [
            (
                WriteKind::Merge,
                "merge_stale_head",
                "Head branch was modified",
            ),
            (WriteKind::Merge, "merge_again", "not mergeable"),
            (
                WriteKind::Merge,
                "merge_stacked",
                "part of a stack and must be merged using the asynchronous merge REST API",
            ),
            (WriteKind::Merge, "merge_method_off", "not allowed"),
            (
                WriteKind::Merge,
                "auto_not_allowed",
                "Auto merge is not allowed",
            ),
            (
                WriteKind::Merge,
                "enqueue_no_queue",
                "Merge queues are not enabled",
            ),
            (WriteKind::Reopen, "reopen_merged", "Could not open"),
        ] {
            let (server, gh) = setup().await;
            let mock = server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(200).json_body(sandbox(answer));
                })
                .await;
            let w = match (kind, answer) {
                (WriteKind::Merge, "auto_not_allowed") => merge_write(
                    false,
                    Verdict::Blocked,
                    vec![Blocker::RequiredChecksPending(vec!["build".into()])],
                ),
                (WriteKind::Merge, "enqueue_no_queue") => merge_write(true, Verdict::Ready, vec![]),
                (WriteKind::Merge, _) => merge_write(false, Verdict::Ready, vec![]),
                _ => write(kind, None),
            };
            let err = gh.write(&w).await.unwrap_err();
            assert_eq!(err.code(), ErrorCode::HostRefused, "{answer}: {err}");
            assert!(err.to_string().contains(words), "{answer}: {err}");
            let hint = err.remediation().unwrap();
            assert!(
                hint.contains("refused this write as it is"),
                "{answer}: {hint}"
            );
            assert!(!hint.contains("later"), "{answer}: {hint}");
            assert!(!err.may_have_applied(), "{answer}");
            let logged = err.log_text();
            assert!(logged.ends_with(" refused the write"), "{answer}: {logged}");
            assert!(!logged.contains(words), "{answer}: {logged}");
            mock.assert_async().await;
        }
        // Close and reopen answer the PR, also when nothing changed.
        let (server, gh) = setup().await;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("closePullRequest(")
                    .json_body_includes(json!({ "variables": { "id": "PR_1" } }).to_string());
                then.status(200).json_body(sandbox("close_ok"));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("reopenPullRequest(");
                then.status(200).json_body(sandbox("reopen_ok"));
            })
            .await;
        gh.write(&write(WriteKind::Close, None)).await.unwrap();
        gh.write(&write(WriteKind::Reopen, None)).await.unwrap();
        // A blocked PR's merge goes nowhere.
        let (server, gh) = setup().await;
        let mock3 = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(500);
            })
            .await;
        let blocked = merge_write(false, Verdict::Blocked, vec![Blocker::ChangesRequested]);
        assert!(gh.write(&blocked).await.is_err());
        mock1.assert_async().await;
        mock2.assert_async().await;
        mock3.assert_calls_async(0).await;
    }

    /// NEX-167: a review request names the picked person's node ID.
    #[tokio::test]
    async fn a_review_request_names_the_picked_person() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("requestReviews(")
                    .json_body_includes(
                        json!({ "variables": { "id": "PR_1", "users": ["U_1"] } }).to_string(),
                    );
                then.status(200).json_body(sandbox("request_author"));
            })
            .await;
        gh.write(&write(WriteKind::RequestReview, None))
            .await
            .unwrap();
        mock.assert_async().await;
    }

    /// GitHub's refusals, as it sends them: the message reaches the user.
    /// `UNPROCESSABLE` and HTTP 422 are `host_refused` (NEX-196); another
    /// error type stays `host`.
    #[tokio::test]
    async fn refusals_carry_the_hosts_words() {
        for (status, body, code) in [
            (
                200,
                json!({ "data": { "addPullRequestReview": null }, "errors": [{
                    "type": "UNPROCESSABLE", "path": ["addPullRequestReview"],
                    "message": "Review Can not approve your own pull request" }] }),
                ErrorCode::HostRefused,
            ),
            (
                200,
                json!({ "data": { "addPullRequestReview": null }, "errors": [{
                    "type": "INTERNAL", "path": ["addPullRequestReview"],
                    "message": "Review Something went wrong while executing your query" }] }),
                ErrorCode::Host,
            ),
            (
                200,
                json!({ "data": { "convertPullRequestToDraft": null } }),
                ErrorCode::Host,
            ),
            (
                403,
                json!({ "message": "Resource not accessible by integration" }),
                ErrorCode::Host,
            ),
            (
                422,
                json!({ "message": "Validation Failed" }),
                ErrorCode::HostRefused,
            ),
        ] {
            let (server, gh) = setup().await;
            let mock = server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(status).json_body(body.clone());
                })
                .await;
            let kind = if body["data"].get("convertPullRequestToDraft").is_some() {
                WriteKind::Draft
            } else {
                WriteKind::Approve
            };
            let err = gh.write(&write(kind, None)).await.unwrap_err();
            assert_eq!(err.code(), code, "{status}: {err}");
            if status == 200 && code == ErrorCode::HostRefused {
                assert!(err.to_string().contains("approve your own"), "{err}");
            }
            mock.assert_async().await;
        }
    }
}

mod since_review {
    use super::*;
    use gic_core::review::{FileChangeKind, ReviewedAt};

    fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn reviewed() -> ReviewedAt {
        ReviewedAt {
            commit_oid: oid('1'),
            // 2026-09-25T17:36:04Z
            submitted_at_ms: 1_790_357_764_000,
        }
    }

    fn start(commits: &[(char, &str)], reviewed_tree: Option<char>, pushes: &[&str]) -> Value {
        json!({ "data": { "node": {
            "__typename": "PullRequest",
            "headRefOid": oid(commits.last().unwrap().0),
            "repository": {
                "id": "R_1",
                "reviewed": reviewed_tree.map(|t| json!({ "tree": { "oid": oid(t) } }))
            },
            "commits": { "nodes": commits.iter().map(|(c, msg)| json!({ "commit": {
                "oid": oid(*c), "messageHeadline": msg, "tree": { "oid": oid('b') }
            } })).collect::<Vec<_>>() },
            "files": { "totalCount": 1, "nodes": [ { "path": "src/lib.rs", "changeType": "MODIFIED" } ] },
            "timelineItems": { "nodes": pushes.iter().map(|at| json!({ "createdAt": at })).collect::<Vec<_>>() }
        } } })
    }

    /// A linear history: the commits after the reviewed one, and the files
    /// from a tree walk that reads only the changed directory.
    #[tokio::test]
    async fn new_commits_and_the_changed_files() {
        let (server, gh) = setup().await;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "reviewed": oid('1') } }).to_string(),
                );
                then.status(200).json_body(start(
                    &[
                        ('0', "base"),
                        ('1', "reviewed"),
                        ('2', "fix race"),
                        ('3', "add test"),
                    ],
                    Some('a'),
                    &[],
                ));
            })
            .await;
        // Root trees a (reviewed) and b (head): src differs, README same.
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "a0": oid('a'), "b0": oid('b') } }).to_string(),
                );
                then.status(200).json_body(json!({ "data": { "node": {
                    "a0": { "entries": [
                        { "name": "README.md", "type": "blob", "oid": oid('e') },
                        { "name": "src", "type": "tree", "oid": oid('c') } ] },
                    "b0": { "entries": [
                        { "name": "README.md", "type": "blob", "oid": oid('e') },
                        { "name": "src", "type": "tree", "oid": oid('d') } ] }
                } } }));
            })
            .await;
        let mock3 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "a0": oid('c'), "b0": oid('d') } }).to_string(),
                );
                then.status(200).json_body(json!({ "data": { "node": {
                    "a0": { "entries": [ { "name": "lib.rs", "type": "blob", "oid": oid('f') } ] },
                    "b0": { "entries": [
                        { "name": "lib.rs", "type": "blob", "oid": oid('7') },
                        { "name": "lock.rs", "type": "blob", "oid": oid('8') } ] }
                } } }));
            })
            .await;
        let s = gh.since_review("PR_1", &reviewed()).await.unwrap();
        let commits: Vec<&str> = s
            .new_commits
            .as_ref()
            .unwrap()
            .iter()
            .map(|c| c.headline.as_str())
            .collect();
        assert_eq!(commits, ["fix race", "add test"]);
        // lock.rs is not in the PR's own diff: it came from the base.
        let files: Vec<(&str, FileChangeKind, Option<bool>)> = s
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.kind, f.in_pr))
            .collect();
        assert_eq!(
            files,
            [
                ("src/lib.rs", FileChangeKind::Modified, Some(true)),
                ("src/lock.rs", FileChangeKind::Added, Some(false))
            ]
        );
        assert!(s.files_complete && s.reviewed_found);
        assert_eq!(s.force_pushes, 0);
        mock1.assert_async().await;
        mock2.assert_async().await;
        mock3.assert_async().await;
    }

    /// After a force push the reviewed commit is not in the PR: no commit
    /// list, the pushes after the review are counted, and a reviewed commit
    /// the host no longer has means the files cannot be compared.
    #[tokio::test]
    async fn a_force_push_and_a_lost_reviewed_commit() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(start(
                    &[('0', "base"), ('9', "rewritten")],
                    None,
                    &["2026-09-25T17:00:00Z", "2026-09-25T18:23:37Z"],
                ));
            })
            .await;
        let s = gh.since_review("PR_1", &reviewed()).await.unwrap();
        assert_eq!(s.new_commits, None);
        assert_eq!(s.force_pushes, 1, "only the push after the review");
        assert!(!s.reviewed_found);
        assert!(s.files.is_empty() && !s.files_complete);
        mock.assert_async().await;
    }
}

/// NEX-38: `viewerLatestReview: null` means "never reviewed"; a missing
/// field means "not asked", which stays unknown; a review needs its commit.
#[tokio::test]
async fn the_viewers_review_is_null_missing_or_complete() {
    let (server, gh) = setup().await;
    let reviewed = json!({ "submittedAt": "2026-09-25T17:36:04Z", "commit": { "oid": "e1e28e4fbeb92c8201c578cc3cb00877c4d0fad7" } });
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(
                3,
                vec![
                    pr_node(1, json!({})),
                    pr_node(2, json!({ "viewerLatestReview": null })),
                    pr_node(3, json!({ "viewerLatestReview": reviewed })),
                ],
                None,
            ));
        })
        .await;
    let prs = gh.search_prs("q").await.unwrap().prs;
    let mine: Vec<_> = prs
        .iter()
        .map(|p| p.details.as_ref().unwrap().my_review.clone())
        .collect();
    assert_eq!(mine[0], None, "missing: unknown");
    assert_eq!(mine[1], Some(None), "null: never reviewed");
    let r = mine[2].clone().flatten().expect("a review");
    assert_eq!(r.commit_oid, "e1e28e4fbeb92c8201c578cc3cb00877c4d0fad7");
    assert_eq!(r.submitted_at_ms, 1_790_357_764_000);

    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(
            1,
            vec![pr_node(1, json!({ "viewerLatestReview": { "submittedAt": "2026-09-25T17:36:04Z", "commit": null } }))],
            None,
        ));
        })
        .await;
    assert!(
        gh.search_prs("q").await.is_err(),
        "a review without its commit"
    );
}

/// NEX-39: a PR's place in its native stack, in the list's shape
/// (cli/cli#14453, 2026-10-01). Both `null`: not in a stack. Missing:
/// not asked, unknown. An answer whose parts disagree stays unknown and
/// does not fail the page: stacks are a public preview.
#[tokio::test]
async fn a_stack_place_is_read_null_missing_or_unknown() {
    use gic_core::stack::Place;
    let (server, gh) = setup().await;
    let stack = json!({ "number": 14457, "size": 7, "baseRefName": "trunk" });
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(
                5,
                vec![
                    pr_node(
                        1,
                        json!({ "stack": stack, "stackEntry": { "position": 4 } }),
                    ),
                    pr_node(2, json!({ "stack": null, "stackEntry": null })),
                    pr_node(3, json!({})),
                    pr_node(4, json!({ "stack": stack, "stackEntry": null })),
                    pr_node(
                        5,
                        json!({ "stack": stack, "stackEntry": { "position": 8 } }),
                    ),
                ],
                None,
            ));
        })
        .await;
    let prs = gh.search_prs("q").await.unwrap().prs;
    let got: Vec<_> = prs
        .iter()
        .map(|p| p.details.as_ref().unwrap().stack.clone())
        .collect();
    let place = Place {
        number: 14457,
        size: 7,
        position: 4,
        base_ref: "trunk".into(),
    };
    assert_eq!(got, [Some(Some(place)), Some(None), None, None, None]);
}

/// NEX-119: `isReadByViewer` as GitHub sends it (a nullable Boolean,
/// checked on cli/cli 2026-10-02). `null`: GitHub did not say. Missing:
/// not asked, so the stored value stays.
#[tokio::test]
async fn read_by_viewer_is_read_null_or_missing() {
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST").body_includes("isReadByViewer");
            then.status(200).json_body(page(
                4,
                vec![
                    pr_node(1, json!({ "isReadByViewer": false })),
                    pr_node(2, json!({ "isReadByViewer": true })),
                    pr_node(3, json!({ "isReadByViewer": null })),
                    pr_node(4, json!({})),
                ],
                None,
            ));
        })
        .await;
    let prs = gh.search_prs("q").await.unwrap().prs;
    let got: Vec<_> = prs
        .iter()
        .map(|p| p.details.as_ref().unwrap().read_by_viewer)
        .collect();
    assert_eq!(got, [Some(Some(false)), Some(Some(true)), Some(None), None]);
}

/// #928: `autoMergeRequest` in the list's fields, so auto-merge ages with
/// the list. `null`: off. On: since `enabledAt`, or with no time when
/// GitHub gave none. Missing: not asked, so the stored value stays.
#[tokio::test]
async fn auto_merge_is_read_with_the_list() {
    use gic_core::merge::AutoMerge;
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST").body_includes("autoMergeRequest");
            then.status(200).json_body(page(
                4,
                vec![
                    pr_node(1, json!({ "autoMergeRequest": null })),
                    pr_node(
                        2,
                        json!({ "autoMergeRequest": { "enabledAt": "2026-09-24T10:11:12Z" } }),
                    ),
                    pr_node(3, json!({ "autoMergeRequest": { "enabledAt": null } })),
                    pr_node(4, json!({})),
                ],
                None,
            ));
        })
        .await;
    let prs = gh.search_prs("q").await.unwrap().prs;
    let got: Vec<_> = prs
        .iter()
        .map(|p| p.details.as_ref().unwrap().auto_merge)
        .collect();
    assert_eq!(
        got,
        [
            Some(AutoMerge::Off),
            Some(AutoMerge::On {
                enabled_at_ms: Some(1_790_244_672_000)
            }),
            Some(AutoMerge::On {
                enabled_at_ms: None
            }),
            None
        ]
    );
}

/// NEX-160: size and `mergeable` from a real answer of the list's fields
/// (2026-10-04): cli/cli#14592 MERGEABLE, cli/cli#13894 CONFLICTING and
/// NixOS/nixpkgs#413644 UNKNOWN (GitHub had not computed it yet). The
/// search and the read by ID map them the same way.
#[tokio::test]
async fn size_and_mergeable_come_from_the_list_fields() {
    use gic_core::cache::Size;
    use gic_proto::Mergeable;
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/list_mergeable_states.json")).unwrap();
    let nodes = fixture["data"]["nodes"].as_array().unwrap().clone();
    let ids: Vec<String> = nodes
        .iter()
        .map(|n| n["id"].as_str().unwrap().to_owned())
        .collect();
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({ "variables": { "ids": ids } }).to_string());
            then.status(200).json_body(fixture.clone());
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({ "variables": { "q": "q" } }).to_string());
            then.status(200).json_body(page(3, nodes, None));
        })
        .await;
    let size = |additions, deletions, changed_files| Size {
        additions,
        deletions,
        changed_files,
    };
    let want = vec![
        (
            14592,
            Some(Some(size(4, 2, 1))),
            Some(Some(Mergeable::Mergeable)),
        ),
        (
            13894,
            Some(Some(size(503, 105, 7))),
            Some(Some(Mergeable::Conflicting)),
        ),
        (
            413644,
            Some(Some(size(56, 0, 1))),
            Some(Some(Mergeable::Unknown)),
        ),
    ];
    let got = |prs: Vec<gic_core::cache::PrRecord>| {
        prs.into_iter()
            .map(|p| {
                let d = p.details.unwrap();
                (p.number, d.size, d.mergeable)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(got(gh.prs_by_id(&ids).await.unwrap()), want);
    assert_eq!(got(gh.search_prs("q").await.unwrap().prs), want);
    // NEX-170: the head branch of a PR from the repo itself, as GitHub
    // named it (2026-10-10); a fork's branch is not this repo's.
    let heads: Vec<Option<String>> = gh
        .search_prs("q")
        .await
        .unwrap()
        .prs
        .into_iter()
        .map(|p| p.details.unwrap().head_ref)
        .collect();
    assert_eq!(
        heads,
        [
            None,
            Some("tommaso-moro-skill-install-nested-discovery".to_owned()),
            None,
        ]
    );
}

/// NEX-160: not asked is unknown (`None`), never "no conflicts" or 0; an
/// answer gic cannot read is unknown too.
#[tokio::test]
async fn size_and_mergeable_not_asked_or_new_stay_unknown() {
    use gic_proto::Mergeable;
    let (server, gh) = setup().await;
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(
                3,
                vec![
                    pr_node(1, json!({})),
                    pr_node(
                        2,
                        json!({ "mergeable": "private-host-marker", "additions": 1,
                            "deletions": null, "changedFiles": 1 }),
                    ),
                    pr_node(3, json!({ "mergeable": "CONFLICTING" })),
                ],
                None,
            ));
        })
        .await;
    let prs = gh.search_prs("q").await.unwrap().prs;
    let got: Vec<_> = prs
        .iter()
        .map(|p| {
            let d = p.details.as_ref().unwrap();
            (d.size, d.mergeable)
        })
        .collect();
    assert_eq!(
        got,
        [
            (None, None),
            (Some(None), Some(None)),
            (None, Some(Some(Mergeable::Conflicting))),
        ]
    );
}

mod files {
    use super::*;
    use gic_core::diff::FileStatus;

    const PULL: &str = "/repos/torbenlabs97/ngt-sandbox/pulls/2";
    /// The head and base of cli/cli#14727 (NEX-217, 2026-10-23).
    const HEAD_ANSWER: &str = include_str!("fixtures/diff_head_cli_14727.json");
    const HEAD: &str = "1156f977ff6d12d592bc152987b9d9b378f6718d";

    /// The real head answer, with the sandbox PR's 5 files and `head`.
    fn pull(head: &str) -> Value {
        let text = HEAD_ANSWER
            .replace(HEAD, head)
            .replace("\"changedFiles\": 2", "\"changedFiles\": 5");
        serde_json::from_str(&text).unwrap()
    }

    /// The head query: the PR's head and base, before and after the pages.
    fn head_query(when: When) -> When {
        when.method("POST")
            .path("/graphql")
            .body_includes("baseRefOid")
            .json_body_includes(
                json!({ "variables": { "owner": "torbenlabs97", "name": "ngt-sandbox", "number": 2 } })
                    .to_string(),
            )
    }

    /// The sandbox PR's answer (2026-09-25) split over two pages: every
    /// shape a diff can take (rename, removal, binary, too large, new).
    async fn mount_files(server: &MockServer) {
        let all: Value =
            serde_json::from_str(include_str!("fixtures/pr_files_sandbox_2.json")).unwrap();
        let all = all.as_array().unwrap();
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(format!("{PULL}/files"))
                    .query_param("page", "1");
                then.status(200)
                    .header("link", format!("<{PULL}/files?page=2>; rel=\"next\""))
                    .json_body(Value::Array(all[..3].to_vec()));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(format!("{PULL}/files"))
                    .query_param("page", "2");
                then.status(200).json_body(Value::Array(all[3..].to_vec()));
            })
            .await;
    }

    #[tokio::test]
    async fn every_page_and_every_file_shape() {
        let (server, gh) = setup().await;
        let head = server
            .mock_async(|when, then| {
                when.and(head_query);
                then.status(200).json_body(pull(HEAD));
            })
            .await;
        // NEX-217: no REST read of the PR itself.
        let mock = server
            .mock_async(|when, then| {
                when.method("GET").path(PULL);
                then.status(500);
            })
            .await;
        mount_files(&server).await;
        let d = gh.pr_diff("torbenlabs97/ngt-sandbox", 2, 7).await.unwrap();
        assert_eq!(d.head_oid, HEAD);
        assert_eq!(d.base_oid, "fa92838bef95fe4a29c1587693885d5e9bdb6cf1");
        assert_eq!(d.base_ref.as_deref(), Some("trunk"));
        assert_eq!((d.files.len(), d.files_total), (5, 5));
        assert_eq!(d.fetched_at_ms, 7);
        assert!(d.complete());
        let shapes: Vec<(&str, FileStatus, Option<String>)> = d
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.status.clone(), f.no_patch_reason()))
            .collect();
        assert_eq!(
            shapes,
            [
                ("DOCS.md", FileStatus::Renamed, None),
                (
                    "big.txt",
                    FileStatus::Modified,
                    Some("too large to show here (80000 changed lines)".into())
                ),
                ("icon.bin", FileStatus::Added, Some("binary file".into())),
                ("logo.bin", FileStatus::Removed, Some("binary file".into())),
                ("main.rs", FileStatus::Added, None),
            ]
        );
        assert_eq!(d.files[0].previous_path.as_deref(), Some("README.md"));
        // NEX-72: each file names its blob at the head; a removed file has
        // none there (its `sha` is the old blob).
        let oids: Vec<Option<&str>> = d.files.iter().map(|f| f.blob_oid.as_deref()).collect();
        assert_eq!(
            oids,
            [
                Some("4573f148bf2180971a7c24ec129e2838e12daa0c"),
                Some("824074bcd6fa65bed3b32c9d35418c12a0f42767"),
                Some("e303e4e4a1e74b7ccbccda82bfe3936d88704760"),
                None,
                Some("4fdc7972303377ff9a10ece892550f37056b9439"),
            ]
        );
        assert!(d.blob_oids_known);
        for f in &d.files {
            if let Some(p) = &f.patch {
                gic_core::diff::parse_patch(p).unwrap();
            }
        }
        mock.assert_calls_async(0).await;
        head.assert_calls_async(2).await;
    }

    /// A push or a retarget while the pages are read: the snapshot would
    /// mix two versions of the PR.
    #[tokio::test]
    async fn a_head_or_base_that_moves_during_the_fetch_fails_it() {
        let moved_base = HEAD_ANSWER.replace("fa92838b", "0000000b");
        let retargeted = HEAD_ANSWER.replace("\"trunk\"", "\"release\"");
        let moved_head = pull(&"b".repeat(40));
        for after in [
            moved_head,
            serde_json::from_str(&moved_base).unwrap(),
            serde_json::from_str(&retargeted).unwrap(),
        ] {
            let (server, gh) = setup().await;
            let first = server
                .mock_async(|when, then| {
                    when.and(head_query);
                    then.status(200).json_body(pull(HEAD)).up_to_n_times(1);
                })
                .await;
            let second = server
                .mock_async(|when, then| {
                    when.and(head_query);
                    then.status(200).json_body(after);
                })
                .await;
            mount_files(&server).await;
            let err = gh
                .pr_diff("torbenlabs97/ngt-sandbox", 2, 7)
                .await
                .unwrap_err();
            assert!(err.to_string().contains("changed while"), "{err}");
            first.assert_async().await;
            second.assert_async().await;
        }
    }

    /// GitHub's real answer for a missing PR (cli/cli#999999,
    /// 2026-10-23): `pullRequest: null` and a `NOT_FOUND` error.
    #[tokio::test]
    async fn a_missing_pr_is_not_found() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({
                    "data": { "repository": { "pullRequest": null } },
                    "errors": [{
                        "type": "NOT_FOUND",
                        "path": ["repository", "pullRequest"],
                        "locations": [{ "line": 3, "column": 5 }],
                        "message": "Could not resolve to a PullRequest with the number of 999999."
                    }]
                }));
            })
            .await;
        let err = gh.pr_diff("o/r", 9, 7).await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::NotFound, "{err}");
        mock.assert_async().await;
    }
}

mod blobs {
    //! NEX-72: blob text for syntax colour, in GitHub's real shapes
    //! (cli/cli, 2026-09-27): text, binary, `{}` for an object that is not
    //! a blob, `null` for a missing one, and a truncated text.

    use super::*;
    use gic_core::diff::Blob;

    fn oid(n: u32) -> String {
        format!("{n:040x}")
    }

    #[tokio::test]
    async fn every_blob_shape_maps_and_oids_go_as_variables() {
        let (server, gh) = setup().await;
        let answer: Value = serde_json::from_str(include_str!("fixtures/blobs_cli.json")).unwrap();
        let text = answer["data"]["repository"]["b0"]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        let query = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let sent = std::sync::Arc::clone(&query);
        let mock =
            server
                .mock_async(|when, then| {
                    when.method("POST").json_body_includes(json!({
                        "variables": { "owner": "cli", "name": "cli", "o0": oid(0), "o4": oid(4) }
                    }).to_string());
                    then.respond_with(move |req| {
                        let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                        *sent.lock().unwrap() = body["query"].as_str().unwrap().to_owned();
                        HttpMockResponse::builder()
                            .status(200)
                            .body(answer.to_string())
                            .build()
                    });
                })
                .await;
        let oids: Vec<String> = (0..5).map(oid).collect();
        let got = gh.blobs("cli/cli", &oids).await.unwrap();
        assert_eq!(
            got,
            [
                (oid(0), Some(Blob::Text(text))),
                (oid(1), Some(Blob::Binary)),
                (oid(2), None),
                (oid(3), None),
                (oid(4), Some(Blob::TooLarge)),
            ]
        );
        let query = query.lock().unwrap().clone();
        assert!(!query.contains(&oid(0)), "an oid in the query text");
        mock.assert_async().await;
    }

    /// Ten blobs per query; nothing that is not an object ID is sent.
    #[tokio::test]
    async fn blobs_are_read_in_batches_and_only_by_object_id() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .json_body(json!({ "data": { "repository": {} } }));
            })
            .await;
        let oids: Vec<String> = (0..12).map(oid).collect();
        let got = gh.blobs("cli/cli", &oids).await.unwrap();
        assert_eq!(got.len(), 12);
        assert!(got.iter().all(|(_, b)| b.is_none()));
        for bad in ["main", "HEAD:src/lib.rs", "../x"] {
            assert!(gh.blobs("cli/cli", &[bad.to_owned()]).await.is_err());
        }
        assert!(gh.blobs("cli/../x", &oids).await.is_err());
        mock.assert_calls_async(2).await;
    }

    /// A refused read, a repo that is gone, and a rate limit are errors;
    /// nothing is made up.
    #[tokio::test]
    async fn a_refused_missing_or_limited_read_is_an_error() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({
                    "data": { "repository": null },
                    "errors": [{ "type": "NOT_FOUND", "path": ["repository"],
                                 "message": "Could not resolve to a Repository with the name 'o/r'." }]
                })).up_to_n_times(1);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(403)
                    .json_body(json!({ "message": "Resource not accessible by integration" }))
                    .up_to_n_times(1);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(429)
                    .json_body(json!({ "message": "slow down" }));
            })
            .await;
        let mut got = Vec::new();
        for _ in 0..3 {
            got.push(gh.blobs("o/r", &[oid(1)]).await.unwrap_err().code());
        }
        assert_eq!(
            got,
            [ErrorCode::NotFound, ErrorCode::Host, ErrorCode::RateLimited]
        );
    }
}

mod activity {
    use super::*;
    use gic_core::events::ActivityPage;

    const PATH: &str = "/repositories/212613049/activity";

    /// A real answer (cli/cli, 2026-09-26): mapped verbatim; the Link
    /// header gives the next cursor; the ETag comes back.
    #[tokio::test]
    async fn a_page_is_mapped_with_its_cursor_and_etag() {
        let (server, gh) = setup().await;
        let body: Value =
            serde_json::from_str(include_str!("fixtures/activity_cli_3.json")).unwrap();
        let first = body[0].clone();
        let mock = server
            .mock_async(|when, then| {
                when.method("GET").path(PATH);
                then.status(200).header("etag", "W/\"abc\"").header("link",
                        "<https://api.github.com/repositories/212613049/activity?per_page=100&after=Y3Vyc29yOnYy%3D%3D>; rel=\"next\"").json_body(body);
            })
            .await;
        let ActivityPage::Page { events, next, etag } =
            gh.repo_activity(212_613_049, None, None).await.unwrap()
        else {
            panic!("expected a page");
        };
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].key, format!("activity:{}", first["id"]));
        assert_eq!(events[0].kind, first["activity_type"].as_str().unwrap());
        assert_eq!(events[0].occurred_at, first["timestamp"].as_str().unwrap());
        assert_eq!(next.as_deref(), Some("Y3Vyc29yOnYy=="));
        assert_eq!(etag.as_deref(), Some("W/\"abc\""));
        mock.assert_async().await;
    }

    /// NEX-376: the actor's REST `type` is its kind. A real answer
    /// (cli/cli, 2026-11-12): Dependabot, GitHub Actions and Copilot are
    /// `Bot`, a person `User`. GraphQL's `__typename` said the same for
    /// each account. A type gic does not know, or none, is not known.
    #[tokio::test]
    async fn an_actors_type_is_its_kind() {
        use gic_proto::AuthorKind::{Bot, Unknown, User};
        let (server, gh) = setup().await;
        let mut body: Value =
            serde_json::from_str(include_str!("fixtures/activity_cli_bots.json")).unwrap();
        let mut other = body[0].clone();
        other["id"] = Value::from(1);
        other["actor"]["type"] = Value::from("Organization");
        let mut none = body[0].clone();
        none["id"] = Value::from(2);
        none["actor"].as_object_mut().unwrap().remove("type");
        body.as_array_mut().unwrap().extend([other, none]);
        server
            .mock_async(|when, then| {
                when.method("GET").path(PATH);
                then.status(200).json_body(body);
            })
            .await;
        let ActivityPage::Page { events, .. } =
            gh.repo_activity(212_613_049, None, None).await.unwrap()
        else {
            panic!("expected a page");
        };
        let kinds: Vec<_> = events
            .iter()
            .map(|e| (e.actor_login.as_deref().unwrap(), e.actor_kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("BagToad", User),
                ("dependabot[bot]", Bot),
                ("github-actions[bot]", Bot),
                ("Copilot", Bot),
                ("BagToad", Unknown),
                ("BagToad", Unknown),
            ]
        );
    }

    /// NEX-162: an older page is read with a cursor as GitHub gave it in
    /// the Link header, sent back verbatim, and gives the next one. Real
    /// answers and headers (cli/cli, 2026-10-05).
    #[tokio::test]
    async fn an_older_page_is_read_with_a_stored_cursor() {
        const CURSOR: &str = "Y3Vyc29yOnYyOpK7MjAyNi0xMC0wMlQxNjoxNjowMi4wMDAwMDBazwAAAAqKUGv8";
        const NEXT: &str = "Y3Vyc29yOnYyOpK7MjAyNi0xMC0wMlQxNTowNToyMy4wMDAwMDBazwAAAAqJ87pT";
        let (server, gh) = setup().await;
        let body: Value =
            serde_json::from_str(include_str!("fixtures/activity_cli_3_older.json")).unwrap();
        let mock = server
            .mock_async(|when, then| {
                when.method("GET").path(PATH).query_param("after", CURSOR);
                then.status(200).header("link",
                        format!(
                            "<https://api.github.com/repositories/212613049/activity?per_page=3&after={NEXT}>; rel=\"next\", \
                             <https://api.github.com/repositories/212613049/activity?per_page=3&before=Y3Vyc29yOnYyOpK7MjAyNi0xMC0wMlQxNjowNToxMC4wMDAwMDBazwAAAAqKQpuK>; rel=\"prev\""
                        )).json_body(body);
            })
            .await;
        let ActivityPage::Page { events, next, .. } = gh
            .repo_activity(212_613_049, Some(CURSOR.into()), None)
            .await
            .unwrap()
        else {
            panic!("expected a page");
        };
        let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["branch_deletion", "pr_merge", "branch_creation"]);
        assert!(
            events
                .windows(2)
                .all(|w| w[0].occurred_at_ms >= w[1].occurred_at_ms)
        );
        assert_eq!(
            next.as_deref(),
            Some(NEXT),
            "the next page, not the previous"
        );
        mock.assert_async().await;
    }

    /// The stored ETag goes out; a 304 is "not modified", not an error.
    #[tokio::test]
    async fn an_unchanged_feed_is_a_304() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(PATH)
                    .header("if-none-match", "W/\"abc\"");
                then.status(304);
            })
            .await;
        let got = gh
            .repo_activity(212_613_049, None, Some("W/\"abc\"".into()))
            .await
            .unwrap();
        assert_eq!(got, ActivityPage::NotModified);
        mock.assert_async().await;
    }

    /// A cursor goes out escaped; a page with a bad time fails whole.
    #[tokio::test]
    async fn cursors_are_escaped_and_bad_times_fail() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("GET").path(PATH).query_param("after", "a+b/c=");
                then.status(200).json_body(json!([{
                    "id": 1, "before": null, "after": null, "ref": "refs/heads/main",
                    "timestamp": "yesterday", "activity_type": "push", "actor": null
                }]));
            })
            .await;
        let err = gh
            .repo_activity(212_613_049, Some("a+b/c=".into()), None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("invalid time"), "{err}");
        mock.assert_async().await;
    }
}

/// NEX-50: the default branch's history, merged PRs, commit PRs and
/// Actions runs. Shapes cut from real cli/cli answers (2026-09-26).
mod landed {
    use super::*;
    use gic_core::landed::{MainCommit, PrLink, RunsPage, Tag, TagSource};

    const TIP: &str = "9b031151a825bda919203c5202876a725d637368";
    const PARENT: &str = "babd691446b9c935574771ef31e85e88f1362e4a";
    const GRAND: &str = "b6770c8bc54c72e74e785c307850446b8e10be9d";

    #[tokio::test]
    async fn a_history_page_is_mapped_with_its_cursor() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository",
                    "nameWithOwner": "cli/cli", "isPrivate": true,
                    "defaultBranchRef": { "name": "trunk", "target": { "oid": TIP, "history": {
                        "pageInfo": { "hasNextPage": true, "endCursor": format!("{TIP} 1") },
                        "nodes": [
                            { "oid": TIP, "messageHeadline": "Merge pull request #14516 from cli/bagtoad/allow-ghu-tokens-for-attach",
                              "messageBody": "Allow ghu tokens for attach",
                              "parents": { "nodes": [ { "oid": PARENT, "messageBody": "" } ] }, "author": { "user": { "login": "BagToad" } } },
                            { "oid": PARENT, "messageHeadline": "Merge pull request #14517 from cli/bagtoad/readme-seo",
                              "messageBody": "",
                              "parents": { "nodes": [ { "oid": GRAND, "messageBody": "" } ] }, "author": { "user": null } }
                        ] } } }
                } } }));
            })
            .await;
        let h = gh.main_history("R_1", None).await.unwrap();
        assert_eq!((h.branch.as_str(), h.tip.as_str()), ("trunk", TIP));
        // The repo's name now: gic asked by its ID.
        let now = h.repo.unwrap();
        assert_eq!((now.full_name.as_str(), now.is_private), ("cli/cli", true));
        assert_eq!(h.next.as_deref(), Some(format!("{TIP} 1").as_str()));
        assert_eq!(
            h.commits[1],
            MainCommit {
                oid: PARENT.into(),
                parent: Some(GRAND.into()),
                headline: "Merge pull request #14517 from cli/bagtoad/readme-seo".into(),
                author_login: None,
                reverts: gic_core::landed::RevertRead::None,
                committed_at_ms: None,
            }
        );
        mock.assert_async().await;
    }

    /// NEX-69: the revert of cli/cli#14437 by #14462 (2026-09-15, real
    /// answer). #14462 was merged with a merge commit: its message says
    /// nothing, its merged branch tip says "This reverts commit 38316c1…".
    #[tokio::test]
    async fn a_revert_is_read_from_the_commit_or_its_merged_tip() {
        let (server, gh) = setup().await;
        let answer: Value =
            serde_json::from_str(include_str!("fixtures/history_cli_revert.json")).unwrap();
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        let h = gh.main_history("R_1", None).await.unwrap();
        let reverts: Vec<(&str, Option<&str>)> = h
            .commits
            .iter()
            .map(|c| (&c.oid[..7], c.reverts.oid()))
            .collect();
        let reverted = Some("38316c1c4f275030e3df6666382922e75410d68b");
        assert_eq!(
            reverts,
            [
                ("0cf1092", reverted),
                ("189706b", reverted),
                ("9eb4db2", None)
            ]
        );
        assert_eq!(h.commits[2].reverts, gic_core::landed::RevertRead::None);
        // The merge's first parent stays its first parent.
        assert_eq!(
            h.commits[0].parent.as_deref(),
            Some("9eb4db2ba89017ea9dbcaed4f712dc4881f7f37b")
        );
    }

    /// #726: a revert that gic cannot read for sure is not known, never
    /// "reverts nothing" or only its first commit. Real commits, read
    /// with `object(expression:)` on 2026-11-26, each alone on a page:
    /// cli/cli 5a46c1c names an abbreviated ID, microsoft/vscode 503e5dc
    /// only "Reverts microsoft/vscode#332904." (the revert button's PR
    /// body), which this host does not answer for. vscode 9269826 is a squash of three reverts with whole IDs:
    /// it reverts each (#831).
    #[tokio::test]
    async fn a_revert_gic_cannot_read_is_not_known() {
        use gic_core::landed::RevertRead;
        // #831: the squash names three whole IDs, and reverts each.
        let squash = RevertRead::Commits(vec![
            "5928613aa161553aa4a1beb17a3850da89d17169".into(),
            "89bc3825bd604f9afb1215bd1ae66990b0463bca".into(),
            "c9dda3b36af0c2ccd7e7692500910421dc683c67".into(),
        ]);
        for (fixture, oid, want) in [
            (
                include_str!("fixtures/history_revert_short_id.json"),
                "5a46c1cab601a3394caa8de85adb14f909b811e9",
                RevertRead::NotKnown,
            ),
            (
                include_str!("fixtures/history_revert_pr_body.json"),
                "503e5dc624989121ba1328cc055ae6d360ef7bc8",
                RevertRead::NotRead,
            ),
            (
                include_str!("fixtures/history_revert_squash.json"),
                "926982696e5076805ed790713fe2417a6eb2c7c2",
                squash,
            ),
        ] {
            let (server, gh) = setup().await;
            let answer: Value = serde_json::from_str(fixture).unwrap();
            server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(200).json_body(answer);
                })
                .await;
            let h = gh.main_history("R_1", None).await.unwrap();
            let read: Vec<(&str, &RevertRead)> = h
                .commits
                .iter()
                .map(|c| (c.oid.as_str(), &c.reverts))
                .collect();
            assert_eq!(read, [(oid, &want)]);
        }
    }

    /// GitHub, for a page of history and the two questions its reverts
    /// ask: the text of each revert's own PR, and the PRs named.
    async fn answers(history: &str, own: Option<&str>, prs: Option<&str>) -> (MockServer, GitHub) {
        let (server, gh) = setup().await;
        let of = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        for (part, answer) in [
            ("history(first: 100", Some(history)),
            ("GitObjectID!) { node(id: $id) { ... on Repository", own),
            ("mergedAt baseRefName", prs),
        ] {
            let answer = answer.map(of);
            server
                .mock_async(|when, then| {
                    when.method("POST").body_includes(part);
                    match answer {
                        Some(answer) => then.status(200).json_body(answer),
                        None => then.status(200).json_body(json!({
                            "errors": [{ "message": "Something went wrong" }] })),
                    };
                })
                .await;
        }
        (server, gh)
    }

    async fn reverts_of(gh: &GitHub) -> Vec<(String, gic_core::landed::RevertRead)> {
        let h = gh.main_history("R_1", None).await.unwrap();
        (h.commits.into_iter())
            .map(|c| (c.oid[..7].to_owned(), c.reverts))
            .collect()
    }

    fn commit(oid: &str) -> gic_core::landed::RevertRead {
        gic_core::landed::RevertRead::Commit(oid.into())
    }

    /// A squash of GitHub's revert button that keeps the PR's text names
    /// only a PR ("Reverts sveltejs/svelte#19974"): GitHub says which
    /// commit that is. Real answers, sveltejs/svelte 2026-12-29. Before,
    /// each was not known, and so was every change below it up to the next
    /// release: 49 of 160. What was settled is not asked again.
    #[tokio::test]
    async fn a_revert_that_names_a_pr_reverts_its_commit() {
        let (server, gh) = answers(
            include_str!("fixtures/reverts_by_pr_history.json"),
            None,
            Some(include_str!("fixtures/reverts_by_pr_prs.json")),
        )
        .await;
        let want = [
            (
                "09036dc".to_owned(),
                commit("67ae73371dc578dbafc61ae7b1bacb79829bc4d6"),
            ),
            (
                "3e173bd".to_owned(),
                commit("5ae39a115ce180510df17634fde17629ab562b10"),
            ),
            (
                "f2a1883".to_owned(),
                commit("3179dd430b93a3a985fa264f366867665c686550"),
            ),
        ];
        assert_eq!(reverts_of(&gh).await, want);
        server.reset_async().await;
        let answer: Value =
            serde_json::from_str(include_str!("fixtures/reverts_by_pr_history.json")).unwrap();
        let only = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        assert_eq!(reverts_of(&gh).await, want);
        only.assert_calls_async(1).await;
    }

    /// A squash can keep the title alone: `Revert "X" (#199335)`. The
    /// revert's own PR says which PR it reverts (home-assistant/core,
    /// 2026-12-30), or the title has its number (#43363, in
    /// microsoft/playwright), and the titles agree. A title that leads to
    /// no commit is not known. Before, each read "reverts nothing", and
    /// the reverted change as released.
    #[tokio::test]
    async fn a_revert_with_only_a_title_is_looked_up() {
        use gic_core::landed::RevertRead;
        let (_server, gh) = answers(
            include_str!("fixtures/reverts_by_title_history.json"),
            Some(include_str!("fixtures/reverts_by_title_own.json")),
            Some(include_str!("fixtures/reverts_by_title_prs.json")),
        )
        .await;
        assert_eq!(
            reverts_of(&gh).await,
            [
                (
                    "15d0c2c".to_owned(),
                    commit("2e5207af66698fef6e741b95895eff2f04323808")
                ),
                (
                    "0afdbe2".to_owned(),
                    commit("9508b3f9975afda0b6b6932c98d4c77bfbc6bee9")
                ),
            ]
        );

        let (_server, gh) = answers(
            include_str!("fixtures/reverts_by_number_history.json"),
            Some(include_str!("fixtures/reverts_by_number_own.json")),
            Some(include_str!("fixtures/reverts_by_number_prs.json")),
        )
        .await;
        assert_eq!(
            reverts_of(&gh).await,
            [
                (
                    "0462c49".to_owned(),
                    commit("84c4929193d424ed903e89a23e94af89890142ab")
                ),
                (
                    "09bb9d0".to_owned(),
                    commit("2a5c094cc0b9a6d33f742c0c5d0c8eac24db88cf")
                ),
            ]
        );

        // The titles do not agree: the number is of something else.
        let other = include_str!("fixtures/reverts_by_number_prs.json")
            .replace("support maximized viewport (#43363)", "x (#43363)");
        let (_server, gh) = answers(
            include_str!("fixtures/reverts_by_number_history.json"),
            Some(include_str!("fixtures/reverts_by_number_own.json")),
            Some(&other),
        )
        .await;
        assert_eq!(reverts_of(&gh).await[0].1, RevertRead::NotKnown);
    }

    /// A PR that is not one commit of the branch for sure: rebased as
    /// two (jj-vcs/jj#11042, a real answer: the commit below is of the
    /// same PR), merged into another branch, not merged, merged after the
    /// revert, or GitHub names another PR for its commit.
    #[tokio::test]
    async fn a_pr_that_is_no_single_commit_is_not_known() {
        use gic_core::landed::RevertRead;
        let history = |body: &str| {
            json!({ "data": { "node": { "__typename": "Repository", "defaultBranchRef": {
                "name": "main", "target": { "oid": TIP, "history": {
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": [{ "oid": TIP, "messageHeadline": "x", "messageBody": body,
                        "committedDate": "2027-01-02T00:00:00Z",
                        "parents": { "nodes": [] }, "author": null }] } } } } } })
            .to_string()
        };
        let rebased = include_str!("fixtures/reverts_rebased_pr.json");
        let one = rebased.replace("\"totalCount\": 2", "\"totalCount\": 1");
        let oid = "88872fbbf8ab1c4e5f3b708a4684edd82326741c";
        for (body, answer, want) in [
            ("Reverts #11042", one.clone(), commit(oid)),
            ("Reverts JJ-vcs/jj#11042.", one.clone(), commit(oid)),
            (
                "This reverts commit 88872fbbf8ab1c4e5f3b708a4684edd82326741c.\n\nReverts #11042",
                one.clone(),
                commit(oid),
            ),
            ("Reverts #11042", rebased.to_owned(), RevertRead::NotKnown),
            ("Reverts other/jj#11042", one.clone(), RevertRead::NotKnown),
            (
                "Reverts #11042 partially",
                one.clone(),
                RevertRead::NotKnown,
            ),
            (
                "Reverts #11042",
                one.replace("\"baseRefName\": \"main\"", "\"baseRefName\": \"v1\""),
                RevertRead::NotKnown,
            ),
            (
                "Reverts #11042",
                one.replace("\"merged\": true", "\"merged\": false"),
                RevertRead::NotKnown,
            ),
            (
                "Reverts #11042",
                one.replace("2027-01-01T02:33:17Z", "2027-01-02T00:00:01Z"),
                RevertRead::NotKnown,
            ),
            (
                "Reverts #11042",
                one.replace("\"number\": 11042", "\"number\": 7"),
                RevertRead::NotKnown,
            ),
        ] {
            let (_server, gh) = answers(&history(body), None, Some(&answer)).await;
            assert_eq!(reverts_of(&gh).await[0].1, want, "{body} {answer}");
        }
    }

    /// GitHub fails the whole query when one number is no PR: the others
    /// in it are still read, and the wrong one is not known.
    #[tokio::test]
    async fn one_wrong_number_does_not_hide_the_other_reverts() {
        use gic_core::landed::RevertRead;
        let (server, gh) = setup().await;
        let node = |oid: &str, body: &str| {
            json!({ "oid": oid, "messageHeadline": "x", "messageBody": body,
                "committedDate": "2027-01-02T00:00:00Z",
                "parents": { "nodes": [] }, "author": null })
        };
        let other = "b".repeat(40);
        let history = json!({ "data": { "node": { "__typename": "Repository",
            "defaultBranchRef": { "name": "main", "target": { "oid": TIP, "history": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": [node(TIP, "Reverts #7"), node(&other, "Reverts #11042")]
            } } } } } });
        let found: Value = serde_json::from_str(
            &include_str!("fixtures/reverts_rebased_pr.json")
                .replace("\"totalCount\": 2", "\"totalCount\": 1"),
        )
        .unwrap();
        let missing = json!({ "data": { "node": null }, "errors": [{ "type": "NOT_FOUND",
            "path": ["node", "n0"],
            "message": "Could not resolve to a PullRequest with the number of 7." }] });
        for (n0, answer) in [(7, missing), (11042, found)] {
            server
                .mock_async(|when, then| {
                    when.method("POST")
                        .json_body_includes(json!({ "variables": { "n0": n0 } }).to_string());
                    then.status(200).json_body(answer);
                })
                .await;
        }
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("history(first: 100");
                then.status(200).json_body(history);
            })
            .await;
        let read: Vec<RevertRead> = (reverts_of(&gh).await.into_iter()).map(|r| r.1).collect();
        let oid = "88872fbbf8ab1c4e5f3b708a4684edd82326741c";
        assert_eq!(read, [RevertRead::NotKnown, commit(oid)]);
    }

    /// GitHub does not answer: the landings are read all the same, and the
    /// reverts stay not read, so a later sync asks again.
    #[tokio::test]
    async fn a_revert_github_does_not_answer_for_is_asked_again() {
        use gic_core::landed::RevertRead;
        for (history, own) in [
            (include_str!("fixtures/reverts_by_pr_history.json"), None),
            (include_str!("fixtures/reverts_by_title_history.json"), None),
            (
                include_str!("fixtures/reverts_by_title_history.json"),
                Some(include_str!("fixtures/reverts_by_title_own.json")),
            ),
        ] {
            let (_server, gh) = answers(history, own, None).await;
            for _ in 0..2 {
                let read = reverts_of(&gh).await;
                assert!(
                    read.iter().all(|(_, r)| *r == RevertRead::NotRead),
                    "{read:?}"
                );
            }
        }
    }

    /// NEX-175: the history from a stored commit down, with each commit's
    /// time (cli/cli, 2026-10-10, cut to 3). A commit the repo does not
    /// have is `None`, as GitHub answers it: `object: null`.
    #[tokio::test]
    async fn history_from_a_commit_is_read_with_commit_times() {
        let (server, gh) = setup().await;
        let from = "1863cb7c0f1d27e9479a95edb30ba97fcc6c01b1";
        let answer: Value =
            serde_json::from_str(include_str!("fixtures/history_from_cli.json")).unwrap();
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "oid": from, "after": null } }).to_string(),
                );
                then.status(200).json_body(answer);
            })
            .await;
        let page = gh.history_from("R_1", from, None).await.unwrap().unwrap();
        let commits: Vec<(&str, Option<&str>, Option<i64>)> = page
            .commits
            .iter()
            .map(|c| {
                (
                    &c.oid[..7],
                    c.parent.as_deref().map(|p| &p[..7]),
                    c.committed_at_ms,
                )
            })
            .collect();
        // 2026-09-29T17:42:56Z and 16:33:57Z.
        assert_eq!(
            commits,
            [
                ("1863cb7", Some("0706fa4"), Some(1_790_703_776_000)),
                ("b628904", Some("3bc352e"), Some(1_790_699_637_000)),
                ("3bc352e", Some("0706fa4"), Some(1_790_699_637_000)),
            ]
        );
        assert_eq!(page.next.as_deref(), Some(format!("{from} 2").as_str()));

        let missing = "0".repeat(40);
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "oid": missing } }).to_string());
                then.status(200).json_body(json!({ "data": { "node": {
                "__typename": "Repository", "object": null } } }));
            })
            .await;
        assert_eq!(gh.history_from("R_1", &missing, None).await.unwrap(), None);
        // Not an object ID: never sent.
        assert!(gh.history_from("R_1", "trunk", None).await.is_err());
        mock1.assert_async().await;
        mock2.assert_async().await;
    }

    /// #908: a quiet repo's default branch and its tip's commit time, and
    /// no history (cli/cli, 2026-12-06). An empty repo has no default
    /// branch: `None`. A tip with no commit time is an error, never a
    /// guessed time.
    #[tokio::test]
    async fn a_default_branch_tip_is_read_with_its_commit_time() {
        let (server, gh) = setup().await;
        let answer: Value =
            serde_json::from_str(include_str!("fixtures/default_branch_tip_cli.json")).unwrap();
        let query = gic_github::landed::DEFAULT_TIP;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "query": query, "variables": { "id": "R_1" } }).to_string(),
                );
                then.status(200).json_body(answer);
            })
            .await;
        // 2026-12-04T18:58:56Z.
        assert_eq!(
            gh.default_tip("R_1").await.unwrap(),
            Some(gic_core::landed::DefaultTip {
                repo: Some(gic_core::landed::RepoNow {
                    full_name: "cli/cli".into(),
                    is_private: false,
                }),
                branch: "trunk".into(),
                committed_at_ms: 1_796_410_736_000,
            })
        );
        assert!(!query.contains("history"), "one small read");

        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "id": "R_2" } }).to_string());
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository", "defaultBranchRef": null } } }));
            })
            .await;
        assert_eq!(gh.default_tip("R_2").await.unwrap(), None, "an empty repo");

        let mock3 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "id": "R_3" } }).to_string());
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository", "defaultBranchRef": { "name": "main",
                    "target": { "__typename": "Commit", "oid": "a".repeat(40),
                                "committedDate": null } } } } }));
            })
            .await;
        assert!(gh.default_tip("R_3").await.is_err(), "no time");
        mock1.assert_async().await;
        mock2.assert_async().await;
        mock3.assert_async().await;
    }

    /// Founder report 2026-11-06: a release off the first-parent chain is
    /// placed by the IDs of its newest ancestors. The query asks for IDs
    /// only. A missing commit is `None`; a history that does not begin
    /// with the commit asked for, or an ID that is not one, is refused.
    #[tokio::test]
    async fn ancestors_are_read_as_ids_only() {
        let (server, gh) = setup().await;
        let (t, a, b) = ("1".repeat(40), "2".repeat(40), "3".repeat(40));
        let history = |oids: &[&str]| {
            json!({ "data": { "node": { "__typename": "Repository", "object": {
                "__typename": "Commit",
                "history": { "nodes": oids.iter().map(|o| json!({ "oid": o })).collect::<Vec<_>>() }
            } } } })
        };
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(json!({ "query": gic_github::landed::ANCESTORS, "variables": { "id": "R_1", "oid": t } }).to_string());
                then.status(200).json_body(history(&[&t, &a, &b]));
            })
            .await;
        assert_eq!(
            gh.ancestors("R_1", &t).await.unwrap(),
            Some(vec![t.clone(), a.clone(), b.clone()])
        );
        assert!(!gic_github::landed::ANCESTORS.contains("message"));

        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "oid": a } }).to_string());
                then.status(200).json_body(history(&[&b, &a]));
            })
            .await;
        assert!(gh.ancestors("R_1", &a).await.is_err(), "begins elsewhere");
        let mock3 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "oid": b } }).to_string());
                then.status(200).json_body(history(&[&b, "main"]));
            })
            .await;
        assert!(gh.ancestors("R_1", &b).await.is_err(), "not an ID");

        let missing = "0".repeat(40);
        let mock4 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "oid": missing } }).to_string());
                then.status(200).json_body(json!({ "data": { "node": {
                "__typename": "Repository", "object": null } } }));
            })
            .await;
        assert_eq!(gh.ancestors("R_1", &missing).await.unwrap(), None);
        // Not an object ID: never sent.
        assert!(gh.ancestors("R_1", "v1.0").await.is_err());
        mock1.assert_async().await;
        mock2.assert_async().await;
        mock3.assert_async().await;
        mock4.assert_async().await;
    }

    /// NEX-175: PRs merged in a time window come from one search (cli/cli,
    /// 2026-10-10). The window goes out as UTC times; a PR into another
    /// branch is left out. A name the query cannot hold as it is is not
    /// searched: the caller asks per commit.
    #[tokio::test]
    async fn merged_prs_in_a_window_come_from_a_search() {
        let (server, gh) = setup().await;
        let mut answer: Value =
            serde_json::from_str(include_str!("fixtures/merged_search_cli.json")).unwrap();
        // #676: the search asks for the reviews and the author's tie
        // too (the fixture is older).
        answer["data"]["search"]["nodes"][0]["authorAssociation"] = "MEMBER".into();
        answer["data"]["search"]["nodes"][0]["reviews"] = json!({ "totalCount": 1, "nodes": [
            { "author": { "__typename": "Bot", "login": "copilot-pull-request-reviewer" } } ] });
        let q = "repo:cli/cli is:pr is:merged base:trunk \
                 merged:2026-09-29T12:00:00Z..2026-09-30T18:00:00Z";
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "q": q, "after": null } }).to_string(),
                );
                then.status(200).json_body(answer);
            })
            .await;
        // 2026-09-29T12:00:00Z to 2026-09-30T18:00:00Z, and a fraction.
        let got = gh
            .merged_prs_between("cli/cli", "trunk", 1_790_683_200_000, 1_790_791_200_999)
            .await
            .unwrap();
        let prs: Vec<(u64, &str)> = got
            .prs
            .iter()
            .map(|p| (p.number, &p.merge_oid[..7]))
            .collect();
        assert_eq!(
            prs,
            [(14553, "1863cb7"), (14540, "0f6de7b"), (14519, "0706fa4")]
        );
        assert!(got.complete);
        assert_eq!(got.prs[0].facts.author_login.as_deref(), Some("BagToad"));
        assert_eq!(got.prs[0].facts.person_reviewed, Some(false));
        let ties: Vec<_> = (got.prs.iter())
            .map(|p| p.facts.author_association.as_deref())
            .collect();
        assert_eq!(ties, [Some("MEMBER"), None, None]);
        assert_eq!(
            got.prs[1].facts.person_reviewed, None,
            "no reviews in the answer"
        );

        for (repo, branch) in [
            ("cli/cli", "main base:x"),
            ("cli/cli is:open", "trunk"),
            ("cli", "trunk"),
        ] {
            let got = gh
                .merged_prs_between(repo, branch, 1_790_683_200_000, 1_790_791_200_000)
                .await
                .unwrap();
            assert!(got.prs.is_empty() && !got.complete, "{repo} {branch}");
        }
        mock.assert_async().await;
    }

    /// Pages go on until a PR was updated before the time asked for; that
    /// PR and older ones are left out, and the list is complete.
    #[tokio::test]
    async fn merged_prs_stop_at_the_time_asked_for() {
        let (server, gh) = setup().await;
        let page = |nodes: Value, next: bool| {
            json!({ "data": { "node": { "__typename": "Repository", "pullRequests": {
                "pageInfo": { "hasNextPage": next, "endCursor": if next { json!("C1") } else { Value::Null } },
                "nodes": nodes } } } })
        };
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(json!({ "variables": { "after": null, "branch": "trunk" } }).to_string());
                then.status(200).json_body(page(
                json!([
                    { "number": 14337, "updatedAt": "2026-09-25T08:18:47Z", "mergeCommit": { "oid": "45437bc7eeeb3359bbfddd1742f79de7652fd3e2" }, "title": "Add a flag", "author": { "login": "lena" } },
                    { "number": 14400, "updatedAt": "2026-09-25T08:00:00Z", "mergeCommit": null, "title": "t", "author": null }
                ]),
                true,
            ));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(json!({ "variables": { "after": "C1" } }).to_string());
                then.status(200).json_body(page(
                json!([
                    { "number": 14516, "updatedAt": "2026-09-25T07:51:37Z", "mergeCommit": { "oid": TIP }, "title": "Fix the pager", "author": null },
                    { "number": 14000, "updatedAt": "2026-09-24T07:00:00Z", "mergeCommit": { "oid": GRAND }, "title": "t", "author": null }
                ]),
                true,
            ));
            })
            .await;
        // 2026-09-25T07:00:00Z
        let got = gh
            .merged_prs("R_1", "trunk", 1_790_319_600_000)
            .await
            .unwrap();
        let numbers: Vec<u64> = got.prs.iter().map(|p| p.number).collect();
        assert_eq!(numbers, [14337, 14516]);
        assert!(got.complete);
        // NEX-162: each PR's title and author, as the host said them.
        assert_eq!(got.prs[0].facts.title, "Add a flag");
        assert_eq!(got.prs[0].facts.author_login.as_deref(), Some("lena"));
        assert_eq!(got.prs[1].facts.author_login, None, "no account given");
        mock1.assert_async().await;
        mock2.assert_async().await;
    }

    /// NEX-162: a real merged-PR page (cli/cli, 2026-10-06) gives each
    /// PR's title and author with its merge commit, at no extra point.
    #[tokio::test]
    async fn merged_prs_carry_their_title_and_author() {
        let (server, gh) = setup().await;
        let answer: Value =
            serde_json::from_str(include_str!("fixtures/merged_cli_trunk.json")).unwrap();
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        // 2026-09-29T17:30:00Z: the fifth PR is older, so one page.
        let got = gh
            .merged_prs("R_1", "trunk", 1_790_703_000_000)
            .await
            .unwrap();
        assert_eq!(got.prs.len(), 4);
        assert_eq!(got.prs[0].number, 14592);
        assert_eq!(
            got.prs[0].facts.title,
            "docs: recommend nix-shell and declarative config for Nix/NixOS"
        );
        assert_eq!(
            got.prs[0].facts.author_login.as_deref(),
            Some("reginaldalfret")
        );
        mock.assert_async().await;
    }

    /// #676, a real answer (kyverno/kyverno, 2026-11-26): a person
    /// reviewed a merged PR when one review is a person's who is not its
    /// author. Bots and the author's own replies are no person's review.
    /// More reviews than the page holds, with no person in it, is not
    /// known, never "no".
    #[tokio::test]
    async fn merged_prs_say_whether_a_person_reviewed_them() {
        let (server, gh) = setup().await;
        let answer: Value =
            serde_json::from_str(include_str!("fixtures/merged_reviews_kyverno.json")).unwrap();
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        // 2026-11-15T00:00:00Z: the last PR is older, so one page.
        let got = gh
            .merged_prs("R_1", "main", 1_794_700_800_000)
            .await
            .unwrap();
        let reviewed: Vec<(u64, Option<bool>)> = got
            .prs
            .iter()
            .map(|p| (p.number, p.facts.person_reviewed))
            .collect();
        assert_eq!(
            reviewed,
            [
                // A bot's PR, one bot review.
                (18896, Some(false)),
                // Six bot reviews, then people: the author too.
                (18820, Some(true)),
                // Three bot reviews.
                (18886, Some(false)),
                // 43 reviews, 10 read: a person among them.
                (18697, Some(true)),
                // A bot and the author's reply.
                (18856, Some(false)),
                // 14 reviews, 10 read: bots and the author only.
                (18694, None),
            ]
        );
        mock.assert_async().await;
    }

    /// NEX-162: a run's start and last change come with the runs list
    /// (cli/cli, 2026-10-04): what landed rows time CI with.
    #[tokio::test]
    async fn runs_carry_their_start_and_end() {
        let (server, gh) = setup().await;
        let body: Value =
            serde_json::from_str(include_str!("fixtures/runs_cli_trunk.json")).unwrap();
        let mock = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repositories/212613049/actions/runs");
                then.status(200).json_body(body);
            })
            .await;
        let page = gh
            .workflow_runs(212_613_049, "push", "trunk", "2026-09-04", 1, None)
            .await
            .unwrap();
        let gic_core::landed::RunsPage::Page { runs, .. } = page else {
            panic!("a page");
        };
        let r = &runs[0];
        assert_eq!(r.run_id, 37_031_499_987);
        // 2026-10-02T16:05:13Z to 16:13:09Z.
        assert_eq!(r.started_at_ms, Some(r.created_at_ms));
        assert_eq!(
            r.updated_at_ms.zip(r.started_at_ms).map(|(e, s)| e - s),
            Some(476_000)
        );
        mock.assert_async().await;
    }

    /// NEX-440: a run whose answer gives no `run_attempt` (#406 met a
    /// server without it), or 0, is stored at attempt 1 as before, but
    /// says that GitHub did not give the attempt: its times are not
    /// attempt 1's. A given attempt says so.
    #[tokio::test]
    async fn a_run_without_its_attempt_says_so() {
        let (server, gh) = setup().await;
        let mut body: Value =
            serde_json::from_str(include_str!("fixtures/runs_cli_trunk.json")).unwrap();
        let runs = body["workflow_runs"].as_array_mut().unwrap();
        runs[0].as_object_mut().unwrap().remove("run_attempt");
        runs[1]["run_attempt"] = 0.into();
        let given = runs[2]["run_attempt"].as_u64().unwrap();
        let mock = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repositories/212613049/actions/runs");
                then.status(200).json_body(body);
            })
            .await;
        let page = gh
            .workflow_runs(212_613_049, "push", "trunk", "2026-09-04", 1, None)
            .await
            .unwrap();
        let gic_core::landed::RunsPage::Page { runs, .. } = page else {
            panic!("a page");
        };
        assert_eq!((runs[0].attempt, runs[0].attempt_given), (1, false));
        assert_eq!((runs[1].attempt, runs[1].attempt_given), (1, false));
        assert_eq!(
            (u64::from(runs[2].attempt), runs[2].attempt_given),
            (given, true)
        );
        mock.assert_async().await;
    }

    /// A merged PR into the branch links; none, or only PRs into other
    /// branches, is a direct push; a commit the host does not find is
    /// unknown.
    #[tokio::test]
    async fn commit_prs_link_merged_prs_into_the_branch() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({ "data": { "node": {
                    "c0": { "associatedPullRequests": { "nodes": [
                        { "number": 7, "merged": false, "baseRefName": "trunk",
                          "title": "Draft idea", "author": { "login": "bob" } },
                        { "number": 14516, "merged": true, "baseRefName": "trunk",
                          "title": "Fix the pager",
                          "author": { "__typename": "Bot", "login": "renovate" },
                          "authorAssociation": "CONTRIBUTOR",
                          "reviews": { "totalCount": 2, "nodes": [
                            { "author": { "__typename": "Bot", "login": "copilot-pull-request-reviewer" } },
                            { "author": { "__typename": "User", "login": "babakks" } } ] } } ] } },
                    "c1": { "associatedPullRequests": { "nodes": [] } },
                    "c2": null,
                    "c3": { "associatedPullRequests": { "nodes": [
                        { "number": 9, "merged": true, "baseRefName": "release",
                          "mergeCommit": { "oid": "e".repeat(40) },
                          "title": "Backport", "author": null } ] } }
                } } }));
            })
            .await;
        let oids: Vec<String> = ['a', 'b', 'c', 'd']
            .iter()
            .map(|c| c.to_string().repeat(40))
            .collect();
        let got = gh.commit_prs("R_1", "trunk", &oids).await.unwrap();
        // NEX-162: the merged PR's title and author come with its link;
        // NEX-262: with the author's kind as GitHub types it; #676: with
        // whether a person reviewed it.
        assert_eq!(
            got[0].facts,
            Some(gic_core::landed::PrFacts {
                title: "Fix the pager".into(),
                author_login: Some("renovate".into()),
                author_kind: gic_proto::AuthorKind::Bot,
                author_association: Some("CONTRIBUTOR".into()),
                person_reviewed: Some(true),
            })
        );
        assert!(got[1..].iter().all(|c| c.facts.is_none()));
        let links: Vec<PrLink> = got.into_iter().map(|c| c.link).collect();
        assert_eq!(
            links,
            [
                PrLink::Pr(14516),
                PrLink::None,
                PrLink::Unknown,
                PrLink::None
            ]
        );
        // Only object IDs reach a query.
        let err = gh
            .commit_prs("R_1", "trunk", &["x\") { y".into()])
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Internal);
        mock.assert_async().await;
    }

    /// Rule 121, real answers (2027-01-02): a push of two commits landed
    /// curl/curl#24664, and the second closed it (#24660 is an issue). One
    /// of two landed nodejs/node#68672, which a person closed. GitHub links
    /// no PR to these commits and says that the PRs did not merge.
    #[tokio::test]
    async fn the_commits_of_a_pr_that_did_not_merge_link_to_it() {
        let json = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let curl = (
            json(include_str!("fixtures/commit_prs_curl_closed.json")),
            json(include_str!("fixtures/closed_prs_curl.json")),
            json!({ "n0": 24660, "n1": 24664 }),
            [
                "826fa546f0ae33a8d52d8f0c56d0b26bba64a3c5",
                "d7d2ddffbb78aa77baeda65e804f56e5f5292972",
            ],
            (
                24664,
                "openssl: retry SSL_shutdown when close_notify blocks",
                "Wali05",
            ),
        );
        let node = (
            json(include_str!("fixtures/commit_prs_node_by_hand.json")),
            json(include_str!("fixtures/closed_prs_node_by_hand.json")),
            json!({ "n0": 68672 }),
            [
                "b251f4503fa9313bb37ac3e0f441edeaec716e69",
                "d42beaf1b3e77ba7c8c303676b155a5db9cc4a6b",
            ],
            (
                68672,
                "lib: unflag node:bench and move to release candidate",
                "jasnell",
            ),
        );
        for (commits, prs, numbers, oids, (number, title, author)) in [curl, node] {
            let (server, gh) = setup().await;
            let first = server
                .mock_async(|when, then| {
                    when.method("POST").body_includes("associatedPullRequests");
                    then.status(200).json_body(commits);
                })
                .await;
            let second = server
                .mock_async(|when, then| {
                    when.method("POST")
                        .body_includes("issueOrPullRequest")
                        .json_body_includes(json!({ "variables": numbers }).to_string());
                    then.status(200).json_body(prs);
                })
                .await;
            let got = gh
                .commit_prs("R_1", "main", &oids.map(str::to_owned))
                .await
                .unwrap();
            for c in &got {
                assert_eq!(c.link, PrLink::Pr(number));
                assert_eq!(c.merge, None, "nobody merged it");
                let facts = c.facts.as_ref().unwrap();
                assert_eq!(facts.title, title);
                assert_eq!(facts.author_login.as_deref(), Some(author));
                assert_eq!(facts.person_reviewed, Some(true));
            }
            first.assert_async().await;
            second.assert_async().await;
        }
    }

    /// Rule 121: each of the two facts is enough alone. The commit that
    /// closed the PR can have another headline than the PR's commits, and
    /// the PR's title can be the headline of no commit. A PR that merged
    /// elsewhere counts too (a release of nodejs/node: into its own branch,
    /// then a copy of its last commit onto main). What closed a PR goes
    /// first, in a message that names two.
    #[tokio::test]
    async fn a_closing_commit_or_the_prs_headline_links_it() {
        let (server, gh) = setup().await;
        let oids: Vec<String> = ["a", "b", "c"].iter().map(|c| c.repeat(40)).collect();
        let commit = |headline: &str, body: &str| {
            json!({ "message": format!("{headline}\n\n{body}"), "messageHeadline": headline,
                    "associatedPullRequests": { "nodes": [] } })
        };
        let pr = |title: &str, closer: Value| {
            json!({ "merged": title == "As titled", "title": title, "author": null, "authorAssociation": "NONE",
                    "reviews": { "totalCount": 0, "nodes": [] },
                    "commits": { "nodes": [] },
                    "timelineItems": { "nodes": [{ "closer": null }, { "closer": closer }] } })
        };
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("associatedPullRequests");
                then.status(200).json_body(json!({ "data": { "node": {
                    "nameWithOwner": "php/php-src",
                    "c0": commit("Reworded", "Close GH-1"),
                    "c1": commit("As titled", "Close GH-2"),
                    "c2": commit("As titled", "Close GH-2\nClose GH-3"),
                } } }));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("issueOrPullRequest");
                then.status(200).json_body(json!({ "data": { "node": {
                    "p0": pr("x", json!({ "oid": oids[0] })),
                    "p1": pr("As titled", json!({})),
                    "p2": pr("y", json!({ "oid": oids[2] })),
                } } }));
            })
            .await;
        let got = gh.commit_prs("R_1", "master", &oids).await.unwrap();
        let links: Vec<PrLink> = got.into_iter().map(|c| c.link).collect();
        assert_eq!(links, [PrLink::Pr(1), PrLink::Pr(2), PrLink::Pr(3)]);
    }

    /// Rule 121: what a commit message says is no proof. A PR that is open
    /// (GitHub closes it seconds after the push), or that a person closed,
    /// leaves the commit unknown, never a direct push. A PR that merged by
    /// itself, an issue, and a number GitHub does not have say nothing. That
    /// number costs no request of its own: a fork's messages name many.
    #[tokio::test]
    async fn a_pr_that_a_commit_only_names_is_no_link() {
        let (server, gh) = setup().await;
        let commit = |message: &str| {
            json!({ "message": message, "messageHeadline": message.split('\n').next(),
                    "associatedPullRequests": { "nodes": [] } })
        };
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("associatedPullRequests");
                then.status(200).json_body(json!({ "data": { "node": {
                    "nameWithOwner": "curl/curl",
                    "c0": commit("a\n\nCloses #1"),
                    "c1": commit("b\n\n(Merged from https://github.com/curl/curl/pull/2)"),
                    "c2": commit("z\n\nFixes #3, a follow-up"),
                    "c3": commit("d\n\nFixes #4"),
                    "c4": commit("e\n\nFixes #999999"),
                } } }));
            })
            .await;
        let pr = |merged: bool, closer: Value| {
            json!({ "merged": merged, "title": "t", "author": null, "authorAssociation": "NONE",
                    "reviews": { "totalCount": 0, "nodes": [] },
                    "commits": { "nodes": [{ "commit": { "messageHeadline": "c" } }] },
                    "timelineItems": { "nodes": closer } })
        };
        let answers = [
            (1, pr(false, json!([]))),
            (
                2,
                pr(
                    false,
                    json!([{ "closer": null }, { "closer": {} },
                                 { "closer": { "oid": "f".repeat(40) } }]),
                ),
            ),
            (3, pr(true, json!([]))),
            (4, json!({})),
        ];
        let mut node: serde_json::Map<String, Value> = (answers.into_iter().enumerate())
            .map(|(i, (_, v))| (format!("p{i}"), v))
            .collect();
        node.insert("p4".into(), Value::Null);
        // As GitHub answered for cli/cli#99999999 (2027-01-02).
        let batch = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("issueOrPullRequest")
                    .json_body_includes(
                        json!({ "variables": { "n0": 1, "n4": 999_999 } }).to_string(),
                    );
                then.status(200).json_body(json!({
                    "data": { "node": node },
                    "errors": [{ "type": "NOT_FOUND", "path": ["node", "p4"],
                                 "message": "Could not resolve to an issue or pull request." }]
                }));
            })
            .await;
        let oids: Vec<String> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|c| c.repeat(40))
            .collect();
        let got = gh.commit_prs("R_1", "master", &oids).await.unwrap();
        let links: Vec<PrLink> = got.into_iter().map(|c| c.link).collect();
        assert_eq!(
            links,
            [
                PrLink::Unknown,
                PrLink::Unknown,
                PrLink::None,
                PrLink::None,
                PrLink::None
            ]
        );
        batch.assert_calls_async(1).await;
    }

    /// A batch by number with the repo itself gone, a rate limit, or a part
    /// that an organization keeps from the token is a failed read: no
    /// commit becomes a direct push by it.
    #[tokio::test]
    async fn a_failed_read_of_named_prs_links_nothing() {
        let error = |kind: &str, path: Value| json!({ "type": kind, "path": path, "message": "x" });
        let missing = error("NOT_FOUND", json!(["node", "p0"]));
        let mut sso = error("FORBIDDEN", json!(["node", "p0"]));
        sso["extensions"] = json!({ "saml_failure": true });
        for (node, errors, code) in [
            (
                Value::Null,
                vec![error("NOT_FOUND", json!(["node"]))],
                ErrorCode::NotFound,
            ),
            (
                json!({ "p0": null }),
                vec![missing, error("RATE_LIMITED", Value::Null)],
                ErrorCode::RateLimited,
            ),
            (json!({ "p0": null }), vec![sso], ErrorCode::Auth),
        ] {
            let (server, gh) = setup().await;
            server
                .mock_async(|when, then| {
                    when.method("POST").body_includes("associatedPullRequests");
                    then.status(200).json_body(json!({ "data": { "node": {
                        "nameWithOwner": "curl/curl",
                        "c0": { "message": "a\n\nCloses #1", "messageHeadline": "a",
                                "associatedPullRequests": { "nodes": [] } },
                    } } }));
                })
                .await;
            server
                .mock_async(|when, then| {
                    when.method("POST").body_includes("issueOrPullRequest");
                    then.status(200)
                        .json_body(json!({ "data": { "node": node }, "errors": errors }));
                })
                .await;
            let err = gh.commit_prs("R_1", "master", &["a".repeat(40)]).await;
            assert_eq!(err.unwrap_err().code(), code);
        }
    }

    /// Rule 119, a real answer (NixOS/nixpkgs and home-assistant/core,
    /// 2027-01-02): two merges that GitHub sent no event for. Each says who
    /// merged it and when, an app with the login its events have. Only a
    /// PR's own merge commit says so: not a commit inside a rebase.
    #[tokio::test]
    async fn a_merge_commit_says_who_merged_it_and_when() {
        let (server, gh) = setup().await;
        let queue = "0902b4426e4546b6e24223c2cab680dc66b401df";
        let person = "b50ff05c5a19b133c39c3eba3f625a8ebaafda69";
        let pr = |oid: &str, number: u64, at: &str, by: Value| {
            json!({ "associatedPullRequests": { "nodes": [
                { "number": number, "merged": true, "baseRefName": "trunk",
                  "mergeCommit": { "oid": oid }, "title": "t", "author": null,
                  "mergedAt": at, "mergedBy": by } ] } })
        };
        let bot =
            json!({ "__typename": "Bot", "login": "github-merge-queue", "databaseId": 118344674 });
        let user = json!({ "__typename": "User", "login": "frenck", "databaseId": 195327 });
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("mergedAt mergedBy { __typename login");
                then.status(200).json_body(json!({ "data": { "node": {
                    "c0": pr(queue, 609858, "2027-01-01T15:49:22Z", bot),
                    "c1": pr(person, 200325, "2026-12-30T13:38:23Z", user.clone()),
                    "c2": pr(person, 200325, "2026-12-30T13:38:23Z", user),
                } } }));
            })
            .await;
        let oids = [queue.to_owned(), person.to_owned(), "a".repeat(40)];
        let got = gh.commit_prs("R_1", "trunk", &oids).await.unwrap();
        let merges: Vec<_> = got.into_iter().map(|c| c.merge).collect();
        assert_eq!(
            merges,
            [
                Some(gic_core::landed::Merge {
                    at: "2027-01-01T15:49:22Z".into(),
                    at_ms: 1_798_818_562_000,
                    by_login: Some("github-merge-queue[bot]".into()),
                    by_db_id: Some(118_344_674),
                    by_kind: gic_proto::AuthorKind::Bot,
                }),
                Some(gic_core::landed::Merge {
                    at: "2026-12-30T13:38:23Z".into(),
                    at_ms: 1_798_637_903_000,
                    by_login: Some("frenck".into()),
                    by_db_id: Some(195_327),
                    by_kind: gic_proto::AuthorKind::User,
                }),
                None
            ]
        );
        mock.assert_async().await;
    }

    /// NEX-335, a real answer (astral-sh/uv, 2026-11-10): run
    /// 42696859945 on f4dc197fe passed at attempt 2; attempt 1 failed.
    /// An attempt GitHub does not have is `not_found`.
    #[tokio::test]
    async fn a_runs_earlier_attempt_comes_from_a_real_answer() {
        let (server, gh) = setup().await;
        let body: Value =
            serde_json::from_str(include_str!("fixtures/run_attempt_uv_f4dc197.json")).unwrap();
        let one = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repositories/2/actions/runs/42696859945/attempts/1");
                then.status(200).json_body(body);
            })
            .await;
        let gone = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repositories/2/actions/runs/42696859945/attempts/9");
                then.status(404)
                    .json_body(json!({ "message": "Not Found" }));
            })
            .await;
        let a = gh.run_attempt(2, 42_696_859_945, 1).await.unwrap();
        assert_eq!(
            (a.status.as_str(), a.conclusion.as_deref(), a.failed()),
            ("completed", Some("failure"), true)
        );
        let err = gh.run_attempt(2, 42_696_859_945, 9).await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::NotFound);
        one.assert_async().await;
        gone.assert_async().await;
    }

    /// NEX-335, real answers (astral-sh/uv, 2026-11-10): run
    /// 42730816480 ("Rebase conflicted pull requests" on 6d9249ab6) was
    /// cancelled before any job started; CI run 40752187332 has 132 jobs.
    /// One job a page: only the count is read.
    #[tokio::test]
    async fn an_attempts_job_count_comes_from_a_real_answer() {
        let (server, gh) = setup().await;
        let mut mocks = Vec::new();
        for (run, file) in [
            (
                42_730_816_480_u64,
                include_str!("fixtures/attempt_jobs_uv_none.json"),
            ),
            (
                40_752_187_332,
                include_str!("fixtures/attempt_jobs_uv_some.json"),
            ),
        ] {
            let body: Value = serde_json::from_str(file).unwrap();
            mocks.push(
                server
                    .mock_async(move |when, then| {
                        when.method("GET")
                            .path(format!(
                                "/repositories/2/actions/runs/{run}/attempts/1/jobs"
                            ))
                            .query_param("per_page", "1");
                        then.status(200).json_body(body);
                    })
                    .await,
            );
        }
        assert_eq!(gh.attempt_jobs(2, 42_730_816_480, 1).await.unwrap(), 0);
        assert_eq!(gh.attempt_jobs(2, 40_752_187_332, 1).await.unwrap(), 132);
        for m in mocks {
            m.assert_async().await;
        }
    }

    /// NEX-333, real answers (2026-11-11): GitHub's rollup state of two
    /// oven-sh/bun commits, one failing in Buildkite and one passing; an
    /// unknown commit is missing (NEX-356). The contexts name what failed beyond
    /// the push workflows: a commit status (bun) and another app's check
    /// run (astral-sh/ruff, CodSpeed). An astral-sh/uv commit has 139
    /// contexts in two pages; its only failures are cancelled push jobs,
    /// which the runs list names, so nothing else failed.
    #[tokio::test]
    async fn rollups_come_from_real_answers() {
        use gic_core::landed::{RollupCheck, RollupRead, failing_checks};
        let (server, gh) = setup().await;
        let fixture = |text: &str| -> Value { serde_json::from_str(text).unwrap() };
        let states = fixture(include_str!("fixtures/landed_rollups_bun.json"));
        let bun = fixture(include_str!("fixtures/landed_rollup_contexts_bun.json"));
        let ruff = fixture(include_str!("fixtures/landed_rollup_contexts_ruff.json"));
        let uv = fixture(include_str!("fixtures/landed_rollup_contexts_uv.json"));
        let uv_page = fixture(include_str!("fixtures/landed_rollup_page_uv.json"));
        let uv_push = fixture(include_str!("fixtures/landed_rollup_contexts_uv_push.json"));
        let uv_push_page = fixture(include_str!("fixtures/landed_rollup_page_uv_push.json"));
        let uv_push_oid = "eecb251e6d665098df4f97824567f218ac347efa".to_owned();
        let red = "750f232afe545b1f63c1e5adbf76fb6b38717279".to_owned();
        let green = "89452d2ac13773aee8a6d632c4c30074bd1bb4fa".to_owned();
        let unknown = "0000000000000000000000000000000000000001".to_owned();
        let ruff_red = "b9959a107fb16eedc4a601abd80b066c45e03f0f".to_owned();
        let uv_oid = "b492c3c59a1a2fb403ea25774dd1bcf0c3df1715".to_owned();
        let mut mocks = Vec::new();
        // The state query never asks for contexts (`rollups.rs`).
        let (state, contexts) = ("statusCheckRollup { state }", "contexts(first: 100");
        for (query, needle, body) in [
            (state, json!({ "variables": { "o2": unknown } }), states),
            (contexts, json!({ "variables": { "o0": red } }), bun),
            (contexts, json!({ "variables": { "o0": ruff_red } }), ruff),
            (contexts, json!({ "variables": { "o0": uv_oid } }), uv),
            (
                contexts,
                json!({ "variables": { "after": "MTAw", "id": "C_kwDOKbIFZdoAKGI0OTJjM2M1OWExYTJmYjQwM2VhMjU3NzRkZDFiY2YwYzNkZjE3MTU" } }),
                uv_page,
            ),
            (
                contexts,
                json!({ "variables": { "o0": uv_push_oid } }),
                uv_push,
            ),
            (
                contexts,
                json!({ "variables": { "after": "MTAw", "id": "C_kwDOKbIFZdoAKGVlY2IyNTFlNmQ2NjUwOThkZjRmOTc4MjQ1NjdmMjE4YWMzNDdlZmE" } }),
                uv_push_page,
            ),
        ] {
            mocks.push(
                server
                    .mock_async(|when, then| {
                        when.method("POST")
                            .body_includes(query)
                            .json_body_includes(needle.to_string());
                        then.status(200).json_body(body);
                    })
                    .await,
            );
        }
        let got = gh
            .commit_rollups("R_bun", &[red.clone(), green.clone(), unknown.clone()])
            .await
            .unwrap();
        // NEX-356: GitHub's `null` for a commit it does not have is an
        // answer, kept as such: the cache then asks for it less often.
        assert_eq!(
            got,
            [
                RollupRead::found(red.clone(), Some("FAILURE".into())),
                RollupRead::found(green, Some("SUCCESS".into())),
                RollupRead::missing(unknown),
            ]
        );
        let failed = |found: Vec<(String, Vec<gic_core::landed::RollupContext>)>| {
            found
                .into_iter()
                .map(|(oid, c)| (oid, c.len(), failing_checks(&c)))
                .collect::<Vec<_>>()
        };
        let check = |name: &str, checks: &[&str]| RollupCheck {
            name: name.into(),
            failed: 1,
            cancelled: Some(0),
            checks: Some(checks.iter().map(|c| c.to_string()).collect()),
        };
        assert_eq!(
            failed(
                gh.rollup_contexts("R_bun", std::slice::from_ref(&red))
                    .await
                    .unwrap()
            ),
            [(red, 2, vec![check("buildkite/bun", &["buildkite/bun"])])]
        );
        assert_eq!(
            failed(
                gh.rollup_contexts("R_ruff", std::slice::from_ref(&ruff_red))
                    .await
                    .unwrap()
            ),
            [(
                ruff_red.clone(),
                52,
                vec![check("CodSpeed", &["CodSpeed Performance Analysis"])]
            )]
        );
        assert_eq!(
            failed(
                gh.rollup_contexts("R_uv", std::slice::from_ref(&uv_oid))
                    .await
                    .unwrap()
            ),
            [(uv_oid.clone(), 139, vec![])]
        );
        // NEX-356: the push workflows that failed, by workflow, name a
        // failure the runs list does not reach. A cancelled job fails
        // the rollup, but it is no failure (founder, 2026-11-30 (#900)):
        // counted apart (two in b492c3c); eecb251 failed in "test / cargo
        // test on linux".
        let push = |oid: &String, repo: &str| {
            let gh = &gh;
            let oid = oid.clone();
            let repo = repo.to_owned();
            async move {
                gh.rollup_contexts(&repo, std::slice::from_ref(&oid))
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|(oid, c)| gic_core::landed::RollupChecks::of(oid, &c))
                    .map(|c| (c.oid, c.failed, c.push))
                    .collect::<Vec<_>>()
            }
        };
        let only_push = |oid: &String, failed: &[&str], cancelled: u32| {
            (
                oid.clone(),
                vec![],
                vec![RollupCheck {
                    name: "CI".into(),
                    failed: failed.len() as u32,
                    cancelled: Some(cancelled),
                    checks: Some(failed.iter().map(|c| c.to_string()).collect()),
                }],
            )
        };
        assert_eq!(push(&uv_oid, "R_uv").await, [only_push(&uv_oid, &[], 2)]);
        assert_eq!(
            push(&uv_push_oid, "R_uv").await,
            [only_push(&uv_push_oid, &["test / cargo test on linux"], 0)]
        );
        // #905: the checks outside the push runs that ran and passed.
        // ruff's CodSpeed failed; uv's CodSpeed ran and passed (on the
        // second page). Their Actions workflows ran on push: left out, as
        // `failing_checks` leaves them out (review of #922).
        let passed = |oid: &String, repo: &str| {
            let gh = &gh;
            let oid = oid.clone();
            let repo = repo.to_owned();
            async move {
                let found = gh
                    .rollup_contexts(&repo, std::slice::from_ref(&oid))
                    .await
                    .unwrap();
                (gic_core::landed::passing_checks(&found[0].1).into_iter())
                    .map(|p| p.name)
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(passed(&ruff_red, "R_ruff").await, Vec::<String>::new());
        assert_eq!(passed(&uv_oid, "R_uv").await, ["CodSpeed"]);
        // The uv commit was asked twice, every other answer once.
        for m in mocks {
            assert!(m.calls_async().await >= 1);
        }
    }

    /// Rule 120: GitHub counts the checks of a failed rollup by state. uv
    /// b492c3c had two cancelled jobs and no failure, eecb251 one failed
    /// job, and bun 750f232 a failed Buildkite status: what their names
    /// say too (`rollups_come_from_real_answers`). A commit GitHub does
    /// not have has no count.
    #[tokio::test]
    async fn check_counts_come_from_real_answers() {
        use gic_core::landed::Counted;
        let (server, gh) = setup().await;
        let cancelled = "b492c3c59a1a2fb403ea25774dd1bcf0c3df1715".to_owned();
        let failed = "eecb251e6d665098df4f97824567f218ac347efa".to_owned();
        let unknown = "0000000000000000000000000000000000000001".to_owned();
        let status = "750f232afe545b1f63c1e5adbf76fb6b38717279".to_owned();
        for (first, body) in [
            (
                &cancelled,
                include_str!("fixtures/landed_rollup_counts_uv.json"),
            ),
            (
                &status,
                include_str!("fixtures/landed_rollup_counts_bun.json"),
            ),
        ] {
            let body: Value = serde_json::from_str(body).unwrap();
            server
                .mock_async(|when, then| {
                    when.method("POST")
                        .body_includes("checkRunCountsByState")
                        .json_body_includes(json!({ "variables": { "o0": first } }).to_string());
                    then.status(200).json_body(body);
                })
                .await;
        }
        assert_eq!(
            gh.rollup_counts("R_uv", &[cancelled.clone(), failed.clone(), unknown])
                .await
                .unwrap(),
            [(cancelled, Counted::Cancelled), (failed, Counted::Failed)]
        );
        assert_eq!(
            gh.rollup_counts("R_bun", std::slice::from_ref(&status))
                .await
                .unwrap(),
            [(status, Counted::Failed)]
        );
    }

    /// Review of #497: a commit whose next page of contexts fails is left
    /// out, never stored with part of its list; its names are asked
    /// again in a later sync.
    #[tokio::test]
    async fn a_failed_contexts_page_leaves_its_commit_out() {
        let (server, gh) = setup().await;
        let uv: Value =
            serde_json::from_str(include_str!("fixtures/landed_rollup_contexts_uv.json")).unwrap();
        let first = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("contexts(first: 100)");
                then.status(200).json_body(uv);
            })
            .await;
        let page = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("after: $after");
                then.status(200)
                    .json_body(json!({ "errors": [{ "message": "Something went wrong" }] }));
            })
            .await;
        let oid = "b492c3c59a1a2fb403ea25774dd1bcf0c3df1715".to_owned();
        let got = gh
            .rollup_contexts("R_uv", std::slice::from_ref(&oid))
            .await
            .unwrap();
        assert!(got.is_empty(), "{got:?}");
        first.assert_async().await;
        page.assert_async().await;
    }

    /// NEX-334, a real answer (ratatui/ratatui, 2026-11-10): #2872 was
    /// the top of a stack, merged with the layer below as its base, and
    /// its merge commit landed on main. It links as #2871, which merged
    /// into main, does.
    #[tokio::test]
    async fn a_stacked_pr_links_by_its_merge_commit() {
        let (server, gh) = setup().await;
        let body: Value =
            serde_json::from_str(include_str!("fixtures/commit_prs_ratatui_stack.json")).unwrap();
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(body);
            })
            .await;
        let oids = [
            "314aa5f332a8108d53109e022d2101429e68536b".to_owned(),
            "d5ec4369b59f37eb703a2f8f3efd6563e254612b".to_owned(),
        ];
        let got = gh.commit_prs("R_1", "main", &oids).await.unwrap();
        let links: Vec<&PrLink> = got.iter().map(|c| &c.link).collect();
        assert_eq!(links, [&PrLink::Pr(2872), &PrLink::Pr(2871)]);
        assert_eq!(
            got[0].facts.as_ref().map(|f| f.title.as_str()),
            Some("perf(chart): map line dataset points to the grid once")
        );
        mock.assert_async().await;
    }

    /// Real answers (cli/cli, 2026-11-05): a merged PR has its
    /// size; an open PR has none, as its size can still change. A number
    /// that is no PR fails the whole batch (`NOT_FOUND`): the batch is
    /// read in halves, and that number alone has none.
    #[tokio::test]
    async fn merged_pr_sizes_come_from_real_answers() {
        use gic_core::landed::PrSize;
        let (server, gh) = setup().await;
        let sizes: Value =
            serde_json::from_str(include_str!("fixtures/landed_pr_sizes_cli.json")).unwrap();
        let missing: Value =
            serde_json::from_str(include_str!("fixtures/landed_pr_sizes_missing_cli.json"))
                .unwrap();
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "n0": 14918, "n1": 9847 } }).to_string(),
                );
                then.status(200).json_body(sizes.clone());
            })
            .await;
        let got = gh.merged_pr_sizes("R_1", &[14918, 9847]).await.unwrap();
        let size = gic_core::cache::Size {
            additions: 8,
            deletions: 5,
            changed_files: 2,
        };
        assert_eq!(
            got,
            [
                PrSize {
                    number: 14918,
                    size: Some(size),
                    author_association: Some("MEMBER".into()),
                },
                PrSize {
                    number: 9847,
                    size: None,
                    author_association: Some("CONTRIBUTOR".into()),
                },
            ]
        );
        mock1.assert_async().await;
        server.reset_async().await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("p1:");
                then.status(200).json_body(missing.clone());
            })
            .await;
        let mock3 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "n0": 999_999 } }).to_string());
                then.status(200).json_body(missing);
            })
            .await;
        let mock4 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "n0": 14918 } }).to_string());
                then.status(200).json_body(sizes);
            })
            .await;
        let got = gh.merged_pr_sizes("R_1", &[14918, 999_999]).await.unwrap();
        assert_eq!(
            got,
            [
                PrSize {
                    number: 14918,
                    size: Some(size),
                    author_association: Some("MEMBER".into()),
                },
                PrSize {
                    number: 999_999,
                    size: None,
                    author_association: None,
                },
            ]
        );
        mock2.assert_async().await;
        mock3.assert_async().await;
        mock4.assert_async().await;
    }

    /// Real answers (cli/cli, 2026-11-18, #613): a merged PR with one
    /// closing link, one with none, and an open PR, which has no links to
    /// read (its row says so, and it is not read again). A count above
    /// the issues read says `more`. A number that is no PR fails the whole
    /// batch (`NOT_FOUND`): the batch is read in halves, and that number
    /// alone is gone.
    #[tokio::test]
    async fn merged_pr_closes_come_from_real_answers() {
        use gic_core::landed::{ClosesRead, PrCloses};
        let (server, gh) = setup().await;
        let mut closes = fixture_value("landed_pr_closes_cli.json");
        let missing = fixture_value("landed_pr_closes_missing_cli.json");
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "n0": 15009, "n1": 14918, "n2": 9847 } }).to_string(),
                );
                then.status(200).json_body(closes.clone());
            })
            .await;
        let got = gh
            .merged_pr_closes("R_1", &[15009, 14918, 9847])
            .await
            .unwrap();
        let fixed = PrCloses {
            number: 15009,
            updated_ms: 1_794_325_540_000,
            issues: vec![("cli/cli".to_owned(), 14053)],
            more: false,
        };
        let none = PrCloses {
            number: 14918,
            updated_ms: 1_793_727_616_000,
            issues: Vec::new(),
            more: false,
        };
        assert_eq!(
            got,
            ClosesRead {
                reads: vec![fixed.clone(), none.clone()],
                unreadable: vec![(9847, Some(1_744_179_993_000))],
                failed: Vec::new(),
            }
        );
        mock.assert_async().await;
        server.reset_async().await;
        closes["data"]["node"]["p0"]["closingIssuesReferences"]["totalCount"] = 2.into();
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(closes.clone());
            })
            .await;
        let got = gh
            .merged_pr_closes("R_1", &[15009, 14918, 9847])
            .await
            .unwrap();
        assert!(got.reads[0].more && !got.reads[1].more, "{got:?}");
        server.reset_async().await;
        closes["data"]["node"]["p0"]["closingIssuesReferences"]["totalCount"] = 1.into();
        let pair = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("p1:");
                then.status(200).json_body(missing.clone());
            })
            .await;
        let alone = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "n0": 999_999 } }).to_string());
                then.status(200).json_body(missing);
            })
            .await;
        let first = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "n0": 15009 } }).to_string());
                then.status(200).json_body(closes);
            })
            .await;
        let got = gh.merged_pr_closes("R_1", &[15009, 999_999]).await.unwrap();
        assert_eq!(
            got,
            ClosesRead {
                reads: vec![fixed],
                unreadable: vec![(999_999, None)],
                failed: Vec::new(),
            }
        );
        pair.assert_async().await;
        alone.assert_async().await;
        first.assert_async().await;
    }

    fn fixture_value(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// Review of #613: an issue in an organization that keeps it from the
    /// token (SAML; GitHub's shape as in NEX-143: the node `null`, a
    /// FORBIDDEN error at its path with `saml_failure`) marks only that
    /// PR's list `more`. The read does not fail, and the other PRs of the
    /// batch are read. A PR itself kept from the token is left out, with no
    /// strike. The real answer of cli/cli (2026-11-18) with p0's second
    /// issue hidden.
    #[tokio::test]
    async fn an_issue_an_organization_hides_marks_only_its_pr_more() {
        let (server, gh) = setup().await;
        let mut answer = fixture_value("landed_pr_closes_cli.json");
        let refs = &mut answer["data"]["node"]["p0"]["closingIssuesReferences"];
        refs["totalCount"] = 2.into();
        refs["nodes"].as_array_mut().unwrap().push(Value::Null);
        answer["errors"] = json!([{
            "type": "FORBIDDEN",
            "path": ["node", "p0", "closingIssuesReferences", "nodes", 1],
            "extensions": { "saml_failure": true },
            "locations": [{ "line": 2, "column": 1 }],
            "message": "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization."
        }]);
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .header(
                        "x-github-sso",
                        "required; url=https://github.com/orgs/x/sso",
                    )
                    .json_body(answer.clone());
            })
            .await;
        let got = gh
            .merged_pr_closes("R_1", &[15009, 14918, 9847])
            .await
            .unwrap();
        assert_eq!(got.reads.len(), 2, "{got:?}");
        assert_eq!(got.reads[0].issues, [("cli/cli".to_owned(), 14053)]);
        assert!(got.reads[0].more, "a hidden issue: more not known");
        assert!(!got.reads[1].more);
        assert_eq!(got.unreadable, [(9847, Some(1_744_179_993_000))]);
        assert!(got.failed.is_empty());
        // The same with a total that does not count the hidden issue:
        // the denied path alone makes it `more`.
        server.reset_async().await;
        let refs = &mut answer["data"]["node"]["p0"]["closingIssuesReferences"];
        refs["totalCount"] = 1.into();
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer.clone());
            })
            .await;
        let got = gh
            .merged_pr_closes("R_1", &[15009, 14918, 9847])
            .await
            .unwrap();
        assert!(got.reads[0].more);
        // The PR itself kept from the token: left out, no strike.
        server.reset_async().await;
        answer["data"]["node"]["p1"] = Value::Null;
        answer["errors"][0]["path"] = json!(["node", "p1"]);
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer.clone());
            })
            .await;
        let got = gh
            .merged_pr_closes("R_1", &[15009, 14918, 9847])
            .await
            .unwrap();
        assert_eq!(
            got.reads.iter().map(|r| r.number).collect::<Vec<_>>(),
            [15009]
        );
        assert_eq!(got.unreadable, [(9847, Some(1_744_179_993_000))]);
        assert!(got.failed.is_empty());
    }

    /// #613: how a closing-links read fails. A 403 or a malformed answer
    /// meets the same query again: a strike for each of its PRs, and the
    /// next query still goes. A timeout or a server failure ends the read
    /// with what was read, no strike. A rate limit fails the read. A PR of
    /// a shape gic cannot read takes a strike alone; the others of its
    /// query are read. A `null` PR with no error is gone. An organization
    /// that keeps the whole answer from the token fails nothing.
    #[tokio::test]
    async fn a_failed_closes_read_strikes_only_what_fails_again() {
        use gic_core::landed::ClosesRead;
        let fast_timeout = Pacing {
            request_timeout: Duration::from_millis(150),
            ..fast()
        };
        let pr = |merged: bool| {
            json!({
                "merged": merged,
                "updatedAt": "2026-11-10T15:45:40Z",
                "closingIssuesReferences": { "totalCount": 0, "nodes": [] }
            })
        };
        let none = ClosesRead::default();
        let struck = ClosesRead {
            failed: vec![1],
            ..ClosesRead::default()
        };
        let cases: Vec<(&str, Answer, Pacing, Option<ClosesRead>)> = vec![
            (
                "403",
                answer(|then| {
                    then.status(403)
                        .json_body(json!({ "message": "Forbidden" }))
                }),
                fast(),
                Some(struck.clone()),
            ),
            (
                "429",
                answer(|then| then.status(429).body("slow down")),
                fast(),
                None,
            ),
            (
                "timeout",
                answer(|then| {
                    then.status(200)
                        .json_body(json!({}))
                        .delay(Duration::from_secs(1))
                }),
                fast_timeout,
                Some(none.clone()),
            ),
            (
                "malformed",
                answer(|then| then.status(200).body("{\"data\": {\"node\": ")),
                fast(),
                Some(struck.clone()),
            ),
            (
                "a malformed PR",
                answer(move |then| {
                    then.status(200).json_body(json!({ "data": { "node": {
                        "p0": { "merged": true, "updatedAt": "x" },
                    } } }))
                }),
                fast(),
                Some(struck.clone()),
            ),
            (
                "a null PR",
                answer(|then| {
                    then.status(200)
                        .json_body(json!({ "data": { "node": { "p0": null } } }))
                }),
                fast(),
                Some(ClosesRead {
                    unreadable: vec![(1, None)],
                    ..ClosesRead::default()
                }),
            ),
            (
                "an organization keeps the answer",
                answer(|then| {
                    then.status(200).json_body(json!({
                        "data": null,
                        "errors": [{ "type": "FORBIDDEN", "path": ["node"],
                                     "extensions": { "saml_failure": true },
                                     "message": "Resource protected by organization SAML enforcement." }]
                    }))
                }),
                fast(),
                Some(none.clone()),
            ),
        ];
        for (name, send, pacing, want) in cases {
            let server = MockServer::start_async().await;
            server
                .mock_async(|when, then| {
                    when.any_request();
                    then.and(send);
                })
                .await;
            let client = Client::for_local_test(
                &format!("{}/graphql", server.base_url()),
                SecretString::from(TOKEN.to_owned()),
                pacing,
            )
            .unwrap();
            let got = GitHub::new(client).merged_pr_closes("R_1", &[1]).await;
            match (got, want) {
                (Ok(got), Some(want)) => assert_eq!(got, want, "{name}"),
                (Err(e), None) => assert_eq!(e.code(), ErrorCode::RateLimited, "{name}: {e}"),
                (got, want) => panic!("{name}: {got:?}, want {want:?}"),
            }
        }
        // A malformed PR among good ones: a strike for it alone.
        let (server, gh) = setup().await;
        let (good, open) = (pr(true), pr(false));
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({ "data": { "node": {
                    "p0": good, "p1": { "merged": true }, "p2": open,
                } } }));
            })
            .await;
        let got = gh.merged_pr_closes("R_1", &[1, 2, 3]).await.unwrap();
        assert_eq!(
            (
                got.reads.iter().map(|r| r.number).collect::<Vec<_>>(),
                got.unreadable,
                got.failed
            ),
            (vec![1], vec![(3, Some(1_794_325_540_000))], vec![2])
        );
        // Two queries: the second fails. A server failure ends the read
        // with the first read; a rate limit fails it; a malformed answer
        // strikes the second's PRs.
        let per = gic_github::landed::CLOSES_PER_QUERY;
        let numbers: Vec<u64> = (1..=per as u64 + 1).collect();
        let first: serde_json::Map<String, Value> =
            (0..per).map(|i| (format!("p{i}"), pr(true))).collect();
        for (name, second, want) in [
            ("502", answer(|then| then.status(502)), Some(Vec::new())),
            (
                "429",
                answer(|then| then.status(429).body("slow down")),
                None,
            ),
            (
                "malformed",
                answer(|then| then.status(200).body("{")),
                Some(vec![per as u64 + 1]),
            ),
        ] {
            let (server, gh) = setup().await;
            let first = first.clone();
            server
                .mock_async(|when, then| {
                    when.method("POST")
                        .json_body_includes(json!({ "variables": { "n0": 1 } }).to_string());
                    then.status(200)
                        .json_body(json!({ "data": { "node": first } }));
                })
                .await;
            server
                .mock_async(|when, then| {
                    when.method("POST").json_body_includes(
                        json!({ "variables": { "n0": per as u64 + 1 } }).to_string(),
                    );
                    then.and(second);
                })
                .await;
            match (gh.merged_pr_closes("R_1", &numbers).await, want) {
                (Ok(got), Some(failed)) => {
                    assert_eq!(got.reads.len(), per, "{name}");
                    assert_eq!(got.failed, failed, "{name}");
                }
                (Err(e), None) => assert_eq!(e.code(), ErrorCode::RateLimited, "{name}: {e}"),
                (got, want) => panic!("{name}: {got:?}, want {want:?}"),
            }
        }
    }

    /// A batch that fails for another reason than `NOT_FOUND` keeps the
    /// sizes the batches before it read (review of #423); a rate limit
    /// still stops the read.
    #[tokio::test]
    async fn a_failed_batch_keeps_the_sizes_read_before_it() {
        use gic_core::landed::PrSize;
        let (server, gh) = setup().await;
        let per = gic_github::landed::PRS_PER_QUERY;
        let numbers: Vec<u64> = (1..=per as u64 + 1).collect();
        let first: serde_json::Map<String, Value> = (0..per)
            .map(|i| {
                let p = json!({"closed": true, "additions": 1, "deletions": 1, "changedFiles": 1});
                (format!("p{i}"), p)
            })
            .collect();
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "n0": 1 } }).to_string());
                then.status(200)
                    .json_body(json!({ "data": { "node": first } }));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "n0": per as u64 + 1 } }).to_string(),
                );
                then.status(200).json_body(json!({
                    "data": null,
                    "errors": [{ "message": "Something went wrong while executing your query." }]
                }));
            })
            .await;
        let got = gh.merged_pr_sizes("R_1", &numbers).await.unwrap();
        assert_eq!(got.len(), per);
        let one = gic_core::cache::Size {
            additions: 1,
            deletions: 1,
            changed_files: 1,
        };
        assert_eq!(
            got[0],
            PrSize {
                number: 1,
                size: Some(one),
                author_association: None,
            }
        );
        mock.assert_async().await;
    }

    /// Real answers (cli/cli): the commits' PRs of 2026-11-06 (founder
    /// report) and the branches' PRs of 2026-11-12. The branches are asked
    /// first (NEX-367). #14953 later replaced the pushed commit with a
    /// force push, and #14348 too (NEX-319): each links by its branch, at
    /// its head now. An older plain push of a merged PR is no head GitHub
    /// records, so only its commit gives the PR, at its later head. A
    /// commit GitHub does not know is `null`, and its branch has no PR:
    /// none. Only those two pushes are asked by commit. A push to a branch
    /// no PR of this repo comes from has none either.
    #[tokio::test]
    async fn push_prs_come_from_real_answers() {
        use gic_core::events::{PrRead, PushPr, PushToRead};
        let (server, gh) = setup().await;
        let commits: Value =
            serde_json::from_str(include_str!("fixtures/push_prs_cli.json")).unwrap();
        let branches: Value =
            serde_json::from_str(include_str!("fixtures/push_branch_prs_cli.json")).unwrap();
        let push = |id: u64, oid: &str, branch: &str| PushToRead {
            event_key: format!("activity:{id}"),
            oid: oid.into(),
            branch: branch.into(),
        };
        let pushes = [
            push(
                1,
                "7ab99285057425a0b4bd3838dbea45f5cb2ad0e4",
                "bagtoad/triage-ghmock-scaffolding",
            ),
            push(
                2,
                "287907632527bf0a138569cb0eaa8f744d6f336d",
                "tidy-dev-merge-blocker",
            ),
            push(
                3,
                "62fc54050596d4eb9dc37559786268fabec93a54",
                "williammartin-git-real-repo-test-harness",
            ),
            push(4, "0000000000000000000000000000000000000001", "gone"),
        ];
        let by_oid = || {
            pushes
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    (
                        p.oid.clone(),
                        commits["data"]["node"][format!("c{i}")].clone(),
                    )
                })
                .collect()
        };
        let mut names: Vec<&str> = pushes.iter().map(|p| p.branch.as_str()).collect();
        names.sort_unstable();
        let mut by_branch: std::collections::BTreeMap<String, Value> = names
            .iter()
            .enumerate()
            .map(|(i, b)| {
                (
                    (*b).to_owned(),
                    branches["data"]["node"][format!("b{i}")].clone(),
                )
            })
            .collect();
        let no_pr = by_branch["gone"].clone();
        by_branch.insert("someone-elses-branch".into(), no_pr);
        let (mock, asked) = push_answers(&server, by_oid(), by_branch.clone()).await;
        let got = gh.push_prs("R_1", &pushes, ALL).await.unwrap();
        assert!(got.failed.is_empty() && got.error.is_none(), "{got:?}");
        let got = got.reads;
        let read = |number, head: &str, size: (u64, u64, u64)| {
            Some(PrRead {
                number,
                head_oid: head.into(),
                size: Some(gic_core::cache::Size {
                    additions: size.0,
                    deletions: size.1,
                    changed_files: size.2,
                }),
            })
        };
        let none = |id: u64| PushPr {
            event_key: format!("activity:{id}"),
            pr: None,
        };
        assert_eq!(
            got,
            [
                PushPr {
                    event_key: "activity:1".into(),
                    pr: read(
                        14953,
                        "d675e340e79dde5430b624a7f1dafb7946b61c0e",
                        (3932, 232, 27)
                    ),
                },
                PushPr {
                    event_key: "activity:2".into(),
                    pr: read(
                        14910,
                        "6a79004e03cf5efc85a8d27dca55937e745f8b20",
                        (1005, 459, 5)
                    ),
                },
                PushPr {
                    event_key: "activity:3".into(),
                    pr: read(
                        14348,
                        "bc612ed3d618e6ce6ec9d1f1f66d2d112373e914",
                        (532, 330, 3)
                    ),
                },
                none(4),
            ]
        );
        assert_eq!(
            *asked.lock().unwrap(),
            [[pushes[1].oid.clone(), pushes[3].oid.clone()]],
            "by commit only the pushes no branch links"
        );
        mock.assert_calls_async(2).await;

        // The same commit pushed to another branch: no PR from there.
        let other = [push(
            5,
            "7ab99285057425a0b4bd3838dbea45f5cb2ad0e4",
            "someone-elses-branch",
        )];
        server.reset_async().await;
        let (mock, _) = push_answers(&server, by_oid(), by_branch).await;
        assert_eq!(
            gh.push_prs("R_1", &other, ALL).await.unwrap().reads,
            [none(5)]
        );
        mock.assert_calls_async(2).await;
    }

    /// NEX-319, real answers (cli/cli, 2026-11-11): force pushes to a
    /// stack's branches. #14952 (base `bagtoad/triage-ghmock-runner`)
    /// merged into the layer below, which merged into `trunk`, so GitHub
    /// gives each pushed commit only #14951, the PR from another branch.
    /// The commit lookup alone links none of them. The branches' own PRs
    /// link each push to its PR: #14952 at its head, and for the earlier
    /// push, as the head a force push made. `bagtoad/triage-ghmock-skill`
    /// has 4 PRs: the one whose head is the pushed commit is #14960, not
    /// the newest. The two pushes to one branch ask for it once. The
    /// branches are asked first and link each push, so the slow commit
    /// lookup is not sent (NEX-367).
    #[tokio::test]
    async fn a_push_to_a_stacked_branch_links_its_own_pr() {
        use gic_core::events::{PrRead, PushPr, PushToRead};
        let (server, gh) = setup().await;
        let commits: Value =
            serde_json::from_str(include_str!("fixtures/push_prs_stack_cli.json")).unwrap();
        let branches: Value =
            serde_json::from_str(include_str!("fixtures/push_branch_prs_stack_cli.json")).unwrap();
        let (schema, skill) = (
            "bagtoad/triage-ghmock-schema",
            "bagtoad/triage-ghmock-skill",
        );
        let push = |id: u64, oid: &str, branch: &str| PushToRead {
            event_key: format!("activity:{id}"),
            oid: oid.into(),
            branch: branch.into(),
        };
        let pushes = [
            push(1, "0f95a906f44f80ce4c718d664bc238e4e8cee8b6", schema),
            push(2, "810eba8083328420293efab653503c506dd76dc7", skill),
            push(3, "3138921e9d0854c84d1b7d96001f48df9b7d7bea", schema),
        ];
        let mount = |b: Value| {
            let (server, commits) = (&server, commits.clone());
            async move {
                server.reset_async().await;
                let by_branch = server
                    .mock_async(|when, then| {
                        when.method("POST")
                            .body_includes("pullRequests(headRefName")
                            .json_body_includes(
                                json!({ "variables": { "h0": schema, "h1": skill } }).to_string(),
                            )
                            .body_excludes("\"h2\"");
                        then.status(200).json_body(b);
                    })
                    .await;
                let by_commit = server
                    .mock_async(|when, then| {
                        when.method("POST").body_includes("associatedPullRequests");
                        then.status(200).json_body(commits);
                    })
                    .await;
                (by_commit, by_branch)
            }
        };
        let (by_commit, by_branch) = mount(branches.clone()).await;
        let got = gh.push_prs("R_1", &pushes, ALL).await.unwrap();
        assert!(got.failed.is_empty() && got.error.is_none(), "{got:?}");
        let pr = |id: u64, number, head: &str, size: (u64, u64, u64)| PushPr {
            event_key: format!("activity:{id}"),
            pr: Some(PrRead {
                number,
                head_oid: head.into(),
                size: Some(gic_core::cache::Size {
                    additions: size.0,
                    deletions: size.1,
                    changed_files: size.2,
                }),
            }),
        };
        let schema_head = "0f95a906f44f80ce4c718d664bc238e4e8cee8b6";
        assert_eq!(
            got.reads,
            [
                pr(1, 14952, schema_head, (4029, 100, 23)),
                pr(
                    2,
                    14960,
                    "810eba8083328420293efab653503c506dd76dc7",
                    (196, 0, 3)
                ),
                pr(3, 14952, schema_head, (4029, 100, 23)),
            ]
        );
        by_commit.assert_calls_async(0).await;
        by_branch.assert_async().await;

        // The commit lookup alone links no wrong PR: with no PR from the
        // branches, #14951 is never the answer.
        let mut no_pr = branches;
        for b in ["b0", "b1"] {
            no_pr["data"]["node"][b] = json!({ "totalCount": 0, "nodes": [] });
        }
        let (by_commit, by_branch) = mount(no_pr).await;
        let got = gh.push_prs("R_1", &pushes, ALL).await.unwrap();
        assert!(got.reads.iter().all(|p| p.pr.is_none()), "{got:?}");
        assert_eq!(got.reads.len(), 3);
        by_commit.assert_async().await;
        by_branch.assert_async().await;
    }

    /// Review of #430: what was read stays, whatever fails after it. A
    /// batch that fails after another is read in halves, and its one
    /// push fails alone. A repo the host no longer shows holds what is
    /// left, at no fault of its own (second review of #430). A rate limit
    /// ends the read and holds or fails no push.
    #[tokio::test]
    async fn a_failed_push_pr_batch_keeps_the_reads_before_it() {
        use gic_core::events::PushToRead;
        let (server, gh) = setup().await;
        let per = gic_github::landed::PUSHES_PER_QUERY;
        let pushes: Vec<PushToRead> = (1..=per as u64 + 1)
            .map(|id| PushToRead {
                event_key: format!("activity:{id}"),
                oid: format!("{id:040x}"),
                branch: "b".into(),
            })
            .collect();
        let first: serde_json::Map<String, Value> = (0..per)
            .map(|i| {
                let none = json!({ "associatedPullRequests": { "nodes": [] } });
                (format!("c{i}"), none)
            })
            .collect();
        let last = format!("activity:{}", per + 1);
        let mount = |second: Answer| {
            let server = &server;
            let first = first.clone();
            async move {
                server.reset_async().await;
                // Branch "b" has no PR (NEX-319).
                server
                    .mock_async(|when, then| {
                        when.method("POST")
                            .body_includes("pullRequests(headRefName");
                        then.status(200).json_body(json!({ "data": { "node": {
                            "b0": { "totalCount": 0, "nodes": [] }
                        } } }));
                    })
                    .await;
                server
                    .mock_async(|when, then| {
                        when.method("POST").json_body_includes(
                            json!({ "variables": { "o0": format!("{:040x}", 1) } }).to_string(),
                        );
                        then.status(200)
                            .json_body(json!({ "data": { "node": first } }));
                    })
                    .await;
                server
                    .mock_async(|when, then| {
                        when.method("POST").json_body_includes(
                            json!({ "variables": { "o0": format!("{:040x}", per + 1) } })
                                .to_string(),
                        );
                        then.and(second);
                    })
                    .await;
            }
        };
        mount(answer(|then| {
            then.status(200).json_body(json!({
                "data": null,
                "errors": [{ "message": "Something went wrong while executing your query." }]
            }))
        }))
        .await;
        let got = gh.push_prs("R_1", &pushes, ALL).await.unwrap();
        assert_eq!(got.reads.len(), per, "the first batch stays");
        assert!(got.reads.iter().all(|p| p.pr.is_none()));
        assert_eq!(got.failed, std::slice::from_ref(&last));
        assert!(got.held.is_empty());
        assert!(got.error.is_some());

        mount(answer(|then| {
            then.status(200)
                .json_body(json!({ "data": { "node": null } }))
        }))
        .await;
        let got = gh.push_prs("R_1", &pushes, ALL).await.unwrap();
        assert_eq!(got.reads.len(), per, "the first batch stays");
        assert!(got.failed.is_empty(), "the repo is gone");
        assert_eq!(got.held, std::slice::from_ref(&last));
        assert!(
            matches!(got.error, Some(gic_core::Error::NotFound { .. })),
            "{:?}",
            got.error
        );

        let reset = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 1_800;
        mount(answer(move |then| {
            then.status(200)
                .header("x-ratelimit-remaining", "0")
                .header("x-ratelimit-reset", reset.to_string())
                .json_body(json!({ "errors": [ { "type": "RATE_LIMITED", "message": "API rate limit exceeded" } ] }))
        }))
        .await;
        let got = gh.push_prs("R_1", &pushes, ALL).await.unwrap();
        assert_eq!(got.reads.len(), per, "the first batch stays");
        assert!(
            got.failed.is_empty() && got.held.is_empty(),
            "no push is at fault"
        );
        assert!(
            matches!(got.error, Some(gic_core::Error::RateLimited { .. })),
            "{:?}",
            got.error
        );
    }

    /// Review of #430: one push that fails each query it is in does not
    /// keep the others unread. The halves cut it out in 7 queries, and it
    /// alone takes a strike. A host that fails each query costs at most
    /// 8: only the 2 pushes that failed alone take a strike, the rest are
    /// held (second review of #430). A server failure the client already
    /// tried again holds every push at once.
    #[tokio::test]
    async fn one_bad_push_is_cut_out_of_its_batch() {
        use gic_core::events::PushToRead;
        let (server, gh) = setup().await;
        let pushes: Vec<PushToRead> = (1..=8u64)
            .map(|id| PushToRead {
                event_key: format!("activity:{id}"),
                oid: format!("{id:040x}"),
                branch: "b".into(),
            })
            .collect();
        let bad = format!("{:040x}", 6);
        let failing = server
            .mock_async(|when, then| {
                when.method("POST").body_includes(bad.as_str());
                then.status(200).json_body(json!({
                    "data": null,
                    "errors": [{ "message": "Something went wrong while executing your query." }]
                }));
            })
            .await;
        // Branch "b" has no PR (NEX-319): asked once per batch read.
        let branch = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("pullRequests(headRefName");
                then.status(200).json_body(json!({ "data": { "node": {
                    "b0": { "totalCount": 0, "nodes": [] }
                } } }));
            })
            .await;
        let rest = server
            .mock_async(|when, then| {
                when.method("POST");
                then.respond_with(|req| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    let n = body["variables"].as_object().unwrap().len() - 1;
                    let node: serde_json::Map<String, Value> = (0..n)
                        .map(|i| {
                            let none = json!({ "associatedPullRequests": { "nodes": [] } });
                            (format!("c{i}"), none)
                        })
                        .collect();
                    HttpMockResponse::builder()
                        .status(200)
                        .body(json!({ "data": { "node": node } }).to_string())
                        .build()
                });
            })
            .await;
        let got = gh.push_prs("R_1", &pushes, ALL).await.unwrap();
        let mut read: Vec<_> = got.reads.iter().map(|p| p.event_key.clone()).collect();
        read.sort();
        let others: Vec<String> = [1, 2, 3, 4, 5, 7, 8]
            .iter()
            .map(|i| format!("activity:{i}"))
            .collect();
        assert_eq!(read, others);
        assert_eq!(got.failed, ["activity:6"]);
        assert_eq!(failing.calls_async().await + rest.calls_async().await, 7);
        assert_eq!(branch.calls_async().await, 7, "one per batch read");

        let many: Vec<PushToRead> = (1..=100u64)
            .map(|id| PushToRead {
                event_key: format!("activity:{id}"),
                oid: format!("{id:040x}"),
                branch: "b".into(),
            })
            .collect();
        let fail_all = |send: Answer| {
            let server = &server;
            let many = &many;
            let gh = &gh;
            async move {
                server.reset_async().await;
                let all = server
                    .mock_async(|when, then| {
                        when.method("POST");
                        then.and(send);
                    })
                    .await;
                let got = gh.push_prs("R_1", many, ALL).await.unwrap();
                assert!(got.reads.is_empty());
                assert_eq!(got.failed.len() + got.held.len(), 100);
                (all.calls_async().await, got.failed.len())
            }
        };
        let query_error = answer(|then| {
            then.status(200).json_body(json!({
                "data": null,
                "errors": [{ "message": "Something went wrong while executing your query." }]
            }))
        });
        assert_eq!(fail_all(query_error).await, (8, 2), "the cap");
        assert_eq!(
            fail_all(answer(|then| then.status(502))).await,
            (3, 0),
            "one query, which the client sends 3 times"
        );
    }

    /// The query filters on the host; runs of other branches are dropped;
    /// merge-queue runs of the branch are kept.
    #[tokio::test]
    async fn runs_are_filtered_and_paged() {
        let (server, gh) = setup().await;
        let run = |id: u64, event: &str, branch: &str| {
            json!({ "conclusion": "success", "created_at": "2026-09-25T07:51:38Z", "event": event,
                    "head_branch": branch, "head_sha": TIP, "id": id, "name": "Lint",
                    "run_attempt": 1, "status": "completed", "workflow_id": 925645 })
        };
        let mock1 = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repositories/212613049/actions/runs")
                    .query_param("event", "push")
                    .query_param("branch", "release/1.0")
                    .query_param("created", ">=2026-09-01")
                    .query_param("page", "2");
                then.status(200)
                    .header("etag", "W/\"r\"")
                    .json_body(json!({ "total_count": 1611, "workflow_runs": [
                        run(1, "push", "release/1.0"), run(2, "push", "other") ] }));
            })
            .await;
        let RunsPage::Page { runs, last, etag } = gh
            .workflow_runs(212_613_049, "push", "release/1.0", "2026-09-01", 2, None)
            .await
            .unwrap()
        else {
            panic!("a page");
        };
        let ids: Vec<u64> = runs.iter().map(|r| r.run_id).collect();
        assert_eq!(ids, [1]);
        assert!(last, "fewer than 100 runs: the last page");
        assert_eq!(etag.as_deref(), Some("W/\"r\""));

        let mock2 = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repositories/212613049/actions/runs")
                    .query_param("event", "merge_group");
                then.status(200)
                    .json_body(json!({ "total_count": 2, "workflow_runs": [
                run(3, "merge_group", "gh-readonly-queue/trunk/pr-1-abc"),
                run(4, "merge_group", "gh-readonly-queue/trunkx/pr-2-abc") ] }));
            })
            .await;
        let RunsPage::Page { runs, .. } = gh
            .workflow_runs(212_613_049, "merge_group", "trunk", "2026-09-01", 1, None)
            .await
            .unwrap()
        else {
            panic!("a page");
        };
        assert_eq!(runs.iter().map(|r| r.run_id).collect::<Vec<_>>(), [3]);
        mock1.assert_async().await;
        mock2.assert_async().await;
    }

    /// A 304 is "not modified"; a malformed answer is an error.
    #[tokio::test]
    async fn runs_answer_304_or_fail_whole() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repositories/5/actions/runs")
                    .header("if-none-match", "W/\"r\"");
                then.status(304);
            })
            .await;
        let got = gh
            .workflow_runs(5, "push", "main", "2026-09-01", 1, Some("W/\"r\"".into()))
            .await
            .unwrap();
        assert_eq!(got, RunsPage::NotModified);
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repositories/6/actions/runs");
                then.status(200).json_body(json!({ "workflow_runs": [
                { "id": 1, "workflow_id": 2, "event": "push", "head_branch": "main", "head_sha": TIP,
                  "status": "completed", "created_at": "soon" } ] }));
            })
            .await;
        let err = gh
            .workflow_runs(6, "push", "main", "2026-09-01", 1, None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("run time"), "{err}");
        mock.assert_async().await;
    }

    /// NEX-152: GitHub's runs list sometimes answers from a copy days or
    /// weeks old (community discussion 206725). Cut from cli/cli on
    /// 2026-10-04: the list now, and the list as it stood on 2026-09-20.
    /// GitHub's old copies cannot be fetched on demand; the second answer
    /// holds what one would. After it, the stored runs, the list's ETag and
    /// its completeness are still those of the first answer.
    #[tokio::test]
    async fn an_old_copy_of_the_runs_list_keeps_the_stored_runs() {
        use gic_core::cache::{Cache, Owner, RepoRecord};
        use gic_core::landed::{RepoLanded, RunsRead};
        let (server, gh) = setup().await;
        let mut copies = Vec::new();
        for (fixture, etag) in [
            ("runs_cli_trunk.json", "W/\"now\""),
            ("runs_cli_trunk_2026_09_20.json", "W/\"old\""),
        ] {
            let path_ = format!("{}/tests/fixtures/{fixture}", env!("CARGO_MANIFEST_DIR"));
            let body: Value =
                serde_json::from_str(&std::fs::read_to_string(path_).unwrap()).unwrap();
            copies.push(
                server
                    .mock_async(|when, then| {
                        when.method("GET")
                            .path("/repositories/212613049/actions/runs");
                        then.status(200)
                            .header("etag", etag)
                            .json_body(body)
                            .up_to_n_times(1);
                    })
                    .await,
            );
        }
        let dir = std::env::temp_dir().join(format!("gic-github-old-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: gic_proto::AccountId {
                host: gic_proto::Host::github_com(),
                user_db_id: 1,
            },
            login: "user1".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        // 2026-10-04T12:00:00Z; the lists reach back to 2026-09-04.
        let now = 1_791_115_200_000;
        let (day, day_ms) = gic_core::landed::utc_day(now - 30 * 86_400_000);
        assert_eq!(day, "2026-09-04");
        let repo = RepoRecord {
            db_id: 212_613_049,
            node_id: "MDEwOlJlcG9zaXRvcnkyMTI2MTMwNDk=".into(),
            full_name: "cli/cli".into(),
            is_private: false,
        };
        cache.record_repo(repo, now).await.unwrap();
        let stored = || {
            cache.call(|c| {
                let runs = c
                    .prepare("SELECT run_id, status, conclusion FROM workflow_runs ORDER BY run_id")
                    .and_then(|mut s| {
                        s.query_map([], |r| {
                            Ok(format!(
                                "{} {} {}",
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, Option<String>>(2)?.unwrap_or_default()
                            ))
                        })?
                        .collect::<Result<Vec<String>, _>>()
                    })
                    .map_err(|e| gic_core::Error::Internal(e.to_string()))?;
                let list = c
                    .query_row(
                        "SELECT push_etag, push_since_ms, runs_full_ms, last_success_ms
                         FROM landed_sync",
                        [],
                        |r| {
                            Ok((
                                r.get::<_, Option<String>>(0)?,
                                r.get::<_, Option<i64>>(1)?,
                                r.get::<_, Option<i64>>(2)?,
                                r.get::<_, Option<i64>>(3)?,
                            ))
                        },
                    )
                    .map_err(|e| gic_core::Error::Internal(e.to_string()))?;
                Ok((runs, list))
            })
        };
        for at in [now, now + 60_000] {
            let RunsPage::Page { runs, last, etag } = gh
                .workflow_runs(212_613_049, "push", "trunk", &day, 1, None)
                .await
                .unwrap()
            else {
                panic!("a page");
            };
            assert!(last);
            let read = |etag| {
                Some(RunsRead {
                    etag,
                    since_ms: Some(day_ms),
                })
            };
            let landed = RepoLanded {
                links: Vec::new(),
                missed: Default::default(),
                repo_db_id: 212_613_049,
                branch: Some("trunk".into()),
                commits: vec![],
                events: vec![],
                runs,
                push: read(etag),
                queue: read(None),
                runs_full: true,
                chain: None,
                releases: None,
                frontier: gic_core::landed::Frontier::Keep,
                chain_below: None,
                reverts: Default::default(),
                sizes: Vec::new(),
                closes: Default::default(),
                run_facts: Default::default(),
                rollups: Default::default(),
                tip: Default::default(),
            };
            cache.record_landed(landed, at, at).await.unwrap();
        }
        let (runs, list) = stored().await.unwrap();
        assert_eq!(
            runs,
            [
                "37031499885 completed success",
                "37031499987 completed success",
                "37031500085 completed success"
            ],
            "only the current answer's runs"
        );
        assert_eq!(
            list,
            (
                Some("W/\"now\"".to_owned()),
                Some(day_ms),
                Some(now),
                Some(now)
            ),
            "the first answer's ETag; complete and synced at the first answer"
        );
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        for copy in &copies {
            copy.assert_async().await;
        }
    }

    /// Shapes cut from neovim/neovim (2026-09-26 and 2026-12-08). Drafts
    /// and releases whose tag is gone are skipped. Page 1 reaches the time
    /// asked for, but holds no release that can start a line (v0.12.5 is a
    /// patch): the read goes on (#879). Page 2 is the last, so the list
    /// holds every release, also those before the time asked for.
    #[tokio::test]
    async fn releases_skip_drafts_and_read_on_past_the_time_asked_for() {
        let (server, gh) = setup().await;
        let page1 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("releases(first")
                    .json_body_includes(json!({ "variables": { "after": null } }).to_string());
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository",
                    "refs": { "totalCount": 63, "nodes": [] },
                    "releases": {
                        "pageInfo": { "hasNextPage": true, "endCursor": "Y3Vyc29y" },
                        "nodes": [
                            { "tagName": "nightly", "isDraft": false, "isPrerelease": true, "isLatest": false,
                              "createdAt": "2026-09-26T01:36:03Z", "publishedAt": "2026-09-26T05:24:26Z",
                              "tagCommit": { "oid": "521eddec7c243a8166609bf1734cb940e9510fc5" } },
                            { "tagName": "v0.13.0", "isDraft": true, "isPrerelease": false, "isLatest": false,
                              "createdAt": "2026-09-20T00:00:00Z", "publishedAt": null, "tagCommit": null },
                            { "tagName": "v0.12.6", "isDraft": false, "isPrerelease": false, "isLatest": false,
                              "createdAt": "2026-09-01T00:00:00Z", "publishedAt": "2026-09-01T00:00:00Z",
                              "tagCommit": null },
                            { "tagName": "v0.12.5", "isDraft": false, "isPrerelease": false, "isLatest": false,
                              "createdAt": "2026-08-23T17:01:55Z", "publishedAt": "2026-08-23T18:27:13Z",
                              "tagCommit": { "oid": "5885a30e1e1225349079e7a1c4a3848aa8e43e42" } }
                        ] }
                } } }));
            })
            .await;
        let page2 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("releases(first")
                    .json_body_includes(json!({ "variables": { "after": "Y3Vyc29y" } }).to_string());
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository",
                    "refs": { "totalCount": 63, "nodes": [] },
                    "releases": {
                        "pageInfo": { "hasNextPage": false, "endCursor": "Y3Vyc29yMg==" },
                        "nodes": [
                            { "tagName": "v0.12.4", "isDraft": false, "isPrerelease": false, "isLatest": false,
                              "createdAt": "2026-07-05T12:07:07Z", "publishedAt": "2026-07-05T13:41:40Z",
                              "tagCommit": { "oid": "68ea43cd0c28af25cd47731308c94fedfcfd1b0b" } },
                            { "tagName": "v0.12.3", "isDraft": false, "isPrerelease": false, "isLatest": false,
                              "createdAt": "2026-06-10T22:12:38Z", "publishedAt": "2026-06-10T22:57:39Z",
                              "tagCommit": { "oid": "35b57441b0bac035dcfc591830e82abc560720b1" } }
                        ] }
                } } }));
            })
            .await;
        // 2026-08-26T00:00:00Z: v0.12.5 is older.
        let from = 1_787_702_400_000;
        let got = gh.tags("R_1", from, &Default::default()).await.unwrap();
        assert_eq!(got.source, TagSource::Releases);
        // The pages ended: whole from the oldest release on.
        assert!(got.whole);
        assert_eq!(got.complete_from_ms, 1_781_129_558_000);
        assert_eq!(
            got.tags[..2],
            [
                Tag {
                    name: "nightly".into(),
                    commit_oid: "521eddec7c243a8166609bf1734cb940e9510fc5".into(),
                    at_ms: 1_790_400_266_000,
                    prerelease: true,
                    latest: false,
                },
                Tag {
                    name: "v0.12.5".into(),
                    commit_oid: "5885a30e1e1225349079e7a1c4a3848aa8e43e42".into(),
                    at_ms: 1_787_509_633_000,
                    prerelease: false,
                    latest: false,
                },
            ]
        );
        let names: Vec<&str> = got.tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["nightly", "v0.12.5", "v0.12.4", "v0.12.3"]);
        page1.assert_async().await;
        page2.assert_async().await;
    }

    /// #1016, cut from rust-random/rand (2026-12-30): `0.10.5` is a tag
    /// with no Release beside a repo of Releases. It is given apart, never
    /// in the list. A tag of an answer that gic cannot read fails the read.
    #[tokio::test]
    async fn a_release_read_names_a_newer_plain_tag() {
        let node = |date: &str| {
            json!({ "data": { "node": {
                "__typename": "Repository",
                "refs": { "totalCount": 181, "nodes": [
                    { "name": "0.10.5", "target": { "__typename": "Commit",
                      "oid": "8833a502d339ae0a6a2be6272d5404a5b6eb8d54", "committedDate": date } },
                    null,
                    { "name": "0.10.4", "target": { "__typename": "Commit",
                      "oid": "c03e547d051fee1e7c8b1217ff04b11bf0ea5138",
                      "committedDate": "2026-11-15T13:51:51Z" } }
                ] },
                "releases": {
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": [
                        { "tagName": "0.10.4", "isDraft": false, "isPrerelease": false, "isLatest": true,
                          "createdAt": "2026-11-15T13:51:51Z", "publishedAt": "2026-11-15T14:01:17Z",
                          "tagCommit": { "oid": "c03e547d051fee1e7c8b1217ff04b11bf0ea5138" } }
                    ] }
            } } })
        };
        for (date, fails) in [("2026-12-09T09:56:11Z", false), ("soon", true)] {
            let (server, gh) = setup().await;
            server
                .mock_async(|when, then| {
                    when.method("POST").body_includes("releases(first");
                    then.status(200).json_body(node(date));
                })
                .await;
            let got = gh.tags("R_1", 0, &Default::default()).await;
            if fails {
                assert!(got.is_err());
                continue;
            }
            let got = got.unwrap();
            let names: Vec<&str> = got.tags.iter().map(|t| t.name.as_str()).collect();
            assert_eq!(names, ["0.10.4"]);
            let bare = got.bare.unwrap();
            assert_eq!(
                (bare.name.as_str(), bare.at_ms),
                ("0.10.5", 1_796_810_171_000)
            );
        }
    }

    /// A release node: tag, prerelease, created, published, commit.
    type Node = (&'static str, bool, &'static str, &'static str, &'static str);

    /// One page of vercel/next.js's releases (#879, 2026-12-08), cut to
    /// the nodes named: the canaries are prereleases between the stable
    /// releases.
    fn next_page(cursor: &str, more: bool, nodes: &[Node]) -> Value {
        let nodes: Vec<Value> = (nodes.iter())
            .map(|(tag, pre, created, published, oid)| {
                json!({ "tagName": tag, "isDraft": false, "isPrerelease": pre, "isLatest": false,
                        "createdAt": created, "publishedAt": published, "tagCommit": { "oid": oid } })
            })
            .collect();
        json!({ "data": { "node": {
            "__typename": "Repository",
            "refs": { "totalCount": 3482, "nodes": [] },
            "releases": {
                "pageInfo": { "hasNextPage": more, "endCursor": cursor },
                "nodes": nodes }
        } } })
    }

    /// #879: the read goes on past the reach until the list holds 6
    /// batches of releases that can start a line: junegunn/fzf's page 1
    /// (2026-12-08), where page 1 reaches the time asked for at once. The
    /// read stops at v0.70.0, its 6th `.0`; patches never count. The
    /// older ones on the page are left out, and the list is whole from
    /// v0.70.0's creation on. tmux/tmux names its releases `3.8`, `3.7c`:
    /// not semver, so each can start a line, and the read takes 7.
    #[tokio::test]
    async fn releases_read_on_until_six_line_starts() {
        let fzf: &[Node] = &[
            (
                "v0.75.0",
                false,
                "2026-11-07T11:59:24Z",
                "2026-11-07T12:03:59Z",
                "c7bf2b8eea25952dd257a466c0afa72faae206fb",
            ),
            (
                "v0.74.5",
                false,
                "2026-10-11T02:35:56Z",
                "2026-10-11T02:39:32Z",
                "c0a193e031f01fb50bf6f7be4381990a3753f7cf",
            ),
            (
                "v0.74.4",
                false,
                "2026-09-12T00:21:16Z",
                "2026-09-12T00:24:35Z",
                "a140afeb4d733cad3c96a56bf6db7e26853b6757",
            ),
            (
                "v0.74.3",
                false,
                "2026-08-17T03:06:47Z",
                "2026-08-17T03:10:34Z",
                "15f64c492a08f0840b81540c7d1de35737448086",
            ),
            (
                "v0.74.2",
                false,
                "2026-08-01T00:12:57Z",
                "2026-08-01T00:17:03Z",
                "3337be9d450cd349e99273a2d3985ceaf5f3753f",
            ),
            (
                "v0.74.1",
                false,
                "2026-07-18T12:50:28Z",
                "2026-07-18T12:54:00Z",
                "eae8d9d27eaeffc777699c01bf8f8b8c071908c1",
            ),
            (
                "v0.74.0",
                false,
                "2026-07-06T13:21:59Z",
                "2026-07-06T13:33:58Z",
                "6765f464a60e39afc20775f54f7ba40896bf1b81",
            ),
            (
                "v0.73.1",
                false,
                "2026-05-25T05:35:21Z",
                "2026-05-25T05:37:25Z",
                "ce4bef75954bebd87e0886435bcf8c6904328ab0",
            ),
            (
                "v0.73.0",
                false,
                "2026-05-23T15:15:45Z",
                "2026-05-23T15:19:24Z",
                "a24deef77bc1b9f1b5293b951288662dc2f7704a",
            ),
            (
                "v0.72.0",
                false,
                "2026-04-26T09:05:07Z",
                "2026-04-26T09:09:58Z",
                "6fefe025461b168eac2546ccba3403b70eb5da16",
            ),
            (
                "v0.71.0",
                false,
                "2026-04-04T05:04:55Z",
                "2026-04-04T05:15:38Z",
                "62899fd74eb4f5a12ca973d30fb356431d68f9c2",
            ),
            (
                "v0.70.0",
                false,
                "2026-03-02T07:56:42Z",
                "2026-03-02T08:02:17Z",
                "eacef5ea6e39c6be3fff4e231fc6d10ba2ff9491",
            ),
            (
                "v0.68.0",
                false,
                "2026-02-20T02:04:01Z",
                "2026-02-20T02:06:47Z",
                "b908f7a0ec6f663604f23ad5096b16479670f9b9",
            ),
            (
                "v0.67.0",
                false,
                "2025-11-16T11:02:53Z",
                "2025-11-16T11:04:23Z",
                "2ab923f3ae04d5e915e5ff4a9cd3bd515bfd1ea5",
            ),
        ];
        let tmux: &[Node] = &[
            (
                "3.8",
                false,
                "2026-10-08T07:14:56Z",
                "2026-09-09T12:55:58Z",
                "7f2a35ad3321f9ba57a1062ca73b1f3ff26aca53",
            ),
            (
                "3.7c",
                false,
                "2026-08-17T12:52:12Z",
                "2026-08-17T12:53:48Z",
                "e476c1230b958df0cb12977517d24b3dc931375b",
            ),
            (
                "3.7b",
                false,
                "2026-07-01T18:57:39Z",
                "2026-07-01T18:58:22Z",
                "e802909de06012a4df6209d55e86487c56223163",
            ),
            (
                "3.7a",
                false,
                "2026-07-01T06:19:21Z",
                "2026-07-01T06:23:26Z",
                "0e418b62d259ce8da8970f75732cc6632ee4c3a0",
            ),
            (
                "3.7",
                false,
                "2026-06-26T17:56:14Z",
                "2026-06-26T18:01:19Z",
                "81f88f8517c9fc5371b56cf117530c6b477c96ac",
            ),
            (
                "3.6b",
                false,
                "2026-05-20T15:39:53Z",
                "2026-05-20T11:23:30Z",
                "0623d1e968423ad0c192e0d8debf1258671063d5",
            ),
            (
                "3.6a",
                false,
                "2025-12-05T05:47:17Z",
                "2025-12-05T05:50:50Z",
                "cc117b5048f77a4842820f8ebbe3a86e5c077224",
            ),
            (
                "3.6",
                false,
                "2025-11-26T08:40:18Z",
                "2025-11-26T08:42:57Z",
                "0dac7fe434d029a4f0b819cba8eb7963df291990",
            ),
            (
                "3.5a",
                false,
                "2024-10-05T06:06:13Z",
                "2024-10-05T06:30:51Z",
                "549c35b06165f6ae023115eb76f83f2cbf945395",
            ),
        ];
        // 2026-11-08T00:00:00Z.
        let from = 1_794_096_000_000;
        for (nodes, last, whole_from) in [
            (fzf, "v0.70.0", 1_772_438_202_000),
            (tmux, "3.6a", 1_764_913_637_000),
        ] {
            let (server, gh) = setup().await;
            let page = server
                .mock_async(|when, then| {
                    when.method("POST")
                        .body_includes("releases(first")
                        .json_body_includes(json!({ "variables": { "after": null } }).to_string());
                    then.status(200)
                        .json_body(next_page("Y3Vyc29y", true, nodes));
                })
                .await;
            let got = gh.tags("R_1", from, &Default::default()).await.unwrap();
            let names: Vec<&str> = got.tags.iter().map(|t| t.name.as_str()).collect();
            let read = nodes.iter().position(|n| n.0 == last).unwrap() + 1;
            let want: Vec<&str> = nodes[..read].iter().map(|n| n.0).collect();
            assert_eq!(names, want);
            assert_eq!(got.complete_from_ms, whole_from, "{last}");
            assert!(!got.whole);
            page.assert_async().await;
        }
    }

    /// #879: the page cap ends the read before 6 line starts: next.js's
    /// canaries fill the pages. The list is whole only from the oldest
    /// release read, and never says there is no older one.
    /// vercel/next.js's pages 1 to 4, cut.
    #[tokio::test]
    async fn the_page_cap_ends_the_read_before_six_line_starts() {
        let (server, gh) = setup().await;
        let cursors = [
            None,
            Some("Y3Vyc29yOnYyOpK0MjAyNi0xMS0wN1QyMzoxNzo0NFrOGhnt5g=="),
            Some("Y3Vyc29yOnYyOpK0MjAyNi0xMC0wNlQxODoyNTo0NFrOGCQpbA=="),
            Some("Y3Vyc29yOnYyOpK0MjAyNi0wOS0wOFQxOTo0Mjo1NFrOFvLejg=="),
        ];
        let nodes: [&[Node]; 4] = [
            &[
                (
                    "v16.6.0-canary.9",
                    true,
                    "2026-12-07T23:17:27Z",
                    "2026-12-07T23:48:45Z",
                    "76b00ad1abe24e73b802a559b8f032f9e8c2c490",
                ),
                (
                    "v16.6.0-canary.8",
                    true,
                    "2026-12-07T16:53:42Z",
                    "2026-12-07T17:24:49Z",
                    "21a9120e65850c564a5b407cfb41bcbf4f3eccba",
                ),
                (
                    "v16.5.0",
                    false,
                    "2026-12-02T14:23:49Z",
                    "2026-12-02T16:19:47Z",
                    "62f94d4a9a8fc30e79a6295413cfeba462ab75ac",
                ),
            ],
            &[
                (
                    "v16.5.0-canary.43",
                    true,
                    "2026-11-06T23:17:30Z",
                    "2026-11-06T23:41:56Z",
                    "260465919052b620d6e77a773df7d5c7068ce812",
                ),
                (
                    "v16.5.0-canary.0",
                    true,
                    "2026-10-06T18:25:44Z",
                    "2026-10-06T18:52:27Z",
                    "d43f2e6f0594e832532d5aade11199a67b08a31e",
                ),
            ],
            &[
                (
                    "v16.4.0",
                    false,
                    "2026-10-06T17:57:47Z",
                    "2026-10-07T10:03:29Z",
                    "e273d5b2e869d0be06c0e86f788e1594f9dd40cf",
                ),
                (
                    "v16.4.0-canary.63",
                    true,
                    "2026-10-06T17:05:42Z",
                    "2026-10-06T17:29:39Z",
                    "c3e76ad9e49ac21d1667e4b8b2b6b3a3348d2975",
                ),
                (
                    "v16.4.0-canary.21",
                    true,
                    "2026-09-08T19:42:54Z",
                    "2026-09-08T20:23:08Z",
                    "74d9f77566203569869fe2160f193ac35126dd1b",
                ),
            ],
            &[
                (
                    "v16.4.0-canary.20",
                    true,
                    "2026-09-07T23:21:53Z",
                    "2026-09-07T23:41:23Z",
                    "969733cfb7014a782464456f048807faff6caa33",
                ),
                (
                    "v16.3.1-canary.4",
                    true,
                    "2026-08-05T23:33:34Z",
                    "2026-08-05T23:59:55Z",
                    "866beee00b99ee252433ac3950f42e8d3a004a6f",
                ),
            ],
        ];
        let mut mocks = Vec::new();
        for (i, (after, nodes)) in cursors.iter().zip(nodes).enumerate() {
            let next = cursors
                .get(i + 1)
                .copied()
                .flatten()
                .unwrap_or("Y3Vyc29yOnYyOpK0MjAyNi0wOC0wNVQyMzozMzozNFrOFc72mg==");
            let body = next_page(next, true, nodes);
            mocks.push(
                server
                    .mock_async(|when, then| {
                        when.method("POST")
                            .body_includes("releases(first")
                            .json_body_includes(
                                json!({ "variables": { "after": after } }).to_string(),
                            );
                        then.status(200).json_body(body);
                    })
                    .await,
            );
        }
        let got = gh
            .tags("R_1", 1_794_096_000_000, &Default::default())
            .await
            .unwrap();
        assert_eq!(got.tags.len(), 10);
        let starts = (got.tags.iter())
            .filter(|t| {
                !t.prerelease && gic_core::release_rhythm::semver(&t.name).is_some_and(|v| v.2 == 0)
            })
            .count();
        assert_eq!(starts, 2, "v16.5.0 and v16.4.0");
        assert!(!got.whole);
        // 2026-08-05T23:33:34Z: the creation of the oldest release read.
        assert_eq!(got.complete_from_ms, 1_785_972_814_000);
        // Four pages, never a fifth (it has no answer here).
        for m in &mocks {
            m.assert_async().await;
        }
    }

    /// #879: a page that fails fails the read: no part of the list comes
    /// back, so nothing stored is replaced.
    #[tokio::test]
    async fn a_failed_page_fails_the_read_of_releases() {
        let (server, gh) = setup().await;
        let c1 = "Y3Vyc29yOnYyOpK0MjAyNi0xMS0wN1QyMzoxNzo0NFrOGhnt5g==";
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("releases(first")
                    .json_body_includes(json!({ "variables": { "after": null } }).to_string());
                then.status(200).json_body(next_page(
                    c1,
                    true,
                    &[
                        (
                            "v16.5.0",
                            false,
                            "2026-12-02T14:23:49Z",
                            "2026-12-02T16:19:47Z",
                            "62f94d4a9a8fc30e79a6295413cfeba462ab75ac",
                        ),
                        (
                            "v16.5.0-canary.44",
                            true,
                            "2026-11-07T23:17:44Z",
                            "2026-11-07T23:41:25Z",
                            "a8856bff36eccc9810ab3569e90ec3fb230f61f1",
                        ),
                    ],
                ));
            })
            .await;
        // Page 2: the release list is missing from the answer.
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("releases(first")
                    .json_body_includes(json!({ "variables": { "after": c1 } }).to_string());
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository", "refs": { "totalCount": 3482, "nodes": [] }, "releases": null
                } } }));
            })
            .await;
        let err = gh
            .tags("R_1", 1_794_096_000_000, &Default::default())
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host);
    }

    /// #879: where releases left the branch, in one query: the tip's oid
    /// goes as `$tip` and `$head` (never the branch name), each tag's ref
    /// and the start of the whole part as variables, never into the
    /// query. A branch point is the tip's commit count less `aheadBy`; a
    /// ref that is gone is `None`. jqlang/jq's live counts (2026-12-08).
    /// When GitHub cannot compare, it sends `"compare": null` with a
    /// `NOT_FOUND` error: the read fails, and the caller keeps what it
    /// stored.
    #[tokio::test]
    async fn branch_points_count_the_branch_commits_each_release_holds() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("compare(headRef: $head)")
                    .body_includes("history(first: 0, until: $until)")
                    .json_body_includes(
                        json!({ "variables": { "id": "R_1", "tip": TIP, "head": TIP,
                            "until": "2025-01-01T00:00:00Z",
                            "t0": "refs/tags/jq-1.8.1", "t1": "refs/tags/gone" } })
                        .to_string(),
                    );
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository",
                    "tip": { "__typename": "Commit",
                             "all": { "totalCount": 2018 }, "before": { "totalCount": 1750 } },
                    "r0": { "compare": { "aheadBy": 179 } },
                    "r1": null
                } } }));
            })
            .await;
        let tags = ["jq-1.8.1", "gone"].map(String::from);
        let got = gh
            .branch_points("R_1", TIP, 1_735_689_600_000, &tags)
            .await
            .unwrap();
        assert_eq!(got.points, [Some(1839), None]);
        assert_eq!(got.until_commits, 1750);
        mock.assert_async().await;

        // GitHub's answer when it cannot resolve the head (2026-12-08).
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("compare(headRef: $head)");
                then.status(200).json_body(json!({
                    "data": { "node": {
                        "__typename": "Repository",
                        "tip": { "__typename": "Commit",
                                 "all": { "totalCount": 2018 }, "before": { "totalCount": 1750 } },
                        "r0": { "compare": null }
                    } },
                    "errors": [{
                        "type": "NOT_FOUND",
                        "path": ["node", "r0", "compare"],
                        "locations": [{ "line": 1, "column": 103 }],
                        "message": format!("Could not resolve head ref '{TIP}'.")
                    }]
                }));
            })
            .await;
        let tags = ["jq-1.8.1".to_owned()];
        assert!(
            gh.branch_points("R_1", TIP, 1_735_689_600_000, &tags)
                .await
                .is_err()
        );
    }

    /// #42: which releases hold a merge commit. cli/cli#15001's merge
    /// commit is behind the release that holds it and behind `trunk`, and
    /// ahead of the release before it (2027-01-02). The names of the tags
    /// are variables, never part of the query.
    #[tokio::test]
    async fn holders_say_which_releases_hold_a_commit() {
        let (server, gh) = setup().await;
        let compare = |status: &str| json!({ "compare": { "status": status } });
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("defaultBranchRef { compare(headRef: $oid) { status } }")
                    .json_body_includes(
                        json!({ "variables": { "id": "R_1", "oid": TIP,
                            "t0": "refs/tags/v2.103.0", "t4": "refs/tags/gone" } })
                        .to_string(),
                    );
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository",
                    "branch": compare("BEHIND"),
                    "r0": compare("AHEAD"), "r1": compare("BEHIND"),
                    "r2": compare("IDENTICAL"), "r3": compare("DIVERGED"), "r4": null
                } } }));
            })
            .await;
        let tags = ["v2.103.0", "v2.104.0", "v2.104.1", "v1.0.1", "gone"].map(String::from);
        let got = gh.holders("R_1", TIP, &tags).await.unwrap();
        assert_eq!(got.default_branch, Some(true));
        let held = [Some(false), Some(true), Some(true), Some(false), None];
        assert_eq!(got.tags, held);
        mock.assert_async().await;

        // A status gic does not know, and a tag with no answer: an error,
        // never "does not hold it".
        for answer in [
            json!({ "__typename": "Repository", "branch": compare("BEHIND"), "r0": compare("NEW") }),
            json!({ "__typename": "Repository", "branch": compare("BEHIND") }),
        ] {
            let (server, gh) = setup().await;
            server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(200)
                        .json_body(json!({ "data": { "node": answer } }));
                })
                .await;
            let tags = ["v1.0.0".to_owned()];
            assert!(gh.holders("R_1", TIP, &tags).await.is_err());
        }
    }

    /// A repo without a published release gives its tags: the commit of a
    /// lightweight tag, the commit an annotated tag points to; a tag of a
    /// tree has none. Pages stop at the first commit before the time.
    #[tokio::test]
    async fn a_repo_without_releases_gives_its_tags() {
        let (server, gh) = setup().await;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("releases(first");
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository", "refs": { "totalCount": 947, "nodes": [] },
                    "releases": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [] }
                } } }));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("TAG_COMMIT_DATE").json_body_includes(json!({ "variables": { "after": null } }).to_string());
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository",
                    "refs": { "pageInfo": { "hasNextPage": true, "endCursor": "MTAw" }, "nodes": [
                        { "name": "v6.18-rc7", "target": { "__typename": "Tag", "target": {
                            "__typename": "Commit", "oid": TIP, "committedDate": "2026-09-20T21:11:04Z" } } },
                        { "name": "tree-tag", "target": { "__typename": "Tag", "target": { "__typename": "Tree" } } },
                        { "name": "v6.18-rc6", "target": { "__typename": "Commit", "oid": PARENT,
                            "committedDate": "2026-09-13T21:10:02Z" } },
                        { "name": "v6.17", "target": { "__typename": "Commit", "oid": GRAND,
                            "committedDate": "2026-08-01T00:00:00Z" } }
                    ] }
                } } }));
            })
            .await;
        let from = 1_787_702_400_000;
        let got = gh.tags("R_1", from, &Default::default()).await.unwrap();
        assert_eq!(got.source, TagSource::Tags);
        assert_eq!(got.complete_from_ms, from);
        let names: Vec<(&str, &str)> = got
            .tags
            .iter()
            .map(|t| (t.name.as_str(), t.commit_oid.as_str()))
            .collect();
        assert_eq!(
            names,
            [("v6.18-rc7", TIP), ("v6.18-rc6", PARENT), ("v6.17", GRAND)]
        );
        assert!(got.tags.iter().all(|t| !t.prerelease));
        assert!(!got.whole, "more pages follow");
        mock1.assert_async().await;
        mock2.assert_async().await;
    }

    /// The pages end before the time asked for: the list holds every
    /// release the repo ever published (#904). Shape from a repo that
    /// publishes only prereleases; they are older than the time, and the
    /// list is still whole.
    #[tokio::test]
    async fn a_list_whose_pages_end_holds_every_release() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("releases(first");
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository",
                    "refs": { "totalCount": 2, "nodes": [] },
                    "releases": {
                        "pageInfo": { "hasNextPage": false, "endCursor": "Y3Vyc29y" },
                        "nodes": [
                            { "tagName": "v0.2.0-beta.1", "isDraft": false, "isPrerelease": true, "isLatest": false,
                              "createdAt": "2026-09-20T00:00:00Z", "publishedAt": "2026-09-20T00:00:00Z",
                              "tagCommit": { "oid": "521eddec7c243a8166609bf1734cb940e9510fc5" } },
                            { "tagName": "v0.1.0-alpha", "isDraft": false, "isPrerelease": false, "isLatest": false,
                              "createdAt": "2026-09-01T00:00:00Z", "publishedAt": "2026-09-01T00:00:00Z",
                              "tagCommit": { "oid": "5885a30e1e1225349079e7a1c4a3848aa8e43e42" } }
                        ] }
                } } }));
            })
            .await;
        let got = gh
            .tags("R_1", 1_787_702_400_000, &Default::default())
            .await
            .unwrap();
        assert_eq!((got.source, got.tags.len()), (TagSource::Releases, 2));
        assert!(got.whole);
        mock.assert_async().await;
    }

    /// GitHub's Latest mark is read (#904, founder 2026-12-05): the
    /// release it marks is stable whatever its name. The page is tmux's
    /// real answer (`gh api`, 2026-12-05): `3.7a` is a stable release, no
    /// flag, and `3.8` is Latest.
    #[tokio::test]
    async fn the_latest_mark_is_read() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("isLatest");
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository",
                    "refs": { "totalCount": 4, "nodes": [] },
                    "releases": {
                        "pageInfo": { "hasNextPage": false, "endCursor": "Y3Vyc29y" },
                        "nodes": [
                            { "createdAt": "2026-10-08T07:14:56Z", "isDraft": false, "isLatest": true,
                              "isPrerelease": false, "publishedAt": "2026-09-09T12:55:58Z",
                              "tagCommit": { "oid": "7f2a35ad3321f9ba57a1062ca73b1f3ff26aca53" }, "tagName": "3.8" },
                            { "createdAt": "2026-08-17T12:52:12Z", "isDraft": false, "isLatest": false,
                              "isPrerelease": false, "publishedAt": "2026-08-17T12:53:48Z",
                              "tagCommit": { "oid": "e476c1230b958df0cb12977517d24b3dc931375b" }, "tagName": "3.7c" },
                            { "createdAt": "2026-07-01T06:19:21Z", "isDraft": false, "isLatest": false,
                              "isPrerelease": false, "publishedAt": "2026-07-01T06:23:26Z",
                              "tagCommit": { "oid": "0e418b62d259ce8da8970f75732cc6632ee4c3a0" }, "tagName": "3.7a" }
                        ] }
                } } }));
            })
            .await;
        let got = gh
            .tags("R_1", 1_782_864_000_000, &Default::default())
            .await
            .unwrap();
        let read: Vec<(&str, bool, bool)> = (got.tags.iter())
            .map(|t| (t.name.as_str(), t.prerelease, t.latest))
            .collect();
        assert_eq!(
            read,
            [
                ("3.8", false, true),
                ("3.7c", false, false),
                ("3.7a", false, false)
            ]
        );
        // None is a prerelease: not by the flag, and not by the name.
        assert!(!got.tags.iter().any(gic_core::landed::is_prerelease));
        mock.assert_async().await;
    }

    /// No release and no tag: "no releases", with no second query.
    #[tokio::test]
    async fn a_repo_with_nothing_to_release_says_so() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({ "data": { "node": {
                    "__typename": "Repository", "refs": { "totalCount": 0, "nodes": [] },
                    "releases": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [] }
                } } }));
            })
            .await;
        let got = gh.tags("R_1", 0, &Default::default()).await.unwrap();
        assert_eq!((got.source, got.tags.len()), (TagSource::None, 0));
        mock.assert_async().await;
    }

    /// The merge base comes from page 2 of the compare, which lists no
    /// files, whichever way round the two commits are. Shape from cli/cli.
    #[tokio::test]
    async fn a_merge_base_comes_from_a_compare_from_the_tip() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(format!("/repositories/212613049/compare/{TIP}...{PARENT}"))
                    .query_param("per_page", "1")
                    .query_param("page", "2");
                then.status(200).json_body(json!({
                "status": "behind", "ahead_by": 0, "behind_by": 22, "total_commits": 0,
                "merge_base_commit": { "sha": PARENT }, "commits": [], "files": [] }));
            })
            .await;
        let base = gh.merge_base(212_613_049, TIP, PARENT).await.unwrap();
        assert_eq!(base, PARENT);
        // Only object IDs reach a path; a base that is not one is an error.
        let err = gh.merge_base(5, TIP, "main/../x").await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Internal);
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(format!("/repositories/6/compare/{TIP}...{GRAND}"));
                then.status(200)
                    .json_body(json!({ "merge_base_commit": { "sha": "nope" } }));
            })
            .await;
        let err = gh.merge_base(6, TIP, GRAND).await.unwrap_err();
        assert!(err.to_string().contains("merge base"), "{err}");
        mock.assert_async().await;
    }
}

mod failure_paths {
    //! NEX-59: the failure paths AGENTS.md lists, each against the real
    //! client: a timeout, malformed JSON, the chunk-counting body cap, a
    //! search whose second page fails, and a conditional GET on 5xx.

    use super::*;

    fn client_with(server: &str, pacing: Pacing) -> GitHub {
        GitHub::new(
            Client::for_local_test(
                &format!("{server}/graphql"),
                SecretString::from(TOKEN.to_owned()),
                pacing,
            )
            .unwrap(),
        )
    }

    /// A host that does not answer in time is a network error that says
    /// so, after the retries.
    #[tokio::test]
    async fn a_slow_answer_times_out() {
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .json_body(page(0, vec![], None))
                    .delay(Duration::from_secs(1));
            })
            .await;
        let gh = client_with(
            &server.base_url(),
            Pacing {
                request_timeout: Duration::from_millis(150),
                ..fast()
            },
        );
        let err = gh.search_prs("q").await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Network);
        assert!(err.to_string().contains("timed out"), "{err}");
        mock.assert_calls_async(3).await;
    }

    /// HTTP 200 with a body that is not JSON fails the call, on GraphQL
    /// and on REST.
    #[tokio::test]
    async fn malformed_json_is_a_host_error() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).body("{\"data\": {\"search\": ");
            })
            .await;
        let err = gh.search_prs("q").await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host);
        assert!(err.to_string().contains("unexpected answer"), "{err}");

        let tip = "a".repeat(40);
        let other = "b".repeat(40);
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(format!("/repositories/5/compare/{tip}...{other}"));
                then.status(200).body("<html>oops</html>");
            })
            .await;
        let err = gh.merge_base(5, &tip, &other).await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host);
        assert!(err.to_string().contains("unexpected answer"), "{err}");
    }

    /// GitHub's gzip answers carry no Content-Length: the cap must count
    /// the chunks as they arrive. A raw server sends a chunked answer
    /// larger than the cap, without Content-Length.
    #[tokio::test]
    async fn a_chunked_answer_over_the_cap_is_refused() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let _ = sock.read(&mut buf);
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n",
            );
            let chunk = vec![b' '; 1024];
            for _ in 0..64 {
                let _ = sock.write_all(format!("{:x}\r\n", chunk.len()).as_bytes());
                let _ = sock.write_all(&chunk);
                let _ = sock.write_all(b"\r\n");
            }
            let _ = sock.write_all(b"0\r\n\r\n");
        });
        let gh = client_with(
            &format!("http://127.0.0.1:{port}"),
            Pacing {
                body_cap: 16 * 1024,
                retries: 0,
                ..fast()
            },
        );
        let err = gh.search_prs("q").await.unwrap_err();
        assert!(
            err.to_string().contains("answer larger than 16 KiB"),
            "{err}"
        );
    }

    /// Page 2 of a search fails after its retries: the whole search fails,
    /// so no partial list can reach the cache or prune a section.
    #[tokio::test]
    async fn a_search_whose_second_page_fails_fails_whole() {
        let (server, gh) = setup().await;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "after": null } }).to_string());
                then.status(200)
                    .json_body(page(2, vec![pr_node(1, json!({}))], Some("c1")));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(json!({ "variables": { "after": "c1" } }).to_string());
                then.status(503);
            })
            .await;
        let err = gh.search_prs("q").await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host);
        mock1.assert_async().await;
        mock2.assert_calls_async(3).await;
    }

    /// A conditional GET is not retried on 5xx: the next poll tries again.
    #[tokio::test]
    async fn a_conditional_get_is_not_retried_on_5xx() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("GET").path("/repositories/5/activity");
                then.status(502);
            })
            .await;
        let err = gh
            .repo_activity(5, None, Some("W/\"e\"".into()))
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host);
        mock.assert_async().await;
    }
}

/// NEX-99: GitHub stops a query at 10 s with HTTP 502 or 504. Sending the
/// same query again cannot help and costs rate-limit points for an hour.
mod query_timeouts {
    use super::*;

    /// A client whose queries count as timed out after 100 ms.
    async fn slow_setup() -> (MockServer, GitHub) {
        let server = MockServer::start_async().await;
        let client = Client::for_local_test(
            &format!("{}/graphql", server.base_url()),
            SecretString::from(TOKEN.to_owned()),
            Pacing {
                query_limit: Duration::from_millis(100),
                ..fast()
            },
        )
        .unwrap();
        (server, GitHub::new(client))
    }

    fn gateway(delay_ms: u64) -> Answer {
        answer(move |then| {
            then.status(502)
                .body("<html>502 Bad Gateway</html>")
                .delay(Duration::from_millis(delay_ms))
        })
    }

    /// Second review of #430: a read of push PRs whose queries GitHub
    /// stops as too slow gives up after 3, not 8: each takes 10 s. No
    /// push failed alone, so none takes a strike; all are held.
    #[tokio::test]
    async fn push_pr_reads_give_up_after_three_timeouts() {
        let (server, gh) = slow_setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.and(gateway(150));
            })
            .await;
        let pushes: Vec<gic_core::events::PushToRead> = (1..=100u64)
            .map(|id| gic_core::events::PushToRead {
                event_key: format!("activity:{id}"),
                oid: format!("{id:040x}"),
                branch: "b".into(),
            })
            .collect();
        let got = gh.push_prs("R_1", &pushes, ALL).await.unwrap();
        assert!(got.reads.is_empty() && got.failed.is_empty());
        assert_eq!(got.held.len(), 100);
        let err = got.error.expect("the last timeout");
        assert!(err.to_string().contains("took too long"), "{err}");
        mock.assert_calls_async(3).await;
    }

    /// The five pushes of `push_prs_bun.json`, and a mock that answers
    /// any of them from it (and their branches from
    /// `push_branch_prs_bun.json`), in the order asked.
    async fn bun_pushes(server: &MockServer) -> Vec<gic_core::events::PushToRead> {
        let commits: Value =
            serde_json::from_str(include_str!("fixtures/push_prs_bun.json")).unwrap();
        let branches: Value =
            serde_json::from_str(include_str!("fixtures/push_branch_prs_bun.json")).unwrap();
        let pushed = [
            (
                "4ac64575accd51420eb4c83bfe2dc8903822ac7b",
                "robobun/86391600/codegen-sources-list",
            ),
            (
                "b62d00014ab191c33533347f75dc79a4a5c725be",
                "robobun/a4c80bea/npmrc-certfile-keyfile",
            ),
            (
                "6e067f36ae76d4ded1dc4bf43f05fa072f996c67",
                "robobun/306902d5/jest-snapshot-cause-instanceof-error",
            ),
            (
                "0d9f82062cfffc841b59d02e9677e5be43b7a7cb",
                "robobun/bbdd64b4/restored-spy-under-fake-timers",
            ),
            (
                "bd765e81b3071e8b225e35df80516821ac7e2fa4",
                "robobun/48cec0f4/preload-stubs-follow-environment",
            ),
        ];
        let mut names: Vec<&str> = pushed.iter().map(|(_, b)| *b).collect();
        names.sort_unstable();
        let by_branch = names
            .iter()
            .enumerate()
            .map(|(i, b)| {
                (
                    (*b).to_owned(),
                    branches["data"]["node"][format!("b{i}")].clone(),
                )
            })
            .collect();
        let by_oid = pushed
            .iter()
            .enumerate()
            .map(|(i, (oid, _))| {
                (
                    (*oid).to_owned(),
                    commits["data"]["node"][format!("c{i}")].clone(),
                )
            })
            .collect();
        // A dropped mock stays on the server.
        let _ = push_answers(server, by_oid, by_branch).await;
        pushed
            .iter()
            .enumerate()
            .map(|(i, (oid, branch))| gic_core::events::PushToRead {
                event_key: format!("activity:{}", i + 1),
                oid: (*oid).into(),
                branch: (*branch).into(),
            })
            .collect()
    }

    /// NEX-358: on oven-sh/bun GitHub took about 0.4 s per commit, and
    /// the first query of 50 pushes timed out in every sync. A query that
    /// times out makes the repo's later queries half its size, also in
    /// the next read: the same query is not sent again. Another repo
    /// keeps the full size. The branches link one push as its head
    /// (NEX-367); the commit query of the other four times out.
    #[tokio::test]
    async fn a_push_pr_query_that_timed_out_is_not_sent_again() {
        let (server, gh) = slow_setup().await;
        // GitHub's own 502 page, after the query ran too long.
        let slow = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "o3": "bd765e81b3071e8b225e35df80516821ac7e2fa4" } })
                        .to_string(),
                );
                then.status(502)
                    .body(include_str!("fixtures/graphql_timeout_502.html"))
                    .delay(Duration::from_millis(150));
            })
            .await;
        let pushes = bun_pushes(&server).await;
        let prs = |got: &gic_core::events::PushPrs| -> Vec<(String, Option<u64>)> {
            got.reads
                .iter()
                .map(|p| (p.event_key.clone(), p.pr.as_ref().map(|p| p.number)))
                .collect()
        };
        let want: Vec<(String, Option<u64>)> = [Some(48320), None, Some(48046), None, Some(48219)]
            .into_iter()
            .enumerate()
            .map(|(i, pr)| (format!("activity:{}", i + 1), pr))
            .collect();
        let got = gh.push_prs("R_kgDOFVKCyQ", &pushes, ALL).await.unwrap();
        assert_eq!(prs(&got), want, "read in halves");
        assert!(got.failed.is_empty() && got.held.is_empty(), "{got:?}");
        slow.assert_calls_async(1).await;

        let got = gh.push_prs("R_kgDOFVKCyQ", &pushes, ALL).await.unwrap();
        assert_eq!(prs(&got), want);
        assert!(got.error.is_none(), "{got:?}");
        slow.assert_calls_async(1).await;

        gh.push_prs("R_2", &pushes, ALL).await.unwrap();
        slow.assert_calls_async(2).await;
    }

    /// NEX-358: a read of push PRs starts no query once it has spent its
    /// budget, but always its first. The pushes it did not reach are in
    /// no list: nothing is stored for them, and no hold or strike keeps
    /// them from the next read. A query that timed out spends the budget;
    /// the next read asks for half as many.
    #[tokio::test]
    async fn a_push_pr_read_stops_at_its_budget() {
        let (server, gh) = slow_setup().await;
        let per = gic_github::landed::PUSHES_PER_QUERY as u64;
        let slow = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { format!("o{}", per - 1): format!("{per:040x}") } })
                        .to_string(),
                );
                then.and(gateway(150));
            })
            .await;
        let branch = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("pullRequests(headRefName");
                then.status(200).json_body(json!({ "data": { "node": {
                    "b0": { "totalCount": 0, "nodes": [] }
                } } }));
            })
            .await;
        let rest = server
            .mock_async(|when, then| {
                when.method("POST");
                then.respond_with(|req| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    let n = body["variables"].as_object().unwrap().len() - 1;
                    let node: serde_json::Map<String, Value> = (0..n)
                        .map(|i| {
                            let none = json!({ "associatedPullRequests": { "nodes": [] } });
                            (format!("c{i}"), none)
                        })
                        .collect();
                    HttpMockResponse::builder()
                        .status(200)
                        .body(json!({ "data": { "node": node } }).to_string())
                        .build()
                });
            })
            .await;
        let pushes: Vec<gic_core::events::PushToRead> = (1..=per + 10)
            .map(|id| gic_core::events::PushToRead {
                event_key: format!("activity:{id}"),
                oid: format!("{id:040x}"),
                branch: "b".into(),
            })
            .collect();
        let got = gh.push_prs("R_1", &pushes, Duration::ZERO).await.unwrap();
        assert!(
            got.reads.is_empty() && got.failed.is_empty() && got.held.is_empty(),
            "{got:?}"
        );
        assert!(
            got.error
                .expect("the timeout")
                .to_string()
                .contains("took too long")
        );
        slow.assert_calls_async(1).await;
        rest.assert_calls_async(0).await;

        let got = gh.push_prs("R_1", &pushes, Duration::ZERO).await.unwrap();
        let read: Vec<String> = got.reads.iter().map(|p| p.event_key.clone()).collect();
        let first: Vec<String> = (1..=per / 2).map(|i| format!("activity:{i}")).collect();
        assert_eq!(read, first, "one batch, of half the size");
        assert!(got.failed.is_empty() && got.held.is_empty() && got.error.is_none());
        slow.assert_calls_async(1).await;
        rest.assert_calls_async(1).await;
        // Each read asks the branch first (NEX-367).
        branch.assert_calls_async(2).await;
    }

    #[tokio::test]
    async fn a_timed_out_query_is_not_sent_again_but_a_quick_502_is() {
        let (server, gh) = slow_setup().await;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST");
                then.and(gateway(150));
            })
            .await;
        let err = gh.search_prs("q").await.unwrap_err();
        assert!(err.to_string().contains("took too long"), "{err}");

        // A quick 502 is a passing fault: retried as before.
        let (server, gh) = slow_setup().await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST");
                then.and(gateway(0));
            })
            .await;
        let err = gh.search_prs("q").await.unwrap_err();
        assert!(err.to_string().contains("HTTP 502"), "{err}");
        mock1.assert_calls_async(3).await;
        mock2.assert_calls_async(3).await;
    }

    /// Pages of 25; a page that times out is read again from the same
    /// cursor with half as many PRs, and the next pages keep that size
    /// (`page_size` has the rule of when it grows back).
    #[tokio::test]
    async fn a_page_that_times_out_is_read_again_smaller() {
        let (server, gh) = slow_setup().await;
        let asked = |first: u64, after: Option<&str>| {
            json!({ "variables": { "first": first, "after": after } }).to_string()
        };
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(asked(25, None));
                then.status(200)
                    .json_body(page(3, vec![pr_node(1, json!({}))], Some("c1")));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(asked(25, Some("c1")));
                then.and(gateway(150));
            })
            .await;
        let mock3 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(asked(12, Some("c1")));
                then.status(200)
                    .json_body(page(3, vec![pr_node(2, json!({}))], Some("c2")));
            })
            .await;
        let mock4 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(asked(12, Some("c2")));
                then.status(200)
                    .json_body(page(3, vec![pr_node(3, json!({}))], None));
            })
            .await;
        let r = gh.search_prs("q").await.unwrap();
        assert_eq!(
            r.prs.iter().map(|p| p.number).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert!(r.complete);
        mock1.assert_async().await;
        mock2.assert_async().await;
        mock3.assert_async().await;
        mock4.assert_async().await;
    }

    /// NEX-169: a small first page that times out is read again at the
    /// smallest size, from the same cursor. Later pages halve from their
    /// own size: 10 once made every page 6.
    #[tokio::test]
    async fn a_small_first_page_that_times_out_is_read_again_smaller() {
        let (server, gh) = slow_setup().await;
        let asked = |first: u64, after: Option<&str>| {
            json!({ "variables": { "first": first, "after": after } }).to_string()
        };
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(asked(10, None));
                then.and(gateway(150));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(asked(6, None));
                then.status(200)
                    .json_body(page(2, vec![pr_node(1, json!({}))], Some("c1")));
            })
            .await;
        let mock3 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(asked(12, Some("c1")));
                then.status(200)
                    .json_body(page(2, vec![pr_node(2, json!({}))], None));
            })
            .await;
        let paging = gic_core::provider::Paging {
            first: Some(10),
            pages: None,
            each: None,
        };
        let r = gh.search_prs_paged("q", paging).await.unwrap();
        assert_eq!(r.prs.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2]);
        assert!(r.complete);
        mock1.assert_async().await;
        mock2.assert_async().await;
        mock3.assert_async().await;
    }

    /// The head of cli/cli#14356 and twenty of its files, as
    /// `blobs_at_cli_twenty.json` reads them (NEX-365).
    const TWENTY_AT: &str = "10d0a4591217edf0fb74d8a73c393645b87c6c17";
    const TWENTY: [&str; 20] = [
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

    /// The twenty files by path, and GitHub's real answer for them.
    fn twenty() -> (Vec<gic_core::xray::version_diff::BlobAt>, Value) {
        let at = TWENTY
            .iter()
            .map(|path| gic_core::xray::version_diff::BlobAt {
                oid: None,
                commit: TWENTY_AT.into(),
                path: (*path).into(),
            })
            .collect();
        let answer =
            serde_json::from_str(include_str!("fixtures/blobs_at_cli_twenty.json")).unwrap();
        (at, answer)
    }

    fn twenty_expression(i: usize) -> String {
        format!("{TWENTY_AT}^{{tree}}:{}", TWENTY[i])
    }

    /// The answer's blobs `from..from + n`, as the answer to a query of
    /// those `n`.
    fn twenty_part(answer: &Value, from: usize, n: usize) -> Value {
        let repo = &answer["data"]["repository"];
        let part: serde_json::Map<String, Value> = (0..n)
            .map(|i| (format!("b{i}"), repo[format!("b{}", from + i)].clone()))
            .collect();
        json!({ "data": { "repository": part } })
    }

    /// NEX-365: twenty blobs go in one query. GitHub stops it as too
    /// slow: the read sends the two halves, in order, and gets each blob
    /// at its place. The next read of the repo sends halves at once.
    #[tokio::test]
    async fn blob_reads_halve_after_a_timeout_and_keep_the_half() {
        use gic_core::diff::Blob;
        use gic_core::xray::version_diff::Fetched;
        let (server, gh) = slow_setup().await;
        let (at, answer) = twenty();
        let whole = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("$e19");
                then.and(gateway(150));
            })
            .await;
        let mut halves = Vec::new();
        for from in [0, 10] {
            let part = twenty_part(&answer, from, 10);
            halves.push(
                server
                    .mock_async(|when, then| {
                        when.method("POST").json_body_includes(
                            json!({ "variables": { "e0": twenty_expression(from), "e9": twenty_expression(from + 9) } })
                                .to_string(),
                        );
                        then.status(200).json_body(part);
                    })
                    .await,
            );
        }
        let texts: Vec<Fetched> = (0..20)
            .map(|i| {
                let text = answer["data"]["repository"][format!("b{i}")]["text"]
                    .as_str()
                    .unwrap();
                Fetched::Blob(Blob::Text(text.into()))
            })
            .collect();
        assert_eq!(gh.blobs_at("cli/cli", &at).await.unwrap(), texts);
        assert_eq!(gh.blobs_at("cli/cli", &at).await.unwrap(), texts);
        whole.assert_calls_async(1).await;
        for half in &halves {
            half.assert_calls_async(2).await;
        }
    }

    /// A blob read whose queries GitHub stops as too slow gives up after
    /// three (20, 10 and 5 blobs): each takes 10 s.
    #[tokio::test]
    async fn blob_reads_give_up_after_three_timeouts() {
        let (server, gh) = slow_setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.and(gateway(150));
            })
            .await;
        let (at, _) = twenty();
        let err = gh.blobs_at("cli/cli", &at).await.unwrap_err();
        assert!(err.to_string().contains("took too long"), "{err}");
        mock.assert_calls_async(3).await;
    }

    /// An answer that lacks a blob it was asked for fails the read: the
    /// blob is not known, never missing, and no directory is read for
    /// it.
    #[tokio::test]
    async fn an_answer_without_an_asked_blob_fails_the_read() {
        let (server, gh) = setup().await;
        let (at, mut answer) = twenty();
        answer["data"]["repository"]
            .as_object_mut()
            .unwrap()
            .remove("b7");
        let blobs = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("byteSize");
                then.status(200).json_body(answer);
            })
            .await;
        let entries = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("entries");
                then.status(200)
                    .json_body(json!({ "data": { "repository": { "t0": { "entries": [] } } } }));
            })
            .await;
        let err = gh.blobs_at("cli/cli", &at).await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host);
        assert!(err.to_string().contains("lacks a blob"), "{err}");
        blobs.assert_async().await;
        entries.assert_calls_async(0).await;
    }
}

/// NEX-99: a batch of waiting-workflow reads that GitHub stops at its
/// resource limits is read again in halves; one PR that still asks too
/// much is left out.
mod waiting_limits {
    use super::*;

    fn limited() -> Answer {
        answer(|then| {
            then.status(200).json_body(json!({
                "data": { "nodes": [] },
                "errors": [ { "type": "RESOURCE_LIMITS_EXCEEDED",
                              "path": ["nodes", 1, "commits", "nodes", 0, "commit", "checkSuites", "nodes", 0, "checkRuns"],
                              "message": "Resource limits for this query exceeded." } ]
            }))
        })
    }

    fn pr(id: &str) -> Value {
        json!({ "__typename": "PullRequest", "id": id, "headRefOid": "a".repeat(40),
                "commits": { "nodes": [ { "commit": { "oid": "a".repeat(40),
                    "statusCheckRollup": { "state": "SUCCESS" },
                    "checkSuites": { "totalCount": 1, "nodes": [
                        { "conclusion": "ACTION_REQUIRED", "checkRuns": { "totalCount": 0 } } ] } } } ] } })
    }

    /// The part of a request's JSON body that asks for `ids`.
    fn asked(ids: &[&str]) -> String {
        json!({ "variables": { "ids": ids } }).to_string()
    }

    #[tokio::test]
    async fn a_batch_that_asks_too_much_is_read_in_halves() {
        let (server, gh) = setup().await;
        let mut mocks = Vec::new();
        for (ids, send) in [
            (vec!["A", "B", "C", "D"], limited()),
            (vec!["C", "D"], limited()),
            (vec!["C"], limited()),
            (
                vec!["A", "B"],
                answer(|then| {
                    then.status(200)
                        .json_body(json!({ "data": { "nodes": [pr("A"), pr("B")] } }))
                }),
            ),
            (
                vec!["D"],
                answer(|then| {
                    then.status(200)
                        .json_body(json!({ "data": { "nodes": [pr("D")] } }))
                }),
            ),
        ] {
            mocks.push(
                server
                    .mock_async(|when, then| {
                        when.method("POST").json_body_includes(asked(&ids));
                        then.and(send);
                    })
                    .await,
            );
        }
        let ids: Vec<String> = ["A", "B", "C", "D"].map(String::from).to_vec();
        let answer = gh.waiting_workflows(&ids).await.unwrap();
        assert_eq!(answer.uncounted, ["C"], "not asked again");
        let mut got: Vec<(String, Option<u64>)> = answer
            .reads
            .into_iter()
            .map(|w| (w.node_id, w.waiting))
            .collect();
        got.sort();
        let one = |id: &str| (id.to_owned(), Some(1));
        assert_eq!(got, [one("A"), one("B"), one("D")], "C is not counted");
        for mock in &mocks {
            mock.assert_async().await;
        }
    }

    /// #658 review: a PR that GitHub stops as too slow, also asked alone,
    /// is left out and stays due: the host may be slow now. The second one
    /// ends the read, with what came before: each takes 10 s.
    #[tokio::test]
    async fn a_pr_that_times_out_alone_stays_due() {
        let server = MockServer::start_async().await;
        let client = Client::for_local_test(
            &format!("{}/graphql", server.base_url()),
            SecretString::from(TOKEN.to_owned()),
            Pacing {
                query_limit: Duration::ZERO,
                ..fast()
            },
        )
        .unwrap();
        let gh = GitHub::new(client);
        let slow = || answer(|then| then.status(504));
        let of = |ids: &[&str]| {
            let nodes: Vec<Value> = ids.iter().map(|id| pr(id)).collect();
            answer(move |then| {
                then.status(200)
                    .json_body(json!({ "data": { "nodes": nodes } }))
            })
        };
        let mut mocks = Vec::new();
        for (ids, send) in [
            (vec!["A", "B"], slow()),
            (vec!["A"], slow()),
            (vec!["B"], of(&["B"])),
            (vec!["C", "D", "E", "F"], slow()),
            (vec!["C", "D"], of(&["C", "D"])),
            (vec!["E", "F"], slow()),
            (vec!["E"], slow()),
            (vec!["F"], slow()),
        ] {
            mocks.push(
                server
                    .mock_async(|when, then| {
                        when.method("POST").json_body_includes(asked(&ids));
                        then.and(send);
                    })
                    .await,
            );
        }
        let read = async |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
            let got = gh.waiting_workflows(&ids).await.unwrap();
            let reads: Vec<String> = got.reads.into_iter().map(|w| w.node_id).collect();
            (reads, got.uncounted, got.timeouts.len())
        };
        assert_eq!(read(&["A", "B"]).await, (vec!["B".into()], vec![], 1));
        let (reads, uncounted, timeouts) = read(&["C", "D", "E", "F"]).await;
        assert_eq!(reads, ["C", "D"]);
        assert!(uncounted.is_empty());
        assert_eq!(timeouts, 2);
        for mock in &mocks {
            mock.assert_async().await;
        }
    }

    /// NEX-143: an SSO-hidden PR (`null`, FORBIDDEN, `saml_failure`) is
    /// left out and the rest of the batch is read: before, the denial made
    /// the whole read an `Auth` error that stopped the sync. A gone PR is
    /// read apart in halves and left out too.
    #[tokio::test]
    async fn a_hidden_or_gone_pr_is_left_out_and_the_rest_are_read() {
        let (server, gh) = setup().await;
        let hidden = json!({ "type": "FORBIDDEN", "path": ["nodes", 1],
                             "extensions": { "saml_failure": true },
                             "message": "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization." });
        let gone = |at: usize| {
            json!({ "type": "NOT_FOUND", "path": ["nodes", at],
                    "message": "Could not resolve to a node with the global id of 'C'" })
        };
        for (ids, answer) in [
            (
                vec!["A", "B", "C"],
                json!({ "data": { "nodes": [pr("A"), Value::Null, Value::Null] },
                        "errors": [hidden.clone(), gone(2)] }),
            ),
            (vec!["A"], json!({ "data": { "nodes": [pr("A")] } })),
            (
                vec!["B", "C"],
                json!({ "data": { "nodes": [Value::Null, Value::Null] },
                        "errors": [{ "type": "FORBIDDEN", "path": ["nodes", 0],
                                     "extensions": { "saml_failure": true },
                                     "message": hidden["message"] }, gone(1)] }),
            ),
            (
                vec!["B"],
                json!({ "data": { "nodes": [Value::Null] },
                        "errors": [{ "type": "FORBIDDEN", "path": ["nodes", 0],
                                     "extensions": { "saml_failure": true },
                                     "message": hidden["message"] }] }),
            ),
            (
                vec!["C"],
                json!({ "data": { "nodes": [Value::Null] }, "errors": [gone(0)] }),
            ),
        ] {
            server
                .mock_async(|when, then| {
                    when.method("POST").json_body_includes(asked(&ids));
                    then.status(200).json_body(answer);
                })
                .await;
        }
        let ids: Vec<String> = ["A", "B", "C"].map(String::from).to_vec();
        let answer = gh.waiting_workflows(&ids).await.unwrap();
        assert_eq!(answer.uncounted, ["C"], "gone, not hidden");
        let got: Vec<(String, Option<u64>)> = answer
            .reads
            .into_iter()
            .map(|w| (w.node_id, w.waiting))
            .collect();
        assert_eq!(got, [("A".to_owned(), Some(1))]);
    }

    /// NEX-143 review: a hidden PR and a batch that asks too much, the
    /// denial first. The batch is split, not refused: before, the denial
    /// named the error (`Auth`) and stopped the sync.
    #[tokio::test]
    async fn a_hidden_pr_in_a_costly_batch_still_splits_it() {
        let (server, gh) = setup().await;
        for (ids, answer) in [
            (
                vec!["A", "B"],
                json!({ "data": { "nodes": [Value::Null, Value::Null] },
                        "errors": [
                            { "type": "FORBIDDEN", "path": ["nodes", 1],
                              "extensions": { "saml_failure": true },
                              "message": "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization." },
                            { "type": "RESOURCE_LIMITS_EXCEEDED",
                              "path": ["nodes", 0, "commits", "nodes", 0, "commit", "checkSuites"],
                              "message": "Resource limits for this query exceeded." } ] }),
            ),
            (vec!["A"], json!({ "data": { "nodes": [pr("A")] } })),
            (
                vec!["B"],
                json!({ "data": { "nodes": [Value::Null] },
                        "errors": [{ "type": "FORBIDDEN", "path": ["nodes", 0],
                                     "extensions": { "saml_failure": true },
                                     "message": "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization." }] }),
            ),
        ] {
            server
                .mock_async(|when, then| {
                    when.method("POST").json_body_includes(asked(&ids));
                    then.status(200).json_body(answer);
                })
                .await;
        }
        let ids: Vec<String> = ["A", "B"].map(String::from).to_vec();
        let got: Vec<String> = gh
            .waiting_workflows(&ids)
            .await
            .unwrap()
            .reads
            .into_iter()
            .map(|w| w.node_id)
            .collect();
        assert_eq!(got, ["A"]);
    }
}

/// NEX-100: PR states by node ID. GitHub answers a PR that is gone with
/// `null` and a `NOT_FOUND` that names its place (the shape saved from
/// cli/cli, 2026-11-24): it is `None`, and the rest come in the same
/// request (#661).
mod pr_states {
    use super::*;
    use gic_proto::PrState;

    /// The part of a request's JSON body that asks for `ids`.
    fn asked(ids: &[&str]) -> String {
        json!({ "variables": { "ids": ids } }).to_string()
    }

    fn node(id: &str, state: &str) -> Value {
        json!({ "__typename": "PullRequest", "id": id, "state": state })
    }

    fn not_found(at: usize) -> Value {
        json!({ "type": "NOT_FOUND", "path": ["nodes", at],
                "locations": [ { "line": 1, "column": 20 } ],
                "message": "Could not resolve to a node with the global id of 'X'." })
    }

    #[tokio::test]
    async fn gone_prs_are_none_and_the_rest_are_read_in_one_request() {
        let (server, gh) = setup().await;
        // 100 PRs, half of them gone.
        let ids: Vec<String> = (0..100).map(|i| format!("PR_{i}")).collect();
        let nodes: Vec<Value> = (0..100)
            .map(|i| match i % 2 {
                0 => node(&format!("PR_{i}"), "MERGED"),
                _ => Value::Null,
            })
            .collect();
        let errors: Vec<Value> = (0..100).filter(|i| i % 2 == 1).map(not_found).collect();
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .json_body(json!({ "data": { "nodes": nodes }, "errors": errors }));
            })
            .await;
        let got = gh.pr_states(&ids).await.unwrap();
        mock.assert_calls_async(1).await;
        assert_eq!(got.len(), 100);
        for (i, id) in ids.iter().enumerate() {
            let want = (i % 2 == 0).then_some(PrState::Merged);
            assert!(got.contains(&(id.clone(), want)), "{id}");
        }
    }

    /// Another error beside a gone PR fails the batch: no part of it is
    /// taken for the whole. A rate limit wins, wherever it is.
    #[tokio::test]
    async fn an_error_beside_a_gone_pr_fails_the_batch() {
        let limit = json!({ "type": "RATE_LIMITED", "message": "API rate limit exceeded" });
        let down = json!({ "type": "SERVICE_UNAVAILABLE", "path": ["nodes", 0], "message": "x" });
        // A NOT_FOUND that names no node of the batch is not a gone PR.
        let elsewhere = json!({ "type": "NOT_FOUND", "path": ["viewer"], "message": "x" });
        for (errors, code) in [
            (
                vec![not_found(1), down.clone(), limit],
                gic_core::ErrorCode::RateLimited,
            ),
            (vec![not_found(1), down], gic_core::ErrorCode::Host),
            (vec![not_found(1), elsewhere], gic_core::ErrorCode::NotFound),
        ] {
            let (server, gh) = setup().await;
            server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(200).json_body(json!({
                        "data": { "nodes": [node("A", "MERGED"), Value::Null] },
                        "errors": errors,
                    }));
                })
                .await;
            let ids = ["A".to_owned(), "B".to_owned()];
            let err = gh.pr_states(&ids).await.unwrap_err();
            assert_eq!(err.code(), code, "{err:?}");
        }
    }

    /// NEX-140: a PR an organization hides from the token (SAML SSO) gets
    /// `null` and a `FORBIDDEN` error; the rest of the batch is read. The
    /// hidden PR is left out: its state is not known, it is not gone.
    #[tokio::test]
    async fn a_pr_sso_hides_is_left_out_and_the_rest_are_read() {
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(asked(&["A", "B"]));
                then.status(200).header("x-github-sso",
                        "required; url=https://github.com/orgs/acme/sso?authorization_request=A1").json_body(json!({
                        "data": { "nodes": [node("A", "CLOSED"), Value::Null] },
                        "errors": [ { "type": "FORBIDDEN", "path": ["nodes", 1],
                                      "extensions": { "saml_failure": true },
                                      "locations": [ { "line": 2, "column": 3 } ],
                                      "message": "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization." } ]
                    }));
            })
            .await;
        let got = gh
            .pr_states(&["A".to_owned(), "B".to_owned()])
            .await
            .unwrap();
        assert_eq!(got, [("A".to_owned(), Some(PrState::Closed))]);
        mock.assert_async().await;
    }

    /// A rate limit after a gone node in one answer is a rate limit
    /// (review of #655): the batch is not read in halves, and the caller
    /// holds the account. The same of issues' states, and after a denial.
    #[tokio::test]
    async fn a_rate_limit_behind_another_error_is_one() {
        let limit = json!({ "type": "RATE_LIMITED", "message": "API rate limit exceeded" });
        let gone = json!({ "type": "NOT_FOUND", "path": ["nodes", 0],
            "message": "Could not resolve to a node with the global id of 'A'" });
        let sso = json!({ "type": "FORBIDDEN", "path": ["nodes", 0],
            "extensions": { "saml_failure": true },
            "message": "Resource protected by organization SAML enforcement." });
        for first in [gone, sso] {
            let (server, gh) = setup().await;
            let errors = [first, limit.clone()];
            let mock = server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(200).json_body(json!({
                        "data": { "nodes": [null, null] }, "errors": errors }));
                })
                .await;
            let ids = ["A".to_owned(), "B".to_owned()];
            let pr = gh.pr_states(&ids).await.unwrap_err();
            let issue = gh.issue_states(7, &ids).await.unwrap_err();
            assert_eq!(pr.code(), ErrorCode::RateLimited);
            assert_eq!(issue.code(), ErrorCode::RateLimited);
            assert_eq!(mock.calls_async().await, 2, "one request each");
        }
    }

    /// NEX-140: a hidden PR before a gone one in one batch, in one
    /// request: the gone PR is `None`, the hidden one left out.
    #[tokio::test]
    async fn a_batch_with_a_hidden_and_a_gone_pr_is_read_whole() {
        let (server, gh) = setup().await;
        let hidden = json!({ "type": "FORBIDDEN", "path": ["nodes", 0],
            "extensions": { "saml_failure": true },
            "message": "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization." });
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(asked(&["A", "B", "C"]));
                then.status(200).json_body(json!({
                    "data": { "nodes": [Value::Null, Value::Null, node("C", "OPEN")] },
                    "errors": [hidden, not_found(1)],
                }));
            })
            .await;
        let ids: Vec<String> = ["A", "B", "C"].map(String::from).to_vec();
        let mut got = gh.pr_states(&ids).await.unwrap();
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            [
                ("B".to_owned(), None),
                ("C".to_owned(), Some(PrState::Open)),
            ]
        );
        mock.assert_async().await;
    }

    /// Any other failure fails the read: nothing is guessed.
    #[tokio::test]
    async fn a_rate_limit_fails_the_read() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({
                    "data": null,
                    "errors": [ { "type": "RATE_LIMITED", "message": "API rate limit exceeded" } ]
                }));
            })
            .await;
        let err = gh.pr_states(&["A".to_owned()]).await.unwrap_err();
        assert_eq!(err.code(), gic_core::ErrorCode::RateLimited);
    }
}

/// NEX-31: a job's log comes through a signed link on another host. The
/// token never goes there, only allowed hosts are read, the link never
/// shows in an error, and a big log is read from its end.
mod job_logs {
    use super::*;

    const LINK: &str = "/blob/job-logs.txt?sig=secret-signature";

    /// Log storage that answers ranges as Azure does: 206 with
    /// `Content-Range: bytes a-b/total`.
    fn storage(log: Vec<u8>) -> Answer {
        answer(move |then| {
            let log = log.clone();
            then.respond_with(move |req| {
                let total = log.len();
                let range = req
                    .headers()
                    .get("range")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("bytes="))
                    .and_then(|v| v.split_once('-'))
                    .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)));
                let response = HttpMockResponse::builder();
                match range {
                    Some((a, b)) if a < total => {
                        let b = b.min(total - 1);
                        response
                            .status(206)
                            .header("content-range", format!("bytes {a}-{b}/{total}"))
                            .body(log[a..=b].to_vec())
                    }
                    _ => response.status(200).body(log.clone()),
                }
                .build()
            })
        })
    }

    async fn client(window: usize) -> (MockServer, Client) {
        let server = MockServer::start_async().await;
        let client = Client::for_local_test(
            &format!("{}/graphql", server.base_url()),
            SecretString::from(TOKEN.to_owned()),
            Pacing {
                log_window: window,
                ..fast()
            },
        )
        .unwrap();
        (server, client)
    }

    /// GitHub's answer for the job's log: a redirect to `location`. GitHub
    /// gets the token.
    async fn link_to<'a>(server: &'a MockServer, location: &str) -> Mock<'a> {
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/jobs/7/logs")
                    .header_exists("authorization");
                then.status(302).header("location", location);
            })
            .await
    }

    fn log(n: usize) -> Vec<u8> {
        (0..n).map(|i| b'a' + (i % 26) as u8).collect()
    }

    #[tokio::test]
    async fn a_small_log_is_read_whole_without_the_token() {
        let (server, client) = client(1024).await;
        let api = link_to(&server, &format!("{}{LINK}", server.base_url())).await;
        // The log storage never gets the token.
        let blob = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/blob/job-logs.txt")
                    .header_missing("authorization")
                    .header_missing("x-github-next-global-id");
                then.and(storage(log(100)));
            })
            .await;
        let got = client.job_log("o/r", 7).await.unwrap();
        assert_eq!((got.bytes, got.total, got.start), (log(100), 100, 0));
        api.assert_async().await;
        blob.assert_async().await;
    }

    #[tokio::test]
    async fn a_big_log_is_read_from_its_end() {
        let (server, client) = client(64).await;
        link_to(&server, &format!("{}{LINK}", server.base_url())).await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/blob/job-logs.txt");
                then.and(storage(log(200)));
            })
            .await;
        let got = client.job_log("o/r", 7).await.unwrap();
        assert_eq!(got.total, 200);
        assert_eq!(got.start, 136);
        assert_eq!(got.bytes, log(200)[136..].to_vec());
    }

    fn part(range: &str, bytes: Vec<u8>) -> HttpMockResponse {
        HttpMockResponse::builder()
            .status(206)
            .header("content-range", range)
            .body(bytes)
            .build()
    }

    /// The log read through storage that sends `answers` in turn (#415),
    /// and the ranges gic asked for.
    async fn read(
        window: usize,
        answers: Vec<HttpMockResponse>,
    ) -> (gic_core::Result<gic_core::ci::JobLog>, Vec<String>) {
        let (server, client) = client(window).await;
        link_to(&server, &format!("{}{LINK}", server.base_url())).await;
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let ranges = std::sync::Arc::clone(&asked);
        server
            .mock_async(|when, then| {
                when.method("GET").path("/blob/job-logs.txt");
                let count = std::sync::atomic::AtomicUsize::new(0);
                then.respond_with(move |req| {
                    if let Some(range) = req.headers().get("range") {
                        ranges
                            .lock()
                            .unwrap()
                            .push(range.to_str().unwrap().to_owned());
                    }
                    let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    answers[n.min(answers.len() - 1)].clone()
                });
            })
            .await;
        let got = client.job_log("o/r", 7).await;
        let asked = asked.lock().unwrap().clone();
        (got, asked)
    }

    /// The tail must be the bytes asked for: storage that sends the head
    /// again is not believed (#415, RFC 9110 §14.4).
    #[tokio::test]
    async fn a_misplaced_log_tail_is_rejected() {
        let head = part("bytes 0-63/200", log(64));
        let (got, asked) = read(64, vec![head.clone(), head]).await;
        let err = got.unwrap_err();
        assert!(err.to_string().contains("cannot place"), "{err}");
        assert_eq!(asked, ["bytes=0-63", "bytes=136-199"]);
    }

    #[tokio::test]
    async fn a_part_that_does_not_say_where_it_is_is_rejected() {
        for range in [
            None,
            Some("bytes 0-63"),
            Some("bytes 0-63/2oo"),
            Some("items 0-63/200"),
            // More bytes said than sent.
            Some("bytes 0-99/200"),
            // Ends past the log.
            Some("bytes 0-63/60"),
            // A size gic cannot place a tail in.
            Some("bytes 0-63/*"),
        ] {
            let answer = match range {
                Some(range) => part(range, log(64)),
                None => HttpMockResponse::builder()
                    .status(206)
                    .body(log(64))
                    .build(),
            };
            let (got, _) = read(64, vec![answer]).await;
            let err = got.unwrap_err();
            assert!(err.to_string().contains("cannot place"), "{range:?}: {err}");
        }
    }

    #[tokio::test]
    async fn a_log_that_changes_between_its_reads_is_an_error() {
        let (got, _) = read(
            64,
            vec![
                part("bytes 0-63/200", log(64)),
                part("bytes 136-199/300", log(200)[136..].to_vec()),
            ],
        )
        .await;
        let err = got.unwrap_err();
        assert!(
            err.to_string().contains("changed while it was read"),
            "{err}"
        );
    }

    /// Storage that ignores the tail's range sends the whole log: never
    /// labelled with the asked start. Bigger than the window, it is refused.
    #[tokio::test]
    async fn an_ignored_tail_range_is_not_taken_for_the_tail() {
        let head = part("bytes 0-63/200", log(64));
        let (got, _) = read(
            64,
            vec![
                head.clone(),
                HttpMockResponse::builder()
                    .status(200)
                    .body(log(200))
                    .build(),
            ],
        )
        .await;
        let err = got.unwrap_err();
        assert!(err.to_string().contains("more than"), "{err}");
        let (got, _) = read(
            64,
            vec![
                head,
                HttpMockResponse::builder()
                    .status(200)
                    .body(log(50))
                    .build(),
            ],
        )
        .await;
        let got = got.unwrap();
        assert_eq!((got.bytes, got.total, got.start), (log(50), 50, 0));
    }

    /// RFC 9110 lets storage send less than asked: a short head of a small
    /// log is not the whole log, and one more read gets the rest.
    #[tokio::test]
    async fn a_short_part_of_a_small_log_is_read_again() {
        let (got, asked) = read(
            1024,
            vec![
                part("bytes 0-49/100", log(50)),
                part("bytes 0-99/100", log(100)),
            ],
        )
        .await;
        let got = got.unwrap();
        assert_eq!((got.bytes, got.total, got.start), (log(100), 100, 0));
        assert_eq!(asked, ["bytes=0-1023", "bytes=0-1023"]);
    }

    /// An empty log has no byte 0: storage answers 416 with its size, 0
    /// (RFC 9110 §15.5.17). Any other 416 is an error.
    #[tokio::test]
    async fn an_empty_log_is_read_as_empty() {
        let unsatisfied = |range: &str| {
            HttpMockResponse::builder()
                .status(416)
                .header("content-range", range)
                .build()
        };
        let (got, _) = read(64, vec![unsatisfied("bytes */0")]).await;
        let got = got.unwrap();
        assert_eq!((got.bytes.len(), got.total, got.start), (0, 0, 0));
        let (got, _) = read(64, vec![unsatisfied("bytes */200")]).await;
        assert!(got.unwrap_err().to_string().contains("416"));
    }

    #[tokio::test]
    async fn a_running_job_has_no_log_yet() {
        let (server, client) = client(1024).await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repos/o/r/actions/jobs/7/logs");
                then.status(404);
            })
            .await;
        let err = client.job_log("o/r", 7).await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::NotFound, "{err}");
    }

    /// GitHub answers 410 for a log past the repo's retention (seen on
    /// cli/cli, 2026-09-30, with the body `{"message":"Server Error",…}`).
    /// It is not "still running" and not a server fault: say it expired.
    #[tokio::test]
    async fn an_expired_log_says_so() {
        let (server, client) = client(1024).await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repos/o/r/actions/jobs/7/logs");
                then.status(410).body(r#"{"message":"Server Error","documentation_url":"https://docs.github.com/rest/actions/workflow-jobs#download-job-logs-for-a-workflow-run","status":"410"}"#);
            })
            .await;
        let err = client.job_log("o/r", 7).await.unwrap_err();
        assert_ne!(err.code(), ErrorCode::NotFound, "{err}");
        assert!(err.to_string().contains("no longer keeps"), "{err}");
        assert!(!err.to_string().contains("Server Error"), "{err}");
        assert!(err.log_text().contains("410"), "{}", err.log_text());
    }

    /// Only the local test client reads from loopback; any other host is
    /// refused before a request is made.
    #[tokio::test]
    async fn a_link_to_another_host_is_not_followed() {
        let (server, client) = client(1024).await;
        link_to(
            &server,
            "https://evil.example.com/job-logs.txt?sig=secret-signature",
        )
        .await;
        let err = client.job_log("o/r", 7).await.unwrap_err();
        assert!(err.to_string().contains("does not read from"), "{err}");
        assert!(!err.to_string().contains("secret"), "{err}");
    }

    #[tokio::test]
    async fn an_expired_link_says_so_and_never_shows_the_link() {
        let (server, client) = client(1024).await;
        link_to(&server, &format!("{}{LINK}", server.base_url())).await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/blob/job-logs.txt");
                then.status(403).body("AuthenticationFailed");
            })
            .await;
        let err = client.job_log("o/r", 7).await.unwrap_err();
        assert!(err.to_string().contains("expired"), "{err}");
        for text in [err.to_string(), err.log_text()] {
            assert!(
                !text.contains("secret") && !text.contains("/blob/"),
                "{text}"
            );
        }
    }

    #[tokio::test]
    async fn a_redirect_without_a_link_is_an_error() {
        let (server, client) = client(1024).await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repos/o/r/actions/jobs/7/logs");
                then.status(302);
            })
            .await;
        let err = client.job_log("o/r", 7).await.unwrap_err();
        assert!(err.to_string().contains("no link"), "{err}");
    }
}

/// NEX-31: what a re-run reads and sends. The POST goes out once, even
/// when the answer is a 502 (GitHub has no idempotency key).
mod actions {
    use super::*;

    async fn client() -> (MockServer, Client) {
        let server = MockServer::start_async().await;
        let client = Client::for_local_test(
            &format!("{}/graphql", server.base_url()),
            SecretString::from(TOKEN.to_owned()),
            fast(),
        )
        .unwrap();
        (server, client)
    }

    fn marks(files: &[(&str, bool)]) -> Vec<gic_core::viewed::Mark> {
        files
            .iter()
            .map(|(path, viewed)| gic_core::viewed::Mark {
                path: (*path).into(),
                viewed: *viewed,
            })
            .collect()
    }

    /// NEX-297: each file is its own field of one mutation, its path a
    /// variable, sent once. GitHub answers each field on its own (the
    /// error's shape is GitHub's, from an unknown node, 2026-11-24).
    #[tokio::test]
    async fn viewed_marks_go_in_one_mutation_with_an_answer_per_file() {
        let (server, client) = client().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").path("/graphql").json_body(json!({
                    "query": "mutation ($id: ID!, $p0: String!, $p1: String!, $p2: String!) {\n  f0: markFileAsViewed(input: {pullRequestId: $id, path: $p0}) { pullRequest { headRefOid } }\n  f1: unmarkFileAsViewed(input: {pullRequestId: $id, path: $p1}) { pullRequest { headRefOid } }\n  f2: markFileAsViewed(input: {pullRequestId: $id, path: $p2}) { pullRequest { headRefOid } }\n}",
                    "variables": { "id": "PR_1", "p0": "a \"b\".rs", "p1": "c.rs", "p2": "d.rs" }
                }));
                then.status(200).json_body(json!({
                    "data": {
                        "f0": { "pullRequest": { "headRefOid": "ab".repeat(20) } },
                        "f1": null,
                        "f2": null
                    },
                    "errors": [{
                        "type": "NOT_FOUND",
                        "path": ["f1"],
                        "locations": [{ "line": 1, "column": 44 }],
                        "message": "Could not resolve to a node with the global id of 'PR_1'"
                    }]
                }));
            })
            .await;
        let answer = gic_github::viewed::set_viewed(
            &client,
            "PR_1",
            &marks(&[("a \"b\".rs", true), ("c.rs", false), ("d.rs", true)]),
        )
        .await
        .unwrap();
        assert_eq!(answer.head_oid, Some("ab".repeat(20)));
        assert!(answer.files[0].is_ok(), "{answer:?}");
        let gone = answer.files[1].as_ref().unwrap_err();
        assert_eq!(gone.code(), ErrorCode::NotFound);
        // `null` with no error: no change (ADR 0019).
        let none = answer.files[2].as_ref().unwrap_err();
        assert!(none.to_string().contains("GitHub made no change"), "{none}");
        mock.assert_async().await;
    }

    /// NEX-297: an answer that fails whole fails whole: a 403, a rate
    /// limit (429, or GraphQL's with HTTP 200 and no field), a lost answer
    /// and one that is no answer. Nothing is sent twice.
    #[tokio::test]
    async fn a_failed_request_of_viewed_marks_is_sent_once() {
        let refused = json!({ "message": "Resource not accessible by integration" });
        let limited = json!({
            "data": null,
            "errors": [{ "type": "RATE_LIMITED", "message": "API rate limit exceeded" }]
        });
        let cases = [
            (403, refused.to_string(), Some(false), false),
            (
                429,
                json!({ "message": "slow down" }).to_string(),
                Some(false),
                true,
            ),
            (200, limited.to_string(), Some(false), true),
            (502, String::new(), Some(true), false),
            (200, "<html>".to_owned(), Some(true), false),
            (
                200,
                json!({ "data": null, "errors": [{ "message": "odd", "path": ["f0"] }] })
                    .to_string(),
                Some(false),
                false,
            ),
            // No type, no field: GitHub does not say what ran.
            (
                200,
                json!({ "data": null, "errors": [{ "message": "Something went wrong" }] })
                    .to_string(),
                Some(true),
                false,
            ),
        ];
        for (status, body, applied, stops) in cases {
            let (server, client) = client().await;
            let mock = server
                .mock_async(|when, then| {
                    when.method("POST").path("/graphql");
                    then.status(status).body(body.clone());
                })
                .await;
            let err = gic_github::viewed::set_viewed(&client, "PR_1", &marks(&[("a.rs", true)]))
                .await
                .unwrap_err();
            assert_eq!(
                Some(err.may_have_applied()),
                applied,
                "{status} {body}: {err}"
            );
            assert_eq!(err.stops_all(), stops, "{status} {body}: {err}");
            mock.assert_calls_async(1).await;
        }
    }

    /// Review of #656: a field with a value ran, whatever else the answer
    /// holds. An error that names no field is for the fields without one
    /// only; with no type it does not say what ran, so they are lost. A
    /// field's error can be deeper than the field.
    #[tokio::test]
    async fn a_viewed_mark_with_an_answer_is_set_whatever_failed() {
        let (server, client) = client().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({
                    "data": {
                        "f0": { "pullRequest": { "headRefOid": "a".repeat(40) } },
                        "f1": null,
                        "f2": { "pullRequest": null },
                        "f3": null
                    },
                    "errors": [
                        { "message": "Something went wrong" },
                        { "message": "no head", "path": ["f2", "pullRequest"] },
                        { "type": "RATE_LIMITED", "message": "slow down", "path": ["f3"] }
                    ]
                }));
            })
            .await;
        let four = marks(&[("a", true), ("b", true), ("c", true), ("d", true)]);
        let answer = gic_github::viewed::set_viewed(&client, "PR_1", &four)
            .await
            .unwrap();
        assert!(answer.files[0].is_ok(), "{answer:?}");
        assert!(answer.files[2].is_ok(), "{answer:?}");
        let lost = answer.files[1].as_ref().unwrap_err();
        assert!(lost.may_have_applied(), "{lost}");
        let limited = answer.files[3].as_ref().unwrap_err();
        assert!(limited.stops_all(), "{limited}");
        assert_eq!(answer.head_oid, Some("a".repeat(40)));
    }

    /// Review of #656: GitHub stops a request after 10 s with a 502. A
    /// write it stopped can have run, so its answer is lost, not refused.
    #[tokio::test]
    async fn a_write_github_stopped_for_time_is_a_lost_answer() {
        let server = MockServer::start_async().await;
        let client = Client::for_local_test(
            &format!("{}/graphql", server.base_url()),
            SecretString::from(TOKEN.to_owned()),
            Pacing {
                query_limit: Duration::ZERO,
                ..fast()
            },
        )
        .unwrap();
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(502);
            })
            .await;
        let err = gic_github::viewed::set_viewed(&client, "PR_1", &marks(&[("a.rs", true)]))
            .await
            .unwrap_err();
        assert!(err.may_have_applied(), "{err}");
        assert!(err.to_string().contains("took too long"), "{err}");
        mock.assert_calls_async(1).await;
    }

    /// NEX-297: the viewer may not mark files of this repo: each file
    /// says so.
    #[tokio::test]
    async fn a_forbidden_viewed_mark_says_so_for_its_file() {
        let (server, client) = client().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({
                    "data": { "f0": null, "f1": { "pullRequest": { "headRefOid": "a".repeat(40) } } },
                    "errors": [{
                        "type": "FORBIDDEN",
                        "path": ["f0"],
                        "message": "ana does not have the correct permissions to execute `MarkFileAsViewed`"
                    }]
                }));
            })
            .await;
        let answer = gic_github::viewed::set_viewed(
            &client,
            "PR_1",
            &marks(&[("a.rs", true), ("b.rs", true)]),
        )
        .await
        .unwrap();
        let refused = answer.files[0].as_ref().unwrap_err();
        assert!(!refused.may_have_applied(), "{refused}");
        assert!(
            refused.to_string().contains("correct permissions"),
            "{refused}"
        );
        assert!(answer.files[1].is_ok());
    }

    /// NEX-81: a check run's annotations, from real answers. servo's
    /// clippy run has two on code and two of the runner's own; pytest's
    /// only the runner's.
    #[tokio::test]
    async fn annotations_are_read_as_github_gives_them() {
        let (server, client) = client().await;
        for (id, fixture) in [
            (1, include_str!("fixtures/annotations_servo_clippy.json")),
            (2, include_str!("fixtures/annotations_pytest_generic.json")),
        ] {
            server
                .mock_async(|when, then| {
                    when.method("GET")
                        .path(format!("/repos/o/r/check-runs/{id}/annotations"));
                    then.status(200).body(fixture);
                })
                .await;
        }
        let servo = gic_github::actions::check_annotations(&client, "o/r", 1)
            .await
            .unwrap();
        assert_eq!(servo.len(), 4);
        let kept: Vec<_> = servo.iter().filter(|a| a.about_code()).collect();
        assert_eq!(kept.len(), 2);
        assert_eq!(
            kept[0].path,
            "components/script/dom/document/animation_manager.rs"
        );
        assert_eq!(
            (kept[0].start_line, kept[0].level.as_str()),
            (214, "failure")
        );
        assert!(
            kept[0]
                .message
                .starts_with("error: deref which would be done by auto-deref")
        );
        let pytest = gic_github::actions::check_annotations(&client, "o/r", 2)
            .await
            .unwrap();
        assert_eq!(pytest.len(), 2);
        assert!(pytest.iter().all(|a| !a.about_code()), "only the runner's");
    }

    #[tokio::test]
    async fn a_job_leads_to_its_run_and_its_failed_jobs() {
        let (server, client) = client().await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repos/o/r/actions/jobs/7");
                then.status(200).json_body(json!({ "id": 7, "run_id": 42 }));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repos/o/r/actions/runs/42");
                then.status(200).json_body(json!({
                    "id": 42, "name": "Lint", "run_attempt": 1, "status": "completed",
                    "conclusion": "failure", "head_sha": "a".repeat(40)
                }));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repos/o/r/actions/runs/42/jobs");
                then.status(200)
                    .json_body(json!({ "total_count": 4, "jobs": [
                        { "name": "lint", "conclusion": "failure" },
                        { "name": "vet", "conclusion": "success" },
                        { "name": "build", "conclusion": "cancelled" },
                        { "name": "docs", "conclusion": "skipped" }
                    ] }));
            })
            .await;
        let run = gic_github::actions::run_of_job(&client, "o/r", 7)
            .await
            .unwrap();
        assert_eq!(
            (run.id, run.attempt, run.status.as_str()),
            (42, 1, "completed")
        );
        let failed = gic_github::actions::failed_jobs(&client, "o/r", 42)
            .await
            .unwrap();
        assert_eq!(failed, ["lint", "build"]);
    }

    /// A page of jobs, with a `Link` to the next page when `next`.
    fn jobs_page(server: &MockServer, jobs: Value, next: bool) -> Answer {
        let link = next.then(|| format!("<{}/repos/o/r/next>; rel=\"next\"", server.base_url()));
        answer(move |then| {
            let then = then
                .status(200)
                .json_body(json!({ "total_count": 0, "jobs": jobs }));
            match &link {
                Some(link) => then.header("link", link.clone()),
                None => then,
            }
        })
    }

    /// NEX-127: a failed job on page two still names the run's failure;
    /// page one alone said "no job of this run failed".
    #[tokio::test]
    async fn failed_jobs_reads_every_page() {
        let (server, client) = client().await;
        let green: Vec<Value> = (0..100)
            .map(|i| json!({ "name": format!("test {i}"), "conclusion": "success" }))
            .collect();
        let mock1 = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/jobs")
                    .query_param("page", "1");
                then.and(jobs_page(&server, Value::Array(green), true));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/jobs")
                    .query_param("page", "2");
                then.and(jobs_page(
                    &server,
                    json!([{ "name": "lint", "conclusion": "failure" }]),
                    false,
                ));
            })
            .await;
        let failed = gic_github::actions::failed_jobs(&client, "o/r", 42)
            .await
            .unwrap();
        assert_eq!(failed, ["lint"]);
        mock1.assert_async().await;
        mock2.assert_async().await;
    }

    /// NEX-127: a later page that fails fails the read: part of a list
    /// must never look like all of it.
    #[tokio::test]
    async fn a_failed_later_page_fails_the_jobs_read() {
        let (server, client) = client().await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/jobs")
                    .query_param("page", "1");
                then.and(jobs_page(
                    &server,
                    json!([{ "name": "lint", "conclusion": "failure" }]),
                    true,
                ));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/jobs")
                    .query_param("page", "2");
                then.status(429).header("retry-after", "60");
            })
            .await;
        let err = gic_github::actions::failed_jobs(&client, "o/r", 42)
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::RateLimited, "{err}");
    }

    /// NEX-127: a list longer than the cap fails, after the cap's pages.
    #[tokio::test]
    async fn a_list_past_the_cap_fails_after_ten_pages() {
        let (server, client) = client().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("GET").path("/repos/o/r/actions/runs/42/jobs");
                then.and(jobs_page(&server, json!([]), true));
            })
            .await;
        let err = gic_github::actions::failed_jobs(&client, "o/r", 42)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("more than 1000 jobs"), "{err}");
        mock.assert_calls_async(10).await;
    }

    /// NEX-290: a run's jobs with their IDs, states and times, from a
    /// real answer (cli/cli run 41720844033: five passed, one failed).
    #[tokio::test]
    async fn a_runs_jobs_keep_their_ids_states_and_times() {
        let (server, client) = client().await;
        let answer: Value =
            serde_json::from_str(include_str!("fixtures/run_jobs_cli_cli.json")).unwrap();
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/attempts/3/jobs");
                then.status(200).json_body(answer);
            })
            .await;
        let jobs = gic_github::actions::run_jobs(&client, "o/r", 42, 3)
            .await
            .unwrap();
        assert_eq!(jobs.len(), 6);
        let failed: Vec<_> = jobs.iter().filter(|j| j.failed()).collect();
        assert_eq!(failed.len(), 1, "{jobs:?}");
        let job = failed[0];
        assert_eq!(job.id, 126212878432);
        assert_eq!(job.name, "build (windows-latest)");
        assert_eq!(job.status, "completed");
        assert_eq!(job.conclusion.as_deref(), Some("failure"));
        let took = job.completed_at_ms.unwrap() - job.started_at_ms.unwrap();
        assert_eq!(took, 413_000);
    }

    /// A running job has no conclusion and no end; a time that does not
    /// parse is no time. A job without a status cannot be judged: the
    /// read fails, and no list of the others looks whole.
    #[tokio::test]
    async fn a_job_shows_only_what_the_host_said() {
        let (server, client) = client().await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/attempts/3/jobs");
                then.status(200).json_body(json!({ "jobs": [
                    { "id": 7, "name": "test", "status": "in_progress", "conclusion": null,
                      "started_at": "soon", "completed_at": null }
                ] }));
            })
            .await;
        let jobs = gic_github::actions::run_jobs(&client, "o/r", 42, 3)
            .await
            .unwrap();
        assert_eq!(jobs[0].id, 7);
        assert_eq!(jobs[0].status, "in_progress");
        assert_eq!(jobs[0].conclusion, None);
        assert_eq!(jobs[0].started_at_ms, None);
        assert!(!jobs[0].failed());
        server.reset_async().await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/attempts/3/jobs");
                then.status(200).json_body(json!({ "jobs": [
                    { "id": 7, "name": "test", "conclusion": "failure" }
                ] }));
            })
            .await;
        let err = gic_github::actions::run_jobs(&client, "o/r", 42, 3)
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host, "{err}");
        assert!(err.to_string().contains("without its status"), "{err}");
    }

    /// NEX-127: a failed job on page two still counts.
    #[tokio::test]
    async fn run_jobs_reads_every_page() {
        let (server, client) = client().await;
        let job = |id: u64, conclusion: &str| {
            json!({ "id": id, "name": format!("job {id}"), "status": "completed",
                    "conclusion": conclusion })
        };
        let green: Vec<Value> = (1..=100).map(|i| job(i, "success")).collect();
        let mock1 = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/attempts/3/jobs")
                    .query_param("page", "1");
                then.and(jobs_page(&server, Value::Array(green), true));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/attempts/3/jobs")
                    .query_param("page", "2");
                then.and(jobs_page(&server, json!([job(101, "failure")]), false));
            })
            .await;
        let jobs = gic_github::actions::run_jobs(&client, "o/r", 42, 3)
            .await
            .unwrap();
        assert_eq!(jobs.len(), 101);
        assert_eq!(jobs.iter().find(|j| j.failed()).map(|j| j.id), Some(101));
        mock1.assert_async().await;
        mock2.assert_async().await;
    }

    /// AGENTS.md's failure paths through the real client: 403, 429, a
    /// timeout, malformed JSON and a page that fails after the first.
    /// Each is an error with its code; no part of the list comes back.
    #[tokio::test]
    async fn a_failed_jobs_read_is_an_error_with_its_code() {
        let slow = answer(|then| {
            then.status(200)
                .json_body(json!({ "jobs": [] }))
                .delay(Duration::from_secs(1))
        });
        let cases: Vec<(&str, Answer, ErrorCode, Duration)> = vec![
            (
                "403",
                answer(|then| {
                    then.status(403)
                        .json_body(json!({ "message": "Forbidden" }))
                }),
                ErrorCode::Host,
                Duration::from_secs(5),
            ),
            (
                "429",
                answer(|then| then.status(429).body("slow down")),
                ErrorCode::RateLimited,
                Duration::from_secs(5),
            ),
            (
                "timeout",
                slow,
                ErrorCode::Network,
                Duration::from_millis(150),
            ),
            (
                "malformed",
                answer(|then| then.status(200).body("{\"jobs\": [")),
                ErrorCode::Host,
                Duration::from_secs(5),
            ),
        ];
        for (name, send, code, request_timeout) in cases {
            let server = MockServer::start_async().await;
            server
                .mock_async(|when, then| {
                    when.method("GET")
                        .path("/repos/o/r/actions/runs/42/attempts/3/jobs");
                    then.and(send);
                })
                .await;
            let client = Client::for_local_test(
                &format!("{}/graphql", server.base_url()),
                SecretString::from(TOKEN.to_owned()),
                Pacing {
                    request_timeout,
                    ..fast()
                },
            )
            .unwrap();
            let err = gic_github::actions::run_jobs(&client, "o/r", 42, 3)
                .await
                .unwrap_err();
            assert_eq!(err.code(), code, "{name}: {err}");
        }
        let (server, client) = client().await;
        let job = json!({ "id": 7, "name": "lint", "status": "completed",
                          "conclusion": "failure" });
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/attempts/3/jobs")
                    .query_param("page", "1");
                then.and(jobs_page(&server, json!([job]), true));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs/42/attempts/3/jobs")
                    .query_param("page", "2");
                then.status(429).header("retry-after", "60");
            })
            .await;
        let err = gic_github::actions::run_jobs(&client, "o/r", 42, 3)
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::RateLimited, "partial page: {err}");
    }

    /// NEX-127: the runs of a commit come from every page too.
    #[tokio::test]
    async fn runs_for_head_reads_every_page() {
        let (server, client) = client().await;
        let head = "a".repeat(40);
        let run = |id: u64| {
            json!({ "id": id, "name": "CI", "run_attempt": 1, "status": "completed",
                    "conclusion": "failure", "head_sha": head })
        };
        let first: Vec<Value> = (1..=100).map(run).collect();
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs")
                    .query_param("page", "1");
                then.status(200)
                    .json_body(json!({ "total_count": 101, "workflow_runs": first }))
                    .header(
                        "link",
                        format!("<{}/repos/o/r/next>; rel=\"next\"", server.base_url()).as_str(),
                    );
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repos/o/r/actions/runs")
                    .query_param("page", "2");
                then.status(200)
                    .json_body(json!({ "total_count": 101, "workflow_runs": [run(101)] }));
            })
            .await;
        let runs = gic_github::actions::runs_for_head(&client, "o/r", &head)
            .await
            .unwrap();
        assert_eq!(runs.len(), 101);
        assert_eq!(runs[100].id, 101);
    }

    /// NEX-127: GitHub asks for a second between writes; two re-runs are
    /// at least `mutation_gap` apart.
    #[tokio::test]
    async fn writes_wait_the_mutation_gap() {
        let server = MockServer::start_async().await;
        let client = Client::for_local_test(
            &format!("{}/graphql", server.base_url()),
            SecretString::from(TOKEN.to_owned()),
            Pacing {
                mutation_gap: Duration::from_millis(300),
                ..fast()
            },
        )
        .unwrap();
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .path("/repos/o/r/actions/runs/42/rerun-failed-jobs");
                then.status(201).json_body(json!({}));
            })
            .await;
        let start = std::time::Instant::now();
        for _ in 0..2 {
            gic_github::actions::rerun_failed(&client, "o/r", 42)
                .await
                .unwrap();
        }
        assert!(
            start.elapsed() >= Duration::from_millis(300),
            "{:?}",
            start.elapsed()
        );
        mock.assert_calls_async(2).await;
    }

    /// NEX-129: the gap counts from the end of the last write: a slow
    /// write is followed by the full gap, not by what is left of it.
    #[tokio::test]
    async fn the_mutation_gap_counts_from_the_end_of_a_write() {
        let server = MockServer::start_async().await;
        let client = Client::for_local_test(
            &format!("{}/graphql", server.base_url()),
            SecretString::from(TOKEN.to_owned()),
            Pacing {
                mutation_gap: Duration::from_millis(300),
                ..fast()
            },
        )
        .unwrap();
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .path("/repos/o/r/actions/runs/42/rerun-failed-jobs");
                then.status(201)
                    .json_body(json!({}))
                    .delay(Duration::from_millis(300));
            })
            .await;
        let start = std::time::Instant::now();
        for _ in 0..2 {
            gic_github::actions::rerun_failed(&client, "o/r", 42)
                .await
                .unwrap();
        }
        // 300 ms answer, 300 ms gap, 300 ms answer.
        assert!(
            start.elapsed() >= Duration::from_millis(900),
            "{:?}",
            start.elapsed()
        );
        mock.assert_calls_async(2).await;
    }

    #[tokio::test]
    async fn the_rerun_is_sent_once_even_on_a_502() {
        let (server, client) = client().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .path("/repos/o/r/actions/runs/42/rerun-failed-jobs");
                then.status(502);
            })
            .await;
        let err = gic_github::actions::rerun_failed(&client, "o/r", 42)
            .await
            .unwrap_err();
        assert!(err.may_have_applied(), "{err}");
        mock.assert_async().await;
    }

    /// NEX-196: a REST write that GitHub refuses as it is (422) is
    /// `host_refused`: nothing ran, and the same POST gets the same
    /// answer. A read's 422 stays `host`. A 403 stays `host` too: it can
    /// be a missing permission (ADR 0024).
    #[tokio::test]
    async fn a_refused_rerun_is_host_refused_and_a_read_is_not() {
        let (server, client) = client().await;
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .path("/repos/o/r/actions/runs/42/rerun-failed-jobs");
                then.status(422)
                    .json_body(json!({ "message": "Validation Failed" }));
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("POST")
                    .path("/repos/o/r/actions/runs/43/rerun-failed-jobs");
                then.status(403)
                    .json_body(json!({ "message": "Resource not accessible by integration" }));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repos/o/r/actions/runs/42");
                then.status(422)
                    .json_body(json!({ "message": "Validation Failed" }));
            })
            .await;
        let err = gic_github::actions::rerun_failed(&client, "o/r", 42)
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::HostRefused, "{err}");
        assert!(
            err.to_string().contains("HTTP 422: Validation Failed"),
            "{err}"
        );
        assert!(!err.may_have_applied(), "{err}");
        let denied = gic_github::actions::rerun_failed(&client, "o/r", 43)
            .await
            .unwrap_err();
        assert_eq!(denied.code(), ErrorCode::Host, "{denied}");
        let read = client
            .rest_get::<Value>("/repos/o/r/actions/runs/42")
            .await
            .unwrap_err();
        assert_eq!(read.code(), ErrorCode::Host, "{read}");
        mock1.assert_async().await;
        mock2.assert_async().await;
    }

    /// NEX-196: an `UNPROCESSABLE` error on a query is not a refused
    /// write: it stays `host`.
    #[tokio::test]
    async fn an_unprocessable_query_stays_host() {
        let (server, client) = client().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({
                    "data": null,
                    "errors": [{ "type": "UNPROCESSABLE", "message": "Something is wrong" }]
                }));
            })
            .await;
        let err = client
            .graphql::<Value>("query { viewer { login } }", json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host, "{err}");
    }

    #[tokio::test]
    async fn a_rerun_goes_to_the_runs_path_with_the_token() {
        let (server, client) = client().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .path("/repos/o/r/actions/runs/42/rerun-failed-jobs")
                    .header("authorization", format!("Bearer {TOKEN}").as_str());
                then.status(201).json_body(json!({}));
            })
            .await;
        gic_github::actions::rerun_failed(&client, "o/r", 42)
            .await
            .unwrap();
        mock.assert_async().await;
    }
}

/// NEX-191: the update check reads the latest release's tag with no token
/// and no cookie, follows no redirect, and says `None` for a repo without
/// a release or one that needs a token.
mod latest_release {
    use super::*;
    use gic_github::client::{LatestRelease, Releases};

    async fn latest(
        api: &str,
        repo_id: u64,
        pacing: &Pacing,
    ) -> gic_core::Result<Option<LatestRelease>> {
        Releases::new(api, pacing)?.latest(repo_id).await
    }

    #[tokio::test]
    async fn reads_the_tag_with_no_token() {
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path("/repositories/7/releases/latest")
                    .header_missing("authorization")
                    .header_missing("cookie")
                    .header_missing("x-github-next-global-id")
                    .header_matches("user-agent", "^gic/");
                then.status(200).json_body(json!({
                    "tag_name": "v0.4.0", "draft": false,
                    "html_url": "https://github.com/o/r/releases/tag/v0.4.0", "prerelease": false,
                    "body": "Notes are host text and are never read."
                }));
            })
            .await;
        let release = latest(&server.base_url(), 7, &fast()).await.unwrap();
        assert_eq!(
            release,
            Some(LatestRelease {
                tag: "v0.4.0".into(),
                repo: "o/r".into(),
            })
        );
        // No token, no cookie, no GraphQL header, our own user agent: the
        // request matched.
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn no_release_and_failures() {
        let server = MockServer::start_async().await;
        let mut mocks = Vec::new();
        for (path, send) in [
            (
                "/repositories/1/releases/latest",
                answer(|then| then.status(404)),
            ),
            (
                "/repositories/2/releases/latest",
                answer(|then| then.status(503)),
            ),
            (
                "/repositories/3/releases/latest",
                answer(|then| then.status(301).header("location", "https://example.com/x")),
            ),
            (
                "/repositories/4/releases/latest",
                answer(|then| then.status(200).body("{\"name\": 1}")),
            ),
            (
                "/repositories/5/releases/latest",
                answer(|then| then.status(200).body("x".repeat(2 * 1024 * 1024))),
            ),
            (
                "/repositories/6/releases/latest",
                answer(|then| {
                    then.status(200).json_body(json!({
                        "tag_name": "v9.0.0",
                        "html_url": "https://evil.example/o/r/releases/tag/v9.0.0"
                    }))
                }),
            ),
        ] {
            mocks.push(
                server
                    .mock_async(|when, then| {
                        when.method("GET").path(path);
                        then.and(send);
                    })
                    .await,
            );
        }
        let read = |repo: u64| {
            let uri = server.base_url();
            async move { latest(&uri, repo, &fast()).await }
        };
        assert_eq!(read(1).await.unwrap(), None);
        for repo in [2, 3, 4, 5, 6] {
            assert!(read(repo).await.is_err(), "{repo}");
        }
        // Each asked once: nothing is retried, no redirect followed.
        for mock in &mocks {
            mock.assert_async().await;
        }
    }

    #[tokio::test]
    async fn reads_only_github_or_a_loopback_test_server() {
        for api in [
            "http://example.com",
            "https://evil.example",
            "http://localhost:1@evil.example",
        ] {
            assert!(latest(api, 7, &fast()).await.is_err(), "{api}");
        }
    }
}

/// NEX-33: a PR's commits and a commit's files, against the real client.
/// Every failed read leaves the stored tree as it was.
mod xray {
    use super::*;
    use gic_core::cache::{Cache, Owner};
    use gic_core::xray::Stored;

    const PR_NODE: &str = "PR_kwDOI9DLB86fmbyr";
    const COMMIT: &str = "d383856fdf7fca8583bfcc551182a88ed8cbfdfa";
    const COMMIT_PATH: &str =
        "/repos/ratatui/ratatui/commits/d383856fdf7fca8583bfcc551182a88ed8cbfdfa";

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn clock() -> i64 {
        1_000
    }

    fn client(server: &MockServer, pacing: Pacing) -> GitHub {
        GitHub::new(
            Client::for_local_test(
                &format!("{}/graphql", server.base_url()),
                SecretString::from(TOKEN.to_owned()),
                pacing,
            )
            .unwrap(),
        )
    }

    /// The commit list's answer split after `first` commits: page one
    /// with a cursor, page two without; `head` replaces page two's head.
    fn pages(first: usize, head: Option<&str>) -> (Value, Value) {
        let all = fixture("pr_commits_ratatui_1997.json");
        let node = &all["data"]["node"];
        let nodes = node["commits"]["nodes"].as_array().unwrap();
        let page = |part: &[Value], next: Option<&str>, head: &Value| {
            json!({ "data": { "node": {
                "__typename": "PullRequest", "headRefOid": head,
                "commits": { "totalCount": nodes.len(),
                    "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
                    "nodes": part } } } })
        };
        let head2 = head.map_or(node["headRefOid"].clone(), |h| json!(h));
        // The first page also carries what it tells about versions.
        let mut one = page(&nodes[..first], Some("Y3Vyc29yOjU= 1"), &node["headRefOid"]);
        for key in ["baseRefOid", "createdAt", "timelineItems", "reviews"] {
            one["data"]["node"][key] = node[key].clone();
        }
        (one, page(&nodes[first..], None, &head2))
    }

    async fn mount_pages(server: &MockServer, one: Value, two: Answer) {
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("changedFilesIfAvailable")
                    .json_body_includes(
                        json!({ "variables": { "after": null, "first": true } }).to_string(),
                    );
                then.status(200).json_body(one);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("changedFilesIfAvailable").json_body_includes(json!({ "variables": { "id": PR_NODE, "after": "Y3Vyc29yOjU= 1", "first": false } }).to_string());
                then.and(two);
            })
            .await;
    }

    /// Two pages are one list, oldest first; the cursor goes only as a
    /// variable (it holds a space).
    #[tokio::test]
    async fn commit_pages_are_one_list() {
        let (server, gh) = setup().await;
        let (one, two) = pages(5, None);
        mount_pages(
            &server,
            one,
            answer(move |then| then.status(200).json_body(two.clone())),
        )
        .await;
        let list = gh.pr_commits(PR_NODE, 7).await.unwrap();
        assert_eq!((list.commits.len(), list.total), (8, 8));
        assert!(list.complete());
        assert_eq!(list.commits.last().unwrap().oid, list.head_oid);
        assert_eq!(list.fetched_at_ms, 7);
        // Versions come from the first page; every page has CI and parents.
        assert_eq!(list.versions.as_ref().unwrap().force_pushes(), 2);
        assert!(list.commits.iter().all(|c| c.facts.is_some()));
    }

    /// A push while the pages are read would mix two lists: it fails.
    #[tokio::test]
    async fn a_push_between_pages_fails_the_read() {
        let (server, gh) = setup().await;
        let (one, two) = pages(5, Some(&"f".repeat(40)));
        mount_pages(
            &server,
            one,
            answer(move |then| then.status(200).json_body(two.clone())),
        )
        .await;
        let err = gh.pr_commits(PR_NODE, 7).await.unwrap_err();
        assert!(err.to_string().contains("changed while"), "{err}");
    }

    /// A commit's files over two pages; a page for another commit fails;
    /// a list that reaches GitHub's 10 pages is cut, never whole.
    #[tokio::test]
    async fn commit_files_are_paged_and_cut_at_the_cap() {
        let (server, gh) = setup().await;
        let mut answer = fixture("commit_files_ratatui_d383856.json");
        let all = answer["files"].as_array().unwrap().clone();
        answer["files"] = Value::Array(all[..3].to_vec());
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(COMMIT_PATH)
                    .query_param("page", "1");
                then.status(200)
                    .header("link", format!("<{COMMIT_PATH}?page=2>; rel=\"next\""))
                    .json_body(answer.clone());
            })
            .await;
        answer["files"] = Value::Array(all[3..].to_vec());
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(COMMIT_PATH)
                    .query_param("page", "2");
                then.status(200).json_body(answer.clone());
            })
            .await;
        let files = gh.commit_files("ratatui/ratatui", COMMIT, 7).await.unwrap();
        assert!(files.complete);
        let paths: Vec<&str> = files.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths.len(), 5);
        assert_eq!(paths[0], "examples/apps/demo2/src/tabs/about.rs");
        assert_eq!(paths[4], "examples/apps/popup/src/main.rs");

        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("GET").path(COMMIT_PATH);
                then.status(200)
                    .header("link", format!("<{COMMIT_PATH}?page=9>; rel=\"next\""))
                    .json_body(answer.clone());
            })
            .await;
        let files = gh.commit_files("ratatui/ratatui", COMMIT, 7).await.unwrap();
        assert!(!files.complete, "a 10th page with a next link is cut");

        // GitHub stops at 3,000 files and may say no more: still cut.
        let (server, gh) = setup().await;
        let mut full = answer.clone();
        let one = all[0].clone();
        full["files"] = Value::Array(vec![one; 3_000]);
        server
            .mock_async(|when, then| {
                when.method("GET").path(COMMIT_PATH);
                then.status(200).json_body(full);
            })
            .await;
        let files = gh.commit_files("ratatui/ratatui", COMMIT, 7).await.unwrap();
        assert_eq!(files.files.len(), 3_000);
        assert!(!files.complete, "the cap proves nothing");

        let (server, gh) = setup().await;
        answer["sha"] = json!("e".repeat(40));
        server
            .mock_async(|when, then| {
                when.method("GET").path(COMMIT_PATH);
                then.status(200).json_body(answer);
            })
            .await;
        let err = gh
            .commit_files("ratatui/ratatui", COMMIT, 7)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("another commit"), "{err}");
        mock.assert_calls_async(10).await;
    }

    /// NEX-244: GitHub gives a binary file no patch and 0 added, 0
    /// removed (microsoft/vscode d412f89: PNGs). That is no count, never
    /// "+0 −0", and it stays so in the cache. Review of #294: so is a
    /// rename or a copy with no patch and 0/0, as a renamed binary that
    /// changed reads the same (yarnpkg/berry 3ad9e35); a file with a patch
    /// keeps its count.
    #[tokio::test]
    async fn a_binary_commit_file_has_no_count() {
        use gic_core::xray::LineCounts;
        const VSCODE: &str = "d412f89baf2563df5740a0b979d5775ca03f364a";
        let (server, gh) = setup().await;
        let mut answer = fixture("commit_files_vscode_d412f89.json");
        // The same answer with a pure rename and a text change in it.
        let mut renamed = answer["files"][1].clone();
        renamed["status"] = json!("renamed");
        renamed["previous_filename"] = json!("extensions/gulp/images/old.png");
        answer["files"][1] = renamed;
        answer["files"][2]["patch"] = json!("@@ -1 +1 @@");
        // A pure copy keeps its 0/0 as a rename does.
        let mut copied = answer["files"][0].clone();
        copied["status"] = json!("copied");
        copied["filename"] = json!("extensions/css-language-features/icons/copy.png");
        copied["previous_filename"] = json!("extensions/css-language-features/icons/css.png");
        answer["files"].as_array_mut().unwrap().push(copied);
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(format!("/repos/microsoft/vscode/commits/{VSCODE}"));
                then.status(200).json_body(answer);
            })
            .await;
        let files = gh
            .commit_files("microsoft/vscode", VSCODE, 7)
            .await
            .unwrap();
        let zero = Some(LineCounts {
            additions: 0,
            deletions: 0,
        });
        let lines: Vec<_> = files.files.iter().map(|f| f.lines).collect();
        assert_eq!(lines, [None, None, zero, None]);
        // berry's renamed zips, as GitHub lists them.
        const BERRY: &str = "3ad9e35026e514632a5ff8551d8308852094befd";
        let (berry_server, berry_gh) = setup().await;
        berry_server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(format!("/repos/yarnpkg/berry/commits/{BERRY}"));
                then.status(200)
                    .json_body(fixture("commit_files_berry_3ad9e35.json"));
            })
            .await;
        let zips = berry_gh
            .commit_files("yarnpkg/berry", BERRY, 7)
            .await
            .unwrap();
        assert_eq!(zips.files.len(), 3);
        assert!(
            zips.files
                .iter()
                .all(|f| f.lines.is_none() && f.previous_path.is_some())
        );

        // Stored and read again: still no count.
        let dir = std::env::temp_dir().join(format!("gic-binary-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: gic_proto::AccountId {
                host: gic_proto::Host::github_com(),
                user_db_id: 1,
            },
            login: "reader".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("fragment Detail");
                then.status(200)
                    .json_body(fixture("pr_detail_ratatui_1997.json"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("changedFilesIfAvailable");
                then.status(200)
                    .json_body(fixture("pr_commits_ratatui_1997.json"));
            })
            .await;
        // The vscode commit's files, as if the PR's commit had them.
        let mut answer = fixture("commit_files_vscode_d412f89.json");
        answer["sha"] = json!(COMMIT);
        server
            .mock_async(|when, then| {
                when.method("GET").path(COMMIT_PATH);
                then.status(200).json_body(answer);
            })
            .await;
        let target = gic_core::grammar::PrTarget::parse("ratatui/ratatui#1997").unwrap();
        gic_core::agent::read_xray(&gh, &cache, &target, clock)
            .await
            .unwrap();
        let id = gic_core::agent::find_pr(&cache, &target)
            .await
            .unwrap()
            .unwrap();
        assert!(
            gic_core::xray::read_files(&gh, &cache, &id, "ratatui/ratatui", COMMIT, clock)
                .await
                .unwrap()
        );
        let stored = cache.xray(id).await.unwrap();
        let lines: Vec<_> = stored.files[COMMIT].files.iter().map(|f| f.lines).collect();
        assert_eq!(lines, [None, None, None]);
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A scratch cache with ratatui#1997, its commits and one commit's
    /// files stored from real answers.
    async fn stored_tree(name: &str) -> (std::path::PathBuf, Cache, gic_proto::PrId, Stored) {
        let dir = std::env::temp_dir().join(format!("gic-xray-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: gic_proto::AccountId {
                host: gic_proto::Host::github_com(),
                user_db_id: 1,
            },
            login: "reader".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("fragment Detail");
                then.status(200)
                    .json_body(fixture("pr_detail_ratatui_1997.json"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("changedFilesIfAvailable");
                then.status(200)
                    .json_body(fixture("pr_commits_ratatui_1997.json"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET").path(COMMIT_PATH);
                then.status(200)
                    .json_body(fixture("commit_files_ratatui_d383856.json"));
            })
            .await;
        let target = gic_core::grammar::PrTarget::parse("ratatui/ratatui#1997").unwrap();
        // The CLI's `--sync` (detail, then commits) stores a PR the cache
        // did not hold.
        gic_core::agent::read_xray(&gh, &cache, &target, clock)
            .await
            .unwrap();
        let id = gic_core::agent::find_pr(&cache, &target)
            .await
            .unwrap()
            .unwrap();
        assert!(
            gic_core::xray::read_files(&gh, &cache, &id, "ratatui/ratatui", COMMIT, clock)
                .await
                .unwrap()
        );
        let stored = cache.xray(id.clone()).await.unwrap();
        assert_eq!(stored.commits.as_ref().unwrap().commits.len(), 8);
        assert_eq!(stored.files[COMMIT].files.len(), 5);
        assert_eq!(stored.versions.as_ref().unwrap().versions.len(), 4);
        (dir, cache, id, stored)
    }

    /// AGENTS.md's failure paths for both reads: a second page that
    /// fails, 403, 429, a timeout and malformed JSON. Each is an error
    /// with its code, and the stored commits and files stay as they were.
    #[tokio::test]
    async fn failed_reads_keep_the_stored_tree() {
        let (dir, cache, id, before) = stored_tree("failures").await;
        let fast_timeout = Pacing {
            request_timeout: Duration::from_millis(150),
            ..fast()
        };
        let slow = answer(|then| {
            then.status(200)
                .json_body(json!({}))
                .delay(Duration::from_secs(1))
        });
        let cases: Vec<(&str, Answer, ErrorCode, Pacing)> = vec![
            (
                "403",
                answer(|then| {
                    then.status(403)
                        .json_body(json!({ "message": "Forbidden" }))
                }),
                ErrorCode::Host,
                fast(),
            ),
            (
                "429",
                answer(|then| then.status(429).body("slow down")),
                ErrorCode::RateLimited,
                fast(),
            ),
            ("timeout", slow, ErrorCode::Network, fast_timeout),
            (
                "malformed",
                answer(|then| then.status(200).body("{\"data\": {\"node\": ")),
                ErrorCode::Host,
                fast(),
            ),
        ];
        for (name, send, code, pacing) in cases {
            let server = MockServer::start_async().await;
            server
                .mock_async(|when, then| {
                    when.any_request();
                    then.and(send);
                })
                .await;
            let gh = client(&server, pacing);
            let e = gic_core::xray::read_commits(&gh, &cache, &id, PR_NODE, clock)
                .await
                .unwrap_err();
            assert_eq!(e.code(), code, "commits, {name}: {e}");
            let e = gic_core::xray::read_files(&gh, &cache, &id, "ratatui/ratatui", COMMIT, clock)
                .await
                .unwrap_err();
            assert_eq!(e.code(), code, "files, {name}: {e}");
            assert_eq!(cache.xray(id.clone()).await.unwrap(), before, "{name}");
        }
        // A second page that fails after the first was read.
        let server = MockServer::start_async().await;
        let (one, _) = pages(5, None);
        mount_pages(&server, one, answer(|then| then.status(502))).await;
        let gh = client(&server, fast());
        let e = gic_core::xray::read_commits(&gh, &cache, &id, PR_NODE, clock)
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Host, "{e}");
        assert_eq!(
            cache.xray(id.clone()).await.unwrap(),
            before,
            "partial page"
        );
        // NEX-233: a first page whose timeline holds a `null` event, or
        // whose reviews are missing: the read fails whole.
        for broken in ["null event", "no reviews"] {
            let mut answer = fixture("pr_commits_ratatui_1997.json");
            let node = &mut answer["data"]["node"];
            match broken {
                "null event" => node["timelineItems"]["nodes"][0] = Value::Null,
                _ => {
                    node.as_object_mut().unwrap().remove("reviews");
                }
            }
            let server = MockServer::start_async().await;
            server
                .mock_async(|when, then| {
                    when.any_request();
                    then.status(200).json_body(answer);
                })
                .await;
            let gh = client(&server, fast());
            let e = gic_core::xray::read_commits(&gh, &cache, &id, PR_NODE, clock)
                .await
                .unwrap_err();
            assert_eq!(e.code(), ErrorCode::Host, "{broken}: {e}");
            assert_eq!(cache.xray(id.clone()).await.unwrap(), before, "{broken}");
        }
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // NEX-233: two versions compared, from real answers on ratatui#1997
    // and cli/cli#14781.
    const V2: &str = "9428c2a438aad89269e7be3b8d254f57aca92dad";
    const V3: &str = "de5cbc7ac9d5cdc5e1b68c88d7eae39c6b51a46d";
    const GROUP: &str = "1c3c9cff55ab8acfbbe6cbb02a7718f6b4df028d";
    const BASE: &str = "2b0a044cedfc3f58c99ef8ac21f83d20432c2144";
    const MB_OLD: &str = "98f85b86502fca754ec25698298684e9acbda746";
    const MB_NEW: &str = "a89d3d62ffc3d38e6967a3b1a7a2ac975338c48c";

    fn ask(a: &str, b: &str) -> gic_core::xray::compare::Ask {
        gic_core::xray::compare::Ask {
            pr_node_id: PR_NODE.into(),
            repo_db_id: 600_886_023,
            full_name: "ratatui/ratatui".into(),
            a: a.into(),
            b: b.into(),
        }
    }

    fn compare_path(from: &str, to: &str) -> String {
        format!("/repositories/600886023/compare/{from}...{to}")
    }

    /// Page 2 of `from...to`: the real answer with its merge base and
    /// status set (and the merge base's tree, for the two real ones).
    async fn mount_relation(server: &MockServer, from: &str, to: &str, base: &str, status: &str) {
        let mut answer = fixture(if base == MB_NEW {
            "compare_page2_ratatui_group.json"
        } else {
            "compare_page2_ratatui_v3.json"
        });
        answer["merge_base_commit"]["sha"] = json!(base);
        answer["status"] = json!(status);
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(from, to))
                    .query_param("page", "2");
                then.status(200).json_body(answer);
            })
            .await;
    }

    async fn mount_start(server: &MockServer, name: &str, a: &str) {
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("object(oid: $a)")
                    .json_body_includes(json!({ "variables": { "a": a } }).to_string());
                then.status(200).json_body(fixture(name));
            })
            .await;
    }

    /// Each recorded tree answer, matched by its first tree variable.
    async fn mount_answers(server: &MockServer, name: &str) {
        for x in fixture(name).as_array().unwrap() {
            let key = if x["query"] == "trees" { "a0" } else { "t0" };
            server
                .mock_async(|when, then| {
                    when.method("POST").json_body_includes(
                        json!({ "variables": { key: x["variables"][key].clone() } }).to_string(),
                    );
                    then.status(200).json_body(x["answer"].clone());
                })
                .await;
        }
    }

    /// v2 → v3 of ratatui#1997: one merge base, history rewritten (an
    /// amend). The trees name the one file; gic counts its lines from the
    /// two blobs and gets git's `--numstat` (17 added, 8 removed).
    #[tokio::test]
    async fn a_rewritten_version_is_walked_and_counted_from_its_blobs() {
        use gic_core::xray::compare::{How, Lines};
        let (dir, cache, id, _) = stored_tree("compare-rewritten").await;
        let (server, gh) = setup().await;
        mount_start(&server, "compare_start_ratatui_v2_v3.json", V2).await;
        mount_relation(&server, BASE, V2, MB_OLD, "diverged").await;
        mount_relation(&server, BASE, V3, MB_OLD, "diverged").await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(V2, V3))
                    .query_param("page", "2");
                then.status(200)
                    .json_body(fixture("compare_page2_ratatui_v2_v3.json"));
            })
            .await;
        mount_answers(&server, "compare_answers_ratatui_v2_v3.json").await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("byteSize");
                then.status(200)
                    .json_body(fixture("blobs_at_ratatui_block.json"));
            })
            .await;
        assert!(
            gic_core::xray::compare::read(&gh, &cache, &id, V2, V3, clock)
                .await
                .unwrap()
        );
        let c = cache
            .version_compare(id.clone(), V2.into(), V3.into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(c.how, How::Rewritten);
        assert_eq!(
            (c.a_base.as_deref(), c.b_base.as_deref()),
            (Some(MB_OLD), Some(MB_OLD))
        );
        assert!(c.complete);
        let paths: Vec<&str> = c.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["ratatui-widgets/src/block.rs"]);
        assert_eq!(c.files[0].lines, Lines::NotCounted);
        assert_eq!(c.to_count(), [0]);
        let step =
            gic_core::xray::compare::count_step(&gh, &cache, &id, V2, V3, &Default::default())
                .await
                .unwrap();
        assert!(!step.more);
        assert!(step.bytes > 100_000, "{step:?}");
        let c = cache
            .version_compare(id.clone(), V2.into(), V3.into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            c.files[0].lines,
            Lines::Counted {
                additions: 17,
                deletions: 8
            }
        );
        assert_eq!(
            c.totals(),
            Some(gic_core::xray::compare::Totals {
                additions: 17,
                deletions: 8,
                not_counted: 0,
                was: None,
            })
        );
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        mock.assert_async().await;
    }

    /// NEX-345: `xray compare --sync` reads the PR and its commits, then
    /// the compare its versions name (v3 and v2 given the other way
    /// round), and counts the amended file from its blobs (17 added, 8
    /// removed). A second sync reads the PR again, but neither the
    /// compare nor the blobs: a compare of two commits never changes.
    #[tokio::test]
    async fn xray_compare_sync_reads_and_counts_a_compare_once() {
        use gic_core::xray::compare::Lines;
        let (dir, cache, id, _) = stored_tree("compare-sync").await;
        let (server, gh) = setup().await;
        let detail = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("fragment Detail");
                then.status(200)
                    .json_body(fixture("pr_detail_ratatui_1997.json"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("changedFilesIfAvailable");
                then.status(200)
                    .json_body(fixture("pr_commits_ratatui_1997.json"));
            })
            .await;
        let start = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("object(oid: $a)")
                    .json_body_includes(json!({ "variables": { "a": V2 } }).to_string());
                then.status(200)
                    .json_body(fixture("compare_start_ratatui_v2_v3.json"));
            })
            .await;
        mount_relation(&server, BASE, V2, MB_OLD, "diverged").await;
        mount_relation(&server, BASE, V3, MB_OLD, "diverged").await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(V2, V3))
                    .query_param("page", "2");
                then.status(200)
                    .json_body(fixture("compare_page2_ratatui_v2_v3.json"));
            })
            .await;
        mount_answers(&server, "compare_answers_ratatui_v2_v3.json").await;
        let blobs = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("byteSize");
                then.status(200)
                    .json_body(fixture("blobs_at_ratatui_block.json"));
            })
            .await;
        let target = gic_core::grammar::PrTarget::parse("ratatui/ratatui#1997").unwrap();
        for _ in 0..2 {
            gic_core::agent::read_xray_compare(&gh, &cache, &target, ("v3", "v2"), clock)
                .await
                .unwrap();
        }
        let c = cache
            .version_compare(id.clone(), V2.into(), V3.into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            c.files[0].lines,
            Lines::Counted {
                additions: 17,
                deletions: 8
            }
        );
        detail.assert_calls_async(2).await;
        start.assert_calls_async(1).await;
        blobs.assert_calls_async(1).await;
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// NEX-244: GitHub sends a file in another encoding as changed text
    /// (git/git `t/t3900/ISO8859-1.txt`: 15 bytes, 24 of text, with
    /// replacement characters). Counting asks each blob's size and stores
    /// "not UTF-8 text", never counts of the changed text. The answer is
    /// ratatui's two blobs with the newer one swapped for the Latin-1
    /// file's real node.
    #[tokio::test]
    async fn a_file_in_another_encoding_is_not_counted() {
        use gic_core::xray::compare::{How, Lines};
        let (dir, cache, id, _) = stored_tree("compare-not-utf8").await;
        cache
            .record_version_compare(
                id.clone(),
                one_file(
                    How::Rewritten,
                    V2,
                    V3,
                    compared(BLOCK, Some(BLOCK_V2), Some(BLOCK_V3), Lines::NotCounted),
                ),
            )
            .await
            .unwrap();
        let mut answer = fixture("blobs_at_ratatui_block.json");
        let latin1 =
            fixture("blobs_at_git_latin1_submodule.json")["data"]["repository"]["b0"].clone();
        answer["data"]["repository"]["b1"] = latin1;
        let (server, gh) = setup().await;
        let mock = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("byteSize")
                    .json_body_includes(
                        json!({ "variables": { "e0": BLOCK_V2, "e1": BLOCK_V3 } }).to_string(),
                    );
                then.status(200).json_body(answer);
            })
            .await;
        let step =
            gic_core::xray::compare::count_step(&gh, &cache, &id, V2, V3, &Default::default())
                .await
                .unwrap();
        assert!(!step.more);
        let c = cache
            .version_compare(id.clone(), V2.into(), V3.into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(c.files[0].lines, Lines::NotUtf8);
        assert_eq!(c.to_count(), Vec::<usize>::new(), "never counted again");
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        mock.assert_async().await;
    }

    // NEX-233 part 3: the line diff of one file between two versions.
    const BLOCK: &str = "ratatui-widgets/src/block.rs";
    const BLOCK_V2: &str = "499ba0b5a86918d54696fac10d334393db4480a7";
    const BLOCK_V3: &str = "a6cc9e1ba749ef22b78da7707c33e534c470b34e";
    const CLI_A: &str = "2fc237757b18c4ad69e8068693614feceaf2cd58";
    const CLI_GO: &str = "internal/globalflags/cache.go";
    const CLI_GO_B: &str = "837cb98007bf8d9031a51579a54d2f0211f12409";

    /// One file compared, as part 2 stores it.
    fn one_file(
        how: gic_core::xray::compare::How,
        a: &str,
        b: &str,
        f: gic_core::xray::compare::CompareFile,
    ) -> gic_core::xray::compare::Compare {
        gic_core::xray::compare::Compare {
            a: a.into(),
            b: b.into(),
            base_oid: BASE.into(),
            a_base: Some(MB_OLD.into()),
            b_base: Some(MB_OLD.into()),
            how,
            files: vec![f],
            complete: true,
            fetched_at_ms: clock(),
            own_complete: (how == gic_core::xray::compare::How::NewBase).then_some(true),
        }
    }

    fn compared(
        path: &str,
        a_blob: Option<&str>,
        b_blob: Option<&str>,
        lines: gic_core::xray::compare::Lines,
    ) -> gic_core::xray::compare::CompareFile {
        gic_core::xray::compare::CompareFile {
            path: path.into(),
            previous_path: None,
            status: gic_core::diff::FileStatus::Modified,
            dir: false,
            a_blob: a_blob.map(String::from),
            b_blob: b_blob.map(String::from),
            lines,
            from_base: None,
        }
    }

    fn fixture_text(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    /// ratatui#1997 v2 → v3 (an amend): the two real blobs of block.rs
    /// give `git diff`'s hunks exactly (`git diff --no-index` of the two
    /// blobs, kept as a fixture) and the compare's counts, +17 −8.
    #[test]
    fn two_real_blobs_give_git_diffs_hunks() {
        use gic_core::xray::version_diff::unified;
        let blobs = fixture("compare_blobs_ratatui_block.json");
        let text = |k: &str| {
            blobs["data"]["repository"][k]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let (old, new) = (text("b0"), text("b1"));
        let long = Duration::from_secs(30);
        let u = unified(&old, &new, long).unwrap();
        assert_eq!((u.additions, u.deletions), (17, 8));
        assert_eq!(
            Some((u.additions, u.deletions)),
            gic_core::xray::compare::count_lines(&old, &new, long),
            "the numbers the compare stores"
        );
        // git's text after the second `@@` is its guess of the function
        // around a hunk; gic writes none.
        let git: Vec<String> = fixture_text("git_diff_ratatui_block_v2_v3.patch")
            .lines()
            .skip_while(|l| !l.starts_with("@@"))
            .map(|l| match l.strip_prefix("@@ ") {
                Some(rest) => format!("@@ {} @@", rest.split(" @@").next().unwrap()),
                None => l.to_owned(),
            })
            .collect();
        assert_eq!(u.patch, git.join("\n"));
    }

    /// cli/cli#14781, a plain push: GitHub's compare patch of cache.go
    /// and the diff of its two real blobs (read through `blobs_at`) give
    /// the same lines and counts (+4 −19): either path shows one diff.
    #[test]
    fn a_github_patch_and_the_blobs_give_the_same_diff() {
        use gic_core::diff::{Hunk, LineKind, parse_patch};
        let compare = fixture("compare_files_cli_14781.json");
        let f = compare["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["filename"] == CLI_GO)
            .unwrap();
        let github = parse_patch(f["patch"].as_str().unwrap()).unwrap();
        let blobs = fixture("blobs_at_cli_cache_go.json");
        let text = |k: &str| {
            blobs["data"]["repository"][k]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let u = gic_core::xray::version_diff::unified(
            &text("b0"),
            &text("b1"),
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!((u.additions, u.deletions), (4, 19));
        let lines = |hunks: &[Hunk]| -> Vec<(LineKind, Option<u32>, Option<u32>, String)> {
            hunks
                .iter()
                .flat_map(|h| &h.lines)
                .map(|l| (l.kind, l.old, l.new, l.text.clone()))
                .collect()
        };
        assert_eq!(lines(&parse_patch(&u.patch).unwrap()), lines(&github));
    }

    /// The stored v2 → v3 compare: Enter on block.rs reads both blobs by
    /// oid in one query and builds the diff, +17 −8, with syntax colour
    /// and the newer text. A plain push reads the older blob by its path
    /// at the older head. Nothing is stored.
    #[tokio::test]
    async fn a_version_diff_reads_both_blobs_in_one_query() {
        use gic_core::xray::compare::{How, Lines};
        let (dir, cache, id, _) = stored_tree("version-diff").await;
        let (server, gh) = setup().await;
        cache
            .record_version_compare(
                id.clone(),
                one_file(
                    How::Rewritten,
                    V2,
                    V3,
                    compared(BLOCK, Some(BLOCK_V2), Some(BLOCK_V3), Lines::NotCounted),
                ),
            )
            .await
            .unwrap();
        let mock1 = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("object(expression: $e0)").json_body_includes(json!({ "variables": { "owner": "ratatui", "name": "ratatui", "e0": BLOCK_V2, "e1": BLOCK_V3 } }).to_string());
                then.status(200).json_body(fixture("blobs_at_ratatui_block.json"));
            })
            .await;
        let before = cache
            .version_compare(id.clone(), V2.into(), V3.into())
            .await
            .unwrap();
        let (d, job) =
            gic_core::xray::version_diff::read(Some(&gh), &cache, &id, V2, V3, BLOCK, clock)
                .await
                .unwrap();
        let file = &d.rows.diff.files[0];
        assert_eq!((file.additions, file.deletions), (17, 8));
        assert!(d.text.is_some());
        let colours = job.unwrap().run();
        assert!(colours.painted.is_some(), "Rust takes syntax colour");
        assert!(colours.text.is_some());
        assert_eq!(
            cache
                .version_compare(id.clone(), V2.into(), V3.into())
                .await
                .unwrap(),
            before,
            "nothing stored"
        );
        // A plain push (cli/cli#14781's cache.go): GitHub's patch and
        // counts, the ones the compare's row shows (review of #283); only
        // the newer blob is read, for colour and context.
        cache
            .record_version_compare(
                id.clone(),
                one_file(
                    How::Pushed,
                    CLI_A,
                    V3,
                    compared(
                        CLI_GO,
                        None,
                        Some(CLI_GO_B),
                        Lines::Counted {
                            additions: 4,
                            deletions: 19,
                        },
                    ),
                ),
            )
            .await
            .unwrap();
        let compare = fixture("compare_files_cli_14781.json");
        let github_patch = compare["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["filename"] == CLI_GO)
            .unwrap()["patch"]
            .as_str()
            .unwrap()
            .to_owned();
        let pushed = MockServer::start_async().await;
        let gh2 = client(&pushed, fast());
        let mock2 = pushed
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(CLI_A, V3))
                    .query_param("per_page", "1");
                then.status(200).json_body(compare.clone());
            })
            .await;
        let blobs = fixture("blobs_at_cli_cache_go.json");
        let mock3 = pushed
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(json!({ "variables": { "e0": CLI_GO_B } }).to_string());
                then.status(200).json_body(json!({ "data": { "repository": { "b0": blobs["data"]["repository"]["b1"] } } }));
            })
            .await;
        let (d, job) =
            gic_core::xray::version_diff::read(Some(&gh2), &cache, &id, CLI_A, V3, CLI_GO, clock)
                .await
                .unwrap();
        let file = &d.rows.diff.files[0];
        assert_eq!((file.additions, file.deletions), (4, 19), "GitHub's counts");
        assert_eq!(file.patch.as_deref(), Some(github_patch.as_str()));
        assert!(d.text.is_some(), "the newer text, for the lines around");
        assert!(job.unwrap().run().painted.is_some());
        // No patch from GitHub for it: both blobs, the older by its path.
        let mut no_patch = compare.clone();
        for f in no_patch["files"].as_array_mut().unwrap() {
            if f["filename"] == CLI_GO {
                f.as_object_mut().unwrap().remove("patch");
            }
        }
        let bare = MockServer::start_async().await;
        let gh3 = client(&bare, fast());
        bare.mock_async(|when, then| {
            when.method("GET").path(compare_path(CLI_A, V3));
            then.status(200).json_body(no_patch);
        })
        .await;
        let mock4 = bare
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": {
                        "e0": format!("{CLI_A}^{{tree}}:{CLI_GO}"),
                        "e1": CLI_GO_B,
                    } })
                    .to_string(),
                );
                then.status(200).json_body(blobs);
            })
            .await;
        let (d, _) =
            gic_core::xray::version_diff::read(Some(&gh3), &cache, &id, CLI_A, V3, CLI_GO, clock)
                .await
                .unwrap();
        let file = &d.rows.diff.files[0];
        assert_eq!((file.additions, file.deletions), (4, 19));
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        mock1.assert_async().await;
        mock2.assert_async().await;
        mock3.assert_async().await;
        mock4.assert_async().await;
    }

    /// git/git at v2.50.0: a Latin-1 file comes as changed text (15
    /// bytes, 24 of text): "not UTF-8 text". A submodule has no blob; its
    /// directory names it as a `commit` entry. A path no tree names is
    /// missing.
    #[tokio::test]
    async fn other_encodings_and_submodules_say_what_they_are() {
        use gic_core::xray::version_diff::{BlobAt, Fetched};
        const GIT: &str = "16bd9f20a403117f2e0d9bcda6c6e621d3763e77";
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("byteSize");
                then.status(200)
                    .json_body(fixture("blobs_at_git_latin1_submodule.json"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("entries")
                    .json_body_includes(
                        json!({ "variables": { "e0": format!("{GIT}^{{tree}}:") } }).to_string(),
                    );
                then.status(200)
                    .json_body(fixture("blobs_at_entries_git.json"));
            })
            .await;
        let at = |path: &str| BlobAt {
            oid: None,
            commit: GIT.into(),
            path: path.into(),
        };
        let got = gh
            .blobs_at(
                "git/git",
                &[at("t/t3900/ISO8859-1.txt"), at("sha1collisiondetection")],
            )
            .await
            .unwrap();
        assert_eq!(got, [Fetched::NotUtf8 { bytes: 24 }, Fetched::Submodule]);
        // The same answer for a path the root does not name: missing.
        let got = gh
            .blobs_at(
                "git/git",
                &[at("t/t3900/ISO8859-1.txt"), at("no-such-file")],
            )
            .await
            .unwrap();
        assert_eq!(got, [Fetched::NotUtf8 { bytes: 24 }, Fetched::Missing]);
    }

    /// Failure paths: a blob GitHub does not have (`null`), 403, 429, a
    /// timeout and malformed JSON each fail with their code; a compare
    /// after a rebase is refused before anything is read. The stored
    /// compare stays as it was.
    #[tokio::test]
    async fn a_failed_version_diff_says_why_and_stores_nothing() {
        use gic_core::xray::compare::{How, Lines};
        let (dir, cache, id, _) = stored_tree("version-diff-fails").await;
        let stored = one_file(
            How::Rewritten,
            V2,
            V3,
            compared(BLOCK, Some(BLOCK_V2), Some(BLOCK_V3), Lines::NotCounted),
        );
        cache
            .record_version_compare(id.clone(), stored.clone())
            .await
            .unwrap();
        let read = |gh: GitHub| {
            let (cache, id) = (cache.clone(), id.clone());
            async move {
                gic_core::xray::version_diff::read(Some(&gh), &cache, &id, V2, V3, BLOCK, clock)
                    .await
                    .unwrap_err()
            }
        };
        let mut gone = fixture("compare_blobs_ratatui_block.json");
        gone["data"]["repository"]["b0"] = Value::Null;
        // The same mock answers the look in each side's directory, which
        // names it as a file, not a submodule (NEX-365: an answer
        // without its alias fails the read).
        let entries = json!({ "entries": [{ "name": "block.rs", "type": "blob" }] });
        gone["data"]["repository"]["t0"] = entries.clone();
        gone["data"]["repository"]["t1"] = entries;
        let fast_timeout = Pacing {
            request_timeout: Duration::from_millis(150),
            ..fast()
        };
        let cases: Vec<(&str, Answer, ErrorCode, Pacing)> = vec![
            (
                "null blob",
                answer(move |then| then.status(200).json_body(gone.clone())),
                ErrorCode::NotFound,
                fast(),
            ),
            (
                "403",
                answer(|then| {
                    then.status(403)
                        .json_body(json!({ "message": "Forbidden" }))
                }),
                ErrorCode::Host,
                fast(),
            ),
            (
                "429",
                answer(|then| then.status(429).body("slow down")),
                ErrorCode::RateLimited,
                fast(),
            ),
            (
                "timeout",
                answer(|then| {
                    then.status(200)
                        .json_body(json!({}))
                        .delay(Duration::from_secs(1))
                }),
                ErrorCode::Network,
                fast_timeout,
            ),
            (
                "malformed",
                answer(|then| then.status(200).body("{\"data\": {\"repository\": ")),
                ErrorCode::Host,
                fast(),
            ),
        ];
        for (name, send, code, pacing) in cases {
            let server = MockServer::start_async().await;
            server
                .mock_async(|when, then| {
                    when.any_request();
                    then.and(send);
                })
                .await;
            let e = read(client(&server, pacing)).await;
            assert_eq!(e.code(), code, "{name}: {e}");
            assert_eq!(
                cache
                    .version_compare(id.clone(), V2.into(), V3.into())
                    .await
                    .unwrap()
                    .as_ref(),
                Some(&stored),
                "{name}"
            );
        }
        // NEX-247: after a rebase a file only the new base changed, and a
        // path whose base was not checked, say why with no request; so
        // does a head in the base.
        let mut moved = stored.clone();
        moved.how = How::NewBase;
        moved.b_base = Some(MB_NEW.into());
        let mut merged = stored.clone();
        merged.how = How::BaseNotKnown;
        merged.b_base = None;
        for (k, (mut c, from_base, said)) in [
            (
                moved.clone(),
                Some(true),
                "only the new base changed this file",
            ),
            (moved, None, "base not checked"),
            (merged, None, "base not known"),
        ]
        .into_iter()
        .enumerate()
        {
            c.files[0].from_base = from_base.filter(|_| c.how == How::NewBase);
            c.fetched_at_ms += 1 + k as i64;
            cache.record_version_compare(id.clone(), c).await.unwrap();
            let server = MockServer::start_async().await;
            let host = server
                .mock_async(|when, then| {
                    when.any_request();
                    then.status(500);
                })
                .await;
            let e = read(client(&server, fast())).await;
            assert!(e.to_string().contains(said), "{e}");
            host.assert_calls_async(0).await;
        }
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // NEX-247: cli/cli#14768, a force push that moved the base
    // (04b3929 → 831b934). internal/attachments/client_test.go: v1's
    // change has two hunks (+3 −3); the new base took the first, so v2's
    // change is the second alone (+1 −1).
    const CLI_V1: &str = "04b392947395d0fc415e8fc028b358707f4df18c";
    const CLI_V2: &str = "831b9343fa77c2f11f521a49fd01da2d2d007b8e";
    const CLI_MB_V1: &str = "2761962e6aefc7436f2cf947958bead70e60cb87";
    const CLI_MB_V2: &str = "b593e2156abaf47e9d52e7f64566e0bffe051f1a";
    const CLI_TEST_GO: &str = "internal/attachments/client_test.go";
    const CLI_TEST_V1: &str = "2358f1e616c3dcf7b616ff110ea9646b1a7e8b43";
    const CLI_TEST_V2: &str = "0f3a6c9525f4d80d7bed7ce4cbd2c98f6d941dd8";

    /// The compare of cli/cli#14768 v1 → v2 as part 2 stores it, with the
    /// one file. The PR stored for it is ratatui#1997's (`stored_tree`);
    /// only the host's answers matter.
    fn cli_rebased() -> gic_core::xray::compare::Compare {
        use gic_core::xray::compare::{How, Lines, Own, Size};
        let mut f = compared(
            CLI_TEST_GO,
            Some(CLI_TEST_V1),
            Some(CLI_TEST_V2),
            Lines::Own(Own {
                now: Size {
                    additions: 1,
                    deletions: 1,
                },
                was: Size {
                    additions: 3,
                    deletions: 3,
                },
            }),
        );
        f.from_base = Some(false);
        let mut c = one_file(How::NewBase, CLI_V1, CLI_V2, f);
        c.a_base = Some(CLI_MB_V1.into());
        c.b_base = Some(CLI_MB_V2.into());
        c
    }

    /// Each version's own change of cli/cli#14768 (real answers, cut to
    /// six files), as the stored PR's repo answers it.
    async fn mount_cli_own(server: &MockServer) -> Vec<Mock<'_>> {
        let mut mocks = Vec::new();
        for (base, head, name) in [
            (CLI_MB_V1, CLI_V1, "compare_own_cli_14768_v1.json"),
            (CLI_MB_V2, CLI_V2, "compare_own_cli_14768_v2.json"),
        ] {
            mocks.push(mount_own(server, base, head, name).await);
        }
        mocks
    }

    /// The one blob query the line diff sends for colour: both heads by
    /// oid, both merge bases by path.
    async fn mount_cli_blobs(server: &MockServer, answer: Value) -> Mock<'_> {
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("byteSize")
                    .json_body_includes(
                        json!({ "variables": {
                            "e0": CLI_TEST_V1,
                            "e1": CLI_TEST_V2,
                            "e2": format!("{CLI_MB_V1}^{{tree}}:{CLI_TEST_GO}"),
                            "e3": format!("{CLI_MB_V2}^{{tree}}:{CLI_TEST_GO}"),
                        } })
                        .to_string(),
                    );
                then.status(200).json_body(answer);
            })
            .await
    }

    /// Review of #294: the PR's files after a rebase are those whose own
    /// change differs between the versions, from GitHub's own lists. On
    /// cli/cli#14768 the new base took most of v1: api/http_client.go is
    /// the same file at both heads (the walk never lists it), but v1's own
    /// change to it was +89 −24 and v2's is +85 −27, so it is the PR's
    /// ('='). The Makefile change is the same in both: not listed. A file
    /// only one version changes has an empty change in the other. Counts
    /// are GitHub's, never a blob's.
    #[tokio::test]
    async fn the_prs_files_after_a_rebase_come_from_each_versions_own_change() {
        use gic_core::xray::compare::{Lines, Own, Size, own_files};
        let (server, gh) = setup().await;
        let cli_own = mount_cli_own(&server).await;
        let own_a = gh.own_change(600_886_023, CLI_MB_V1, CLI_V1).await.unwrap();
        let own_b = gh.own_change(600_886_023, CLI_MB_V2, CLI_V2).await.unwrap();
        assert!(own_a.complete && own_b.complete);
        // The walk lists the paths whose heads differ.
        let walked: Vec<_> = [
            "go.mod",
            CLI_TEST_GO,
            "internal/config/migrate_test.go",
            "pkg/cmd/status/status.go",
        ]
        .iter()
        .map(|p| {
            let mut f = compared(p, Some(CLI_TEST_V1), Some(CLI_TEST_V2), Lines::NotCounted);
            f.from_base = Some(false);
            f
        })
        .collect();
        let (files, complete, whole) = own_files(walked, true, &own_a, &own_b);
        assert!(complete && whole);
        let lines = |p: &str| {
            files
                .iter()
                .find(|f| f.path == p)
                .map(|f| (f.status.letter(), f.lines))
        };
        let own = |now: (u64, u64), was: (u64, u64)| {
            Lines::Own(Own {
                now: Size {
                    additions: now.0,
                    deletions: now.1,
                },
                was: Size {
                    additions: was.0,
                    deletions: was.1,
                },
            })
        };
        assert_eq!(
            lines("api/http_client.go"),
            Some(('=', own((85, 27), (89, 24))))
        );
        assert_eq!(lines("go.mod"), Some(('M', own((1, 1), (12, 12)))));
        assert_eq!(lines(CLI_TEST_GO), Some(('M', own((1, 1), (3, 3)))));
        assert_eq!(
            lines("internal/config/migrate_test.go"),
            Some(('M', own((0, 0), (6, 6))))
        );
        assert_eq!(
            lines("pkg/cmd/status/status.go"),
            Some(('M', own((2, 1), (0, 0))))
        );
        assert_eq!(lines("Makefile"), None, "the same change in both versions");
        assert_eq!(files.len(), 5);
        // A list GitHub cut at 300 files: no total.
        let mut cut = (*own_a).clone();
        cut.complete = false;
        let (_, complete, whole) = own_files(Vec::new(), true, &cut, &own_b);
        assert!(!complete && !whole);
        for mock in &cli_own {
            mock.assert_async().await;
        }
    }

    /// Review of #294: a rename the PR makes in both versions counts as
    /// GitHub counts it, never as a whole new file. rust-lang/rust#161457
    /// a068654 → c51c5c0 (the bases differ): the PR renames
    /// `…-2.stderr` to `…-2.old.stderr` in both; the older version only
    /// renames it (no patch, 0/0: no count, as a changed binary reads the
    /// same), the newer also changes one line (+1 −1).
    #[tokio::test]
    async fn a_rename_counts_as_github_counts_it() {
        use gic_core::xray::compare::{Lines, own_files};
        let (base_a, a) = (
            "3cabe36ceb022e2f56d4d330b1e2886f31117f18",
            "a0686548786c8ac731844dfa86833dd653b14394",
        );
        let (base_b, b) = (
            "824336ad4127ce295849937a24c08a4aeff6ada7",
            "c51c5c0c18644d72d5501daf13f794aacb46074b",
        );
        let renamed =
            "tests/ui/borrowck/alias-liveness/tait-hidden-erased-unsoundness-2.old.stderr";
        let (server, gh) = setup().await;
        let own1 = mount_own(&server, base_a, a, "compare_own_rust_161457_a068654.json").await;
        let own2 = mount_own(&server, base_b, b, "compare_own_rust_161457_c51c5c0.json").await;
        let own_a = gh.own_change(600_886_023, base_a, a).await.unwrap();
        let own_b = gh.own_change(600_886_023, base_b, b).await.unwrap();
        // The heads hold other blobs at the new path, so the walk lists it.
        let mut walked = compared(
            renamed,
            Some("ce797ccf40c9093435556ab441ac40fdf35361bd"),
            Some("c28da2ab0e8e31c309fa928d4b4d8abeaefb72ef"),
            Lines::NotCounted,
        );
        walked.from_base = Some(false);
        let (files, ..) = own_files(vec![walked], true, &own_a, &own_b);
        let f = files.iter().find(|f| f.path == renamed).unwrap();
        assert_eq!(
            f.previous_path.as_deref(),
            Some("tests/ui/borrowck/alias-liveness/tait-hidden-erased-unsoundness-2.stderr")
        );
        assert_eq!(f.lines, Lines::NotGiven, "no count for the bare rename");
        assert_eq!(f.from_base, Some(false), "the patches differ");
        assert_eq!(files.len(), 1, "the other file's change is the same");
        // Its line view: the older version sends no patch, so none.
        let older = own_a.file(renamed).unwrap();
        assert_eq!(
            gic_core::xray::interdiff::patch_of(&own_a, Some(older), "older")
                .unwrap()
                .0,
            gic_core::xray::interdiff::Patch::NotSent
        );
        own1.assert_async().await;
        own2.assert_async().await;
    }

    /// Review of #294: GitHub counts a file too large to show but sends
    /// no patch (microsoft/TypeScript 2407979: dom.generated.d.ts +6645
    /// −3113, mappedTypeRecursiveInference.types +20 −20). Both versions
    /// with the same blob: the same change, not listed. Another blob (the
    /// real answer with one value changed): not known, listed with its
    /// counts, never the PR's for sure and never "no change".
    #[tokio::test]
    async fn a_file_with_counts_and_no_patch_is_not_known() {
        use gic_core::xray::compare::{Lines, Own, Size, own_files};
        let (server, gh) = setup().await;
        let (base_a, a) = ("1".repeat(40), "2".repeat(40));
        let (base_b, b) = ("3".repeat(40), "4".repeat(40));
        let own1 = mount_own(&server, &base_a, &a, "compare_own_ts_2407979.json").await;
        let mut other = fixture("compare_own_ts_2407979.json");
        other["files"][0]["sha"] = json!("5".repeat(40));
        server
            .mock_async(|when, then| {
                when.method("GET").path(compare_path(&base_b, &b));
                then.status(200).json_body(other);
            })
            .await;
        let own_a = gh.own_change(600_886_023, &base_a, &a).await.unwrap();
        let own_b = gh.own_change(600_886_023, &base_b, &b).await.unwrap();
        let dom = "src/lib/dom.generated.d.ts";
        assert_eq!(
            own_a.file(dom).unwrap().lines,
            Lines::Counted {
                additions: 6645,
                deletions: 3113
            }
        );
        assert!(own_a.file(dom).unwrap().patch.is_none());
        let (same, ..) = own_files(Vec::new(), true, &own_a, &own_a);
        assert!(same.is_empty(), "the same blobs: the same change");
        let (files, ..) = own_files(Vec::new(), true, &own_a, &own_b);
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(files[0].path, dom);
        assert_eq!(files[0].from_base, None, "not known");
        let big = Size {
            additions: 6645,
            deletions: 3113,
        };
        assert_eq!(files[0].lines, Lines::Own(Own { now: big, was: big }));
        // Its line view says GitHub sends no patch and keeps the counts.
        let (p, size, _) =
            gic_core::xray::interdiff::patch_of(&own_b, own_b.file(dom), "newer").unwrap();
        assert_eq!(
            (p, size),
            (gic_core::xray::interdiff::Patch::NotSent, Some(big))
        );
        own1.assert_async().await;
    }

    /// Review of #294: a binary renamed and changed between package
    /// versions (yarnpkg/berry 3ad9e35, `.yarn/cache` zips) comes with no
    /// patch and 0/0, like a bare rename: no count, never "+0 −0".
    #[tokio::test]
    async fn a_renamed_binary_has_no_count() {
        use gic_core::xray::compare::Lines;
        let (server, gh) = setup().await;
        let (base, head) = ("1".repeat(40), "2".repeat(40));
        let own1 = mount_own(&server, &base, &head, "compare_own_berry_3ad9e35.json").await;
        let own = gh.own_change(600_886_023, &base, &head).await.unwrap();
        let zips: Vec<_> = own
            .files
            .iter()
            .filter(|f| f.path.ends_with(".zip"))
            .collect();
        assert_eq!(zips.len(), 3);
        assert!(
            zips.iter()
                .all(|f| f.lines == Lines::NotGiven && f.previous_path.is_some())
        );
        let pnp = own.file(".pnp.cjs").unwrap();
        assert_eq!(
            pnp.lines,
            Lines::Counted {
                additions: 122,
                deletions: 144
            }
        );
        own1.assert_async().await;
    }

    /// Enter on cli/cli#14768's client_test.go: the patch of patches of
    /// GitHub's two own patches, line for line what `git range-diff`
    /// prints for the two versions (built from the four real blobs in a
    /// scratch repo; GitHub's section text is git's function name): v1's
    /// first hunk dropped, the second kept. Its counts are GitHub's, the
    /// compare's; its colour comes from the four blobs. Nothing is stored.
    #[tokio::test]
    async fn a_rebased_file_shows_the_prs_own_change_as_a_patch_of_patches() {
        use gic_core::xray::version_diff::Kind;
        let (dir, cache, id, _) = stored_tree("compare-interdiff").await;
        cache
            .record_version_compare(id.clone(), cli_rebased())
            .await
            .unwrap();
        let (server, gh) = setup().await;
        let cli_own = mount_cli_own(&server).await;
        let blobs = mount_cli_blobs(&server, fixture("blobs_at_cli_client_test_rebase.json")).await;
        let before = cache
            .version_compare(id.clone(), CLI_V1.into(), CLI_V2.into())
            .await
            .unwrap();
        let (d, job) = gic_core::xray::version_diff::read(
            Some(&gh),
            &cache,
            &id,
            CLI_V1,
            CLI_V2,
            CLI_TEST_GO,
            clock,
        )
        .await
        .unwrap();
        let Kind::Changes { own: Some(own) } = d.kind else {
            panic!("{:?}", d.kind)
        };
        assert_eq!((own.now.additions, own.now.deletions), (1, 1));
        assert_eq!((own.was.additions, own.was.deletions), (3, 3));
        // `git range-diff base_a..a base_b..b` of the four blobs (2.50),
        // kept as a fixture: its file's lines, without the four-space
        // indent and the file name in its hunk starts. gic's text adds
        // one hunk row first.
        let git: Vec<String> = fixture_text("range_diff_cli_client_test.txt")
            .lines()
            .skip_while(|l| !l.contains("## internal/attachments/client_test.go ##"))
            .skip(1)
            .map(|l| {
                l.strip_prefix("    ")
                    .unwrap()
                    .replace(&format!("@@ {CLI_TEST_GO}: "), "@@ ")
            })
            .collect();
        assert_eq!(git.len(), 14);
        assert_eq!(
            d.rows.diff.files[0].patch.as_deref(),
            Some(format!("@@ from the start of both changes @@\n{}", git.join("\n")).as_str())
        );
        assert!(job.unwrap().run().painted.is_some(), "Go takes colour");
        assert_eq!(
            cache
                .version_compare(id.clone(), CLI_V1.into(), CLI_V2.into())
                .await
                .unwrap(),
            before,
            "nothing stored"
        );
        // Review of #294: each version's own change is kept for the
        // session: asked again, it costs no request (each mock expects
        // one).
        for (base, head) in [(CLI_MB_V1, CLI_V1), (CLI_MB_V2, CLI_V2)] {
            let again = gh.own_change(600_886_023, base, head).await.unwrap();
            assert!(again.file(CLI_TEST_GO).is_some());
        }
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        for mock in &cli_own {
            mock.assert_async().await;
        }
        blobs.assert_async().await;
    }

    /// Failure paths after a rebase: 403, 429, a timeout and malformed
    /// JSON from GitHub's own-change compares each fail the line diff with
    /// their code, and the stored compare stays as it was. A blob GitHub
    /// answers `null` for (at a merge base, or a head) is not known: the
    /// lines stay as GitHub's patches say, only plain (review of #294:
    /// never "the PR added the whole file").
    #[tokio::test]
    async fn a_failed_patch_of_patches_says_why_and_stores_nothing() {
        let (dir, cache, id, _) = stored_tree("interdiff-fails").await;
        cache
            .record_version_compare(id.clone(), cli_rebased())
            .await
            .unwrap();
        let stored = cache
            .version_compare(id.clone(), CLI_V1.into(), CLI_V2.into())
            .await
            .unwrap();
        let fast_timeout = Pacing {
            request_timeout: Duration::from_millis(150),
            ..fast()
        };
        let cases: Vec<(&str, Answer, ErrorCode, Pacing)> = vec![
            (
                "403",
                answer(|then| {
                    then.status(403)
                        .json_body(json!({ "message": "Forbidden" }))
                }),
                ErrorCode::Host,
                fast(),
            ),
            (
                "429",
                answer(|then| then.status(429).body("slow down")),
                ErrorCode::RateLimited,
                fast(),
            ),
            (
                "timeout",
                answer(|then| {
                    then.status(200)
                        .json_body(json!({}))
                        .delay(Duration::from_secs(1))
                }),
                ErrorCode::Network,
                fast_timeout,
            ),
            (
                "malformed",
                answer(|then| then.status(200).body("{\"files\": [")),
                ErrorCode::Host,
                fast(),
            ),
        ];
        let read = |gh: GitHub| {
            let (cache, id) = (cache.clone(), id.clone());
            async move {
                gic_core::xray::version_diff::read(
                    Some(&gh),
                    &cache,
                    &id,
                    CLI_V1,
                    CLI_V2,
                    CLI_TEST_GO,
                    clock,
                )
                .await
            }
        };
        for (name, send, code, pacing) in cases {
            let server = MockServer::start_async().await;
            server
                .mock_async(|when, then| {
                    when.any_request();
                    then.and(send);
                })
                .await;
            let e = read(client(&server, pacing)).await.unwrap_err();
            assert_eq!(e.code(), code, "{name}: {e}");
            assert_eq!(
                cache
                    .version_compare(id.clone(), CLI_V1.into(), CLI_V2.into())
                    .await
                    .unwrap(),
                stored,
                "{name}"
            );
        }
        // Both merge bases' blobs answered `null`, and no submodule in
        // their directories: the lines are GitHub's, unchanged, without
        // colour.
        let mut gone = fixture("blobs_at_cli_client_test_rebase.json");
        gone["data"]["repository"]["b2"] = Value::Null;
        gone["data"]["repository"]["b3"] = Value::Null;
        let server = MockServer::start_async().await;
        let cli_own = mount_cli_own(&server).await;
        let blobs = mount_cli_blobs(&server, gone).await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("entries");
                then.status(200).json_body(json!({ "data": { "repository": { "t0": { "entries": [] }, "t1": { "entries": [] } } } }));
            })
            .await;
        let (d, job) = read(client(&server, fast())).await.unwrap();
        let gic_core::xray::version_diff::Kind::Changes { own: Some(own) } = d.kind else {
            panic!("{:?}", d.kind)
        };
        assert_eq!(
            (own.was.additions, own.now.additions),
            (3, 1),
            "GitHub's counts"
        );
        assert!(
            d.rows.diff.files[0]
                .patch
                .as_deref()
                .is_some_and(|p| p.contains("-+func (c staticTokenConfig) ActiveTokenWithRefresh"))
        );
        assert_eq!(job.unwrap().run().painted, None, "plain, never guessed");
        for mock in &cli_own {
            mock.assert_async().await;
        }
        blobs.assert_async().await;
        // Review of #294: reading the blobs for colour is rate-limited:
        // the lines show all the same, plain, and say why.
        let server = MockServer::start_async().await;
        let cli_own = mount_cli_own(&server).await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("byteSize");
                then.status(429).body("slow down");
            })
            .await;
        let (d, job) = read(client(&server, fast())).await.unwrap();
        assert!(
            d.colour_error
                .as_deref()
                .is_some_and(|e| e.contains("rate")),
            "{:?}",
            d.colour_error
        );
        assert!(
            d.rows.diff.files[0]
                .patch
                .as_deref()
                .is_some_and(|p| p.contains("-+func (c staticTokenConfig) ActiveTokenWithRefresh"))
        );
        assert_eq!(job.unwrap().run().painted, None);
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
        for mock in &cli_own {
            mock.assert_async().await;
        }
    }

    /// Each version's own change: page 1 of GitHub's compare of its merge
    /// base and its head (NEX-247).
    async fn mount_own<'a>(server: &'a MockServer, base: &str, head: &str, name: &str) -> Mock<'a> {
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(base, head))
                    .query_param("per_page", "1")
                    .query_param_missing("page");
                then.status(200).json_body(fixture(name));
            })
            .await
    }

    /// v3 → the group after it: the group merged the base, so the merge
    /// bases differ. The four trees are walked together: 42 paths are
    /// the base's own (each head holds what its merge base holds; 20 of
    /// them whole directories, 19 folded unread); the 6 left are the PR's.
    /// No path is looked up one by one (review of #277: 82 paths and 2
    /// lookup queries before). NEX-247: each version's own change comes
    /// from GitHub's compare of its merge base and its head (one request
    /// each), with GitHub's counts: v3 changed only block.rs (+34), the
    /// group block.rs (+104 −1) and five demo files.
    #[tokio::test]
    async fn a_new_base_folds_the_bases_own_files() {
        use gic_core::xray::compare::{How, Lines, Own, Size};
        let (server, gh) = setup().await;
        // No path is looked up one by one.
        let lookups = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("expression");
                then.status(500);
            })
            .await;
        mount_start(&server, "compare_start_ratatui_v3_group.json", V3).await;
        mount_relation(&server, BASE, V3, MB_OLD, "diverged").await;
        mount_relation(&server, BASE, GROUP, MB_NEW, "diverged").await;
        mount_answers(&server, "compare_answers_ratatui_v3_group.json").await;
        let own1 = mount_own(&server, MB_OLD, V3, "compare_own_ratatui_v3.json").await;
        let own2 = mount_own(&server, MB_NEW, GROUP, "compare_own_ratatui_group.json").await;
        let c = gh.compare_versions(&ask(V3, GROUP), 9).await.unwrap();
        assert_eq!(c.how, How::NewBase);
        assert_eq!(c.fetched_at_ms, 9);
        assert_eq!(c.files.len(), 48);
        assert!(c.complete);
        assert_eq!(c.base_files().count(), 42);
        let folded = c.base_files().filter(|&i| c.files[i].dir).count();
        // 19 changed directories folded unread, and one the base added.
        assert_eq!(folded, 20, "whole directories of the base");
        assert!(c.pr_files().all(|i| !c.files[i].dir));
        let mut pr: Vec<&str> = c.pr_files().map(|i| c.files[i].path.as_str()).collect();
        pr.sort_unstable();
        assert_eq!(
            pr,
            [
                "examples/apps/demo2/src/tabs/about.rs",
                "examples/apps/demo2/src/tabs/recipe.rs",
                "examples/apps/demo2/src/tabs/traceroute.rs",
                "examples/apps/demo2/src/tabs/weather.rs",
                "examples/apps/popup/src/main.rs",
                "ratatui-widgets/src/block.rs",
            ]
        );
        let size = |additions, deletions| Size {
            additions,
            deletions,
        };
        let block = c.files.iter().find(|f| f.path == BLOCK).unwrap();
        assert_eq!(
            block.lines,
            Lines::Own(Own {
                now: size(104, 1),
                was: size(34, 0)
            })
        );
        let popup = c
            .files
            .iter()
            .find(|f| f.path == "examples/apps/popup/src/main.rs")
            .unwrap();
        assert_eq!(
            popup.lines,
            Lines::Own(Own {
                now: size(2, 4),
                was: size(0, 0)
            }),
            "v3 did not change it"
        );
        assert!(
            c.base_files()
                .all(|i| c.files[i].lines == Lines::NotCounted)
        );
        assert!(c.files.iter().all(|f| f.from_base.is_some()));
        let totals = c.totals().unwrap();
        assert_eq!((totals.additions, totals.deletions), (125, 17));
        assert_eq!(totals.was, Some(size(34, 0)));
        lookups.assert_calls_async(0).await;
        assert!(c.to_count().is_empty(), "GitHub counted them");
        let sorted = c.files.windows(2).all(|w| w[0].path <= w[1].path);
        assert!(sorted, "by path");
        own1.assert_async().await;
        own2.assert_async().await;
    }

    /// cli/cli#14781 v1 → v2: one merge base and v2 descends from v1, so
    /// GitHub's compare lists the files with its counts.
    #[tokio::test]
    async fn a_push_lists_githubs_files_and_counts() {
        use gic_core::xray::compare::{How, Lines};
        let (a, b) = (
            "2fc237757b18c4ad69e8068693614feceaf2cd58",
            "2e734c0e0a194e9b323e1b2aea98aea16b0f49d7",
        );
        let base = "a81663f7d80d620b092dab3056778a79ff3e279c";
        let mb = "ed40e856ffecd31286733876c613a2d3745e12bd";
        let (server, gh) = setup().await;
        let mut start = fixture("compare_start_ratatui_v2_v3.json");
        start["data"]["node"]["baseRefOid"] = json!(base);
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(start);
            })
            .await;
        let rel = |from: &str, to: &str| format!("/repositories/212613049/compare/{from}...{to}");
        for (from, to, status) in [
            (base, a, "diverged"),
            (base, b, "diverged"),
            (a, b, "ahead"),
        ] {
            let mut answer = fixture("compare_page2_ratatui_v3.json");
            answer["merge_base_commit"]["sha"] = json!(if from == a { a } else { mb });
            answer["status"] = json!(status);
            server
                .mock_async(|when, then| {
                    when.method("GET")
                        .path(rel(from, to))
                        .query_param("page", "2");
                    then.status(200).json_body(answer);
                })
                .await;
        }
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(rel(a, b))
                    .query_param("per_page", "1");
                then.status(200)
                    .json_body(fixture("compare_files_cli_14781.json"));
            })
            .await;
        let mut ask = ask(a, b);
        ask.repo_db_id = 212_613_049;
        let c = gh.compare_versions(&ask, 9).await.unwrap();
        assert_eq!(c.how, How::Pushed);
        assert_eq!(c.files.len(), 9);
        assert!(c.complete);
        let first = &c.files[0];
        assert_eq!(first.path, "docs/api-and-hosts.md");
        assert_eq!(
            first.lines,
            Lines::Counted {
                additions: 1,
                deletions: 1
            }
        );
        let added = c
            .files
            .iter()
            .find(|f| f.path == "internal/atomicfile/atomicfile.go")
            .unwrap();
        assert_eq!(added.status, gic_core::diff::FileStatus::Added);
        assert!(added.a_blob.is_none() && added.b_blob.is_some());
        assert!(c.totals().is_some());
    }

    /// A submodule the PR removed reads like an absent path at its merge
    /// base only through a path lookup; the tree says `commit`. It is not
    /// known, never folded; so is a path that is a file at a head and a
    /// directory at its merge base. A path the base alone changed folds
    /// (review of #277). The trees are made up, in GitHub's shape.
    #[tokio::test]
    async fn submodules_and_kind_changes_are_never_folded() {
        use gic_core::xray::compare::How;
        let (server, gh) = setup().await;
        let t = |c: char| c.to_string().repeat(40);
        let e = |name: &str, kind: &str, oid: char| json!({ "name": name, "type": kind, "oid": t(oid) });
        let mut start = fixture("compare_start_ratatui_v3_group.json");
        start["data"]["node"]["repository"]["a"]["tree"]["oid"] = json!(t('a'));
        start["data"]["node"]["repository"]["b"]["tree"]["oid"] = json!(t('b'));
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("object(oid: $a)");
                then.status(200).json_body(start);
            })
            .await;
        for (base, tree) in [(MB_OLD, 'c'), (MB_NEW, 'd')] {
            let mut answer = fixture("compare_page2_ratatui_v3.json");
            answer["merge_base_commit"]["sha"] = json!(base);
            answer["merge_base_commit"]["commit"]["tree"]["sha"] = json!(t(tree));
            let to = if base == MB_OLD { V3 } else { GROUP };
            server
                .mock_async(|when, then| {
                    when.method("GET").path(compare_path(BASE, to));
                    then.status(200).json_body(answer);
                })
                .await;
        }
        // a, b: the heads; c, d: their merge bases.
        let trees = json!({ "data": { "node": {
            "t0": { "entries": [ e("sub", "commit", '1'), e("doc", "blob", '2'), e("base.rs", "blob", '3') ] },
            "t1": { "entries": [ e("doc", "blob", '4'), e("base.rs", "blob", '5') ] },
            "t2": { "entries": [ e("sub", "commit", '1'), e("doc", "tree", '6'), e("base.rs", "blob", '3') ] },
            "t3": { "entries": [ e("doc", "blob", '4'), e("base.rs", "blob", '5') ] }
        } } });
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("entries");
                then.status(200).json_body(trees);
            })
            .await;
        // Neither version's own change lists a path (GitHub's shape, its
        // files cleared): the walk's answers stand.
        let mut none = fixture("compare_own_ratatui_v3.json");
        none["files"] = json!([]);
        for (base, head) in [(MB_OLD, V3), (MB_NEW, GROUP)] {
            server
                .mock_async(|when, then| {
                    when.method("GET")
                        .path(compare_path(base, head))
                        .query_param_missing("page");
                    then.status(200).json_body(none.clone());
                })
                .await;
        }
        let c = gh.compare_versions(&ask(V3, GROUP), 9).await.unwrap();
        assert_eq!(c.how, How::NewBase);
        let got: Vec<(&str, Option<bool>)> = c
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.from_base))
            .collect();
        assert_eq!(got, [("base.rs", Some(true)), ("doc", None), ("sub", None)]);
        mock.assert_async().await;
    }

    /// cli/cli#14356 v17..v18, a pure rebase (NEX-346): GitHub's two
    /// patches of acceptance/README.md differ only in one context line
    /// the new base changed. The four blobs are read in one query, and
    /// the older own change merged onto the new base gives v18's file: it
    /// folds with the base's files. A newer file with one more change of
    /// the author's stays the PR's. The own changes and blobs are GitHub's
    /// and git's (the core fixture); the trees are made up around them,
    /// in GitHub's shape.
    #[tokio::test]
    async fn a_context_line_the_base_changed_folds_after_a_check_of_the_blobs() {
        use gic_core::xray::compare::{How, Lines};
        let pair: Value = serde_json::from_str(
            &std::fs::read_to_string(format!(
                "{}/../core/tests/fixtures/compare_cli_14356_v17_v18.json",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap(),
        )
        .unwrap();
        let readme = "acceptance/README.md";
        let walked = pair["walked"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["path"] == readme)
            .unwrap()
            .clone();
        let edited = pair["blobs"]["b"].as_str().unwrap().replacen(
            "Users with write access",
            "Users with admin access",
            1,
        );
        for (b_text, rebased) in [
            (pair["blobs"]["b"].as_str().unwrap(), true),
            (&edited, false),
        ] {
            let (server, gh) = setup().await;
            let t = |c: char| c.to_string().repeat(40);
            let e = |name: &str, kind: &str, oid: &Value| json!({ "name": name, "type": kind, "oid": oid });
            let mut start = fixture("compare_start_ratatui_v3_group.json");
            start["data"]["node"]["repository"]["a"]["tree"]["oid"] = json!(t('a'));
            start["data"]["node"]["repository"]["b"]["tree"]["oid"] = json!(t('b'));
            server
                .mock_async(|when, then| {
                    when.method("POST").body_includes("object(oid: $a)");
                    then.status(200).json_body(start);
                })
                .await;
            for (base, tree) in [(MB_OLD, 'c'), (MB_NEW, 'd')] {
                let mut answer = fixture("compare_page2_ratatui_v3.json");
                answer["merge_base_commit"]["sha"] = json!(base);
                answer["merge_base_commit"]["commit"]["tree"]["sha"] = json!(t(tree));
                let to = if base == MB_OLD { V3 } else { GROUP };
                server
                    .mock_async(|when, then| {
                        when.method("GET").path(compare_path(BASE, to));
                        then.status(200).json_body(answer);
                    })
                    .await;
            }
            // a, b: the heads; c, d: their merge bases; 5, 6, 7, 8: the
            // `acceptance` directory in each.
            let dir = |oid: char| json!({ "entries": [ e("acceptance", "tree", &json!(t(oid))) ] });
            let file = |k: &str| json!({ "entries": [ e("README.md", "blob", &walked[k]) ] });
            let trees = json!({ "data": { "node": {
                "t0": dir('5'), "t1": dir('6'), "t2": dir('7'), "t3": dir('8'),
            } } });
            let inner = json!({ "data": { "node": {
                "t0": file("a"), "t1": file("b"), "t2": file("ma"), "t3": file("mb"),
            } } });
            for (first, answer) in [(t('a'), trees), (t('5'), inner)] {
                server
                    .mock_async(|when, then| {
                        when.method("POST")
                            .body_includes("entries")
                            .json_body_includes(
                                json!({ "variables": { "t0": first } }).to_string(),
                            );
                        then.status(200).json_body(answer);
                    })
                    .await;
            }
            for (base, head, key) in [(MB_OLD, V3, "own_a"), (MB_NEW, GROUP, "own_b")] {
                let mut own = fixture("compare_own_ratatui_v3.json");
                let files: Vec<Value> = pair[key]["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|f| f["filename"] == readme)
                    .cloned()
                    .collect();
                own["files"] = json!(files);
                server
                    .mock_async(|when, then| {
                        when.method("GET")
                            .path(compare_path(base, head))
                            .query_param_missing("page");
                        then.status(200).json_body(own);
                    })
                    .await;
            }
            // The four blobs, in the order asked: each merge base before
            // its head.
            let blob = |text: &str| json!({ "byteSize": text.len(), "isBinary": false, "isTruncated": false, "text": text });
            let blobs = json!({ "data": { "repository": {
                "b0": blob(pair["blobs"]["ma"].as_str().unwrap()),
                "b1": blob(pair["blobs"]["a"].as_str().unwrap()),
                "b2": blob(pair["blobs"]["mb"].as_str().unwrap()),
                "b3": blob(b_text),
            } } });
            let read = server
                .mock_async(|when, then| {
                    when.method("POST")
                        .body_includes("expression")
                        .json_body_includes(
                            json!({ "variables": { "owner": "ratatui", "name": "ratatui", "e0": walked["ma"] } })
                                .to_string(),
                        );
                    then.status(200).json_body(blobs);
                })
                .await;
            let c = gh.compare_versions(&ask(V3, GROUP), 9).await.unwrap();
            assert_eq!(c.how, How::NewBase);
            assert_eq!(c.files.len(), 1);
            let f = &c.files[0];
            assert_eq!(f.path, readme);
            read.assert_async().await;
            if rebased {
                assert_eq!(f.from_base, Some(true), "a rebase only");
                assert_eq!(f.lines, Lines::NotCounted);
                assert!(c.rebase_only());
            } else {
                assert_eq!(f.from_base, Some(false), "the author's own change");
                assert!(matches!(f.lines, Lines::Own(_)));
                assert!(!c.rebase_only());
            }
        }
    }

    /// GitHub's compare gives a binary 0 added, 0 removed and no patch
    /// (microsoft/vscode d412f89, PNGs): that is no count from GitHub,
    /// never "+0 −0". A rename with no patch and 0/0 is no count either
    /// (review of #294: a changed binary renamed reads the same).
    #[tokio::test]
    async fn a_binary_in_a_push_has_no_count_from_github() {
        use gic_core::xray::compare::{How, Lines};
        let (server, gh) = setup().await;
        mount_start(&server, "compare_start_ratatui_v2_v3.json", V2).await;
        mount_relation(&server, BASE, V2, MB_OLD, "diverged").await;
        mount_relation(&server, BASE, V3, MB_OLD, "diverged").await;
        mount_relation(&server, V2, V3, V2, "ahead").await;
        let mut files = fixture("compare_files_vscode_binary.json");
        // The third file, renamed with no patch, as GitHub lists one.
        let third = &mut files["files"][2];
        third["previous_filename"] = json!("extensions/html-language-features/icons/old.png");
        third["status"] = json!("renamed");
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(V2, V3))
                    .query_param("per_page", "1");
                then.status(200).json_body(files);
            })
            .await;
        let c = gh.compare_versions(&ask(V2, V3), 9).await.unwrap();
        assert_eq!(c.how, How::Pushed);
        let lines: Vec<Lines> = c.files.iter().map(|f| f.lines).collect();
        assert_eq!(lines, [Lines::NotGiven, Lines::NotGiven, Lines::NotGiven]);
        let totals = c.totals().unwrap();
        assert_eq!(totals.not_counted, 3, "said, never summed as 0");
    }

    /// A head in the base (a merged PR) is its own merge base: the base
    /// is not known, nothing folds. A page 2 without a merge base falls
    /// back to page 1. A list of 300 files may be cut.
    #[tokio::test]
    async fn a_base_not_known_folds_nothing_and_page_one_is_the_fallback() {
        use gic_core::xray::compare::How;
        let (server, gh) = setup().await;
        mount_start(&server, "compare_start_ratatui_v2_v3.json", V2).await;
        // v3's merge base is v3 itself.
        mount_relation(&server, BASE, V3, V3, "behind").await;
        // v2's page 2 lacks the merge base; page 1 has it.
        let mut no_base = fixture("compare_page2_ratatui_v3.json");
        no_base.as_object_mut().unwrap().remove("merge_base_commit");
        let mock1 = server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(BASE, V2))
                    .query_param("page", "2");
                then.status(200).json_body(no_base);
            })
            .await;
        let mock2 = server
            .mock_async(|when, then| {
                when.method("GET").path(compare_path(BASE, V2));
                then.status(200)
                    .json_body(fixture("compare_page2_ratatui_v3.json"));
            })
            .await;
        mount_answers(&server, "compare_answers_ratatui_v2_v3.json").await;
        let c = gh.compare_versions(&ask(V2, V3), 9).await.unwrap();
        assert_eq!(c.how, How::BaseNotKnown);
        assert_eq!((c.a_base.as_deref(), c.b_base), (Some(MB_OLD), None));
        assert_eq!(c.files.len(), 1);
        assert!(
            c.files.iter().all(|f| f.from_base.is_none()),
            "nothing folds"
        );

        // GitHub lists at most 300 files: a list that reaches it is cut.
        let (server, gh) = setup().await;
        mount_start(&server, "compare_start_ratatui_v2_v3.json", V2).await;
        mount_relation(&server, BASE, V2, MB_OLD, "diverged").await;
        mount_relation(&server, BASE, V3, MB_OLD, "diverged").await;
        mount_relation(&server, V2, V3, V2, "ahead").await;
        let mut files = fixture("compare_files_cli_14781.json");
        let one = files["files"][0].clone();
        files["files"] = Value::Array(vec![one; 300]);
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(V2, V3))
                    .query_param("per_page", "1");
                then.status(200).json_body(files);
            })
            .await;
        let c = gh.compare_versions(&ask(V2, V3), 9).await.unwrap();
        assert_eq!(c.how, How::Pushed);
        assert!(!c.complete, "the cap proves nothing");
        mock1.assert_async().await;
        mock2.assert_async().await;
    }

    /// NEX-314: which head is gone. GitHub's GraphQL gives `null` for a
    /// collected commit, and its REST compare 422 or 404 (doc 34): the old
    /// head (`a`, a force push's) and the new one are told apart, and
    /// nothing is stored.
    #[tokio::test]
    async fn a_gone_head_is_named_and_stores_nothing() {
        use gic_core::xray::compare::{HEAD_GONE, OLD_HEAD_GONE};
        let (dir, cache, id, _) = stored_tree("compare-gone").await;
        let what = |e: gic_core::Error| match e {
            gic_core::Error::NotFound { what } => what,
            e => panic!("{e}"),
        };
        // GraphQL: the old head is `null`.
        let (server, gh) = setup().await;
        let mut gone = fixture("compare_start_ratatui_v2_v3.json");
        gone["data"]["node"]["repository"]["a"] = Value::Null;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(gone);
            })
            .await;
        let e = gic_core::xray::compare::read(&gh, &cache, &id, V2, V3, clock)
            .await
            .unwrap_err();
        assert_eq!(what(e), OLD_HEAD_GONE);
        // REST: GraphQL still names both, the compare of the base and a
        // head answers 422 or 404.
        for (status, gone, kept, said) in [
            (422, V2, V3, OLD_HEAD_GONE),
            (404, V2, V3, OLD_HEAD_GONE),
            (422, V3, V2, HEAD_GONE),
        ] {
            let (server, gh) = setup().await;
            mount_start(&server, "compare_start_ratatui_v2_v3.json", V2).await;
            mount_relation(&server, BASE, kept, MB_OLD, "diverged").await;
            server
                .mock_async(|when, then| {
                    when.method("GET").path(compare_path(BASE, gone));
                    then.status(status)
                        .json_body(json!({ "message": "No commit found for SHA" }));
                })
                .await;
            let e = gic_core::xray::compare::read(&gh, &cache, &id, V2, V3, clock)
                .await
                .unwrap_err();
            assert_eq!(what(e), said, "{status} for {gone}");
        }
        assert_eq!(
            cache
                .version_compare(id.clone(), V2.into(), V3.into())
                .await
                .unwrap(),
            None,
            "nothing stored"
        );
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A head GitHub no longer has stops the compare as not found. Each
    /// failure (403, 429, a timeout, malformed JSON, a failed later step)
    /// stores nothing: a stored compare stays as it was.
    #[tokio::test]
    async fn failed_compares_store_nothing() {
        let (dir, cache, id, _) = stored_tree("compare-failures").await;
        let (server, gh) = setup().await;
        let mut gone = fixture("compare_start_ratatui_v2_v3.json");
        gone["data"]["node"]["repository"]["b"] = Value::Null;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(gone);
            })
            .await;
        let e = gic_core::xray::compare::read(&gh, &cache, &id, V2, V3, clock)
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::NotFound, "{e}");
        assert!(e.to_string().contains("collected"), "{e}");
        assert_eq!(
            cache
                .version_compare(id.clone(), V2.into(), V3.into())
                .await
                .unwrap(),
            None
        );
        // A stored compare (v3 → the group), then failing reads of it.
        let (server, gh) = setup().await;
        mount_start(&server, "compare_start_ratatui_v3_group.json", V3).await;
        mount_relation(&server, BASE, V3, MB_OLD, "diverged").await;
        mount_relation(&server, BASE, GROUP, MB_NEW, "diverged").await;
        mount_answers(&server, "compare_answers_ratatui_v3_group.json").await;
        let own1 = mount_own(&server, MB_OLD, V3, "compare_own_ratatui_v3.json").await;
        let own2 = mount_own(&server, MB_NEW, GROUP, "compare_own_ratatui_group.json").await;
        assert!(
            gic_core::xray::compare::read(&gh, &cache, &id, V3, GROUP, || 1_000)
                .await
                .unwrap()
        );
        own1.assert_async().await;
        own2.assert_async().await;
        drop(server);
        // NEX-247: every other step answers, but the newer version's own
        // change is rate-limited: nothing is stored, no count guessed.
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(MB_NEW, GROUP))
                    .query_param_missing("page");
                then.status(429).body("slow down");
            })
            .await;
        mount_start(&server, "compare_start_ratatui_v3_group.json", V3).await;
        mount_relation(&server, BASE, V3, MB_OLD, "diverged").await;
        mount_relation(&server, BASE, GROUP, MB_NEW, "diverged").await;
        mount_answers(&server, "compare_answers_ratatui_v3_group.json").await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(compare_path(MB_OLD, V3))
                    .query_param_missing("page");
                then.status(200)
                    .json_body(fixture("compare_own_ratatui_v3.json"));
            })
            .await;
        let before_limit = cache
            .version_compare(id.clone(), V3.into(), GROUP.into())
            .await
            .unwrap();
        let e = gic_core::xray::compare::read(&gh, &cache, &id, V3, GROUP, || 1_500)
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::RateLimited, "{e}");
        assert_eq!(
            cache
                .version_compare(id.clone(), V3.into(), GROUP.into())
                .await
                .unwrap(),
            before_limit
        );
        drop(server);
        let stored = || cache.version_compare(id.clone(), V3.into(), GROUP.into());
        let before = stored().await.unwrap().unwrap();
        let fast_timeout = Pacing {
            request_timeout: Duration::from_millis(150),
            ..fast()
        };
        let slow = answer(|then| {
            then.status(200)
                .json_body(json!({}))
                .delay(Duration::from_secs(1))
        });
        let cases: Vec<(&str, Answer, ErrorCode, Pacing)> = vec![
            (
                "403",
                answer(|then| {
                    then.status(403)
                        .json_body(json!({ "message": "Forbidden" }))
                }),
                ErrorCode::Host,
                fast(),
            ),
            (
                "429",
                answer(|then| then.status(429).body("slow down")),
                ErrorCode::RateLimited,
                fast(),
            ),
            ("timeout", slow, ErrorCode::Network, fast_timeout),
            (
                "malformed",
                answer(|then| then.status(200).body("{\"data\": {\"node\": ")),
                ErrorCode::Host,
                fast(),
            ),
        ];
        for (name, send, code, pacing) in cases {
            let server = MockServer::start_async().await;
            server
                .mock_async(|when, then| {
                    when.any_request();
                    then.and(send);
                })
                .await;
            let gh = client(&server, pacing);
            let e = gic_core::xray::compare::read(&gh, &cache, &id, V3, GROUP, || 2_000)
                .await
                .unwrap_err();
            assert_eq!(e.code(), code, "{name}: {e}");
            assert_eq!(stored().await.unwrap().unwrap(), before, "{name}");
        }
        // Every step but the walk's last query answered: a half compare.
        let server = MockServer::start_async().await;
        mount_start(&server, "compare_start_ratatui_v3_group.json", V3).await;
        mount_relation(&server, BASE, V3, MB_OLD, "diverged").await;
        mount_relation(&server, BASE, GROUP, MB_NEW, "diverged").await;
        let answers = fixture("compare_answers_ratatui_v3_group.json");
        let answers = answers.as_array().unwrap();
        for x in &answers[..answers.len() - 1] {
            server
                .mock_async(|when, then| {
                    when.method("POST").json_body_includes(
                        json!({ "variables": { "t0": x["variables"]["t0"].clone() } }).to_string(),
                    );
                    then.status(200).json_body(x["answer"].clone());
                })
                .await;
        }
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("entries");
                then.status(502);
            })
            .await;
        let gh = client(&server, fast());
        let e = gic_core::xray::compare::read(&gh, &cache, &id, V3, GROUP, || 3_000)
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Host, "{e}");
        assert_eq!(stored().await.unwrap().unwrap(), before, "partial");
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

mod xray_path {
    //! NEX-234: a path's facts and the merged PRs with their files, from
    //! real answers (cli/cli, kubernetes, 2026-10-27), stored through
    //! core and read back; every failure leaves the cache as it was.

    use super::*;
    use gic_core::cache::{Cache, Owner};
    use gic_core::xray::path::{Ask, OwnersFile, PathKind, State, Verdict};

    /// 2026-10-22T00:00:00Z: the fixture's window ends here.
    const NOW: i64 = 1_792_627_200_000;
    const Q: &str = "repo:cli/cli is:pr is:merged base:trunk \
                     merged:2026-10-20T00:00:00Z..2026-10-22T00:00:00Z";

    fn fixture(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn clock() -> i64 {
        NOW
    }

    fn scratch(name: &str) -> Cache {
        let dir = std::env::temp_dir().join(format!(
            "gic-github-xray-path-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: gic_proto::AccountId {
                host: gic_proto::Host::github_com(),
                user_db_id: 1,
            },
            login: "user1".into(),
            scopes: "repo".into(),
        };
        Cache::open(&dir, &owner).unwrap()
    }

    async fn good(server: &MockServer) {
        server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "owner": "cli", "name": "cli" } }).to_string(),
                );
                then.status(200).json_body(fixture("path_facts_cli.json"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "q": Q, "after": null } }).to_string(),
                );
                then.status(200).json_body(fixture("merged_files_cli.json"));
            })
            .await;
    }

    /// The facts: the repo, its default branch, what the path is, the
    /// CODEOWNERS file that applies and GitHub's error list.
    #[tokio::test]
    async fn facts_come_from_one_query() {
        let (server, gh) = setup().await;
        good(&server).await;
        server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "owner": "kubernetes", "path": "HEAD:pkg/kubelet" } })
                        .to_string(),
                );
                then.status(200)
                    .json_body(fixture("path_facts_kubernetes.json"));
            })
            .await;
        let f = gh
            .path_facts("cli/cli", "pkg/cmd/pr/list/list.go")
            .await
            .unwrap();
        assert_eq!(
            (f.repo.db_id, f.repo.full_name.as_str()),
            (212_613_049, "cli/cli")
        );
        assert_eq!(f.branch.as_deref(), Some("trunk"));
        assert_eq!(f.kind, PathKind::File);
        assert_eq!(f.owner_errors, Some(vec![]));
        let OwnersFile::Text { place, text } = &f.owners else {
            panic!("{:?}", f.owners)
        };
        assert_eq!(place, ".github/CODEOWNERS");
        assert!(text.starts_with("* @cli/code-reviewers"));
        // No file in any of the three places, and no error list.
        let f = gh
            .path_facts("kubernetes/kubernetes", "pkg/kubelet")
            .await
            .unwrap();
        assert_eq!(f.owners, OwnersFile::None);
        assert_eq!(f.owner_errors, None);
        assert_eq!(f.kind, PathKind::Folder);
    }

    /// One page: each PR with its files (one with none) and reviews; a
    /// name the search query cannot hold is never sent.
    #[tokio::test]
    async fn merged_prs_come_with_their_files() {
        let (server, gh) = setup().await;
        good(&server).await;
        let page = gh
            .merged_with_files("cli/cli", "trunk", NOW - 2 * 86_400_000, NOW, None)
            .await
            .unwrap();
        assert_eq!((page.count, page.prs.len(), page.next), (20, 20, None));
        let first = &page.prs[0];
        assert_eq!(
            (first.number, first.author.as_deref()),
            (14782, Some("babakks"))
        );
        assert_eq!(first.files.len() as u64, first.files_total);
        assert_eq!(
            first.merge_oid.as_deref(),
            Some("7948e8056e45ac3c729b829e0eafe2d0797a95c6")
        );
        assert!(
            page.prs
                .iter()
                .any(|p| p.number == 14770 && p.files.is_empty() && p.files_total == 0)
        );
        assert!(first.reviews.iter().all(|r| r.at_ms.is_some()));
        // NEX-237: GitHub's type, never read from a login.
        let kind = |n: u64| page.prs.iter().find(|p| p.number == n).unwrap().author_kind;
        assert_eq!(kind(14766), gic_proto::AuthorKind::Bot);
        assert_eq!(kind(14782), gic_proto::AuthorKind::User);
        assert!(page.prs.iter().flat_map(|p| &p.reviews).any(|r| {
            r.kind == gic_proto::AuthorKind::Bot
                && r.login.as_deref() == Some("copilot-pull-request-reviewer")
        }));
        for (repo, branch) in [
            ("cli/cli is:open", "trunk"),
            ("cli/cli", "trunk base:x"),
            ("cli", "trunk"),
        ] {
            assert!(
                gh.merged_with_files(repo, branch, 0, NOW, None)
                    .await
                    .is_err()
            );
        }
    }

    /// Days since 1970-01-01 of a civil date (Howard Hinnant's method).
    fn days(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// `2026-10-22T00:00:00Z` in ms.
    fn ms(t: &str) -> i64 {
        let n = |a: usize, b: usize| t[a..b].parse::<i64>().unwrap();
        let secs = days(n(0, 4), n(5, 7), n(8, 10)) * 86_400
            + n(11, 13) * 3600
            + n(14, 16) * 60
            + n(17, 19);
        secs * 1000
    }

    /// The newer gap of a later read is read in slices, and so is what
    /// the window lacks at its start. The read says it is complete only
    /// when the stored window covers what was asked.
    #[tokio::test]
    async fn a_newer_gap_read_in_slices_keeps_the_window_whole() {
        let (server, gh) = setup().await;
        good(&server).await;
        let cache = scratch("slices");
        let ask = Ask::new("cli/cli", "pkg/cmd/auth/refresh/refresh.go", Some("2d")).unwrap();
        gic_core::xray::path::read(&gh, &cache, &ask, clock)
            .await
            .unwrap();
        // Four days later, ten days back: a slice longer than two days
        // says it holds too much for one; the others hold no new merge.
        let later = MockServer::start_async().await;
        let facts = fixture("path_facts_cli.json");
        later
            .mock_async(|when, then| {
                when.method("POST");
                then.respond_with(move |req| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    let ok = HttpMockResponse::builder().status(200);
                    if body["query"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("codeowners")
                    {
                        return ok.body(facts.to_string()).build();
                    }
                    let q = body["variables"]["q"].as_str().unwrap_or_default();
                    let range = q.rsplit("merged:").next().unwrap_or_default();
                    let (a, b) = range.split_once("..").unwrap();
                    let count = if ms(b) - ms(a) > 2 * 86_400_000 {
                        700
                    } else {
                        0
                    };
                    ok.body(
                        json!({ "data": { "search": {
                            "issueCount": count,
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                            "nodes": [] } } })
                        .to_string(),
                    )
                    .build()
                });
            })
            .await;
        let gh = GitHub::new(
            Client::for_local_test(
                &format!("{}/graphql", later.base_url()),
                SecretString::from(TOKEN.to_owned()),
                fast(),
            )
            .unwrap(),
        );
        fn four_days_later() -> i64 {
            NOW + 4 * 86_400_000
        }
        let wide = Ask::new("cli/cli", "pkg/cmd/auth/refresh/refresh.go", Some("10d")).unwrap();
        let out = gic_core::xray::path::read(&gh, &cache, &wide, four_days_later)
            .await
            .unwrap();
        let at = four_days_later();
        let w = cache
            .merged_window(212_613_049, "trunk".into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((w.from_ms, w.to_ms), (at - 10 * 86_400_000, at), "{out:?}");
        assert!(out.complete);
        let view = cache.xray_path(wide, at).await.unwrap();
        assert_eq!(view.merged.state, State::Complete);
        // The merged PRs read before stay.
        assert_eq!(view.merged.rows.len(), 7);
    }

    /// The other way round.
    fn iso(ms: i64) -> String {
        let (day, start) = gic_core::landed::utc_day(ms);
        let s = (ms - start) / 1000;
        format!("{day}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
    }

    /// A repo that merges a PR every ten minutes, as the busiest do:
    /// each search answers from its range, 50 to a page.
    async fn busy() -> (MockServer, GitHub) {
        const EVERY: i64 = 600_000;
        let server = MockServer::start_async().await;
        let node = fixture("merged_files_cli.json")["data"]["search"]["nodes"][0].clone();
        let facts = fixture("path_facts_cli.json");
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.respond_with(move |req| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    let ok = HttpMockResponse::builder().status(200);
                    let Some(q) = body["variables"]["q"].as_str() else {
                        return ok.body(facts.to_string()).build();
                    };
                    let (a, b) = q
                        .rsplit("merged:")
                        .next()
                        .unwrap()
                        .split_once("..")
                        .unwrap();
                    let (first, last) = ((ms(a) + EVERY - 1) / EVERY, ms(b) / EVERY);
                    let skip = body["variables"]["after"].as_str();
                    let skip = skip.map_or(0, |s| s.parse::<i64>().unwrap());
                    let nodes: Vec<Value> = (first..=last)
                        .rev()
                        .skip(usize::try_from(skip).unwrap())
                        .take(50)
                        .map(|n| {
                            let mut pr = node.clone();
                            pr["number"] = json!(n);
                            pr["mergedAt"] = json!(iso(n * EVERY));
                            pr
                        })
                        .collect();
                    let count = (last - first + 1).max(0);
                    ok.body(
                        json!({ "data": { "search": {
                            "issueCount": count,
                            "pageInfo": {
                                "hasNextPage": skip + 50 < count.min(1_000),
                                "endCursor": (skip + 50).to_string(),
                            },
                            "nodes": nodes } } })
                        .to_string(),
                    )
                    .build()
                });
            })
            .await;
        let gh = GitHub::new(
            Client::for_local_test(
                &format!("{}/graphql", server.base_url()),
                SecretString::from(TOKEN.to_owned()),
                fast(),
            )
            .unwrap(),
        );
        (server, gh)
    }

    /// #1054: a read with no time left stores one slice, says that it is
    /// not complete, and the next one goes on from there: the stored
    /// window only grows. In the end it holds every PR.
    #[tokio::test]
    async fn short_reads_of_a_busy_repo_finish_its_window() {
        const DAY: i64 = 86_400_000;
        let (_server, gh) = busy().await;
        let cache = scratch("short");
        let ask = |days: &str| Ask::new("cli/cli", "skills", Some(days)).unwrap();
        let window = || async {
            let w = cache.merged_window(212_613_049, "trunk".into()).await;
            w.unwrap().unwrap()
        };
        let from = NOW - 10 * DAY;
        let read = |started: i64| {
            gic_core::xray::path::read_merged(
                &gh,
                &cache,
                212_613_049,
                "cli/cli",
                "trunk",
                from..started,
                Some(Duration::ZERO),
            )
        };
        let facts = gh.path_facts("cli/cli", "skills").await.unwrap();
        cache
            .record_path_facts("skills".into(), facts, NOW)
            .await
            .unwrap();
        let mut held = 0;
        let mut reads = 0;
        loop {
            let out = read(NOW).await.unwrap();
            reads += 1;
            assert!(out.pages <= 7, "{out:?}");
            let w = window().await;
            assert_eq!(w.to_ms, NOW);
            assert!(w.to_ms - w.from_ms > held, "read {reads}: {w:?}");
            held = w.to_ms - w.from_ms;
            let view = cache.xray_path(ask("10d"), NOW).await.unwrap();
            if out.complete {
                assert_eq!(view.merged.state, State::Complete);
                assert_eq!(view.merged.rows.len(), 10 * 144 + 1);
                break;
            }
            assert_eq!(view.merged.state, State::Partial);
        }
        assert!(reads > 5, "{reads}");

        // Four days later: what is new comes oldest first, so the ten
        // days stay, and the view says that the newest are not read.
        let later = NOW + 4 * DAY;
        let mut to = NOW;
        loop {
            let out = read(later).await.unwrap();
            let w = window().await;
            assert_eq!(w.from_ms, from);
            assert!(w.to_ms > to, "{w:?}");
            to = w.to_ms;
            let view = cache.xray_path(ask("14d"), later).await.unwrap();
            if out.complete {
                assert_eq!((to, view.merged.state), (later, State::Complete));
                assert_eq!(view.merged.rows.len(), 14 * 144 + 1);
                break;
            }
            assert_eq!(view.merged.state, State::Partial);
        }
    }

    /// #1054: the page budget goes into slices that are kept, not into
    /// looking for one that fits.
    #[tokio::test]
    async fn a_read_that_ends_at_its_page_budget_keeps_its_pages() {
        let (_server, gh) = busy().await;
        let cache = scratch("budget");
        let ask = Ask::new("cli/cli", "skills", Some("30d")).unwrap();
        let out = gic_core::xray::path::read(&gh, &cache, &ask, clock)
            .await
            .unwrap();
        assert_eq!((out.pages, out.complete), (20, false));
        let view = cache.xray_path(ask, NOW).await.unwrap();
        assert_eq!(view.merged.state, State::Partial);
        assert!(view.merged.rows.len() >= 750, "{}", view.merged.rows.len());
    }

    /// GitHub answers the old name of a renamed repo with the repo. The
    /// view of that name then shows what was read, not "not read".
    #[tokio::test]
    async fn a_path_is_found_by_the_repos_old_name() {
        let (_server, gh) = busy().await;
        let cache = scratch("old-name");
        for name in ["old/gh-cli", "cli/cli"] {
            let ask = Ask::new(name, "skills", Some("1d")).unwrap();
            if name == "old/gh-cli" {
                let read = gic_core::xray::path::read(&gh, &cache, &ask, clock);
                assert!(read.await.unwrap().complete);
            }
            let view = cache.xray_path(ask, NOW).await.unwrap();
            assert!(view.kind.is_some(), "{name}");
            assert_eq!(view.merged.state, State::Complete, "{name}");
            assert!(view.merged.rows.len() > 100, "{name}");
        }
    }

    /// A read stores the facts and the window's PRs; the view counts
    /// what changed with the path and names the CODEOWNERS rule. Then
    /// each failure path leaves the stored view as it was.
    #[tokio::test]
    async fn a_read_is_stored_and_failures_keep_the_cache() {
        let (server, gh) = setup().await;
        good(&server).await;
        let cache = scratch("read");
        let ask = Ask::new("cli/cli", "pkg/cmd/auth/refresh/refresh.go", Some("2d")).unwrap();
        let out = gic_core::xray::path::read(&gh, &cache, &ask, clock)
            .await
            .unwrap();
        assert_eq!((out.pages, out.complete), (1, true));
        let view = cache.xray_path(ask.clone(), NOW).await.unwrap();
        assert_eq!(view.merged.state, State::Complete);
        assert_eq!(view.merged.rows.len(), 7);
        assert_eq!(view.merged.read_at_ms, Some(NOW));
        let Verdict::Rule { line, owners, .. } = &view.owners else {
            panic!("{:?}", view.owners)
        };
        assert_eq!(
            (*line, owners.as_slice()),
            (1, &["@cli/code-reviewers".to_owned()][..])
        );
        let test = view
            .co_change
            .rows
            .iter()
            .find(|r| r.path == "pkg/cmd/auth/refresh/refresh_test.go")
            .unwrap();
        assert_eq!(test.prs.len(), 7);
        assert!(
            view.hands
                .iter()
                .any(|h| h.login == "babakks" && !h.wrote.is_empty())
        );
        // Read again: only the last hour of the window, again (search
        // can list a merge late), and nothing new.
        let mock = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("merged:2026-10-21T23:00:00Z..2026-10-22T00:00:00Z");
                then.status(200).json_body(json!({ "data": { "search": {
                "issueCount": 0, "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [] } } }));
            })
            .await;
        let again = gic_core::xray::path::read(&gh, &cache, &ask, clock)
            .await
            .unwrap();
        assert_eq!((again.pages, again.complete), (1, true));
        assert_eq!(
            cache
                .xray_path(ask.clone(), NOW)
                .await
                .unwrap()
                .merged
                .rows
                .len(),
            7
        );

        // A later read whose first request fails stores nothing; one
        // whose search fails keeps the merged PRs and their window.
        let later = || NOW + 3_600_000;
        let ask_later = ask.clone();
        let rate = answer(|then| {
            then.status(200)
                .header("x-ratelimit-reset", "2000000000")
                .json_body(json!({ "errors": [ { "type": "RATE_LIMITED", "message": "API rate limit exceeded" } ] }))
        });
        let failures = [
            (
                "403",
                answer(|then| {
                    then.status(403)
                        .json_body(json!({ "message": "Resource not accessible by integration" }))
                }),
            ),
            ("429", rate),
            (
                "malformed",
                answer(|then| then.status(200).body("{\"data\": {\"search\": ")),
            ),
            (
                "not_found",
                answer(|then| {
                    then.status(200).json_body(json!({
                        "data": { "repository": null, "search": null },
                        "errors": [ { "type": "NOT_FOUND", "path": ["repository"], "message": "Could not resolve to a Repository with the name 'cli/cli'." } ]
                    }))
                }),
            ),
            (
                "timeout",
                answer(|then| {
                    then.status(200)
                        .json_body(json!({}))
                        .delay(Duration::from_secs(1))
                }),
            ),
        ];
        for (name, send) in failures {
            for facts_fail in [true, false] {
                let before = cache.xray_path(ask_later.clone(), later()).await.unwrap();
                let server = MockServer::start_async().await;
                if !facts_fail {
                    server
                        .mock_async(|when, then| {
                            when.method("POST").json_body_includes(
                                json!({ "variables": { "owner": "cli" } }).to_string(),
                            );
                            then.status(200).json_body(fixture("path_facts_cli.json"));
                        })
                        .await;
                }
                server
                    .mock_async(|when, then| {
                        when.method("POST");
                        then.and(&*send);
                    })
                    .await;
                let gh = GitHub::new(
                    Client::for_local_test(
                        &format!("{}/graphql", server.base_url()),
                        SecretString::from(TOKEN.to_owned()),
                        Pacing {
                            request_timeout: Duration::from_millis(150),
                            ..fast()
                        },
                    )
                    .unwrap(),
                );
                fn later_clock() -> i64 {
                    NOW + 3_600_000
                }
                let err = gic_core::xray::path::read(&gh, &cache, &ask_later, later_clock)
                    .await
                    .unwrap_err();
                let now = cache.xray_path(ask_later.clone(), later()).await.unwrap();
                if facts_fail {
                    assert_eq!(now, before, "{name}: {err}");
                } else {
                    // The facts read was good: only it moved on.
                    assert_eq!(now.merged, before.merged, "{name}: {err}");
                    assert_eq!(now.co_change, before.co_change, "{name}");
                    assert_eq!(now.hands, before.hands, "{name}");
                    assert_eq!(now.owners, before.owners, "{name}");
                }
            }
        }
        mock.assert_async().await;
    }
}

#[tokio::test]
async fn a_one_page_search_stops_without_claiming_completeness() {
    let (server, gh) = setup().await;
    let first = server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({"variables":{"after":null,"first":10}}).to_string());
            then.status(200)
                .json_body(page(2, vec![pr_node(1, json!({}))], Some("next")));
        })
        .await;
    let later = server
        .mock_async(|when, then| {
            when.method("POST")
                .json_body_includes(json!({"variables":{"after":"next"}}).to_string());
            then.status(200)
                .json_body(page(2, vec![pr_node(2, json!({}))], None));
        })
        .await;
    let short = gh
        .search_prs_paged(
            "q",
            gic_core::provider::Paging {
                first: Some(10),
                pages: Some(1),
                each: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(short.prs.len(), 1);
    assert!(!short.complete && !short.read_all);
    first.assert_calls_async(1).await;
    later.assert_calls_async(0).await;
    let whole = gh
        .search_prs_paged(
            "q",
            gic_core::provider::Paging {
                first: Some(10),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(whole.prs.len(), 2);
    assert!(whole.complete && whole.read_all);
    later.assert_calls_async(1).await;
}

mod detail_batches {
    use super::*;

    fn node() -> Value {
        let mut node =
            serde_json::from_str::<Value>(include_str!("fixtures/pr_detail_cli_13788.json"))
                .unwrap()["data"]["node"]
                .clone();
        node["comments"] = json!({"totalCount":1,"nodes":[{"databaseId":1,"author":{"login":"octocat","__typename":"User"},"body":"A stored conversation comment","createdAt":"2026-09-24T10:11:12Z","isMinimized":false,"minimizedReason":null}]});
        node
    }

    #[tokio::test]
    async fn a_detail_batch_keeps_full_facts_and_isolates_a_missing_row() {
        let (server, gh) = setup().await;
        let node = node();
        let id = node["id"].as_str().unwrap().to_owned();
        let reply = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("nodes(ids:");
                then.status(200)
                    .json_body(json!({"data":{"nodes":[node.clone(),null]}}));
            })
            .await;
        let rows = gh
            .pr_details(&[id.clone(), "missing".into()])
            .await
            .unwrap();
        reply.assert_calls_async(1).await;
        assert_eq!(rows.len(), 2);
        let first = rows.into_iter().next().unwrap().unwrap();
        assert_eq!(first.pr.node_id, id);
        assert_eq!(first.pr.body, node["body"].as_str().unwrap());
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("node(id:");
                then.status(200)
                    .json_body(json!({"data":{"node":node.clone()}}));
            })
            .await;
        assert_eq!(first, gh.pr_detail(&id).await.unwrap());

        assert!(!first.conversation.as_ref().unwrap().comments.is_empty());
        assert!(!first.commits.as_ref().unwrap().messages.is_empty());
        let rows = gh.pr_details(&[id, "missing".into()]).await.unwrap();
        assert_eq!(rows[1].as_ref().unwrap_err().code(), ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn a_detail_batch_checks_identity_and_count_before_returning_rows() {
        for short in [true, false] {
            let (server, gh) = setup().await;
            let node = node();
            server
                .mock_async(|when, then| {
                    when.method("POST");
                    let nodes = if short {
                        vec![node.clone()]
                    } else {
                        vec![node.clone(), node]
                    };
                    then.status(200).json_body(json!({"data":{"nodes":nodes}}));
                })
                .await;
            let err = gh
                .pr_details(&["one".into(), "two".into()])
                .await
                .unwrap_err();
            assert_eq!(err.code(), ErrorCode::Host);
        }
    }

    #[tokio::test]
    async fn a_slow_detail_batch_falls_back_once_and_remembers_single_reads() {
        let server = MockServer::start_async().await;
        let client = Client::for_local_test(
            &format!("{}/graphql", server.base_url()),
            SecretString::from(TOKEN.to_owned()),
            Pacing {
                query_limit: Duration::ZERO,
                ..fast()
            },
        )
        .unwrap();
        let gh = GitHub::new(client);
        let node = node();
        let id = node["id"].as_str().unwrap().to_owned();
        let batch = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("nodes(ids:");
                then.status(502);
            })
            .await;
        let singles = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("node(id:");
                then.status(200).json_body(json!({"data":{"node":node}}));
            })
            .await;
        for _ in 0..2 {
            let rows = gh.pr_details(&[id.clone(), id.clone()]).await.unwrap();
            assert!(rows.iter().all(Result::is_ok));
        }
        batch.assert_calls_async(1).await;
        singles.assert_calls_async(4).await;
        assert!(gh.pr_details(&vec![id; 4]).await.is_err());
        assert!(gh.pr_details(&[]).await.unwrap().is_empty());
    }

    /// NEX-400: an organization keeps one PR from the token (SAML SSO).
    /// The batch reads the others one by one; the denied PR is an error
    /// of its row only, never of the whole batch: the token works.
    #[tokio::test]
    async fn a_denied_pr_in_a_detail_batch_fails_only_its_row() {
        let (server, gh) = setup().await;
        let node = node();
        let id = node["id"].as_str().unwrap().to_owned();
        let saml = json!({ "type": "FORBIDDEN", "path": ["nodes", 1],
                           "extensions": { "saml_failure": true },
                           "message": "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization." });
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("nodes(ids:");
                then.status(200).json_body(
                    json!({ "data": { "nodes": [node.clone(), Value::Null] }, "errors": [saml.clone()] }),
                );
            })
            .await;
        let mut single = saml.clone();
        single["path"] = json!(["node"]);
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("node(id:")
                    .json_body_includes(r#"{"variables":{"id":"denied"}}"#);
                then.status(200).json_body(
                    json!({ "data": { "node": Value::Null }, "errors": [single.clone()] }),
                );
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("node(id:")
                    .json_body_includes(json!({ "variables": { "id": id } }).to_string());
                then.status(200)
                    .json_body(json!({ "data": { "node": node.clone() } }));
            })
            .await;
        let rows = gh
            .pr_details(&[id.clone(), "denied".into()])
            .await
            .expect("the token works: no batch error");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].as_ref().unwrap().pr.node_id, id);
        assert!(
            rows[1].as_ref().is_err_and(gic_core::Error::is_org_denial),
            "{:?}",
            rows[1].as_ref().err()
        );
        let alone = gh
            .pr_details(&["denied".into()])
            .await
            .expect("the token works: no batch error");
        assert!(alone[0].as_ref().is_err_and(gic_core::Error::is_org_denial));
    }

    #[tokio::test]
    async fn a_rate_limited_detail_batch_does_not_start_fallback_reads() {
        let (server, gh) = setup().await;
        let reply = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(429).header("retry-after", "60");
            })
            .await;
        let err = gh
            .pr_details(&["one".into(), "two".into()])
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::RateLimited);
        reply.assert_calls_async(1).await;
    }
}

/// Faults through the real HTTP client, section sync and two account caches.
mod sync_recovery {
    use super::*;
    use gic_core::cache::{Cache, Owner, SectionFetch};
    use gic_core::session::{self, Section};
    use gic_proto::{AccountId, Host};
    use std::sync::atomic::{AtomicI64, Ordering};

    static CLOCK: AtomicI64 = AtomicI64::new(1_800_000_000_000);

    fn clock() -> i64 {
        CLOCK.fetch_add(1_000, Ordering::SeqCst)
    }

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn cache(root: &std::path::Path, user_db_id: u64) -> Cache {
        Cache::open(
            root,
            &Owner {
                account: AccountId {
                    host: Host::github_com(),
                    user_db_id,
                },
                login: format!("user{user_db_id}"),
                scopes: "repo".into(),
            },
        )
        .unwrap()
    }

    /// Keep the real response's required fields. The test does not read CI
    /// or file lists, so those fields remain not asked for.
    fn node(number: u64, marker: &str) -> Value {
        let fixture: Value =
            serde_json::from_str(include_str!("fixtures/pr_detail_cli_13788.json")).unwrap();
        let mut node = fixture["data"]["node"].clone();
        node["id"] = format!("PR_recovery{number}").into();
        node["number"] = number.into();
        node["title"] = marker.into();
        node["body"] = marker.into();
        node["state"] = "OPEN".into();
        node.as_object_mut().unwrap().remove("headRefOid");
        node.as_object_mut().unwrap().remove("commits");
        node
    }

    async fn indexes_are_sound(cache: &Cache) {
        cache
            .call(|c| {
                for index in [
                    "pr_fts",
                    "pr_trigram",
                    "comment_fts",
                    "comment_trigram",
                    "landed_fts",
                    "landed_trigram",
                ] {
                    c.execute(
                        &format!(
                            "INSERT INTO {index} ({index}, rank) VALUES ('integrity-check', 1)"
                        ),
                        [],
                    )
                    .map_err(|e| gic_core::Error::cache("check recovery index", e))?;
                }
                let integrity: String = c
                    .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                    .map_err(|e| gic_core::Error::cache("check recovery cache", e))?;
                assert_eq!(integrity, "ok");
                let refs: i64 = c
                    .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                        r.get(0)
                    })
                    .map_err(|e| gic_core::Error::cache("check recovery references", e))?;
                assert_eq!(refs, 0);
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn failed_search_pages_preserve_rows_accounts_and_indexes_then_recover() {
        let root = Scratch(
            std::env::temp_dir().join(format!("gic-search-recovery-{}", std::process::id())),
        );
        std::fs::create_dir_all(&root.0).unwrap();
        let section = Section::new("Recovery", "repo:cli/cli is:pr is:open").unwrap();
        let configured = vec![section.key.clone()];
        let cases = [
            (
                "forbidden",
                403,
                "{\"message\":\"Forbidden\"}",
                ErrorCode::Host,
            ),
            ("rate-limit", 429, "slow down", ErrorCode::RateLimited),
            ("malformed", 200, "{\"data\":", ErrorCode::Host),
            ("timeout", 200, "{}", ErrorCode::Network),
            ("disconnect", 200, "{}", ErrorCode::Network),
        ];
        for (name, status, body, code) in cases {
            let cache = cache(&root.0.join(name), 1);
            let other = self::cache(&root.0.join(name), 2);
            let (server, gh) = setup().await;
            let seed = server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(200).json_body(page(
                        2,
                        vec![node(1, "original"), node(2, "original")],
                        None,
                    ));
                })
                .await;
            session::sync_section(&gh, &cache, &section, &configured, clock, 0)
                .await
                .unwrap();
            let mut prs = gh.search_prs("is:pr").await.unwrap().prs;
            for pr in &mut prs {
                pr.title = "otheraccount".into();
                pr.body = "otheraccount".into();
            }
            other
                .record_section_fetch(SectionFetch {
                    section_key: section.key.clone(),
                    started_ms: clock(),
                    finished_ms: clock(),
                    complete: true,
                    total: 2,
                    prs,
                    hidden: None,
                    read_all: true,
                })
                .await
                .unwrap();
            let before = cache.section(section.key.clone(), 100).await.unwrap();
            let other_before = other.section(section.key.clone(), 100).await.unwrap();
            seed.delete_async().await;
            server
                .mock_async(|when, then| {
                    when.method("POST")
                        .json_body_includes(json!({"variables":{"after":null}}).to_string());
                    then.status(200).json_body(page(
                        2,
                        vec![node(3, "replacement")],
                        Some("page2"),
                    ));
                })
                .await;
            server
                .mock_async(|when, then| {
                    when.method("POST")
                        .json_body_includes(json!({"variables":{"after":"page2"}}).to_string());
                    let then = then.status(status).body(body);
                    if name == "timeout" {
                        then.delay(Duration::from_secs(10));
                    }
                })
                .await;
            // A disconnect closes a real accepted socket before any reply.
            // Other faults occur after one successful search page.
            let (url, disconnected) = if name == "disconnect" {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let url = format!("http://{}/graphql", listener.local_addr().unwrap());
                let done = std::thread::spawn(move || {
                    let (stream, _) = listener.accept().unwrap();
                    drop(stream);
                });
                (url, Some(done))
            } else {
                (format!("{}/graphql", server.base_url()), None)
            };
            let fault = GitHub::new(
                Client::for_local_test(
                    &url,
                    SecretString::from(TOKEN.to_owned()),
                    Pacing {
                        request_timeout: Duration::from_secs(2),
                        retries: 0,
                        ..fast()
                    },
                )
                .unwrap(),
            );
            let failure = session::sync_section(&fault, &cache, &section, &configured, clock, 0)
                .await
                .unwrap_err();
            if let Some(done) = disconnected {
                done.join().unwrap();
            }
            assert_eq!(failure.error.code(), code, "{name}");
            let after = cache.section(section.key.clone(), 100).await.unwrap();
            assert_eq!(after.prs, before.prs, "{name}: good rows stay whole");
            let old = before.sync.unwrap();
            let new = after.sync.unwrap();
            assert_eq!(
                new.last_synced_at_ms, old.last_synced_at_ms,
                "{name}: no false sync"
            );
            assert_eq!(new.last_synced_end_ms, old.last_synced_end_ms, "{name}");
            assert!(new.last_error.is_some(), "{name}: the error is visible");
            assert_eq!(
                other.section(section.key.clone(), 100).await.unwrap(),
                other_before,
                "{name}: account scope"
            );
            assert_eq!(cache.search("original".into(), 100).await.unwrap().total, 2);
            assert_eq!(
                cache.search("replacement".into(), 100).await.unwrap().total,
                0
            );
            assert_eq!(
                other
                    .search("otheraccount".into(), 100)
                    .await
                    .unwrap()
                    .total,
                2
            );
            assert_eq!(
                cache
                    .search("otheraccount".into(), 100)
                    .await
                    .unwrap()
                    .total,
                0
            );
            indexes_are_sound(&cache).await;
            indexes_are_sound(&other).await;

            server.reset_async().await;
            server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(200)
                        .json_body(page(1, vec![node(3, "replacement")], None));
                })
                .await;
            session::sync_section(&gh, &cache, &section, &configured, clock, 1)
                .await
                .unwrap();
            let recovered = cache.section(section.key.clone(), 100).await.unwrap();
            assert_eq!(
                recovered
                    .prs
                    .iter()
                    .map(|p| p.id.number)
                    .collect::<Vec<_>>(),
                [3]
            );
            assert!(recovered.sync.unwrap().last_error.is_none());
            assert_eq!(
                cache.search("replacement".into(), 100).await.unwrap().total,
                1
            );
            assert_eq!(
                other.section(section.key.clone(), 100).await.unwrap(),
                other_before
            );
            indexes_are_sound(&cache).await;
        }
    }
}

/// Issue tabs and details (NEX-421) end to end: the GitHub client on
/// real answers, core's tab sync and the cache.
mod issues {
    use super::*;
    use gic_core::cache::{Cache, Owner};
    use gic_core::issues::{Asked, Skipped, Synced, Tab, sync_tab};
    use gic_proto::{AccountId, Host, IssueId};
    use std::sync::atomic::{AtomicI64, Ordering};

    static CLOCK: AtomicI64 = AtomicI64::new(1_800_000_000_000);

    fn clock() -> i64 {
        CLOCK.fetch_add(1_000, Ordering::SeqCst)
    }

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("gic-issues-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn cache(root: &std::path::Path) -> Cache {
        Cache::open(
            root,
            &Owner {
                account: AccountId {
                    host: Host::github_com(),
                    user_db_id: 1,
                },
                login: "user1".into(),
                scopes: "repo".into(),
            },
        )
        .unwrap()
    }

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn tab() -> Tab {
        Tab::new("Parents", "repo:cli/cli is:issue has:parent-issue").unwrap()
    }

    /// What a failed read must leave as it was: the row counts of the
    /// issue tables (a row outside every tab too), each member's last
    /// sighting, and the tab's sync watermark.
    async fn stored(cache: &Cache) -> (Vec<i64>, Vec<(i64, i64)>, (Option<i64>, Option<i64>)) {
        fn fail(e: impl std::fmt::Display) -> gic_core::Error {
            gic_core::Error::Internal(e.to_string())
        }
        let scope = tab().scope();
        cache
            .call(move |c| {
                let mut counts = Vec::new();
                for table in ["issues", "issue_fixes", "issue_bodies", "issue_comments"] {
                    counts.push(
                        c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                            .map_err(fail)?,
                    );
                }
                let members = c
                    .prepare("SELECT issue_pk, last_seen_ms FROM issue_members ORDER BY issue_pk")
                    .and_then(|mut s| {
                        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .map_err(fail)?;
                let watermark = c
                    .query_row(
                        "SELECT last_synced_at_ms, last_synced_end_ms FROM sync_state
                         WHERE scope = ?1",
                        [scope],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(fail)?;
                Ok((counts, members, watermark))
            })
            .await
            .unwrap()
    }

    /// A complete tab read stores every issue of the real page, its
    /// members and the tab's sync, in one read.
    #[tokio::test]
    async fn a_tab_sync_stores_a_real_page() {
        let dir = scratch("tab-sync");
        let cache = cache(&dir.0);
        let (server, gh) = setup().await;
        let search = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("search(query: $q, type: ISSUE_ADVANCED");
                then.status(200)
                    .json_body(fixture("issue_search_cli_parent.json"));
            })
            .await;
        let done = sync_tab(&gh, &cache, &tab(), clock, 0, Asked::default(), None)
            .await
            .unwrap();
        let Synced::Stored(r) = done else {
            panic!("{done:?}")
        };
        assert_eq!(r.inserted, 24);
        search.assert_async().await;
        let view = cache.issue_tab(tab().key, 100).await.unwrap();
        assert_eq!(view.issues.len(), 24);
        let sync = view.sync.unwrap();
        assert_eq!((sync.complete, sync.total), (Some(true), Some(24)));
        let i = cache
            .issue(IssueId {
                host: Host::github_com(),
                repo_db_id: 212613049,
                number: 14529,
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(i.record.sub_issues.unwrap().total, 6);
        assert_eq!(i.record.parent.unwrap().unwrap().number, 14563);
    }

    /// A search that ends with fewer rows than GitHub counts is not
    /// complete: it drops no member.
    #[tokio::test]
    async fn a_short_tab_read_drops_no_member() {
        let dir = scratch("tab-short");
        let cache = cache(&dir.0);
        let (server, gh) = setup().await;
        let full = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .json_body(fixture("issue_search_cli_parent.json"));
            })
            .await;
        sync_tab(&gh, &cache, &tab(), clock, 0, Asked::user(), None)
            .await
            .unwrap();
        full.delete_async().await;
        let mut short = fixture("issue_search_cli_parent.json");
        short["data"]["search"]["issueCount"] = 30.into();
        short["data"]["search"]["nodes"]
            .as_array_mut()
            .unwrap()
            .truncate(10);
        server
            .mock_async(move |when, then| {
                when.method("POST");
                then.status(200).json_body(short.clone());
            })
            .await;
        sync_tab(&gh, &cache, &tab(), clock, 0, Asked::user(), None)
            .await
            .unwrap();
        let view = cache.issue_tab(tab().key, 100).await.unwrap();
        assert_eq!(view.issues.len(), 24, "no member left");
        assert_eq!(view.sync.unwrap().complete, Some(false));
    }

    /// The spec's failure paths (rule 74): a partial walk, 403, 429, a
    /// timeout, malformed JSON and a page with a pull request (the query
    /// found PRs) change and remove no stored row, keep
    /// the last good read's time, and show the error. A rate limit holds
    /// the account; the next good read recovers.
    #[tokio::test]
    async fn a_failed_tab_read_changes_nothing() {
        // Its own clock: the one above moves with every other test, and a
        // backoff can be 1 s long (#710).
        static NOW: AtomicI64 = AtomicI64::new(1_800_000_000_000);
        fn clock() -> i64 {
            NOW.fetch_add(1, Ordering::SeqCst)
        }
        let cases = [
            (
                "forbidden",
                403,
                "{\"message\":\"Forbidden\"}",
                ErrorCode::Host,
            ),
            ("rate-limit", 429, "slow down", ErrorCode::RateLimited),
            ("malformed", 200, "{\"data\":", ErrorCode::Host),
            ("timeout", 200, "{}", ErrorCode::Network),
            // A last page with a pull request: the query found PRs.
            (
                "pr-row",
                200,
                "{\"data\":{\"search\":{\"issueCount\":27,\
                 \"pageInfo\":{\"hasNextPage\":false,\"endCursor\":null},\
                 \"nodes\":[{\"__typename\":\"PullRequest\"}]}}}",
                ErrorCode::Host,
            ),
        ];
        for (name, status, body, code) in cases {
            let dir = scratch(&format!("tab-fail-{name}"));
            let cache = cache(&dir.0);
            let (server, gh) = setup().await;
            let seed = server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(200)
                        .json_body(fixture("issue_search_cli_parent.json"));
                })
                .await;
            sync_tab(&gh, &cache, &tab(), clock, 0, Asked::user(), None)
                .await
                .unwrap();
            seed.delete_async().await;
            let before = cache.issue_tab(tab().key, 100).await.unwrap();
            let rows = stored(&cache).await;
            assert!(rows.0[0] > 0 && !rows.1.is_empty(), "{name}: seeded");
            // Page 1 is a real first page with a next page; page 2 fails.
            let first = fixture("issue_search_cli_reopened.json");
            let cursor = first["data"]["search"]["pageInfo"]["endCursor"]
                .as_str()
                .unwrap()
                .to_owned();
            server
                .mock_async(move |when, then| {
                    when.method("POST")
                        .json_body_includes(json!({"variables":{"after":null}}).to_string());
                    then.status(200).json_body(first.clone());
                })
                .await;
            let page2 = server
                .mock_async(move |when, then| {
                    when.method("POST").json_body_includes(
                        json!({"variables":{"after":cursor.clone()}}).to_string(),
                    );
                    let then = then.status(status).body(body);
                    if name == "timeout" {
                        then.delay(Duration::from_secs(10));
                    }
                })
                .await;
            let fault = GitHub::new(
                Client::for_local_test(
                    &format!("{}/graphql", server.base_url()),
                    SecretString::from(TOKEN.to_owned()),
                    Pacing {
                        request_timeout: Duration::from_secs(2),
                        retries: 0,
                        ..fast()
                    },
                )
                .unwrap(),
            );
            NOW.fetch_add(60_000, Ordering::SeqCst);
            let failure = sync_tab(&fault, &cache, &tab(), clock, 0, Asked::user(), None)
                .await
                .unwrap_err();
            assert_eq!(failure.error.code(), code, "{name}");
            assert!(page2.calls_async().await >= 1, "{name}: page 2 was asked");
            let after = cache.issue_tab(tab().key, 100).await.unwrap();
            // Page 1's issues are not in the tab: only the counts show
            // them if they were stored.
            assert_eq!(stored(&cache).await, rows, "{name}: tables unchanged");
            assert_eq!(after.issues, before.issues, "{name}: rows stay whole");
            let (old, new) = (before.sync.unwrap(), after.sync.unwrap());
            assert_eq!(new.last_synced_at_ms, old.last_synced_at_ms, "{name}");
            assert_eq!(new.complete, old.complete, "{name}");
            assert!(new.last_error.is_some(), "{name}: the error shows");
            assert!(new.next_allowed_at_ms.is_some(), "{name}: a backoff");
            if name == "rate-limit" {
                assert!(
                    cache.world_hold().await.unwrap().is_some(),
                    "a rate limit holds the account"
                );
            }
            // Held: the next sync sends nothing, even when asked.
            server.reset_async().await;
            let none = server
                .mock_async(|when, then| {
                    when.method("POST");
                    then.status(500);
                })
                .await;
            let held = sync_tab(&gh, &cache, &tab(), clock, 1, Asked::user(), None)
                .await
                .unwrap();
            assert!(
                matches!(held, Synced::Skipped(Skipped::Held(_))),
                "{name}: {held:?}"
            );
            none.assert_calls_async(0).await;
        }
    }

    /// The shared schedule: a slot another process claimed is not read
    /// again; asking (`manual`) takes it.
    /// NEX-422: a paged issue search reads a small first page, then
    /// pages of 25, and tells each page's issues as it comes; the result
    /// still holds them all. Pages cut from a real answer.
    #[tokio::test]
    async fn a_paged_issue_search_reads_a_small_first_page() {
        let (server, gh) = setup().await;
        let whole = fixture("issue_search_cli_parent.json");
        let nodes = whole["data"]["search"]["nodes"].as_array().unwrap().clone();
        let page = |nodes: &[Value], next: Option<&str>| {
            let mut p = whole.clone();
            p["data"]["search"]["nodes"] = Value::Array(nodes.to_vec());
            p["data"]["search"]["pageInfo"] =
                json!({ "hasNextPage": next.is_some(), "endCursor": next });
            p
        };
        let asked = |first: u64, after: Option<&str>| {
            json!({ "variables": { "first": first, "after": after } }).to_string()
        };
        let first = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(asked(10, None));
                then.status(200).json_body(page(&nodes[..10], Some("c1")));
            })
            .await;
        let rest = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(asked(25, Some("c1")));
                then.status(200).json_body(page(&nodes[10..], None));
            })
            .await;
        let told = std::sync::Mutex::new(Vec::new());
        let each = |issues: &[gic_core::issues::IssueRecord]| {
            told.lock().unwrap().push(issues.len());
        };
        let paging = gic_core::provider::Paging {
            first: Some(10),
            pages: None,
            each: Some(&each),
        };
        let found = gh.search_issues_paged("q", paging).await.unwrap();
        assert_eq!(*told.lock().unwrap(), [10, 14]);
        assert_eq!(found.issues.len(), 24);
        assert!(found.complete);
        first.assert_async().await;
        rest.assert_async().await;
    }

    /// Second review of NEX-422: a small first page GitHub stops for
    /// asking too much is read again at half its size, and the later
    /// pages halve from their own size, not from the first page's.
    #[tokio::test]
    async fn a_first_page_that_asks_too_much_halves_alone() {
        let (server, gh) = setup().await;
        let whole = fixture("issue_search_cli_parent.json");
        let nodes = whole["data"]["search"]["nodes"].as_array().unwrap().clone();
        let page = |nodes: &[Value], next: Option<&str>| {
            let mut p = whole.clone();
            p["data"]["search"]["nodes"] = Value::Array(nodes.to_vec());
            p["data"]["search"]["pageInfo"] =
                json!({ "hasNextPage": next.is_some(), "endCursor": next });
            p
        };
        let asked = |first: u64, after: Option<&str>| {
            json!({ "variables": { "first": first, "after": after } }).to_string()
        };
        let stopped = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(asked(10, None));
                then.status(200).json_body(json!({
                    "data": null,
                    "errors": [ { "type": "RESOURCE_LIMITS_EXCEEDED", "path": ["search"],
                                  "message": "Resource limits for this query exceeded." } ]
                }));
            })
            .await;
        let first = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(asked(6, None));
                then.status(200).json_body(page(&nodes[..6], Some("c1")));
            })
            .await;
        let rest = server
            .mock_async(|when, then| {
                when.method("POST")
                    .json_body_includes(asked(12, Some("c1")));
                then.status(200).json_body(page(&nodes[6..], None));
            })
            .await;
        let told = std::sync::Mutex::new(Vec::new());
        let each = |issues: &[gic_core::issues::IssueRecord]| {
            told.lock().unwrap().push(issues.len());
        };
        let paging = gic_core::provider::Paging {
            first: Some(10),
            pages: None,
            each: Some(&each),
        };
        let found = gh.search_issues_paged("q", paging).await.unwrap();
        assert_eq!(*told.lock().unwrap(), [6, 18]);
        assert_eq!(found.issues.len(), 24);
        assert!(stopped.calls_async().await >= 1);
        first.assert_async().await;
        rest.assert_async().await;
    }

    #[tokio::test]
    async fn a_claimed_tab_is_left_to_its_holder() {
        let dir = scratch("tab-claim");
        let cache = cache(&dir.0);
        let (server, gh) = setup().await;
        let search = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .json_body(fixture("issue_search_cli_parent.json"));
            })
            .await;
        let now = clock();
        assert!(
            cache
                .claim_scope(tab().scope(), now, now + 60_000, false)
                .await
                .unwrap()
        );
        let skipped = sync_tab(&gh, &cache, &tab(), clock, 0, Asked::default(), None)
            .await
            .unwrap();
        assert_eq!(skipped, Synced::Skipped(Skipped::Claimed));
        search.assert_calls_async(0).await;
        let done = sync_tab(&gh, &cache, &tab(), clock, 0, Asked::user(), None)
            .await
            .unwrap();
        assert!(matches!(done, Synced::Stored(_)), "{done:?}");
        search.assert_calls_async(1).await;
    }

    /// An issue's detail reads its older comment pages, newest page
    /// first, and stores all 231 comments of cli/cli#14090 oldest first.
    /// A failed page fails the read, and the stored detail stays.
    #[tokio::test]
    async fn a_detail_reads_every_comment_page() {
        let dir = scratch("detail-pages");
        let cache = cache(&dir.0);
        let (server, gh) = setup().await;
        let first = fixture("issue_detail_cli_14090.json");
        let page2 = fixture("issue_comments_cli_14090_2.json");
        let c1 = first["data"]["repository"]["issue"]["conversation"]["pageInfo"]["startCursor"]
            .as_str()
            .unwrap()
            .to_owned();
        let c2 = page2["data"]["node"]["comments"]["pageInfo"]["startCursor"]
            .as_str()
            .unwrap()
            .to_owned();
        server
            .mock_async(move |when, then| {
                when.method("POST").body_includes("issue(number: $number)");
                then.status(200).json_body(first.clone());
            })
            .await;
        server
            .mock_async(move |when, then| {
                when.method("POST")
                    .json_body_includes(json!({"variables":{"before":c1.clone()}}).to_string());
                then.status(200).json_body(page2.clone());
            })
            .await;
        let last = server
            .mock_async(move |when, then| {
                when.method("POST")
                    .json_body_includes(json!({"variables":{"before":c2.clone()}}).to_string());
                then.status(200)
                    .json_body(fixture("issue_comments_cli_14090_3.json"));
            })
            .await;
        let started = clock();
        let d = gh.issue_by_number("cli/cli", 14090).await.unwrap();
        assert_eq!(
            (d.comments.len(), d.comments_total, d.older),
            (231, 231, false)
        );
        assert!(
            d.comments
                .windows(2)
                .all(|w| w[0].created_at_ms <= w[1].created_at_ms),
            "oldest first"
        );
        cache.record_issue_detail(started, d, None).await.unwrap();
        let id = IssueId {
            host: Host::github_com(),
            repo_db_id: 212613049,
            number: 14090,
        };
        let stored = cache.issue_detail(id.clone()).await.unwrap().unwrap();
        assert_eq!(stored.comments.len(), 231);

        last.delete_async().await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("before: $before");
                then.status(502).body("<html>timeout</html>");
            })
            .await;
        assert!(gh.issue_by_number("cli/cli", 14090).await.is_err());
        assert_eq!(cache.issue_detail(id).await.unwrap().unwrap(), stored);
    }

    /// NEX-423: what an issue names, from real answers (2026-11-17):
    /// cli/cli#14529's six sub-issues and its parent, astral-sh/ty#3556's
    /// five blockers. Each is a row with its own fix; the links store as
    /// one snapshot, and an organization's denial of one node drops that
    /// node only.
    #[tokio::test]
    async fn an_issues_links_read_as_rows() {
        let dir = scratch("related");
        let cache = cache(&dir.0);
        let (server, gh) = setup().await;
        let subs = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({"variables":{"id":"I_kwDODKw3uc8AAAABTSoO1A"}}).to_string(),
                );
                then.status(200)
                    .json_body(fixture("issue_related_cli_14529.json"));
            })
            .await;
        let r = gh.issue_related("I_kwDODKw3uc8AAAABTSoO1A").await.unwrap();
        subs.assert_async().await;
        let numbers: Vec<u64> = r.sub_issues.issues.iter().map(|i| i.number).collect();
        assert_eq!(numbers, [14523, 14524, 14525, 14526, 14527, 14528]);
        assert_eq!(r.sub_issues.total, 6);
        assert_eq!(r.blocked_by.as_ref().map(|b| b.total), Some(0));
        let parent = r.parent.as_ref().unwrap();
        assert_eq!(parent.number, 14563);
        assert!(parent.sub_issues.is_some_and(|s| s.total >= 1));
        // Each row holds its closing PRs, read as the list reads them.
        assert!(r.sub_issues.issues.iter().all(|i| i.fixes.is_some()));
        // Stored: the links hang on the issue's row.
        let own = IssueId {
            host: Host::github_com(),
            repo_db_id: 212613049,
            number: 14529,
        };
        // The issue's own row, as a tab read stores it: here its parent's
        // row under its number, naming that parent.
        let mut row = r.parent.clone().unwrap();
        row.number = 14529;
        row.node_id = "I_kwDODKw3uc8AAAABTSoO1A".into();
        row.parent = Some(Some(gic_core::issues::IssueLink {
            repo_db_id: 212613049,
            full_name: "cli/cli".into(),
            number: 14563,
        }));
        cache
            .record_issue_tab(gic_core::issues::TabFetch {
                tab_key: "t".into(),
                started_ms: 1,
                finished_ms: 2,
                search: gic_core::issues::IssueSearch {
                    issues: vec![row],
                    complete: false,
                    total: 1,
                    hidden: None,
                    read_all: false,
                },
            })
            .await
            .unwrap();
        cache
            .record_issue_related(clock(), own.clone(), r)
            .await
            .unwrap();
        let page = cache
            .issue_page(own, Default::default())
            .await
            .unwrap()
            .unwrap();
        let related = page.related.unwrap();
        assert!(
            related
                .sub_issues
                .issues
                .iter()
                .all(|(_, row)| row.is_some())
        );
        assert_eq!(page.parent.map(|p| p.record.number), Some(14563));

        let mut blocked = fixture("issue_related_ty_3556.json");
        let r = to_related_of(&blocked);
        let numbers: Vec<u64> = r
            .blocked_by
            .as_ref()
            .unwrap()
            .issues
            .iter()
            .map(|i| i.number)
            .collect();
        assert_eq!(numbers, [3576, 3559, 3558, 3557, 3555]);
        assert!((r.sub_issues.total, r.parent.is_none()) == (0, true));
        // An organization keeps one blocker from the token: it is
        // counted, not listed, and the read goes on.
        blocked["data"]["node"]["blockedBy"]["nodes"][1] = Value::Null;
        blocked["errors"] = json!([{
            "type": "FORBIDDEN",
            "path": ["node", "blockedBy", "nodes", 1],
            "extensions": { "saml_failure": true },
            "message": "Resource protected by organization SAML enforcement."
        }]);
        server.reset_async().await;
        server
            .mock_async(move |when, then| {
                when.method("POST");
                then.status(200).json_body(blocked.clone());
            })
            .await;
        let r = gh.issue_related("I_kwDOOje-Bs8AAAABDkaUEQ").await.unwrap();
        let b = r.blocked_by.unwrap();
        assert_eq!((b.total, b.issues.len()), (5, 4));
    }

    fn to_related_of(answer: &Value) -> gic_core::issues::IssueRelated {
        let node: gic_github::issues::RelatedNode =
            serde_json::from_value(answer["data"]["node"].clone()).unwrap();
        gic_github::issues::to_related(&Host::github_com(), node, &[]).unwrap()
    }

    /// A number that is no issue (a PR, or none) is not found.
    #[tokio::test]
    async fn a_number_that_is_no_issue_is_not_found() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(json!({
                    "data": { "repository": { "issue": null } },
                    "errors": [{
                        "type": "NOT_FOUND",
                        "path": ["repository", "issue"],
                        "message": "Could not resolve to an Issue with the number of 14951."
                    }]
                }));
            })
            .await;
        let err = gh.issue_by_number("cli/cli", 14951).await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::NotFound);
    }
}

mod base_tip {
    //! NEX-386: the tip of a PR's base branch now, its first parents and
    //! its contexts, from real answers (2026-11-14), and what a failed
    //! job of a real PR is there.

    use super::*;
    use gic_core::ci::Retention;
    use gic_core::origin::{BaseState, Key, base_state};

    fn fixture(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    fn job(workflow: &str, name: &str) -> Key {
        Key::Run {
            workflow: Some(workflow.into()),
            app: None,
            name: name.into(),
        }
    }

    async fn serve(server: &MockServer, branch: &str, body: Value) {
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("ref(qualifiedName: $ref)")
                    .json_body_includes(
                        json!({ "variables": { "ref": format!("refs/heads/{branch}") } })
                            .to_string(),
                    );
                then.status(200).json_body(body);
            })
            .await;
    }

    /// cli/cli: the job that failed on cli/cli#15052 ran green on
    /// `trunk`. rust-lang/rust: a PR job ("PR - …") is not an `auto` job
    /// of `main`: not run, never green. kubernetes: prow reports nothing
    /// on `master`, so there is no rollup: not run while the tip is
    /// younger than the CI retention, unknown after.
    #[tokio::test]
    async fn real_base_tips_give_each_failed_job_its_state() {
        let (server, gh) = setup().await;
        serve(
            &server,
            "trunk",
            fixture(include_str!("fixtures/branch_tip_cli.json")),
        )
        .await;
        serve(
            &server,
            "main",
            fixture(include_str!("fixtures/branch_tip_rust.json")),
        )
        .await;
        serve(
            &server,
            "master",
            fixture(include_str!("fixtures/branch_tip_k8s.json")),
        )
        .await;
        let keep = Retention::default();

        let cli = gh.branch_tip("R_cli", "trunk").await.unwrap().unwrap();
        assert_eq!(cli.oid, "3d5a9e355a837f2f5ee78d7484c118cc1342ad1a");
        assert_eq!(cli.parents.len(), 4);
        assert_eq!(cli.parents[0], "e1110093f516b3e595cae3bef8a20c7bf39c2d14");
        assert_eq!((cli.contexts.len(), cli.complete), (10, true));
        let now = cli.committed_at_ms.unwrap() + 3_600_000;
        let failed = job(
            "Unit and Integration Tests",
            "integration-tests (macos-latest)",
        );
        assert_eq!(base_state(&cli, &failed, keep, now), BaseState::Green);
        let other = job("Unit and Integration Tests", "integration-tests (freebsd)");
        assert_eq!(base_state(&cli, &other, keep, now), BaseState::NotRun);
        // NEX-396: each context keeps its app's database ID, as a PR's
        // check does (GitHub Actions: 15368). The failed job's app
        // matches; another app's check of that name would not.
        assert!(cli.contexts.iter().all(|c| matches!(
            c,
            gic_core::landed::RollupContext::Run {
                app_id: Some(15_368),
                ..
            }
        )));
        let of_app = |app: u64| Key::Run {
            workflow: Some("Unit and Integration Tests".into()),
            app: Some(app),
            name: "integration-tests (macos-latest)".into(),
        };
        assert_eq!(
            base_state(&cli, &of_app(15_368), keep, now),
            BaseState::Green
        );
        assert_eq!(base_state(&cli, &of_app(1), keep, now), BaseState::NotRun);

        let rust = gh.branch_tip("R_rust", "main").await.unwrap().unwrap();
        assert_eq!((rust.contexts.len(), rust.complete), (93, true));
        let now = rust.committed_at_ms.unwrap() + 3_600_000;
        let pr_job = job("CI", "PR - test-pr-check-2");
        assert_eq!(base_state(&rust, &pr_job, keep, now), BaseState::NotRun);

        let k8s = gh.branch_tip("R_k8s", "master").await.unwrap().unwrap();
        assert!(k8s.contexts.is_empty() && k8s.complete);
        assert_eq!(k8s.parents.len(), 4);
        let prow = Key::Status("pull-kubernetes-integration".into());
        let young = k8s.committed_at_ms.unwrap() + 3_600_000;
        assert_eq!(base_state(&k8s, &prow, keep, young), BaseState::NotRun);
        let old = young + 2 * gic_core::ci::DAY_MS;
        assert_eq!(base_state(&k8s, &prow, keep, old), BaseState::Unknown);
    }

    /// oven-sh/bun while its tip still ran: the push job and Buildkite
    /// are running there. One commit below, Buildkite had failed and the
    /// push job had passed.
    #[tokio::test]
    async fn a_running_tip_and_the_commits_below_it() {
        use gic_core::origin::{Finished, finished};
        let (server, gh) = setup().await;
        serve(
            &server,
            "main",
            fixture(include_str!("fixtures/branch_tip_bun_running.json")),
        )
        .await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("c3: object(oid: $o3)");
                then.status(200).json_body(fixture(include_str!(
                    "fixtures/rollup_contexts_bun_below_tip.json"
                )));
            })
            .await;
        let tip = gh.branch_tip("R_bun", "main").await.unwrap().unwrap();
        let now = tip.committed_at_ms.unwrap() + 600_000;
        let lints = job("source-lints", "Source lints");
        let buildkite = Key::Status("buildkite/bun".into());
        let keep = Retention::default();
        assert_eq!(base_state(&tip, &lints, keep, now), BaseState::Running);
        assert_eq!(base_state(&tip, &buildkite, keep, now), BaseState::Running);
        // A job not there yet while `source-lints` and Buildkite run may
        // still start: unknown, never `not_run` (review of #560).
        let later = job("source-lints", "a job that needs Source lints");
        assert_eq!(base_state(&tip, &later, keep, now), BaseState::Unknown);
        assert_eq!(
            base_state(&tip, &Key::Status("buildkite/other".into()), keep, now),
            BaseState::Unknown
        );
        let below = gh.rollup_contexts("R_bun", &tip.parents).await.unwrap();
        assert_eq!(below.len(), 4);
        let one_below = |state| {
            Ok(Some(Finished {
                state,
                oid: "e0c9596ca5e530876f1b10cef450909174fbe542".into(),
                behind: 1,
            }))
        };
        assert_eq!(
            finished(&tip.parents, &below, &buildkite),
            one_below(BaseState::Red)
        );
        assert_eq!(
            finished(&tip.parents, &below, &lints),
            one_below(BaseState::Green)
        );
    }

    /// A branch the repo does not have: no tip, not an error.
    #[tokio::test]
    async fn a_branch_that_is_gone_has_no_tip() {
        let (server, gh) = setup().await;
        serve(
            &server,
            "gone",
            json!({ "data": { "node": { "__typename": "Repository", "ref": null } } }),
        )
        .await;
        assert_eq!(gh.branch_tip("R_cli", "gone").await.unwrap(), None);
    }

    /// astral-sh/uv's tip holds more than 100 contexts. A second page
    /// that fails leaves the list not complete: a job not on page 1 is
    /// unknown, never `not_run`. A rate limit on that page fails the read.
    #[tokio::test]
    async fn a_failed_second_page_leaves_the_contexts_not_complete() {
        let (server, gh) = setup().await;
        serve(
            &server,
            "main",
            fixture(include_str!("fixtures/branch_tip_uv.json")),
        )
        .await;
        let page = server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("contexts(first: 100, after: $after)");
                then.status(500).body("oops");
            })
            .await;
        let tip = gh.branch_tip("R_uv", "main").await.unwrap().unwrap();
        assert_eq!((tip.contexts.len(), tip.complete), (100, false));
        let now = tip.committed_at_ms.unwrap();
        let missing = job("CI", "a job on page 2");
        assert_eq!(
            base_state(&tip, &missing, Retention::default(), now),
            BaseState::Unknown
        );
        page.delete_async().await;
        server
            .mock_async(|when, then| {
                when.method("POST")
                    .body_includes("contexts(first: 100, after: $after)");
                then.status(403)
                    .header("retry-after", "42")
                    .json_body(json!({ "message": "You have exceeded a secondary rate limit." }));
            })
            .await;
        let err = gh.branch_tip("R_uv", "main").await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::RateLimited);
    }

    /// The tip read itself: a rate limit, a refused token, malformed JSON
    /// and a slow host are errors that say so (the caller marks each job
    /// `unknown`).
    #[tokio::test]
    async fn a_failed_tip_read_is_an_error() {
        let cases: Vec<(Answer, ErrorCode)> = vec![
            (
                answer(|then| {
                    then.status(200)
                        .header("x-ratelimit-remaining", "0")
                        .header("x-ratelimit-reset", "1800000000")
                        .json_body(json!({ "errors": [ { "type": "RATE_LIMITED", "message": "API rate limit exceeded" } ] }))
                }),
                ErrorCode::RateLimited,
            ),
            (
                answer(|then| {
                    then.status(401)
                        .json_body(json!({ "message": "Bad credentials" }))
                }),
                ErrorCode::Auth,
            ),
            (
                answer(|then| then.status(200).body("{\"data\": {\"node\": ")),
                ErrorCode::Host,
            ),
            (
                answer(|then| {
                    then.status(200)
                        .json_body(json!({ "data": { "node": { "__typename": "Repository", "ref": { "target": { "__typename": "Commit", "id": "C_1", "oid": "not an oid" } } } } }))
                }),
                ErrorCode::Host,
            ),
        ];
        for (build, code) in cases {
            let (server, gh) = setup().await;
            server
                .mock_async(|when, then| {
                    when.method("POST");
                    build(then);
                })
                .await;
            let err = gh.branch_tip("R_cli", "trunk").await.unwrap_err();
            assert_eq!(err.code(), code, "{err}");
        }
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .json_body(fixture(include_str!("fixtures/branch_tip_cli.json")))
                    .delay(Duration::from_secs(1));
            })
            .await;
        let gh = GitHub::new(
            Client::for_local_test(
                &format!("{}/graphql", server.base_url()),
                SecretString::from(TOKEN.to_owned()),
                Pacing {
                    request_timeout: Duration::from_millis(150),
                    ..fast()
                },
            )
            .unwrap(),
        );
        let err = gh.branch_tip("R_cli", "trunk").await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Network);
    }
}

mod journey {
    //! NEX-384: a PR's journey from a real answer (rust-lang/rust#158734,
    //! 2026-11-14, merged by bors), stored through core and read back;
    //! every failed or partial read leaves the stored detail as it was.

    use super::*;
    use gic_core::cache::{Cache, Owner};
    use gic_core::life::{Actor, Item, ItemKind};

    const ID: &str = "PR_kwDOAAsO6M7tndJQ";

    fn answer() -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/pr_detail_rust_158734_journey.json");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        json!({ "data": { "node": v["data"]["repository"]["pullRequest"].clone() } })
    }

    fn client(server: &MockServer, pacing: Pacing) -> GitHub {
        GitHub::new(
            Client::for_local_test(
                &format!("{}/graphql", server.base_url()),
                SecretString::from(TOKEN.to_owned()),
                pacing,
            )
            .unwrap(),
        )
    }

    fn scratch(name: &str) -> (std::path::PathBuf, Cache) {
        let dir =
            std::env::temp_dir().join(format!("gic-github-journey-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: gic_proto::AccountId {
                host: gic_proto::Host::github_com(),
                user_db_id: 1,
            },
            login: "user1".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        (dir, cache)
    }

    /// The session's step: read the detail, then store it.
    async fn read(gh: &GitHub, cache: &Cache, at: i64) -> gic_core::Result<()> {
        let d = gh.pr_detail(ID).await?;
        cache.record_pr_detail(at, d).await
    }

    #[tokio::test]
    async fn the_journey_is_stored_and_a_failed_read_keeps_it() {
        let (dir, cache) = scratch("store");
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("timelineItems");
                then.status(200).json_body(answer());
            })
            .await;
        read(&client(&server, fast()), &cache, 1_000).await.unwrap();
        let id = cache
            .find_pr("rust-lang/rust".into(), 158_734)
            .await
            .unwrap()
            .unwrap();
        let stored = || async {
            cache
                .get_pr(id.clone())
                .await
                .unwrap()
                .unwrap()
                .detail
                .unwrap()
        };
        let before = stored().await;
        let journey = before.life.as_ref().unwrap().journey.clone().unwrap();
        assert_eq!(
            journey.items,
            [Item {
                kind: ItemKind::Ready,
                at_ms: 1_784_709_742_000,
            }]
        );
        assert_eq!((journey.items_total, journey.approvals_total), (1, 1));
        assert!(!journey.draft);
        assert_eq!(
            journey.merged_by,
            Some(Actor {
                login: "rust-bors".into(),
                kind: gic_proto::AuthorKind::Bot,
            })
        );

        let fast_timeout = Pacing {
            request_timeout: Duration::from_millis(150),
            ..fast()
        };
        let slow = answer_with(|then| {
            then.status(200)
                .json_body(json!({}))
                .delay(Duration::from_secs(1))
        });
        // A partial answer: the journey's events failed on the host.
        let mut partial = answer();
        partial["data"]["node"]["journey"] = Value::Null;
        partial["errors"] = json!([{ "path": ["node", "journey"], "message": "timeout" }]);
        // A shape gic cannot read: an event with a null time.
        let mut cut = answer();
        cut["data"]["node"]["journey"]["nodes"][0]["createdAt"] = Value::Null;
        let cases: Vec<(&str, Answer, ErrorCode, Pacing)> = vec![
            (
                "403",
                answer_with(|then| {
                    then.status(403)
                        .json_body(json!({ "message": "Forbidden" }))
                }),
                ErrorCode::Host,
                fast(),
            ),
            (
                "429",
                answer_with(|then| then.status(429).body("slow down")),
                ErrorCode::RateLimited,
                fast(),
            ),
            ("timeout", slow, ErrorCode::Network, fast_timeout),
            (
                "malformed",
                answer_with(|then| then.status(200).body("{\"data\": {\"node\": ")),
                ErrorCode::Host,
                fast(),
            ),
            (
                "partial",
                answer_with(move |then| then.status(200).json_body(partial.clone())),
                ErrorCode::Host,
                fast(),
            ),
            (
                "null time",
                answer_with(move |then| then.status(200).json_body(cut.clone())),
                ErrorCode::Host,
                fast(),
            ),
        ];
        for (i, (name, send, code, pacing)) in cases.into_iter().enumerate() {
            let server = MockServer::start_async().await;
            server
                .mock_async(|when, then| {
                    when.any_request();
                    then.and(send);
                })
                .await;
            let e = read(&client(&server, pacing), &cache, 2_000 + i as i64)
                .await
                .unwrap_err();
            assert_eq!(e.code(), code, "{name}: {e}");
            assert_eq!(stored().await, before, "{name}");
        }
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn answer_with(build: impl Fn(Then) -> Then + 'static) -> Answer {
        super::answer(build)
    }
}

mod drift {
    //! NEX-387: the tip of a PR's base branch now and its merge base with
    //! the PR's head, from real answers (2026-11-14): one REST compare
    //! from page 2 and the repo's default branch. No GraphQL.

    use super::*;

    const RUST_HEAD: &str = "44927e567a0b359bba9467368ccb97da4a9d7ddb";
    const K8S_HEAD: &str = "55ec966ac1291bed0d6f36b19c4c460f0ba57096";
    const BUN_HEAD: &str = "547a8fec2a5cf65354f8ba79cff0abc112b87af5";
    const STACKED_HEAD: &str = "ec5f1b9fa0abe3e0d3f3d048cb578f53d6d75c73";

    async fn serve(
        server: &MockServer,
        repo: u64,
        branch: &str,
        head: &str,
        compare: &str,
        repo_answer: &str,
    ) {
        let path = format!("/repositories/{repo}/compare/{branch}...{head}");
        let compare: Value = serde_json::from_str(compare).unwrap();
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(path)
                    .query_param("per_page", "1")
                    .query_param("page", "2");
                then.status(200).json_body(compare);
            })
            .await;
        let answer: Value = serde_json::from_str(repo_answer).unwrap();
        server
            .mock_async(|when, then| {
                when.method("GET").path(format!("/repositories/{repo}"));
                then.status(200).json_body(answer);
            })
            .await;
    }

    /// rust-lang/rust#161950: GitHub counts 197 commits since the merge
    /// base, also those inside merged branches (6 on the first-parent
    /// chain). kubernetes#137568 (merged since): its head is the merge
    /// base. bun#38458: 24 squash merges. A stacked bun PR (#48955): its
    /// base is another PR's branch, by name with slashes; it did not move.
    #[tokio::test]
    async fn real_compares_give_the_tip_the_merge_base_and_the_count() {
        let (server, gh) = setup().await;
        serve(
            &server,
            724_712,
            "main",
            RUST_HEAD,
            include_str!("fixtures/drift_compare_rust_161950.json"),
            include_str!("fixtures/drift_repo_rust.json"),
        )
        .await;
        serve(
            &server,
            20_580_498,
            "master",
            K8S_HEAD,
            include_str!("fixtures/drift_compare_k8s_137568.json"),
            include_str!("fixtures/drift_repo_k8s.json"),
        )
        .await;
        serve(
            &server,
            357_728_969,
            "main",
            BUN_HEAD,
            include_str!("fixtures/drift_compare_bun_38458.json"),
            include_str!("fixtures/drift_repo_bun.json"),
        )
        .await;
        serve(
            &server,
            357_728_969,
            "robobun%2Fe18f67cd%2Fnode-stream-poll-only",
            STACKED_HEAD,
            include_str!("fixtures/drift_compare_bun_48955_stacked.json"),
            include_str!("fixtures/drift_repo_bun.json"),
        )
        .await;

        let rust = gh
            .branch_merge_base(724_712, "main", RUST_HEAD)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rust.default_branch, "main");
        assert_eq!(rust.tip_oid, "5f4effd579500175af844241eb179e756190f1e7");
        assert_eq!(rust.tip_at_ms, Some(1_794_597_824_000));
        assert_eq!(
            rust.merge_base_oid,
            "29a5d066d98b58d948d285ba22390a5f849f5938"
        );
        assert_eq!(rust.merge_base_at_ms, Some(1_794_482_724_000));
        assert_eq!(rust.host_commits, 197);

        let k8s = gh
            .branch_merge_base(20_580_498, "master", K8S_HEAD)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(k8s.default_branch, "master");
        assert_eq!(k8s.merge_base_oid, K8S_HEAD);
        assert_eq!(k8s.host_commits, 58);

        let bun = gh
            .branch_merge_base(357_728_969, "main", BUN_HEAD)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bun.tip_oid, "4df48e4bf21ca71259155cc3897c6534b23daefd");
        assert_eq!(
            bun.merge_base_oid,
            "9ea3c693a2046ccec4335be915c54067486998b5"
        );
        assert_eq!(bun.host_commits, 24);

        let stacked = gh
            .branch_merge_base(
                357_728_969,
                "robobun/e18f67cd/node-stream-poll-only",
                STACKED_HEAD,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stacked.default_branch, "main");
        assert_eq!(stacked.tip_oid, stacked.merge_base_oid);
        assert_eq!(stacked.host_commits, 0);
    }

    /// A branch or head GitHub does not have is `None`; every other
    /// failure is an error, and a head that is no commit is never sent.
    #[tokio::test]
    async fn a_failed_compare_is_an_error_and_a_missing_one_is_none() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("GET");
                then.status(404)
                    .json_body(json!({ "message": "Not Found", "status": "404" }));
            })
            .await;
        assert_eq!(
            gh.branch_merge_base(1, "gone", RUST_HEAD).await.unwrap(),
            None
        );
        let err = gh.branch_merge_base(1, "main", "HEAD").await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Internal);

        let good: Value =
            serde_json::from_str(include_str!("fixtures/drift_compare_rust_161950.json")).unwrap();
        let mut bad_oid = good.clone();
        bad_oid["merge_base_commit"]["sha"] = json!("not an oid");
        let mut bad_time = good.clone();
        bad_time["base_commit"]["commit"]["committer"]["date"] = json!("yesterday");
        let cases: Vec<(Answer, ErrorCode)> = vec![
            (
                answer(|then| {
                    then.status(429)
                        .header("retry-after", "60")
                        .json_body(json!({ "message": "API rate limit exceeded" }))
                }),
                ErrorCode::RateLimited,
            ),
            (
                answer(|then| {
                    then.status(401)
                        .json_body(json!({ "message": "Bad credentials" }))
                }),
                ErrorCode::Auth,
            ),
            (
                answer(|then| then.status(200).body("{\"base_commit\": ")),
                ErrorCode::Host,
            ),
            (
                answer(move |then| then.status(200).json_body(bad_oid.clone())),
                ErrorCode::Host,
            ),
            (
                answer(move |then| then.status(200).json_body(bad_time.clone())),
                ErrorCode::Host,
            ),
        ];
        for (build, code) in cases {
            let (server, gh) = setup().await;
            server
                .mock_async(|when, then| {
                    when.method("GET");
                    build(then);
                })
                .await;
            let err = gh
                .branch_merge_base(724_712, "main", RUST_HEAD)
                .await
                .unwrap_err();
            assert_eq!(err.code(), code, "{err}");
        }
        // The compare is good, the repo read fails: no answer.
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("GET").path_includes("/compare/");
                then.status(200).json_body(good.clone());
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repositories/724712");
                then.status(502).body("bad gateway");
            })
            .await;
        let err = gh
            .branch_merge_base(724_712, "main", RUST_HEAD)
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Host, "{err}");
        // A timeout.
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method("GET");
                then.status(200)
                    .json_body(good.clone())
                    .delay(Duration::from_secs(1));
            })
            .await;
        let gh = GitHub::new(
            Client::for_local_test(
                &format!("{}/graphql", server.base_url()),
                SecretString::from(TOKEN.to_owned()),
                Pacing {
                    request_timeout: Duration::from_millis(150),
                    ..fast()
                },
            )
            .unwrap(),
        );
        let err = gh
            .branch_merge_base(724_712, "main", RUST_HEAD)
            .await
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Network);
    }
}

mod drift_store {
    //! NEX-387: base drift read through core and stored, from real
    //! answers (rust-lang/rust, 2026-11-14): the compare of `main` and
    //! #161950's head, and the 31 PRs merged into `main` from the merge
    //! base's commit time on. The detail of #158734 (a real answer) stands
    //! in for the PR, with #161950's head and an open state. Every failed
    //! read leaves the stored facts and PRs as they were.

    use super::*;
    use gic_core::cache::{Cache, Owner};
    use gic_core::drift::{Drift, Moved, Target};

    const ID: &str = "PR_kwDOAAsO6M7tndJQ";
    const HEAD: &str = "44927e567a0b359bba9467368ccb97da4a9d7ddb";
    /// 2026-11-14T22:13:27Z: the merged PRs' fixture ends here.
    const NOW: i64 = 1_794_694_407_000;
    /// rust-lang/rust#161950's 21 files.
    const FILES: &[&str] = &[
        "compiler/rustc_codegen_llvm/src/abi.rs",
        "compiler/rustc_codegen_llvm/src/builder.rs",
        "compiler/rustc_codegen_llvm/src/llvm/ffi.rs",
        "compiler/rustc_codegen_ssa/src/mir/block.rs",
        "compiler/rustc_codegen_ssa/src/traits/type_.rs",
        "compiler/rustc_target/src/callconv/mod.rs",
        "compiler/rustc_target/src/callconv/x86.rs",
        "compiler/rustc_target/src/callconv/x86_win32.rs",
        "src/doc/rustc/src/platform-support.md",
        "tests/assembly-llvm/c-variadic/x86-linux.rs",
        "tests/assembly-llvm/c-variadic/x86-windows.rs",
        "tests/assembly-llvm/x86-return-float-c.rs",
        "tests/assembly-llvm/x87_f80.rs",
        "tests/auxiliary/rust_test_helpers.c",
        "tests/codegen-llvm/float/f16b.rs",
        "tests/codegen-llvm/float/x86-return-float-c.rs",
        "tests/codegen-llvm/reg-struct-return.rs",
        "tests/codegen-llvm/repr/transparent.rs",
        "tests/codegen-llvm/x86-abi/single-fp-element.rs",
        "tests/ui/abi/numbers-arithmetic/return-float.rs",
        "tests/ui/abi/pass-indirectly-attr.stderr",
    ];

    fn fixture(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn clock() -> i64 {
        NOW
    }

    fn later() -> i64 {
        NOW + 60_000
    }

    fn client(server: &MockServer, pacing: Pacing) -> GitHub {
        GitHub::new(
            Client::for_local_test(
                &format!("{}/graphql", server.base_url()),
                SecretString::from(TOKEN.to_owned()),
                pacing,
            )
            .unwrap(),
        )
    }

    /// A cache that holds the open PR with its files.
    async fn scratch(name: &str) -> (Cache, Target) {
        let dir =
            std::env::temp_dir().join(format!("gic-github-drift-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: gic_proto::AccountId {
                host: gic_proto::Host::github_com(),
                user_db_id: 1,
            },
            login: "user1".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        let mut pr =
            fixture("pr_detail_rust_158734_journey.json")["data"]["repository"]["pullRequest"]
                .clone();
        pr["state"] = json!("OPEN");
        pr["mergedAt"] = Value::Null;
        pr["closedAt"] = Value::Null;
        pr["mergedBy"] = Value::Null;
        pr["mergeCommit"] = Value::Null;
        pr["headRefOid"] = json!(HEAD);
        pr["commits"]["nodes"][0]["commit"]["oid"] = json!(HEAD);
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .json_body(json!({ "data": { "node": pr } }));
            })
            .await;
        let d = client(&server, fast()).pr_detail(ID).await.unwrap();
        cache.record_pr_detail(NOW - 1_000, d).await.unwrap();
        let files = gic_core::files::FileList {
            head_oid: HEAD.into(),
            base_ref: "main".into(),
            files: FILES
                .iter()
                .map(|p| gic_core::files::ChangedFile {
                    path: (*p).into(),
                    additions: 1,
                    deletions: 1,
                    change: None,
                })
                .collect(),
            total: FILES.len() as u64,
            fetched_at_ms: NOW - 1_000,
        };
        cache
            .record_pr_files(vec![(ID.to_owned(), files)])
            .await
            .unwrap();
        let id = cache
            .find_pr("rust-lang/rust".into(), 158_734)
            .await
            .unwrap()
            .unwrap();
        let pr = cache.get_pr(id).await.unwrap().unwrap();
        (cache, Target::of(&pr.summary).unwrap())
    }

    async fn good(server: &MockServer) {
        server
            .mock_async(|when, then| {
                when.method("GET").path_includes("/compare/");
                then.status(200)
                    .json_body(fixture("drift_compare_rust_161950.json"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET").path("/repositories/724712");
                then.status(200).json_body(fixture("drift_repo_rust.json"));
            })
            .await;
    }

    async fn moved(cache: &Cache, target: &Target) -> Drift {
        cache
            .get_pr(target.id.clone())
            .await
            .unwrap()
            .unwrap()
            .drift
            .unwrap()
    }

    fn read_of(d: Drift) -> Moved {
        match d {
            Drift::Read(m) => *m,
            other => panic!("{other:?}"),
        }
    }

    /// 197 commits by GitHub's count (merges included: no stored chain),
    /// 30 PRs: the 31 merged from the merge base's commit time on, less
    /// #165856, whose merge is the merge base (bors made it at 11:25 and
    /// merged it at 14:31). Four touch the PR's files; one more has a cut
    /// list and may touch them. Touching first.
    #[tokio::test]
    async fn a_read_stores_what_moved_and_which_prs_touch_the_files() {
        let (cache, target) = scratch("read").await;
        assert_eq!(
            moved(&cache, &target).await,
            Drift::NotRead { failed: None }
        );
        let server = MockServer::start_async().await;
        good(&server).await;
        let search = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("search(type: ISSUE");
                then.status(200)
                    .json_body(fixture("drift_merged_rust_main.json"));
            })
            .await;
        let out = gic_core::drift::read(&client(&server, fast()), &cache, &target, clock, None)
            .await
            .unwrap();
        assert_eq!((out.pages, out.complete, out.error), (1, true, None));
        search.assert_async().await;
        let m = read_of(moved(&cache, &target).await);
        assert_eq!(m.base, "main");
        assert_eq!(m.merge_base_oid, "29a5d066d98b58d948d285ba22390a5f849f5938");
        assert_eq!(
            (m.commits, m.first_parent, m.without_pr),
            (197, false, None)
        );
        assert_eq!(
            (m.prs.total, m.prs.complete, m.prs.own_files),
            (Some(30), true, true)
        );
        let numbers = |it: &mut dyn Iterator<Item = &gic_core::drift::DriftPr>| {
            it.map(|p| p.number).collect::<Vec<_>>()
        };
        let touching = numbers(&mut m.prs.touching());
        assert_eq!(touching, [165_622, 164_108, 165_918, 165_880]);
        assert_eq!(numbers(&mut m.prs.may_touch()), [165_917]);
        assert_eq!(numbers(&mut m.prs.checked.iter().take(4)), touching);
        assert!(m.prs.checked.iter().all(|p| p.number != 165_856));
        // The tip's own PR, merged hours after bors made its commit.
        assert!(m.prs.checked.iter().any(|p| p.number == 165_917));
        // The Checked facts count the one that may touch them (NEX-449).
        let pr = cache.get_pr(target.id.clone()).await.unwrap().unwrap();
        let checked = pr.checked.unwrap();
        let base = checked.base.known().unwrap();
        assert_eq!((base.touching, base.may_touch), (Some(4), Some(1)));
    }

    /// A failed compare or repo read keeps the facts and PRs read
    /// before and says why; a failed search keeps the PRs.
    #[tokio::test]
    async fn a_failed_read_keeps_what_was_stored() {
        let (cache, target) = scratch("failed").await;
        let server = MockServer::start_async().await;
        good(&server).await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .json_body(fixture("drift_merged_rust_main.json"));
            })
            .await;
        gic_core::drift::read(&client(&server, fast()), &cache, &target, clock, None)
            .await
            .unwrap();
        let first = read_of(moved(&cache, &target).await);
        let failures: Vec<(&str, Answer, ErrorCode)> = vec![
            (
                "rate limit",
                answer(|then| {
                    then.status(429)
                        .header("retry-after", "60")
                        .json_body(json!({ "message": "API rate limit exceeded" }))
                }),
                ErrorCode::RateLimited,
            ),
            (
                "token",
                answer(|then| {
                    then.status(401)
                        .json_body(json!({ "message": "Bad credentials" }))
                }),
                ErrorCode::Auth,
            ),
            (
                "malformed",
                answer(|then| then.status(200).body("{\"base_commit\": ")),
                ErrorCode::Host,
            ),
            (
                "timeout",
                answer(|then| {
                    then.status(200)
                        .json_body(json!({}))
                        .delay(Duration::from_secs(1))
                }),
                ErrorCode::Network,
            ),
        ];
        let slow = Pacing {
            request_timeout: Duration::from_millis(150),
            ..fast()
        };
        for (name, send, code) in &failures {
            let before = Moved {
                failed: None,
                ..read_of(moved(&cache, &target).await)
            };
            // The compare fails.
            let server = MockServer::start_async().await;
            server
                .mock_async(|when, then| {
                    when.any_request();
                    send(then);
                })
                .await;
            let out =
                gic_core::drift::read(&client(&server, slow.clone()), &cache, &target, later, None)
                    .await
                    .unwrap();
            assert_eq!(out.error, Some(*code), "{name}");
            let after = read_of(moved(&cache, &target).await);
            let failed = after.failed.clone().unwrap();
            assert_eq!(
                (failed.code.as_str(), failed.at_ms),
                (code.as_str(), later()),
                "{name}"
            );
            assert_eq!(
                Moved {
                    failed: None,
                    ..after
                },
                before,
                "{name}"
            );
            // The compare is good, the search fails.
            let server = MockServer::start_async().await;
            good(&server).await;
            server
                .mock_async(|when, then| {
                    when.method("POST");
                    send(then);
                })
                .await;
            let out =
                gic_core::drift::read(&client(&server, slow.clone()), &cache, &target, later, None)
                    .await
                    .unwrap();
            assert_eq!(out.error, Some(*code), "{name}");
            let after = read_of(moved(&cache, &target).await);
            assert_eq!(after.prs, before.prs, "{name}");
            // The commits are fresh: only the PRs' read failed (NEX-410).
            assert_eq!(after.failed, None, "{name}");
            assert_eq!(
                after.prs_failed.map(|f| f.code),
                Some(code.as_str().to_owned()),
                "{name}"
            );
        }
        // A branch or head GitHub does not have: `not_found`, facts kept.
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.any_request();
                then.status(404)
                    .json_body(json!({ "message": "Not Found" }));
            })
            .await;
        let out = gic_core::drift::read(&client(&server, fast()), &cache, &target, later, None)
            .await
            .unwrap();
        assert_eq!(out.error, Some(ErrorCode::NotFound));
        let after = read_of(moved(&cache, &target).await);
        assert_eq!(
            after.failed.as_ref().map(|f| f.code.as_str()),
            Some("not_found")
        );
        assert_eq!(after.prs, first.prs);
        assert_eq!(
            (after.merge_base_oid, after.commits),
            (first.merge_base_oid, first.commits)
        );
    }
}

/// The Triage tab's batch send end to end (NEX-424): the real client, the
/// write core and the cache against a fake GitHub. The issues come from
/// a live read of astral-sh/uv (`triage_issues_uv.json`).
mod triage_send {
    use super::*;
    use gic_core::cache::{Cache, Owner};
    use gic_core::triage::{CloseWhy, Outcome, RepoAsk, Write};
    use gic_proto::{AccountId, Host, IssueId};
    use std::sync::{Arc, Mutex};

    const UV: u64 = 699_532_645;

    fn issue_id(n: u64) -> IssueId {
        IssueId {
            host: Host::github_com(),
            repo_db_id: UV,
            number: n,
        }
    }

    /// The issue's context as the write core reads it; `updated`: its
    /// `updatedAt` now.
    fn context(number: u64, node: &str, updated: &str) -> Value {
        json!({
            "viewer": { "login": "torben" },
            "repository": {
                "databaseId": UV, "id": "R_kgDOKbIFZQ", "nameWithOwner": "astral-sh/uv",
                "isPrivate": false, "viewerPermission": "WRITE", "hasIssuesEnabled": true,
                "isArchived": false, "owner": { "login": "astral-sh" },
                "issue": {
                    "id": node, "number": number, "state": "OPEN", "stateReason": null,
                    "updatedAt": updated, "locked": false,
                    "labels": { "totalCount": 0, "nodes": [] },
                    "assignedActors": { "totalCount": 0, "nodes": [] }
                }
            }
        })
    }

    /// A fake GitHub for the batch: the triage read, the write context
    /// of each issue (#2658 changed since the decision), the mutations
    /// (the close of #23275 answers 502: a lost answer), and no detail
    /// read (the read after the send fails, which is reported).
    async fn fake(server: &MockServer, mutations: Arc<Mutex<Vec<String>>>) -> Mock<'_> {
        let page: Value =
            serde_json::from_str(include_str!("fixtures/triage_issues_uv.json")).unwrap();
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.respond_with(move |req| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    let query = body["query"].as_str().unwrap_or_default();
                    let vars = &body["variables"];
                    let ok = |data: Value| {
                        HttpMockResponse::builder()
                            .status(200)
                            .body(json!({ "data": data }).to_string())
                            .build()
                    };
                    if query.starts_with("mutation") {
                        let field = query
                            .split('{')
                            .nth(1)
                            .and_then(|t| t.split('(').next())
                            .unwrap_or_default()
                            .trim()
                            .to_owned();
                        mutations.lock().unwrap().push(field.clone());
                        return match field.as_str() {
                            "closeIssue" => HttpMockResponse::builder().status(502).build(),
                            "addComment" => ok(json!({ "addComment": { "commentEdge": { "node": { "id": "IC_new" } } } })),
                            other => ok(json!({ other: { "issue": { "id": "x" } } })),
                        };
                    }
                    if query.contains("issues(first:") {
                        return ok(page["data"].clone());
                    }
                    if query.contains("viewer { login }") {
                        let n = vars["number"].as_u64().unwrap();
                        let (node, updated) = match n {
                            23275 => ("I_kwDOKbIFZc8AAAABgBR_1g", "2026-11-17T11:44:37Z"),
                            2658 => ("I_kwDOKbIFZc6DhO63", "2026-11-17T15:00:00Z"),
                            _ => ("I_kwDOKbIFZc6TuevM", "2026-11-17T13:57:51Z"),
                        };
                        return ok(context(n, node, updated));
                    }
                    HttpMockResponse::builder()
                        .status(200)
                        .body(
                            json!({ "data": { "node": null }, "errors": [{ "type": "NOT_FOUND", "message": "not here" }] })
                                .to_string(),
                        )
                        .build()
                });
            })
            .await
    }

    #[tokio::test]
    async fn a_lost_answer_stops_the_batch_and_nothing_is_sent_twice() {
        let (server, gh) = setup().await;
        let mutations = Arc::new(Mutex::new(Vec::new()));
        let _mock = fake(&server, mutations.clone()).await;
        let dir = std::env::temp_dir().join(format!("gic-triage-send-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: AccountId {
                host: Host::github_com(),
                user_db_id: 1,
            },
            login: "torben".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        // The triage read, stored as the tab stores it.
        let ask = RepoAsk {
            node_id: "R_kgDOKbIFZQ".into(),
            full_name: "astral-sh/uv".into(),
            intake: None,
            limit: 100,
        };
        // The fake answers every page with the same issues: a walk that
        // repeats stops, incomplete, and never loops.
        let read = tokio::time::timeout(Duration::from_secs(10), gh.triage_issues(&ask))
            .await
            .expect("the walk stops")
            .unwrap();
        assert!(!read.complete, "a repeated page is no stable read");
        assert_eq!(read.issues.len(), 4);
        cache.record_triage_read(UV, 1, 2, read).await.unwrap();
        // Three decisions, in this order: a reply and a close; a comment
        // on an issue that changed since; a lock.
        let close = vec![
            Write::Comment {
                body: "Thanks; this is not planned.".into(),
                asks_info: false,
            },
            Write::Close {
                why: CloseWhy::NotPlanned,
                duplicate_of: None,
            },
        ];
        for (n, seen, writes) in [
            (23275, "2026-11-17T11:44:37Z", close),
            (
                2658,
                "2026-11-17T11:31:42Z",
                vec![Write::Comment {
                    body: "Can you share the lock file?".into(),
                    asks_info: true,
                }],
            ),
            (6349, "2026-11-17T13:57:51Z", vec![Write::Lock]),
        ] {
            cache
                .stage_triage(issue_id(n), seen.into(), writes, 10)
                .await
                .unwrap();
        }
        let staged = cache.triage_staged().await.unwrap();
        let clock: gic_core::session::Clock = || 1_790_000_000_000;
        let prepared = gic_core::triage::send::prepare(
            &gh,
            &cache,
            staged,
            &std::collections::HashMap::new(),
            clock,
        )
        .await
        .unwrap();
        // Nothing went out while preparing.
        assert!(mutations.lock().unwrap().is_empty());
        let b = &prepared.batch;
        assert_eq!(b.issues.len(), 3);
        assert_eq!(
            b.issues[0].lines,
            [
                "comment on astral-sh/uv#23275",
                "close astral-sh/uv#23275 as not planned"
            ]
        );
        assert!(b.issues[0].changed.is_none());
        let changed = b.issues[1].changed.as_deref().unwrap();
        assert!(changed.contains("updated on GitHub"), "{changed}");
        assert_eq!(b.issues[2].lines, ["lock astral-sh/uv#6349 as spam"]);
        // `y` without keeping the changed issue.
        let held = vec![issue_id(2658)];
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let progress = move |s: &gic_core::triage::Sent| log.lock().unwrap().push(s.issues.len());
        let sent =
            gic_core::triage::send::send(&gh, &cache, &prepared.plans, &held, clock, &progress)
                .await;
        // The comment went; the close's answer was lost: never sent
        // again, and the lock after it never went.
        assert_eq!(*mutations.lock().unwrap(), ["addComment", "closeIssue"]);
        let outcomes = |i: usize| -> Vec<&'static str> {
            sent.issues[i].steps.iter().map(|(_, o)| o.word()).collect()
        };
        assert_eq!(outcomes(0), ["sent", "unknown"]);
        assert_eq!(outcomes(1), ["not_sent"], "held");
        assert_eq!(outcomes(2), ["not_sent"], "stopped");
        assert!(matches!(&sent.issues[2].steps[0].1, Outcome::NotSent(m) if m.contains("stopped")));
        assert!(sent.stopped.is_some() && sent.done);
        assert!(
            sent.issues[0].refresh_failed.is_some(),
            "the read after the send failed"
        );
        assert_eq!(
            sent.issues[0].updated, "2026-11-17T11:44:37Z",
            "as the prepare step saw it, so the next one says it changed"
        );
        assert!(
            sent.issues[0].inverse.is_empty(),
            "no inverse after a lost answer"
        );
        assert_eq!(*seen.lock().unwrap(), [1, 2, 3]);
        // The decision that went out left the stage; the held one and the
        // one not sent stay, to decide again.
        let left: Vec<u64> = cache
            .triage_staged()
            .await
            .unwrap()
            .iter()
            .map(|s| s.issue.number)
            .collect();
        assert_eq!(left, [2658, 6349]);
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The Triage tab's read of one repo (NEX-424, review of #610): every
/// open issue, newest update first, then, when that walk is cut, the
/// walk of the intake label. Pages are cut from a live read of
/// astral-sh/uv (`triage_issues_uv.json`).
mod triage_walk {
    use super::*;
    use gic_core::triage::{RepoAsk, RepoRead};

    /// The fixture's issues, newest update first.
    fn nodes() -> Vec<Value> {
        let page: Value =
            serde_json::from_str(include_str!("fixtures/triage_issues_uv.json")).unwrap();
        page["data"]["node"]["issues"]["nodes"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// One more issue with the intake label, older than the cut: only
    /// the intake walk reads it.
    fn old() -> Value {
        let mut n = nodes()[3].clone();
        n["id"] = json!("I_kwDOKbIFZc4AAAAA");
        n["number"] = json!(1);
        n["updatedAt"] = json!("2024-01-02T03:04:05Z");
        n
    }

    /// A page of a walk whose matches the host counts as `total`.
    fn page_of(total: usize, nodes: Vec<Value>, next: Option<&str>) -> Value {
        json!({ "node": { "__typename": "Repository", "issues": {
            "totalCount": total,
            "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
            "nodes": nodes
        } } })
    }

    /// The only page of a walk, or one whose count does not matter.
    fn page(nodes: Vec<Value>, next: Option<&str>) -> Value {
        page_of(nodes.len(), nodes, next)
    }

    /// A fake whose walk of every open issue gives `all` and whose walk
    /// of the intake label gives `intake`: each a list of (cursor asked,
    /// page). Every request is counted.
    async fn fake(
        server: &MockServer,
        all: Vec<(Value, Value)>,
        intake: Vec<(Value, Value)>,
    ) -> Mock<'_> {
        server
            .mock_async(move |when, then| {
                when.method("POST");
                then.respond_with(move |req| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    let vars = &body["variables"];
                    assert!(vars.get("since").is_none(), "the read has no window");
                    let walk = if vars["labels"].is_null() {
                        &all
                    } else {
                        &intake
                    };
                    match walk.iter().find(|(after, _)| *after == vars["after"]) {
                        Some((_, data)) => HttpMockResponse::builder()
                            .status(200)
                            .body(json!({ "data": data }).to_string())
                            .build(),
                        None => HttpMockResponse::builder().status(418).build(),
                    }
                });
            })
            .await
    }

    /// A limit of 4: the fixture's page fills it.
    fn ask() -> RepoAsk {
        RepoAsk {
            node_id: "R_kgDOKbIFZQ".into(),
            full_name: "astral-sh/uv".into(),
            intake: Some("needs-triage".into()),
            limit: 4,
        }
    }

    fn numbers(read: &RepoRead) -> Vec<u64> {
        read.issues.iter().map(|i| i.issue.number).collect()
    }

    /// A walk that reads every open issue is complete: no intake walk.
    #[tokio::test]
    async fn every_open_issue_read_is_complete() {
        let (server, gh) = setup().await;
        let n = nodes();
        let mock = fake(
            &server,
            vec![(Value::Null, page(n[..3].to_vec(), None))],
            Vec::new(),
        )
        .await;
        let read = gh.triage_issues(&ask()).await.unwrap();
        assert!(read.complete);
        assert_eq!(numbers(&read), [6349, 15996, 23275]);
        assert_eq!(mock.calls_async().await, 1, "no walk of the intake label");
    }

    /// The intake walk's page holds only issues the first walk read: it
    /// ends, and the read keeps each issue once.
    #[tokio::test]
    async fn an_intake_page_the_first_walk_read_is_whole() {
        let (server, gh) = setup().await;
        let n = nodes();
        fake(
            &server,
            vec![(Value::Null, page(n.clone(), Some("r2")))],
            vec![(Value::Null, page(vec![n[0].clone(), n[2].clone()], None))],
        )
        .await;
        let read = gh.triage_issues(&ask()).await.unwrap();
        assert!(!read.complete, "cut at the limit");
        assert_eq!(numbers(&read), [6349, 15996, 23275, 2658]);
    }

    /// No issue has the intake label: that walk is whole.
    #[tokio::test]
    async fn an_empty_intake_page_is_whole() {
        let (server, gh) = setup().await;
        let n = nodes();
        fake(
            &server,
            vec![(Value::Null, page(n.clone(), Some("r2")))],
            vec![(Value::Null, page(Vec::new(), None))],
        )
        .await;
        let read = gh.triage_issues(&ask()).await.unwrap();
        assert_eq!(read.issues.len(), 4);
    }

    /// The intake walk's first page holds only issues the first walk
    /// read; its second page holds an older labelled issue: the walk goes
    /// on and keeps it.
    #[tokio::test]
    async fn the_intake_walk_reads_past_a_page_of_recent_issues() {
        let (server, gh) = setup().await;
        let n = nodes();
        fake(
            &server,
            vec![(Value::Null, page(n.clone(), Some("r2")))],
            vec![
                (
                    Value::Null,
                    page_of(3, vec![n[1].clone(), n[3].clone()], Some("i2")),
                ),
                (json!("i2"), page_of(3, vec![old()], None)),
            ],
        )
        .await;
        let read = gh.triage_issues(&ask()).await.unwrap();
        assert_eq!(numbers(&read), [6349, 15996, 23275, 2658, 1]);
    }

    /// A walk that gave fewer issues than the host counts missed one (an
    /// update moved it past the cursor, or a `null` row): it is not whole,
    /// and covers nothing (#645).
    #[tokio::test]
    async fn a_walk_that_missed_an_issue_is_not_complete() {
        let n = nodes();
        let mut null = n[..2].to_vec();
        null.push(Value::Null);
        for first in [
            page_of(3, n[..2].to_vec(), None),
            page_of(3, null.clone(), None),
        ] {
            let (server, gh) = setup().await;
            fake(
                &server,
                vec![(Value::Null, first)],
                vec![(Value::Null, page(Vec::new(), None))],
            )
            .await;
            let read = gh.triage_issues(&ask()).await.unwrap();
            assert!(!read.complete);
            assert_eq!(read.total, 3);
            assert_eq!(numbers(&read), [6349, 15996]);
        }
    }

    /// The host's count changed between two pages (an issue closed or
    /// opened meanwhile): an issue can be in neither page. The walk is
    /// not whole, and a cut one covers nothing (#645).
    #[tokio::test]
    async fn a_count_that_changes_between_pages_is_no_stable_read() {
        let n = nodes();
        for (second, next) in [(n[2..3].to_vec(), None), (n[2..].to_vec(), Some("r3"))] {
            let (server, gh) = setup().await;
            fake(
                &server,
                vec![
                    (Value::Null, page_of(4, n[..2].to_vec(), Some("r2"))),
                    (json!("r2"), page_of(3, second, next)),
                ],
                vec![(Value::Null, page(Vec::new(), None))],
            )
            .await;
            let read = gh.triage_issues(&ask()).await.unwrap();
            assert!(!read.complete);
        }
    }

    /// A walk whose next page repeats its own page is no stable read: it
    /// stops, covers nothing, and never loops.
    #[tokio::test]
    async fn a_walk_that_repeats_its_own_page_covers_nothing() {
        let (server, gh) = setup().await;
        let n = nodes();
        fake(
            &server,
            vec![
                (Value::Null, page(n[..2].to_vec(), Some("r2"))),
                (json!("r2"), page(n[..2].to_vec(), Some("r3"))),
            ],
            vec![(Value::Null, page(Vec::new(), None))],
        )
        .await;
        let read = tokio::time::timeout(Duration::from_secs(10), gh.triage_issues(&ask()))
            .await
            .expect("the walk stops")
            .unwrap();
        assert!(!read.complete);
        assert_eq!(read.issues.len(), 2);
    }

    /// An empty page that says more follow, again and again (a host that
    /// does not move on): the walk stops, covers nothing, and never loops
    /// (review of #610).
    #[tokio::test]
    async fn a_walk_of_empty_pages_that_never_end_stops() {
        let (server, gh) = setup().await;
        let n = nodes();
        fake(
            &server,
            vec![
                (Value::Null, page(n[..2].to_vec(), Some("r2"))),
                (json!("r2"), page(Vec::new(), Some("r2"))),
            ],
            vec![(Value::Null, page(Vec::new(), None))],
        )
        .await;
        let read = tokio::time::timeout(Duration::from_secs(10), gh.triage_issues(&ask()))
            .await
            .expect("the walk stops")
            .unwrap();
        assert!(!read.complete);
        assert_eq!(read.issues.len(), 2);
    }
}

/// The Triage tab's sync of a repo with more open issues than one read
/// takes (#645): the real client, the sync and the cache against a fake
/// GitHub. The issues are copies of a live read of astral-sh/uv
/// (`triage_issues_uv.json`).
mod triage_states {
    use super::*;
    use gic_core::cache::{Cache, Owner, QueueAsk};
    use gic_core::triage::{Known, Queue, TriageConfig, TriageRepo};
    use gic_proto::{AccountId, Host};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};

    const UV: u64 = 699_532_645;

    static CLOCK: AtomicI64 = AtomicI64::new(1_795_500_000_000);

    /// Each call is 1 s later: a read starts after the one before.
    fn clock() -> i64 {
        CLOCK.fetch_add(1_000, Ordering::SeqCst)
    }

    /// Open issue `number`, never answered, updated `number` minutes into
    /// 2026-11-01 (so a higher number is a newer update).
    fn node(number: u64) -> Value {
        let page: Value =
            serde_json::from_str(include_str!("fixtures/triage_issues_uv.json")).unwrap();
        let mut n = page["data"]["node"]["issues"]["nodes"][2].clone();
        n["id"] = json!(format!("I_{number}"));
        n["number"] = json!(number);
        n["updatedAt"] = json!(updated(number));
        n
    }

    fn updated(number: u64) -> String {
        format!("2026-11-01T{:02}:{:02}:00Z", number / 60, number % 60)
    }

    fn state(state: &str, updated: &str) -> Value {
        json!({ "__typename": "Issue", "state": state, "updatedAt": updated,
                "repository": { "databaseId": UV } })
    }

    /// What the fake answers: the open issues of the walk, newest first;
    /// each state asked by node ID (none: open, as stored); and, in place
    /// of one kind of answer, a failure.
    #[derive(Default)]
    struct Fake {
        open: Vec<u64>,
        states: BTreeMap<String, Value>,
        fail_states: Option<HttpMockResponse>,
        /// Fails the walk's page that starts after this many issues.
        fail_page: Option<(usize, HttpMockResponse)>,
        /// Fails only the first state read.
        fail_first: Option<HttpMockResponse>,
        /// After the walk's first page, this issue is updated: it moves
        /// past the cursor, and is in no later page.
        updates: Option<u64>,
        /// Issues up to this number were answered by a member: they wait
        /// on nobody.
        answered: u64,
        /// The state reads: how many IDs each asked.
        asked: Vec<usize>,
        requests: usize,
    }

    async fn serve(server: &MockServer, fake: Arc<Mutex<Fake>>) {
        server
            .mock_async(move |when, then| {
                when.method("POST");
                then.respond_with(move |req| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    let query = body["query"].as_str().unwrap_or_default();
                    let vars = &body["variables"];
                    let mut f = fake.lock().unwrap();
                    f.requests += 1;
                    let ok = |v: Value| {
                        HttpMockResponse::builder()
                            .status(200)
                            .body(v.to_string())
                            .build()
                    };
                    if query.contains("...TriageRepo") {
                        let text = include_str!("fixtures/triage_repos.json");
                        let mut d: Value = serde_json::from_str(text).unwrap();
                        d["data"]["nodes"][0]["viewerPermission"] = json!("WRITE");
                        let uv = d["data"]["nodes"][0].clone();
                        return ok(json!({ "data": { "nodes": [uv] } }));
                    }
                    if query.contains("...IssueTriage") {
                        let from: usize = vars["after"].as_str().map_or(0, |a| a.parse().unwrap());
                        if let Some((at, answer)) = &f.fail_page
                            && *at == from
                        {
                            return answer.clone();
                        }
                        let total = f.open.len();
                        let moved = f.updates.filter(|_| from > 0);
                        let list: Vec<u64> =
                            f.open.iter().copied().filter(|n| Some(*n) != moved).collect();
                        let to = (from + 25).min(list.len());
                        let nodes: Vec<Value> = list[from..to]
                            .iter()
                            .map(|n| {
                                let mut x = node(*n);
                                if *n <= f.answered {
                                    x["said"] = json!({ "totalCount": 1, "nodes": [{
                                        "id": format!("C_{n}"),
                                        "author": { "login": "maya", "__typename": "User" },
                                        "authorAssociation": "MEMBER",
                                        "createdAt": updated(*n), "isMinimized": false }] });
                                }
                                x
                            })
                            .collect();
                        return ok(json!({ "data": { "node": { "__typename": "Repository", "issues": {
                            "totalCount": total,
                            "pageInfo": { "hasNextPage": to < list.len(), "endCursor": to.to_string() },
                            "nodes": nodes
                        } } } }));
                    }
                    let ids: Vec<String> = serde_json::from_value(vars["ids"].clone()).unwrap();
                    f.asked.push(ids.len());
                    if let Some(answer) = f.fail_first.take() {
                        return answer;
                    }
                    if let Some(answer) = &f.fail_states {
                        return answer.clone();
                    }
                    let mut errors = Vec::new();
                    let nodes: Vec<Value> = ids
                        .iter()
                        .enumerate()
                        .map(|(i, id)| {
                            let found = f.states.get(id).cloned().unwrap_or_else(|| {
                                state("OPEN", &updated(id[2..].parse().unwrap()))
                            });
                            if found["gone"] == true {
                                errors.push(json!({ "type": "NOT_FOUND", "path": ["nodes", i],
                                    "message": format!("Could not resolve to a node with the global id of '{id}'.") }));
                                return Value::Null;
                            }
                            if found["sso"] == true {
                                errors.push(json!({ "type": "FORBIDDEN", "path": ["nodes", i],
                                    "extensions": { "saml_failure": true },
                                    "message": "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization." }));
                                return Value::Null;
                            }
                            found
                        })
                        .collect();
                    let mut answer = json!({ "data": { "nodes": nodes } });
                    if !errors.is_empty() {
                        answer["errors"] = json!(errors);
                    }
                    ok(answer)
                });
            })
            .await;
    }

    struct Bench {
        _server: MockServer,
        gh: GitHub,
        cache: Cache,
        dir: std::path::PathBuf,
        fake: Arc<Mutex<Fake>>,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn config() -> TriageConfig {
        TriageConfig {
            repos: vec!["astral-sh/uv".into()],
            ..TriageConfig::default()
        }
    }

    impl Bench {
        /// The repo read whole once: issues 1 to 60, all open.
        async fn new(name: &str) -> Self {
            let (server, gh) = setup().await;
            let fake = Arc::new(Mutex::new(Fake {
                open: (1..=60).rev().collect(),
                ..Fake::default()
            }));
            serve(&server, fake.clone()).await;
            let dir = std::env::temp_dir()
                .join(format!("gic-triage-states-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let cache = Cache::open(
                &dir,
                &Owner {
                    account: AccountId {
                        host: Host::github_com(),
                        user_db_id: 1,
                    },
                    login: "torben".into(),
                    scopes: "repo".into(),
                },
            )
            .unwrap();
            let repo = TriageRepo {
                repo: gic_core::cache::RepoRecord {
                    db_id: UV,
                    node_id: "R_kgDOKbIFZQ".into(),
                    full_name: "astral-sh/uv".into(),
                    is_private: false,
                },
                permission: Some("WRITE".into()),
                has_issues: true,
                archived: false,
                creation_policy: None,
                labels: Vec::new(),
                labels_total: 0,
                issue_types: None,
            };
            cache.record_triage_repos(vec![repo], 1).await.unwrap();
            let bench = Self {
                _server: server,
                gh,
                cache,
                dir,
                fake,
            };
            bench.sync().await.unwrap();
            assert_eq!(bench.requests(), 1 + 3, "a whole read asks no state");
            assert_eq!(bench.queue().await.waiting(), 60);
            // 100 newer issues open: the next read is cut before 1 to 60.
            bench.fake.lock().unwrap().open = (1..=160).rev().collect();
            bench
        }

        async fn sync(&self) -> Result<(), gic_core::Error> {
            self.sync_at(clock).await
        }

        async fn sync_at(&self, clock: gic_core::session::Clock) -> Result<(), gic_core::Error> {
            gic_core::triage::sync(
                &self.gh,
                &self.cache,
                &config(),
                clock,
                0,
                gic_core::issues::Asked::user(),
                None,
            )
            .await
            .map(|_| ())
            .map_err(|f| f.error)
        }

        fn requests(&self) -> usize {
            std::mem::take(&mut self.fake.lock().unwrap().requests)
        }

        async fn queue(&self) -> Queue {
            self.cache
                .triage_queue(QueueAsk {
                    repos: vec![UV],
                    unknown: 0,
                    config: config(),
                    viewer: Some("torben".into()),
                    now_ms: clock(),
                })
                .await
                .unwrap()
        }
    }

    fn known(q: &Queue, number: u64) -> Option<Known> {
        q.rows()
            .find(|r| r.issue.record.number == number)
            .map(|r| r.known)
    }

    /// After a cut read, the rows it did not return are read by node ID,
    /// in one request of 1 point for up to 100: a closed and a gone issue
    /// leave; one updated since its facts, and one GitHub gives no answer
    /// for, say so; the rest are open.
    #[tokio::test]
    async fn a_cut_read_reads_the_state_of_the_rows_it_did_not_return() {
        let b = Bench::new("states").await;
        {
            let mut f = b.fake.lock().unwrap();
            for (id, s) in [
                ("I_1", state("CLOSED", "2026-11-20T00:00:00Z")),
                ("I_2", json!({ "gone": true })),
                ("I_3", state("OPEN", "2026-11-20T00:00:00Z")),
                ("I_4", json!({ "sso": true })),
            ] {
                f.states.insert(id.into(), s);
            }
        }
        b.sync().await.unwrap();
        assert_eq!(b.requests(), 1 + 4 + 1, "one more request than before");
        assert_eq!(b.fake.lock().unwrap().asked, [60]);
        let q = b.queue().await;
        assert_eq!(
            [1, 2, 3, 4, 5, 160].map(|n| known(&q, n)),
            [
                None,
                None,
                Some(Known::Changed),
                Some(Known::NotRead),
                Some(Known::Current),
                Some(Known::Current),
            ]
        );
        assert_eq!((q.waiting(), q.not_read()), (157, 1));
        // A row whose wait is not known comes last, with no wait.
        let last: Vec<u64> = q
            .rows()
            .filter(|r| r.wait_from_ms().is_none())
            .map(|r| r.issue.record.number)
            .collect();
        assert_eq!(last, [3, 4]);
        assert_eq!(q.rows().last().unwrap().issue.record.number, 4);
        // The next cut read reads them again, the longest not read first.
        b.sync().await.unwrap();
        assert_eq!(b.fake.lock().unwrap().asked, [60, 58]);
        let q = b.queue().await;
        assert_eq!(known(&q, 3), Some(Known::Changed));
        assert_eq!(known(&q, 4), Some(Known::NotRead));
    }

    /// A state read that fails removes nothing: every row stays, and the
    /// rows the cut read did not return say they were not read again.
    #[tokio::test]
    async fn a_failed_state_read_removes_nothing() {
        let answer = |status: u16, body: &str| {
            HttpMockResponse::builder()
                .status(status)
                .body(body.to_owned())
                .build()
        };
        let limited = r#"{"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded"}]}"#;
        for (name, fail, stops) in [
            ("403", answer(403, r#"{"message":"Forbidden"}"#), None),
            (
                "429",
                answer(
                    429,
                    r#"{"message":"You have exceeded a secondary rate limit"}"#,
                ),
                Some(ErrorCode::RateLimited),
            ),
            (
                "limited",
                answer(200, limited),
                Some(ErrorCode::RateLimited),
            ),
            ("timeout", answer(504, "{}"), None),
            ("malformed", answer(200, "{\"data\":"), None),
            ("short", answer(200, r#"{"data":{"nodes":[null]}}"#), None),
            (
                "no-data",
                answer(
                    200,
                    r#"{"data":null,"errors":[{"type":"NOT_FOUND","path":["nodes",0],"message":"gone"}]}"#,
                ),
                None,
            ),
        ] {
            let b = Bench::new(name).await;
            b.fake.lock().unwrap().fail_states = Some(fail);
            let got = b.sync().await;
            assert_eq!(got.err().map(|e| e.code()), stops, "{name}");
            let q = b.queue().await;
            // The repo says why, as any failed read.
            let sync = q.repos[0].sync.as_ref().unwrap();
            assert!(sync.last_error.is_some(), "{name}");
            assert!(sync.last_synced_at_ms.is_some(), "{name}");
            assert_eq!(q.rows().count(), 160, "{name}: every row stays");
            assert_eq!((q.waiting(), q.not_read()), (100, 60), "{name}");
            assert!(
                (1..=60).all(|n| known(&q, n) == Some(Known::NotRead)),
                "{name}: never as plainly open"
            );
        }
    }

    /// Rows that wait on nobody and that no read reached for 30 days of
    /// syncs leave a repo that is never whole; only when the sync read the
    /// state of every row the queue shows (review of #679): not after a
    /// failed state read, one past the bound, or one without an answer for
    /// each. A row that waits is never among them.
    #[tokio::test]
    async fn old_rows_leave_only_after_a_whole_state_read() {
        static NOW: AtomicI64 = AtomicI64::new(1_795_700_000_000);
        fn own() -> i64 {
            NOW.fetch_add(1_000, Ordering::SeqCst)
        }
        for (name, tops, left) in [
            ("whole", &[60u64][..], 0usize),
            ("failed", &[60], 10),
            ("denied", &[60], 10),
            // 11 to 300 wait: more than one sync reads.
            ("bound", &[100, 200, 300], 10),
        ] {
            let b = Bench::new(&format!("old-{name}")).await;
            let members = || async {
                let key = gic_core::cache::triage_key(UV);
                let tab = b.cache.issue_tab(key, 1000).await.unwrap().issues;
                let old = tab.iter().filter(|i| i.record.number <= 10).count();
                (tab.len(), old)
            };
            b.fake.lock().unwrap().answered = 10;
            for top in tops {
                b.fake.lock().unwrap().open = (1..=*top).rev().collect();
                b.sync_at(own).await.unwrap();
            }
            NOW.fetch_add(31 * 86_400_000, Ordering::SeqCst);
            {
                let mut f = b.fake.lock().unwrap();
                f.open = (1..=500).rev().collect();
                match name {
                    "failed" => {
                        f.fail_states = Some(
                            HttpMockResponse::builder()
                                .status(504)
                                .body("{}".to_owned())
                                .build(),
                        );
                    }
                    "denied" => {
                        f.states.insert("I_30".into(), json!({ "sso": true }));
                    }
                    _ => {}
                }
            }
            let before = members().await;
            assert_eq!(before.1, 10, "{name}");
            let _ = b.sync_at(own).await;
            let after = members().await;
            assert_eq!(after.1, left, "{name}");
            assert_eq!(after.0, before.0 + 100 - (10 - left), "{name}: only those");
        }
    }

    /// An open issue updated during a cut walk moves past the cursor: the
    /// count stays, and no page has it. Its row stays, and the state read
    /// says that its facts are old (review of #655).
    #[tokio::test]
    async fn a_row_updated_during_a_cut_walk_stays() {
        let b = Bench::new("moved").await;
        b.sync().await.unwrap();
        assert_eq!(known(&b.queue().await, 130), Some(Known::Current));
        {
            let mut f = b.fake.lock().unwrap();
            f.updates = Some(130);
            f.states
                .insert("I_130".into(), state("OPEN", "2026-11-20T00:00:00Z"));
        }
        b.sync().await.unwrap();
        let q = b.queue().await;
        assert_eq!(known(&q, 130), Some(Known::Changed));
        // With no state read, it is not known: never gone.
        b.fake.lock().unwrap().fail_states = Some(
            HttpMockResponse::builder()
                .status(504)
                .body("{}".to_owned())
                .build(),
        );
        b.sync().await.unwrap();
        assert_eq!(known(&b.queue().await, 130), Some(Known::NotRead));
    }

    /// One part gic cannot read makes one issue not known; a failed batch
    /// stops no other batch (review of #655).
    #[tokio::test]
    async fn one_bad_state_stops_no_other() {
        let b = Bench::new("bad-node").await;
        {
            let mut f = b.fake.lock().unwrap();
            for (id, key) in [
                ("I_1", "repository"),
                ("I_2", "updatedAt"),
                ("I_3", "state"),
            ] {
                let mut n = state("CLOSED", "2026-11-20T00:00:00Z");
                n[key] = Value::Null;
                f.states.insert(id.into(), n);
            }
            f.states
                .insert("I_60".into(), state("CLOSED", "2026-11-20T00:00:00Z"));
        }
        b.sync().await.unwrap();
        let q = b.queue().await;
        assert_eq!(
            [1, 2, 3, 4, 60].map(|n| known(&q, n)),
            [
                Some(Known::NotRead),
                Some(Known::NotRead),
                Some(Known::NotRead),
                Some(Known::Current),
                None
            ]
        );
        assert!(q.repos[0].sync.as_ref().unwrap().last_error.is_none());
        // Two batches, the first fails.
        let b = Bench::new("bad-batch").await;
        for top in [160u64, 260] {
            b.fake.lock().unwrap().open = (1..=top).rev().collect();
            if top == 260 {
                b.fake.lock().unwrap().fail_first = Some(
                    HttpMockResponse::builder()
                        .status(200)
                        .body("{".to_owned())
                        .build(),
                );
            }
            b.sync().await.unwrap();
        }
        assert_eq!(b.fake.lock().unwrap().asked, [60, 100, 60]);
        let q = b.queue().await;
        assert_eq!(q.not_read(), 100, "the second batch was stored");
        assert!(q.repos[0].sync.as_ref().unwrap().last_error.is_some());
    }

    /// The session shows a cut read once, after its state read: never the
    /// rows before it, which would show as not read for a moment; also
    /// when the state read fails (review of #655).
    #[tokio::test]
    async fn a_cut_read_shows_once_after_its_state_read() {
        for (name, fails) in [
            ("shown", None),
            ("shown-fail", Some(504)),
            ("shown-429", Some(429)),
        ] {
            let b = Bench::new(name).await;
            b.fake.lock().unwrap().fail_states = fails.map(|status| {
                HttpMockResponse::builder()
                    .status(status)
                    .body("{}".to_owned())
                    .build()
            });
            let (pages, mut shown) = tokio::sync::mpsc::unbounded_channel();
            let showing = gic_core::issues::Showing {
                store: Arc::default(),
                pages,
                screen: Arc::default(),
                tab: 3,
                walk: gic_core::provider::Walk::default(),
                first_pages: Arc::default(),
                claimed: Arc::default(),
            };
            let config = config();
            let sync = gic_core::triage::sync(
                &b.gh,
                &b.cache,
                &config,
                clock,
                0,
                gic_core::issues::Asked::user(),
                Some(&showing),
            );
            // What the first event finds: the state read was asked.
            let fake = b.fake.clone();
            let seen = async {
                shown.recv().await.unwrap();
                fake.lock().unwrap().asked.len()
            };
            let (_, asked) = tokio::join!(sync, seen);
            assert!(asked >= 1, "{name}: asked before it shows");
            assert!(shown.try_recv().is_err(), "{name}: once");
        }
    }

    /// A walk that fails at a later page stores nothing of it, and asks no
    /// state: the rows are from the last good read.
    #[tokio::test]
    async fn a_walk_that_fails_changes_nothing() {
        for (name, status, body) in [
            ("page-403", 403, r#"{"message":"Forbidden"}"#),
            ("page-504", 504, "{}"),
            ("page-json", 200, "{"),
        ] {
            let b = Bench::new(name).await;
            let before = b.queue().await;
            let answer = HttpMockResponse::builder()
                .status(status)
                .body(body.to_owned())
                .build();
            b.fake.lock().unwrap().fail_page = Some((50, answer));
            let _ = b.sync().await;
            let after = b.queue().await;
            assert!(b.fake.lock().unwrap().asked.is_empty(), "{name}");
            assert_eq!((after.waiting(), after.not_read()), (60, 0), "{name}");
            let rows = |q: &Queue| q.rows().cloned().map(|r| r.issue).collect::<Vec<_>>();
            assert_eq!(rows(&after), rows(&before), "{name}");
            let failed = after.repos[0].sync.as_ref().unwrap();
            assert!(failed.last_error.is_some(), "{name}: it says why");
        }
    }

    /// One sync reads at most `UNSEEN_MAX` states of a repo, in two
    /// requests; the rows past it say so, and come first the next time.
    #[tokio::test]
    async fn the_state_read_is_bounded_and_goes_on_next_time() {
        let b = Bench::new("bound").await;
        // Walk the window up three times: 1 to 260 fall out of it.
        for top in [160u64, 260, 360] {
            b.fake.lock().unwrap().open = (1..=top).rev().collect();
            b.sync().await.unwrap();
        }
        assert_eq!(b.fake.lock().unwrap().asked, [60, 100, 60, 100, 100]);
        let q = b.queue().await;
        assert_eq!((q.rows().count(), q.not_read()), (360, 60));
        let unread = |q: &Queue| -> Vec<u64> {
            let mut n: Vec<u64> = q
                .rows()
                .filter(|r| r.known == Known::NotRead)
                .map(|r| r.issue.record.number)
                .collect();
            n.sort_unstable();
            n
        };
        let first = unread(&q);
        b.sync().await.unwrap();
        let second = unread(&b.queue().await);
        assert!(first.iter().all(|n| !second.contains(n)), "read next");
    }
}

/// What the Triage tab's sync forgets (#645): the real client, the sync
/// and the cache against a fake GitHub. The repos and issues are copies
/// of live reads of astral-sh/uv (`triage_repos.json`,
/// `triage_issues_uv.json`).
mod triage_lost {
    use super::*;
    use gic_core::cache::{Cache, Owner};
    use gic_core::triage::{TriageConfig, TriageRepo};
    use gic_proto::{AccountId, Host};
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};

    /// Two repos: database ID, node ID, name.
    const UV: (u64, &str, &str) = (699_532_645, "R_kgDOKbIFZQ", "astral-sh/uv");
    const CLI: (u64, &str, &str) = (212_613_049, "R_cli", "cli/cli");

    static CLOCK: AtomicI64 = AtomicI64::new(1_795_500_000_000);

    fn clock() -> i64 {
        CLOCK.fetch_add(1_000, Ordering::SeqCst)
    }

    fn fixture(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    /// A repo's facts as the fixture has them, with `permission`.
    fn facts(repo: (u64, &str, &str), permission: Value) -> Value {
        let d = fixture(include_str!("fixtures/triage_repos.json"));
        let mut n = d["data"]["nodes"][0].clone();
        n["databaseId"] = json!(repo.0);
        n["id"] = json!(repo.1);
        n["nameWithOwner"] = json!(repo.2);
        n["viewerPermission"] = permission;
        n
    }

    /// How the fake answers for cli/cli's facts; uv's are always WRITE.
    #[derive(Clone)]
    enum Cli {
        Is(Value),
        Gone,
        Sso,
        Fails(u16, &'static str),
    }

    async fn serve(server: &MockServer, cli: Arc<Mutex<Cli>>, cli_issues: Arc<Mutex<bool>>) {
        server
            .mock_async(move |when, then| {
                when.method("POST");
                then.respond_with(move |req| {
                    let body: Value = serde_json::from_slice(req.body_ref()).unwrap();
                    let query = body["query"].as_str().unwrap_or_default();
                    let vars = &body["variables"];
                    let send = |status: u16, text: String| {
                        HttpMockResponse::builder().status(status).body(text).build()
                    };
                    if query.contains("...TriageRepo") {
                        let mut errors = Vec::new();
                        let mut nodes = Vec::new();
                        for (i, id) in vars["ids"].as_array().unwrap().iter().enumerate() {
                            if id == UV.1 {
                                nodes.push(facts(UV, json!("WRITE")));
                                continue;
                            }
                            nodes.push(match &*cli.lock().unwrap() {
                                Cli::Is(facts) => facts.clone(),
                                Cli::Fails(status, text) => {
                                    return send(*status, (*text).to_owned());
                                }
                                Cli::Gone => {
                                    errors.push(json!({ "type": "NOT_FOUND", "path": ["nodes", i],
                                        "message": "Could not resolve to a node with the global id of 'R_cli'." }));
                                    Value::Null
                                }
                                Cli::Sso => {
                                    errors.push(json!({ "type": "FORBIDDEN", "path": ["nodes", i],
                                        "extensions": { "saml_failure": true },
                                        "message": "Resource protected by organization SAML enforcement. You must grant your OAuth token access to this organization." }));
                                    Value::Null
                                }
                            });
                        }
                        let mut answer = json!({ "data": { "nodes": nodes } });
                        if !errors.is_empty() {
                            answer["errors"] = json!(errors);
                        }
                        return send(200, answer.to_string());
                    }
                    if query.contains("...IssueTriage") {
                        let repo = if vars["id"] == UV.1 { UV } else { CLI };
                        if repo == CLI && !*cli_issues.lock().unwrap() {
                            return send(403, r#"{"message":"Forbidden"}"#.into());
                        }
                        let d = fixture(include_str!("fixtures/triage_issues_uv.json"));
                        let mut n = d["data"]["node"]["issues"]["nodes"][2].clone();
                        n["id"] = json!(format!("I_{}", repo.0));
                        n["repository"] = json!({ "databaseId": repo.0, "id": repo.1,
                            "nameWithOwner": repo.2, "isPrivate": false });
                        return send(200, json!({ "data": { "node": { "__typename": "Repository",
                            "issues": { "totalCount": 1,
                                "pageInfo": { "hasNextPage": false, "endCursor": null },
                                "nodes": [n] } } } }).to_string());
                    }
                    send(200, r#"{"data":{"repository":null},"errors":[{"type":"NOT_FOUND","path":["repository"],"message":"Could not resolve to a Repository"}]}"#.into())
                });
            })
            .await;
    }

    struct Bench {
        _server: MockServer,
        gh: GitHub,
        cache: Cache,
        dir: std::path::PathBuf,
        cli: Arc<Mutex<Cli>>,
        cli_issues: Arc<Mutex<bool>>,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Bench {
        /// Both repos read whole, one issue each.
        async fn new(name: &str) -> Self {
            let (server, gh) = setup().await;
            let cli = Arc::new(Mutex::new(Cli::Is(facts(CLI, json!("TRIAGE")))));
            let cli_issues = Arc::new(Mutex::new(true));
            serve(&server, cli.clone(), cli_issues.clone()).await;
            let dir =
                std::env::temp_dir().join(format!("gic-triage-lost-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let owner = Owner {
                account: AccountId {
                    host: Host::github_com(),
                    user_db_id: 1,
                },
                login: "torben".into(),
                scopes: "repo".into(),
            };
            let cache = Cache::open(&dir, &owner).unwrap();
            let repos = [UV, CLI].map(|(db_id, node_id, full_name)| TriageRepo {
                repo: gic_core::cache::RepoRecord {
                    db_id,
                    node_id: node_id.into(),
                    full_name: full_name.into(),
                    is_private: false,
                },
                permission: Some("WRITE".into()),
                has_issues: true,
                archived: false,
                creation_policy: None,
                labels: Vec::new(),
                labels_total: 0,
                issue_types: None,
            });
            cache.record_triage_repos(repos.to_vec(), 1).await.unwrap();
            let b = Self {
                _server: server,
                gh,
                cache,
                dir,
                cli,
                cli_issues,
            };
            b.sync(&["astral-sh/uv", "cli/cli"]).await.unwrap();
            assert_eq!(b.stored().await, [1, 1]);
            b
        }

        async fn sync(&self, repos: &[&str]) -> Result<(), gic_core::Error> {
            self.sync_at(repos, clock).await
        }

        async fn sync_at(
            &self,
            repos: &[&str],
            clock: gic_core::session::Clock,
        ) -> Result<(), gic_core::Error> {
            let config = TriageConfig {
                repos: repos.iter().map(|r| (*r).to_owned()).collect(),
                ..TriageConfig::default()
            };
            gic_core::triage::sync(
                &self.gh,
                &self.cache,
                &config,
                clock,
                0,
                gic_core::issues::Asked::user(),
                None,
            )
            .await
            .map(|_| ())
            .map_err(|f| f.error)
        }

        /// The queue with both repos looked at: the repos whose rows it
        /// shows, the repos not known, and cli/cli's permission.
        async fn shown(&self) -> ([usize; 2], usize, Option<String>) {
            let q = self
                .cache
                .triage_queue(gic_core::cache::QueueAsk {
                    repos: vec![UV.0, CLI.0],
                    unknown: 0,
                    config: TriageConfig::default(),
                    viewer: Some("torben".into()),
                    now_ms: clock(),
                })
                .await
                .unwrap();
            let rows = |id| q.rows().filter(|r| r.issue.record.repo.db_id == id).count();
            let cli = q.repos.iter().find(|r| r.repo_db_id == CLI.0).unwrap();
            (
                [rows(UV.0), rows(CLI.0)],
                q.unknown_repos,
                cli.permission.clone(),
            )
        }

        /// The rows stored for uv and for cli/cli.
        async fn stored(&self) -> [usize; 2] {
            let mut out = [0; 2];
            for (i, r) in [UV, CLI].into_iter().enumerate() {
                let key = gic_core::cache::triage_key(r.0);
                out[i] = self.cache.issue_tab(key, 10).await.unwrap().issues.len();
            }
            out
        }
    }

    const BOTH: &[&str] = &["astral-sh/uv", "cli/cli"];

    /// A clock of its own: the time, moved by each call and by hand.
    macro_rules! own_clock {
        ($now:ident, $clock:ident) => {
            // After the shared clock, which set the bench up.
            static $now: AtomicI64 = AtomicI64::new(1_795_700_000_000);
            fn $clock() -> i64 {
                $now.fetch_add(1_000, Ordering::SeqCst)
            }
        };
    }

    const DAY: i64 = 86_400_000;

    /// #776: a sync can end whole while it knows no permission of a repo
    /// (an organization's single sign-on, a node GitHub does not give).
    /// The queue then counts it not known, never as less than triage.
    #[tokio::test]
    async fn a_whole_sync_can_leave_a_permission_not_known() {
        // A repo the cache holds and the triage never read: cli/cli's
        // answer is its answer.
        const NEW: (u64, &str, &str) = (5, "R_new", "org/new");
        for (name, cli) in [("sso", Cli::Sso), ("gone", Cli::Gone)] {
            let b = Bench::new(&format!("unknown-{name}")).await;
            b.cache
                .record_repo(
                    gic_core::cache::RepoRecord {
                        db_id: NEW.0,
                        node_id: NEW.1.into(),
                        full_name: NEW.2.into(),
                        is_private: false,
                    },
                    clock(),
                )
                .await
                .unwrap();
            *b.cli.lock().unwrap() = cli;
            b.sync(&[NEW.2]).await.unwrap();
            let q = b
                .cache
                .triage_queue(gic_core::cache::QueueAsk {
                    repos: vec![NEW.0],
                    unknown: 0,
                    config: TriageConfig::default(),
                    viewer: Some("torben".into()),
                    now_ms: clock(),
                })
                .await
                .unwrap();
            let synced = q.sync.as_ref().and_then(|s| s.last_synced_at_ms);
            assert!(synced.is_some(), "{name}: the tab synced");
            assert_eq!((q.triaged(), q.unknown_repos), (0, 1), "{name}");
            assert_eq!(q.repos[0].permission, None, "{name}");
        }
    }

    /// A repo of my world that the read says is READ only, archived or
    /// without issues is read, not unknown: its permission stays, and the
    /// queue hides its rows (review of #679).
    #[tokio::test]
    async fn a_repo_that_is_not_triaged_is_read_and_hidden() {
        let with = |key: &str, value: Value| {
            let mut f = facts(CLI, json!("READ"));
            f[key] = value;
            f
        };
        for (name, cli) in [
            ("read", facts(CLI, json!("READ"))),
            ("archived", with("isArchived", json!(true))),
            ("no-issues", with("hasIssuesEnabled", json!(false))),
        ] {
            let b = Bench::new(&format!("hidden-{name}")).await;
            *b.cli.lock().unwrap() = Cli::Is(cli);
            b.sync(BOTH).await.unwrap();
            assert_eq!(
                b.shown().await,
                ([1, 0], 0, Some("READ".into())),
                "{name}: hidden, and known"
            );
            assert_eq!(b.stored().await, [1, 1], "{name}: kept");
        }
    }

    /// One wrong moment loses no row (review of #679): each of these hides
    /// the repo, and the next sync shows it again with its rows. Lost for
    /// longer than the retention, it goes.
    #[tokio::test]
    async fn one_answer_that_says_lost_loses_nothing() {
        own_clock!(NOW, own);
        for (name, cli, unknown, permission) in [
            ("read", Cli::Is(facts(CLI, json!("READ"))), 0, Some("READ")),
            ("not-found", Cli::Gone, 1, None),
        ] {
            let b = Bench::new(&format!("once-{name}")).await;
            b.sync_at(BOTH, own).await.unwrap();
            *b.cli.lock().unwrap() = cli;
            b.sync_at(BOTH, own).await.unwrap();
            let hidden = ([1, 0], unknown, permission.map(str::to_owned));
            assert_eq!(b.shown().await, hidden, "{name}: hidden");
            assert_eq!(b.stored().await, [1, 1], "{name}: kept");
            // Still lost 29 days later: kept. Then triaged again.
            NOW.fetch_add(29 * DAY, Ordering::SeqCst);
            b.sync_at(BOTH, own).await.unwrap();
            assert_eq!(b.stored().await, [1, 1], "{name}: 29 days");
            let lost = std::mem::replace(
                &mut *b.cli.lock().unwrap(),
                Cli::Is(facts(CLI, json!("TRIAGE"))),
            );
            b.sync_at(BOTH, own).await.unwrap();
            assert_eq!(b.shown().await.0, [1, 1], "{name}: shown again");
            // Lost again: the 30 days count from now, not from before.
            *b.cli.lock().unwrap() = lost;
            NOW.fetch_add(2 * DAY, Ordering::SeqCst);
            b.sync_at(BOTH, own).await.unwrap();
            NOW.fetch_add(29 * DAY, Ordering::SeqCst);
            b.sync_at(BOTH, own).await.unwrap();
            assert_eq!(b.stored().await, [1, 1], "{name}: 31 days, lost for 29");
            NOW.fetch_add(2 * DAY, Ordering::SeqCst);
            b.sync_at(BOTH, own).await.unwrap();
            assert_eq!(b.stored().await, [1, 0], "{name}: lost for 31");
            // A lost repo stays read; a gone one is not known.
            assert_eq!(b.shown().await, hidden, "{name}");
        }
    }

    /// My world lapsed while the user was away, also for longer than the
    /// retention: the first sync after it hides the repo and loses no row;
    /// once it is in my world again, its rows show (review of #679).
    #[tokio::test]
    async fn a_world_that_lapsed_loses_nothing() {
        own_clock!(NOW, own);
        let b = Bench::new("world").await;
        b.sync_at(BOTH, own).await.unwrap();
        NOW.fetch_add(60 * DAY, Ordering::SeqCst);
        b.sync_at(&["astral-sh/uv"], own).await.unwrap();
        assert_eq!(b.stored().await, [1, 1], "back after 60 days");
        // The world: cli/cli has a PR in a section again.
        b.cache.mark_world(vec![CLI.0], own()).await.unwrap();
        b.sync_at(&["astral-sh/uv"], own).await.unwrap();
        assert_eq!(b.shown().await.0, [1, 1]);
        assert_eq!(b.stored().await, [1, 1]);
    }

    /// The clock jumps two months ahead and back: my world lapses for a
    /// moment, and no row is lost; a mark from the jump counts again
    /// (review of #679).
    #[tokio::test]
    async fn a_clock_jump_loses_nothing() {
        own_clock!(NOW, own);
        let b = Bench::new("jump").await;
        b.cache.mark_world(vec![CLI.0], own()).await.unwrap();
        b.sync_at(&["astral-sh/uv"], own).await.unwrap();
        assert_eq!(b.stored().await, [1, 1]);
        NOW.fetch_add(60 * DAY, Ordering::SeqCst);
        b.sync_at(&["astral-sh/uv"], own).await.unwrap();
        assert_eq!(b.stored().await, [1, 1], "jumped");
        NOW.fetch_add(-60 * DAY, Ordering::SeqCst);
        b.sync_at(&["astral-sh/uv"], own).await.unwrap();
        assert_eq!(b.shown().await.0, [1, 1], "back");
    }

    /// Two config directories on one cache: one of them does not name the
    /// repo. Its syncs lose no row while the other's read it (review of
    /// #679).
    #[tokio::test]
    async fn another_config_directory_loses_nothing() {
        own_clock!(NOW, own);
        let b = Bench::new("two-configs").await;
        for _ in 0..4 {
            b.sync_at(&["astral-sh/uv"], own).await.unwrap();
            assert_eq!(b.stored().await, [1, 1]);
            NOW.fetch_add(15 * DAY, Ordering::SeqCst);
            b.sync_at(BOTH, own).await.unwrap();
            assert_eq!(b.shown().await.0, [1, 1]);
            NOW.fetch_add(15 * DAY, Ordering::SeqCst);
        }
    }

    /// A read that fails, or that says nothing of the repo, forgets
    /// nothing.
    #[tokio::test]
    async fn a_failed_or_silent_read_forgets_nothing() {
        for (name, cli) in [
            ("sso", Cli::Sso),
            ("no-permission", Cli::Is(facts(CLI, Value::Null))),
            ("403", Cli::Fails(403, r#"{"message":"Forbidden"}"#)),
            (
                "429",
                Cli::Fails(
                    429,
                    r#"{"message":"You have exceeded a secondary rate limit"}"#,
                ),
            ),
            ("timeout", Cli::Fails(504, "{}")),
            ("malformed", Cli::Fails(200, "{\"data\":")),
            ("short", Cli::Fails(200, r#"{"data":{"nodes":[]}}"#)),
        ] {
            let b = Bench::new(name).await;
            *b.cli.lock().unwrap() = cli;
            let _ = b.sync(BOTH).await;
            assert_eq!(b.stored().await, [1, 1], "{name}");
        }
        // The repo's own read fails: it is not lost.
        let b = Bench::new("issues-403").await;
        *b.cli_issues.lock().unwrap() = false;
        b.sync(BOTH).await.unwrap();
        assert_eq!(b.stored().await, [1, 1]);
    }

    /// A repo the config names no more leaves after the retention, with its
    /// facts; not while another name of the config is not found (it may be
    /// this repo, renamed), and never with no repo at all to look at.
    #[tokio::test]
    async fn a_repo_the_tab_looks_at_no_more_is_forgotten() {
        own_clock!(NOW, own);
        let b = Bench::new("unnamed").await;
        b.sync_at(BOTH, own).await.unwrap();
        for (names, why) in [
            (&[][..], "no repo at all"),
            (&["astral-sh/uv", "cli/renamed"][..], "one name not found"),
        ] {
            for _ in 0..2 {
                b.sync_at(names, own).await.unwrap();
                NOW.fetch_add(40 * DAY, Ordering::SeqCst);
            }
            assert_eq!(b.stored().await, [1, 1], "{why}");
        }
        b.sync_at(&["astral-sh/uv"], own).await.unwrap();
        assert_eq!(b.stored().await, [1, 1], "named no more now");
        NOW.fetch_add(31 * DAY, Ordering::SeqCst);
        b.sync_at(&["astral-sh/uv"], own).await.unwrap();
        assert_eq!(b.stored().await, [1, 0]);
        assert_eq!(b.shown().await, ([1, 0], 1, None), "not known any more");
    }
}

/// The Triage tab's batch send against a fake GitHub with two repos
/// (review of #610): the real client, the write core and the cache. The
/// issues come from a live read of astral-sh/uv
/// (`triage_issues_uv.json`); cli/cli's are copies of them.
mod triage_batch {
    use super::*;
    use gic_core::cache::{Cache, Owner};
    use gic_core::triage::send::Prepared;
    use gic_core::triage::{Outcome, RepoAsk, Sent, Write};
    use gic_proto::{AccountId, Host, IssueId};
    use std::sync::{Arc, Mutex};

    /// A repo: database ID, node ID, name.
    type Repo = (u64, &'static str, &'static str);
    /// A decision to stage: the repo, the issue number, the writes.
    type Decision = (Repo, u64, Vec<Write>);

    const UV: (u64, &str, &str) = (699_532_645, "R_kgDOKbIFZQ", "astral-sh/uv");
    const CLI: (u64, &str, &str) = (212_613_049, "MDEwOlJlcG9zaXRvcnkyMTI2MTMwNDk=", "cli/cli");

    /// The mutations the fake saw: the field and the issue node it names.
    type Seen = Arc<Mutex<Vec<(String, String)>>>;
    /// How the fake answers a mutation (field, issue node); `None`: it
    /// applies, as GitHub does.
    type Reply = Arc<dyn Fn(&str, &str) -> Option<HttpMockResponse> + Send + Sync>;

    /// Each repo's issues: uv's from the fixture; cli/cli's two copies.
    fn nodes(repo: (u64, &str, &str)) -> Vec<Value> {
        let page: Value =
            serde_json::from_str(include_str!("fixtures/triage_issues_uv.json")).unwrap();
        let all = page["data"]["node"]["issues"]["nodes"]
            .as_array()
            .unwrap()
            .clone();
        if repo.0 == UV.0 {
            return all;
        }
        [(0, 101), (2, 102)]
            .into_iter()
            .map(|(i, number)| {
                let mut n = all[i].clone();
                n["id"] = json!(format!("I_cli_{number}"));
                n["number"] = json!(number);
                n["repository"] = json!({ "databaseId": repo.0, "id": repo.1,
                    "nameWithOwner": repo.2, "isPrivate": false });
                n
            })
            .collect()
    }

    fn page(repo: (u64, &str, &str)) -> Value {
        let nodes = nodes(repo);
        json!({ "node": { "__typename": "Repository", "issues": {
            "totalCount": nodes.len(),
            "pageInfo": { "hasNextPage": false, "endCursor": null },
            "nodes": nodes
        } } })
    }

    /// The issue's context as the write core reads it; `updated`: its
    /// `updatedAt` now.
    fn context(repo: (u64, &str, &str), number: u64, node: &str, updated: &str) -> Value {
        let (owner, _) = repo.2.split_once('/').unwrap();
        json!({
            "viewer": { "login": "torben" },
            "repository": {
                "databaseId": repo.0, "id": repo.1, "nameWithOwner": repo.2,
                "isPrivate": false, "viewerPermission": "WRITE", "hasIssuesEnabled": true,
                "isArchived": false, "owner": { "login": owner },
                "issue": {
                    "id": node, "number": number, "state": "OPEN", "stateReason": null,
                    "updatedAt": updated, "locked": false,
                    "labels": { "totalCount": 0, "nodes": [] },
                    "assignedActors": { "totalCount": 0, "nodes": [] }
                }
            }
        })
    }

    /// A fake GitHub: both repos' triage reads, each issue's context (its
    /// `updatedAt` from `moved`, else the read's), and the mutations
    /// (`reply`). No detail read: the read after a send fails.
    async fn fake(
        server: &MockServer,
        seen: Seen,
        reply: Reply,
        moved: Arc<Mutex<Vec<(u64, String)>>>,
    ) -> Mock<'_> {
        server
            .mock_async(move |when, then| {
                when.method("POST");
                then.respond_with(move |req| {
                    let text = String::from_utf8_lossy(req.body_ref()).into_owned();
                    let body: Value = serde_json::from_str(&text).unwrap();
                    let query = body["query"].as_str().unwrap_or_default();
                    let vars = &body["variables"];
                    let ok = |data: Value| {
                        HttpMockResponse::builder()
                            .status(200)
                            .body(json!({ "data": data }).to_string())
                            .build()
                    };
                    let all: Vec<((u64, &str, &str), Value)> = [UV, CLI]
                        .into_iter()
                        .flat_map(|r| nodes(r).into_iter().map(move |n| (r, n)))
                        .collect();
                    if query.starts_with("mutation") {
                        let field = query
                            .split('{')
                            .nth(1)
                            .and_then(|t| t.split('(').next())
                            .unwrap_or_default()
                            .trim()
                            .to_owned();
                        let node = all
                            .iter()
                            .map(|(_, n)| n["id"].as_str().unwrap().to_owned())
                            .find(|id| text.contains(&format!("\"{id}\"")))
                            .unwrap_or_default();
                        seen.lock().unwrap().push((field.clone(), node.clone()));
                        return reply(&field, &node).unwrap_or_else(|| {
                            ok(json!({ field: { "issue": { "id": node }, "clientMutationId": null } }))
                        });
                    }
                    if query.contains("issues(first:") {
                        let repo = if vars["id"] == json!(CLI.1) { CLI } else { UV };
                        return ok(page(repo));
                    }
                    if query.contains("viewer { login }") {
                        let number = vars["number"].as_u64().unwrap();
                        let name = vars["name"].as_str().unwrap_or_default();
                        let (repo, n) = all
                            .iter()
                            .find(|(r, n)| r.2.ends_with(&format!("/{name}")) && n["number"] == json!(number))
                            .unwrap();
                        let updated = moved
                            .lock()
                            .unwrap()
                            .iter()
                            .find(|(x, _)| *x == number)
                            .map_or_else(|| n["updatedAt"].as_str().unwrap().to_owned(), |(_, u)| u.clone());
                        return ok(context(*repo, number, n["id"].as_str().unwrap(), &updated));
                    }
                    HttpMockResponse::builder()
                        .status(200)
                        .body(
                            json!({ "data": { "node": null }, "errors": [{ "type": "NOT_FOUND", "message": "not here" }] })
                                .to_string(),
                        )
                        .build()
                });
            })
            .await
    }

    fn owner() -> Owner {
        Owner {
            account: AccountId {
                host: Host::github_com(),
                user_db_id: 1,
            },
            login: "torben".into(),
            scopes: "repo".into(),
        }
    }

    fn issue_id(repo: (u64, &str, &str), number: u64) -> IssueId {
        IssueId {
            host: Host::github_com(),
            repo_db_id: repo.0,
            number,
        }
    }

    /// The bench: a cache with both repos' reads stored, and `decisions`
    /// staged in order (repo, number, writes), as the user saw each issue.
    struct Bench {
        _server: MockServer,
        gh: GitHub,
        cache: Cache,
        dir: std::path::PathBuf,
        seen: Seen,
        moved: Arc<Mutex<Vec<(u64, String)>>>,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    async fn bench(name: &str, reply: Reply, decisions: Vec<Decision>) -> Bench {
        let (server, gh) = setup().await;
        let seen: Seen = Arc::default();
        let moved: Arc<Mutex<Vec<(u64, String)>>> = Arc::default();
        // The mock answers as long as the server runs.
        fake(&server, seen.clone(), reply, moved.clone()).await;
        let dir = std::env::temp_dir().join(format!("gic-triage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = Cache::open(&dir, &owner()).unwrap();
        for repo in [UV, CLI] {
            let ask = RepoAsk {
                node_id: repo.1.into(),
                full_name: repo.2.into(),
                intake: None,
                limit: 100,
            };
            let read = gh.triage_issues(&ask).await.unwrap();
            assert!(read.complete);
            cache.record_triage_read(repo.0, 1, 2, read).await.unwrap();
        }
        for (i, (repo, n, writes)) in decisions.into_iter().enumerate() {
            let updated = nodes(repo)
                .iter()
                .find(|x| x["number"] == json!(n))
                .map(|x| x["updatedAt"].as_str().unwrap().to_owned())
                .unwrap();
            cache
                .stage_triage(issue_id(repo, n), updated, writes, 10 + i as i64)
                .await
                .unwrap();
        }
        Bench {
            _server: server,
            gh,
            cache,
            dir,
            seen,
            moved,
        }
    }

    const CLOCK: gic_core::session::Clock = || 1_790_000_000_000;

    async fn prepare(b: &Bench) -> Prepared {
        let staged = b.cache.triage_staged().await.unwrap();
        gic_core::triage::send::prepare(
            &b.gh,
            &b.cache,
            staged,
            &std::collections::HashMap::new(),
            CLOCK,
        )
        .await
        .unwrap()
    }

    async fn send(b: &Bench, cache: &Cache, p: &Prepared) -> Sent {
        gic_core::triage::send::send(&b.gh, cache, &p.plans, &[], CLOCK, &|_| {}).await
    }

    fn outcomes(sent: &Sent, number: u64) -> Vec<&'static str> {
        sent.issues
            .iter()
            .find(|i| i.id.number == number)
            .unwrap()
            .steps
            .iter()
            .map(|(_, o)| o.word())
            .collect()
    }

    fn ok() -> Reply {
        Arc::new(|_, _| None)
    }

    fn lock() -> Vec<Write> {
        vec![Write::Lock]
    }

    /// Two sends of one batch on one cache file (two gic; review of
    /// #610): each decision is claimed once, so each write goes out once.
    #[tokio::test]
    async fn two_sends_on_one_cache_send_each_write_once() {
        let b = bench(
            "race",
            ok(),
            vec![(UV, 6349, lock()), (UV, 23275, lock()), (CLI, 101, lock())],
        )
        .await;
        let p = prepare(&b).await;
        assert_eq!(p.plans.len(), 3);
        let other = Cache::open(&b.dir, &owner()).unwrap();
        let (one, two) = tokio::join!(send(&b, &b.cache, &p), send(&b, &other, &p));
        let mut seen = b.seen.lock().unwrap().clone();
        seen.sort();
        assert_eq!(
            seen,
            [
                ("lockLockable".to_owned(), "I_cli_101".to_owned()),
                ("lockLockable".to_owned(), "I_kwDOKbIFZc6TuevM".to_owned()),
                (
                    "lockLockable".to_owned(),
                    "I_kwDOKbIFZc8AAAABgBR_1g".to_owned()
                ),
            ],
            "each lock went out once"
        );
        for n in [6349, 23275, 101] {
            let mut words = [outcomes(&one, n), outcomes(&two, n)];
            words.sort();
            assert_eq!(words, [vec!["not_sent"], vec!["sent"]], "#{n}");
        }
        assert!(b.cache.triage_staged().await.unwrap().is_empty());
        drop(other);
    }

    async fn staged_numbers(b: &Bench) -> Vec<u64> {
        let mut n: Vec<u64> = b
            .cache
            .triage_staged()
            .await
            .unwrap()
            .iter()
            .map(|s| s.issue.number)
            .collect();
        n.sort_unstable();
        n
    }

    /// GitHub refuses a write on uv for want of permission (review of
    /// #610): uv's next issue is not tried, and says why; cli/cli's still
    /// goes. Nothing of uv's applied, so both are staged again.
    #[tokio::test]
    async fn a_refused_write_skips_its_repo_and_another_repo_still_goes() {
        let refuse: Reply = Arc::new(|_, node| {
            (node == "I_kwDOKbIFZc6TuevM").then(|| {
                HttpMockResponse::builder()
                    .status(200)
                    .body(
                        json!({ "data": { "lockLockable": null }, "errors": [{
                            "type": "FORBIDDEN",
                            "message": "torben does not have the correct permissions to execute `LockLockable`"
                        }] })
                        .to_string(),
                    )
                    .build()
            })
        });
        let b = bench(
            "refused",
            refuse,
            vec![(UV, 6349, lock()), (UV, 23275, lock()), (CLI, 101, lock())],
        )
        .await;
        let p = prepare(&b).await;
        let sent = send(&b, &b.cache, &p).await;
        assert_eq!(outcomes(&sent, 6349), ["failed"]);
        assert_eq!(outcomes(&sent, 23275), ["not_sent"]);
        let why = &sent.issues[1].steps[0].1;
        assert!(
            matches!(why, Outcome::NotSent(m) if m.contains("for want of permission")),
            "{why:?}"
        );
        assert_eq!(outcomes(&sent, 101), ["sent"], "another repo still goes");
        assert!(sent.stopped.is_none(), "the batch went on");
        let seen: Vec<String> = b
            .seen
            .lock()
            .unwrap()
            .iter()
            .map(|(_, n)| n.clone())
            .collect();
        assert_eq!(seen, ["I_kwDOKbIFZc6TuevM", "I_cli_101"]);
        assert_eq!(staged_numbers(&b).await, [6349, 23275]);
    }

    /// A rate limit in the middle of a batch (review of #610): the issue
    /// it hit and every one after are not sent, also in another repo; the
    /// batch says it stopped. Nothing of them applied: they stay staged.
    #[tokio::test]
    async fn a_rate_limit_mid_batch_stops_the_rest() {
        let limited: Reply = Arc::new(|_, node| {
            (node == "I_kwDOKbIFZc8AAAABgBR_1g").then(|| {
                HttpMockResponse::builder()
                    .status(200)
                    .header("x-ratelimit-remaining", "0")
                    .header("x-ratelimit-reset", "1790000060")
                    .body(
                        json!({ "data": null, "errors": [{
                            "type": "RATE_LIMITED",
                            "message": "API rate limit exceeded for user ID 1."
                        }] })
                        .to_string(),
                    )
                    .build()
            })
        });
        let b = bench(
            "limited",
            limited,
            vec![(UV, 6349, lock()), (UV, 23275, lock()), (CLI, 101, lock())],
        )
        .await;
        let p = prepare(&b).await;
        let sent = send(&b, &b.cache, &p).await;
        assert_eq!(outcomes(&sent, 6349), ["sent"]);
        assert_eq!(outcomes(&sent, 23275), ["failed"]);
        assert_eq!(outcomes(&sent, 101), ["not_sent"], "the batch stopped");
        assert!(
            sent.stopped
                .as_deref()
                .is_some_and(|s| s.contains("stopped"))
        );
        let seen: Vec<String> = b
            .seen
            .lock()
            .unwrap()
            .iter()
            .map(|(_, n)| n.clone())
            .collect();
        assert_eq!(seen, ["I_kwDOKbIFZc6TuevM", "I_kwDOKbIFZc8AAAABgBR_1g"]);
        assert_eq!(staged_numbers(&b).await, [101, 23275]);
    }

    /// The dialog stayed open while someone changed an issue (review of
    /// #610): its `updatedAt`, read again just before its first write,
    /// moved, so nothing of it is sent and it is staged again; the next
    /// issue still goes.
    #[tokio::test]
    async fn an_issue_that_changed_while_the_dialog_showed_is_not_sent() {
        let b = bench("moved", ok(), vec![(UV, 6349, lock()), (UV, 23275, lock())]).await;
        let p = prepare(&b).await;
        b.moved
            .lock()
            .unwrap()
            .push((6349, "2026-11-17T18:00:00Z".into()));
        let sent = send(&b, &b.cache, &p).await;
        assert_eq!(outcomes(&sent, 6349), ["not_sent"]);
        assert_eq!(outcomes(&sent, 23275), ["sent"]);
        assert_eq!(
            *b.seen.lock().unwrap(),
            [(
                "lockLockable".to_owned(),
                "I_kwDOKbIFZc8AAAABgBR_1g".to_owned()
            )]
        );
        let staged: Vec<u64> = b
            .cache
            .triage_staged()
            .await
            .unwrap()
            .iter()
            .map(|s| s.issue.number)
            .collect();
        assert_eq!(staged, [6349], "staged again, to read and send again");
    }
}

/// Line to PR (NEX-234 part 2): the blame of a file and the PRs of a
/// commit, from real answers of public repos.
mod line_to_pr {
    use super::*;
    use gic_proto::AuthorKind;

    /// cli/cli's trunk on 2026-11-17.
    const AT: &str = "42d52b4c1a70bd2f8ec34cb1533df2487a2165d9";
    const COMMIT: &str = "b8ecbe748fac1d3fc475a8d26eb80d60145c5433";
    const CLI: u64 = 212_613_049;

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn pulls_path(oid: &str) -> String {
        format!("/repositories/{CLI}/commits/{oid}/pulls")
    }

    /// Every line of `utils/utils.go` has its commit, its author as the
    /// host names them, and the time of the read.
    #[tokio::test]
    async fn a_blame_names_the_commit_of_each_line() {
        let (server, gh) = setup().await;
        let asked = server
            .mock_async(|when, then| {
                when.method("POST").json_body_includes(
                    json!({ "variables": { "owner": "cli", "name": "cli", "oid": AT,
                                           "path": "utils/utils.go" } })
                    .to_string(),
                );
                then.status(200)
                    .json_body(fixture("blame_cli_utils_go.json"));
            })
            .await;
        let b = gh.blame("cli/cli", AT, "utils/utils.go", 77).await.unwrap();
        asked.assert_async().await;
        assert_eq!((b.fetched_at_ms, b.ranges.len()), (77, 10));
        let lines: u32 = b.ranges.iter().map(|r| r.to - r.from + 1).sum();
        assert_eq!(lines, 37, "each of the file's lines once");
        let first = &b.ranges[0];
        assert_eq!((first.from, first.to), (1, 3));
        // No GitHub account: the git author's name.
        assert_eq!(first.commit.author.as_deref(), Some("A Committer"));
        let r = &b.ranges[6];
        assert_eq!((r.from, r.to), (10, 29));
        assert_eq!(r.commit.oid, "56fda0f8c6880364539e76d500d95da83da81014");
        assert_eq!(r.commit.author.as_deref(), Some("LyleJack"));
        assert!(r.commit.headline.starts_with("Support GH_DEBUG"));
        // 2022-03-29T16:05:35Z.
        assert_eq!(r.commit.committed_at_ms, 1_648_569_935_000);
    }

    /// A submodule (git/git) has no range: a whole answer, not a failure
    /// and never "no one wrote it".
    #[tokio::test]
    async fn a_path_github_cannot_blame_has_no_range() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200)
                    .json_body(fixture("blame_git_submodule.json"));
            })
            .await;
        let oid = "77904e546de3bd940621092ecec47a88d0cede5d";
        let b = gh
            .blame("git/git", oid, "sha1collisiondetection", 1)
            .await
            .unwrap();
        assert!(b.ranges.is_empty());
        // A real answer for another commit than the one asked is not one.
        let other = gh.blame("git/git", AT, "sha1collisiondetection", 1).await;
        assert_eq!(other.unwrap_err().code(), ErrorCode::Host);
    }

    /// Every way a blame fails is an error, and a query GitHub stopped as
    /// too slow (a 502 page after 10 s) is sent once.
    #[tokio::test]
    async fn a_failed_blame_is_an_error() {
        let object = |o: Value| json!({ "data": { "repository": { "object": o } } });
        let range = |from: u32, to: u32, oid: &str, at: &str| {
            object(json!({ "oid": AT, "blame": { "ranges": [{
                "startingLine": from, "endingLine": to,
                "commit": { "oid": oid, "messageHeadline": "x", "committedDate": at,
                            "author": null } }] } }))
        };
        let at = "2026-11-17T16:36:38Z";
        let cases: Vec<(&str, Answer, ErrorCode)> = vec![
            (
                "no commit",
                {
                    let body = object(json!(null));
                    answer(move |then| then.status(200).json_body(body.clone()))
                },
                ErrorCode::NotFound,
            ),
            (
                "not a commit",
                {
                    let body = object(json!({}));
                    answer(move |then| then.status(200).json_body(body.clone()))
                },
                ErrorCode::Host,
            ),
            (
                "no blame",
                {
                    let body = object(json!({ "oid": AT, "blame": null }));
                    answer(move |then| then.status(200).json_body(body.clone()))
                },
                ErrorCode::Host,
            ),
            (
                "line 0",
                {
                    let body = range(0, 3, COMMIT, at);
                    answer(move |then| then.status(200).json_body(body.clone()))
                },
                ErrorCode::Host,
            ),
            (
                "an end before its start",
                {
                    let body = range(3, 2, COMMIT, at);
                    answer(move |then| then.status(200).json_body(body.clone()))
                },
                ErrorCode::Host,
            ),
            (
                "not an object ID",
                {
                    let body = range(1, 2, "main", at);
                    answer(move |then| then.status(200).json_body(body.clone()))
                },
                ErrorCode::Host,
            ),
            (
                "no time",
                {
                    let body = range(1, 2, COMMIT, "yesterday");
                    answer(move |then| then.status(200).json_body(body.clone()))
                },
                ErrorCode::Host,
            ),
            (
                "malformed",
                answer(|then| then.status(200).body("{\"data\":")),
                ErrorCode::Host,
            ),
            ("401", answer(|then| then.status(401)), ErrorCode::Auth),
            (
                "429",
                answer(|then| then.status(429).header("retry-after", "60")),
                ErrorCode::RateLimited,
            ),
            (
                "stopped",
                answer(|then| {
                    then.status(502)
                        .body(include_str!("fixtures/graphql_timeout_502.html"))
                        .delay(Duration::from_millis(150))
                }),
                ErrorCode::Host,
            ),
        ];
        for (name, build, code) in cases {
            let (server, gh) = setup().await;
            // A query counts as stopped after 100 ms here, not 10 s.
            let gh = match name {
                "stopped" => GitHub::new(
                    Client::for_local_test(
                        &format!("{}/graphql", server.base_url()),
                        SecretString::from(TOKEN.to_owned()),
                        Pacing {
                            query_limit: Duration::from_millis(100),
                            ..fast()
                        },
                    )
                    .unwrap(),
                ),
                _ => gh,
            };
            let mock = server
                .mock_async(|when, then| {
                    when.method("POST");
                    build(then);
                })
                .await;
            let got = gh.blame("cli/cli", AT, "utils/utils.go", 1).await;
            assert_eq!(got.unwrap_err().code(), code, "{name}");
            if matches!(name, "429" | "401" | "stopped") {
                assert_eq!(mock.calls_async().await, 1, "{name}");
            }
        }
        // Nothing is asked for what is not a commit or a repo.
        let (server, gh) = setup().await;
        let any = server
            .mock_async(|when, then| {
                when.any_request();
                then.status(200);
            })
            .await;
        assert!(gh.blame("cli/cli", "trunk", "a", 1).await.is_err());
        assert!(gh.blame("cli", AT, "a", 1).await.is_err());
        assert!(gh.prs_of_commit(CLI, "trunk").await.is_err());
        assert_eq!(any.calls_async().await, 0);
    }

    /// The PR of a commit a merge commit brought in, with the facts the
    /// card shows; a commit GitHub links to none has an empty list.
    #[tokio::test]
    async fn the_prs_of_a_commit() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("GET")
                    .path(pulls_path(COMMIT))
                    .query_param("per_page", "100");
                then.status(200)
                    .json_body(fixture("commit_pulls_cli_b8ecbe7.json"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method("GET").path(pulls_path(AT));
                then.status(200).json_body(json!([]));
            })
            .await;
        let got = gh.prs_of_commit(CLI, COMMIT).await.unwrap();
        assert!(!got.more);
        let [pr] = got.prs.as_slice() else {
            panic!("{:?}", got.prs)
        };
        assert_eq!((pr.number, pr.merged), (5076, true));
        assert_eq!(pr.author_kind, AuthorKind::User);
        // 2022-04-20T19:06:23Z; a merge commit, not the commit asked.
        assert_eq!(pr.merged_at_ms, Some(1_650_481_583_000));
        assert!(pr.merge_oid.as_deref().is_some_and(|o| o != COMMIT));
        let none = gh.prs_of_commit(CLI, AT).await.unwrap();
        assert_eq!((none.prs.len(), none.more), (0, false));
    }

    /// An app's login is the one GraphQL gives and the cache stores.
    #[tokio::test]
    async fn an_apps_pr_has_its_graphql_login() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("GET").path(pulls_path(COMMIT));
                then.status(200)
                    .json_body(fixture("commit_pulls_cli_dependabot.json"));
            })
            .await;
        let pr = &gh.prs_of_commit(CLI, COMMIT).await.unwrap().prs[0];
        assert_eq!((pr.number, pr.author_kind), (15145, AuthorKind::Bot));
        assert_eq!(pr.author.as_deref(), Some("dependabot"));
    }

    /// A PR of another repo of the network is not this repo's, an open
    /// PR's test merge is no merge commit, and a list GitHub cut says so.
    #[tokio::test]
    async fn only_this_repos_prs_count() {
        let (server, gh) = setup().await;
        let mut prs = fixture("commit_pulls_cli_b8ecbe7.json");
        let (mut fork, mut open) = (prs[0].clone(), prs[0].clone());
        fork["base"]["repo"]["id"] = json!(5);
        fork["number"] = json!(7);
        open["merged_at"] = json!(null);
        open["number"] = json!(8);
        open["user"] = json!(null);
        let list = prs.as_array_mut().unwrap();
        list.insert(0, fork);
        list.insert(0, open);
        let next = format!(
            "<{}{}?page=2>; rel=\"next\"",
            server.base_url(),
            pulls_path(COMMIT)
        );
        server
            .mock_async(|when, then| {
                when.method("GET").path(pulls_path(COMMIT));
                then.status(200).header("link", next).json_body(prs);
            })
            .await;
        let got = gh.prs_of_commit(CLI, COMMIT).await.unwrap();
        assert!(got.more);
        let of: Vec<_> = got.prs.iter().map(|p| (p.number, p.merged)).collect();
        assert_eq!(of, [(8, false), (5076, true)]);
        assert_eq!(
            (got.prs[0].merge_oid.as_ref(), &got.prs[0].author),
            (None, &None)
        );
        assert_eq!(got.prs[0].author_kind, AuthorKind::Unknown);
    }

    /// Every failed read of a commit's PRs is an error, never "none".
    #[tokio::test]
    async fn failed_reads_of_a_commits_prs() {
        let cases: Vec<(&str, Answer, ErrorCode)> = vec![
            ("404", answer(|then| then.status(404)), ErrorCode::NotFound),
            ("422", answer(|then| then.status(422)), ErrorCode::Host),
            ("403", answer(|then| then.status(403)), ErrorCode::Host),
            ("502", answer(|then| then.status(502)), ErrorCode::Host),
            (
                "429",
                answer(|then| then.status(429).header("retry-after", "60")),
                ErrorCode::RateLimited,
            ),
            (
                "malformed",
                answer(|then| then.status(200).body("[{")),
                ErrorCode::Host,
            ),
            (
                "a time",
                answer(|then| {
                    let mut prs = fixture("commit_pulls_cli_b8ecbe7.json");
                    prs[0]["merged_at"] = json!("soon");
                    then.status(200).json_body(prs)
                }),
                ErrorCode::Host,
            ),
        ];
        for (name, build, code) in cases {
            let (server, gh) = setup().await;
            server
                .mock_async(|when, then| {
                    when.method("GET");
                    build(then);
                })
                .await;
            let got = gh.prs_of_commit(CLI, COMMIT).await;
            assert_eq!(got.unwrap_err().code(), code, "{name}");
        }
    }
}

mod review_waits {
    //! #891: a repo's merged PRs with their ready events and first
    //! reviews, from a real answer (cli/cli, 10 to 24 November 2026),
    //! stored through core. A failed or partial read stores no PR and
    //! keeps the read before.

    use super::*;
    use gic_core::cache::{Cache, Owner, RepoRecord};
    use gic_core::review_wait::{self, One, Wait};

    /// 2026-11-24T00:00:00Z: the fixture's window ends here.
    const NOW: i64 = 1_795_478_400_000;
    const DAY: i64 = 86_400_000;
    const REPO: u64 = 212_613_049;

    fn fixture(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn clock() -> i64 {
        NOW
    }

    /// The fixture's times, in ms.
    fn ms(at: &str) -> i64 {
        match at {
            "2026-11-16T14:10:58Z" => 1_794_838_258_000,
            "2026-11-17T12:42:36Z" => 1_794_919_356_000,
            "2026-11-18T17:25:05Z" => 1_795_022_705_000,
            _ => panic!("{at}"),
        }
    }

    async fn scratch(name: &str) -> (Cache, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "gic-github-review-waits-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let owner = Owner {
            account: gic_proto::AccountId {
                host: gic_proto::Host::github_com(),
                user_db_id: 1,
            },
            login: "user1".into(),
            scopes: "repo".into(),
        };
        let cache = Cache::open(&dir, &owner).unwrap();
        cache
            .record_repo(
                RepoRecord {
                    db_id: REPO,
                    node_id: "R_cli".into(),
                    full_name: "cli/cli".into(),
                    is_private: false,
                },
                NOW,
            )
            .await
            .unwrap();
        (cache, dir)
    }

    /// One page: each PR with its creation, its ready events and its
    /// first reviews with GitHub's account types. A draft made ready waits
    /// from its "ready for review"; a person's review before it was given
    /// to the draft. A name the search cannot hold is never sent.
    #[tokio::test]
    async fn a_page_gives_ready_times_and_first_reviews() {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST").body_includes("firstReviews");
                then.status(200).json_body(fixture("review_waits_cli.json"));
            })
            .await;
        let page = gh
            .merged_review_waits("cli/cli", "trunk", NOW - 14 * DAY, NOW, None)
            .await
            .unwrap();
        assert_eq!(
            (page.count, page.listed, page.prs.len(), page.next),
            (29, 29, 29, None)
        );
        let pr = |n: u64| page.prs.iter().find(|p| p.number == n).unwrap();
        let draft = pr(15065);
        assert_eq!(draft.created_at_ms, ms("2026-11-16T14:10:58Z"));
        assert_eq!(
            draft.switches,
            [review_wait::Switch {
                ready: true,
                at_ms: ms("2026-11-17T12:42:36Z")
            }]
        );
        assert_eq!((draft.switches_total, draft.reviews_total), (1, 2));
        // The bot's review came first; the person's counts.
        assert_eq!(draft.reviews[0].kind, gic_proto::AuthorKind::Bot);
        assert_eq!(
            review_wait::one(draft),
            One::Waited(ms("2026-11-18T17:25:05Z") - ms("2026-11-17T12:42:36Z"))
        );
        // Changes asked 11 seconds before it was made ready.
        assert_eq!(
            review_wait::one(pr(15009)),
            One::LeftOut(review_wait::REVIEWED_AS_DRAFT)
        );
        assert_eq!(pr(15145).author.as_deref(), Some("dependabot"));
        for (repo, branch) in [
            ("cli/cli is:open", "trunk"),
            ("cli/cli", "trunk x"),
            ("cli", "trunk"),
        ] {
            assert!(
                gh.merged_review_waits(repo, branch, 0, NOW, None)
                    .await
                    .is_err()
            );
        }
    }

    /// A whole read stores every PR and its window; 29 PRs are too few.
    /// Then a failed read and a page with a `null` node (a timeout) store
    /// no PR and mark the window not whole: no number from part of it.
    #[tokio::test]
    async fn a_failed_or_partial_read_keeps_the_rows_and_says_not_whole() {
        let (cache, dir) = scratch("whole").await;
        let (server, gh) = setup().await;
        let good = server
            .mock_async(|when, then| {
                when.method("POST").body_includes("firstReviews");
                then.status(200).json_body(fixture("review_waits_cli.json"));
            })
            .await;
        let out = review_wait::read(&gh, &cache, REPO, "cli/cli", "trunk", clock)
            .await
            .unwrap();
        assert_eq!((out.pages, out.whole, out.error), (1, true, None));
        let Wait::TooFew(m) = cache.review_wait(REPO, "trunk".into()).await.unwrap() else {
            panic!("too few")
        };
        assert_eq!(m.excluded.get(review_wait::REVIEWED_AS_DRAFT), Some(&1));
        assert_eq!(m.n + m.unknown + m.excluded.values().sum::<u64>(), 29);
        assert_eq!(cache.review_wait_read_ms(REPO).await.unwrap(), Some(NOW));
        good.delete_async().await;

        // A host error: the window is not whole, the read is stored.
        let fail = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(502);
            })
            .await;
        let out = review_wait::read(&gh, &cache, REPO, "cli/cli", "trunk", clock)
            .await
            .unwrap();
        assert_eq!((out.whole, out.error), (false, Some(ErrorCode::Host)));
        assert_eq!(
            cache.review_wait(REPO, "trunk".into()).await.unwrap(),
            Wait::NotWhole
        );
        fail.delete_async().await;

        // A partial page: one node GitHub left null.
        let mut partial = fixture("review_waits_cli.json");
        partial["data"]["search"]["nodes"][3] = Value::Null;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(partial.clone());
            })
            .await;
        let out = review_wait::read(&gh, &cache, REPO, "cli/cli", "trunk", clock)
            .await
            .unwrap();
        assert_eq!((out.whole, out.error), (false, None));
        assert_eq!(
            cache.review_wait(REPO, "trunk".into()).await.unwrap(),
            Wait::NotWhole
        );
        drop(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// #1027: a text that is no object ID fails the read of a PR list and of
/// an activity page, so it never reaches the cache, a URL or a query. The
/// error does not quote it.
#[tokio::test]
async fn a_text_that_is_no_object_id_fails_the_read() {
    const BAD: &str = "--upload-pack=x";
    let (server, gh) = setup().await;
    let mut event = serde_json::from_str::<Value>(include_str!("fixtures/activity_cli_3.json"))
        .unwrap()[0]
        .clone();
    event["after"] = BAD.into();
    let commit = json!({ "nodes": [ { "commit": { "oid": BAD, "statusCheckRollup": null } } ] });
    let node = pr_node(1, json!({ "headRefOid": BAD, "commits": commit }));
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.status(200).json_body(page(1, vec![node], None));
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method("GET").path("/repositories/1/activity");
            then.status(200).json_body(json!([event]));
        })
        .await;
    let list = match gh.search_prs("q").await {
        Err(e) => e,
        Ok(_) => panic!("the list has a bad ID"),
    };
    let events = match gh.repo_activity(1, None, None).await {
        Err(e) => e,
        Ok(_) => panic!("the page has a bad ID"),
    };
    for e in [list, events] {
        assert_eq!(e.code(), ErrorCode::Host, "{e}");
        assert!(!e.to_string().contains(BAD), "{e}");
    }
}

/// GitHub's answer when the organization that owns a check's app lets only
/// some addresses in: the check is there, its app is `null` with an error
/// of its own. Seen live on 2026-12-31 on grafana/grafana#137900, whose
/// "Cursor Bugbot" app belongs to `cursor`, with the workflow token of a
/// repo in an organization; a person's token got the app.
fn app_refused(mut answer: Value) -> (Value, usize) {
    let mut errors = Vec::new();
    let contexts = "/data/repository/pullRequest/commits/nodes/0/commit/ci/contexts/nodes";
    for (i, node) in (answer.pointer_mut(contexts).unwrap())
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let Some(suite) = node.get_mut("checkSuite") else {
            continue;
        };
        suite["app"] = Value::Null;
        errors.push(json!({
            "type": "FORBIDDEN",
            "path": ["repository", "pullRequest", "commits", "nodes", 0, "commit", "ci",
                     "contexts", "nodes", i, "checkSuite", "app"],
            "extensions": { "saml_failure": false, "ip_allow_list_failure": true },
            "message": "Although you appear to have the correct authorization credentials, the \
                `cursor` organization has an IP allow list enabled, and your IP address is not \
                permitted to access this resource."
        }));
    }
    let refused = errors.len();
    answer["errors"] = errors.into();
    (answer, refused)
}

/// The PR and its checks load all the same: the refusal is about another
/// organization's app, not about the PR's repo. Also when that
/// organization asks for SAML single sign-on.
#[tokio::test]
async fn an_app_that_its_organization_hides_fails_no_pr() {
    let path = format!(
        "{}/tests/fixtures/pr_detail_cli_14781.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let whole: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let (by_address, refused) = app_refused(whole);
    assert_eq!(refused, 18, "every check run's app");
    let mut by_sso = by_address.clone();
    for e in by_sso["errors"].as_array_mut().unwrap() {
        e["extensions"] = json!({ "saml_failure": true });
        e["message"] = "Resource protected by organization SAML enforcement.".into();
    }
    for answer in [by_address, by_sso] {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        let d = gh.pr_by_number("cli/cli", 14781).await.unwrap();
        assert_eq!((d.checks.len(), d.checks_total), (18, 18));
        assert!(d.checks.iter().all(|c| c.app_id.is_none()), "not known");
    }
}

/// #1067: a token that may not read checks in a private repo. A
/// fine-grained token never can: GitHub has no "Checks" permission for it.
/// GitHub's shape, from a workflow's token without `checks: read` in a
/// private repo (2026-12-30): HTTP 200, the rollup's state and the lists'
/// counts are there, and each check run and check suite is `null` with a
/// FORBIDDEN error at its place. A real fine-grained token was not tried.
mod token_without_checks {
    use super::*;
    use gic_proto::CiState;

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn refusal(path: Vec<Value>) -> Value {
        json!({
            "type": "FORBIDDEN",
            "path": path,
            "extensions": { "saml_failure": false, "ip_allow_list_failure": false },
            "message": "Resource not accessible by integration"
        })
    }

    /// `v` without what the token may not read; the refusals go to `errors`.
    fn withhold(v: &mut Value, path: &mut Vec<Value>, rollups: bool, errors: &mut Vec<Value>) {
        if let Value::Object(fields) = v {
            for (key, v) in fields {
                path.push(key.as_str().into());
                if rollups && matches!(key.as_str(), "statusCheckRollup" | "ci") && !v.is_null() {
                    *v = Value::Null;
                    errors.push(refusal(path.clone()));
                }
                if matches!(key.as_str(), "contexts" | "checkSuites")
                    && let Some(nodes) = v.get_mut("nodes").and_then(Value::as_array_mut)
                {
                    for (i, node) in nodes.iter_mut().enumerate() {
                        // A commit status is no check run.
                        if node.get("context").is_none() {
                            *node = Value::Null;
                            let mut at = path.clone();
                            at.extend(["nodes".into(), i.into()]);
                            errors.push(refusal(at));
                        }
                    }
                }
                withhold(v, path, rollups, errors);
                path.pop();
            }
        } else if let Value::Array(items) = v {
            for (i, v) in items.iter_mut().enumerate() {
                path.push(i.into());
                withhold(v, path, rollups, errors);
                path.pop();
            }
        }
    }

    /// GitHub's answer to such a token; `rollups`: it may not read commit
    /// statuses either.
    fn withheld(mut answer: Value, rollups: bool) -> Value {
        let mut errors = Vec::new();
        withhold(&mut answer["data"], &mut Vec::new(), rollups, &mut errors);
        assert!(!errors.is_empty(), "the answer has checks");
        answer["errors"] = errors.into();
        answer
    }

    async fn host(answer: Value) -> (MockServer, GitHub) {
        let (server, gh) = setup().await;
        server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        (server, gh)
    }

    /// The PR loads: GitHub's state of its CI, its text and its reviews.
    /// The checks are "not read", with GitHub's count: never "no checks".
    #[tokio::test]
    async fn a_pr_loads_and_its_checks_are_not_read() {
        let whole = fixture("pr_detail_cli_14781.json");
        let (_server, gh) = host(whole.clone()).await;
        let all = gh.pr_by_number("cli/cli", 14781).await.unwrap();
        assert_eq!((all.checks.len(), all.waiting), (18, Some(Some(0))));

        let (_server, gh) = host(withheld(whole, false)).await;
        let d = gh.pr_by_number("cli/cli", 14781).await.unwrap();
        assert_eq!((d.checks.len(), d.checks_total), (0, 18));
        assert_eq!(d.waiting, Some(None), "not known, never 0");
        let details = d.pr.details.as_ref().unwrap();
        let ci = (details.ci_state, details.ci_known);
        assert_eq!(ci, (Some(CiState::Success), true));
        assert_eq!((d.pr, d.threads), (all.pr, all.threads));
    }

    /// 340 checks: the other pages hold nothing for this token either, so
    /// they are not asked for.
    #[tokio::test]
    async fn pages_of_withheld_checks_are_not_read() {
        let (server, gh) = setup().await;
        let answer = withheld(fixture("pr_detail_pytorch_196435.json"), false);
        let mock = server
            .mock_async(|when, then| {
                when.method("POST");
                then.status(200).json_body(answer);
            })
            .await;
        let d = gh.pr_by_number("pytorch/pytorch", 196_435).await.unwrap();
        assert_eq!((d.checks.len(), d.checks_total), (0, 340));
        mock.assert_calls_async(1).await;
    }

    /// Nobody can say which jobs ran on the branch: the list is not whole,
    /// so a job that is not in it is not "did not run".
    #[tokio::test]
    async fn a_branch_tip_is_not_complete() {
        let mut tip = fixture("branch_tip_cli.json");
        let (_server, gh) = host(tip.clone()).await;
        assert!(
            gh.branch_tip("R_cli", "trunk")
                .await
                .unwrap()
                .unwrap()
                .complete
        );
        tip = withheld(tip, false);
        let (_server, gh) = host(tip).await;
        let tip = gh.branch_tip("R_cli", "trunk").await.unwrap().unwrap();
        assert_eq!((tip.contexts.len(), tip.complete), (0, false));
    }

    /// What failed on a landed commit: left out, never "nothing failed".
    #[tokio::test]
    async fn a_landed_commits_failures_are_left_out() {
        let red = "b9959a107fb16eedc4a601abd80b066c45e03f0f".to_owned();
        let answer = fixture("landed_rollup_contexts_ruff.json");
        let (_server, gh) = host(answer.clone()).await;
        let oids = std::slice::from_ref(&red);
        assert_eq!(gh.rollup_contexts("R_ruff", oids).await.unwrap().len(), 1);
        let (_server, gh) = host(withheld(answer, false)).await;
        assert_eq!(gh.rollup_contexts("R_ruff", oids).await.unwrap(), []);
    }

    /// Without "Commit statuses" GitHub refuses the whole rollup. Its
    /// `null` would read as "no checks": the read fails, and says what the
    /// token needs.
    #[tokio::test]
    async fn without_commit_statuses_the_error_names_the_permission() {
        let answer = withheld(fixture("pr_detail_cli_13788.json"), true);
        let (_server, gh) = host(answer).await;
        let e = gh.pr_detail("PR_x").await.unwrap_err();
        assert_eq!(e.code(), ErrorCode::Host);
        assert!(e.to_string().contains("Commit statuses: read"), "{e}");
        assert!(e.is_no_permission(), "{e}");
    }

    /// The same type at another place, or an organization's denial at this
    /// one, is no withheld check: it fails the read as before.
    #[tokio::test]
    async fn another_refusal_still_fails_the_read() {
        let checks = json!([
            "node", "commits", "nodes", 0, "commit", "ci", "contexts", "nodes", 0
        ]);
        let title = json!(["node", "reviews", "nodes", 0]);
        for (path, saml, code) in [
            (title, false, ErrorCode::Host),
            (checks, true, ErrorCode::Auth),
        ] {
            let mut answer = fixture("pr_detail_cli_13788.json");
            let mut e = refusal(path.as_array().unwrap().clone());
            e["extensions"]["saml_failure"] = saml.into();
            answer["errors"] = json!([e]);
            let (_server, gh) = host(answer).await;
            let e = gh.pr_detail("PR_x").await.unwrap_err();
            assert_eq!(e.code(), code, "{path}");
        }
    }
}
