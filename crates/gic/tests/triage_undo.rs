//! #684: the Triage tab's undo after a send. The real session, cache,
//! GitHub client and app, wired as `gic` wires them, against a fake
//! GitHub on a loopback port that holds one issue: what a mutation
//! changes, the next read shows. Keys in, frames and mutations out.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent};
use gic_core::cache::{Cache, Owner, RepoRecord};
use gic_core::config::IconSet;
use gic_core::issues::Tab;
use gic_core::provider::{Guarded, Provider as _};
use gic_core::session::{self, Command, Connected, Section, Update};
use gic_core::triage::{TriageConfig, TriageRepo, Write, send};
use gic_github::{Client, GitHub, Pacing};
use gic_proto::{AccountId, Host, IssueId};
use gic_tui::app::App;
use gic_tui::theme::Theme;
use httpmock::{HttpMockRequest, HttpMockResponse, MockServer};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::{Value, json};
use tokio::sync::mpsc;

const REPO: u64 = 699_532_645;
const NUMBER: u64 = 23_275;
const ID: &str = "I_kwDOKbIFZc8AAAABgBR_1g";

/// The time of the fixtures (2026-11-17T14:00:00Z), and on from there.
fn clock() -> i64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);
    1_794_924_000_000 + i64::try_from(start.elapsed().as_millis()).unwrap()
}

/// After the writes, before the test's clock.
const COMMENTED: &str = "2026-11-17T13:55:00Z";

/// One issue as GitHub holds it, and the writes it took.
#[derive(Default)]
struct Issue {
    closed: bool,
    locked: bool,
    writes: Vec<String>,
    /// The reporter commented, after the writes.
    commented: bool,
    /// A label it has from another person.
    label: Option<&'static str>,
}

impl Issue {
    /// GitHub moves `updatedAt` with each write.
    fn updated(&self) -> String {
        match self.writes.len() {
            _ if self.commented => COMMENTED.into(),
            0 => "2026-11-17T11:44:37Z".into(),
            n => format!("2026-11-17T13:50:{n:02}Z"),
        }
    }

    /// The issue's row (astral-sh/uv, 2026-11-17), as it is now.
    fn node(&self) -> Value {
        let page: Value = serde_json::from_str(include_str!(
            "../../github/tests/fixtures/triage_issues_uv.json"
        ))
        .unwrap();
        let mut node = (page["data"]["node"]["issues"]["nodes"]
            .as_array()
            .unwrap()
            .iter())
        .find(|n| n["number"] == NUMBER)
        .unwrap()
        .clone();
        node["updatedAt"] = json!(self.updated());
        node["locked"] = json!(self.locked);
        // As GitHub says for a viewer with triage permission.
        for may in [
            "viewerCanLabel",
            "viewerCanClose",
            "viewerCanAssign",
            "viewerCanType",
        ] {
            node[may] = json!(true);
        }
        if self.closed {
            node["state"] = json!("CLOSED");
            node["stateReason"] = json!("NOT_PLANNED");
            node["closedAt"] = json!("2026-11-17T13:50:01Z");
        }
        node
    }

