//! A generated cache with many PRs, for the speed gates (NEX-12).
//!
//! Generated, not recorded: no private data, and the size is a parameter.
//! The shape follows real review queues: a few dozen repos, long titles,
//! some labels, every CI and review state, some unknown.

use std::path::Path;

use ngt_core::accounts;
use ngt_core::cache::{Cache, Label, Owner, PrDetails, PrRecord, RepoRecord, SectionFetch};
use ngt_core::session::Section;
use ngt_proto::{AccountId, CiState, Host, PrState, ReviewDecision};

pub const LOGIN: &str = "speed";

/// The fixture's account. `cli.rs` finds its cache file with it.
#[allow(dead_code)]
pub fn owner() -> Owner {
    Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: 4242,
        },
        login: LOGIN.into(),
        scopes: "read:org,repo".into(),
    }
}

fn pr(i: u64, now_ms: i64) -> PrRecord {
    let repo = i % 37;
    let ci = [
        Some(CiState::Success),
        Some(CiState::Failure),
        Some(CiState::Pending),
        None,
    ][(i % 4) as usize];
    let review = [
        Some(ReviewDecision::ReviewRequired),
        Some(ReviewDecision::Approved),
        Some(ReviewDecision::ChangesRequested),
        None,
    ][(i % 3) as usize];
    PrRecord {
        repo: RepoRecord {
            db_id: 1_000 + repo,
            node_id: format!("R_{repo}"),
            full_name: format!("example-org/service-{repo:02}"),
            is_private: i.is_multiple_of(2),
        },
        number: 10_000 + i,
        node_id: format!("PR_{i}"),
        title: format!("Refactor the session token refresh path so retries back off ({i})"),
        body: "Body text. ".repeat(40),
        author_login: Some(format!("author-{}", i % 53)),
        author_is_bot: i.is_multiple_of(29),
        state: PrState::Open,
        is_draft: i.is_multiple_of(11),
        labels: (0..(i % 3))
            .map(|n| Label {
                name: format!("area/{n}"),
                color: "ededed".into(),
            })
            .collect(),
        comments_count: i % 17,
        created_at_ms: now_ms - (i as i64) * 3_600_000,
        updated_at_ms: now_ms - (i as i64) * 60_000,
        host_updated_at: "2026-09-25T10:00:00Z".into(),
        // Every 10th PR has no details: the list shows "?" for it.
        details: (!i.is_multiple_of(10)).then(|| PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            my_review: None,
            review_decision: review,
            ci_state: ci,
            head_sha: Some(format!("{i:040x}")),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: Some(Some(ngt_core::review::Opinions {
                approved: 0,
                changes_requested: 0,
            })),
            size: None,
            mergeable: None,
        }),
    }
}

/// Write a cache with `n` PRs in the review queue under `cache_dir`, synced
/// just now, and make it the last account in `state_dir`.
pub fn write(cache_dir: &Path, state_dir: &Path, n: u64) {
    let owner = owner();
    let cache = Cache::open(cache_dir, &owner).unwrap();
    let now_ms = ngt_core::time::now_ms();
    let fetch = SectionFetch {
        section_key: Section::review_queue().key,
        started_ms: now_ms,
        finished_ms: now_ms,
        complete: true,
        total: n,
        prs: (0..n).map(|i| pr(i, now_ms)).collect(),
        hidden: None,
        read_all: true,
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(cache.record_section_fetch(fetch))
        .unwrap();
    accounts::remember(state_dir, &owner).unwrap();
}

/// An event store for the agent commands (NEX-62): one repo, `org/app`,
/// in the account marked as the last one. Only `cli.rs` uses it; the
/// other test binary compiles it too.
#[allow(dead_code)]
pub struct Events {
    pub cache: Cache,
    rt: tokio::runtime::Runtime,
}

#[allow(dead_code)]
impl Events {
    pub fn new(cache_dir: &Path, state_dir: &Path) -> Self {
        let owner = owner();
        let cache = Cache::open(cache_dir, &owner).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(cache.record_repo(repo(), ngt_core::time::now_ms()))
            .unwrap();
        rt.block_on(cache.mark_world(vec![7], ngt_core::time::now_ms()))
            .unwrap();
        accounts::remember(state_dir, &owner).unwrap();
        Self { cache, rt }
    }

    /// Store pushes to main by activity ID and host time (ms before now),
    /// as one sync at `now_ms` would. The retention runs too.
    pub fn store(&self, events: &[(u64, i64)], now_ms: i64) {
        let records = events
            .iter()
            .map(|(id, ago)| ngt_core::events::EventRecord {
                key: format!("activity:{id}"),
                repo_db_id: 7,
                kind: "push".into(),
                git_ref: "refs/heads/main".into(),
                before_oid: Some(format!("{:040x}", id * 2)),
                after_oid: Some(format!("{:040x}", id * 2 + 1)),
                actor_login: Some("lena".into()),
                actor_db_id: Some(3),
                occurred_at: format!("host time {id}"),
                occurred_at_ms: ngt_core::time::now_ms() - ago,
            })
            .collect();
        self.rt
            .block_on(self.cache.record_repo_events(
                ngt_core::events::RepoEvents {
                    repo_db_id: 7,
                    events: records,
                    etag: None,
                    complete_since_ms: Some(0),
                    not_modified: false,
                    older_cursor: None,
                },
                now_ms,
                now_ms,
            ))
            .unwrap();
    }
}

#[allow(dead_code)]
fn repo() -> RepoRecord {
    RepoRecord {
        db_id: 7,
        node_id: "R_7".into(),
        full_name: "org/app".into(),
        is_private: false,
    }
}

#[allow(dead_code)]
impl Events {
    /// Store a PR detail from a real answer (a `pullRequest` by owner,
    /// name and number, or a `node` by ID), read now (NEX-101).
    pub fn store_detail(&self, answer: &str) {
        let v: serde_json::Value = serde_json::from_str(answer).unwrap();
        let data: ngt_github::detail::DetailData = if v["data"].get("node").is_some() {
            serde_json::from_value(v["data"].clone()).unwrap()
        } else {
            serde_json::from_value::<ngt_github::detail::ByNumberData>(v["data"].clone())
                .unwrap()
                .into()
        };
        let (detail, _) = ngt_github::detail::to_record(&Host::github_com(), data).unwrap();
        self.rt
            .block_on(
                self.cache
                    .record_pr_detail(ngt_core::time::now_ms(), detail),
            )
            .unwrap();
    }
}
