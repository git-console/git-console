//! Tests for the cache. Each one guards a data-accuracy rule from the spec
//! (`docs/specs/cache-schema.md`) or AGENTS.md.

use std::path::PathBuf;
use std::time::Instant;

use ngt_proto::{AccountId, CiState, Host, PrId, PrState, ReviewDecision};
use rusqlite::Connection;

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("ngt-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        Self(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn owner(user: u64, scopes: &str) -> Owner {
    Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: user,
        },
        login: format!("user{user}"),
        scopes: scopes.into(),
    }
}

fn pr(repo: u64, number: u64, title: &str, updated: i64) -> PrRecord {
    PrRecord {
        repo: RepoRecord {
            db_id: repo,
            node_id: format!("R_{repo}"),
            full_name: format!("org/repo{repo}"),
            is_private: false,
        },
        number,
        node_id: format!("PR_{repo}_{number}"),
        title: title.into(),
        body: format!("body of {title}"),
        author_login: Some("octocat".into()),
        author_is_bot: false,
        state: PrState::Open,
        is_draft: false,
        labels: vec![Label {
            name: "bug".into(),
            color: "d73a4a".into(),
        }],
        comments_count: 2,
        created_at_ms: 1_000,
        updated_at_ms: updated,
        host_updated_at: "2026-09-24T10:00:00Z".into(),
        details: None,
    }
}

fn fetch(key: &str, started: i64, complete: bool, prs: Vec<PrRecord>) -> SectionFetch {
    SectionFetch {
        section_key: key.into(),
        started_ms: started,
        complete,
        prs,
    }
}

fn id(repo: u64, number: u64) -> PrId {
    PrId {
        host: Host::github_com(),
        repo_db_id: repo,
        number,
    }
}

async fn keys(cache: &Cache, section: &str) -> Vec<(u64, u64)> {
    cache
        .list_section(section.into(), 100)
        .await
        .unwrap()
        .into_iter()
        .map(|s| (s.id.repo_db_id, s.id.number))
        .collect()
}

#[tokio::test]
async fn stores_and_reads_back_exactly() {
    let dir = Dir::new("roundtrip");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let mut record = pr(10, 7, "Fix flaky test", 5_000);
    record.details = Some(PrDetails {
        review_decision: Some(ReviewDecision::ChangesRequested),
        ci_state: Some(CiState::Failure),
        head_sha: Some("abc123".into()),
    });
    cache
        .record_section_fetch(fetch("s", 100, true, vec![record.clone()]), 200)
        .await
        .unwrap();

    let view = cache.get_pr(id(10, 7)).await.unwrap().unwrap();
    let s = &view.summary;
    assert_eq!(s.id.to_string(), "pr:gh:10:7");
    assert_eq!(s.pr_ref.to_string(), "org/repo10#7");
    assert_eq!(s.title, record.title);
    assert_eq!(view.body, record.body);
    assert_eq!(s.author_login, record.author_login);
    assert_eq!(s.state, PrState::Open);
    assert_eq!(s.labels, record.labels);
    assert_eq!(s.comments_count, 2);
    assert_eq!(
        (s.created_at_ms, s.updated_at_ms, s.fetched_at_ms),
        (1_000, 5_000, 200)
    );
    let d = s.details.as_ref().unwrap();
    assert_eq!(d.review_decision, Some(ReviewDecision::ChangesRequested));
    assert_eq!(d.ci_state, Some(CiState::Failure));
    assert_eq!(d.fetched_at_ms, 200);
}

#[tokio::test]
async fn unknown_details_stay_unknown_and_old_details_keep_their_age() {
    let dir = Dir::new("details");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();

    // Never fetched: no details, not "none".
    cache
        .record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "a", 10)]), 100)
        .await
        .unwrap();
    assert_eq!(
        cache
            .get_pr(id(1, 1))
            .await
            .unwrap()
            .unwrap()
            .summary
            .details,
        None
    );

    // Fetched: a dated answer.
    let mut with = pr(1, 1, "a", 10);
    with.details = Some(PrDetails {
        review_decision: Some(ReviewDecision::Approved),
        ci_state: Some(CiState::Success),
        head_sha: Some("s1".into()),
    });
    cache
        .record_section_fetch(fetch("s", 150, true, vec![with]), 200)
        .await
        .unwrap();

    // A later response without details keeps the old answer and its old time.
    cache
        .record_section_fetch(fetch("s", 250, true, vec![pr(1, 1, "a", 20)]), 300)
        .await
        .unwrap();
    let s = cache.get_pr(id(1, 1)).await.unwrap().unwrap().summary;
    assert_eq!(s.fetched_at_ms, 300);
    let d = s.details.unwrap();
    assert_eq!(d.review_decision, Some(ReviewDecision::Approved));
    assert_eq!(d.ci_state, Some(CiState::Success));
    assert_eq!(d.head_sha.as_deref(), Some("s1"));
    assert_eq!(d.fetched_at_ms, 200);

    // "No checks" is a real answer, different from unknown.
    let mut none = pr(1, 1, "a", 30);
    none.details = Some(PrDetails {
        review_decision: None,
        ci_state: None,
        head_sha: Some("s2".into()),
    });
    cache
        .record_section_fetch(fetch("s", 350, true, vec![none]), 400)
        .await
        .unwrap();
    let d = cache
        .get_pr(id(1, 1))
        .await
        .unwrap()
        .unwrap()
        .summary
        .details
        .unwrap();
    assert_eq!(
        (d.ci_state, d.review_decision, d.fetched_at_ms),
        (None, None, 400)
    );
}

