//! The TUI and the CLI on one cache while the host fails (NEX-330, #413).
//!
//! The real debug binary runs in tmux and as a command, both against one
//! fake GitHub on a loopback port, with two accounts' caches side by side.
//! The script of faults: a dropped connection, HTTP 403, HTTP 429 with
//! `retry-after`, malformed JSON, a second page that fails, a short
//! answer, an answer past the read timeout and a late answer. Each meets
//! the TUI first, then the CLI, and then the host answers again. The
//! oracle is what the host held: after each step the rows, the sync times
//! and the stored error of both accounts are compared with it.
//!
//! What this does not show: a debug build sends with no gaps and no
//! retries (`debug_pacing`), so the client's own retries and pacing are
//! not tested here. The waits gic stores in the cache are (the hold after
//! a rate limit, the backoff after a failure). The short run moves such a
//! wait into the past instead of sleeping; the long run waits it out.
//!
//! The short run is the tests that are not ignored. The long one:
//! `GIC_SOAK_MINUTES=20 cargo test -p git-console --test fault_soak -- --ignored --nocapture`
#![cfg(all(unix, debug_assertions))]
// The numbers of a run, with `--nocapture`.
#![allow(clippy::print_stderr)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gic_core::cache::{Cache, Owner};
use gic_core::session::Section;
use gic_proto::{AccountId, Host};
use serde_json::{Value, json};

const QUERY: &str = "repo:octo/app is:pr is:open";
const REPO: u64 = 7_001;
/// Rows of one search page, whatever the client asks for.
const PAGE: usize = 6;
/// The client gives up on an answer after this; a fault test needs it
/// short, and a loaded machine needs it longer than any good answer.
const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// After a failure the TUI looks at the cache this often, not every
/// 15 s (#939): a recovery by another process shows sooner.
const READ_AGAIN: Duration = Duration::from_secs(1);
/// No step waits longer.
const PATIENCE: Duration = Duration::from_secs(20);

/// One synthetic account: its token, login and user ID.
struct Account {
    token: &'static str,
    login: &'static str,
    id: u64,
}
// Not tokens: the fake never checks them.
const ANNA: Account = Account {
    token: "gic-test-not-a-token-a",
    login: "anna",
    id: 4_242,
};
const BERT: Account = Account {
    token: "gic-test-not-a-token-b",
    login: "bert",
    id: 4_243,
};

impl Account {
    fn owner(&self) -> Owner {
        Owner {
            account: AccountId {
                host: Host::github_com(),
                user_db_id: self.id,
            },
            login: self.login.into(),
            scopes: "read:org,repo".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    Disconnect,
    Forbidden,
    /// With `retry-after` in seconds.
    TooMany(u64),
    Malformed,
    /// The first page answers, with changed rows; the second is HTTP 502.
    SecondPage,
    /// The first page answers and says there is no other, but the host
    /// counts more: a short answer.
    Short,
    /// No answer within the read timeout.
    Timeout,
    /// A good answer, late.
    Late(Duration),
}

impl Fault {
    /// What `gic pr list --sync` says: exit status and error code.
    fn says(self) -> Option<(i32, &'static str)> {
        Some(match self {
            Fault::Disconnect | Fault::Timeout => (1, "network"),
            Fault::TooMany(_) => (5, "rate_limited"),
            Fault::Forbidden | Fault::Malformed | Fault::SecondPage => (1, "host"),
            Fault::Short | Fault::Late(_) => return None,
        })
    }
}

/// One PR as the host holds it.
#[derive(Clone, Debug, PartialEq)]
struct Pr {
    title: String,
    head: String,
    /// Minutes since the start of the host's day: GitHub's `updatedAt`.
    updated: u32,
    body: String,
}

/// One account's open PRs, by number.
type World = BTreeMap<u64, Pr>;

fn pr(who: &str, number: u64, version: u64) -> Pr {
    Pr {
        title: format!("{who} change {number} version{version}"),
        head: format!("{:040x}", number * 1_000 + version),
        updated: u32::try_from(number + version * 100).unwrap(),
        body: format!("{who}body{number}"),
    }
}

#[derive(Default)]
struct HostState {
    /// By token.
    worlds: BTreeMap<&'static str, World>,
    /// What a search of Anna's section meets.
    fault: Option<Fault>,
    /// Searches of the section, by token: those that arrived, and those
    /// answered or dropped.
    asked: BTreeMap<String, usize>,
    /// Requests the fake has no answer for, by their start.
    other: BTreeMap<String, usize>,
    /// Every request.
    requests: usize,
    mutations: usize,
}

struct FakeHost {
    url: String,
    state: Arc<Mutex<HostState>>,
}

enum Reply {
    Json(u16, Option<(&'static str, String)>, String),
    Drop,
    After(Duration, Box<Reply>),
}

fn ok(v: &Value) -> Reply {
    Reply::Json(200, None, v.to_string())
}

impl FakeHost {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/graphql", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(HostState::default()));
        let shared = state.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { break };
                let state = shared.clone();
                std::thread::spawn(move || serve(conn, &state));
            }
        });
        Self { url, state }
    }

    fn set(&self, fault: Option<Fault>) {
        self.state.lock().unwrap().fault = fault;
    }

    fn world<T>(&self, who: &Account, change: impl FnOnce(&mut World) -> T) -> T {
        change(
            self.state
                .lock()
                .unwrap()
                .worlds
                .entry(who.token)
                .or_default(),
        )
    }

    fn asked(&self, who: &Account) -> usize {
        self.state
            .lock()
            .unwrap()
            .asked
            .get(who.token)
            .copied()
            .unwrap_or(0)
    }
}