    fn answer(&mut self, query: &str, vars: &Value) -> Value {
        if query.starts_with("mutation") {
            let field = (query.split(['{', '(']).nth(2).unwrap_or_default())
                .trim()
                .to_owned();
            match field.as_str() {
                "closeIssue" => self.closed = true,
                "reopenIssue" => self.closed = false,
                "lockLockable" => self.locked = true,
                "unlockLockable" => self.locked = false,
                _ => {}
            }
            self.writes.push(field.clone());
            let issue = json!({ "id": ID, "locked": self.locked, "__typename": "Issue" });
            let done = json!({ "issue": issue, "lockedRecord": issue, "unlockedRecord": issue, "labelable": issue });
            return json!({ "data": { field: done } });
        }
        // The prepare step's read, and the send's.
        if query.contains("viewer { login }") && query.contains("stateReason updatedAt locked") {
            let mut v: Value = serde_json::from_str(include_str!(
                "../../github/tests/fixtures/issue_write_context_uv_22579.json"
            ))
            .unwrap();
            let repo = &mut v["data"]["repository"];
            repo["viewerPermission"] = json!("TRIAGE");
            repo["issue"] = json!({
                "id": ID, "number": NUMBER,
                "state": if self.closed { "CLOSED" } else { "OPEN" },
                "stateReason": if self.closed { json!("NOT_PLANNED") } else { Value::Null },
                "updatedAt": self.updated(), "locked": self.locked,
                "labels": { "totalCount": self.label.iter().count(), "nodes":
                    self.label.iter().map(|l| json!({ "id": format!("L_{l}"), "name": l }))
                        .collect::<Vec<_>>() },
                "assignedActors": { "totalCount": 0, "nodes": [] }
            });
            return v;
        }
        if query.contains("label(name: $label)") {
            let name = vars["label"].as_str().unwrap();
            return json!({ "data": { "repository": { "label":
                { "id": format!("L_{name}"), "name": name } } } });
        }
        if query.contains("...TriageRepo") {
            let v: Value = serde_json::from_str(include_str!(
                "../../github/tests/fixtures/triage_repos.json"
            ))
            .unwrap();
            let mut repo = v["data"]["nodes"][0].clone();
            repo["viewerPermission"] = json!("TRIAGE");
            return json!({ "data": { "nodes": [repo] } });
        }
        // The repo's open issues.
        if query.contains("...IssueTriage") {
            let nodes = if self.closed {
                vec![]
            } else {
                vec![self.node()]
            };
            return json!({ "data": { "node": { "__typename": "Repository", "issues": {
                "totalCount": nodes.len(),
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": nodes
            } } } });
        }
        if query.contains("search(") {
            return json!({ "data": { "search": { "issueCount": 0, "nodes": [],
                "pageInfo": { "hasNextPage": false, "endCursor": null } } } });
        }
        // The read after the send.
        if query.contains("...IssueDetail") {
            let v: Value = serde_json::from_str(include_str!(
                "../../github/tests/fixtures/issue_detail_uv_22579.json"
            ))
            .unwrap();
            let mut detail = v["data"]["repository"]["issue"].clone();
            for (k, v) in self.node().as_object().unwrap() {
                detail[k] = v.clone();
            }
            if self.commented {
                let mut comment = detail["conversation"]["nodes"][0].clone();
                comment["id"] = json!("IC_after");
                comment["createdAt"] = json!(COMMENTED);
                comment["updatedAt"] = json!(COMMENTED);
                comment["author"] = detail["author"].clone();
                detail["conversation"]["totalCount"] = json!(2);
                detail["conversation"]["nodes"]
                    .as_array_mut()
                    .unwrap()
                    .push(comment);
            }
            return json!({ "data": { "node": detail } });
        }
        json!({ "data": null, "errors": [{ "type": "NOT_FOUND", "message": "not served by the fake" }] })
    }
}

/// The app, the session behind it, and the terminal it draws to.
struct Tui {
    app: App,
    updates: mpsc::Receiver<Update>,
    commands: mpsc::Receiver<Command>,
    session: mpsc::Sender<Command>,
    term: Terminal<TestBackend>,
}

impl Tui {
    fn screen(&mut self) -> String {
        self.app.set_now(clock());
        let app = &mut self.app;
        let frame = self.term.draw(|f| app.render_linked(f)).unwrap();
        let (w, h) = (frame.area.width, frame.area.height);
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    async fn forward(&mut self) {
        while let Ok(c) = self.commands.try_recv() {
            self.session.send(c).await.unwrap();
        }
    }

    async fn press(&mut self, key: KeyCode) {
        self.app.set_now(clock());
        self.app.handle_key(KeyEvent::from(key));
        self.forward().await;
    }

    /// Take updates until the screen holds `says`.
    async fn until(&mut self, says: &str) {
        self.until_one(&[says]).await;
    }

    /// The first of `says` that the screen holds.
    async fn until_one<'a>(&mut self, says: &[&'a str]) -> &'a str {
        let end = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let screen = self.screen();
            self.forward().await;
            if let Some(found) = says.iter().find(|s| screen.contains(**s)) {
                return found;
            }
            match tokio::time::timeout_at(end, self.updates.recv()).await {
                Ok(Some(u)) => {
                    self.app.set_now(clock());
                    self.app.update(&u);
                    self.forward().await;
                }
                _ => panic!("never {says:?} on the screen:\n{screen}"),
            }
        }
    }

    /// `!` and Enter (close, lock), then send it.
    async fn close_and_lock(&mut self) {
        self.press(KeyCode::Char('I')).await;
        self.press(KeyCode::Char('2')).await;
        self.until("#23275").await;
        self.press(KeyCode::Char('!')).await;
        self.until("Spam or slop").await;
        self.press(KeyCode::Enter).await;
        self.until("STAGED").await;
        self.press(KeyCode::Char('w')).await;
        self.until("y sends 2 writes").await;
        self.press(KeyCode::Char('y')).await;
        self.until("u stages the inverse").await;
    }
}

