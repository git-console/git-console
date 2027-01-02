//! A generated cache with many PRs, for the speed gates (NEX-12).
//!
//! Generated, not recorded: no private data, and the size is a parameter.
//! The shape follows real review queues: a few dozen repos, long titles,
//! some labels, every CI and review state, some unknown.

#[allow(dead_code)]
pub mod hostile;

use std::path::Path;

use gic_core::accounts;
use gic_core::cache::{Cache, Label, Owner, PrDetails, PrRecord, RepoRecord, SectionFetch};
use gic_core::session::Section;
use gic_proto::{AccountId, CiState, Host, PrState, ReviewDecision};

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
        body_known: true,
        labels_known: true,
        author_login: Some(format!("author-{}", i % 53)),
        author_kind: if i.is_multiple_of(29) {
            gic_proto::AuthorKind::Bot
        } else {
            gic_proto::AuthorKind::User
        },
        author_association: None,
        state: PrState::Open,
        is_draft: i.is_multiple_of(11),
        labels: (0..(i % 3))
            .map(|n| Label {
                name: format!("area/{n}"),
                color: "ededed".into(),
            })
            .collect(),
        labels_whole: true,
        comments_count: i % 17,
        created_at_ms: now_ms - (i as i64) * 3_600_000,
        updated_at_ms: now_ms - (i as i64) * 60_000,
        host_updated_at: "2026-09-25T10:00:00Z".into(),
        // Every 10th PR has no details: the list shows "?" for it.
        details: (!i.is_multiple_of(10)).then(|| PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: review,
            ci_state: ci,
            head_sha: Some(format!("{i:040x}")),
            ci_known: true,
            head_at_ms: None,
            review_known: true,
            opinions: Some(Some(gic_core::review::Opinions {
                approved: 0,
                changes_requested: 0,
                bots: None,
            })),
            size: None,
            mergeable: None,
            auto_merge: None,
        }),
    }
}

/// Write a cache with `n` PRs in the review queue under `cache_dir`, synced
/// just now, and make it the last account in `state_dir`.
pub fn write(cache_dir: &Path, state_dir: &Path, n: u64) {
    let now_ms = gic_core::time::now_ms();
    record(
        cache_dir,
        state_dir,
        (0..n).map(|i| pr(i, now_ms)).collect(),
        now_ms,
    );
}

/// Write a cache whose review queue holds one PR with `title` and
/// `body`, as `write` does (NEX-240).
#[allow(dead_code)]
pub fn write_one(cache_dir: &Path, state_dir: &Path, title: &str, body: &str) {
    let now_ms = gic_core::time::now_ms();
    let mut one = pr(1, now_ms);
    one.title = title.into();
    one.body = body.into();
    record(cache_dir, state_dir, vec![one], now_ms);
}

