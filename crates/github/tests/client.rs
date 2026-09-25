//! The GitHub client against a local mock server. Answers follow the shape of
//! real GitHub answers; all content is made up.

use std::time::Duration;

use ngt_core::ErrorCode;
use ngt_core::provider::Provider;
use ngt_github::{Client, GitHub, Pacing};
use ngt_proto::{CiState, PrState, ReviewDecision};
use secrecy::SecretString;
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "gho_testtoken123";

fn fast() -> Pacing {
    Pacing {
        min_gap: Duration::ZERO,
        retries: 2,
        backoff_base: Duration::from_millis(1),
    }
}

async fn setup() -> (MockServer, GitHub) {
    let server = MockServer::start().await;
    let client = Client::for_local_test(
        &format!("{}/graphql", server.uri()),
        SecretString::from(TOKEN.to_owned()),
        fast(),
    )
    .unwrap();
    (server, GitHub::new(client))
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
        "labels": { "nodes": [ { "name": "bug", "color": "d73a4a" } ] },
        "comments": { "totalCount": 3 },
        "reviewDecision": "REVIEW_REQUIRED",
        "headRefOid": "abc123",
        "commits": { "nodes": [ { "commit": { "oid": "abc123", "statusCheckRollup": { "state": "FAILURE" } } } ] }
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
                           "commits": { "nodes": [ { "commit": { "oid": "abc123", "statusCheckRollup": null } } ] } }),
        ),
        pr_node(
            3,
            json!({ "author": { "login": "dependabot", "__typename": "Bot" } }),
        ),
        json!({ "__typename": "Issue" }),
        Value::Null,
    ];
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .and(header("x-github-next-global-id", "1"))
        .and(body_partial_json(
            json!({ "variables": { "q": "is:pr review-requested:@me" } }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(3, nodes, None)))
        .expect(1)
        .mount(&server)
        .await;

    let r = gh.search_prs("is:pr review-requested:@me").await.unwrap();
    assert!(r.complete);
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
    assert!(!p.author_is_bot);
    assert_eq!(p.comments_count, 3);
    assert_eq!(p.labels[0].name, "bug");
    assert_eq!(p.created_at_ms, 1_789_891_200_000); // 2026-09-20T08:00:00Z
    assert_eq!(p.host_updated_at, "2026-09-24T10:11:12Z");
    let d = p.details.as_ref().unwrap();
    assert_eq!(d.review_decision, Some(ReviewDecision::ReviewRequired));
    assert_eq!(d.ci_state, Some(CiState::Failure));
    assert_eq!(d.head_sha.as_deref(), Some("abc123"));

    // Deleted author, merged, no review policy, no checks: real answers, not unknown.
    let p = &r.prs[1];
    assert_eq!(
        (p.author_login.as_deref(), p.state),
        (None, PrState::Merged)
    );
    let d = p.details.as_ref().unwrap();
    assert_eq!((d.review_decision, d.ci_state), (None, None));

    assert!(r.prs[2].author_is_bot);
}

#[tokio::test]
async fn unknown_enum_values_make_details_unknown() {
    let (server, gh) = setup().await;
    let nodes = vec![pr_node(1, json!({ "reviewDecision": "SOMETHING_NEW" }))];
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(1, nodes, None)))
        .mount(&server)
        .await;
    let r = gh.search_prs("q").await.unwrap();
    assert_eq!(r.prs[0].details, None);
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
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(2, nodes, None)))
        .mount(&server)
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Host);
    assert!(err.to_string().contains("repository ID"), "{err}");
}

#[tokio::test]
async fn follows_pages_and_marks_capped_results_incomplete() {
    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({ "variables": { "after": null } })))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            2,
            vec![pr_node(1, json!({}))],
            Some("c1"),
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({ "variables": { "after": "c1" } })))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            2,
            vec![pr_node(2, json!({}))],
            None,
        )))
        .expect(1)
        .mount(&server)
        .await;
    let r = gh.search_prs("q").await.unwrap();
    assert_eq!(r.prs.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2]);
    assert!(r.complete);

    // More matches than GitHub will return: never complete.
    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            1_500,
            vec![pr_node(1, json!({}))],
            None,
        )))
        .mount(&server)
        .await;
    let r = gh.search_prs("q").await.unwrap();
    assert!(!r.complete);
    assert_eq!(r.total, 1_500);
}

