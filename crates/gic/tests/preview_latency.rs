//! Selection to correct preview under background work (#412), and Enter
//! to the stored body of the PR's view (#787, the `*_open` scenarios).
//!
//! The real session, cache, GitHub client and app, wired as `gic` wires
//! them, with the real event source (`gic_tui::event::Events`) and its
//! frame limit. Two things differ from a run in a terminal: GitHub is a
//! fake on a loopback port, and keys come from a fixed schedule, not a
//! terminal. Frames go to a sink: the timing ends when the frame's bytes
//! are written, before any terminal or emulator reads them.
//!
//! The loop follows `gic_tui::run`'s main loop: a key draws at once; an
//! update draws within the frame limit, except the answer to a new row's
//! preview read and an opened PR's first answer, which draw at once
//! (`gic_tui::frame_after_update`);
//! after each frame the app asks for the selected row's preview
//! (`App::ask_prefetch`).
//!
//! For each selection, by a generation number and the PR's stable ID:
//! - `key`: the first key since the last selection, read from `Events`;
//! - `sel_frame`: the end of the frame that drew the new selection;
//! - `cmd`: the preview read sent to the session (`Command::Preview`);
//! - `arrived`: the session's answer for that PR (`Update::Preview`);
//! - `shown`: the end of the first frame whose pane holds that PR's
//!   description (a marker line in it), never a loading frame.
//!
//! In an `*_open` scenario a "selection" is an Enter: `cmd` is
//! `Command::Open`, `arrived` is `Update::Pr`, and `shown` is the first
//! frame of the PR's view with the description.
//!
//! A selection the next one replaced before it was shown is superseded.
//! An answer for a PR that is not the selected one is a stale delivery;
//! a frame whose pane holds another PR's marker is a stale display.
//!
//! Ignored: it takes about three and a half minutes and needs a release
//! build.
//! `cargo test --release -p git-console --test preview_latency -- --ignored --nocapture`
//! Raw samples go to `GIC_LATENCY_OUT` (default: a temporary directory).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent};
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use gic_core::cache::{Cache, Owner};
use gic_core::config::IconSet;
use gic_core::provider::Guarded;
use gic_core::session::{self, Command, Connected, Section, Update};
use gic_github::{Client, GitHub, Pacing};
use gic_proto::{AccountId, Host, PrId};
use gic_tui::app::App;
use gic_tui::event::{Event, Events};
use gic_tui::theme::Theme;
use httpmock::{HttpMockRequest, HttpMockResponse, MockServer};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

/// PRs in the section; every 5th has a stored detail with 100 threads,
/// and 2 in 10 a description at GitHub's limit: one with that detail
/// (numbers ending in 0), one without (ending in 3).
const PRS: u64 = 400;
const MARKER: &str = "gic-latency-";
const COLS: u16 = 200;
const ROWS: u16 = 50;

fn owner() -> Owner {
    Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: 4242,
        },
        login: "speed".into(),
        scopes: "read:org,repo".into(),
    }
}

// ---------------------------------------------------------------- fixture

/// A long description: prose, a list, a table and code blocks, with the
/// marker on its first line. `big`: GitHub's limit of 65,536 characters.
fn body(n: u64, big: bool) -> String {
    let mut s = format!("{MARKER}{n:04} is the marker of this description.\n\n");
    let block = "## Why\n\nThe refresh path held the cache lock across a network read, so a \
                 slow host stalled every reader. This moves the read out of the lock and \
                 checks the version after it.\n\n- keeps the lock short\n- reads once\n- \
                 retries on a version change\n\n| Case | Before | After |\n|---|---|---|\n| \
                 cold | 120 ms | 40 ms |\n| warm | 30 ms | 8 ms |\n\n```rust\nfn refresh(cache: \
                 &Cache) -> Result<()> {\n    let token = cache.get()?;\n    if token.expired() \
                 {\n        cache.renew(token)?;\n    }\n    Ok(())\n}\n```\n\n```yaml\njobs:\n  \
                 test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test\n```\n\n";
    let target = if big { 65_000 } else { 12_000 };
    while s.len() + block.len() < target {
        s.push_str(block);
    }
    s
}

