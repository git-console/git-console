//! A generated review queue at the list limit, for the frame speed gates
//! (NEX-12). Shared by `tests/frame_budget.rs` and `benches/frame.rs`.

use std::io;

use gic_core::cache::{PrDetailsView, PrSummary, SectionView, SyncStatus};
use gic_core::config::IconSet;
use gic_core::session::{Command, LIST_LIMIT, Update};
use gic_proto::{CiState, Host, PrId, PrRef, PrState, ReviewDecision};
use gic_tui::app::App;
use gic_tui::terminal::draw_synced;
use gic_tui::theme::Theme;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};
use tokio::sync::mpsc;

pub const NOW: i64 = 1_790_244_672_000;

pub fn pr(i: u64) -> PrSummary {
    let id = PrId {
        host: Host::github_com(),
        repo_db_id: 1_000 + i % 37,
        number: 10_000 + i,
    };
    PrSummary {
        pr_ref: PrRef {
            host: Host::github_com(),
            full_name: format!("example-org/service-{:02}", i % 37),
            number: id.number,
        },
        id,
        title: format!("Refactor the session token refresh path so retries back off ({i})"),
        author_login: Some(format!("author-{}", i % 53)),
        author_kind: if i.is_multiple_of(29) {
            gic_proto::AuthorKind::Bot
        } else {
            gic_proto::AuthorKind::User
        },
        author_association: None,
        state: PrState::Open,
        is_draft: i.is_multiple_of(11),
        labels: vec![],
        labels_whole: true,
        comments_count: i % 17,
        created_at_ms: NOW - i as i64 * 3_600_000,
        updated_at_ms: NOW - i as i64 * 60_000,
        fetched_at_ms: NOW,
        details: (!i.is_multiple_of(10)).then(|| PrDetailsView {
            runs: None,
            stack: Some(None),
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: [
                Some(ReviewDecision::ReviewRequired),
                Some(ReviewDecision::Approved),
                Some(ReviewDecision::ChangesRequested),
                None,
            ][(i % 4) as usize],
            ci_state: [
                Some(CiState::Success),
                Some(CiState::Failure),
                Some(CiState::Pending),
                None,
            ][(i % 4) as usize],
            head_sha: None,
            fetched_at_ms: NOW,
            ci_known: true,
            ci_at_ms: NOW,
            waiting: None,
            waiting_not_known: None,
            asked_at_ms: None,
            since: None,
            links: None,
            head_at_ms: Some(NOW),
            retention: gic_core::ci::Retention::default(),
            review_known: true,
            opinions: Some(gic_core::review::Opinions {
                approved: 0,
                changes_requested: 0,
                bots: None,
            }),
            // NEX-160: every size and conflict state, as the list draws them.
            size: Some(gic_core::cache::Size {
                additions: i * 997 % 150_000,
                deletions: i * 389 % 20_000,
                changed_files: i % 300,
            }),
            mergeable: Some((
                [
                    gic_proto::Mergeable::Mergeable,
                    gic_proto::Mergeable::Conflicting,
                    gic_proto::Mergeable::Unknown,
                ][(i % 3) as usize],
                NOW,
            )),
            areas: None,
            auto_merge: None,
        }),
        seen_ms: None,
    }
}

/// A terminal that encodes every frame like the real one and throws the
/// bytes away.
pub type Sink = Terminal<CrosstermBackend<io::Sink>>;

/// The review queue as a finished sync sends it, holding `prs`.
pub fn review_queue(prs: Vec<PrSummary>) -> Update {
    Update::Section(SectionView {
        key: gic_core::session::Section::review_queue().key,
        sync: Some(SyncStatus {
            last_attempt_at_ms: NOW,
            last_synced_at_ms: Some(NOW),
            last_synced_end_ms: None,
            complete: Some(true),
            read_all: Some(true),
            total: Some(prs.len() as u64),
            last_error: None,
            next_allowed_at_ms: None,
            hidden: None,
            waiting_error: None,
            asks_error: None,
            since_error: None,
            links_error: None,
        }),
        prs,
    })
}

/// The app showing a full list at 200x50, with its first frame drawn.
pub fn app_with_full_list() -> (App, Sink) {
    // Moving and jumping send no commands; the receiver is not needed.
    let (tx, _) = mpsc::channel(8);
    full_list(tx)
}