fn owner() -> Owner {
    Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: 4242,
        },
        login: "gic-viewer".into(),
        scopes: "read:org,repo".into(),
    }
}

/// A cache that knows the repo, and a client of the fake GitHub.
async fn github(
    test: &str,
) -> (
    PathBuf,
    Cache,
    Guarded<GitHub>,
    Arc<Mutex<Issue>>,
    MockServer,
) {
    let root = std::env::temp_dir().join(format!("gic-triage-undo-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let cache = Cache::open(&root, &owner()).unwrap();
    // The repo, so its name is known without a lookup.
    let repo = TriageRepo {
        repo: RepoRecord {
            db_id: REPO,
            node_id: "R_kgDOKbIFZQ".into(),
            full_name: "astral-sh/uv".into(),
            is_private: false,
        },
        permission: Some("TRIAGE".into()),
        has_issues: true,
        archived: false,
        creation_policy: None,
        labels_total: 0,
        labels: Vec::new(),
        issue_types: None,
    };
    cache
        .record_triage_repos(vec![repo], clock() - 60_000)
        .await
        .unwrap();

    let host = Arc::new(Mutex::new(Issue::default()));
    let server = MockServer::start_async().await;
    let issue = host.clone();
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.respond_with(move |req: &HttpMockRequest| {
                let body: Value = serde_json::from_slice(req.body_ref()).unwrap_or_default();
                let query = body["query"].as_str().unwrap_or_default().trim_start();
                let answer = issue.lock().unwrap().answer(query, &body["variables"]);
                HttpMockResponse::builder()
                    .status(200)
                    .body(answer.to_string())
                    .build()
            });
        })
        .await;
    let provider = client(&server);
    (root, cache, provider, host, server)
}

/// A client of the fake GitHub.
fn client(server: &MockServer) -> Guarded<GitHub> {
    let client = Client::for_local_test(
        &format!("{}/graphql", server.base_url()),
        secrecy::SecretString::from("gic-test-not-a-token".to_owned()),
        Pacing {
            min_gap: Duration::ZERO,
            mutation_gap: Duration::ZERO,
            retries: 0,
            ..Pacing::default()
        },
    )
    .unwrap();
    Guarded::new(GitHub::new(client), false)
}

/// The session and the app on them, as `gic` wires them.
fn tui(cache: &Cache, provider: Guarded<GitHub>) -> Tui {
    let provider = Mutex::new(Some(provider));
    let sections = vec![Section::new("Mine", "is:pr is:open author:@me").unwrap()];
    let tabs = vec![Tab::new("Bugs", "is:issue is:open repo:astral-sh/uv").unwrap()];
    let (updates_tx, updates) = mpsc::channel(256);
    let (app_tx, commands) = mpsc::channel(256);
    let (session_tx, session_rx) = mpsc::channel(256);
    let label = "gic-viewer@github.com".to_owned();
    let connected = (cache.clone(), label.clone());
    tokio::spawn(session::run(
        Some((cache.clone(), label)),
        session::Setup {
            sections: sections.clone(),
            state_dir: None,
            repos: Vec::new(),
            alerts: Vec::new(),
            doctor: None,
            config_file: None,
            scopes: Vec::new(),
            warm_sections: false,
            issue_tabs: tabs.clone(),
            triage: TriageConfig {
                repos: vec!["astral-sh/uv".into()],
                ..TriageConfig::default()
            },
        },
        move |_rebuild| {
            let provider = provider.lock().unwrap().take();
            let (cache, label) = connected.clone();
            async move {
                Ok(Connected {
                    provider: provider.expect("one connect"),
                    cache,
                    label,
                })
            }
        },
        session_rx,
        updates_tx,
        clock,
    ));
    let mut app = App::new(Theme::new(IconSet::Unicode, false), sections, app_tx);
    app.set_time_zone(jiff::tz::TimeZone::UTC);
    app.set_issue_tabs(tabs);
    Tui {
        app,
        updates,
        commands,
        session: session_tx,
        term: Terminal::new(TestBackend::new(160, 40)).unwrap(),
    }
}