#[tokio::test]
async fn graphql_errors_are_failures_even_with_data() {
    let (server, gh) = setup().await;
    let mut body = page(1, vec![pr_node(1, json!({}))], None);
    body["errors"] = json!([ { "message": "Something went wrong\u{1b}[31m", "path": ["search"] } ]);
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Host);
    assert!(!err.to_string().contains('\u{1b}'), "host text is cleaned");
}

#[tokio::test]
async fn rate_limits_are_reported_with_the_wait_and_not_retried() {
    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("retry-after", "42")
                .set_body_json(json!({ "message": "You have exceeded a secondary rate limit." })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::RateLimited);
    assert!(matches!(
        err,
        ngt_core::Error::RateLimited {
            retry_after_secs: 42,
            ..
        }
    ));

    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "errors": [ { "type": "RATE_LIMITED", "message": "API rate limit exceeded" } ] }),
        ))
        .mount(&server)
        .await;
    assert_eq!(
        gh.search_prs("q").await.unwrap_err().code(),
        ErrorCode::RateLimited
    );
}

#[tokio::test]
async fn bad_tokens_and_sso_are_auth_errors() {
    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" })),
        )
        .mount(&server)
        .await;
    let err = gh.viewer().await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Auth);
    assert!(
        !format!("{err:?} {err}").contains(TOKEN),
        "the token never appears in errors"
    );

    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("x-github-sso", "required; url=https://example.test/sso"),
        )
        .mount(&server)
        .await;
    let err = gh.viewer().await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Auth);
    assert!(err.remediation().unwrap().contains("authorize"));
}

#[tokio::test]
async fn server_errors_are_retried_then_reported() {
    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(502))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            1,
            vec![pr_node(1, json!({}))],
            None,
        )))
        .mount(&server)
        .await;
    assert_eq!(gh.search_prs("q").await.unwrap().prs.len(), 1);

    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503))
        .expect(3) // one try plus two retries (fast pacing)
        .mount(&server)
        .await;
    assert_eq!(
        gh.search_prs("q").await.unwrap_err().code(),
        ErrorCode::Host
    );
}

#[tokio::test]
async fn redirects_are_never_followed() {
    let (server, gh) = setup().await;
    let target = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(307).insert_header("location", format!("{}/steal", target.uri())),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&target)
        .await;
    assert!(gh.viewer().await.is_err());
}

#[tokio::test]
async fn oversized_answers_are_errors_not_truncated() {
    let (server, gh) = setup().await;
    let huge = "x".repeat(17 * 1024 * 1024);
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(huge))
        .mount(&server)
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert!(err.to_string().contains("larger than"), "{err}");
}

#[tokio::test]
async fn viewer_reports_account_and_normalized_scopes() {
    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-oauth-scopes", "repo, read:org, gist")
                .set_body_json(
                    json!({ "data": { "viewer": { "login": "octocat", "databaseId": 583231 } } }),
                ),
        )
        .mount(&server)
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
    let server = MockServer::start().await;
    let client = Client::for_local_test(
        &format!("{}/graphql", server.uri()),
        SecretString::from(TOKEN.to_owned()),
        Pacing {
            min_gap: Duration::from_millis(100),
            ..fast()
        },
    )
    .unwrap();
    let gh = GitHub::new(client);
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "data": { "viewer": { "login": "o", "databaseId": 1 } } })),
        )
        .expect(2)
        .mount(&server)
        .await;
    let start = std::time::Instant::now();
    let (a, b) = tokio::join!(gh.viewer(), gh.viewer());
    assert!(a.is_ok() && b.is_ok());
    assert!(
        start.elapsed() >= Duration::from_millis(100),
        "{:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn graphql_rate_limits_use_the_reset_header() {
    let (server, gh) = setup().await;
    let reset = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 1_800;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-ratelimit-remaining", "0")
                .insert_header("x-ratelimit-reset", reset.to_string().as_str())
                .set_body_json(json!({ "errors": [ { "type": "RATE_LIMITED", "message": "API rate limit exceeded" } ] })),
        )
        .mount(&server)
        .await;
    let ngt_core::Error::RateLimited {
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
    Mock::given(method("POST"))
        .and(body_partial_json(json!({ "variables": { "after": null } })))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            2,
            vec![pr_node(1, json!({}))],
            Some("c1"),
        )))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({ "variables": { "after": "c1" } })))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            3,
            vec![pr_node(2, json!({}))],
            None,
        )))
        .mount(&server)
        .await;
    assert!(!gh.search_prs("q").await.unwrap().complete);

    // A PR repeats across pages: kept once, result incomplete.
    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({ "variables": { "after": null } })))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            2,
            vec![pr_node(1, json!({}))],
            Some("c1"),
        )))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({ "variables": { "after": "c1" } })))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            2,
            vec![pr_node(1, json!({}))],
            None,
        )))
        .mount(&server)
        .await;
    let r = gh.search_prs("q").await.unwrap();
    assert_eq!(r.prs.len(), 1);
    assert!(!r.complete);
}