/// A search node as GitHub sends it, at `version` of the PR. Each PR has
/// its own update time, so the list's order is by number at version 0:
/// with equal times the cache orders by insertion, which put every
/// stored detail (inserted first) below the rows the keys reach.
fn node(n: u64, version: u64, head: &str) -> Value {
    let updated = jiff::Timestamp::from_second(1_793_491_200 + (version * 1_000 + n) as i64)
        .unwrap()
        .to_string();
    json!({
        "__typename": "PullRequest",
        "id": format!("PR_latency{n}"),
        "number": n,
        "title": format!("Move the refresh read out of the cache lock ({n}, v{version})"),
        "body": body(n, matches!(n % 10, 0 | 3)),
        "isDraft": false,
        "state": "OPEN",
        "createdAt": "2026-10-01T08:00:00Z",
        "updatedAt": updated,
        "author": { "login": "octocat", "__typename": "User" },
        "repository": { "databaseId": 4242, "id": "R_latency", "nameWithOwner": "org/app", "isPrivate": false },
        "labels": { "totalCount": 1, "nodes": [ { "name": "perf", "color": "d73a4a" } ] },
        "comments": { "totalCount": 3 },
        "reviewDecision": "REVIEW_REQUIRED",
        "headRefOid": head,
        "commits": { "nodes": [ { "commit": { "oid": head, "statusCheckRollup": { "state": "SUCCESS" } } } ] }
    })
}

/// A detail answer for PR `n` at `version`: a real answer's detail
/// parts (cli/cli#13788) under the PR's own fields, with 100 threads of
/// 3 comments.
fn detail_answer(n: u64, version: u64) -> Value {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../github/tests/fixtures/pr_detail_cli_13788.json"
    ))
    .unwrap();
    let mut detail = fixture["data"]["node"].clone();
    let head = detail["commits"]["nodes"][0]["commit"]["oid"]
        .as_str()
        .unwrap()
        .to_owned();
    for (k, v) in node(n, version, &head).as_object().unwrap() {
        if k != "commits" {
            detail[k] = v.clone();
        }
    }
    let thread = |t: u64| {
        json!({
            "id": format!("PRRT_latency{n}_{t}"), "isResolved": t.is_multiple_of(3), "isOutdated": false,
            "path": format!("src/module_{}/file_{t}.rs", t % 7), "line": 10 + t,
            "originalLine": 10 + t, "startLine": null, "diffSide": "RIGHT",
            "viewerCanResolve": true, "viewerCanUnresolve": false,
            "comments": { "totalCount": 3, "nodes": (0..3).map(|c| json!({
                "fullDatabaseId": (n * 10_000 + t * 10 + c + 1).to_string(),
                "author": { "login": "reviewer", "__typename": "User" },
                "body": format!("Comment {c} on thread {t}: this needs a lock around the refresh."),
                "createdAt": "2026-11-01T10:00:00Z", "publishedAt": "2026-11-01T10:00:00Z",
                "diffHunk": "@@ -1 +1 @@",
                "authorAssociation": "MEMBER", "state": "SUBMITTED",
                "isMinimized": false, "minimizedReason": null,
                "originalCommit": { "oid": head }
            })).collect::<Vec<_>>() }
        })
    };
    detail["reviewThreads"] = json!({
        "totalCount": 100,
        "pageInfo": { "hasNextPage": false, "endCursor": null },
        "nodes": (0..100).map(thread).collect::<Vec<_>>()
    });
    json!({ "node": detail })
}

// ------------------------------------------------------------ fake GitHub

/// What the fake answers and counts.
struct HostState {
    /// Each PR's version; a sync that starts bumps the ones `bump` names.
    versions: Vec<u64>,
    head: String,
    /// How many PRs each sync changes, from which offset.
    bump: usize,
    syncs: u64,
    searches: u64,
    other: BTreeMap<String, u64>,
}

struct Fake(Arc<Mutex<HostState>>);

/// A 200 with `body` as JSON.
fn json(body: Value) -> HttpMockResponse {
    HttpMockResponse::builder()
        .status(200)
        .body(body.to_string())
        .build()
}