/// `app_with_full_list`, and the commands it sends: a test answers them
/// as the session would (the diff's search, NEX-296).
#[allow(dead_code)]
pub fn app_with_full_list_and_commands() -> (App, Sink, mpsc::Receiver<Command>) {
    let (tx, rx) = mpsc::channel(64);
    let (app, term) = full_list(tx);
    (app, term, rx)
}

fn full_list(tx: mpsc::Sender<Command>) -> (App, Sink) {
    full_list_of(tx, gic_core::session::Section::defaults())
}

/// `app_with_full_list` with these sections; the review queue first.
#[allow(dead_code)]
pub fn app_with_sections(sections: Vec<gic_core::session::Section>) -> (App, Sink) {
    let (tx, _) = mpsc::channel(8);
    full_list_of(tx, sections)
}

fn full_list_of(
    tx: mpsc::Sender<Command>,
    sections: Vec<gic_core::session::Section>,
) -> (App, Sink) {
    // 24-bit colour on a known background: the diff draws its tints
    // (NEX-61), the costlier look.
    let mut app = App::new(
        Theme::new(IconSet::Unicode, true).truecolor(true),
        sections,
        tx,
    );
    app.set_background(Some(gic_tui::theme::Background::Dark), None);
    app.set_now(NOW);
    // An account, as a real run has: its host makes the refs links.
    app.update(&Update::Account {
        label: "speed@github.com".into(),
        previous: None,
    });
    app.update(&review_queue((0..LIST_LIMIT as u64).map(pr).collect()));
    let mut term = sink(200, 50);
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    (app, term)
}

/// A terminal of `w`x`h` whose bytes go nowhere.
pub fn sink(w: u16, h: u16) -> Sink {
    Terminal::with_options(
        CrosstermBackend::new(io::sink()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, w, h)),
        },
    )
    .unwrap()
}

/// The PR view of the first PR at its limit, with its first frame drawn:
/// what a key in it costs (NEX-88).
#[allow(dead_code)]
pub fn app_with_every_thread() -> (App, Sink) {
    let (app, mut term) = app_with_every_thread_arrived();
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    (app, term)
}

/// `app_with_every_thread` with 100 threads, the limit before #411: the
/// benchmarks keep the shape their counts were measured at.
#[allow(dead_code)]
pub fn app_with_100_threads() -> (App, Sink) {
    let (app, mut term) = app_with_100_threads_arrived();
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    (app, term)
}

/// `app_with_every_thread_arrived` with 100 threads (#411).
#[allow(dead_code)]
pub fn app_with_100_threads_arrived() -> (App, Sink) {
    every_thread_of(100, "A body.", None, None, "")
}

/// The PR view of the first PR with every review at its limit (NEX-151):
/// 100 reviewers, each with a comment after their approval, and each
/// approval with GitHub's longest text (65,536 characters) in long lines.
/// GitHub gives no decision. Each text opens with a code block that hides
/// characters and has no-break spaces in its prose, and so does each of
/// the 50 conversation comments (NEX-243): the view must not look for
/// them on the UI loop. Its first frame is drawn.
#[allow(dead_code)]
pub fn app_with_every_review() -> (App, Sink) {
    use crossterm::event::{KeyCode, KeyEvent};
    let (mut app, mut term) = app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    app.update(&Update::Pr(Box::new(every_review_view())));
    // `b`: every comment whole, its code blocks counted.
    app.handle_key(KeyEvent::from(KeyCode::Char('b')));
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    (app, term)
}