#[tokio::test]
async fn a_page_of_long_bot_bodies_fits() {
    let (server, gh) = setup().await;
    let long = "x".repeat(60_000);
    let nodes: Vec<Value> = (1..=100)
        .map(|n| pr_node(n, json!({ "body": long })))
        .collect();
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(100, nodes, None)))
        .mount(&server)
        .await;
    assert_eq!(gh.search_prs("q").await.unwrap().prs.len(), 100);
}

#[tokio::test]
async fn ci_of_a_commit_other_than_the_head_is_unknown() {
    let (server, gh) = setup().await;
    let nodes = vec![pr_node(
        1,
        json!({
            "headRefOid": "new-head",
            "commits": { "nodes": [ { "commit": { "oid": "old-commit", "statusCheckRollup": { "state": "SUCCESS" } } } ] }
        }),
    )];
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(1, nodes, None)))
        .mount(&server)
        .await;
    assert_eq!(gh.search_prs("q").await.unwrap().prs[0].details, None);
}

#[tokio::test]
async fn a_missing_comment_count_fails_instead_of_reading_zero() {
    let (server, gh) = setup().await;
    let nodes = vec![pr_node(1, json!({ "comments": null }))];
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(1, nodes, None)))
        .mount(&server)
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
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "node": null },
            "errors": [{
                "type": "NOT_FOUND",
                "path": ["node"],
                "locations": [{ "line": 1, "column": 19 }],
                "message": "Could not resolve to a node with the global id of 'PR_x'."
            }]
        })))
        .expect(1) // not retried
        .mount(&server)
        .await;
    let err = gh.pr_detail("PR_x").await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::NotFound, "{err}");
}

/// NEX-40: a 429 without rate-limit headers is still a rate limit, with
/// GitHub's minimum wait of a minute.
#[tokio::test]
async fn a_bare_429_is_a_rate_limit_of_a_minute() {
    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429).set_body_string("slow down"))
        .mount(&server)
        .await;
    let err = gh.search_prs("q").await.unwrap_err();
    assert!(
        matches!(
            err,
            ngt_core::Error::RateLimited {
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
    Mock::given(method("POST"))
        .and(body_partial_json(json!({
            "variables": { "owner": "cli", "name": "cli", "number": 13788 }
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "data": { "repository": { "pullRequest": node } } })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let d = gh.pr_by_number("cli/cli", 13788).await.unwrap();
    assert_eq!(
        (d.pr.repo.full_name.as_str(), d.pr.number),
        ("cli/cli", 13788)
    );
}

/// A repo or PR that does not exist (answers as GitHub sends them).
#[tokio::test]
async fn a_missing_pr_by_number_is_not_found() {
    let (server, gh) = setup().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "repository": null },
            "errors": [{
                "type": "NOT_FOUND",
                "path": ["repository"],
                "locations": [{ "line": 2, "column": 3 }],
                "message": "Could not resolve to a Repository with the name 'cli/nope'."
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let err = gh.pr_by_number("cli/nope", 1).await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::NotFound, "{err}");
}
