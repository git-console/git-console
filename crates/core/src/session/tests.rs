//! The session controller against a fake provider.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;

use ngt_proto::{AccountId, Host, PrId, PrState};

use super::*;
use crate::cache::{Owner, PrRecord, RepoRecord};
use crate::provider::{SearchResult, Viewer};

struct Fake {
    answers: Mutex<VecDeque<Result<SearchResult>>>,
}

impl Fake {
    fn new(answers: Vec<Result<SearchResult>>) -> Self {
        Self {
            answers: Mutex::new(answers.into()),
        }
    }
}

impl Provider for Fake {
    async fn viewer(&self) -> Result<Viewer> {
        Err(Error::Internal("not used".into()))
    }

    async fn search_prs(&self, _query: &str) -> Result<SearchResult> {
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(Error::Internal("no more answers".into())))
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("ngt-session-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        Self(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn owner() -> Owner {
    Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: 1,
        },
        login: "me".into(),
        scopes: "repo".into(),
    }
}

fn pr(number: u64) -> PrRecord {
    PrRecord {
        repo: RepoRecord {
            db_id: 7,
            node_id: "R_7".into(),
            full_name: "org/app".into(),
            is_private: false,
        },
        number,
        node_id: format!("PR_{number}"),
        title: format!("PR {number}"),
        body: format!("body {number}"),
        author_login: Some("a".into()),
        author_is_bot: false,
        state: PrState::Open,
        is_draft: false,
        labels: vec![],
        comments_count: 0,
        created_at_ms: 1,
        updated_at_ms: number as i64,
        host_updated_at: "2026-09-24T10:00:00Z".into(),
        details: None,
    }
}

/// Polling slow enough never to fire in a test that does not want it.
const SLOW: std::time::Duration = std::time::Duration::from_secs(3_600);

/// A connect factory that succeeds once with `make()`.
fn once<P>(
    make: impl FnOnce() -> Connected<P>,
) -> impl FnMut() -> std::future::Ready<Result<Connected<P>>> {
    let mut make = Some(make);
    move || {
        std::future::ready(match make.take() {
            Some(f) => Ok(f()),
            None => Err(Error::Internal("connected twice".into())),
        })
    }
}

fn owner_of(user: u64, login: &str) -> Owner {
    Owner {
        account: AccountId {
            host: Host::github_com(),
            user_db_id: user,
        },
        login: login.into(),
        scopes: "repo".into(),
    }
}

fn found(prs: Vec<PrRecord>) -> Result<SearchResult> {
    Ok(SearchResult {
        total: prs.len() as u64,
        complete: true,
        prs,
    })
}

async fn collect(mut rx: mpsc::Receiver<Update>, until: impl Fn(&[Update]) -> bool) -> Vec<Update> {
    let mut seen = Vec::new();
    while let Some(u) = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("controller stalled")
    {
        seen.push(u);
        if until(&seen) {
            break;
        }
    }
    seen
}

fn numbers(view: &SectionView) -> Vec<u64> {
    view.prs.iter().map(|p| p.id.number).collect()
}

#[tokio::test]
async fn paints_from_cache_then_syncs() {
    let dir = Dir::new("paint");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let section = Section::review_queue();
    // An earlier session left #1 in the cache.
    sync_section(&Fake::new(vec![found(vec![pr(1)])]), &cache, &section)
        .await
        .unwrap();

    let (tx, rx) = mpsc::channel(16);
    let (_cmd_tx, cmd_rx) = mpsc::channel(4);
    let connect = once({
        let cache = cache.clone();
        move || Connected {
            provider: Fake::new(vec![found(vec![pr(1), pr(2)])]),
            cache,
            label: "me@github.com".into(),
        }
    });
    tokio::spawn(run(
        Some((cache.clone(), "me@github.com".into())),
        connect,
        section,
        cmd_rx,
        tx,
        SLOW,
    ));

    let seen = collect(rx, |s| matches!(s.last(), Some(Update::Syncing(false)))).await;
    // Order: account, cached list (before any network), syncing, fresh list, done.
    assert!(
        matches!(&seen[0], Update::Account { label, previous: None } if label == "me@github.com")
    );
    let Update::Section(first) = &seen[1] else {
        panic!("{seen:?}")
    };
    assert_eq!(numbers(first), vec![1]);
    assert!(matches!(seen[2], Update::Syncing(true)));
    let Update::Section(fresh) = &seen[3] else {
        panic!("{seen:?}")
    };
    assert_eq!(numbers(fresh), vec![2, 1]);
    assert!(fresh.sync.as_ref().unwrap().last_error.is_none());
    assert_eq!(
        seen.len(),
        5,
        "no second Account update when the account did not change"
    );
}