impl Fake {
    fn respond(&self, req: &HttpMockRequest) -> HttpMockResponse {
        let body: Value = serde_json::from_slice(req.body_ref()).unwrap_or_default();
        let query = body["query"].as_str().unwrap_or_default();
        let mut st = self.0.lock().unwrap();
        if query.contains("search(") {
            st.searches += 1;
            let vars = &body["variables"];
            let first = vars["first"].as_u64().unwrap_or(50) as usize;
            let from = vars["after"]
                .as_str()
                .and_then(|c| c.strip_prefix('c'))
                .and_then(|c| c.parse::<usize>().ok())
                .unwrap_or(0);
            if from == 0 {
                st.syncs += 1;
                let (bump, syncs) = (st.bump, st.syncs as usize);
                let len = st.versions.len();
                for k in 0..bump {
                    let i = (syncs * 7 + k * 5) % len;
                    st.versions[i] += 1;
                }
            }
            let to = (from + first).min(st.versions.len());
            let nodes: Vec<Value> = (from..to)
                .map(|i| node(i as u64 + 1, st.versions[i], &st.head))
                .collect();
            let next = (to < st.versions.len()).then(|| format!("c{to}"));
            return json(json!({ "data": { "search": {
                "issueCount": st.versions.len(),
                "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
                "nodes": nodes
            } } }));
        }
        // A PR's detail by node ID: the prefetch of rows near the cursor.
        if query.contains("...Detail")
            && let Some(n) = body["variables"]["id"]
                .as_str()
                .and_then(|id| id.strip_prefix("PR_latency"))
                .and_then(|n| n.parse::<u64>().ok())
        {
            *st.other.entry("detail".into()).or_default() += 1;
            // The PR as it is now, as GitHub answers: a detail of an older
            // version would look older than its row forever, and prefetch
            // read the same rows again until its hourly budget ran out.
            let version = st.versions[n as usize - 1];
            return json(json!({ "data": detail_answer(n, version) }));
        }
        // Waiting workflows of the rows' heads (NEX-89): GitHub's answer
        // for PRs it does not show, so the session counts them unknown.
        if query.contains("...Waiting") {
            *st.other.entry("waiting".into()).or_default() += 1;
            let ids = body["variables"]["ids"].as_array().map_or(0, Vec::len);
            return json(json!({ "data": { "nodes": vec![Value::Null; ids] } }));
        }
        let kind: String = query
            .split_whitespace()
            .skip_while(|w| *w != "{")
            .take(12)
            .collect::<Vec<_>>()
            .join(" ");
        *st.other.entry(kind).or_default() += 1;
        json(json!({
            "data": null,
            "errors": [{ "type": "NOT_FOUND", "message": "not served by the fake" }]
        }))
    }
}

// --------------------------------------------------------------- keys

/// Terminal input from a channel: the key schedule.
struct Keys(mpsc::UnboundedReceiver<TermEvent>);

impl futures_core::Stream for Keys {
    type Item = io::Result<TermEvent>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx).map(|k| k.map(Ok))
    }
}

fn key_j() -> TermEvent {
    TermEvent::Key(KeyEvent::from(KeyCode::Char('j')))
}

// ------------------------------------------------------------ scenarios

#[derive(Clone, Copy, Debug)]
enum Input {
    /// A held key: one `j` each `every`, `count` times.
    Held { every: Duration, count: usize },
    /// Pairs of keys `gap` apart, a pair each `every`: the first
    /// selection of each pair is superseded.
    Pairs {
        every: Duration,
        gap: Duration,
        pairs: usize,
    },
    /// Cached navigation: the next key `pause` after the preview showed.
    Settled { pause: Duration, count: usize },
    /// PR views (#787): `j`, Enter, then Esc `pause` after the body
    /// showed. Only the opens are timed.
    Open { pause: Duration, count: usize },
}

#[derive(Clone, Copy, Debug)]
struct Scenario {
    name: &'static str,
    input: Input,
    /// A sync of the section each `every`, changing `bump` PRs.
    sync: Option<(Duration, usize)>,
}