fn record(cache_dir: &Path, state_dir: &Path, prs: Vec<PrRecord>, now_ms: i64) {
    let owner = owner();
    let cache = Cache::open(cache_dir, &owner).unwrap();
    let fetch = SectionFetch {
        section_key: Section::review_queue().key,
        started_ms: now_ms,
        finished_ms: now_ms,
        complete: true,
        total: prs.len() as u64,
        prs,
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

/// A cache whose review queue holds one PR, `example-org/service-01#10001`,
/// and whose activity holds a force push to it (NEX-314): from `before`
/// to the PR's head. Returns `(before, after)`.
#[allow(dead_code)]
pub fn write_force_push(cache_dir: &Path, state_dir: &Path) -> (String, String) {
    let now_ms = gic_core::time::now_ms();
    let mut one = pr(1, now_ms);
    // The force push is to the PR's own head branch.
    one.details.as_mut().unwrap().head_ref = Some("fix-race".into());
    let repo_db_id = one.repo.db_id;
    let after = one.details.as_ref().unwrap().head_sha.clone().unwrap();
    let before = "ab".repeat(20);
    record(cache_dir, state_dir, vec![one], now_ms);
    let cache = Cache::open(cache_dir, &owner()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(cache.mark_world(vec![repo_db_id], now_ms))
        .unwrap();
    let event = gic_core::events::EventRecord {
        key: "activity:1".into(),
        repo_db_id,
        kind: "force_push".into(),
        git_ref: "refs/heads/fix-race".into(),
        before_oid: Some(before.clone()),
        after_oid: Some(after.clone()),
        actor_login: Some("lena".into()),
        actor_db_id: Some(3),
        actor_kind: gic_proto::AuthorKind::Unknown,
        occurred_at: "host time 1".into(),
        occurred_at_ms: now_ms - 60_000,
    };
    rt.block_on(cache.record_repo_events(
        gic_core::events::RepoEvents {
            repo_db_id,
            events: vec![event],
            etag: None,
            complete_since_ms: Some(0),
            not_modified: false,
            older_cursor: None,
        },
        now_ms,
    ))
    .unwrap();
    (before, after)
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
        rt.block_on(cache.record_repo(repo(), gic_core::time::now_ms()))
            .unwrap();
        rt.block_on(cache.mark_world(vec![7], gic_core::time::now_ms()))
            .unwrap();
        accounts::remember(state_dir, &owner).unwrap();
        Self { cache, rt }
    }

    /// Store that a world sync of `config` did not find `name` at `at_ms`
    /// (NEX-312).
    pub fn not_found(&self, config: &[&str], name: &str, at_ms: i64) {
        let config = config.iter().map(|c| (*c).to_owned()).collect();
        self.rt
            .block_on(self.cache.record_config_lookups(
                config,
                vec![],
                vec![(name.to_owned(), at_ms)],
            ))
            .unwrap();
    }

    /// Store pushes to main by activity ID and host time (ms before `now_ms`),
    /// as one sync at `now_ms` would.
    pub fn store(&self, events: &[(u64, i64)], now_ms: i64) {
        let records = events
            .iter()
            .map(|(id, ago)| gic_core::events::EventRecord {
                key: format!("activity:{id}"),
                repo_db_id: 7,
                kind: "push".into(),
                git_ref: "refs/heads/main".into(),
                before_oid: Some(format!("{:040x}", id * 2)),
                after_oid: Some(format!("{:040x}", id * 2 + 1)),
                actor_login: Some("lena".into()),
                actor_db_id: Some(3),
                actor_kind: gic_proto::AuthorKind::Unknown,
                occurred_at: format!("host time {id}"),
                occurred_at_ms: now_ms - ago,
            })
            .collect();
        self.store_events(records, now_ms);
    }

    /// The daily prune at `now_ms`, with the events' retention.
    pub fn prune(&self, now_ms: i64) {
        self.rt.block_on(self.cache.prune(now_ms, vec![])).unwrap();
    }

    /// Store `events` of `org/app`, as one sync at `now_ms` would.
    pub fn store_events(&self, events: Vec<gic_core::events::EventRecord>, now_ms: i64) {
        self.rt
            .block_on(self.cache.record_repo_events(
                gic_core::events::RepoEvents {
                    repo_db_id: 7,
                    events,
                    etag: None,
                    complete_since_ms: Some(0),
                    not_modified: false,
                    older_cursor: None,
                },
                now_ms,
            ))
            .unwrap();
    }
}

#[allow(dead_code)]
impl Events {
    /// Pushes 1, 2 and 3 (1, 2 and 3 hours ago) landed one commit each,
    /// numbered 3, 2 and 1 on the chain; v1.0.0 holds the oldest and was
    /// published 30 minutes after it landed (NEX-313). Returns when v1.0.0
    /// was published.
    /// Run a cache future to its end, for a test's own read.
    pub fn rt_block<T>(&self, f: impl std::future::Future<Output = T>) -> T {
        self.rt.block_on(f)
    }

    pub fn store_released(&self, now_ms: i64) -> i64 {
        self.store_released_with_links(now_ms, [1, 2, 3].map(gic_core::landed::PrLink::Pr))
    }

    pub fn store_released_with_links(
        &self,
        now_ms: i64,
        links: [gic_core::landed::PrLink; 3],
    ) -> i64 {
        self.store_releases(now_ms, links, false)
    }

    /// `store_released`, and a later release `v1.1.0` that holds the two
    /// newer landings (#614): PR 1 closes `org/app#10` and
    /// `other/lib#4`, PR 2 closes none, both read whole; PR 3's links
    /// are not read. `v1.0.0` holds the chain's lowest commit, so
    /// `v1.1.0`'s list is whole. Returns `v1.0.0`'s publish time.
    pub fn store_released_with_fixes(&self, now_ms: i64) -> i64 {
        self.store_releases(now_ms, [1, 2, 3].map(gic_core::landed::PrLink::Pr), true)
    }

    fn store_releases(
        &self,
        now_ms: i64,
        links: [gic_core::landed::PrLink; 3],
        fixes: bool,
    ) -> i64 {
        use gic_core::landed::{
            ChainUpdate, ClosesRead, EventState, Frontier, LandedCommit, PrCloses, ReleasesRead,
            RepoLanded, StoredTag, Tag, TagSource,
        };
        const HOUR: i64 = 3_600_000;
        self.store(&[(1, HOUR), (2, 2 * HOUR), (3, 3 * HOUR)], now_ms);
        let oid = |id: u64| format!("{:040x}", id * 2 + 1);
        let published = now_ms - 3 * HOUR + HOUR / 2;
        let mut tags = vec![StoredTag {
            tag: Tag {
                name: "v1.0.0".into(),
                commit_oid: oid(3),
                at_ms: published,
                prerelease: false,
                latest: false,
            },
            moving: false,
            base_seq: Some(1),
            branch_point: None,
        }];
        let mut closes = ClosesRead::default();
        if fixes {
            tags.insert(
                0,
                StoredTag {
                    tag: Tag {
                        name: "v1.1.0".into(),
                        commit_oid: oid(1),
                        at_ms: now_ms - HOUR / 2,
                        prerelease: false,
                        latest: false,
                    },
                    moving: false,
                    base_seq: Some(3),
                    branch_point: None,
                },
            );
            let read = |number: u64, issues: &[(&str, u64)]| PrCloses {
                number,
                updated_ms: now_ms - HOUR,
                issues: issues.iter().map(|(r, n)| ((*r).to_owned(), *n)).collect(),
                more: false,
            };
            closes.reads = vec![read(1, &[("org/app", 10), ("other/lib", 4)]), read(2, &[])];
        }
        let landed = RepoLanded {
            links: Vec::new(),
            missed: Default::default(),
            repo_db_id: 7,
            branch: Some("main".into()),
            commits: (1..=3)
                .map(|id| LandedCommit {
                    oid: oid(id),
                    event_key: format!("activity:{id}"),
                    position: 0,
                    headline: format!("Change {id}"),
                    author_login: Some("lena".into()),
                    pr: links[(id - 1) as usize],
                    pr_facts: None,
                    reverts: gic_core::landed::RevertRead::None,
                })
                .collect(),
            events: (1..=3)
                .map(|id| (format!("activity:{id}"), EventState::Done))
                .collect(),
            runs: Vec::new(),
            push: None,
            queue: None,
            runs_full: false,
            chain: Some(ChainUpdate {
                reset: false,
                cut_above: None,
                rows: (1..=3).map(|id| (oid(id), 4 - id as i64)).collect(),
            }),
            releases: Some(ReleasesRead::Read {
                bare: None,
                source: TagSource::Releases,
                tags,
                complete_from_ms: 0,
                only_prereleases: false,
            }),
            frontier: Frontier::Keep,
            chain_below: None,
            reverts: Default::default(),
            sizes: Vec::new(),
            closes,
            run_facts: Default::default(),
            rollups: Default::default(),
            tip: Default::default(),
        };
        self.rt
            .block_on(self.cache.record_landed(landed, now_ms, now_ms))
            .unwrap();
        published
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
    /// Open PRs on cli/cli's trunk in the review queue, at the heads of a
    /// real file-list answer (NEX-173), with those lists: #13017 (195
    /// files, cut at 100), #14564 and #11569. Titles are made up. A made-up
    /// #1 changes one file of #14564 and one of its own; its CI fails
    /// (#881). The CI of the others is not read.
    pub fn store_overlap(&self) {
        let now = gic_core::time::now_ms();
        let mut lists = gic_github::file_lists::from_answer(
            include_str!("../../../github/tests/fixtures/file_lists_cli.json"),
            now,
        )
        .unwrap();
        let shared = lists[1].1.files[0].clone();
        let mut own = shared.clone();
        own.path = "docs/attachments.md".into();
        lists.push((
            "PR_made_up_1".into(),
            gic_core::files::FileList {
                head_oid: "1".repeat(40),
                base_ref: "trunk".into(),
                files: vec![shared, own],
                total: 2,
                fetched_at_ms: now,
            },
        ));
        let numbers = [13017, 14564, 11569, 1];
        let prs = lists
            .iter()
            .zip(numbers)
            .map(|((node, list), number)| PrRecord {
                repo: RepoRecord {
                    db_id: 212_613_049,
                    node_id: "MDEwOlJlcG9zaXRvcnkyMTI2MTMwNDk=".into(),
                    full_name: "cli/cli".into(),
                    is_private: false,
                },
                number,
                node_id: node.clone(),
                title: format!("Change {number}"),
                body: String::new(),
                body_known: true,
                labels_known: true,
                author_login: Some("lena".into()),
                author_kind: gic_proto::AuthorKind::User,
                author_association: None,
                state: PrState::Open,
                is_draft: false,
                labels: vec![],
                labels_whole: true,
                comments_count: 0,
                created_at_ms: now - 3_600_000,
                updated_at_ms: now - number as i64,
                host_updated_at: "2026-10-06T10:00:00Z".into(),
                details: Some(PrDetails {
                    stack: None,
                    read_by_viewer: None,
                    base_ref: Some("trunk".into()),
                    head_ref: None,
                    my_review: None,
                    review_decision: None,
                    // #881: the made-up #1 fails; the others' CI is not read.
                    ci_state: (number == 1).then_some(gic_proto::CiState::Failure),
                    head_sha: Some(list.head_oid.clone()),
                    ci_known: number == 1,
                    head_at_ms: None,
                    review_known: false,
                    opinions: None,
                    size: None,
                    mergeable: Some(Some(if number == 1 {
                        gic_proto::Mergeable::Conflicting
                    } else {
                        gic_proto::Mergeable::Mergeable
                    })),
                    auto_merge: None,
                }),
            })
            .collect::<Vec<_>>();
        let fetch = SectionFetch {
            section_key: Section::review_queue().key,
            started_ms: now,
            finished_ms: now,
            complete: true,
            total: prs.len() as u64,
            prs,
            hidden: None,
            read_all: true,
        };
        self.rt
            .block_on(self.cache.record_section_fetch(fetch))
            .unwrap();
        self.rt.block_on(self.cache.record_pr_files(lists)).unwrap();
    }

    /// My open PRs, as `next`'s author search stored them (NEX-236): an
    /// agent's branch (`copilot/…`, CI failing, head 3 days old), mine
    /// (`claude/…`, CI passing, approved) and one from a fork (branch
    /// not known). Titles are made up.
    pub fn store_mine(&self) {
        let now = gic_core::time::now_ms();
        let day = 86_400_000;
        let row = |number: u64, head_ref: Option<&str>, ci, review, head_at_ms| PrRecord {
            repo: repo(),
            number,
            node_id: format!("PR_mine_{number}"),
            title: format!("Agent change {number}"),
            body: String::new(),
            body_known: true,
            labels_known: true,
            author_login: Some(LOGIN.into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: number == 3,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: now - 5 * day,
            updated_at_ms: now - number as i64 * 60_000,
            host_updated_at: "2026-10-24T10:00:00Z".into(),
            details: Some(PrDetails {
                stack: None,
                read_by_viewer: Some(Some(true)),
                base_ref: Some("main".into()),
                head_ref: head_ref.map(str::to_owned),
                my_review: None,
                review_decision: review,
                ci_state: ci,
                head_sha: Some(format!("{number:040x}")),
                ci_known: true,
                head_at_ms,
                review_known: true,
                opinions: Some(Some(gic_core::review::Opinions {
                    approved: u64::from(review == Some(ReviewDecision::Approved)),
                    changes_requested: 0,
                    bots: None,
                })),
                size: None,
                mergeable: Some(Some(gic_proto::Mergeable::Mergeable)),
                auto_merge: None,
            }),
        };
        let prs = vec![
            row(
                1,
                Some("copilot/fix-login"),
                Some(CiState::Failure),
                Some(ReviewDecision::ReviewRequired),
                Some(now - 3 * day),
            ),
            row(
                2,
                Some("claude/retry-sync"),
                Some(CiState::Success),
                Some(ReviewDecision::Approved),
                Some(now - day),
            ),
            row(3, None, None, None, None),
        ];
        let fetch = SectionFetch {
            section_key: gic_core::next::Source::Mine.section().key,
            started_ms: now,
            finished_ms: now,
            complete: true,
            total: prs.len() as u64,
            prs,
            hidden: None,
            read_all: true,
        };
        self.rt
            .block_on(self.cache.record_section_fetch(fetch))
            .unwrap();
    }

    /// What the CI board reads (NEX-403). My open PRs, as `next`'s author
    /// search stored them: cli/cli#13788 (CI failing; its detail from a
    /// real answer, read now), org/app#1 (CI running, no detail read) and
    /// org/app#2 (CI not read). Titles of org/app are made up. org/app's
    /// default branch: a landing two hours ago whose CI passed, then one an
    /// hour ago whose CI failed.
    pub fn store_board(&self) {
        use gic_core::landed::{EventState, Frontier, LandedCommit, RepoLanded, WorkflowRun};
        const HOUR: i64 = 3_600_000;
        let now = gic_core::time::now_ms();
        let details = |ci, head: String, known| PrDetails {
            stack: None,
            read_by_viewer: None,
            base_ref: Some("main".into()),
            head_ref: None,
            my_review: None,
            review_decision: None,
            ci_state: ci,
            head_sha: Some(head),
            ci_known: known,
            head_at_ms: Some(now - HOUR),
            review_known: false,
            opinions: None,
            size: None,
            mergeable: None,
            auto_merge: None,
        };
        let row = |repo: RepoRecord, number: u64, title: &str, details| PrRecord {
            repo,
            number,
            node_id: format!("PR_board_{number}"),
            title: title.into(),
            body: String::new(),
            body_known: true,
            labels_known: true,
            author_login: Some(LOGIN.into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: now - 2 * HOUR,
            updated_at_ms: now - number as i64,
            host_updated_at: "2026-11-14T10:00:00Z".into(),
            details: Some(details),
        };
        let cli = RepoRecord {
            db_id: 212_613_049,
            node_id: "MDEwOlJlcG9zaXRvcnkyMTI2MTMwNDk=".into(),
            full_name: "cli/cli".into(),
            is_private: false,
        };
        let prs = vec![
            row(
                cli,
                13788,
                "fix: preserve percent-encoded path in DisplayURL",
                details(
                    Some(CiState::Failure),
                    "2537a3b6931a787d6b4b0ab686cd4cf7eda0dfda".into(),
                    true,
                ),
            ),
            row(
                repo(),
                1,
                "Agent change 1",
                details(Some(CiState::Pending), format!("{:040x}", 1), true),
            ),
            row(
                repo(),
                2,
                "Agent change 2",
                details(None, format!("{:040x}", 2), false),
            ),
        ];
        let fetch = SectionFetch {
            section_key: gic_core::next::Source::Mine.section().key,
            started_ms: now,
            finished_ms: now,
            complete: true,
            total: prs.len() as u64,
            prs,
            hidden: None,
            read_all: true,
        };
        self.rt
            .block_on(self.cache.record_section_fetch(fetch))
            .unwrap();
        self.store_detail(include_str!(
            "../../../github/tests/fixtures/pr_detail_cli_13788.json"
        ));
        // Push 2 (two hours ago) landed green, push 1 (an hour ago) red.
        self.store(&[(1, HOUR), (2, 2 * HOUR)], now);
        let oid = |id: u64| format!("{:040x}", id * 2 + 1);
        let run = |id: u64, conclusion: &str| WorkflowRun {
            run_id: 10 + id,
            workflow_id: 1,
            name: "CI".into(),
            event: "push".into(),
            head_sha: oid(id),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
            attempt: 1,
            attempt_given: true,
            created_at_ms: now - id as i64 * HOUR + 1,
            started_at_ms: None,
            updated_at_ms: None,
        };
        let landed = RepoLanded {
            links: Vec::new(),
            missed: Default::default(),
            repo_db_id: 7,
            branch: Some("main".into()),
            commits: (1..=2)
                .map(|id| LandedCommit {
                    oid: oid(id),
                    event_key: format!("activity:{id}"),
                    position: 0,
                    headline: format!("Change {id}"),
                    author_login: Some("lena".into()),
                    pr: gic_core::landed::PrLink::Pr(id + 10),
                    pr_facts: None,
                    reverts: gic_core::landed::RevertRead::None,
                })
                .collect(),
            events: (1..=2)
                .map(|id| (format!("activity:{id}"), EventState::Done))
                .collect(),
            runs: vec![run(1, "failure"), run(2, "success")],
            push: None,
            queue: None,
            runs_full: false,
            chain: Some(gic_core::landed::ChainUpdate {
                reset: false,
                cut_above: None,
                rows: (1..=2).map(|id| (oid(id), 3 - id as i64)).collect(),
            }),
            releases: None,
            frontier: Frontier::Keep,
            chain_below: None,
            reverts: Default::default(),
            sizes: Vec::new(),
            closes: Default::default(),
            run_facts: Default::default(),
            rollups: Default::default(),
            tip: Default::default(),
        };
        self.rt
            .block_on(self.cache.record_landed(landed, now, now))
            .unwrap();
    }

    /// My PR `number` of the fixture's repo, merged: stored by a section of
    /// before its merge, so no search of now lists it (#670).
    #[allow(dead_code)]
    pub fn store_merged(&self, number: u64, title: &str) {
        let now = gic_core::time::now_ms();
        let pr = PrRecord {
            repo: repo(),
            number,
            node_id: format!("PR_merged_{number}"),
            title: title.into(),
            body: String::new(),
            body_known: true,
            labels_known: true,
            author_login: Some(LOGIN.into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Merged,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: now - 48 * 3_600_000,
            updated_at_ms: now - 3_600_000,
            host_updated_at: "2026-11-14T10:00:00Z".into(),
            details: None,
        };
        let fetch = SectionFetch {
            section_key: "is:pr is:merged author:@me".into(),
            started_ms: now,
            finished_ms: now,
            complete: true,
            total: 1,
            prs: vec![pr],
            hidden: None,
            read_all: true,
        };
        self.rt
            .block_on(self.cache.record_section_fetch(fetch))
            .unwrap();
    }

    /// Store a PR detail from a real answer (a `pullRequest` by owner,
    /// name and number, or a `node` by ID), read now (NEX-101).
    pub fn store_detail(&self, answer: &str) {
        let v: serde_json::Value = serde_json::from_str(answer).unwrap();
        let data: gic_github::detail::DetailData = if v["data"].get("node").is_some() {
            serde_json::from_value(v["data"].clone()).unwrap()
        } else {
            serde_json::from_value::<gic_github::detail::ByNumberData>(v["data"].clone())
                .unwrap()
                .into()
        };
        let (detail, _) = gic_github::detail::to_record(&Host::github_com(), data).unwrap();
        self.rt
            .block_on(
                self.cache
                    .record_pr_detail(gic_core::time::now_ms(), detail),
            )
            .unwrap();
    }

    /// Store a PR's commit list from a real answer (`xray pr`, NEX-33),
    /// read now. The PR must be stored.
    pub fn store_commits(&self, full_name: &str, number: u64, answer: &str) {
        self.store_list(full_name, number, answer, true);
    }

    /// [`store_commits`](Self::store_commits) as gic stored a list before
    /// it read versions (NEX-233): no versions part (NEX-236).
    pub fn store_commits_without_versions(&self, full_name: &str, number: u64, answer: &str) {
        self.store_list(full_name, number, answer, false);
    }

    /// Store the diff of a stored PR (#1025).
    pub fn store_diff(&self, full_name: &str, number: u64, diff: gic_core::diff::PrDiff) {
        self.rt_block(async {
            let id = self.cache.find_pr(full_name.into(), number).await.unwrap();
            let id = id.expect("the PR is stored");
            let at = diff.fetched_at_ms;
            self.cache.record_pr_diff(id, at, diff).await.unwrap();
        });
    }

    /// Store a compare of two versions of a stored PR (`xray compare`,
    /// NEX-345); returns its read time.
    pub fn store_compare(
        &self,
        full_name: &str,
        number: u64,
        compare: gic_core::xray::compare::Compare,
    ) -> i64 {
        let at = compare.fetched_at_ms;
        let id = self
            .rt
            .block_on(self.cache.find_pr(full_name.into(), number))
            .unwrap()
            .expect("the PR is stored");
        assert!(
            self.rt
                .block_on(self.cache.record_version_compare(id, compare))
                .unwrap()
        );
        at
    }

    fn store_list(&self, full_name: &str, number: u64, answer: &str, versions: bool) {
        let mut list = gic_github::commits::from_answer(answer, gic_core::time::now_ms()).unwrap();
        if !versions {
            list.versions = None;
        }
        let id = self
            .rt
            .block_on(self.cache.find_pr(full_name.into(), number))
            .unwrap()
            .expect("the PR is stored");
        assert!(
            self.rt
                .block_on(self.cache.record_pr_commits(id, list))
                .unwrap()
        );
    }
}

/// ratatui/ratatui#1997's compares (NEX-345), as gic's GitHub client
/// read them from the answers recorded in `crates/github/tests/fixtures`.
#[allow(dead_code)]
pub mod ratatui {
    use gic_core::diff::FileStatus;
    use gic_core::xray::compare::{Compare, CompareFile, How, Lines, Own, Size};

    pub const V2: &str = "9428c2a438aad89269e7be3b8d254f57aca92dad";
    pub const V3: &str = "de5cbc7ac9d5cdc5e1b68c88d7eae39c6b51a46d";
    pub const GROUP: &str = "1c3c9cff55ab8acfbbe6cbb02a7718f6b4df028d";
    const BASE: &str = "2b0a044cedfc3f58c99ef8ac21f83d20432c2144";
    const MB_OLD: &str = "98f85b86502fca754ec25698298684e9acbda746";

    /// v2 to v3: one merge base, the history amended. gic counted the one
    /// file from its two blobs (git's `--numstat`: 17 added, 8 removed);
    /// `counted: false` is the compare before counting.
    pub fn v2_v3(at_ms: i64, counted: bool) -> Compare {
        Compare {
            a: V2.into(),
            b: V3.into(),
            base_oid: BASE.into(),
            a_base: Some(MB_OLD.into()),
            b_base: Some(MB_OLD.into()),
            how: How::Rewritten,
            files: vec![CompareFile {
                path: "ratatui-widgets/src/block.rs".into(),
                previous_path: None,
                status: FileStatus::Modified,
                dir: false,
                a_blob: Some("499ba0b5a86918d54696fac10d334393db4480a7".into()),
                b_blob: Some("a6cc9e1ba749ef22b78da7707c33e534c470b34e".into()),
                lines: if counted {
                    Lines::Counted {
                        additions: 17,
                        deletions: 8,
                    }
                } else {
                    Lines::NotCounted
                },
                from_base: None,
            }],
            complete: true,
            own_complete: None,
            fetched_at_ms: at_ms,
        }
    }

    /// v3 to the group after it: a new base. 6 files of the PR's own
    /// (GitHub's counts of each version's own change) and 42 of the
    /// base's, 20 of them whole directories.
    pub fn v3_group(at_ms: i64) -> Compare {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("compare_ratatui_v3_group.json")).unwrap();
        let text = |x: &serde_json::Value| x.as_str().map(str::to_owned);
        let size = |x: &serde_json::Value| Size {
            additions: x[0].as_u64().unwrap(),
            deletions: x[1].as_u64().unwrap(),
        };
        let files = v["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| CompareFile {
                path: text(&f["path"]).unwrap(),
                previous_path: None,
                status: FileStatus::parse(f["status"].as_str().unwrap()),
                dir: f["dir"].as_bool().unwrap(),
                a_blob: text(&f["a_blob"]),
                b_blob: text(&f["b_blob"]),
                lines: if f["own"].is_null() {
                    Lines::NotCounted
                } else {
                    Lines::Own(Own {
                        now: size(&f["own"]["now"]),
                        was: size(&f["own"]["was"]),
                    })
                },
                from_base: f["from_base"].as_bool(),
            })
            .collect();
        Compare {
            a: text(&v["a"]).unwrap(),
            b: text(&v["b"]).unwrap(),
            base_oid: text(&v["base_oid"]).unwrap(),
            a_base: text(&v["a_base"]),
            b_base: text(&v["b_base"]),
            how: How::NewBase,
            files,
            complete: true,
            own_complete: Some(true),
            fetched_at_ms: at_ms,
        }
    }
}

/// The issues of `store_issue_ships`, each with the ship the issues view
/// gives it (NEX-425: the CLI and MCP must say the same).
#[allow(dead_code)]
pub const SHIP_ISSUES: [u64; 5] = [101, 102, 103, 104, 105];

#[allow(dead_code)]
impl Events {
    /// Landed's store and one issue tab (`tab_key`) for the ship rules of
    /// the issues view (NEX-422), at `now_ms`. `org/app` (7) landed `c`,
    /// then `a`, then `b`, which reverts `a`; v1.0.0 holds `c`. `org/lib`
    /// (8) landed `e`, and its v2.0.0 holds it. The issues of `org/app`:
    /// #101 closed as done, its fix #11 merged as `a` (reverted); #102
    /// open, its fix #12 merged as `c`; #103 closed as not planned, its
    /// linked #13 merged as `c`; #104 closed as done, its fix
    /// `org/lib#14` merged as `e`; #105 closed as done, its fix #15
    /// merged as `c`.
    pub fn store_issue_ships(&self, tab_key: &str, now_ms: i64) {
        use gic_core::issues::{
            ClosedBy, Closer, FixPr, Fixes, IssueLink, IssueLinkRepo, IssueRecord, IssueSearch,
            StateReason, TabFetch,
        };
        use gic_core::landed::{
            ChainUpdate, EventState, Frontier, LandedCommit, ReleasesRead, RepoLanded, StoredTag,
            Tag, TagSource,
        };
        use gic_proto::{AuthorKind, IssueState};
        const HOUR: i64 = 3_600_000;
        let oid = |c: char| c.to_string().repeat(40);
        let lib = RepoRecord {
            db_id: 8,
            node_id: "R_8".into(),
            full_name: "org/lib".into(),
            is_private: false,
        };
        self.rt
            .block_on(self.cache.record_repo(lib, now_ms))
            .unwrap();
        self.rt
            .block_on(self.cache.mark_world(vec![7, 8], now_ms))
            .unwrap();
        // One push to main per landed commit: (repo, activity ID, commit,
        // hours ago).
        let pushes = [
            (7, 1, 'c', 3),
            (7, 2, 'a', 2),
            (7, 3, 'b', 1),
            (8, 4, 'e', 2),
        ];
        for (repo, id, c, ago) in pushes {
            let event = gic_core::events::EventRecord {
                key: format!("activity:{id}"),
                repo_db_id: repo,
                kind: "push".into(),
                git_ref: "refs/heads/main".into(),
                before_oid: Some("0".repeat(40)),
                after_oid: Some(oid(c)),
                actor_login: Some("lena".into()),
                actor_db_id: Some(3),
                actor_kind: AuthorKind::User,
                occurred_at: format!("host time {id}"),
                occurred_at_ms: now_ms - ago * HOUR,
            };
            self.rt
                .block_on(self.cache.record_repo_events(
                    gic_core::events::RepoEvents {
                        repo_db_id: repo,
                        events: vec![event],
                        etag: None,
                        complete_since_ms: Some(0),
                        not_modified: false,
                        older_cursor: None,
                    },
                    now_ms,
                ))
                .unwrap();
        }
        let landed = |repo: u64, commits: &[(u64, char, Option<char>)], tag: (&str, char)| {
            RepoLanded {
                links: Vec::new(),
                missed: Default::default(),
                repo_db_id: repo,
                branch: Some("main".into()),
                commits: commits
                    .iter()
                    .map(|(id, c, reverts)| LandedCommit {
                        oid: oid(*c),
                        event_key: format!("activity:{id}"),
                        position: 0,
                        headline: format!("Change {c}"),
                        author_login: Some("lena".into()),
                        pr: gic_core::landed::PrLink::None,
                        pr_facts: None,
                        reverts: reverts.map_or(gic_core::landed::RevertRead::None, |r| {
                            gic_core::landed::RevertRead::Commit(oid(r))
                        }),
                    })
                    .collect(),
                events: commits
                    .iter()
                    .map(|(id, ..)| (format!("activity:{id}"), EventState::Done))
                    .collect(),
                runs: Vec::new(),
                push: None,
                queue: None,
                runs_full: false,
                // Landed in order: the first is 1 on the chain.
                chain: Some(ChainUpdate {
                    reset: false,
                    cut_above: None,
                    rows: commits
                        .iter()
                        .enumerate()
                        .map(|(i, (_, c, _))| (oid(*c), i as i64 + 1))
                        .rev()
                        .collect(),
                }),
                releases: Some(ReleasesRead::Read {
                    bare: None,
                    source: TagSource::Releases,
                    tags: vec![StoredTag {
                        tag: Tag {
                            name: tag.0.into(),
                            commit_oid: oid(tag.1),
                            at_ms: now_ms - HOUR / 2,
                            prerelease: false,
                            latest: false,
                        },
                        moving: false,
                        base_seq: Some(1),
                        branch_point: None,
                    }],
                    complete_from_ms: 0,
                    only_prereleases: false,
                }),
                frontier: Frontier::Keep,
                chain_below: None,
                reverts: Default::default(),
                sizes: Vec::new(),
                closes: Default::default(),
                run_facts: Default::default(),
                rollups: Default::default(),
                tip: Default::default(),
            }
        };
        let app = landed(
            7,
            &[(1, 'c', None), (2, 'a', None), (3, 'b', Some('a'))],
            ("v1.0.0", 'c'),
        );
        let lib = landed(8, &[(4, 'e', None)], ("v2.0.0", 'e'));
        for read in [app, lib] {
            self.rt
                .block_on(self.cache.record_landed(read, now_ms, now_ms))
                .unwrap();
        }
        let issue = |number: u64,
                     state: (IssueState, Option<StateReason>),
                     (fix_repo, pr, merge): ((u64, &str), u64, char)| {
            let closed = state.0 == IssueState::Closed;
            IssueRecord {
                repo: repo(),
                number,
                node_id: format!("I_{number}"),
                title: format!("Issue {number}"),
                body: None,
                state: state.0,
                state_reason: state.1,
                state_reason_known: true,
                issue_type: Some(None),
                status: None,
                fields: Some(gic_core::issues::IssueFields::default()),
                author_login: Some("reporter".into()),
                author_kind: AuthorKind::User,
                author_association: "NONE".into(),
                labels: Vec::new(),
                labels_total: 0,
                assignees: Vec::new(),
                assignees_total: 0,
                comments_total: Some(0),
                thumbs_up: Some(0),
                sub_issues: None,
                dependencies: None,
                parent: Some(None),
                duplicate_of: Some(None),
                created_at_ms: now_ms - 9 * HOUR,
                updated_at_ms: now_ms - HOUR / 4 - number as i64,
                host_updated_at: "2026-11-17T00:00:00Z".into(),
                closed_at_ms: closed.then_some(now_ms - HOUR / 4),
                fixes: Some(Fixes {
                    total: 1,
                    prs: vec![FixPr {
                        title: None,
                        node_id: format!("PR_{pr}"),
                        repo: IssueLinkRepo {
                            db_id: fix_repo.0,
                            full_name: fix_repo.1.into(),
                        },
                        number: pr,
                        state: gic_proto::PrState::Merged,
                        is_draft: false,
                        created_at_ms: now_ms - 8 * HOUR,
                        merged_at_ms: Some(now_ms - 4 * HOUR),
                        merge_oid: Some(oid(merge)),
                        review_decision: Some(ReviewDecision::Approved),
                        review_known: true,
                        ci_state: Some(CiState::Success),
                        ci_known: true,
                        row: None,
                        head_oid: None,
                        author_login: Some("alice".into()),
                        author_kind: AuthorKind::User,
                    }],
                }),
                closer: closed.then(|| Closer {
                    by: ClosedBy::Pr {
                        pr: IssueLink {
                            repo_db_id: fix_repo.0,
                            full_name: fix_repo.1.into(),
                            number: pr,
                        },
                    },
                    at_ms: Some(now_ms - HOUR / 4),
                    actor: None,
                    reason: None,
                }),
            }
        };
        let app = (7, "org/app");
        let done = (IssueState::Closed, Some(StateReason::Completed));
        let issues = vec![
            issue(101, done, (app, 11, 'a')),
            issue(102, (IssueState::Open, None), (app, 12, 'c')),
            issue(
                103,
                (IssueState::Closed, Some(StateReason::NotPlanned)),
                (app, 13, 'c'),
            ),
            issue(104, done, ((8, "org/lib"), 14, 'e')),
            issue(105, done, (app, 15, 'c')),
        ];
        let fetch = TabFetch {
            tab_key: tab_key.into(),
            started_ms: now_ms - 60_000,
            finished_ms: now_ms - 59_000,
            search: IssueSearch {
                total: issues.len() as u64,
                issues,
                complete: true,
                hidden: None,
                read_all: true,
            },
        };
        self.rt
            .block_on(self.cache.record_issue_tab(fetch))
            .unwrap();
        // #714: after the tab, a list reads #13 and #15, and its check
        // answers for #15.
        let row = |number: u64| {
            let mut p = pr(number, now_ms);
            p.repo = repo();
            p.number = number;
            p.node_id = format!("PR_{number}");
            p.state = PrState::Merged;
            let d = p.details.as_mut().unwrap();
            (d.ci_state, d.ci_known) = (Some(CiState::Success), true);
            d.head_sha = Some(format!("{number:040x}"));
            p
        };
        let prs = vec![row(13), row(15)];
        let list = SectionFetch {
            section_key: "fixes".into(),
            started_ms: now_ms - 50_000,
            finished_ms: now_ms - 49_000,
            complete: true,
            total: 2,
            prs,
            hidden: None,
            read_all: true,
        };
        let check = gic_core::provider::Waiting {
            node_id: "PR_15".into(),
            head_sha: format!("{:040x}", 15),
            ci_state: Some(CiState::Success),
            ci_known: true,
            waiting: Some(0),
        };
        self.rt
            .block_on(async {
                self.cache.record_section_fetch(list).await?;
                self.cache
                    .record_waiting(now_ms - 40_000, vec![check])
                    .await
            })
            .unwrap();
    }
}
