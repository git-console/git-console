//! The agent benchmark (`docs/agent-bench.md`): fixed questions that an
//! agent answers with `gic` on the demo world, with no token and no
//! network.
//!
//! `bench_world` writes the demo world (`gic_core::demo::world`) into a
//! cache, as a sync would store it. `the_reference_answers_hold` runs
//! the real binary on that cache for each question and checks that
//! `scripts/agent_bench_questions.json` holds the answer gic gives. So
//! the answers cannot drift from the world or from the CLI.
//! `write_the_world`, run by `scripts/agent_bench.py world`, writes the
//! world into a folder for an agent.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use gic_core::cache::{
    Cache, Owner, PrDetailRecord, PrDetails, PrDetailsView, PrRecord, PrView, RepoRecord,
    SectionFetch,
};
use gic_core::demo::world;
use gic_proto::{AccountId, Host};

/// The questions and their answers. The checker reads the same file.
const QUESTIONS: &str = include_str!("../../../scripts/agent_bench_questions.json");

/// The world's viewer, as a cache owner. The ID is no GitHub account's.
fn owner() -> Owner {
    Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: 1,
        },
        login: world::ME.into(),
        scopes: "read:org,repo".into(),
    }
}

/// A host time as GitHub writes it, to the second.
fn utc(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms - ms.rem_euclid(1000))
        .unwrap()
        .to_string()
}

fn details(d: &PrDetailsView) -> PrDetails {
    PrDetails {
        review_decision: d.review_decision,
        review_known: d.review_known,
        ci_state: d.ci_state,
        ci_known: d.ci_known,
        head_at_ms: d.head_at_ms,
        head_sha: d.head_sha.clone(),
        base_ref: d.base_ref.clone(),
        head_ref: d.head_ref.clone(),
        my_review: d.my_review.clone(),
        stack: d.stack.clone(),
        read_by_viewer: Some(d.read_by_viewer),
        opinions: Some(d.opinions),
        size: Some(d.size),
        mergeable: Some(d.mergeable.map(|(m, _)| m)),
        auto_merge: None,
    }
}

/// A PR of the world as a section read stores it.
fn record(view: &PrView) -> PrRecord {
    let s = &view.summary;
    PrRecord {
        repo: RepoRecord {
            db_id: s.id.repo_db_id,
            node_id: format!("R_{}", s.id.repo_db_id),
            full_name: s.pr_ref.full_name.clone(),
            is_private: false,
        },
        number: s.id.number,
        node_id: view.node_id.clone(),
        title: s.title.clone(),
        body: view.body.clone(),
        body_known: true,
        labels_known: true,
        author_login: s.author_login.clone(),
        author_kind: s.author_kind,
        author_association: None,
        state: s.state,
        is_draft: s.is_draft,
        labels: s.labels.clone(),
        labels_whole: s.labels_whole,
        comments_count: s.comments_count,
        created_at_ms: s.created_at_ms,
        updated_at_ms: s.updated_at_ms,
        host_updated_at: utc(s.updated_at_ms),
        details: s.details.as_ref().map(details),
    }
}

/// A PR of the world as its detail read stores it.
fn detail_record(view: &PrView) -> PrDetailRecord {
    let d = view
        .detail
        .clone()
        .expect("the world holds each PR's detail");
    PrDetailRecord {
        pr: record(view),
        base_oid: d.base_oid,
        merge_oid: d.merge_oid.flatten(),
        checks_total: d.checks_total,
        checks: d.checks,
        waiting: Some(view.summary.details.as_ref().and_then(|d| d.waiting)),
        merge: d.merge,
        reviews: d.reviews,
        opinions: d.opinions,
        requested_reviewers: d.requested_reviewers,
        requested_total: d.requested_total,
        threads: d.threads,
        threads_total: d.threads_total,
        thread_commits: d.thread_commits,
        commits: None,
        stack_layers: d.stack_layers,
        conversation: d.conversation,
        life: d.life,
        pending_review: d.pending_review,
    }
}