const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "idle_held",
        input: Input::Held {
            every: Duration::from_millis(33),
            count: 240,
        },
        sync: None,
    },
    Scenario {
        name: "idle_settled",
        input: Input::Settled {
            pause: Duration::from_millis(50),
            count: 120,
        },
        sync: None,
    },
    Scenario {
        name: "no_change_held",
        input: Input::Held {
            every: Duration::from_millis(33),
            count: 240,
        },
        sync: Some((Duration::from_millis(300), 0)),
    },
    Scenario {
        name: "one_update_held",
        input: Input::Held {
            every: Duration::from_millis(33),
            count: 240,
        },
        sync: Some((Duration::from_millis(300), 1)),
    },
    Scenario {
        name: "burst_held",
        input: Input::Held {
            every: Duration::from_millis(33),
            count: 240,
        },
        sync: Some((Duration::from_millis(300), 60)),
    },
    Scenario {
        name: "burst_settled",
        input: Input::Settled {
            pause: Duration::from_millis(50),
            count: 120,
        },
        sync: Some((Duration::from_millis(300), 60)),
    },
    Scenario {
        name: "superseded_burst",
        input: Input::Pairs {
            every: Duration::from_millis(120),
            gap: Duration::from_millis(4),
            pairs: 100,
        },
        sync: Some((Duration::from_millis(300), 60)),
    },
    Scenario {
        name: "idle_open",
        input: Input::Open {
            pause: Duration::from_millis(50),
            count: 120,
        },
        sync: None,
    },
    Scenario {
        name: "burst_open",
        input: Input::Open {
            pause: Duration::from_millis(50),
            count: 120,
        },
        sync: Some((Duration::from_millis(300), 60)),
    },
];

/// One selection, timed from the scenario's start.
#[derive(Debug, Default, Clone)]
struct Selection {
    generation: u64,
    number: u64,
    key: Option<Duration>,
    sel_frame: Option<Duration>,
    cmd: Duration,
    arrived: Option<Duration>,
    shown: Option<Duration>,
    superseded: bool,
}

#[derive(Debug, Default)]
struct Outcome {
    selections: Vec<Selection>,
    /// Reads of the selected PR after its first, with no key since.
    rereads: u64,
    /// Answers for the selected PR after its first: refreshes.
    refreshes: u64,
    stale_deliveries: u64,
    stale_displays: u64,
    frames: u64,
    colour_commands: u64,
    syncs: u64,
    searches: u64,
    other: BTreeMap<String, u64>,
}

fn number_of(id: &PrId) -> u64 {
    id.number
}