/// #684: a close and a lock sent, then `u` in the dialog and `w`: GitHub
/// gets reopen and unlock, once each.
#[tokio::test(flavor = "multi_thread")]
async fn undo_after_a_send_reopens_and_unlocks() {
    let (root, cache, provider, host, _server) = github("send").await;
    let mut tui = tui(&cache, provider);
    let writes = || host.lock().unwrap().writes.clone();

    tui.close_and_lock().await;
    assert_eq!(writes(), ["closeIssue", "lockLockable"]);

    // Take it back.
    tui.press(KeyCode::Char('u')).await;
    tui.until("staged the inverse").await;
    tui.until("STAGED").await;
    assert_eq!(writes().len(), 2, "staged, not sent");
    tui.press(KeyCode::Char('w')).await;
    tui.until("y sends 2 writes").await;
    let screen = tui.screen();
    assert!(!screen.contains("changed on GitHub"), "{screen}");
    tui.press(KeyCode::Char('y')).await;
    tui.until(" Sent").await;
    assert_eq!(
        writes(),
        [
            "closeIssue",
            "lockLockable",
            "reopenIssue",
            "unlockLockable"
        ]
    );
    {
        let issue = host.lock().unwrap();
        assert!(!issue.closed && !issue.locked);
    }

    drop(tui);
    let _ = std::fs::remove_dir_all(&root);
}

/// Review of #734: the reporter comments after the close, before `u`. The
/// confirm holds the reopen and names the comment, never the viewer's own
/// close.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_undo_names_what_came_after_the_send() {
    let (root, cache, provider, host, _server) = github("held").await;
    let mut tui = tui(&cache, provider);
    tui.close_and_lock().await;
    host.lock().unwrap().commented = true;
    tui.press(KeyCode::Char('u')).await;
    tui.until("staged the inverse").await;
    tui.until("STAGED").await;
    tui.press(KeyCode::Char('w')).await;
    tui.until("y sends 0 writes").await;
    let screen = tui.screen();
    // The dialog wraps the words.
    let words = "changed since you decided: rakhimovv (reporter) ";
    assert!(screen.contains(words), "{screen}");
    assert!(screen.contains("│ commented "), "{screen}");
    assert!(!screen.contains("closed it"), "{screen}");
    assert_eq!(host.lock().unwrap().writes.len(), 2);
    drop(tui);
    let _ = std::fs::remove_dir_all(&root);
}