#[tokio::test]
async fn an_older_response_never_overwrites_newer_data() {
    let dir = Dir::new("older");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "new title", 2_000)]), 100)
        .await
        .unwrap();
    let r = cache
        .record_section_fetch(
            fetch("s", 100, true, vec![pr(1, 1, "old title", 1_000)]),
            200,
        )
        .await
        .unwrap();
    assert_eq!(r.skipped_older, 1);
    let s = cache.get_pr(id(1, 1)).await.unwrap().unwrap().summary;
    assert_eq!((s.title.as_str(), s.updated_at_ms), ("new title", 2_000));
    // It is still a member: the host still lists it.
    assert_eq!(keys(&cache, "s").await, vec![(1, 1)]);
}

#[tokio::test]
async fn a_partial_fetch_never_removes_members() {
    let dir = Dir::new("partial");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(
            fetch("s", 0, true, vec![pr(1, 1, "a", 10), pr(1, 2, "b", 20)]),
            100,
        )
        .await
        .unwrap();

    // Page one only: #2 is missing but must stay.
    let r = cache
        .record_section_fetch(fetch("s", 150, false, vec![pr(1, 1, "a", 10)]), 200)
        .await
        .unwrap();
    assert_eq!(r.members_removed, 0);
    assert_eq!(keys(&cache, "s").await, vec![(1, 2), (1, 1)]);

    // A complete fetch without #2 removes it from the section, not the PR row.
    let r = cache
        .record_section_fetch(fetch("s", 250, true, vec![pr(1, 1, "a", 10)]), 300)
        .await
        .unwrap();
    assert_eq!(r.members_removed, 1);
    assert_eq!(keys(&cache, "s").await, vec![(1, 1)]);
    assert!(cache.get_pr(id(1, 2)).await.unwrap().is_some());
}

#[tokio::test]
async fn sections_are_independent() {
    let dir = Dir::new("sections");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("a", 0, true, vec![pr(1, 1, "x", 10)]), 100)
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("b", 0, true, vec![]), 100)
        .await
        .unwrap();
    assert_eq!(keys(&cache, "a").await, vec![(1, 1)]);
    assert!(keys(&cache, "b").await.is_empty());
}

#[tokio::test]
async fn a_failed_write_changes_nothing() {
    let dir = Dir::new("atomic");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "a", 10)]), 100)
        .await
        .unwrap();

    // The second record breaks a schema rule (number must be positive), so
    // the whole fetch is rejected, including the first, valid record and the
    // member removal.
    let bad = fetch(
        "s",
        150,
        true,
        vec![pr(1, 3, "c", 30), pr(1, 0, "zero", 40)],
    );
    let err = cache.record_section_fetch(bad, 200).await.unwrap_err();
    assert_eq!(err.code(), crate::ErrorCode::Cache);
    assert_eq!(keys(&cache, "s").await, vec![(1, 1)]);
    assert!(cache.get_pr(id(1, 3)).await.unwrap().is_none());
}

#[tokio::test]
async fn full_text_index_follows_title_changes_only() {
    let dir = Dir::new("fts");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "flaky login", 10)]), 100)
        .await
        .unwrap();
    let count = |q: &'static str| {
        let c = cache.clone();
        async move {
            c.call(move |conn: &mut Connection| {
                let n: i64 = conn
                    .query_row(
                        "SELECT count(*) FROM pr_fts WHERE pr_fts MATCH ?1",
                        [q],
                        |r| r.get(0),
                    )
                    .map_err(|e| crate::Error::cache("fts", e))?;
                conn.execute("INSERT INTO pr_fts (pr_fts) VALUES ('integrity-check')", [])
                    .map_err(|e| crate::Error::cache("fts integrity", e))?;
                Ok(n)
            })
            .await
            .unwrap()
        }
    };
    assert_eq!(count("flaky").await, 1);
    assert_eq!(count("fla*").await, 1);
    // Same title, newer update: index stays consistent.
    cache
        .record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "flaky login", 20)]), 100)
        .await
        .unwrap();
    assert_eq!(count("flaky").await, 1);
    // New title: old words gone, new words found.
    cache
        .record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "login race", 30)]), 100)
        .await
        .unwrap();
    assert_eq!(count("flaky").await, 0);
    assert_eq!(count("race").await, 1);
}