/// The first PR's view with every review at its limit
/// (`app_with_every_review`).
#[allow(dead_code)]
pub fn every_review_view() -> gic_core::cache::PrView {
    use gic_core::cache::{Opinionated, PrDetailView, PrView, ReviewRecord};
    let review = |i: u64, state: &str, body: Option<String>| ReviewRecord {
        author_login: Some(format!("reviewer-{i}")),
        author_kind: gic_proto::AuthorKind::User,
        author_association: None,
        state: state.into(),
        submitted_at_ms: Some(NOW - i as i64 * 60_000),
        body,
        // Half of them on the head, half on an older commit (#672).
        commit: Some(Some(if i.is_multiple_of(2) {
            "abc".to_owned()
        } else {
            "e".repeat(40)
        })),
    };
    let text = |i: u64| {
        let line = format!("Review {i}: the refresh path needs\u{a0}a lock. ").repeat(200);
        let mut text = "```\nlet ok = true;\u{FE01}\u{FE02}\n```\n".to_owned();
        text.push_str(&std::iter::repeat_n(line, 8).collect::<Vec<_>>().join("\n"));
        let mut end = 65_536;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text
    };
    let conversation = gic_core::cache::Conversation {
        comments: (0..50)
            .map(|c| gic_core::cache::ConversationComment {
                db_id: 2_000 + c,
                author_login: Some(format!("user{c}")),
                author_kind: gic_proto::AuthorKind::User,
                author_association: None,
                body: format!(
                    "Comment {c}:\n```\nrun\u{E0041}\n```\n{}",
                    "More\u{a0}words here. ".repeat(200)
                ),
                created_at_ms: NOW - c as i64 * 60_000,
                minimized: false,
                minimized_reason: None,
            })
            .collect(),
        total: 50,
        reviews: None,
    };
    let mut summary = pr(0);
    let mut row = pr(1).details;
    if let Some(d) = row.as_mut() {
        d.review_decision = None;
        d.head_sha = Some("abc".into());
        d.opinions = Some(gic_core::review::Opinions {
            approved: 100,
            changes_requested: 0,
            bots: None,
        });
    }
    summary.details = row;
    // Read at the PR's last update: the Checked block shows its reviews
    // (#856).
    let updated = summary.updated_at_ms;
    let mut view = PrView {
        drift: None,
        standing: None,
        summary,
        body: "A body.".into(),
        code: Default::default(),
        doc: std::sync::Arc::new(gic_core::markdown::Doc::parse("A body.")),
        node_id: "PR_0".into(),
        detail: Some(PrDetailView {
            pending_review: None,
            asks: None,
            base_oid: None,
            ci_state: None,
            life: None,
            stack_layers: None,
            pr_updated_at_ms: Some(updated),
            fetched_at_ms: NOW,
            head_sha: Some("abc".into()),
            checks: vec![],
            checks_total: 0,
            check_medians: Vec::new(),
            run_again: Vec::new(),
            events_known: true,
            merge: None,
            reviews: (0..100).map(|i| review(i, "COMMENTED", None)).collect(),
            opinions: Some(Opinionated {
                reviews: (0..100)
                    .map(|i| review(i, "APPROVED", Some(text(i))))
                    .collect(),
                total: 100,
            }),
            requested_reviewers: vec![],
            requested_total: 0,
            threads: vec![],
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: Some(None),
            checks_at_ms: NOW,
            conversation: Some(conversation),
        }),
        since_review: None,
        landing: None,
        files: None,
        overlap: None,
        checked: None,
        main_ci_time: None,
        review_wait: None,
    };
    // Found off the UI loop, as the cache read does.
    view.code = std::sync::Arc::new(gic_core::cache::bodies_code(view.detail.as_ref()));
    // What was checked on the head, with a PR of 250 commits (#672).
    let mut oids: Vec<String> = (0..249).map(|i| format!("{i:040x}")).collect();
    oids.insert(3, "e".repeat(40));
    oids.push("abc".into());
    let commits = gic_core::checked::HeadCommits {
        head: "abc".into(),
        base: None,
        oids,
        complete: true,
    };
    view.with_checked(Some(&commits), None)
}

/// The threads of the PR view at its limit, each of 50 comments: 7,500,
/// the most a detail holds (`gic_github::detail::MORE_THREADS_BELOW`, #411).
#[allow(dead_code)]
pub const EVERY_THREAD: u64 = 150;

/// The PR view of the first PR at its limit (ADR 0017, #411):
/// `EVERY_THREAD` threads of 50 comments, and 100 checks (NEX-73). Its
/// detail arrived; no frame shows it yet.
#[allow(dead_code)]
pub fn app_with_every_thread_arrived() -> (App, Sink) {
    app_with_every_thread_and("A body.", None)
}

/// The PR view at its limit with `body` and the conversation (NEX-161).
/// The description is parsed here, as the session's worker does.
#[allow(dead_code)]
pub fn app_with_every_thread_and(
    body: &str,
    conversation: Option<gic_core::cache::Conversation>,
) -> (App, Sink) {
    every_thread(body, conversation, None)
}

/// The PR view at its limit, with `first` as the first comment of the
/// first thread (NEX-231: a huge line).
#[allow(dead_code)]
pub fn app_with_every_thread_first(first: &str) -> (App, Sink) {
    every_thread("A body.", None, Some(first))
}

fn every_thread(
    body: &str,
    conversation: Option<gic_core::cache::Conversation>,
    first: Option<&str>,
) -> (App, Sink) {
    every_thread_of(EVERY_THREAD, body, conversation, first, "")
}