#[tokio::test]
async fn a_failed_sync_keeps_the_list_and_reports_the_error() {
    let dir = Dir::new("fail");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let section = Section::review_queue();
    sync_section(&Fake::new(vec![found(vec![pr(1)])]), &cache, &section)
        .await
        .unwrap();

    let (tx, rx) = mpsc::channel(16);
    let (_cmd_tx, cmd_rx) = mpsc::channel(4);
    let rate_limited = Err(Error::RateLimited {
        host: "github.com".into(),
        retry_after_secs: 30,
    });
    let connect = once({
        let cache = cache.clone();
        move || Connected {
            provider: Fake::new(vec![rate_limited]),
            cache,
            label: "me@github.com".into(),
        }
    });
    tokio::spawn(run(
        Some((cache.clone(), "me@github.com".into())),
        connect,
        section,
        cmd_rx,
        tx,
        SLOW,
    ));
    let seen = collect(rx, |s| matches!(s.last(), Some(Update::Syncing(false)))).await;
    let Some(Update::Section(after)) = seen.iter().rev().find(|u| matches!(u, Update::Section(_)))
    else {
        panic!("{seen:?}")
    };
    assert_eq!(numbers(after), vec![1], "old data stays");
    let sync = after.sync.as_ref().unwrap();
    assert_eq!(sync.last_error.as_ref().unwrap().code, "rate_limited");
    assert!(sync.last_synced_at_ms.is_some(), "its age stays visible");
}

#[tokio::test]
async fn no_account_blocks_but_keeps_cached_data() {
    let dir = Dir::new("blocked");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let section = Section::review_queue();
    sync_section(&Fake::new(vec![found(vec![pr(1)])]), &cache, &section)
        .await
        .unwrap();

    let (tx, rx) = mpsc::channel(16);
    let (cmd_tx, cmd_rx) = mpsc::channel(4);
    let connect = || async {
        Err::<Connected<Fake>, _>(Error::Auth {
            message: "gh is not logged in to github.com".into(),
            remediation: "Run `gh auth login`, or set GH_TOKEN.".into(),
        })
    };
    tokio::spawn(run(
        Some((cache.clone(), "me@github.com".into())),
        connect,
        section,
        cmd_rx,
        tx,
        SLOW,
    ));
    // Opening a cached PR still works while blocked.
    cmd_tx
        .send(Command::Open(PrId {
            host: Host::github_com(),
            repo_db_id: 7,
            number: 1,
        }))
        .await
        .unwrap();
    let seen = collect(rx, |s| s.iter().any(|u| matches!(u, Update::Pr(_)))).await;
    assert!(
        seen.iter()
            .any(|u| matches!(u, Update::Section(v) if numbers(v) == vec![1]))
    );
    assert!(
        seen.iter()
            .any(|u| matches!(u, Update::Blocked { code: "auth", .. }))
    );
    let Some(Update::Pr(p)) = seen.last() else {
        panic!("{seen:?}")
    };
    assert_eq!(p.body, "body 1");
}