#[tokio::test]
async fn retention_keeps_members_and_recently_opened() {
    let dir = Dir::new("retention");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let day = 24 * 60 * 60 * 1000;
    // Three PRs fetched at day 0; the section then keeps only #1.
    cache
        .record_section_fetch(
            fetch(
                "s",
                0,
                true,
                vec![pr(1, 1, "a", 1), pr(1, 2, "b", 2), pr(1, 3, "c", 3)],
            ),
            0,
        )
        .await
        .unwrap();
    cache
        .record_section_fetch(fetch("s", 1, true, vec![pr(1, 1, "a", 1)]), 1)
        .await
        .unwrap();
    cache.mark_opened(id(1, 2), 20 * day).await.unwrap();

    assert_eq!(
        cache.prune(29 * day).await.unwrap(),
        0,
        "nothing is old enough yet"
    );
    assert_eq!(cache.prune(31 * day).await.unwrap(), 1, "only #3 expires");
    assert!(
        cache.get_pr(id(1, 1)).await.unwrap().is_some(),
        "member stays"
    );
    assert!(
        cache.get_pr(id(1, 2)).await.unwrap().is_some(),
        "opened recently"
    );
    assert!(cache.get_pr(id(1, 3)).await.unwrap().is_none());
}

#[tokio::test]
async fn accounts_never_see_each_other() {
    let dir = Dir::new("accounts");
    let work = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    let home = Cache::open(&dir.0, &owner(2, "repo")).unwrap();
    assert_ne!(work.path(), home.path());
    work.record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "private", 10)]), 100)
        .await
        .unwrap();
    assert!(keys(&home, "s").await.is_empty());
    assert!(home.get_pr(id(1, 1)).await.unwrap().is_none());
}

#[tokio::test]
async fn a_scope_change_clears_the_cache_and_a_login_rename_does_not() {
    let dir = Dir::new("scopes");
    {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        c.record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "a", 10)]), 100)
            .await
            .unwrap();
    }
    let mut renamed = owner(1, "repo");
    renamed.login = "new-login".into();
    {
        let c = Cache::open(&dir.0, &renamed).unwrap();
        assert_eq!(keys(&c, "s").await, vec![(1, 1)], "a rename keeps data");
    }
    let c = Cache::open(&dir.0, &owner(1, "read:org,repo")).unwrap();
    assert!(
        keys(&c, "s").await.is_empty(),
        "new scopes see different data"
    );
}

#[tokio::test]
async fn an_incompatible_cache_is_rebuilt() {
    let dir = Dir::new("rebuild");
    let path = {
        let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        c.record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "a", 10)]), 100)
            .await
            .unwrap();
        c.path().to_owned()
    };
    // Simulate a cache written by another version.
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE meta SET value = 'other' WHERE key = 'cache_version'",
        [],
    )
    .unwrap();
    drop(conn);
    let c = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    assert!(keys(&c, "s").await.is_empty());
    // A future schema (more steps than we know) is rebuilt too.
    drop(c);
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();
    drop(conn);
    assert!(Cache::open(&dir.0, &owner(1, "repo")).is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn database_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("perm");
    let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
    cache
        .record_section_fetch(fetch("s", 0, true, vec![pr(1, 1, "a", 10)]), 100)
        .await
        .unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let db = cache.path().to_owned();
    assert_eq!(mode(&db), 0o600);
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{suffix}", db.display()));
        assert!(side.exists(), "{suffix} exists in WAL mode");
        assert_eq!(mode(&side), 0o600, "{suffix}");
    }
    assert_eq!(mode(db.parent().unwrap()), 0o700);
}

#[tokio::test]
async fn opening_and_listing_two_thousand_prs_is_fast() {
    let dir = Dir::new("perf");
    {
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let prs: Vec<PrRecord> = (1..=2_000)
            .map(|n| pr(1 + n % 40, n, "title", n as i64))
            .collect();
        cache
            .record_section_fetch(fetch("s", 0, true, prs), 100)
            .await
            .unwrap();
    }
    let mut times = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let cache = Cache::open(&dir.0, &owner(1, "repo")).unwrap();
        let rows = cache.list_section("s".into(), 50).await.unwrap();
        times.push(start.elapsed());
        assert_eq!(rows.len(), 50);
        assert_eq!(rows[0].id.number, 2_000, "newest update first");
    }
    times.sort();
    let median = times[2];
    assert!(
        median.as_millis() < 10,
        "open + first 50 rows took {median:?}"
    );
}