/// The marker's PR number in the frame, if the pane shows one.
fn marker_in(buf: &ratatui::buffer::Buffer) -> Option<u64> {
    let area = buf.area;
    for y in 0..area.height {
        let mut line = String::with_capacity(area.width as usize);
        for x in 0..area.width {
            line.push_str(buf[(x, y)].symbol());
        }
        if let Some(at) = line.find(MARKER) {
            let digits: String = line[at + MARKER.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            return digits.parse().ok();
        }
    }
    None
}

async fn run(sc: Scenario) -> Outcome {
    let root = std::env::temp_dir().join(format!("gic-latency-{}-{}", sc.name, std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let cache = Cache::open(&root, &owner()).unwrap();

    // Every 5th PR has a stored detail with 100 threads.
    let head = detail_answer(1, 0)["node"]["headRefOid"]
        .as_str()
        .unwrap()
        .to_owned();
    for n in (5..=PRS).step_by(5) {
        let data: gic_github::detail::DetailData =
            serde_json::from_value(detail_answer(n, 0)).unwrap();
        let (d, _) = gic_github::detail::to_record(&Host::github_com(), data).unwrap();
        cache
            .record_pr_detail(gic_core::time::now_ms() - 60_000, d)
            .await
            .unwrap();
    }

    let state = Arc::new(Mutex::new(HostState {
        versions: vec![0; PRS as usize],
        head,
        bump: sc.sync.map_or(0, |(_, b)| b),
        syncs: 0,
        searches: 0,
        other: BTreeMap::new(),
    }));
    let server = MockServer::start_async().await;
    let fake = Fake(state.clone());
    server
        .mock_async(|when, then| {
            when.method("POST");
            then.respond_with(move |req| fake.respond(req));
        })
        .await;
    // The repo's activity (NEX-332): the activity sync reads it each
    // sync. GitHub's answer for a repo with no activity: an empty list
    // with an ETag. Without this route the sync logged `not found`.
    let activity = state.clone();
    server
        .mock_async(|when, then| {
            when.method("GET").path("/repositories/4242/activity");
            then.respond_with(move |_| {
                let mut st = activity.lock().unwrap();
                *st.other.entry("activity".into()).or_default() += 1;
                HttpMockResponse::builder()
                    .status(200)
                    .header("etag", "W/\"gic-latency-activity\"")
                    .body("[]")
                    .build()
            });
        })
        .await;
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
    let provider = Some(Guarded::new(GitHub::new(client), true));
    let sections = vec![Section::new("Latency", "is:pr is:open repo:org/app").unwrap()];

    let (updates_tx, updates_rx) = mpsc::channel(256);
    let (app_tx, mut app_rx) = mpsc::channel::<Command>(256);
    let (session_tx, session_rx) = mpsc::channel::<Command>(256);
    let label = "speed@github.com".to_owned();
    let session = {
        let (cache, label, sections) = (cache.clone(), label.clone(), sections.clone());
        let provider = Mutex::new(provider);
        tokio::spawn(session::run(
            Some((cache.clone(), label.clone())),
            session::Setup {
                sections,
                state_dir: None,
                repos: Vec::new(),
                alerts: Vec::new(),
                doctor: None,
                config_file: None,
                scopes: Vec::new(),
                warm_sections: false,
                issue_tabs: Vec::new(),
                triage: Default::default(),
            },
            move |_rebuild| {
                let provider = provider.lock().unwrap().take();
                let (cache, label) = (cache.clone(), label.clone());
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
            gic_core::time::now_ms,
        ))
    };

    let mut app = App::new(
        Theme::new(IconSet::Unicode, true).truecolor(true),
        sections,
        app_tx,
    );
    app.set_background(Some(gic_tui::theme::Background::Dark), None);
    app.set_time_zone(jiff::tz::TimeZone::UTC);
    let mut term = Terminal::with_options(
        CrosstermBackend::new(io::sink()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, COLS, ROWS)),
        },
    )
    .unwrap();
    let (keys_tx, keys_rx) = mpsc::unbounded_channel();
    let mut events = Events::new(Some(Keys(keys_rx)), updates_rx).unwrap();

    let t0 = Instant::now();
    let at = |t: Instant| t.duration_since(t0);
    let mut out = Outcome::default();
    // The selections, and the keys not yet given to one.
    let mut pending_keys: Vec<Instant> = Vec::new();
    let mut last_frame: Option<Instant> = None;
    let mut generation = 0u64;
    // The first sync stores every PR; measure after it.
    let mut ready = false;
    let mut first_sync_done = false;
    let mut top_at: Option<Instant> = None;
    let mut keys_sent = 0usize;
    let total_keys = match sc.input {
        Input::Held { count, .. } | Input::Settled { count, .. } => count,
        Input::Pairs { pairs, .. } => pairs * 2,
        Input::Open { count, .. } => count * 3,
    };
    let opens = matches!(sc.input, Input::Open { .. });
    let mut next_key: Option<Instant> = None;
    let mut next_sync: Option<Instant> = None;
    let mut done_at: Option<Instant> = None;
    let deadline = Instant::now() + Duration::from_secs(120);

    // Send commands from the app on to the session, recording previews.
    macro_rules! forward {
        () => {
            while let Ok(cmd) = app_rx.try_recv() {
                let now = Instant::now();
                match &cmd {
                    // The selected PR read again with no key since: a sync
                    // changed its row. Not a new selection.
                    Command::Preview(id)
                        if ready
                            && !opens
                            && pending_keys.is_empty()
                            && out
                                .selections
                                .last()
                                .is_some_and(|s| s.number == number_of(id)) =>
                    {
                        out.rereads += 1;
                    }
                    Command::Preview(id) | Command::Open(id)
                        if ready && opens == matches!(cmd, Command::Open(_)) =>
                    {
                        if let Some(prev) = out.selections.last_mut()
                            && prev.shown.is_none()
                        {
                            prev.superseded = true;
                        }
                        generation += 1;
                        out.selections.push(Selection {
                            generation,
                            number: number_of(id),
                            key: pending_keys.first().map(|k| at(*k)),
                            // An open is sent before its first frame.
                            sel_frame: last_frame.filter(|_| !opens).map(at),
                            cmd: at(now),
                            ..Selection::default()
                        });
                        pending_keys.clear();
                    }
                    Command::Colour { .. } => out.colour_commands += 1,
                    _ => {}
                }
                session_tx.send(cmd).await.unwrap();
            }
        };
    }

    loop {
        if Instant::now() > deadline {
            panic!("{}: no end within 120 s", sc.name);
        }
        let key_due = next_key.unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
        let sync_due = next_sync.unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
        let event = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(key_due), if next_key.is_some() => {
                keys_tx
                    .send(match keys_sent % 3 {
                        1 if opens => TermEvent::Key(KeyEvent::from(KeyCode::Enter)),
                        2 if opens => TermEvent::Key(KeyEvent::from(KeyCode::Esc)),
                        _ => key_j(),
                    })
                    .unwrap();
                keys_sent += 1;
                next_key = match sc.input {
                    _ if keys_sent >= total_keys => None,
                    Input::Held { every, .. } => Some(key_due + every),
                    Input::Pairs { every, gap, .. } => Some(if keys_sent % 2 == 1 {
                        key_due + gap
                    } else {
                        key_due + every - gap
                    }),
                    // The next key once the preview shows, or after 1 s.
                    Input::Settled { .. } => Some(key_due + Duration::from_secs(1)),
                    // After Enter too: Esc once the body shows.
                    Input::Open { .. } if keys_sent % 3 == 2 => {
                        Some(key_due + Duration::from_secs(1))
                    }
                    Input::Open { pause, .. } => Some(key_due + pause),
                };
                continue;
            }
            _ = tokio::time::sleep_until(sync_due), if next_sync.is_some() => {
                session_tx.send(Command::Refresh).await.unwrap();
                next_sync = sc.sync.map(|(every, _)| sync_due + every);
                continue;
            }
            event = events.next() => event.unwrap(),
        };
        match event {
            Event::Key(key) => {
                // Of the three keys of an open, its Enter counts.
                if opens {
                    pending_keys.clear();
                }
                pending_keys.push(Instant::now());
                app.set_now(gic_core::time::now_ms());
                app.handle_key(key);
                forward!();
                events.request_input_frame();
            }
            Event::App(ev) => {
                let now = Instant::now();
                let answer = match &*ev {
                    Update::Preview { id, .. } if !opens => Some(id),
                    Update::Pr(pr) if opens => Some(&pr.summary.id),
                    _ => None,
                };
                match (&*ev, answer) {
                    (_, Some(id)) if ready => {
                        let n = number_of(id);
                        match out.selections.last_mut() {
                            Some(s) if s.number == n && s.arrived.is_none() => {
                                s.arrived = Some(at(now));
                            }
                            // The selected PR again: a sync changed it.
                            Some(s) if s.number == n => out.refreshes += 1,
                            // A PR the cursor left: a read that had started.
                            _ => out.stale_deliveries += 1,
                        }
                    }
                    (Update::Syncing(false), _) if !first_sync_done => first_sync_done = true,
                    _ => {}
                }
                app.set_now(gic_core::time::now_ms());
                app.update(&ev);
                forward!();
                gic_tui::frame_after_update(&mut events, &mut app, &ev, true);
            }
            Event::Tick => events.request_frame(),
            Event::Draw => {
                // As `draw_synced`: one synchronized update per frame.
                app.set_now(gic_core::time::now_ms());
                crossterm::queue!(term.backend_mut(), BeginSynchronizedUpdate).unwrap();
                let buffer = term.draw(|f| app.render_linked(f)).unwrap().buffer.clone();
                crossterm::execute!(term.backend_mut(), EndSynchronizedUpdate).unwrap();
                // The frame's end: its bytes written, before the scan.
                let now = Instant::now();
                last_frame = Some(now);
                if ready {
                    out.frames += 1;
                    // The selection this frame draws is the last one sent:
                    // the frame after a key sends its read only below.
                    let in_pr = app.view_name() == gic_tui::components::pr_detail::NAME;
                    let shows = marker_in(&buffer).filter(|_| opens == in_pr);
                    if opens
                        && in_pr
                        && let Some(s) = out.selections.last_mut()
                    {
                        s.sel_frame.get_or_insert(at(now));
                    }
                    if let Some(s) = out.selections.last_mut() {
                        match shows {
                            Some(n) if n == s.number => {
                                if s.shown.is_none() {
                                    s.shown = Some(at(now));
                                    if let Input::Settled { pause, .. } | Input::Open { pause, .. } =
                                        sc.input
                                        && keys_sent < total_keys
                                    {
                                        next_key = Some(now + pause);
                                    }
                                }
                            }
                            // A key moved the selection and its read is not
                            // sent yet: the pane may still show the last PR
                            // for this one frame.
                            Some(_) if !pending_keys.is_empty() => {}
                            Some(_) => out.stale_displays += 1,
                            None => {}
                        }
                    }
                }
                app.ask_prefetch();
                forward!();
            }
            _ => {}
        }
        // After the first sync: `g` to the first row (its rows came in
        // while it ran, so the cursor is on a row of its first page),
        // then the schedule.
        if !ready && first_sync_done && top_at.is_none() {
            keys_tx
                .send(TermEvent::Key(KeyEvent::from(KeyCode::Char('g'))))
                .unwrap();
            top_at = Some(Instant::now());
        }
        if !ready && top_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(300)) {
            ready = true;
            pending_keys.clear();
            next_key = Some(Instant::now() + Duration::from_millis(50));
            next_sync = sc
                .sync
                .map(|(every, _)| Instant::now() + Duration::from_millis(100) + every);
        }
        let all_keys = keys_sent >= total_keys;
        if ready && all_keys && done_at.is_none() {
            let last_shown = out.selections.last().is_some_and(|s| s.shown.is_some());
            if last_shown {
                done_at = Some(Instant::now());
            }
        }
        if let Some(d) = done_at
            && Instant::now() >= d + Duration::from_millis(300)
        {
            break;
        }
    }
    drop(app);
    drop(session_tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), session).await;
    let st = state.lock().unwrap();
    out.syncs = st.syncs;
    out.searches = st.searches;
    out.other = st.other.clone();
    let _ = std::fs::remove_dir_all(&root);
    out
}