#[tokio::test]
async fn refresh_syncs_again_and_open_loads_the_body() {
    let dir = Dir::new("refresh");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let section = Section::review_queue();
    let (tx, rx) = mpsc::channel(32);
    let (cmd_tx, cmd_rx) = mpsc::channel(4);
    let connect = once({
        let cache = cache.clone();
        move || Connected {
            provider: Fake::new(vec![found(vec![pr(1)]), found(vec![pr(1), pr(3)])]),
            cache,
            label: "me@github.com".into(),
        }
    });
    tokio::spawn(run(None, connect, section, cmd_rx, tx, SLOW));
    cmd_tx.send(Command::Refresh).await.unwrap();
    cmd_tx
        .send(Command::Open(PrId {
            host: Host::github_com(),
            repo_db_id: 7,
            number: 3,
        }))
        .await
        .unwrap();
    let seen = collect(rx, |s| s.iter().any(|u| matches!(u, Update::Pr(_)))).await;
    assert!(
        matches!(&seen[0], Update::Account { .. }),
        "first start names the account"
    );
    let sections: Vec<Vec<u64>> = seen
        .iter()
        .filter_map(|u| match u {
            Update::Section(v) => Some(numbers(v)),
            _ => None,
        })
        .collect();
    // The empty cache first (nothing synced yet), then each sync.
    assert_eq!(sections, vec![vec![], vec![1], vec![3, 1]]);
    let Some(Update::Pr(p)) = seen.last() else {
        panic!("{seen:?}")
    };
    assert_eq!(p.summary.id.number, 3);
}

/// Review finding 1: a switch to another account shows that account's own
/// cache before any sync; no row of the old account stays under the new name.
#[tokio::test]
async fn a_new_account_shows_its_own_cache_before_syncing() {
    let dir = Dir::new("switch");
    let section = Section::review_queue();
    let a = Cache::open(&dir.0, &owner_of(1, "alice")).unwrap();
    sync_section(&Fake::new(vec![found(vec![pr(1)])]), &a, &section)
        .await
        .unwrap();
    let b = Cache::open(&dir.0, &owner_of(2, "bob")).unwrap();
    sync_section(&Fake::new(vec![found(vec![pr(2)])]), &b, &section)
        .await
        .unwrap();

    let (tx, rx) = mpsc::channel(32);
    let (_cmd_tx, cmd_rx) = mpsc::channel(4);
    let connect = once({
        let b = b.clone();
        move || Connected {
            provider: Fake::new(vec![found(vec![pr(2), pr(3)])]),
            cache: b,
            label: "bob@github.com".into(),
        }
    });
    tokio::spawn(run(
        Some((a, "alice@github.com".into())),
        connect,
        section,
        cmd_rx,
        tx,
        SLOW,
    ));
    let seen = collect(rx, |s| matches!(s.last(), Some(Update::Syncing(false)))).await;
    let kinds: Vec<String> = seen
        .iter()
        .map(|u| match u {
            Update::Account { label, previous } => format!("account {label} was {previous:?}"),
            Update::Section(v) => format!("section {:?}", numbers(v)),
            Update::Syncing(on) => format!("syncing {on}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            "account alice@github.com was None",
            "section [1]",
            "account bob@github.com was Some(\"alice@github.com\")",
            "section [2]",
            "syncing true",
            "section [3, 2]",
            "syncing false",
        ]
    );
}

/// Review finding 3: after a failed connect, r tries again.
#[tokio::test]
async fn r_retries_a_failed_connect() {
    let dir = Dir::new("retry");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (tx, rx) = mpsc::channel(32);
    let (cmd_tx, cmd_rx) = mpsc::channel(4);
    let mut attempts = 0;
    let connect = {
        let cache = cache.clone();
        move || {
            attempts += 1;
            let result = if attempts == 1 {
                Err(Error::Network {
                    host: "github.com".into(),
                    message: "timed out".into(),
                })
            } else {
                Ok(Connected {
                    provider: Fake::new(vec![found(vec![pr(5)])]),
                    cache: cache.clone(),
                    label: "me@github.com".into(),
                })
            };
            std::future::ready(result)
        }
    };
    tokio::spawn(run(
        None,
        connect,
        Section::review_queue(),
        cmd_rx,
        tx,
        SLOW,
    ));
    cmd_tx.send(Command::Refresh).await.unwrap();
    let seen = collect(rx, |s| matches!(s.last(), Some(Update::Syncing(false)))).await;
    assert!(
        matches!(
            &seen[0],
            Update::Blocked {
                code: "network",
                ..
            }
        ),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|u| matches!(u, Update::Section(v) if numbers(v) == vec![5]))
    );
}