/// Review of #734: a label another person added before the send is in no
/// step, so the inverse does not remove it.
#[tokio::test(flavor = "multi_thread")]
async fn the_inverse_takes_back_only_the_steps_sent() {
    let (root, cache, gh, host, _server) = github("steps").await;
    let read = {
        let ask = gic_core::triage::RepoAsk {
            node_id: "R_kgDOKbIFZQ".into(),
            full_name: "astral-sh/uv".into(),
            intake: None,
            limit: 10,
        };
        gh.triage_issues(&ask).await.unwrap()
    };
    cache
        .record_triage_read(REPO, clock(), clock(), read)
        .await
        .unwrap();
    host.lock().unwrap().label = Some("bug");
    let id = IssueId {
        host: Host::github_com(),
        repo_db_id: REPO,
        number: NUMBER,
    };
    let names = vec!["bug".to_owned(), "cli".to_owned()];
    let seen = host.lock().unwrap().updated();
    let comment = Write::Comment {
        body: "Thanks".into(),
        asks_info: false,
    };
    cache
        .stage_triage(id, seen, vec![comment, Write::AddLabels { names }], clock())
        .await
        .unwrap();
    let staged = cache.triage_staged().await.unwrap();
    let none = std::collections::HashMap::new();
    let prepared = send::prepare(&gh, &cache, staged, &none, clock)
        .await
        .unwrap();
    let sent = send::send(&gh, &cache, &prepared.plans, &[], clock, &|_| {}).await;
    assert_eq!(
        host.lock().unwrap().writes,
        ["addComment", "addLabelsToLabelable"]
    );
    let names = vec!["cli".to_owned()];
    assert_eq!(sent.issues[0].inverse, [Write::RemoveLabels { names }]);
    assert_eq!(sent.issues[0].stays, ["the comment"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// Review of #734: an inverse without its reopen (`d` in its list) sees the
/// close it knows as no change: the confirm names the reporter's comment.
/// A close after what the decision saw is one.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_close_after_the_decision_is_a_change() {
    for (seen, says) in [
        ("2026-11-17T13:50:01Z", "rakhimovv (reporter) commented"),
        ("2026-11-17T11:44:37Z", "closed it"),
    ] {
        let (root, cache, gh, host, _server) = github("close").await;
        let ask = gic_core::triage::RepoAsk {
            node_id: "R_kgDOKbIFZQ".into(),
            full_name: "astral-sh/uv".into(),
            intake: None,
            limit: 10,
        };
        let read = gh.triage_issues(&ask).await.unwrap();
        cache
            .record_triage_read(REPO, clock(), clock(), read)
            .await
            .unwrap();
        {
            let mut h = host.lock().unwrap();
            (h.closed, h.commented, h.label) = (true, true, Some("bug"));
        }
        let id = IssueId {
            host: Host::github_com(),
            repo_db_id: REPO,
            number: NUMBER,
        };
        let names = vec!["bug".to_owned()];
        cache
            .stage_triage(
                id,
                seen.into(),
                vec![Write::RemoveLabels { names }],
                clock(),
            )
            .await
            .unwrap();
        let staged = cache.triage_staged().await.unwrap();
        let none = std::collections::HashMap::new();
        let prepared = send::prepare(&gh, &cache, staged, &none, clock)
            .await
            .unwrap();
        let changed = prepared.batch.issues[0].changed.clone().unwrap();
        assert!(changed.contains(says), "{seen}: {changed}");
        drop(cache);
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// #747: after a restart the confirm of a staged undo still names what it
/// leaves: the comment sent with the close.
#[tokio::test(flavor = "multi_thread")]
async fn a_staged_undo_names_what_it_leaves_after_a_restart() {
    let (root, cache, gh, host, server) = github("restart").await;
    let mut tui_1 = tui(&cache, gh);
    tui_1.press(KeyCode::Char('I')).await;
    tui_1.press(KeyCode::Char('2')).await;
    tui_1.until("#23275").await;
    let id = IssueId {
        host: Host::github_com(),
        repo_db_id: REPO,
        number: NUMBER,
    };
    let seen = host.lock().unwrap().updated();
    let comment = Write::Comment {
        body: "Thanks".into(),
        asks_info: false,
    };
    let close = Write::Close {
        why: gic_core::triage::CloseWhy::NotPlanned,
        duplicate_of: None,
    };
    cache
        .stage_triage(id, seen, vec![comment, close], clock())
        .await
        .unwrap();
    // The tab reads the decision.
    tui_1.press(KeyCode::Char('1')).await;
    tui_1.press(KeyCode::Char('2')).await;
    tui_1.until("STAGED").await;
    tui_1.press(KeyCode::Char('w')).await;
    tui_1.until("y sends 2 writes").await;
    tui_1.press(KeyCode::Char('y')).await;
    tui_1.until("u stages the inverse").await;
    tui_1.press(KeyCode::Char('u')).await;
    tui_1.until("staged the inverse").await;
    drop(tui_1);
    drop(cache);

    let cache = Cache::open(&root, &owner()).unwrap();
    let mut tui_2 = tui(&cache, client(&server));
    tui_2.press(KeyCode::Char('I')).await;
    tui_2.press(KeyCode::Char('2')).await;
    tui_2.until("STAGED").await;
    // The rows come from the cache, perhaps before the session connected:
    // then `w` says so and sends nothing.
    loop {
        tui_2.press(KeyCode::Char('w')).await;
        let refused = "not connected to the host";
        if tui_2.until_one(&["y sends 1 write", refused]).await != refused {
            break;
        }
        tui_2.press(KeyCode::Esc).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let screen = tui_2.screen();
    assert!(screen.contains("not taken back: the comment"), "{screen}");
    assert_eq!(host.lock().unwrap().writes, ["addComment", "closeIssue"]);
    drop(tui_2);
    let _ = std::fs::remove_dir_all(&root);
}