#[test]
#[ignore = "minutes, release build: see the module doc"]
fn selection_to_preview_latency() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = std::env::var_os("GIC_LATENCY_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("gic-latency"));
    std::fs::create_dir_all(&dir).unwrap();
    // The session's warnings, so a failed sync is seen.
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_writer(std::io::stderr)
        .try_init();
    let only = std::env::var("GIC_LATENCY_ONLY").ok();
    for sc in SCENARIOS
        .iter()
        .filter(|sc| only.as_deref().is_none_or(|o| o == sc.name))
    {
        let out = rt.block_on(run(*sc));
        let mut csv = String::from(
            "generation,number,key_us,sel_frame_us,cmd_us,arrived_us,shown_us,superseded\n",
        );
        let us = |d: Option<Duration>| d.map_or(String::new(), |d| d.as_micros().to_string());
        for s in &out.selections {
            let _ = writeln!(
                csv,
                "{},{},{},{},{},{},{},{}",
                s.generation,
                s.number,
                us(s.key),
                us(s.sel_frame),
                s.cmd.as_micros(),
                us(s.arrived),
                us(s.shown),
                s.superseded
            );
        }
        std::fs::write(dir.join(format!("{}.csv", sc.name)), csv).unwrap();
        let summary = format!(
            "{{\"scenario\":\"{}\",\"input\":\"{:?}\",\"sync\":\"{:?}\",\"prs\":{PRS},\
             \"selections\":{},\"frames\":{},\"syncs\":{},\"searches\":{},\
             \"other_reads\":{:?},\"rereads\":{},\"refreshes\":{},\"stale_deliveries\":{},\
             \"stale_displays\":{},\"colour_commands\":{}}}\n",
            sc.name,
            sc.input,
            sc.sync,
            out.selections.len(),
            out.frames,
            out.syncs,
            out.searches,
            format!("{:?}", out.other),
            out.rereads,
            out.refreshes,
            out.stale_deliveries,
            out.stale_displays,
            out.colour_commands,
        );
        eprint!("{summary}");
        std::fs::write(dir.join(format!("{}.json", sc.name)), summary).unwrap();
    }
}