/// The session syncs on its own every poll interval.
#[tokio::test]
async fn the_session_polls() {
    let dir = Dir::new("poll");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (tx, rx) = mpsc::channel(32);
    let (_cmd_tx, cmd_rx) = mpsc::channel(4);
    let connect = once({
        let cache = cache.clone();
        move || Connected {
            provider: Fake::new(vec![found(vec![pr(1)]), found(vec![pr(1), pr(2)])]),
            cache,
            label: "me@github.com".into(),
        }
    });
    tokio::spawn(run(
        None,
        connect,
        Section::review_queue(),
        cmd_rx,
        tx,
        std::time::Duration::from_millis(50),
    ));
    let seen = collect(rx, |s| {
        s.iter()
            .filter(|u| matches!(u, Update::Syncing(false)))
            .count()
            == 2
    })
    .await;
    assert!(
        seen.iter()
            .any(|u| matches!(u, Update::Section(v) if numbers(v) == vec![2, 1]))
    );
}

/// Presses of r queued during a sync run one more sync, not one each.
#[tokio::test]
async fn queued_refreshes_collapse_into_one_sync() {
    let dir = Dir::new("collapse");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (tx, rx) = mpsc::channel(64);
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    for _ in 0..3 {
        cmd_tx.send(Command::Refresh).await.unwrap();
    }
    let connect = once({
        let cache = cache.clone();
        move || Connected {
            provider: Fake::new(vec![
                found(vec![pr(1)]),
                found(vec![pr(1)]),
                found(vec![pr(1)]),
                found(vec![pr(1)]),
            ]),
            cache,
            label: "me@github.com".into(),
        }
    });
    tokio::spawn(run(
        None,
        connect,
        Section::review_queue(),
        cmd_rx,
        tx,
        SLOW,
    ));
    // Count the syncs that end within a short wait after the queue drains.
    let mut rx = rx;
    let mut syncs = 0;
    while let Ok(Some(u)) =
        tokio::time::timeout(std::time::Duration::from_millis(300), rx.recv()).await
    {
        if matches!(u, Update::Syncing(false)) {
            syncs += 1;
        }
    }
    drop(cmd_tx);
    // One sync at start, one for all three queued presses.
    assert_eq!(syncs, 2);
}

/// Opening a PR that is not in this account's cache says so.
#[tokio::test]
async fn opening_an_unknown_pr_says_it_is_missing() {
    let dir = Dir::new("missing");
    let cache = Cache::open(&dir.0, &owner()).unwrap();
    let (tx, rx) = mpsc::channel(32);
    let (cmd_tx, cmd_rx) = mpsc::channel(4);
    let connect = once({
        let cache = cache.clone();
        move || Connected {
            provider: Fake::new(vec![found(vec![])]),
            cache,
            label: "me@github.com".into(),
        }
    });
    tokio::spawn(run(
        None,
        connect,
        Section::review_queue(),
        cmd_rx,
        tx,
        SLOW,
    ));
    cmd_tx
        .send(Command::Open(PrId {
            host: Host::github_com(),
            repo_db_id: 9,
            number: 9,
        }))
        .await
        .unwrap();
    let seen = collect(rx, |s| s.iter().any(|u| matches!(u, Update::PrMissing(_)))).await;
    assert!(matches!(seen.last(), Some(Update::PrMissing(id)) if id.number == 9));
}