/// Write the demo world under `root` (`cache/`, `state/`, `config/`)
/// as one complete sync at the real now: each section, and the detail
/// of each PR in them.
fn bench_world(root: &Path) {
    let now_ms = gic_core::time::now_ms();
    let now = world::Time::live(now_ms);
    for dir in ["cache", "state", "config"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let owner = owner();
    let cache = Cache::open(&root.join("cache"), &owner).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut numbers = Vec::new();
    for section in world::sections(now) {
        let prs: Vec<PrRecord> = section
            .prs
            .iter()
            .map(|p| record(&world::pr_view(now, p.id.number)))
            .collect();
        numbers.extend(section.prs.iter().map(|p| p.id.number));
        let fetch = SectionFetch {
            section_key: section.key,
            started_ms: now_ms,
            finished_ms: now_ms,
            complete: true,
            total: prs.len() as u64,
            prs,
            hidden: None,
            read_all: true,
        };
        rt.block_on(cache.record_section_fetch(fetch)).unwrap();
    }
    numbers.sort_unstable();
    numbers.dedup();
    for n in numbers {
        let detail = detail_record(&world::pr_view(now, n));
        rt.block_on(cache.record_pr_detail(now_ms, detail)).unwrap();
    }
    gic_core::accounts::remember(&root.join("state"), &owner).unwrap();
}

/// The demo world in a temporary folder, and `gic` run on it the way an
/// agent runs it: no terminal, no token, no `gh`.
struct Bench {
    root: PathBuf,
}

impl Bench {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("gic-bench-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        bench_world(&root);
        std::fs::create_dir_all(root.join("empty-bin")).unwrap();
        Self { root }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_gic"))
            .current_dir(&self.root)
            .args(args)
            .env_clear()
            .envs(
                ["SYSTEMROOT"]
                    .into_iter()
                    .filter(|_| cfg!(windows))
                    .filter_map(|k| Some((k, std::env::var_os(k)?))),
            )
            .env("HOME", &self.root)
            .env("GIC_CONFIG_DIR", self.root.join("config"))
            .env("GIC_CACHE_DIR", self.root.join("cache"))
            .env("GIC_STATE_DIR", self.root.join("state"))
            // An empty PATH: no `gh` to find a token with.
            .env("PATH", self.root.join("empty-bin"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// The JSON answer of one read, which must succeed.
    fn json(&self, args: &[&str]) -> serde_json::Value {
        let out = self.run(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{args:?}: {e}: {out:?}"))
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `owner/repo#number` of a JSON row.
fn pr_ref(row: &serde_json::Value) -> String {
    format!("{}#{}", row["repo"].as_str().unwrap(), row["number"])
}

/// The rows of one type in a JSON answer.
fn rows<'a>(v: &'a serde_json::Value, kind: &str) -> Vec<&'a serde_json::Value> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["type"] == kind)
        .collect()
}

/// The one PR of `rows` that `pick` keeps.
fn only(
    rows: &[&serde_json::Value],
    pick: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let picked: Vec<String> = rows.iter().filter(|r| pick(r)).map(|r| pr_ref(r)).collect();
    assert_eq!(picked.len(), 1, "{picked:?}");
    picked[0].clone().into()
}

/// Each question's answer as gic gives it, by the commands the
/// benchmark's doc names for it.
fn reference_answers(b: &Bench) -> Vec<(&'static str, serde_json::Value)> {
    let queue = b.json(&["pr", "list", "--needs-review", "--json"]);
    let queue = rows(&queue, "pr");
    let mine = b.json(&["pr", "list", "--mine", "--json"]);
    let mine = rows(&mine, "pr");
    let (mine_red, red) = (
        format!("{}/web-app#9935", world::ORG),
        format!("{}/api-gateway#4812", world::ORG),
    );
    let show = b.json(&["pr", "show", &mine_red, "--json"]);
    let checks = b.json(&["ci", &red, "--json"]);
    let threads = b.json(&["pr", "threads", &red, "--json"]);
    let open: Vec<&serde_json::Value> = rows(&threads, "thread")
        .into_iter()
        .filter(|t| t["resolved"] == false)
        .collect();
    let lines = |r: &serde_json::Value| {
        r["size"]["additions"].as_u64().unwrap() + r["size"]["deletions"].as_u64().unwrap()
    };
    let most = queue.iter().map(|r| lines(r)).max().unwrap();
    let mut green: Vec<String> = mine
        .iter()
        .filter(|r| r["review"] == "approved" && r["ci"] == "success")
        .map(|r| pr_ref(r))
        .collect();
    green.sort();
    let names = |rows: Vec<&serde_json::Value>, field: &str| -> serde_json::Value {
        let all: Vec<&str> = rows.iter().map(|r| r[field].as_str().unwrap()).collect();
        assert_eq!(all.len(), 1, "{all:?}");
        all[0].into()
    };
    vec![
        ("q01", queue.len().into()),
        ("q02", only(&queue, |r| r["author_kind"] == "bot")),
        ("q03", only(&queue, |r| r["ci"] == "failure")),
        ("q04", only(&queue, |r| lines(r) == most)),
        ("q05", only(&mine, |r| r["review"] == "changes_requested")),
        (
            "q06",
            names(
                rows(&show, "review")
                    .into_iter()
                    .filter(|r| r["state"] == "CHANGES_REQUESTED")
                    .collect(),
                "author",
            ),
        ),
        ("q07", only(&mine, |r| r["ci"] == "pending")),
        ("q08", green.into()),
        (
            "q09",
            names(
                rows(&checks, "check")
                    .into_iter()
                    .filter(|c| c["state"] == "failing")
                    .collect(),
                "name",
            ),
        ),
        ("q10", open.len().into()),
        (
            "q11",
            names(
                open.iter()
                    .copied()
                    .filter(|t| t["comments"][0]["author"] == "jo-ochre")
                    .collect(),
                "path",
            ),
        ),
    ]
}

/// The benchmark's answers are what gic says on the demo world, with no
/// token: each question has its answer in gic, and the file holds it.
#[test]
fn the_reference_answers_hold() {
    let b = Bench::new("reference");
    let file: serde_json::Value = serde_json::from_str(QUESTIONS).unwrap();
    let questions = file["questions"].as_array().unwrap();
    let ours = reference_answers(&b);
    let ids: Vec<&str> = questions
        .iter()
        .map(|q| q["id"].as_str().unwrap())
        .collect();
    let answered: Vec<&str> = ours.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, answered, "a reference answer for each question");
    for (q, (id, answer)) in questions.iter().zip(&ours) {
        assert_eq!(&q["answer"], answer, "{id}: {}", q["question"]);
    }
    // No read needed the host: the log holds no refused read.
    let log: String = std::fs::read_dir(b.root.join("state/logs"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect();
    assert!(!log.contains("code=\"auth\""), "{log}");
}

/// A read that needs GitHub is refused in the world, and the log names
/// it: the checker counts these lines.
#[test]
fn a_read_that_needs_the_host_is_refused_and_logged() {
    let b = Bench::new("refused");
    let out = b.run(&["pr", "list", "--needs-review", "--sync", "--json"]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let log: String = std::fs::read_dir(b.root.join("state/logs"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect();
    assert_eq!(log.matches("code=\"auth\"").count(), 1, "{log}");
}

/// For `scripts/agent_bench.py world`: write the world into
/// `GIC_BENCH_DIR`, which must not exist yet.
#[test]
#[ignore = "run by scripts/agent_bench.py"]
fn write_the_world() {
    let dir = PathBuf::from(std::env::var_os("GIC_BENCH_DIR").expect("GIC_BENCH_DIR"));
    assert!(!dir.exists(), "{} exists", dir.display());
    bench_world(&dir);
}