/// `app_with_every_thread` with `more` after the text of each comment
/// (#657): long comments, which the diff's `b` wraps.
#[allow(dead_code)]
pub fn app_with_every_thread_longer(more: &str) -> (App, Sink) {
    let (app, mut term) = every_thread_of(EVERY_THREAD, "A body.", None, None, more);
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    (app, term)
}

/// The PR view with one thread of 50 comments, each with `more` after
/// its text (#744): one thread at GitHub's limit, which the diff wraps
/// over several frames.
#[allow(dead_code)]
pub fn app_with_one_long_thread(more: &str) -> (App, Sink) {
    let (app, mut term) = every_thread_of(1, "A body.", None, None, more);
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    (app, term)
}

fn every_thread_of(
    count: u64,
    body: &str,
    conversation: Option<gic_core::cache::Conversation>,
    first: Option<&str>,
    more: &str,
) -> (App, Sink) {
    use crossterm::event::{KeyCode, KeyEvent};
    use gic_core::cache::{
        CheckKind, CheckRecord, CommentRecord, PrDetailView, PrView, ThreadRecord,
    };
    let (mut app, term) = app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let hunk = "@@ -80,6 +80,9 @@ fn refresh() {\n     let token = cache.get();\n+    let _guard = lock.lock();\n+    if token.expired() {";
    let threads = (0..count)
        .map(|t| ThreadRecord {
            node_id: format!("T_{t}"),
            path: format!("src/module_{}/file_{t}.rs", t % 7),
            line: Some(10 + t),
            original_line: Some(10 + t),
            start_line: None,
            diff_side: Some("RIGHT".into()),
            // Resolved and open threads mix: the view sorts them.
            is_resolved: t % 3 == 0,
            is_outdated: false,
            comments: (0..50)
                .map(|c| CommentRecord {
                    db_id: t * 100 + c + 1,
                    author_login: Some(format!("reviewer{}", c % 5)),
                    author_kind: gic_proto::AuthorKind::User,
                    body: match first {
                        Some(text) if t == 0 && c == 0 => text.to_owned(),
                        _ => format!(
                            "Comment {c} on thread {t}: this needs a lock around the refresh.\nSecond line of the comment with more words to wrap.{more}"
                        ),
                    },
                    created_at_ms: NOW - (c as i64) * 60_000,
                    published_at_ms: None,
                    diff_hunk: hunk.into(),
                    author_association: None,
                    state: None,
                    minimized: None,
                    minimized_reason: None,
                })
                .collect(),
            comments_total: 50,
            viewer_can_resolve: None,
            viewer_can_unresolve: None,
        })
        .collect();
    let checks = (0..100)
        .map(|i| CheckRecord {
            app_id: None,
            is_required: None,
            key: format!("run:{}", i + 1),
            kind: CheckKind::Run,
            name: format!("job {i}"),
            workflow: Some("CI".into()),
            event: None,
            status: Some("COMPLETED".into()),
            conclusion: Some(if i % 10 == 0 { "FAILURE" } else { "SUCCESS" }.into()),
            started_at_ms: Some(NOW - 600_000),
            completed_at_ms: Some(NOW - 300_000),
            url: None,
            attempt: None,
            description: None,
        })
        .collect();
    app.update(&gic_core::session::Update::Pr(Box::new(PrView {
        drift: None,
        standing: None,
        summary: pr(0),
        body: body.into(),
        code: Default::default(),
        doc: std::sync::Arc::new(gic_core::markdown::Doc::parse(body)),
        node_id: "PR_0".into(),
        detail: Some(PrDetailView {
            pending_review: None,
            asks: None,
            base_oid: None,
            ci_state: None,
            life: None,
            stack_layers: None,
            pr_updated_at_ms: None,
            fetched_at_ms: NOW,
            head_sha: None,
            checks,
            checks_total: 100,
            check_medians: Vec::new(),
            run_again: Vec::new(),
            events_known: true,
            merge: None,
            reviews: vec![],
            requested_reviewers: vec![],
            requested_total: 0,
            threads,
            threads_total: count,
            thread_commits: Default::default(),
            merge_oid: Some(None),
            checks_at_ms: NOW,
            opinions: None,
            conversation,
        }),
        since_review: None,
        landing: None,
        files: None,
        overlap: None,
        checked: None,
        main_ci_time: None,
        review_wait: None,
    })));
    (app, term)
}
