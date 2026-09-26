//! A generated review queue at the list limit, for the frame speed gates
//! (NEX-12). Shared by `tests/frame_budget.rs` and `benches/frame.rs`.

use std::io;

use ngt_core::cache::{PrDetailsView, PrSummary, SectionView, SyncStatus};
use ngt_core::config::IconSet;
use ngt_core::session::{LIST_LIMIT, Update};
use ngt_proto::{CiState, Host, PrId, PrRef, PrState, ReviewDecision};
use ngt_tui::app::App;
use ngt_tui::terminal::draw_synced;
use ngt_tui::theme::Theme;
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
        author_is_bot: i.is_multiple_of(29),
        state: PrState::Open,
        is_draft: i.is_multiple_of(11),
        labels: vec![],
        comments_count: i % 17,
        created_at_ms: NOW - i as i64 * 3_600_000,
        updated_at_ms: NOW - i as i64 * 60_000,
        fetched_at_ms: NOW,
        details: (!i.is_multiple_of(10)).then(|| PrDetailsView {
            base_ref: None,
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
        }),
    }
}

/// A terminal that encodes every frame like the real one and throws the
/// bytes away.
pub type Sink = Terminal<CrosstermBackend<io::Sink>>;

/// The app showing a full list at 200x50, with its first frame drawn.
pub fn app_with_full_list() -> (App, Sink) {
    // Moving and jumping send no commands; the receiver is not needed.
    let (tx, _) = mpsc::channel(8);
    let mut app = App::new(
        Theme::new(IconSet::Unicode, true),
        ngt_core::session::Section::defaults(),
        tx,
    );
    app.set_now(NOW);
    app.update(&Update::Section(SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(SyncStatus {
            last_attempt_at_ms: NOW,
            last_synced_at_ms: Some(NOW),
            complete: Some(true),
            total: Some(LIST_LIMIT as u64),
            last_error: None,
            next_allowed_at_ms: None,
        }),
        prs: (0..LIST_LIMIT as u64).map(pr).collect(),
    }));
    let mut term = Terminal::with_options(
        CrosstermBackend::new(io::sink()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 200, 50)),
        },
    )
    .unwrap();
    draw_synced(&mut term, |f| app.render(f)).unwrap();
    (app, term)
}