fn serve(mut conn: std::net::TcpStream, state: &Mutex<HostState>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let (head, body) = loop {
            if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                let length: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                if buf.len() >= end + 4 + length {
                    let body: Value =
                        serde_json::from_slice(&buf[end + 4..end + 4 + length]).unwrap_or_default();
                    buf.drain(..end + 4 + length);
                    break (head, body);
                }
            }
            match conn.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        };
        let token = head
            .lines()
            .find_map(|l| l.strip_prefix("authorization: bearer "))
            .unwrap_or_default()
            .trim()
            .to_owned();
        let mut reply = answer(&head, &token, &body, &mut state.lock().unwrap());
        // The lock is free while a reply waits: the TUI and the CLI ask
        // at the same time.
        while let Reply::After(wait, then) = reply {
            std::thread::sleep(wait);
            reply = *then;
        }
        let Reply::Json(status, header, text) = reply else {
            return;
        };
        let extra = header.map_or(String::new(), |(k, v)| format!("{k}: {v}\r\n"));
        let out = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n{text}",
            text.len()
        );
        if conn.write_all(out.as_bytes()).is_err() {
            return;
        }
    }
}

fn answer(head: &str, token: &str, body: &Value, s: &mut HostState) -> Reply {
    s.requests += 1;
    if head.starts_with("get ") {
        // The activity feed of a repo of my world: no events.
        return ok(&json!([]));
    }
    let query = body["query"].as_str().unwrap_or_default().trim_start();
    let vars = &body["variables"];
    if query.starts_with("mutation") {
        s.mutations += 1;
    }
    let Some(who) = [&ANNA, &BERT].into_iter().find(|a| a.token == token) else {
        return Reply::Json(401, None, "{\"message\":\"Bad credentials\"}".into());
    };
    if query.contains("viewer { login databaseId }") {
        return Reply::Json(
            200,
            Some(("x-oauth-scopes", "repo, read:org".into())),
            json!({ "data": { "viewer": { "login": who.login, "databaseId": who.id } } })
                .to_string(),
        );
    }
    // #908: the repo has no landing event, so its landed sync reads the
    // default branch's tip once.
    if query.contains("defaultBranchRef") && !query.contains("history(") {
        return ok(&json!({ "data": { "node": { "__typename": "Repository",
            "defaultBranchRef": { "name": "main", "target": { "__typename": "Commit",
                "oid": "0".repeat(40), "committedDate": time(0) } } } } }));
    }
    let world = s.worlds.get(who.token).cloned().unwrap_or_default();
    if query.contains("ISSUE_ADVANCED") {
        if vars["q"].as_str().is_some_and(|q| q.starts_with(QUERY)) {
            *s.asked.entry(token.to_owned()).or_default() += 1;
            let fault = s.fault.filter(|_| who.token == ANNA.token);
            return search(&world, who, vars, fault);
        }
        // `:next`'s searches and the issue tabs: nothing.
        return ok(&json!({ "data": { "search": { "issueCount": 0,
            "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [] } } }));
    }
    // PRs by node ID: the approval check, the file lists.
    if let Some(ids) = vars["ids"].as_array() {
        let nodes: Vec<Value> = ids
            .iter()
            .map(|id| {
                let found = world
                    .iter()
                    .find(|(n, _)| *id == json!(node_id(**n)))
                    .map(|(n, p)| (*n, p.clone()));
                match found {
                    Some((n, p)) if query.contains("checkSuites") => {
                        let mut v = node(who, n, &p);
                        v["commits"]["nodes"][0]["commit"]["checkSuites"] =
                            json!({ "totalCount": 0, "nodes": [] });
                        v
                    }
                    Some((n, p)) => {
                        let mut v = node(who, n, &p);
                        v["files"] = json!({ "totalCount": 1, "nodes": [ {
                            "path": format!("src/{n}.rs"), "additions": 3, "deletions": 1,
                            "changeType": "MODIFIED" } ] });
                        v
                    }
                    None => Value::Null,
                }
            })
            .collect();
        return ok(&json!({ "data": { "nodes": nodes } }));
    }
    // One PR's detail, by node ID or by number: the list's facts over the
    // rest of a real answer.
    let number = match (&vars["id"], &vars["number"]) {
        (Value::String(id), _) => id.strip_prefix("PR_soak").and_then(|n| n.parse().ok()),
        (_, n) => n.as_u64(),
    };
    if query.contains("reviewThreads(")
        && let Some(n) = number
        && let Some(p) = world.get(&n)
    {
        let real: Value = serde_json::from_str(include_str!(
            "../../github/tests/fixtures/merge_dirty_cli_13798.json"
        ))
        .unwrap();
        let mut detail = real["data"]["repository"]["pullRequest"].clone();
        let head = detail["headRefOid"].as_str().unwrap_or_default().to_owned();
        for (k, v) in node(who, n, p).as_object().unwrap() {
            if k != "commits" {
                detail[k] = v.clone();
            }
        }
        let detail = detail.to_string().replace(&head, &p.head);
        let detail: Value = serde_json::from_str(&detail).unwrap();
        return ok(&if vars["id"].is_string() {
            json!({ "data": { "node": detail } })
        } else {
            json!({ "data": { "repository": { "pullRequest": detail } } })
        });
    }
    *s.other
        .entry(query.chars().take(60).collect::<String>())
        .or_default() += 1;
    ok(&json!({ "data": null, "errors": [
        { "type": "NOT_FOUND", "message": "not served by the fake" } ] }))
}

/// One node ID per PR, the same for both accounts: the caches must not
/// mix rows of one ID.
fn node_id(number: u64) -> String {
    format!("PR_soak{number}")
}

fn time(minutes: u32) -> String {
    format!(
        "2026-11-{:02}T{:02}:{:02}:00Z",
        1 + minutes / 1_440,
        minutes / 60 % 24,
        minutes % 60
    )
}

/// The PR in the shapes of GitHub's search answer.
fn node(who: &Account, number: u64, p: &Pr) -> Value {
    json!({
        "__typename": "PullRequest", "id": node_id(number), "number": number,
        "title": p.title, "body": p.body, "isDraft": false, "state": "OPEN",
        "createdAt": "2026-10-30T08:00:00Z", "updatedAt": time(p.updated),
        "author": { "login": who.login, "__typename": "User" },
        "repository": { "databaseId": REPO, "id": "R_soak", "nameWithOwner": "octo/app",
                        "isPrivate": false },
        "labels": { "totalCount": 0, "nodes": [] }, "comments": { "totalCount": 0 },
        "reviewDecision": "REVIEW_REQUIRED",
        "latestOpinionatedReviews": { "totalCount": 0, "nodes": [] },
        "headRefOid": p.head, "headRefName": format!("topic-{number}"),
        "isCrossRepository": false, "baseRefName": "main",
        "commits": { "nodes": [ { "commit": { "oid": p.head,
            "committedDate": time(p.updated),
            "statusCheckRollup": { "state": "SUCCESS" } } } ] },
        "viewerLatestReview": null, "isReadByViewer": true,
        "additions": 3, "deletions": 1, "changedFiles": 1, "mergeable": "MERGEABLE",
        "stack": null, "stackEntry": null
    })
}

/// One page of the section's search, or the fault.
fn search(world: &World, who: &Account, vars: &Value, fault: Option<Fault>) -> Reply {
    let from: usize = vars["after"]
        .as_str()
        .and_then(|a| a.strip_prefix("at"))
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    match fault {
        Some(Fault::Disconnect) => return Reply::Drop,
        Some(Fault::Forbidden) => {
            return Reply::Json(403, None, "{\"message\":\"Forbidden\"}".into());
        }
        Some(Fault::TooMany(secs)) => {
            return Reply::Json(
                429,
                Some(("retry-after", secs.to_string())),
                "{\"message\":\"slow down\"}".into(),
            );
        }
        Some(Fault::Malformed) => return Reply::Json(200, None, "{\"data\":{\"search\":".into()),
        Some(Fault::SecondPage) if from > 0 => {
            return Reply::Json(502, None, "{\"message\":\"Server Error\"}".into());
        }
        Some(Fault::Timeout) => {
            return Reply::After(READ_TIMEOUT + Duration::from_secs(1), Box::new(Reply::Drop));
        }
        _ => {}
    }
    // Newest update first, as `sort:updated-desc`.
    let mut rows: Vec<(&u64, &Pr)> = world.iter().collect();
    rows.sort_by_key(|(n, p)| std::cmp::Reverse((p.updated, **n)));
    // The long run's burst has more rows than a small page should hold.
    let size = PAGE.max(world.len() / 4);
    let end = (from + size).min(rows.len());
    let more = end < rows.len() && fault != Some(Fault::Short);
    let nodes: Vec<Value> = rows[from.min(end)..end]
        .iter()
        .map(|(n, p)| node(who, **n, p))
        .collect();
    let page = ok(&json!({ "data": { "search": {
        "issueCount": world.len(),
        "pageInfo": { "hasNextPage": more,
                      "endCursor": more.then(|| format!("at{end}")) },
        "nodes": nodes
    } } }));
    match fault {
        Some(Fault::Late(wait)) => Reply::After(wait, Box::new(page)),
        _ => page,
    }
}

/// Private directories that both accounts and both front-ends share.
struct Sandbox {
    root: PathBuf,
    url: String,
}

impl Sandbox {
    fn new(name: &str, host: &FakeHost) -> Self {
        let root = std::env::temp_dir().join(format!("gic-fault-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["config", "empty-bin", "cache", "state"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(
            root.join("config/config.toml"),
            format!(
                "[ui]\nstart = \"prs\"\n\n[[sections]]\ntitle = \"Soak\"\nquery = \"{QUERY}\"\n\n\
                 [alerts]\non = []\n\n[safety]\nread_only = true\n"
            ),
        )
        .unwrap();
        Self {
            root,
            url: host.url.clone(),
        }
    }

    /// An empty PATH: no real `gh` and no network.
    fn env(&self, who: &Account) -> Vec<(&'static str, String)> {
        let dir = |d: &str| self.root.join(d).display().to_string();
        vec![
            ("PATH", dir("empty-bin")),
            ("HOME", self.root.display().to_string()),
            ("GIC_CONFIG_DIR", dir("config")),
            ("GIC_CACHE_DIR", dir("cache")),
            ("GIC_STATE_DIR", dir("state")),
            ("TERM", "xterm-256color".into()),
            ("COLORTERM", "truecolor".into()),
            ("GIC_NO_UPDATE_NOTIFIER", "1".into()),
            ("GH_TOKEN", who.token.into()),
            ("GIC_DEBUG_GITHUB_URL", self.url.clone()),
            (
                "GIC_DEBUG_READ_TIMEOUT_MS",
                READ_TIMEOUT.as_millis().to_string(),
            ),
            (
                "GIC_DEBUG_READ_AGAIN_MS",
                READ_AGAIN.as_millis().to_string(),
            ),
        ]
    }

    fn cli(&self, who: &Account, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_gic"))
            .args(args)
            .current_dir(&self.root)
            .env_clear()
            .envs(self.env(who))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn sync(&self, who: &Account) -> Output {
        self.cli(who, &["pr", "list", "--section", "Soak", "--sync"])
    }

    /// The stored list as the CLI prints it, with no request.
    fn offline(&self, who: &Account) -> Value {
        let account = format!("{}@github.com", who.login);
        let out = self.cli(
            who,
            &["pr", "list", "--section", "Soak", "--account", &account],
        );
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn cache(&self, who: &Account) -> Cache {
        Cache::open(&self.root.join("cache"), &who.owner()).unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait<T>(f: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

/// What the cache holds of one account's section.
#[derive(Debug, Clone, PartialEq)]
struct Stored {
    /// Stable ID and head by number, and the title and update time.
    rows: BTreeMap<u64, (String, Option<String>, String, i64)>,
    /// When the last good sync started and ended, and what it counted.
    synced: (Option<i64>, Option<i64>, Option<bool>, Option<u64>),
    error: Option<String>,
}

fn stored(cache: &Cache) -> Stored {
    let key = Section::new("Soak", QUERY).unwrap().key;
    let view = wait(cache.section(key, 2_000)).unwrap();
    let sync = view.sync;
    Stored {
        rows: (view.prs.iter())
            .map(|p| {
                (
                    p.id.number,
                    (
                        p.id.to_string(),
                        p.details.as_ref().and_then(|d| d.head_sha.clone()),
                        p.title.clone(),
                        p.updated_at_ms,
                    ),
                )
            })
            .collect(),
        synced: sync.as_ref().map_or((None, None, None, None), |s| {
            (
                s.last_synced_at_ms,
                s.last_synced_end_ms,
                s.complete,
                s.total,
            )
        }),
        error: sync.and_then(|s| s.last_error).map(|e| e.code),
    }
}

/// The rows a whole good answer gives.
fn expected(world: &World) -> BTreeMap<u64, (String, Option<String>, String, i64)> {
    world
        .iter()
        .map(|(n, p)| {
            let at: jiff::Timestamp = time(p.updated).parse().unwrap();
            (
                *n,
                (
                    format!("pr:gh:{REPO}:{n}"),
                    Some(p.head.clone()),
                    p.title.clone(),
                    at.as_millisecond(),
                ),
            )
        })
        .collect()
}

/// The whole cache is sound: SQLite's own check, every reference, every
/// search index against its content, and no row without its owner.
fn sound(cache: &Cache, step: &str) {
    let problems = wait(cache.call(|c| {
        let fail = |e| gic_core::Error::cache("check the soak cache", e);
        let mut problems: Vec<String> = Vec::new();
        let check: String = c
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(fail)?;
        if check != "ok" {
            problems.push(format!("quick_check: {check}"));
        }
        let tables: Vec<(String, bool)> = c
            .prepare(
                "SELECT name, sql LIKE 'CREATE VIRTUAL TABLE%fts5%' FROM sqlite_schema
                  WHERE type = 'table' ORDER BY name",
            )
            .and_then(|mut s| {
                s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<_, _>>()
            })
            .map_err(fail)?;
        let mut indexes = 0;
        for (name, fts) in &tables {
            if *fts {
                // `rank = 1` compares an external-content index with its
                // content; `quick_check` does not.
                indexes += 1;
                if let Err(e) = c.execute(
                    &format!("INSERT INTO {name} ({name}, rank) VALUES ('integrity-check', 1)"),
                    [],
                ) {
                    problems.push(format!("{name}: {e}"));
                }
            }
        }
        if indexes < 10 {
            problems.push(format!("{indexes} search indexes: the check found too few"));
        }
        for (what, sql) in [
            (
                "rows whose reference is gone",
                "SELECT count(*) FROM pragma_foreign_key_check",
            ),
            (
                "members of no PR",
                "SELECT count(*) FROM section_members m
                  WHERE NOT EXISTS (SELECT 1 FROM pull_requests p WHERE p.pk = m.pr_pk)",
            ),
            (
                "members of a section never synced",
                "SELECT count(*) FROM section_members m WHERE NOT EXISTS
                   (SELECT 1 FROM sync_state s WHERE s.scope = 'section:' || m.section_key)",
            ),
            (
                "PRs of no repo",
                "SELECT count(*) FROM pull_requests p
                  WHERE NOT EXISTS (SELECT 1 FROM repos r WHERE r.repo_db_id = p.repo_db_id)",
            ),
            (
                "bodies of no PR",
                "SELECT count(*) FROM pr_bodies b
                  WHERE NOT EXISTS (SELECT 1 FROM pull_requests p WHERE p.pk = b.pr_pk)",
            ),
        ] {
            let n: i64 = c.query_row(sql, [], |r| r.get(0)).map_err(fail)?;
            if n != 0 {
                problems.push(format!("{n} {what}"));
            }
        }
        Ok(problems)
    }))
    .unwrap();
    assert!(problems.is_empty(), "{step}: {problems:?}");
}

/// Ends stored waits now, as the clock would: the short run does not
/// sleep through them. The TUI also keeps its wait in memory.
fn end_the_wait(cache: &Cache) {
    wait(cache.call(|c| {
        c.execute("UPDATE sync_state SET next_allowed_at_ms = NULL", [])
            .map_err(|e| gic_core::Error::cache("end the wait", e))
    }))
    .unwrap();
}

/// How long after the failed attempt the next one may start.
fn hold_ms(cache: &Cache) -> u64 {
    let key = Section::new("Soak", QUERY).unwrap().key;
    let sync = wait(cache.section(key, 1)).unwrap().sync.unwrap();
    let until = sync.next_allowed_at_ms.expect("a stored wait");
    u64::try_from(until - sync.last_attempt_at_ms).unwrap()
}

/// gic in its own tmux server; what it writes goes to a file, so frames
/// can be counted.
struct Tui<'a> {
    sb: &'a Sandbox,
    who: &'a Account,
    socket: String,
    out: PathBuf,
}

impl<'a> Tui<'a> {
    fn start(sb: &'a Sandbox, who: &'a Account, tmux: &str) -> Self {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tui = Self {
            sb,
            who,
            socket: format!("gic-fault-{}-{n}", std::process::id()),
            out: sb.root.join(format!("pane-{n}")),
        };
        let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', r"'\''"));
        // The pane waits for the pipe, so the first frame is in the file.
        let go = sb.root.join(format!("go-{n}"));
        let command = format!(
            "while [ ! -e {go} ]; do /bin/sleep 0.02; done; exec {bin}",
            go = quote(&go),
            bin = quote(Path::new(env!("CARGO_BIN_EXE_gic")))
        );
        let out = tui.tmux(
            tmux,
            &["new-session", "-d", "-x", "200", "-y", "50", &command],
        );
        assert!(out.status.success(), "{out:?}");
        let pipe = format!("exec /bin/cat > {}", quote(&tui.out));
        tui.tmux(tmux, &["pipe-pane", "-o", &pipe]);
        std::fs::write(&go, "").unwrap();
        tui
    }

    /// A tmux server takes its environment from the first client: gic then
    /// has the sandbox only, and the empty PATH.
    fn tmux(&self, tmux: &str, args: &[&str]) -> Output {
        Command::new(tmux)
            .args(["-f", "/dev/null", "-L", &self.socket])
            .args(args)
            .env_clear()
            .envs(self.sb.env(self.who))
            .output()
            .unwrap()
    }

    fn cmd(&self, args: &[&str]) -> Output {
        self.tmux(&tmux().expect("tmux ran before"), args)
    }

    fn screen(&self) -> String {
        String::from_utf8_lossy(&self.cmd(&["capture-pane", "-p"]).stdout).into_owned()
    }

    fn key(&self, key: &str) {
        self.cmd(&["send-keys", key]);
    }

    /// Wait until the screen passes.
    fn until(&self, what: &str, done: impl Fn(&str) -> bool) -> String {
        self.until_in(PATIENCE, what, done)
    }

    fn until_in(&self, patience: Duration, what: &str, done: impl Fn(&str) -> bool) -> String {
        let end = Instant::now() + patience;
        loop {
            let screen = self.screen();
            if done(&screen) {
                return screen;
            }
            assert!(Instant::now() < end, "never {what}:\n{screen}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Frames so far: each ends with the end of synchronized output.
    fn frames(&self) -> usize {
        std::fs::read(&self.out)
            .unwrap_or_default()
            .windows(8)
            .filter(|w| w == b"\x1b[?2026l")
            .count()
    }

    /// Press `r` until the host is asked: before the session has its
    /// provider the key only says so.
    fn refresh(&self, host: &FakeHost) {
        let before = host.asked(self.who);
        let end = Instant::now() + PATIENCE;
        while host.asked(self.who) == before {
            assert!(
                Instant::now() < end,
                "r never asked the host:\n{}",
                self.screen()
            );
            self.key("r");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Ctrl-C quits from any view.
    fn quit(self) {
        self.key("C-c");
        let end = Instant::now() + Duration::from_secs(10);
        while self.cmd(&["has-session"]).status.success() {
            assert!(Instant::now() < end, "gic did not quit:\n{}", self.screen());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Tui<'_> {
    fn drop(&mut self) {
        let _ = self.cmd(&["kill-server"]);
    }
}

fn tmux() -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("tmux"))
        .find(|p| p.is_file())
        .map(|p| p.display().to_string())
}

fn json_of(out: &Output) -> Value {
    serde_json::from_slice(&out.stderr).unwrap_or_else(|e| panic!("{e}: {out:?}"))
}

/// The rig of both runs: one host, two accounts, one directory.
struct Rig {
    host: FakeHost,
    sb: Sandbox,
    tmux: String,
    /// The short run ends stored waits; the long run waits.
    short: bool,
    /// Anna's next change gets this version.
    version: std::cell::Cell<u64>,
}

impl Rig {
    fn new(name: &str, short: bool) -> Option<Self> {
        let Some(tmux) = tmux() else {
            assert!(
                std::env::var_os("GIC_REQUIRE_TMUX").is_none(),
                "GIC_REQUIRE_TMUX is set but tmux is not installed"
            );
            eprintln!("tmux not installed; skipped");
            return None;
        };
        let host = FakeHost::start();
        let sb = Sandbox::new(name, &host);
        for (who, n) in [(&ANNA, 14), (&BERT, 9)] {
            host.world(who, |w| {
                w.extend((1..=n).map(|i| (i, pr(who.login, i, 1))));
            });
            let out = sb.sync(who);
            assert!(out.status.success(), "{out:?}");
        }
        let rig = Self {
            host,
            sb,
            tmux,
            short,
            version: std::cell::Cell::new(1),
        };
        // Bert synced last; Anna is the last account again.
        assert!(rig.sb.sync(&ANNA).status.success());
        rig.apart("at the start");
        Some(rig)
    }

    /// Both caches hold their own rows only, and are sound.
    fn apart(&self, step: &str) {
        let (a, b) = (self.sb.cache(&ANNA), self.sb.cache(&BERT));
        assert_ne!(a.path(), b.path());
        let bert = self.host.world(&BERT, |w| expected(w));
        assert_eq!(stored(&b).rows, bert, "{step}: the other account's rows");
        assert_eq!(stored(&b).error, None, "{step}: the other account's error");
        for (cache, other) in [(&a, "bert"), (&b, "anna")] {
            let found = wait(cache.search(other.into(), 10)).unwrap().total;
            assert_eq!(found, 0, "{step}: {other} in the other account's search");
            let text = wait(cache.search("version1".into(), 10)).unwrap().total;
            assert!(text > 0, "{step}: the search finds nothing at all");
            sound(cache, step);
        }
    }

    /// The host changes: one PR changes, one leaves the search, and one
    /// arrives.
    fn change(&self) {
        self.version.set(self.version.get() + 1);
        let version = self.version.get();
        self.host.world(&ANNA, |w| {
            let numbers: Vec<u64> = w.keys().copied().collect();
            let changed = numbers[numbers.len() / 2];
            w.insert(changed, pr("anna", changed, version));
            w.remove(&numbers[0]);
            let new = numbers[numbers.len() - 1] + 1;
            w.insert(new, pr("anna", new, version));
        });
    }

    /// One fault, met by the TUI, then by the CLI, and one recovery.
    fn round(&self, fault: Fault) {
        let step = format!("{fault:?}");
        let cache = self.sb.cache(&ANNA);
        let good = stored(&cache);
        assert_eq!(good.error, None, "{step}: a clean start");
        let tui = Tui::start(&self.sb, &ANNA, &self.tmux);
        tui.until("the list", |s| s.contains("anna change"));
        // A row chosen before the fault stays chosen through it.
        for _ in 0..2 {
            tui.key("j");
        }
        let chosen = chosen(&tui);
        // The host moves on, and then fails: what gic holds is now old.
        self.change();
        let old_world = good.rows.clone();
        self.host.set(Some(fault));
        tui.refresh(&self.host);
        match fault {
            Fault::Late(_) => self.late(&tui, &cache, &good, &step),
            Fault::Short => {
                // The first page of a short answer is real news; the rest
                // of the list stays and nobody is removed.
                wait_for("a short sync stored", || {
                    stored(&cache).synced.0 > good.synced.0
                });
                self.kept(&cache, &old_world, &step);
                let now = stored(&cache);
                assert_eq!(now.synced.2, Some(false), "{step}: not complete");
            }
            _ => {
                let code = fault.says().unwrap().1;
                let screen = tui.until("the error and the age", |s| {
                    s.contains("sync failed") && s.contains("showing data from")
                });
                assert!(
                    screen.contains("anna change"),
                    "{step}: the rows stay on screen"
                );
                wait_for("the stored error", || stored(&cache).error.is_some());
                let now = stored(&cache);
                assert_eq!(now.error.as_deref(), Some(code), "{step}: the TUI's error");
                // A first page with PRs the old list did not hold leaves
                // the list not complete, with the old time and total (#799).
                let mut synced = good.synced;
                if now.rows.keys().any(|n| !old_world.contains_key(n)) {
                    synced.2 = Some(false);
                }
                assert_eq!(now.synced, synced, "{step}: no false sync");
                if let Fault::TooMany(secs) = fault {
                    let held = hold_ms(&cache);
                    assert!(held >= secs * 1_000, "{step}: holds for {held} ms");
                }
                if fault == Fault::SecondPage {
                    self.kept(&cache, &old_world, &step);
                } else {
                    assert_eq!(now.rows, old_world, "{step}: the rows stay whole");
                }
                self.by_the_cli(&tui, fault, &good, &step);
            }
        }
        assert_eq!(chosen_now(&tui), chosen, "{step}: the chosen row");
        // Bert's command in the middle of it: his own host, his own cache.
        let bert = self.sb.sync(&BERT);
        assert!(
            bert.status.success(),
            "{step}: the other account syncs: {bert:?}"
        );
        self.apart(&step);
        self.recover(&tui, &cache, &step);
        if matches!(fault, Fault::Late(_)) {
            self.idle(&tui, &step);
        }
        tui.quit();
        self.apart(&step);
    }

    /// While an answer is late the old rows stay, to the CLI too, with
    /// their age; then the whole answer applies.
    fn late(&self, tui: &Tui, cache: &Cache, good: &Stored, step: &str) {
        let held = self.sb.offline(&ANNA);
        assert_eq!(count(&held), good.rows.len(), "{step}: rows while it waits");
        tui.key("j");
        tui.key("k");
        assert_eq!(stored(cache), *good, "{step}: nothing moves while it waits");
        let want = self.host.world(&ANNA, |w| expected(w));
        wait_for("the late answer", || stored(cache).rows == want);
    }

    /// A partial read may store whole rows it got; it removes none, and
    /// each row is one the host gave, then or now.
    fn kept(
        &self,
        cache: &Cache,
        old: &BTreeMap<u64, (String, Option<String>, String, i64)>,
        step: &str,
    ) {
        let now = stored(cache).rows;
        let new = self.host.world(&ANNA, |w| expected(w));
        for (n, row) in old {
            assert!(
                now.get(n) == Some(row) || (now.contains_key(n) && now.get(n) == new.get(n)),
                "{step}: #{n} was {row:?} and is {:?}",
                now.get(n)
            );
        }
        for (n, row) in &now {
            assert!(
                old.get(n) == Some(row) || new.get(n) == Some(row),
                "{step}: #{n} is {row:?}, which the host never said"
            );
        }
    }

    /// The CLI meets the same fault: its exit status and error, the rows
    /// as they were, and the cached list still readable with its age.
    fn by_the_cli(&self, tui: &Tui, fault: Fault, good: &Stored, step: &str) {
        let cache = self.sb.cache(&ANNA);
        let before = stored(&cache);
        let asked = self.host.asked(&ANNA);
        let out = self.sb.sync(&ANNA);
        let (exit, code) = fault.says().unwrap();
        assert_eq!(out.status.code(), Some(exit), "{step}: {out:?}");
        assert_eq!(json_of(&out)["error"]["code"], code, "{step}: {out:?}");
        if matches!(fault, Fault::TooMany(_)) {
            // The TUI's stored hold binds the CLI: it asks for nothing.
            assert_eq!(self.host.asked(&ANNA), asked, "{step}: no request");
        } else {
            assert!(
                self.host.asked(&ANNA) > asked,
                "{step}: the CLI met the host"
            );
        }
        let now = stored(&cache);
        assert_eq!(now.rows, before.rows, "{step}: the CLI's failure");
        // What the TUI's fault left (a page can leave the list not
        // complete, #799), with the last good sync's time and total.
        assert_eq!(now.synced, before.synced, "{step}: no false sync");
        let facts = |s: &Stored| (s.synced.0, s.synced.1, s.synced.3);
        assert_eq!(facts(&now), facts(good), "{step}: no false sync");
        assert_eq!(now.error.as_deref(), Some(code), "{step}");
        let list = self.sb.offline(&ANNA);
        assert_eq!(
            count(&list),
            before.rows.len(),
            "{step}: the CLI reads the rows"
        );
        // The age and the failure are in the record.
        let meta = &list["meta"];
        assert_eq!(
            meta["synced_at_ms"],
            json!(good.synced.0),
            "{step}: {meta:#}"
        );
        assert!(
            tui.screen().contains("sync failed"),
            "{step}: the TUI still says it"
        );
    }

    /// The host answers again: one whole sync applies what changed, and
    /// what left, and clears the error on both front-ends.
    fn recover(&self, tui: &Tui, cache: &Cache, step: &str) {
        self.host.set(None);
        if self.short {
            end_the_wait(cache);
        } else {
            let end = Instant::now() + Duration::from_secs(120);
            loop {
                let out = self.sb.sync(&ANNA);
                if out.status.success() {
                    break;
                }
                // Only a rate limit may still hold it.
                assert_eq!(out.status.code(), Some(5), "{step}: {out:?}");
                assert!(Instant::now() < end, "{step}: the hold never ended");
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        let good = stored(cache).synced.0;
        let out = self.sb.sync(&ANNA);
        assert!(out.status.success(), "{step}: recovery: {out:?}");
        let want = self.host.world(&ANNA, |w| expected(w));
        let now = stored(cache);
        assert_eq!(now.rows, want, "{step}: updates and removals apply");
        assert_eq!(now.error, None, "{step}: the error is gone");
        assert!(
            now.synced.0 > good && now.synced.2 == Some(true),
            "{step}: {now:?}"
        );
        assert_eq!(now.synced.3, Some(want.len() as u64), "{step}");
        // The TUI shows what the other process stored, with no key: after
        // a failure it looks at the cache every `READ_AGAIN` (#760).
        let newest = want.values().max_by_key(|r| r.3).unwrap().2.clone();
        tui.until_in(2 * PATIENCE, "the recovered list", |s| {
            s.contains(&newest) && !s.contains("sync failed")
        });
    }

    /// Nothing happens: the marks of the last change have faded (3 s), and
    /// no animation runs on. A frame each 30 s keeps ages true, and one
    /// for each read that ends.
    fn idle(&self, tui: &Tui, step: &str) {
        std::thread::sleep(Duration::from_secs(5));
        let before = tui.frames();
        assert!(before > 0, "{step}: the pane's output counts frames");
        std::thread::sleep(Duration::from_secs(4));
        let drawn = tui.frames() - before;
        eprintln!("idle: {drawn} frames in 4 s");
        assert!(drawn <= 6, "{step}: {drawn} frames in 4 s with no event");
    }

    /// Many changed and new PRs at once, with bodies; then the WAL goes
    /// back under 1 MB after a checkpoint while the TUI runs.
    fn burst(&self, rows: u64) {
        let cache = self.sb.cache(&ANNA);
        let tui = Tui::start(&self.sb, &ANNA, &self.tmux);
        tui.until("the list", |s| s.contains("anna change"));
        tui.key("j");
        let chosen = chosen(&tui);
        // A slow reader: the WAL cannot start over while it reads.
        let reader = self.sb.cache(&ANNA);
        let run = |sql: &'static str| {
            wait(reader.call(move |c| {
                c.execute_batch(sql)
                    .map_err(|e| gic_core::Error::cache("the slow reader", e))
            }))
            .unwrap();
        };
        run("BEGIN; SELECT count(*) FROM pull_requests;");
        self.version.set(self.version.get() + 1);
        let version = self.version.get();
        self.host.world(&ANNA, |w| {
            for n in 5_000..5_000 + rows {
                let mut p = pr("anna", n, version);
                p.updated = u32::try_from(20_000 + n - 5_000).unwrap();
                p.body = burst_body(n);
                w.insert(n, p);
            }
        });
        tui.refresh(&self.host);
        // The CLI writes the same rows at the same time.
        let out = self.sb.sync(&ANNA);
        assert!(out.status.success(), "burst: {out:?}");
        let want = self.host.world(&ANNA, |w| expected(w));
        wait_for("the burst", || {
            let now = stored(&cache);
            now.rows == want && now.error.is_none()
        });
        // The new rows come over the chosen one, which stays in sight.
        let all = format!(" Soak {} ", want.len());
        tui.until("the burst's rows", |s| s.contains(&all));
        assert_eq!(chosen_now(&tui), chosen, "burst: the chosen row");
        // The newest is first, whatever page it came with (#761): the
        // changed rows' marks hold the others in place.
        let newest = want.values().max_by_key(|r| r.3).unwrap().2.clone();
        tui.key("g");
        tui.until("the newest row first", |s| s.contains(&newest));
        let wal = PathBuf::from(format!("{}-wal", cache.path().display()));
        let size = || std::fs::metadata(&wal).map_or(0, |m| m.len());
        let largest = size();
        assert!(largest > 1_000_000, "the burst fills the WAL: {largest}");
        run("COMMIT");
        wait_for("a checkpoint under 1 MB", || {
            checkpoint(&cache);
            size() < 1_000_000
        });
        eprintln!(
            "burst of {rows}: WAL {largest} bytes, after a checkpoint {}",
            size()
        );
        tui.quit();
        self.apart("burst");
        // The burst leaves the search again: every row of it goes.
        self.host.world(&ANNA, |w| w.retain(|n, _| *n < 5_000));
        assert!(self.sb.sync(&ANNA).status.success());
        let want = self.host.world(&ANNA, |w| expected(w));
        assert_eq!(stored(&cache).rows, want, "the burst left");
    }

    fn end(self) {
        self.apart("at the end");
        for who in [&ANNA, &BERT] {
            // It checks every account's cache, with the environment's token.
            let out = self.sb.cli(who, &["doctor", "--full"]);
            assert!(
                out.status.success(),
                "doctor: {}",
                String::from_utf8_lossy(&out.stdout)
            );
            let cache = self.sb.cache(who);
            let wal = PathBuf::from(format!("{}-wal", cache.path().display()));
            checkpoint(&cache);
            let size = std::fs::metadata(&wal).map_or(0, |m| m.len());
            assert!(size < 1_000_000, "{}: WAL {size}", who.login);
        }
        let s = self.host.state.lock().unwrap();
        assert_eq!(s.mutations, 0, "read-only: no write went out");
        eprintln!("requests: {}, not served: {:?}", s.requests, s.other);
    }
}

fn checkpoint(cache: &Cache) {
    wait(cache.call(|c| {
        c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(|e| gic_core::Error::cache("checkpoint", e))
    }))
    .unwrap();
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// About 4 KB of words that no other body holds: the search indexes grow
/// with it too.
fn burst_body(n: u64) -> String {
    let words: Vec<String> = (0..400)
        .map(|i| format!("{:x}", (n * 1_000 + i).wrapping_mul(2_654_435_761)))
        .collect();
    format!("annabody{n} {}", words.join(" "))
}

fn count(list: &Value) -> usize {
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["type"] == "pr")
        .count()
}

/// The chosen PR: the preview beside the list names it.
fn chosen_now(tui: &Tui) -> Option<String> {
    tui.screen()
        .lines()
        .flat_map(|l| {
            l.split_whitespace()
                .filter(|w| w.starts_with("octo/app#"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .next()
}

fn chosen(tui: &Tui) -> Option<String> {
    let first = tui.until("the preview", |s| s.contains("octo/app#"));
    drop(first);
    // The moves before this settle: the same answer twice.
    let mut last = chosen_now(tui);
    let end = Instant::now() + PATIENCE;
    loop {
        std::thread::sleep(Duration::from_millis(150));
        let now = chosen_now(tui);
        if now.is_some() && now == last {
            return now;
        }
        assert!(Instant::now() < end, "no chosen row:\n{}", tui.screen());
        last = now;
    }
}

/// Two halves, so the short run's tests share its time.
const FAULTS: [[Fault; 4]; 2] = [
    [
        Fault::Disconnect,
        Fault::Forbidden,
        Fault::TooMany(2),
        Fault::Malformed,
    ],
    [
        Fault::SecondPage,
        Fault::Short,
        Fault::Timeout,
        Fault::Late(Duration::from_secs(2)),
    ],
];

fn short_run(name: &str, faults: [Fault; 4]) -> Option<Rig> {
    let rig = Rig::new(name, true)?;
    for fault in faults {
        let began = Instant::now();
        rig.round(fault);
        eprintln!("{fault:?}: {:?}", began.elapsed());
    }
    Some(rig)
}

/// Answers the client cannot use: the rows, their age and the error.
#[test]
fn the_cache_survives_refusals_and_a_lost_connection() {
    if let Some(rig) = short_run("refusals", FAULTS[0]) {
        rig.end();
    }
}

/// Answers that come in part or late, and a burst of 800 rows.
#[test]
fn the_cache_survives_partial_and_late_answers_and_a_burst() {
    if let Some(rig) = short_run("partial", FAULTS[1]) {
        rig.burst(800);
        rig.end();
    }
}

/// The same for `GIC_SOAK_MINUTES` (default 10), with real waits: the
/// hold after a rate limit ends by itself. Run by hand. With
/// `GIC_SOAK_KEEP=<folder>` it keeps a copy of the cache after each burst.
#[test]
#[ignore = "runs for minutes; by hand"]
fn the_cache_survives_faults_for_minutes() {
    let minutes: u64 = std::env::var("GIC_SOAK_MINUTES")
        .ok()
        .and_then(|m| m.parse().ok())
        .unwrap_or(10);
    let Some(rig) = Rig::new("long", false) else {
        return;
    };
    let end = Instant::now() + Duration::from_secs(minutes * 60);
    let mut rounds = 0;
    while Instant::now() < end {
        for fault in FAULTS.into_iter().flatten() {
            rig.round(fault);
            rounds += 1;
        }
        rig.burst(900);
        let cache = rig.sb.cache(&ANNA);
        let size = std::fs::metadata(cache.path()).unwrap().len();
        eprintln!("{rounds} faults: cache {size} bytes");
        if let Some(dir) = std::env::var_os("GIC_SOAK_KEEP") {
            checkpoint(&cache);
            let to = Path::new(&dir).join(format!("cache-{rounds}.db"));
            std::fs::copy(cache.path(), to).unwrap();
        }
    }
    rig.end();
}
