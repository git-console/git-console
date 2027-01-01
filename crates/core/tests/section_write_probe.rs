//! Cache write timing, without host reads. Run alone in an optimized build.

use std::path::PathBuf;
use std::time::Instant;

use gic_core::cache::{Cache, Label, Owner, PrDetails, PrRecord, RepoRecord, SectionFetch, Size};
use gic_proto::{AccountId, AuthorKind, CiState, Host, Mergeable, PrState};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn row(n: u64) -> PrRecord {
    PrRecord {
        repo: RepoRecord {
            db_id: 1,
            node_id: "R_1".into(),
            full_name: "example/project".into(),
            is_private: false,
        },
        number: n,
        node_id: format!("PR_{n}"),
        title: "Update the parser".into(),
        body: "A stored description.\n".repeat(100),
        body_known: true,
        labels_known: true,
        author_login: Some("octocat".into()),
        author_kind: AuthorKind::User,
        author_association: None,
        state: PrState::Open,
        is_draft: false,
        labels: vec![Label {
            name: "bug".into(),
            color: "d73a4a".into(),
        }],
        labels_whole: true,
        comments_count: 2,
        created_at_ms: 1_000,
        updated_at_ms: 10,
        host_updated_at: "2026-09-24T10:00:00Z".into(),
        details: Some(PrDetails {
            review_decision: None,
            review_known: true,
            ci_state: Some(CiState::Failure),
            ci_known: true,
            head_at_ms: None,
            head_sha: Some("a".repeat(40)),
            base_ref: Some("main".into()),
            head_ref: Some(format!("feature-{n}")),
            my_review: None,
            stack: Some(None),
            read_by_viewer: Some(Some(false)),
            opinions: None,
            size: Some(Some(Size {
                additions: 12,
                deletions: 3,
                changed_files: 2,
            })),
            mergeable: Some(Some(Mergeable::Mergeable)),
            auto_merge: None,
        }),
    }
}

fn fetch(started: i64, prs: Vec<PrRecord>) -> SectionFetch {
    SectionFetch {
        section_key: "s".into(),
        started_ms: started,
        finished_ms: started,
        complete: true,
        total: prs.len() as u64,
        prs,
        hidden: None,
        read_all: true,
    }
}

#[tokio::test]
#[ignore = "write timing probe; run alone with --nocapture"]
async fn storing_pages_and_finishing_two_thousand_prs() {
    let dir = Scratch(
        std::env::temp_dir().join(format!("gic-section-write-probe-{}", std::process::id())),
    );
    let cache = Cache::open(
        &dir.0,
        &Owner {
            account: AccountId {
                host: Host::github_com(),
                user_db_id: 1,
            },
            login: "probe".into(),
            scopes: "repo".into(),
        },
    )
    .unwrap();
    let rows: Vec<_> = (1..=2000).map(row).collect();
    cache
        .record_section_fetch(fetch(100, rows.clone()))
        .await
        .unwrap();
    for round in 1..=7 {
        let started = 100 + round;
        let start = Instant::now();
        for page in rows.chunks(100) {
            cache
                .record_section_page("s".into(), started, page.to_vec())
                .await
                .unwrap();
        }
        let paged = start.elapsed();
        let finish = Instant::now();
        cache
            .record_section_fetch(fetch(started, rows.clone()))
            .await
            .unwrap();
        eprintln!(
            "page-write-probe round={round} pages_us={} final_us={} total_us={}",
            paged.as_micros(),
            finish.elapsed().as_micros(),
            start.elapsed().as_micros()
        );
    }
    assert_eq!(
        cache.section("s".into(), 2000).await.unwrap().prs.len(),
        2000
    );
}
