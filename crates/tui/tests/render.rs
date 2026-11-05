//! Frame tests. Views are drawn into a `TestBackend` and compared with insta
//! snapshots. Every view gets a snapshot at 80x24 and at 200x50, and at least
//! one with the ascii icon set (ADR 0005). All times are fixed, so every
//! age on screen is exact.

#[path = "support/doctor.rs"]
mod doctor_fixture;

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::cache::{
    CheckKind, CheckRecord, CommentRecord, Label, PrDetailView, PrDetailsView, PrSummary, PrView,
    ReviewRecord, SectionView, SyncError, SyncStatus, ThreadRecord,
};
use ngt_core::config::{IconSet, Palette};
use ngt_core::session::{Command, LIST_LIMIT, Update};
use ngt_core::sort::{By, Order};
use ngt_proto::{CiState, Host, PrId, PrRef, PrState, ReviewDecision};
use ngt_tui::app::App;
use ngt_tui::terminal::draw_synced;
use ngt_tui::theme::Theme;
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};
use tokio::sync::mpsc;

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
/// The time every frame shows.
const NOW: i64 = 1_790_244_672_000; // 2026-09-24T10:11:12Z

fn pr(
    repo: &str,
    number: u64,
    title: &str,
    author: Option<&str>,
    updated_ago: i64,
    details: Option<(Option<CiState>, Option<ReviewDecision>)>,
) -> PrSummary {
    PrSummary {
        id: PrId {
            host: Host::github_com(),
            repo_db_id: 100 + number,
            number,
        },
        pr_ref: PrRef {
            host: Host::github_com(),
            full_name: repo.into(),
            number,
        },
        title: title.into(),
        author_login: author.map(str::to_owned),
        author_kind: ngt_proto::AuthorKind::User,
        state: PrState::Open,
        is_draft: false,
        labels: vec![],
        comments_count: 3,
        created_at_ms: NOW - 5 * DAY,
        updated_at_ms: NOW - updated_ago,
        fetched_at_ms: NOW - 2 * MIN,
        details: details.map(|(ci, review)| PrDetailsView {
            stack: Some(None),
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: review,
            ci_state: ci,
            head_sha: Some("abc".into()),
            fetched_at_ms: NOW - 2 * MIN,
            ci_known: true,
            ci_at_ms: NOW - 2 * MIN,
            waiting: None,
            checking_waiting: false,
            asked_at_ms: None,
            since: None,
            links: None,
            head_at_ms: Some(NOW - 2 * MIN),
            retention: ngt_core::ci::Retention::default(),
            review_known: true,
            opinions: Some(ngt_core::review::Opinions {
                approved: 0,
                changes_requested: 0,
                bots: None,
            }),
            size: None,
            mergeable: None,
            areas: None,
        }),
        seen_ms: None,
    }
}

fn queue() -> Vec<PrSummary> {
    use CiState::*;
    use ReviewDecision::*;
    let mut draft = pr(
        "org/web-app",
        9921,
        "Migrate settings page to the new router",
        Some("lena-s"),
        HOUR,
        Some((Some(Pending), Some(ReviewRequired))),
    );
    draft.is_draft = true;
    let mut bot = pr(
        "org/infra-terraform-modules",
        311,
        "Bump aws provider to 6.14",
        Some("renovate"),
        5 * HOUR,
        Some((Some(Success), Some(ReviewRequired))),
    );
    bot.author_kind = ngt_proto::AuthorKind::Bot;
    bot.labels = vec![Label {
        name: "dependencies".into(),
        color: "0366d6".into(),
    }];
    vec![
        pr(
            "org/api-gateway",
            4812,
            "Fix token refresh race in session middleware",
            Some("mkoenig"),
            12 * MIN,
            Some((Some(Failure), Some(ReviewRequired))),
        ),
        draft,
        pr(
            "org/api-gateway",
            4807,
            "Add rate-limit headers to public endpoints",
            Some("jdoe"),
            3 * HOUR,
            Some((Some(Success), Some(Approved))),
        ),
        bot,
        pr(
            "org/billing",
            1204,
            "Handle Stripe webhook retries idempotently",
            Some("akira"),
            23 * HOUR,
            Some((Some(Error), Some(ReviewRequired))),
        ),
        pr(
            "org/dotfiles-shared",
            57,
            "Document the new zsh prompt setup",
            None,
            4 * DAY,
            Some((None, None)),
        ),
        pr(
            "org/mobile-ios",
            2210,
            "Cache avatar images on disk",
            Some("nina"),
            14 * DAY,
            None,
        ),
    ]
}

fn synced(ago: i64, error: Option<&str>) -> SyncStatus {
    SyncStatus {
        last_attempt_at_ms: NOW - if error.is_some() { 3 * MIN } else { ago },
        last_synced_at_ms: Some(NOW - ago),
        last_synced_end_ms: None,
        complete: Some(true),
        read_all: Some(true),
        total: None,
        last_error: error.map(|m| SyncError {
            code: "rate_limited".into(),
            message: m.into(),
        }),
        next_allowed_at_ms: None,
        hidden: None,
        waiting_error: None,
        asks_error: None,
        since_error: None,
        links_error: None,
    }
}

thread_local! {
    /// `Harness::new` draws in colour while this is set (`in_colour`).
    static IN_COLOUR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// `Harness::new` draws with this theme while it is set (`in_theme`).
    static IN_THEME: std::cell::Cell<Option<Theme>> = const { std::cell::Cell::new(None) };
}

/// A view as `open` builds it, but in colour: for a painted snapshot of
/// any view (NEX-259) without a colour copy of each helper.
fn in_colour(open: impl FnOnce() -> Harness) -> Harness {
    IN_COLOUR.with(|c| c.set(true));
    let h = open();
    IN_COLOUR.with(|c| c.set(false));
    h
}

/// A view as `open` builds it, with the terminal's tones of `theme`: for
/// the colour frames of every view (`shots`, NEX-287).
fn in_theme(theme: Theme, open: impl FnOnce() -> Harness) -> Harness {
    IN_THEME.with(|c| c.set(Some(theme)));
    let h = open();
    IN_THEME.with(|c| c.set(None));
    h
}

struct Harness {
    app: App,
    commands: mpsc::Receiver<Command>,
}

impl Harness {
    fn new(icons: IconSet) -> Self {
        Self::themed(
            IN_THEME
                .with(std::cell::Cell::get)
                .unwrap_or_else(|| Theme::new(icons, IN_COLOUR.with(std::cell::Cell::get))),
        )
    }

    fn themed(theme: Theme) -> Self {
        let (tx, commands) = mpsc::channel(8);
        let mut app = App::new(theme, ngt_core::session::Section::defaults(), tx);
        app.set_now(NOW);
        app.update(&Update::Account {
            label: "torben@github.com".into(),
            previous: None,
        });
        Self { app, commands }
    }

    fn with(mut self, view: SectionView) -> Self {
        self.app.update(&Update::Section(view));
        self
    }

    /// The account hides the list's preview (NEX-254): for tests of the
    /// list's own columns on wide screens.
    fn no_preview(mut self) -> Self {
        self.app.update(&Update::Prefs(ngt_core::prefs::Prefs {
            hide_preview: true,
            ..Default::default()
        }));
        self
    }

    fn press(&mut self, code: KeyCode) {
        self.app.handle_key(KeyEvent::from(code));
    }

    /// The PR the app asked the session to open, skipping `Active`.
    fn opened_id(&mut self) -> Option<PrId> {
        std::iter::from_fn(|| self.commands.try_recv().ok()).find_map(|c| match c {
            Command::Open(id) => Some(id),
            _ => None,
        })
    }

    fn screen(&self, width: u16, height: u16) -> String {
        self.drawn(width, height).to_string()
    }

    /// The screen once a wait is past its quiet time (NEX-255): a first
    /// frame starts the wait's clock, and its label shows from 300 ms on.
    /// The clock goes back to `NOW` after.
    fn waited(&mut self, width: u16, height: u16) -> String {
        self.drawn(width, height);
        self.app
            .set_now(NOW + ngt_tui::components::status::QUIET_MS);
        let screen = self.screen(width, height);
        self.app.set_now(NOW);
        screen
    }

    /// Two frames 400 ms apart, then the clock back at `NOW`: the
    /// diff's hunks on screen stay long enough to be seen (NEX-295, D8).
    fn dwelt(&mut self, width: u16, height: u16) {
        self.drawn(width, height);
        self.app.set_now(NOW + 400);
        self.drawn(width, height);
        self.app.set_now(NOW);
    }

    /// The drawn cells with their styles: a moved cursor changes only a style.
    fn drawn(&self, width: u16, height: u16) -> TestBackend {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| self.app.render(frame)).unwrap();
        terminal.backend().clone()
    }
}

/// The PR view's two columns (NEX-294) as rows of their own: each row
/// with the rule between the columns becomes its left part, then its
/// right part, each quoted as a screen row is. A test that reads a row
/// from its first cell reads either column so. The ascii rule is `|`
/// between spaces.
fn columns_apart(screen: &str) -> String {
    screen
        .lines()
        .map(|l| {
            let at = l.find('│').map(|at| (at, '│'.len_utf8()));
            match at.or_else(|| l.find(" | ").map(|at| (at + 1, 1))) {
                Some((at, rule)) => format!("{}\"\n\"{}", &l[..at], &l[at + rule..]),
                None => l.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The PR view's facts column (NEX-294): each row up to the rule
/// between the columns; a row without the rule whole.
fn facts_column(screen: &str) -> Vec<String> {
    screen
        .lines()
        .map(|l| {
            let at = l.find('│').or_else(|| l.find(" | ").map(|at| at + 1));
            at.map_or(l, |at| &l[..at])
                .trim_matches('"')
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn normal() -> SectionView {
    SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(MIN, None)),
        prs: queue(),
    }
}

/// NEX-170: `y` offers the chosen PR's head branch only when the name is
/// stored and passes its check. A name that fails the check shows no row,
/// never a cleaned or changed one.
#[test]
fn the_copy_menu_offers_a_stored_branch_that_passes_its_check() {
    for (branch, shown) in [
        (Some("feat/copy-branch_1.2"), true),
        (Some("fix; rm -rf ~"), false),
        (Some("-d"), false),
        (Some("a..b"), false),
        (Some("caf\u{e9}"), false),
        (None, false),
    ] {
        let mut view = normal();
        for pr in &mut view.prs {
            if let Some(d) = pr.details.as_mut() {
                d.head_ref = branch.map(str::to_owned);
            }
        }
        let mut h = Harness::new(IconSet::Unicode).with(view);
        h.press(KeyCode::Char('y'));
        let screen = h.screen(120, 30);
        assert!(screen.contains("checkout"), "the menu is open:\n{screen}");
        assert_eq!(screen.contains(" branch "), shown, "{branch:?}:\n{screen}");
        if shown {
            assert!(screen.contains("feat/copy-branch_1.2"), "{screen}");
        }
    }
}

#[test]
fn list_80x24() {
    insta::assert_snapshot!(Harness::new(IconSet::Unicode).with(normal()).screen(80, 24));
}

#[test]
fn list_200x50() {
    insta::assert_snapshot!(
        Harness::new(IconSet::Unicode)
            .with(normal())
            .screen(200, 50)
    );
}

/// NEX-283: long logins, as a person's and a bot's look on GitHub.
fn long_authors() -> SectionView {
    let mut view = normal();
    view.prs[0].author_login = Some("williammartin".into());
    view.prs[3].author_login = Some("dependabot".into());
    view
}

/// NEX-283: from 160 columns the author keeps 16 cells beside the
/// preview, so long logins show whole. Below 160 nothing moves.
#[test]
fn long_authors_show_whole_beside_the_preview() {
    let h = Harness::new(IconSet::Unicode).with(long_authors());
    for (w, rows) in [(200, 50), (160, 50)] {
        let screen = h.screen(w, rows);
        assert!(screen.contains("williammartin "), "{w}: {screen}");
        assert!(screen.contains("(dependabot) "), "{w}: {screen}");
    }
    let screen = h.screen(159, 50);
    assert!(screen.contains("williamma⋯"), "{screen}");
    assert!(screen.contains("(dependab⋯"), "{screen}");
}

#[test]
fn long_authors_200x50() {
    insta::assert_snapshot!(
        Harness::new(IconSet::Unicode)
            .with(long_authors())
            .screen(200, 50)
    );
}

/// NEX-283: without the preview the title stops at 72 cells, cut with
/// the ellipsis, and the author takes its cells. Below 160 it does not.
#[test]
fn a_wide_list_caps_the_title_and_widens_the_author() {
    let mut view = normal();
    view.prs[0].title = long_title();
    view.prs[0].author_login = Some("copilot-swe-agent-for-org".into());
    let h = Harness::new(IconSet::Unicode).with(view).no_preview();
    let screen = h.screen(200, 50);
    assert_eq!(cut_cells(&screen, "A very"), 72, "{screen}");
    assert!(screen.contains("copilot-swe-agent-for-o⋯"), "{screen}");
    let screen = h.screen(159, 50);
    assert!(cut_cells(&screen, "A very") < 72, "{screen}");
    assert!(screen.contains("copilot-swe-age⋯"), "{screen}");
}

#[test]
fn list_ascii_80x24() {
    let mut h = Harness::new(IconSet::Ascii).with(normal());
    h.press(KeyCode::Down);
    insta::assert_snapshot!(h.screen(80, 24));
}

/// NEX-283: from 160 columns the context block has 28 cells for a value,
/// and the key columns share the rest equally. Below 160 the account is
/// cut in the middle and the columns keep their shares.
#[test]
fn a_wide_header_shows_a_long_account_whole() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let account = "williammartin@github.com";
    h.app.update(&Update::Account {
        label: account.into(),
        previous: None,
    });
    let heads = |screen: &str| -> Vec<usize> {
        ["NAVIGATE", "ACT", "VIEW", "GO TO"]
            .iter()
            .map(|head| col(screen, "CONTEXT", head))
            .collect()
    };
    let screen = h.screen(200, 50);
    assert!(screen.contains(account), "{screen}");
    assert_eq!(heads(&screen), [40, 72, 104, 136], "{screen}");
    let screen = h.screen(160, 50);
    assert!(screen.contains(account), "{screen}");
    assert_eq!(heads(&screen), [40, 64, 88, 112], "{screen}");
    let screen = h.screen(159, 50);
    assert!(screen.contains("williammar⋯ithub.com"), "{screen}");
    assert_eq!(heads(&screen), [32, 62, 86, 111], "{screen}");
}

/// NEX-67: emoji sequences in titles keep every column in place. The
/// author column starts at the same cell in each row, as the buffer (and
/// so every terminal) places it.
fn emoji_list() -> Harness {
    let titles = [
        "👋🏽 Add a greeting for new users of the web app and the docs",
        "❤\u{fe0f} Thank-you page",
        "Fix the 👩\u{200d}💻 icon in the header",
        "Plain title for comparison",
    ];
    let prs = titles
        .iter()
        .enumerate()
        .map(|(i, t)| pr("org/web", 10 + i as u64, t, Some("lena"), HOUR, None))
        .collect();
    Harness::new(IconSet::Unicode).with(SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(MIN, None)),
        prs,
    })
}

#[test]
fn emoji_keep_the_columns_in_place() {
    for (w, h) in [(80, 24), (200, 50)] {
        let harness = emoji_list();
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| harness.app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        let starts: Vec<u16> = (0..h)
            .filter_map(|y| {
                (0..w.saturating_sub(4)).find(|&x| {
                    (0..4).all(|k| buf[(x + k, y)].symbol() == &"lena"[k as usize..k as usize + 1])
                })
            })
            .collect();
        assert_eq!(starts.len(), 4, "{w}x{h}: every row shows its author");
        assert!(
            starts.iter().all(|x| *x == starts[0]),
            "{w}x{h}: {starts:?}"
        );
    }
    insta::assert_snapshot!("emoji_list_80x24", emoji_list().screen(80, 24));
    insta::assert_snapshot!("emoji_list_200x50", emoji_list().screen(200, 50));
}

#[test]
fn list_first_run_is_fetching_not_empty() {
    insta::assert_snapshot!(Harness::new(IconSet::Unicode).screen(80, 12));
}

#[test]
fn list_empty_after_a_successful_sync() {
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(MIN, None)),
        prs: vec![],
    };
    insta::assert_snapshot!(Harness::new(IconSet::Unicode).with(view).screen(80, 12));
}

/// NEX-280: a list with no row (first run, or a filter that keeps none)
/// offers no key that needs a row: not Enter, not `j/k`.
#[test]
fn a_list_without_rows_offers_no_row_keys() {
    let mut first = Harness::new(IconSet::Unicode);
    assert!(!offers(&mut first, "enter", "open"));
    assert!(!offers(&mut first, "j/k", "move"));
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    assert!(offers(&mut h, "enter", "open"));
    assert!(offers(&mut h, "j/k", "move"));
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "no-such-title");
    h.press(KeyCode::Enter);
    assert!(
        h.screen(80, 24).contains("No PRs match"),
        "{}",
        h.screen(80, 24)
    );
    assert!(!offers(&mut h, "enter", "open"));
    assert!(!offers(&mut h, "j/k", "move"));
}

#[test]
fn list_failed_sync_keeps_stale_data_with_its_age() {
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(
            47 * MIN,
            Some("rate limited by github.com; retry in 60 s"),
        )),
        prs: queue(),
    };
    insta::assert_snapshot!(Harness::new(IconSet::Unicode).with(view).screen(80, 24));
}

#[test]
fn list_never_synced_and_failed_says_so() {
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(SyncStatus {
            last_attempt_at_ms: NOW - MIN,
            last_synced_at_ms: None,
            last_synced_end_ms: None,
            complete: None,
            read_all: None,
            total: None,
            last_error: Some(SyncError {
                code: "network".into(),
                message: "cannot reach github.com: timed out".into(),
            }),
            next_allowed_at_ms: None,
            hidden: None,
            waiting_error: None,
            asks_error: None,
            since_error: None,
            links_error: None,
        }),
        prs: vec![],
    };
    insta::assert_snapshot!(Harness::new(IconSet::Unicode).with(view).screen(80, 12));
}

#[test]
fn list_blocked_without_data() {
    let mut h = Harness::new(IconSet::Unicode);
    h.app.update(&Update::Blocked {
        code: "auth",
        message: "gh is not logged in to github.com".into(),
        remediation: Some("Run `gh auth login`, or set GH_TOKEN.".into()),
    });
    insta::assert_snapshot!(h.screen(80, 12));
}

/// NEX-52: error text can hold host text; bidi and invisible marks never
/// reach the status line or the empty-list text.
#[test]
fn error_text_is_cleaned_on_the_list() {
    let blocked = Update::Blocked {
        code: "host",
        message: "HTTP 403: evil\u{202E}txt.exe\u{200B}".into(),
        remediation: Some("see\u{2066}here".into()),
    };
    let mut empty = Harness::new(IconSet::Unicode);
    empty.app.update(&blocked);
    let mut full = Harness::new(IconSet::Unicode).with(normal());
    full.app.update(&blocked);
    for screen in [empty.screen(80, 12), full.screen(80, 24)] {
        assert!(screen.contains("evil txt.exe"), "{screen}");
        assert!(
            !screen.contains(['\u{202E}', '\u{200B}', '\u{2066}']),
            "{screen}"
        );
    }
}

#[test]
fn list_incomplete_result_says_how_many() {
    let mut sync = synced(MIN, None);
    sync.complete = Some(false);
    sync.total = Some(1_500);
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(sync),
        prs: queue()[..2].to_vec(),
    };
    let screen = Harness::new(IconSet::Unicode).with(view).screen(80, 8);
    assert!(screen.contains("(2 of 1500)"), "{screen}");
    assert!(screen.contains("incomplete: 2 of 1500 shown"), "{screen}");
}

#[test]
fn list_marks_data_stale_after_two_missed_polls() {
    let fresh = Harness::new(IconSet::Unicode)
        .with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(MIN, None)),
            prs: queue(),
        })
        .screen(80, 6);
    assert!(!fresh.contains("STALE"), "{fresh}");
    let old = Harness::new(IconSet::Unicode)
        .with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(MIN + 1_000, None)),
            prs: queue(),
        })
        .screen(80, 6);
    // The header's freshness, in short words at 80 columns (NEX-157).
    assert!(
        old.lines()
            .next()
            .unwrap_or_default()
            .contains("STALE · 1m ago"),
        "{old}"
    );
    // Fresh data, but the last attempt failed: red in the header, and why
    // in the banner over the rows, which stay (NEX-254).
    let failed = Harness::new(IconSet::Unicode)
        .with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(MIN, Some("timed out"))),
            prs: queue(),
        })
        .screen(80, 6);
    let header = failed.lines().next().unwrap_or_default();
    assert!(header.contains("✗ failed · 1m ago"), "{failed}");
    assert!(!header.contains("STALE"), "{failed}");
    let banner = failed.lines().nth(2).unwrap_or_default();
    assert!(
        banner.contains("sync failed 3m ago: timed out · showing data from 1m ago"),
        "{failed}"
    );
}

#[test]
fn an_empty_list_after_a_failed_sync_never_claims_nothing_is_waiting() {
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(47 * MIN, Some("timed out"))),
        prs: vec![],
    };
    let screen = Harness::new(IconSet::Unicode).with(view).screen(80, 12);
    assert!(!screen.contains("are waiting"), "{screen}");
    assert!(
        screen.contains("matched at the last successful check, 47m ago"),
        "{screen}"
    );
}

#[test]
fn a_new_list_keeps_the_same_pr_selected() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Down);
    h.press(KeyCode::Down); // #4807
    // A sync moves #4807 to the top.
    let mut prs = queue();
    let moved = prs.remove(2);
    prs.insert(0, moved);
    h.app.update(&Update::Section(SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(0, None)),
        prs,
    }));
    h.press(KeyCode::Enter);
    let Some(id) = h.opened_id() else {
        panic!("no open")
    };
    assert_eq!(id.number, 4807);
}

fn opened() -> Harness {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Enter);
    h
}

#[test]
fn detail_80x24_before_the_body_loads() {
    insta::assert_snapshot!(opened().waited(80, 24));
}

#[test]
fn detail_80x24_with_body() {
    let mut h = opened();
    let summary = queue()[0].clone();
    h.app.update(&Update::Pr(Box::new(PrView {
        summary,
        body: "The refresh path races when two requests\nexpire at once.\n\n- adds a mutex\n- adds a test".into(),
        code: Default::default(),
        doc: std::sync::Arc::new(ngt_core::markdown::Doc::parse("The refresh path races when two requests\nexpire at once.\n\n- adds a mutex\n- adds a test")),
        node_id: "PR_1".into(),
        since_review: None,
        detail: None,
        landing: None,
        files: None,
        overlap: None,
    })));
    insta::assert_snapshot!(h.screen(80, 24));
}

#[test]
fn detail_200x50_unknown_details() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::End); // mobile-ios: never fetched details
    h.press(KeyCode::Enter);
    let screen = h.waited(200, 50);
    assert!(
        screen.contains("Review  ? not known") && screen.contains("CI      ? not known"),
        "{screen}"
    );
    insta::assert_snapshot!(screen);
}

#[test]
fn escape_sequences_in_titles_never_reach_the_terminal() {
    let mut evil = queue();
    evil[0].title = "fix\u{1b}[2J\u{1b}]52;c;cHduZWQ=\u{7} bug".into();
    let h = Harness::new(IconSet::Unicode).with(SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(0, None)),
        prs: evil,
    });
    let screen = h.screen(80, 8);
    assert!(
        !screen.contains('\u{1b}') && !screen.contains('\u{7}'),
        "{screen:?}"
    );
}

/// A writer the test can read after the terminal has written to it.
#[derive(Clone, Default)]
struct Capture(Rc<RefCell<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const BEGIN: &[u8] = b"\x1b[?2026h";
const END: &[u8] = b"\x1b[?2026l";

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Split the output into frames. Fail if any byte sits outside a
/// `BEGIN … END` pair or if the markers nest.
fn frames(mut out: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    while !out.is_empty() {
        assert!(out.starts_with(BEGIN), "bytes outside a frame: {out:?}");
        out = &out[BEGIN.len()..];
        let end = find(out, END).expect("frame without an end marker");
        let body = &out[..end];
        assert!(find(body, BEGIN).is_none(), "nested begin marker");
        frames.push(body);
        out = &out[end + END.len()..];
    }
    frames
}

#[test]
fn every_frame_is_inside_synchronized_output_markers() {
    let capture = Capture::default();
    let options = TerminalOptions {
        viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
    };
    let mut terminal =
        Terminal::with_options(CrosstermBackend::new(capture.clone()), options).unwrap();
    let mut h = Harness::new(IconSet::Unicode).with(normal());

    draw_synced(&mut terminal, |frame| h.app.render(frame)).unwrap();
    h.press(KeyCode::Enter);
    draw_synced(&mut terminal, |frame| h.app.render(frame)).unwrap();

    let out = capture.0.borrow();
    let frames = frames(&out);
    assert_eq!(frames.len(), 2);
    assert!(find(frames[0], b"api-gateway").is_some());
    // The PR view's title (ratatui writes only the cells that changed).
    assert!(find(frames[1], b"Fix token refresh race in session middleware").is_some());
}

/// Review finding 6: a host total below the rows shown never reads "3 of 2".
#[test]
fn an_incomplete_list_with_a_lagging_total_says_more_may_exist() {
    let mut sync = synced(MIN, None);
    sync.complete = Some(false);
    sync.total = Some(1);
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(sync),
        prs: queue()[..3].to_vec(),
    };
    let screen = Harness::new(IconSet::Unicode).with(view).screen(80, 8);
    assert!(screen.contains("(3+)"), "{screen}");
    assert!(!screen.contains("of 1"), "{screen}");
}

/// Review finding 5: an empty list from old data or while blocked never
/// says "no pull requests are waiting".
#[test]
fn an_empty_list_from_old_data_or_while_blocked_speaks_in_the_past() {
    let old = Harness::new(IconSet::Unicode)
        .with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(10 * MIN, None)),
            prs: vec![],
        })
        .screen(80, 12);
    assert!(!old.contains("are waiting"), "{old}");
    assert!(
        old.contains("matched at the last successful check, 10m ago"),
        "{old}"
    );

    let mut blocked = Harness::new(IconSet::Unicode).with(SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(MIN, None)),
        prs: vec![],
    });
    blocked.app.update(&Update::Blocked {
        code: "network",
        message: "cannot reach github.com".into(),
        remediation: None,
    });
    let blocked = blocked.screen(80, 12);
    assert!(!blocked.contains("are waiting"), "{blocked}");
}

/// Review finding 1: after an account switch, no row or view of the old
/// account stays on screen, and the header names both.
#[test]
fn a_new_account_clears_the_old_accounts_views() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Enter);
    assert_eq!(h.app.depth(), 2);
    h.app.update(&Update::Account {
        label: "other@ghe.example.com".into(),
        previous: Some("torben@github.com".into()),
    });
    assert_eq!(h.app.depth(), 1, "the old account's PR view closes");
    let screen = h.screen(100, 12);
    assert!(!screen.contains("#4807"), "{screen}");
    assert!(
        screen.contains("other@ghe.example.com (was torben@github.com)"),
        "{screen}"
    );
    assert!(screen.contains("Fetching from ghe.example.com"), "{screen}");
}

/// Opening a PR the session cannot find says so instead of loading forever.
#[test]
fn a_missing_pr_says_so() {
    let mut h = opened();
    let Some(id) = h.opened_id() else {
        panic!("no open")
    };
    h.app.update(&Update::PrMissing(id));
    let screen = h.screen(80, 24);
    assert!(!screen.contains("Loading"), "{screen}");
    assert!(screen.contains("not in this account's cache"), "{screen}");
}

/// A complete section larger than the list limit never shows the rows it
/// loaded as the whole count.
#[test]
fn a_list_cut_at_the_limit_shows_the_real_total() {
    let mut sync = synced(MIN, None);
    sync.total = Some(2_000);
    let row = &queue()[0];
    let prs = (0..LIST_LIMIT as u64)
        .map(|n| {
            let mut p = row.clone();
            p.id.number = n;
            p.pr_ref.number = n;
            p
        })
        .collect();
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(sync),
        prs,
    };
    let screen = Harness::new(IconSet::Unicode).with(view).screen(80, 12);
    assert!(screen.contains("(1000 of 2000)"), "{screen}");
    assert!(screen.contains("first 1000 of 2000 shown"), "{screen}");
}

/// GitHub's count can exceed the rows a complete search returns. A short
/// list then shows its own count and claims no hidden rows.
#[test]
fn a_host_count_above_a_short_complete_list_claims_no_hidden_rows() {
    let mut sync = synced(MIN, None);
    sync.total = Some(8);
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(sync),
        prs: queue(),
    };
    let screen = Harness::new(IconSet::Unicode).with(view).screen(80, 12);
    assert!(screen.contains("(7)"), "{screen}");
    assert!(!screen.contains("of 8"), "{screen}");
}

/// NEX-129: a rate limit on another section holds this one too, with no
/// failure of its own. The status line says why `r` waits.
#[test]
fn a_hold_without_a_failure_says_it_is_rate_limited() {
    let mut sync = synced(10 * MIN, None);
    sync.next_allowed_at_ms = Some(NOW + 150_000);
    let screen = Harness::new(IconSet::Unicode)
        .with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(sync.clone()),
            prs: queue(),
        })
        .screen(200, 12);
    assert!(screen.contains("rate limited: next sync in 3m"), "{screen}");
    sync.next_allowed_at_ms = Some(NOW - 1_000);
    let screen = Harness::new(IconSet::Unicode)
        .with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(sync),
            prs: queue(),
        })
        .screen(200, 12);
    assert!(
        !screen.contains("rate limited"),
        "a past hold is gone: {screen}"
    );
}

/// NEX-15: after a failure the status line says when the next try is, so
/// a quiet list during a rate limit does not look stuck.
#[test]
fn a_backoff_shows_when_the_next_try_is() {
    let mut sync = synced(10 * MIN, Some("rate limited by github.com"));
    sync.next_allowed_at_ms = Some(NOW + 42_000);
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(sync.clone()),
        prs: queue(),
    };
    let screen = Harness::new(IconSet::Unicode).with(view).screen(120, 12);
    assert!(screen.contains("next try in 42s"), "{screen}");

    // Long waits read in minutes; a past time is not shown.
    sync.next_allowed_at_ms = Some(NOW + 150_000);
    let screen = Harness::new(IconSet::Unicode)
        .with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(sync.clone()),
            prs: queue(),
        })
        .screen(120, 12);
    assert!(screen.contains("next try in 3m"), "{screen}");
    sync.next_allowed_at_ms = Some(NOW - 1_000);
    let screen = Harness::new(IconSet::Unicode)
        .with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(sync),
            prs: queue(),
        })
        .screen(120, 12);
    assert!(!screen.contains("next try"), "{screen}");
}

/// NEX-15: keys tell the session the user is here, at most every 10 s;
/// focus changes reach it at once.
#[test]
fn keys_and_focus_reach_the_session() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Down);
    h.press(KeyCode::Down);
    h.app.set_now(NOW + 11_000);
    h.press(KeyCode::Down);
    h.app.focus(false);
    let mut got = Vec::new();
    while let Ok(c) = h.commands.try_recv() {
        got.push(c);
    }
    assert_eq!(
        got,
        vec![Command::Active, Command::Active, Command::Focus(false)]
    );
}

fn check(key: &str, name: &str, status: &str, conclusion: Option<&str>, ago: i64) -> CheckRecord {
    CheckRecord {
        key: key.into(),
        kind: CheckKind::Run,
        name: name.into(),
        workflow: Some("CI".into()),
        event: None,
        status: Some(status.into()),
        conclusion: conclusion.map(str::to_owned),
        started_at_ms: Some(NOW - ago - MIN),
        completed_at_ms: conclusion.map(|_| NOW - ago),
        url: None,
    }
}

fn comment(id: u64, who: &str, body: &str, ago: i64) -> CommentRecord {
    CommentRecord {
        db_id: id,
        author_login: Some(who.into()),
        author_kind: ngt_proto::AuthorKind::User,
        body: body.into(),
        created_at_ms: NOW - ago,
        diff_hunk: "@@ -80,6 +80,9 @@ fn refresh() {\n     let token = cache.get();\n+    let _guard = lock.lock();\n+    if token.expired() {".into(),
        author_association: Some("MEMBER".into()),
        state: Some("SUBMITTED".into()),
        minimized: None,
        minimized_reason: None,
    }
}

/// A PR with failing and running checks, one open and two resolved threads.
fn with_detail(fetched_ago: i64) -> PrView {
    PrView {
        summary: queue()[0].clone(),
        body: "Adds a mutex around the refresh.".into(),
        code: Default::default(),
        doc: std::sync::Arc::new(ngt_core::markdown::Doc::parse(
            "Adds a mutex around the refresh.",
        )),
        node_id: "PR_1".into(),
        since_review: None,
        landing: None,
        detail: Some(PrDetailView {
            stack_layers: None,
            pr_updated_at_ms: None,
            thread_commits: Default::default(),
            merge_oid: Some(None),
            head_sha: None,
            fetched_at_ms: NOW - fetched_ago,
            checks: vec![
                check("run:1", "build", "COMPLETED", Some("SUCCESS"), 3 * MIN),
                check(
                    "run:2",
                    "test (linux)",
                    "COMPLETED",
                    Some("FAILURE"),
                    2 * MIN,
                ),
                check("run:3", "test (macos)", "IN_PROGRESS", None, MIN),
                check("run:4", "lint", "COMPLETED", Some("SKIPPED"), 3 * MIN),
                check(
                    "run:5",
                    "deploy-preview",
                    "COMPLETED",
                    Some("SOMETHING_NEW"),
                    MIN,
                ),
            ],
            checks_total: 5,
            check_medians: Vec::new(),
            events_known: true,
            merge: None,
            reviews: vec![ReviewRecord {
                author_login: Some("lena-s".into()),
                author_kind: ngt_proto::AuthorKind::User,
                state: "CHANGES_REQUESTED".into(),
                submitted_at_ms: Some(NOW - HOUR),
                body: None,
            }],
            requested_reviewers: vec!["org/platform".into()],
            requested_total: 1,
            threads: vec![
                ThreadRecord {
                    node_id: "T_1".into(),
                    path: "src/session.rs".into(),
                    line: Some(84),
                    original_line: Some(84),
                    start_line: None,
                    diff_side: Some("RIGHT".into()),
                    is_resolved: false,
                    is_outdated: false,
                    comments: vec![
                        comment(1, "lena-s", "This lock is held across the await.", HOUR),
                        comment(2, "mkoenig", "Good catch, moving it.", 30 * MIN),
                    ],
                    comments_total: 2,
                    viewer_can_resolve: Some(true),
                    viewer_can_unresolve: Some(false),
                },
                ThreadRecord {
                    node_id: "T_2".into(),
                    path: "src/client.rs".into(),
                    line: None,
                    original_line: Some(12),
                    start_line: None,
                    diff_side: Some("RIGHT".into()),
                    is_resolved: true,
                    is_outdated: true,
                    comments: vec![comment(3, "lena-s", "nit", 2 * HOUR)],
                    comments_total: 1,
                    viewer_can_resolve: Some(true),
                    viewer_can_unresolve: Some(true),
                },
            ],
            threads_total: 2,
            checks_at_ms: NOW - fetched_ago,
            opinions: None,
            conversation: None,
            // A bot's comment 9 hours in, then lena-s asks for changes.
            life: Some(ngt_core::life::Life {
                reviews: vec![
                    ReviewRecord {
                        author_login: Some("coderabbitai".into()),
                        author_kind: ngt_proto::AuthorKind::Bot,
                        state: "COMMENTED".into(),
                        submitted_at_ms: Some(NOW - 5 * DAY + 9 * HOUR),
                        body: None,
                    },
                    ReviewRecord {
                        author_login: Some("lena-s".into()),
                        author_kind: ngt_proto::AuthorKind::User,
                        state: "CHANGES_REQUESTED".into(),
                        submitted_at_ms: Some(NOW - HOUR),
                        body: None,
                    },
                ],
                reviews_total: 2,
                ..Default::default()
            }),
        }),
        files: None,
        overlap: None,
    }
}

/// `with_detail(MIN)`, read for the row's head (`abc`).
fn for_the_head() -> PrView {
    let mut v = with_detail(MIN);
    if let Some(d) = v.detail.as_mut() {
        d.head_sha = Some("abc".into());
    }
    v
}

fn opened_with(view: PrView) -> Harness {
    let mut h = opened();
    h.app.update(&Update::Pr(Box::new(view)));
    h
}

mod merged_pr {
    use super::*;
    use ngt_core::landed::{Ci, LandedRow, PrLanding, PrLink, Release};

    fn landed(oid: char, ci: Ci, release: Release) -> LandedRow {
        LandedRow {
            repo: "cli/cli".into(),
            oid: oid.to_string().repeat(40),
            headline: "Fix the lock in refresh".into(),
            author_login: Some("lena-s".into()),
            landed_at_ms: NOW - 3 * HOUR,
            kind: "pr_merge".into(),
            actor_login: Some("lena-s".into()),
            position: 0,
            pr: PrLink::Pr(1),
            failed: if ci == Ci::Fail {
                vec!["Lint".into()]
            } else {
                vec![]
            },
            ci,
            release,
            red: vec![],
            reverts: ngt_core::landed::RevertLink::None,
            reverted_by: ngt_core::landed::RevertLink::None,
            retention: ngt_core::ci::Retention::default(),
            pr_facts: None,
            size: None,
            passed_on_retry: vec![],
            timing: Default::default(),
        }
    }

    /// The first PR of the queue, merged, with a landing and the host's
    /// merge commit.
    fn merged(commits: Vec<LandedRow>, merge: Option<Option<String>>) -> PrView {
        let mut v = with_detail(MIN);
        v.summary.state = PrState::Merged;
        let d = v.detail.as_mut().unwrap();
        d.merge_oid = merge;
        if let Some(life) = d.life.as_mut() {
            life.merged_at_ms = Some(NOW - MIN);
        }
        v.landing = Some(PrLanding {
            commits,
            branch: Some("trunk".into()),
            synced: true,
        });
        v
    }

    fn tagged() -> Release {
        Release::Tag {
            name: "v2.101.0".into(),
            prerelease: false,
        }
    }

    fn line(screen: &str) -> String {
        columns_apart(screen)
            .lines()
            .find(|l| l.contains(" Landed "))
            .unwrap_or_else(|| panic!("no Landed line in\n{screen}"))
            .trim_matches([' ', '"'])
            .to_owned()
    }

    #[test]
    fn merged_pr_80x24() {
        let v = merged(vec![landed('a', Ci::Pass, tagged())], None);
        insta::assert_snapshot!(opened_with(v).screen(80, 24));
    }

    /// NEX-69: a reverted PR says so on its landing line.
    #[test]
    fn merged_pr_200x50() {
        let mut row = landed('a', Ci::Pass, tagged());
        row.reverted_by = ngt_core::landed::RevertLink::Commit {
            oid: "f".repeat(40),
            pr: PrLink::Pr(4815),
        };
        let v = merged(vec![row], None);
        insta::assert_snapshot!(opened_with(v).screen(200, 50));
    }

    #[test]
    fn merged_pr_ascii_80x24() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        let pre = Release::Tag {
            name: "v2.102.0-rc.1".into(),
            prerelease: true,
        };
        h.app.update(&Update::Pr(Box::new(merged(
            vec![landed('a', Ci::Fail, pre)],
            None,
        ))));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// NEX-231: "reverted by" is a fact worth a look: magenta, not yellow.
    #[test]
    fn reverted_by_is_notable() {
        let mut row = landed('a', Ci::Pass, tagged());
        row.reverted_by = ngt_core::landed::RevertLink::Commit {
            oid: "f".repeat(40),
            pr: PrLink::Pr(4815),
        };
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(merged(vec![row], None))));
        assert_eq!(colour_of(&h, "reverted by #4815"), 'm');
    }

    /// NEX-51: where a merged PR went, in GitHub's words; the CI and the
    /// release of its newest landed commit; each unknown says so, and a
    /// missing landing says why.
    #[test]
    fn a_merged_pr_says_where_it_landed() {
        // One column: the facts column would wrap the line (NEX-294).
        let screen = |v: PrView| opened_with(v).screen(159, 50);
        let three = vec![
            landed('c', Ci::Fail, Release::NotYet),
            landed('b', Ci::Pass, Release::NotYet),
            landed('a', Ci::Pass, Release::NotYet),
        ];
        assert_eq!(
            line(&screen(merged(three, None))),
            "Landed  into trunk 3h ago as ccccccc and 2 more · CI ✗ failing (Lint) · release unreleased"
        );
        let unknown = vec![landed('a', Ci::Unknown, Release::Unknown)];
        assert!(
            line(&screen(merged(unknown, None))).ends_with("CI ? not known · release ? release")
        );
        assert_eq!(
            line(&screen(merged(vec![], Some(Some("d".repeat(40)))))),
            "Landed  merged as ddddddd · not in :landed, which holds 30 days of your repos"
        );
        assert!(
            line(&screen(merged(vec![], Some(None))))
                .contains("GitHub gives no merge commit · not in :landed")
        );
        let mut v = merged(vec![], Some(Some("d".repeat(40))));
        v.summary.details.as_mut().unwrap().base_ref = Some("release-1.0".into());
        assert!(line(&screen(v)).ends_with("merged into release-1.0, not trunk"));
        let mut v = merged(vec![], None);
        v.landing.as_mut().unwrap().synced = false;
        assert!(line(&screen(v)).contains("its repo's default branch is not synced"));
        // An open PR has no Landed line.
        assert!(
            !opened_with(with_detail(MIN))
                .screen(200, 50)
                .contains(" Landed ")
        );
    }
}

/// NEX-73: the PR view caches its rows above the description. A new
/// detail, the passing time and a failed fetch still show at once.
#[test]
fn the_pr_view_never_shows_old_rows() {
    let mut h = opened_with(with_detail(MIN));
    let screen = h.screen(120, 40);
    assert!(screen.contains("as of 1m ago"), "{screen}");
    assert!(screen.contains("1 failing"), "{screen}");

    let mut fresh = with_detail(MIN);
    fresh.detail.as_mut().unwrap().checks.clear();
    fresh.detail.as_mut().unwrap().checks_total = 0;
    h.app.update(&Update::Pr(Box::new(fresh)));
    let screen = h.screen(120, 40);
    assert!(
        screen.contains("CHECKS none"),
        "a new detail shows\n{screen}"
    );

    h.app.set_now(NOW + 5 * MIN);
    assert!(h.screen(120, 40).contains("as of 6m ago"), "the time moves");

    h.app.update(&Update::DetailFailed {
        id: queue()[0].id.clone(),
        code: "host",
        message: "GitHub refused it".into(),
    });
    assert!(
        h.screen(120, 40).contains("GitHub refused it"),
        "the failure shows"
    );
}

/// NEX-231: a row a section walk saw has its waiting workflows unread.
/// The PR view says "checking" only while its read runs; after the read
/// failed it says that they were not read, and why.
#[test]
fn checking_ends_when_the_read_fails() {
    let mut view = with_detail(MIN);
    let d = view.summary.details.as_mut().unwrap();
    d.ci_state = Some(CiState::Success);
    d.checking_waiting = true;
    let mut h = opened_with(view);
    h.app.update(&Update::Reading(ngt_core::session::Reading {
        pr: Some(queue()[0].id.clone()),
        ..Default::default()
    }));
    let screen = h.screen(120, 40);
    assert!(
        screen.contains("checking for workflows that wait for approval"),
        "{screen}"
    );
    h.app
        .update(&Update::Reading(ngt_core::session::Reading::default()));
    h.app.update(&Update::DetailFailed {
        id: queue()[0].id.clone(),
        code: "host",
        message: "timed out".into(),
    });
    let screen = h.screen(120, 40);
    assert!(!screen.contains("checking for"), "{screen}");
    assert!(
        screen.contains("workflows that wait for approval not read: the last sync failed"),
        "{screen}"
    );
}

/// NEX-53: checks from a snapshot of an older head say so.
#[test]
fn checks_of_an_older_head_say_so() {
    let mut view = with_detail(MIN);
    view.summary.details.as_mut().unwrap().head_sha = Some("b".repeat(40));
    view.detail.as_mut().unwrap().head_sha = Some("a".repeat(40));
    let screen = opened_with(view).screen(200, 50);
    assert!(
        screen.contains("these checks are for commit aaaaaaa; the PR's head is bbbbbbb now"),
        "{screen}"
    );
    let mut same = with_detail(MIN);
    let head = same.summary.details.as_ref().unwrap().head_sha.clone();
    same.detail.as_mut().unwrap().head_sha = head;
    assert!(
        !opened_with(same)
            .screen(200, 50)
            .contains("these checks are for")
    );
}

/// NEX-263: the PR's life under its facts. A mark per stored event, in
/// time order; the words start with the same marks.
mod life_line {
    use super::*;

    fn row<'a>(screen: &'a str, starts: &str) -> &'a str {
        screen
            .lines()
            .find(|l| l.trim_start_matches('"').starts_with(starts))
            .unwrap_or_else(|| panic!("no `{starts}` row\n{screen}"))
    }

    fn marks(row: &str) -> String {
        row.chars().filter(|c| "◦◉✗↻☑✓".contains(*c)).collect()
    }

    #[test]
    fn marks_and_words_follow_the_stored_events() {
        let screen = opened_with(with_detail(MIN)).screen(80, 24);
        let life = row(&screen, " Life");
        assert_eq!(marks(life), "◦◉✗↻", "{screen}");
        let words = row(&screen, "         ◉");
        assert!(
            words.contains(
                "◉ first review after 9h (bot)  ✗ changes requested 1h  ↻ last commit 2m"
            ),
            "{screen}"
        );
    }

    /// More reviews than the read holds: the latest change request is not
    /// known, so it is not marked. A merge ends the line, and its words
    /// count from when the PR opened.
    #[test]
    fn what_is_not_known_is_not_drawn() {
        let mut v = merged_pr_view();
        v.detail
            .as_mut()
            .unwrap()
            .life
            .as_mut()
            .unwrap()
            .reviews_total = 51;
        let screen = opened_with(v).screen(80, 24);
        assert_eq!(marks(row(&screen, " Life")), "◦◉↻✓", "{screen}");
        let words = row(&screen, "         ◉");
        assert!(!words.contains("changes requested"), "{screen}");
        // An ended PR's ages would all be about the same: its words say
        // how long after it opened.
        assert!(
            words.contains("↻ last commit after 4d  ✓ merged after"),
            "{screen}"
        );
    }

    #[test]
    fn a_detail_read_before_the_life_says_so() {
        let mut v = with_detail(MIN);
        v.detail.as_mut().unwrap().life = None;
        let screen = opened_with(v).screen(80, 24);
        assert!(row(&screen, " Life").contains("? not read yet"), "{screen}");
    }

    #[test]
    fn no_review_is_said() {
        let mut v = with_detail(MIN);
        v.detail.as_mut().unwrap().life = Some(ngt_core::life::Life::default());
        let screen = opened_with(v).screen(80, 24);
        assert!(
            screen.contains("↻ last commit 2m  no review yet"),
            "{screen}"
        );
    }

    fn merged_pr_view() -> PrView {
        let mut v = with_detail(MIN);
        v.summary.state = PrState::Merged;
        v.detail
            .as_mut()
            .unwrap()
            .life
            .as_mut()
            .unwrap()
            .merged_at_ms = Some(NOW - MIN);
        v
    }

    #[test]
    fn painted() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        insta::assert_snapshot!(diff_view::painted(&h, 80, 24));
    }
}

#[test]
fn detail_with_checks_and_threads_80x24() {
    insta::assert_snapshot!(opened_with(with_detail(20_000)).screen(80, 24));
}

#[test]
fn detail_with_checks_and_threads_200x50() {
    let screen = opened_with(with_detail(20_000)).screen(200, 50);
    // What needs attention is listed; what passed is counted.
    assert!(
        screen.contains("1 failing, 1 running, 1 not known, 1 passing, 1 skipped"),
        "{screen}"
    );
    // NEX-294: rows in columns; a state ngt does not know says what
    // the host sent after the row.
    assert!(
        screen.contains("✗ test (linux)    failing    CI  2m ago"),
        "{screen}"
    );
    assert!(
        screen.contains("? deploy-preview  not known  CI  1m ago"),
        "{screen}"
    );
    assert!(screen.contains("(COMPLETED/SOMETHING_NEW)"), "{screen}");
    // Two columns list every check (founder, 2026-11-04); one column
    // counts the ones that passed.
    assert!(screen.contains("✓ build "), "{screen}");
    let narrow = opened_with(with_detail(20_000)).screen(159, 50);
    assert!(
        !narrow.contains(" build "),
        "passed checks are counted, not listed: {narrow}"
    );
    assert!(
        screen.contains("THREADS 1 open · 0 waiting on you · 1 resolved · 1 outdated"),
        "{screen}"
    );
    assert!(
        screen.contains("+    let _guard = lock.lock();"),
        "{screen}"
    );
    assert!(
        screen.contains("src/client.rs:12 (outdated) resolved"),
        "{screen}"
    );
    assert!(screen.contains("◦ org/platform  requested"), "{screen}");
    insta::assert_snapshot!(screen);
}

/// NEX-242: a thread's code line that hides characters has the diff's
/// mark, in unicode and ascii; its other lines look as before.
#[test]
fn a_threads_hidden_characters_are_marked() {
    for (icons, mark) in [(IconSet::Unicode, "◌"), (IconSet::Ascii, "%")] {
        let mut view = with_detail(20_000);
        view.detail.as_mut().unwrap().threads[0].comments[0].diff_hunk =
            "@@ -80,2 +80,3 @@ fn refresh() {\n     let token = cache.get();\n+    let _guard = lock.lock();\u{FE01}\u{202E}".into();
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(view)));
        // One column (NEX-294): the rows start at the left edge.
        let screen = h.screen(150, 50);
        assert!(
            screen.contains(&format!("\"   {mark} +    let _guard = lock.lock(); ")),
            "{screen}"
        );
        assert!(
            screen.contains("\"          let token = cache.get();"),
            "{screen}"
        );
    }
}

/// NEX-243: a review comment that suggests code with a variation-selector
/// run (3) and a bidi override (1): GitHub's "Commit suggestion" would
/// commit both.
const SUGGESTION: &str = "Hold it here:\n\n```suggestion\n    let _guard = lock.lock();\u{FE01}\u{FE02}\u{FE03}\n    let ok = \"\u{202E}eurt\";\n    if token.expired() {\n```\nIt keeps the lock.";

/// NEX-243: the PR of `with_detail` whose open thread starts with
/// `SUGGESTION`, and whose description has a plain code block with a
/// zero-width space and an emoji sequence (no hidden character).
fn with_suggestion() -> PrView {
    let mut view = with_detail(20_000);
    view.body = "Adds a mutex.\n\n```rust\nlet a\u{200B} = 1;\nlet who = \"\u{1F469}\u{200D}\u{1F4BB}\";\n```".into();
    view.doc = std::sync::Arc::new(ngt_core::markdown::Doc::parse(&view.body));
    view.detail.as_mut().unwrap().threads[0].comments[0].body = SUGGESTION.into();
    coded(view)
}

/// `view` with its comments' hidden code found, as the cache read does.
fn coded(mut view: PrView) -> PrView {
    view.code = std::sync::Arc::new(ngt_core::cache::bodies_code(view.detail.as_ref()));
    view
}

fn suggestion_open(theme: Theme) -> Harness {
    let mut h = Harness::themed(theme).with(normal());
    h.press(KeyCode::Enter);
    h.app.update(&Update::Pr(Box::new(with_suggestion())));
    h
}

/// NEX-243: a code block that holds hidden characters says how many, a
/// suggestion louder, and each line that held some has the diff's mark;
/// the other lines and the emoji line have none.
fn suggestion_shot(icons: IconSet, w: u16, rows: u16) -> String {
    let screen = suggestion_open(Theme::new(icons, false)).screen(w, rows);
    // From 160 columns, the text is in the right column (NEX-294).
    let shot = columns_apart(&screen);
    let mark = if icons == IconSet::Ascii { "%" } else { "◌" };
    assert!(
        shot.contains(&format!("\" {mark} 1 hidden character ")),
        "{shot}"
    );
    assert!(shot.contains(&format!("\" {mark} let a  = 1; ")), "{shot}");
    assert!(shot.contains("\"   let who = "), "{shot}");
    if rows >= 50 {
        assert!(
            shot.contains(&format!(
                "\"     {mark} suggestion holds 4 hidden characters"
            )),
            "{shot}"
        );
        assert!(
            shot.contains(&format!("\"     {mark}     let _guard = lock.lock();")),
            "{shot}"
        );
        assert!(
            shot.contains(&format!("\"     {mark}     let ok = \" eurt\";")),
            "{shot}"
        );
        assert!(shot.contains("\"           if token.expired() {"), "{shot}");
        assert_eq!(shot.matches(mark).count(), 5, "{shot}");
    }
    screen
}

#[test]
fn hidden_characters_in_code_blocks_80x24() {
    insta::assert_snapshot!(suggestion_shot(IconSet::Unicode, 80, 24));
}

#[test]
fn hidden_characters_in_code_blocks_200x50() {
    insta::assert_snapshot!(suggestion_shot(IconSet::Unicode, 200, 50));
}

#[test]
fn hidden_characters_in_code_blocks_ascii_200x50() {
    insta::assert_snapshot!(suggestion_shot(IconSet::Ascii, 200, 50));
}

/// NEX-243: the counts and the marks take `notable` (magenta), as in the
/// diff (NEX-242).
#[test]
fn hidden_characters_in_code_blocks_painted() {
    let h = suggestion_open(Theme::new(IconSet::Unicode, true));
    insta::assert_snapshot!(diff_view::painted(&h, 100, 50));
}

/// NEX-243: a conversation comment's code block is marked too, when `b`
/// shows the comment whole.
#[test]
fn a_conversation_comments_hidden_code_is_marked() {
    let mut view = with_suggestion();
    view.detail.as_mut().unwrap().conversation = Some(ngt_core::cache::Conversation {
        comments: vec![ngt_core::cache::ConversationComment {
            db_id: 40,
            author_login: Some("mkoenig".into()),
            author_kind: ngt_proto::AuthorKind::User,
            body: "Try:\n\n```\nrun --fast\u{E0041}\u{E0042}\n```".into(),
            created_at_ms: NOW - HOUR,
            minimized: false,
            minimized_reason: None,
        }],
        total: 1,
    });
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Enter);
    h.app.update(&Update::Pr(Box::new(coded(view))));
    h.press(KeyCode::Char('b'));
    // One column (NEX-294): the rows start at the left edge.
    let shot = h.screen(150, 80);
    assert!(shot.contains("\"   ◌ 2 hidden characters"), "{shot}");
    assert!(shot.contains("\"   ◌ run --fast"), "{shot}");
    assert!(shot.contains("\"     ```"), "{shot}");
}

/// NEX-243 review: a review's text shows its first lines; a code block
/// in them that holds hidden characters is counted and marked too.
#[test]
fn a_reviews_hidden_code_is_marked() {
    let mut view = with_suggestion();
    view.detail.as_mut().unwrap().reviews[0].body =
        Some("Please run:\n\n```\nmake test\u{E0041}\u{E0042}\u{E0043}\nmake lint\n```".into());
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Enter);
    h.app.update(&Update::Pr(Box::new(coded(view))));
    let shot = h.screen(200, 50);
    assert!(shot.contains("\"   ◌ 3 hidden characters "), "{shot}");
    assert!(shot.contains("\"   ◌ make test "), "{shot}");
    assert!(shot.contains("\"     make lint "), "{shot}");
    insta::assert_snapshot!(shot);
}

/// NEX-243 review: a comment that opens with its suggestion's fence is
/// counted before the row that shows the fence, as in the diff.
#[test]
fn a_suggestion_on_a_comments_first_line_is_counted_before_it() {
    let mut view = with_suggestion();
    view.detail.as_mut().unwrap().threads[0].comments[0].body =
        "```suggestion\nlet ok = true;\u{FE01}\u{FE02}\n```".into();
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Enter);
    h.app.update(&Update::Pr(Box::new(coded(view))));
    let shot = h.screen(200, 50);
    let rows: Vec<&str> = shot.lines().collect();
    let place = |text: &str| rows.iter().position(|l| l.contains(text));
    let count = place("◌ suggestion holds 2 hidden characters").expect("counted");
    let fence = place("lena-s · 1h ago: ```suggestion").expect("the head row");
    assert_eq!(count + 1, fence, "{shot}");
    assert!(rows[fence + 1].contains("     ◌ let ok = true;"), "{shot}");
}

#[test]
fn detail_with_checks_and_threads_ascii() {
    let mut h = Harness::new(IconSet::Ascii).with(normal());
    h.press(KeyCode::Enter);
    h.app.update(&Update::Pr(Box::new(with_detail(20_000))));
    insta::assert_snapshot!(h.screen(80, 40));
}

/// NEX-89: only the newest run of a check counts, workflows that wait
/// for approval are said, and the CI line names GitHub's rollup when the
/// waiting workflows make it differ.
#[test]
fn replaced_runs_and_waiting_workflows_are_said() {
    let mut view = with_detail(MIN);
    let d = view.detail.as_mut().unwrap();
    let on_pr = |mut c: CheckRecord| {
        c.event = Some("pull_request".into());
        c
    };
    d.checks = vec![
        on_pr(check(
            "run:1",
            "build",
            "COMPLETED",
            Some("CANCELLED"),
            5 * MIN,
        )),
        on_pr(check(
            "run:2",
            "build",
            "COMPLETED",
            Some("SUCCESS"),
            3 * MIN,
        )),
        on_pr(check(
            "run:3",
            "lint",
            "COMPLETED",
            Some("SKIPPED"),
            3 * MIN,
        )),
    ];
    d.checks_total = 3;
    let s = view.summary.details.as_mut().unwrap();
    s.ci_state = Some(CiState::Success);
    s.waiting = Some(10);
    let screen = opened_with(view).screen(120, 30);
    for want in [
        "CHECKS 1 passing, 1 skipped · 1 replaced run not counted · 10 workflows wait for approval",
        "10 workflows wait for approval by a maintainer",
        "expected (as of 2m ago; GitHub's rollup says passing)",
    ] {
        assert!(screen.contains(want), "{want}\n{screen}");
    }
    assert!(!screen.contains("cancelled"), "{screen}");
    insta::assert_snapshot!(screen);
}

/// A list the host cut says so; a failed fetch says so and keeps the data.
#[test]
fn a_cut_list_and_a_failed_fetch_are_said() {
    let mut view = with_detail(5 * MIN);
    let d = view.detail.as_mut().unwrap();
    d.checks_total = 130;
    d.threads_total = 150;
    let mut h = opened_with(view);
    h.app.update(&Update::DetailFailed {
        id: queue()[0].id.clone(),
        code: "network",
        message: "cannot reach github.com: timed out".into(),
    });
    // One column: the facts column would wrap these lines (NEX-294).
    let screen = h.screen(159, 50);
    assert!(screen.contains("showing 5 of 130 checks"), "{screen}");
    assert!(screen.contains("showing 2 of 150 threads"), "{screen}");
    assert!(
        screen.contains("detail sync failed: cannot reach github.com"),
        "{screen}"
    );
    assert!(
        screen.contains("as of 5m ago"),
        "the old data keeps its age: {screen}"
    );
}

/// Never fetched is not "none": the view says it is loading.
#[test]
fn a_never_fetched_detail_is_loading_not_empty() {
    let screen = opened().waited(80, 24);
    assert!(
        screen.contains("Reading checks and review threads"),
        "{screen}"
    );
    assert!(!screen.contains("CHECKS none"), "{screen}");
}

/// Leaving the PR view tells the session to stop refreshing it.
#[test]
fn leaving_the_pr_view_closes_it() {
    let mut h = opened();
    h.press(KeyCode::Esc);
    let got: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
    assert_eq!(got.last(), Some(&Command::Close), "{got:?}");
}

/// NEX-35: `r` in the PR view asks for a sync (the session also fetches
/// the open PR's detail), so a failed fetch can be retried at once.
#[test]
fn r_in_the_pr_view_asks_for_a_sync() {
    let mut h = opened_with(with_detail(MIN));
    let _ = std::iter::from_fn(|| h.commands.try_recv().ok()).count();
    h.press(KeyCode::Char('r'));
    let got: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
    assert!(got.contains(&Command::Refresh), "{got:?}");
    // The footer offers it (NEX-253).
    let screen = h.screen(200, 24);
    assert!(
        screen.lines().last().unwrap().contains("r sync"),
        "{screen}"
    );
}

/// NEX-35: holding `j` never scrolls past the content into a blank screen.
#[test]
fn scrolling_stops_at_the_end_of_the_content() {
    let mut h = opened_with(with_detail(MIN));
    let _ = h.screen(80, 24); // one draw measures the content
    for _ in 0..500 {
        h.press(KeyCode::Char('j'));
    }
    let screen = h.screen(80, 24);
    assert!(
        screen.contains("Adds a mutex around the refresh."),
        "{screen}"
    );
    // The content is a little taller than the screen (NEX-160 added two
    // rows), so one `k` moves the last row out: the screen must change.
    h.press(KeyCode::Char('k'));
    assert_ne!(
        h.screen(80, 24),
        screen,
        "one `k` brings content back at once"
    );
}

/// NEX-55: the chosen thread shows its comments whole; another thread
/// shows the first line and how many more there are. `n` moves the
/// choice, and with it the whole text.
#[test]
fn the_chosen_thread_shows_whole_comments() {
    let mut view = with_detail(MIN);
    let d = view.detail.as_mut().unwrap();
    d.threads[0].comments[0].body =
        "This lock is held across the await.\n\nMove it into a block.\n".into();
    let mut other = d.threads[0].clone();
    other.node_id = "T_9".into();
    other.path = "src/other.rs".into();
    other.comments = vec![comment(
        9,
        "jdoe",
        "Rename this.\nIt reads as a verb.\nSee the style guide.",
        MIN,
    )];
    other.comments_total = 1;
    d.threads.push(other);
    let mut h = opened_with(view);
    let screen = h.screen(100, 50);
    assert!(screen.contains("Move it into a block."), "{screen}");
    assert!(
        screen.contains("jdoe · 1m ago: Rename this.  ⋯ +2 lines"),
        "{screen}"
    );
    assert!(!screen.contains("It reads as a verb."), "{screen}");

    h.press(KeyCode::Char('n'));
    let screen = h.screen(100, 50);
    assert!(screen.contains("It reads as a verb."), "{screen}");
    assert!(
        screen.contains("This lock is held across the await.  ⋯ +2 lines"),
        "{screen}"
    );
}

/// NEX-88: a thread's rows are kept from frame to frame, yet its ages
/// move on: "just now" reads "1m ago" at the minute, with no other change.
#[test]
fn a_kept_thread_still_ages() {
    let mut view = with_detail(MIN);
    let d = view.detail.as_mut().unwrap();
    d.threads[0].comments = vec![comment(9, "jdoe", "Rename this.", 30_000)];
    d.threads[0].comments_total = 1;
    let mut h = opened_with(view);
    assert!(h.screen(100, 50).contains("jdoe · just now: Rename this."));
    h.app.set_now(NOW + 29_999);
    assert!(h.screen(100, 50).contains("jdoe · just now: Rename this."));
    h.app.set_now(NOW + 30_000);
    let screen = h.screen(100, 50);
    assert!(screen.contains("jdoe · 1m ago: Rename this."), "{screen}");
}

/// NEX-55: a body of long words wraps into more rows than a cell count
/// says. The last line must still be reachable.
#[test]
fn the_end_of_a_body_of_long_words_is_reachable() {
    let mut view = with_detail(MIN);
    let word = "w".repeat(50);
    let mut body: Vec<String> = (0..30).map(|_| format!("{word} {word} {word}")).collect();
    body.push("How to test: run the suite.".into());
    view.body = body.join("\n");
    view.doc = std::sync::Arc::new(ngt_core::markdown::Doc::parse(&view.body));
    let mut h = opened_with(view);
    let _ = h.screen(80, 24);
    // NEX-161: the description folds after 12 rows; `b` shows all. It
    // sits above the threads, so its end shows on the way down.
    h.press(KeyCode::Char('b'));
    let mut seen = false;
    for _ in 0..500 {
        h.press(KeyCode::Char('j'));
        seen |= h.screen(80, 24).contains("How to test: run the suite.");
    }
    assert!(seen, "{}", h.screen(80, 24));
}

/// NEX-55, NEX-253: below 120x35 the header is one line and the keys go
/// to the footer, whole: no `+N`, and back (`q quit` at the list) and
/// help always show. The PR
/// view keeps the last two steps of the crumb (NEX-282), and the list
/// shows the account on its status line. From 120x35 the large header has the
/// account in its context block.
#[test]
fn a_narrow_header_keeps_keys_and_counts_the_rest() {
    let mut h = opened_with(with_detail(MIN));
    let screen = h.screen(80, 24);
    let header = screen.lines().next().unwrap_or_default();
    assert!(header.contains("STALE · 1m ago"), "{header}");
    assert!(header.contains("· Needs my review › #4812 "), "{header}");
    assert!(!header.contains("torben@github.com"), "{header}");
    let footer = screen.lines().last().unwrap_or_default();
    for want in ["j/k scroll", "esc back", "? all keys"] {
        assert!(footer.contains(want), "{want}: {footer}");
    }
    assert!(!footer.contains("q quit"), "q goes back here: {footer}");
    assert!(
        footer.trim_end_matches(['"', ' ']).ends_with("? all keys"),
        "{footer}"
    );
    assert!(!footer.contains('+') && !footer.contains('<'), "{footer}");
    h.press(KeyCode::Esc);

    let list = h.screen(80, 24);
    let lines: Vec<&str> = list.lines().collect();
    assert!(
        lines[lines.len() - 2].contains("torben@github.com"),
        "{list}"
    );
    assert!(lines[lines.len() - 1].contains("enter open"), "{list}");

    let wide = h.screen(200, 50);
    assert!(
        !wide
            .lines()
            .next()
            .unwrap_or_default()
            .contains("torben@github.com")
    );
    assert!(wide.contains("account  torben@github.com"), "{wide}");
    assert!(
        !wide
            .lines()
            .last()
            .unwrap_or_default()
            .contains("torben@github.com")
    );
}

/// NEX-55: the help's legend says what "none" and "unknown" mean, from
/// the active icon set, and filters like the keys.
#[test]
fn the_help_explains_the_symbols() {
    for (icons, unknown, none) in [(IconSet::Unicode, "?", "-"), (IconSet::Ascii, "?", "-")] {
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Char('?'));
        type_text(&mut h, "unknown");
        let screen = h.screen(80, 24);
        assert!(screen.contains("SYMBOLS"), "{screen}");
        assert!(
            screen.contains(&format!(
                "{unknown}          unknown: not known, or CI history expired"
            )),
            "{screen}"
        );
        h.press(KeyCode::Esc);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('?'));
        type_text(&mut h, "hides");
        let hidden = if icons == IconSet::Ascii { "%" } else { "◌" };
        let screen = h.screen(80, 24);
        assert!(
            screen.contains(&format!("{hidden}          code hides characters")),
            "{screen}"
        );
        h.press(KeyCode::Esc);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('?'));
        type_text(&mut h, "none");
        assert!(
            h.screen(80, 24)
                .contains(&format!("{none}          none: the host"))
        );
    }
}

/// NEX-285: the legend names the marks the diff's files pane draws (`V`
/// in both icon sets), and the glyph the Life line draws for the last
/// commit.
#[test]
fn the_help_names_the_marks_the_files_pane_draws() {
    for (icons, viewed, last) in [(IconSet::Unicode, "✓", "↻"), (IconSet::Ascii, "v", "c")] {
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Char('?'));
        type_text(&mut h, "viewed");
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("V          viewed on GitHub (diff files pane)"),
            "{screen}"
        );
        assert!(
            screen.contains("V          in warning colour: changed since viewed"),
            "{screen}"
        );
        assert!(
            !screen.contains(&format!("{viewed}          viewed")),
            "{screen}"
        );
        assert!(
            !screen.contains(&format!("{last}          changed")),
            "{screen}"
        );
        h.press(KeyCode::Esc);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('?'));
        type_text(&mut h, "last commit");
        let screen = h.screen(80, 24);
        assert!(
            screen.contains(&format!(
                "{last}          last commit (PR view's Life line)"
            )),
            "{screen}"
        );
    }
}

fn commands_of(h: &mut Harness) -> Vec<Command> {
    std::iter::from_fn(|| h.commands.try_recv().ok())
        .filter(|c| *c != Command::Active)
        .collect()
}

/// The pages `o` asked the session to open (NEX-70).
fn browsed(h: &mut Harness) -> Vec<ngt_core::web::Page> {
    commands_of(h)
        .into_iter()
        .filter_map(|c| match c {
            Command::Browse(page) => Some(page),
            _ => None,
        })
        .collect()
}

/// NEX-70: `o` opens the PR in the list, the PR view and the diff (its
/// Files tab); what happened shows where each view shows its notes.
#[test]
fn o_opens_the_pr_and_says_so() {
    use ngt_core::web::Page;
    let pr = |files| Page::Pr {
        repo: "org/api-gateway".into(),
        number: 4812,
        files,
    };
    let url = "https://github.com/org/api-gateway/pull/4812";
    let mut list = Harness::new(IconSet::Unicode).with(normal());
    let _ = commands_of(&mut list);
    list.press(KeyCode::Char('o'));
    assert_eq!(browsed(&mut list), [pr(false)]);
    list.app.update(&Update::Browsing { url: url.into() });
    assert!(list.screen(100, 24).contains(&format!("opening {url}")));
    let mut view = opened_with(with_detail(MIN));
    let _ = commands_of(&mut view);
    view.press(KeyCode::Char('o'));
    assert_eq!(browsed(&mut view), [pr(false)]);
    view.app.update(&Update::BrowseFailed {
        message: "cannot open the browser: no browser opener found (xdg-open)".into(),
    });
    assert!(
        view.screen(100, 24)
            .contains("cannot open the browser: no browser opener found"),
        "{}",
        view.screen(100, 24)
    );
    let mut diff = diff_view::diff_open(IconSet::Unicode);
    let _ = commands_of(&mut diff);
    diff.press(KeyCode::Char('o'));
    assert_eq!(browsed(&mut diff), [pr(true)]);
    diff.app.update(&Update::Browsing {
        url: format!("{url}/files"),
    });
    assert!(
        diff.screen(200, 10)
            .contains(&format!("opening {url}/files"))
    );
    // The note goes with the next key.
    diff.press(KeyCode::Char('j'));
    assert!(!diff.screen(200, 10).contains("opening"));
}

fn mine_view(prs: Vec<PrSummary>) -> SectionView {
    SectionView {
        key: ngt_core::session::Section::defaults()[1].key.clone(),
        sync: Some(synced(MIN, None)),
        prs,
    }
}

/// NEX-27: a number switches the section. The old section's rows never show
/// under the new title, also when a late view of the old section arrives.
#[test]
fn switching_sections_never_mixes_their_rows() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('2'));
    assert_eq!(commands_of(&mut h), vec![Command::Show(1)]);
    let screen = h.screen(120, 12);
    assert!(screen.contains("[2 My PRs"), "{screen}");
    assert!(
        !screen.contains("#4812"),
        "old rows under the new title: {screen}"
    );

    // A late view of section 1 is ignored; section 2's own view shows.
    h.app.update(&Update::Section(normal()));
    assert!(!h.screen(120, 12).contains("#4812"));
    h.app
        .update(&Update::Section(mine_view(queue()[3..4].to_vec())));
    let screen = h.screen(120, 12);
    assert!(screen.contains("[2 My PRs (1)]"), "{screen}");
}

/// NEX-257 audit: Tab to another section and back comes back to the PR
/// chosen there, not to the first row.
#[test]
fn a_section_keeps_its_chosen_pr() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    for _ in 0..3 {
        h.press(KeyCode::Char('j'));
    }
    h.press(KeyCode::Tab);
    h.app
        .update(&Update::Section(mine_view(queue()[3..4].to_vec())));
    h.press(KeyCode::BackTab);
    h.app.update(&Update::Section(normal()));
    let _ = commands_of(&mut h);
    h.press(KeyCode::Enter);
    assert_eq!(h.opened_id(), Some(queue()[3].id.clone()));
}

#[test]
fn tab_and_shift_tab_cycle_sections() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Tab);
    h.press(KeyCode::Tab);
    h.press(KeyCode::BackTab);
    h.press(KeyCode::BackTab);
    h.press(KeyCode::BackTab); // wraps to the last
    assert_eq!(
        commands_of(&mut h),
        vec![
            Command::Show(1),
            Command::Show(2),
            Command::Show(1),
            Command::Show(0),
            Command::Show(3)
        ]
    );
    // The current section's number does nothing.
    h.press(KeyCode::Char('4'));
    h.press(KeyCode::Char('9'));
    assert_eq!(commands_of(&mut h), vec![]);
}

/// One configured section: no tabs, and numbers do nothing.
#[test]
fn a_single_section_has_no_tabs() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let mut app = App::new(
        Theme::new(IconSet::Unicode, false),
        vec![ngt_core::session::Section::review_queue()],
        tx,
    );
    app.set_now(NOW);
    app.update(&Update::Section(normal()));
    app.handle_key(KeyEvent::from(KeyCode::Char('2')));
    app.handle_key(KeyEvent::from(KeyCode::Tab));
    let sent: Vec<Command> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|c| *c != Command::Active)
        .collect();
    assert_eq!(sent, vec![]);
    let mut terminal = Terminal::new(TestBackend::new(80, 4)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let screen = terminal.backend().to_string();
    assert!(screen.contains(" Needs my review (7) ──"), "{screen}");
    assert!(!screen.contains('['), "{screen}");
}

/// NEX-40: a row whose live state is not open says so, even in an `is:open`
/// section (the search index can lag during GitHub incidents).
#[test]
fn a_row_that_is_no_longer_open_says_so() {
    let mut prs = queue();
    prs[0].state = PrState::Merged;
    prs[1].state = PrState::Closed;
    let screen = Harness::new(IconSet::Unicode)
        .with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(MIN, None)),
            prs,
        })
        .screen(120, 12);
    assert!(screen.contains("[merged] Fix token refresh"), "{screen}");
    assert!(screen.contains("[closed]"), "{screen}");
}

fn type_text(h: &mut Harness, text: &str) {
    for c in text.chars() {
        h.press(KeyCode::Char(c));
    }
}

/// The `?` help lists `hint` with `label` (NEX-280). The header and the
/// palette offer the same keys: all three ask `keys::available`.
fn offers(h: &mut Harness, hint: &str, label: &str) -> bool {
    h.press(KeyCode::Char('?'));
    type_text(h, label);
    let screen = h.screen(200, 50);
    // Esc clears the typed text, then closes the help.
    h.press(KeyCode::Esc);
    h.press(KeyCode::Esc);
    let want = format!(" {hint} {label} ");
    screen.lines().any(|l| {
        let words: Vec<&str> = l.split_whitespace().collect();
        format!(" {} ", words.join(" ")).contains(&want)
    })
}

/// The colour letter (`diff_view::painted`) of the first cell of `text`
/// on a 200x50 screen.
fn colour_of(h: &Harness, text: &str) -> char {
    let painted = diff_view::painted(h, 200, 50);
    let lines: Vec<&str> = painted.lines().collect();
    for pair in lines.windows(2) {
        if let [row, marks] = pair
            && let Some(at) = row.find(text)
        {
            let x = row[..at].chars().count();
            return marks.chars().nth(x).unwrap_or(' ');
        }
    }
    panic!("`{text}` is not on the screen\n{painted}");
}

/// The PR numbers on screen, top to bottom.
fn numbers_on(screen: &str) -> Vec<u64> {
    screen
        .lines()
        .filter_map(|l| {
            let at = l.find('#')?;
            l[at + 1..]
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        })
        .collect()
}

/// The column, in cells, where `word` starts on the first line of
/// `screen` that holds `row` (NEX-288): columns line up when their values
/// start in one column.
fn col(screen: &str, row: &str, word: &str) -> usize {
    let line = screen
        .lines()
        .find(|l| l.contains(row))
        .unwrap_or_else(|| panic!("no row {row:?} in\n{screen}"));
    let at = line[line.find(row).unwrap_or(0)..]
        .find(word)
        .map(|i| i + line.find(row).unwrap_or(0))
        .or_else(|| line.find(word))
        .unwrap_or_else(|| panic!("no {word:?} in {line}"));
    // Without the quote the snapshot puts before each row.
    line[..at].chars().count() - 1
}

/// Cells from `start` to the ellipsis, the ellipsis too, on the first row
/// that holds `start`: how much of a cut value shows (NEX-283).
fn cut_cells(screen: &str, start: &str) -> usize {
    let line = screen
        .lines()
        .find(|l| l.contains(start))
        .unwrap_or_else(|| panic!("no row {start:?} in\n{screen}"));
    let from = &line[line.find(start).unwrap_or(0)..];
    let ell = ngt_tui::theme::Icons::for_set(IconSet::Unicode).ellipsis;
    let end = from
        .find(ell)
        .unwrap_or_else(|| panic!("{start:?} is not cut in {line}"));
    from[..end].chars().count() + 1
}

/// The long title that the views' tests of a wide terminal cut.
fn long_title() -> String {
    "A very long title ".repeat(12)
}

/// NEX-41: `/` filters as you type; the list order stays; the header says
/// how many of how many; typed letters never trigger keys (`q` types).
#[test]
fn the_filter_narrows_as_you_type() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let all = numbers_on(&h.screen(200, 20));
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "api");
    let screen = h.screen(200, 20);
    let shown = numbers_on(&screen);
    assert_eq!(shown, vec![4812, 4807], "{screen}");
    // Same order as the full list.
    let order: Vec<u64> = all.iter().copied().filter(|n| shown.contains(n)).collect();
    assert_eq!(shown, order);
    assert!(screen.contains("/api (2 of 7)"), "{screen}");
    // `q` is text here, not quit.
    type_text(&mut h, " q");
    assert!(!h.app.should_quit());
    assert!(h.screen(200, 20).contains("No PRs match /api q"));
}

/// NEX-41: the selection follows the PR, not the row: kept while it still
/// matches, the first match when it does not, and kept when cleared.
#[test]
fn the_filter_keeps_the_selected_pr() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let all = numbers_on(&h.screen(200, 20));
    let target = all.iter().position(|n| *n == 4807).unwrap();
    for _ in 0..target {
        h.press(KeyCode::Down);
    }
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "gateway");
    h.press(KeyCode::Enter);
    h.press(KeyCode::Enter); // opens the selected PR
    let opened = |h: &mut Harness| h.opened_id().map(|id| id.number);
    assert_eq!(opened(&mut h), Some(4807), "kept while it matches");
    h.press(KeyCode::Esc); // back to the list, the filter still set

    // Narrow so that 4807 no longer matches: the first match is selected.
    h.press(KeyCode::Char('/'));
    type_text(&mut h, " token");
    h.press(KeyCode::Enter);
    h.press(KeyCode::Enter);
    assert_eq!(opened(&mut h), Some(4812));
    h.press(KeyCode::Esc);

    // Clearing keeps 4812 selected in the full list.
    h.press(KeyCode::Esc);
    h.press(KeyCode::Enter);
    assert_eq!(opened(&mut h), Some(4812), "kept when cleared");
}

/// NEX-41: an unknown prefix shows its error inline; the last good result
/// stays; fields and exclusion work in the view.
#[test]
fn filter_errors_are_inline_and_fields_work() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "author:mkoenig");
    assert_eq!(numbers_on(&h.screen(200, 20)), vec![4812]);
    // One step (a paste): the text goes straight from good to an error.
    h.app.handle_paste(" state:x");
    let screen = h.screen(200, 20);
    assert!(screen.contains("unknown filter `state:`"), "{screen}");
    assert_eq!(
        numbers_on(&screen),
        vec![4812],
        "the last good result stays"
    );
    for _ in 0.." state:x".len() {
        h.press(KeyCode::Backspace);
    }
    h.press(KeyCode::Char('u'));
    h.press(KeyCode::Char('u')); // Ctrl-less "uu" is text: no match
    assert!(numbers_on(&h.screen(200, 20)).is_empty());
}

/// NEX-159: `ci:`, `review:`, `org:` and `|` work in the view. Unknown
/// CI (never read, 2210) is in neither `ci:fail` nor `-ci:fail`.
#[test]
fn the_new_filter_tokens_work_in_the_list() {
    let shown = |line: &str| {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('/'));
        h.app.handle_paste(line);
        numbers_on(&h.screen(200, 20))
    };
    assert_eq!(shown("ci:fail"), [4812, 1204]);
    assert_eq!(shown("-ci:fail"), [9921, 4807, 311, 57]);
    assert_eq!(shown("ci:unknown"), [2210]);
    assert_eq!(shown("review:approved"), [4807]);
    assert_eq!(shown("-review:required"), [4807], "57: no decision");
    assert_eq!(shown("org:org repo:billing|mobile"), [1204, 2210]);
    assert_eq!(shown("is:conflict"), Vec::<u64>::new(), "not read: unknown");
    assert_eq!(
        shown("-is:conflict"),
        Vec::<u64>::new(),
        "not read: unknown"
    );
}

/// Ctrl-D: the draft switch (NEX-159).
fn ctrl_d(h: &mut Harness) {
    h.app.handle_key(KeyEvent::new(
        KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    ));
}

/// NEX-159: Ctrl-D hides drafts and counts them in the header; it works
/// with `/`, keeps the selected PR, and asks the session to save the
/// choice. `D` does not switch (founder, 2026-10-05: Ctrl switches).
#[test]
fn ctrl_d_hides_drafts_and_counts_them() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let all = numbers_on(&h.screen(200, 20));
    assert!(all.contains(&9921), "the draft shows by default");
    h.press(KeyCode::Char('D'));
    let screen = h.screen(200, 20);
    assert!(numbers_on(&screen).contains(&9921), "D: {screen}");
    assert!(!screen.contains("drafts hidden"), "{screen}");
    assert!(
        !commands_of(&mut h)
            .iter()
            .any(|c| matches!(c, Command::HideDrafts(_))),
        "D sends nothing"
    );
    h.press(KeyCode::Down);
    h.press(KeyCode::Down); // 4807, below the draft
    ctrl_d(&mut h);
    let screen = h.screen(200, 20);
    assert_eq!(
        numbers_on(&screen),
        [4812, 4807, 311, 1204, 57, 2210],
        "{screen}"
    );
    assert!(screen.contains("drafts hidden (1)"), "{screen}");
    assert!(
        commands_of(&mut h).contains(&Command::HideDrafts(true)),
        "saved"
    );
    h.press(KeyCode::Enter);
    assert_eq!(h.opened_id().map(|id| id.number), Some(4807), "kept");
    h.press(KeyCode::Esc);

    // With a filter: "n of m" counts what shows; the drafts count stays.
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "router|gateway");
    let screen = h.screen(200, 20);
    assert_eq!(numbers_on(&screen), [4812, 4807], "{screen}");
    assert!(screen.contains("(2 of 7)"), "{screen}");
    assert!(screen.contains("drafts hidden (1)"), "{screen}");
    // While the filter has the keys, Ctrl-D deletes the next character.
    h.press(KeyCode::Home);
    ctrl_d(&mut h);
    assert!(h.screen(200, 20).contains("/outer|gateway"), "deleted");
    assert!(
        !commands_of(&mut h)
            .iter()
            .any(|c| matches!(c, Command::HideDrafts(_))),
        "no switch while typing"
    );
    h.press(KeyCode::Char('r'));
    for _ in "|gateway".chars() {
        h.press(KeyCode::End);
        h.press(KeyCode::Backspace);
    }
    let screen = h.screen(200, 20);
    assert!(screen.contains("No PRs match /router"), "{screen}");
    assert!(
        screen.contains("1 draft hidden: ctrl-d shows drafts."),
        "{screen}"
    );
    h.press(KeyCode::Enter);
    ctrl_d(&mut h);
    let screen = h.screen(200, 20);
    assert_eq!(numbers_on(&screen), [9921], "{screen}");
    assert!(!screen.contains("drafts hidden"), "{screen}");
    assert!(commands_of(&mut h).contains(&Command::HideDrafts(false)));
}

/// NEX-159: the saved choice comes from the session; another account
/// starts with drafts shown until its own choice arrives.
#[test]
fn the_saved_draft_choice_applies_per_account() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app.update(&Update::Prefs(ngt_core::prefs::Prefs {
        hide_drafts: true,
        ..Default::default()
    }));
    let screen = h.screen(200, 20);
    assert!(!numbers_on(&screen).contains(&9921), "{screen}");
    assert!(screen.contains("drafts hidden (1)"), "{screen}");
    h.app.update(&Update::Account {
        label: "other@github.com".into(),
        previous: None,
    });
    let h = h.with(normal());
    let screen = h.screen(200, 20);
    assert!(numbers_on(&screen).contains(&9921), "{screen}");
    assert!(!screen.contains("drafts hidden"), "{screen}");
}

/// NEX-159: the header with drafts hidden; a list of only drafts says why
/// it is empty.
#[test]
fn drafts_hidden_snapshots() {
    for (name, icons, w, h) in [
        ("list_drafts_hidden_80x24", IconSet::Unicode, 80, 24),
        ("list_drafts_hidden_200x50", IconSet::Unicode, 200, 50),
        ("list_drafts_hidden_ascii_80x24", IconSet::Ascii, 80, 24),
    ] {
        let mut harness = Harness::new(icons).with(normal());
        ctrl_d(&mut harness);
        insta::assert_snapshot!(name, harness.screen(w, h));
    }
    // NEX-231: the switch's message goes at the next key; the header's
    // keys in this state stay covered.
    let mut harness = Harness::new(IconSet::Unicode).with(normal());
    ctrl_d(&mut harness);
    harness.press(KeyCode::F(12));
    insta::assert_snapshot!(
        "list_drafts_hidden_after_the_message_200x50",
        harness.screen(200, 50)
    );
    let mut only = queue();
    for p in &mut only {
        p.is_draft = true;
    }
    let mut h = Harness::new(IconSet::Unicode).with(SectionView {
        prs: only,
        ..normal()
    });
    ctrl_d(&mut h);
    insta::assert_snapshot!("list_only_drafts_hidden_80x24", h.screen(80, 24));
}

/// NEX-159: `s` opens the orders; a choice sorts the section in memory,
/// says so in the header and asks the session to save it for the
/// section. CI not known (2210, never read) sorts last both ways.
#[test]
fn s_sorts_the_section_and_saves_it_per_section() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let screen = h.screen(200, 20);
    assert!(screen.contains("sort: updated ▾"), "{screen}");
    // 311 is chosen before the sort.
    for _ in 0..3 {
        h.press(KeyCode::Down);
    }
    h.press(KeyCode::Char('s'));
    let screen = h.screen(200, 20);
    assert!(screen.contains("sort"), "{screen}");
    assert!(
        screen.contains("j/k move · g/G ends · enter sort"),
        "{screen}"
    );
    assert!(screen.contains("failing first"), "{screen}");
    for _ in 0..3 {
        h.press(KeyCode::Char('j'));
    }
    h.press(KeyCode::Enter);
    let screen = h.screen(200, 20);
    assert_eq!(
        numbers_on(&screen),
        [4812, 1204, 9921, 4807, 311, 57, 2210],
        "{screen}"
    );
    assert!(screen.contains("sort: ci ▾"), "{screen}");
    let key = ngt_core::session::Section::review_queue().key;
    let ci = Order {
        by: By::Ci,
        reverse: false,
    };
    assert!(commands_of(&mut h).contains(&Command::Sort {
        section: key.clone(),
        order: ci,
    }));
    // The first row of the new order is chosen, so the top is in view.
    h.press(KeyCode::Enter);
    assert_eq!(h.opened_id().map(|id| id.number), Some(4812));
    h.press(KeyCode::Esc);
    // The last row turns the order round; unknown stays last.
    h.press(KeyCode::Char('s'));
    for _ in 0..9 {
        h.press(KeyCode::Down);
    }
    h.press(KeyCode::Enter);
    let screen = h.screen(200, 20);
    assert_eq!(
        numbers_on(&screen),
        [57, 4807, 311, 9921, 4812, 1204, 2210],
        "{screen}"
    );
    assert!(screen.contains("sort: ci ▴"), "{screen}");
    // Esc and q close it and change nothing.
    for close in [KeyCode::Esc, KeyCode::Char('q')] {
        h.press(KeyCode::Char('s'));
        h.press(KeyCode::Char('j'));
        h.press(close);
        assert!(!h.app.should_quit());
        let screen = h.screen(200, 20);
        assert!(!screen.contains("sort · j/k"), "{screen}");
        assert_eq!(numbers_on(&screen)[0], 57, "{screen}");
    }
    // Another section has its own order.
    h.press(KeyCode::Tab);
    assert!(h.screen(200, 20).contains("sort: updated ▾"));
    h.press(KeyCode::BackTab);
    assert!(h.screen(200, 20).contains("sort: ci ▴"));
}

/// NEX-159: the saved order comes back with the account's choices.
#[test]
fn a_saved_order_applies_to_its_section() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let mut prefs = ngt_core::prefs::Prefs::default();
    prefs.set_sort(
        &ngt_core::session::Section::review_queue().key,
        Order {
            by: By::Created,
            reverse: true,
        },
    );
    h.app.update(&Update::Prefs(prefs));
    let mut view = normal();
    for (i, p) in view.prs.iter_mut().enumerate() {
        p.created_at_ms = NOW - i as i64 * DAY;
    }
    let h = h.with(view);
    let screen = h.screen(200, 20);
    assert!(screen.contains("sort: created ▾"), "{screen}");
    assert_eq!(
        numbers_on(&screen),
        [4812, 9921, 4807, 311, 1204, 57, 2210],
        "newest first"
    );
}

/// The facet popup open, with `text` typed.
fn facets(text: &str) -> Harness {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('f'));
    type_text(&mut h, text);
    h
}

/// NEX-159: `f` lists the repos, orgs, authors and labels of the rows
/// shown, each with how many rows its word keeps. A choice writes the
/// word into the `/` text, which shows it as a chip; choosing it again
/// takes it out.
#[test]
fn f_counts_facets_and_writes_a_word_into_the_filter() {
    let mut h = facets("");
    let screen = h.screen(200, 40);
    assert!(screen.contains("filter by value"), "{screen}");
    assert!(screen.contains("type to find"), "{screen}");
    assert!(screen.contains("org/api-gateway  2"), "{screen}");
    assert!(screen.contains("dependencies  1"), "{screen}");
    assert!(screen.contains("org  7"), "{screen}");
    type_text(&mut h, "gateway");
    h.press(KeyCode::Enter);
    let screen = h.screen(200, 20);
    assert_eq!(numbers_on(&screen), [4812, 4807], "{screen}");
    assert!(
        screen.contains("/[repo:org/api-gateway] (2 of 7)"),
        "{screen}"
    );
    // The `/` text is the truth: it holds the word, and more can follow.
    h.press(KeyCode::Char('/'));
    type_text(&mut h, " rate");
    let screen = h.screen(200, 20);
    assert_eq!(numbers_on(&screen), [4807], "{screen}");
    h.press(KeyCode::Enter);
    // Counted over the rows shown: only 4807 now.
    h.press(KeyCode::Char('f'));
    let screen = h.screen(200, 40);
    assert!(screen.contains("jdoe  1"), "{screen}");
    assert!(!screen.contains("mkoenig"), "{screen}");
    type_text(&mut h, "gateway");
    h.press(KeyCode::Enter);
    let screen = h.screen(200, 20);
    assert!(screen.contains("/rate (2 of 7)"), "{screen}");
    // A label with a space is quoted; Esc closes and changes nothing.
    let mut h = facets("depend");
    h.press(KeyCode::Enter);
    assert_eq!(numbers_on(&h.screen(200, 20)), [311]);
    let mut h = facets("akira");
    h.press(KeyCode::Esc);
    assert_eq!(numbers_on(&h.screen(200, 20)).len(), 7);
    assert!(!h.app.should_quit());
}

/// NEX-181: a sync while the popup is open counts again: the counts are
/// those of the rows shown now, and the typed text stays.
#[test]
fn facet_counts_follow_a_sync_while_the_popup_is_open() {
    let mut h = facets("org");
    assert!(h.screen(200, 40).contains("org  7"));
    let mut view = normal();
    view.prs.truncate(3);
    h.app.update(&Update::Section(view));
    let screen = h.screen(200, 40);
    assert!(screen.contains("org  3"), "{screen}");
    assert!(screen.contains(" f org"), "the typed text stays: {screen}");

    // The chosen row stays inside the shorter list: one row shows as
    // chosen, not none.
    let mut h = facets("");
    for _ in 0..40 {
        h.press(KeyCode::Down);
    }
    let mut view = normal();
    view.prs.truncate(1);
    h.app.update(&Update::Section(view));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 40)).unwrap();
    term.draw(|f| h.app.render(f)).unwrap();
    let buf = term.backend().buffer();
    let title = (0..40u16)
        .find(|&y| {
            (0..200u16)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .contains("filter by value")
        })
        .expect("the popup is open");
    let chosen = (title + 1..40).any(|y| {
        (0..200u16).any(|x| {
            buf[(x, y)]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED)
        })
    });
    assert!(chosen, "no row of the popup shows as chosen");
}

/// NEX-159: the popups and the chips, at both sizes and in ascii.
#[test]
fn facet_and_sort_snapshots() {
    for (name, icons, w, ht) in [
        ("80x24", IconSet::Unicode, 80, 24),
        ("200x50", IconSet::Unicode, 200, 50),
        ("ascii_80x24", IconSet::Ascii, 80, 24),
    ] {
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Char('f'));
        insta::assert_snapshot!(format!("facets_{name}"), h.screen(w, ht));
        type_text(&mut h, "org/api");
        h.press(KeyCode::Enter);
        h.press(KeyCode::Char('/'));
        h.app.handle_paste(" -is:draft fix");
        h.press(KeyCode::Enter);
        h.press(KeyCode::Char('s'));
        h.press(KeyCode::Char('j'));
        insta::assert_snapshot!(format!("sort_{name}"), h.screen(w, ht));
        h.press(KeyCode::Enter);
        insta::assert_snapshot!(format!("chips_sorted_{name}"), h.screen(w, ht));
    }
}

/// NEX-41: a paste lands in the filter as one line; Esc clears the filter.
#[test]
fn paste_into_the_filter_and_clear() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('/'));
    h.app.handle_paste("billing\n");
    let screen = h.screen(200, 20);
    assert_eq!(numbers_on(&screen), vec![1204], "{screen}");
    h.press(KeyCode::Esc);
    assert_eq!(numbers_on(&h.screen(200, 20)).len(), 7);
    assert!(!h.app.should_quit());
}

/// NEX-41: matches are marked with an underline, which shows without colour.
#[test]
fn matches_are_underlined() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "token");
    let mut terminal = Terminal::new(TestBackend::new(200, 20)).unwrap();
    terminal.draw(|f| h.app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let underlined: String = (0..buf.area.height)
        .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            buf[(x, y)]
                .modifier
                .contains(ratatui::style::Modifier::UNDERLINED)
        })
        .map(|(x, y)| buf[(x, y)].symbol().to_owned())
        .collect();
    assert_eq!(underlined, "token");
}

/// NEX-44: `?` lists this view's keys, then the global ones.
#[test]
fn help_80x24() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('?'));
    assert!(h.app.help_open());
    insta::assert_snapshot!(h.screen(80, 24));
}

/// NEX-259: views that had no painted snapshot, in colour: their heads,
/// the cursor and each state in its tone.
mod painted_views {
    use super::*;

    fn shot(h: &Harness, w: u16, rows: u16) -> String {
        super::diff_view::painted(h, w, rows)
    }

    #[test]
    fn help_painted() {
        let h = in_colour(|| {
            let mut h = Harness::new(IconSet::Unicode).with(normal());
            h.press(KeyCode::Char('?'));
            h
        });
        insta::assert_snapshot!(shot(&h, 120, 30));
    }

    #[test]
    fn palette_painted() {
        let h = in_colour(|| bar_popup(IconSet::Unicode));
        insta::assert_snapshot!(shot(&h, 100, 24));
    }

    #[test]
    fn xray_tree_painted() {
        let h = in_colour(|| super::xray_view::tree(IconSet::Unicode));
        insta::assert_snapshot!(shot(&h, 120, 30));
    }

    #[test]
    fn doctor_painted() {
        let h = in_colour(|| super::doctor_view::harness(IconSet::Unicode));
        insta::assert_snapshot!(shot(&h, 120, 30));
    }
}

#[test]
fn help_200x50() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('?'));
    insta::assert_snapshot!(h.screen(200, 50));
}

#[test]
fn help_ascii_80x24() {
    let mut h = Harness::new(IconSet::Ascii).with(normal());
    h.press(KeyCode::Char('?'));
    insta::assert_snapshot!(h.screen(80, 24));
}

/// NEX-257: the `?` help flows into columns as wide as the terminal
/// allows (three at 200, two at 120, one at 80), grouped by purpose;
/// a section never splits across columns.
#[test]
fn the_help_flows_into_columns() {
    let heads_per_row = |w: u16, rows: u16| {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('?'));
        let screen = h.screen(w, rows);
        screen
            .lines()
            .map(|l| {
                ["PR LIST · ", "EVERYWHERE", "SYMBOLS"]
                    .iter()
                    .map(|head| l.matches(head).count())
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0)
    };
    assert_eq!(heads_per_row(200, 50), 3);
    assert_eq!(heads_per_row(120, 50), 2);
    assert_eq!(heads_per_row(80, 24), 1);
    // A short result takes one column's width, not three.
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('?'));
    type_text(&mut h, "sync");
    let screen = h.screen(200, 50);
    let top = screen.lines().find(|l| l.contains('┌')).unwrap_or_default();
    let width = top
        .chars()
        .skip_while(|c| *c != '┌')
        .take_while(|c| *c != '┐')
        .count();
    assert!(width <= 62, "{width}: {top}");
}

/// NEX-135: a paste while the help is open filters the help; it never
/// reaches the view below.
#[test]
fn a_paste_goes_to_the_open_help() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('?'));
    h.app.handle_paste("zzzz");
    assert!(h.screen(80, 24).contains("Nothing matches."));
    // Esc clears the text first (NEX-257), then closes.
    h.press(KeyCode::Esc);
    assert!(h.app.help_open());
    assert!(!h.screen(80, 24).contains("zzzz"));
    h.press(KeyCode::Esc);
    assert!(!h.app.help_open());
    assert!(!h.screen(80, 24).contains("zzzz"));
}

/// NEX-75: from 2026-10-01 GitHub deletes CI history older than a repo's
/// retention. No checks on an old head reads unknown in the list and the
/// PR view; a state kept from before says how old it is.
#[test]
fn old_ci_history_reads_unknown_and_kept_states_their_age() {
    let old = |ci| {
        let mut p = pr(
            "org/app",
            7,
            "Stale change",
            Some("lena"),
            MIN,
            Some((ci, None)),
        );
        p.details.as_mut().unwrap().head_at_ms = Some(NOW - 120 * DAY);
        p
    };
    let list = |p: PrSummary| {
        let view = SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(MIN, None)),
            prs: vec![p],
        };
        Harness::new(IconSet::Ascii).with(view).screen(80, 6)
    };
    let expired = list(old(None));
    let row = expired.lines().nth(3).unwrap_or_default();
    // The selected row starts with the cursor (NEX-254).
    assert!(
        row.starts_with("\">? "),
        "no checks on an old head is unknown: {expired}"
    );
    let fresh = list(pr(
        "org/app",
        7,
        "New change",
        Some("lena"),
        MIN,
        Some((None, None)),
    ));
    let row = fresh.lines().nth(3).unwrap_or_default();
    assert!(
        row.starts_with("\">- "),
        "a young head has no checks: {fresh}"
    );

    let mut v = with_detail(MIN);
    v.summary.details = old(None).details;
    v.detail.as_mut().unwrap().checks.clear();
    v.detail.as_mut().unwrap().checks_total = 0;
    let screen = opened_with(v).screen(120, 30);
    assert!(
        screen.contains("CI      ? not known (CI history may have expired)"),
        "{screen}"
    );
    assert!(
        screen.contains("CHECKS not known (CI history may have expired)"),
        "{screen}"
    );

    let mut v = with_detail(MIN);
    let mut kept = old(Some(CiState::Success));
    kept.details.as_mut().unwrap().ci_at_ms = NOW - 95 * DAY;
    v.summary.details = kept.details;
    let screen = opened_with(v).screen(120, 30);
    assert!(
        screen.contains("passing (as of 95d ago)") || screen.contains("passing (as of 3mo ago)"),
        "{screen}"
    );
}

/// NEX-90: a review decision ngt could not read is `?` in the list and
/// "unknown" in the PR view, never "no review required".
#[test]
fn a_review_ngt_could_not_read_is_unknown() {
    let mut p = pr(
        "org/app",
        7,
        "Change",
        Some("lena"),
        MIN,
        Some((Some(CiState::Success), None)),
    );
    p.details.as_mut().unwrap().review_known = false;
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(MIN, None)),
        prs: vec![p.clone()],
    };
    let screen = Harness::new(IconSet::Ascii).with(view).screen(80, 6);
    let row = screen.lines().nth(3).unwrap_or_default();
    assert!(row.starts_with("\">+ ? "), "{screen}");
    let mut v = with_detail(MIN);
    v.summary.details.as_mut().unwrap().review_known = false;
    let screen = opened_with(v).screen(120, 30);
    assert!(
        screen.contains("Review  ? not known (the host's answer did not say)"),
        "{screen}"
    );
}

/// NEX-63: PRs an organization keeps from the token: the list keeps the
/// rest and says why and what to do; an empty list never says "no pull
/// requests" when some are hidden.
#[test]
fn hidden_prs_are_said_with_what_to_do() {
    let hidden = |n| {
        ngt_core::provider::Hidden {
        count: n,
        why: "an organization on github.com requires SAML single sign-on for this token".into(),
        hint: "Authorize the token in the browser (the link works for 1 hour): https://github.com/orgs/acme/sso".into(),
    }
    };
    let mut sync = synced(MIN, None);
    sync.complete = Some(false);
    sync.hidden = Some(hidden(2));
    let view = |prs| SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(sync.clone()),
        prs,
    };
    let h = Harness::new(IconSet::Unicode).with(view(queue()));
    insta::assert_snapshot!("list_hidden_200x12", h.screen(200, 12));
    let screen = h.screen(200, 12);
    assert!(
        screen.contains("2 hidden: an organization on github.com requires SAML"),
        "{screen}"
    );
    assert!(
        !screen.contains("incomplete:"),
        "the cause replaces the bare word"
    );
    let empty = Harness::new(IconSet::Unicode)
        .with(view(vec![]))
        .screen(120, 12);
    assert!(
        empty.contains("No pull requests you can see: 2 are hidden from this token."),
        "{empty}"
    );
    assert!(!empty.contains("No pull requests in"), "{empty}");
}

/// NEX-104: a failed waiting-workflow read is said on the status line: a
/// "passing" row may hide a workflow that waits for approval.
#[test]
fn a_failed_waiting_read_is_said() {
    let mut sync = synced(MIN, None);
    sync.waiting_error = Some("GitHub's rate limit is used up; it resets in 10m".into());
    let view = SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(sync),
        prs: queue(),
    };
    let h = Harness::new(IconSet::Unicode).with(view);
    insta::assert_snapshot!("list_waiting_error_200x12", h.screen(200, 12));
    let screen = h.screen(200, 12);
    assert!(
        screen.contains("waiting workflows not read: GitHub's rate limit"),
        "{screen}"
    );
}

/// NEX-73: the list states that had no snapshot: typing a filter, a filter
/// that matches nothing, a sync under way, and old data without an error.
#[test]
fn list_states_80x24() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "api");
    insta::assert_snapshot!("list_filter_editing_80x24", h.screen(80, 24));
    type_text(&mut h, " zz");
    insta::assert_snapshot!("list_filter_no_match_80x24", h.screen(80, 24));

    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app.update(&Update::Syncing(true));
    insta::assert_snapshot!("list_syncing_80x24", h.screen(80, 24));

    let h = Harness::new(IconSet::Unicode).with(SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(30 * MIN, None)),
        prs: queue(),
    });
    insta::assert_snapshot!("list_stale_without_error_80x24", h.screen(80, 24));
}

/// NEX-44: typing filters the help; Enter runs the chosen action and closes
/// it; typed letters never run other keys (`q` does not quit).
#[test]
fn help_filters_and_runs() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char('?'));
    type_text(&mut h, "sync");
    let screen = h.screen(80, 24);
    assert!(screen.contains("sync"), "{screen}");
    assert!(!screen.contains("first/last"), "filtered out: {screen}");
    h.press(KeyCode::Enter);
    assert!(!h.app.help_open());
    assert_eq!(commands_of(&mut h), vec![Command::Refresh]);

    h.press(KeyCode::Char('?'));
    type_text(&mut h, "q");
    assert!(!h.app.should_quit(), "`q` is text in the help");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Esc);
    assert!(!h.app.help_open());
    assert_eq!(
        numbers_on(&h.screen(200, 20)).len(),
        7,
        "Esc closed only the help"
    );
}

/// NEX-44, NEX-253: `back`, `help` and `quit` stay in the footer at
/// every width from 60 columns; view keys give way first.
#[test]
fn the_header_always_shows_help_and_quit() {
    for width in [60u16, 72, 80, 100, 140, 200] {
        let h = Harness::new(IconSet::Unicode).with(normal());
        let screen = h.screen(width, 6);
        let footer = screen.lines().last().unwrap();
        assert!(
            footer.contains("? all keys") && footer.contains("q quit"),
            "{width}: {footer}"
        );
        let d = opened_with(with_detail(MIN));
        let screen = d.screen(width, 6);
        let footer = screen.lines().last().unwrap();
        assert!(
            footer.contains("esc back") && footer.contains("? all keys"),
            "{width}: {footer}"
        );
    }
}

/// NEX-42: the `:` bar with its completions and ghost text.
#[test]
fn bar_80x24() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "pr ");
    insta::assert_snapshot!(h.screen(80, 24));
}

#[test]
fn bar_200x50() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char(':'));
    insta::assert_snapshot!(h.screen(200, 50));
}

#[test]
fn bar_ascii_section_values_80x24() {
    let mut h = Harness::new(IconSet::Ascii).with(normal());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "pr list --section ");
    insta::assert_snapshot!(h.screen(80, 24));
}

#[test]
fn bar_error_80x24() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "pr lst");
    h.press(KeyCode::Enter);
    insta::assert_snapshot!(h.screen(80, 24));
}

/// NEX-257: on an empty line the palette lists this view's actions with
/// their keys, the global ones, the commands, then the recent lines; it
/// scrolls to the chosen row, marks it with the cursor glyph and says
/// "n of m".
fn bar_popup(icons: IconSet) -> Harness {
    let mut h = Harness::new(icons).with(normal());
    h.app.update(&Update::History(vec![
        "pr list --section 'My PRs'".into(),
        "next".into(),
    ]));
    h.press(KeyCode::Char(':'));
    for _ in 0..8 {
        h.press(KeyCode::Down);
    }
    h
}

#[test]
fn bar_popup_80x24() {
    let h = bar_popup(IconSet::Unicode);
    let screen = h.screen(80, 24);
    // NEX-259: the count in the title, the keys on the bottom border.
    assert!(screen.contains(" 9 of 29 "), "{screen}");
    assert!(screen.contains("up/down choose · enter run"), "{screen}");
    assert!(screen.contains("› copy menu "), "{screen}");
    insta::assert_snapshot!(screen);
}

#[test]
fn bar_popup_200x50() {
    insta::assert_snapshot!(bar_popup(IconSet::Unicode).screen(200, 50));
}

#[test]
fn bar_popup_ascii_80x24() {
    let mut h = Harness::new(IconSet::Ascii).with(normal());
    h.app.update(&Update::History(vec!["next".into()]));
    h.press(KeyCode::Char(':'));
    let screen = h.screen(80, 24);
    assert!(screen.contains(" > open "), "{screen}");
    insta::assert_snapshot!(screen);
}

/// NEX-257: a word that names an action runs it with Enter, as its key
/// would: `diff` opens the diff, `land` the landed view.
#[test]
fn the_palette_runs_an_action_by_its_name() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "diff");
    h.press(KeyCode::Enter);
    assert!(!h.app.bar_open(), "the bar closes");
    assert!(
        commands_of(&mut h)
            .iter()
            .any(|c| matches!(c, Command::OpenDiff(_))),
        "diff opens"
    );
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "land");
    h.press(KeyCode::Enter);
    assert!(
        commands_of(&mut h)
            .iter()
            .any(|c| matches!(c, Command::Landed(_))),
        "landed opens"
    );
}

/// NEX-257: ↓ chooses an action and Enter runs it; Enter on an empty
/// line runs nothing.
#[test]
fn the_palette_runs_the_chosen_action() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char(':'));
    h.press(KeyCode::Enter);
    assert!(commands_of(&mut h).is_empty(), "an empty line runs nothing");
    h.press(KeyCode::Char(':'));
    h.press(KeyCode::Down);
    let screen = h.screen(80, 24);
    assert!(screen.contains("› sync"), "{screen}");
    h.press(KeyCode::Enter);
    assert_eq!(commands_of(&mut h), vec![Command::Refresh]);
}

/// NEX-257: the palette offers only what works now: the preview from
/// 120x30, as its key; never the keys that only move.
#[test]
fn the_palette_offers_what_works_here() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "prev");
    let narrow = h.screen(80, 24);
    assert!(!narrow.contains("preview  "), "{narrow}");
    let wide = h.screen(140, 35);
    assert!(wide.contains("preview"), "{wide}");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char(':'));
    let all = h.screen(200, 50);
    assert!(!all.contains("  move  "), "{all}");
}

/// NEX-278: above the list `q` does what Esc does: in a feed with a
/// filter it clears the filter first, then goes back.
#[test]
fn q_clears_a_feed_filter_first_as_esc_does() {
    let mut h = activity_view::opened(IconSet::Unicode);
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "BagToad");
    h.press(KeyCode::Enter);
    assert!(h.screen(120, 24).contains("esc clear filter"));
    h.press(KeyCode::Char('q'));
    assert_eq!(h.app.depth(), 2, "the filter goes first");
    assert!(!h.screen(120, 24).contains("esc clear filter"));
    h.press(KeyCode::Char('q'));
    assert_eq!(h.app.depth(), 1);
    assert!(!h.app.should_quit());
}

/// NEX-278: above the list the help says what `q` does there.
#[test]
fn the_help_says_q_goes_back_above_the_list() {
    let mut h = opened();
    h.press(KeyCode::Char('?'));
    type_text(&mut h, "back");
    let screen = h.screen(120, 40);
    assert!(
        screen.contains("back, as esc (quit at the list)"),
        "{screen}"
    );
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('?'));
    type_text(&mut h, "quit");
    let screen = h.screen(120, 40);
    assert!(!screen.contains("quit at the list"), "{screen}");
}

/// NEX-278 (L1): typing in the help keeps its box where it opened: the
/// line typed into never jumps as the list narrows.
#[test]
fn the_help_keeps_its_top_while_typing() {
    let top = |h: &Harness| {
        h.screen(120, 40)
            .lines()
            .position(|l| l.contains('┌'))
            .expect("a box")
    };
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('?'));
    let opened = top(&h);
    type_text(&mut h, "land");
    assert_eq!(top(&h), opened, "{}", h.screen(120, 40));
    // Esc clears the text: the whole list again, from the same top.
    h.press(KeyCode::Esc);
    assert_eq!(top(&h), opened);
}

/// Review of #330: Enter takes the best match over every section, not
/// the first row: `qu` is quit, never "request changes" (its letters in
/// order) above it; `draft` finds Ctrl-D. In the PR view `q` goes back,
/// so "quit" runs Ctrl-C (NEX-278).
#[test]
fn the_palette_takes_the_best_match() {
    let mut h = opened_with(with_detail(MIN));
    let _ = h.screen(80, 24);
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "qu");
    let screen = h.screen(80, 24);
    assert!(screen.contains("› quit"), "{screen}");
    h.press(KeyCode::Enter);
    assert!(h.app.should_quit(), "quit, no write dialog");

    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "draft");
    let screen = h.screen(80, 24);
    assert!(screen.contains("› hide/show drafts"), "{screen}");
}

/// Review of #330: when a help shows under the list, the chosen row
/// stays in the box.
#[test]
fn the_chosen_row_stays_above_the_help() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "pr ");
    // Narrow and short: most helps are cut, and the box has few rows.
    for _ in 0..12 {
        h.press(KeyCode::Down);
        let screen = h.screen(60, 13);
        let inside: Vec<&str> = screen.lines().filter(|l| l.contains('│')).collect();
        assert!(
            inside.iter().any(|l| l.contains("│ › ")),
            "the chosen row is hidden:\n{screen}"
        );
    }
}

/// NEX-159: values the session sent (never a cache read on a key).
fn bar_values() -> Update {
    Update::Values(std::sync::Arc::new(ngt_core::complete::Values {
        repos: vec!["org/api-gateway".into(), "org/billing".into()],
        logins: vec!["mkoenig".into(), "jdoe".into()],
        prs: vec![
            (
                "org/billing#1204".into(),
                "Handle Stripe webhook retries idempotently".into(),
            ),
            (
                "org/api-gateway#4812".into(),
                "Fix token refresh race in session middleware".into(),
            ),
        ],
        labels: vec!["bug".into(), "needs review".into()],
    }))
}

/// NEX-257 part 2: `#48` lists the cached PRs whose number starts with
/// 48, from the values the session sent (no read); Enter opens the
/// marked one. An empty line lists the PRs opened last.
#[test]
fn the_palette_finds_a_pr_by_number() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app.update(&bar_values());
    h.press(KeyCode::Char(':'));
    // After this view's actions and go to: ↑ wraps there from the top.
    let mut screen = h.screen(80, 30);
    for _ in 0..12 {
        if screen.contains("RECENT PRS") {
            break;
        }
        h.press(KeyCode::Up);
        screen = h.screen(80, 30);
    }
    assert!(screen.contains("RECENT PRS"), "{screen}");
    let row = screen
        .lines()
        .find(|l| l.contains("#1204"))
        .unwrap_or_default();
    assert!(
        row.contains("billing") && row.contains("Handle Stripe"),
        "{screen}"
    );
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "#48");
    let screen = h.screen(80, 24);
    assert!(screen.contains("1 of the 2 newest cached"), "{screen}");
    let row = screen
        .lines()
        .find(|l| l.contains("#4812"))
        .unwrap_or_default();
    assert!(
        row.contains("› #4812") && row.contains("api-gateway") && row.contains("Fix token"),
        "{screen}"
    );
    let boxed = screen.lines().filter(|l| l.contains('│'));
    assert!(boxed.clone().all(|l| !l.contains("#1204")), "{screen}");
    let _ = commands_of(&mut h);
    h.press(KeyCode::Enter);
    let target = ngt_core::grammar::PrTarget::Ref {
        host: None,
        full_name: "org/api-gateway".into(),
        number: 4812,
    };
    assert!(
        commands_of(&mut h).contains(&Command::Find(target)),
        "Enter opens the PR"
    );
}

/// Review of #331: `#` that finds nothing says so and runs nothing; a
/// repo name two owners share shows its owner; a PR just opened leads
/// RECENT PRS; another account's PRs never show.
#[test]
fn the_palette_is_truthful_about_cached_prs() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app.update(&Update::Values(std::sync::Arc::new(
        ngt_core::complete::Values {
            prs: vec![
                ("org/api-gateway#48".into(), "Ours".into()),
                ("fork/api-gateway#48".into(), "Theirs".into()),
            ],
            ..Default::default()
        },
    )));
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "#999");
    let screen = h.screen(100, 24);
    assert!(
        screen.contains("No PR #999 among the 2 newest cached"),
        "{screen}"
    );
    let _ = commands_of(&mut h);
    h.press(KeyCode::Enter);
    assert!(h.app.bar_open(), "Enter runs nothing");
    assert!(commands_of(&mut h).is_empty());
    let screen = h.screen(100, 24);
    assert!(
        screen.contains("No PR #999"),
        "no error in its place: {screen}"
    );
    for _ in 0..3 {
        h.press(KeyCode::Backspace);
    }
    let screen = h.screen(100, 24);
    assert!(
        screen.contains("org/api-gateway") && screen.contains("fork/api-gateway"),
        "{screen}"
    );
    h.press(KeyCode::Esc);

    // A PR opened now leads RECENT PRS at once.
    h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "#");
    let first = h
        .screen(100, 24)
        .lines()
        .find(|l| l.contains("› #"))
        .unwrap_or_default()
        .to_owned();
    assert!(first.contains("#4812"), "{first}");
    h.press(KeyCode::Esc);

    // Another account: its palette has none of these.
    h.app.update(&Update::Account {
        label: "other@github.com".into(),
        previous: None,
    });
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "#");
    let screen = h.screen(100, 24);
    assert!(
        !screen.contains("Ours") && !screen.contains("#4812"),
        "{screen}"
    );
}

/// NEX-257 part 2 (founder, 2026-11-01): `@bil` lists the repos that
/// hold the word; Enter shows the PR list filtered to the one marked.
#[test]
fn the_palette_filters_the_list_to_a_repo() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app.update(&bar_values());
    h.press(KeyCode::Enter);
    let _ = h.screen(80, 24);
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "@bil");
    let screen = h.screen(80, 24);
    assert!(screen.contains("› org/billing"), "{screen}");
    let boxed = screen.lines().filter(|l| l.contains('│'));
    assert!(
        boxed.clone().all(|l| !l.contains("org/api-gateway")),
        "{screen}"
    );
    h.press(KeyCode::Enter);
    let screen = h.screen(120, 24);
    assert!(screen.contains("repo:org/billing"), "{screen}");
    assert!(screen.contains("#1204"), "{screen}");
    assert!(!screen.contains("#4812"), "only the repo's PRs: {screen}");
}

/// NEX-159: `:pr show ` names `<PR>`, then offers the selected row's PR
/// with its title, then the session's PRs.
fn bar_values_popup(icons: IconSet) -> Harness {
    let mut h = Harness::new(icons).with(normal());
    h.app.update(&bar_values());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "pr show ");
    h
}

#[test]
fn bar_values_80x24() {
    let screen = bar_values_popup(IconSet::Unicode).screen(80, 24);
    let rows: Vec<&str> = screen
        .lines()
        .filter(|l| l.contains("org/") && l.contains('#'))
        .collect();
    assert_eq!(rows.len(), 2, "{screen}");
    assert!(
        rows[0].contains("org/api-gateway#4812"),
        "selected first: {screen}"
    );
    assert!(rows[1].contains("org/billing#1204"), "{screen}");
    insta::assert_snapshot!(screen);
}

#[test]
fn bar_values_200x50() {
    insta::assert_snapshot!(bar_values_popup(IconSet::Unicode).screen(200, 50));
}

#[test]
fn bar_values_ascii_80x24() {
    insta::assert_snapshot!(bar_values_popup(IconSet::Ascii).screen(80, 24));
}

/// NEX-159: the bar completes flag values from what the session sent,
/// and Tab puts the value in the line.
#[test]
fn the_bar_completes_repos_and_logins_from_the_session() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "activity --repo bil");
    let screen = h.screen(80, 24);
    assert!(!screen.contains("org/billing"), "no values yet: {screen}");
    h.app.update(&bar_values());
    let screen = h.screen(80, 24);
    assert!(screen.contains("org/billing"), "{screen}");
    h.press(KeyCode::Tab);
    type_text(&mut h, "--actor j");
    h.press(KeyCode::Tab);
    type_text(&mut h, "--");
    let screen = h.screen(80, 24);
    assert!(
        screen.contains(":activity --repo org/billing --actor jdoe --"),
        "{screen}"
    );
    assert!(!screen.contains("--repo  "), "a used flag: {screen}");
    assert!(screen.contains("--since"), "{screen}");
}

/// NEX-179: `/repo:` in the list offers the repos the session sent, in a
/// popup above the input, with the best one as ghost text.
fn filter_values_popup(icons: IconSet) -> Harness {
    let mut h = Harness::new(icons).with(normal());
    h.app.update(&bar_values());
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "repo:");
    h
}

#[test]
fn filter_values_80x24() {
    let screen = filter_values_popup(IconSet::Unicode).screen(80, 24);
    let rows: Vec<&str> = screen
        .lines()
        .filter(|l| l.ends_with("repo") || l.contains("  repo "))
        .collect();
    assert_eq!(rows.len(), 2, "{screen}");
    assert!(
        rows[0].contains("org/api-gateway"),
        "the best first: {screen}"
    );
    assert!(rows[1].contains("org/billing"), "{screen}");
    assert!(
        screen.contains("/repo:org/api-gateway"),
        "the ghost text: {screen}"
    );
    insta::assert_snapshot!(screen);
}

#[test]
fn filter_values_200x50() {
    insta::assert_snapshot!(filter_values_popup(IconSet::Unicode).screen(200, 50));
}

#[test]
fn filter_values_ascii_80x24() {
    insta::assert_snapshot!(filter_values_popup(IconSet::Ascii).screen(80, 24));
}

/// NEX-179: the `/` popup works as the bar's (founder): Tab accepts the
/// best value; while it shows, ↑ and ↓ choose and Enter takes the
/// chosen one; with no popup, ↓ moves the list. `-` stays, and a value
/// with a space is quoted.
#[test]
fn the_filter_completes_a_token_as_the_bar_does() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app.update(&bar_values());
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "repo:bil");
    h.press(KeyCode::Tab);
    let screen = h.screen(200, 20);
    assert!(screen.contains("/repo:org/billing "), "{screen}");
    assert_eq!(numbers_on(&screen), vec![1204], "{screen}");

    // ↓ chooses the second repo; Enter takes it and keeps the input.
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "repo:");
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    let screen = h.screen(200, 20);
    assert!(screen.contains("/repo:org/billing "), "{screen}");
    assert_eq!(numbers_on(&screen), vec![1204], "{screen}");
    // After the space there is no popup: Enter leaves the input.
    h.press(KeyCode::Enter);
    assert!(h.screen(200, 20).contains("/[repo:org/billing]"));

    // No token, no popup: ↓ moves the list, as before.
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "api");
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    h.press(KeyCode::Enter);
    assert_eq!(h.opened_id().map(|id| id.number), Some(4807));
    h.press(KeyCode::Esc);

    // `-` stays; a label with a space is quoted; `@` is the author.
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "-label:nee");
    h.press(KeyCode::Tab);
    type_text(&mut h, "@j");
    let screen = h.screen(200, 20);
    assert!(screen.contains("jdoe"), "a login: {screen}");
    h.press(KeyCode::Right);
    assert!(
        h.screen(200, 20)
            .contains("/-label:\"needs review\" @jdoe "),
        "{}",
        h.screen(200, 20)
    );
}

/// The input row of a screen: the last row that starts with ` /` or ` :`,
/// without its trailing spaces.
fn input_row(screen: &str) -> String {
    // The `:` bar's line is the first row in its box (NEX-257); a filter's
    // line is the last row of the screen.
    let boxed = screen.lines().find_map(|l| {
        let (_, rest) = l.split_once("│ :").or_else(|| l.split_once("| :"))?;
        let inside = rest.rsplit_once(['│', '|']).map_or(rest, |(a, _)| a);
        Some(format!(" :{}", inside.trim_end()))
    });
    boxed.unwrap_or_else(|| {
        screen
            .lines()
            .rev()
            .find(|l| l.starts_with("\" /") || l.starts_with("\" :"))
            .map(|l| l.trim_matches('"').trim_end().to_owned())
            .unwrap_or_default()
    })
}

/// NEX-179 (founder): with the cursor at the end of a word in the middle
/// of the `/` line, the popup offers values for that word, and Tab
/// replaces only it. No ghost text there: it would cover the rest. Inside
/// a word nothing is offered.
#[test]
fn the_filter_completes_the_word_before_the_cursor() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app.update(&bar_values());
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "repo:bi stripe");
    for _ in 0.." stripe".len() {
        h.press(KeyCode::Left);
    }
    let screen = h.screen(200, 20);
    assert_eq!(
        input_row(&screen),
        " /repo:bi stripe",
        "no ghost text mid-line"
    );
    assert!(
        screen
            .lines()
            .any(|l| l.contains("org/billing") && l.contains("repo")),
        "the popup: {screen}"
    );
    h.press(KeyCode::Tab);
    let screen = h.screen(200, 20);
    assert_eq!(input_row(&screen), " /repo:org/billing stripe", "{screen}");
    assert_eq!(numbers_on(&screen), vec![1204], "{screen}");
    // The cursor is after the space: a letter typed now starts the next word.
    type_text(&mut h, "x");
    assert_eq!(input_row(&h.screen(200, 20)), " /repo:org/billing xstripe");

    // Inside a word: no popup.
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "repo:bi");
    h.press(KeyCode::Left);
    assert!(!h.screen(200, 20).contains("tab accepts"));
}

/// NEX-179 (founder): the `:` bar completes the word before the cursor in
/// the middle of the line too, and keeps the rest. A recent line, which
/// replaces the whole line, is offered only at the end.
#[test]
fn the_bar_completes_the_word_before_the_cursor() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app.update(&bar_values());
    h.app.update(&Update::History(vec![
        // Starts with the text before the cursor: at the end it would be
        // offered.
        "activity --repo bil --since 30d".into(),
    ]));
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "activity --repo bil --since 7d");
    for _ in 0.." --since 7d".len() {
        h.press(KeyCode::Left);
    }
    let screen = h.screen(120, 24);
    assert!(screen.contains("org/billing"), "{screen}");
    assert!(
        !screen.contains("recent"),
        "no recent line mid-line: {screen}"
    );
    h.press(KeyCode::Tab);
    assert_eq!(
        input_row(&h.screen(120, 24)),
        " :activity --repo org/billing --since 7d"
    );
}

/// NEX-179: a feed opened after the values came still offers them: the
/// app gives a new view the values it has.
#[test]
fn a_feed_opened_later_offers_the_values() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app.update(&bar_values());
    h.press(KeyCode::Char('A'));
    h.app
        .update(&Update::Activity(Box::new(activity_view::feed())));
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "@mk");
    let screen = h.screen(200, 50);
    assert!(screen.contains("/@mkoenig"), "the ghost text: {screen}");
    assert!(
        screen
            .lines()
            .any(|l| l.contains("mkoenig") && l.contains("actor")),
        "the popup: {screen}"
    );
    h.press(KeyCode::Tab);
    assert!(h.screen(200, 50).contains("/@mkoenig "));
}

/// NEX-153: Enter on a row chosen with the arrow keys runs it.
#[test]
fn enter_runs_the_row_the_arrows_chose() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.app
        .update(&Update::History(vec!["next".into(), "sync".into()]));
    h.press(KeyCode::Char(':'));
    h.press(KeyCode::Down);
    while h.commands.try_recv().is_ok() {}
    h.press(KeyCode::Enter);
    assert!(!h.app.bar_open());
    let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
    assert!(sent.contains(&Command::Refresh), "{sent:?}");
}

/// NEX-153: `--help` in the bar is the short help, its option rows wrap
/// under their text, and PgUp and PgDn scroll it.
fn bar_help(icons: IconSet) -> Harness {
    let mut h = Harness::new(icons).with(normal());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "pr --help");
    h.press(KeyCode::Enter);
    h
}

#[test]
fn bar_help_80x24() {
    let mut h = bar_help(IconSet::Unicode);
    insta::assert_snapshot!(h.screen(80, 24));
    // Too long for the room: it scrolls.
    let screen = h.screen(80, 16);
    assert!(screen.contains("pgup/pgdn scroll"), "{screen}");
    h.press(KeyCode::PageDown);
    insta::assert_snapshot!("bar_help_80x16_scrolled", h.screen(80, 16));
}

#[test]
fn bar_help_200x50() {
    insta::assert_snapshot!(bar_help(IconSet::Unicode).screen(200, 50));
}

#[test]
fn bar_help_ascii_80x24() {
    insta::assert_snapshot!(bar_help(IconSet::Ascii).screen(80, 24));
}

/// Acceptance 8: the terminal's cursor sits on the input cursor, also after
/// wide characters (IME text appears there).
#[test]
fn the_bar_puts_the_real_cursor_on_the_input_cursor() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "pr show 日本");
    h.press(KeyCode::Left);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| h.app.render(frame)).unwrap();
    let at = terminal.get_cursor_position().unwrap();
    // The box starts 2 cells in (80 less its 76), its line 1 cell inside
    // the border; " :" is 2 cells, "pr show " 8, "日" 2: the cursor is
    // before "本". The line is the box's first row (NEX-257).
    assert_eq!((at.x, at.y), (15, 3));
}

/// NEX-43, acceptance 12: back keeps the list's filter and selection; `]`
/// brings the PR view back as it was (scroll too) and asks for the PR again.
#[test]
fn back_and_forward_restore_where_the_user_was() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "api");
    h.press(KeyCode::Enter);
    h.press(KeyCode::Down);
    let filtered = h.screen(80, 24);
    h.press(KeyCode::Enter);
    let id = h.opened_id().expect("opened");
    for _ in 0..3 {
        h.press(KeyCode::Char('j'));
    }
    let pr_screen = h.screen(80, 24);

    h.press(KeyCode::Char('['));
    assert_eq!(h.app.depth(), 1);
    assert_eq!(h.screen(80, 24), filtered, "filter and selection kept");

    h.press(KeyCode::Char(']'));
    assert_eq!(h.app.depth(), 2);
    assert_eq!(h.opened_id(), Some(id.clone()), "asked for the PR again");
    assert_eq!(h.screen(80, 24), pr_screen, "scroll kept");

    h.press(KeyCode::Esc);
    h.press(KeyCode::Enter);
    assert_eq!(h.opened_id(), Some(id), "the same PR is selected");
}

/// NEX-271 (founder 2026-11-01): Enter in a PR with no review thread
/// opens the diff, as `d`; before, it did nothing.
#[test]
fn enter_in_a_pr_without_threads_opens_the_diff() {
    let mut view = with_detail(MIN);
    view.detail.as_mut().unwrap().threads.clear();
    let mut h = opened_with(view);
    let _ = commands_of(&mut h);
    h.press(KeyCode::Enter);
    assert_eq!(h.app.depth(), 3, "the diff is open");
    assert!(
        commands_of(&mut h)
            .iter()
            .any(|c| matches!(c, Command::OpenDiff(_))),
        "it asks for the diff"
    );
}

/// NEX-271 (founder 2026-11-01): `p` opens the PR from the `:ci` board
/// and from its checks. From checks opened in that PR's view, `p` goes
/// back to it: no second view of one PR.
#[test]
fn p_opens_the_pr_from_the_ci_board_and_its_checks() {
    let mut h = ci_board::shown(IconSet::Unicode);
    let depth = h.app.depth();
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.app.depth(), depth + 1);
    assert!(h.opened_id().is_some(), "the board opens the chosen PR");

    // The list's PR, then its checks, then `p`.
    let mut h = opened();
    h.press(KeyCode::Char('C'));
    assert_eq!(h.app.depth(), 3);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.app.depth(), 2, "back to the PR's own view");
    // Checks opened from the list: `p` opens the PR.
    let mut h = ci_view::shown(IconSet::Unicode);
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.app.depth(), 3);
    assert_eq!(h.opened_id(), Some(queue()[0].id.clone()));
}

/// `-` toggles the last two views; `]` with nothing ahead does nothing;
/// opening another PR drops what `]` would have shown.
#[test]
fn last_view_toggles_and_a_new_open_clears_forward() {
    let mut h = opened();
    let first = h.opened_id().expect("opened");
    h.press(KeyCode::Char('-'));
    assert_eq!(h.app.depth(), 1);
    h.press(KeyCode::Char('-'));
    assert_eq!(h.app.depth(), 2);
    assert_eq!(h.opened_id(), Some(first.clone()));

    h.press(KeyCode::Esc);
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    let second = h.opened_id().expect("opened");
    assert_ne!(first, second);
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char(']'));
    assert_eq!(h.opened_id(), Some(second));
    h.press(KeyCode::Char(']'));
    assert_eq!(h.app.depth(), 2, "nothing more ahead");
}

/// NEX-257 audit: three views deep, `-` `-` comes back to the view it
/// left, not one more step back.
#[test]
fn last_view_switches_between_the_last_two_deep_in_the_stack() {
    let mut h = opened();
    h.press(KeyCode::Char('d'));
    assert_eq!(h.app.depth(), 3);
    h.press(KeyCode::Char('-'));
    assert_eq!(h.app.depth(), 2);
    h.press(KeyCode::Char('-'));
    assert_eq!(h.app.depth(), 3, "back to the diff");
    h.press(KeyCode::Char('-'));
    assert_eq!(h.app.depth(), 2);
}

/// A view of another account never comes back with `]`.
#[test]
fn an_account_switch_clears_forward() {
    let mut h = opened();
    h.press(KeyCode::Esc);
    h.app.update(&Update::Account {
        label: "other@github.com".into(),
        previous: Some("torben@github.com".into()),
    });
    h.press(KeyCode::Char(']'));
    assert_eq!(h.app.depth(), 1);
}

/// The selected PR leaves the list in a sync: the row now in its place is
/// selected, and the status line says so until the next key.
#[test]
fn a_selected_pr_that_leaves_the_list_is_reported() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Down);
    let mut view = normal();
    let gone = view.prs.remove(1);
    let next = view.prs[1].id.clone();
    h.app.update(&Update::Section(view));
    let screen = h.screen(80, 24);
    let note = format!("{} is no longer in this list", gone.pr_ref);
    assert!(screen.contains(&note), "{screen}");
    h.press(KeyCode::Enter);
    assert_eq!(h.opened_id(), Some(next), "the nearest row");
    h.press(KeyCode::Esc);
    assert!(!h.screen(80, 24).contains(&note), "said once");
}

/// NEX-202: the open PR leaves the list while its view is on top (a sync,
/// or the read after a write): the list says so after Back, not never.
/// If the PR is listed again before Back, nothing is said.
#[test]
fn a_pr_that_left_the_list_under_its_view_is_reported_after_back() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    let mut view = normal();
    let gone = view.prs.remove(1);
    h.app.update(&Update::Section(view));
    let note = format!("{} is no longer in this list", gone.pr_ref);
    assert!(!h.screen(80, 24).contains(&note), "not over the PR view");
    h.press(KeyCode::Esc);
    let screen = h.screen(80, 24);
    assert!(screen.contains(&note), "{screen}");

    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    let mut view = normal();
    view.prs.remove(1);
    h.app.update(&Update::Section(view));
    h.app.update(&Update::Section(normal()));
    h.press(KeyCode::Esc);
    let screen = h.screen(80, 24);
    assert!(!screen.contains("no longer in this list"), "{screen}");
}

mod writes {
    use super::*;
    use ngt_core::review::{Reviewer, WriteContext, WriteKind};

    pub(super) fn context(reviewers: Vec<Reviewer>) -> WriteContext {
        WriteContext {
            head_oid: "0123456789abcdef".into(),
            viewer_is_author: false,
            is_draft: false,
            pending: None,
            reviewers,
            ..WriteContext::default()
        }
    }

    /// The `Prepare` the app sent, answered with `context`. The host
    /// reports the head the user saw, if the user saw one.
    pub(super) fn prepared(h: &mut Harness, mut context: WriteContext) -> WriteKind {
        let (target, kind) = commands_of(h)
            .into_iter()
            .find_map(|c| match c {
                Command::Prepare { target, kind } => Some((target, kind)),
                _ => None,
            })
            .expect("a prepare");
        if let Some(seen) = &target.seen_head {
            context.head_oid.clone_from(seen);
        }
        h.app.update(&Update::Prepared {
            target,
            kind,
            context,
        });
        kind
    }

    fn writes(h: &mut Harness) -> Vec<ngt_core::review::Write> {
        commands_of(h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Write(w) => Some(*w),
                _ => None,
            })
            .collect()
    }

    /// The PR as the user sees it: its head is the one the host reports.
    fn seen(head: &str) -> PrView {
        let mut v = with_detail(MIN);
        v.summary.details.as_mut().unwrap().head_sha = Some(head.into());
        v
    }

    pub(super) fn loaded() -> Harness {
        let mut h = opened_with(seen("0123456789abcdef"));
        let _ = commands_of(&mut h);
        h
    }

    /// Type a line into the `:` bar and run it.
    fn bar(h: &mut Harness, line: &str) {
        h.press(KeyCode::Char(':'));
        type_text(h, line);
        h.press(KeyCode::Enter);
    }

    /// Answer the bar's lookup with the fixture PR, then its detail.
    fn found(h: &mut Harness) {
        let target = commands_of(h)
            .into_iter()
            .find_map(|c| match c {
                Command::Find(t) => Some(t),
                _ => None,
            })
            .expect("a lookup");
        h.app.update(&Update::Found {
            target,
            pr: Box::new(queue()[0].clone()),
        });
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
    }

    /// NEX-45: a write in the `:` bar opens the PR and the same dialog as
    /// its key, with `--body` filled in; only `y` sends it, once. A thread
    /// the PR does not hold, `--confirm` and read-only mode send nothing.
    #[test]
    fn a_bar_write_opens_the_same_dialog() {
        let pr_ref = queue()[0].pr_ref.to_string();
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        bar(&mut h, &format!("pr comment {pr_ref} --body LGTM"));
        found(&mut h);
        // A refresh of the PR while the write prepares starts nothing.
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        let screen = h.screen(200, 24);
        assert!(!screen.contains("another write"), "{screen}");
        assert_eq!(prepared(&mut h, context(vec![])), WriteKind::Comment);
        assert!(h.app.dialog_open());
        assert_eq!(h.app.take_edit(), None, "the text came with the command");
        h.press(KeyCode::Char('y'));
        let sent = writes(&mut h);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].kind, WriteKind::Comment);
        assert_eq!(sent[0].body.as_deref(), Some("LGTM"));

        // `resolve` names its thread; the dialog asks before it sends.
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        bar(&mut h, &format!("pr resolve {pr_ref} T_1"));
        found(&mut h);
        assert_eq!(prepared(&mut h, context(vec![])), WriteKind::Resolve);
        h.press(KeyCode::Esc);
        assert!(writes(&mut h).is_empty(), "Esc sends nothing");

        let mut h = Harness::new(IconSet::Unicode).with(normal());
        bar(&mut h, &format!("pr reply {pr_ref} T_9 --body hi"));
        found(&mut h);
        let cmds = commands_of(&mut h);
        assert!(
            !cmds.iter().any(|c| matches!(c, Command::Prepare { .. })),
            "{cmds:?}"
        );
        let screen = h.screen(200, 24);
        assert!(screen.contains("no review thread T_9"), "{screen}");

        let mut h = Harness::new(IconSet::Unicode).with(normal());
        bar(&mut h, &format!("pr approve {pr_ref} --confirm p1.x.y"));
        assert!(h.screen(120, 24).contains("the dialog asks"));
        h.app.set_read_only(true);
        h.press(KeyCode::Esc);
        bar(&mut h, &format!("pr approve {pr_ref}"));
        assert!(h.screen(120, 24).contains("read-only"));
        let cmds = commands_of(&mut h);
        assert!(
            !cmds.iter().any(|c| matches!(c, Command::Find(_))),
            "{cmds:?}"
        );
    }

    /// The bar's write with `text`, at its confirmation.
    fn confirming(text: &str) -> Harness {
        let pr_ref = queue()[0].pr_ref.to_string();
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        bar(&mut h, &format!("pr comment {pr_ref} --body \"{text}\""));
        found(&mut h);
        prepared(&mut h, context(vec![]));
        assert!(h.app.dialog_open());
        h
    }

    /// NEX-123: the confirmation shows the text it sends, wrapped inside
    /// the box with its gutter; what does not fit is counted, and the keys
    /// always show, also on a small screen.
    #[test]
    fn the_confirmation_shows_the_text_it_sends() {
        let text = "Thanks for the change. ".repeat(12);
        let screen = confirming(&text).screen(80, 24);
        assert!(screen.contains("│ │ Thanks for the change."), "{screen}");
        assert!(
            screen.contains("│ │ for the change."),
            "wrapped, with the gutter: {screen}"
        );
        assert!(screen.contains("y send"), "{screen}");
        assert!(!screen.contains("more lines"), "it all fits: {screen}");

        let long = "Thanks for the change. ".repeat(40);
        let screen = confirming(&long).screen(80, 24);
        assert!(screen.contains("more lines of text"), "{screen}");
        assert!(screen.contains("y send"), "{screen}");
        let small = confirming(&long).screen(80, 14);
        assert!(small.contains("y send"), "the keys first: {small}");
        assert!(small.contains("more lines of text"), "{small}");
    }

    #[test]
    fn confirm_with_text_80x24() {
        insta::assert_snapshot!(confirming(&"Thanks for the change. ".repeat(40)).screen(80, 24));
    }

    #[test]
    fn confirm_with_text_200x50() {
        insta::assert_snapshot!(confirming(&"Thanks for the change. ".repeat(40)).screen(200, 50));
    }

    /// NEX-82: in read-only mode a write key says so and sends nothing:
    /// no prepare, so no dialog. A re-run in the CI view neither.
    #[test]
    fn read_only_mode_says_so_and_sends_nothing() {
        let mut h = loaded();
        h.app.set_read_only(true);
        h.press(KeyCode::Char('v'));
        let cmds = commands_of(&mut h);
        assert!(
            !cmds.iter().any(|c| matches!(c, Command::Prepare { .. })),
            "{cmds:?}"
        );
        assert!(!h.app.dialog_open());
        assert!(
            h.screen(80, 24).contains("read-only mode"),
            "{}",
            h.screen(80, 24)
        );

        let mut h = super::ci_view::shown(IconSet::Unicode);
        h.app.set_read_only(true);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('R'));
        let cmds = commands_of(&mut h);
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, Command::PrepareRerun { .. })),
            "{cmds:?}"
        );
        assert!(h.screen(80, 24).contains("read-only mode"));
    }

    /// NEX-60 (P6): the prepare carries the head the user saw. If the PR
    /// moved since, the dialog says so, and since NEX-154 it sends nothing.
    #[test]
    fn the_confirmation_says_when_the_pr_moved_since_you_looked() {
        let mut h = opened_with(seen("aaaaaaaaaaaaaaaa"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('v'));
        let target = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Prepare { target, .. } => Some(target),
                _ => None,
            })
            .expect("a prepare");
        assert_eq!(target.seen_head.as_deref(), Some("aaaaaaaaaaaaaaaa"));
        h.app.update(&Update::Prepared {
            target,
            kind: WriteKind::Approve,
            context: context(vec![]),
        });
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("The PR has new commits since you looked"),
            "{screen}"
        );
    }

    /// Nothing is sent without `y`: Enter, `n` and Esc cancel. `y` sends
    /// once; a second press sends nothing more.
    #[test]
    fn nothing_is_sent_without_y_and_a_double_press_sends_once() {
        let mut h = loaded();
        for cancel in [KeyCode::Enter, KeyCode::Char('n'), KeyCode::Esc] {
            h.press(KeyCode::Char('v'));
            assert_eq!(prepared(&mut h, context(vec![])), WriteKind::Approve);
            assert!(h.app.dialog_open());
            h.press(cancel);
            assert!(!h.app.dialog_open());
            assert!(writes(&mut h).is_empty(), "{cancel:?} sent a write");
        }
        assert!(h.screen(80, 24).contains("nothing was sent"));

        h.press(KeyCode::Char('v'));
        prepared(&mut h, context(vec![]));
        h.press(KeyCode::Char('y'));
        // The second `y` reaches the PR view: its copy menu opens (NEX-158).
        h.press(KeyCode::Char('y'));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('v'));
        let cmds = commands_of(&mut h);
        let sent: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                Command::Write(w) => Some(w),
                _ => None,
            })
            .collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].kind, WriteKind::Approve);
        assert_eq!(sent[0].context.head_oid, "0123456789abcdef");
        assert!(
            !cmds.iter().any(|c| matches!(c, Command::Prepare { .. })),
            "no second prepare while one is on its way"
        );
        assert!(h.screen(80, 24).contains("still on its way"));
    }

    /// A text comes from the editor; a failed write keeps it for the next
    /// try; an empty text sends nothing.
    #[test]
    fn the_text_is_written_in_the_editor_and_kept_when_a_write_fails() {
        let mut h = loaded();
        h.press(KeyCode::Char('c'));
        prepared(&mut h, context(vec![]));
        assert_eq!(h.app.take_edit().as_deref(), Some(""));
        h.app.edited(Ok("Please add a test.\n".into()));
        insta::assert_snapshot!("confirm_comment_80x24", h.screen(80, 24));
        insta::assert_snapshot!("confirm_comment_200x50", h.screen(200, 50));
        h.press(KeyCode::Char('y'));
        let w = writes(&mut h).pop().expect("sent");
        assert_eq!(w.body.as_deref(), Some("Please add a test."));
        h.app.update(&Update::WriteFailed {
            target: w.target.clone(),
            kind: w.kind,
            message: "cannot reach github.com: timed out".into(),
            unknown: true,
            refresh_failed: None,
        });
        assert!(h.screen(200, 50).contains("GitHub may have applied it"));

        h.press(KeyCode::Char('c'));
        prepared(&mut h, context(vec![]));
        assert_eq!(
            h.app.take_edit().as_deref(),
            Some("Please add a test.\n"),
            "the draft is kept"
        );
        h.app.edited(Ok("  \n".into()));
        assert!(!h.app.dialog_open());
        assert!(writes(&mut h).is_empty());
        assert!(h.screen(80, 24).contains("empty"));
    }

    /// NEX-242 (founder, 2026-10-25): odd spaces from the editor become
    /// plain spaces; the confirmation says how many, and the write sends
    /// the text with plain spaces.
    #[test]
    fn the_confirmation_says_how_many_odd_spaces_became_plain() {
        let mut h = loaded();
        h.press(KeyCode::Char('c'));
        prepared(&mut h, context(vec![]));
        let _ = h.app.take_edit();
        h.app.edited(Ok("Merci\u{202F}! A\u{00A0}B\n".into()));
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("2 odd spaces became plain spaces"),
            "{screen}"
        );
        h.press(KeyCode::Char('y'));
        let w = writes(&mut h).pop().expect("sent");
        assert_eq!(w.body.as_deref(), Some("Merci ! A B"));
    }

    /// NEX-135: the chosen reviewer stays in view when the list is
    /// longer than the box.
    #[test]
    fn a_chosen_reviewer_stays_in_view() {
        let mut h = loaded();
        h.press(KeyCode::Char('R'));
        let reviewers = (0..30)
            .map(|i| Reviewer {
                login: format!("dev{i:02}"),
                id: format!("U_{i}"),
            })
            .collect();
        prepared(&mut h, context(reviewers));
        for _ in 0..29 {
            h.press(KeyCode::Down);
        }
        let screen = h.screen(80, 16);
        assert!(screen.contains("dev29"), "{screen}");
        assert!(!screen.contains("dev00"), "{screen}");
    }

    /// NEX-138: a write dialog takes every key and paste. Since NEX-154 it
    /// opens at once, so `?` and `:` pressed while it prepares go to it.
    #[test]
    fn a_dialog_over_the_help_or_the_bar_takes_the_keys() {
        for opener in ['?', ':'] {
            let mut h = loaded();
            h.press(KeyCode::Char('R'));
            h.press(KeyCode::Char(opener));
            let r = |login: &str| Reviewer {
                login: login.into(),
                id: format!("U_{login}"),
            };
            prepared(&mut h, context(vec![r("lena"), r("jdoe")]));
            h.app.handle_paste("zz");
            h.press(KeyCode::Down);
            h.press(KeyCode::Enter);
            h.press(KeyCode::Char('y'));
            let w = writes(&mut h).pop().expect("sent");
            assert_eq!(
                w.reviewer.map(|r| r.login).as_deref(),
                Some("jdoe"),
                "{opener}"
            );
            assert!(!h.app.help_open() && !h.app.bar_open(), "{opener}");
            assert!(!h.screen(80, 24).contains("zz"), "{opener}");
        }
    }

    /// NEX-138: a login wider than the box takes one row, cut, so the
    /// chosen one stays in view.
    #[test]
    fn a_long_login_takes_one_row() {
        let mut h = loaded();
        h.press(KeyCode::Char('R'));
        let reviewers = (0..8)
            .map(|i| Reviewer {
                login: format!("user{i}-{}", "x".repeat(32)),
                id: format!("U_{i}"),
            })
            .collect();
        prepared(&mut h, context(reviewers));
        for _ in 0..5 {
            h.press(KeyCode::Down);
        }
        let screen = h.screen(40, 14);
        assert!(screen.contains("user5-"), "{screen}");
    }

    /// `R` asks whom to ask again, then confirms.
    #[test]
    fn a_review_is_requested_from_a_chosen_reviewer() {
        let mut h = loaded();
        h.press(KeyCode::Char('R'));
        let r = |login: &str| Reviewer {
            login: login.into(),
            id: format!("U_{login}"),
        };
        prepared(&mut h, context(vec![r("lena"), r("jdoe")]));
        insta::assert_snapshot!("pick_reviewer_80x24", h.screen(80, 24));
        insta::assert_snapshot!("pick_reviewer_200x50", h.screen(200, 50));
        insta::assert_snapshot!("pick_reviewer_ascii_80x24", {
            let mut a = Harness::new(IconSet::Ascii).with(normal());
            a.press(KeyCode::Enter);
            a.app
                .update(&Update::Pr(Box::new(seen("0123456789abcdef"))));
            let _ = commands_of(&mut a);
            a.press(KeyCode::Char('R'));
            prepared(&mut a, context(vec![r("lena"), r("jdoe")]));
            a.screen(80, 24)
        });
        h.press(KeyCode::Down);
        h.press(KeyCode::Enter);
        insta::assert_snapshot!("confirm_rerequest_ascii_80x24", {
            let mut a = Harness::new(IconSet::Ascii).with(normal());
            a.press(KeyCode::Enter);
            a.app
                .update(&Update::Pr(Box::new(seen("0123456789abcdef"))));
            let _ = commands_of(&mut a);
            a.press(KeyCode::Char('R'));
            prepared(&mut a, context(vec![r("lena"), r("jdoe")]));
            a.press(KeyCode::Down);
            a.press(KeyCode::Enter);
            a.screen(80, 24)
        });
        h.press(KeyCode::Char('y'));
        let w = writes(&mut h).pop().expect("sent");
        assert_eq!(w.reviewer.map(|r| r.login).as_deref(), Some("jdoe"));
    }

    /// Thread writes act on the chosen thread; `s` resolves an open one.
    #[test]
    fn thread_writes_act_on_the_chosen_thread() {
        let mut h = loaded();
        h.press(KeyCode::Char('s'));
        prepared(&mut h, context(vec![]));
        insta::assert_snapshot!("confirm_resolve_200x50", h.screen(200, 50));
        h.press(KeyCode::Char('y'));
        let w = writes(&mut h).pop().expect("sent");
        assert_eq!(w.kind, WriteKind::Resolve);
        assert_eq!(w.target.thread.as_deref(), Some("T_1"));
        h.app.update(&Update::Written {
            target: w.target,
            kind: w.kind,
            refresh_failed: None,
        });
        // NEX-161: `n` skips resolved threads; Ctrl-n reaches them.
        h.app.handle_key(KeyEvent::new(
            KeyCode::Char('n'),
            crossterm::event::KeyModifiers::CONTROL,
        ));
        h.press(KeyCode::Char('s'));
        let kind = prepared(&mut h, context(vec![]));
        assert_eq!(kind, WriteKind::Unresolve, "the next thread is resolved");
    }

    /// NEX-200: the messages of a write name its PR: the verbs ("resolve a
    /// thread on") take it as their object.
    #[test]
    fn write_messages_name_the_pr() {
        let mut h = loaded();
        h.press(KeyCode::Char('s'));
        prepared(&mut h, context(vec![]));
        h.press(KeyCode::Char('y'));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("sending: resolve a thread on org/api-gateway#4812"),
            "{screen}"
        );
        let w = writes(&mut h).pop().expect("sent");
        h.app.update(&Update::Written {
            target: w.target,
            kind: w.kind,
            refresh_failed: None,
        });
        let screen = h.screen(200, 50);
        assert!(
            screen
                .contains("done: resolve a thread on org/api-gateway#4812; the PR below is fresh"),
            "{screen}"
        );
    }

    /// NEX-200 review: a write that fails after it was sent names its PR
    /// in the header too, after the reason.
    #[test]
    fn a_failed_write_names_the_pr() {
        let mut h = loaded();
        h.press(KeyCode::Char('s'));
        prepared(&mut h, context(vec![]));
        h.press(KeyCode::Char('y'));
        let w = writes(&mut h).pop().expect("sent");
        h.app.update(&Update::WriteFailed {
            target: w.target,
            kind: w.kind,
            message: "github.com returned an error: Head branch was modified".into(),
            unknown: false,
            refresh_failed: None,
        });
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("Head branch was modified (org/api-gateway#4812)"),
            "{screen}"
        );
    }

    /// NEX-200: a resolve moves its thread below the open ones. The marker
    /// goes with the thread, so the next `s` acts on the thread the user
    /// just changed; the dialog names it by file and line.
    #[test]
    fn the_marker_stays_on_its_thread_after_a_resolve() {
        let two_open = |second_resolved: bool| {
            let mut v = seen("0123456789abcdef");
            let d = v.detail.as_mut().unwrap();
            let mut th = d.threads[0].clone();
            th.node_id = "T_3".into();
            th.path = "src/cache.rs".into();
            th.line = Some(7);
            th.is_resolved = second_resolved;
            d.threads.push(th);
            d.threads_total = 3;
            v
        };
        let mut h = opened_with(two_open(false));
        let _ = commands_of(&mut h);
        // Open threads first: T_1, T_3, then the resolved T_2.
        h.press(KeyCode::Char('n'));
        h.press(KeyCode::Char('s'));
        prepared(&mut h, context(vec![]));
        let screen = h.screen(200, 50);
        assert!(screen.contains("thread at src/cache.rs:7"), "{screen}");
        h.press(KeyCode::Char('y'));
        let w = writes(&mut h).pop().expect("sent");
        assert_eq!(w.target.thread.as_deref(), Some("T_3"));
        // The PR read after the write: T_3 is resolved and now last.
        h.app.update(&Update::Pr(Box::new(two_open(true))));
        h.app.update(&Update::Written {
            target: w.target,
            kind: w.kind,
            refresh_failed: None,
        });
        h.press(KeyCode::Char('s'));
        let target = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Prepare { target, kind } => Some((target, kind)),
                _ => None,
            })
            .expect("a prepare");
        assert_eq!(target.0.thread.as_deref(), Some("T_3"));
        assert_eq!(target.1, WriteKind::Unresolve);
    }

    /// NEX-200 review: a thread the user never chose does not hold the
    /// marker. Another reviewer resolves the first thread while the user
    /// reads the description: the next read keeps the view where it is,
    /// and the marker stays on the first open thread, not on the resolved
    /// one.
    #[test]
    fn a_default_choice_never_follows_a_thread_away() {
        let with = |first_resolved: bool| {
            let mut v = seen("0123456789abcdef");
            let d = v.detail.as_mut().unwrap();
            let mut th = d.threads[0].clone();
            th.node_id = "T_3".into();
            th.path = "src/cache.rs".into();
            th.line = Some(7);
            d.threads.push(th);
            d.threads[0].is_resolved = first_resolved;
            d.threads_total = 3;
            v
        };
        let mut h = opened_with(with(false));
        let _ = commands_of(&mut h);
        let before = h.screen(80, 24);
        assert!(before.contains("Fix token refresh race"), "{before}");
        h.app.update(&Update::Pr(Box::new(with(true))));
        let after = h.screen(80, 24);
        assert!(after.contains("Fix token refresh race"), "{after}");
        h.press(KeyCode::Char('s'));
        let (target, kind) = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Prepare { target, kind } => Some((target, kind)),
                _ => None,
            })
            .expect("a prepare");
        assert_eq!(target.thread.as_deref(), Some("T_3"));
        assert_eq!(kind, WriteKind::Resolve);
    }

    /// NEX-154: `v` draws its dialog in the next frame, from what the view
    /// shows, while the head is checked. `y` sends nothing until the check
    /// answers, and says why.
    #[test]
    fn a_write_dialog_opens_at_once_and_y_waits_for_the_check() {
        let mut h = loaded();
        h.press(KeyCode::Char('v'));
        let target = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Prepare { target, .. } => Some(target),
                _ => None,
            })
            .expect("a prepare");
        assert!(h.app.dialog_open());
        let screen = h.screen(80, 24);
        assert!(screen.contains("Approve org/api-gateway#4812"), "{screen}");
        assert!(screen.contains("head commit 0123456789ab"), "{screen}");
        assert!(screen.contains("checking the head on GitHub"), "{screen}");
        h.press(KeyCode::Char('y'));
        assert!(writes(&mut h).is_empty(), "y sent before the check");
        assert!(h.app.dialog_open());
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("y waits until the head is checked"),
            "{screen}"
        );
        // The check answers: now `y` sends, once.
        h.app.update(&Update::Prepared {
            target,
            kind: WriteKind::Approve,
            context: context(vec![]),
        });
        h.press(KeyCode::Char('y'));
        let sent = writes(&mut h);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].context.head_oid, "0123456789abcdef");
    }

    /// NEX-154: new commits since the user looked: the dialog says so, and
    /// nothing can be sent from it. A refusal (your own PR) replaces the
    /// dialog's text too.
    #[test]
    fn a_moved_head_or_a_refusal_sends_nothing() {
        let mut h = loaded();
        h.press(KeyCode::Char('v'));
        let target = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Prepare { target, .. } => Some(target),
                _ => None,
            })
            .expect("a prepare");
        let mut moved = context(vec![]);
        moved.head_oid = "fedcba9876543210".into();
        h.app.update(&Update::Prepared {
            target: target.clone(),
            kind: WriteKind::Approve,
            context: moved,
        });
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("The PR has new commits since you looked"),
            "{screen}"
        );
        assert!(screen.contains("fedcba987654"), "{screen}");
        for key in ['y', 'Y'] {
            h.press(KeyCode::Char(key));
        }
        assert!(writes(&mut h).is_empty(), "sent on a moved head");
        assert!(h.app.dialog_open());
        h.press(KeyCode::Esc);
        assert!(!h.app.dialog_open());

        h.press(KeyCode::Char('v'));
        let target = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Prepare { target, .. } => Some(target),
                _ => None,
            })
            .expect("a prepare");
        h.app.update(&Update::WriteFailed {
            target,
            kind: WriteKind::Approve,
            message: "you cannot approve your own pull request".into(),
            unknown: false,
            refresh_failed: None,
        });
        assert!(h.app.dialog_open());
        let screen = h.screen(80, 24);
        assert!(screen.contains("you cannot approve your own"), "{screen}");
        assert!(!screen.contains("checking the head"), "{screen}");
        h.press(KeyCode::Char('y'));
        assert!(writes(&mut h).is_empty());
        insta::assert_snapshot!("write_refused_80x24", h.screen(80, 24));
    }

    #[test]
    fn write_checking_80x24() {
        let mut h = loaded();
        h.press(KeyCode::Char('v'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn write_checking_200x50() {
        let mut h = loaded();
        h.press(KeyCode::Char('v'));
        insta::assert_snapshot!(h.screen(200, 50));
    }

    #[test]
    fn write_checking_ascii_80x24() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app
            .update(&Update::Pr(Box::new(seen("0123456789abcdef"))));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('y'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// NEX-73: a notice that comes from a key, not an update, shows at
    /// once, although the view caches its rows.
    #[test]
    fn a_notice_from_a_key_shows_at_once() {
        let mut h = loaded();
        let _ = h.screen(120, 40);
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Esc);
        let screen = h.screen(120, 40);
        assert!(screen.contains("cancelled; nothing was sent"), "{screen}");
    }

    /// A write that the other account prepared never continues.
    #[test]
    fn an_account_switch_ends_a_write() {
        let mut h = loaded();
        h.press(KeyCode::Char('v'));
        prepared(&mut h, context(vec![]));
        h.app.update(&Update::Account {
            label: "other@github.com".into(),
            previous: Some("torben@github.com".into()),
        });
        assert!(!h.app.dialog_open());
        h.press(KeyCode::Char('y'));
        assert!(writes(&mut h).is_empty());
    }

    /// NEX-105: after a write, the PR is "fresh" only when it was fetched
    /// again; else the notice says why and that the PR is old.
    #[test]
    fn a_failed_refresh_after_a_write_is_not_called_fresh() {
        let mut h = loaded();
        h.press(KeyCode::Char('s'));
        prepared(&mut h, context(vec![]));
        h.press(KeyCode::Char('y'));
        let w = writes(&mut h).pop().expect("sent");
        h.app.update(&Update::Written {
            target: w.target,
            kind: w.kind,
            refresh_failed: Some("cannot reach github.com: timed out".into()),
        });
        let screen = h.screen(240, 50);
        assert!(!screen.contains("is fresh"), "{screen}");
        assert!(
            screen.contains("fetching the PR again failed (cannot reach github.com: timed out)"),
            "{screen}"
        );
        assert!(screen.contains("from before the write"), "{screen}");
    }

    /// Fill the session's queue as a busy session would. `Active` is a
    /// hint the app never keeps (NEX-145), so each one fills a place.
    fn fill(h: &mut Harness) {
        for _ in 0..16 {
            h.app
                .handle_action(ngt_tui::action::Action::Send(Command::Active));
        }
    }

    /// NEX-105: a confirmed write the session's full queue refused was
    /// never sent: the flow ends and says so, and the next write works.
    #[test]
    fn a_write_a_full_queue_refuses_ends_the_flow() {
        let mut h = loaded();
        h.press(KeyCode::Char('s'));
        prepared(&mut h, context(vec![]));
        fill(&mut h);
        h.press(KeyCode::Char('y'));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("ngt is busy; nothing was sent, try again"),
            "{screen}"
        );
        assert!(writes(&mut h).is_empty());
        h.press(KeyCode::Char('s'));
        assert_eq!(prepared(&mut h, context(vec![])), WriteKind::Resolve);

        // At prepare too.
        h.press(KeyCode::Esc);
        let _ = commands_of(&mut h);
        fill(&mut h);
        h.press(KeyCode::Char('s'));
        assert!(h.screen(200, 50).contains("ngt is busy; nothing was sent"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('s'));
        assert_eq!(prepared(&mut h, context(vec![])), WriteKind::Resolve);
    }

    /// NEX-105: a session that has stopped takes no write; the flow ends.
    #[test]
    fn a_write_to_a_stopped_session_ends_the_flow() {
        let Harness { app, commands } = loaded();
        drop(commands);
        let (_tx, commands) = mpsc::channel(1);
        let mut h = Harness { app, commands };
        h.press(KeyCode::Char('s'));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("the session has stopped; nothing was sent"),
            "{screen}"
        );
        assert!(!h.screen(200, 50).contains("another write"));
        h.press(KeyCode::Char('s'));
        assert!(
            !h.screen(200, 50)
                .contains("another write is still on its way"),
            "no busy state is left"
        );
    }
}

mod since_review {
    use super::*;
    use ngt_core::review::{CommitLine, FileChange, FileChangeKind, ReviewedAt, SinceReview};

    const REVIEWED: &str = "e1e28e4fbeb92c8201c578cc3cb00877c4d0fad7";
    const HEAD: &str = "3f7d57f23ba50c5c93879881cfeb27835e4934b6";

    /// The PR with a detail, reviewed by the viewer 3 hours ago on
    /// `REVIEWED`, with `head` as its head.
    fn reviewed(head: &str, since: Option<SinceReview>) -> PrView {
        let mut v = with_detail(MIN);
        let d = v.summary.details.as_mut().unwrap();
        d.head_sha = Some(head.into());
        d.my_review = Some(Some(ReviewedAt {
            commit_oid: REVIEWED.into(),
            submitted_at_ms: NOW - 3 * HOUR,
        }));
        v.since_review = since;
        v
    }

    fn force_pushed() -> SinceReview {
        SinceReview {
            reviewed: ReviewedAt {
                commit_oid: REVIEWED.into(),
                submitted_at_ms: NOW - 3 * HOUR,
            },
            head_oid: HEAD.into(),
            new_commits: None,
            force_pushes: 2,
            reviewed_found: true,
            files: vec![
                FileChange {
                    path: "src/session.rs".into(),
                    kind: FileChangeKind::Modified,
                    dir: false,
                    in_pr: Some(true),
                },
                FileChange {
                    path: "src/lock".into(),
                    kind: FileChangeKind::Added,
                    dir: true,
                    in_pr: Some(false),
                },
            ],
            files_complete: true,
        }
    }

    /// NEX-231: a force push is a fact worth a look: magenta, not yellow.
    #[test]
    fn a_force_push_since_review_is_notable() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Enter);
        h.app
            .update(&Update::Pr(Box::new(reviewed(HEAD, Some(force_pushed())))));
        assert_eq!(colour_of(&h, "force-pushed 2 times"), 'm');
    }

    #[test]
    fn force_pushed_since_review_80x24() {
        insta::assert_snapshot!(opened_with(reviewed(HEAD, Some(force_pushed()))).screen(80, 24));
    }

    #[test]
    fn new_commits_since_review_200x50() {
        let mut s = force_pushed();
        s.force_pushes = 0;
        s.new_commits = Some(vec![
            CommitLine {
                oid: "a1b2c3d4".into(),
                headline: "Move the lock out of the await".into(),
            },
            CommitLine {
                oid: "b2c3d4e5".into(),
                headline: "Add a test for two expiries".into(),
            },
        ]);
        insta::assert_snapshot!(opened_with(reviewed(HEAD, Some(s))).screen(200, 50));
    }

    #[test]
    fn since_review_ascii_80x24() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app
            .update(&Update::Pr(Box::new(reviewed(HEAD, Some(force_pushed())))));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// Reviewed on the head: nothing new, and nothing loads.
    #[test]
    fn a_review_of_the_head_says_no_new_commits() {
        let screen = opened_with(reviewed(REVIEWED, None)).screen(200, 50);
        assert!(
            screen.contains("SINCE YOUR REVIEW (3h ago, on e1e28e4)"),
            "{screen}"
        );
        assert!(screen.contains("no new commits"), "{screen}");
        assert!(!screen.contains("loading what changed"), "{screen}");
    }

    /// NEX-286: the head is a section head as the others, in faint
    /// capitals, with its detail muted after it.
    #[test]
    fn the_head_is_faint_with_a_muted_detail() {
        use ngt_tui::theme::{Background, Colours};
        let t = Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(
                Some(Background::Dark),
                Some(Colours {
                    fg: [0xdc; 3],
                    bg: [0x15, 0x19, 0x1f],
                }),
            );
        let h = in_theme(t, || opened_with(reviewed(REVIEWED, None)));
        let buf = h.drawn(200, 50).buffer().clone();
        let head = "SINCE YOUR REVIEW";
        let (x, y) = (0..buf.area.height)
            .find_map(|y| {
                let line: String = (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect();
                line.find(head)
                    .map(|byte| (line[..byte].chars().count() as u16, y))
            })
            .expect("the head");
        let fg = |x: u16| buf[(x, y)].fg;
        for i in 0..head.len() as u16 {
            assert_eq!(fg(x + i), t.faint.fg.unwrap(), "the head");
        }
        let detail = x + head.len() as u16 + 1;
        assert_eq!(buf[(detail, y)].symbol(), "(");
        for i in 0..20 {
            assert_eq!(fg(detail + i), t.muted.fg.unwrap(), "the detail");
        }
    }

    /// The list marks PRs whose head moved since your review; never your own.
    #[test]
    fn the_list_marks_prs_to_review_again() {
        let mut view = normal();
        for (i, pr) in view.prs.iter_mut().enumerate().take(2) {
            let d = pr.details.get_or_insert(PrDetailsView {
                stack: Some(None),
                read_by_viewer: None,
                base_ref: None,
                head_ref: None,
                my_review: None,
                review_decision: None,
                ci_state: None,
                head_sha: None,
                fetched_at_ms: NOW,
                ci_known: true,
                ci_at_ms: NOW,
                waiting: None,
                checking_waiting: false,
                asked_at_ms: None,
                since: None,
                links: None,
                head_at_ms: Some(NOW),
                retention: ngt_core::ci::Retention::default(),
                review_known: true,
                opinions: None,
                size: None,
                mergeable: None,
                areas: None,
            });
            d.head_sha = Some(HEAD.into());
            d.my_review = Some(Some(ReviewedAt {
                commit_oid: REVIEWED.into(),
                submitted_at_ms: NOW - HOUR,
            }));
            if i == 1 {
                pr.author_login = Some("torben".into());
            }
        }
        let h = Harness::new(IconSet::Unicode).with(view);
        let screen = h.screen(200, 50);
        let marked: Vec<u64> = screen
            .lines()
            .filter(|l| l.contains("[re-review]"))
            .flat_map(numbers_on)
            .collect();
        assert_eq!(marked, [normal().prs[0].id.number], "{screen}");
    }
}

mod diff_view {
    use super::*;
    use ngt_core::diff::{FileDiff, FileStatus, PrDiff};

    fn file(path: &str, status: &str, adds: u64, dels: u64, patch: Option<&str>) -> FileDiff {
        FileDiff {
            path: path.into(),
            previous_path: None,
            status: FileStatus::parse(status),
            additions: adds,
            deletions: dels,
            patch: patch.map(str::to_owned),
            blob_oid: None,
        }
    }

    /// Every shape: a thread on a changed line, a rename, a file too large
    /// to show, a binary file, a removal.
    pub(super) fn sample() -> PrDiff {
        let mut renamed = file(
            "docs/SESSION.md",
            "renamed",
            1,
            0,
            Some("@@ -1,2 +1,3 @@\n # Sessions\n One per account.\n+Locks are held briefly."),
        );
        renamed.previous_path = Some("docs/session.md".into());
        PrDiff {
            head_oid: "3f7d57f23ba50c5c93879881cfeb27835e4934b6".into(),
            base_oid: "05e3f23fd5449f4c511d68442c76aeb9f1845322".into(),
            base_ref: None,
            files: vec![
                file(
                    "src/session.rs",
                    "modified",
                    2,
                    1,
                    Some(
                        "@@ -82,4 +82,5 @@ impl Session {\n     fn refresh(&mut self) {\n         let token = cache.get();\n-        let _guard = lock.lock();\n+        let guard = lock.lock();\n+        drop(guard);\n         if token.expired() {\n\\ No newline at end of file",
                    ),
                ),
                renamed,
                file("fixtures/big.json", "modified", 40_000, 40_000, None),
                file("assets/logo.png", "removed", 0, 0, None),
                file(
                    "src/lock.rs",
                    "added",
                    3,
                    0,
                    Some("@@ -0,0 +1,3 @@\n+pub struct Lock {\n+\tinner: Mutex<()>,\n+}"),
                ),
            ],
            files_total: 5,
            fetched_at_ms: NOW - 2 * MIN,
            blob_oids_known: true,
        }
    }

    /// The PR view with its detail, then `d` and the diff's answer.
    pub(super) fn diff_open(icons: IconSet) -> Harness {
        diff_open_with(icons, sample())
    }

    /// `diff_open` with diff `d`.
    pub(super) fn diff_open_with(icons: IconSet, d: PrDiff) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        no_pane(&mut h);
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('d'));
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id),
                _ => None,
            })
            .expect("d asks for the diff");
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(d)),
            current: true,
        });
        h
    }

    /// NEX-258: the overview rail maps the whole diff in the last column,
    /// one cell per row for an equal stretch: where the screen is, then
    /// threads, then lines added, removed or both. A diff that fits on
    /// one screen has no rail.
    fn rail_of(screen: &str) -> String {
        let lines: Vec<&str> = screen.lines().map(|l| l.trim_matches('"')).collect();
        // The two lines on top and the footer are not the diff's rows.
        lines[2..lines.len() - 1]
            .iter()
            .filter_map(|l| l.chars().last())
            .collect()
    }

    fn long_diff(icons: IconSet) -> Harness {
        let added: String = (1..=30).map(|n| format!("\n+a{n}")).collect();
        let removed: String = (1..=30).map(|n| format!("\n-r{n}")).collect();
        let mut d = sample();
        let session = d.files.remove(0);
        d.files = vec![
            file(
                "src/new.rs",
                "added",
                30,
                0,
                Some(&format!("@@ -0,0 +1,30 @@{added}")),
            ),
            file(
                "src/old.rs",
                "removed",
                0,
                30,
                Some(&format!("@@ -1,30 +0,0 @@{removed}")),
            ),
            session,
        ];
        d.files_total = 3;
        diff_open_with(icons, d)
    }

    #[test]
    fn the_rail_maps_the_whole_diff() {
        let mut h = long_diff(IconSet::Unicode);
        let rail = rail_of(&h.screen(80, 24));
        assert_eq!(rail, "┃┃┃┃┃┃+++~−−−−−−−−−~◉", "{rail}");
        h.press(KeyCode::Char('G'));
        let rail = rail_of(&h.screen(80, 24));
        assert_eq!(rail, "+++++++++~−−−−−┃┃┃┃┃┃", "{rail}");
        let ascii = rail_of(&long_diff(IconSet::Ascii).screen(80, 24));
        assert_eq!(ascii, "######+++~---------~*", "{ascii}");
        let fits = rail_of(&diff_open(IconSet::Unicode).screen(80, 40));
        assert!(fits.chars().all(|c| c == ' ' || c == '─'), "{fits:?}");
    }

    /// NEX-205: `n` goes to the open thread and Enter unfolds it under its
    /// line: each comment's author and age, then its text.
    fn thread_open(icons: IconSet) -> Harness {
        let mut h = diff_open(icons);
        h.press(KeyCode::Char('n'));
        h.press(KeyCode::Enter);
        h
    }

    #[test]
    fn diff_thread_open_80x24() {
        let screen = thread_open(IconSet::Unicode).screen(80, 24);
        assert!(screen.contains("▾ ◉ lena-s"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn diff_thread_open_200x50() {
        insta::assert_snapshot!(thread_open(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn diff_thread_open_ascii_80x24() {
        insta::assert_snapshot!(thread_open(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-243: the open thread starts with a suggestion that holds
    /// hidden characters; `n` and Enter unfold it in the diff.
    fn suggestion_thread_open(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(with_suggestion())));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('d'));
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id),
                _ => None,
            })
            .expect("d asks for the diff");
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(sample())),
            current: true,
        });
        h.press(KeyCode::Char('n'));
        h.press(KeyCode::Enter);
        h
    }

    /// NEX-243: the unfolded thread says what the suggestion holds and
    /// marks its two lines, as the PR view does.
    #[test]
    fn diff_thread_suggestion_hidden_80x24() {
        let screen = suggestion_thread_open(IconSet::Unicode).screen(80, 24);
        assert!(
            screen.contains("◌ suggestion holds 4 hidden characters"),
            "{screen}"
        );
        assert!(
            screen.contains("◌     let _guard = lock.lock();"),
            "{screen}"
        );
        assert!(screen.contains("◌     let ok = \" eurt\";"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn diff_thread_suggestion_hidden_ascii() {
        let screen = suggestion_thread_open(IconSet::Ascii).screen(80, 24);
        assert!(
            screen.contains("% suggestion holds 4 hidden characters"),
            "{screen}"
        );
        assert_eq!(screen.matches("%     let ").count(), 2, "{screen}");
    }

    /// NEX-205: a fresh detail of the PR (the 60 s refresh) with a new
    /// reply keeps the unfolded thread open, by its ID, and shows the
    /// reply.
    #[test]
    fn a_fresh_detail_keeps_a_thread_open() {
        let mut h = thread_open(IconSet::Unicode);
        let mut fresh = with_detail(MIN);
        let thread = &mut fresh.detail.as_mut().unwrap().threads[0];
        let mut reply = thread.comments[0].clone();
        reply.db_id += 100;
        reply.body = "Moved in the next push.".into();
        thread.comments.push(reply);
        thread.comments_total += 1;
        h.app.update(&Update::Pr(Box::new(fresh)));
        let screen = h.screen(80, 24);
        assert!(screen.contains("· 2 replies"), "{screen}");
        assert!(
            screen.contains("Moved in the next push."),
            "still open: {screen}"
        );
    }

    /// NEX-169: Esc from the diff back to its PR tells the session the
    /// diff left, so its queued colour jobs stop holding the user lane.
    /// The PR stays open: no `Close`.
    #[test]
    fn leaving_the_diff_drops_its_colour_jobs() {
        let mut h = diff_open(IconSet::Unicode);
        let id = with_detail(MIN).summary.id;
        let _ = commands_of(&mut h);
        h.press(KeyCode::Esc);
        let sent = commands_of(&mut h);
        assert!(sent.contains(&Command::DiffLeft(id)), "{sent:?}");
        assert!(!sent.contains(&Command::Close), "{sent:?}");
    }

    /// NEX-169 review: colour the session dropped when the diff left is
    /// asked for again when `]` brings the diff back, at once; the stored
    /// diff that comes after keeps that request (NEX-258).
    #[test]
    fn a_diff_brought_back_asks_for_its_colour_again() {
        let mut h = open_with(IconSet::Unicode, true, changed_in_place());
        let first = colour_requests(&mut h);
        assert!(!first.is_empty(), "the diff asked for colour");
        h.press(KeyCode::Esc);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char(']'));
        let sent = commands_of(&mut h);
        let id = sent
            .iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id.clone()),
                _ => None,
            })
            .expect("] reads the diff again");
        let again: Vec<(PrId, Vec<String>)> = sent
            .into_iter()
            .filter_map(|c| match c {
                Command::Colour { id, paths, .. } => Some((id, paths)),
                _ => None,
            })
            .collect();
        assert_eq!(again, first, "asked again as the diff came back");
        // The same rows again (NEX-258): the request on its way stands,
        // and is not sent twice.
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(changed_in_place())),
            current: true,
        });
        let _ = h.screen(120, 30);
        assert_eq!(colour_requests(&mut h), []);
    }

    /// A diff with one line changed in place: its changed words pair.
    fn changed_in_place() -> PrDiff {
        PrDiff {
            files: vec![file(
                "src/config.rs",
                "modified",
                1,
                1,
                Some(
                    "@@ -10,3 +10,3 @@ fn load() {\n     let path = dir.join(\"config.toml\");\n-    let text = read(&path, 4096)?;\n+    let text = read_to_string(&path)?;\n     parse(&text)",
                ),
            )],
            files_total: 1,
            ..sample()
        }
    }

    /// The screen with reverse-video cells in brackets: text snapshots
    /// cannot show styles otherwise.
    pub(super) fn marked(h: &Harness, w: u16, rows: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, rows)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..rows {
            let mut on = false;
            for x in 0..w {
                let cell = &buf[(x, y)];
                let rev = cell.modifier.contains(ratatui::style::Modifier::REVERSED);
                if rev != on {
                    out.push(if rev { '[' } else { ']' });
                    on = rev;
                }
                out.push_str(cell.symbol());
            }
            if on {
                out.push(']');
            }
            out.push('\n');
        }
        out
    }

    fn open_with(icons: IconSet, color: bool, diff: PrDiff) -> Harness {
        open_themed(Theme::new(icons, color), diff)
    }

    /// The account's choice to hide the diff's files pane (NEX-258): the
    /// tests of the diff's own rows draw it on its own. The pane's tests
    /// (`files_pane`) start without it.
    pub(super) fn no_pane(h: &mut Harness) {
        h.app.update(&Update::Prefs(ngt_core::prefs::Prefs {
            hide_diff_files: true,
            ..Default::default()
        }));
    }

    /// The diff, drawn with `theme`, its files pane hidden.
    fn open_themed(theme: Theme, diff: PrDiff) -> Harness {
        open_pane(theme, diff, false)
    }

    /// The diff, drawn with `theme`; the files pane shows from 140
    /// columns when `pane` (the default for an account).
    fn open_pane(theme: Theme, diff: PrDiff, pane: bool) -> Harness {
        let mut h = Harness::themed(theme).with(normal());
        if !pane {
            no_pane(&mut h);
        }
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('d'));
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id),
                _ => None,
            })
            .expect("d asks for the diff");
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(diff)),
            current: true,
        });
        h
    }

    /// NEX-47: the changed words of a line changed in place show in
    /// reverse video, without colour, with colour and in ascii; the rest
    /// of the line, and lines without a partner, stay plain.
    #[test]
    fn changed_words_show_in_reverse_video() {
        for (icons, color) in [
            (IconSet::Unicode, false),
            (IconSet::Unicode, true),
            (IconSet::Ascii, false),
        ] {
            let screen = marked(&open_with(icons, color, changed_in_place()), 80, 24);
            assert!(
                screen.contains("- [read](&path[, 4096])?;")
                    || screen.contains("-     let text = [read](&path[, 4096])?;"),
                "{icons:?} {color}\n{screen}"
            );
            assert!(
                screen.contains("let text = [read_to_string](&path)?;"),
                "{screen}"
            );
            assert!(!screen.contains("[let"), "unchanged words stay plain");
        }
        // The sample's 1-to-2 change pairs by likeness (NEX-155): only the
        // renamed binding is reversed, and the added `drop` line is not.
        let screen = marked(&open_with(IconSet::Unicode, false, sample()), 120, 34);
        assert!(screen.contains("let [_guard] = lock.lock();"), "{screen}");
        assert!(screen.contains("let [guard] = lock.lock();"), "{screen}");
        assert!(screen.contains("        drop(guard);"), "{screen}");
        // Between the header and the footer, whose `]/[` is a key.
        let lines: Vec<&str> = screen.lines().collect();
        let body: String = lines[1..lines.len() - 2].concat();
        assert_eq!(body.matches('[').count(), 2, "{screen}");
    }

    /// The screen with a row of colour letters under each row: one per
    /// cell (`.` the terminal's own colour, `r` red, `R` light red, …).
    pub(super) fn painted(h: &Harness, w: u16, rows: u16) -> String {
        use ratatui::style::Color;
        let mut terminal = Terminal::new(TestBackend::new(w, rows)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..rows {
            let mut text = String::new();
            let mut marks = String::new();
            for x in 0..w {
                let cell = &buf[(x, y)];
                text.push_str(cell.symbol());
                marks.push(match cell.fg {
                    Color::Reset => '.',
                    Color::Black => 'k',
                    Color::Red => 'r',
                    Color::Green => 'g',
                    Color::Yellow => 'y',
                    Color::Blue => 'b',
                    Color::Magenta => 'm',
                    Color::Cyan => 'c',
                    Color::Gray => 'w',
                    Color::DarkGray => 'K',
                    Color::LightRed => 'R',
                    Color::LightGreen => 'G',
                    Color::LightYellow => 'Y',
                    Color::LightBlue => 'B',
                    Color::LightMagenta => 'M',
                    Color::LightCyan => 'C',
                    Color::White => 'W',
                    _ => '*',
                });
            }
            out.push_str(text.trim_end());
            out.push('\n');
            if !marks.trim_end_matches('.').is_empty() {
                out.push_str(marks.trim_end_matches('.'));
                out.push('\n');
            }
        }
        out
    }

    /// `changed_in_place`'s file at the head: the hunk starts at line 10.
    const CONFIG_RS: &str = "use std::path::Path;\n\n/// Reads the config.\n///\n/// It fails when the file\n/// is missing.\nfn load(dir: &Path) -> Result<Config> {\n    // Next to the binary.\n    let _ = 0;\n    let path = dir.join(\"config.toml\");\n    let text = read_to_string(&path)?;\n    parse(&text)\n}\n";

    fn colour_requests(h: &mut Harness) -> Vec<(PrId, Vec<String>)> {
        commands_of(h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Colour { id, paths, .. } => Some((id, paths)),
                _ => None,
            })
            .collect()
    }

    /// The colours the session would send for `changed_in_place`.
    fn config_colours(id: &PrId, head: &str) -> Update {
        let patch = changed_in_place().files[0].patch.clone().unwrap();
        let hunks = ngt_core::diff::parse_patch(&patch).unwrap();
        let lines = ngt_core::syntax::colour_file("src/config.rs", &hunks, Some(CONFIG_RS))
            .unwrap()
            .unwrap();
        Update::Colours {
            id: id.clone(),
            head_oid: head.into(),
            files: vec![("src/config.rs".into(), lines)],
        }
    }

    /// The diff of `changed_in_place` in `theme`, its code coloured: for
    /// the shots (NEX-306).
    pub(super) fn code_coloured(theme: Theme) -> Harness {
        let mut h = open_themed(theme, changed_in_place());
        let (id, _) = colour_requests(&mut h).remove(0);
        h.dwelt(100, 24);
        h.app
            .update(&config_colours(&id, &changed_in_place().head_oid));
        h
    }

    /// NEX-72: with colour, the diff asks for the files on screen once;
    /// their lines take the syntax colours, the signs keep green and red,
    /// and changed words stay in reverse video.
    #[test]
    fn syntax_colour_paints_the_lines_and_keeps_the_signs() {
        let mut h = open_with(IconSet::Unicode, true, changed_in_place());
        let asked = colour_requests(&mut h);
        assert_eq!(asked.len(), 1);
        let (id, paths) = &asked[0];
        assert_eq!(paths, &["src/config.rs"]);
        // The hunks on screen stay long enough to be seen (NEX-258,
        // NEX-295).
        h.dwelt(80, 12);
        let before = painted(&h, 80, 12);
        h.app.update(&config_colours(id, &"9".repeat(40)));
        assert_eq!(painted(&h, 80, 12), before, "colours of another head");
        h.app
            .update(&config_colours(id, &changed_in_place().head_oid));
        let after = painted(&h, 80, 12);
        assert_ne!(after, before);
        insta::assert_snapshot!("syntax_colour_80x12", after);
        let screen = marked(&h, 80, 24);
        assert!(screen.contains("[read_to_string]"), "{screen}");
        // Scrolling asks for nothing new: the only file was asked.
        h.press(KeyCode::Char('j'));
        assert!(colour_requests(&mut h).is_empty());
    }

    /// NEX-85: the colour-blind palette draws added lines blue; removed
    /// lines stay red.
    #[test]
    fn the_colorblind_palette_draws_added_lines_blue() {
        let theme = Theme::new(IconSet::Unicode, true).palette(Palette::Colorblind);
        let shot = painted(&open_themed(theme, changed_in_place()), 80, 12);
        let default = painted(
            &open_with(IconSet::Unicode, true, changed_in_place()),
            80,
            12,
        );
        assert_ne!(shot, default);
        insta::assert_snapshot!("colorblind_diff_80x12", shot);
    }

    /// Without colour (NO_COLOR) and in ascii, nothing is asked and
    /// nothing changes. A failed read says so; the lines stay as they are.
    #[test]
    fn no_colour_asks_nothing_and_a_failure_says_so() {
        // The PR the diff shows, from a view that asks.
        let id = colour_requests(&mut open_with(IconSet::Unicode, true, changed_in_place()))
            .remove(0)
            .0;
        for (icons, color) in [(IconSet::Unicode, false), (IconSet::Ascii, true)] {
            let mut h = open_with(icons, color, changed_in_place());
            assert!(colour_requests(&mut h).is_empty(), "{icons:?} {color}");
            // The hunks on screen stay long enough to be seen (NEX-258,
            // NEX-295).
            h.dwelt(80, 12);
            let before = painted(&h, 80, 12);
            h.app
                .update(&config_colours(&id, &changed_in_place().head_oid));
            assert_eq!(painted(&h, 80, 12), before, "{icons:?} {color}");
        }
        let mut h = open_with(IconSet::Unicode, true, changed_in_place());
        // The hunks on screen stay long enough to be seen (NEX-258,
        // NEX-295).
        h.dwelt(80, 12);
        let before = painted(&h, 80, 12);
        h.app.update(&Update::ColoursFailed {
            id,
            message: "rate limited by github.com; retry in 60 s".into(),
        });
        let after = painted(&h, 200, 12);
        assert!(
            after.contains("no syntax colour: rate limited by github.com"),
            "{after}"
        );
        // Only the header changed.
        let rows = |s: &str| {
            s.lines()
                .skip_while(|l| !l.contains("src/config.rs"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&painted(&h, 80, 12)), rows(&before));
    }

    /// A Go file at the head (NEX-155): comments, strings, and a block of
    /// two removed lines against three added ones.
    const BROWSE_GO: &str = "package extension\n\nimport (\n\t\"fmt\"\n\t\"strings\"\n)\n\n// NewCmdBrowse shows the extension browser.\nfunc NewCmdBrowse(width int) string {\n\t// Narrow terminals use one column.\n\tif width < 100 {\n\t\treturn fmt.Sprintf(\"narrow: %d columns\", width)\n\t}\n\treturn strings.Repeat(\"-\", width)\n}\n";
    const BROWSE_GO_PATCH: &str = "@@ -7,8 +7,9 @@ import (\n \n // NewCmdBrowse shows the extension browser.\n func NewCmdBrowse(width int) string {\n-\tif width < 80 {\n-\t\treturn fmt.Sprintf(\"narrow: %d\", width)\n+\t// Narrow terminals use one column.\n+\tif width < 100 {\n+\t\treturn fmt.Sprintf(\"narrow: %d columns\", width)\n \t}\n \treturn strings.Repeat(\"-\", width)\n }";

    /// A Rust file at the head (NEX-155): the hunk starts inside a block
    /// comment; one removed line against two added ones, and one changed
    /// in place.
    const BLOCK_RS: &str = "use ratatui::buffer::Buffer;\nuse ratatui::layout::{Margin, Rect};\n\n/* Blocks draw a border\n   and a title. */\nimpl Widget for Block<'_> {\n    fn render(self, area: Rect, buf: &mut Buffer) {\n        // Draw the border first.\n        let inner = self.inner(area);\n        buf.set_string(inner.x, inner.y, \"title\", Style::new());\n        self.render_title(area, buf);\n    }\n}\n\nimpl Block<'_> {\n    /// The area inside the border.\n    pub fn inner(&self, area: Rect) -> Rect {\n        area.inner(Margin::new(2, 1))\n    }\n}\n";
    const BLOCK_RS_PATCH: &str = "@@ -5,14 +5,16 @@\n    and a title. */\n impl Widget for Block<'_> {\n     fn render(self, area: Rect, buf: &mut Buffer) {\n+        // Draw the border first.\n         let inner = self.inner(area);\n-        buf.set_string(inner.x, inner.y, \"name\", Style::default());\n+        buf.set_string(inner.x, inner.y, \"title\", Style::new());\n+        self.render_title(area, buf);\n     }\n }\n \n impl Block<'_> {\n     /// The area inside the border.\n     pub fn inner(&self, area: Rect) -> Rect {\n-        area.inner(Margin::new(1, 1))\n+        area.inner(Margin::new(2, 1))\n     }\n }";

    /// One file's diff with colour on, before its syntax colour arrives.
    fn one_file(path: &str, patch: &str) -> Harness {
        let d = PrDiff {
            files: vec![file(path, "modified", 3, 2, Some(patch))],
            files_total: 1,
            ..sample()
        };
        open_with(IconSet::Unicode, true, d)
    }

    /// The syntax colour of `path` arrives, as the session sends it: a
    /// file that stays plain sends nothing.
    fn colour_arrives(h: &mut Harness, path: &str, patch: &str, text: &str) {
        let (id, _) = colour_requests(h).remove(0);
        let hunks = ngt_core::diff::parse_patch(patch).unwrap();
        let files = ngt_core::syntax::colour_file(path, &hunks, Some(text))
            .unwrap()
            .map(|lines| (path.to_owned(), lines))
            .into_iter()
            .collect();
        h.app.update(&Update::Colours {
            id,
            head_oid: sample().head_oid,
            files,
        });
    }

    fn coloured(path: &str, patch: &str, text: &str) -> Harness {
        let mut h = one_file(path, patch);
        colour_arrives(&mut h, path, patch, text);
        h
    }

    /// Each cell of the screen: its text, colour and reverse video.
    fn cells(h: &Harness, w: u16, rows: u16) -> Vec<Vec<(String, ratatui::style::Color, bool)>> {
        let mut terminal = Terminal::new(TestBackend::new(w, rows)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        (0..rows)
            .map(|y| {
                (0..w)
                    .map(|x| {
                        let c = &buf[(x, y)];
                        let rev = c.modifier.contains(ratatui::style::Modifier::REVERSED);
                        (c.symbol().to_owned(), c.fg, rev)
                    })
                    .collect()
            })
            .collect()
    }

    /// NEX-155: a changed line is marked outside its code: its line
    /// numbers and sign take the line's colour. The code never takes the
    /// diff's red or green, nor the hunk header's colour, except for the
    /// changed words, which are reversed in the line's own colour.
    #[test]
    fn code_never_takes_the_diff_colours() {
        use ratatui::style::Color;
        let diff_colours = [Color::Red, Color::Green, Color::LightRed, Color::LightGreen];
        for (path, patch, text, lines) in [
            ("pkg/browse.go", BROWSE_GO_PATCH, BROWSE_GO, 5),
            ("src/block.rs", BLOCK_RS_PATCH, BLOCK_RS, 6),
        ] {
            let screen = cells(&coloured(path, patch, text), 120, 30);
            // Line numbers are two digits wide: after the hunk rail
            // (NEX-295) and the mark, the sign sits in column 8 and the
            // code starts in column 10.
            // The hunk's colour (`Theme::hunk`), on its section or `@@`.
            let hunk = Color::Cyan;
            let mut changed = 0;
            for row in &screen {
                let sign = row[8].0.as_str();
                let line = match sign {
                    "-" => Color::Red,
                    "+" => Color::Green,
                    _ => continue,
                };
                let digit = |x: usize| row[x].0.chars().all(|c| c.is_ascii_digit());
                if !(digit(3) || digit(6)) {
                    continue;
                }
                changed += 1;
                let text: String = row.iter().map(|c| c.0.as_str()).collect();
                for (x, (s, fg, _)) in row[2..9].iter().enumerate() {
                    if s != " " {
                        assert_eq!(*fg, line, "{path}: number or sign at {x}: {text}");
                    }
                }
                for (s, fg, rev) in &row[10..] {
                    if *rev {
                        assert_eq!(*fg, line, "{path}: changed word {s:?}: {text}");
                    } else {
                        assert!(
                            !diff_colours.contains(fg),
                            "{path}: {s:?} in {fg:?}: {text}"
                        );
                        assert_ne!(*fg, hunk, "{path}: {s:?} in the hunk colour: {text}");
                    }
                }
            }
            assert_eq!(changed, lines, "{path}: every changed line was checked");
        }
    }

    /// NEX-61: each cell's text, background and reverse video.
    fn backgrounds(
        h: &Harness,
        w: u16,
        rows: u16,
    ) -> Vec<Vec<(String, ratatui::style::Color, bool)>> {
        let mut terminal = Terminal::new(TestBackend::new(w, rows)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        (0..rows)
            .map(|y| {
                (0..w)
                    .map(|x| {
                        let c = &buf[(x, y)];
                        let rev = c.modifier.contains(ratatui::style::Modifier::REVERSED);
                        (c.symbol().to_owned(), c.bg, rev)
                    })
                    .collect()
            })
            .collect()
    }

    /// NEX-61: with 24-bit colour and a known background, a changed
    /// line's code sits on its tint to the row's end, and its changed
    /// words on a stronger tint, not in reverse video. Context lines,
    /// signs and numbers get none. The colour-blind palette tints added
    /// lines blue. With the background unknown, or without 24-bit colour,
    /// the diff looks as before: no tint, changed words reversed.
    #[test]
    fn changed_lines_take_a_tint_only_when_the_background_is_known() {
        use ngt_tui::theme::Background;
        use ratatui::style::Color;
        let rgb = |v: u32| Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        let d = PrDiff {
            files: vec![file(
                "pkg/browse.go",
                "modified",
                3,
                2,
                Some(BROWSE_GO_PATCH),
            )],
            files_total: 1,
            ..sample()
        };
        let look = |background: Option<Background>, truecolor: bool, palette: Palette| {
            let t = Theme::new(IconSet::Unicode, true)
                .palette(palette)
                .truecolor(truecolor)
                .with_background(background, None);
            backgrounds(&open_themed(t, d.clone()), 120, 30)
        };
        let text =
            |row: &[(String, Color, bool)]| row.iter().map(|c| c.0.as_str()).collect::<String>();
        let row = |screen: &[Vec<(String, Color, bool)>], has: &str| {
            screen
                .iter()
                .find(|r| text(r).contains(has))
                .unwrap_or_else(|| panic!("no row with {has:?}"))
                .clone()
        };
        // The cell where `has` starts in the row, then `at` cells on.
        let cell = |row: &[(String, Color, bool)], has: &str, at: usize| {
            let x = text(row).find(has).unwrap();
            row[text(row)[..x].chars().count() + at].clone()
        };
        for (background, palette, added, added_word, removed, removed_word) in [
            (
                Background::Dark,
                Palette::Default,
                0x12261e,
                0x1a4a29,
                0x25181c,
                0x6b2b2b,
            ),
            (
                Background::Light,
                Palette::Default,
                0xdafbe1,
                0xaceebb,
                0xffebe9,
                0xffcecb,
            ),
            (
                Background::Dark,
                Palette::Colorblind,
                0x132339,
                0x1e4273,
                0x25181c,
                0x6b2b2b,
            ),
            (
                Background::Light,
                Palette::Colorblind,
                0xddf4ff,
                0xb6e3ff,
                0xffebe9,
                0xffcecb,
            ),
        ] {
            let what = format!("{background:?} {palette:?}");
            let screen = look(Some(background), true, palette);
            let old = row(&screen, "if width < 80 {");
            let new = row(&screen, "if width < 100 {");
            assert_eq!(cell(&old, "if width", 0).1, rgb(removed), "{what}");
            assert_eq!(
                cell(&old, "80", 0).1,
                rgb(removed_word),
                "{what}: changed word"
            );
            assert!(!cell(&old, "80", 0).2, "{what}: no reverse video");
            assert_eq!(
                old.last().unwrap().1,
                rgb(removed),
                "{what}: to the row's end"
            );
            assert_eq!(cell(&new, "if width", 0).1, rgb(added), "{what}");
            assert_eq!(
                cell(&new, "100", 0).1,
                rgb(added_word),
                "{what}: changed word"
            );
            for r in [&old, &new] {
                assert!(
                    r[..8].iter().all(|c| c.1 == Color::Reset),
                    "{what}: sign and numbers: {}",
                    text(r)
                );
            }
            let context = row(&screen, "func NewCmdBrowse");
            assert!(
                context.iter().all(|c| c.1 == Color::Reset),
                "{what}: {}",
                text(&context)
            );
        }
        // Split (from 160 columns), each side's tint ends at the bar.
        let t = Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(Some(Background::Dark), None);
        let split = backgrounds(&open_themed(t, d.clone()), 200, 30);
        let pair = row(&split, "if width < 80 {");
        let bar = text(&pair).chars().position(|c| c == '│').unwrap();
        assert_eq!(pair[bar - 1].1, rgb(0x25181c), "{}", text(&pair));
        assert_eq!(pair[bar].1, Color::Reset);
        assert_eq!(pair.last().unwrap().1, rgb(0x12261e), "{}", text(&pair));
        for (background, truecolor) in [(None, true), (Some(Background::Dark), false)] {
            let screen = look(background, truecolor, Palette::Default);
            assert!(
                screen.iter().flatten().all(|c| c.1 == Color::Reset),
                "{background:?}, truecolor {truecolor}: no tint"
            );
            assert!(
                cell(&row(&screen, "if width < 80 {"), "80", 0).2,
                "changed words reversed"
            );
        }
    }

    /// NEX-155: unequal blocks pair by likeness, so their changed words
    /// show; the comment line added before them pairs with nothing.
    #[test]
    fn unequal_blocks_show_their_changed_words() {
        let screen = marked(&one_file("pkg/browse.go", BROWSE_GO_PATCH), 120, 30);
        assert!(screen.contains("if width < [80] {"), "{screen}");
        assert!(screen.contains("if width < [100] {"), "{screen}");
        assert!(screen.contains("%d[ columns]\""), "{screen}");
        assert!(!screen.contains("[//"), "{screen}");
        let screen = marked(&one_file("src/block.rs", BLOCK_RS_PATCH), 120, 30);
        assert!(
            screen.contains("\"[name]\", Style::[default]()"),
            "{screen}"
        );
        assert!(screen.contains("\"[title]\", Style::[new]()"), "{screen}");
    }

    /// NEX-155: one look per file. A line too long to colour leaves the
    /// whole file in the plain diff colours, as before its colour arrived;
    /// lines before and after it never differ in look.
    #[test]
    fn a_file_with_a_line_too_long_to_colour_keeps_one_look() {
        // After the comment line, which takes syntax colour.
        let long = format!(
            "const banner = \"{}\"",
            "=".repeat(ngt_core::syntax::LINE_MAX)
        );
        let text = BROWSE_GO.replace("func NewCmdBrowse", &format!("{long}\nfunc NewCmdBrowse"));
        let patch = BROWSE_GO_PATCH
            .replace("@@ -7,8 +7,9 @@", "@@ -7,9 +7,10 @@")
            .replace("browser.\n", &format!("browser.\n {long}\n"));
        let mut h = one_file("pkg/browse.go", &patch);
        // The hunks on screen stay long enough to be seen (NEX-258,
        // NEX-295).
        h.dwelt(120, 24);
        let before = painted(&h, 120, 24);
        colour_arrives(&mut h, "pkg/browse.go", &patch, &text);
        assert_eq!(painted(&h, 120, 24), before);
    }

    #[test]
    fn go_hunk_80x24() {
        let h = coloured("pkg/browse.go", BROWSE_GO_PATCH, BROWSE_GO);
        insta::assert_snapshot!(painted(&h, 80, 24));
    }

    #[test]
    fn go_hunk_200x50() {
        let h = coloured("pkg/browse.go", BROWSE_GO_PATCH, BROWSE_GO);
        insta::assert_snapshot!(painted(&h, 200, 50));
    }

    /// NEX-258: a hunk's head says where it is in words. "new file" and
    /// "removed file" follow GitHub's status, never `-0,0` alone: an
    /// empty file that gets lines is no new file.
    #[test]
    fn hunk_heads_say_where_they_are() {
        let d = PrDiff {
            files: vec![
                file(
                    "src/empty.rs",
                    "modified",
                    2,
                    0,
                    Some("@@ -0,0 +1,2 @@\n+a\n+b"),
                ),
                file(
                    "src/two.rs",
                    "modified",
                    1,
                    2,
                    Some("@@ -1,2 +1 @@ fn a() {\n x\n-y\n@@ -10,3 +9,3 @@\n p\n-q\n+r\n s"),
                ),
                file(
                    "src/cut.rs",
                    "modified",
                    0,
                    2,
                    Some("@@ -4,2 +3,0 @@\n-a\n-b"),
                ),
                file(
                    "src/old.rs",
                    "removed",
                    0,
                    2,
                    Some("@@ -1,2 +0,0 @@\n-a\n-b"),
                ),
                file("src/new.rs", "added", 1, 0, Some("@@ -0,0 +1 @@\n+a")),
            ],
            files_total: 5,
            ..sample()
        };
        let h = open_with(IconSet::Unicode, false, d);
        let screen = h.screen(100, 40);
        let heads: Vec<&str> = screen
            .lines()
            .map(|l| l.trim_matches('"').trim())
            .filter(|l| {
                ["line", "new file", "removed", "⋯"]
                    .iter()
                    .any(|w| l.starts_with(w))
            })
            .collect();
        assert_eq!(
            heads,
            [
                "lines 1-2 · ◦ not seen",
                "line 1 · hunk 1/2 · fn a() { · ◦ not seen",
                "⋯ 7 unchanged lines · lines 9-11 · hunk 2/2 · ◦ not seen",
                "⋯ 3 unchanged lines · removed lines 4-5 · ◦ not seen",
                "removed file · 2 lines · ◦ not seen",
                "new file · 1 line · ◦ not seen",
            ],
            "{screen}"
        );
    }

    /// NEX-206: `e` shows the lines above the hunk, from the file's text
    /// at the head, with syntax colour; the gap row after the last hunk
    /// says how many lines follow.
    fn context(icons: IconSet, colour: bool) -> Harness {
        let path = "src/block.rs";
        let d = PrDiff {
            files: vec![file(path, "modified", 3, 2, Some(BLOCK_RS_PATCH))],
            files_total: 1,
            ..sample()
        };
        let mut h = open_with(icons, colour, d);
        if colour {
            colour_arrives(&mut h, path, BLOCK_RS_PATCH, BLOCK_RS);
        }
        // A frame comes before each key: it tells the view the theme. The
        // hunks stay long enough to be seen (NEX-295).
        h.dwelt(80, 24);
        let more = "\nimpl Default for Block<'_> {\n    fn default() -> Self {\n        Self::new()\n    }\n}\n";
        h.press(KeyCode::Char('e'));
        let (id, asked) = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Context {
                    id,
                    path: p,
                    colour,
                } if p == path => Some((id, colour)),
                _ => None,
            })
            .expect("e asks for the file's text");
        assert_eq!(asked, colour, "colour only when the screen shows it");
        h.app.update(&Update::Context {
            id,
            head_oid: sample().head_oid,
            path: path.into(),
            text: std::sync::Arc::new(ngt_core::diff::FileText::new(
                path,
                &format!("{BLOCK_RS}{more}"),
                asked,
            )),
        });
        h
    }

    #[test]
    fn context_80x24() {
        let h = context(IconSet::Unicode, true);
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("  1  1   use ratatui::buffer::Buffer;"),
            "{screen}"
        );
        insta::assert_snapshot!(painted(&h, 80, 24));
    }

    #[test]
    fn context_200x50() {
        let screen = context(IconSet::Unicode, true).screen(200, 50);
        assert!(screen.contains("⋯ 6 unchanged lines"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn context_ascii_80x24() {
        insta::assert_snapshot!(context(IconSet::Ascii, false).screen(80, 24));
    }

    #[test]
    fn rust_hunk_80x24() {
        let h = coloured("src/block.rs", BLOCK_RS_PATCH, BLOCK_RS);
        insta::assert_snapshot!(painted(&h, 80, 24));
    }

    #[test]
    fn rust_hunk_200x50() {
        let h = coloured("src/block.rs", BLOCK_RS_PATCH, BLOCK_RS);
        insta::assert_snapshot!(painted(&h, 200, 50));
    }

    #[test]
    fn changed_words_80x24() {
        insta::assert_snapshot!(marked(
            &open_with(IconSet::Unicode, false, changed_in_place()),
            80,
            24
        ));
    }

    #[test]
    fn changed_words_ascii_80x24() {
        insta::assert_snapshot!(marked(
            &open_with(IconSet::Ascii, false, changed_in_place()),
            80,
            24
        ));
    }

    /// NEX-177: a long line wraps; each further row has no numbers and
    /// the wrap mark in place of the sign. From 160 columns the diff shows
    /// split, and each side wraps in its own half.
    fn wrapped(icons: IconSet) -> Harness {
        let mut h = diff_open(icons);
        let mut d = sample();
        let long = format!(
            "+let message = \"{}\";",
            "the session token expired and the refresh path retries ".repeat(5)
        );
        d.files[0].patch = Some(format!(
            "@@ -1,2 +1,2 @@\n fn refresh() {{\n-let message = \"expired\";\n{long}"
        ));
        h.app.update(&Update::Diff {
            id: queue()[0].id.clone(),
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(d)),
            current: true,
        });
        h
    }

    #[test]
    fn diff_wrapped_80x24() {
        let screen = wrapped(IconSet::Unicode).screen(80, 24);
        assert!(screen.contains("↪"), "{screen}");
        assert!(!screen.contains("⋯\""), "never cut: {screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn diff_wrapped_200x50() {
        let screen = wrapped(IconSet::Unicode).screen(200, 50);
        assert!(screen.contains("split (auto)"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn diff_wrapped_ascii_80x24() {
        insta::assert_snapshot!(wrapped(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-177: the account's saved choice reaches a diff opened later:
    /// `d` in the list after the session said "cut long lines".
    #[test]
    fn a_diff_opened_later_keeps_the_saved_wrap_choice() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.app.update(&Update::Prefs(ngt_core::prefs::Prefs {
            diff_no_wrap: true,
            ..ngt_core::prefs::Prefs::default()
        }));
        h.press(KeyCode::Char('d'));
        let mut d = sample();
        d.files[0].patch = Some(format!(
            "@@ -1,0 +1,1 @@\n+let x = \"{}\";",
            "y".repeat(150)
        ));
        h.app.update(&Update::Diff {
            id: queue()[0].id.clone(),
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(d)),
            current: true,
        });
        // Wide enough for the header's end, narrow enough for one view.
        let screen = h.screen(150, 24);
        assert!(screen.contains("unified (auto), lines cut"), "{screen}");
        assert!(screen.lines().any(|l| l.ends_with("⋯\"")), "{screen}");
    }

    /// NEX-55: a line wider than the screen ends in the ellipsis glyph
    /// instead of being cut silently. Lines are cut only with wrap off
    /// (`w`, NEX-177).
    #[test]
    fn a_cut_diff_line_says_so() {
        let mut h = diff_open(IconSet::Unicode);
        h.press(KeyCode::Char('w'));
        let mut d = sample();
        let long = format!("+let x = \"{}\";", "y".repeat(150));
        d.files[0].patch = Some(format!("@@ -1,0 +1,1 @@\n{long}"));
        h.app.update(&Update::Diff {
            id: queue()[0].id.clone(),
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(d)),
            current: true,
        });
        let narrow = h.screen(80, 24);
        assert!(
            narrow
                .lines()
                .any(|l| l.contains("yyyy") && l.ends_with("⋯\"")),
            "{narrow}"
        );
        let wide = h.screen(250, 50);
        assert!(
            !wide.lines().any(|l| l.contains("yyyy") && l.contains('⋯')),
            "{wide}"
        );
    }

    #[test]
    fn diff_80x24() {
        insta::assert_snapshot!(diff_open(IconSet::Unicode).screen(80, 24));
    }

    /// NEX-285: too narrow for the whole seen count, the header line
    /// keeps its short form, and it ends in a whole part: never a cut
    /// word or a bare ` · `.
    #[test]
    fn a_narrow_header_keeps_the_seen_count() {
        let mut h = diff_open(IconSet::Unicode);
        let screen = h.screen(80, 24);
        assert!(screen.contains("· on 3f7d57f · 0/3 seen"), "{screen}");
        // Each frame marks the hunks on screen seen: the counts move.
        // `w` turns wrap off: the layout part gets longer.
        for wrap in [true, false] {
            if !wrap {
                h.press(KeyCode::Char('w'));
            }
            for w in 80..=160u16 {
                let screen = h.screen(w, 24);
                let line = screen
                    .lines()
                    .find(|l| l.contains("org/api-gateway#4812 · 5 files"))
                    .unwrap_or_else(|| panic!("no header line at {w}\n{screen}"));
                let text = line.trim_matches('"').trim_end();
                assert!(
                    text.contains(" of 3 files seen · ") || text.contains("/3 seen"),
                    "{w}: {text}"
                );
                assert!(
                    ["lines", "seen", "(auto)", "lines cut"]
                        .iter()
                        .any(|end| text.ends_with(end)),
                    "{w}: {text}"
                );
            }
        }
        let wide = h.screen(160, 24);
        assert!(wide.contains(", lines cut"), "{wide}");
    }

    #[test]
    fn diff_200x50() {
        insta::assert_snapshot!(diff_open(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn diff_ascii_80x24() {
        insta::assert_snapshot!(diff_open(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-242: a file whose lines hide a variation-selector run (an added
    /// line that shows the same as the removed one) and a bidi override.
    fn hidden_text() -> PrDiff {
        PrDiff {
            files: vec![file(
                "src/rules.rs",
                "modified",
                2,
                1,
                Some(
                    "@@ -10,3 +10,4 @@ fn load() {\n     let path = dir.join(\"config.toml\");\n-    let text = read(&path)?;\n+    let text = read(&path)?;\u{FE01}\u{FE02}\n+    let ok = \"\u{202E}eurt\";\n     parse(&text)",
                ),
            )],
            files_total: 1,
            ..sample()
        }
    }

    /// NEX-242: the file's header counts the hidden characters (chars,
    /// not lines), and each line that holds some has the mark in its
    /// gutter, in place of a thread's.
    fn hidden_shot(icons: IconSet, w: u16, rows: u16) -> String {
        let shot = open_with(icons, false, hidden_text()).screen(w, rows);
        let mark = if icons == IconSet::Ascii { '%' } else { '◌' };
        assert!(shot.contains(" · 3 hidden characters · "), "{shot}");
        // Unified: in the gutter; split: beside the new side's line.
        let marked: Vec<&str> = shot
            .lines()
            .filter(|l| {
                // After the hunk rail's cell (NEX-295).
                l.contains(&format!("{mark}1"))
                    || l.trim_start_matches('"').chars().nth(1) == Some(mark)
            })
            .collect();
        assert_eq!(marked.len(), 2, "{shot}");
        assert_eq!(shot.matches(mark).count(), 2, "{shot}");
        assert!(
            shot.lines()
                .any(|l| l.contains("let path") && !l.contains(mark)),
            "{shot}"
        );
        shot
    }

    #[test]
    fn diff_hidden_characters_80x24() {
        insta::assert_snapshot!(hidden_shot(IconSet::Unicode, 80, 24));
    }

    #[test]
    fn diff_hidden_characters_200x50() {
        insta::assert_snapshot!(hidden_shot(IconSet::Unicode, 200, 50));
    }

    #[test]
    fn diff_hidden_characters_ascii_80x24() {
        insta::assert_snapshot!(hidden_shot(IconSet::Ascii, 80, 24));
    }

    /// NEX-242: the count and the mark take `notable`, not warn: what
    /// they say is known.
    #[test]
    fn diff_hidden_characters_painted() {
        let shot = painted(&open_with(IconSet::Unicode, true, hidden_text()), 80, 12);
        insta::assert_snapshot!(shot);
    }

    /// NEX-242 (review of #276): lines of the file shown around a hunk
    /// carry the mark too, and the header counts them while they show; a
    /// byte-order mark at the start of line 1 is no hidden character.
    #[test]
    fn shown_file_lines_add_to_the_count() {
        let mut h = open_with(IconSet::Unicode, false, hidden_text());
        assert!(h.screen(80, 24).contains(" · 3 hidden characters · "));
        h.press(KeyCode::Char('e'));
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Context { id, .. } => Some(id),
                _ => None,
            })
            .expect("e asks for the file's text");
        let head = "\u{FEFF}use std::path::Path;\n\n\n\n\n\n\n// a\u{200B}note\nfn load() {\n    let path = dir.join(\"config.toml\");\n    let text = read(&path)?;\u{FE01}\u{FE02}\n    let ok = \"\u{202E}eurt\";\n    parse(&text)\n}\n";
        h.app.update(&Update::Context {
            id,
            head_oid: sample().head_oid,
            path: "src/rules.rs".into(),
            text: std::sync::Arc::new(ngt_core::diff::FileText::new("src/rules.rs", head, false)),
        });
        let shot = h.screen(80, 24);
        assert!(shot.contains(" · 4 hidden characters · "), "{shot}");
        // After the hunk rail's cell (NEX-295).
        assert!(shot.contains("\"▌◌ 8  8   // a note"), "{shot}");
        assert!(shot.contains("\"▌  1  1    use std::path::Path;"), "{shot}");
    }

    /// NEX-242: one hidden character is said in the singular; a file
    /// with none says nothing.
    #[test]
    fn one_hidden_character_is_singular() {
        let mut d = hidden_text();
        d.files[0].patch = Some("@@ -1,0 +1,1 @@\n+a\u{200B}b".into());
        let shot = open_with(IconSet::Unicode, false, d).screen(80, 24);
        assert!(shot.contains(" · 1 hidden character · "), "{shot}");
        let plain = open_with(IconSet::Unicode, false, changed_in_place()).screen(80, 24);
        assert!(!plain.contains("hidden"), "{plain}");
    }

    /// NEX-156: scrolled into a file, its header stays on the first line,
    /// with its place.
    fn scrolled_in(icons: IconSet) -> Harness {
        let mut h = diff_open(icons);
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        h
    }

    #[test]
    fn diff_sticky_header_80x24() {
        let shot = scrolled_in(IconSet::Unicode).screen(80, 24);
        assert!(
            shot.lines().nth(2).is_some_and(|l| l.contains("file 1/5")),
            "{shot}"
        );
        insta::assert_snapshot!(shot);
    }

    #[test]
    fn diff_sticky_header_200x50() {
        insta::assert_snapshot!(scrolled_in(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn diff_sticky_header_ascii_80x24() {
        insta::assert_snapshot!(scrolled_in(IconSet::Ascii).screen(80, 24));
    }

    /// The sample with two generated files and GitHub's Viewed marks:
    /// one viewed, one changed since, one with no mark.
    /// The sample with two generated files: `Cargo.lock` and a lock file
    /// too large to show.
    fn generated_sample() -> PrDiff {
        let mut d = sample();
        d.files.insert(
            1,
            file(
                "Cargo.lock",
                "modified",
                4,
                4,
                Some("@@ -1 +1 @@\n-version = 1\n+version = 2"),
            ),
        );
        d.files
            .push(file("web/package-lock.json", "modified", 900, 12, None));
        d.files_total = 7;
        d
    }

    fn with_generated(icons: IconSet) -> Harness {
        let mut h = generated_viewed(open_with(icons, false, generated_sample()));
        // Long enough on screen to be seen (NEX-295).
        h.dwelt(80, 24);
        h
    }

    /// The generated sample's Viewed marks, as GitHub sends them.
    fn generated_viewed(mut h: Harness) -> Harness {
        let d = generated_sample();
        let id = queue()[0].id.clone();
        use ngt_core::diff::{Viewed, ViewedFiles};
        h.app.update(&Update::Viewed {
            id,
            viewed: std::sync::Arc::new(ViewedFiles {
                head_oid: d.head_oid.clone(),
                files: vec![
                    ("src/session.rs".into(), Viewed::Viewed),
                    ("src/lock.rs".into(), Viewed::Changed),
                    ("Cargo.lock".into(), Viewed::Unviewed),
                    ("docs/SESSION.md".into(), Viewed::Unviewed),
                    ("fixtures/big.json".into(), Viewed::Viewed),
                    ("assets/logo.png".into(), Viewed::Unviewed),
                ],
                complete: false,
                fetched_at_ms: NOW,
            }),
        });
        h
    }

    #[test]
    fn diff_folded_80x24() {
        let h = with_generated(IconSet::Unicode);
        let wide = h.screen(200, 24);
        assert!(wide.contains("2/7 viewed, 1 not known"), "{wide}");
        let shot = h.screen(80, 24);
        assert!(shot.contains("2 generated files folded"), "{shot}");
        insta::assert_snapshot!(shot);
    }

    #[test]
    fn diff_folded_200x50() {
        insta::assert_snapshot!(with_generated(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn diff_folded_ascii_80x24() {
        insta::assert_snapshot!(with_generated(IconSet::Ascii).screen(80, 24));
    }

    /// `z` shows the generated files' lines; nothing was dropped.
    #[test]
    fn z_shows_generated_files() {
        let mut h = with_generated(IconSet::Unicode);
        assert!(!h.screen(120, 40).contains("version = 2"));
        h.press(KeyCode::Char('z'));
        let shot = h.screen(120, 40);
        assert!(shot.contains("version = 2"), "{shot}");
        assert!(shot.contains("2 generated files shown"), "{shot}");
    }

    /// NEX-156: in the diff `[` and `]` move between hunks, so the help
    /// does not offer them as back and forward there; elsewhere it does.
    #[test]
    fn the_help_drops_global_keys_the_diff_takes() {
        let mut h = diff_open(IconSet::Unicode);
        h.press(KeyCode::Char('?'));
        type_text(&mut h, "forward");
        assert!(
            !h.screen(120, 34).contains("]          forward"),
            "{}",
            h.screen(120, 34)
        );
        let mut h = diff_open(IconSet::Unicode);
        h.press(KeyCode::Char(']'));
        let shot = h.screen(120, 34);
        assert!(
            shot.lines().nth(2).is_some_and(|l| l.contains("file 2/5")),
            "] moved to the next hunk: {shot}"
        );
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('?'));
        type_text(&mut h, "forward");
        assert!(
            h.screen(120, 34).contains("]          forward"),
            "{}",
            h.screen(120, 34)
        );
    }

    /// `with_tree` in theme `t`, for the shots (NEX-258).
    pub(super) fn with_tree_themed(t: Theme) -> Harness {
        let mut h = generated_viewed(open_pane(t, generated_sample(), true));
        h.press(KeyCode::Char('}'));
        h
    }

    /// The tree: from 140 columns the files pane shows at once (NEX-258).
    pub(super) fn with_tree(icons: IconSet) -> Harness {
        let mut h = generated_viewed(open_pane(
            Theme::new(icons, false),
            generated_sample(),
            true,
        ));
        h.press(KeyCode::Char('}'));
        // Long enough on screen to be seen (NEX-295).
        h.dwelt(140, 35);
        h
    }

    /// `t` on a narrow screen: the tree in place of the diff, with the
    /// keys (NEX-298).
    pub(super) fn tree_in_place(icons: IconSet) -> Harness {
        let mut h = with_tree(icons);
        let _ = h.screen(80, 24);
        h.press(KeyCode::Char('t'));
        h
    }

    #[test]
    fn diff_tree_80x24() {
        insta::assert_snapshot!(tree_in_place(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn diff_tree_200x50() {
        insta::assert_snapshot!(with_tree(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn diff_tree_ascii_80x24() {
        insta::assert_snapshot!(tree_in_place(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-258 (founder 2026-11-02): the diff with the files pane at its
    /// default, in theme `t`.
    fn with_pane(t: Theme) -> Harness {
        let mut h = generated_viewed(open_pane(t, generated_sample(), true));
        // Long enough on screen to be seen (NEX-295).
        h.dwelt(140, 35);
        h
    }

    /// The pane's part of each screen row: what is left of its bar.
    fn pane_of(screen: &str) -> Vec<String> {
        screen
            .lines()
            .filter_map(|l| {
                l.trim_matches('"')
                    .split_once('│')
                    .map(|(p, _)| p.trim_end().to_owned())
            })
            .collect()
    }

    /// From 140 columns the files pane shows beside the diff; narrower,
    /// it waits for `t`. On a wide screen `t` hides it, says so and saves
    /// the choice; the header then holds the files and their counts.
    #[test]
    fn the_files_pane_shows_from_140_columns() {
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        assert!(h.screen(140, 35).contains("FILES 7"));
        assert!(!h.screen(139, 35).contains("FILES 7"));
        let wide = h.screen(140, 35);
        assert!(
            wide.contains(" org/api-gateway#4812 · on 3f7d57f · "),
            "{wide}"
        );
        assert!(!wide.contains("7 files ·"), "the pane holds them\n{wide}");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('t'));
        assert!(commands_of(&mut h).contains(&Command::HideDiffFiles(true)));
        let hidden = h.screen(140, 35);
        assert!(!hidden.contains("FILES 7"), "{hidden}");
        assert!(hidden.contains("files hidden · t shows them"), "{hidden}");
        assert!(
            hidden.contains("7 files · +40910 −40017 · 2/7 viewed, 1 not known · on 3f7d57f"),
            "{hidden}"
        );
        h.press(KeyCode::Char('t'));
        assert!(commands_of(&mut h).contains(&Command::HideDiffFiles(false)));
        assert!(h.screen(140, 35).contains("FILES 7"));
        // The account's saved choice hides it at once.
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        no_pane(&mut h);
        assert!(!h.screen(200, 50).contains("FILES 7"));
    }

    /// NEX-285 (ADR 0005): the pane's rows, its legend and the `?`
    /// legend take GitHub's Viewed mark from the theme, never a literal.
    #[test]
    fn the_viewed_mark_comes_from_the_theme() {
        let mut theme = Theme::new(IconSet::Unicode, false);
        theme.icons.viewed = "W";
        let mut h = with_pane(theme);
        let screen = h.screen(140, 35);
        let pane = pane_of(&screen);
        assert!(
            pane.iter()
                .any(|l| l.contains("session.rs") && l.ends_with("◉1 W")),
            "{screen}"
        );
        assert!(screen.contains("◦ not yet  W viewed"), "{screen}");
        h.press(KeyCode::Char('?'));
        type_text(&mut h, "viewed");
        let help = h.screen(140, 35);
        assert!(
            help.contains("W          viewed on GitHub (diff files pane)"),
            "{help}"
        );
        assert!(
            help.contains("W          in warning colour: changed since viewed"),
            "{help}"
        );
    }

    /// The pane's rows (B1): the status letter, one seen mark, the name,
    /// its counts and threads, then `V` when GitHub says Viewed. Folders
    /// are quiet, with no sums. Generated files fold into one group at
    /// the end until `z` opens them, each by its whole path. A legend
    /// says what the marks mean; the header says what was seen.
    #[test]
    fn the_files_pane_rows() {
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        let screen = h.screen(140, 35);
        let pane = pane_of(&screen);
        let row = |name: &str| {
            pane.iter()
                .find(|l| l.contains(name))
                .unwrap_or_else(|| panic!("no {name}\n{screen}"))
                .clone()
        };
        // On screen 400 ms: seen (NEX-295); lock.rs never showed.
        assert!(row("session.rs").contains("M ✓ session.rs"), "{screen}");
        assert!(row("lock.rs").contains("A ◦ lock.rs"), "{screen}");
        assert!(row("session.rs").ends_with("+2 −1 ◉1 V"), "{screen}");
        assert!(row("lock.rs").ends_with("+3 −0 V"), "{screen}");
        assert!(
            row("SESSION.md").ends_with("+1 −0"),
            "not viewed: no V\n{screen}"
        );
        assert_eq!(row("src/").trim(), "src/", "a folder has no sums");
        assert!(
            row("generated").contains("▸ generated · 2 files"),
            "{screen}"
        );
        assert!(row("generated").ends_with("+904 −16"), "{screen}");
        assert!(
            !pane.iter().any(|l| l.contains("Cargo.lock")),
            "folded\n{screen}"
        );
        assert!(
            screen.contains("✓ seen  ◒ partly  ◦ not yet  V viewed"),
            "{screen}"
        );
        assert!(
            screen.contains("2 of 3 files seen · 4 of 7 lines "),
            "{screen}"
        );
        h.press(KeyCode::Char('z'));
        let screen = h.screen(140, 35);
        let pane = pane_of(&screen);
        assert!(
            pane.iter().any(|l| l.contains("▾ generated · 2 files")),
            "{screen}"
        );
        assert!(
            pane.iter().any(|l| l.contains("M   web/package-lock.json")),
            "{screen}"
        );
    }

    /// Review of #368: GitHub's Viewed not known for this head (not read
    /// yet, or read for another head) is `?`, never a blank, which reads
    /// as not viewed.
    #[test]
    fn unknown_viewed_marks_show_as_unknown() {
        let h = open_pane(
            Theme::new(IconSet::Unicode, false),
            generated_sample(),
            true,
        );
        let screen = h.screen(140, 35);
        let pane = pane_of(&screen);
        let row = pane
            .iter()
            .find(|l| l.contains("session.rs"))
            .expect("a row");
        assert!(row.ends_with("◉1 ?"), "{screen}");
    }

    /// Review of #368: `t` on a wide screen holds for the next diff too,
    /// as the account's choice, not only for the diff it was pressed in.
    #[test]
    fn a_hidden_pane_stays_hidden_in_the_next_diff() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        // The session sends the account's choices when it loads.
        h.app
            .update(&Update::Prefs(ngt_core::prefs::Prefs::default()));
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        let open_diff = |h: &mut Harness| {
            h.press(KeyCode::Char('d'));
            let id = commands_of(h)
                .into_iter()
                .find_map(|c| match c {
                    Command::OpenDiff(id) => Some(id),
                    _ => None,
                })
                .expect("d asks for the diff");
            h.app.update(&Update::Diff {
                id,
                diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(generated_sample())),
                current: true,
            });
        };
        let _ = commands_of(&mut h);
        open_diff(&mut h);
        assert!(h.screen(140, 35).contains("FILES 7"));
        h.press(KeyCode::Char('t'));
        assert!(!h.screen(140, 35).contains("FILES 7"));
        h.press(KeyCode::Esc);
        let _ = commands_of(&mut h);
        open_diff(&mut h);
        let screen = h.screen(140, 35);
        assert!(!screen.contains("FILES 7"), "{screen}");
    }

    /// NEX-258 (founder 2026-11-02, F2): a hunk whose every change only
    /// touches whitespace (session.rs, where lena-s's thread is), and a
    /// mixed one (app.rs: one line only re-spaced, one changed).
    fn space_sample() -> PrDiff {
        PrDiff {
            files: vec![
                file(
                    "src/session.rs",
                    "modified",
                    1,
                    1,
                    Some(
                        "@@ -83,2 +83,2 @@ impl Session {\n     let token = cache.get();\n-        let guard = lock.lock();\n+    let guard = lock.lock();",
                    ),
                ),
                file(
                    "src/app.rs",
                    "modified",
                    2,
                    2,
                    Some(
                        "@@ -10,3 +10,3 @@ fn b() {\n let a = 1;\n-let  y = 1;\n-let z = 2;\n+let y = 1;\n+let z = 3;",
                    ),
                ),
            ],
            files_total: 2,
            ..sample()
        }
    }

    /// Shown, a whitespace-only hunk says so, and its file's header counts
    /// it. `W` folds it to its head, which says how to show it; the thread
    /// on its line stays, under the head. In a mixed hunk, the re-spaced
    /// pair is faint and the real change keeps its colour. `W` again shows
    /// all; each press is saved and said.
    #[test]
    fn w_folds_whitespace_only_changes() {
        let mut h = open_pane(Theme::new(IconSet::Unicode, true), space_sample(), false);
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        let screen = h.screen(120, 30);
        assert!(
            screen.contains("src/session.rs  +1 −1 · 1 thread · whitespace only ·"),
            "{screen}"
        );
        assert!(
            screen.contains("lines 83-84 · impl Session { · whitespace only"),
            "{screen}"
        );
        assert!(screen.contains("let guard = lock.lock();"), "{screen}");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('W'));
        assert!(commands_of(&mut h).contains(&Command::DiffHideSpace(true)));
        let screen = h.screen(120, 30);
        assert!(
            screen.contains("whitespace-only changes hidden (1 hunk) · W shows them"),
            "{screen}"
        );
        assert!(
            screen.contains("1 thread · whitespace only, hidden ·"),
            "{screen}"
        );
        assert!(
            screen.contains("whitespace only, hidden (W shows)"),
            "{screen}"
        );
        assert!(
            !screen.contains("let guard = lock.lock();"),
            "folded\n{screen}"
        );
        assert!(
            screen.contains("This lock is held across the await."),
            "the thread stays\n{screen}"
        );
        // The mixed hunk shows; its re-spaced pair is faint.
        assert!(
            screen.contains("let y = 1;") && screen.contains("let z = 3;"),
            "{screen}"
        );
        assert_ne!(
            super::colour_of(&h, "let y = 1;"),
            super::colour_of(&h, "let z = 3;")
        );
        h.press(KeyCode::Char('W'));
        assert!(commands_of(&mut h).contains(&Command::DiffHideSpace(false)));
        assert!(h.screen(120, 30).contains("let guard = lock.lock();"));
        // The account's saved choice folds them at once.
        let mut h = open_pane(Theme::new(IconSet::Unicode, false), space_sample(), false);
        h.app.update(&Update::Prefs(ngt_core::prefs::Prefs {
            hide_diff_files: true,
            diff_hide_space: true,
            ..Default::default()
        }));
        assert!(!h.screen(120, 30).contains("let guard = lock.lock();"));
    }

    /// Review of #369: a thread whose line `W` folds opens at the folded
    /// hunk's head, where the thread shows, and says why; never
    /// "outdated".
    #[test]
    fn a_thread_on_a_folded_line_opens_at_its_hunk() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.app.update(&Update::Prefs(ngt_core::prefs::Prefs {
            hide_diff_files: true,
            diff_hide_space: true,
            ..Default::default()
        }));
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        let _ = commands_of(&mut h);
        // Enter on the PR's thread opens the diff at its line (NEX-271).
        h.press(KeyCode::Enter);
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id),
                _ => None,
            })
            .expect("Enter opens the diff");
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(space_sample())),
            current: true,
        });
        let screen = h.screen(120, 30);
        assert!(
            screen.contains("the thread's line only changes whitespace · W shows it"),
            "{screen}"
        );
        assert!(!screen.contains("outdated"), "{screen}");
        assert!(
            screen.contains("This lock is held across the await."),
            "{screen}"
        );
    }

    /// Review of #369: with the lines above a folded hunk all shown (`E`),
    /// they come first, then the hunk's head, in file order.
    #[test]
    fn an_open_gap_leads_into_a_folded_hunk() {
        let mut h = open_pane(Theme::new(IconSet::Unicode, false), space_sample(), false);
        let _ = h.screen(120, 30);
        h.press(KeyCode::Char('E'));
        let (id, path) = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Context { id, path, .. } if path == "src/session.rs" => Some((id, path)),
                _ => None,
            })
            .expect("E asks for the file's text");
        let text: String = (1..=82)
            .map(|n| format!("// line {n}\n"))
            .chain([
                "    let token = cache.get();\n".to_owned(),
                "    let guard = lock.lock();\n".to_owned(),
            ])
            .collect();
        h.app.update(&Update::Context {
            id,
            head_oid: sample().head_oid,
            path: path.clone(),
            text: std::sync::Arc::new(ngt_core::diff::FileText::new(&path, &text, false)),
        });
        h.press(KeyCode::Char('W'));
        // The rows near the fold: line 82, then the head.
        for _ in 0..80 {
            h.press(KeyCode::Char('j'));
        }
        let screen = h.screen(120, 30);
        let lines: Vec<&str> = screen.lines().collect();
        let at = |needle: &str| {
            lines
                .iter()
                .position(|l| l.contains(needle))
                .unwrap_or_else(|| panic!("no {needle}\n{screen}"))
        };
        assert!(
            at("// line 82") < at("whitespace only, hidden (W shows)"),
            "{screen}"
        );
    }

    /// Review of #369: when `W` folds the line on top, its hunk's head
    /// takes its place on top; the view does not jump to another file.
    #[test]
    fn w_keeps_a_folded_line_on_top() {
        let mut h = open_pane(Theme::new(IconSet::Unicode, false), space_sample(), false);
        let _ = h.screen(120, 12);
        // Down to a line of the hunk that `W` folds.
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        let before = h.screen(120, 12);
        // Under the app's two lines and the diff's sticky file header:
        // the hunk's sticky head, over a line `W` folds (NEX-295).
        let first = |s: &str| s.lines().nth(3).unwrap_or_default().to_owned();
        assert!(
            first(&before)
                .contains("lines 83-84 · impl Session { · whitespace only · 3 lines above"),
            "a folded line\n{before}"
        );
        h.press(KeyCode::Char('W'));
        let after = h.screen(120, 12);
        // The hunk's head is on top, under the sticky file header; its
        // thread follows.
        assert!(
            first(&after).contains("This lock is held across the await."),
            "{after}"
        );
    }

    /// NEX-258 (founder 2026-11-02, F3): a PR of three commits; the
    /// second is a merge. The PR's thread T_1 was written on the first.
    fn steps() -> Vec<ngt_core::xray::commit_diff::Step> {
        let step = |c: char, headline: &str, merge| ngt_core::xray::commit_diff::Step {
            oid: super::xray_view::oid(c),
            headline: headline.into(),
            author: Some("mkoenig".into()),
            at_ms: NOW - 3 * HOUR,
            merge,
            additions: 1,
            deletions: 1,
            files: Some(1),
        };
        vec![
            step('a', "Hold the lock only for the swap", false),
            step('m', "Merge main into fix-refresh", true),
            step('c', "Drop the guard early", false),
        ]
    }

    /// The first commit's own diff: one file, the thread's line in it.
    fn commit_rows() -> ngt_core::diff::rows::DiffRows {
        ngt_core::diff::rows::DiffRows::new(PrDiff {
            head_oid: super::xray_view::oid('a'),
            files: vec![file(
                "src/session.rs",
                "modified",
                1,
                1,
                Some(
                    "@@ -83,2 +83,2 @@ impl Session {\n     let token = cache.get();\n-        let _guard = lock.lock();\n+        let guard = lock.lock();",
                ),
            )],
            files_total: 1,
            ..sample()
        })
    }

    /// The diff with the PR's detail, its thread written on commit `a`.
    pub(super) fn with_commits() -> Harness {
        let mut h = open_pane(Theme::new(IconSet::Unicode, false), sample(), false);
        let mut view = with_detail(MIN);
        let detail = view.detail.as_mut().expect("detail");
        detail.thread_commits = [("T_1".to_owned(), Some(super::xray_view::oid('a')))].into();
        // Its line in the PR now differs: a commit places it by the line
        // it was written on.
        detail.threads[0].line = Some(90);
        h.app.update(&Update::Pr(Box::new(view)));
        h
    }

    pub(super) fn commit_arrives(h: &mut Harness, at: usize) {
        h.app.update(&Update::CommitDiff {
            id: queue()[0].id.clone(),
            steps: std::sync::Arc::new(steps()),
            at,
            total: 3,
            diff: std::sync::Arc::new(commit_rows()),
        });
    }

    /// `C` asks for the commits; the PR's diff stays until one comes. Then
    /// the header names the commit, the diff holds its own change, and the
    /// thread written on it shows on its line; GitHub's Viewed and line
    /// writes are not offered. `)` skips the merge; `(` at the first says
    /// so. Esc goes back to the whole PR, and stays in the diff.
    #[test]
    fn c_steps_through_the_commits() {
        let mut h = with_commits();
        let _ = h.screen(120, 30);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('C'));
        assert!(commands_of(&mut h).contains(&Command::CommitDiff {
            id: queue()[0].id.clone(),
            oid: None,
        }));
        let waiting = h.screen(120, 30);
        assert!(waiting.contains("reading the commits⋯"), "{waiting}");
        assert!(
            waiting.contains("docs/SESSION.md"),
            "the PR's diff stays\n{waiting}"
        );
        commit_arrives(&mut h, 0);
        let screen = h.screen(120, 30);
        assert!(
            screen.contains("commit 1/3 aaaaaaa Hold the lock only for the swap · mkoenig · 3h ago · 1 file +1 −1"),
            "{screen}"
        );
        assert!(
            !screen.contains("docs/SESSION.md"),
            "the commit's files only\n{screen}"
        );
        // Its thread, under the line it was written on.
        let lines: Vec<&str> = screen.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.contains("84 +"))
            .unwrap_or_else(|| panic!("{screen}"));
        assert!(
            lines[at + 1].contains("This lock is held across the await."),
            "{screen}"
        );
        assert!(!screen.contains("c comment"), "no line writes\n{screen}");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('('));
        assert!(commands_of(&mut h).is_empty());
        assert!(h.screen(120, 30).contains("the first commit"));
        h.press(KeyCode::Char(')'));
        assert!(
            commands_of(&mut h).contains(&Command::CommitDiff {
                id: queue()[0].id.clone(),
                oid: Some(super::xray_view::oid('c')),
            }),
            "the merge is skipped"
        );
        assert!(h.screen(120, 30).contains("reading⋯"));
        h.press(KeyCode::Esc);
        assert_eq!(h.app.view_name(), "Diff");
        let back = h.screen(120, 30);
        assert!(
            back.contains("docs/SESSION.md") && !back.contains("commit 1/3"),
            "{back}"
        );
    }

    /// NEX-298: Esc in the pane gives the keys back and leaves commit
    /// steps alone: the next Esc leaves them, as before.
    #[test]
    fn esc_in_the_pane_stays_in_commit_steps() {
        let mut h = with_commits();
        h.press(KeyCode::Char('C'));
        commit_arrives(&mut h, 0);
        // A commit of one file offers no Tab; `t` in place of the diff.
        let _ = h.screen(80, 24);
        h.press(KeyCode::Char('t'));
        assert!(h.screen(80, 24).contains("FILES 1"));
        h.press(KeyCode::Esc);
        assert!(h.screen(160, 30).contains("commit 1/3"));
        h.press(KeyCode::Esc);
        assert!(!h.screen(160, 30).contains("commit 1/3"));
    }

    /// A merge says why its files are not shown; threads of other commits
    /// are counted, never hidden for good.
    #[test]
    fn a_merge_and_other_commits_threads_are_said() {
        let mut h = with_commits();
        h.press(KeyCode::Char('C'));
        commit_arrives(&mut h, 1);
        let screen = h.screen(160, 30);
        assert!(
            screen.contains("commit 2/3 mmmmmmm Merge main into fix-refresh · a merge, 1 file not shown: mostly the base's changes · ( ) skip it"),
            "{screen}"
        );
        assert!(screen.contains("2 threads not in this commit"), "{screen}");
        // T_1 was written on another commit: not on this one's line 84.
        assert!(
            !screen.contains("This lock is held across the await."),
            "{screen}"
        );
    }

    /// While a commit shows, or before the first comes, a save keeps the
    /// PR's own seen hunks, never an empty or the commit's set (NEX-258;
    /// review of #370).
    #[test]
    fn commit_steps_keep_the_prs_seen_marks() {
        for arrives in [true, false] {
            let mut h = with_commits();
            let _ = h.screen(120, 60);
            // The hunks stay on screen long enough to be seen (NEX-295).
            h.app.set_now(NOW + 300);
            let _ = h.screen(120, 60);
            let _ = commands_of(&mut h);
            h.press(KeyCode::Char('C'));
            if arrives {
                commit_arrives(&mut h, 0);
                let _ = h.screen(120, 60);
            }
            h.press(KeyCode::Char('q'));
            let saved: Vec<Vec<u64>> = commands_of(&mut h)
                .into_iter()
                .filter_map(|c| match c {
                    Command::SeenHunks { hunks, .. } => Some(hunks),
                    _ => None,
                })
                .collect();
            assert!(!saved.is_empty(), "a save");
            assert!(saved.iter().all(|h| !h.is_empty()), "{arrives}: {saved:?}");
        }
    }

    #[test]
    fn diff_commit_step_80x24() {
        let mut h = with_commits();
        h.press(KeyCode::Char('C'));
        commit_arrives(&mut h, 0);
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn diff_commit_step_ascii_80x24() {
        let mut h = open_pane(Theme::new(IconSet::Ascii, false), sample(), false);
        h.press(KeyCode::Char('C'));
        commit_arrives(&mut h, 0);
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn diff_commit_step_painted() {
        let mut h = open_pane(Theme::new(IconSet::Unicode, true), sample(), false);
        h.press(KeyCode::Char('C'));
        commit_arrives(&mut h, 0);
        insta::assert_snapshot!(painted(&h, 120, 20));
    }

    /// NEX-296: `sample` with three hunks in `src/session.rs`, the
    /// guard in the second, where the thread is.
    fn search_sample() -> PrDiff {
        let mut d = sample();
        d.files[0].patch = Some(
            "@@ -20,3 +20,3 @@ impl Session {\n     pub fn new() -> Self {\n-        Self { lock: Mutex::new(()) }\n+        Self { lock: Mutex::default() }\n     }\n@@ -82,4 +82,5 @@ impl Session {\n     fn refresh(&mut self) {\n         let token = cache.get();\n-        let _guard = lock.lock();\n+        let guard = lock.lock();\n+        drop(guard);\n         if token.expired() {\n@@ -120,1 +121,1 @@ impl Drop for Session {\n-    fn drop(&mut self) {}\n+    fn drop(&mut self) { self.close(); }".into(),
        );
        (d.files[0].additions, d.files[0].deletions) = (4, 3);
        d
    }

    /// The session's answer to the search the diff asks for after a
    /// frame (NEX-296), found as the session finds it.
    pub(super) fn answer_search(h: &mut Harness) {
        h.app.ask_prefetch();
        let (seq, rows, threads, query) = commands_of(h)
            .into_iter()
            .find_map(|c| match c {
                Command::DiffSearch {
                    seq,
                    rows,
                    threads,
                    query,
                } => Some((seq, rows, threads, query)),
                _ => None,
            })
            .expect("the diff asks for a search");
        let found = ngt_core::diff::find::search(&rows, &threads, &query);
        h.app.update(&Update::DiffSearched {
            seq,
            found: Ok(std::sync::Arc::new(found)),
        });
    }

    /// `/`, `text` typed, Enter.
    fn typed_search(icons: IconSet, text: &str) -> Harness {
        let mut h = diff_open_with(icons, search_sample());
        h.press(KeyCode::Char('/'));
        type_text(&mut h, text);
        h.press(KeyCode::Enter);
        h
    }

    /// `/guard` and the answer: the diff filtered to the hunk with a
    /// match.
    pub(super) fn searched(icons: IconSet) -> Harness {
        let mut h = typed_search(icons, "guard");
        answer_search(&mut h);
        h
    }

    #[test]
    fn diff_search_80x24() {
        insta::assert_snapshot!(searched(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn diff_search_200x50() {
        insta::assert_snapshot!(searched(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn diff_search_ascii_80x24() {
        insta::assert_snapshot!(searched(IconSet::Ascii).screen(80, 24));
    }

    #[test]
    fn diff_search_painted() {
        let h = in_colour(|| searched(IconSet::Unicode));
        insta::assert_snapshot!(painted(&h, 120, 20));
    }

    /// While typing: the input in the header, and what it found so far.
    #[test]
    fn diff_search_typing_80x24() {
        let mut h = diff_open_with(IconSet::Unicode, search_sample());
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "guard");
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn diff_search_no_match_ascii_80x24() {
        let mut h = typed_search(IconSet::Ascii, "nowhere");
        answer_search(&mut h);
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// NEX-296: a match is underlined in the warn tone, in code, in the
    /// path and in thread text; changed words keep reverse video. Esc
    /// shows every file again, with the same line on top.
    #[test]
    fn diff_search_marks_matches_and_esc_shows_all() {
        let mut h = in_colour(|| typed_search(IconSet::Unicode, "lock"));
        answer_search(&mut h);
        let screen = h.screen(120, 30);
        let back = h.drawn(120, 30);
        let buf = back.buffer();
        let underlined = |y: u16, text: &str| {
            let row: String = (0..120).map(|x| buf[(x, y)].symbol().to_owned()).collect();
            let byte = row
                .find(text)
                .unwrap_or_else(|| panic!("no {text}\n{screen}"));
            let x = row[..byte].chars().count() as u16;
            (x..x + text.chars().count() as u16).all(|x| {
                buf[(x, y)]
                    .modifier
                    .contains(ratatui::style::Modifier::UNDERLINED)
            })
        };
        let row_of = |text: &str| {
            screen
                .lines()
                .position(|l| l.contains(text))
                .unwrap_or_else(|| panic!("no {text}\n{screen}")) as u16
        };
        assert!(underlined(row_of("lock.lock()"), "lock"), "{screen}");
        assert!(underlined(row_of("src/lock.rs"), "lock"), "{screen}");
        assert!(
            underlined(row_of("This lock is held"), "lock"),
            "thread text\n{screen}"
        );
        let top = |h: &Harness| {
            h.screen(120, 30)
                .lines()
                .nth(3)
                .unwrap_or_default()
                .to_owned()
        };
        for _ in 0..4 {
            h.press(KeyCode::Char('j'));
        }
        let before = top(&h);
        h.press(KeyCode::Esc);
        let after = h.screen(120, 30);
        assert!(
            after.contains("docs/SESSION.md"),
            "every file shows\n{after}"
        );
        assert_eq!(top(&h), before, "{after}");
    }

    fn space_hidden(icons: IconSet) -> Harness {
        let mut h = open_pane(Theme::new(icons, false), space_sample(), false);
        h.press(KeyCode::Char('W'));
        h
    }

    #[test]
    fn diff_whitespace_hidden_80x24() {
        insta::assert_snapshot!(space_hidden(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn diff_whitespace_hidden_ascii_80x24() {
        insta::assert_snapshot!(space_hidden(IconSet::Ascii).screen(80, 24));
    }

    #[test]
    fn diff_whitespace_hidden_painted() {
        let mut h = open_pane(Theme::new(IconSet::Unicode, true), space_sample(), false);
        h.press(KeyCode::Char('W'));
        insta::assert_snapshot!(painted(&h, 120, 20));
    }

    #[test]
    fn files_pane_140x35() {
        insta::assert_snapshot!(with_pane(Theme::new(IconSet::Unicode, false)).screen(140, 35));
    }

    #[test]
    fn files_pane_ascii_140x35() {
        insta::assert_snapshot!(with_pane(Theme::new(IconSet::Ascii, false)).screen(140, 35));
    }

    /// The pane in colour: status letters in their tones, seen marks,
    /// `V` faint and in warn when the file changed since it was viewed.
    #[test]
    fn files_pane_painted() {
        let h = with_pane(Theme::new(IconSet::Unicode, true));
        insta::assert_snapshot!(painted(&h, 140, 35));
    }

    /// The pane with the keys, in theme `t` (NEX-298).
    pub(super) fn focused_in(t: Theme) -> Harness {
        let mut h = with_pane(t);
        h.press(KeyCode::Tab);
        h
    }

    pub(super) fn focused(icons: IconSet) -> Harness {
        focused_in(Theme::new(icons, false))
    }

    /// The row under the pane's cursor; empty with no cursor.
    fn cursor_row(screen: &str) -> String {
        pane_of(screen)
            .into_iter()
            .find(|l| l.starts_with(['›', '>']))
            .unwrap_or_default()
    }

    /// The diff's part of each screen row: what is right of the pane's bar.
    fn diff_of(screen: &str) -> Vec<String> {
        screen
            .lines()
            .filter_map(|l| l.split_once('│').map(|(_, d)| d.to_owned()))
            .collect()
    }

    /// The keys the header offers, by hint.
    fn hints(h: &Harness) -> Vec<&'static str> {
        h.app.hints().iter().map(|(e, _)| e.hint).collect()
    }

    #[test]
    fn diff_pane_focus_80x24() {
        insta::assert_snapshot!(focused(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn diff_pane_focus_140x35() {
        insta::assert_snapshot!(focused(IconSet::Unicode).screen(140, 35));
    }

    #[test]
    fn diff_pane_focus_200x50() {
        insta::assert_snapshot!(focused(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn diff_pane_focus_ascii_140x35() {
        insta::assert_snapshot!(focused(IconSet::Ascii).screen(140, 35));
    }

    #[test]
    fn diff_pane_focus_ascii_80x24() {
        insta::assert_snapshot!(focused(IconSet::Ascii).screen(80, 24));
    }

    #[test]
    fn diff_pane_focus_painted() {
        let h = focused_in(Theme::new(IconSet::Unicode, true));
        insta::assert_snapshot!(painted(&h, 140, 35));
    }

    /// `/` in the pane, with some text.
    fn pane_filter(icons: IconSet) -> Harness {
        let mut h = focused(icons);
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "lock");
        h
    }

    #[test]
    fn diff_pane_filter_80x24() {
        insta::assert_snapshot!(pane_filter(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn diff_pane_filter_140x35() {
        insta::assert_snapshot!(pane_filter(IconSet::Unicode).screen(140, 35));
    }

    #[test]
    fn diff_pane_filter_200x50() {
        insta::assert_snapshot!(pane_filter(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn diff_pane_filter_ascii_80x24() {
        insta::assert_snapshot!(pane_filter(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-298: Tab gives the pane the keys, on the file in view: a bold
    /// title, a cursor, its own hints. `j`/`k` move the cursor and leave
    /// the diff alone. Tab gives the keys back, and `j` scrolls again.
    #[test]
    fn tab_gives_the_pane_the_keys_and_takes_them_back() {
        use ratatui::style::Modifier;
        let bold = |h: &Harness| {
            let drawn = h.drawn(140, 34);
            let buf = drawn.buffer();
            let row = (0..34)
                .find(|y| (0..20).any(|x| buf[(x, *y)].symbol() == "F"))
                .expect("the pane's title");
            let x = (0..20).find(|x| buf[(*x, row)].symbol() == "F").unwrap();
            buf[(x, row)].modifier.contains(Modifier::BOLD)
        };
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        let before = h.screen(140, 35);
        assert_eq!(cursor_row(&before), "");
        assert!(!bold(&h));
        assert!(hints(&h).contains(&"tab"), "{:?}", hints(&h));

        h.press(KeyCode::Tab);
        let focus = h.screen(140, 35);
        assert!(cursor_row(&focus).contains("session.rs"), "{focus}");
        assert!(bold(&h));
        let offered = hints(&h);
        for hint in ["j/k", "enter", "/", "z", "tab/esc", "?"] {
            assert!(offered.contains(&hint), "{hint}: {offered:?}");
        }
        for hint in ["]/[", "n/N", "tab", "esc"] {
            assert!(!offered.contains(&hint), "{hint}: {offered:?}");
        }

        h.press(KeyCode::Char('k'));
        let moved = h.screen(140, 35);
        assert!(cursor_row(&moved).contains("lock.rs"), "{moved}");
        assert_eq!(diff_of(&moved), diff_of(&focus));

        h.press(KeyCode::Tab);
        let back = h.screen(140, 35);
        assert_eq!(cursor_row(&back), "");
        assert_eq!(diff_of(&back), diff_of(&focus));
        h.press(KeyCode::Char('j'));
        assert_ne!(diff_of(&h.screen(140, 35)), diff_of(&focus));
    }

    /// NEX-298: Enter jumps the diff to the chosen file and gives the keys
    /// back. Esc gives them back too, and stays in the diff.
    #[test]
    fn enter_in_the_pane_jumps_and_gives_the_keys_back() {
        let mut h = focused(IconSet::Unicode);
        let before = h.screen(140, 35);
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Enter);
        let screen = h.screen(140, 35);
        assert_eq!(cursor_row(&screen), "");
        assert_ne!(diff_of(&screen), diff_of(&before));
        assert!(
            diff_of(&screen)[0].contains("src/lock.rs"),
            "the file's header on the first row:\n{screen}"
        );
        assert!(hints(&h).contains(&"]/["), "{:?}", hints(&h));

        h.press(KeyCode::Tab);
        let depth = h.app.depth();
        h.press(KeyCode::Esc);
        assert_eq!(h.app.depth(), depth);
        assert_eq!(cursor_row(&h.screen(140, 35)), "");
        h.press(KeyCode::Tab);
        h.press(KeyCode::Char('q'));
        assert_eq!(h.app.depth(), depth, "q does what Esc does");
        assert_eq!(cursor_row(&h.screen(140, 35)), "");
    }

    /// NEX-298: below 100 columns the tree shows in place of the diff, and
    /// it has the keys: `j` no longer scrolls a diff you cannot see. Tab
    /// or `t` brings the diff back where it was; Enter at the chosen file.
    #[test]
    fn a_narrow_tree_takes_the_keys() {
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        let diff = h.screen(80, 24);
        assert!(!diff.contains("FILES 7"), "{diff}");
        for open in [KeyCode::Char('t'), KeyCode::Tab] {
            h.press(open);
            let screen = h.screen(80, 24);
            assert!(screen.contains("FILES 7"), "{screen}");
            assert!(
                cursor_row_narrow(&screen).contains("session.rs"),
                "{screen}"
            );
            h.press(KeyCode::Char('k'));
            let screen = h.screen(80, 24);
            assert!(cursor_row_narrow(&screen).contains("lock.rs"), "{screen}");
            h.press(KeyCode::Char('j'));
            h.press(open);
            assert_eq!(h.screen(80, 24), diff);
        }
        h.press(KeyCode::Tab);
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Enter);
        let screen = h.screen(80, 24);
        assert!(!screen.contains("FILES 7"), "{screen}");
        assert!(screen.contains("src/lock.rs"), "{screen}");
    }

    /// The row under the cursor of a tree in place: no bar beside it.
    fn cursor_row_narrow(screen: &str) -> String {
        screen
            .lines()
            .map(|l| l.trim_matches('"'))
            .find(|l| l.starts_with('›'))
            .unwrap_or_default()
            .to_owned()
    }

    /// NEX-298: a tree open beside the diff never stays in its place
    /// without the keys when the terminal narrows: the diff shows, and it
    /// has them.
    #[test]
    fn a_tree_beside_the_diff_gives_way_on_a_narrow_screen() {
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        let _ = h.screen(120, 34);
        h.press(KeyCode::Char('t'));
        assert!(h.screen(120, 34).contains("FILES 7"));
        let narrow = h.screen(80, 24);
        assert!(!narrow.contains("FILES 7"), "{narrow}");
        h.press(KeyCode::Char('j'));
        assert_ne!(h.screen(80, 24), narrow);
        assert!(h.screen(120, 34).contains("FILES 7"));
    }

    /// NEX-298: a hidden pane shows while it has the keys, and hides again
    /// after. That is no change of the account's choice.
    #[test]
    fn tab_shows_a_hidden_pane_for_as_long_as_it_has_the_keys() {
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        no_pane(&mut h);
        assert!(!h.screen(200, 34).contains("FILES 7"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Tab);
        assert!(h.screen(200, 34).contains("FILES 7"));
        h.press(KeyCode::Tab);
        assert!(!h.screen(200, 34).contains("FILES 7"));
        assert!(
            !commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::HideDiffFiles(_)))
        );
    }

    /// NEX-298: `t` in the pane hides it, for the account as before, and
    /// the keys go back to the diff.
    #[test]
    fn t_in_the_pane_hides_it_and_gives_the_keys_back() {
        let mut h = focused(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('t'));
        assert!(commands_of(&mut h).contains(&Command::HideDiffFiles(true)));
        assert!(!h.screen(140, 35).contains("FILES 7"));
        assert!(hints(&h).contains(&"]/["), "{:?}", hints(&h));
    }

    /// NEX-298: `z` opens and folds the generated group from the pane. The
    /// cursor stays on the group, and on a file the group folds away it
    /// goes to the group. Enter on the group goes to its first file.
    #[test]
    fn z_in_the_pane_keeps_the_cursor_on_its_row() {
        let mut h = focused(IconSet::Unicode);
        h.press(KeyCode::Char('G'));
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("▸ generated"), "{screen}");
        h.press(KeyCode::Char('z'));
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("▾ generated"), "{screen}");
        h.press(KeyCode::Char('G'));
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("package-lock"), "{screen}");
        h.press(KeyCode::Char('z'));
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("▸ generated"), "{screen}");
        assert!(!screen.contains("package-lock.json  "), "{screen}");
        h.press(KeyCode::Enter);
        let screen = h.screen(140, 35);
        assert_eq!(cursor_row(&screen), "");
        assert!(diff_of(&screen)[0].contains("Cargo.lock"), "{screen}");
    }

    /// NEX-298: `/` in the pane filters the names, with their folders; a
    /// folded generated file shows too. Letters go to the text, arrows
    /// move, Enter jumps. The text does not come back, and the cursor
    /// stands on the group that folds the chosen file.
    #[test]
    fn slash_in_the_pane_filters_the_names() {
        let mut h = pane_filter(IconSet::Unicode);
        let screen = h.screen(140, 35);
        let pane = pane_of(&screen).join("\n");
        assert!(pane.contains("3 of 7"), "{screen}");
        for name in ["src/", "lock.rs", "Cargo.lock", "package-lock.json"] {
            assert!(pane.contains(name), "{name}: {screen}");
        }
        for name in ["session.rs", "logo.png", "assets/", "docs/"] {
            assert!(!pane.contains(name), "{name}: {screen}");
        }
        assert!(cursor_row(&screen).contains("lock.rs"), "{screen}");
        assert_eq!(hints(&h), ["enter", "up/down", "esc", "tab"]);
        h.press(KeyCode::Down);
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("Cargo.lock"), "{screen}");
        h.press(KeyCode::Enter);
        let screen = h.screen(140, 35);
        assert!(diff_of(&screen)[0].contains("Cargo.lock"), "{screen}");
        h.press(KeyCode::Tab);
        let screen = h.screen(140, 35);
        assert!(screen.contains("FILES 7"), "{screen}");
        assert!(cursor_row(&screen).contains("generated"), "{screen}");

        // Esc on a file the group folds: the cursor stands on the group.
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "lock");
        h.press(KeyCode::Down);
        h.press(KeyCode::Esc);
        let screen = h.screen(140, 35);
        assert!(screen.contains("FILES 7"), "{screen}");
        assert!(cursor_row(&screen).contains("generated"), "{screen}");
    }

    /// NEX-298: a filter with no match says so, and Enter does nothing.
    /// Esc clears it and the pane keeps the keys, with the cursor where
    /// `/` found it; a second Esc leaves. A paste filters as typing does.
    #[test]
    fn esc_clears_the_pane_filter_first() {
        let mut h = focused(IconSet::Unicode);
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "zzzz");
        assert!(h.screen(140, 35).contains("No file matches."));
        h.press(KeyCode::Enter);
        assert!(h.screen(140, 35).contains("No file matches."));
        h.press(KeyCode::Esc);
        let screen = h.screen(140, 35);
        assert!(screen.contains("FILES 7"), "{screen}");
        assert!(cursor_row(&screen).contains("lock.rs"), "{screen}");
        // Text typed and erased chose nothing either.
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "s");
        h.press(KeyCode::Backspace);
        h.press(KeyCode::Esc);
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("lock.rs"), "{screen}");
        h.press(KeyCode::Char('/'));
        h.app.handle_paste("logo");
        let screen = h.screen(140, 35);
        assert!(screen.contains("1 of 7"), "{screen}");
        h.press(KeyCode::Esc);
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("logo.png"), "{screen}");
        h.press(KeyCode::Esc);
        assert_eq!(cursor_row(&h.screen(140, 35)), "");
    }

    /// NEX-298: the pane's `/` and the diff's `/` stay apart. A name filter
    /// searches nothing and leaves the hunk filter on; the diff's `/` still
    /// filters hunks after it, and Esc there still clears them.
    #[test]
    fn the_panes_filter_and_the_diffs_filter_stay_apart() {
        let mut h = searched(IconSet::Unicode);
        let filtered = h.screen(200, 34);
        assert!(filtered.contains("guard"), "{filtered}");
        h.press(KeyCode::Tab);
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "lock");
        let _ = h.screen(200, 34);
        h.app.ask_prefetch();
        assert!(
            !commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::DiffSearch { .. }))
        );
        h.press(KeyCode::Esc);
        h.press(KeyCode::Esc);
        let esc = |h: &Harness| h.app.hints().iter().any(|(e, _)| e.label == "clear filter");
        assert!(esc(&h), "the hunk filter stays");
        h.press(KeyCode::Char('/'));
        assert_eq!(h.app.hints()[0].0.label, "apply");
        h.press(KeyCode::Enter);
        h.press(KeyCode::Esc);
        assert!(!esc(&h), "Esc in the diff clears it");
        assert_eq!(h.app.view_name(), "Diff");
    }

    /// NEX-298: a file `/` folds has no place to jump to: the note says
    /// so, as `f` did.
    #[test]
    fn enter_on_a_file_the_diffs_filter_folds_says_so() {
        let mut h = searched(IconSet::Unicode);
        let _ = h.screen(200, 34);
        h.press(KeyCode::Tab);
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "logo");
        h.press(KeyCode::Enter);
        let screen = h.screen(200, 34);
        assert!(screen.contains("no match in that file"), "{screen}");
    }

    /// NEX-298: a new order or a new push under the open pane keeps the
    /// cursor on its file; a file that is gone gives the row in its place.
    #[test]
    fn the_panes_cursor_follows_its_file_into_a_new_diff() {
        use ngt_core::diff::order::Order;
        use ngt_core::diff::rows::DiffRows;
        let mut h = focused(IconSet::Unicode);
        h.press(KeyCode::Char('k'));
        h.app.update(&Update::Diff {
            id: queue()[0].id.clone(),
            diff: std::sync::Arc::new(DiffRows::ordered(generated_sample(), Order::Largest)),
            current: true,
        });
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("src/lock.rs"), "{screen}");
        let mut fewer = generated_sample();
        fewer.files.retain(|f| f.path != "src/lock.rs");
        h.app.update(&Update::Diff {
            id: queue()[0].id.clone(),
            diff: std::sync::Arc::new(DiffRows::new(fewer)),
            current: true,
        });
        let screen = h.screen(140, 35);
        assert!(
            !pane_of(&screen).join("\n").contains("lock.rs  "),
            "{screen}"
        );
        assert_ne!(cursor_row(&screen), "", "{screen}");
    }

    /// NEX-298: `f` stays for one release as Tab and `/`. It leaves a note,
    /// is out of the header but in the help, opens on the file in view, and
    /// Esc closes the whole of it, as Esc closed the picker. The header
    /// says so. Inside the pane `f` is `/`, with the note.
    #[test]
    fn f_is_an_alias_for_one_release() {
        let esc = |h: &Harness| {
            let hints = h.app.hints();
            let esc = hints.iter().find(|(e, _)| e.hint == "esc");
            esc.map(|(e, _)| e.label).unwrap_or_default()
        };
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        assert!(!hints(&h).contains(&"f"), "{:?}", hints(&h));
        assert!(offers(&mut h, "f", "filter file names"));
        h.press(KeyCode::Char('f'));
        let screen = h.screen(140, 35);
        assert!(
            screen.contains("use tab, then / · f goes in the next release"),
            "{screen}"
        );
        assert!(cursor_row(&screen).contains("session.rs"), "{screen}");
        assert_eq!(esc(&h), "back");
        type_text(&mut h, "logo");
        assert!(h.screen(140, 35).contains("1 of 7"));
        h.press(KeyCode::Esc);
        assert_eq!(cursor_row(&h.screen(140, 35)), "");
        assert!(hints(&h).contains(&"]/["), "{:?}", hints(&h));

        // In the pane it is `/`: Esc clears, and the pane keeps the keys.
        h.press(KeyCode::Tab);
        h.press(KeyCode::Char('f'));
        let screen = h.screen(140, 35);
        assert!(screen.contains("f goes in the next release"), "{screen}");
        assert_eq!(esc(&h), "clear");
        h.press(KeyCode::Esc);
        assert_ne!(cursor_row(&h.screen(140, 35)), "");
    }

    /// NEX-298: the name filter counts files. With no text it says all of
    /// them, generated files folded or open, and after a backspace too.
    #[test]
    fn the_name_filter_counts_files() {
        for open in [false, true] {
            let mut h = focused(IconSet::Unicode);
            if open {
                h.press(KeyCode::Char('z'));
            }
            h.press(KeyCode::Char('/'));
            let screen = h.screen(140, 35);
            assert!(screen.contains("7 of 7"), "{screen}");
            type_text(&mut h, "lock");
            assert!(h.screen(140, 35).contains("3 of 7"));
            for _ in 0..4 {
                h.press(KeyCode::Backspace);
            }
            let screen = h.screen(140, 35);
            assert!(screen.contains("7 of 7"), "{screen}");
        }
    }

    /// NEX-298: `[` and `]` are hunks in the diff. In the pane they say
    /// where the diff's keys are, and never close the diff.
    #[test]
    fn brackets_in_the_pane_stay_in_the_diff() {
        let mut h = focused(IconSet::Unicode);
        let depth = h.app.depth();
        for key in ['[', ']'] {
            h.press(KeyCode::Char(key));
            assert_eq!(h.app.depth(), depth);
            let screen = h.screen(140, 35);
            assert!(screen.contains("tab goes back to the diff"), "{screen}");
            assert_ne!(cursor_row(&screen), "", "{screen}");
        }
    }

    /// NEX-298: a key of the diff in the pane says where the keys are, and
    /// moves nothing; `}` says this, not that it is the last file.
    #[test]
    fn the_diffs_keys_in_the_pane_say_where_they_work() {
        for key in ['n', 'v', 'r', 'O', '}'] {
            let mut h = focused(IconSet::Unicode);
            let before = diff_of(&h.screen(140, 35));
            let _ = commands_of(&mut h);
            h.press(KeyCode::Char(key));
            let screen = h.screen(140, 35);
            assert!(
                screen.contains("tab goes back to the diff"),
                "{key}: {screen}"
            );
            assert_eq!(diff_of(&screen), before, "{key}");
            assert_eq!(commands_of(&mut h), [], "{key}");
        }
    }

    /// NEX-298: Tab goes back from the name input too, as its hint says,
    /// and a text that chose nothing leaves the row as `/` found it.
    #[test]
    fn tab_in_the_name_filter_goes_back_to_the_diff() {
        let mut h = focused(IconSet::Unicode);
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "s");
        h.press(KeyCode::Backspace);
        h.press(KeyCode::Tab);
        assert_eq!(cursor_row(&h.screen(140, 35)), "");
        assert!(hints(&h).contains(&"]/["), "{:?}", hints(&h));
        h.press(KeyCode::Tab);
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("lock.rs"), "{screen}");
    }

    /// NEX-298: a resize across 100 columns keeps the keys and the cursor:
    /// the tree goes in place of the diff, and beside it again.
    #[test]
    fn the_pane_keeps_the_keys_across_100_columns() {
        let mut h = focused(IconSet::Unicode);
        h.press(KeyCode::Char('k'));
        let wide = h.screen(120, 34);
        assert!(cursor_row(&wide).contains("lock.rs"), "{wide}");
        let narrow = h.screen(80, 24);
        assert!(narrow.contains("FILES 7"), "{narrow}");
        assert!(cursor_row_narrow(&narrow).contains("lock.rs"), "{narrow}");
        h.press(KeyCode::Char('k'));
        let narrow = h.screen(80, 24);
        assert!(cursor_row_narrow(&narrow).contains("big.json"), "{narrow}");
        let wide = h.screen(120, 34);
        assert!(cursor_row(&wide).contains("big.json"), "{wide}");
    }

    /// NEX-298 (coordinator's call): a cursor that never moved is no
    /// choice. Tab and Tab, then `}`: Tab starts on the file in view. A
    /// move, or Enter, is remembered.
    #[test]
    fn an_unmoved_cursor_keeps_no_memory() {
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        h.press(KeyCode::Tab);
        h.press(KeyCode::Tab);
        for _ in 0..3 {
            h.press(KeyCode::Char('}'));
        }
        h.press(KeyCode::Tab);
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("SESSION.md"), "{screen}");
        // Enter on it is a choice, unmoved or not.
        h.press(KeyCode::Enter);
        h.press(KeyCode::Char('{'));
        h.press(KeyCode::Tab);
        let screen = h.screen(140, 35);
        assert!(cursor_row(&screen).contains("SESSION.md"), "{screen}");
    }

    /// NEX-298: with `[ui] cursor = "selection"` a chosen thread on screen
    /// does not take the cursor from the pane that has the keys.
    #[test]
    fn the_terminal_cursor_stays_on_the_panes_row() {
        use ngt_core::config::Cursor;
        let mut h = with_pane(Theme::new(IconSet::Unicode, false));
        h.press(KeyCode::Char('n'));
        h.press(KeyCode::Tab);
        h.app.set_cursor(Cursor::Selection);
        let drawn = h.drawn(140, 35);
        let at = drawn.cursor_position();
        assert_eq!(at.x, 0, "{drawn}");
        assert_eq!(drawn.buffer()[(0, at.y)].symbol(), "›", "{drawn}");
    }

    /// NEX-258: `O` asks the session for the next order. In it, the tree
    /// is a flat list by whole path, largest first and the generated
    /// files last; its head names the order. The file on top stays.
    #[test]
    fn the_order_key_lists_the_largest_files_first() {
        use ngt_core::diff::order::Order;
        let mut h = with_tree(IconSet::Unicode);
        let before = h.screen(140, 35);
        assert!(before.contains("order path"), "{before}");
        h.press(KeyCode::Char('O'));
        let asked: Vec<Order> = commands_of(&mut h)
            .into_iter()
            .filter_map(|c| match c {
                Command::DiffOrder { order, .. } => Some(order),
                _ => None,
            })
            .collect();
        assert_eq!(asked, [Order::Largest]);
        h.app.update(&Update::Diff {
            id: queue()[0].id.clone(),
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::ordered(
                generated_sample(),
                Order::Largest,
            )),
            current: true,
        });
        let _ = h.screen(140, 35);
        insta::assert_snapshot!(h.screen(140, 35));
    }

    /// NEX-158: `d` in the list opens the diff and asks for the PR's
    /// detail too. Its threads mark their lines when the detail arrives
    /// after the diff. Back on the list, the PR's refresh stops.
    #[test]
    fn d_in_the_list_opens_the_diff_and_marks_threads_that_come_later() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        no_pane(&mut h);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('d'));
        let id = queue()[0].id.clone();
        let asked = commands_of(&mut h);
        assert!(asked.contains(&Command::Open(id.clone())), "{asked:?}");
        assert!(asked.contains(&Command::OpenDiff(id.clone())), "{asked:?}");
        assert_eq!(h.app.depth(), 2);
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(sample())),
            current: true,
        });
        // Narrower than the split view (NEX-177): one line per row.
        let before = h.screen(150, 50);
        assert!(!before.contains("1 thread"), "{before}");
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        let after = h.screen(150, 50);
        assert!(after.contains("+2 −1 · 1 thread"), "{after}");
        assert!(
            after.lines().any(|l| l.starts_with("\"▌◉   84 +")),
            "{after}"
        );
        h.press(KeyCode::Esc);
        assert_eq!(h.app.depth(), 1);
        assert!(commands_of(&mut h).contains(&Command::Close));
    }

    /// Leaving the diff goes back to the PR, which stays open (no Close);
    /// leaving the PR closes it.
    #[test]
    fn back_from_the_diff_keeps_the_pr_open() {
        let mut h = diff_open(IconSet::Unicode);
        h.press(KeyCode::Esc);
        assert!(!commands_of(&mut h).contains(&Command::Close));
        assert!(h.screen(80, 24).contains("Fix token refresh race"));
        h.press(KeyCode::Esc);
        assert!(commands_of(&mut h).contains(&Command::Close));
    }

    /// A stored diff for an old head says the PR moved; a failed update
    /// says so and keeps the old diff on screen.
    #[test]
    fn an_old_diff_says_the_pr_moved() {
        let mut h = diff_open(IconSet::Unicode);
        let id = queue()[0].id.clone();
        h.app.update(&Update::Diff {
            id: id.clone(),
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(sample())),
            current: false,
        });
        let screen = h.screen(200, 50);
        assert!(screen.contains("the PR has moved"), "{screen}");
        let header = screen.lines().next().unwrap_or_default();
        assert!(header.contains("updating · data from 2m ago"), "{screen}");
        h.app.update(&Update::DiffFailed {
            id,
            message: "cannot reach github.com: timed out".into(),
        });
        let screen = h.screen(200, 50);
        assert!(screen.contains("sync failed: cannot reach"), "{screen}");
        let header = screen.lines().next().unwrap_or_default();
        assert!(
            header.contains("✗ data from 2m ago · sync failed"),
            "{screen}"
        );
        assert!(screen.contains("src/session.rs"), "{screen}");
    }
}

mod activity_view {
    use super::*;
    use ngt_core::events::{EventRecord, Feed, FeedRow, Filter, Since};

    fn row(id: u64, repo: &str, kind: &str, git_ref: &str, who: &str, ago: i64) -> FeedRow {
        FeedRow {
            event: EventRecord {
                key: format!("activity:{id}"),
                repo_db_id: 1,
                kind: kind.into(),
                git_ref: git_ref.into(),
                before_oid: Some(format!("{id:x}").repeat(40)[..40].to_owned()),
                after_oid: Some(if kind == "branch_deletion" {
                    "0".repeat(40)
                } else {
                    format!("{:x}", id + 1).repeat(40)[..40].to_owned()
                }),
                actor_login: Some(who.into()),
                actor_db_id: Some(1),
                occurred_at: String::new(),
                occurred_at_ms: NOW - ago,
            },
            repo: repo.into(),
            seq: id as i64,
            pr: None,
            commits: None,
            pr_size: None,
            // Stored after my last look: the newest ones, and event 3,
            // which GitHub timed earlier but ngt stored late.
            new: id >= 7 || id == 3,
        }
    }

    pub(super) fn feed() -> Feed {
        let mut f = Feed {
            filter: Default::default(),
            rows: vec![
                row(
                    9,
                    "cli/cli",
                    "push",
                    "refs/heads/trunk",
                    "BagToad",
                    20 * MIN,
                ),
                row(
                    8,
                    "cli/cli",
                    "pr_merge",
                    "refs/heads/trunk",
                    "BagToad",
                    21 * MIN,
                ),
                row(
                    7,
                    "org/api-gateway",
                    "force_push",
                    "refs/heads/fix-race",
                    "lena-s",
                    2 * HOUR,
                ),
                // 23:30 UTC yesterday is 01:30 today in UTC+2.
                row(
                    3,
                    "org/api-gateway",
                    "push",
                    "refs/heads/night",
                    "lena-s",
                    10 * HOUR + 41 * MIN,
                ),
                row(
                    6,
                    "org/web-app",
                    "push",
                    "refs/heads/main",
                    "mkoenig",
                    17 * HOUR,
                ),
                row(
                    5,
                    "org/web-app",
                    "merge_queue_merge",
                    "refs/heads/main",
                    "mkoenig",
                    18 * HOUR,
                ),
                row(
                    4,
                    "org/infra",
                    "push",
                    "refs/tags/v1.4.0",
                    "jdoe",
                    40 * HOUR,
                ),
            ],
            total: 7,
            hidden: 312,
            repos: 5,
            failing: 1,
            unsynced: 0,
            synced_at_ms: Some(NOW - 2 * MIN),
            complete_since_ms: Some(NOW - 90 * 24 * HOUR),
            history: Default::default(),
            since_ms: Some(NOW - 7 * 24 * HOUR),
            last_looked: Some(ngt_core::events::Look {
                at_ms: NOW - 3 * HOUR,
                cursor: 6,
                cache_id: "c1".into(),
            }),
            new_count: 4,
            cursor: 9,
            cache_id: "c1".into(),
            look_lost: false,
            problem: None,
            heat: Default::default(),
        };
        // NEX-162: a landing with its PR and commits, a force push on a
        // PR's branch, and a branch push linked by its head.
        (f.rows[1].pr, f.rows[1].commits) = (Some(14437), Some(3));
        f.rows[1].pr_size = Some(ngt_core::cache::Size {
            additions: 120,
            deletions: 30,
            changed_files: 4,
        });
        f.rows[2].pr = Some(4812);
        f.rows[3].pr = Some(4790);
        f
    }

    #[test]
    fn activity_keeps_pr_counts_visible_at_normal_widths() {
        let mut h = opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        for width in [80, 120, 200] {
            let screen = h.screen(width, 24);
            let row = screen.lines().find(|line| line.contains("merged")).unwrap();
            assert!(
                row.contains("#14437") && row.contains("+120") && row.contains("−30"),
                "{width}: {screen}"
            );
            assert!(screen.contains("3 commits"), "{screen}");
        }
        h.press(KeyCode::Char('j'));
        assert!(h.screen(80, 24).contains("PR size not known"));
    }

    /// Older reads keep good data and selection, also across a failed read.
    #[test]
    fn older_activity_keeps_the_selection_and_last_good_window() {
        let mut h = opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('m'));
        let wanted = feed().filter.older(feed().total).unwrap();
        assert!(commands_of(&mut h).contains(&Command::Activity {
            filter: wanted.clone(),
            pinned: Some(feed().last_looked),
        }));
        let pending = h.screen(200, 24);
        assert!(pending.contains("last 7 days"), "{pending}");
        assert!(pending.contains("reading older data"), "{pending}");
        h.app.update(&Update::ActivityFailed {
            filter: wanted.clone(),
            message: "cache read failed".into(),
        });
        let failed = h.screen(200, 24);
        assert!(failed.contains("last 7 days"), "{failed}");
        assert!(failed.contains("cache read failed"), "{failed}");
        h.press(KeyCode::Char('m'));
        assert!(commands_of(&mut h).contains(&Command::Activity {
            filter: wanted.clone(),
            pinned: Some(feed().last_looked),
        }));
        let mut f = feed();
        f.filter = wanted;
        f.rows.push(row(
            1,
            "cli/cli",
            "push",
            "refs/heads/main",
            "actor",
            10 * DAY,
        ));
        h.app.update(&Update::Activity(Box::new(f)));
        h.app.update(&Update::Activity(Box::new(feed())));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert!(
            commands_of(&mut h).contains(&Command::Find(ngt_core::grammar::PrTarget::Ref {
                host: None,
                full_name: "cli/cli".into(),
                number: 14437
            }))
        );
        h.press(KeyCode::Char('G'));
        let screen = h.screen(200, 24);
        assert!(screen.contains("last 14 days"), "{screen}");
        assert!(screen.contains("Mon 14 Sep 12:11"), "{screen}");
    }

    /// A late opening read must not replace a larger read of the same window.
    #[test]
    fn a_late_activity_read_cannot_shrink_the_same_window() {
        let mut h = opened(IconSet::Unicode);
        let mut small = feed();
        small.rows = (2..=2_001)
            .rev()
            .map(|id| {
                row(
                    id,
                    "cli/cli",
                    "push",
                    "refs/heads/main",
                    "actor",
                    3_000 - id as i64,
                )
            })
            .collect();
        small.total = 2_001;
        h.app.update(&Update::Activity(Box::new(small.clone())));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('m'));
        let wanted = small.filter.older(small.total).unwrap();
        assert_eq!(wanted.since, small.filter.since);
        assert_eq!(wanted.limit, 4_000);
        assert!(commands_of(&mut h).contains(&Command::Activity {
            filter: wanted.clone(),
            pinned: Some(small.last_looked.clone()),
        }));
        let mut large = small.clone();
        large.filter = wanted;
        large
            .rows
            .push(row(1, "cli/cli", "push", "refs/heads/main", "actor", 3_000));
        h.app.update(&Update::Activity(Box::new(large)));
        h.app.update(&Update::Activity(Box::new(small)));
        h.press(KeyCode::Char('G'));
        h.press(KeyCode::Char('o'));
        let urls: Vec<_> = browsed(&mut h)
            .iter()
            .map(|p| ngt_core::web::url(p, &Host::github_com()).unwrap())
            .collect();
        assert_eq!(
            urls,
            [format!(
                "https://github.com/cli/cli/compare/{}..{}",
                "1".repeat(40),
                "2".repeat(40)
            )]
        );
    }

    /// NEX-162: an event names its PR and how many commits it landed.
    #[test]
    fn events_link_to_their_pr_and_count_commits() {
        let screen = opened(IconSet::Unicode).screen(120, 24);
        let line = |who: &str, what: &str| {
            screen
                .lines()
                .find(|l| l.contains(who) && l.contains(what))
                .unwrap_or_else(|| panic!("no {what} in\n{screen}"))
                .to_owned()
        };
        assert!(line("BagToad", "merged").contains("#14437 · 3 commits"));
        assert!(line("lena-s", "force-push").contains("#4812"));
        assert!(!line("BagToad", "push ").contains('#'), "not linked");
    }

    /// NEX-70 (founder, 2026-09-27): `o` opens what a push changed, the
    /// commit a merge put there, and nothing for a deleted branch. The
    /// cursor moves over events only. NEX-244: a push opens the change
    /// from its old head to its new one (two dots). Three dots diff from
    /// the merge base: after a force push they show the base's work as
    /// the push's.
    #[test]
    fn o_opens_the_push_or_the_commit() {
        let hex = |n: u64| format!("{n:x}").repeat(40)[..40].to_owned();
        let mut h = opened(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('o'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('o'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('o'));
        let urls: Vec<String> = browsed(&mut h)
            .iter()
            .map(|p| ngt_core::web::url(p, &Host::github_com()).unwrap())
            .collect();
        assert_eq!(
            urls,
            [
                format!("https://github.com/cli/cli/compare/{}..{}", hex(9), hex(10)),
                format!("https://github.com/cli/cli/commit/{}", hex(9)),
                format!(
                    "https://github.com/org/api-gateway/compare/{}..{}",
                    hex(7),
                    hex(8)
                ),
            ]
        );
        let mut gone = feed();
        gone.rows[0] = row(
            9,
            "cli/cli",
            "branch_deletion",
            "refs/heads/x",
            "BagToad",
            MIN,
        );
        h.app.update(&Update::Activity(Box::new(gone)));
        h.press(KeyCode::Char('g'));
        // NEX-280: not offered there, `y` neither; pressed, it says why.
        assert!(!offers(&mut h, "o", "open in browser"));
        assert!(!offers(&mut h, "y/Y", "copy menu / copy ref"));
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "o", "open in browser"));
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Char('y'));
        assert!(
            h.screen(120, 12)
                .contains("nothing to open: the branch was deleted")
        );
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Char('o'));
        assert!(browsed(&mut h).is_empty());
        let screen = h.screen(120, 12);
        assert!(
            screen.contains("nothing to open: the branch was deleted"),
            "{screen}"
        );
    }

    /// `A` opens the feed; the answer arrives; UTC+2 as the local zone.
    pub(super) fn opened(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        h.app
            .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('A'));
        let asked = commands_of(&mut h);
        assert!(
            asked
                .iter()
                .any(|c| matches!(c, Command::Activity { pinned: None, .. })),
            "{asked:?}"
        );
        h.app.update(&Update::Activity(Box::new(feed())));
        h
    }

    /// NEX-283: from 160 columns REF is as wide as its widest value, at
    /// most 72 cells, and WHO takes what it leaves. Below 160 REF takes
    /// the rest of the row and WHO stays 16.
    #[test]
    fn a_wide_terminal_gives_ref_its_widest_value_and_who_the_rest() {
        let mut h = opened(IconSet::Unicode);
        let who = "copilot-pull-request-reviewer";
        let mut f = feed();
        f.rows[0].event.actor_login = Some(who.into());
        f.rows[0].repo = "kubernetes-sigs/cluster-api-ops".into();
        h.app.update(&Update::Activity(Box::new(f.clone())));
        let row = |screen: &str| {
            let row = screen.lines().find(|l| l.contains("11:51 "));
            row.unwrap_or_default().to_owned()
        };
        let screen = h.screen(200, 50);
        assert!(row(&screen).contains(who), "{screen}");
        assert!(row(&screen).contains(&f.rows[0].repo), "{screen}");
        // `tag v1.4.0` is the widest ref: the next column starts after it.
        assert_eq!(
            col(&screen, "TIME", "WHO") - col(&screen, "TIME", "REF"),
            11
        );
        let screen = h.screen(159, 50);
        assert!(!row(&screen).contains(who), "{screen}");
        assert!(
            row(&screen).contains("kubernetes-sigs/cluster-api⋯"),
            "{screen}"
        );
        assert!(col(&screen, "TIME", "WHO") - col(&screen, "TIME", "REF") > 11);

        let mut f = feed();
        f.rows[0].event.git_ref = format!("refs/heads/{}", "x".repeat(100));
        h.app.update(&Update::Activity(Box::new(f)));
        assert_eq!(cut_cells(&h.screen(200, 50), "xxxx"), 71);
    }

    /// NEX-185: my world is the repos of my sections. New section rows
    /// make the feeds read again; on a first run that read lets the
    /// session sync my world at once.
    #[test]
    fn new_section_rows_make_the_feeds_read_again() {
        let mut h = opened(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.app.update(&Update::Section(normal()));
        let asked = commands_of(&mut h);
        assert!(
            asked.iter().any(|c| matches!(c, Command::Activity { .. })),
            "{asked:?}"
        );
        let mut h = super::landed_view::opened(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.app.update(&Update::Section(normal()));
        let asked = commands_of(&mut h);
        assert!(
            asked.iter().any(|c| matches!(c, Command::Landed(_))),
            "{asked:?}"
        );
    }

    #[test]
    fn new_activity_rows_keep_the_selected_event() {
        let mut h = opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        let _ = commands_of(&mut h);
        let mut f = feed();
        f.rows.insert(
            0,
            row(10, "cli/cli", "push", "refs/heads/trunk", "BagToad", MIN),
        );
        h.app.update(&Update::Activity(Box::new(f)));
        h.press(KeyCode::Enter);
        assert!(
            commands_of(&mut h).iter().any(|c| matches!(c,
                Command::Find(ngt_core::grammar::PrTarget::Ref { full_name, number: 4812, .. })
                    if full_name == "org/api-gateway"
            )),
            "the selected force push stays selected"
        );
    }

    /// NEX-263: four weeks of heat in UTC+2. Weekdays busy from 09:00 to
    /// 17:00 and quieter from 07:00 to 21:00, weekends a little from
    /// 10:00 to 18:00, none at night. Wednesday 03:00 was never read.
    fn heated(theme: Theme) -> Harness {
        let mut h = Harness::themed(theme).with(normal());
        h.app
            .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
        h.press(KeyCode::Char('A'));
        let last = NOW / HOUR;
        let first = last - 28 * 24 + 1;
        let hours = (first..=last)
            .map(|utc| {
                let local = utc + 2;
                // 1970-01-01 was a Thursday: Monday is 0.
                let day = (local.div_euclid(24) + 3).rem_euclid(7);
                let hour = local.rem_euclid(24);
                match (day, hour) {
                    (2, 3) => None,
                    (0..=4, 9..17) => Some(6),
                    (0..=4, 7..=20) => Some(2),
                    (5 | 6, 10..18) => Some(1),
                    _ => Some(0),
                }
            })
            .collect();
        let mut f = feed();
        f.heat = ngt_core::events::Heat {
            first_ms: first * HOUR,
            hours,
        };
        h.app.update(&Update::Activity(Box::new(f)));
        h
    }

    #[test]
    fn heat_200x50() {
        insta::assert_snapshot!(heated(Theme::new(IconSet::Unicode, false)).screen(200, 50));
    }

    /// 80 columns, tall: two cells an hour and the legend still fit.
    #[test]
    fn heat_80x45() {
        insta::assert_snapshot!(heated(Theme::new(IconSet::Unicode, false)).screen(80, 45));
    }

    #[test]
    fn heat_ascii_200x50() {
        insta::assert_snapshot!(heated(Theme::new(IconSet::Ascii, false)).screen(200, 50));
    }

    #[test]
    fn heat_painted() {
        let h = heated(Theme::new(IconSet::Unicode, true));
        insta::assert_snapshot!(super::diff_view::painted(&h, 120, 40));
    }

    /// The heatmap's rules: an hour never read is `⋅`, never blank; a
    /// read hour with no event is blank; the busiest cell is the darkest.
    /// A screen under 40 rows keeps every row for events.
    #[test]
    fn the_heat_shows_unknown_apart_from_none() {
        let h = heated(Theme::new(IconSet::Unicode, false));
        let screen = h.screen(120, 40);
        let row = |day: &str| {
            let line = screen
                .lines()
                .find(|l| l.trim_matches('"').trim_start().starts_with(day))
                .unwrap_or_else(|| panic!("no {day} row in\n{screen}"));
            // Two cells an hour, after `  Mon  `.
            let cells: Vec<char> = line.trim_matches('"').chars().skip(7).collect();
            move |hour: usize| cells[hour * 2]
        };
        let (wed, sat, mon) = (row("Wed"), row("Sat"), row("Mon"));
        assert_eq!(wed(3), '⋅', "not read");
        assert_eq!(sat(3), ' ', "read, no event");
        assert_eq!(mon(10), '█', "the busiest");
        assert_eq!(sat(12), '░', "a little");
        assert!(screen.contains("Activity by hour · last 4 weeks · your repos"));
        assert!(screen.contains("· 4 hours not read"), "{screen}");
        let small = h.screen(120, 30);
        assert!(!small.contains("Activity by hour"), "{small}");
    }

    #[test]
    fn activity_80x24() {
        insta::assert_snapshot!(opened(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn activity_200x50() {
        insta::assert_snapshot!(opened(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn activity_ascii_80x24() {
        insta::assert_snapshot!(opened(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-162: the activity feed names the history progress too, while
    /// its window starts within what syncs read back; past that it says
    /// where the history starts.
    #[test]
    fn activity_says_how_far_the_history_is_read() {
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        f.complete_since_ms = Some(NOW - 2 * 24 * HOUR);
        f.history = ngt_core::events::History {
            repos: 5,
            done: 4,
            behind: Some(("cli/cli".into(), Some(NOW - 2 * 24 * HOUR))),
            reading: true,
        };
        h.app.update(&Update::Activity(Box::new(f.clone())));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("reading history: 4 of 5 repos (cli/cli from 2d ago)"),
            "{screen}"
        );
        f.history.reading = false;
        h.app.update(&Update::Activity(Box::new(f)));
        let screen = h.screen(200, 50);
        assert!(screen.contains("complete only from 2d ago"), "{screen}");
        assert!(!screen.contains("reading history"), "{screen}");
    }

    /// Local days: "Today" in UTC+2, then "Yesterday", then a date; the
    /// rule sits between the events after and before the last look.
    #[test]
    fn days_are_local_and_new_rows_are_marked_by_insertion() {
        let screen = opened(IconSet::Unicode).screen(200, 34);
        let lines: Vec<&str> = screen.lines().collect();
        let at = |needle: &str| {
            lines
                .iter()
                .position(|l| l.contains(needle))
                .unwrap_or_else(|| panic!("no {needle:?} in\n{screen}"))
        };
        // NOW is 12:11 in UTC+2; 20 minutes ago is 11:51.
        assert!(lines[at("trunk")].contains("11:51"), "{screen}");
        assert!(at("Today") < at("fix-race"));
        // New rows carry a mark, wherever their time: event 3 was timed
        // before my look but stored after it (NEX-60).
        // Screen lines come quoted from the test backend.
        // The chosen row has the cursor in its first cell (NEX-259).
        let marked = |needle: &str| lines[at(needle)].chars().nth(2) == Some('◉');
        assert!(
            marked("trunk") && marked("fix-race") && marked("night"),
            "{screen}"
        );
        assert!(!marked("tag v1.4.0"), "{screen}");
        assert!(
            lines[1].contains("4 new since you looked 3h ago"),
            "{screen}"
        );
        assert!(lines[at("night")].contains("01:30"), "{screen}");
        assert!(at("night") < at("Yesterday"), "a local day, not a UTC day");
        assert!(at("Yesterday") < at("tag v1.4.0"));
        assert!(screen.contains("Tue 22 Sep"), "{screen}");
    }

    /// NEX-52: why the last sync stopped heads the notes.
    #[test]
    fn a_stopped_sync_is_said_first() {
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        f.problem = Some("[changes] repos not found or not visible: org/gone".into());
        h.app.update(&Update::Activity(Box::new(f)));
        let screen = h.screen(200, 34);
        let notes = screen.lines().nth(2).unwrap_or_default();
        assert!(
            notes.starts_with("\" ✗ [changes] repos not found or not visible: org/gone"),
            "{screen}"
        );
    }

    /// NEX-278 (L8): with nothing new since the look, no "new" mark
    /// beside a 0.
    #[test]
    fn nothing_new_has_no_new_mark() {
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        f.new_count = 0;
        h.app.update(&Update::Activity(Box::new(f)));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("· nothing new since you looked"),
            "{screen}"
        );
        assert!(!screen.contains("0 new"), "{screen}");
    }

    /// NEX-66: a look from a rebuilt cache is said, not silently dropped.
    #[test]
    fn a_lost_look_is_said() {
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        f.last_looked = None;
        f.look_lost = true;
        h.app.update(&Update::Activity(Box::new(f)));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("the cache was rebuilt since you last looked"),
            "{screen}"
        );
    }

    /// `:activity` takes the grammar's filters; a bad one is an error in
    /// the bar; new events refresh an open feed without counting as a look.
    #[test]
    fn the_bar_opens_it_with_filters_and_new_events_refresh_it() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "activity --since 12h --repo cli/cli --type merge");
        h.press(KeyCode::Enter);
        let asked = commands_of(&mut h);
        let filter = asked
            .iter()
            .find_map(|c| match c {
                Command::Activity { filter, .. } => Some(filter.clone()),
                _ => None,
            })
            .expect("asked for the feed");
        assert_eq!(
            filter,
            Filter {
                limit: ngt_core::events::FEED_LIMIT,
                repo: Some("cli/cli".into()),
                actor: None,
                kinds: vec!["pr_merge".into(), "merge_queue_merge".into()],
                since: Since::Ago(std::time::Duration::from_secs(12 * 3600)),
            }
        );
        h.app.update(&Update::EventsChanged);
        let asked = commands_of(&mut h);
        assert!(
            asked.iter().any(|c| matches!(c, Command::Activity { .. })),
            "{asked:?}"
        );
        assert!(
            !asked.iter().any(|c| matches!(c, Command::Looked { .. })),
            "a refresh is no look: {asked:?}"
        );

        h.press(KeyCode::Char(':'));
        type_text(&mut h, "activity --since 2w");
        h.press(KeyCode::Enter);
        assert!(h.screen(80, 24).contains("not a time"));
    }

    /// NEX-158: `A` on the feed reads it again: one view, the same marks.
    /// Reading is not looking; leaving the feed is, with the cursor of
    /// the feed the user saw.
    #[test]
    fn a_twice_keeps_one_view_and_its_marks() {
        let mut h = opened(IconSet::Unicode);
        let depth = h.app.depth();
        h.press(KeyCode::Char('A'));
        assert_eq!(h.app.depth(), depth, "no second feed");
        let asked = commands_of(&mut h);
        assert!(
            asked.contains(&Command::Activity {
                filter: Filter {
                    limit: ngt_core::events::FEED_LIMIT,
                    repo: None,
                    actor: None,
                    kinds: vec![],
                    since: Since::Ago(ngt_core::events::DEFAULT_SINCE),
                },
                pinned: Some(feed().last_looked),
            }),
            "read again, pinned to its look: {asked:?}"
        );
        assert!(
            !asked.iter().any(|c| matches!(c, Command::Looked { .. })),
            "{asked:?}"
        );
        h.app.update(&Update::Activity(Box::new(feed())));
        let screen = h.screen(200, 50);
        assert!(screen.contains("4 new since you looked 3h ago"), "{screen}");
        // Keys come first in the header (NEX-55): with `/` (NEX-159) the
        // breadcrumb has its whole room from 220 columns.
        let screen = h.screen(220, 50);
        let head = screen.lines().next().unwrap_or_default();
        assert!(
            head.contains("· activity ") && !head.contains('›'),
            "{head}"
        );

        // A narrower feed replaces it: the user stays in the feed.
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "activity --repo cli/cli");
        h.press(KeyCode::Enter);
        assert_eq!(h.app.depth(), depth);
        assert!(
            !commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Looked { .. }))
        );
        h.app.update(&Update::Activity(Box::new(Feed {
            filter: Filter {
                repo: Some("cli/cli".into()),
                ..Filter::default()
            },
            ..feed()
        })));
        h.press(KeyCode::Esc);
        assert!(
            commands_of(&mut h).contains(&Command::Looked {
                cursor: feed().cursor,
                cache_id: feed().cache_id,
            }),
            "leaving is looking"
        );
        // Quitting from the feed leaves it too.
        h.press(KeyCode::Char(']'));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('q'));
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Looked { .. }))
        );
    }

    /// NEX-149: `:activity --repo org/a` is replaced by `--repo org/b`
    /// before its answer comes. b's view drops a's late answer and a's
    /// failure, and shows its own.
    #[test]
    fn a_replaced_views_late_answer_is_not_shown() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        let only = |repo: &str| Filter {
            repo: Some(repo.into()),
            ..Filter::default()
        };
        for repo in ["org/a", "org/b"] {
            h.press(KeyCode::Char(':'));
            type_text(&mut h, &format!("activity --repo {repo}"));
            h.press(KeyCode::Enter);
        }
        h.app.update(&Update::Activity(Box::new(Feed {
            filter: only("org/a"),
            ..feed()
        })));
        h.app.update(&Update::ActivityFailed {
            filter: only("org/a"),
            message: "the cache is busy".into(),
        });
        let screen = h.waited(200, 50);
        assert!(screen.contains("Reading the activity"), "{screen}");
        assert!(!screen.contains("busy"), "{screen}");
        h.app.update(&Update::Activity(Box::new(Feed {
            filter: only("org/b"),
            ..feed()
        })));
        assert!(!h.screen(200, 50).contains("Loading the activity"));
    }

    /// NEX-158: the header says what the feed covers: all of my world's
    /// repos, or the one repo it is filtered to.
    #[test]
    fn the_header_says_the_scope() {
        let h = opened(IconSet::Unicode);
        let head = h
            .screen(200, 34)
            .lines()
            .nth(1)
            .unwrap_or_default()
            .to_owned();
        assert!(
            head.contains("Activity · ◉ 4 new since you looked 3h ago · 5 repos · last 7 days"),
            "{head}"
        );
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "activity --repo cli/cli");
        h.press(KeyCode::Enter);
        h.app.update(&Update::Activity(Box::new(Feed {
            filter: Filter {
                repo: Some("cli/cli".into()),
                ..Filter::default()
            },
            ..feed()
        })));
        let head = h
            .screen(200, 34)
            .lines()
            .nth(1)
            .unwrap_or_default()
            .to_owned();
        assert!(head.contains(" · repo cli/cli · last 7 days"), "{head}");
        assert!(!head.contains("5 repos"), "{head}");
    }

    /// `r` asks for an event sync (P9); a refresh after new events keeps
    /// the look the view opened with (P1).
    #[test]
    fn r_syncs_and_refreshes_keep_the_opening_look() {
        let mut h = opened(IconSet::Unicode);
        h.press(KeyCode::Char('r'));
        assert!(commands_of(&mut h).contains(&Command::SyncEvents));
        h.app.update(&Update::EventsChanged);
        let pinned = commands_of(&mut h).into_iter().find_map(|c| match c {
            Command::Activity { pinned, .. } => Some(pinned),
            _ => None,
        });
        assert_eq!(pinned, Some(Some(feed().last_looked)));
    }
}

/// NEX-290: a red direct push: its workflow runs, then its failing
/// job's log, inside ngt.
mod runs_view {
    use super::*;
    use ngt_core::landed::{Ci, LandingRuns, WorkflowRun};
    use ngt_core::rerun::JobInfo;
    use ngt_core::web::Page;
    use std::sync::Arc;

    const REPO: &str = "org/web-app";

    fn oid() -> String {
        "c".repeat(40)
    }

    fn run(id: u64, name: &str, conclusion: Option<&str>, took: i64) -> WorkflowRun {
        WorkflowRun {
            run_id: id,
            workflow_id: id,
            name: name.into(),
            event: "push".into(),
            head_sha: oid(),
            status: if conclusion.is_some() {
                "completed"
            } else {
                "in_progress"
            }
            .into(),
            conclusion: conclusion.map(str::to_owned),
            attempt: 1,
            created_at_ms: NOW - HOUR,
            started_at_ms: Some(NOW - HOUR),
            updated_at_ms: Some(NOW - HOUR + took),
        }
    }

    /// `runs` as the cache sends them for the commit in `shown`.
    pub(super) fn landing(runs: Vec<WorkflowRun>, ci: Ci) -> Arc<LandingRuns> {
        Arc::new(LandingRuns {
            repo: REPO.into(),
            oid: oid(),
            runs,
            replaced: 0,
            ci,
            landed_at_ms: Some(NOW - 3 * HOUR),
            retention: ngt_core::ci::Retention { days: Some(90) },
            synced_at_ms: Some(NOW - 10_000),
            complete: true,
            sync_failed: false,
        })
    }

    /// No run stored, and no sync since: not read yet.
    pub(super) fn unread() -> Arc<LandingRuns> {
        Arc::new(LandingRuns {
            synced_at_ms: None,
            complete: false,
            ..(*landing(vec![], Ci::Unknown)).clone()
        })
    }

    /// The issue's three runs, one still running and one whose
    /// conclusion ngt does not know.
    pub(super) fn red() -> Arc<LandingRuns> {
        let mut merge = run(5, "Merge checks", Some("success"), 3 * MIN);
        merge.event = "merge_group".into();
        landing(
            vec![
                run(1, "Tests", Some("failure"), 12 * MIN),
                run(2, "Deploy", None, 0),
                run(3, "Docs", Some("action_required"), MIN),
                run(4, "Build", Some("success"), 6 * MIN),
                run(6, "Lint", Some("success"), 2 * MIN),
                merge,
            ],
            Ci::Fail,
        )
    }

    /// Landed, on the direct push, after Enter: the runs were asked for.
    pub(super) fn reading(icons: IconSet) -> Harness {
        let mut h = super::landed_view::opened(icons);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        let asked = commands_of(&mut h);
        assert!(
            asked.contains(&Command::LandingRuns {
                repo: REPO.into(),
                oid: oid(),
            }),
            "{asked:?}"
        );
        h
    }

    pub(super) fn shown(icons: IconSet) -> Harness {
        let mut h = reading(icons);
        h.app.update(&Update::LandingRuns(red()));
        h
    }

    pub(super) fn with(data: Arc<LandingRuns>) -> Harness {
        let mut h = reading(IconSet::Unicode);
        h.app.update(&Update::LandingRuns(data));
        h
    }

    fn job(id: u64, name: &str, conclusion: &str) -> JobInfo {
        JobInfo {
            id,
            name: name.into(),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
            started_at_ms: Some(NOW - HOUR),
            completed_at_ms: Some(NOW - HOUR + 5 * MIN),
        }
    }

    fn jobs(run_id: u64, jobs: Vec<JobInfo>) -> Update {
        Update::RunJobs {
            repo: REPO.into(),
            run_id,
            jobs: Arc::new(jobs),
        }
    }

    /// The run the cursor is on asked for its jobs.
    fn asks_jobs(h: &mut Harness, run_id: u64) {
        let _ = commands_of(h);
        h.press(KeyCode::Enter);
        assert_eq!(
            commands_of(h),
            [Command::RunJobs {
                repo: REPO.into(),
                run_id,
            }]
        );
    }

    fn top(h: &Harness) -> String {
        h.screen(200, 50)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn runs_80x24() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn runs_200x50() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn runs_ascii_80x24() {
        insta::assert_snapshot!(shown(IconSet::Ascii).screen(80, 24));
    }

    #[test]
    fn runs_painted() {
        let h = in_colour(|| shown(IconSet::Unicode));
        insta::assert_snapshot!(super::diff_view::painted(&h, 80, 24));
    }

    /// The first run is the failing one; worst first, as the cache sends
    /// them. A conclusion ngt does not know says what the host sent, and
    /// a running run is never "passing".
    #[test]
    fn each_run_says_what_the_host_said() {
        let screen = shown(IconSet::Unicode).screen(80, 24);
        let row = |name: &str| {
            screen
                .lines()
                .find(|l| l.contains(name))
                .unwrap_or_else(|| panic!("no {name}:\n{screen}"))
                .to_owned()
        };
        assert!(row("Tests").contains("failing"), "{screen}");
        assert!(row("Tests").contains("12m"), "{screen}");
        assert!(row("Deploy").contains("running"), "{screen}");
        assert!(row("Deploy").contains("59m"), "up to the read:\n{screen}");
        assert!(
            row("Docs").contains("not known (action_required)"),
            "{screen}"
        );
        assert!(row("Build").contains("passing"), "{screen}");
        assert!(row("Merge checks").contains("merge_group"), "{screen}");
        assert!(screen.contains("1 failing, 1 running, 1 not known, 3 passing"));
    }

    /// The breadcrumb says where it is, in both header sizes, and the
    /// freshness the age of the repo's last landed sync.
    #[test]
    fn the_crumb_and_the_age() {
        let h = shown(IconSet::Unicode);
        for (w, rows) in [(200, 50), (80, 24)] {
            let top = h.screen(w, rows);
            let top = top.lines().next().unwrap_or_default();
            assert!(top.contains("landed › ccccccc runs"), "{top}");
            assert!(top.contains("synced just now"), "{top}");
        }
    }

    /// NEX-291: the context block counts them.
    #[test]
    fn the_context_block_counts_the_runs() {
        let screen = shown(IconSet::Unicode).screen(200, 50);
        let grid: String = screen.lines().take(8).collect();
        for fact in ["runs", "failing", "running"] {
            assert!(grid.contains(fact), "{screen}");
        }
        let unread = reading(IconSet::Unicode).screen(200, 50);
        let grid: String = unread.lines().take(8).collect();
        assert!(grid.contains("not known"), "{unread}");
    }

    /// Reading: the first read is on its way, and no row claims anything.
    #[test]
    fn reading_says_so() {
        let mut h = reading(IconSet::Unicode);
        let screen = h.waited(80, 24);
        assert!(screen.contains("Reading the runs"), "{screen}");
        assert!(!screen.contains("passing"), "{screen}");
        assert!(!screen.contains("No workflow"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    /// Not read yet: the runs list has not reached the landing, so no
    /// run stored proves nothing.
    #[test]
    fn not_read_yet_says_so() {
        let mut h = with(unread());
        let screen = h.screen(80, 24);
        assert!(screen.contains("Runs not read yet · r syncs"), "{screen}");
        assert!(!screen.contains("No workflow ran"), "{screen}");
        assert!(!screen.contains("passing"), "{screen}");
        insta::assert_snapshot!(screen);
        // `r` syncs, and new data comes when the sync ends.
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('r'));
        assert_eq!(commands_of(&mut h), [Command::SyncEvents]);
        h.app.update(&Update::EventsChanged);
        assert_eq!(
            commands_of(&mut h),
            [Command::LandingRuns {
                repo: REPO.into(),
                oid: oid(),
            }]
        );
    }

    /// A sync newer than the landing did not reach it, and the walk
    /// stops at its page cap: `r` would change nothing, so it says so,
    /// offers no `r`, and `o` opens the commit.
    #[test]
    fn a_list_that_does_not_reach_the_landing_says_so() {
        let beyond = LandingRuns {
            complete: false,
            ..(*landing(vec![], Ci::Unknown)).clone()
        };
        let mut h = with(Arc::new(beyond));
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("The runs list does not reach this commit · o opens it"),
            "{screen}"
        );
        assert!(!screen.contains("r syncs"), "{screen}");
        assert!(offers(&mut h, "o", "open commit"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('o'));
        assert_eq!(
            browsed(&mut h),
            [Page::Commit {
                repo: REPO.into(),
                oid: oid(),
            }]
        );
    }

    /// A list that does not reach the landing can miss runs: the head
    /// says so in warn and the context block does not count.
    #[test]
    fn an_incomplete_list_counts_nothing_as_fact() {
        let part = LandingRuns {
            complete: false,
            ..(*landing(vec![run(4, "Build", Some("success"), MIN)], Ci::Unknown)).clone()
        };
        let h = with(Arc::new(part));
        let small = h.screen(80, 24);
        assert!(small.contains("1 passing · runs list not whole"), "{small}");
        let screen = h.screen(200, 50);
        let block: String = screen.lines().take(8).collect();
        for fact in [
            "runs     not known",
            "failing  not known",
            "running  not known",
        ] {
            assert!(block.contains(fact), "{fact}:\n{screen}");
        }
        // A whole list counts.
        let whole = with(landing(
            vec![run(4, "Build", Some("success"), MIN)],
            Ci::Pass,
        ));
        let screen = whole.screen(200, 50);
        let block: String = screen.lines().take(8).collect();
        assert!(block.contains("failing  0"), "{screen}");
        assert!(!whole.screen(80, 24).contains("not whole"));
    }

    /// The repo's last sync failed: the header says so, the view says
    /// the rows may be old, and the rows stay.
    #[test]
    fn a_failed_sync_shows_and_keeps_the_rows() {
        let failed = LandingRuns {
            sync_failed: true,
            ..(*red()).clone()
        };
        let h = with(Arc::new(failed));
        let screen = h.screen(80, 24);
        let first = screen.lines().next().unwrap_or_default();
        assert!(first.contains("✗ failed"), "{first}");
        let wide = h.screen(200, 50);
        let first = wide.lines().next().unwrap_or_default();
        assert!(first.contains("sync failed"), "{first}");
        assert!(screen.contains("this repo failed to sync"), "{screen}");
        assert!(screen.contains("Tests"), "{screen}");
        assert!(
            !shown(IconSet::Unicode)
                .screen(80, 24)
                .contains("failed to sync")
        );
    }

    /// No runs: the list reaches the landing and holds none.
    #[test]
    fn no_runs_says_so() {
        let h = with(landing(vec![], Ci::NoRuns));
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("No workflow ran on this commit."),
            "{screen}"
        );
        insta::assert_snapshot!(screen);
    }

    /// "No runs" on a commit older than its repo keeps CI history is not
    /// a fact (NEX-75).
    #[test]
    fn no_runs_past_the_retention_is_not_known() {
        let old = LandingRuns {
            landed_at_ms: Some(NOW - 100 * 24 * HOUR),
            ..(*landing(vec![], Ci::NoRuns)).clone()
        };
        let screen = with(Arc::new(old)).screen(80, 24);
        assert!(screen.contains("history may have expired"), "{screen}");
        assert!(!screen.contains("No workflow ran"), "{screen}");
    }

    /// Read failed: it says why and the header says it failed. A failed
    /// read again keeps the rows read before.
    #[test]
    fn a_failed_read_says_why_and_keeps_the_rows() {
        let failed = || Update::LandingRunsFailed {
            repo: REPO.into(),
            oid: oid(),
            message: "the cache is locked".into(),
        };
        let mut h = reading(IconSet::Unicode);
        h.app.update(&failed());
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("cannot read the runs: the cache is locked"),
            "{screen}"
        );
        assert!(!screen.contains("Reading the runs"), "{screen}");
        insta::assert_snapshot!(screen);
        let mut h = shown(IconSet::Unicode);
        h.app.update(&failed());
        let screen = h.screen(80, 24);
        assert!(screen.contains("cannot read the runs"), "{screen}");
        assert!(screen.contains("Tests"), "{screen}");
        // A later read clears it.
        h.app.update(&Update::LandingRuns(red()));
        assert!(!h.screen(80, 24).contains("cannot read the runs"));
    }

    /// Enter on the failing run reads its jobs, then opens the failing
    /// job's log, at the job's own ID. A later failing job counts.
    #[test]
    fn enter_opens_the_failing_jobs_log() {
        let mut h = shown(IconSet::Unicode);
        asks_jobs(&mut h, 1);
        assert!(top(&h).contains("reading the jobs of Tests"), "{}", top(&h));
        h.app.update(&jobs(
            1,
            vec![
                job(70, "build", "success"),
                job(71, "test (linux)", "failure"),
                job(72, "test (macos)", "failure"),
                job(73, "docs", "cancelled"),
            ],
        ));
        assert_eq!(
            commands_of(&mut h),
            [Command::JobLog {
                repo: REPO.into(),
                job_id: 71,
            }]
        );
        let screen = h.screen(200, 50);
        let first = screen.lines().next().unwrap_or_default();
        assert!(first.contains("ccccccc runs › log test (linux)"), "{first}");
        assert!(
            screen.contains("org/web-app@ccccccc · Tests · 1 more job failed"),
            "{screen}"
        );
        // A failed job's log opens at its first error.
        h.app.update(&Update::JobLog {
            job_id: 71,
            log: Arc::new(ngt_core::ci_log::LogRows::new(&super::ci_view::job_log(0))),
        });
        let screen = h.screen(200, 50);
        assert!(screen.contains("error 1 of"), "{screen}");
        // `o` opens the job's own page: a landing has no Checks tab.
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('o'));
        assert_eq!(
            browsed(&mut h),
            [Page::Run {
                repo: REPO.into(),
                run_id: 1,
                job: Some(71),
            }]
        );
    }

    /// Jobs read failed: the view says why, stays on its rows, and Enter
    /// asks again. The same goes when the view never left its run.
    #[test]
    fn a_failed_jobs_read_says_why() {
        let mut h = shown(IconSet::Unicode);
        asks_jobs(&mut h, 1);
        h.app.update(&Update::RunJobsFailed {
            repo: REPO.into(),
            run_id: 1,
            message: "rate limited by github.com".into(),
        });
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("cannot read the jobs of Tests: rate limited by github.com"),
            "{screen}"
        );
        assert!(top(&h).contains("ccccccc runs"), "no log opened");
        asks_jobs(&mut h, 1);
        h.app.update(&jobs(1, vec![job(71, "test", "failure")]));
        assert!(top(&h).contains("log test"), "{}", top(&h));
    }

    /// No failing job: the newest attempt passed since the last sync, or
    /// the run failed before any job ran. Nothing opens, and it says why.
    #[test]
    fn no_failing_job_says_why() {
        let mut h = shown(IconSet::Unicode);
        asks_jobs(&mut h, 1);
        h.app.update(&jobs(1, vec![job(70, "build", "success")]));
        assert!(
            top(&h).contains("no failing job in the newest attempt of Tests"),
            "{}",
            top(&h)
        );
        assert!(!commands_of(&mut h).contains(&Command::JobLog {
            repo: REPO.into(),
            job_id: 70,
        }));
        asks_jobs(&mut h, 1);
        h.app.update(&jobs(1, vec![]));
        assert!(top(&h).contains("no job ran in Tests"), "{}", top(&h));
    }

    /// A run that passed has no failing job: Enter is not offered, keeps
    /// its cell, says why when pressed, and asks the host nothing.
    #[test]
    fn enter_on_a_passing_run_reads_nothing() {
        let mut h = shown(IconSet::Unicode);
        assert!(offers(&mut h, "enter", "log"));
        h.press(KeyCode::Char('G'));
        assert!(!offers(&mut h, "enter", "log"));
        let keys = |h: &Harness| h.app.hints();
        assert!(
            keys(&h)
                .iter()
                .any(|(e, hint)| { e.hint == "enter" && *hint == ngt_tui::keys::Hint::Blank })
        );
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert!(top(&h).contains("no failing job"), "{}", top(&h));
        assert!(commands_of(&mut h).is_empty());
    }

    /// With no run that could fail, Enter drops out of the header.
    #[test]
    fn enter_drops_out_when_every_run_passed() {
        let h = with(landing(
            vec![run(4, "Build", Some("success"), 6 * MIN)],
            Ci::Pass,
        ));
        assert!(!h.app.hints().iter().any(|(e, _)| e.hint == "enter"));
    }

    /// The mockup's keys, in the footer at 80 columns.
    #[test]
    fn the_keys_are_the_mockups() {
        let screen = shown(IconSet::Unicode).screen(80, 24);
        let keys = screen.lines().nth(23).unwrap_or_default();
        for hint in ["enter log", "o open run", "esc back"] {
            assert!(keys.contains(hint), "{hint}:\n{screen}");
        }
    }

    /// Esc goes back up the same path, to the same rows: the log to its
    /// run, the runs to their landing.
    #[test]
    fn esc_goes_back_to_the_same_row() {
        let mut h = super::landed_view::opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        let landing_row = landed_row(&h);
        assert!(landing_row.contains("Hotfix"), "{landing_row}");
        h.press(KeyCode::Enter);
        h.app.update(&Update::LandingRuns(red()));
        asks_jobs(&mut h, 1);
        h.app.update(&jobs(1, vec![job(71, "test", "failure")]));
        assert!(top(&h).contains("log test"), "{}", top(&h));
        h.press(KeyCode::Esc);
        let screen = h.screen(80, 24);
        assert!(top(&h).contains("ccccccc runs"), "{}", top(&h));
        assert!(!top(&h).contains("log"), "{}", top(&h));
        assert!(cursor_row(&screen).contains("Tests"), "{screen}");
        h.press(KeyCode::Esc);
        assert_eq!(landed_row(&h), landing_row);
    }

    /// The row with the cursor.
    fn cursor_row(screen: &str) -> &str {
        screen
            .lines()
            .find(|l| l.starts_with("\"›"))
            .unwrap_or_default()
    }

    /// The chosen row of the landed view.
    fn landed_row(h: &Harness) -> String {
        cursor_row(&h.screen(80, 24)).to_owned()
    }

    /// The cursor stays on its run when a read reorders the rows.
    #[test]
    fn a_new_read_keeps_the_chosen_run() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        let mut d = (*red()).clone();
        // Not to the first row: a lost cursor goes there.
        d.runs.rotate_right(1);
        h.app.update(&Update::LandingRuns(Arc::new(d)));
        let screen = h.screen(80, 24);
        assert!(cursor_row(&screen).contains("Deploy"), "{screen}");
    }

    /// A late answer for another landing or another run is dropped.
    #[test]
    fn a_late_answer_for_another_request_is_dropped() {
        let mut h = reading(IconSet::Unicode);
        let other = LandingRuns {
            oid: "d".repeat(40),
            ..(*red()).clone()
        };
        h.app.update(&Update::LandingRuns(Arc::new(other.clone())));
        assert!(!h.screen(80, 24).contains("Tests"), "another commit");
        h.app.update(&Update::LandingRuns(Arc::new(LandingRuns {
            repo: "org/other".into(),
            oid: oid(),
            ..other
        })));
        assert!(!h.screen(80, 24).contains("Tests"), "another repo");
        h.app.update(&Update::LandingRunsFailed {
            repo: REPO.into(),
            oid: "d".repeat(40),
            message: "gone".into(),
        });
        assert!(
            !h.screen(80, 24).contains("gone"),
            "another commit's failure"
        );
        h.app.update(&Update::LandingRuns(red()));
        // Jobs of another run, and of the same run in another repo.
        asks_jobs(&mut h, 1);
        h.app.update(&jobs(2, vec![job(71, "test", "failure")]));
        h.app.update(&Update::RunJobs {
            repo: "org/other".into(),
            run_id: 1,
            jobs: Arc::new(vec![job(71, "test", "failure")]),
        });
        h.app.update(&Update::RunJobsFailed {
            repo: REPO.into(),
            run_id: 2,
            message: "gone".into(),
        });
        assert!(commands_of(&mut h).is_empty(), "no log opened");
        assert!(!h.screen(80, 24).contains("gone"));
        h.app.update(&jobs(1, vec![job(71, "test", "failure")]));
        assert!(top(&h).contains("log test"), "{}", top(&h));
    }

    /// Esc while the jobs are on their way: the answer opens nothing
    /// over landed, and nothing after `]` brings the view back.
    #[test]
    fn jobs_that_come_after_esc_open_nothing() {
        let mut h = shown(IconSet::Unicode);
        asks_jobs(&mut h, 1);
        h.press(KeyCode::Esc);
        let _ = commands_of(&mut h);
        h.app.update(&jobs(1, vec![job(71, "test", "failure")]));
        assert!(commands_of(&mut h).is_empty(), "no log asked for");
        assert!(top(&h).contains("landed"), "{}", top(&h));
        assert!(!top(&h).contains("log"), "{}", top(&h));
        // `]` brings the runs back; it does not wait for the old answer.
        h.press(KeyCode::Char(']'));
        h.app.update(&jobs(1, vec![job(71, "test", "failure")]));
        assert!(top(&h).contains("ccccccc runs"), "{}", top(&h));
        assert!(!top(&h).contains("log"), "{}", top(&h));
        asks_jobs(&mut h, 1);
    }

    /// An answer that comes while another view covers the runs opens
    /// nothing, then or at the next update after the user comes back: it
    /// is not what they look at.
    #[test]
    fn jobs_that_come_while_hidden_open_nothing_later() {
        let mut h = shown(IconSet::Unicode);
        asks_jobs(&mut h, 1);
        let pr = Box::new(queue()[0].clone());
        h.app.handle_action(ngt_tui::action::Action::Open(pr));
        h.app.update(&jobs(1, vec![job(71, "test", "failure")]));
        assert!(!top(&h).contains("log"), "{}", top(&h));
        h.press(KeyCode::Esc);
        assert!(top(&h).contains("ccccccc runs"), "{}", top(&h));
        let _ = commands_of(&mut h);
        h.app.update(&Update::EventsChanged);
        assert!(!top(&h).contains("log"), "{}", top(&h));
        assert!(
            !commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::JobLog { .. })),
        );
    }

    /// `o` opens the chosen run, not the commit; `y` copies it.
    #[test]
    fn o_opens_the_chosen_run() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('o'));
        assert_eq!(
            browsed(&mut h),
            [Page::Run {
                repo: REPO.into(),
                run_id: 2,
                job: None,
            }]
        );
        h.press(KeyCode::Char('Y'));
        assert_eq!(
            commands_of(&mut h),
            [Command::Copy {
                page: Page::Run {
                    repo: REPO.into(),
                    run_id: 2,
                    job: None,
                },
                what: ngt_core::session::CopyWhat::Label,
            }]
        );
    }

    /// With no row, the keys that need one are not offered.
    #[test]
    fn no_row_offers_no_row_keys() {
        let mut h = with(landing(vec![], Ci::NoRuns));
        assert!(!offers(&mut h, "o", "open run"));
        assert!(!offers(&mut h, "enter", "log"));
        assert!(!offers(&mut h, "j/k", "move"));
        assert!(offers(&mut h, "r", "sync"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('o'));
        assert!(commands_of(&mut h).is_empty());
    }

    /// The first row has a PR and is not red: Enter finds the PR, `C`
    /// its checks. A force push that names a PR still opens that PR.
    #[test]
    fn a_row_with_a_pr_keeps_enter_and_its_checks() {
        let mut h = super::landed_view::opened(IconSet::Unicode);
        let _ = commands_of(&mut h);
        assert!(offers(&mut h, "enter", "open PR"));
        assert!(offers(&mut h, "C", "checks"));
        h.press(KeyCode::Char('C'));
        let screen = h.screen(200, 50);
        assert!(screen.contains("opening the checks of #"), "{screen}");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        let asked = commands_of(&mut h);
        assert!(
            asked.iter().any(|c| matches!(c, Command::Find(_))),
            "{asked:?}"
        );
        assert!(
            !asked
                .iter()
                .any(|c| matches!(c, Command::LandingRuns { .. })),
            "{asked:?}"
        );
        let mut f = super::landed_view::feed();
        f.rows[0].kind = "force_push".into();
        h.app.update(&Update::Landed(Box::new(f)));
        let screen = h.screen(200, 50);
        assert!(screen.contains("no PR"), "{screen}");
        assert!(offers(&mut h, "enter", "open PR"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Find(_)))
        );
    }

    /// A red landing with a PR: its failing `push` run is on the merge
    /// commit, so `C` opens its runs and says so. Enter keeps the PR.
    #[test]
    fn c_on_a_red_landing_with_a_pr_opens_its_runs() {
        let mut h = super::landed_view::opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "enter", "open PR"));
        assert!(offers(&mut h, "C", "runs"));
        assert!(!offers(&mut h, "C", "checks"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Find(_)))
        );
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('C'));
        let asked = commands_of(&mut h);
        assert!(
            asked.contains(&Command::LandingRuns {
                repo: "org/api-gateway".into(),
                oid: "b".repeat(40),
            }),
            "{asked:?}"
        );
        assert!(top(&h).contains("bbbbbbb runs"), "{}", top(&h));
    }

    /// A commit whose PR is not known: runs need only its SHA, so Enter
    /// and `C` open them. Without a SHA nothing can, and it says so.
    #[test]
    fn an_unknown_pr_opens_the_runs_by_its_sha() {
        for key in [KeyCode::Enter, KeyCode::Char('C')] {
            let mut h = super::landed_view::opened(IconSet::Unicode);
            for _ in 0..3 {
                h.press(KeyCode::Char('j'));
            }
            assert!(offers(&mut h, "enter", "CI runs"));
            assert!(offers(&mut h, "C", "runs"));
            h.press(key);
            assert!(top(&h).contains("ddddddd runs"), "{}", top(&h));
        }
        let mut h = super::landed_view::opened(IconSet::Unicode);
        let mut f = super::landed_view::feed();
        f.rows[3].oid = String::new();
        h.app.update(&Update::Landed(Box::new(f)));
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert!(
            top(&h).contains("this commit's PR is not known"),
            "{}",
            top(&h)
        );
        h.press(KeyCode::Char('C'));
        assert!(
            top(&h).contains("this commit's PR is not known"),
            "{}",
            top(&h)
        );
        assert!(commands_of(&mut h).is_empty());
    }

    /// `C` on a direct push opens the same view as Enter.
    #[test]
    fn c_opens_the_runs_too() {
        let mut h = super::landed_view::opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('C'));
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::LandingRuns { .. }))
        );
        assert!(top(&h).contains("ccccccc runs"), "{}", top(&h));
    }

    /// The Direct tab shows only rows with no PR: Enter stays, as it
    /// opens their runs; `d` drops out, as no row has a diff.
    #[test]
    fn the_direct_tab_offers_runs() {
        let mut h = super::landed_view::opened(IconSet::Unicode);
        h.press(KeyCode::Char('4'));
        assert!(offers(&mut h, "enter", "CI runs"));
        assert!(offers(&mut h, "C", "runs"));
        assert!(!h.app.hints().iter().any(|(e, _)| e.hint == "d"));
    }

    /// The full path from the board's red branch to the failing log:
    /// Enter to the landing; on a landing with no PR Enter to its runs,
    /// on one with a PR `C`; Enter to the log.
    #[test]
    fn one_path_from_the_board_to_the_failing_log() {
        use ngt_core::landed::PrLink;
        for (link, key) in [
            (PrLink::None, KeyCode::Enter),
            (PrLink::Pr(4812), KeyCode::Char('C')),
        ] {
            let mut h = super::ci_board::shown(IconSet::Unicode);
            for _ in 0..5 {
                h.press(KeyCode::Char('j'));
            }
            let _ = commands_of(&mut h);
            h.press(KeyCode::Enter);
            let asked = commands_of(&mut h);
            let filter = asked
                .iter()
                .find_map(|c| match c {
                    Command::Landed(f) => Some(f.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("the board opens landed: {asked:?}"));
            let mut f = super::landed_view::feed();
            f.filter = filter;
            for r in &mut f.rows {
                r.repo = "org/api-gateway".into();
                r.pr = link;
                r.kind = "push".into();
                r.ci = Ci::Fail;
            }
            h.app.update(&Update::Landed(Box::new(f)));
            h.press(key);
            assert!(top(&h).contains(" runs"), "{}", top(&h));
            let asked = commands_of(&mut h);
            let Some((repo, oid)) = asked.iter().find_map(|c| match c {
                Command::LandingRuns { repo, oid } => Some((repo.clone(), oid.clone())),
                _ => None,
            }) else {
                panic!("the runs are read: {asked:?}");
            };
            h.app.update(&Update::LandingRuns(Arc::new(LandingRuns {
                repo: repo.clone(),
                oid,
                ..(*red()).clone()
            })));
            h.press(KeyCode::Enter);
            assert_eq!(
                commands_of(&mut h),
                [Command::RunJobs {
                    repo: repo.clone(),
                    run_id: 1,
                }]
            );
            h.app.update(&Update::RunJobs {
                repo: repo.clone(),
                run_id: 1,
                jobs: Arc::new(vec![job(71, "test", "failure")]),
            });
            assert_eq!(commands_of(&mut h), [Command::JobLog { repo, job_id: 71 }]);
            let first = top(&h);
            assert!(first.contains("ci › landed"), "{first}");
            assert!(first.contains("runs › log test"), "{first}");
        }
    }
}

mod landed_view {
    use super::*;
    use ngt_core::landed::{Ci, Feed, Filter, LandedRow, PrLink, Release};

    fn tag(name: &str, prerelease: bool) -> Release {
        Release::Tag {
            name: name.into(),
            prerelease,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        repo: &str,
        oid: char,
        headline: &str,
        kind: &str,
        position: u32,
        pr: PrLink,
        ci: Ci,
        release: Release,
        ago: i64,
    ) -> LandedRow {
        LandedRow {
            repo: repo.into(),
            oid: oid.to_string().repeat(40),
            headline: headline.into(),
            author_login: Some("lena-s".into()),
            landed_at_ms: NOW - ago,
            kind: kind.into(),
            actor_login: Some("lena-s".into()),
            position,
            pr,
            ci,
            failed: if ci == Ci::Fail {
                vec!["Lint".into(), "Tests".into()]
            } else {
                vec![]
            },
            red: if ci == Ci::Fail { red() } else { vec![] },
            release,
            reverts: ngt_core::landed::RevertLink::None,
            reverted_by: ngt_core::landed::RevertLink::None,
            retention: ngt_core::ci::Retention::default(),
            pr_facts: None,
            size: None,
            passed_on_retry: vec![],
            timing: Default::default(),
        }
    }

    /// NEX-68: Lint turned red on this commit; Tests was red before and is
    /// still red; a third workflow has no green run stored.
    fn red() -> Vec<ngt_core::landed::RedWorkflow> {
        use ngt_core::landed::{Change, RedWorkflow};
        let sha = |c: char| c.to_string().repeat(40);
        vec![
            RedWorkflow {
                name: "Lint".into(),
                red_since: None,
                last_green: Some(sha('9')),
                runs_from_ms: Some(NOW - 30 * DAY),
                changes: vec![
                    Change {
                        oid: sha('b'),
                        pr: PrLink::Pr(4812),
                    },
                    Change {
                        oid: sha('8'),
                        pr: PrLink::None,
                    },
                ],
                changes_total: 2,
                green_again: Some(sha('a')),
                still_red: false,
                first_red_at_ms: None,
            },
            RedWorkflow {
                name: "Tests".into(),
                red_since: Some(sha('7')),
                last_green: Some(sha('6')),
                runs_from_ms: Some(NOW - 30 * DAY),
                changes: (0..5)
                    .map(|k| Change {
                        oid: sha('7'),
                        pr: PrLink::Pr(4800 + k),
                    })
                    .collect(),
                changes_total: 9,
                green_again: None,
                still_red: true,
                first_red_at_ms: None,
            },
            RedWorkflow {
                name: "Deploy".into(),
                red_since: None,
                last_green: None,
                runs_from_ms: Some(NOW - 30 * DAY),
                changes: vec![],
                changes_total: 0,
                green_again: None,
                still_red: false,
                first_red_at_ms: None,
            },
        ]
    }

    /// NEX-262: the window by hour, as in the mockup: two hours not read
    /// (`-1`), a quiet hour (0), two red hours.
    pub(super) fn hours() -> ngt_core::landed::Hours {
        use ngt_core::landed::{HOUR_MS, Hour};
        let counts = [
            1, 2, 1, -1, -1, 3, 5, 7, 8, 6, 5, 3, 2, 3, 5, 6, 4, 3, 2, 1, 0, 1, 2, 3, 1,
        ];
        ngt_core::landed::Hours {
            first_ms: (NOW - DAY).div_euclid(HOUR_MS) * HOUR_MS,
            hours: counts
                .iter()
                .enumerate()
                .map(|(i, n)| Hour {
                    landed: (*n).max(0) as u32,
                    red: i == 10 || i == 15,
                    read: *n >= 0,
                })
                .collect(),
        }
    }

    /// NEX-69: the first commit was reverted, and the fourth reverts the
    /// third (a direct push, so it names the commit).
    pub(super) fn feed() -> Feed {
        let mut f = base_feed();
        // NEX-162: the merge commit's headline, the PR's own title and
        // author, its size, a re-run that passed, and how long CI took.
        f.rows[0].headline = "Merge pull request #14437 from lena-s/lock".into();
        f.rows[0].pr_facts = Some(ngt_core::landed::PrFacts {
            title: "Fix the lock in refresh".into(),
            author_login: Some("sam-k".into()),
            author_kind: ngt_proto::AuthorKind::User,
        });
        f.rows[0].size = Some(ngt_core::cache::Size {
            additions: 120,
            deletions: 30,
            changed_files: 4,
        });
        f.rows[0].passed_on_retry = vec!["Tests".into()];
        f.rows[0].timing = ngt_core::landed::CiTiming {
            took_ms: Some(12 * MIN),
            queued_ms: Some(2 * MIN),
        };
        f.rows[1].pr_facts = Some(ngt_core::landed::PrFacts {
            title: "Bump the TLS crate to 0.24".into(),
            author_login: Some("renovate".into()),
            author_kind: ngt_proto::AuthorKind::Bot,
        });
        f.rows[0].reverted_by = ngt_core::landed::RevertLink::Commit {
            oid: "f".repeat(40),
            pr: PrLink::Pr(14462),
        };
        f.rows[3].reverts = ngt_core::landed::RevertLink::Commit {
            oid: f.rows[2].oid.clone(),
            pr: PrLink::None,
        };
        // NEX-262: the window's facts, as the cache gives them. One
        // landing reverted; CI times; org/api-gateway's main red for 2h.
        let mut facts = ngt_core::landed::WindowFacts {
            reverted: 1,
            took: ngt_core::landed::Took::of((1..=12).map(|m| m * MIN).collect()),
            hours: hours(),
            ..Default::default()
        };
        facts.main = ngt_core::landed::MainState {
            red: vec![ngt_core::ci::BranchRow {
                tip: f.rows[1].clone(),
                newer: 1,
                red_since: ngt_core::ci::RedSince::Commit {
                    oid: f.rows[1].oid.clone(),
                    at_ms: Some(NOW - 2 * HOUR),
                },
            }],
            repos: 4,
            unknown: 1,
        };
        f.facts = Some(facts);
        f
    }

    /// A window with no landing: every hour and repo read, every main
    /// green (NEX-287: landed's empty state in the shots).
    pub(super) fn quiet() -> Feed {
        use ngt_core::landed::{Hour, Hours, MainState, WindowFacts};
        let hours = hours();
        Feed {
            rows: vec![],
            total: 0,
            failed: 0,
            facts: Some(WindowFacts {
                hours: Hours {
                    hours: vec![
                        Hour {
                            landed: 0,
                            red: false,
                            read: true,
                        };
                        hours.hours.len()
                    ],
                    ..hours
                },
                main: MainState {
                    repos: 4,
                    ..Default::default()
                },
                ..Default::default()
            }),
            failing: 0,
            releases_failing: 0,
            pending: 0,
            unreached: 0,
            gone: 0,
            ..feed()
        }
    }

    fn base_feed() -> Feed {
        Feed {
            filter: Default::default(),
            rows: vec![
                row(
                    "cli/cli",
                    'a',
                    "Fix the lock in refresh",
                    "pr_merge",
                    0,
                    PrLink::Pr(14437),
                    Ci::Pass,
                    Release::NotYet,
                    20 * MIN,
                ),
                row(
                    "org/api-gateway",
                    'b',
                    "Bump the TLS crate",
                    "merge_queue_merge",
                    0,
                    PrLink::Pr(4812),
                    Ci::Fail,
                    tag("gateway@v3.0.0-rc.1", true),
                    2 * HOUR,
                ),
                row(
                    "org/web-app",
                    'c',
                    "Hotfix: header height",
                    "push",
                    0,
                    PrLink::None,
                    Ci::Running,
                    tag("v2.101.0", false),
                    3 * HOUR,
                ),
                row(
                    "org/web-app",
                    'd',
                    "Prepare the hotfix",
                    "push",
                    1,
                    PrLink::Unknown,
                    Ci::Unknown,
                    Release::Unknown,
                    3 * HOUR,
                ),
                row(
                    "org/infra",
                    'e',
                    "Rewrite the deploy script",
                    "force_push",
                    0,
                    PrLink::None,
                    Ci::NoRuns,
                    Release::NoReleases,
                    16 * HOUR,
                ),
            ],
            total: 5,
            // The one `Ci::Fail` row above (NEX-266: the cache counts it).
            failed: 1,
            since_ms: NOW - 24 * HOUR,
            repos: 4,
            failing: 1,
            releases_failing: 1,
            unsynced: 0,
            synced_at_ms: Some(NOW - 2 * MIN),
            complete_since_ms: Some(NOW - 90 * 24 * HOUR),
            history: Default::default(),
            pending: 2,
            unreached: 1,
            gone: 1,
            problem: None,
            ..Default::default()
        }
    }

    /// `L` opens it for the last 24 hours; the answer arrives; UTC+2.
    pub(super) fn opened(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        h.app
            .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('L'));
        let asked = commands_of(&mut h);
        assert!(
            asked.contains(&Command::Landed(Filter {
                limit: ngt_core::landed::FEED_LIMIT,
                repo: None,
                since: ngt_core::landed::DEFAULT_SINCE,
            })),
            "{asked:?}"
        );
        h.app.update(&Update::Landed(Box::new(feed())));
        h
    }

    /// NEX-231 (colour, `painted`): facts are not doubts. A force push,
    /// a change with no PR and a retry are notable (magenta), running CI
    /// is pending (cyan), "unreleased" is dim; yellow stays for data that
    /// may be incomplete or untrue.
    #[test]
    fn landed_facts_in_colour() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.app
            .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
        h.press(KeyCode::Char('L'));
        h.app.update(&Update::Landed(Box::new(feed())));
        insta::assert_snapshot!(super::diff_view::painted(&h, 200, 11));
    }

    #[test]
    fn long_landed_titles_leave_room_for_line_counts() {
        let mut h = opened(IconSet::Unicode);
        let mut data = feed();
        data.rows[0].pr_facts.as_mut().unwrap().title = "A very long PR title ".repeat(50);
        h.app.update(&Update::Landed(Box::new(data)));
        for width in [80, 119, 120, 200] {
            let screen = h.screen(width, 24);
            let row = screen.lines().find(|line| line.contains("#14437")).unwrap();
            assert!(
                row.contains("+120") && row.contains("−30"),
                "{width}: {screen}"
            );
            // The counts end under the SIZE head, at the row's end.
            let head = screen.lines().find(|l| l.contains("SIZE")).unwrap();
            assert_eq!(
                row.chars().position(|c| c == '+'),
                head.find("SIZE").map(|at| at + "SIZE".len() - 10),
                "the counts stay aligned at {width}: {screen}"
            );
            assert!(screen.contains("CI took"), "{width}: {screen}");
        }
    }

    /// NEX-149: `:landed --repo a` is replaced by `:landed --repo b`
    /// before its answer comes. b's view drops a's late answer and a's
    /// failure, and shows its own.
    #[test]
    fn a_replaced_views_late_answer_is_not_shown() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        let open = |h: &mut Harness, repo: &str| {
            h.press(KeyCode::Char(':'));
            type_text(h, &format!("landed --repo {repo}"));
            h.press(KeyCode::Enter);
        };
        let only = |repo: &str| Filter {
            repo: Some(repo.into()),
            ..Filter::default()
        };
        open(&mut h, "org/a");
        open(&mut h, "org/b");
        let _ = commands_of(&mut h);
        h.app.update(&Update::Landed(Box::new(Feed {
            filter: only("org/a"),
            ..feed()
        })));
        h.app.update(&Update::LandedFailed {
            filter: only("org/a"),
            message: "the cache is busy".into(),
        });
        let screen = h.screen(200, 50);
        assert!(!screen.contains("Fix the lock in refresh"), "{screen}");
        assert!(!screen.contains("busy"), "{screen}");
        h.app.update(&Update::Landed(Box::new(Feed {
            filter: only("org/b"),
            ..feed()
        })));
        assert!(h.screen(200, 50).contains("Fix the lock in refresh"));
    }

    /// NEX-70: `o` opens the commit's PR, or the commit when it has none.
    #[test]
    fn o_opens_the_pr_or_the_commit() {
        use ngt_core::web::Page;
        let mut h = opened(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('o'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('o'));
        assert_eq!(
            browsed(&mut h),
            [
                Page::Pr {
                    repo: "cli/cli".into(),
                    number: 14437,
                    files: false,
                },
                Page::Commit {
                    repo: "org/web-app".into(),
                    oid: "c".repeat(40),
                },
            ]
        );
        h.app.update(&Update::Browsing {
            url: "https://github.com/org/web-app/commit/cc".into(),
        });
        assert!(
            h.screen(120, 12)
                .contains("opening https://github.com/org/web-app/commit/cc")
        );
    }

    #[test]
    fn landed_80x24() {
        insta::assert_snapshot!(opened(IconSet::Unicode).screen(80, 24));
    }

    /// NEX-262: the large header with the landed view's facts.
    #[test]
    fn landed_120x35() {
        insta::assert_snapshot!(opened(IconSet::Unicode).screen(120, 35));
    }

    /// NEX-162: a landing shows its PR's title, not the merge commit's
    /// headline; wide, its author, size and CI time. A direct push and a
    /// force push say "no PR"; a re-run that ngt saw fail and pass says
    /// "passed on retry", never "flaky".
    #[test]
    fn rows_show_the_pr_title_and_mark_changes_without_a_pr() {
        let h = opened(IconSet::Unicode);
        let wide = h.screen(200, 50);
        let line = |screen: &str, oid: char| {
            screen
                .lines()
                .find(|l| l.contains(&oid.to_string().repeat(7)))
                .unwrap_or_else(|| panic!("no {oid} in\n{screen}"))
                .to_owned()
        };
        let a = line(&wide, 'a');
        assert!(a.contains("Fix the lock in refresh"), "{a}");
        assert!(!a.contains("Merge pull request"), "{a}");
        assert!(a.contains("sam-k"), "the PR's author: {a}");
        assert!(a.contains("+120") && a.contains("−30"), "{a}");
        assert!(wide.contains("passed on retry (Tests)"), "{wide}");
        // NEX-262: against the window's median.
        assert!(
            wide.contains("CI took 12m (median 6m), waited 2m to start"),
            "{wide}"
        );
        assert!(!wide.contains("flaky"));
        assert!(line(&wide, 'c').contains("no PR"), "a direct push");
        assert!(line(&wide, 'e').contains("no PR"), "a force push");
        assert!(!line(&wide, 'b').contains("no PR"));
        // Narrow: the title stays; the author column goes.
        let screen = h.screen(100, 24);
        let narrow = screen
            .lines()
            .find(|row| row.contains("Fix the lock"))
            .unwrap();
        assert!(narrow.contains("Fix the lock"), "{narrow}");
        assert!(!narrow.contains("sam-k"), "{narrow}");
    }

    #[test]
    fn landed_200x50() {
        insta::assert_snapshot!(opened(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn landed_ascii_80x24() {
        insta::assert_snapshot!(opened(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-162: older events are still being read. The view says how many
    /// repos reach back to the window's start, and which repo is last.
    fn reading(icons: IconSet) -> Harness {
        let mut h = opened(icons);
        let mut f = feed();
        f.complete_since_ms = Some(NOW - 5 * HOUR);
        f.history = ngt_core::events::History {
            repos: 4,
            done: 2,
            behind: Some(("microsoft/vscode".into(), Some(NOW - 5 * HOUR))),
            reading: true,
        };
        h.app.update(&Update::Landed(Box::new(f)));
        h
    }

    #[test]
    fn landed_reading_history_80x24() {
        insta::assert_snapshot!(reading(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn landed_reading_history_200x50() {
        insta::assert_snapshot!(reading(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn landed_reading_history_ascii_80x24() {
        insta::assert_snapshot!(reading(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-162: the progress replaces "history not complete yet"; a repo
    /// with no complete history is named as not read yet.
    #[test]
    fn the_history_progress_names_the_repo_that_is_last() {
        let screen = reading(IconSet::Unicode).screen(200, 50);
        assert!(
            screen.contains("reading history: 2 of 4 repos (microsoft/vscode from 5h ago)"),
            "{screen}"
        );
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        f.complete_since_ms = None;
        f.history = ngt_core::events::History {
            repos: 1,
            done: 0,
            behind: Some(("cli/cli".into(), None)),
            reading: true,
        };
        h.app.update(&Update::Landed(Box::new(f)));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("reading history: 0 of 1 repo (cli/cli not read yet)"),
            "{screen}"
        );
        assert!(!screen.contains("history not complete yet"), "{screen}");
    }

    /// Each state reads as itself: unknown is never shown as passing or
    /// as a direct push; a failing commit names its workflows.
    #[test]
    fn unknown_states_say_unknown() {
        let mut h = opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("Lint first failed here") && screen.contains("Tests red since"),
            "{screen}"
        );
        let line = |needle: &str| {
            screen
                .lines()
                .find(|l| l.contains(needle))
                .unwrap_or_else(|| panic!("no {needle:?} in\n{screen}"))
        };
        assert!(line("Fix the lock").contains("#14437"));
        assert!(line("Fix the lock").contains("✓ passing"));
        assert!(line("TLS crate").contains("✗ failing"));

        assert!(line("Hotfix").contains("no PR"));
        assert!(line("Prepare the hotfix").contains("? PR"));
        assert!(line("Prepare the hotfix").contains("? not known"));
        assert!(line("deploy script").contains("no runs"));
        assert!(line("deploy script").contains("force push"));
        // NEX-65: the first release, or why there is none.
        assert!(line("Fix the lock").contains("unreleased"));
        assert!(
            line("TLS crate").contains("gateway@v3.0.0-rc.1ᵖ"),
            "{screen}"
        );
        assert!(line("Hotfix").contains("v2.101.0"));
        assert!(line("Prepare the hotfix").contains("? release"));
        assert!(line("deploy script").contains("no releases"));
        assert!(
            screen.contains("releases of 1 repo failed to sync"),
            "{screen}"
        );
        // The later commit of a landing shares its time.
        assert!(line("Hotfix").contains("09:11"));
        assert!(!line("Prepare the hotfix").contains("09:11"));
        assert!(screen.contains("1 failed CI"), "{screen}");
        assert!(screen.contains("2 landings not read yet"), "{screen}");
        assert!(screen.contains("1 landing too deep"), "{screen}");
    }

    /// NEX-52: why the last sync stopped heads the notes.
    #[test]
    fn a_stopped_sync_is_said_first() {
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        f.problem = Some("the last event sync stopped: token revoked".into());
        h.app.update(&Update::Landed(Box::new(f)));
        let screen = h.screen(200, 34);
        // The notes line starts with it, under the summary, the hourly
        // bar and the red branch line (NEX-262).
        assert!(
            screen
                .lines()
                .any(|l| l.starts_with("\" ✗ the last event sync stopped: token revoked")),
            "{screen}"
        );
    }

    /// `:landed` takes the grammar's filters; `last` and more than 30
    /// days are errors in the bar; new data refreshes an open view.
    #[test]
    fn the_bar_opens_it_with_filters_and_new_data_refreshes_it() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "landed --since 7d --repo cli/cli");
        h.press(KeyCode::Enter);
        let want = Command::Landed(Filter {
            limit: ngt_core::landed::FEED_LIMIT,
            repo: Some("cli/cli".into()),
            since: std::time::Duration::from_secs(7 * 24 * 3600),
        });
        assert!(commands_of(&mut h).contains(&want));
        h.app.update(&Update::EventsChanged);
        assert!(commands_of(&mut h).contains(&want));
        h.press(KeyCode::Char('r'));
        assert!(commands_of(&mut h).contains(&Command::SyncEvents));

        for bad in ["landed --since last", "landed --since 31d"] {
            h.press(KeyCode::Char(':'));
            type_text(&mut h, bad);
            h.press(KeyCode::Enter);
            assert!(
                !commands_of(&mut h)
                    .iter()
                    .any(|c| matches!(c, Command::Landed(_))),
                "{bad}"
            );
            assert!(h.app.bar_open(), "{bad}: the bar stays open with the error");
            h.press(KeyCode::Esc);
        }
    }

    fn target(repo: &str, number: u64) -> ngt_core::grammar::PrTarget {
        ngt_core::grammar::PrTarget::Ref {
            host: None,
            full_name: repo.into(),
            number,
        }
    }

    /// NEX-51: Enter on a commit with a PR finds the PR and opens it on
    /// top of `:landed`; `esc` comes back, stops the PR's refresh, and
    /// reads the feed again: the cache may have changed (NEX-144).
    #[test]
    fn enter_opens_the_commits_pr_and_esc_comes_back() {
        let mut h = opened(IconSet::Unicode);
        let depth = h.app.depth();
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        let want = target("cli/cli", 14437);
        assert!(commands_of(&mut h).contains(&Command::Find(want.clone())));
        assert!(h.screen(200, 50).contains("opening #14437"));
        h.app.update(&Update::Found {
            target: want,
            pr: Box::new(queue()[0].clone()),
        });
        assert_eq!(h.app.depth(), depth + 1, "on top of :landed");
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Open(_)))
        );
        h.press(KeyCode::Esc);
        assert_eq!(h.app.depth(), depth);
        let asked = commands_of(&mut h);
        assert!(asked.contains(&Command::Close));
        assert!(
            asked.contains(&Command::Landed(Filter {
                limit: ngt_core::landed::FEED_LIMIT,
                repo: None,
                since: ngt_core::landed::DEFAULT_SINCE,
            })),
            "{asked:?}"
        );
        assert!(h.screen(200, 50).contains("Fix the lock in refresh"));
    }

    /// NEX-144 review: `L` over a PR opened from `:landed` goes back to
    /// the feed and reads it once, not twice (Back and reopen).
    #[test]
    fn l_over_a_pr_reads_the_feed_once() {
        let mut h = opened(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        let want = target("cli/cli", 14437);
        h.app.update(&Update::Found {
            target: want,
            pr: Box::new(queue()[0].clone()),
        });
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('L'));
        let reads = commands_of(&mut h)
            .iter()
            .filter(|c| matches!(c, Command::Landed(_)))
            .count();
        assert_eq!(reads, 1);
    }

    /// The cursor skips day headers. A direct push, a commit whose PR is
    /// not known and a force push with no PR open their runs (NEX-290);
    /// a failed find says why.
    #[test]
    fn enter_on_a_commit_without_a_pr_says_why() {
        let mut h = opened(IconSet::Unicode);
        let _ = commands_of(&mut h);
        // Messages are in the header (NEX-157).
        let notes = |h: &Harness| {
            h.screen(200, 50)
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        // NEX-280: Enter is offered only on a commit with a known PR.
        assert!(offers(&mut h, "enter", "open PR"));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        assert!(!offers(&mut h, "enter", "open PR"));
        assert!(offers(&mut h, "enter", "CI runs"));
        h.press(KeyCode::Enter);
        assert!(notes(&h).contains("landed › ccccccc runs"), "{}", notes(&h));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('j'));
        assert!(!offers(&mut h, "enter", "open PR"));
        assert!(offers(&mut h, "enter", "CI runs"));
        h.press(KeyCode::Enter);
        assert!(notes(&h).contains("landed › ddddddd runs"), "{}", notes(&h));
        h.press(KeyCode::Esc);
        // Past the day header to the force push, then back up to #4812.
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Enter);
        assert!(notes(&h).contains("landed › eeeeeee runs"), "{}", notes(&h));
        h.press(KeyCode::Esc);
        for _ in 0..3 {
            h.press(KeyCode::Char('k'));
        }
        h.press(KeyCode::Enter);
        let want = target("org/api-gateway", 4812);
        assert!(commands_of(&mut h).contains(&Command::Find(want.clone())));
        h.app.update(&Update::FindFailed {
            target: want,
            code: "not_found",
            message: "org/api-gateway#4812 was not found".into(),
        });
        assert!(notes(&h).contains("#4812 was not found"), "{}", notes(&h));
        assert!(
            !commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Open(_)))
        );
    }

    /// New landings arrive at the top: the cursor stays on its commit.
    #[test]
    fn the_cursor_stays_on_its_commit_when_new_data_arrives() {
        let mut h = opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        let mut f = feed();
        let mut fresh = f.rows[0].clone();
        fresh.oid = "f".repeat(40);
        fresh.headline = "A newer change".into();
        f.rows.insert(0, fresh);
        h.app.update(&Update::Landed(Box::new(f)));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert!(commands_of(&mut h).contains(&Command::Find(target("org/api-gateway", 4812))));
    }

    /// NEX-68: on a red commit, a footer says per red workflow where it
    /// turned red, what changed since it was last green, and whether it
    /// was green again. Rows above do not move.
    #[test]
    fn a_red_commit_explains_what_changed_since_green() {
        let mut h = opened(IconSet::Unicode);
        // The red line in the header says "first failed at"; the
        // footer's own words are "failed here" and "red since".
        let footer = |s: &str| s.contains("failed here") || s.contains(" red since ");
        assert!(!footer(&h.screen(200, 50)), "no footer on a green row");
        h.press(KeyCode::Char('j'));
        let screen = h.screen(200, 50);
        let line = |needle: &str| {
            screen
                .lines()
                .find(|l| l.contains(needle))
                .unwrap_or_else(|| panic!("no {needle:?} in\n{screen}"))
                .trim_matches([' ', '"'])
                .to_owned()
        };
        assert_eq!(
            line(" Lint first failed here"),
            "Lint first failed here · 2 changes since green at 9999999: #4812, 8888888 · green again at aaaaaaa"
        );
        assert_eq!(
            line(" Tests red"),
            "Tests red since 7777777 · 9 changes since green at 6666666: #4800, #4801, #4802, #4803, #4804 and 4 more · still red at the newest run"
        );
        assert_eq!(
            line(" Deploy"),
            "Deploy has no green run stored since 25 Aug"
        );
        // The list keeps its place: the first row is still on screen.
        assert!(screen.contains("Fix the lock in refresh"));
        h.press(KeyCode::Char('j'));
        assert!(!footer(&h.screen(200, 50)), "gone on a green row");
    }

    #[test]
    fn failed_workflow_names_show_without_streak_history() {
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        // A commit outside the stored main chain has CI but no streak history.
        f.rows[1].failed = vec!["Publish artifacts".into()];
        f.rows[1].red.clear();
        h.app.update(&Update::Landed(Box::new(f)));
        h.press(KeyCode::Char('j'));
        for width in [80, 200] {
            let screen = h.screen(width, 24);
            assert!(screen.contains("Failed CI: Publish artifacts"), "{screen}");
            assert!(!screen.contains("failed here"), "{screen}");
        }
    }

    #[test]
    fn older_landed_keeps_the_filter_and_ignores_a_late_smaller_read() {
        let mut h = opened(IconSet::Unicode);
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "repo:cli/cli");
        h.press(KeyCode::Enter);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('m'));
        let mut f = feed();
        f.filter = f.filter.older(f.total).unwrap();
        assert!(commands_of(&mut h).contains(&Command::Landed(f.filter.clone())));
        assert!(h.screen(200, 50).contains("last 24 hours"));
        h.app.update(&Update::Landed(Box::new(f)));
        h.app.update(&Update::Landed(Box::new(feed())));
        let screen = h.screen(200, 50);
        assert!(screen.contains("last 7 days"), "{screen}");
        assert!(screen.contains("repo:cli/cli"), "{screen}");
        assert!(screen.contains("Today 11:51 · cli/cli"), "{screen}");
    }

    /// NEX-266: the header counts failed CI over the whole window, as
    /// the cache says, not over the rows loaded: 7 failed in 900 commits
    /// with no failure among the rows shown.
    #[test]
    fn the_failed_count_is_the_windows() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('L'));
        let mut f = feed();
        for r in &mut f.rows {
            r.ci = Ci::Pass;
        }
        f.total = 900;
        f.failed = 7;
        h.app.update(&Update::Landed(Box::new(f)));
        let screen = h.screen(120, 24);
        assert!(screen.contains("✗ 7 failed CI"), "{screen}");
        assert!(screen.contains("900 commits"), "{screen}");
    }

    #[test]
    fn landed_red_80x24() {
        let mut h = opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn landed_red_ascii_80x24() {
        let mut h = opened(IconSet::Ascii);
        h.press(KeyCode::Char('j'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// A landing with long values in the columns that grow (NEX-283).
    fn with_long_values() -> Harness {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('L'));
        let mut f = feed();
        let long = &mut f.rows[1];
        long.repo = "kubernetes-sigs/cluster-api-ops".into();
        long.author_login = Some("dependabot-preview".into());
        long.pr_facts = None;
        long.headline = long_title();
        long.release = Release::Tag {
            name: "cluster-api@1.10.0-rc1".into(),
            prerelease: true,
        };
        h.app.update(&Update::Landed(Box::new(f)));
        h
    }

    /// NEX-283: from 160 columns the title stops at 72 cells, still cut
    /// with the ellipsis, and the repo, the author and the release take
    /// its cells up to their widest value. Below 160 nothing moves.
    #[test]
    fn a_wide_terminal_caps_the_title_and_widens_the_others() {
        let h = with_long_values();
        let screen = h.screen(200, 50);
        assert_eq!(cut_cells(&screen, "A very"), 71, "{screen}");
        let row = screen.lines().find(|l| l.contains("A very")).unwrap();
        for whole in [
            "kubernetes-sigs/cluster-api-ops",
            "dependabot-preview",
            "cluster-api@1.10.0-rc1ᵖ",
        ] {
            assert!(row.contains(whole), "{row}");
        }
        let screen = h.screen(159, 50);
        let row = screen.lines().find(|l| l.contains("A very")).unwrap();
        for cut in [
            "kubernetes-sigs/cluster-api-⋯",
            "dependabot-pr⋯",
            "cluster-ap⋯ᵖ",
        ] {
            assert!(row.contains(cut), "{row}");
        }
    }

    /// NEX-283: the columns measure every row of the feed, so a tab that
    /// hides the widest row moves no column.
    #[test]
    fn a_tab_that_hides_the_widest_row_moves_no_column() {
        let mut h = with_long_values();
        let head = |h: &Harness| {
            let screen = h.screen(200, 50);
            col(&screen, "AUTHOR", "OID")
        };
        let all = head(&h);
        h.press(KeyCode::Char('3'));
        assert!(!h.screen(200, 50).contains("A very"), "the row is hidden");
        assert_eq!(head(&h), all);
    }

    /// Review of #316: a value that fills or overflows its column keeps
    /// a space before the next one, at every width; a force push with a
    /// PR keeps its size, as only a change with no PR has none.
    #[test]
    fn columns_keep_their_gap_and_a_force_push_keeps_its_size() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('L'));
        let mut f = feed();
        let long = &mut f.rows[1];
        long.repo = "kubernetes/kubernetes-sigs-cluster-api".into();
        long.author_login = Some("dependabot[bot]".into());
        long.pr_facts = None;
        long.headline = "A very long title ".repeat(12);
        long.release = Release::NoReleases;
        let push = &mut f.rows[4];
        push.pr = PrLink::Pr(77);
        push.size = Some(ngt_core::cache::Size {
            additions: 9,
            deletions: 4,
            changed_files: 1,
        });
        h.app.update(&Update::Landed(Box::new(f)));
        for w in [60, 80, 100, 120, 160, 200, 240] {
            let screen = h.screen(w, 30);
            let row = screen
                .lines()
                .find(|l| l.contains("kubernetes/"))
                .unwrap_or_else(|| panic!("{w}: {screen}"));
            let ell = ngt_tui::theme::Icons::for_set(IconSet::Unicode).ellipsis;
            assert!(!row.contains(&format!("{ell}#")), "{w}: {row}");
            assert!(!row.contains("[bot]A"), "{w}: {row}");
            assert!(!row.contains(&format!("{ell}no releases")), "{w}: {row}");
            assert!(!row.contains("titleno releases"), "{w}: {row}");
            // A glyph-only CI column has no head (below 80 columns).
            assert!(!screen.contains("CITIME"), "{w}: {screen}");
            assert!(!screen.contains(&format!("{ell} TIME")), "{w}: {screen}");
        }
        let screen = h.screen(120, 30);
        let forced = screen
            .lines()
            .find(|l| l.contains("Rewrite the deploy"))
            .unwrap();
        assert!(forced.contains("+9") && forced.contains("−4"), "{forced}");
    }

    /// NEX-262: the hourly bar. An hour not read is `⋅`, never a bar;
    /// a quiet hour is blank; red hours have a `✗` under them; a window
    /// wider than the terminal merges hours and says so; without the
    /// window's facts there is no bar.
    #[test]
    fn the_hourly_bar_marks_unread_and_red_hours_and_merges_to_fit() {
        let h = opened(IconSet::Unicode);
        let screen = h.screen(120, 35);
        let bar = screen
            .lines()
            .find(|l| l.contains("per hour"))
            .unwrap_or_else(|| panic!("{screen}"));
        let cells: Vec<char> = bar.chars().skip(15).take(25).collect();
        assert_eq!(cells[3], '⋅', "{bar}");
        assert_eq!(cells[4], '⋅', "{bar}");
        assert_eq!(cells[20], ' ', "a quiet hour: {bar}");
        assert_eq!(cells[8], '█', "the most: {bar}");
        assert_eq!(cells[0], '▁', "one commit is never blank: {bar}");
        assert!(bar.contains("⋅ not read  ✗ red on main  ▁ 1 to █ 8 commits per hour"));
        let marks = screen
            .lines()
            .skip_while(|l| !l.contains("per hour"))
            .nth(1)
            .unwrap();
        let red: Vec<usize> = marks
            .chars()
            .skip(15)
            .enumerate()
            .filter(|(_, c)| *c == '✗')
            .map(|(i, _)| i)
            .collect();
        assert_eq!(red, [10, 15], "{marks}");

        // 30 days: groups of 12 hours at 120 columns, of 6 at 200.
        let mut wide = Harness::new(IconSet::Unicode).with(normal());
        wide.press(KeyCode::Char('L'));
        let mut f = feed();
        let facts = f.facts.as_mut().unwrap();
        facts.hours.hours = (0..721)
            .map(|i| ngt_core::landed::Hour {
                landed: (i % 5) as u32,
                red: i == 700,
                // In the red hour's group: the group is not read whole.
                read: i != 701,
            })
            .collect();
        wide.app.update(&Update::Landed(Box::new(f)));
        for (w, per) in [(120, "per 12 hours"), (200, "per 6 hours")] {
            let screen = wide.screen(w, 50);
            let bar = screen
                .lines()
                .find(|l| l.contains(per))
                .unwrap_or_else(|| panic!("{w}: {screen}"));
            assert!(bar.contains(" now"), "{bar}");
            assert!(bar.chars().count() <= usize::from(w) + 2, "{bar}");
            // A group not read whole is `⋅`, with no red mark under it.
            assert!(bar.contains('⋅'), "{bar}");
            let below = screen
                .lines()
                .skip_while(|l| !l.contains(per))
                .nth(1)
                .unwrap();
            let marks = below.starts_with(&format!("\"{}", " ".repeat(14)));
            assert!(!(marks && below.contains('✗')), "{below}");
        }

        let mut none = Harness::new(IconSet::Unicode).with(normal());
        none.press(KeyCode::Char('L'));
        let mut f = feed();
        f.facts = None;
        none.app.update(&Update::Landed(Box::new(f)));
        assert!(!none.screen(120, 35).contains("per hour"));
    }

    /// Review of #318: the notes that say how far to trust the data rank
    /// above the hourly bar. With many notes at 80x24 they stay whole and
    /// the bar gives way; with none, the bar and its marks show.
    #[test]
    fn notes_outrank_the_hourly_bar() {
        let busy = opened(IconSet::Unicode).screen(80, 24);
        assert!(busy.contains("1 repo failed to sync"), "{busy}");
        assert!(!busy.contains("More feed notes"), "{busy}");
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('L'));
        let mut f = feed();
        f.failing = 0;
        f.releases_failing = 0;
        f.pending = 0;
        f.unreached = 0;
        f.gone = 0;
        f.complete_since_ms = Some(NOW - 30 * DAY);
        h.app.update(&Update::Landed(Box::new(f)));
        let calm = h.screen(80, 24);
        assert!(calm.contains(" per hour "), "{calm}");
        let marks = calm
            .lines()
            .skip_while(|l| !l.contains(" per hour "))
            .nth(1)
            .unwrap();
        assert!(marks.contains('✗'), "{calm}");
    }

    /// NEX-262: a bot that wrote a landed PR is `(name)`, faint and
    /// italic, as in the PR list; `/is:bot` keeps its rows only.
    #[test]
    fn a_bot_author_reads_as_a_bot_and_filters() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char('L'));
        h.app.update(&Update::Landed(Box::new(feed())));
        let buf = h.drawn(120, 35).buffer().clone();
        let row = (0..35)
            .find(|y| {
                (0..120)
                    .map(|x| buf[(x, *y)].symbol())
                    .collect::<String>()
                    .contains("(renovate)")
            })
            .expect("a bot author");
        let x = (0..120).find(|x| buf[(*x, row)].symbol() == "(").unwrap();
        assert!(
            buf[(x, row)]
                .modifier
                .contains(ratatui::style::Modifier::ITALIC)
        );
        for key in "/is:bot".chars() {
            h.press(KeyCode::Char(key));
        }
        h.press(KeyCode::Enter);
        let screen = h.screen(120, 35);
        assert!(screen.contains("Bump the TLS crate"), "{screen}");
        assert!(!screen.contains("Fix the lock"), "{screen}");
    }

    /// NEX-262: the quick filters. Each tab shows its rows with the
    /// counts of every tab; Tab and Shift-Tab cycle, digits jump; the
    /// user's `/` filter applies on top; an empty tab says so and names
    /// the key that shows all; the context names the tab.
    #[test]
    fn tabs_filter_landed_and_count_each_view() {
        let mut h = opened(IconSet::Unicode);
        let rows = |h: &Harness| {
            let screen = h.screen(120, 60);
            [
                "Fix the lock",
                "Bump the TLS",
                "Hotfix: header",
                "Prepare the",
                "Rewrite the",
            ]
            .into_iter()
            .filter(|t| screen.contains(t))
            .count()
        };
        let screen = h.screen(120, 34);
        assert!(
            screen.contains("[1 All 5]  2 Red 1   3 Reverts 2   4 Direct 2   5 Bots 1"),
            "{screen}"
        );
        assert_eq!(rows(&h), 5);
        h.press(KeyCode::Char('2'));
        let screen = h.screen(120, 34);
        assert!(screen.contains("[2 Red 1]"), "{screen}");
        assert!(screen.contains("Bump the TLS") && rows(&h) == 1, "{screen}");
        h.press(KeyCode::Tab);
        assert!(h.screen(120, 34).contains("[3 Reverts 2]"));
        assert_eq!(rows(&h), 2);
        h.press(KeyCode::BackTab);
        h.press(KeyCode::BackTab);
        assert!(h.screen(120, 34).contains("[1 All 5]"));
        // The `/` filter on top: the counts follow it.
        for c in "/repo:org/web".chars() {
            h.press(KeyCode::Char(c));
        }
        h.press(KeyCode::Enter);
        let screen = h.screen(120, 34);
        assert!(
            screen.contains("[1 All 2]  2 Red 0   3 Reverts 1   4 Direct 1"),
            "{screen}"
        );
        h.press(KeyCode::Char('2'));
        let screen = h.screen(120, 34);
        assert!(
            screen.contains(
                "No commit matches /repo:org/web here. esc clears the filter · 1 shows all"
            ),
            "{screen}"
        );
        // The context block names the tab.
        let large = h.screen(120, 35);
        assert!(large.contains("filter   Red, repo:org/web"), "{large}");
    }

    /// NEX-255: a new read of the same window marks and tints a new
    /// landing and CI that failed since, and tints the red line when a
    /// branch newly turns red; the tints fade to the normal style, the
    /// marks stay until selected. A first read marks nothing.
    #[test]
    fn a_new_read_marks_new_landings_and_new_failures() {
        use ngt_tui::theme::{Background, Colours};
        let toned = Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(
                Some(Background::Dark),
                Some(Colours {
                    fg: [0xdc; 3],
                    bg: [0x15, 0x19, 0x1f],
                }),
            );
        let mut h = Harness::themed(toned).with(normal());
        h.app
            .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
        h.press(KeyCode::Char('L'));
        let mut first = feed();
        first.facts.as_mut().unwrap().main.red.clear();
        h.app.update(&Update::Landed(Box::new(first.clone())));
        let row_of = |buf: &ratatui::buffer::Buffer, text: &str| {
            (0..buf.area.height).find(|&y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .contains(text)
            })
        };
        let buf = h.drawn(120, 34).buffer().clone();
        let calm_bg = buf[(30, row_of(&buf, "Hotfix: header").unwrap())].bg;
        assert!(
            !buf.content().iter().any(|c| c.symbol() == "✦"),
            "a first read"
        );
        assert_eq!(h.app.next_frame_ms(), None);

        let mut next = first;
        let mut new = next.rows[0].clone();
        new.oid = "9".repeat(40);
        new.pr_facts = None;
        new.headline = "Brand new landing".into();
        new.landed_at_ms = NOW;
        next.rows.insert(0, new);
        let hotfix = next
            .rows
            .iter_mut()
            .find(|r| r.headline.starts_with("Hotfix"))
            .unwrap();
        hotfix.ci = Ci::Fail;
        next.facts = feed().facts;
        h.app.update(&Update::Landed(Box::new(next)));
        let buf = h.drawn(120, 34).buffer().clone();
        let fresh = row_of(&buf, "Brand new lan").unwrap();
        let failed = row_of(&buf, "Hotfix: header").unwrap();
        let red_line = row_of(&buf, "main red in").unwrap();
        // The cursor stays on the first row it had, so the new one is
        // marked; the failed one too.
        assert_eq!(buf[(0, fresh)].symbol(), "✦");
        assert_eq!(buf[(0, failed)].symbol(), "✦");
        assert!(buf[(30, fresh)].bg != calm_bg && buf[(30, failed)].bg != calm_bg);
        assert!(buf[(5, red_line)].bg != ratatui::style::Color::Reset);
        assert!(h.app.next_frame_ms().is_some());

        h.app
            .set_now(NOW + ngt_tui::fx::ESCALATION_HOLD_MS + ngt_tui::fx::FADE_MS);
        let after = h.drawn(120, 34).buffer().clone();
        assert_eq!(
            after[(30, row_of(&after, "Hotfix: header").unwrap())].bg,
            calm_bg
        );
        assert_eq!(
            after[(5, row_of(&after, "main red in").unwrap())].bg,
            ratatui::style::Color::Reset
        );
        assert_eq!(
            after[(0, row_of(&after, "Hotfix: header").unwrap())].symbol(),
            "✦"
        );
        assert_eq!(h.app.next_frame_ms(), None);
        // Selected, then left: the mark is gone.
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('k'));
        let seen = h.drawn(120, 34).buffer().clone();
        assert_eq!(
            seen[(0, row_of(&seen, "Hotfix: header").unwrap())].symbol(),
            " "
        );
        assert_eq!(
            seen[(0, row_of(&seen, "Brand new lan").unwrap())].symbol(),
            "✦"
        );
    }

    /// NEX-262: `n` and `N` go to the next and previous landing whose
    /// CI failed; at the end they say so and stay.
    #[test]
    fn n_and_shift_n_jump_between_failed_landings() {
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        f.rows[2].ci = Ci::Fail;
        f.rows[3].ci = Ci::Fail;
        h.app.update(&Update::Landed(Box::new(f)));
        let chosen = |h: &Harness| {
            h.screen(120, 30)
                .lines()
                .find(|l| l.starts_with("\"›"))
                .unwrap_or_default()
                .to_owned()
        };
        assert!(chosen(&h).contains("Fix the lock"), "starts at the top");
        h.press(KeyCode::Char('n'));
        assert!(chosen(&h).contains("Bump the TLS"), "{}", chosen(&h));
        h.press(KeyCode::Char('n'));
        assert!(chosen(&h).contains("Hotfix: header"), "{}", chosen(&h));
        h.press(KeyCode::Char('n'));
        assert!(chosen(&h).contains("Prepare the hotfix"), "{}", chosen(&h));
        h.press(KeyCode::Char('n'));
        let screen = h.screen(120, 30);
        assert!(screen.contains("no failed CI below"), "{screen}");
        assert!(chosen(&h).contains("Prepare the hotfix"), "stays");
        // The nearest one above.
        h.press(KeyCode::Char('N'));
        assert!(chosen(&h).contains("Hotfix: header"), "{}", chosen(&h));
    }

    /// NEX-262: the red branch line shows only while a branch is red;
    /// the large header's context says how many are red, green and not
    /// known (`?`); a change without a PR has no size (`-`), not an unknown
    /// one (`?`).
    #[test]
    fn main_now_shows_only_when_red_and_counts_in_the_context() {
        let h = opened(IconSet::Unicode);
        let screen = h.screen(120, 35);
        assert!(
            screen.contains(
                "✗ main red in org/api-gateway for 2h · Lint first failed at #4812 · 2 changes since green at 9999999 · also Tests"
            ),
            "{screen}"
        );
        assert!(screen.contains("main     1 red, 2 green, 1 ?"), "{screen}");
        let push = screen
            .lines()
            .find(|l| l.contains("Hotfix: header"))
            .unwrap();
        assert!(
            push.trim_end_matches('"').trim_end().ends_with('-'),
            "{push}"
        );
        let mut green = Harness::new(IconSet::Unicode).with(normal());
        green.press(KeyCode::Char('L'));
        let mut f = feed();
        let main = &mut f.facts.as_mut().unwrap().main;
        main.red.clear();
        main.unknown = 0;
        green.app.update(&Update::Landed(Box::new(f)));
        let screen = green.screen(120, 35);
        assert!(!screen.contains("main red"), "{screen}");
        assert!(screen.contains("main     4 green"), "{screen}");
    }

    /// NEX-262 part 4: at 120x35 the large header shows landed's own
    /// keys (`n/N`, the tabs, `/`); help always shows. Since NEX-293
    /// the tabs are under MORE, and `esc back` shows too
    /// (`header_size::every_key_sits_under_its_group_or_more`).
    #[test]
    fn the_large_header_shows_landeds_own_keys() {
        let screen = opened(IconSet::Unicode).screen(120, 35);
        let grid: String = screen.lines().take(8).collect();
        for key in ["n/N", "tab/1-5", "/ filter", "? all keys"] {
            assert!(grid.contains(key), "{key}:\n{screen}");
        }
    }

    /// NEX-262 part 4: the row under the bar names where the window
    /// starts, in the words the summary uses: hours, days, or minutes.
    #[test]
    fn the_bar_names_where_the_window_starts() {
        for (since, label) in [("24h", "−24h"), ("7d", "−7d"), ("90m", "−90m")] {
            let mut h = Harness::new(IconSet::Unicode).with(normal());
            h.press(KeyCode::Char(':'));
            type_text(&mut h, &format!("landed --since {since}"));
            h.press(KeyCode::Enter);
            let filter = commands_of(&mut h)
                .into_iter()
                .find_map(|c| match c {
                    Command::Landed(f) => Some(f),
                    _ => None,
                })
                .expect("landed asks for its window");
            let mut f = feed();
            f.filter = filter;
            h.app.update(&Update::Landed(Box::new(f)));
            let screen = h.screen(200, 50);
            assert!(
                screen.contains(&format!("  {label} ")),
                "{label}:\n{screen}"
            );
        }
    }

    /// NEX-262 part 4: the detail says when a revert came, when the
    /// revert is among the rows read: one line per topic, the title last.
    #[test]
    fn the_detail_says_when_the_revert_came() {
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        // The revert landed later, in the same repo.
        f.rows[0].repo = f.rows[1].repo.clone();
        let revert = f.rows[0].oid.clone();
        f.rows[1].reverted_by = ngt_core::landed::RevertLink::Commit {
            oid: revert,
            pr: PrLink::Pr(14437),
        };
        h.app.update(&Update::Landed(Box::new(f)));
        h.press(KeyCode::Char('j'));
        let screen = h.screen(200, 50);
        let lines: Vec<&str> = screen.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.contains("Today 10:11 · org/api-gateway"))
            .unwrap_or_else(|| panic!("{screen}"));
        assert!(lines[at + 1].contains("✗ fail"), "{screen}");
        assert!(
            lines[at + 1].contains("reverted by #14437 at 11:51, 1h 40m later"),
            "{screen}"
        );
        assert!(
            lines.last().unwrap().contains("Bump the TLS crate"),
            "{screen}"
        );
    }

    /// The footer that opens on the last row never covers it.
    #[test]
    fn the_footer_never_covers_the_chosen_row() {
        let mut h = opened(IconSet::Unicode);
        let mut f = feed();
        let red = f.rows.remove(1);
        f.rows.push(red);
        h.app.update(&Update::Landed(Box::new(f)));
        h.press(KeyCode::Char('G'));
        // The chosen row stays on screen at 12 rows too.
        let small = h.screen(200, 12);
        assert!(small.contains("Bump the TLS crate"), "{small}");
        // NEX-262: the red branch line and the column heads take two rows.
        let screen = h.screen(200, 14);
        assert!(screen.contains("Bump the TLS crate"), "{screen}");
        assert!(screen.contains("Lint first failed here"), "{screen}");
    }
}

/// Every view and overlay, opened with data.
fn every_view() -> Vec<(&'static str, Harness)> {
    let with_keys = |mut h: Harness, keys: &[KeyCode]| {
        for k in keys {
            h.press(*k);
        }
        h
    };
    vec![
        ("list", Harness::new(IconSet::Unicode).with(normal())),
        (
            "filter",
            with_keys(
                Harness::new(IconSet::Unicode).with(normal()),
                &[KeyCode::Char('/'), KeyCode::Char('x')],
            ),
        ),
        (
            "help",
            with_keys(
                Harness::new(IconSet::Unicode).with(normal()),
                &[KeyCode::Char('?')],
            ),
        ),
        (
            "bar",
            with_keys(
                Harness::new(IconSet::Unicode).with(normal()),
                &[KeyCode::Char(':')],
            ),
        ),
        ("pr view", opened_with(with_detail(MIN))),
        ("diff", diff_view::diff_open(IconSet::Unicode)),
        ("diff tree", diff_view::tree_in_place(IconSet::Unicode)),
        (
            "file filter",
            with_keys(
                diff_view::diff_open(IconSet::Unicode),
                &[KeyCode::Tab, KeyCode::Char('/')],
            ),
        ),
        ("activity", activity_view::opened(IconSet::Unicode)),
        ("runs", runs_view::shown(IconSet::Unicode)),
        (
            "activity facets",
            with_keys(
                activity_view::opened(IconSet::Unicode),
                &[KeyCode::Char('f')],
            ),
        ),
        (
            "landed facets",
            with_keys(landed_view::opened(IconSet::Unicode), &[KeyCode::Char('f')]),
        ),
        (
            "next facets",
            with_keys(
                next_view::with_queue(IconSet::Unicode),
                &[KeyCode::Char('f')],
            ),
        ),
        (
            "ci facets",
            with_keys(ci_board::shown(IconSet::Unicode), &[KeyCode::Char('f')]),
        ),
        ("landed", landed_view::opened(IconSet::Unicode)),
        ("overlap", change_areas::shown(IconSet::Unicode)),
        ("tree", xray_view::unfolded(IconSet::Unicode)),
        ("path", xray_path_view::shown(IconSet::Unicode)),
        (
            "compare",
            xray_view::compare::shown(IconSet::Unicode, xray_view::compare::same_base(), true),
        ),
        ("confirm", {
            let mut h = writes::loaded();
            h.press(KeyCode::Char('v'));
            writes::prepared(&mut h, writes::context(vec![]));
            h
        }),
        ("reviewer picker", {
            let mut h = writes::loaded();
            h.press(KeyCode::Char('R'));
            writes::prepared(&mut h, writes::context(vec![]));
            h
        }),
    ]
}

/// NEX-85: the colour-blind palette draws passing CI blue; failing CI
/// stays red, pending yellow.
#[test]
fn the_colorblind_palette_draws_passing_ci_blue() {
    let theme = Theme::new(IconSet::Unicode, true).palette(Palette::Colorblind);
    let h = Harness::themed(theme).with(normal());
    insta::assert_snapshot!(diff_view::painted(&h, 80, 12));
}

/// NEX-85: with `[ui] cursor = "selection"` the cursor sits at the start
/// of the selected row, in every view and in the reviewer picker. An
/// input keeps the cursor it set; a view or dialog with no selection
/// hides it. The diff's changed words are reversed too, but no selection.
#[test]
fn the_cursor_sits_on_the_selection() {
    use ngt_core::config::Cursor;
    use ratatui::style::Modifier;
    let draw = |h: &Harness| {
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        let b = terminal.backend();
        let at = b.cursor_position();
        (b.cursor_visible().then_some(at), b.buffer().clone())
    };
    let mut views = every_view();
    views.extend([
        ("next", next_view::with_queue(IconSet::Unicode)),
        ("ci", ci_view::shown(IconSet::Unicode)),
        ("ci board", ci_board::shown(IconSet::Unicode)),
        ("search", search_view::shown(IconSet::Unicode)),
        ("scrolled list", {
            let row = &queue()[0];
            let prs = (0..100)
                .map(|n| {
                    let mut p = row.clone();
                    p.id.number = n;
                    p.pr_ref.number = n;
                    p
                })
                .collect();
            let mut h = Harness::new(IconSet::Unicode).with(SectionView {
                key: ngt_core::session::Section::review_queue().key,
                sync: Some(synced(MIN, None)),
                prs,
            });
            // Past the first page: the row is not the index.
            for _ in 0..40 {
                h.press(KeyCode::Char('j'));
            }
            h
        }),
        (
            "compare picker",
            xray_view::compare::picker(IconSet::Unicode),
        ),
        ("diff thread", {
            // NEX-205: `n` chooses the thread under its line.
            let mut h = diff_view::diff_open(IconSet::Unicode);
            h.press(KeyCode::Char('n'));
            h
        }),
        ("search results", {
            let mut h = search_view::shown(IconSet::Unicode);
            h.press(KeyCode::Esc);
            h.press(KeyCode::Char('j'));
            h
        }),
        ("reviewers", {
            let mut h = writes::loaded();
            h.press(KeyCode::Char('R'));
            let r = |login: &str| ngt_core::review::Reviewer {
                login: login.into(),
                id: format!("U_{login}"),
            };
            writes::prepared(&mut h, writes::context(vec![r("lena"), r("jdoe")]));
            h.press(KeyCode::Down);
            h
        }),
    ]);
    let inputs = [
        "filter",
        "help",
        "bar",
        "file filter",
        "search",
        "activity facets",
        "landed facets",
        "next facets",
        "ci facets",
    ];
    // The reviewer picker of `every_view` has no reviewers to choose.
    let none = ["diff", "confirm", "reviewer picker"];
    for (name, mut h) in views {
        let (before, _) = draw(&h);
        h.app.set_cursor(Cursor::Selection);
        let (cursor, buf) = draw(&h);
        if inputs.contains(&name) {
            assert!(before.is_some(), "{name}: the input shows the cursor");
            assert_eq!(cursor, before, "{name}: the input keeps the cursor");
        } else if none.contains(&name) {
            assert_eq!((before, cursor), (None, None), "{name}: no selection");
        } else {
            assert_eq!(before, None, "{name}: hidden by default");
            let at = cursor.unwrap_or_else(|| panic!("{name}: no cursor"));
            let reversed = |x: u16| buf[(x, at.y)].modifier.contains(Modifier::REVERSED);
            assert!(
                reversed(at.x),
                "{name}: cursor at {at:?}, not on the selection"
            );
            assert!(
                at.x == 0 || !reversed(at.x - 1),
                "{name}: cursor at {at:?}, not at the row's start"
            );
        }
    }
}

/// NEX-288: every list puts its `›` cursor in the first cell of the
/// chosen row, as the list and landed do.
#[test]
fn the_cursor_glyph_is_in_the_first_cell() {
    use ngt_core::config::Cursor;
    let views = [
        ("list", Harness::new(IconSet::Unicode).with(normal())),
        ("landed", landed_view::opened(IconSet::Unicode)),
        ("activity", activity_view::opened(IconSet::Unicode)),
        ("next", next_view::with_queue(IconSet::Unicode)),
        ("checks", ci_view::shown(IconSet::Unicode)),
        ("ci board", ci_board::shown(IconSet::Unicode)),
        ("search", {
            let mut h = search_view::shown(IconSet::Unicode);
            h.press(KeyCode::Esc);
            h.press(KeyCode::Char('j'));
            h
        }),
        ("overlap", change_areas::shown(IconSet::Unicode)),
        ("x-ray", xray_view::unfolded(IconSet::Unicode)),
        ("files pane", diff_view::focused(IconSet::Unicode)),
    ];
    for (name, mut h) in views {
        h.app.set_cursor(Cursor::Selection);
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        let b = terminal.backend();
        let at = b.cursor_position();
        let row: String = (0..120).map(|x| b.buffer()[(x, at.y)].symbol()).collect();
        assert!(row.starts_with('›'), "{name}: {row:?}");
    }
}

/// NEX-73: every view and overlay draws on a tiny terminal without a panic;
/// at 40 columns the footer still shows `q` (NEX-253).
#[test]
fn every_view_draws_on_tiny_terminals() {
    let views = every_view();
    for (name, h) in &views {
        for (w, rows) in [(20, 3), (40, 10), (1, 1)] {
            let screen =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.screen(w, rows)))
                    .unwrap_or_else(|_| panic!("{name} panicked at {w}x{rows}"));
            if w == 40 {
                let header = screen.lines().last().unwrap_or_default();
                // While the user types, `q` goes to the input: the footer
                // offers no letter key then (NEX-73); the help shows its
                // own keys (NEX-253).
                let typing = [
                    "filter",
                    "help",
                    "bar",
                    "file filter",
                    "confirm",
                    "reviewer picker",
                    "activity facets",
                    "landed facets",
                    "next facets",
                    "ci facets",
                ]
                .contains(name);
                // Above the list `q` goes back: `esc back` stands for it
                // (NEX-278). The pane's Esc goes back to the diff.
                let pinned = if h.app.depth() == 1 {
                    "q quit"
                } else if *name == "diff tree" {
                    "tab/esc"
                } else {
                    "esc back"
                };
                assert_eq!(
                    header.contains(pinned),
                    !typing,
                    "{name} at 40x10:\n{screen}"
                );
            }
        }
    }
}

/// NEX-78: no view panics at any size from 0x0 to 120x40, nor under a
/// fixed, seeded run of keys with the size changing between them. ratatui
/// fixed several panics at edge sizes in 0.30.1; this keeps ngt's own
/// layout code honest.
#[test]
fn no_view_panics_at_any_size_or_under_random_keys() {
    let keys: Vec<KeyEvent> = (' '..='~')
        .map(KeyCode::Char)
        .chain([
            KeyCode::Esc,
            KeyCode::Enter,
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Backspace,
            KeyCode::Delete,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::PageUp,
            KeyCode::PageDown,
        ])
        .map(KeyEvent::from)
        .chain(
            ['d', 'u', 'c']
                .map(|c| KeyEvent::new(KeyCode::Char(c), crossterm::event::KeyModifiers::CONTROL)),
        )
        .collect();
    // One thread per view: 5,000 sizes each. Debug on purpose: its
    // overflow checks catch the size bugs a release build wraps silently.
    std::thread::scope(|scope| {
        for i in 0..every_view().len() {
            let keys = &keys;
            scope.spawn(move || {
                let (name, mut h) = every_view().swap_remove(i);
                let draw = |h: &Harness, w: u16, rows: u16| {
                    let mut t = Terminal::new(TestBackend::new(w, rows)).unwrap();
                    t.draw(|frame| h.app.render(frame)).unwrap();
                };
                for w in 0..=120 {
                    for rows in 0..=40 {
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            draw(&h, w, rows);
                        }))
                        .unwrap_or_else(|_| panic!("{name} panicked at {w}x{rows}"));
                    }
                }
                // xorshift64: the same "random" run every time.
                let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
                let mut next = |n: u64| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    seed % n
                };
                let mut pressed = Vec::new();
                for _ in 0..300 {
                    let key = keys[usize::try_from(next(keys.len() as u64)).unwrap()];
                    let (w, rows) = (next(121) as u16, next(41) as u16);
                    pressed.push(key.code);
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        h.app.handle_key(key);
                        draw(&h, w, rows);
                    }))
                    .unwrap_or_else(|_| panic!("{name} panicked at {w}x{rows} after {pressed:?}"));
                }
            });
        }
    });
}

/// NEX-259 (founder, 2026-11-02): while the user types, the hints are
/// the input's keys. Refining an applied filter, Esc puts it back
/// (NEX-271): the hint says undo. Once typing ends, `? all keys` is back.
#[test]
fn the_hints_follow_what_esc_does_while_typing() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let footer = |h: &Harness| {
        h.screen(80, 6)
            .lines()
            .last()
            .unwrap_or_default()
            .to_owned()
    };
    h.press(KeyCode::Char('/'));
    type_text(&mut h, "api");
    h.press(KeyCode::Enter);
    assert!(footer(&h).contains("? all keys"), "{}", footer(&h));
    h.press(KeyCode::Char('/'));
    assert!(
        footer(&h).contains("enter apply · esc undo · tab complete"),
        "{}",
        footer(&h)
    );
}

/// NEX-73: while the filter takes text, `q` types a letter; the header
/// offers only the keys that work then.
#[test]
fn the_header_offers_no_letter_key_while_typing() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    h.press(KeyCode::Char('/'));
    h.press(KeyCode::Char('q'));
    assert!(!h.app.should_quit());
    let footer = h
        .screen(80, 6)
        .lines()
        .last()
        .unwrap_or_default()
        .to_owned();
    // The input's keys (NEX-259, founder 2026-11-02).
    assert!(
        footer.contains("enter apply · esc clear · tab complete"),
        "{footer}"
    );
    // Nor Ctrl-E: the input keeps it, to go to the end (NEX-253).
    for letter in [
        "q quit",
        ": command",
        "j/k",
        "? all keys",
        "/ filter",
        "ctrl-e",
    ] {
        assert!(!footer.contains(letter), "{letter} in {footer}");
    }
}

/// NEX-73: the overlays take keys outside the key tables. Each key that
/// changes the screen must be named in the overlay's title or last row.
/// Exempt: text typed into a filter, the arrow keys (they move as j/k do),
/// Home End PgUp PgDn (to the ends as g/G, and a page: every list moves
/// so, NEX-278) and ctrl-c (a key of every view, in the help).
#[test]
fn every_key_an_overlay_takes_is_in_its_hints() {
    use ngt_core::review::Reviewer;
    let r = |login: &str| Reviewer {
        login: login.into(),
        id: format!("U_{login}"),
    };
    // Name, whether it takes text, and how to open it fresh.
    type Opener = Box<dyn Fn() -> Harness>;
    let overlays: Vec<(&str, bool, Opener)> = vec![
        (
            "help",
            true,
            Box::new(|| {
                let mut h = Harness::new(IconSet::Unicode).with(normal());
                h.press(KeyCode::Char('?'));
                h.press(KeyCode::Down);
                h
            }),
        ),
        // NEX-298: the files pane's name filter.
        (
            "file filter",
            true,
            Box::new(|| {
                let mut h = diff_view::diff_open(IconSet::Unicode);
                h.press(KeyCode::Tab);
                h.press(KeyCode::Char('/'));
                h
            }),
        ),
        // NEX-231: the diff's `a` menu on a thread.
        (
            "thread menu",
            false,
            Box::new(|| {
                let mut h = diff_writes::menu_open();
                h.press(KeyCode::Down);
                h
            }),
        ),
        // NEX-161: the PR view's thread outline.
        (
            "thread outline",
            true,
            Box::new(|| {
                let mut h = opened_with(with_detail(MIN));
                let _ = h.screen(100, 30);
                h.press(KeyCode::Char('t'));
                h.press(KeyCode::Down);
                h
            }),
        ),
        (
            "confirm",
            false,
            Box::new(|| {
                let mut h = writes::loaded();
                h.press(KeyCode::Char('v'));
                writes::prepared(&mut h, writes::context(vec![]));
                h
            }),
        ),
        (
            "checking",
            false,
            Box::new(|| {
                let mut h = writes::loaded();
                h.press(KeyCode::Char('v'));
                h
            }),
        ),
        (
            "refused",
            false,
            Box::new(|| {
                let mut h = writes::loaded();
                h.press(KeyCode::Char('v'));
                let mut moved = writes::context(vec![]);
                moved.head_oid = "fedcba9876543210".into();
                let target = commands_of(&mut h)
                    .into_iter()
                    .find_map(|c| match c {
                        Command::Prepare { target, .. } => Some(target),
                        _ => None,
                    })
                    .expect("a prepare");
                h.app.update(&Update::Prepared {
                    target,
                    kind: ngt_core::review::WriteKind::Approve,
                    context: moved,
                });
                h
            }),
        ),
        ("re-run confirm", false, Box::new(ci_view::asked)),
        // NEX-169: open before the run is read.
        (
            "re-run checking",
            false,
            Box::new(|| {
                let mut h = ci_view::shown(IconSet::Unicode);
                h.press(KeyCode::Char('R'));
                h
            }),
        ),
        // NEX-153: the `:` bar's popup, its help and its error.
        (
            "bar popup",
            true,
            Box::new(|| {
                let mut h = Harness::new(IconSet::Unicode).with(normal());
                h.app.update(&Update::History(vec!["next".into()]));
                h.press(KeyCode::Char(':'));
                h.press(KeyCode::Down);
                h
            }),
        ),
        (
            "bar help",
            true,
            Box::new(|| {
                // A frame sets how far the help can scroll, as in a run.
                let h = bar_help(IconSet::Unicode);
                h.drawn(80, 24);
                h
            }),
        ),
        (
            "bar error",
            true,
            Box::new(|| {
                let mut h = Harness::new(IconSet::Unicode).with(normal());
                h.press(KeyCode::Char(':'));
                type_text(&mut h, "pr show");
                h.press(KeyCode::Enter);
                h
            }),
        ),
        // NEX-159: the list's facets and orders.
        (
            "facet popup",
            true,
            Box::new(|| {
                let mut h = Harness::new(IconSet::Unicode).with(normal());
                h.press(KeyCode::Char('f'));
                h.press(KeyCode::Down);
                h
            }),
        ),
        (
            "sort popup",
            false,
            Box::new(|| {
                let mut h = Harness::new(IconSet::Unicode).with(normal());
                h.press(KeyCode::Char('s'));
                h.press(KeyCode::Down);
                h
            }),
        ),
        // NEX-233: `c` on a version in the tree.
        (
            "compare picker",
            false,
            Box::new(|| {
                let mut h = xray_view::compare::picker(IconSet::Unicode);
                h.press(KeyCode::Down);
                h
            }),
        ),
        // NEX-158: the `y` menu.
        (
            "copy menu",
            false,
            Box::new(|| {
                let mut h = Harness::new(IconSet::Unicode).with(normal());
                h.press(KeyCode::Char('y'));
                h.press(KeyCode::Down);
                h
            }),
        ),
        // NEX-256: `:theme`.
        (
            "theme picker",
            false,
            Box::new(|| {
                let mut h = Harness::new(IconSet::Unicode).with(normal());
                h.press(KeyCode::Char(':'));
                type_text(&mut h, "theme");
                h.press(KeyCode::Enter);
                h.press(KeyCode::Down);
                h
            }),
        ),
        (
            "reviewer picker",
            false,
            Box::new(move || {
                let mut h = writes::loaded();
                h.press(KeyCode::Char('R'));
                writes::prepared(
                    &mut h,
                    writes::context(vec![r("lena"), r("jdoe"), r("mkoenig")]),
                );
                h.press(KeyCode::Down);
                h
            }),
        ),
    ];
    let named = [
        (KeyCode::Esc, "esc"),
        (KeyCode::Enter, "enter"),
        (KeyCode::Tab, "tab"),
        (KeyCode::BackTab, "shift-tab"),
        (KeyCode::Backspace, "backspace"),
        (KeyCode::Delete, "delete"),
        (KeyCode::Left, "left"),
        (KeyCode::Right, "right"),
        (KeyCode::Home, "home"),
        (KeyCode::End, "end"),
        (KeyCode::PageUp, "pgup"),
        (KeyCode::PageDown, "pgdn"),
    ];
    let editing = [
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Home,
        KeyCode::End,
    ];
    let keys = (' '..='~')
        .map(|c| (KeyCode::Char(c), c.to_lowercase().to_string()))
        .chain(named.iter().map(|(k, l)| (*k, (*l).to_owned())));
    for (name, takes_text, open) in &overlays {
        let before = open().drawn(80, 24);
        let screen = before.to_string();
        let rows: Vec<&str> = screen.lines().collect();
        // A box: its title, its last row and its bottom border, which
        // holds its keys (NEX-259). The bar: the title on its panel's top
        // rule, and the line.
        let (title, last, bottom) = match rows.iter().position(|l| l.contains('┌')) {
            Some(top) => {
                let bottom = rows.iter().position(|l| l.contains('└')).expect(name);
                (top, bottom - 1, bottom)
            }
            // No rule: the file filter's keys are in the footer.
            None => {
                let end = rows.len() - 1;
                let title = rows.iter().rposition(|l| l.contains('─'));
                (title.unwrap_or(end), end, end)
            }
        };
        let hints = format!("{} {} {}", rows[title], rows[last], rows[bottom]).to_lowercase();
        let words: Vec<&str> = hints
            .split(|c: char| !(c.is_alphanumeric() || c == '-'))
            .collect();
        for (code, label) in keys.clone() {
            if *takes_text && (matches!(code, KeyCode::Char(_)) || editing.contains(&code)) {
                continue;
            }
            let moves = [
                KeyCode::Home,
                KeyCode::End,
                KeyCode::PageUp,
                KeyCode::PageDown,
            ];
            if moves.contains(&code) {
                continue;
            }
            let mut h = open();
            h.press(code);
            if h.drawn(80, 24).buffer() != before.buffer() {
                assert!(
                    words.contains(&label.as_str()),
                    "{name} takes {label}, but its hints do not say so: {hints}"
                );
            }
        }
    }
}

/// NEX-79: the Merge line says why a PR waits: GitHub's state, and for a
/// blocked PR the blockers in the order to act on them.
mod merge_line {
    use super::*;
    use ngt_core::merge::{BaseRules, MergeFacts, QueueEntry};

    /// `with_detail`'s PR, its detail read for the row's head.
    fn view(facts: MergeFacts) -> PrView {
        let mut v = with_detail(MIN);
        let head = v.summary.details.as_ref().unwrap().head_sha.clone();
        let d = v.detail.as_mut().unwrap();
        d.head_sha = head;
        d.merge = Some(facts);
        v
    }

    fn state(s: &str) -> MergeFacts {
        MergeFacts {
            below: None,
            state: Some(s.into()),
            mergeable: Some("MERGEABLE".into()),
            queue: None,
            rules: Some(BaseRules {
                required_checks: vec!["test (linux)".into(), "test (macos)".into(), "e2e".into()],
                required_approvals: Some(2),
                threads_must_resolve: true,
                complete: true,
            }),
        }
    }

    fn merge_row(screen: &str) -> String {
        screen
            .lines()
            .find(|l| l.contains(" Merge "))
            .unwrap_or_default()
            .trim_matches(|c| c == '"' || c == ' ')
            .to_owned()
    }

    /// The Merge line's words, its wrapped rows joined: from 160
    /// columns it wraps in the facts column (NEX-294).
    fn merge_words(screen: &str) -> String {
        let rows = facts_column(screen);
        let at = rows
            .iter()
            .position(|l| l.starts_with(" Merge "))
            .unwrap_or_else(|| panic!("no Merge line in\n{screen}"));
        let more = rows[at + 1..]
            .iter()
            .take_while(|l| l.starts_with("         ") && !l.trim().is_empty());
        std::iter::once(&rows[at])
            .chain(more)
            .map(|l| l.trim())
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_blocked_pr_lists_what_blocks_it() {
        let screen = opened_with(view(state("BLOCKED"))).screen(200, 50);
        assert!(
            merge_words(&screen).contains(
                "blocked: 1 required check failing (test (linux)), 1 required check not \
                 reported yet (e2e), 1 required check running (test (macos)), \
                 review required (2 approvals), 1 unresolved thread · as of"
            ),
            "{screen}"
        );
        insta::assert_snapshot!(screen);
        insta::assert_snapshot!(opened_with(view(state("BLOCKED"))).screen(80, 24));
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(view(state("BLOCKED")))));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn ready_queued_and_unknown_say_so() {
        let row = |f: MergeFacts| merge_row(&opened_with(view(f)).screen(120, 30));
        assert_eq!(
            row(state("CLEAN")),
            "Merge   ✓ ready to merge · as of 1m ago"
        );
        let mut queued = state("UNKNOWN");
        queued.queue = Some(QueueEntry {
            position: 3,
            state: "AWAITING_CHECKS".into(),
            eta_secs: Some(2536),
        });
        assert_eq!(
            row(queued),
            "Merge   ◉ in merge queue: 3rd, awaiting checks, about 43 min · as of 1m ago"
        );
        assert_eq!(
            row(state("UNKNOWN")),
            "Merge   ? not known (GitHub is still computing it) · as of 1m ago"
        );
        // A detail for another head says nothing about this one.
        let mut old = view(state("CLEAN"));
        old.detail.as_mut().unwrap().head_sha = Some("0".repeat(40));
        assert_eq!(
            merge_row(&opened_with(old).screen(120, 30)),
            "Merge   ? not known (not read for this head yet)"
        );
    }

    /// NEX-257: the palette's merge action says the Merge line's verdict
    /// in its words; with no verdict for this head, nothing.
    #[test]
    fn the_palette_says_why_a_merge_waits() {
        let note = |v: PrView| {
            let mut h = opened_with(v);
            let _ = h.screen(120, 30);
            h.press(KeyCode::Char(':'));
            type_text(&mut h, "merge");
            let screen = h.screen(120, 30);
            screen
                .lines()
                .find(|l| l.contains("› merge"))
                .unwrap_or_else(|| panic!("{screen}"))
                .to_owned()
        };
        assert!(note(view(state("CLEAN"))).contains("✓ ready to merge"));
        assert!(note(view(state("BLOCKED"))).contains("✗ blocked:"));
        let mut old = view(state("CLEAN"));
        old.detail.as_mut().unwrap().head_sha = Some("0".repeat(40));
        let row = note(old);
        assert!(!row.contains('✓') && !row.contains("unknown"), "{row}");

        // The list: the selected row's verdict, from its preview's read.
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        let _ = h.screen(140, 35);
        let mut pr = view(state("CLEAN"));
        pr.summary = queue()[0].clone();
        let head = pr.summary.details.as_ref().unwrap().head_sha.clone();
        pr.detail.as_mut().unwrap().head_sha = head;
        h.app.update(&Update::Preview {
            id: queue()[0].id.clone(),
            pr: Some(Box::new(pr)),
        });
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "merge");
        let screen = h.screen(140, 35);
        let row = screen
            .lines()
            .find(|l| l.contains("› merge"))
            .unwrap_or_default();
        assert!(row.contains("✓ ready to merge"), "{screen}");
    }
}

/// NEX-91: in a section whose last sync was incomplete, a row that sync
/// did not see stays, dim, and says how long ago a sync saw it; the status
/// line counts such rows.
#[test]
fn rows_the_last_sync_did_not_see_are_dim_and_say_so() {
    let mut view = normal();
    let s = view.sync.as_mut().unwrap();
    s.complete = Some(false);
    s.total = Some(1_500);
    let synced = s.last_synced_at_ms;
    for pr in &mut view.prs {
        pr.seen_ms = synced;
    }
    view.prs[1].seen_ms = Some(NOW - 3 * HOUR);
    let h = Harness::new(IconSet::Unicode).with(view);
    let screen = h.screen(80, 24);
    assert!(screen.contains("[not seen 3h] [draft] Migrate"), "{screen}");
    assert!(screen.contains("· 1 not in last sync"), "{screen}");
    assert_eq!(screen.matches("[not seen").count(), 1, "{screen}");
    insta::assert_snapshot!(screen);
    // Only the unseen row is dim, all of it.
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|f| h.app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let dim_row =
        |y: u16| (1..79).all(|x| buf[(x, y)].modifier.contains(ratatui::style::Modifier::DIM));
    let rows: Vec<bool> = (3..7).map(dim_row).collect();
    assert_eq!(rows, [false, true, false, false]);
}

/// NEX-91 (G8): the PR view turns STALE by its own interval: data older
/// than two missed polls, or a failed fetch.
#[test]
fn the_pr_view_says_when_its_data_is_stale() {
    let fresh = opened_with(with_detail(30_000)).screen(80, 24);
    assert!(!fresh.contains("STALE"), "{fresh}");
    let missed = opened_with(with_detail(31_000)).screen(80, 24);
    assert!(missed.contains("STALE"), "{missed}");
    let old = opened_with(with_detail(45 * MIN)).screen(80, 24);
    assert!(
        old.lines()
            .next()
            .unwrap_or_default()
            .contains("STALE · 45m ago"),
        "{old}"
    );
    insta::assert_snapshot!(old);
    let mut h = opened_with(with_detail(MIN));
    h.app.update(&Update::DetailFailed {
        id: queue()[0].id.clone(),
        code: "network",
        message: "cannot reach github.com: timed out".into(),
    });
    let failed = h.screen(80, 24);
    let header = failed.lines().next().unwrap_or_default();
    assert!(header.contains("✗ failed · 1m ago"), "{failed}");
    assert!(!header.contains("STALE"), "{failed}");
    assert!(
        failed.contains("detail sync failed: cannot reach github.com"),
        "{failed}"
    );
}

/// NEX-157: a PR view whose refresh runs says "updating", not STALE; the
/// list's rule applies again once the read ended.
#[test]
fn the_pr_view_says_updating_while_its_refresh_runs() {
    let mut h = opened_with(with_detail(45 * MIN));
    let id = queue()[0].id.clone();
    h.app.update(&Update::Reading(ngt_core::session::Reading {
        pr: Some(id),
        ..Default::default()
    }));
    for (w, want) in [
        (80, "updating · 45m ago"),
        (200, "updating · data from 45m ago"),
    ] {
        let screen = h.screen(w, 24);
        assert!(!screen.contains("STALE"), "{screen}");
        let header = screen.lines().next().unwrap_or_default();
        assert!(header.contains(want), "{screen}");
    }
    h.app
        .update(&Update::Reading(ngt_core::session::Reading::default()));
    assert!(h.screen(200, 24).contains("STALE · data from 45m ago"));
}

/// NEX-182: while the session connects (gh can wait a minute for a
/// locked keyring), the list says "connecting", never STALE; then its
/// usual words again.
#[test]
fn the_list_says_connecting_while_the_session_connects() {
    let mut view = normal();
    view.sync.as_mut().unwrap().last_synced_at_ms = Some(NOW - 45 * MIN);
    let mut h = Harness::new(IconSet::Unicode).with(view);
    let connecting = |on| {
        Update::Reading(ngt_core::session::Reading {
            connecting: on,
            ..Default::default()
        })
    };
    h.app.update(&connecting(true));
    for (w, want) in [
        // The narrow room cuts the end; the age comes first.
        (80, "45m ago · connecti"),
        (200, "connecting · data from 45m ago"),
    ] {
        let screen = h.screen(w, 24);
        let header = screen.lines().next().unwrap_or_default();
        assert!(header.contains(want), "{screen}");
        assert!(!screen.contains("STALE"), "{screen}");
    }
    h.app.update(&connecting(false));
    assert!(h.screen(200, 24).contains("STALE · data from 45m ago"));

    // `r` after a failed connect: the new connect replaces the red line.
    h.app.update(&Update::Blocked {
        code: "auth",
        message: "gh did not give a token for github.com in time".into(),
        remediation: None,
    });
    assert!(h.screen(200, 24).contains("in time"));
    h.app.update(&connecting(true));
    let screen = h.screen(200, 24);
    let header = screen.lines().next().unwrap_or_default();
    assert!(
        header.contains("connecting · data from 45m ago"),
        "{screen}"
    );
}

/// NEX-103: a big section's sync takes about 90 s, so its start is
/// minutes old between healthy syncs. STALE counts from the end of the
/// last successful sync; the age shown stays its start.
#[test]
fn a_long_healthy_sync_is_not_stale() {
    let at = |end_ago: i64| {
        let mut view = normal();
        let s = view.sync.as_mut().unwrap();
        s.last_attempt_at_ms = NOW - 3 * MIN;
        s.last_synced_at_ms = Some(NOW - 3 * MIN);
        s.last_synced_end_ms = Some(NOW - end_ago);
        Harness::new(IconSet::Unicode).with(view).screen(80, 24)
    };
    let healthy = at(30_000);
    assert!(!healthy.contains("STALE"), "{healthy}");
    assert!(
        healthy.contains("synced 3m ago"),
        "the age is the start: {healthy}"
    );
    let missed = at(150_000);
    assert!(missed.contains("STALE · 3m ago"), "{missed}");
}

/// NEX-94: after a frame, the list asks the session to prefetch the rows
/// it would open next: the selected row and the 5 below it, then the top
/// 5. It asks again only when that set changed.
#[test]
fn the_list_asks_to_prefetch_the_rows_it_would_open_next() {
    let prs: Vec<PrSummary> = (1..=20)
        .map(|n| pr("org/app", n, "t", Some("a"), n as i64 * MIN, None))
        .collect();
    let mut h = Harness::new(IconSet::Unicode).with(SectionView {
        key: ngt_core::session::Section::review_queue().key,
        sync: Some(synced(MIN, None)),
        prs: prs.clone(),
    });
    let ids = |rows: &[usize]| -> Vec<PrId> { rows.iter().map(|&i| prs[i].id.clone()).collect() };
    let prefetched = |h: &mut Harness| -> Vec<Vec<PrId>> {
        commands_of(h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Prefetch(ids) => Some(ids),
                _ => None,
            })
            .collect()
    };
    h.app.ask_prefetch();
    assert_eq!(prefetched(&mut h), [ids(&[0, 1, 2, 3, 4, 5])]);
    h.app.ask_prefetch();
    assert!(prefetched(&mut h).is_empty(), "no change, no command");
    for _ in 0..10 {
        h.press(KeyCode::Char('j'));
    }
    h.app.ask_prefetch();
    assert_eq!(
        prefetched(&mut h),
        [ids(&[10, 11, 12, 13, 14, 15, 0, 1, 2, 3, 4])]
    );
}

/// NEX-31: a PR's checks, grouped by workflow, worst first.
mod ci_view {
    use super::*;
    use ngt_core::web::Page;

    fn run(
        key: &str,
        name: &str,
        workflow: Option<&str>,
        conclusion: Option<&str>,
        ago: i64,
    ) -> CheckRecord {
        CheckRecord {
            workflow: workflow.map(str::to_owned),
            event: Some("pull_request".into()),
            status: Some(
                if conclusion.is_some() {
                    "COMPLETED"
                } else {
                    "IN_PROGRESS"
                }
                .into(),
            ),
            ..check(key, name, "", conclusion, ago)
        }
    }

    /// Two workflows, a check from another app and a commit status. `test
    /// (linux)` ran twice: only its newest run counts.
    pub(super) fn detail() -> PrView {
        let mut view = with_detail(MIN);
        let d = view.detail.as_mut().unwrap();
        d.checks = vec![
            run("run:1", "build", Some("CI"), Some("SUCCESS"), 3 * MIN),
            run(
                "run:2",
                "test (linux)",
                Some("CI"),
                Some("SUCCESS"),
                9 * MIN,
            ),
            run(
                "run:6",
                "test (linux)",
                Some("CI"),
                Some("FAILURE"),
                2 * MIN,
            ),
            run("run:3", "test (macos)", Some("CI"), None, MIN),
            run("run:4", "lint", Some("Lint"), Some("SKIPPED"), 3 * MIN),
            run("run:5", "codecov/patch", None, Some("NEUTRAL"), 4 * MIN),
            CheckRecord {
                key: "status:S_1".into(),
                kind: CheckKind::Status,
                name: "netlify/deploy-preview".into(),
                workflow: None,
                event: None,
                status: None,
                conclusion: Some("SUCCESS".into()),
                started_at_ms: Some(NOW - 5 * MIN),
                completed_at_ms: None,
                url: None,
            },
        ];
        d.checks_total = 7;
        view
    }

    /// The list, then `C` on the first PR, with its checks loaded.
    pub(super) fn shown(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Char('C'));
        h.app.update(&Update::Pr(Box::new(detail())));
        h
    }

    /// NEX-263: from 110 columns each run's time shows as a bar against
    /// the longest time or median shown, with its median when it passes;
    /// a run with too few passing runs says "median not known"; a commit
    /// status has neither.
    #[test]
    fn a_check_shows_against_its_median() {
        let mut view = detail();
        let d = view.detail.as_mut().unwrap();
        d.checks
            .retain(|c| ["run:1", "run:6", "status:S_1"].contains(&c.key.as_str()));
        let took = |c: &mut CheckRecord, mins: i64| {
            c.started_at_ms = Some(NOW - 10 * MIN);
            c.completed_at_ms = Some(NOW - 10 * MIN + mins * MIN);
        };
        took(&mut d.checks[0], 2);
        took(&mut d.checks[1], 6);
        d.check_medians = vec![
            Some(ngt_core::cache::CheckMedian {
                ms: 3 * MIN,
                runs: 5,
            }),
            None,
            None,
        ];
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('C'));
        h.app.update(&Update::Pr(Box::new(view)));
        let screen = h.screen(140, 30);
        let line = |name: &str| {
            screen
                .lines()
                .find(|l| l.contains(name))
                .unwrap_or_else(|| panic!("no {name} in\n{screen}"))
                .to_owned()
        };
        let bar = |l: &str| l.matches('█').count();
        let build = line("build");
        assert!(build.contains("median 3m 00s"), "{build}");
        // 2 of the 6 minutes the longest took: 7 of 20 cells.
        assert_eq!(bar(&build), 7, "{build}");
        let linux = line("test (linux)");
        assert!(linux.contains("median not known"), "{linux}");
        assert_eq!(bar(&linux), 20, "{linux}");
        let status = line("netlify/deploy-preview");
        assert!(bar(&status) == 0 && !status.contains("median"), "{status}");
        let narrow = h.screen(100, 30);
        assert!(
            !narrow.contains('█') && !narrow.contains("median"),
            "{narrow}"
        );
    }

    /// The TIME cell of check `name`: the 8 cells (`DUR`) that end under
    /// the TIME head.
    fn time_cell(view: PrView, name: &str) -> String {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('C'));
        h.app.update(&Update::Pr(Box::new(view)));
        let screen = h.screen(140, 30);
        let heads = screen.lines().find(|l| l.contains("TIME")).unwrap();
        let end = heads.find("TIME").unwrap() + 4;
        let row: Vec<char> = screen
            .lines()
            .find(|l| l.contains(name))
            .unwrap_or_else(|| panic!("no {name} in\n{screen}"))
            .chars()
            .collect();
        row[end - 8..end]
            .iter()
            .collect::<String>()
            .trim()
            .to_owned()
    }

    /// `detail()` with check `key` changed by `f`.
    fn with_check(key: &str, f: impl Fn(&mut CheckRecord)) -> PrView {
        let mut view = detail();
        for c in view.detail.as_mut().unwrap().checks.iter_mut() {
            if c.key == key {
                f(c);
            }
        }
        view
    }

    /// NEX-285: a running run's TIME is its time up to the read, as its
    /// bar: never to now, where a stale read would grow it for a run that
    /// may have ended. No start known: blank.
    #[test]
    fn a_running_check_shows_its_time_up_to_the_read() {
        // Started 2 minutes ago, read 1 minute ago.
        assert_eq!(time_cell(detail(), "test (macos)"), "1m 00s");
        let no_start = with_check("run:3", |c| c.started_at_ms = None);
        assert_eq!(time_cell(no_start, "test (macos)"), "");
    }

    /// Review of #382: a pending commit status has no run to time. Its
    /// start is its latest post, which each new "pending" resets.
    #[test]
    fn a_pending_commit_status_has_no_time() {
        let pending = with_check("status:S_1", |c| c.conclusion = Some("PENDING".into()));
        assert_eq!(time_cell(pending, "netlify/deploy-preview"), "");
    }

    /// Review of #382: a start after the end (clock skew) is blank, never
    /// `0s`.
    #[test]
    fn a_start_after_the_end_has_no_time() {
        let skewed = with_check("run:3", |c| c.started_at_ms = Some(NOW + MIN));
        assert_eq!(time_cell(skewed, "test (macos)"), "");
        let ended_first = with_check("run:1", |c| c.completed_at_ms = Some(NOW - 10 * MIN));
        assert_eq!(time_cell(ended_first, "build"), "");
    }

    #[test]
    fn ci_80x24() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn ci_200x50() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn ci_ascii_80x24() {
        insta::assert_snapshot!(shown(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-263: the bars in the ascii set.
    #[test]
    fn ci_ascii_200x50() {
        insta::assert_snapshot!(shown(IconSet::Ascii).screen(200, 50));
    }

    #[test]
    fn ci_before_the_checks_load() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('C'));
        insta::assert_snapshot!(h.waited(80, 24));
    }

    /// `C` asks the session for the PR, so its checks stay fresh; Back to
    /// the list stops that.
    #[test]
    fn c_opens_the_checks_and_back_stops_their_refresh() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('C'));
        assert_eq!(h.opened_id(), Some(queue()[0].id.clone()));
        h.press(KeyCode::Esc);
        let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        assert!(sent.contains(&Command::Close), "{sent:?}");
    }

    /// From the PR view, Back from the checks returns to the PR view, which
    /// still needs its refresh.
    #[test]
    fn back_from_the_checks_to_the_pr_view_keeps_its_refresh() {
        let mut h = opened_with(detail());
        h.press(KeyCode::Char('C'));
        while h.commands.try_recv().is_ok() {}
        h.press(KeyCode::Esc);
        let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        assert!(!sent.contains(&Command::Close), "{sent:?}");
    }

    /// A realistic failed job: steps as groups, commands, a failing test
    /// with a panic, and the runner's closing error.
    pub(super) fn job_log(start: u64) -> ngt_core::ci::JobLog {
        let mut lines = vec![
            "\u{feff}2026-09-24T10:02:00.0000000Z ##[group]Run actions/checkout@v4".to_owned(),
        ];
        for i in 0..12 {
            lines.push(format!(
                "2026-09-24T10:02:{:02}.0000000Z Fetching object {i} of 12",
                i + 1
            ));
        }
        lines.push("2026-09-24T10:02:20.0000000Z ##[endgroup]".into());
        lines.push("2026-09-24T10:02:21.0000000Z ##[group]Run go test ./...".into());
        lines.push("2026-09-24T10:02:21.1000000Z [command]/usr/bin/go test ./...".into());
        for p in ["api", "cache", "client"] {
            lines.push(format!(
                "2026-09-24T10:02:30.0000000Z ok  \tgithub.com/org/app/{p}\t0.21s"
            ));
        }
        lines.push("2026-09-24T10:02:31.0000000Z --- FAIL: TestRefreshRace (0.03s)".into());
        lines.push(
            "2026-09-24T10:02:31.0100000Z     session_test.rs:84: token refreshed twice".into(),
        );
        lines.push("2026-09-24T10:02:31.0200000Z panic: send on closed channel".into());
        for i in 0..6 {
            lines.push(format!(
                "2026-09-24T10:02:31.1000000Z \tgoroutine {i} [running]:"
            ));
        }
        lines.push(
            "2026-09-24T10:02:32.0000000Z ##[error]Process completed with exit code 1.".into(),
        );
        lines.push("2026-09-24T10:02:33.0000000Z ##[group]Post job cleanup.".into());
        let text = lines.join("\r\n") + "\r\n";
        let total = start + text.len() as u64;
        ngt_core::ci::JobLog {
            bytes: if start > 0 {
                format!("tail{text}").into_bytes()
            } else {
                text.into_bytes()
            },
            total,
            start,
        }
    }

    pub(super) fn with_log(icons: IconSet, log: ngt_core::ci::JobLog) -> Harness {
        let mut h = shown(icons);
        h.press(KeyCode::Char('l'));
        h.app.update(&Update::JobLog {
            job_id: 6,
            log: std::sync::Arc::new(ngt_core::ci_log::LogRows::new(&log)),
        });
        h
    }

    #[test]
    fn log_80x24() {
        insta::assert_snapshot!(with_log(IconSet::Unicode, job_log(0)).screen(80, 24));
    }

    #[test]
    fn log_200x50() {
        insta::assert_snapshot!(with_log(IconSet::Unicode, job_log(0)).screen(200, 50));
    }

    #[test]
    fn log_ascii_80x24() {
        insta::assert_snapshot!(with_log(IconSet::Ascii, job_log(0)).screen(80, 24));
    }

    /// `t` shows each line's time in the user's zone (the tests' zone).
    #[test]
    fn log_with_times_80x24() {
        let mut h = with_log(IconSet::Unicode, job_log(0));
        h.press(KeyCode::Char('t'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// A big log is read from its end; the header says what was left out.
    #[test]
    fn a_tail_says_what_was_not_read() {
        let screen = with_log(IconSet::Unicode, job_log(6_000_000)).screen(120, 24);
        assert!(
            screen.contains("the first 6.0 MB of 6.0 MB were not read"),
            "{screen}"
        );
    }

    #[test]
    fn a_running_job_says_its_log_comes_later() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('l'));
        h.app.update(&Update::JobLogFailed {
            job_id: 6,
            not_ready: true,
            message: "not found".into(),
        });
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// `l` asks for the chosen job's log; `n` goes to the next error.
    #[test]
    fn l_reads_the_log_and_n_goes_to_the_next_error() {
        let mut h = shown(IconSet::Unicode);
        while h.commands.try_recv().is_ok() {}
        h.press(KeyCode::Char('l'));
        let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        assert_eq!(
            sent,
            [Command::JobLog {
                repo: queue()[0].pr_ref.full_name.clone(),
                job_id: 6
            }]
        );
        h.app.update(&Update::JobLog {
            job_id: 6,
            log: std::sync::Arc::new(ngt_core::ci_log::LogRows::new(&job_log(0))),
        });
        assert!(h.screen(80, 24).contains("error 1 of 3"));
        h.press(KeyCode::Char('n'));
        assert!(h.screen(80, 24).contains("error 2 of 3"));
        h.press(KeyCode::Char('N'));
        h.press(KeyCode::Char('N'));
        assert!(h.screen(80, 24).contains("error 3 of 3"), "N wraps around");
    }

    /// A job that passed opens at its end: its marked lines can be quoted
    /// text, such as a PR body a workflow prints (seen on cli/cli#14544).
    #[test]
    fn a_passed_jobs_log_opens_at_its_end() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('l'));
        h.app.update(&Update::JobLog {
            job_id: 1,
            log: std::sync::Arc::new(ngt_core::ci_log::LogRows::new(&job_log(0))),
        });
        let screen = h.screen(80, 16);
        assert!(
            screen.contains("Post job cleanup") && screen.contains("3 errors marked"),
            "{screen}"
        );
        assert!(!screen.contains("Fetching object 11"), "{screen}");
    }

    /// A real log whose only error is the runner's exit code (cli/cli's
    /// lint job): that line sits at the bottom, under the diff that
    /// failed, as GitHub's log page shows it. Keys move from there.
    #[test]
    fn an_exit_code_error_opens_under_the_output_that_caused_it() {
        let bytes = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../core/tests/fixtures/job_log_cli_14035_lint.log"
        ));
        let log = ngt_core::ci::JobLog {
            bytes: bytes.to_vec(),
            total: bytes.len() as u64,
            start: 0,
        };
        let mut h = with_log(IconSet::Unicode, log);
        let screen = h.screen(80, 25);
        let rows: Vec<&str> = screen.lines().collect();
        let at = rows
            .iter()
            .position(|r| r.contains("Process completed with exit code 1."))
            .unwrap_or_else(|| panic!("{screen}"));
        // The last row of the log, above the footer (NEX-253).
        assert_eq!(at, rows.len() - 2, "at the bottom: {screen}");
        assert!(
            rows[at - 1].contains("scopes = append(scopes, scope)"),
            "{screen}"
        );
        h.press(KeyCode::Char('k'));
        let moved = h.screen(80, 25);
        assert!(!moved.contains("Process completed"), "one row up: {moved}");
        assert!(moved.contains("scopes = append(scopes, scope)"), "{moved}");
    }

    /// A commit status has no log here: the view says so and stays.
    #[test]
    fn l_on_a_commit_status_explains_instead() {
        let mut h = shown(IconSet::Unicode);
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        h.press(KeyCode::Char('l'));
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("only GitHub Actions jobs have a log here"),
            "{screen}"
        );
    }

    /// NEX-280: keys that cannot act are not offered. Before the checks
    /// load there is no check to move to or open. A commit status has no
    /// log, and a run whose jobs all passed or were skipped has nothing
    /// to re-run. Pressed anyway, they still say why.
    #[test]
    fn keys_that_cannot_act_are_not_offered() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('C'));
        assert!(!offers(&mut h, "j/k", "move"));
        assert!(!offers(&mut h, "enter", "log"));

        let mut h = shown(IconSet::Unicode);
        // On `test (linux)`, which failed.
        assert!(offers(&mut h, "j/k", "move"));
        assert!(offers(&mut h, "enter", "log"));
        assert!(offers(&mut h, "R", "re-run failed jobs"));
        // `netlify/deploy-preview`, a commit status: no log, no run.
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        assert!(!offers(&mut h, "enter", "log"));
        assert!(!offers(&mut h, "R", "re-run failed jobs"));
        // `lint`, the only job of its workflow, skipped.
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "enter", "log"));
        assert!(!offers(&mut h, "R", "re-run failed jobs"));
        // Pressed anyway, R asks GitHub, which says why.
        while h.commands.try_recv().is_ok() {}
        h.press(KeyCode::Char('R'));
        assert_eq!(
            commands_of(&mut h),
            [Command::PrepareRerun {
                pr: queue()[0].id.clone(),
                job_id: 4
            }]
        );
    }

    /// The run of `test (linux)`, ready to confirm: two jobs failed, and
    /// the run is for an older commit than the PR's head.
    pub(super) fn rerun_plan() -> ngt_core::rerun::RerunPlan {
        let pr = queue()[0].clone();
        ngt_core::rerun::RerunPlan {
            pr: pr.id,
            pr_ref: pr.pr_ref,
            run: ngt_core::rerun::RunInfo {
                id: 36_435_728_147,
                name: "CI".into(),
                attempt: 1,
                status: "completed".into(),
                conclusion: Some("failure".into()),
                head_sha: "a".repeat(40),
            },
            failed: vec!["test (linux)".into(), "test (macos)".into()],
            pr_head: Some("b".repeat(40)),
        }
    }

    /// `R` then the question: what runs again, on which commit.
    pub(super) fn asked() -> Harness {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('R'));
        h.app.update(&Update::RerunPrepared(Box::new(rerun_plan())));
        h
    }

    #[test]
    fn rerun_confirm_80x24() {
        insta::assert_snapshot!(asked().screen(80, 24));
    }

    /// NEX-259: the dialog at the large size, and with the ascii set.
    #[test]
    fn rerun_confirm_200x50() {
        insta::assert_snapshot!(asked().screen(200, 50));
    }

    #[test]
    fn rerun_confirm_ascii_80x24() {
        let mut h = shown(IconSet::Ascii);
        h.press(KeyCode::Char('R'));
        h.app.update(&Update::RerunPrepared(Box::new(rerun_plan())));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// NEX-259: the CI view in colour: faint heads, the cursor in the
    /// accent, each state in its tone.
    #[test]
    fn ci_painted() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char('C'));
        h.app.update(&Update::Pr(Box::new(detail())));
        insta::assert_snapshot!(super::diff_view::painted(&h, 150, 26));
    }

    /// A title that wraps keeps its rows together; the account follows it
    /// (seen live: it split `…test on / o/r#3`).
    #[test]
    fn the_account_follows_a_wrapped_title() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('R'));
        let mut plan = rerun_plan();
        plan.run.name = "a workflow whose name is long enough to wrap".into();
        h.app.update(&Update::RerunPrepared(Box::new(plan)));
        let screen = h.screen(80, 24);
        let row = |needle: &str| screen.lines().position(|l| l.contains(needle)).unwrap();
        // The dialog's own rows: the view's header also names the PR.
        assert!(
            row("wrap on org/api-gateway#4812") < row("as torben@github.com"),
            "{screen}"
        );
    }

    /// `R` asks the session to prepare for the chosen job; only `y` sends,
    /// and it sends exactly what was prepared.
    #[test]
    fn r_asks_and_only_y_sends_the_prepared_rerun() {
        let mut h = shown(IconSet::Unicode);
        while h.commands.try_recv().is_ok() {}
        h.press(KeyCode::Char('R'));
        let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        assert_eq!(
            sent,
            [Command::PrepareRerun {
                pr: queue()[0].id.clone(),
                job_id: 6
            }]
        );
        h.app.update(&Update::RerunPrepared(Box::new(rerun_plan())));
        h.press(KeyCode::Char('n'));
        assert!(h.commands.try_recv().is_err(), "n sends nothing");
        assert!(h.screen(80, 24).contains("cancelled; nothing was sent"));

        let mut h = asked();
        while h.commands.try_recv().is_ok() {}
        h.press(KeyCode::Char('y'));
        let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        assert_eq!(sent, [Command::Rerun(Box::new(rerun_plan()))]);
        h.app.update(&Update::Rerun {
            pr: queue()[0].id.clone(),
            outcome: ngt_core::rerun::RerunOutcome::Started { attempt: 2 },
            refresh_failed: None,
        });
        let screen = h.screen(100, 24);
        assert!(
            screen.contains("re-run started (attempt 2); the checks below are fresh"),
            "{screen}"
        );
    }

    /// NEX-169: `R` opens the dialog at once, before the run is read. `y`
    /// then sends nothing and says it waits; the answer turns it into the
    /// question. Esc before the answer cancels, and a late answer opens
    /// nothing.
    #[test]
    fn the_rerun_dialog_opens_before_the_run_is_read() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('R'));
        let screen = h.screen(80, 24);
        assert!(screen.contains("reading the run on GitHub"), "{screen}");
        assert!(screen.contains(&queue()[0].pr_ref.to_string()), "{screen}");
        while h.commands.try_recv().is_ok() {}
        h.press(KeyCode::Char('y'));
        assert!(h.commands.try_recv().is_err(), "y sends nothing yet");
        assert!(h.screen(80, 24).contains("y waits until the run is read"));
        h.app.update(&Update::RerunPrepared(Box::new(rerun_plan())));
        assert!(h.screen(80, 24).contains("Re-run the failed jobs of"));
        h.press(KeyCode::Char('y'));
        let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        assert_eq!(sent, [Command::Rerun(Box::new(rerun_plan()))]);

        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('R'));
        h.press(KeyCode::Esc);
        assert!(h.screen(80, 24).contains("cancelled; nothing was sent"));
        h.app.update(&Update::RerunPrepared(Box::new(rerun_plan())));
        let screen = h.screen(80, 24);
        assert!(!screen.contains("Re-run the failed jobs"), "{screen}");

        // `q` and Ctrl-C cancel the dialog; they never quit ngt.
        for key in [
            KeyEvent::new(KeyCode::Char('q'), crossterm::event::KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('c'), crossterm::event::KeyModifiers::CONTROL),
        ] {
            let mut h = shown(IconSet::Unicode);
            h.press(KeyCode::Char('R'));
            h.app.handle_key(key);
            assert!(!h.app.should_quit(), "{key:?} quit");
            assert!(h.screen(80, 24).contains("cancelled; nothing was sent"));
        }
    }

    #[test]
    fn rerun_checking_80x24() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('R'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn rerun_checking_200x50() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('R'));
        insta::assert_snapshot!(h.screen(200, 50));
    }

    #[test]
    fn rerun_checking_ascii_80x24() {
        let mut h = shown(IconSet::Ascii);
        h.press(KeyCode::Char('R'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// A refusal ends the flow and says why; a lost answer is not called
    /// a failure or a success.
    #[test]
    fn a_refused_or_unknown_rerun_says_so() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('R'));
        h.app.update(&Update::RerunRefused {
            pr: queue()[0].id.clone(),
            message: "the run has not ended yet; re-run it when it has".into(),
        });
        let screen = h.screen(200, 24);
        assert!(
            screen.contains(
                "the run has not ended yet; re-run it when it has (org/api-gateway#4812); \
                 nothing was sent"
            ),
            "{screen}"
        );
        let mut h = asked();
        h.press(KeyCode::Char('y'));
        h.app.update(&Update::Rerun {
            pr: queue()[0].id.clone(),
            outcome: ngt_core::rerun::RerunOutcome::Unknown(
                "the answer was lost (timed out); the re-run may have started".into(),
            ),
            refresh_failed: Some("timed out".into()),
        });
        let screen = h.screen(200, 24);
        assert!(screen.contains("may have started"), "{screen}");
        assert!(
            screen.contains("the checks below are from before"),
            "{screen}"
        );
    }

    /// The cursor skips group titles; `o` opens the chosen check run on
    /// the PR's Checks tab, never the host's link.
    #[test]
    fn o_opens_the_chosen_check_run() {
        let mut h = shown(IconSet::Unicode);
        while h.commands.try_recv().is_ok() {}
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('o'));
        let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
        let pr = &queue()[0].pr_ref;
        assert!(
            sent.contains(&Command::Browse(Page::Checks {
                repo: pr.full_name.clone(),
                number: pr.number,
                check_run: Some(3),
            })),
            "{sent:?}"
        );
    }
}

/// NEX-31, NEX-162: `:ci` alone, what is red in my work: my PRs, my
/// world's default branches, my PRs in a merge queue.
mod ci_board {
    use super::*;
    use ngt_core::ci::{BoardRow, BranchRow, CiBoard, QueueRow, RedSince};
    use ngt_core::landed::{Ci, LandedRow, PrLink, Release, RevertLink};

    fn tip(repo: &str, oid: char, title: &str, ci: Ci, ago: i64) -> LandedRow {
        LandedRow {
            repo: repo.into(),
            oid: oid.to_string().repeat(40),
            headline: format!("Merge pull request from {oid}"),
            author_login: Some("lena-s".into()),
            landed_at_ms: NOW - ago,
            kind: "pr_merge".into(),
            actor_login: Some("lena-s".into()),
            position: 0,
            pr: PrLink::Pr(1),
            ci,
            failed: if ci == Ci::Fail {
                vec!["Lint".into(), "Tests".into()]
            } else {
                vec![]
            },
            release: Release::Unknown,
            red: vec![],
            reverts: RevertLink::None,
            reverted_by: RevertLink::None,
            retention: ngt_core::ci::Retention::default(),
            pr_facts: Some(ngt_core::landed::PrFacts {
                title: title.into(),
                author_login: Some("sam-k".into()),
                author_kind: ngt_proto::AuthorKind::User,
            }),
            size: None,
            passed_on_retry: if ci == Ci::Pass {
                vec!["Tests".into()]
            } else {
                vec![]
            },
            timing: Default::default(),
        }
    }

    /// My PRs: two failing (one with its checks read), one running whose
    /// stored checks are for an older commit, one whose workflows wait
    /// for approval; two with unknown CI. Two red default branches (one
    /// red since an older commit, one with no green run stored), one that
    /// passed on a retry, one not known. One PR in a merge queue.
    fn board() -> CiBoard {
        let q = queue();
        let mut older = with_detail(MIN).detail.unwrap();
        older.head_sha = Some("0ld".into());
        let mut waits = q[3].clone();
        waits.details.as_mut().unwrap().waiting = Some(2);
        CiBoard {
            mine: vec![
                BoardRow {
                    pr: q[0].clone(),
                    ci: CiState::Failure,
                    detail: with_detail(MIN).detail,
                },
                BoardRow {
                    pr: q[4].clone(),
                    ci: CiState::Error,
                    detail: None,
                },
                BoardRow {
                    pr: q[1].clone(),
                    ci: CiState::Pending,
                    detail: Some(older),
                },
                BoardRow {
                    pr: waits,
                    ci: CiState::Expected,
                    detail: None,
                },
            ],
            mine_sync: Some(synced(MIN, None)),
            mine_total: q.len(),
            mine_unknown: 2,
            red: vec![
                BranchRow {
                    tip: tip(
                        "org/infra",
                        'e',
                        "Rewrite the deploy script",
                        Ci::Fail,
                        16 * HOUR,
                    ),
                    newer: 0,
                    red_since: RedSince::NoGreenSince(Some(NOW - 30 * DAY)),
                },
                BranchRow {
                    tip: tip(
                        "org/api-gateway",
                        'b',
                        "Bump the TLS crate",
                        Ci::Fail,
                        2 * HOUR,
                    ),
                    newer: 1,
                    red_since: RedSince::Commit {
                        oid: "7".repeat(40),
                        at_ms: Some(NOW - 3 * HOUR),
                    },
                },
            ],
            retried: vec![BranchRow {
                tip: tip(
                    "cli/cli",
                    'a',
                    "Fix the lock in refresh",
                    Ci::Pass,
                    20 * MIN,
                ),
                newer: 0,
                red_since: RedSince::Unknown,
            }],
            branches: 5,
            branches_unknown: 1,
            landed_synced_at_ms: Some(NOW - 2 * MIN),
            queue: vec![QueueRow {
                pr: q[2].clone(),
                entry: ngt_core::merge::QueueEntry {
                    position: 2,
                    state: "AWAITING_CHECKS".into(),
                    eta_secs: Some(600),
                },
                read_at_ms: NOW - 3 * MIN,
            }],
        }
    }

    /// The list, then `:ci`: the app asks the session for the board.
    pub(super) fn asked(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "ci");
        h.press(KeyCode::Enter);
        assert!(
            commands_of(&mut h).contains(&Command::CiBoard),
            "asked for the board"
        );
        h
    }

    pub(super) fn shown(icons: IconSet) -> Harness {
        let mut h = asked(icons);
        h.app.update(&Update::CiBoard(std::sync::Arc::new(board())));
        h
    }

    /// NEX-283: from 160 columns the title stops at 72 cells, cut with
    /// the ellipsis, and REPO takes its cells past a fifth of the width.
    #[test]
    fn a_wide_board_caps_the_title_and_widens_the_repo() {
        let mut h = asked(IconSet::Unicode);
        let repo = "kubernetes-sigs/cluster-api-provider-azure-ops";
        let mut b = board();
        b.mine[0].pr.pr_ref.full_name = repo.into();
        b.mine[0].pr.title = long_title();
        h.app.update(&Update::CiBoard(std::sync::Arc::new(b)));
        let screen = h.screen(200, 60);
        assert_eq!(cut_cells(&screen, "A very"), 71, "{screen}");
        assert!(screen.contains(repo), "{screen}");
        let screen = h.screen(159, 60);
        assert!(screen.contains("kubernetes-sigs/cluster-api⋯"), "{screen}");
    }

    /// NEX-259 (founder, 2026-11-02): a new read marks what changed, as
    /// the list does: a branch newly red, and a PR new to a merge queue;
    /// a first read marks nothing; the chosen item's mark goes.
    #[test]
    fn a_new_read_marks_what_changed() {
        let mut h = shown(IconSet::Unicode);
        let marked = |h: &Harness| -> Vec<String> {
            h.screen(120, 60)
                .lines()
                .filter(|l| l.starts_with("\"✦"))
                .map(str::to_owned)
                .collect()
        };
        assert!(marked(&h).is_empty(), "a first read marks nothing");
        let mut b = board();
        let red = b.red.remove(0);
        let mut older = board();
        older.red.retain(|r| r.tip.repo != red.tip.repo);
        older.queue.clear();
        h.app.update(&Update::CiBoard(std::sync::Arc::new(older)));
        assert!(marked(&h).is_empty(), "less is no change");
        b.red.insert(0, red.clone());
        h.app.update(&Update::CiBoard(std::sync::Arc::new(b)));
        let rows = marked(&h);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows.iter().any(|r| r.contains(&red.tip.repo)), "{rows:?}");
    }

    /// NEX-278 (H2): a read before its source had a whole sync is part
    /// of the first load. A merge queue waits for the author search,
    /// branches for every repo's landed sync: a repo read for the first
    /// time is not newly red. Each source marks on its own.
    #[test]
    fn a_first_sync_marks_nothing() {
        let marked = |h: &Harness| -> Vec<String> {
            h.screen(120, 60)
                .lines()
                .filter(|l| l.starts_with("\"✦"))
                .map(str::to_owned)
                .collect()
        };
        let mut h = asked(IconSet::Unicode);
        let mut first = board();
        first.mine_sync = None;
        first.landed_synced_at_ms = None;
        first.red.clear();
        first.queue.clear();
        h.app
            .update(&Update::CiBoard(std::sync::Arc::new(first.clone())));
        h.app.update(&Update::CiBoard(std::sync::Arc::new(board())));
        assert!(marked(&h).is_empty(), "{:?}", marked(&h));
        // Branches synced, the author search not: a newly red branch marks.
        let mut h = asked(IconSet::Unicode);
        first.landed_synced_at_ms = Some(NOW - 2 * MIN);
        h.app.update(&Update::CiBoard(std::sync::Arc::new(first)));
        h.app.update(&Update::CiBoard(std::sync::Arc::new(board())));
        let rows = marked(&h);
        assert_eq!(rows.len(), 2, "the two red branches only: {rows:?}");
        assert!(rows.iter().all(|r| r.contains("org/")), "{rows:?}");
    }

    /// NEX-231 (colour, `painted`): running and waiting CI and the merge
    /// queue are pending (cyan), a retry is notable (magenta), never
    /// yellow.
    #[test]
    fn ci_board_in_colour() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "ci");
        h.press(KeyCode::Enter);
        h.app.update(&Update::CiBoard(std::sync::Arc::new(board())));
        insta::assert_snapshot!(super::diff_view::painted(&h, 150, 26));
    }

    #[test]
    fn ci_board_80x24() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn ci_board_120x35() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(120, 35));
    }

    #[test]
    fn ci_board_200x50() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn ci_board_ascii_80x24() {
        insta::assert_snapshot!(shown(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-259: nothing for 300 ms, then what it reads.
    #[test]
    fn ci_board_while_reading() {
        let mut h = asked(IconSet::Unicode);
        assert!(!h.screen(80, 24).contains("Reading"), "quiet at first");
        insta::assert_snapshot!(h.waited(80, 24));
    }

    /// NEX-259: `:next`, the board and the overlap map say nothing for
    /// 300 ms of their first read, then what they read; a read that
    /// answers sooner never flashes a label.
    #[test]
    fn a_first_read_waits_quietly() {
        for (name, mut h, words) in [
            (
                "next",
                super::next_view::opened(IconSet::Unicode),
                "Reading the queue",
            ),
            ("board", asked(IconSet::Unicode), "Reading the board"),
            (
                "overlap",
                super::change_areas::asked(IconSet::Unicode),
                "Reading the files of open PRs",
            ),
        ] {
            assert!(!h.screen(100, 24).contains(words), "{name}: quiet at first");
            let later = h.waited(100, 24);
            assert!(later.contains(words), "{name}: {later}");
        }
    }

    /// Nothing red: each part says so; my PRs not read yet say how they
    /// will be.
    #[test]
    fn ci_board_with_nothing_failing() {
        let mut h = asked(IconSet::Unicode);
        h.app.update(&Update::CiBoard(std::sync::Arc::new(CiBoard {
            branches: 3,
            ..CiBoard::default()
        })));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// NEX-162: the board does not depend on the section on screen: the
    /// parts and their counts come from the board, and a section's title
    /// is nowhere on it. Unknown CI is counted, never green.
    #[test]
    fn the_board_shows_my_prs_red_branches_and_the_queue() {
        let screen = shown(IconSet::Unicode).screen(200, 50);
        for want in [
            "2 of 5 branches red, 1 not known",
            "my PRs: 2 failing, 1 running, 1 waiting, 2 not known",
            "1 in a merge queue",
            " MY PRS",
            " DEFAULT BRANCHES",
            " MERGE QUEUE",
            "red since 3h ago at 7777777",
            "1 landing after it, CI not settled yet",
            "failing: Lint, Tests",
            "no green run stored since 4w ago",
            "passed on retry: Tests",
            "#2 in queue · awaiting checks · about 10m",
        ] {
            assert!(screen.contains(want), "{want:?} not in\n{screen}");
        }
        assert!(!screen.contains("Review queue"), "{screen}");
        assert!(!screen.contains("flaky"), "{screen}");
    }

    /// Review of #391: every item says how old it is, and the board says
    /// what the time is, at 80x24 too: a queue row's place can be hours
    /// old. Below 120 columns the value is a bare age and the part's head
    /// names it (founder, 2026-11-04); from 120 the value names it.
    #[test]
    fn every_item_says_when_at_80_columns() {
        let mut h = shown(IconSet::Unicode);
        let screen = h.screen(80, 24);
        let heads = screen.lines().find(|l| l.contains("REF")).unwrap();
        assert!(heads.contains("WHEN"), "{screen}");
        for head in ["  MY PRS · updated", "  DEFAULT BRANCHES · landed"] {
            assert!(screen.contains(head), "{head}\n{screen}");
        }
        for (row, when) in [
            ("#4812", "12m ago"),
            ("#1204", "23h ago"),
            ("eeeeeee", "16h ago"),
        ] {
            let at = col(&screen, row, when);
            assert_eq!(at, col(&screen, "REF", "WHEN"), "{row}\n{screen}");
        }
        assert!(!screen.contains("updated 12m"), "{screen}");
        assert!(!screen.contains("landed 16h"), "{screen}");
        h.press(KeyCode::Char('G'));
        let screen = h.screen(80, 24);
        assert!(screen.contains("  MERGE QUEUE · read"), "{screen}");
        assert_eq!(
            col(&screen, "#4807", "3m ago"),
            col(&screen, "REF", "WHEN"),
            "{screen}"
        );
        let wide = shown(IconSet::Unicode).screen(120, 50);
        for value in ["updated 12m ago", "landed 16h ago", "read 3m ago"] {
            assert!(wide.contains(value), "{value}\n{wide}");
        }
        assert!(!wide.contains("MY PRS ·"), "{wide}");
    }

    /// Founder, 2026-11-04: below 120 columns the repo is cut to 12
    /// cells and the title gets the room, and the number stays.
    #[test]
    fn the_title_gets_the_room_at_80_columns() {
        let screen = shown(IconSet::Unicode).screen(80, 24);
        let title = col(&screen, "REF", "STATE") - col(&screen, "REF", "TITLE");
        assert!(title >= 28, "the title has {title} cells\n{screen}");
        assert_eq!(col(&screen, "REF", "REF") - col(&screen, "REF", "REPO"), 12);
        assert!(screen.contains("#4812"), "{screen}");
    }

    /// Review of #391: one long state does not take the titles' room. A
    /// retry's names go on a note line, as the failing ones; STATE takes
    /// at most a quarter of the width, so a long queue state is cut.
    #[test]
    fn a_long_state_keeps_the_titles() {
        let title = |b: CiBoard, w: u16| {
            let mut h = asked(IconSet::Unicode);
            h.app.update(&Update::CiBoard(std::sync::Arc::new(b)));
            let screen = h.screen(w, 60);
            col(&screen, "REF", "STATE") - col(&screen, "REF", "TITLE")
        };
        let mut long = board();
        long.retried[0].tip.passed_on_retry =
            (1..=12).map(|n| format!("integration tests {n}")).collect();
        for w in [80, 120, 200] {
            assert_eq!(title(long.clone(), w), title(board(), w), "{w}");
        }
        let mut queued = board();
        queued.queue[0].entry.state = "AWAITING_CHECKS_".repeat(8);
        assert_eq!(title(queued.clone(), 80), title(board(), 80));
        let mut h = asked(IconSet::Unicode);
        h.app.update(&Update::CiBoard(std::sync::Arc::new(queued)));
        let screen = h.screen(200, 60);
        let state = col(&screen, "REF", "WHEN") - col(&screen, "REF", "STATE");
        assert!(state <= 200 / 4, "STATE takes {state} cells\n{screen}");
        let mut h = asked(IconSet::Unicode);
        h.app.update(&Update::CiBoard(std::sync::Arc::new(long)));
        let screen = h.screen(200, 60);
        assert!(
            screen.contains("passed on retry: integration tests 1, integration tests 2"),
            "{screen}"
        );
    }

    /// Review of #391: narrow, the repo gives way first; the PR's
    /// number and the commit stay. The part heads start in column 2.
    #[test]
    fn the_number_stays_when_narrow() {
        let h = shown(IconSet::Unicode);
        let screen = h.screen(40, 30);
        for want in ["#4812", "#1204", "eeeeeee"] {
            assert!(screen.contains(want), "{want}\n{screen}");
        }
        assert!(!screen.contains("org/billing"), "{screen}");
        assert!(screen.contains("\"  MY PRS"), "{screen}");
    }

    /// NEX-288: one grid for the three parts, as landed's: titles and
    /// states start in one column at every width, under their heads.
    #[test]
    fn titles_and_states_line_up() {
        let h = shown(IconSet::Unicode);
        for (w, rows) in [(80, 40), (120, 50), (200, 50)] {
            let screen = h.screen(w, rows);
            let at = |row: &str, word: &str| col(&screen, row, word);
            let rows = [
                ("#4812", "Fix token", "failing"),
                ("#1204", "Handle Stripe", "failing"),
                ("#311", "Bump aws", "waiting"),
                ("eeeeeee", "Rewrite", "no green run"),
                ("bbbbbbb", "Bump the TLS", "red since"),
                ("aaaaaaa", "Fix the lock", "passed on retry"),
                ("#4807", "Add rate-limit", "#2 in queue"),
            ];
            for (row, title, state) in rows {
                assert_eq!(at(row, title), at("REF", "TITLE"), "{w}: {row}\n{screen}");
                assert_eq!(at(row, state), at("REF", "STATE"), "{w}: {row}\n{screen}");
                assert_eq!(at(row, row), at("REF", "REF"), "{w}: {row}\n{screen}");
            }
        }
    }

    /// A failed read says so; the board it had stays.
    #[test]
    fn a_failed_read_keeps_the_board_and_says_why() {
        let mut h = shown(IconSet::Unicode);
        h.app
            .update(&Update::CiBoardFailed("cache is locked".into()));
        let screen = h.screen(80, 24);
        assert!(screen.contains("cache is locked"), "{screen}");
        assert!(screen.contains("#4812"), "{screen}");
    }

    /// Enter opens the chosen PR's checks; `r` syncs what the board
    /// shows (founder, 2026-11-02, NEX-278).
    #[test]
    fn enter_opens_the_chosen_prs_checks_and_r_syncs() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('r'));
        assert!(commands_of(&mut h).contains(&Command::SyncBoard));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[4].id.clone()));
        let screen = h.screen(80, 24);
        assert!(screen.contains("org/billing#1204"), "{screen}");
        assert!(!screen.contains("My PRs"), "left the board: {screen}");
    }

    /// Enter on a red branch opens `:landed` at its red commit, whose
    /// footer says what changed since each workflow was green.
    #[test]
    fn enter_on_a_red_branch_opens_its_commit_in_landed() {
        let mut h = shown(IconSet::Unicode);
        for _ in 0..5 {
            h.press(KeyCode::Char('j'));
        }
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        let asked = commands_of(&mut h);
        assert!(
            asked.iter().any(|c| matches!(
                c,
                Command::Landed(f) if f.repo.as_deref() == Some("org/api-gateway")
            )),
            "{asked:?}"
        );
    }

    /// A sync or a stored detail, `:next`'s searches, or new landings:
    /// the board reads itself again.
    #[test]
    fn new_data_reads_the_board_again() {
        let mut h = shown(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.app.update(&Update::Section(normal()));
        assert_eq!(commands_of(&mut h), [Command::CiBoard]);
        h.app.update(&Update::EventsChanged);
        assert_eq!(commands_of(&mut h), [Command::CiBoard]);
        h.app.update(&Update::Next {
            shown: Default::default(),
            syncing: false,
            problem: None,
        });
        assert_eq!(commands_of(&mut h), [Command::CiBoard]);
    }

    /// Back from a PR's checks stops the PR's refresh and reads the board
    /// again, once: the checks were read meanwhile.
    #[test]
    fn back_from_the_checks_closes_the_pr_and_reads_the_board_again() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Enter);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Esc);
        assert_eq!(commands_of(&mut h), [Command::Close, Command::CiBoard]);
    }

    /// A new board keeps the cursor on the same PR, wherever it moved.
    #[test]
    fn a_new_board_keeps_the_chosen_pr() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        let mut b = board();
        b.mine.rotate_right(1);
        assert_eq!(b.mine[2].pr.id, queue()[4].id, "the chosen PR moved");
        h.app.update(&Update::CiBoard(std::sync::Arc::new(b)));
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[4].id.clone()));
    }
}

mod ci_board_scroll {
    use super::*;
    use ngt_core::ci::{BoardRow, CiBoard};

    /// 30 failing PRs of 2 lines each: moving down scrolls one PR at a
    /// time, and `G` shows the last item.
    #[test]
    fn the_chosen_pr_stays_on_screen_and_scrolls_by_one() {
        let rows: Vec<BoardRow> = (1..=30)
            .map(|n| BoardRow {
                pr: pr("org/app", n, "t", Some("a"), n as i64 * MIN, None),
                ci: CiState::Failure,
                detail: None,
            })
            .collect();
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "ci");
        h.press(KeyCode::Enter);
        h.app.update(&Update::CiBoard(std::sync::Arc::new(CiBoard {
            mine_total: 30,
            mine: rows,
            ..CiBoard::default()
        })));
        // 26 rows: the header, its gap, the column heads (NEX-288), the
        // part's heading, then PRs of 2 lines each.
        assert_eq!(numbers_on(&h.screen(80, 26)).first(), Some(&1));
        for _ in 0..10 {
            h.press(KeyCode::Char('j'));
        }
        let screen = h.screen(80, 26);
        let shown = numbers_on(&screen);
        // #11 and its line fit only one PR lower; #12 starts below.
        assert_eq!(shown.first(), Some(&2), "{screen}");
        assert_eq!(shown.last(), Some(&12), "{screen}");
        h.press(KeyCode::Char('G'));
        let screen = h.screen(80, 26);
        assert!(
            screen.contains("none known to be in a merge queue"),
            "{screen}"
        );
        assert_eq!(numbers_on(&screen).last(), Some(&30), "{screen}");
    }
}

/// NEX-32: `:search`, the cached PRs that hold every term.
mod search_view {
    use super::*;
    use ngt_core::search::{CommitHit, Field, Found, Hit, Part, Snippet};

    fn part(text: &str, hit: bool) -> Part {
        Part {
            text: text.into(),
            hit,
        }
    }

    /// A title hit, a body hit, and one whose terms matched in different
    /// ways (no snippet); 42 PRs in all.
    fn found() -> Found {
        let q = queue();
        Found {
            hits: vec![
                Hit {
                    pr: q[0].clone(),
                    field: Some(Field::Title),
                    snippet: Snippet {
                        parts: vec![
                            part("Fix ", false),
                            part("token", true),
                            part(" ", false),
                            part("refresh", true),
                            part(" race in session middleware", false),
                        ],
                        cut_start: false,
                        cut_end: false,
                    },
                    words: true,
                    by: None,
                    oid: None,
                },
                Hit {
                    pr: q[2].clone(),
                    field: Some(Field::Body),
                    snippet: Snippet {
                        parts: vec![
                            part("a new ", false),
                            part("token", true),
                            part(" on each ", false),
                            part("refresh", true),
                            part(
                                " of the public endpoints and a much longer line of text after it",
                                false,
                            ),
                        ],
                        cut_start: true,
                        cut_end: true,
                    },
                    words: true,
                    by: None,
                    oid: None,
                },
                Hit {
                    pr: q[1].clone(),
                    field: Some(Field::Comment),
                    snippet: Snippet {
                        parts: vec![
                            part("the ", false),
                            part("token", true),
                            part(" expires before the ", false),
                            part("refresh", true),
                        ],
                        cut_start: false,
                        cut_end: false,
                    },
                    words: false,
                    by: Some("lena-s".into()),
                    oid: None,
                },
                Hit {
                    pr: q[3].clone(),
                    field: Some(Field::Commit),
                    snippet: Snippet {
                        parts: vec![
                            part("Rotate the ", false),
                            part("token", true),
                            part(" on ", false),
                            part("refresh", true),
                        ],
                        cut_start: false,
                        cut_end: false,
                    },
                    words: false,
                    by: None,
                    oid: Some("9f8e7d6c5b4a39281706f5e4d3c2b1a098765432".into()),
                },
            ],
            total: 42,
            commits: vec![
                CommitHit {
                    repo: "org/api-gateway".into(),
                    oid: "c0ffee".repeat(7)[..40].to_owned(),
                    headline: "Retry the token refresh once (#4790)".into(),
                    snippet: Snippet {
                        parts: vec![
                            part("Retry the ", false),
                            part("token", true),
                            part(" ", false),
                            part("refresh", true),
                            part(" once (#4790)", false),
                        ],
                        cut_start: false,
                        cut_end: false,
                    },
                    pr: Some(4790),
                    author: Some("mkoenig".into()),
                    landed_at_ms: NOW - 3 * DAY - HOUR,
                    words: true,
                },
                CommitHit {
                    repo: "org/billing".into(),
                    oid: "beef01".repeat(7)[..40].to_owned(),
                    headline: "Refresh tokens on 401".into(),
                    snippet: Snippet {
                        parts: vec![part("Refresh tokens on 401", false)],
                        cut_start: false,
                        cut_end: false,
                    },
                    pr: None,
                    author: None,
                    landed_at_ms: NOW - 5 * DAY,
                    words: false,
                },
            ],
            commits_total: 2,
        }
    }

    fn search_for(h: &mut Harness, text: &str) {
        let _ = commands_of(h);
        h.press(KeyCode::Char(':'));
        type_text(h, &format!("search {text}"));
        h.press(KeyCode::Enter);
    }

    fn searches(h: &mut Harness) -> Vec<(u64, String)> {
        commands_of(h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Search { seq, query } => Some((seq, query)),
                _ => None,
            })
            .collect()
    }

    fn answered(h: &mut Harness, seq: u64, found: Found) {
        h.app.update(&Update::Searched {
            seq,
            found: std::sync::Arc::new(found),
        });
    }

    pub(super) fn shown(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        search_for(&mut h, "token refresh");
        assert_eq!(searches(&mut h), [(1, "token refresh".to_owned())]);
        answered(&mut h, 1, found());
        h
    }

    /// NEX-283: from 160 columns the title stops at 72 cells, cut with
    /// the ellipsis, so STATE and WHEN stay near it.
    #[test]
    fn a_wide_search_caps_the_title() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        search_for(&mut h, "token refresh");
        let mut f = found();
        f.hits[0].pr.title = long_title();
        answered(&mut h, 1, f);
        assert_eq!(cut_cells(&h.screen(200, 50), "A very"), 71);
        assert!(cut_cells(&h.screen(159, 50), "A very") > 71);
    }

    /// NEX-259: the results in colour: the cursor in the accent, the
    /// typed words marked.
    #[test]
    fn search_painted() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        search_for(&mut h, "token refresh");
        assert_eq!(searches(&mut h), [(1, "token refresh".to_owned())]);
        answered(&mut h, 1, found());
        insta::assert_snapshot!(super::diff_view::painted(&h, 100, 18));
    }

    /// NEX-257 audit: Enter opens the hit; back in search, `j` moves
    /// through the results and sends no new search.
    #[test]
    fn back_from_a_hit_the_keys_move_the_cursor() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Down);
        h.press(KeyCode::Enter);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('j'));
        // Back reads the same query again; `j` is not typed into it.
        let sent = searches(&mut h);
        assert!(sent.iter().all(|(_, q)| q == "token refresh"), "{sent:?}");
        let screen = h.screen(80, 24);
        assert!(!screen.contains("token refreshj"), "{screen}");
    }

    #[test]
    fn search_80x24() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn search_120x35() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(120, 35));
    }

    #[test]
    fn search_200x50() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(200, 50));
    }

    /// NEX-288: PR and commit hits share one grid, as landed's: each
    /// title, state and age starts under its head at every width.
    #[test]
    fn hits_line_up_in_columns() {
        let h = shown(IconSet::Unicode);
        for (w, rows) in [(80, 24), (120, 35), (200, 50)] {
            let screen = h.screen(w, rows);
            let at = |row: &str, word: &str| col(&screen, row, word);
            for (row, title, state, when) in [
                ("#4812", "Fix token", "open", "read"),
                ("#9921", "Migrate", "draft", "read"),
                ("#311", "Bump aws", "open", "read"),
                ("c0ffeec", "Retry the", "#4790  landed", "landed"),
                ("beef01b", "Refresh tokens", "no PR", "landed"),
            ] {
                assert_eq!(at(row, title), at("REF", "TITLE"), "{w}: {row}\n{screen}");
                assert_eq!(at(row, state), at("REF", "STATE"), "{w}: {row}\n{screen}");
                assert_eq!(at(row, when), at("REF", "WHEN"), "{w}: {row}\n{screen}");
            }
        }
    }

    #[test]
    fn search_ascii_80x24() {
        insta::assert_snapshot!(shown(IconSet::Ascii).screen(80, 24));
    }

    #[test]
    fn search_while_searching() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        search_for(&mut h, "token");
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// Each hit's ref is a link in the terminal (NEX-136): PRs to the
    /// PR, landed commits to the commit, on the row that shows them.
    #[test]
    fn search_refs_are_links() {
        let h = shown(IconSet::Unicode);
        let screen = h.drawn(200, 50);
        let links = h.app.links();
        let found = found();
        let mut want: Vec<(String, String)> = found
            .hits
            .iter()
            .map(|hit| {
                let r = &hit.pr.pr_ref;
                (
                    r.to_string(),
                    format!("https://github.com/{}/pull/{}", r.full_name, r.number),
                )
            })
            .collect();
        want.extend(found.commits.iter().map(|c| {
            (
                c.oid[..7].to_owned(),
                format!("https://github.com/{}/commit/{}", c.repo, c.oid),
            )
        }));
        let got: Vec<(String, String)> = links
            .iter()
            .map(|(_, label, url)| (label.clone(), url.clone()))
            .collect();
        assert_eq!(got, want);
        let rows: Vec<String> = screen.to_string().lines().map(str::to_owned).collect();
        for (area, label, _) in &links {
            let row = &rows[usize::from(area.y)];
            assert!(row.contains(label.as_str()), "{label} not on {row}");
        }
    }

    /// Review of #391: at 80 columns each hit's ref is still a link. A
    /// ref cut to fit is no label the terminal link can find, so REF is
    /// never cut; the title gives way.
    #[test]
    fn search_refs_are_links_at_80_columns() {
        let h = shown(IconSet::Unicode);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| h.app.render_linked(f)).unwrap();
        let cells: Vec<String> = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol().to_owned())
            .collect();
        let found = found();
        let urls = found
            .hits
            .iter()
            .map(|hit| {
                let r = &hit.pr.pr_ref;
                format!("https://github.com/{}/pull/{}", r.full_name, r.number)
            })
            .chain(
                found
                    .commits
                    .iter()
                    .map(|c| format!("https://github.com/{}/commit/{}", c.repo, c.oid)),
            );
        for url in urls {
            let osc = format!("\x1b]8;;{url}\x1b\\");
            assert!(
                cells.iter().any(|c| c.starts_with(&osc)),
                "no link to {url}"
            );
        }
    }

    /// Review of #391: the title keeps 16 cells as in the board and the
    /// x-ray; STATE, then WHEN give way, and REF never does.
    #[test]
    fn narrow_search_keeps_the_title_and_the_ref() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Esc);
        let screen = h.screen(70, 24);
        let heads = screen.lines().find(|l| l.contains("REF")).unwrap();
        assert!(!heads.contains("STATE"), "{screen}");
        assert!(heads.contains("WHEN"), "{screen}");
        let screen = h.screen(52, 24);
        assert!(
            screen.contains("org/infra-terraform-modules#311  Bump aws"),
            "{screen}"
        );
        let heads = screen.lines().find(|l| l.contains("REF")).unwrap();
        assert!(!heads.contains("WHEN"), "{screen}");
        assert_eq!(
            col(&screen, "#4812", "Fix token"),
            col(&screen, "REF", "TITLE"),
            "{screen}"
        );
    }

    #[test]
    fn search_with_no_match() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        search_for(&mut h, "zzz");
        answered(
            &mut h,
            1,
            Found {
                hits: vec![],
                total: 0,
                ..Default::default()
            },
        );
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// NEX-149: `:search foo` is replaced by `:search bar` before its
    /// answer comes. Query numbers are unique in the App, so the bar view
    /// drops foo's late answer and its failure.
    #[test]
    fn a_replaced_views_late_answer_is_not_shown() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        search_for(&mut h, "foo");
        let foo = searches(&mut h);
        // Out of the input, then the bar.
        h.press(KeyCode::Esc);
        search_for(&mut h, "bar");
        let bar = searches(&mut h);
        assert_eq!(foo.len(), 1, "{foo:?}");
        assert_eq!(bar.len(), 1, "{bar:?}");
        assert_ne!(foo[0].0, bar[0].0, "one number per query in the App");
        answered(&mut h, foo[0].0, found());
        h.app.update(&Update::SearchFailed {
            seq: foo[0].0,
            message: "the cache is busy".into(),
        });
        let screen = h.screen(80, 24);
        assert!(screen.contains("Searching"), "{screen}");
        assert!(!screen.contains("busy"), "{screen}");
        answered(&mut h, bar[0].0, found());
        assert!(!h.screen(80, 24).contains("Searching"));
    }

    /// Each change of the input asks again with the next number; an
    /// answer to an older query never shows.
    #[test]
    fn typing_refines_and_a_late_answer_is_dropped() {
        let mut h = shown(IconSet::Unicode);
        type_text(&mut h, " x");
        assert_eq!(
            searches(&mut h),
            [
                (2, "token refresh".to_owned()),
                (3, "token refresh x".to_owned())
            ]
        );
        answered(&mut h, 2, found());
        assert!(
            h.screen(80, 24).contains("searching"),
            "still waiting for 3"
        );
        answered(
            &mut h,
            3,
            Found {
                hits: vec![],
                total: 0,
                ..Default::default()
            },
        );
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("No cached PR or landed commit matches"),
            "{screen}"
        );
        // Emptied, the input asks nothing and shows nothing.
        for _ in 0.."token refresh x".len() {
            h.press(KeyCode::Backspace);
        }
        assert!(searches(&mut h).iter().all(|(_, q)| !q.is_empty()));
        assert!(h.screen(80, 24).contains("Type to search"));
    }

    /// Down moves while typing; Enter opens the chosen PR.
    #[test]
    fn enter_opens_the_chosen_pr_while_typing() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Down);
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[2].id.clone()));
    }

    /// Esc leaves the input: letter keys work again; `/` goes back to it;
    /// Esc on the results goes back to the list.
    #[test]
    fn esc_leaves_the_input_then_goes_back() {
        let mut h = shown(IconSet::Unicode);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[1].id.clone()));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "s");
        assert_eq!(searches(&mut h).last().unwrap().1, "token refreshs");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Esc);
        let screen = h.screen(80, 24);
        assert!(!screen.contains("search "), "back on the list: {screen}");
    }

    /// The terms are drawn in the match style (underlined, so they show
    /// without colour); the text around them is not.
    #[test]
    fn the_terms_are_marked_in_the_snippet() {
        use ratatui::style::Modifier;
        let h = shown(IconSet::Unicode);
        let buf = h.drawn(80, 24);
        // Under the column heads (NEX-288) and the first hit.
        let row = 6;
        let line: String = (0..80)
            .map(|x| buf.buffer()[(x, row)].symbol().to_owned())
            .collect();
        let at = line.find("token").expect("the snippet row") as u16;
        let fix = line.find("Fix").expect("text before the term") as u16;
        let underlined = |x: u16| {
            buf.buffer()[(x, row)]
                .modifier
                .contains(Modifier::UNDERLINED)
        };
        assert!(underlined(at), "{line}");
        assert!(!underlined(fix), "{line}");
    }

    /// Enter on a landed commit opens the landed view of its repo, far
    /// enough back to hold it, with the cursor on it; Enter there asks
    /// for its PR. `o` opens the commit on GitHub.
    #[test]
    fn a_commit_hit_opens_the_landed_view_at_it() {
        use ngt_core::landed::{Ci, Feed, LandedRow, PrLink, Release, RevertLink};
        let mut h = shown(IconSet::Unicode);
        // A frame gives the view the time, as the app always draws first.
        let _ = h.screen(80, 24);
        h.press(KeyCode::Esc);
        // Past the 4 PR hits, to the first landed commit.
        for _ in 0..4 {
            h.press(KeyCode::Char('j'));
        }
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('o'));
        let oid = "c0ffee".repeat(7)[..40].to_owned();
        assert!(
            commands_of(&mut h).contains(&Command::Browse(ngt_core::web::Page::Commit {
                repo: "org/api-gateway".into(),
                oid: oid.clone(),
            }))
        );
        h.press(KeyCode::Enter);
        let asked = commands_of(&mut h);
        let Some(Command::Landed(filter)) = asked
            .iter()
            .find(|c| matches!(c, Command::Landed(_)))
            .cloned()
        else {
            panic!("no landed feed asked: {asked:?}");
        };
        assert_eq!(filter.repo.as_deref(), Some("org/api-gateway"));
        assert_eq!(
            filter.since,
            std::time::Duration::from_secs(5 * 24 * 3600),
            "3 days and an hour back: 4 whole days, and 1"
        );
        let row = |oid: &str, pr: PrLink, ago: i64| LandedRow {
            repo: "org/api-gateway".into(),
            oid: oid.into(),
            headline: "h".into(),
            author_login: None,
            landed_at_ms: NOW - ago,
            kind: "push".into(),
            actor_login: None,
            position: 0,
            pr,
            ci: Ci::Pass,
            failed: vec![],
            release: Release::Unknown,
            red: vec![],
            reverts: RevertLink::None,
            reverted_by: RevertLink::None,
            retention: ngt_core::ci::Retention::default(),
            pr_facts: None,
            size: None,
            passed_on_retry: vec![],
            timing: Default::default(),
        };
        h.app.update(&Update::Landed(Box::new(Feed {
            rows: vec![
                row(&"d".repeat(40), PrLink::Pr(4800), DAY),
                row(&oid, PrLink::Pr(4790), 3 * DAY + HOUR),
            ],
            total: 2,
            filter,
            ..Feed::default()
        })));
        h.press(KeyCode::Enter);
        let asked = commands_of(&mut h);
        assert!(
            asked.iter().any(|c| matches!(
                c,
                Command::Find(ngt_core::grammar::PrTarget::Ref { number: 4790, .. })
            )),
            "the cursor was on the commit: {asked:?}"
        );
    }

    /// A sync changes the cache: the same query runs again.
    #[test]
    fn a_changed_section_searches_again() {
        let mut h = shown(IconSet::Unicode);
        h.app.update(&Update::Section(normal()));
        assert_eq!(searches(&mut h), [(2, "token refresh".to_owned())]);
    }

    #[test]
    fn new_events_search_again_without_a_section_sync() {
        let mut h = shown(IconSet::Unicode);
        h.app.update(&Update::EventsChanged);
        assert_eq!(searches(&mut h), [(2, "token refresh".to_owned())]);
    }
}

/// NEX-64: `:next`, what waits on me, others first.
mod next_view {
    use super::*;
    use ngt_core::merge::{Blocker, QueueEntry};
    use ngt_core::next::{Gate, NextQueue, NextRow, Reason, Shown, Source, Unknown};

    fn row(pr: PrSummary, reasons: Vec<Reason>) -> NextRow {
        NextRow {
            gates: Vec::new(),
            pr,
            reasons,
            facts_at_ms: None,
            not_seen_since_ms: None,
            looked: None,
        }
    }

    /// One of each group, one PR with two reasons, one snoozed, and two
    /// PRs whose state is not known. The first has activity the user has
    /// not read (NEX-119); GitHub says the second was read.
    pub(super) fn shown() -> Shown {
        let mut q = queue();
        q[0].details.as_mut().expect("details").read_by_viewer = Some(false);
        q[1].details.as_mut().expect("details").read_by_viewer = Some(true);
        // NEX-261: the first waits on two workflows and was asked again.
        let mut first = row(
            q[0].clone(),
            vec![Reason::ReviewRequested, Reason::ReReview],
        );
        first.gates = vec![Gate::WorkflowsWaiting(2), Gate::ReReviewAsked];
        // Three commits came after my review of the second.
        let mut second = row(q[4].clone(), vec![Reason::ReReview]);
        second.gates = vec![Gate::CommitsSince(3)];
        Shown {
            queue: NextQueue {
                rows: vec![
                    first,
                    second,
                    row(
                        q[1].clone(),
                        vec![Reason::ChangesRequestedOnMine, Reason::CiFailedOnMine],
                    ),
                    row(
                        q[2].clone(),
                        vec![Reason::Blocked(vec![
                            Blocker::Conflicts,
                            Blocker::BehindBase,
                        ])],
                    ),
                    row(
                        q[3].clone(),
                        vec![Reason::InMergeQueue(QueueEntry {
                            position: 2,
                            state: "QUEUED".into(),
                            eta_secs: None,
                        })],
                    ),
                    row(q[6].clone(), vec![Reason::ReadyToMerge]),
                ],
                unknown: Unknown {
                    merge_not_read: 1,
                    state_not_known: 1,
                    review_not_known: 0,
                },
                sources: Source::ALL
                    .iter()
                    .map(|s| (*s, Some(synced(3 * MIN, None))))
                    .collect(),
            },
            snoozed: vec![row(q[5].clone(), vec![Reason::ReviewRequested])],
        }
    }

    pub(super) fn opened(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "next");
        h.press(KeyCode::Enter);
        assert!(
            commands_of(&mut h).contains(&Command::Next { sync: false }),
            "asked for the queue"
        );
        h
    }

    /// NEX-283: from 160 columns the title stops at 72 cells, cut with
    /// the ellipsis, and the PR and WHO take its cells up to their widest
    /// value. Below 160 both stay as they were.
    #[test]
    fn a_wide_queue_caps_the_title_and_widens_the_pr_and_who() {
        let mut h = opened(IconSet::Unicode);
        let mut s = shown();
        let first = &mut s.queue.rows[0].pr;
        first.pr_ref.full_name = "org/cluster-api-provider-azure".into();
        first.title = long_title();
        first.author_login = Some("copilot-swe-agent-of-org".into());
        answered(&mut h, s, false, None);
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("cluster-api-provider-azure#4812"),
            "{screen}"
        );
        assert!(screen.contains("copilot-swe-agent-of-org"), "{screen}");
        assert!(cut_cells(&screen, "A very") <= 72, "{screen}");
        let screen = h.screen(159, 50);
        assert!(screen.contains("cluster-api-prov⋯#4812"), "{screen}");
        assert!(screen.contains("copilot-swe-agent⋯"), "{screen}");
    }

    pub(super) fn answered(h: &mut Harness, shown: Shown, syncing: bool, problem: Option<&str>) {
        h.app.update(&Update::Next {
            shown: std::sync::Arc::new(shown),
            syncing,
            problem: problem.map(str::to_owned),
        });
    }

    pub(super) fn with_queue(icons: IconSet) -> Harness {
        let mut h = opened(icons);
        answered(&mut h, shown(), false, None);
        h
    }

    /// NEX-259: the queue in colour: the lanes' faint heads, the cursor in
    /// the accent, each reason in its lane's tone.
    #[test]
    fn next_painted() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "next");
        h.press(KeyCode::Enter);
        answered(&mut h, shown(), false, None);
        insta::assert_snapshot!(super::diff_view::painted(&h, 120, 24));
    }

    /// NEX-261 (founder 2026-11-02): a PR that waits on my review says
    /// its gates in place of "review requested", warnings in the warn
    /// tone. Asked again says re-review once; a gate never hides another
    /// reason.
    #[test]
    fn gates_say_what_else_the_host_said() {
        let mut s = shown();
        s.queue.rows[1].gates = vec![Gate::ApprovedByBotsOnly];
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "next");
        h.press(KeyCode::Enter);
        answered(&mut h, s, false, None);
        let screen = h.screen(200, 50);
        let line = |n: &str| {
            screen
                .lines()
                .find(|l| l.contains(n))
                .unwrap_or_else(|| panic!("no {n}\n{screen}"))
        };
        let first = line("#4812");
        assert!(
            first.contains("2 workflows wait for approval · re-review asked  "),
            "{screen}"
        );
        assert!(!first.contains("review requested"), "{screen}");
        assert!(!first.contains("re-review ·"), "{screen}");
        assert!(
            line("#1204").contains("approved by bots only · re-review  "),
            "{screen}"
        );
        // The warnings take the warn tone; the rest the lane's.
        let warn = |text: &str| super::colour_of(&h, text);
        assert_eq!(warn("2 workflows wait"), warn("approved by bots only"));
        assert_ne!(warn("2 workflows wait"), warn("re-review asked"));
    }

    /// NEX-261: what changed since my review, in words. A dismissal says
    /// what it dismissed and how, when known; a force push takes the
    /// notable tone, as in the PR view; past the events read, "50+".
    #[test]
    fn what_changed_since_your_review_is_said() {
        use ngt_core::review::Dismissal;
        let mut s = shown();
        s.queue.rows[0].gates = vec![
            Gate::Dismissed(Dismissal {
                was_approval: Some(true),
                by_push: Some(true),
            }),
            Gate::ForcePushedSince {
                times: 2,
                more: false,
            },
        ];
        s.queue.rows[1].gates = vec![
            Gate::Dismissed(Dismissal {
                was_approval: None,
                by_push: None,
            }),
            Gate::ForcePushedSince {
                times: 50,
                more: true,
            },
        ];
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "next");
        h.press(KeyCode::Enter);
        answered(&mut h, s, false, None);
        let screen = h.screen(200, 50);
        let line = |n: &str| {
            screen
                .lines()
                .find(|l| l.contains(n))
                .unwrap_or_else(|| panic!("no {n}\n{screen}"))
        };
        assert!(
            line("#4812").contains(
                "your approval dismissed by a push · force-pushed 2 times since your review  "
            ),
            "{screen}"
        );
        assert!(!line("#4812").contains("re-review"), "{screen}");
        assert!(
            line("#1204")
                .contains("your review was dismissed · force-pushed 50+ times since your review"),
            "{screen}"
        );
        let colour = |text: &str| super::colour_of(&h, text);
        assert_ne!(colour("force-pushed 2"), colour("your approval"));
        assert_eq!(colour("force-pushed 2"), colour("force-pushed 50+"));
    }

    /// NEX-257 audit: when the chosen PR leaves the queue (snoozed, or a
    /// sync removed it), the cursor stays in its place, on the next PR,
    /// not on the first row.
    #[test]
    fn the_cursor_stays_in_place_when_its_pr_leaves() {
        let mut h = with_queue(IconSet::Unicode);
        // The fourth row: org/api-gateway#4807.
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        let mut s = shown();
        s.queue.rows.remove(3);
        answered(&mut h, s, false, None);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[3].id.clone()));
    }

    /// NEX-257 audit: Tab to the snoozed tab and back comes back to the
    /// PR chosen in the queue.
    #[test]
    fn a_tab_keeps_its_chosen_pr() {
        let mut h = with_queue(IconSet::Unicode);
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        h.press(KeyCode::Tab);
        h.press(KeyCode::Tab);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[2].id.clone()));
    }

    /// NEX-261: the rows in lanes by what they ask of you, in the
    /// mockup's order, whatever core's order; each lane's head counts its
    /// rows, and a lane with none folds. `j` moves over the heads, and
    /// the cursor's row is always the PR that Enter opens.
    #[test]
    fn the_queue_shows_lanes() {
        let mut s = shown();
        // Ready before the merge queue, and no review asked.
        s.queue.rows.swap(4, 5);
        s.queue.rows.drain(..2);
        let mut h = opened(IconSet::Unicode);
        answered(&mut h, s, false, None);
        let screen = h.screen(80, 24);
        let lanes: Vec<&str> = screen
            .lines()
            .map(|l| l.trim_matches('"').trim())
            .filter(|l| l.chars().next().is_some_and(char::is_uppercase) && !l.starts_with("PR "))
            .collect();
        assert_eq!(
            lanes,
            ["YOURS · FAILING  2", "WORKING  1", "READY TO MERGE  1"],
            "{screen}"
        );
        // The third row is the merge queue's, under WORKING.
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        let screen = h.screen(80, 24);
        let chosen = screen.lines().find(|l| l.contains('›')).expect("a cursor");
        assert!(chosen.contains("in merge queue #2"), "{screen}");
        // A long repo name gives way; the number shows whole.
        assert!(chosen.contains("⋯#311"), "{screen}");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[3].id.clone()), "{screen}");
    }

    /// NEX-261 (founder, 2026-11-01): a row that asks my review says how
    /// long it has waited, from when it was asked; the lane head names
    /// the oldest wait. A re-review row, or a request time not known,
    /// keeps the PR's age.
    #[test]
    fn waiting_rows_say_how_long_they_wait() {
        let mut s = shown();
        for k in [0, 1] {
            let d = s.queue.rows[k].pr.details.as_mut().expect("details");
            d.asked_at_ms = Some(NOW - 17 * HOUR);
        }
        let mut h = opened(IconSet::Unicode);
        answered(&mut h, s, false, None);
        let screen = h.screen(120, 30);
        let line = |needle: &str| {
            screen
                .lines()
                .find(|l| l.contains(needle))
                .unwrap_or_else(|| panic!("{needle}: {screen}"))
                .to_owned()
        };
        assert!(
            line("WAITING ON YOU").contains("2 · oldest waits 17h"),
            "{screen}"
        );
        let rows: Vec<&str> = screen.lines().filter(|l| l.contains("waits 17h")).collect();
        assert_eq!(rows.len(), 2, "the lane head and one row: {screen}");
        let reviewed = format!("#{}", queue()[4].pr_ref.number);
        assert!(
            line(&reviewed)
                .trim_end_matches('"')
                .trim_end()
                .ends_with(" 23h"),
            "a re-review keeps its age"
        );
    }

    /// NEX-278 (H2): reads before every search had a whole sync are the
    /// first load, however many come: nothing is marked.
    #[test]
    fn a_first_sync_marks_nothing() {
        let mut h = opened(IconSet::Unicode);
        let mut empty = shown();
        empty.queue.rows.clear();
        for (_, s) in &mut empty.queue.sources {
            *s = None;
        }
        answered(&mut h, empty, true, None);
        let mut half = shown();
        for (_, s) in &mut half.queue.sources {
            *s = None;
        }
        answered(&mut h, half, true, None);
        answered(&mut h, shown(), false, None);
        let screen = h.screen(120, 24);
        assert!(
            !screen.lines().any(|l| l.starts_with("\"✦")),
            "nothing marked\n{screen}"
        );
    }

    /// NEX-259 (founder, 2026-11-02): as in the list, a new read marks
    /// the rows it changed (a push here, and a PR new to the queue) with
    /// `✦` until each is chosen; a first read marks nothing.
    #[test]
    fn a_new_read_marks_what_changed() {
        let mut h = opened(IconSet::Unicode);
        answered(&mut h, shown(), false, None);
        let marked = |h: &Harness| -> Vec<String> {
            h.screen(120, 24)
                .lines()
                .filter(|l| l.starts_with("\"✦"))
                .map(str::to_owned)
                .collect()
        };
        assert!(marked(&h).is_empty(), "a first read marks nothing");
        let mut s = shown();
        let pushed = s.queue.rows[1].pr.pr_ref.number;
        s.queue.rows[1].pr.details.as_mut().unwrap().head_sha = Some("f".repeat(40));
        let mut new = s.queue.rows[2].clone();
        new.pr.id.number = 999;
        new.pr.pr_ref.number = 999;
        s.queue.rows.insert(3, new);
        answered(&mut h, s, false, None);
        let rows = marked(&h);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(
            rows.iter().any(|r| r.contains(&format!("#{pushed} "))),
            "{rows:?}"
        );
        assert!(rows.iter().any(|r| r.contains("#999 ")), "{rows:?}");
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('k'));
        let rows = marked(&h);
        assert_eq!(rows.len(), 1, "chosen once, seen: {rows:?}");
        assert!(rows[0].contains("#999 "), "{rows:?}");
    }

    /// NEX-261 (founder, 2026-11-01): a PR that only being a draft blocks
    /// waits on no one: it goes to WORKING, as the mockup shows. A draft
    /// with another blocker you can fix stays under FAILING.
    #[test]
    fn a_draft_alone_is_working() {
        use ngt_core::merge::Blocker;
        let lanes = |blockers: Vec<Blocker>| {
            let mut s = shown();
            s.queue.rows.drain(..2);
            s.queue.rows[1].reasons = vec![Reason::Blocked(blockers)];
            let mut h = opened(IconSet::Unicode);
            answered(&mut h, s, false, None);
            let screen = h.screen(80, 24);
            screen
                .lines()
                .map(|l| l.trim_matches('"').trim().to_owned())
                .filter(|l| {
                    l.chars().next().is_some_and(char::is_uppercase) && !l.starts_with("PR ")
                })
                .collect::<Vec<String>>()
        };
        assert_eq!(
            lanes(vec![Blocker::Draft]),
            ["YOURS · FAILING  1", "WORKING  2", "READY TO MERGE  1"]
        );
        assert_eq!(
            lanes(vec![Blocker::Draft, Blocker::Conflicts]),
            ["YOURS · FAILING  2", "WORKING  1", "READY TO MERGE  1"]
        );
    }

    /// NEX-261 (founder 2026-11-02): the first row's issue has two
    /// other open PRs, one by a bot; its second issue has none.
    fn with_group() -> Shown {
        use ngt_core::links::{Issue, LinkingPr, Links};
        let linking = |number: u64, title: &str, who: &str, kind, draft, ci| LinkingPr {
            node_id: format!("PR_{number}"),
            repo: "org/api-gateway".into(),
            number,
            title: title.into(),
            author: Some(who.into()),
            author_kind: kind,
            draft,
            created_at_ms: NOW - 2 * DAY,
            review: Some(Some(ReviewDecision::ReviewRequired)),
            ci: Some(ci),
        };
        let mut s = shown();
        let d = s.queue.rows[0].pr.details.as_mut().expect("details");
        d.links = Some((
            Links {
                issues: vec![
                    Issue {
                        repo: "org/api-gateway".into(),
                        number: 4402,
                        prs: vec![
                            linking(
                                4812,
                                "Fix token refresh race in session middleware",
                                "mkoenig",
                                ngt_proto::AuthorKind::User,
                                false,
                                Some(CiState::Failure),
                            ),
                            linking(
                                4815,
                                "Retry token refresh on 401",
                                "copilot-swe-agent",
                                ngt_proto::AuthorKind::Bot,
                                true,
                                Some(CiState::Pending),
                            ),
                            linking(
                                4790,
                                "Guard session refresh with a lock",
                                "akira",
                                ngt_proto::AuthorKind::User,
                                false,
                                None,
                            ),
                        ],
                        more: false,
                    },
                    Issue {
                        repo: "org/docs".into(),
                        number: 12,
                        prs: vec![linking(
                            4812,
                            "Fix token refresh race in session middleware",
                            "mkoenig",
                            ngt_proto::AuthorKind::User,
                            false,
                            Some(CiState::Failure),
                        )],
                        more: false,
                    },
                ],
                more_issues: false,
            },
            NOW - 5 * MIN,
        ));
        s
    }

    fn with_group_queue(icons: IconSet) -> Harness {
        let mut h = opened(icons);
        answered(&mut h, with_group(), false, None);
        h
    }

    /// A group's line sits under its row: how many open PRs close the
    /// issue, and how many of them bots wrote. An issue only this PR
    /// closes shows nothing.
    #[test]
    fn next_group_80x24() {
        let h = with_group_queue(IconSet::Unicode);
        let screen = h.screen(80, 24);
        let lines: Vec<&str> = screen.lines().collect();
        let row = lines
            .iter()
            .position(|l| l.contains("#4812"))
            .expect("the row");
        assert!(
            lines[row + 1].contains("≃ 3 open PRs link issue #4402 · 1 by bots"),
            "{screen}"
        );
        assert!(!screen.contains("docs"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn next_group_200x50() {
        insta::assert_snapshot!(with_group_queue(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn next_group_ascii_80x24() {
        let screen = with_group_queue(IconSet::Ascii).screen(80, 24);
        assert!(screen.contains("~ 3 open PRs link issue #4402"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    /// `j` steps onto the group's line; Enter there lists its PRs, the
    /// row's own marked; Enter in the list opens one, from the cache or
    /// the host. Opened again, the list starts on the PR chosen last.
    /// Other keys on the line act on its row.
    #[test]
    fn a_group_lists_its_prs() {
        let mut h = with_group_queue(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        let screen = h.screen(120, 24);
        let chosen = screen.lines().find(|l| l.contains('›')).expect("a cursor");
        assert!(chosen.contains("3 open PRs link issue #4402"), "{screen}");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert!(commands_of(&mut h).is_empty(), "the list only opens");
        let screen = h.screen(120, 24);
        assert!(
            screen.contains("3 open PRs link org/api-gateway#4402 · read 5m ago"),
            "{screen}"
        );
        assert!(
            screen.contains("[this PR] Fix token refresh race"),
            "{screen}"
        );
        assert!(screen.contains("[draft] Retry token refresh"), "{screen}");
        assert!(screen.contains("(copilot-swe-agent)"), "{screen}");
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Enter);
        let target = ngt_core::grammar::PrTarget::Ref {
            host: None,
            full_name: "org/api-gateway".into(),
            number: 4815,
        };
        assert!(
            commands_of(&mut h).contains(&Command::Find(target)),
            "Enter opens the chosen PR"
        );
        // The session opens it when it answers; the queue stays. The list
        // opens on #4815 again, and Esc closes it with nothing sent.
        h.press(KeyCode::Enter);
        let screen = h.screen(120, 24);
        let chosen = screen
            .lines()
            .find(|l| l.contains("│›"))
            .expect("a cursor in the list");
        assert!(chosen.contains("#4815"), "{screen}");
        h.press(KeyCode::Esc);
        assert!(commands_of(&mut h).is_empty());
        assert!(!h.screen(120, 24).contains("read 5m ago"));
        // `j` goes on to the next row.
        h.press(KeyCode::Char('j'));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[4].id.clone()));
    }

    /// NEX-261 (founder 2026-11-02): a PR that waits on my review and
    /// moved since I opened its diff says so after its gates, in the tone
    /// of what is new; `i` compares the head I saw with the head now. A
    /// row I never opened offers no `i`.
    #[test]
    fn since_you_looked_is_said_and_compared() {
        let mut s = shown();
        s.queue.rows[1].looked = Some(ngt_core::seen::Looked {
            head: "0ld".into(),
            at_ms: NOW - 2 * HOUR,
        });
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "next");
        h.press(KeyCode::Enter);
        answered(&mut h, s, false, None);
        let screen = h.screen(200, 50);
        let line = screen
            .lines()
            .find(|l| l.contains("#1204"))
            .unwrap_or_else(|| panic!("{screen}"));
        assert!(
            line.contains("3 commits since your review · changed since you looked"),
            "{screen}"
        );
        assert!(!screen.contains("i since you looked"), "not on this row");
        let colour = |text: &str| super::colour_of(&h, text);
        assert_ne!(colour("changed since you"), colour("3 commits since"));
        // The first row was never opened: `i` does nothing.
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('i'));
        assert!(commands_of(&mut h).is_empty());
        h.press(KeyCode::Char('j'));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("i since you looked"),
            "offered here\n{screen}"
        );
        h.press(KeyCode::Char('i'));
        let cmds = commands_of(&mut h);
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                Command::Compare { id, a, b, .. }
                    if *id == queue()[4].id && a == "0ld" && b == "abc"
            )),
            "{cmds:?}"
        );
        let screen = h.screen(120, 24);
        assert!(screen.contains("since you looked 2h ago"), "{screen}");
        insta::assert_snapshot!("since_you_looked_compare_80x24", h.screen(80, 24));
    }

    /// Review of #366: the filter's arrows move by rows, so Down from a
    /// group's line chooses the next row, never a group line it lacks.
    #[test]
    fn filter_arrows_leave_a_group_line() {
        let mut h = with_group_queue(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('/'));
        h.press(KeyCode::Down);
        let screen = h.screen(120, 24);
        let chosen = screen
            .lines()
            .find(|l| l.starts_with("\"›"))
            .unwrap_or_else(|| panic!("no cursor\n{screen}"));
        assert!(chosen.contains("#1204"), "{screen}");
    }

    /// NEX-261: the group's line and its list in colour: the glyph in the
    /// accent, the CI and review glyphs as in the list.
    #[test]
    fn next_group_painted() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "next");
        h.press(KeyCode::Enter);
        answered(&mut h, with_group(), false, None);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Enter);
        insta::assert_snapshot!(super::diff_view::painted(&h, 120, 24));
    }

    #[test]
    fn next_80x24() {
        insta::assert_snapshot!(with_queue(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn next_120x35() {
        insta::assert_snapshot!(with_queue(IconSet::Unicode).screen(120, 35));
    }

    #[test]
    fn next_200x50() {
        insta::assert_snapshot!(with_queue(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn next_ascii_80x24() {
        insta::assert_snapshot!(with_queue(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-126 (founder, 2026-10-01): a merge reason on facts older than
    /// 5 minutes says their age, in the warn colour, where the PR's update
    /// age stands; the header counts such rows. Fresh facts change nothing.
    fn with_old_facts() -> Harness {
        let mut s = shown();
        s.queue.rows[3].facts_at_ms = Some(NOW - 2 * HOUR); // blocked
        s.queue.rows[4].facts_at_ms = Some(NOW - MIN); // in the queue, fresh
        s.queue.rows[5].facts_at_ms = Some(NOW - 3 * DAY); // ready
        let mut h = opened(IconSet::Unicode);
        answered(&mut h, s, false, None);
        h
    }

    #[test]
    fn next_old_facts_80x24() {
        insta::assert_snapshot!(with_old_facts().screen(80, 24));
    }

    #[test]
    fn next_old_facts_200x50() {
        insta::assert_snapshot!(with_old_facts().screen(200, 50));
    }

    #[test]
    fn old_facts_take_the_warn_style() {
        let h = with_old_facts();
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        let find = |text: &str| -> ratatui::style::Style {
            for y in 0..30u16 {
                let line: String = (0..120u16)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect();
                if let Some(at) = line.find(text) {
                    let x = line[..at].chars().count() as u16;
                    return buf[(x, y)].style();
                }
            }
            panic!("`{text}` is not on the screen");
        };
        let warn = find("2 not known");
        assert_eq!(find("2 with old facts"), warn);
        assert_eq!(find("facts 2h"), warn);
        assert_eq!(find("facts 3d"), warn);
        assert_ne!(find(" 5h"), warn, "a fresh row keeps its update age");
    }

    /// NEX-140: a row the last sync of its search did not see is dim, with
    /// how long ago a sync saw it, as in the list; the header counts such
    /// rows. The first row also has unread activity: both tags show.
    fn with_not_seen() -> Harness {
        let mut s = shown();
        s.queue.rows[0].not_seen_since_ms = Some(NOW - 3 * HOUR);
        let mut h = opened(IconSet::Unicode);
        answered(&mut h, s, false, None);
        h
    }

    #[test]
    fn next_not_seen_80x24() {
        insta::assert_snapshot!(with_not_seen().screen(80, 24));
    }

    #[test]
    fn next_not_seen_200x50() {
        insta::assert_snapshot!(with_not_seen().screen(200, 50));
    }

    #[test]
    fn a_row_not_seen_is_dim() {
        let h = with_not_seen();
        let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        let find = |text: &str| -> (u16, u16) {
            for y in 0..30u16 {
                let line: String = (0..160u16)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect();
                if let Some(at) = line.find(text) {
                    return (line[..at].chars().count() as u16, y);
                }
            }
            panic!("`{text}` is not on the screen");
        };
        let style = |at: (u16, u16)| buf[at].style();
        let warn = style(find("2 not known"));
        assert_eq!(style(find("1 not in last sync")), warn);
        let (x, y) = find("[not seen 3h]");
        let dim = style((x, y));
        assert_ne!(dim, warn);
        // Every text cell of the row is dim, its reasons too; the cursor
        // (cell 1) keeps its tone (NEX-261).
        for x in 2..140u16 {
            if buf[(x, y)].symbol() != " " {
                assert_eq!(buf[(x, y)].style(), dim, "cell {x} of the row");
            }
        }
    }

    #[test]
    fn next_empty_while_syncing_after_a_failure() {
        let mut h = opened(IconSet::Unicode);
        let mut s = shown();
        s.queue.rows.clear();
        s.snoozed.clear();
        s.queue.sources[2].1 = None;
        answered(
            &mut h,
            s,
            true,
            Some("rate limited by github.com; retry in 60 s"),
        );
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn next_snoozed_list() {
        let mut h = with_queue(IconSet::Unicode);
        h.press(KeyCode::Char('Z'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn next_snoozed_tab_200x50() {
        let mut h = with_queue(IconSet::Unicode);
        h.press(KeyCode::Tab);
        insta::assert_snapshot!(h.screen(200, 50));
    }

    #[test]
    fn next_snoozed_tab_ascii_80x24() {
        let mut h = with_queue(IconSet::Ascii);
        h.press(KeyCode::Tab);
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// NEX-158: two tabs, with the PR list's tab keys; `Z` switches too.
    /// The header counts both and brackets the one on screen.
    #[test]
    fn tabs_switch_between_waiting_and_snoozed() {
        let mut h = with_queue(IconSet::Unicode);
        let waiting = "Handle Stripe webhook retries";
        let snoozed = "Document the new zsh prompt";
        let on = |h: &Harness| {
            let screen = h.screen(200, 24);
            let head = screen.lines().nth(1).unwrap_or_default().to_owned();
            match (screen.contains(waiting), screen.contains(snoozed)) {
                (true, false) => {
                    assert!(head.contains("[1 Waiting on me 6]  2 Snoozed 1"), "{head}");
                    1
                }
                (false, true) => {
                    assert!(head.contains("1 Waiting on me 6   [2 Snoozed 1]"), "{head}");
                    2
                }
                _ => panic!("{screen}"),
            }
        };
        assert_eq!(on(&h), 1);
        for (key, tab) in [
            (KeyCode::Tab, 2),
            (KeyCode::Tab, 1),
            (KeyCode::BackTab, 2),
            (KeyCode::Char('1'), 1),
            (KeyCode::Char('1'), 1),
            (KeyCode::Char('2'), 2),
            (KeyCode::Char('Z'), 1),
            (KeyCode::Char('Z'), 2),
        ] {
            h.press(key);
            assert_eq!(on(&h), tab, "{key:?}");
        }
    }

    /// `z` snoozes the chosen PR at its current state; in the snoozed list
    /// `z` wakes it. Enter opens; `r` syncs; a section change reads again.
    #[test]
    fn keys_snooze_wake_open_and_sync() {
        let mut h = with_queue(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('z'));
        let pr = queue()[4].clone();
        assert_eq!(
            commands_of(&mut h),
            [Command::Snooze {
                id: pr.id.clone(),
                fingerprint: Some(ngt_core::next::fingerprint(&pr)),
            }]
        );
        h.press(KeyCode::Char('Z'));
        h.press(KeyCode::Char('z'));
        assert_eq!(
            commands_of(&mut h),
            [Command::Snooze {
                id: queue()[5].id.clone(),
                fingerprint: None,
            }]
        );
        h.press(KeyCode::Char('Z'));
        h.press(KeyCode::Char('r'));
        assert_eq!(commands_of(&mut h), [Command::Next { sync: true }]);
        h.app.update(&Update::Section(normal()));
        assert_eq!(commands_of(&mut h), [Command::Next { sync: false }]);
        // Back in the queue, the cursor is on the PR chosen there before
        // the tab switch (NEX-257).
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[4].id.clone()));
    }

    /// A new answer keeps the cursor on the same PR.
    #[test]
    fn a_new_answer_keeps_the_chosen_pr() {
        let mut h = with_queue(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        let mut s = shown();
        s.queue.rows.remove(0);
        answered(&mut h, s, false, None);
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id(), Some(queue()[1].id.clone()));
    }
}

/// NEX-84: what `y` and `Y` did, in words: copied by a tool or tmux, or
/// only sent to the terminal, which never answers.
#[test]
fn a_copy_says_how_it_went() {
    use ngt_core::clip::Copied;
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    let mut said = |how| {
        h.app.update(&Update::Copied {
            text: "org/api-gateway#4812".into(),
            how,
        });
        h.screen(120, 30)
    };
    assert!(said(Copied::Tool("pbcopy".into())).contains("copied org/api-gateway#4812"));
    assert!(said(Copied::Tmux).contains("copied org/api-gateway#4812 to the tmux buffer"));
    assert!(
        said(Copied::Terminal).contains("sent org/api-gateway#4812 to the terminal's clipboard")
    );
    h.app.update(&Update::CopyFailed {
        message: "cannot copy org/api-gateway#4812: pbcopy failed".into(),
    });
    assert!(
        h.screen(120, 30)
            .contains("cannot copy org/api-gateway#4812: pbcopy failed")
    );
}

/// NEX-39: a PR's layer in a native stack: a tag in the list, a line in
/// the PR view that counts the layers below by state.
mod stacked {
    use super::*;
    use ngt_core::stack::{Layer, Layers, Place};

    fn place() -> Place {
        Place {
            number: 14457,
            size: 7,
            position: 3,
            base_ref: "trunk".into(),
        }
    }

    fn stacked(mut prs: Vec<PrSummary>) -> Vec<PrSummary> {
        prs[0].details.as_mut().unwrap().stack = Some(Some(place()));
        prs
    }

    fn harness(icons: IconSet) -> Harness {
        Harness::new(icons).with(SectionView {
            prs: stacked(queue()),
            ..normal()
        })
    }

    fn layer(position: u64, state: PrState, draft: bool) -> Layer {
        Layer {
            position,
            number: 14449 + position,
            state,
            draft,
        }
    }

    fn view(layers: Option<Vec<Layer>>) -> PrView {
        let mut view = with_detail(MIN);
        view.summary = stacked(queue()).remove(0);
        view.detail.as_mut().unwrap().stack_layers = layers.map(|layers| Layers {
            number: 14457,
            size: 7,
            layers,
        });
        view
    }

    fn opened(icons: IconSet, layers: Option<Vec<Layer>>) -> Harness {
        let mut h = harness(icons);
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(view(layers))));
        h
    }

    /// The PR's own layer holds its number: layers read for another
    /// order say nothing.
    fn below() -> Vec<Layer> {
        let mut here = layer(3, PrState::Open, false);
        here.number = 4812;
        vec![
            layer(2, PrState::Open, true),
            layer(1, PrState::Merged, false),
            here,
            layer(4, PrState::Open, false),
        ]
    }

    #[test]
    fn list_80x24() {
        insta::assert_snapshot!(harness(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn list_200x50() {
        insta::assert_snapshot!(harness(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn pr_view_80x24() {
        insta::assert_snapshot!(opened(IconSet::Unicode, Some(below())).screen(80, 24));
    }

    #[test]
    fn pr_view_200x50() {
        insta::assert_snapshot!(opened(IconSet::Unicode, Some(below())).screen(200, 50));
    }

    #[test]
    fn pr_view_ascii() {
        insta::assert_snapshot!(opened(IconSet::Ascii, Some(below())).screen(80, 24));
    }

    /// What was not read says so: layers below that a detail did not
    /// get, and a place no fetch read yet. Never "nothing below".
    #[test]
    fn what_is_not_read_is_unknown() {
        let screen = opened(IconSet::Unicode, None).screen(120, 30);
        assert!(
            screen.contains(
                "Stack   layer 3 of 7 in stack #14457 onto trunk · layers below not known"
            ),
            "{screen}"
        );
        let screen = opened(
            IconSet::Unicode,
            Some(vec![layer(1, PrState::Merged, false)]),
        )
        .screen(120, 30);
        assert!(
            screen.contains("layers below not known"),
            "a layer is missing: {screen}"
        );

        let mut h = harness(IconSet::Unicode);
        h.press(KeyCode::Enter);
        let mut v = view(None);
        v.summary.details.as_mut().unwrap().stack = None;
        h.app.update(&Update::Pr(Box::new(v)));
        let screen = h.screen(120, 30);
        // Never "not in a stack", and never "not read yet": on GitHub
        // Enterprise Server it is never read (NEX-193).
        assert!(screen.contains("Stack   not known"), "{screen}");
        assert!(!screen.contains("not read yet"), "{screen}");
        assert!(
            !harness(IconSet::Unicode)
                .screen(120, 30)
                .contains("[stack ?")
        );
    }
}

/// NEX-151: the review state from GitHub's decision and, with no
/// decision, from what reviewers said.
mod opinions {
    use super::*;
    use ngt_core::cache::Opinionated;
    use ngt_core::merge::{BaseRules, MergeFacts};
    use ngt_core::review::Opinions;

    fn said(approved: u64, changes_requested: u64) -> Option<Opinions> {
        Some(Opinions {
            approved,
            changes_requested,
            bots: None,
        })
    }

    /// A row with no decision from GitHub and these opinions.
    fn no_decision(number: u64, title: &str, opinions: Option<Opinions>) -> PrSummary {
        let mut p = pr(
            "org/api-gateway",
            number,
            title,
            Some("mkoenig"),
            HOUR,
            Some((Some(CiState::Success), None)),
        );
        p.details.as_mut().unwrap().opinions = opinions;
        p
    }

    fn states() -> SectionView {
        SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(MIN, None)),
            prs: vec![
                pr(
                    "org/api-gateway",
                    1,
                    "GitHub says approved",
                    Some("mkoenig"),
                    HOUR,
                    Some((Some(CiState::Success), Some(ReviewDecision::Approved))),
                ),
                no_decision(2, "Approved, no decision", said(1, 0)),
                no_decision(3, "Changes requested, no decision", said(1, 1)),
                no_decision(4, "Nobody said anything", said(0, 0)),
                no_decision(5, "Not read yet", None),
                // NEX-237: a bot's approval alone, no decision: not
                // "approved".
                no_decision(
                    6,
                    "Approved by a bot only, no decision",
                    Some(Opinions {
                        approved: 1,
                        changes_requested: 0,
                        bots: Some(ngt_core::review::Bots {
                            approved: 1,
                            changes_requested: 0,
                        }),
                    }),
                ),
                // NEX-248: GitHub says approved; who approved decides the
                // bot mark. Unknown kinds are not "bots alone".
                approved(7, "Approved by a bot alone", 0, Some(1)),
                approved(8, "Approved by a person and a bot", 1, Some(1)),
                approved(9, "Approved, kinds not known", 0, None),
            ],
        }
    }

    /// A row GitHub calls approved, with `people` approvals by users and
    /// `bots` by bots (`None`: kinds not known, one approval).
    fn approved(number: u64, title: &str, people: u64, bots: Option<u64>) -> PrSummary {
        let mut p = pr(
            "org/api-gateway",
            number,
            title,
            Some("mkoenig"),
            HOUR,
            Some((Some(CiState::Success), Some(ReviewDecision::Approved))),
        );
        p.details.as_mut().unwrap().opinions = Some(Opinions {
            approved: people + bots.unwrap_or(1),
            changes_requested: 0,
            bots: bots.map(|approved| ngt_core::review::Bots {
                approved,
                changes_requested: 0,
            }),
        });
        p
    }

    /// The review glyph and mark of each row, by PR number.
    fn glyphs(screen: &str) -> Vec<(u64, String)> {
        screen
            .lines()
            .filter_map(|l| {
                let l = l.trim_matches('"');
                let n = l
                    .split('#')
                    .nth(1)?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()?;
                let glyph: String = l.chars().skip(3).take(2).collect();
                Some((n, glyph.trim_end().to_owned()))
            })
            .collect()
    }

    #[test]
    fn list_review_states_80x24() {
        let screen = Harness::new(IconSet::Unicode).with(states()).screen(80, 24);
        let mut g = glyphs(&screen);
        g.sort();
        assert_eq!(
            g,
            [
                (1, "✓".to_owned()),
                (2, "☑".to_owned()),
                (3, "✗".to_owned()),
                (4, "-".to_owned()),
                (5, "?".to_owned()),
                (6, "-".to_owned()),
                (7, "✓ᵇ".to_owned()),
                (8, "✓".to_owned()),
                (9, "✓".to_owned()),
            ],
            "{screen}"
        );
        insta::assert_snapshot!(screen);
    }

    /// NEX-248: the bot mark has its own colour; the ✓ keeps GitHub's.
    #[test]
    fn list_bot_mark_painted() {
        let h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(states());
        let painted = super::diff_view::painted(&h, 80, 13);
        let lines: Vec<&str> = painted.lines().collect();
        let row = lines.iter().position(|l| l.contains("#7")).unwrap();
        let colours: Vec<char> = lines[row + 1].chars().collect();
        assert_eq!((colours[3], colours[4]), ('g', 'm'), "{painted}");
        insta::assert_snapshot!(painted);
    }

    #[test]
    fn list_review_states_200x50() {
        insta::assert_snapshot!(
            Harness::new(IconSet::Unicode)
                .with(states())
                .screen(200, 50)
        );
    }

    #[test]
    fn list_review_states_ascii_80x24() {
        let screen = Harness::new(IconSet::Ascii).with(states()).screen(80, 24);
        let mut g = glyphs(&screen);
        g.sort();
        assert_eq!(g[1], (2, "a".to_owned()), "{screen}");
        assert_eq!(
            g[6..],
            [
                (7, "+b".to_owned()),
                (8, "+".to_owned()),
                (9, "+".to_owned())
            ],
            "{screen}"
        );
        insta::assert_snapshot!(screen);
    }

    fn review(who: &str, state: &str, ago: i64, body: Option<&str>) -> ReviewRecord {
        ReviewRecord {
            author_login: Some(who.into()),
            author_kind: ngt_proto::AuthorKind::User,
            state: state.into(),
            submitted_at_ms: Some(NOW - ago),
            body: body.map(str::to_owned),
        }
    }

    /// cli/cli#14475's shape: an approval with a text, then a reply in a
    /// thread; GitHub gives no decision.
    fn approved_then_commented(rules: Option<BaseRules>) -> PrView {
        let mut v = with_detail(MIN);
        let row = v.summary.details.as_mut().unwrap();
        row.review_decision = None;
        row.opinions = said(1, 0);
        let d = v.detail.as_mut().unwrap();
        d.reviews = vec![
            review("williammartin", "COMMENTED", 10 * MIN, None),
            review("copilot-reviewer", "COMMENTED", 2 * DAY, None),
        ];
        d.opinions = Some(Opinionated {
            reviews: vec![review(
                "williammartin",
                "APPROVED",
                5 * HOUR,
                Some(
                    "Lots of thoughts and potential changes.\n\nI created a PR stacked on this.\n\
                     red\none\ntwo\nthree\nfour",
                ),
            )],
            total: 1,
        });
        d.merge = rules.map(|r| MergeFacts {
            state: Some("CLEAN".into()),
            mergeable: Some("MERGEABLE".into()),
            queue: None,
            rules: Some(r),
            below: None,
        });
        v.detail.as_mut().unwrap().requested_reviewers.clear();
        v.detail.as_mut().unwrap().requested_total = 0;
        v
    }

    fn rules(required_approvals: Option<u32>, complete: bool) -> BaseRules {
        BaseRules {
            required_approvals,
            complete,
            ..BaseRules::default()
        }
    }

    /// The Review line, and the line under it with people and bots
    /// apart when there is one (NEX-263), after ` | `.
    fn review_line(v: PrView) -> String {
        // One column: the facts column would wrap the longer lines.
        let screen = opened_with(v).screen(150, 50);
        let lines: Vec<&str> = screen.lines().map(|l| l.trim_matches([' ', '"'])).collect();
        let at = lines
            .iter()
            .position(|l| l.starts_with("Review "))
            .unwrap_or_else(|| panic!("no Review line in\n{screen}"));
        match lines.get(at + 1) {
            Some(next) if next.starts_with("people ") || next.starts_with("bots ") => {
                format!("{} | {next}", lines[at])
            }
            _ => lines[at].to_owned(),
        }
    }

    #[test]
    fn detail_approved_without_a_decision_80x24() {
        insta::assert_snapshot!(opened_with(approved_then_commented(None)).screen(80, 24));
    }

    #[test]
    fn detail_approved_without_a_decision_200x50() {
        let screen = opened_with(approved_then_commented(None)).screen(200, 50);
        // Bug B: a reply after an approval does not replace it.
        assert!(
            screen.contains("✓ williammartin     approved   5h ago"),
            "{screen}"
        );
        assert!(
            screen.contains("- copilot-reviewer  commented  2d ago"),
            "{screen}"
        );
        // The approval's text, cleaned, cut after five lines, under its
        // reviewer's row (NEX-294).
        let rows = facts_column(&screen);
        let at = rows
            .iter()
            .position(|l| l.contains("✓ williammartin"))
            .unwrap();
        assert_eq!(
            rows[at + 1],
            "     Lots of thoughts and potential changes.",
            "{screen}"
        );
        assert!(screen.contains("     red"), "{screen}");
        assert!(screen.contains("+2 lines"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn detail_approved_without_a_decision_ascii() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app
            .update(&Update::Pr(Box::new(approved_then_commented(None))));
        insta::assert_snapshot!(h.screen(80, 40));
    }

    /// Bug A, and item 3: "not required" only when the base's rules were
    /// read whole and ask for no approval; never "no review required"
    /// when they are unknown or ask for one.
    #[test]
    fn not_required_only_when_the_rules_say_so() {
        let line = |r| review_line(approved_then_commented(r));
        assert_eq!(
            line(None),
            "Review  ☑ approved by williammartin; GitHub gives no decision (as of 2m ago)"
        );
        assert_eq!(
            line(Some(rules(None, true))),
            "Review  ☑ approved by williammartin (not required) (as of 2m ago)"
        );
        // hashgraph-online/hol-guard#3537: a ruleset asks for 1.
        assert!(line(Some(rules(Some(1), true))).contains("; GitHub gives no decision"));
        assert!(line(Some(rules(None, false))).contains("; GitHub gives no decision"));

        let nobody = |r| {
            let mut v = approved_then_commented(r);
            v.summary.details.as_mut().unwrap().opinions = said(0, 0);
            v.detail.as_mut().unwrap().opinions = Some(Opinionated {
                reviews: vec![],
                total: 0,
            });
            review_line(v)
        };
        assert!(nobody(None).starts_with("Review  - no decision from GitHub"));
        assert!(
            nobody(Some(rules(Some(1), true))).starts_with("Review  - no decision from GitHub")
        );
        assert!(nobody(Some(rules(None, true))).starts_with("Review  - no review required"));

        // A merged PR's base may have changed since: no claim.
        let mut v = approved_then_commented(Some(rules(None, true)));
        v.summary.state = PrState::Merged;
        assert!(review_line(v).contains("; GitHub gives no decision"));

        // A change request shows, with the approvals; names come from the
        // detail only when it counts the same.
        let mut v = approved_then_commented(None);
        v.summary.details.as_mut().unwrap().opinions = said(2, 1);
        v.detail.as_mut().unwrap().opinions = Some(Opinionated {
            reviews: vec![
                review("lena-s", "CHANGES_REQUESTED", HOUR, Some("")),
                review("williammartin", "APPROVED", HOUR, None),
            ],
            total: 2,
        });
        assert_eq!(
            review_line(v),
            "Review  ✗ changes requested by lena-s, approved by 2 reviewers; GitHub gives no decision (as of 2m ago)"
        );

        // Not read yet: unknown, never "no review required".
        let mut v = approved_then_commented(Some(rules(None, true)));
        v.summary.details.as_mut().unwrap().opinions = None;
        assert_eq!(
            review_line(v),
            "Review  ? not known (the host's answer did not say)"
        );
    }
    /// kyverno/kyverno#18298's shape (NEX-237): Copilot code review
    /// approved, no person did, and GitHub says approved. The decision
    /// stays GitHub's; the line says who approved.
    fn copilot_approved() -> PrView {
        let mut v = with_detail(MIN);
        let row = v.summary.details.as_mut().unwrap();
        row.review_decision = Some(ReviewDecision::Approved);
        row.opinions = Some(Opinions {
            approved: 1,
            changes_requested: 0,
            bots: Some(ngt_core::review::Bots {
                approved: 1,
                changes_requested: 0,
            }),
        });
        let mut copilot = review("copilot-pull-request-reviewer", "APPROVED", HOUR, Some(""));
        copilot.author_kind = ngt_proto::AuthorKind::Bot;
        let d = v.detail.as_mut().unwrap();
        d.reviews = vec![copilot.clone()];
        d.opinions = Some(Opinionated {
            reviews: vec![copilot],
            total: 1,
        });
        d.requested_reviewers.clear();
        d.requested_total = 0;
        v
    }

    #[test]
    fn detail_approved_by_a_bot_only_80x24() {
        insta::assert_snapshot!(opened_with(copilot_approved()).screen(80, 24));
    }

    #[test]
    fn detail_approved_by_a_bot_only_200x50() {
        let screen = opened_with(copilot_approved()).screen(200, 50);
        assert!(
            screen.contains("✓ (copilot-pull-request-reviewer)  approved  1h ago"),
            "{screen}"
        );
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn detail_approved_by_a_bot_only_ascii() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(copilot_approved())));
        insta::assert_snapshot!(h.screen(80, 40));
    }

    /// NEX-237: the review line counts people and bots apart when a bot
    /// gave an opinion; with none, or with kinds not known, it is as
    /// before.
    #[test]
    fn the_review_line_counts_bots_apart() {
        assert_eq!(
            review_line(copilot_approved()),
            "Review  ✓ approved (as of 2m ago) | bots ✓ · approvals: 0 people, 1 bot"
        );
        let mut v = copilot_approved();
        let row = v.summary.details.as_mut().unwrap();
        row.review_decision = None;
        row.opinions = Some(Opinions {
            approved: 2,
            changes_requested: 1,
            bots: Some(ngt_core::review::Bots {
                approved: 1,
                changes_requested: 1,
            }),
        });
        let d = v.detail.as_mut().unwrap().opinions.as_mut().unwrap();
        let mut rabbit = review("coderabbitai", "CHANGES_REQUESTED", HOUR, None);
        rabbit.author_kind = ngt_proto::AuthorKind::Bot;
        d.reviews.push(review("lena-s", "APPROVED", HOUR, None));
        d.reviews.push(rabbit);
        d.total = 3;
        // One column: the facts column would wrap the line (NEX-294).
        let wide = opened_with(v).screen(159, 50);
        let lines: Vec<&str> = wide.lines().map(|l| l.trim_matches([' ', '"'])).collect();
        let at = lines.iter().position(|l| l.starts_with("Review ")).unwrap();
        assert_eq!(
            lines[at],
            "Review  ✗ changes requested by (coderabbitai), approved by \
             (copilot-pull-request-reviewer), lena-s; GitHub gives no decision \
             (as of 2m ago)"
        );
        // NEX-263: each opinion as a glyph, people and bots apart, and the
        // counts in words.
        assert_eq!(
            lines[at + 1],
            "people ✓   bots ✓ ✗ · approvals: 1 person, 1 bot · change requests: 0 people, 1 bot"
        );
        // No decision from GitHub: a bot's approval alone is not
        // "approved" (NEX-237), so no approved glyph.
        let mut v = copilot_approved();
        v.summary.details.as_mut().unwrap().review_decision = None;
        assert_eq!(
            review_line(v),
            "Review  - approved by (copilot-pull-request-reviewer); GitHub gives no decision \
             (as of 2m ago) | bots ✓ · approvals: 0 people, 1 bot"
        );
        // Kinds not known: no split, never "0 bots".
        let mut v = copilot_approved();
        v.summary.details.as_mut().unwrap().opinions = said(1, 0);
        assert_eq!(review_line(v), "Review  ✓ approved (as of 2m ago)");
    }
}

/// NEX-160: the size and the conflicts with the base, in the list and the
/// PR view. Only a conflict gets a mark; still checking or not read is
/// `?`, never "no conflicts".
mod size_and_conflicts {
    use super::*;
    use ngt_core::cache::Size;
    use ngt_core::merge::MergeFacts;
    use ngt_proto::Mergeable;

    fn shaped(
        repo: &str,
        number: u64,
        title: &str,
        size: Option<(u64, u64, u64)>,
        mergeable: Option<Mergeable>,
    ) -> PrSummary {
        let mut p = pr(
            repo,
            number,
            title,
            Some("mkoenig"),
            HOUR,
            Some((Some(CiState::Success), Some(ReviewDecision::ReviewRequired))),
        );
        let d = p.details.as_mut().unwrap();
        d.base_ref = Some("main".into());
        d.size = size.map(|(additions, deletions, changed_files)| Size {
            additions,
            deletions,
            changed_files,
        });
        d.mergeable = mergeable.map(|m| (m, NOW - 2 * MIN));
        p
    }

    fn rows(other_repo: &str) -> SectionView {
        let mut merged = shaped(
            "org/api-gateway",
            5,
            "Merged with a stale conflict",
            Some((7, 7, 2)),
            Some(Mergeable::Conflicting),
        );
        merged.state = PrState::Merged;
        SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(MIN, None)),
            prs: vec![
                shaped(
                    "org/api-gateway",
                    1,
                    "Conflicts with main",
                    Some((1_299, 340, 8)),
                    Some(Mergeable::Conflicting),
                ),
                shaped(
                    "org/api-gateway",
                    2,
                    "No conflicts",
                    Some((12, 3, 1)),
                    Some(Mergeable::Mergeable),
                ),
                shaped(
                    "org/api-gateway",
                    3,
                    "GitHub still checks",
                    Some((150_000, 20_000, 300)),
                    Some(Mergeable::Unknown),
                ),
                shaped(other_repo, 4, "Not read for this head", None, None),
                merged,
            ],
        }
    }

    /// The conflict column of each row at 140 columns and wider, by PR
    /// number: the cell after the CI and review glyphs.
    fn marks(screen: &str) -> Vec<(u64, String)> {
        screen
            .lines()
            .filter_map(|l| {
                let l = l.trim_matches('"');
                let n = l
                    .split('#')
                    .nth(1)?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()?;
                // After the review column's two cells (NEX-248).
                Some((n, l.chars().nth(6)?.to_string()))
            })
            .collect()
    }

    #[test]
    fn list_80x24() {
        let screen = Harness::new(IconSet::Unicode)
            .with(rows("org/api-gateway"))
            .screen(80, 24);
        // One repo on screen: no repo column; the header names it.
        assert!(screen.contains("# TITLE in org/api-gateway"), "{screen}");
        assert!(!screen.contains("REPO"), "{screen}");
        // Only an open PR that conflicts is tagged.
        assert_eq!(screen.matches("[conflict]").count(), 1, "{screen}");
        assert!(
            screen.contains("#1 [conflict] Conflicts with main"),
            "{screen}"
        );
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn list_of_two_repos_keeps_the_repo_80x24() {
        let screen = Harness::new(IconSet::Unicode)
            .with(rows("org/web-app"))
            .screen(80, 24);
        assert!(screen.contains("REPO"), "{screen}");
        assert!(!screen.contains("TITLE in"), "{screen}");
    }

    #[test]
    fn list_200x50() {
        let screen = Harness::new(IconSet::Unicode)
            .no_preview()
            .with(rows("org/web-app"))
            .screen(200, 50);
        let mut m = marks(&screen);
        m.sort();
        assert_eq!(
            m,
            [
                (1, "↯".to_owned()),
                (2, " ".to_owned()),
                (3, "?".to_owned()),
                (4, "?".to_owned()),
                (5, " ".to_owned()),
            ],
            "{screen}"
        );
        assert!(screen.contains("+1.2k  −340     8"), "{screen}");
        assert!(screen.contains(" +150k  −20k   300"), "{screen}");
        assert!(!screen.contains("[conflict]"), "the column says it");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn list_ascii_160x24() {
        let screen = Harness::new(IconSet::Ascii)
            .with(rows("org/web-app"))
            .screen(160, 24);
        let mut m = marks(&screen);
        m.sort();
        assert_eq!(m[0], (1, "X".to_owned()), "{screen}");
        assert!(screen.contains("+1.2k  -340"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    /// The first PR of the queue, with this size and `mergeable`.
    fn view(size: Option<(u64, u64, u64)>, mergeable: Option<Mergeable>) -> PrView {
        let mut v = with_detail(MIN);
        let shaped = shaped("org/api-gateway", 4812, "", size, mergeable);
        let d = v.summary.details.as_mut().unwrap();
        d.base_ref = Some("main".into());
        d.size = shaped.details.as_ref().unwrap().size;
        d.mergeable = shaped.details.as_ref().unwrap().mergeable;
        v
    }

    fn line(screen: &str, start: &str) -> String {
        columns_apart(screen)
            .lines()
            .map(|l| l.trim_matches('"').trim_end())
            .find(|l| l.starts_with(start))
            .unwrap_or_else(|| panic!("no line {start:?} in\n{screen}"))
            .to_owned()
    }

    #[test]
    fn pr_view_conflicting_80x24() {
        let screen =
            opened_with(view(Some((1_299, 340, 8)), Some(Mergeable::Conflicting))).screen(80, 24);
        assert_eq!(line(&screen, " Size"), " Size    +1299 −340 in 8 files");
        assert_eq!(
            line(&screen, " Base"),
            " Base    ↯ conflicts with main (as of 2m ago)"
        );
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn pr_view_mergeable_200x50() {
        let screen =
            opened_with(view(Some((12, 3, 1)), Some(Mergeable::Mergeable))).screen(200, 50);
        assert_eq!(line(&screen, " Size"), " Size    +12 −3 in 1 file");
        assert_eq!(
            line(&screen, " Base"),
            " Base    ✓ no conflicts with main (as of 2m ago)"
        );
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn pr_view_still_checking_ascii() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(view(
            Some((12, 3, 1)),
            Some(Mergeable::Unknown),
        ))));
        let screen = h.screen(80, 24);
        assert_eq!(line(&screen, " Size"), " Size    +12 -3 in 1 file");
        assert_eq!(
            line(&screen, " Base"),
            " Base    ? GitHub is still checking for conflicts (as of 2m ago)"
        );
        insta::assert_snapshot!(screen);
    }

    /// A detail read for an older head said CONFLICTING; the row has no
    /// answer for its head: unknown, never the old answer, never clean.
    #[test]
    fn an_answer_for_an_old_head_is_unknown() {
        let mut v = view(None, None);
        let d = v.detail.as_mut().unwrap();
        d.head_sha = Some("old".into());
        d.merge = Some(MergeFacts {
            state: Some("DIRTY".into()),
            mergeable: Some("CONFLICTING".into()),
            ..MergeFacts::default()
        });
        let screen = opened_with(v).screen(80, 24);
        assert_eq!(
            line(&screen, " Base"),
            " Base    ? not known (not read for this head yet)"
        );
        assert_eq!(
            line(&screen, " Size"),
            " Size    ? not known (not read for this head yet)"
        );
    }

    /// A detail for this head, from before NEX-160 stored `mergeable` in
    /// the row, still counts; the row's own answer is newer and wins.
    #[test]
    fn the_row_answer_wins_over_an_older_detail() {
        let mut v = view(None, Some(Mergeable::Mergeable));
        let d = v.detail.as_mut().unwrap();
        d.head_sha = Some("abc".into());
        d.merge = Some(MergeFacts {
            state: Some("BLOCKED".into()),
            mergeable: Some("CONFLICTING".into()),
            ..MergeFacts::default()
        });
        let screen = opened_with(v.clone()).screen(200, 50);
        assert!(line(&screen, " Base").contains("no conflicts with main"));
        assert!(!line(&screen, " Merge").contains("conflicts"), "{screen}");
        v.summary.details.as_mut().unwrap().mergeable = None;
        let screen = opened_with(v).screen(200, 50);
        assert!(line(&screen, " Base").contains("↯ conflicts with main"));
        assert!(line(&screen, " Merge").contains("conflicts"), "{screen}");
    }
}

/// NEX-158: top-level views (activity, landed, `:next`, `:ci`, search)
/// replace the stack above the list; PR, checks, diff and log push.
mod navigation {
    use super::*;

    fn header(h: &Harness) -> String {
        h.screen(200, 50)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    fn bar(h: &mut Harness, line: &str) {
        h.press(KeyCode::Char(':'));
        type_text(h, line);
        h.press(KeyCode::Enter);
    }

    /// `:landed` from a PR view: the breadcrumb starts with landed, the
    /// PR's refresh stops, Esc goes back to the list and `]` returns.
    #[test]
    fn landed_from_a_pr_view_starts_the_breadcrumb() {
        let mut h = opened();
        let _ = commands_of(&mut h);
        bar(&mut h, "landed");
        assert_eq!(h.app.depth(), 2);
        let head = header(&h);
        assert!(head.contains("· landed "), "{head}");
        assert!(!head.contains('›'), "one part: {head}");
        assert!(commands_of(&mut h).contains(&Command::Close));
        h.press(KeyCode::Esc);
        assert_eq!(h.app.depth(), 1);
        h.press(KeyCode::Char(']'));
        assert!(header(&h).contains("· landed "));
    }

    /// The view on top opened again is read again, not added; one lower
    /// on the stack is gone back to. Drill-downs still push.
    #[test]
    fn no_top_level_view_is_open_twice() {
        let mut h = landed_view::opened(IconSet::Unicode);
        let depth = h.app.depth();
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('L'));
        assert_eq!(h.app.depth(), depth);
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Landed(_)))
        );
        // Enter on a commit opens its PR on top (a drill-down).
        h.press(KeyCode::Enter);
        let found = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Find(t) => Some(t),
                _ => None,
            })
            .expect("a find");
        h.app.update(&Update::Found {
            target: found,
            pr: Box::new(queue()[0].clone()),
        });
        assert_eq!(h.app.depth(), depth + 1);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('L'));
        assert_eq!(h.app.depth(), depth, "back to landed");
        let asked = commands_of(&mut h);
        assert!(asked.contains(&Command::Close), "{asked:?}");
        assert!(asked.iter().any(|c| matches!(c, Command::Landed(_))));
        assert!(h.screen(200, 50).contains("Fix the lock in refresh"));
        // Another top-level view replaces it.
        bar(&mut h, "next");
        assert_eq!(h.app.depth(), depth);
        bar(&mut h, "next");
        assert_eq!(h.app.depth(), depth);
        bar(&mut h, "ci");
        assert_eq!(h.app.depth(), depth);
        let head = header(&h);
        assert!(head.contains("· ci "), "{head}");
    }

    /// NEX-278 (H1): `-` right after a top-level view brings back the
    /// views it replaced, and the PR reads again; `-` `-` switches
    /// between the two.
    #[test]
    fn dash_after_a_top_level_view_brings_back_the_views_it_left() {
        let mut h = opened();
        let pr = h.opened_id().expect("opened");
        h.press(KeyCode::Char('d'));
        assert_eq!(h.app.depth(), 3);
        h.press(KeyCode::Char('A'));
        assert_eq!(h.app.depth(), 2);
        let head = header(&h);
        assert!(head.contains("· activity"), "{head}");
        // `A` again only reads again.
        h.press(KeyCode::Char('A'));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('-'));
        assert_eq!(h.app.depth(), 3, "the PR and its diff");
        let asked = commands_of(&mut h);
        assert!(asked.contains(&Command::Open(pr)), "{asked:?}");
        assert!(!header(&h).contains("· activity"), "{}", header(&h));
        h.press(KeyCode::Char('-'));
        assert_eq!(h.app.depth(), 2);
        assert!(header(&h).contains("· activity"), "{}", header(&h));
        h.press(KeyCode::Char('-'));
        assert_eq!(h.app.depth(), 3);
        // A move inside the views makes `-` the last two views again.
        h.press(KeyCode::Esc);
        assert_eq!(h.app.depth(), 2);
        h.press(KeyCode::Char('-'));
        assert_eq!(h.app.depth(), 3, "forward to the diff");
    }

    /// NEX-278 (H1): a top-level view opened again comes back as the
    /// user left it: landed's tab and row, and activity's row.
    #[test]
    fn a_top_level_view_opened_again_keeps_its_place() {
        let mut h = super::landed_view::opened(IconSet::Unicode);
        h.press(KeyCode::Char('2'));
        h.press(KeyCode::Down);
        let landed = h.screen(200, 50);
        h.press(KeyCode::Char('A'));
        h.app
            .update(&Update::Activity(Box::new(super::activity_view::feed())));
        h.press(KeyCode::Down);
        h.press(KeyCode::Down);
        let activity = h.screen(200, 50);
        bar(&mut h, "next");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('L'));
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Landed(_))),
            "it reads again"
        );
        assert_eq!(h.screen(200, 50), landed);
        h.press(KeyCode::Char('A'));
        assert_eq!(h.screen(200, 50), activity);
        // Esc to the list, then `A`: the same view.
        h.press(KeyCode::Esc);
        assert_eq!(h.app.depth(), 1);
        h.press(KeyCode::Char('A'));
        assert_eq!(h.screen(200, 50), activity);
    }

    /// NEX-278 (H1): after `m` widened the feed, `A` still finds the view,
    /// and it reads its wider window again.
    #[test]
    fn a_feed_widened_by_m_is_found_again() {
        let mut h = super::activity_view::opened(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('m'));
        let wider = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Activity { filter, .. } => Some(filter),
                _ => None,
            })
            .expect("m reads more");
        assert_ne!(wider, ngt_core::events::Filter::default());
        h.press(KeyCode::Char('L'));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('A'));
        let asked: Vec<_> = commands_of(&mut h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Activity { filter, .. } => Some(filter),
                _ => None,
            })
            .collect();
        assert_eq!(asked, [wider]);
    }

    /// NEX-278: a diff opened from the list keeps its PR fresh when `-`
    /// `-` brings it back, as `d` did.
    #[test]
    fn a_diff_back_from_the_list_reads_its_pr_again() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('d'));
        let pr = h.opened_id().expect("d opens the PR");
        assert_eq!(h.app.depth(), 2);
        h.press(KeyCode::Char('-'));
        assert_eq!(h.app.depth(), 1);
        assert!(commands_of(&mut h).contains(&Command::Close));
        h.press(KeyCode::Char('-'));
        assert_eq!(h.app.depth(), 2);
        assert_eq!(h.opened_id(), Some(pr));
    }
}

/// NEX-246: a picker or menu opened again starts on the row it last had
/// chosen, found by its key; when that item is gone, on the nearest row.
/// The typed text does not come back.
mod reopen {
    use super::*;
    use ngt_core::diff::rows::DiffRows;
    use ngt_core::review::{Reviewer, WriteKind};

    /// The text of each run of reverse-video cells: the chosen rows.
    fn chosen(h: &Harness) -> Vec<String> {
        let (w, rows) = (120u16, 40u16);
        let drawn = h.drawn(w, rows);
        let buf = drawn.buffer();
        let mut runs = Vec::new();
        for y in 0..rows {
            let mut run = String::new();
            for x in 0..w {
                let cell = &buf[(x, y)];
                if cell.modifier.contains(ratatui::style::Modifier::REVERSED) {
                    run.push_str(cell.symbol());
                } else if !run.is_empty() {
                    runs.push(std::mem::take(&mut run));
                }
            }
            if !run.is_empty() {
                runs.push(run);
            }
        }
        runs
    }

    fn is_chosen(h: &Harness, text: &str) -> bool {
        chosen(h).iter().any(|r| r.contains(text))
    }

    /// A chosen row that says only `word`: a menu's row, not a longer
    /// line that holds the word.
    /// A popup's chosen row starts with the cursor (NEX-259).
    fn chosen_row(h: &Harness, word: &str) -> bool {
        chosen(h)
            .iter()
            .any(|r| r.trim().trim_start_matches('›').trim() == word)
    }

    /// The diff of the list's PR number `row` (from 0), with `files`.
    fn diff_of_row(h: &mut Harness, row: usize, files: Vec<ngt_core::diff::FileDiff>) {
        let _ = commands_of(h);
        h.press(KeyCode::Char('d'));
        let id = commands_of(h)
            .into_iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id),
                _ => None,
            })
            .expect("d asks for the diff");
        assert_eq!(id, queue()[row].id);
        answer_diff(h, id, files);
    }

    fn answer_diff(h: &mut Harness, id: PrId, files: Vec<ngt_core::diff::FileDiff>) {
        let mut diff = diff_view::sample();
        diff.files_total = files.len() as u64;
        diff.files = files;
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(DiffRows::new(diff)),
            current: true,
        });
    }

    /// NEX-270: the `f` value picker of activity reopens on the value
    /// chosen before, also in an activity view opened again; another
    /// account starts on the first value.
    #[test]
    fn the_value_picker_reopens_on_its_value_in_a_view_opened_again() {
        let mut h = activity_view::opened(IconSet::Unicode);
        h.press(KeyCode::Char('f'));
        // It starts on the first value, not on lena-s.
        assert!(!is_chosen(&h, "lena-s"), "{:?}", chosen(&h));
        type_text(&mut h, "lena");
        h.press(KeyCode::Enter);
        // Clear the filter it wrote, then leave the view.
        h.press(KeyCode::Esc);
        h.press(KeyCode::Esc);
        assert_eq!(h.app.depth(), 1);
        h.press(KeyCode::Char('A'));
        h.app
            .update(&Update::Activity(Box::new(activity_view::feed())));
        h.press(KeyCode::Char('f'));
        assert!(is_chosen(&h, "lena-s"), "{:?}", chosen(&h));
    }

    /// The founder's case, in the files pane (NEX-298): Tab, up to a file,
    /// back; Tab again starts on that file, also in the diff of the same
    /// PR opened again. The diff of another PR starts on the file in view.
    #[test]
    fn the_files_pane_reopens_on_its_file() {
        let files = diff_view::sample().files;
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        diff_of_row(&mut h, 0, files.clone());
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "session.rs"), "{:?}", chosen(&h));
        h.press(KeyCode::Up);
        h.press(KeyCode::Up);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "big.json"), "{:?}", chosen(&h));
        // A typed choice: the file comes back, its text does not.
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "lock");
        h.press(KeyCode::Enter);
        h.press(KeyCode::Tab);
        let screen = h.screen(120, 40);
        assert!(screen.contains("session.rs"), "unfiltered: {screen}");
        assert!(is_chosen(&h, "lock.rs"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);

        // Leave the diff, and open the same PR's diff again.
        h.press(KeyCode::Esc);
        assert_eq!(h.app.depth(), 1);
        diff_of_row(&mut h, 0, files.clone());
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "lock.rs"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);

        // A new push removed the file: the row in its place.
        let mut fewer = files.clone();
        fewer.retain(|f| f.path != "src/lock.rs");
        answer_diff(&mut h, queue()[0].id.clone(), fewer);
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "session.rs"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);

        // Another PR's diff starts on the file in view.
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('j'));
        diff_of_row(&mut h, 1, files);
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "session.rs"), "{:?}", chosen(&h));
    }

    /// The founder's flow from the PR view: Enter on a file in the pane
    /// (the diff jumps there), Tab again; then Esc to the PR view, `d` for
    /// the same diff, Tab: the cursor is on that file.
    #[test]
    fn the_files_pane_reopens_from_the_pr_view() {
        let mut h = diff_view::diff_open(IconSet::Unicode);
        h.press(KeyCode::Tab);
        h.press(KeyCode::Up);
        assert!(is_chosen(&h, "lock.rs"), "{:?}", chosen(&h));
        h.press(KeyCode::Enter);
        assert!(!h.screen(120, 40).contains("FILES"), "closed");
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "lock.rs"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Esc);
        assert_eq!(h.app.view_name(), "Pull request");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('d'));
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id),
                _ => None,
            })
            .expect("d asks for the diff");
        answer_diff(&mut h, id, diff_view::sample().files);
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "lock.rs"), "{:?}", chosen(&h));
    }

    /// NEX-298: a view that replaces the diff while the pane has the keys
    /// keeps the row, as Tab would.
    #[test]
    fn the_files_pane_keeps_its_row_when_another_view_replaces_the_diff() {
        let files = diff_view::sample().files;
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        diff_of_row(&mut h, 0, files.clone());
        h.press(KeyCode::Tab);
        h.press(KeyCode::Up);
        h.press(KeyCode::Up);
        h.press(KeyCode::Char('A'));
        h.press(KeyCode::Esc);
        assert_eq!(h.app.depth(), 1);
        diff_of_row(&mut h, 0, files);
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "big.json"), "{:?}", chosen(&h));
    }

    /// NEX-298: `f`, no match, Esc chooses nothing: the pane opens where
    /// it did, not on the first row.
    #[test]
    fn a_filter_with_no_match_leaves_no_memory() {
        let mut h = diff_view::diff_open(IconSet::Unicode);
        h.press(KeyCode::Char('f'));
        type_text(&mut h, "zzzz");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "session.rs"), "{:?}", chosen(&h));
    }

    /// The PR with its head at the diff's, its first thread changed.
    fn pr(change: impl Fn(&mut ThreadRecord)) -> PrView {
        let mut v = with_detail(MIN);
        v.summary.details.as_mut().unwrap().head_sha = Some(diff_view::sample().head_oid);
        change(&mut v.detail.as_mut().unwrap().threads[0]);
        v
    }

    /// The diff's `a` menu opens on the write it last had chosen on the
    /// thread. When the thread no longer offers it, on reply: never the
    /// write in its place (unresolve after a resolve).
    #[test]
    fn the_thread_menu_reopens_on_its_write() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(pr(|_| {}))));
        diff_of_row(&mut h, 0, diff_view::sample().files);
        let _ = h.screen(80, 24);
        h.press(KeyCode::Char('a'));
        assert!(chosen_row(&h, "reply"), "{:?}", chosen(&h));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('a'));
        assert!(chosen_row(&h, "resolve"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        // Resolved on GitHub: unresolve is in resolve's place, but the
        // menu opens on reply.
        h.app.update(&Update::Pr(Box::new(pr(|th| {
            th.is_resolved = true;
            th.viewer_can_resolve = Some(false);
            th.viewer_can_unresolve = Some(true);
        }))));
        h.press(KeyCode::Char('a'));
        assert!(chosen_row(&h, "reply"), "{:?}", chosen(&h));
    }

    /// The list's `f` opens on the facet it last had chosen; the typed
    /// text does not come back; a facet gone after a sync gives the
    /// nearest row.
    #[test]
    fn facets_reopen_on_their_word() {
        let mut h = facets("");
        let first = chosen(&h);
        for _ in 0..3 {
            h.press(KeyCode::Down);
        }
        let moved = chosen(&h);
        assert_ne!(moved, first);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('f'));
        assert_eq!(chosen(&h), moved);
        h.press(KeyCode::Esc);

        let mut h = facets("dependencies");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('f'));
        let screen = h.screen(120, 40);
        assert!(screen.contains("org  7"), "unfiltered: {screen}");
        assert!(is_chosen(&h, "dependencies  1"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);

        // The last facet chosen; a sync leaves fewer: the last again.
        let one = || {
            let mut view = normal();
            view.prs.truncate(1);
            view
        };
        let mut h = facets("");
        for _ in 0..40 {
            h.press(KeyCode::Down);
        }
        h.press(KeyCode::Esc);
        h.app.update(&Update::Section(one()));
        h.press(KeyCode::Char('f'));
        let mut last = Harness::new(IconSet::Unicode).with(one());
        last.press(KeyCode::Char('f'));
        for _ in 0..40 {
            last.press(KeyCode::Down);
        }
        assert_eq!(chosen(&h), chosen(&last));
    }

    /// The PR view's outline opens on the thread it last had chosen.
    #[test]
    fn the_outline_reopens_on_its_thread() {
        let mut h = opened_with(readable_pr::rich());
        h.press(KeyCode::Char('t'));
        h.press(KeyCode::Down);
        h.press(KeyCode::Down);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('t'));
        assert!(is_chosen(&h, "src/lock.rs:2 · jdoe"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        // The thread is gone: the row in its place.
        let mut fewer = readable_pr::rich();
        fewer
            .detail
            .as_mut()
            .unwrap()
            .threads
            .retain(|th| th.node_id != "T_4");
        h.app.update(&Update::Pr(Box::new(fewer)));
        h.press(KeyCode::Char('t'));
        assert!(is_chosen(&h, "src/client.rs:12"), "{:?}", chosen(&h));
        // A typed choice: the thread comes back, the text does not.
        type_text(&mut h, "old");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('t'));
        assert!(h.screen(120, 40).contains("src/session.rs:84"));
        assert!(is_chosen(&h, "src/old.rs:7"), "{:?}", chosen(&h));
    }

    /// `c` in `:xray pr` opens on the version it last had chosen from
    /// the same version; from another version, where it always did (the
    /// version before), even when the kept one is offered there.
    #[test]
    fn the_version_picker_reopens_on_its_version() {
        let mut h = xray_view::compare::picker(IconSet::Unicode);
        assert!(is_chosen(&h, "v2 "), "{:?}", chosen(&h));
        h.press(KeyCode::Char('k'));
        assert!(is_chosen(&h, "v1 "), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('c'));
        assert!(is_chosen(&h, "v1 "), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);

        // From v1: the group after v2 chosen, closed.
        let mut h = xray_view::versioned_tree(IconSet::Unicode);
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('c'));
        assert!(is_chosen(&h, "v2 "), "{:?}", chosen(&h));
        h.press(KeyCode::Char('j'));
        assert!(is_chosen(&h, "after v2"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        // From v2: the group is offered too, but v1 (before) is chosen.
        let mut steps = 0;
        while !chosen(&h).iter().any(|r| r.contains("v2 ")) {
            h.press(KeyCode::Char('j'));
            steps += 1;
            assert!(steps < 10, "no v2 row: {}", h.screen(120, 40));
        }
        h.press(KeyCode::Char('c'));
        assert!(is_chosen(&h, "v1 "), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        // From v1 again: its own choice.
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('c'));
        assert!(is_chosen(&h, "after v2"), "{:?}", chosen(&h));
    }

    /// The help opens on the key it last had chosen in this kind of
    /// view, without the typed text; in another kind, on its first row.
    #[test]
    fn the_help_reopens_on_its_key() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('?'));
        let first = chosen(&h);
        for _ in 0..3 {
            h.press(KeyCode::Down);
        }
        let moved = chosen(&h);
        assert_ne!(moved, first);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('?'));
        assert_eq!(chosen(&h), moved);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('?'));
        type_text(&mut h, "sync");
        assert!(is_chosen(&h, "r          sync"), "{:?}", chosen(&h));
        // Esc clears the text on the same row (NEX-257), then closes.
        h.press(KeyCode::Esc);
        assert!(is_chosen(&h, "r          sync"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('?'));
        assert!(is_chosen(&h, "r          sync"), "{:?}", chosen(&h));
        assert!(h.screen(120, 40).contains("first/last"), "unfiltered");
        h.press(KeyCode::Esc);
        // The PR view: its own first row.
        h.press(KeyCode::Enter);
        h.press(KeyCode::Char('?'));
        let mut fresh = Harness::new(IconSet::Unicode).with(normal());
        fresh.press(KeyCode::Enter);
        fresh.press(KeyCode::Char('?'));
        assert_eq!(chosen(&h), chosen(&fresh));
    }

    /// `y` opens on what it last copied in this kind of view: a look
    /// closed with Esc is not kept. In another kind, on the URL.
    #[test]
    fn the_copy_menu_reopens_on_its_row() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('y'));
        assert!(is_chosen(&h, "URL "), "{:?}", chosen(&h));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('y'));
        assert!(is_chosen(&h, "URL "), "Esc keeps nothing: {:?}", chosen(&h));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        assert!(is_chosen(&h, "ref "), "{:?}", chosen(&h));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        let copied: Vec<_> = commands_of(&mut h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Copy { what, .. } => Some(what),
                _ => None,
            })
            .collect();
        assert_eq!(copied, [ngt_core::session::CopyWhat::Label]);
        h.press(KeyCode::Char('y'));
        assert!(is_chosen(&h, "ref "), "{:?}", chosen(&h));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('y'));
        assert!(is_chosen(&h, "ref "), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Enter);
        h.press(KeyCode::Char('y'));
        assert!(is_chosen(&h, "URL "), "{:?}", chosen(&h));
    }

    /// `R` opens on the reviewer last chosen for this PR; one no longer
    /// offered gives the first row, never another person in its place.
    #[test]
    fn the_reviewer_picker_reopens_on_its_reviewer() {
        let r = |login: &str| Reviewer {
            login: login.into(),
            id: format!("U_{login}"),
        };
        let mut h = writes::loaded();
        h.press(KeyCode::Char('R'));
        writes::prepared(
            &mut h,
            writes::context(vec![r("lena"), r("jdoe"), r("max")]),
        );
        h.press(KeyCode::Down);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('R'));
        assert_eq!(
            writes::prepared(
                &mut h,
                writes::context(vec![r("max"), r("lena"), r("jdoe")])
            ),
            WriteKind::RequestReview
        );
        assert!(chosen_row(&h, "jdoe (reviewed)"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('R'));
        writes::prepared(&mut h, writes::context(vec![r("lena"), r("max")]));
        assert!(chosen_row(&h, "lena (reviewed)"), "{:?}", chosen(&h));
    }

    /// Another account forgets what the old one's popups chose: the
    /// same PR's diff starts its pane on the file in view.
    #[test]
    fn another_account_forgets_the_files_pane() {
        let files = diff_view::sample().files;
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        diff_of_row(&mut h, 0, files.clone());
        h.press(KeyCode::Tab);
        h.press(KeyCode::Up);
        h.press(KeyCode::Up);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Esc);
        diff_of_row(&mut h, 0, files.clone());
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "big.json"), "{:?}", chosen(&h));
        h.press(KeyCode::Esc);
        for label in ["other@github.com", "torben@github.com"] {
            h.app.update(&Update::Account {
                label: label.into(),
                previous: None,
            });
        }
        assert_eq!(h.app.depth(), 1);
        h.app.update(&Update::Section(normal()));
        diff_of_row(&mut h, 0, files);
        h.press(KeyCode::Tab);
        assert!(is_chosen(&h, "session.rs"), "{:?}", chosen(&h));
    }
}

/// NEX-158: `y` opens a menu of what to copy, the URL first; `Y` copies
/// the ref at once.
mod copy_menu {
    use super::*;
    use ngt_core::session::CopyWhat;
    use ngt_core::web::Page;

    fn page() -> Page {
        Page::Pr {
            repo: "org/api-gateway".into(),
            number: 4812,
            files: false,
        }
    }

    fn open(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Char('y'));
        h
    }

    #[test]
    fn copy_menu_80x24() {
        insta::assert_snapshot!(open(IconSet::Unicode).screen(80, 24));
    }

    /// NEX-259 (design.md): a popup draws over a dimmed view; its own
    /// cells are not dimmed.
    #[test]
    fn a_popup_dims_the_view_behind_it() {
        let h = open(IconSet::Unicode);
        let term = h.drawn(80, 24);
        let buf = term.buffer();
        let dim = |x: u16, y: u16| buf[(x, y)].modifier.contains(ratatui::style::Modifier::DIM);
        let rows: Vec<String> = (0..24u16)
            .map(|y| (0..80u16).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let inside = rows
            .iter()
            .position(|r| r.contains("number"))
            .expect("the menu");
        let at = rows[inside].find("number").unwrap();
        let x = u16::try_from(rows[inside][..at].chars().count()).unwrap();
        assert!(dim(1, 3), "the list behind is dimmed");
        assert!(!dim(x, u16::try_from(inside).unwrap()), "the menu is not");
    }

    /// NEX-259: in colour, the cursor in the accent and the keys on the
    /// bottom border: each key in the key tone, what it does muted.
    #[test]
    fn copy_menu_painted() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char('y'));
        insta::assert_snapshot!(super::diff_view::painted(&h, 90, 24));
    }

    #[test]
    fn copy_menu_200x50() {
        let mut h = open(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        insta::assert_snapshot!(h.screen(200, 50));
    }

    #[test]
    fn copy_menu_ascii_80x24() {
        insta::assert_snapshot!(open(IconSet::Ascii).screen(80, 24));
    }

    fn copied(h: &mut Harness) -> Vec<CopyWhat> {
        commands_of(h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Copy { page: p, what } if p == page() => Some(what),
                _ => None,
            })
            .collect()
    }

    /// Enter copies the chosen row: the URL first, so `y` Enter does what
    /// `y` did before. Each row says what it copies; Esc copies nothing.
    /// Opened again, it starts on the row last chosen (NEX-246): each
    /// row below is counted from a new menu.
    #[test]
    fn enter_copies_the_chosen_row() {
        let mut h = open(IconSet::Unicode);
        let screen = h.screen(100, 24);
        for row in [
            "URL       https://github.com/org/api-gateway/pull/4812",
            "number    #4812",
            "ref       org/api-gateway#4812",
            "checkout  gh pr checkout 4812 -R org/api-gateway",
            "title     Fix token refresh race in session middleware",
        ] {
            assert!(screen.contains(row), "{row}\n{screen}");
        }
        assert!(!screen.contains("branch"), "no branch name is stored");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert_eq!(copied(&mut h), [CopyWhat::Url]);
        for (downs, what) in [
            (1, CopyWhat::Number),
            (2, CopyWhat::Label),
            (3, CopyWhat::Checkout),
            (
                9,
                CopyWhat::Title("Fix token refresh race in session middleware".into()),
            ),
        ] {
            let mut h = open(IconSet::Unicode);
            let _ = commands_of(&mut h);
            for _ in 0..downs {
                h.press(KeyCode::Char('j'));
            }
            h.press(KeyCode::Enter);
            assert_eq!(copied(&mut h), [what]);
        }
        h.press(KeyCode::Char('y'));
        h.press(KeyCode::Esc);
        assert!(copied(&mut h).is_empty());
        assert!(!h.screen(100, 24).contains("checkout"), "closed");
        h.press(KeyCode::Char('Y'));
        assert_eq!(copied(&mut h), [CopyWhat::Label]);
    }

    /// A direct push has no PR: only its commit's URL and ref.
    #[test]
    fn a_commit_offers_its_url_and_ref() {
        let mut h = landed_view::opened(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('y'));
        let screen = h.screen(120, 30);
        assert!(
            screen.contains("URL       https://github.com/org/web-app/commit/cccc"),
            "{screen}"
        );
        assert!(screen.contains("ref       org/web-app@cccc"), "{screen}");
        for name in ["number", "checkout", "title"] {
            assert!(!screen.contains(&format!("{name}  ")), "{name}\n{screen}");
        }
    }
}

/// NEX-153: `:doctor` in the TUI. The bar pushes the view, which asks
/// the session to run doctor with the flags; the report shows each check
/// with its status word, the accounts with each section's age, and what
/// `y` copies.
mod doctor_view {
    use super::*;

    fn sent(h: &mut Harness) -> Vec<Command> {
        std::iter::from_fn(|| h.commands.try_recv().ok())
            .filter(|c| *c != Command::Active)
            .collect()
    }

    pub(super) fn harness(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "doctor --online");
        h.press(KeyCode::Enter);
        assert!(!h.app.bar_open());
        assert!(
            sent(&mut h).contains(&Command::Doctor(doctor_fixture::online())),
            "the view asks for the run"
        );
        h.app.update(&Update::Doctor(doctor_fixture::shown(
            doctor_fixture::report(2, NOW),
        )));
        h
    }

    /// The screen with `/` for the system's separator: Windows shows
    /// `~\.config\ngt`. Core tests the separators (NEX-165).
    fn screen(h: &Harness, w: u16, height: u16) -> String {
        h.screen(w, height).replace(std::path::MAIN_SEPARATOR, "/")
    }

    #[test]
    fn doctor_80x24() {
        let h = harness(IconSet::Unicode);
        let screen = screen(&h, 80, 24);
        assert!(screen.contains("checks ran 2m ago"), "{screen}");
        assert!(screen.contains("never a token"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn doctor_200x50() {
        let screen = screen(&harness(IconSet::Unicode), 200, 50);
        assert!(
            screen
                .contains("ok    token test for github.com and torben@github.com: the token works"),
            "one line for the shared token: {screen}"
        );
        assert!(
            screen.contains("Needs my review  data from 5m ago"),
            "{screen}"
        );
        assert!(
            screen.contains("warn  cache of user1@github.com"),
            "{screen}"
        );
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn doctor_ascii_80x24() {
        insta::assert_snapshot!(screen(&harness(IconSet::Ascii), 80, 24));
    }

    /// `r` runs it again, once until it answers; `y` copies the text.
    #[test]
    fn r_runs_again_and_y_copies_the_report() {
        let mut h = harness(IconSet::Unicode);
        h.press(KeyCode::Char('r'));
        h.press(KeyCode::Char('r'));
        assert_eq!(
            sent(&mut h),
            [Command::Doctor(doctor_fixture::online())],
            "one run at a time"
        );
        assert!(h.screen(80, 24).contains(" running"));
        h.app.update(&Update::Doctor(doctor_fixture::shown(
            doctor_fixture::report(2, NOW),
        )));
        h.press(KeyCode::Char('y'));
        let copy = sent(&mut h);
        let [Command::CopyText(text)] = copy.as_slice() else {
            panic!("{copy:?}");
        };
        assert!(text.contains("Checks\n  ok    config file:"), "{text}");
        h.app.update(&Update::Copied {
            text: text.clone(),
            how: ngt_core::clip::Copied::Tool("pbcopy".into()),
        });
        let screen = h.screen(100, 24);
        assert!(screen.contains("lines"), "{screen}");
        assert!(!screen.contains("copied ngt"), "{screen}");
    }

    /// A report for other flags is not this view's; a failure says why.
    #[test]
    fn a_failed_run_says_why() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "doctor");
        h.press(KeyCode::Enter);
        h.app.update(&Update::Doctor(doctor_fixture::shown(
            doctor_fixture::report(1, NOW),
        )));
        assert!(h.screen(80, 24).contains(" running"), "other flags");
        h.app
            .update(&Update::DoctorFailed("the doctor worker stopped".into()));
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("doctor did not run: the doctor worker stopped"),
            "{screen}"
        );
    }
}

/// NEX-153: `:pr` in the bar. Alone it lists its subcommands, writes
/// tagged; a left-out PR is the selected one; a number is a PR of the
/// selected row's repo.
mod pr_bar {
    use super::*;
    use ngt_core::grammar::PrTarget;

    fn finds(h: &mut Harness) -> Vec<PrTarget> {
        std::iter::from_fn(|| h.commands.try_recv().ok())
            .filter_map(|c| match c {
                Command::Find(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    fn line(h: &mut Harness, text: &str) {
        h.press(KeyCode::Char(':'));
        type_text(h, text);
        h.press(KeyCode::Enter);
    }

    fn pr_alone(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        line(&mut h, "pr");
        assert!(h.app.bar_open(), "the bar stays open");
        h
    }

    #[test]
    fn pr_alone_80x24() {
        let screen = pr_alone(IconSet::Unicode).screen(80, 24);
        assert!(screen.contains(" :pr "), "{screen}");
        assert!(screen.contains("write  Approve"), "{screen}");
        assert!(!screen.contains("error"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn pr_alone_200x50() {
        insta::assert_snapshot!(pr_alone(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn pr_alone_ascii_80x24() {
        insta::assert_snapshot!(pr_alone(IconSet::Ascii).screen(80, 24));
    }

    /// The popup names the argument to type next; Tab puts no name in.
    #[test]
    fn the_popup_names_the_pr_argument() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "pr approve ");
        let screen = h.screen(200, 24);
        assert!(screen.contains("<PR>"), "{screen}");
        assert!(screen.contains("Without one: the selected PR"), "{screen}");
        h.press(KeyCode::Tab);
        assert!(!h.screen(200, 24).contains(":pr approve <PR>"));
    }

    #[test]
    fn pr_approve_acts_on_the_selected_row() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Down);
        let selected = queue()[1].id.clone();
        line(&mut h, "pr approve");
        assert_eq!(finds(&mut h), [PrTarget::Id(selected)]);
        assert!(
            h.app.bar_open(),
            "it looks the PR up; the dialog asks later"
        );
    }

    #[test]
    fn a_number_is_a_pr_of_the_selected_repo() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        line(&mut h, "pr show 123");
        let in_repo = PrTarget::Ref {
            host: None,
            full_name: "org/api-gateway".into(),
            number: 123,
        };
        assert_eq!(finds(&mut h), std::slice::from_ref(&in_repo));
        h.press(KeyCode::Esc);
        line(&mut h, "pr 123");
        assert_eq!(finds(&mut h), [in_repo], "`pr 123` opens it");
    }
}

/// NEX-161: a PR view that reads quickly: the description folded above
/// the threads, an outline, `n` past resolved threads, counts, and the
/// conversation.
mod readable_pr {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ngt_core::cache::{Conversation, ConversationComment};

    const BODY: &str = "<!--\nThanks for the PR.\nFill in each part.\n-->\n\n## Summary\n\nThe refresh path **races** when two requests expire at once.\n\n- [x] tests\n- [x] docs\n- [ ] changelog\n- [ ] release note\n\n<details>\n<summary>Logs</summary>\n\n```\npanic at session.rs:84\nthread 'main'\n```\n\n</details>\n\n![screen shot](https://example.com/shot.png)\n\n```rust\nlet guard = lock.lock();\n```\n\n## Notes\n\nOne more line.\nAnd another.\nAnd the last line of the description.";

    fn thread(
        id: &str,
        path: &str,
        line: Option<u64>,
        comments: Vec<CommentRecord>,
    ) -> ThreadRecord {
        ThreadRecord {
            node_id: id.into(),
            path: path.into(),
            line,
            original_line: line.or(Some(7)),
            start_line: None,
            diff_side: Some("RIGHT".into()),
            is_resolved: false,
            is_outdated: line.is_none(),
            comments_total: comments.len() as u64,
            comments,
            viewer_can_resolve: Some(true),
            viewer_can_unresolve: Some(false),
        }
    }

    fn said(id: u64, who: &str, body: &str, ago: i64) -> ConversationComment {
        ConversationComment {
            db_id: id,
            author_login: Some(who.into()),
            author_kind: ngt_proto::AuthorKind::User,
            body: body.into(),
            created_at_ms: NOW - ago,
            minimized: false,
            minimized_reason: None,
        }
    }

    /// Four threads: one waits on me (torben), one is resolved, one is
    /// outdated and hidden by GitHub, one is on a later file. The order
    /// the view lists them: session, old, lock, then client (resolved).
    pub(super) fn rich() -> PrView {
        let mut view = with_detail(MIN);
        view.body = BODY.into();
        view.doc = std::sync::Arc::new(ngt_core::markdown::Doc::parse(BODY));
        let d = view.detail.as_mut().unwrap();
        let resolved = d.threads[1].clone();
        let mut hidden = comment(5, "lena-s", "Old remark.", HOUR);
        hidden.minimized = Some(true);
        hidden.minimized_reason = Some("OUTDATED".into());
        d.threads = vec![
            thread(
                "T_1",
                "src/session.rs",
                Some(84),
                vec![
                    comment(1, "lena-s", "This lock is held across the await.", HOUR),
                    comment(2, "torben", "Why does it matter?", 50 * MIN),
                    comment(3, "lena-s", "Two requests can both refresh.", 40 * MIN),
                ],
            ),
            resolved,
            thread("T_3", "src/old.rs", None, vec![hidden]),
            thread(
                "T_4",
                "src/lock.rs",
                Some(2),
                vec![comment(6, "jdoe", "Use a RwLock?", 20 * MIN)],
            ),
        ];
        d.threads_total = 4;
        let mut spam = said(12, "spam-bot", "Buy now", 30 * MIN);
        spam.minimized = true;
        spam.minimized_reason = Some("OFF_TOPIC".into());
        d.conversation = Some(Conversation {
            comments: vec![
                said(
                    11,
                    "mkoenig",
                    "Ready for review.\nPlease look at the lock.",
                    2 * HOUR,
                ),
                spam,
                said(13, "lena-s", "LGTM after the lock fix.", 10 * MIN),
            ],
            total: 3,
        });
        view
    }

    /// The chosen thread's row: it starts with the cursor glyph.
    fn chosen(h: &Harness) -> String {
        let screen = h.screen(120, 80);
        screen
            .lines()
            .find(|l| l.trim_start_matches('"').starts_with(" › "))
            .map(|l| l.trim_end().to_owned())
            .unwrap_or_else(|| panic!("no chosen thread: {screen}"))
    }

    fn ctrl(h: &mut Harness, c: char) {
        h.app
            .handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    }

    #[test]
    fn n_skips_resolved_threads_and_ctrl_n_does_not() {
        let mut h = opened_with(rich());
        assert!(chosen(&h).contains("src/session.rs:84"), "{}", chosen(&h));
        h.press(KeyCode::Char('n'));
        assert!(chosen(&h).contains("src/old.rs:7"), "{}", chosen(&h));
        h.press(KeyCode::Char('n'));
        assert!(chosen(&h).contains("src/lock.rs:2"), "{}", chosen(&h));
        // Round to the first open thread, past the resolved one.
        h.press(KeyCode::Char('n'));
        assert!(chosen(&h).contains("src/session.rs:84"), "{}", chosen(&h));
        h.press(KeyCode::Char('N'));
        assert!(chosen(&h).contains("src/lock.rs:2"), "{}", chosen(&h));
        // Ctrl-n visits every thread, resolved ones too.
        ctrl(&mut h, 'n');
        assert!(chosen(&h).contains("src/client.rs:12"), "{}", chosen(&h));
        h.press(KeyCode::Char('n'));
        assert!(chosen(&h).contains("src/session.rs:84"), "{}", chosen(&h));
        ctrl(&mut h, 'p');
        assert!(chosen(&h).contains("src/client.rs:12"), "{}", chosen(&h));
    }

    #[test]
    fn the_threads_are_counted_by_what_they_need() {
        let h = opened_with(rich());
        let screen = h.screen(120, 80);
        assert!(
            screen.contains("THREADS 3 open · 1 waiting on you · 1 resolved · 2 outdated"),
            "{screen}"
        );
        assert!(
            screen.contains("src/session.rs:84 · waiting on you"),
            "{screen}"
        );
        // GitHub hid the old thread's comment: it says why, not what.
        assert!(
            screen.contains("src/old.rs:7 (outdated) · hidden (outdated)"),
            "{screen}"
        );
        assert!(
            screen.contains("lena-s · 1h ago: hidden (outdated)"),
            "{screen}"
        );
        assert!(!screen.contains("Old remark."), "{screen}");
    }

    #[test]
    fn the_outline_lists_every_thread_and_enter_jumps_to_one() {
        let mut h = opened_with(rich());
        h.press(KeyCode::Char('t'));
        let screen = h.screen(120, 40);
        for row in [
            "src/session.rs:84 · lena-s · 2 replies · waiting on you",
            "src/old.rs:7 · lena-s · 0 replies · outdated · hidden (outdated)",
            "src/lock.rs:2 · jdoe · 0 replies",
            "src/client.rs:12 · lena-s · 0 replies · outdated · resolved",
        ] {
            assert!(screen.contains(row), "{row}: {screen}");
        }
        for c in "client".chars() {
            h.press(KeyCode::Char(c));
        }
        let screen = h.screen(120, 40);
        assert!(!screen.contains("src/lock.rs:2 · jdoe"), "{screen}");
        h.press(KeyCode::Enter);
        assert!(chosen(&h).contains("src/client.rs:12"), "{}", chosen(&h));
        assert!(!h.screen(120, 40).contains("type to filter"));
    }

    #[test]
    fn outline_80x24() {
        let mut h = opened_with(rich());
        h.press(KeyCode::Char('t'));
        h.press(KeyCode::Down);
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn outline_200x50() {
        let mut h = opened_with(rich());
        h.press(KeyCode::Char('t'));
        insta::assert_snapshot!(h.screen(200, 50));
    }

    #[test]
    fn outline_ascii_80x24() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(rich())));
        h.press(KeyCode::Char('t'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// Enter on a thread opens the diff with the thread's line in view,
    /// also in a later file.
    #[test]
    fn enter_opens_the_diff_at_the_threads_line() {
        let mut h = opened_with(rich());
        h.press(KeyCode::Char('n'));
        h.press(KeyCode::Char('n'));
        assert!(chosen(&h).contains("src/lock.rs:2"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id),
                _ => None,
            })
            .expect("enter asks for the diff");
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(diff_view::sample())),
            current: true,
        });
        let screen = h.screen(100, 10);
        assert!(screen.contains("inner: Mutex<()>,"), "{screen}");
        assert!(!screen.contains("fn refresh"), "{screen}");
        // In the diff, Ctrl-p and Ctrl-n move between thread lines.
        ctrl(&mut h, 'p');
        let screen = h.screen(100, 10);
        assert!(screen.contains("let guard = lock.lock();"), "{screen}");
        assert!(!screen.contains("inner: Mutex<()>,"), "{screen}");
        ctrl(&mut h, 'n');
        let screen = h.screen(100, 10);
        assert!(screen.contains("inner: Mutex<()>,"), "{screen}");
    }

    #[test]
    fn the_conversation_shows_hidden_comments_folded_with_their_reason() {
        let mut h = opened_with(rich());
        let screen = h.screen(120, 80);
        assert!(screen.contains("CONVERSATION 3 comments"), "{screen}");
        assert!(
            screen.contains("mkoenig · 2h ago: Ready for review.  ⋯ +1 line"),
            "{screen}"
        );
        assert!(
            screen.contains("spam-bot · 30m ago: hidden (off topic)"),
            "{screen}"
        );
        assert!(!screen.contains("Buy now"), "{screen}");
        // `b` shows every text, the hidden one with its reason.
        h.press(KeyCode::Char('b'));
        let mut seen = String::new();
        for _ in 0..80 {
            seen.push_str(&h.screen(120, 40));
            h.press(KeyCode::Char('j'));
        }
        assert!(seen.contains("hidden (off topic) · Buy now"), "{seen}");
        assert!(seen.contains("Please look at the lock."), "{seen}");
    }

    #[test]
    fn the_description_is_folded_above_the_threads() {
        let mut h = opened_with(rich());
        let screen = h.screen(120, 80);
        assert!(
            screen.contains("DESCRIPTION · 2 of 4 tasks done"),
            "{screen}"
        );
        assert!(screen.contains("▸ hidden comment (2 lines)"), "{screen}");
        assert!(screen.contains("b shows all"), "{screen}");
        assert!(!screen.contains("Thanks for the PR."), "{screen}");
        // Folded after 12 rows: the rest is counted, not shown.
        assert!(screen.contains("+10 lines · b shows all"), "{screen}");
        assert!(
            !screen.contains("And the last line of the description."),
            "{screen}"
        );
        let description = screen.find("DESCRIPTION").unwrap();
        assert!(description < screen.find("THREADS").unwrap(), "{screen}");
        h.press(KeyCode::Char('b'));
        let screen = h.screen(120, 80);
        for text in [
            "▾ hidden comment",
            "Thanks for the PR.",
            "▾ Logs",
            "panic at session.rs:84",
            "[image: screen shot] https://example.com/shot.png",
            "And the last line of the description.",
        ] {
            assert!(screen.contains(text), "{text}: {screen}");
        }
        assert!(!screen.contains("b shows all"), "{screen}");
    }

    #[test]
    fn folded_body_80x24() {
        insta::assert_snapshot!(opened_with(rich()).screen(80, 24));
    }

    #[test]
    fn folded_body_200x50() {
        insta::assert_snapshot!(opened_with(rich()).screen(200, 50));
    }

    #[test]
    fn folded_body_ascii_80x24() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(rich())));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn unfolded_body_80x24() {
        let mut h = opened_with(rich());
        h.press(KeyCode::Char('b'));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    #[test]
    fn unfolded_body_200x50() {
        let mut h = opened_with(rich());
        h.press(KeyCode::Char('b'));
        insta::assert_snapshot!(h.screen(200, 50));
    }

    #[test]
    fn unfolded_body_ascii_80x24() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(rich())));
        h.press(KeyCode::Char('b'));
        insta::assert_snapshot!(h.screen(80, 24));
    }
}

/// NEX-294 (founder 2026-11-03): from 160 columns the PR view has two
/// columns, facts with the checks and reviews at the left and the
/// description and threads at the right; checks and reviews are rows.
mod two_columns {
    use super::*;
    use ngt_tui::theme::{Background, Colours};
    use ratatui::buffer::Buffer;
    use ratatui::style::Style;

    fn toned() -> Theme {
        Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(
                Some(Background::Dark),
                Some(Colours {
                    fg: [0xdc; 3],
                    bg: [0x15, 0x19, 0x1f],
                }),
            )
    }

    /// The body's rows that hold the rule, as their left and right parts.
    fn split(screen: &str) -> Vec<(String, String)> {
        screen
            .lines()
            .filter_map(|l| {
                let (left, right) = l.trim_matches('"').split_once('│')?;
                Some((left.trim_end().to_owned(), right.trim_end().to_owned()))
            })
            .collect()
    }

    /// The cell where `text` starts in row `y`, or the first row with it.
    fn find(buf: &Buffer, text: &str) -> (u16, u16) {
        (0..buf.area.height)
            .find_map(|y| {
                let line: String = (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect();
                line.find(text)
                    .map(|byte| (line[..byte].chars().count() as u16, y))
            })
            .unwrap_or_else(|| panic!("no {text:?}"))
    }

    /// One long paragraph: the text column wraps it at its reading width.
    fn long() -> PrView {
        let mut v = readable_pr::rich();
        v.body = format!("{}\n\nEnd.", "word ".repeat(80).trim_end());
        v.doc = std::sync::Arc::new(ngt_core::markdown::Doc::parse(&v.body));
        v
    }

    #[test]
    fn the_view_splits_from_160_columns() {
        let h = opened_with(long());
        let narrow = h.screen(159, 40);
        assert!(split(&narrow).is_empty(), "one column: {narrow}");
        assert!(
            narrow.find(" Size ").unwrap() < narrow.find(" DESCRIPTION").unwrap(),
            "{narrow}"
        );
        for w in [160u16, 200] {
            let wide = h.screen(w, 40);
            let rows = split(&wide);
            assert!(
                rows.iter()
                    .any(|(l, r)| l.starts_with(" Size ") && r.starts_with(" DESCRIPTION")),
                "{w}: {wide}"
            );
            // The title is over both columns, not in one.
            assert!(
                wide.contains("\" Fix token refresh race in session middleware      "),
                "{wide}"
            );
            // The text column wraps at its reading width.
            let text = rows.iter().map(|(_, r)| r.chars().count()).max();
            assert_eq!(text, Some(100), "{w}: {wide}");
        }
        // The rule: the facts take what the text leaves, 72 cells at
        // most. The rest is a right margin, so the text stays near them.
        for (w, facts) in [
            (160u16, 58usize),
            (173, 71),
            (174, 72),
            (200, 72),
            (300, 72),
        ] {
            let wide = h.screen(w, 40);
            let at = wide
                .lines()
                .find_map(|l| l.trim_matches('"').split_once('│'))
                .map(|(left, _)| left.chars().count());
            assert_eq!(at, Some(facts), "{w}: {wide}");
        }
    }

    #[test]
    fn checks_are_rows_in_columns() {
        let t = toned();
        for (w, rows) in [(80u16, 40u16), (160, 40), (200, 50)] {
            let h = in_theme(t, || opened_with(with_detail(MIN)));
            let buf = h.drawn(w, rows).buffer().clone();
            let checks = [
                ("test (linux)", "failing", t.alert),
                ("test (macos)", "running", t.pending),
                ("deploy-preview", "not known", t.muted),
            ];
            let (name_x, _) = find(&buf, "test (linux)");
            let mut state_x = None;
            for (name, state, tone) in checks {
                let (x, y) = find(&buf, name);
                assert_eq!(x, name_x, "{w}: {name} in the name column");
                let row: String = (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect();
                let at = row.find(&format!("  {state}  ")).expect(state);
                let sx = row[..at].chars().count() as u16 + 2;
                assert_eq!(*state_x.get_or_insert(sx), sx, "{w}: {state} lines up");
                assert_eq!(
                    buf[(sx, y)].fg,
                    tone.fg.unwrap(),
                    "{w}: {state} in its tone"
                );
                // The workflow, faint, after the state column.
                let wx = row.find("  CI  ").expect("the workflow");
                let wx = row[..wx].chars().count() as u16 + 2;
                assert_eq!(buf[(wx, y)].fg, t.faint.fg.unwrap(), "{w}: the workflow");
            }
            // A state ngt does not know says what the host sent: after
            // the row, or under the name when the row has no room.
            let (x, y) = find(&buf, "deploy-preview");
            let row = |y: u16| -> String {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect()
            };
            let (after, under) = (row(y), row(y + 1));
            let sent = "(COMPLETED/SOMETHING_NEW)";
            assert!(
                after.contains(sent) || under[..].trim_start().starts_with(sent),
                "{w}: {after}\n{under}"
            );
            if !after.contains(sent) {
                assert_eq!(find(&buf, sent).0, x, "{w}: under the name");
            }
        }
    }

    pub(super) fn reviewers() -> PrView {
        let mut v = with_detail(MIN);
        let d = v.detail.as_mut().unwrap();
        let review = |who: &str, state: &str| ReviewRecord {
            author_login: Some(who.into()),
            author_kind: ngt_proto::AuthorKind::User,
            state: state.into(),
            submitted_at_ms: Some(NOW - HOUR),
            body: None,
        };
        let mut bot = review("coderabbitai", "COMMENTED");
        bot.author_kind = ngt_proto::AuthorKind::Bot;
        d.reviews = vec![
            review("jdoe", "APPROVED"),
            review("lena-s", "CHANGES_REQUESTED"),
            bot,
            review("akira", "DISMISSED"),
        ];
        v
    }

    /// Sixty reviews: the facts column is the longer one.
    fn many_reviewers() -> PrView {
        let mut v = with_detail(MIN);
        let d = v.detail.as_mut().unwrap();
        d.reviews = (0..60)
            .map(|i| ReviewRecord {
                author_login: Some(format!("reviewer-{i}")),
                author_kind: ngt_proto::AuthorKind::User,
                state: "APPROVED".into(),
                submitted_at_ms: Some(NOW - HOUR),
                body: None,
            })
            .collect();
        v
    }

    #[test]
    fn reviews_are_rows_with_their_glyph() {
        let t = toned();
        let rows = [
            ("jdoe", "✓", "approved", t.good),
            ("lena-s", "✗", "changes requested", t.alert),
            ("(coderabbitai)", "-", "commented", t.muted),
            ("akira", "-", "dismissed", t.muted),
            ("org/platform", "◦", "requested", Style::default()),
        ];
        for (w, h_rows) in [(80u16, 50u16), (200, 50)] {
            let h = in_theme(t, || opened_with(reviewers()));
            let buf = h.drawn(w, h_rows).buffer().clone();
            let (name_x, _) = find(&buf, "✓ jdoe ");
            for (who, glyph, state, tone) in rows {
                // The row starts with the glyph: only REVIEWS has it so.
                let (x, y) = find(&buf, &format!("{glyph} {who} "));
                assert_eq!(x, name_x, "{w}: {who}'s glyph in the glyph column");
                let x = x + 2;
                if tone != Style::default() {
                    assert_eq!(buf[(x - 2, y)].fg, tone.fg.unwrap(), "{w}: {who}");
                }
                let row: String = (x..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect();
                assert!(row.contains(&format!("  {state}")), "{w}: {row}");
                // The state in its glyph's tone.
                let sx = x + row.find(&format!("  {state}")).unwrap() as u16 + 2;
                assert_eq!(buf[(sx, y)].fg, buf[(x - 2, y)].fg, "{w}: {who}'s state");
            }
        }
        // ascii glyphs from the theme.
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(reviewers())));
        let screen = h.screen(80, 50);
        for row in [
            "+ jdoe            approved",
            "x lena-s          changes requested",
            "o org/platform    requested",
        ] {
            assert!(screen.contains(row), "{row}: {screen}");
        }
    }

    /// Every fact's value starts in one column, after its label.
    #[test]
    fn fact_labels_share_one_width() {
        let mut v = readable_pr::rich();
        v.summary.labels = vec![Label {
            name: "bug".into(),
            color: "d73a4a".into(),
        }];
        v.summary.details.as_mut().unwrap().stack = None;
        for w in [80u16, 200] {
            let screen = columns_apart(&opened_with(v.clone()).screen(w, 50));
            let mut seen = Vec::new();
            for row in screen.lines().map(|l| l.trim_matches('"')) {
                let label = [
                    "Size", "Areas", "Merge", "Base", "Shared", "Review", "CI", "Stack", "Labels",
                    "Updated", "Life",
                ]
                .into_iter()
                .find(|l| row.starts_with(&format!(" {l} ")));
                if let Some(label) = label {
                    let cells: Vec<char> = row.chars().collect();
                    assert!(
                        cells[label.len() + 1..9].iter().all(|c| *c == ' '),
                        "{w}: {label}: {row}"
                    );
                    assert_ne!(cells[9], ' ', "{w}: {label}'s value at cell 9: {row}");
                    seen.push(label);
                }
            }
            assert_eq!(seen.len(), 11, "{w}: {seen:?}\n{screen}");
        }
    }

    /// One scroll for both columns (NEX-294): `j` reaches the end of the
    /// longer column, and each column shows every one of its rows on
    /// the way, also when the facts column is the longer one.
    #[test]
    fn every_row_is_reachable_by_keys() {
        for (what, view) in [
            ("text longer", readable_pr::rich()),
            ("facts longer", many_reviewers()),
        ] {
            let all = |h: &Harness| split(&h.screen(200, 300));
            let mut h = opened_with(view);
            h.press(KeyCode::Char('b'));
            let whole = all(&h);
            let want = |left: bool| -> std::collections::BTreeSet<String> {
                whole
                    .iter()
                    .map(|(l, r)| if left { l.clone() } else { r.clone() })
                    .filter(|r| !r.trim().is_empty())
                    .collect()
            };
            let (mut left, mut right) = (
                std::collections::BTreeSet::new(),
                std::collections::BTreeSet::new(),
            );
            let mut last = String::new();
            for _ in 0..400 {
                let screen = h.screen(200, 30);
                for (l, r) in split(&screen) {
                    left.insert(l);
                    right.insert(r);
                }
                if screen == last {
                    break;
                }
                last = screen;
                h.press(KeyCode::Char('j'));
            }
            for (side, got, want) in [("left", &left, want(true)), ("right", &right, want(false))] {
                let missing: Vec<&String> = want.difference(got).collect();
                assert!(
                    missing.is_empty(),
                    "{what}: {side} rows never shown: {missing:#?}"
                );
            }
            // `G` ends where `j` ended; `g` goes back to the top.
            h.press(KeyCode::Char('g'));
            h.press(KeyCode::Char('G'));
            assert_eq!(h.screen(200, 30), last, "{what}: G");
        }
    }

    /// `n` takes the view to the chosen thread in the text column; the
    /// cursor (NEX-85) sits on it there.
    #[test]
    fn the_thread_keys_and_the_cursor_work_in_the_text_column() {
        let mut h = opened_with(readable_pr::rich());
        h.press(KeyCode::Char('b'));
        // session, then old, then lock.
        for _ in 0..2 {
            h.press(KeyCode::Char('n'));
        }
        let screen = h.screen(200, 30);
        assert!(
            split(&screen)
                .iter()
                .any(|(_, r)| r.starts_with(" › ◉ src/lock.rs:2")),
            "{screen}"
        );
        h.app.set_cursor(ngt_core::config::Cursor::Selection);
        let mut terminal = Terminal::new(TestBackend::new(200, 30)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        let at = terminal.backend().cursor_position();
        let buf = terminal.backend().buffer();
        let (x, y) = find(buf, "› ◉ src/lock.rs:2");
        assert_eq!((at.x, at.y), (x - 1, y), "{screen}");
        assert_eq!(buf[(at.x - 1, at.y)].symbol(), "│", "{screen}");
        assert!(
            buf[(at.x, at.y)]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED)
        );
        // Enter opens the diff at that thread's line, as in one column.
        let _ = commands_of(&mut h);
        h.press(KeyCode::Enter);
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::OpenDiff(_))),
            "Enter opens the diff"
        );
    }

    /// `n` checks with these names, each failing.
    fn failing(names: &[&str]) -> Vec<CheckRecord> {
        names
            .iter()
            .enumerate()
            .map(|(i, n)| check(&format!("run:{i}"), n, "COMPLETED", Some("FAILURE"), MIN))
            .collect()
    }

    fn with_checks(checks: Vec<CheckRecord>) -> PrView {
        let mut v = with_detail(MIN);
        let d = v.detail.as_mut().unwrap();
        d.checks_total = checks.len() as u64;
        d.checks = checks;
        v
    }

    /// Founder, 2026-11-04: in two columns every check has a row, those
    /// that need a look first, at most 12, the rest counted. A cancelled
    /// check sorts with those: GitHub's rollup can count it as failing,
    /// and its row says why CI fails. One column stays as it was.
    #[test]
    fn two_columns_list_every_check_worst_first_up_to_twelve() {
        let mut checks = failing(&["a failed"]);
        checks.push(check(
            "run:c",
            "z cancelled",
            "COMPLETED",
            Some("CANCELLED"),
            MIN,
        ));
        checks.push(check(
            "run:s",
            "b skipped",
            "COMPLETED",
            Some("SKIPPED"),
            MIN,
        ));
        for i in 0..15 {
            let name = format!("pass {i:02}");
            checks.push(check(
                &format!("run:p{i}"),
                &name,
                "COMPLETED",
                Some("SUCCESS"),
                MIN,
            ));
        }
        let h = opened_with(with_checks(checks.clone()));
        let screen = h.screen(200, 50);
        let rows = facts_column(&screen);
        let listed: Vec<&str> = rows
            .iter()
            .filter(|r| {
                ["✗ a failed", "- z cancelled", "✓ pass", "- b skipped"]
                    .iter()
                    .any(|s| r.trim_start().starts_with(s))
            })
            .map(|r| r.trim_start().split("  ").next().unwrap())
            .collect();
        assert_eq!(listed.len(), 12, "{screen}");
        assert_eq!(
            listed[..3],
            ["✗ a failed", "- z cancelled", "✓ pass 00"],
            "{screen}"
        );
        assert!(screen.contains("   +6 more · C lists all"), "{screen}");
        // Exactly twelve: nothing to count.
        checks.truncate(12);
        let screen = opened_with(with_checks(checks)).screen(200, 50);
        assert!(!screen.contains("C lists all"), "{screen}");
        // One column: the ones that need attention, the rest counted.
        let narrow = h.screen(159, 50);
        assert!(narrow.contains("✗ a failed"), "{narrow}");
        for not in ["z cancelled", "pass 00", "C lists all"] {
            assert!(!narrow.contains(not), "{not}: {narrow}");
        }
    }

    /// Two checks never read as one: a name too long for its column is
    /// cut in the middle, and names that still read the same show whole.
    #[test]
    fn two_cut_names_stay_different() {
        let start = "integration test suite with all features";
        let at_end = [
            format!("{start} (ubuntu-latest, 3.11)"),
            format!("{start} (ubuntu-latest, 3.12)"),
        ];
        let tail = "and the whole matrix of databases with extensions";
        let in_middle = [
            format!("{start} 3.11 {tail}"),
            format!("{start} 3.12 {tail}"),
        ];
        for w in [80u16, 160] {
            let names: Vec<&str> = at_end.iter().map(String::as_str).collect();
            let screen = opened_with(with_checks(failing(&names))).screen(w, 50);
            let rows = facts_column(&screen);
            for end in ["3.11)", "3.12)"] {
                assert!(
                    rows.iter().any(|r| r.contains(&format!("⋯{end}"))
                        || r.contains(&format!("{end}  failing"))),
                    "{w}: {end} in its row: {screen}"
                );
            }
            let names: Vec<&str> = in_middle.iter().map(String::as_str).collect();
            let screen = opened_with(with_checks(failing(&names))).screen(160.min(w), 50);
            // Wrapped under the row at 160: compare without the breaks.
            let joined = facts_column(&screen)
                .iter()
                .map(|r| r.trim())
                .collect::<Vec<_>>()
                .join(" ");
            for name in &in_middle {
                assert!(joined.contains(name.as_str()), "{w}: {name}: {screen}");
            }
        }
        // A name that fits keeps one row, also beside a like one.
        let screen =
            opened_with(with_checks(failing(&["test (3.11)", "test (3.12)"]))).screen(160, 50);
        assert_eq!(screen.matches("test (3.11)").count(), 1, "{screen}");
        // The same for a reviewer: a bot's name keeps its end.
        let mut v = reviewers();
        let d = v.detail.as_mut().unwrap();
        d.reviews[2].author_login = Some("copilot-pull-request-reviewer-for-org".into());
        let screen = opened_with(v).screen(160, 50);
        assert!(screen.contains("-for-org)  commented"), "{screen}");
    }

    /// GitHub can count a reviewer and send no node for it (the read
    /// drops the null): the view says so beside `none`, as it always did.
    #[test]
    fn a_cut_list_with_no_row_is_said() {
        let mut v = with_detail(MIN);
        let d = v.detail.as_mut().unwrap();
        d.reviews.clear();
        d.requested_reviewers.clear();
        d.requested_total = 1;
        d.opinions = Some(ngt_core::cache::Opinionated {
            reviews: vec![],
            total: 2,
        });
        for w in [120u16, 200] {
            let screen = opened_with(v.clone()).screen(w, 50);
            for words in [
                "REVIEWS none",
                "showing 0 of 1 requested reviewers",
                "showing 0 of 2 approvals and change requests",
            ] {
                assert!(screen.contains(words), "{w}: {words}: {screen}");
            }
        }
    }

    /// The first row of the view's body in one column at this height.
    fn top_of_one_column(h: &Harness, rows: u16) -> String {
        h.screen(159, rows)
            .lines()
            .nth(1)
            .unwrap()
            .trim_matches('"')
            .trim_end()
            .to_owned()
    }

    /// Press `j` until the view's first row starts with `text`.
    fn scroll_to(h: &mut Harness, rows: u16, text: &str) {
        for _ in 0..200 {
            if top_of_one_column(h, rows).starts_with(text) {
                return;
            }
            h.press(KeyCode::Char('j'));
        }
        panic!("no row {text:?}\n{}", h.screen(159, rows));
    }

    /// Row 1 of each column at `rows` high, at 160 columns.
    fn top_of_two_columns(h: &Harness, rows: u16) -> (String, String) {
        split(&h.screen(160, rows)).remove(0)
    }

    /// `rich` with rows after the conversation: any row can reach the top.
    fn long_conversation() -> PrView {
        let mut v = readable_pr::rich();
        let c = v.detail.as_mut().unwrap().conversation.as_mut().unwrap();
        c.comments = std::iter::repeat_n(c.comments[0].clone(), 40).collect();
        c.total = 40;
        v
    }

    /// NEX-294: a resize across 160 columns keeps the place, though the
    /// two layouts have different rows above the text.
    #[test]
    fn the_place_holds_across_160_columns() {
        for text in [" Notes", "   ◉ src/lock.rs:2", " CONVERSATION"] {
            let mut h = opened_with(long_conversation());
            h.press(KeyCode::Char('b'));
            scroll_to(&mut h, 30, text);
            let (_, right) = top_of_two_columns(&h, 30);
            assert!(right.starts_with(text), "{text}: wider: {right}");
            assert!(
                top_of_one_column(&h, 30).starts_with(text),
                "{text}: back: {}",
                h.screen(159, 30)
            );
        }
    }

    /// A row of the facts column has no place in the text: with the
    /// whole column on screen, the text goes to what follows the row.
    /// The top stays the top, both ways.
    #[test]
    fn the_facts_and_the_top_hold_across_160_columns() {
        let mut h = opened_with(long_conversation());
        h.press(KeyCode::Char('b'));
        let (left, _) = top_of_two_columns(&h, 34);
        assert!(left.starts_with(" Size "), "{left}");
        assert!(
            top_of_one_column(&h, 34).starts_with(" Fix token refresh"),
            "the top stays: {}",
            h.screen(159, 34)
        );
        scroll_to(&mut h, 34, " CHECKS");
        let (left, right) = top_of_two_columns(&h, 34);
        assert!(left.starts_with(" Size "), "all on screen: {left}");
        assert!(right.starts_with(" THREADS"), "{right}");
    }

    /// Past the text's end, the facts column leads: narrower, the view
    /// stays among the rows it showed, not at the text's end.
    #[test]
    fn a_long_facts_column_keeps_its_place_when_narrower() {
        let mut h = opened_with(many_reviewers());
        let _ = h.screen(160, 30);
        h.press(KeyCode::Char('G'));
        let (left, _) = top_of_two_columns(&h, 30);
        assert!(left.contains("reviewer-"), "{left}");
        let top = top_of_one_column(&h, 30);
        assert!(top.contains("reviewer-"), "{}", h.screen(159, 30));
    }

    /// `scroll` never stays above the end: after a change that ends the
    /// view sooner, the next key moves what is on screen.
    #[test]
    fn a_key_moves_at_once_after_the_end_came_closer() {
        // A taller screen, in one layout.
        for w in [120u16, 200] {
            let mut h = opened_with(readable_pr::rich());
            h.press(KeyCode::Char('b'));
            let _ = h.screen(w, 16);
            h.press(KeyCode::Char('G'));
            let at_end = h.screen(w, 34);
            h.press(KeyCode::Char('k'));
            assert_ne!(h.screen(w, 34), at_end, "{w}: k moves");
        }
        // Across 160 columns, at the end of the view.
        let mut h = opened_with(readable_pr::rich());
        h.press(KeyCode::Char('b'));
        let _ = h.screen(159, 30);
        h.press(KeyCode::Char('G'));
        let at_end = h.screen(160, 30);
        h.press(KeyCode::Char('k'));
        let up = h.screen(160, 30);
        assert_ne!(up, at_end, "k moves");
        h.press(KeyCode::PageUp);
        assert_ne!(h.screen(160, 30), up, "PgUp moves");
    }

    #[test]
    fn folded_body_160x40() {
        insta::assert_snapshot!(opened_with(readable_pr::rich()).screen(160, 40));
    }

    #[test]
    fn checks_and_reviews_200x50() {
        insta::assert_snapshot!(opened_with(reviewers()).screen(200, 50));
    }

    #[test]
    fn folded_body_ascii_200x50() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(readable_pr::rich())));
        insta::assert_snapshot!(h.screen(200, 50));
    }

    #[test]
    fn painted_160x40() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(reviewers())));
        insta::assert_snapshot!(diff_view::painted(&h, 160, 40));
    }
}

/// NEX-157: messages and freshness in the header row; no row moves.
mod status_row {
    use super::*;
    use ngt_core::clip::Copied;

    const URL: &str = "https://github.com/org/api-gateway/pull/4812";

    fn copied() -> Update {
        Update::Copied {
            text: URL.into(),
            how: Copied::Tool("pbcopy".into()),
        }
    }

    /// Every view with `y`, ready to copy. `true`: `y` opens the menu,
    /// and Enter copies its first row.
    pub(super) fn views() -> Vec<(&'static str, Harness, bool)> {
        let mut search = search_view::shown(IconSet::Unicode);
        search.press(KeyCode::Esc);
        vec![
            ("list", Harness::new(IconSet::Unicode).with(normal()), true),
            ("PR view", opened_with(with_detail(MIN)), true),
            ("checks", ci_view::shown(IconSet::Unicode), true),
            (
                "log",
                ci_view::with_log(IconSet::Unicode, ci_view::job_log(0)),
                true,
            ),
            ("diff", diff_view::diff_open(IconSet::Unicode), true),
            ("activity", activity_view::opened(IconSet::Unicode), true),
            ("landed", landed_view::opened(IconSet::Unicode), true),
            ("runs", runs_view::shown(IconSet::Unicode), true),
            (":next", next_view::with_queue(IconSet::Unicode), true),
            (":ci", ci_board::shown(IconSet::Unicode), true),
            ("search", search, true),
            ("doctor", doctor_view::harness(IconSet::Unicode), false),
        ]
    }

    fn copy(h: &mut Harness, menu: bool) {
        h.press(KeyCode::Char('y'));
        if menu {
            h.press(KeyCode::Enter);
        }
        h.app.update(&copied());
    }

    /// The freshness at the end of the top line: its last words, after a
    /// gap; empty when the view shows none.
    pub(super) fn fresh(row: &str) -> &str {
        let row = row.trim_end_matches(['"', ' ']);
        row.rsplit_once("   ").map_or("", |(_, f)| f.trim())
    }

    /// `y` says what it copied in the header's top line, in every view,
    /// at 80 and 200 columns (NEX-253: in the breadcrumb's room when it
    /// needs it). `ngt` and the freshness stay where they were, and no
    /// other row changes: the footer keeps its keys.
    #[test]
    fn a_copy_is_said_in_the_header_and_no_row_moves() {
        for w in [80, 200] {
            for (name, mut h, menu) in views() {
                // The diff's hunks stay long enough to be seen (NEX-258,
                // NEX-295).
                h.dwelt(w, 24);
                let before = h.screen(w, 24);
                copy(&mut h, menu);
                let after = h.screen(w, 24);
                let b: Vec<&str> = before.lines().collect();
                let a: Vec<&str> = after.lines().collect();
                assert_eq!(
                    a[1..],
                    b[1..],
                    "{name} at {w}: a row moved\n{before}\n{after}"
                );
                assert!(a[0].starts_with("\" ngt "), "{name} at {w}\n{after}");
                // At 200 columns the message fits beside the breadcrumb.
                if w == 200 {
                    let crumb = b[0].split("   ").next().unwrap_or_default();
                    assert!(a[0].starts_with(crumb), "{name}: the crumb moved\n{after}");
                }
                assert!(
                    a[0].trim_end_matches(['"', ' ']).ends_with(fresh(b[0])),
                    "{name} at {w}: the freshness moved\n{before}\n{after}"
                );
                let want = if w == 200 {
                    format!("✓ copied {URL}")
                } else {
                    "✓ copied https://".to_owned()
                };
                assert!(a[0].contains(&want), "{name} at {w}: {after}");
            }
        }
    }

    /// NEX-231, NEX-253, NEX-282: every view on top of the list says
    /// where the user is, in short nouns with the PR's number (founder
    /// 2026-11-03): at 200 and 140 columns every step, with the account;
    /// at 80 columns the last two steps, also in the PR view and the
    /// diff. Checks says `checks` once, after the PR's number; doctor
    /// starts its crumb, as every top-level view.
    #[test]
    fn every_view_shows_its_breadcrumb() {
        let header = |h: &Harness, w: u16| {
            h.screen(w, 24)
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        let mut overlap = change_areas::shown(IconSet::Unicode);
        overlap.press(KeyCode::F(12));
        let compare =
            || xray_view::compare::shown(IconSet::Unicode, xray_view::compare::same_base(), false);
        let path = format!("· path {} ", xray_path_view::PATH);
        let mut views: Vec<(&str, Harness, &str, &str)> = views()
            .into_iter()
            .filter(|(name, ..)| *name != "list")
            .map(|(name, h, _)| {
                let (wide, narrow) = match name {
                    "PR view" => ("· Needs my review › #4812 ", "· Needs my review › #4812 "),
                    "checks" => (
                        "· Needs my review › #4812 checks ",
                        "· Needs my review › #4812 checks ",
                    ),
                    "log" => (
                        "· Needs my review › #4812 checks › log test (linux) ",
                        "· #4812 checks › log test (linux) ",
                    ),
                    "diff" => ("· Needs my review › #4812 › diff ", "· #4812 › diff "),
                    "activity" => ("· activity ", "· activity "),
                    "landed" => ("· landed ", "· landed "),
                    "runs" => ("· landed › ccccccc runs ", "· landed › ccccccc runs "),
                    ":next" => ("· next ", "· next "),
                    ":ci" => ("· ci ", "· ci "),
                    "search" => ("· search ", "· search "),
                    _ => ("· doctor ", "· doctor "),
                };
                (name, h, wide, narrow)
            })
            .collect();
        views.extend([
            ("overlap", overlap, "· overlap ", "· overlap "),
            (
                "x-ray",
                xray_view::tree(IconSet::Unicode),
                "· Needs my review › #4812 › x-ray ",
                "· #4812 › x-ray ",
            ),
            (
                "compare",
                compare(),
                "· Needs my review › #4812 › x-ray › compare v2..after v2 ",
                "· #4812 x-ray › compare v2..after v2 ",
            ),
            (
                "versions diff",
                xray_view::compare::lines_shown_session(IconSet::Unicode),
                "› x-ray › compare v2..after v2 › diff ",
                "· #4812 compare v2..after v2 › diff ",
            ),
            (
                "path",
                xray_path_view::shown(IconSet::Unicode),
                &path,
                &path,
            ),
        ]);
        // `p` in checks opens the PR view on top of them: its step is the
        // number, never an empty step (review of #385).
        let mut checks_pr = ci_view::shown(IconSet::Unicode);
        checks_pr.press(KeyCode::Char('p'));
        let mut board_pr = ci_board::shown(IconSet::Unicode);
        board_pr.press(KeyCode::Char('j'));
        board_pr.press(KeyCode::Enter);
        board_pr.press(KeyCode::Char('p'));
        views.extend([
            (
                "checks, then p",
                checks_pr,
                "· Needs my review › #4812 checks › #4812 ",
                "· #4812 checks › #4812 ",
            ),
            (
                ":ci, checks, then p",
                board_pr,
                "· ci › #1204 checks › #1204 ",
                "· #1204 checks › #1204 ",
            ),
        ]);
        for (name, h, wide, narrow) in &views {
            let head = header(h, 200);
            assert!(head.contains(wide), "{name} at 200: {head}");
            // At 140 the crumb shows, cut in the middle when long.
            let head = header(h, 140);
            assert!(
                head.contains("torben@github.com · "),
                "{name} at 140: {head}"
            );
            let last = wide
                .trim()
                .rsplit(['›', '·'])
                .next()
                .unwrap_or_default()
                .trim();
            assert!(head.contains(last), "{name} at 140: {head}");
            let head = header(h, 80);
            assert!(head.contains(narrow), "{name} at 80: {head}");
        }
        // No step says `ci #`: the board is `ci`, the checks `checks`;
        // no step is empty.
        for (name, h, ..) in &views {
            for w in [80, 200] {
                let head = header(h, w);
                assert!(!head.contains("ci #"), "{name} at {w}: {head}");
                assert!(!head.contains("›  "), "{name} at {w}: {head}");
            }
        }
        // Narrower still, the last step alone, whole (the last two do
        // not fit).
        let (_, log, ..) = views
            .iter()
            .find(|(name, ..)| *name == "log")
            .expect("the log");
        let head = header(log, 50);
        assert!(head.contains("· log test (linux) "), "{head}");
        assert!(!head.contains("checks"), "{head}");
    }

    /// NEX-157's rule, now for the breadcrumb (NEX-253): the usual
    /// freshness words (synced, updating, STALE) never move or cut it.
    #[test]
    fn the_usual_freshness_words_move_no_crumb() {
        let list = |sync: SyncStatus| {
            Harness::new(IconSet::Unicode).with(SectionView {
                key: ngt_core::session::Section::review_queue().key,
                sync: Some(sync),
                prs: queue(),
            })
        };
        let reading = |feeds: bool, connecting: bool| {
            Update::Reading(ngt_core::session::Reading {
                pr: None,
                feeds,
                connecting,
            })
        };
        // The list: synced, updating, STALE, connecting with a 12m age.
        let fresh = list(synced(MIN, None));
        let mut updating = list(synced(3 * MIN, None));
        updating.app.update(&Update::Syncing(true));
        let stale = list(synced(3 * MIN, None));
        let mut connecting = list(synced(12 * MIN, None));
        connecting.app.update(&reading(false, true));
        // Activity with a repo that never synced, with and without a read.
        let activity = |synced: bool, read: bool| {
            let mut h = activity_view::opened(IconSet::Unicode);
            let mut f = activity_view::feed();
            f.failing = 0;
            f.synced_at_ms = Some(NOW - 30_000);
            if !synced {
                f.synced_at_ms = None;
            }
            h.app.update(&Update::Activity(Box::new(f)));
            h.app.update(&reading(read, false));
            h
        };
        // A failure whose age ticks from 9m to 10m.
        let failed = |ago: i64| list(synced(ago * MIN, Some("timed out")));
        let groups: Vec<(&str, Vec<(Harness, &str)>)> = vec![
            (
                "list",
                vec![
                    (fresh, "synced 1m ago"),
                    (updating, "updating · data from 3m ago"),
                    (stale, "STALE · data from 3m ago"),
                    (connecting, "connecting · data from 12m ago"),
                ],
            ),
            (
                "activity",
                vec![
                    (activity(true, false), "synced just now"),
                    (activity(false, false), "not all synced"),
                    (activity(false, true), "updating · not all synced"),
                ],
            ),
            (
                "failed list",
                vec![
                    (failed(9), "data from 9m ago"),
                    (failed(10), "data from 10m ago"),
                ],
            ),
        ];
        for w in (120..=200).step_by(10) {
            let keys = |h: &Harness, words: &str| {
                let screen = h.screen(w, 24);
                let head = screen.lines().next().unwrap_or_default().to_owned();
                assert!(head.contains(words), "{w}: {head}");
                // Left of the widest freshness room: the breadcrumb.
                head.chars().take(usize::from(w) - 41).collect::<String>()
            };
            for (name, states) in &groups {
                let (first, words) = &states[0];
                let want = keys(first, words);
                for (h, words) in &states[1..] {
                    assert_eq!(keys(h, words), want, "{name} at {w}: {words}");
                }
            }
        }
    }

    /// NEX-231, NEX-253: a short message keeps the breadcrumb beside it
    /// (the log at 140 columns); one too long for both takes its room.
    #[test]
    fn a_short_message_keeps_the_crumb() {
        let mut h = ci_view::with_log(IconSet::Unicode, ci_view::job_log(0));
        let head = |h: &Harness, w: u16| {
            h.screen(w, 24)
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        assert!(head(&h, 140).contains("log test"));
        h.app.update(&Update::CopyFailed {
            message: "no clipboard tool".into(),
        });
        let after = head(&h, 140);
        assert!(after.contains("no clipboard tool"), "{after}");
        assert!(after.contains("log test"), "{after}");
        let narrow = head(&h, 60);
        assert!(narrow.contains("no clipboard tool"), "{narrow}");
        assert!(!narrow.contains("log test"), "{narrow}");
    }

    /// The message goes at the next key, or after 5 s on the app's clock;
    /// the screen is as before.
    #[test]
    fn the_message_goes_at_the_next_key_or_after_five_seconds() {
        for (name, mut h, menu) in views() {
            // Frames 300 ms apart mark the diff's hunks seen (NEX-258,
            // NEX-295).
            let _ = h.screen(80, 24);
            h.app.set_now(NOW + 300);
            let _ = h.screen(80, 24);
            h.app.set_now(NOW);
            let before = h.screen(80, 24);
            copy(&mut h, menu);
            // A key that does nothing else.
            h.press(KeyCode::F(12));
            assert_eq!(h.screen(80, 24), before, "{name}: the key ends it");
            copy(&mut h, menu);
            h.app.set_now(NOW + 4_999);
            assert!(h.screen(80, 24).contains("copied"), "{name}: still there");
            assert_eq!(h.app.message_until_ms(), Some(NOW + 5_000), "{name}");
            h.app.set_now(NOW + 5_000);
            let late = h.screen(80, 24);
            assert!(!late.contains("copied"), "{name}: gone after 5 s\n{late}");
            assert_eq!(
                late.lines().skip(1).collect::<Vec<_>>(),
                before.lines().skip(1).collect::<Vec<_>>(),
                "{name}: the rows as before\n{late}"
            );
            assert_eq!(h.app.message_until_ms(), None, "{name}");
            h.app.set_now(NOW);
        }
    }

    /// A failure is red and stays until the next key: an error the user
    /// did not see is a silent failure.
    #[test]
    fn a_failure_stays_until_the_next_key() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.app.update(&Update::CopyFailed {
            message: "no clipboard tool".into(),
        });
        h.app.set_now(NOW + 60_000);
        let screen = h.screen(80, 24);
        let header = screen.lines().next().unwrap_or_default();
        assert!(header.contains(" ✗ no clipboard tool"), "{screen}");
        assert_eq!(h.app.message_until_ms(), None);
        h.press(KeyCode::F(12));
        assert!(!h.screen(80, 24).contains("no clipboard tool"));
    }

    /// Colour (`painted`): green for a copy, red for a failure; info and
    /// a healthy freshness line are dim, with no colour.
    #[test]
    fn messages_and_freshness_in_colour() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        let row = |h: &Harness| diff_view::painted(h, 80, 1);
        let healthy = row(&h);
        h.app.update(&copied());
        let copied = row(&h);
        h.app.update(&Update::CopyFailed {
            message: "no clipboard tool".into(),
        });
        let failed = row(&h);
        h.app.update(&Update::Browsing { url: URL.into() });
        let info = row(&h);
        insta::assert_snapshot!(format!(
            "healthy\n{healthy}copied\n{copied}failed\n{failed}info\n{info}"
        ));
    }

    /// Plurals (NEX-157): one repo, one event.
    #[test]
    fn counts_of_one_are_singular() {
        let mut h = activity_view::opened(IconSet::Unicode);
        let mut f = activity_view::feed();
        f.repos = 1;
        f.total = 1;
        f.hidden = 1;
        h.app.update(&Update::Activity(Box::new(f)));
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("· 1 repo · last 7 days · 1 event "),
            "{screen}"
        );
        assert!(screen.contains("1 branch event hidden"), "{screen}");
    }

    /// Colour (`painted`) of the freshness line: dim while a read runs,
    /// yellow only when past due with no read, red only for a failure.
    #[test]
    fn freshness_in_colour() {
        let list = |sync: SyncStatus| {
            Harness::themed(Theme::new(IconSet::Unicode, true)).with(SectionView {
                key: ngt_core::session::Section::review_queue().key,
                sync: Some(sync),
                prs: queue(),
            })
        };
        let head = |h: &Harness| diff_view::painted(h, 200, 1);
        let mut updating = list(synced(3 * MIN, None));
        updating.app.update(&Update::Syncing(true));
        let stale = list(synced(3 * MIN, None));
        let failed = list(synced(MIN, Some("timed out")));
        insta::assert_snapshot!(format!(
            "updating\n{}stale\n{}failed\n{}",
            head(&updating),
            head(&stale),
            head(&failed)
        ));
    }

    /// The feeds and the checks say "updating" while their read runs, and
    /// say it no longer once it ended.
    #[test]
    fn feeds_and_checks_say_updating_while_their_read_runs() {
        let reading = |pr: Option<PrId>, feeds: bool| {
            Update::Reading(ngt_core::session::Reading {
                pr,
                feeds,
                ..Default::default()
            })
        };
        let header = |h: &Harness| {
            h.screen(200, 24)
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        for (name, mut h) in [
            ("activity", activity_view::opened(IconSet::Unicode)),
            ("landed", landed_view::opened(IconSet::Unicode)),
        ] {
            // These feeds have a repo that failed: red until a read works,
            // also while the next one runs.
            h.app.update(&reading(None, true));
            let s = header(&h);
            assert!(
                s.contains("✗ data from 2m ago · sync failed"),
                "{name}: {s}"
            );
            assert!(!s.contains("updating"), "{name}: {s}");
        }
        let mut h = activity_view::opened(IconSet::Unicode);
        let mut f = activity_view::feed();
        f.failing = 0;
        h.app.update(&Update::Activity(Box::new(f)));
        h.app.update(&reading(None, true));
        assert!(
            header(&h).contains(" updating · data from 2m ago"),
            "{}",
            header(&h)
        );
        let mut h = ci_view::shown(IconSet::Unicode);
        h.app.update(&reading(Some(queue()[0].id.clone()), false));
        assert!(header(&h).contains(" updating · data from 1m ago"));
        // Another PR's read is not this one's.
        h.app.update(&reading(Some(queue()[1].id.clone()), false));
        assert!(header(&h).contains(" synced 1m ago"), "{}", header(&h));
    }

    /// A feed with a repo that never synced has no age: it says why.
    #[test]
    fn a_feed_with_an_unsynced_repo_says_so() {
        let mut h = activity_view::opened(IconSet::Unicode);
        let mut f = activity_view::feed();
        f.failing = 0;
        f.synced_at_ms = None;
        h.app.update(&Update::Activity(Box::new(f)));
        for (w, want) in [
            // Short words, to fit the usual room after "updating · " (NEX-231).
            (200, "not all synced \""),
            (80, "not all synced \""),
        ] {
            let screen = h.screen(w, 24);
            let header = screen.lines().next().unwrap_or_default();
            assert!(header.ends_with(want), "{screen}");
        }
    }

    /// The narrow room holds the longest short form whole (NEX-157).
    #[test]
    fn the_narrow_room_holds_updating_just_now() {
        let mut h = Harness::new(IconSet::Unicode).with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(0, None)),
            prs: queue(),
        });
        h.app.update(&Update::Syncing(true));
        let screen = h.screen(80, 24);
        let header = screen.lines().next().unwrap_or_default();
        assert!(header.ends_with(" updating · just now \""), "{screen}");
    }
}

/// NEX-173: change areas, the overlap map and the PR view's Shared line.
mod change_areas {
    use super::*;
    use ngt_core::files::{Area, Areas};
    use ngt_core::overlap::{ForPr, Group, Map, Member, NotKnown, Why};
    use ngt_proto::Mergeable;

    fn on_main(number: u64, title: &str, mergeable: Option<Mergeable>) -> PrSummary {
        let mut p = pr(
            "org/api-gateway",
            number,
            title,
            Some("mkoenig"),
            number as i64 * MIN,
            Some((Some(CiState::Success), Some(ReviewDecision::ReviewRequired))),
        );
        p.id.repo_db_id = 7;
        let d = p.details.as_mut().unwrap();
        d.base_ref = Some("main".into());
        d.mergeable = mergeable.map(|m| (m, NOW - 2 * MIN));
        p
    }

    fn member(pr: PrSummary) -> Member {
        Member {
            pr,
            files_at_ms: NOW - 3 * MIN,
        }
    }

    /// Two groups: three PRs that change the session code, one of them
    /// conflicting; two that change the lock file. Two PRs not known: one
    /// with more files than read, one not read yet. A failed file read.
    pub(super) fn map() -> Map {
        let a = on_main(11, "Fix token refresh race", Some(Mergeable::Conflicting));
        let b = on_main(
            12,
            "Move the session store to redis",
            Some(Mergeable::Mergeable),
        );
        let c = on_main(13, "Log session renewals", None);
        let mut d = on_main(14, "Bump the HTTP client", Some(Mergeable::Unknown));
        d.is_draft = true;
        Map {
            groups: vec![
                Group {
                    repo: "org/api-gateway".into(),
                    base: "main".into(),
                    prs: vec![member(a.clone()), member(b.clone()), member(c)],
                    paths: vec![
                        "src/session/middleware.rs".into(),
                        "src/session/refresh.rs".into(),
                        "src/session/store.rs".into(),
                        "tests/session.rs".into(),
                    ],
                },
                Group {
                    repo: "org/api-gateway".into(),
                    base: "main".into(),
                    prs: vec![member(b), member(d)],
                    paths: vec!["Cargo.lock".into()],
                },
            ],
            not_known: vec![
                NotKnown {
                    pr: on_main(15, "Rename the crate", None),
                    base: Some("main".into()),
                    why: Why::Cut {
                        listed: 100,
                        total: 412,
                    },
                },
                NotKnown {
                    pr: on_main(16, "Add a health check", None),
                    base: Some("main".into()),
                    why: Why::NotRead,
                },
            ],
            prs: 9,
            repos: 2,
            oldest_files_ms: Some(NOW - 3 * MIN),
            oldest_row_ms: Some(NOW - 2 * MIN),
            problems: vec!["github.com is rate limited; try again in 5 minutes".into()],
            read_at_ms: NOW,
        }
    }

    /// The list, then `O`: the app asks the session for the map.
    pub(super) fn asked(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('O'));
        assert!(
            commands_of(&mut h).contains(&Command::Overlap(None)),
            "asked for the map"
        );
        h
    }

    pub(super) fn shown(icons: IconSet) -> Harness {
        let mut h = asked(icons);
        h.app.update(&Update::Overlap(std::sync::Arc::new(map())));
        h
    }

    /// NEX-283: from 160 columns a PR's title stops at 72 cells, cut with
    /// the ellipsis, and the row ends sooner; a note beside the title
    /// moves no column.
    #[test]
    fn a_wide_overlap_caps_the_title_and_keeps_the_columns() {
        let mut h = asked(IconSet::Unicode);
        let mut m = map();
        m.groups[0].prs[0].pr.title = long_title();
        h.app.update(&Update::Overlap(std::sync::Arc::new(m)));
        let screen = h.screen(200, 50);
        assert_eq!(cut_cells(&screen, "A very"), 72, "{screen}");
        assert_eq!(
            col(&screen, "#15 ", "mkoenig"),
            col(&screen, "A very", "mkoenig"),
            "{screen}"
        );
        assert!(col(&screen, "A very", "mkoenig") < 130, "{screen}");
        assert!(cut_cells(&h.screen(159, 50), "A very") > 72);
    }

    #[test]
    fn overlap_80x24() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(80, 24));
    }

    /// NEX-288: a row whose files are not known keeps the author and the
    /// age in the columns of the other rows: its note is measured in
    /// cells, not bytes (`·` is two).
    #[test]
    fn not_known_rows_keep_the_columns() {
        let screen = shown(IconSet::Unicode).screen(80, 24);
        let author = col(&screen, "#11", "mkoenig");
        for row in ["#15", "#16"] {
            assert_eq!(col(&screen, row, "mkoenig"), author, "{row}\n{screen}");
        }
    }

    /// Review of #391: an age of another width (`2h ago`, `11m ago`)
    /// keeps the author column: ages take `AGO_W` cells.
    #[test]
    fn ages_keep_the_author_column() {
        let mut m = map();
        m.groups[0].prs[2].pr.updated_at_ms = NOW - 2 * HOUR;
        m.not_known[1].pr.updated_at_ms = NOW - 30_000;
        let mut h = asked(IconSet::Unicode);
        h.app.update(&Update::Overlap(std::sync::Arc::new(m)));
        let screen = h.screen(80, 24);
        let author = col(&screen, "#11", "mkoenig");
        for row in ["#13", "#16"] {
            assert_eq!(col(&screen, row, "mkoenig"), author, "{row}\n{screen}");
        }
    }

    /// NEX-259: the map in colour: the cursor in the accent, the NOT
    /// KNOWN head faint, a failed read in warn while the rows stay.
    #[test]
    fn overlap_painted() {
        let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        h.press(KeyCode::Char('O'));
        h.app.update(&Update::Overlap(std::sync::Arc::new(map())));
        insta::assert_snapshot!(super::diff_view::painted(&h, 100, 22));
    }

    #[test]
    fn overlap_200x50() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn overlap_ascii_80x24() {
        insta::assert_snapshot!(shown(IconSet::Ascii).screen(80, 24));
    }

    /// `:overlap` (the built-in alias) and `:pr overlap --repo` open the
    /// view and ask for its map; nothing in groups says so, never "no
    /// overlap" while PRs are not known.
    #[test]
    fn the_bar_opens_the_map_and_an_empty_one_says_why() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        // The binary always sets them, over the built-in ones.
        h.app.set_aliases(std::collections::BTreeMap::new());
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "overlap");
        h.press(KeyCode::Enter);
        assert!(commands_of(&mut h).contains(&Command::Overlap(None)));
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "pr overlap --repo org/api-gateway");
        h.press(KeyCode::Enter);
        assert!(commands_of(&mut h).contains(&Command::Overlap(Some("org/api-gateway".into()))));
        h.app.update(&Update::Overlap(std::sync::Arc::new(Map {
            groups: vec![],
            problems: vec![],
            ..map()
        })));
        let screen = h.screen(100, 12);
        assert!(screen.contains("No two open PRs whose files are known change the same file"));
        assert!(screen.contains("NOT KNOWN  2"), "{screen}");
    }

    /// Enter opens the chosen PR, a member or one not known; `j` moves
    /// over PRs only.
    #[test]
    fn enter_opens_the_chosen_pr() {
        let mut h = shown(IconSet::Unicode);
        let _ = h.screen(80, 24);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id().map(|id| id.number), Some(12));
        let mut h = shown(IconSet::Unicode);
        let _ = h.screen(80, 24);
        h.press(KeyCode::Char('G'));
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id().map(|id| id.number), Some(16));
    }

    fn areas(listed: u64, total: u64) -> Areas {
        Areas {
            areas: vec![
                (Area::Dir("src/session".into()), 3),
                (Area::Tests, 2),
                (Area::Generated, 1),
                (Area::Ci, 1),
            ],
            listed,
            total,
            fetched_at_ms: NOW - 3 * MIN,
        }
    }

    /// The PR view: its areas, and the open PRs on its base that change
    /// the same files.
    fn pr_view(areas: Option<Areas>, overlap: Option<ForPr>) -> PrView {
        let mut v = with_detail(MIN);
        let d = v.summary.details.as_mut().unwrap();
        d.base_ref = Some("main".into());
        d.mergeable = Some((Mergeable::Conflicting, NOW - 2 * MIN));
        d.areas = areas;
        v.overlap = overlap;
        v
    }

    fn sharing() -> ForPr {
        ForPr {
            base: "main".into(),
            with: vec![
                (
                    on_main(12, "Move the session store to redis", None),
                    vec![
                        "src/session/refresh.rs".into(),
                        "src/session/store.rs".into(),
                    ],
                ),
                (
                    on_main(13, "Log session renewals", None),
                    vec!["src/session/refresh.rs".into()],
                ),
            ],
            compared: 6,
            not_known: 2,
            complete: true,
        }
    }

    #[test]
    fn pr_view_areas_and_shared_80x24() {
        let h = opened_with(pr_view(Some(areas(7, 7)), Some(sharing())));
        insta::assert_snapshot!(h.screen(80, 24));
    }

    /// A cut list: the areas say how much they count, and "none in
    /// common" names only the files compared.
    #[test]
    fn pr_view_cut_list_200x50() {
        let overlap = ForPr {
            with: vec![],
            not_known: 0,
            complete: false,
            ..sharing()
        };
        let h = opened_with(pr_view(Some(areas(100, 412)), Some(overlap)));
        // One column: the facts column would wrap these lines (NEX-294).
        let screen = h.screen(159, 50);
        assert!(screen.contains("(first 100 of 412 files)"), "{screen}");
        assert!(screen.contains("none of its first 100 files in common with 6 other open PRs"));
        assert!(!screen.contains("no file in common"));
        insta::assert_snapshot!(h.screen(200, 50));
    }

    /// Not read for the head: unknown, never "none".
    #[test]
    fn pr_view_not_known_ascii() {
        let mut h = Harness::new(IconSet::Ascii).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(pr_view(None, None))));
        let screen = h.screen(80, 24);
        assert!(screen.contains("Areas   ? not known (files not read for this head yet)"));
        assert!(screen.contains("Shared  ? not known"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    /// Every list whole and nothing in common: said, with how many PRs.
    /// A failed file read is said in the Areas line.
    #[test]
    fn no_overlap_is_said_only_when_known_and_a_failed_read_says_why() {
        let none = ForPr {
            with: vec![],
            not_known: 0,
            ..sharing()
        };
        let mut h = opened_with(pr_view(Some(areas(7, 7)), Some(none)));
        let screen = h.screen(120, 24);
        assert!(
            screen.contains("Shared  no file in common with 6 other open PRs on main"),
            "{screen}"
        );
        let alone = ForPr {
            with: vec![],
            compared: 0,
            not_known: 0,
            ..sharing()
        };
        h.app.update(&Update::Pr(Box::new(pr_view(
            Some(areas(7, 7)),
            Some(alone),
        ))));
        assert!(
            h.screen(120, 24)
                .contains("no other open PR on main in your sections")
        );
        let unknown = ForPr {
            with: vec![],
            compared: 0,
            not_known: 3,
            ..sharing()
        };
        h.app.update(&Update::Pr(Box::new(pr_view(
            Some(areas(7, 7)),
            Some(unknown),
        ))));
        let screen = h.screen(120, 24);
        assert!(
            screen
                .contains("no file in common with 0 other open PRs on main · 3 open PRs not known"),
            "{screen}"
        );
        h.app.update(&Update::FilesFailed {
            id: pr_view(None, None).summary.id,
            message: "github.com timed out".into(),
        });
        assert!(
            h.screen(120, 24)
                .contains("files not read: github.com timed out")
        );
    }

    /// From 220 columns the list shows the area with the most files.
    #[test]
    fn list_area_column_240x16() {
        let mut rows = normal();
        rows.prs[0].details.as_mut().unwrap().areas = Some(areas(7, 7));
        rows.prs[2].details.as_mut().unwrap().areas = Some(areas(100, 412));
        let h = Harness::new(IconSet::Unicode).with(rows);
        let screen = h.screen(240, 16);
        assert!(screen.contains("AREA"));
        assert!(screen.contains("src/session/ +3"), "{screen}");
        assert!(!h.screen(219, 16).contains("AREA"));
        insta::assert_snapshot!(screen);
    }
}

/// NEX-167: merge (`m`), close and reopen (`x`), and a review request from
/// anyone the repo can assign (`R`). Each asks first; only `y` sends.
mod merge_writes {
    use super::writes::{context, loaded, prepared};
    use super::*;
    use ngt_core::merge::{Blocker, Verdict};
    use ngt_core::review::{
        MergeContext, MergeLine, MergeMethod, Reviewer, WriteContext, WriteKind,
    };

    fn sent(h: &mut Harness) -> Vec<ngt_core::review::Write> {
        commands_of(h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Write(w) => Some(*w),
                _ => None,
            })
            .collect()
    }

    /// What the session sends for a ready PR on a repo that squashes.
    pub(super) fn ready() -> WriteContext {
        WriteContext {
            state: Some(ngt_proto::PrState::Open),
            merge: Some(MergeContext {
                default_method: Some(MergeMethod::Squash),
                allowed: vec![MergeMethod::Squash],
                ..MergeContext::default()
            }),
            line: Some(MergeLine {
                head: Some("0123456789abcdef".into()),
                verdict: Verdict::Ready,
                blockers: vec![],
                sees_all: true,
                in_stack: Some(false),
            }),
            ..context(vec![])
        }
    }

    pub(super) fn merging(icons: IconSet) -> Harness {
        let mut h = if icons == IconSet::Unicode {
            loaded()
        } else {
            let mut a = Harness::new(icons).with(normal());
            a.press(KeyCode::Enter);
            let mut v = with_detail(MIN);
            v.summary.details.as_mut().unwrap().head_sha = Some("0123456789abcdef".into());
            a.app.update(&Update::Pr(Box::new(v)));
            let _ = commands_of(&mut a);
            a
        };
        h.press(KeyCode::Char('m'));
        assert_eq!(prepared(&mut h, ready()), WriteKind::Merge);
        h
    }

    /// The dialog says how the PR merges and that it is bound to the
    /// head; `y` sends that merge once.
    #[test]
    fn m_merges_the_repos_way_after_asking() {
        let mut h = merging(IconSet::Unicode);
        let screen = h.screen(80, 24);
        assert!(screen.contains("Merge"), "{screen}");
        assert!(screen.contains("squash merge"), "{screen}");
        insta::assert_snapshot!("confirm_merge_80x24", screen);
        insta::assert_snapshot!("confirm_merge_200x50", h.screen(200, 50));
        insta::assert_snapshot!(
            "confirm_merge_ascii_80x24",
            merging(IconSet::Ascii).screen(80, 24)
        );
        assert!(sent(&mut h).is_empty(), "nothing before y");
        h.press(KeyCode::Char('y'));
        let w = sent(&mut h);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].kind, WriteKind::Merge);
        assert_eq!(w[0].context.head_oid, "0123456789abcdef");
        h.app.update(&Update::Written {
            target: w[0].target.clone(),
            kind: WriteKind::Merge,
            refresh_failed: None,
        });
        let screen = h.screen(120, 24);
        assert!(
            screen.contains("merged org/api-gateway#4812; the PR below is fresh"),
            "{screen}"
        );
    }

    /// A merge the session refused shows why in the dialog; nothing can
    /// be sent from it.
    #[test]
    fn a_refused_merge_says_why_and_sends_nothing() {
        let mut h = loaded();
        h.press(KeyCode::Char('m'));
        let target = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Prepare { target, .. } => Some(target),
                _ => None,
            })
            .expect("a prepare");
        let why = ngt_core::merge::words(&Verdict::Blocked, &[Blocker::ChangesRequested]);
        h.app.update(&Update::WriteFailed {
            target,
            kind: WriteKind::Merge,
            message: why,
            unknown: false,
            refresh_failed: None,
        });
        let screen = h.screen(80, 24);
        assert!(screen.contains("blocked: changes requested"), "{screen}");
        insta::assert_snapshot!("merge_refused_80x24", screen);
        h.press(KeyCode::Char('y'));
        assert!(sent(&mut h).is_empty());
    }

    /// `x` closes an open PR, after asking.
    #[test]
    fn x_closes_after_asking() {
        let mut h = loaded();
        h.press(KeyCode::Char('x'));
        let ctx = WriteContext {
            state: Some(ngt_proto::PrState::Open),
            ..context(vec![])
        };
        assert_eq!(prepared(&mut h, ctx), WriteKind::Close);
        assert!(h.screen(80, 24).contains("Close"));
        h.press(KeyCode::Char('y'));
        assert_eq!(sent(&mut h)[0].kind, WriteKind::Close);
    }

    /// `m` in the list opens the PR, then its merge dialog.
    #[test]
    fn m_in_the_list_opens_the_pr_and_its_merge_dialog() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('m'));
        let cmds = commands_of(&mut h);
        assert!(
            cmds.iter().any(|c| matches!(c, Command::Open(_))),
            "{cmds:?}"
        );
        assert!(!cmds.iter().any(|c| matches!(c, Command::Prepare { .. })));
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        assert_eq!(prepared(&mut h, ready()), WriteKind::Merge);
        assert!(h.app.dialog_open());
        h.app.set_read_only(true);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('m'));
        assert!(h.screen(120, 24).contains("read-only"));
    }

    /// `R` offers past reviewers first, marked, then anyone the repo can
    /// assign; the picked one is sent.
    #[test]
    fn r_asks_anyone_the_repo_can_assign() {
        let r = |login: &str| Reviewer {
            login: login.into(),
            id: format!("U_{login}"),
        };
        let open = |icons| {
            let mut h = if icons == IconSet::Unicode {
                loaded()
            } else {
                let mut a = Harness::new(icons).with(normal());
                a.press(KeyCode::Enter);
                let mut v = with_detail(MIN);
                v.summary.details.as_mut().unwrap().head_sha = Some("0123456789abcdef".into());
                a.app.update(&Update::Pr(Box::new(v)));
                let _ = commands_of(&mut a);
                a
            };
            h.press(KeyCode::Char('R'));
            let ctx = WriteContext {
                candidates: vec![r("mona"), r("octo")],
                candidates_more: 3,
                ..context(vec![r("lena")])
            };
            prepared(&mut h, ctx);
            h
        };
        let mut h = open(IconSet::Unicode);
        let screen = h.screen(80, 24);
        assert!(screen.contains("lena (reviewed)"), "{screen}");
        assert!(screen.contains("3 more"), "{screen}");
        insta::assert_snapshot!("pick_anyone_80x24", screen);
        insta::assert_snapshot!("pick_anyone_200x50", h.screen(200, 50));
        insta::assert_snapshot!(
            "pick_anyone_ascii_80x24",
            open(IconSet::Ascii).screen(80, 24)
        );
        h.press(KeyCode::Down);
        h.press(KeyCode::Enter);
        h.press(KeyCode::Char('y'));
        let w = sent(&mut h).pop().expect("sent");
        assert_eq!(w.kind, WriteKind::RequestReview);
        assert_eq!(w.reviewer.map(|r| r.id).as_deref(), Some("U_mona"));
    }
}

/// NEX-159: `/` in the feeds, with each feed's own fields. The row at the
/// bottom counts what passes of what was read; a value that is not known
/// is in neither a term nor its negation.
mod feed_filters {
    use super::*;

    /// NEX-271 (founder 2026-11-01): `/` on an applied filter, a change,
    /// then Esc puts the applied filter back and leaves the input; a
    /// second Esc clears the filter. A new filter's Esc clears it.
    #[test]
    fn esc_while_refining_puts_the_filter_back() {
        type Open = fn(IconSet) -> Harness;
        fn list(icons: IconSet) -> Harness {
            Harness::new(icons).with(normal())
        }
        for (name, open) in [
            ("list", list as Open),
            ("activity", super::activity_view::opened as Open),
            ("landed", super::landed_view::opened as Open),
            ("next", super::next_view::with_queue as Open),
            ("ci_board", super::ci_board::shown as Open),
        ] {
            // The view below the large header, whose hints can change order.
            let body = |h: &Harness| -> String {
                let screen = h.screen(200, 50);
                let lines: Vec<&str> = screen.lines().collect();
                let head = lines
                    .iter()
                    .position(|l| l.contains("CONTEXT"))
                    .unwrap_or(0);
                let end = head
                    + lines[head..]
                        .iter()
                        .position(|l| l.trim_matches(['"', ' ']).is_empty())
                        .unwrap_or(0);
                lines[end..].join("\n")
            };
            let mut h = open(IconSet::Unicode);
            h.press(KeyCode::Char('/'));
            h.app.handle_paste("repo:org");
            h.press(KeyCode::Enter);
            let applied = body(&h);
            h.press(KeyCode::Char('/'));
            h.app.handle_paste("zzz");
            assert!(h.screen(200, 50).contains("repo:orgzzz"), "{name}");
            h.press(KeyCode::Esc);
            assert_eq!(body(&h), applied, "{name}: the filter as it was");
            h.press(KeyCode::Esc);
            let cleared = h.screen(200, 50);
            assert!(!cleared.contains("repo:org"), "{name}: {cleared}");
            // A new filter: Esc clears it at once.
            h.press(KeyCode::Char('/'));
            h.app.handle_paste("repo:org");
            h.press(KeyCode::Esc);
            assert!(!h.screen(200, 50).contains("repo:org"), "{name}");
        }
    }

    #[test]
    fn an_invalid_filter_stays_open_after_enter() {
        type Open = fn(IconSet) -> Harness;
        fn list(icons: IconSet) -> Harness {
            Harness::new(icons).with(normal())
        }
        for (name, open) in [
            ("list", list as Open),
            ("activity", super::activity_view::opened as Open),
            ("landed", super::landed_view::opened as Open),
            ("next", super::next_view::with_queue as Open),
            ("ci_board", super::ci_board::shown as Open),
        ] {
            for good in ["", "repo:org"] {
                let mut h = open(IconSet::Unicode);
                h.press(KeyCode::Char('/'));
                h.app.handle_paste(good);
                h.app.handle_paste(" state:x");
                h.press(KeyCode::Enter);
                let screen = h.screen(200, 50);
                assert!(
                    screen.contains("unknown filter `state:`"),
                    "{name}: {screen}"
                );
                // A letter is still input, so q cannot quit after the error.
                h.press(KeyCode::Char('q'));
                assert!(!h.app.should_quit(), "{name}");
                // Correct the error without reopening or losing the good term.
                for _ in 0.." state:xq".len() {
                    h.press(KeyCode::Backspace);
                }
                h.press(KeyCode::Enter);
                let screen = h.screen(200, 50);
                assert!(!screen.contains("unknown filter"), "{name}: {screen}");
                assert_eq!(screen.contains("[repo:org]"), !good.is_empty(), "{name}");
            }
        }
    }

    #[test]
    fn facet_picker_snapshots() {
        type Open = fn(IconSet) -> Harness;
        for (name, open) in [
            ("activity", super::activity_view::opened as Open),
            ("landed", super::landed_view::opened as Open),
            ("next", super::next_view::with_queue as Open),
            ("ci_board", super::ci_board::shown as Open),
        ] {
            for (icons, width, height, suffix) in [
                (IconSet::Unicode, 80, 24, "80x24"),
                (IconSet::Unicode, 200, 50, "200x50"),
                (IconSet::Ascii, 80, 24, "ascii_80x24"),
            ] {
                let mut h = open(icons);
                h.press(KeyCode::Char('f'));
                insta::assert_snapshot!(format!("{name}_facets_{suffix}"), h.screen(width, height));
            }
        }
    }

    #[test]
    fn facet_picker_works_in_each_filtered_view() {
        type Open = fn(IconSet) -> Harness;
        let views: [(Open, &str, &str); 4] = [
            (super::activity_view::opened, "actor:lena-s", "(2 of 7)"),
            (super::landed_view::opened, "ci:fail", "(1 of 5)"),
            (super::next_view::with_queue, "reason:re-review", "(2 of 6)"),
            (super::ci_board::shown, "kind:queue", "(1 of 8)"),
        ];
        for (open, word, expected) in views {
            let mut h = open(IconSet::Unicode);
            h.press(KeyCode::Char('f'));
            assert!(h.screen(200, 50).contains("enter add or remove"), "{word}");
            type_text(&mut h, word);
            h.press(KeyCode::Enter);
            assert_eq!(count(&h.screen(200, 50)), expected, "{word}");
            // Reopen on the same value, without the popup's typed text.
            h.press(KeyCode::Char('f'));
            h.press(KeyCode::Esc);
            h.press(KeyCode::Char('f'));
            h.press(KeyCode::Enter);
            assert!(!h.screen(200, 50).contains("esc clears"), "{word}");
        }
    }

    #[test]
    fn facet_picker_opens_when_the_filter_hides_every_row() {
        type Open = fn(IconSet) -> Harness;
        for (name, open) in [
            ("activity", super::activity_view::opened as Open),
            ("landed", super::landed_view::opened as Open),
            ("next", super::next_view::with_queue as Open),
            ("ci_board", super::ci_board::shown as Open),
        ] {
            let mut h = open(IconSet::Unicode);
            h.press(KeyCode::Char('/'));
            h.app.handle_paste("repo:no-such-repository");
            h.press(KeyCode::Enter);
            assert!(count(&h.screen(80, 24)).starts_with("(0 of "), "{name}");
            h.press(KeyCode::Char('f'));
            let screen = h.screen(80, 24);
            assert!(screen.contains("Nothing to filter by"), "{name}: {screen}");
            // The first Esc closes only the picker. The next clears the filter.
            h.press(KeyCode::Esc);
            assert!(h.screen(80, 24).contains("esc clears"), "{name}");
            h.press(KeyCode::Esc);
            assert!(!h.screen(80, 24).contains("esc clears"), "{name}");
        }
    }

    #[test]
    fn a_background_feed_update_keeps_the_chosen_filter_value() {
        let mut h = super::activity_view::opened(IconSet::Unicode);
        h.press(KeyCode::Char('f'));
        h.app.handle_paste("actor:");
        h.press(KeyCode::Down); // lena-s, after BagToad in the equal counts.
        let mut feed = super::activity_view::feed();
        feed.rows[0].event.actor_login = Some("lena-s".into());
        h.app.update(&Update::Activity(Box::new(feed)));
        h.press(KeyCode::Enter);
        let screen = h.screen(80, 24);
        assert!(screen.contains("[actor:lena-s]"), "{screen}");
        assert_eq!(count(&screen), "(3 of 7)");
    }

    /// `line` applied with `/` and Enter on the view `open` gives.
    fn filtered(open: fn(IconSet) -> Harness, line: &str) -> String {
        let mut h = open(IconSet::Unicode);
        h.press(KeyCode::Char('/'));
        h.app.handle_paste(line);
        h.press(KeyCode::Enter);
        h.screen(200, 50)
    }

    /// The count on the filter's row: `(2 of 7)`.
    fn count(screen: &str) -> String {
        let row = screen
            .lines()
            .find(|l| l.contains(" of ") && l.contains("esc clears"))
            .unwrap_or_else(|| panic!("no filter row in\n{screen}"));
        let from = row.rfind('(').unwrap();
        row[from..=row[from..].find(')').unwrap() + from].to_owned()
    }

    #[test]
    fn activity_filters_by_actor_kind_ref_pr_and_new() {
        let open = super::activity_view::opened;
        let s = filtered(open, "@lena-s");
        assert_eq!(count(&s), "(2 of 7)", "{s}");
        assert!(s.contains("fix-race") && !s.contains("BagToad"), "{s}");
        assert!(s.contains("/[@lena-s] (2 of 7)"), "{s}");
        assert_eq!(count(&filtered(open, "-kind:push")), "(3 of 7)");
        assert_eq!(count(&filtered(open, "kind:merge|queue-merge")), "(2 of 7)");
        assert_eq!(count(&filtered(open, "ref:main")), "(2 of 7)");
        assert_eq!(count(&filtered(open, "pr:4812")), "(1 of 7)");
        // Four events name no PR: not known, so not "not 4812".
        assert_eq!(count(&filtered(open, "-pr:4812")), "(2 of 7)");
        assert_eq!(count(&filtered(open, "is:new org:org")), "(2 of 7)");
        let s = filtered(open, "-org:org|cli");
        assert!(s.contains("No event matches /-org:org|cli"), "{s}");
        // Esc clears the filter; then Esc goes back as before.
        let mut h = open(IconSet::Unicode);
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "kind:pushed");
        let s = h.screen(200, 50);
        assert!(s.contains("unknown `kind:pushed`"), "{s}");
        h.press(KeyCode::Enter);
        h.press(KeyCode::Esc);
        assert!(!h.screen(200, 50).contains("esc clears"));
    }

    #[test]
    fn landed_filters_by_ci_pr_and_release() {
        let open = super::landed_view::opened;
        assert_eq!(count(&filtered(open, "ci:fail")), "(1 of 5)");
        // d's CI is not known: in neither side.
        assert_eq!(count(&filtered(open, "-ci:fail")), "(3 of 5)");
        assert_eq!(count(&filtered(open, "-pr:4812")), "(3 of 5)");
        assert_eq!(count(&filtered(open, "is:direct")), "(2 of 5)");
        assert_eq!(count(&filtered(open, "-is:released")), "(2 of 5)");
        assert_eq!(count(&filtered(open, "repo:web-app hotfix")), "(2 of 5)");
    }

    #[test]
    fn next_filters_by_reason_new_and_ci() {
        let open = super::next_view::with_queue;
        let s = filtered(open, "reason:re-review");
        assert_eq!(count(&s), "(2 of 6)", "{s}");
        assert_eq!(numbers_on(&s), [4812, 1204], "{s}");
        assert_eq!(count(&filtered(open, "is:new")), "(1 of 6)");
        // Not read: no side; GitHub's "read" is "nothing new known".
        assert_eq!(count(&filtered(open, "-is:new")), "(1 of 6)");
        // 2210's CI was never read.
        assert_eq!(count(&filtered(open, "-ci:fail")), "(3 of 6)");
        // The filter stays on the other tab.
        let mut h = open(IconSet::Unicode);
        h.press(KeyCode::Char('/'));
        h.app.handle_paste("@nobody");
        h.press(KeyCode::Enter);
        h.press(KeyCode::Char('2'));
        assert_eq!(count(&h.screen(200, 50)), "(0 of 1)");
    }

    #[test]
    fn ci_board_filters_by_kind_ci_and_author() {
        let open = super::ci_board::shown;
        assert_eq!(count(&filtered(open, "ci:fail")), "(4 of 8)");
        assert_eq!(count(&filtered(open, "-ci:fail")), "(4 of 8)");
        let s = filtered(open, "kind:queue");
        assert_eq!(count(&s), "(1 of 8)", "{s}");
        assert!(s.contains("4 items hidden by the filter"), "{s}");
        assert!(s.contains("3 items hidden by the filter"), "{s}");
        assert_eq!(count(&filtered(open, "@sam-k")), "(3 of 8)");
        assert_eq!(count(&filtered(open, "org:cli")), "(1 of 8)");
    }

    /// The filter's row while typing and once applied.
    #[test]
    fn feed_filter_snapshots() {
        type Open = fn(IconSet) -> Harness;
        let views: [(&str, Open, &str); 4] = [
            (
                "activity",
                super::activity_view::opened,
                "org:org -kind:push",
            ),
            ("landed", super::landed_view::opened, "-ci:fail @lena-s"),
            (
                "next",
                super::next_view::with_queue,
                "reason:re-review|blocked",
            ),
            ("ci_board", super::ci_board::shown, "-kind:branch"),
        ];
        for (view, open, line) in views {
            for (size, icons, w, ht) in [
                ("80x24", IconSet::Unicode, 80, 24),
                ("200x50", IconSet::Unicode, 200, 50),
                ("ascii_80x24", IconSet::Ascii, 80, 24),
            ] {
                let mut h = open(icons);
                h.press(KeyCode::Char('/'));
                h.app.handle_paste(line);
                if size == "80x24" {
                    insta::assert_snapshot!(format!("{view}_typing_{size}"), h.screen(w, ht));
                }
                h.press(KeyCode::Enter);
                insta::assert_snapshot!(format!("{view}_filtered_{size}"), h.screen(w, ht));
            }
        }
    }
}

/// NEX-191: a newer release shows in the header, but never over a
/// failure the user has not seen yet.
#[test]
fn a_new_release_shows_in_the_header_but_not_over_a_failure() {
    let mut h = Harness::new(IconSet::Unicode).with(normal());
    // Both texts fit whole in an 80-column header (review of #211).
    for text in [
        "ngt 10.20.30 is out: brew upgrade ngt",
        "ngt 10.20.30 is out; quit to see the link",
    ] {
        h.app.update(&Update::NewVersion { text: text.into() });
        assert!(h.screen(80, 24).contains(text), "{}", h.screen(80, 24));
    }
    let text = "ngt 0.4.0 is out: brew upgrade ngt";
    h.app.update(&Update::NewVersion { text: text.into() });
    h.press(KeyCode::Char('j'));
    assert!(!h.screen(120, 24).contains("0.4.0 is out"));

    h.app.update(&Update::BrowseFailed {
        message: "cannot open the browser: no browser opener found (xdg-open)".into(),
    });
    h.app.update(&Update::NewVersion { text: text.into() });
    let screen = h.screen(120, 24);
    assert!(screen.contains("cannot open the browser"), "{screen}");
    assert!(!screen.contains("0.4.0 is out"), "{screen}");
}

/// NEX-201: the PR view counts comments in words that are true: one
/// comment, not "1 comments".
#[test]
fn one_comment_is_one_comment() {
    let mut view = with_detail(60_000);
    view.summary.comments_count = 1;
    let screen = opened_with(view).screen(120, 30);
    assert!(screen.contains("· 1 comment ·"), "{screen}");
    let mut view = with_detail(60_000);
    view.summary.comments_count = 3;
    assert!(opened_with(view).screen(120, 30).contains("· 3 comments ·"));
}

/// NEX-194: a body that starts with its own "Description" heading (PR
/// templates) shows the word once, under ngt's label. Another heading
/// stays.
#[test]
fn a_description_heading_is_not_shown_twice() {
    let view = |body: &str| {
        let mut v = with_detail(60_000);
        v.body = body.into();
        v.doc = std::sync::Arc::new(ngt_core::markdown::Doc::parse(body));
        v
    };
    let screen = opened_with(view("## Description\n\nAdds a mutex.")).screen(120, 40);
    assert_eq!(
        screen.to_lowercase().matches("description").count(),
        1,
        "{screen}"
    );
    assert!(screen.contains("Adds a mutex."), "{screen}");
    let screen = opened_with(view("## Summary\n\nAdds a mutex.")).screen(120, 40);
    assert!(screen.contains("Summary"), "{screen}");
}

/// NEX-33: `:xray pr` and `T`: the PR as a tree of commits, files and
/// threads, each node with its open threads.
mod xray_view {
    use super::*;
    use ngt_core::xray::{Commit, CommitFile, CommitFiles, CommitList, Stored};

    pub(super) fn oid(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn commit(c: char, headline: &str, files: Option<u64>) -> Commit {
        Commit {
            oid: oid(c),
            headline: headline.into(),
            author_name: Some("Lena S".into()),
            author_login: (c != 'c').then(|| "lena-s".into()),
            authored_at_ms: Some(NOW - 3 * DAY),
            committed_at_ms: NOW - 2 * DAY,
            additions: 12,
            deletions: 3,
            changed_files: files,
            facts: None,
        }
    }

    /// The queue's first PR with three threads: one on commit b, one on a
    /// commit a force push removed, one stored before thread commits.
    pub(super) fn pr() -> PrView {
        let mut v = with_detail(MIN);
        let d = v.detail.as_mut().unwrap();
        let mut old = d.threads[0].clone();
        old.node_id = "T_3".into();
        old.path = "src/old.rs".into();
        old.comments.truncate(1);
        // A suggestion: its row shows the words after the fence.
        old.comments[0].body = "```suggestion\nlet guard = lock.lock();\n```".into();
        d.threads.push(old);
        d.threads_total = 3;
        d.thread_commits = [
            ("T_1".to_owned(), Some(oid('b'))),
            ("T_2".to_owned(), Some(oid('9'))),
        ]
        .into();
        if let Some(x) = v.summary.details.as_mut() {
            x.head_sha = Some(oid('c'));
        }
        v
    }

    pub(super) fn stored() -> Stored {
        let file = |path: &str, status: &str, adds| CommitFile {
            path: path.into(),
            previous_path: None,
            status: ngt_core::diff::FileStatus::parse(status),
            lines: Some(ngt_core::xray::LineCounts {
                additions: adds,
                deletions: 1,
            }),
            patch: None,
        };
        Stored {
            commits: Some(CommitList {
                head_oid: oid('c'),
                commits: vec![
                    commit('a', "Add the session lock", Some(2)),
                    commit('b', "Hold the lock only across the read", Some(2)),
                    commit('c', "Say why in the docs", None),
                ],
                total: 3,
                fetched_at_ms: NOW - MIN,
                versions: None,
            }),
            versions: None,
            files: [(
                oid('b'),
                CommitFiles {
                    files: vec![
                        file("src/session.rs", "modified", 2),
                        file("src/lock.rs", "added", 3),
                    ],
                    complete: true,
                    fetched_at_ms: NOW - MIN,
                    patches: false,
                },
            )]
            .into(),
        }
    }

    /// The PR view, `T`, and the session's answer.
    pub(super) fn tree(icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(pr())));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('T'));
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Xray { id, refresh: false } => Some(id),
                _ => None,
            })
            .expect("T asks for the tree");
        h.app.update(&Update::Xray {
            id,
            stored: std::sync::Arc::new(stored()),
            reading: false,
            files_of: None,
        });
        h
    }

    /// NEX-283: from 160 columns a commit's title stops at 72 cells, cut
    /// with the ellipsis, and the author takes its cells. A version's
    /// rows keep the same columns, though they start further in.
    #[test]
    fn a_wide_tree_caps_the_title_and_widens_the_author() {
        let mut s = stored();
        let list = s.commits.as_mut().unwrap();
        list.commits[0].headline = long_title();
        list.commits[0].author_login = Some("copilot-swe-agent-of-org".into());
        let mut h = tree(IconSet::Unicode);
        h.app.update(&Update::Xray {
            id: pr().summary.id,
            stored: std::sync::Arc::new(s),
            reading: false,
            files_of: None,
        });
        let screen = h.screen(200, 50);
        assert_eq!(cut_cells(&screen, "A very"), 71, "{screen}");
        assert!(screen.contains("copilot-swe-agent-of-org"), "{screen}");
        let screen = h.screen(159, 50);
        assert!(!screen.contains("copilot-swe-agent-of-org"), "{screen}");
        assert!(cut_cells(&screen, "A very") > 71, "{screen}");

        let (plain, versions) = (
            unfolded(IconSet::Unicode).screen(200, 50),
            versions_unfolded(IconSet::Unicode).screen(200, 50),
        );
        assert_eq!(
            col(&plain, "aaaaaaa Add", "3d ago"),
            col(&versions, "aaaaaaa Add", "3d ago"),
            "{plain}\n{versions}"
        );
    }

    /// Commit b, the gone commit and the unknown threads unfolded.
    /// NEX-257 audit: PgDn and PgUp page the x-ray, as every long view
    /// (keys.md). Here the rows fit on one page: PgDn goes to the last.
    #[test]
    fn page_keys_move_the_tree() {
        // The selection's row, from the cursor that follows it (NEX-85).
        // `unfolded` ends on the last row: start from the first.
        let at = |keys: &[KeyCode]| {
            let mut h = unfolded(IconSet::Unicode);
            h.app.set_cursor(ngt_core::config::Cursor::Selection);
            let _ = h.screen(80, 24);
            h.press(KeyCode::Char('g'));
            for k in keys {
                h.press(*k);
            }
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal.draw(|f| h.app.render(f)).unwrap();
            terminal.backend().cursor_position().y
        };
        let first = at(&[]);
        let last = at(&[KeyCode::Char('G')]);
        assert_ne!(first, last);
        assert_eq!(at(&[KeyCode::PageDown]), last);
        assert_eq!(at(&[KeyCode::PageDown, KeyCode::PageUp]), first);
    }

    pub(super) fn unfolded(icons: IconSet) -> Harness {
        let mut h = tree(icons);
        for k in "jl"
            .chars()
            .chain("jjjjj".chars())
            .chain("lG".chars())
            .chain(['l'])
        {
            h.press(KeyCode::Char(k));
        }
        h
    }

    #[test]
    fn tree_80x24() {
        insta::assert_snapshot!(unfolded(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn tree_120x35() {
        insta::assert_snapshot!(unfolded(IconSet::Unicode).screen(120, 35));
    }

    #[test]
    fn tree_200x50() {
        insta::assert_snapshot!(unfolded(IconSet::Unicode).screen(200, 50));
    }

    /// NEX-288: the commit rows line up in columns, as landed's: each
    /// commit's author, age, size and files start in one column, also
    /// under a version, whose rows start two cells further in.
    #[test]
    fn commit_rows_line_up_in_columns() {
        for h in [
            unfolded(IconSet::Unicode),
            versions_unfolded(IconSet::Unicode),
        ] {
            for (w, rows) in [(80, 30), (120, 45), (200, 50)] {
                let screen = h.screen(w, rows);
                let at = |row: &str, word: &str| col(&screen, row, word);
                let (age, size) = (at("aaaaaaa Add", "3d ago"), at("aaaaaaa Add", "+12"));
                for row in ["bbbbbbb Hold", "ccccccc Say"] {
                    assert_eq!(at(row, "3d ago"), age, "{w}: {row}\n{screen}");
                    assert_eq!(at(row, "+12"), size, "{w}: {row}\n{screen}");
                    assert_eq!(
                        at(row, " files"),
                        at("aaaaaaa Add", " files"),
                        "{w}\n{screen}"
                    );
                }
                assert_eq!(
                    at("ccccccc Say", "Lena S"),
                    at("aaaaaaa Add", "lena-s"),
                    "{w}\n{screen}"
                );
            }
        }
    }

    #[test]
    fn tree_ascii_80x24() {
        insta::assert_snapshot!(unfolded(IconSet::Ascii).screen(80, 24));
    }

    /// Folded, each commit counts its open threads; the gone commit and
    /// the unknown ones are their own nodes, never under another commit.
    #[test]
    fn every_node_counts_its_open_threads() {
        let screen = tree(IconSet::Unicode).screen(120, 24);
        let line = |text: &str| {
            screen
                .lines()
                .find(|l| l.contains(text))
                .unwrap_or_else(|| panic!("no `{text}` in\n{screen}"))
                .to_owned()
        };
        assert!(line("3 commits · 3 threads, 2 open").contains("#4812"));
        assert!(line("Hold the lock").contains("◉ 1 open"));
        assert!(!line("Add the session lock").contains('◉'));
        assert!(line("no longer in the PR").contains("✓ 1"));
        assert!(line("commit not known").contains("◉ 1 open"));
        assert!(
            line("Say why in the docs").contains("? files"),
            "unknown, never 0"
        );
        assert!(line("commits read 1m ago").starts_with("\" commits read"));
    }

    /// The first unfold of a commit reads its files, once; a failure says
    /// so under the commit and Enter tries again.
    #[test]
    fn unfolding_a_commit_reads_its_files() {
        let mut h = tree(IconSet::Unicode);
        h.press(KeyCode::Char('l'));
        let asked = |h: &mut Harness| {
            commands_of(h)
                .into_iter()
                .filter(|c| matches!(c, Command::CommitFiles { .. }))
                .count()
        };
        assert_eq!(asked(&mut h), 1);
        assert!(h.screen(100, 24).contains("reading files"));
        h.press(KeyCode::Char('h'));
        h.press(KeyCode::Char('l'));
        assert_eq!(asked(&mut h), 0, "read once while it runs");
        let id = with_detail(MIN).summary.id;
        h.app.update(&Update::XrayFailed {
            id,
            oid: Some(oid('a')),
            message: "rate limited by github.com".into(),
        });
        assert!(
            h.screen(120, 24)
                .contains("reading files failed: rate limited")
        );
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Enter);
        assert_eq!(asked(&mut h), 1, "enter tries again");
    }

    /// Enter on a thread opens the diff at its line with the thread open
    /// and chosen; Enter on a file opens the diff at the file.
    #[test]
    fn enter_opens_the_diff_at_a_thread_or_file() {
        let mut h = unfolded(IconSet::Unicode);
        // Back to commit b's first thread: b, its file, the thread.
        h.press(KeyCode::Char('g'));
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        h.press(KeyCode::Enter);
        assert_eq!(h.app.view_name(), "Diff");
        let id = with_detail(MIN).summary.id;
        h.app.update(&Update::Diff {
            id: id.clone(),
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(diff_view::sample())),
            current: true,
        });
        let screen = h.screen(120, 30);
        // The reply shows only in an open thread; its folded row has the
        // first words alone.
        assert!(
            screen.contains("Good catch, moving it."),
            "the thread is open:\n{screen}"
        );
        h.press(KeyCode::Esc);
        assert_eq!(h.app.view_name(), xray_name());
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Enter);
        assert_eq!(h.app.view_name(), "Diff");
    }

    /// A diff opened from the tree offers the review writes at once: the
    /// tree passes the PR's host ID on (review of PR #274).
    #[test]
    fn a_diff_from_the_tree_offers_writes() {
        let mut h = unfolded(IconSet::Unicode);
        h.press(KeyCode::Char('g'));
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        h.press(KeyCode::Enter);
        assert_eq!(h.app.view_name(), "Diff");
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('v'));
        assert!(
            commands_of(&mut h).iter().any(|c| matches!(
                c,
                Command::Prepare {
                    kind: ngt_core::review::WriteKind::Approve,
                    ..
                }
            )),
            "v asks to prepare an approval"
        );
    }

    fn xray_name() -> &'static str {
        ngt_tui::components::xray::NAME
    }

    /// `o` opens the commit under the cursor, also one that left the PR;
    /// on threads whose commit is not known, the PR's Commits tab.
    #[test]
    fn o_opens_the_commit_or_the_pr() {
        let mut h = tree(IconSet::Unicode);
        let _ = browsed(&mut h);
        h.press(KeyCode::Char('o'));
        h.press(KeyCode::Char('G'));
        h.press(KeyCode::Char('o'));
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Char('o'));
        let repo = "org/api-gateway".to_owned();
        assert_eq!(
            browsed(&mut h),
            [
                ngt_core::web::Page::Commit {
                    repo: repo.clone(),
                    oid: oid('a')
                },
                ngt_core::web::Page::PrCommits {
                    repo: repo.clone(),
                    number: 4812,
                },
                ngt_core::web::Page::Commit {
                    repo,
                    oid: oid('9')
                },
            ]
        );
    }

    /// A failed read of the commits stays on screen when a commit's
    /// files arrive; only the commits' own answer clears it.
    #[test]
    fn a_files_answer_keeps_the_commits_error() {
        let mut h = tree(IconSet::Unicode);
        let id = with_detail(MIN).summary.id;
        h.app.update(&Update::XrayFailed {
            id: id.clone(),
            oid: None,
            message: "rate limited by github.com".into(),
        });
        let files = |reading: bool| Update::Xray {
            id: id.clone(),
            stored: std::sync::Arc::new(stored()),
            reading,
            files_of: Some(oid('a')),
        };
        h.app.update(&files(false));
        let screen = h.screen(120, 24);
        assert!(screen.contains("reading the commits failed"), "{screen}");
        assert!(
            screen.lines().next().unwrap().contains("failed"),
            "{screen}"
        );
        h.app.update(&files(true));
        assert!(h.screen(120, 24).contains("reading the commits failed"));
        h.app.update(&Update::Xray {
            id,
            stored: std::sync::Arc::new(stored()),
            reading: false,
            files_of: None,
        });
        let screen = h.screen(120, 24);
        assert!(!screen.contains("reading the commits failed"), "{screen}");
    }

    /// Back from the tree tells the session, so a new head of the PR no
    /// longer reads its commits.
    #[test]
    fn leaving_the_tree_tells_the_session() {
        let mut h = tree(IconSet::Unicode);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Esc);
        let id = with_detail(MIN).summary.id;
        assert!(commands_of(&mut h).contains(&Command::XrayLeft(id)));
    }

    /// `:xray pr` finds the PR, then opens its tree.
    #[test]
    fn the_bar_opens_the_tree() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char(':'));
        for c in "xray pr org/api-gateway#4812".chars() {
            h.press(KeyCode::Char(c));
        }
        h.press(KeyCode::Enter);
        let target = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Find(t) => Some(t),
                _ => None,
            })
            .expect("the bar finds the PR");
        h.app.update(&Update::Found {
            target,
            pr: Box::new(queue()[0].clone()),
        });
        assert_eq!(h.app.view_name(), xray_name());
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Xray { refresh: false, .. }))
        );
        assert!(h.screen(100, 24).contains("reading commits"));
    }

    /// NEX-228: `:xray pr` opens without the PR's detail. Its threads are
    /// not known: the tree never says "0 threads", and its age is not
    /// the commit list's. While the detail is read, it says so; once it
    /// comes, the tree counts its threads and is as old as the detail.
    #[test]
    fn threads_not_read_are_not_zero() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char(':'));
        for c in "xray pr org/api-gateway#4812".chars() {
            h.press(KeyCode::Char(c));
        }
        h.press(KeyCode::Enter);
        let target = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Find(t) => Some(t),
                _ => None,
            })
            .expect("the bar finds the PR");
        let found = queue()[0].clone();
        let id = found.id.clone();
        h.app.update(&Update::Found {
            target,
            pr: Box::new(found),
        });
        h.app.update(&Update::Xray {
            id: id.clone(),
            stored: std::sync::Arc::new(stored()),
            reading: false,
            files_of: None,
        });
        let screen = h.screen(80, 24);
        insta::assert_snapshot!(screen);
        assert!(screen.contains("threads not read"), "{screen}");
        assert!(!screen.contains("0 threads"), "{screen}");
        assert!(!screen.contains("synced 1m ago"), "{screen}");
        // The narrow header's own words, not the feeds' (NEX-228).
        let status = screen.lines().next().unwrap();
        assert!(status.contains("threads not read"), "{screen}");
        assert!(!screen.contains("not all synced"), "{screen}");
        // NEX-231: the words do not move the breadcrumb, wide or narrow;
        // it ends in "x-ray" (NEX-278).
        let keys = |h: &Harness, w: u16| {
            let screen = h.screen(w, 24);
            let head = screen.lines().next().unwrap_or_default().to_owned();
            if w >= 120 {
                assert!(head.contains(" x-ray "), "{w}: {head}");
            }
            // Left of the freshness room (NEX-253: no keys on this line).
            let room = if w >= 120 { 41 } else { 22 };
            head.chars().take(usize::from(w) - room).collect::<String>()
        };
        let widths = [80, 120, 140, 200];
        for w in widths {
            let screen = h.screen(w, 24);
            let head = screen.lines().next().unwrap_or_default();
            assert!(head.contains("threads not read"), "{w}: {head}");
        }
        let before: Vec<String> = widths.iter().map(|w| keys(&h, *w)).collect();
        h.app.update(&Update::Reading(ngt_core::session::Reading {
            pr: Some(id.clone()),
            ..Default::default()
        }));
        let reading: Vec<String> = widths.iter().map(|w| keys(&h, *w)).collect();
        assert_eq!(before, reading);
        assert!(h.screen(100, 24).contains("reading threads"));
        h.app.update(&Update::Pr(Box::new(pr())));
        let screen = h.screen(120, 24);
        assert!(screen.contains("3 commits · 3 threads, 2 open"), "{screen}");
    }

    /// NEX-228: a commit's file list GitHub cut says nothing about the
    /// paths after it: a thread's path that is not in it is "not in the
    /// first N files", never "not changed in this commit".
    #[test]
    fn a_cut_file_list_never_says_not_changed() {
        let mut h = tree(IconSet::Unicode);
        let mut cut = stored();
        if let Some(f) = cut.files.get_mut(&oid('b')) {
            // GitHub listed only lock.rs; T_1 is on session.rs.
            f.files.remove(0);
            f.complete = false;
        }
        h.app.update(&Update::Xray {
            id: with_detail(MIN).summary.id,
            stored: std::sync::Arc::new(cut),
            reading: false,
            files_of: None,
        });
        // Commit b, unfolded.
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('l'));
        let screen = h.screen(120, 24);
        let row = screen
            .lines()
            .find(|l| l.contains("src/session.rs"))
            .unwrap_or_else(|| panic!("no thread path in\n{screen}"));
        assert!(row.contains("not in the first 1 file "), "{screen}");
        assert!(!screen.contains("not changed in this commit"), "{screen}");
    }

    /// NEX-244: GitHub gives a binary file no patch and 0/0. Its row says
    /// there is no count, never "+0 −0"; a rename with no change keeps
    /// its 0/0.
    #[test]
    fn a_file_with_no_count_never_shows_zero() {
        let mut h = tree(IconSet::Unicode);
        let mut s = stored();
        if let Some(f) = s.files.get_mut(&oid('b')) {
            f.files[0].status = ngt_core::diff::FileStatus::Renamed;
            f.files[0].lines = Some(ngt_core::xray::LineCounts {
                additions: 0,
                deletions: 0,
            });
            f.files[1].path = "assets/lock.png".into();
            f.files[1].lines = None;
        }
        h.app.update(&Update::Xray {
            id: with_detail(MIN).summary.id,
            stored: std::sync::Arc::new(s),
            reading: false,
            files_of: None,
        });
        // Commit b, unfolded.
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('l'));
        let screen = h.screen(120, 24);
        let row = |path: &str| {
            screen
                .lines()
                .find(|l| l.contains(path))
                .unwrap_or_else(|| panic!("no {path} in\n{screen}"))
                .to_owned()
        };
        assert!(
            row("assets/lock.png").contains("A no count from GitHub"),
            "{screen}"
        );
        assert!(!row("assets/lock.png").contains("+0"), "{screen}");
        assert!(row("src/session.rs").contains("R +0 −0"), "{screen}");
    }

    /// NEX-233: the same PR with versions. A force push replaced 9 (its
    /// CI pending when replaced; a thread was written on it) with a,
    /// which ann approved and I reviewed; b and c came from pushes ngt
    /// cannot see: a group after v2, with CI, new since my review.
    pub(super) fn versioned() -> Stored {
        versioned_events(1)
    }

    /// `versioned` with `total` events GitHub counts: more than the one
    /// listed cuts the timeline (NEX-291).
    pub(super) fn versioned_events(total: u64) -> Stored {
        use ngt_core::xray::versions::{
            CiState, CommitFacts, EventKind, Facts, MyReview, Review, ReviewState, TimelineEvent,
        };
        let mut s = stored();
        let list = s.commits.as_mut().unwrap();
        let parents = [oid('0'), oid('a'), oid('b')];
        for (i, c) in list.commits.iter_mut().enumerate() {
            c.facts = Some(CommitFacts {
                ci: (i == 2).then_some(CiState::Success),
                parent_count: 1,
                first_parent: Some(parents[i].clone()),
            });
        }
        let facts = Facts {
            base_oid: oid('0'),
            opened_at_ms: NOW - 5 * DAY,
            events: vec![TimelineEvent {
                id: "HRFPE_1".into(),
                kind: EventKind::HeadForcePush,
                at_ms: NOW - 4 * DAY,
                actor: Some("lena-s".into()),
                before: Some(oid('9')),
                before_headline: Some("Lock the whole session".into()),
                before_ci: Some(CiState::Pending),
                after: Some(oid('a')),
                after_ci: None,
            }],
            events_listed: 1,
            events_total: total,
            reviews: vec![Review {
                id: "PRR_1".into(),
                author: Some("ann".into()),
                state: ReviewState::Approved,
                submitted_at_ms: Some(NOW - 3 * DAY),
                commit: Some(oid('a')),
            }],
            reviews_listed: 1,
            reviews_total: 1,
        };
        let mine = MyReview::At {
            oid: oid('a'),
            at_ms: NOW - 3 * DAY,
        };
        s.versions = Some(ngt_core::xray::Versions::derive(list, &facts, None, &mine));
        list.versions = Some(facts);
        s
    }

    pub(super) fn versioned_tree(icons: IconSet) -> Harness {
        let mut h = tree(icons);
        let id = with_detail(MIN).summary.id;
        h.app.update(&Update::Xray {
            id,
            stored: std::sync::Arc::new(versioned()),
            reading: false,
            files_of: None,
        });
        h
    }

    /// The versions with the gone commit under v1 and commit b unfolded.
    fn versions_unfolded(icons: IconSet) -> Harness {
        let mut h = versioned_tree(icons);
        // v1, its note, the gone commit: unfold it (its file and thread
        // follow); then v2, commit a, the group and commit b.
        for k in "gjjljjjjjjl".chars() {
            h.press(KeyCode::Char(k));
        }
        h
    }

    #[test]
    fn versions_80x24() {
        insta::assert_snapshot!(versions_unfolded(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn versions_200x50() {
        insta::assert_snapshot!(versions_unfolded(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn versions_ascii_80x24() {
        insta::assert_snapshot!(versions_unfolded(IconSet::Ascii).screen(80, 24));
    }

    /// Each version is a top node over its commits; a replaced one says
    /// why and holds the thread written on its head; a group whose push
    /// boundaries are not known has no number. Folding a version hides
    /// its commits.
    #[test]
    fn versions_wrap_their_commits() {
        let mut h = versioned_tree(IconSet::Unicode);
        let screen = h.screen(160, 24);
        let line = |screen: &str, text: &str| {
            screen
                .lines()
                .find(|l| l.contains(text))
                .unwrap_or_else(|| panic!("no `{text}` in\n{screen}"))
                .to_owned()
        };
        let v1 = line(&screen, "v1 9999999");
        assert!(v1.contains("replaced"), "{v1}");
        assert!(v1.contains("pending (replaced)"), "{v1}");
        assert!(v1.contains("✓ 1"), "the thread on its head: {v1}");
        assert!(screen.contains("head no longer in the PR (replaced by a force push)"));
        let v2 = line(&screen, "v2 aaaaaaa");
        for want in [
            "force push",
            "lena-s",
            "1 commit",
            "ann approved",
            "my review",
        ] {
            assert!(v2.contains(want), "{want}: {v2}");
        }
        assert!(!v2.contains(" new"), "{v2}");
        let group = line(&screen, "after v2");
        for want in [
            "2 commits",
            "push boundaries not known",
            "commit CI ✓",
            "new",
            "◉ 1 open",
        ] {
            assert!(group.contains(want), "{want}: {group}");
        }
        assert!(!screen.contains("versions not read"), "{screen}");
        // Commits sit under their version, indented.
        let b = line(&screen, "Hold the lock");
        assert!(b.starts_with("\"   "), "{b}");
        // Fold v2: its commit leaves the screen.
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('h'));
        let screen = h.screen(160, 24);
        assert!(!screen.contains("Add the session lock"), "{screen}");
        assert!(screen.contains("v2 aaaaaaa"), "{screen}");
        // `o` on a version opens its head.
        let _ = browsed(&mut h);
        h.press(KeyCode::Char('o'));
        assert_eq!(
            browsed(&mut h),
            [ngt_core::web::Page::Commit {
                repo: "org/api-gateway".into(),
                oid: oid('a')
            }]
        );
    }

    /// A list stored before ngt read versions shows flat and says so.
    #[test]
    fn a_list_without_versions_says_so() {
        let screen = tree(IconSet::Unicode).screen(120, 24);
        assert!(
            screen.contains("versions not read · r reads them"),
            "{screen}"
        );
    }

    /// NEX-233 part 2: two versions compared, files first.
    pub(super) mod compare {
        use super::*;
        use ngt_core::xray::compare::{Compare, CompareFile, How, Lines};

        /// The tree with versions, the cursor on the group after v2.
        fn on_group(icons: IconSet) -> Harness {
            let mut h = versioned_tree(icons);
            h.press(KeyCode::Char('g'));
            for _ in 0..5 {
                h.press(KeyCode::Char('j'));
            }
            h
        }

        /// NEX-280: `c` is offered only where another version's head is
        /// known. With no other head, pressed anyway, it says why.
        #[test]
        fn c_is_offered_only_with_another_version() {
            let mut h = on_group(IconSet::Unicode);
            assert!(offers(&mut h, "c", "compare with another version"));
            let mut s = versioned();
            for v in &mut s.versions.as_mut().unwrap().versions {
                if v.head.as_deref() != Some(oid('c').as_str()) {
                    v.head = None;
                }
            }
            let mut h = tree(IconSet::Unicode);
            h.app.update(&Update::Xray {
                id: with_detail(MIN).summary.id,
                stored: std::sync::Arc::new(s),
                reading: false,
                files_of: None,
            });
            // v1 has no head row now: the group is one row up.
            h.press(KeyCode::Char('g'));
            for _ in 0..4 {
                h.press(KeyCode::Char('j'));
            }
            let screen = h.screen(120, 24);
            let chosen = screen.lines().find(|l| l.starts_with("\"›")).unwrap();
            assert!(chosen.contains("after v2"), "{screen}");
            assert!(!offers(&mut h, "c", "compare with another version"));
            h.press(KeyCode::Char('c'));
            let screen = h.screen(120, 24);
            assert!(
                screen.contains("no other version to compare with"),
                "{screen}"
            );
        }

        /// `c` on the group: the picker of the other versions.
        pub(in super::super) fn picker(icons: IconSet) -> Harness {
            let mut h = on_group(icons);
            h.press(KeyCode::Char('c'));
            h
        }

        fn file(path: &str, status: &str, lines: Lines, from_base: Option<bool>) -> CompareFile {
            CompareFile {
                path: path.into(),
                previous_path: None,
                status: ngt_core::diff::FileStatus::parse(status),
                dir: false,
                a_blob: Some(oid('1')),
                b_blob: Some(oid('2')),
                lines,
                from_base,
            }
        }

        fn counted(additions: u64, deletions: u64) -> Lines {
            Lines::Counted {
                additions,
                deletions,
            }
        }

        /// v2 → the group: one merge base, history rewritten; one file
        /// still counting.
        pub(in super::super) fn same_base() -> Compare {
            Compare {
                a: oid('a'),
                b: oid('c'),
                base_oid: oid('f'),
                a_base: Some(oid('0')),
                b_base: Some(oid('0')),
                how: How::Rewritten,
                files: vec![
                    file("assets/logo.png", "modified", Lines::Binary, None),
                    file("src/lock.rs", "added", Lines::NotCounted, None),
                    file("src/old.rs", "removed", counted(0, 9), None),
                    file("src/session.rs", "modified", counted(4, 1), None),
                ],
                complete: true,
                fetched_at_ms: NOW - MIN,
                own_complete: None,
            }
        }

        /// The same versions after a merge of the base: three of the
        /// base's own files fold; one path could not be checked. The PR's
        /// file shows the size of the PR's own change at each version
        /// (NEX-247).
        fn new_base() -> Compare {
            use ngt_core::xray::compare::{Own, Size};
            let mut c = same_base();
            c.how = How::NewBase;
            c.b_base = Some(oid('9'));
            c.own_complete = Some(true);
            let own = Lines::Own(Own {
                now: Size {
                    additions: 5,
                    deletions: 2,
                },
                was: Size {
                    additions: 2,
                    deletions: 1,
                },
            });
            c.files = vec![
                file("Cargo.lock", "modified", Lines::NotCounted, Some(true)),
                file("src/client.rs", "modified", Lines::NotCounted, Some(true)),
                file("src/session.rs", "modified", own, Some(false)),
                file("src/tls.rs", "added", Lines::NotCounted, Some(true)),
                file("vendor/zlib", "modified", Lines::NotCounted, None),
            ];
            c
        }

        /// Enter in the picker: the compare view, and the command it sent.
        pub(in super::super) fn opened(icons: IconSet) -> (Harness, Command) {
            let mut h = picker(icons);
            let _ = commands_of(&mut h);
            h.press(KeyCode::Enter);
            let asked = commands_of(&mut h)
                .into_iter()
                .find(|c| matches!(c, Command::Compare { .. }))
                .expect("the view asks for the compare");
            (h, asked)
        }

        pub(in super::super) fn shown(icons: IconSet, c: Compare, counting: bool) -> Harness {
            let (mut h, _) = opened(icons);
            h.app.update(&Update::Compare {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                compare: Some(std::sync::Arc::new(c)),
                reading: false,
                counting,
                slow: Vec::new(),
                budget_reached: false,
            });
            h
        }

        /// NEX-278 (M2): the picker moves as every popup does: `g` and
        /// Home to the first version, `G` and End to the last.
        #[test]
        fn the_picker_moves_to_its_ends() {
            let compared = |keys: &[KeyCode]| {
                let mut h = picker(IconSet::Unicode);
                for k in keys {
                    h.press(*k);
                }
                let _ = commands_of(&mut h);
                h.press(KeyCode::Enter);
                commands_of(&mut h)
                    .into_iter()
                    .find(|c| matches!(c, Command::Compare { .. }))
                    .expect("a compare")
            };
            let last = compared(&[]);
            let first = compared(&[KeyCode::Char('g')]);
            assert_ne!(first, last);
            assert_eq!(compared(&[KeyCode::Home]), first);
            assert_eq!(compared(&[KeyCode::Char('g'), KeyCode::Char('G')]), last);
            assert_eq!(compared(&[KeyCode::Char('g'), KeyCode::End]), last);
            assert_eq!(compared(&[KeyCode::PageUp]), first);
        }

        #[test]
        fn picker_80x24() {
            insta::assert_snapshot!(picker(IconSet::Unicode).screen(80, 24));
        }

        #[test]
        fn picker_200x50() {
            insta::assert_snapshot!(picker(IconSet::Unicode).screen(200, 50));
        }

        #[test]
        fn picker_ascii_80x24() {
            insta::assert_snapshot!(picker(IconSet::Ascii).screen(80, 24));
        }

        /// The picker offers every other version with a head, my
        /// reviewed one chosen when it is older; Enter compares the older
        /// with the newer, whichever `c` was pressed on.
        #[test]
        fn the_picker_starts_on_my_review_and_compares_old_to_new() {
            let screen = picker(IconSet::Unicode).screen(100, 24);
            let chosen = |screen: &str, text: &str| {
                screen
                    .lines()
                    .find(|l| l.contains(text))
                    .unwrap_or_else(|| panic!("no `{text}` in\n{screen}"))
                    .to_owned()
            };
            assert!(screen.contains("compare after v2 with"), "{screen}");
            assert!(screen.contains("enter compare"), "{screen}");
            assert!(chosen(&screen, "v1 ").contains("replaced"), "{screen}");
            assert!(chosen(&screen, "v2 ").contains("my review"), "{screen}");
            let (_, asked) = opened(IconSet::Unicode);
            assert_eq!(
                asked,
                Command::Compare {
                    id: with_detail(MIN).summary.id,
                    a: oid('a'),
                    b: oid('c'),
                    refresh: false,
                }
            );
            // From v1: v2 is after it, so the picker starts there, and
            // v1 is the older side.
            let mut h = versioned_tree(IconSet::Unicode);
            h.press(KeyCode::Char('g'));
            h.press(KeyCode::Char('c'));
            let _ = commands_of(&mut h);
            h.press(KeyCode::Enter);
            let asked = commands_of(&mut h)
                .into_iter()
                .find(|c| matches!(c, Command::Compare { .. }));
            assert_eq!(
                asked,
                Some(Command::Compare {
                    id: with_detail(MIN).summary.id,
                    a: oid('9'),
                    b: oid('a'),
                    refresh: false,
                })
            );
            // Esc closes the picker and stays in the tree.
            let mut h = picker(IconSet::Unicode);
            h.press(KeyCode::Esc);
            assert_eq!(h.app.view_name(), xray_name());
            assert!(!h.screen(100, 24).contains("enter compare"));
        }

        /// My review on v1, `c` on the group after v2: the picker starts
        /// on my reviewed version, not on the one just before.
        #[test]
        fn the_picker_prefers_my_older_review_to_the_version_before() {
            use ngt_core::xray::versions::MyReview;
            let mut s = versioned();
            let list = s.commits.as_ref().unwrap();
            let facts = list.versions.clone().unwrap();
            let mine = MyReview::At {
                oid: oid('9'),
                at_ms: NOW - 5 * DAY,
            };
            s.versions = Some(ngt_core::xray::Versions::derive(list, &facts, None, &mine));
            assert!(s.versions.as_ref().unwrap().versions[0].mine);
            let mut h = versioned_tree(IconSet::Unicode);
            h.app.update(&Update::Xray {
                id: with_detail(MIN).summary.id,
                stored: std::sync::Arc::new(s),
                reading: false,
                files_of: None,
            });
            h.press(KeyCode::Char('g'));
            for _ in 0..5 {
                h.press(KeyCode::Char('j'));
            }
            h.press(KeyCode::Char('c'));
            let _ = commands_of(&mut h);
            h.press(KeyCode::Enter);
            let asked = commands_of(&mut h)
                .into_iter()
                .find(|c| matches!(c, Command::Compare { .. }));
            assert_eq!(
                asked,
                Some(Command::Compare {
                    id: with_detail(MIN).summary.id,
                    a: oid('9'),
                    b: oid('c'),
                    refresh: false,
                })
            );
        }

        #[test]
        fn same_base_80x24() {
            insta::assert_snapshot!(shown(IconSet::Unicode, same_base(), true).screen(80, 24));
        }

        #[test]
        fn same_base_200x50() {
            insta::assert_snapshot!(shown(IconSet::Unicode, same_base(), true).screen(200, 50));
        }

        #[test]
        fn same_base_ascii_80x24() {
            insta::assert_snapshot!(shown(IconSet::Ascii, same_base(), true).screen(80, 24));
        }

        #[test]
        fn new_base_80x24() {
            insta::assert_snapshot!(shown(IconSet::Unicode, new_base(), false).screen(80, 24));
        }

        #[test]
        fn new_base_200x50() {
            insta::assert_snapshot!(shown(IconSet::Unicode, new_base(), false).screen(200, 50));
        }

        #[test]
        fn new_base_ascii_80x24() {
            insta::assert_snapshot!(shown(IconSet::Ascii, new_base(), false).screen(80, 24));
        }

        /// While the compare is read, the view says so; a failure says
        /// why and that `r` tries again; `r` asks again from GitHub.
        #[test]
        fn reading_and_failing_say_so() {
            let (mut h, _) = opened(IconSet::Unicode);
            insta::assert_snapshot!("compare_reading_80x24", h.screen(80, 24));
            h.app.update(&Update::CompareFailed {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                message: "rate limited by github.com".into(),
                counting: false,
            });
            let screen = h.screen(80, 24);
            insta::assert_snapshot!("compare_failed_80x24", screen);
            assert!(
                screen.contains("comparing failed: rate limited"),
                "{screen}"
            );
            // An answer for other versions changes nothing (NEX-149).
            h.app.update(&Update::Compare {
                id: with_detail(MIN).summary.id,
                a: oid('9'),
                b: oid('c'),
                compare: Some(std::sync::Arc::new(same_base())),
                reading: false,
                counting: false,
                slow: Vec::new(),
                budget_reached: false,
            });
            assert!(!h.screen(80, 24).contains("src/session.rs"));
            let _ = commands_of(&mut h);
            h.press(KeyCode::Char('r'));
            assert!(commands_of(&mut h).contains(&Command::Compare {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                refresh: true,
            }));
        }

        /// Counted, counting, binary and removed files each say what is
        /// known; the open thread on session.rs was written on the group,
        /// between the two versions. Counting stopped: "not counted".
        #[test]
        fn rows_say_what_is_counted_and_where_threads_are() {
            let h = shown(IconSet::Unicode, same_base(), true);
            let screen = h.screen(120, 24);
            let row = |text: &str| {
                screen
                    .lines()
                    .find(|l| l.contains(text))
                    .unwrap_or_else(|| panic!("no `{text}` in\n{screen}"))
                    .to_owned()
            };
            assert!(row("src/session.rs").contains("+4 −1"), "{screen}");
            assert!(row("src/session.rs").contains("◉ 1 open, 1 on after v2"));
            assert!(row("src/lock.rs").contains("counting"));
            assert!(row("assets/logo.png").contains("binary"));
            assert!(row("v2..after v2 · same base").contains("#4812"));
            assert!(screen.contains("4 files · counting lines"), "{screen}");
            let mut done = same_base();
            done.files[1].lines = counted(7, 0);
            let h = shown(IconSet::Unicode, done, false);
            let screen = h.screen(120, 24);
            // The binary is said in the sum, never left out silently
            // (review of #277).
            assert!(
                screen.contains("4 files · +11 −10 (counted by ngt) · 1 not counted"),
                "{screen}"
            );
            let h = shown(IconSet::Unicode, same_base(), false);
            let screen = h.screen(120, 24);
            assert!(
                screen.contains("+4 −10 (counted by ngt) · 2 not counted"),
                "{screen}"
            );
            assert!(
                row_of(&screen, "src/lock.rs").contains("not counted"),
                "{screen}"
            );
        }

        fn row_of(screen: &str, text: &str) -> String {
            screen
                .lines()
                .find(|l| l.contains(text))
                .unwrap_or_else(|| panic!("no `{text}` in\n{screen}"))
                .to_owned()
        }

        /// A file too slow to count says so for this run; counting that
        /// stopped at its budget says why and how to go on; a binary in a
        /// push has no count from GitHub (review of #277); a file in
        /// another encoding is not UTF-8 text (NEX-244).
        #[test]
        fn stopped_counting_and_missing_counts_say_why() {
            let (mut h, _) = opened(IconSet::Unicode);
            h.app.update(&Update::Compare {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                compare: Some(std::sync::Arc::new(same_base())),
                reading: false,
                counting: false,
                slow: vec![1],
                budget_reached: false,
            });
            let screen = h.screen(120, 24);
            assert!(
                row_of(&screen, "src/lock.rs").contains("too slow to count"),
                "{screen}"
            );
            h.app.update(&Update::Compare {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                compare: Some(std::sync::Arc::new(same_base())),
                reading: false,
                counting: false,
                slow: Vec::new(),
                budget_reached: true,
            });
            let screen = h.screen(120, 24);
            assert!(
                row_of(&screen, "src/lock.rs").contains("not counted: budget reached"),
                "{screen}"
            );
            assert!(
                screen.contains("2 not counted: budget reached; reopen to continue"),
                "{screen}"
            );
            let mut pushed = same_base();
            pushed.how = How::Pushed;
            pushed.files[0].lines = Lines::NotGiven;
            pushed.files[1].lines = counted(7, 0);
            let screen = shown(IconSet::Unicode, pushed, false).screen(120, 24);
            assert!(row_of(&screen, "assets/logo.png").contains("no count from GitHub"));
            assert!(screen.contains("+11 −10 · 1 not counted"), "{screen}");
            // NEX-244: text in another encoding is not counted.
            let mut latin1 = same_base();
            latin1.files[0].lines = Lines::NotUtf8;
            let screen = shown(IconSet::Unicode, latin1, false).screen(120, 24);
            assert!(row_of(&screen, "assets/logo.png").contains("not UTF-8 text"));
        }

        /// After a new base: never counts between the two heads. The
        /// PR's file shows the size of the PR's own change at each version
        /// (NEX-247), the path that could not be checked says so and stays
        /// with the PR's files, and the base's own files fold in one row
        /// that `l` unfolds and `h` folds, with no counts.
        #[test]
        fn a_new_base_folds_its_files_and_shows_the_prs_own_change() {
            let mut h = shown(IconSet::Unicode, new_base(), false);
            let screen = h.screen(120, 24);
            assert!(
                row_of(&screen, "src/session.rs").contains("+5 −2 (was +2 −1)"),
                "{screen}"
            );
            assert!(
                screen.contains(
                    "+5 −2 (was +2 −1) the PR's own change to 1 of 2 files · 1 not counted"
                ),
                "{screen}"
            );
            assert!(screen.contains("3 files changed only by the new base · l unfolds"));
            assert!(!screen.contains("Cargo.lock"), "{screen}");
            assert!(row_of(&screen, "vendor/zlib").contains("base not checked"));
            h.press(KeyCode::Char('l'));
            let screen = h.screen(120, 24);
            assert!(!row_of(&screen, "Cargo.lock").contains('+'), "{screen}");
            assert!(screen.contains("h folds"), "{screen}");
            h.press(KeyCode::Char('G'));
            h.press(KeyCode::Char('h'));
            assert!(!h.screen(120, 24).contains("Cargo.lock"));
        }

        /// Enter on a file opens its line diff between the two versions,
        /// which asks for it; Back returns to the compare. `o` opens the
        /// two-dot compare; Back tells the session.
        #[test]
        fn enter_o_and_back() {
            let mut h = shown(IconSet::Unicode, same_base(), false);
            let _ = commands_of(&mut h);
            h.press(KeyCode::Enter);
            assert_eq!(h.app.view_name(), "Diff");
            assert!(commands_of(&mut h).contains(&Command::VersionDiff {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "assets/logo.png".into(),
            }));
            h.press(KeyCode::Esc);
            assert_eq!(h.app.view_name(), "Versions compared");
            let _ = browsed(&mut h);
            h.press(KeyCode::Char('o'));
            assert_eq!(
                browsed(&mut h),
                [ngt_core::web::Page::Range {
                    repo: "org/api-gateway".into(),
                    from: oid('a'),
                    to: oid('c'),
                }]
            );
            let _ = commands_of(&mut h);
            h.press(KeyCode::Esc);
            assert_eq!(h.app.view_name(), xray_name());
            assert!(
                commands_of(&mut h).contains(&Command::CompareLeft(with_detail(MIN).summary.id))
            );
        }

        /// NEX-233 part 3: the line diff of src/session.rs between v2 and
        /// the group after it, built as the session builds it.
        fn lines_of(
            old: ngt_core::diff::Blob,
        ) -> (
            ngt_core::xray::version_diff::VersionDiff,
            Option<ngt_core::xray::version_diff::ColourJob>,
        ) {
            use ngt_core::diff::Blob;
            use ngt_core::xray::version_diff::{Text, build};
            let f = file("src/session.rs", "modified", counted(4, 1), None);
            let new = "use std::time::Duration;\n\n/// How long a session waits.\npub const WAIT: Duration = Duration::from_secs(30);\n\npub struct Session {\n    id: u64,\n    name: String,\n    started_ms: i64,\n    retries: u32,\n}\n\nimpl Session {\n    pub fn new(id: u64, name: String) -> Self {\n        Self { id, name, started_ms: 0, retries: 0 }\n    }\n}\n";
            build(
                &f,
                &oid('a'),
                &oid('c'),
                &Text::Blob(old),
                &Text::Blob(Blob::Text(new.into())),
                None,
                NOW - MIN,
                std::time::Duration::from_secs(30),
            )
        }

        fn old_session() -> ngt_core::diff::Blob {
            ngt_core::diff::Blob::Text(
                "use std::time::Duration;\n\n/// How long a session waits.\npub const WAIT: Duration = Duration::from_secs(10);\n\npub struct Session {\n    id: u64,\n    name: String,\n    started_ms: i64,\n}\n\nimpl Session {\n    pub fn new(id: u64, name: String) -> Self {\n        Self { id, name, started_ms: 0 }\n    }\n}\n"
                    .into(),
            )
        }

        /// Enter on session.rs (the fourth row), and its answer.
        /// The versions diff of `src/session.rs`, opened from the compare.
        pub(in super::super) fn lines_shown_session(icons: IconSet) -> Harness {
            lines_shown(icons, lines_of(old_session()))
        }

        fn lines_shown(
            icons: IconSet,
            (diff, job): (
                ngt_core::xray::version_diff::VersionDiff,
                Option<ngt_core::xray::version_diff::ColourJob>,
            ),
        ) -> Harness {
            let mut h = shown(icons, same_base(), false);
            for _ in 0..3 {
                h.press(KeyCode::Char('j'));
            }
            h.press(KeyCode::Enter);
            h.app.update(&Update::VersionDiff {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
                diff: std::sync::Arc::new(diff),
            });
            if let Some(job) = job {
                h.app.update(&Update::VersionColours {
                    id: with_detail(MIN).summary.id,
                    a: oid('a'),
                    b: oid('c'),
                    path: "src/session.rs".into(),
                    colours: std::sync::Arc::new(job.run()),
                });
            }
            h
        }

        #[test]
        fn versions_diff_80x24() {
            insta::assert_snapshot!(
                lines_shown(IconSet::Unicode, lines_of(old_session())).screen(80, 24)
            );
        }

        /// Review of #368: a versions diff has no files pane, and `t`
        /// opens its tree as before, also on a wide screen.
        #[test]
        fn t_opens_a_versions_diffs_tree() {
            let mut h = lines_shown(IconSet::Unicode, lines_of(old_session()));
            assert!(!h.screen(200, 50).contains("FILES 1"));
            h.press(KeyCode::Char('t'));
            let screen = h.screen(200, 50);
            assert!(screen.contains("FILES 1"), "{screen}");
        }

        /// NEX-280: a versions diff holds one file: no other file to go
        /// to or pick, so `}`/`{` and `f` are not offered. Pressed
        /// anyway, `}` says it is the last file.
        #[test]
        fn a_versions_diff_offers_no_file_keys() {
            let mut h = lines_shown(IconSet::Unicode, lines_of(old_session()));
            assert!(!offers(&mut h, "}/{", "next/previous file"));
            assert!(!offers(&mut h, "f", "filter file names"));
            assert!(!offers(&mut h, "tab", "go to the files pane"));
            assert!(offers(&mut h, "]/[", "next/previous hunk"));
            h.press(KeyCode::Char('}'));
            let screen = h.screen(120, 24);
            assert!(screen.contains("this is the last file"), "{screen}");
        }

        #[test]
        fn versions_diff_200x50() {
            insta::assert_snapshot!(
                lines_shown(IconSet::Unicode, lines_of(old_session())).screen(200, 50)
            );
        }

        #[test]
        fn versions_diff_ascii_80x24() {
            insta::assert_snapshot!(
                lines_shown(IconSet::Ascii, lines_of(old_session())).screen(80, 24)
            );
        }

        /// `e` says why no lines show around a hunk: the newer text did
        /// not match the diff, or there is none (review of #283).
        #[test]
        fn e_says_why_no_lines_show_around_a_hunk() {
            use ngt_core::diff::{Blob, FileText};
            use ngt_core::xray::version_diff::{Text, build};
            let old: String = (1..=30).map(|i| format!("line {i}\n")).collect();
            let new = old.replace("line 15\n", "line fifteen\n");
            let f = file("src/session.rs", "modified", counted(1, 1), None);
            let (diff, _) = build(
                &f,
                &oid('a'),
                &oid('c'),
                &Text::Blob(Blob::Text(old)),
                &Text::Blob(Blob::Text(new)),
                None,
                NOW - MIN,
                std::time::Duration::from_secs(30),
            );
            for (text, said) in [
                (
                    Some(std::sync::Arc::new(FileText::new(
                        "src/session.rs",
                        "other\n",
                        false,
                    ))),
                    "the newer text does not match this diff",
                ),
                (None, "no text of the file at the newer version"),
            ] {
                let mut d = diff.clone();
                d.text = text;
                let mut h = shown(IconSet::Unicode, same_base(), false);
                for _ in 0..3 {
                    h.press(KeyCode::Char('j'));
                }
                h.press(KeyCode::Enter);
                h.app.update(&Update::VersionDiff {
                    id: with_detail(MIN).summary.id,
                    a: oid('a'),
                    b: oid('c'),
                    path: "src/session.rs".into(),
                    diff: std::sync::Arc::new(d),
                });
                h.press(KeyCode::Char('e'));
                let screen = h.screen(160, 24);
                assert!(screen.contains(said), "{screen}");
            }
        }

        /// A versions diff offers no write even when it knows the PR's
        /// host ID (review of #283: only the guard stands in the way).
        #[test]
        fn a_versions_diff_with_a_host_id_offers_no_writes() {
            use ngt_tui::components::Component;
            use ngt_tui::components::diff::{DiffView, Versions};
            let pr = with_detail(MIN);
            let mut view = DiffView::versions(
                pr.summary.clone(),
                Versions {
                    a: oid('a'),
                    a_label: "v2".into(),
                    b: oid('c'),
                    b_label: "v3".into(),
                    path: "src/session.rs".into(),
                },
            )
            .with_node_id(Some(pr.node_id.clone()));
            view.update(&Update::VersionDiff {
                id: pr.summary.id.clone(),
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
                diff: std::sync::Arc::new(lines_of(old_session()).0),
            });
            let keys = view.keymap();
            for label in [
                "approve",
                "comment",
                "reply or resolve a thread",
                "next unviewed file",
            ] {
                let i = keys.iter().position(|e| e.label == label).unwrap();
                assert!(!view.available(i), "{label} is offered");
            }
            // The PR's diff with the same host ID offers them.
            let plain = DiffView::new(pr.summary.clone(), &[]).with_node_id(Some(pr.node_id));
            let i = keys.iter().position(|e| e.label == "comment").unwrap();
            assert!(plain.available(i));
        }

        /// The versions diff is not the PR's: no writes (`v`, `c`, `a`),
        /// no Viewed marks, its crumb follows the two versions, `r` reads it
        /// again and `o` opens the compare. Answers for another file
        /// change nothing; a failure says why. A binary file has no
        /// counts. After a rebase Enter says why there is no line diff.
        #[test]
        fn the_versions_diff_offers_no_writes_and_takes_only_its_answers() {
            let mut h = lines_shown(IconSet::Unicode, lines_of(old_session()));
            // The PR's detail, with its host ID and threads: the PR's
            // diff would offer writes now.
            h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
            let screen = h.screen(160, 24);
            // Once: the compare's part names them (NEX-278).
            assert!(screen.contains("v2..after v2 › diff "), "{screen}");
            assert!(!screen.contains("diff v2..after v2"), "{screen}");
            assert!(screen.contains("+3 −2"), "{screen}");
            assert!(screen.contains("same base"), "{screen}");
            assert!(!screen.contains("approve"), "{screen}");
            assert!(!screen.contains("viewed"), "{screen}");
            let _ = commands_of(&mut h);
            for key in ['v', 'c', 'a', 'u'] {
                h.press(KeyCode::Char(key));
            }
            let sent = commands_of(&mut h);
            assert!(
                !sent.iter().any(|c| matches!(c, Command::Prepare { .. })),
                "{sent:?}"
            );
            h.press(KeyCode::Char('r'));
            assert!(commands_of(&mut h).contains(&Command::VersionDiff {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
            }));
            h.press(KeyCode::Char('o'));
            assert_eq!(
                browsed(&mut h),
                [ngt_core::web::Page::Range {
                    repo: "org/api-gateway".into(),
                    from: oid('a'),
                    to: oid('c'),
                }]
            );
            // Another file's answer (NEX-149), and the PR's own diff.
            h.app.update(&Update::VersionDiff {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "src/old.rs".into(),
                diff: std::sync::Arc::new(lines_of(ngt_core::diff::Blob::Binary).0),
            });
            assert!(h.screen(160, 24).contains("+3 −2"));
            h.app.update(&Update::VersionDiffFailed {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
                message: "not found: the file's text at the older version on GitHub".into(),
            });
            let screen = h.screen(160, 24);
            assert!(screen.contains("older version on GitHub"), "{screen}");
            // A binary: a note, no "+0 −0".
            let h = lines_shown(IconSet::Unicode, lines_of(ngt_core::diff::Blob::Binary));
            let screen = h.screen(120, 24);
            assert!(screen.contains("binary file"), "{screen}");
            assert!(!screen.contains("+0"), "{screen}");
            // Back to the compare: no colour jobs to drop.
            let mut h = lines_shown(IconSet::Unicode, lines_of(old_session()));
            let _ = commands_of(&mut h);
            h.press(KeyCode::Esc);
            assert_eq!(h.app.view_name(), "Versions compared");
            assert!(
                !commands_of(&mut h)
                    .iter()
                    .any(|c| matches!(c, Command::DiffLeft(_)))
            );
            // After a rebase (NEX-247): a path whose base was not checked,
            // and a file only the new base changed, say why there is no
            // line diff and ask for none.
            let mut h = shown(IconSet::Unicode, new_base(), false);
            let _ = commands_of(&mut h);
            h.press(KeyCode::Char('j'));
            h.press(KeyCode::Enter);
            assert_eq!(h.app.view_name(), "Versions compared");
            let screen = h.screen(120, 24);
            assert!(
                screen.contains("base not checked for this path"),
                "{screen}"
            );
            h.press(KeyCode::Char('l'));
            h.press(KeyCode::Char('j'));
            h.press(KeyCode::Char('j'));
            h.press(KeyCode::Enter);
            assert_eq!(h.app.view_name(), "Versions compared");
            let screen = h.screen(120, 24);
            assert!(
                screen.contains("only the new base changed this file"),
                "{screen}"
            );
            assert!(
                !commands_of(&mut h)
                    .iter()
                    .any(|c| matches!(c, Command::VersionDiff { .. }))
            );
        }

        /// Review of #294: a file whose heads are the same but whose own
        /// change differs is the PR's ('='), with both sizes; a list
        /// GitHub cut gives no total and says which files it may leave
        /// out; a note-only patch of patches drops the marks' legend.
        #[test]
        fn own_change_rows_say_what_they_hold() {
            use ngt_core::xray::compare::{Own, Size};
            let mut c = new_base();
            let mut same_head = file(
                "src/upstreamed.rs",
                "unchanged",
                Lines::Own(Own {
                    now: Size {
                        additions: 1,
                        deletions: 0,
                    },
                    was: Size {
                        additions: 9,
                        deletions: 2,
                    },
                }),
                Some(false),
            );
            same_head.a_blob = same_head.b_blob.clone();
            c.files.push(same_head);
            c.files.sort_by(|x, y| x.path.cmp(&y.path));
            let screen = shown(IconSet::Unicode, c.clone(), false).screen(120, 24);
            assert!(
                row_of(&screen, "src/upstreamed.rs")
                    .contains("= src/upstreamed.rs  +1 −0 (was +9 −2)"),
                "{screen}"
            );
            assert!(
                screen.contains("the PR's own change to 2 of 3 files"),
                "{screen}"
            );
            // GitHub's lists could not tell (no patches): counts, and that.
            let mut unknown = c.clone();
            unknown.files[2].from_base = None;
            let screen = shown(IconSet::Unicode, unknown, false).screen(140, 24);
            assert!(
                row_of(&screen, "src/session.rs")
                    .contains("+5 −2 (was +2 −1) · not known if it changed: no patch from GitHub"),
                "{screen}"
            );
            // Stored before ngt read the own changes: no total.
            let mut unread = c.clone();
            unread.own_complete = None;
            let screen = shown(IconSet::Unicode, unread, false).screen(140, 24);
            assert!(
                screen.contains("no total: the PR's own change was not read"),
                "{screen}"
            );
            let mut cut = c;
            cut.complete = false;
            cut.own_complete = Some(false);
            cut.files[2].lines = Lines::NotCounted;
            let screen = shown(IconSet::Unicode, cut, false).screen(140, 24);
            assert!(
                screen
                    .contains("no total: GitHub lists at most 300 files of a version's own change"),
                "{screen}"
            );
            assert!(!screen.contains("own change to"), "{screen}");
            assert!(
                row_of(&screen, "src/session.rs").contains("not counted: GitHub's list was cut")
            );
            // A version GitHub sends no patch for: the note, no legend.
            use ngt_core::xray::interdiff::{Patch, build};
            let f = file("src/session.rs", "modified", Lines::NotCounted, Some(false));
            let one = Patch::Hunks(
                ngt_core::xray::version_diff::hunks(
                    "a\n",
                    "b\n",
                    std::time::Duration::from_secs(5),
                )
                .unwrap()
                .hunks,
            );
            let (diff, _) = build(
                &f,
                &oid('a'),
                &oid('c'),
                (&Patch::NotSent, None),
                (&one, None),
                [None, None, None, None],
                NOW - MIN,
                std::time::Duration::from_secs(5),
            );
            let mut h = shown(IconSet::Unicode, new_base(), false);
            h.press(KeyCode::Enter);
            h.app.update(&Update::VersionDiff {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
                diff: std::sync::Arc::new(diff),
            });
            let screen = h.screen(160, 24);
            assert!(
                screen.contains("GitHub sends no patch of this file at the older version"),
                "{screen}"
            );
            assert!(screen.contains("aaaaaaa..ccccccc · base moved"), "{screen}");
            assert!(!screen.contains("+ new, - dropped"), "{screen}");
        }

        /// NEX-247: session.rs after a rebase, built as the session
        /// builds it from its four texts. v2 added a `retries` field; the
        /// base then added an import (every line moved) and reworded a
        /// comment next to the PR's lines; v3 made the field a `u8` and
        /// added a method.
        fn changes_of() -> (
            ngt_core::xray::version_diff::VersionDiff,
            Option<ngt_core::xray::version_diff::ColourJob>,
        ) {
            let a_base = "use std::time::Duration;\n\n/// How long a session waits.\npub const WAIT: Duration = Duration::from_secs(10);\n\npub struct Session {\n    id: u64,\n    name: String,\n    started_ms: i64,\n}\n\nimpl Session {\n    pub fn new(id: u64, name: String) -> Self {\n        Self { id, name, started_ms: 0 }\n    }\n}\n";
            let a = a_base
                .replace(
                    "    started_ms: i64,\n",
                    "    started_ms: i64,\n    retries: u32,\n",
                )
                .replace("started_ms: 0 }", "started_ms: 0, retries: 0 }");
            let b_base = format!(
                "use std::fmt;\n{}",
                a_base.replace(
                    "/// How long a session waits.",
                    "/// How long a session waits, at most."
                )
            );
            let b = b_base
                .replace("    started_ms: i64,\n", "    started_ms: i64,\n    retries: u8,\n")
                .replace("started_ms: 0 }", "started_ms: 0, retries: 0 }")
                .replace(
                    "        Self { id, name, started_ms: 0, retries: 0 }\n    }\n",
                    "        Self { id, name, started_ms: 0, retries: 0 }\n    }\n\n    pub fn retry(&mut self) {\n        self.retries += 1;\n    }\n",
                );
            let f = file("src/session.rs", "modified", Lines::NotCounted, Some(false));
            // Each version's own change, as GitHub's compare sends it.
            let own = |old: &str, new: &str| {
                let h = ngt_core::xray::version_diff::hunks(
                    old,
                    new,
                    std::time::Duration::from_secs(30),
                )
                .unwrap();
                let size = ngt_core::xray::compare::Size {
                    additions: h.additions,
                    deletions: h.deletions,
                };
                (ngt_core::xray::interdiff::Patch::Hunks(h.hunks), Some(size))
            };
            let (pa, sa) = own(a_base, &a);
            let (pb, sb) = own(&b_base, &b);
            ngt_core::xray::interdiff::build(
                &f,
                &oid('a'),
                &oid('c'),
                (&pa, sa),
                (&pb, sb),
                [
                    Some(a_base.to_owned()),
                    Some(a.clone()),
                    Some(b_base.clone()),
                    Some(b.clone()),
                ],
                NOW - MIN,
                std::time::Duration::from_secs(30),
            )
        }

        /// Enter on session.rs in the new-base compare, and its answer and
        /// colours.
        fn changes_shown(icons: IconSet) -> Harness {
            let (diff, job) = changes_of();
            let mut h = shown(icons, new_base(), false);
            h.press(KeyCode::Enter);
            assert_eq!(h.app.view_name(), "Diff");
            h.app.update(&Update::VersionDiff {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
                diff: std::sync::Arc::new(diff),
            });
            if let Some(job) = job {
                h.app.update(&Update::VersionColours {
                    id: with_detail(MIN).summary.id,
                    a: oid('a'),
                    b: oid('c'),
                    path: "src/session.rs".into(),
                    colours: std::sync::Arc::new(job.run()),
                });
            }
            h
        }

        #[test]
        fn changes_diff_80x24() {
            insta::assert_snapshot!(changes_shown(IconSet::Unicode).screen(80, 24));
        }

        #[test]
        fn changes_diff_200x50() {
            insta::assert_snapshot!(changes_shown(IconSet::Unicode).screen(200, 50));
        }

        #[test]
        fn changes_diff_ascii_80x24() {
            insta::assert_snapshot!(changes_shown(IconSet::Ascii).screen(80, 24));
        }

        /// The patch of patches in colour, the view pushed as the compare
        /// pushes it: each line's code in the colour of its patch's own
        /// mark (then syntax colour), the changed outer marks in their
        /// line's colour. `palette`: the colour-blind one turns green
        /// into blue.
        fn changes_painted(palette: Palette) -> String {
            use ngt_tui::components::diff::{DiffView, Versions};
            let (diff, job) = changes_of();
            let mut h =
                Harness::themed(Theme::new(IconSet::Unicode, true).palette(palette)).with(normal());
            let pr = with_detail(MIN);
            h.app
                .handle_action(ngt_tui::action::Action::Push(Box::new(DiffView::versions(
                    pr.summary.clone(),
                    Versions {
                        a: oid('a'),
                        a_label: "v2".into(),
                        b: oid('c'),
                        b_label: "v3".into(),
                        path: "src/session.rs".into(),
                    },
                ))));
            h.app.update(&Update::VersionDiff {
                id: pr.summary.id.clone(),
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
                diff: std::sync::Arc::new(diff),
            });
            h.app.update(&Update::VersionColours {
                id: pr.summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
                colours: std::sync::Arc::new(job.expect("lines to colour").run()),
            });
            super::super::diff_view::painted(&h, 100, 24)
        }

        /// Review of #294: reading the file for colour failed (a rate
        /// limit): the lines show plain, and the header says why.
        #[test]
        fn a_failed_colour_read_says_why() {
            use ngt_tui::components::diff::{DiffView, Versions};
            let (mut diff, _) = changes_of();
            diff.colour_error = Some("rate limited by GitHub".into());
            let mut h = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
            let pr = with_detail(MIN);
            h.app
                .handle_action(ngt_tui::action::Action::Push(Box::new(DiffView::versions(
                    pr.summary.clone(),
                    Versions {
                        a: oid('a'),
                        a_label: "v2".into(),
                        b: oid('c'),
                        b_label: "v3".into(),
                        path: "src/session.rs".into(),
                    },
                ))));
            h.app.update(&Update::VersionDiff {
                id: pr.summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
                diff: std::sync::Arc::new(diff),
            });
            let screen = h.screen(220, 24);
            assert!(
                screen.contains("no syntax colour: rate limited by GitHub"),
                "{screen}"
            );
            assert!(screen.contains("+    retries: u8,"), "{screen}");
        }

        #[test]
        fn changes_diff_painted() {
            insta::assert_snapshot!(changes_painted(Palette::Default));
        }

        #[test]
        fn changes_diff_painted_colorblind() {
            insta::assert_snapshot!(changes_painted(Palette::Colorblind));
        }

        /// NEX-247: Enter on the PR's file after a rebase asks for its
        /// line diff; the view says what its marks mean and shows the
        /// size of the PR's own change at each version. It offers no
        /// writes, and no lines around its hunks.
        #[test]
        fn the_changes_diff_says_what_it_shows() {
            let mut h = shown(IconSet::Unicode, new_base(), false);
            let _ = commands_of(&mut h);
            h.press(KeyCode::Enter);
            assert!(commands_of(&mut h).contains(&Command::VersionDiff {
                id: with_detail(MIN).summary.id,
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
            }));
            let mut h = changes_shown(IconSet::Unicode);
            h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
            let screen = h.screen(150, 30);
            assert!(screen.contains("own change +6 −1 (was +2 −1)"), "{screen}");
            assert!(screen.contains("+ new, - dropped"), "{screen}");
            assert!(screen.contains("base moved"), "{screen}");
            assert!(!screen.contains("same base"), "{screen}");
            assert!(row_of(&screen, "src/session.rs").contains("+6 −1 (was +2 −1)"));
            // v2's field is dropped, v3's is new, each with its line in
            // its own version (the base's import moved v3's by one).
            assert!(row_of(&screen, "retries: u32,").contains(" 10    - +    retries: u32,"));
            assert!(row_of(&screen, "retries: u8,").contains("    11 + +    retries: u8,"));
            // The changed outer marks in reverse video, and the words that
            // changed between v2's line and v3's; the patch's own marks
            // and the kept lines are not.
            let marks = super::super::diff_view::marked(&h, 150, 30);
            assert!(marks.contains("[-] +    retries: [u32],"), "{marks}");
            assert!(marks.contains("[+] +    retries: [u8],"), "{marks}");
            assert!(
                marks.contains("   -        Self { id, name, started_ms: 0 }"),
                "{marks}"
            );
            let _ = commands_of(&mut h);
            for key in ['v', 'c', 'a', 'u'] {
                h.press(KeyCode::Char(key));
            }
            assert!(
                !commands_of(&mut h)
                    .iter()
                    .any(|c| matches!(c, Command::Prepare { .. }))
            );
            // Its hunk rows are not the file's: no lines around them to
            // show (`e`, `E` are not offered), and no writes even with the
            // PR's host ID.
            use ngt_tui::components::Component;
            use ngt_tui::components::diff::{DiffView, Versions};
            let pr = with_detail(MIN);
            let mut view = DiffView::versions(
                pr.summary.clone(),
                Versions {
                    a: oid('a'),
                    a_label: "v2".into(),
                    b: oid('c'),
                    b_label: "v3".into(),
                    path: "src/session.rs".into(),
                },
            )
            .with_node_id(Some(pr.node_id.clone()));
            view.update(&Update::VersionDiff {
                id: pr.summary.id.clone(),
                a: oid('a'),
                b: oid('c'),
                path: "src/session.rs".into(),
                diff: std::sync::Arc::new(changes_of().0),
            });
            let keys = view.keymap();
            for label in [
                "20 more lines around a hunk",
                "whole file or hunks only",
                "approve",
                "comment",
                "reply or resolve a thread",
            ] {
                let i = keys.iter().position(|e| e.label == label).unwrap();
                assert!(!view.available(i), "{label} is offered");
            }
        }

        /// Identical trees: the view says no file differs.
        #[test]
        fn no_file_differs() {
            let mut c = same_base();
            c.files.clear();
            let screen = shown(IconSet::Unicode, c, false).screen(100, 24);
            assert!(
                screen.contains("no file differs between v2 and after v2"),
                "{screen}"
            );
        }
    }
}

/// NEX-231: the TUI review of 2026-10-24.
mod review_fixes {
    use super::*;
    use ngt_core::grammar::PrTarget;

    /// The header's top line: messages and freshness.
    fn top(h: &Harness, w: u16) -> String {
        h.screen(w, 24)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    /// The line of keys: the footer below 120x35 (NEX-253).
    fn header(h: &Harness, w: u16) -> String {
        h.screen(w, 24)
            .lines()
            .last()
            .unwrap_or_default()
            .to_owned()
    }

    /// The selected row (reverse video), if any.
    fn selected(h: &Harness, w: u16, rows: u16) -> Option<String> {
        let backend = h.drawn(w, rows);
        let buf = backend.buffer();
        (1..rows).find_map(|y| {
            let reversed = (0..w).any(|x| {
                buf[(x, y)]
                    .modifier
                    .contains(ratatui::style::Modifier::REVERSED)
            });
            reversed.then(|| (0..w).map(|x| buf[(x, y)].symbol()).collect())
        })
    }

    /// Page keys move by more than a row in every list; PgUp comes back,
    /// Space pages as PgDn, `g` goes to the first row.
    #[test]
    fn page_keys_work_in_every_list() {
        let mut search = search_view::shown(IconSet::Unicode);
        search.press(KeyCode::Esc);
        // Heights with the footer line (NEX-253): the bodies of before.
        let lists = vec![
            ("list", Harness::new(IconSet::Unicode).with(normal()), 12),
            (":next", next_view::with_queue(IconSet::Unicode), 10),
            ("search", search, 15),
            ("overlap", change_areas::shown(IconSet::Unicode), 15),
            (":ci", ci_board::shown(IconSet::Unicode), 17),
        ];
        for (name, mut h, rows) in lists {
            let w = 120;
            let first = selected(&h, w, rows);
            assert!(first.is_some(), "{name}: a row is selected");
            h.press(KeyCode::Char('j'));
            let one = selected(&h, w, rows);
            h.press(KeyCode::Char('k'));
            assert_eq!(selected(&h, w, rows), first, "{name}: back on the first");
            h.press(KeyCode::PageDown);
            let page = selected(&h, w, rows);
            assert_ne!(page, first, "{name}: PgDn moves");
            assert_ne!(page, one, "{name}: PgDn moves more than j");
            h.press(KeyCode::PageUp);
            assert_eq!(selected(&h, w, rows), first, "{name}: PgUp comes back");
            h.press(KeyCode::Char(' '));
            assert_eq!(selected(&h, w, rows), page, "{name}: Space pages");
            h.press(KeyCode::Char('g'));
            assert_eq!(selected(&h, w, rows), first, "{name}: g goes to the top");
        }
        // `:ci` pages by lines: a PR row takes its line and its checks.
        // The whole board, top to bottom, gives each row's line.
        let all = ci_board::shown(IconSet::Unicode).screen(120, 60);
        // The chosen row has the cursor in its first cell (NEX-259).
        let tail = |l: &str| l.chars().skip(1).collect::<String>();
        let line_of = |row: &Option<String>| {
            let row = row.as_deref().expect("a selected row");
            all.lines()
                .position(|l| tail(l.trim_matches('"')) == tail(row))
                .unwrap_or_else(|| panic!("`{row}` not on the board\n{all}"))
        };
        let mut h = ci_board::shown(IconSet::Unicode);
        let rows = 16;
        let first = line_of(&selected(&h, 120, rows));
        h.press(KeyCode::PageDown);
        let moved = line_of(&selected(&h, 120, rows)) - first;
        // The body is 12 rows here (16 less the header, the board's head
        // and its gap): a page moves at most a screen, and more than a row.
        assert!((3..=12).contains(&moved), "PgDn moved {moved} lines");
    }

    /// `:ci` at every height: PgDn then PgUp comes back to the first
    /// row (NEX-264). A page that ends on a heading stays on the item
    /// before it; it used to go on past the heading, and PgUp then
    /// counted the heading's lines and stopped one PR short.
    #[test]
    fn ci_board_pages_back_at_every_height() {
        // From a body of 5 lines to the whole board on one screen.
        for rows in 9..=60 {
            let mut h = ci_board::shown(IconSet::Unicode);
            let first = selected(&h, 120, rows);
            assert!(first.is_some(), "{rows} rows: a row is selected");
            h.press(KeyCode::PageDown);
            h.press(KeyCode::PageUp);
            assert_eq!(selected(&h, 120, rows), first, "{rows} rows");
        }
    }

    /// The PR view pages and jumps: PgDn, Space and Ctrl-d page; `G`
    /// goes to the end and `g` back to the top.
    #[test]
    fn the_pr_view_pages_and_jumps() {
        let mut h = opened_with(with_detail(MIN));
        let top = h.screen(80, 12);
        h.press(KeyCode::PageDown);
        let paged = h.screen(80, 12);
        assert_ne!(paged, top, "PgDn scrolls");
        h.press(KeyCode::PageUp);
        assert_eq!(h.screen(80, 12), top, "PgUp comes back");
        h.press(KeyCode::Char(' '));
        assert_eq!(h.screen(80, 12), paged, "Space pages");
        h.press(KeyCode::Char('g'));
        h.app.handle_key(KeyEvent::new(
            KeyCode::Char('d'),
            crossterm::event::KeyModifiers::CONTROL,
        ));
        assert_eq!(h.screen(80, 12), paged, "Ctrl-d pages");
        h.press(KeyCode::Char('G'));
        let end = h.screen(80, 12);
        h.press(KeyCode::Char('j'));
        assert_eq!(h.screen(80, 12), end, "G is the end");
        h.press(KeyCode::Home);
        assert_eq!(h.screen(80, 12), top, "Home is the top");
    }

    /// Enter in the activity feed opens the event's PR, as landed does;
    /// an event whose PR is not known says so.
    #[test]
    fn enter_in_activity_opens_the_events_pr() {
        let mut h = activity_view::opened(IconSet::Unicode);
        h.app
            .update(&Update::Activity(Box::new(activity_view::feed())));
        let _ = commands_of(&mut h);
        // NEX-280: Enter is not offered there; its SIZE says `?`, not
        // `-` ("no PR"): the PR is not known.
        assert!(!offers(&mut h, "enter", "open PR"));
        let screen = h.screen(80, 24);
        let row = screen.lines().find(|l| l.starts_with("\"›")).unwrap();
        assert!(row.trim_end_matches([' ', '"']).ends_with('?'), "{row}");
        h.press(KeyCode::Enter);
        assert!(commands_of(&mut h).is_empty());
        assert!(
            top(&h, 200).contains("this event's PR is not known"),
            "{}",
            top(&h, 200)
        );
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "enter", "open PR"));
        h.press(KeyCode::Enter);
        let target = PrTarget::Ref {
            host: None,
            full_name: "cli/cli".into(),
            number: 14437,
        };
        assert!(
            commands_of(&mut h).contains(&Command::Find(target)),
            "Enter asks for the PR"
        );
    }

    /// Ctrl-D's message names the key that undoes it (founder, 2026-10-24).
    #[test]
    fn the_drafts_switch_says_how_to_undo_it() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), crossterm::event::KeyModifiers::CONTROL);
        h.app.handle_key(ctrl_d);
        assert!(top(&h, 120).contains("drafts hidden · ctrl-d shows them"));
        h.app.handle_key(ctrl_d);
        assert!(top(&h, 120).contains("drafts shown · ctrl-d hides them"));
    }

    /// While the search input has the keys, the footer says how to leave
    /// it; after Esc it says how to go back.
    #[test]
    fn search_says_how_to_leave_its_input() {
        let mut h = search_view::shown(IconSet::Unicode);
        let typing = header(&h, 80);
        assert!(typing.contains("esc leave the input"), "{typing}");
        h.press(KeyCode::Esc);
        let done = header(&h, 80);
        assert!(!done.contains("leave the input"), "{done}");
        assert!(done.contains("esc back"), "{done}");
    }

    /// `A` and `L` are left out of the keys inside their own view; the
    /// other one stays.
    #[test]
    fn a_and_l_are_not_offered_inside_their_own_view() {
        let a = header(&activity_view::opened(IconSet::Unicode), 200);
        assert!(!a.contains("A activity"), "{a}");
        assert!(a.contains("L landed"), "{a}");
        let l = header(&landed_view::opened(IconSet::Unicode), 200);
        assert!(!l.contains("L landed"), "{l}");
        assert!(l.contains("A activity"), "{l}");
    }

    /// A merged or closed PR offers no review, draft switch, review
    /// request or merge; a comment stays (GitHub takes it). The keys send
    /// nothing.
    #[test]
    fn a_closed_or_merged_pr_offers_no_review_writes() {
        // The footer holds `v approve` for an open PR.
        let open = header(&opened_with(with_detail(MIN)), 260);
        assert!(open.contains("v approve"), "{open}");
        for state in [PrState::Merged, PrState::Closed] {
            let mut v = with_detail(MIN);
            v.summary.state = state;
            let mut h = opened_with(v);
            let _ = commands_of(&mut h);
            let head = header(&h, 260);
            assert!(!head.contains("approve"), "{state:?}: {head}");
            h.press(KeyCode::Char('?'));
            let help = h.screen(120, 60);
            assert!(
                help.contains("comment"),
                "{state:?}: a comment stays\n{help}"
            );
            // " approve " with spaces: the legend says "approved".
            for gone in [
                " approve ",
                "request changes",
                "ready for review",
                "request review",
                "merge, when ready",
            ] {
                assert!(!help.contains(gone), "{state:?}: {gone} in help\n{help}");
            }
            h.press(KeyCode::Esc);
            for key in ['v', 'X', 'W', 'R', 'm'] {
                h.press(KeyCode::Char(key));
                assert!(
                    !commands_of(&mut h)
                        .iter()
                        .any(|c| matches!(c, Command::Prepare { .. })),
                    "{state:?}: {key} sent a write"
                );
            }
        }
    }
}

/// NEX-231: `v` approves and `c` comments in the diff, as in the PR view;
/// on a thread, `a` opens a menu: reply, and resolve or unresolve when
/// GitHub allows it. Each sends the PR view's `Prepare`.
mod diff_writes {
    use super::*;
    use ngt_core::review::{WriteKind, WriteTarget};

    /// The PR as the user sees it, with its head at the diff's head, and
    /// `change` made to its first thread.
    fn view(change: impl Fn(&mut ThreadRecord)) -> PrView {
        let mut v = with_detail(MIN);
        v.summary.details.as_mut().unwrap().head_sha = Some(diff_view::sample().head_oid);
        change(&mut v.detail.as_mut().unwrap().threads[0]);
        v
    }

    /// The PR view of `pr`, nothing sent yet.
    fn pr_view(pr: PrView) -> Harness {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(pr)));
        let _ = commands_of(&mut h);
        h
    }

    /// `d` from the PR view, and the diff's answer; drawn once, as a run
    /// does before the next key.
    fn diff(mut h: Harness) -> Harness {
        h.press(KeyCode::Char('d'));
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id),
                _ => None,
            })
            .expect("d asks for the diff");
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(diff_view::sample())),
            current: true,
        });
        let _ = commands_of(&mut h);
        let _ = h.screen(80, 24);
        h
    }

    /// The `Prepare` the last keys sent, if any.
    fn prepare(h: &mut Harness) -> Option<(WriteTarget, WriteKind)> {
        commands_of(h).into_iter().find_map(|c| match c {
            Command::Prepare { target, kind } => Some((target, kind)),
            _ => None,
        })
    }

    /// The `Prepare` that `key` sends; Esc then closes its dialog.
    fn prepared_by(h: &mut Harness, key: char) -> (WriteTarget, WriteKind) {
        h.press(KeyCode::Char(key));
        let sent = prepare(h).unwrap_or_else(|| panic!("{key} sent no prepare"));
        h.press(KeyCode::Esc);
        assert!(!h.app.dialog_open());
        sent
    }

    /// The diff of `pr` with its menu open on the first thread.
    fn menu(pr: PrView, icons: IconSet) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(pr)));
        let _ = commands_of(&mut h);
        let mut h = diff(h);
        // Long enough on screen to be seen (NEX-295).
        h.dwelt(80, 24);
        h.press(KeyCode::Char('a'));
        h
    }

    pub(super) fn menu_open() -> Harness {
        menu(view(|_| {}), IconSet::Unicode)
    }

    /// The PR with its first thread resolved; GitHub lets the viewer
    /// unresolve it when `can` holds.
    fn resolved(can: bool) -> PrView {
        view(move |th| {
            th.is_resolved = true;
            th.viewer_can_resolve = Some(false);
            th.viewer_can_unresolve = Some(can);
        })
    }

    #[test]
    fn v_and_c_in_the_diff_send_what_the_pr_view_sends() {
        let mut h = pr_view(view(|_| {}));
        let approve = prepared_by(&mut h, 'v');
        let comment = prepared_by(&mut h, 'c');
        assert_eq!(approve.1, WriteKind::Approve);
        assert_eq!(comment.1, WriteKind::Comment);
        let mut h = diff(h);
        assert_eq!(prepared_by(&mut h, 'v'), approve);
        assert_eq!(prepared_by(&mut h, 'c'), comment);
    }

    /// The head the user saw in the diff is the diff's: a diff of an
    /// older head makes the dialog say the PR moved, and nothing is sent.
    #[test]
    fn a_write_from_the_diff_names_the_diffs_head() {
        let mut moved = view(|_| {});
        moved.summary.details.as_mut().unwrap().head_sha = Some("fedcba9876543210".into());
        let mut h = diff(pr_view(moved));
        h.press(KeyCode::Char('v'));
        let (target, kind) = prepare(&mut h).expect("v sent a prepare");
        assert_eq!(
            target.seen_head.as_deref(),
            Some(diff_view::sample().head_oid.as_str())
        );
        // GitHub reports the newer head: the dialog stops, and `y`
        // sends nothing.
        let mut host = writes::context(vec![]);
        host.head_oid = "fedcba9876543210".into();
        h.app.update(&Update::Prepared {
            target,
            kind,
            context: host,
        });
        let screen = h.screen(200, 50);
        assert!(screen.contains("new commits since you looked"), "{screen}");
        h.press(KeyCode::Char('y'));
        let sent = commands_of(&mut h);
        assert!(
            !sent.iter().any(|c| matches!(c, Command::Write(_))),
            "{sent:?}"
        );
    }

    #[test]
    fn diff_thread_menu_80x24() {
        let screen = menu_open().screen(80, 24);
        assert!(screen.contains("thread at src/session.rs:84"), "{screen}");
        // The chosen row has the cursor (NEX-259).
        assert!(screen.contains("│›reply"), "{screen}");
        assert!(screen.contains("│ resolve"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn diff_thread_menu_200x50() {
        insta::assert_snapshot!(menu_open().screen(200, 50));
    }

    #[test]
    fn diff_thread_menu_ascii_80x24() {
        insta::assert_snapshot!(menu(view(|_| {}), IconSet::Ascii).screen(80, 24));
    }

    /// Each entry prepares its write on the menu's thread; Esc and `q`
    /// close the menu and send nothing, and `q` does not quit.
    #[test]
    fn each_menu_entry_prepares_its_write_on_the_thread() {
        let mut h = menu_open();
        h.press(KeyCode::Enter);
        let (target, kind) = prepare(&mut h).expect("reply");
        assert_eq!(kind, WriteKind::Reply);
        assert_eq!(target.thread.as_deref(), Some("T_1"));
        assert_eq!(target.node_id, "PR_1");

        let mut h = menu_open();
        h.press(KeyCode::Down);
        h.press(KeyCode::Enter);
        let (target, kind) = prepare(&mut h).expect("resolve");
        assert_eq!(kind, WriteKind::Resolve);
        assert_eq!(target.thread.as_deref(), Some("T_1"));
        // The dialog names the thread by its place, as from the PR view.
        let screen = h.screen(200, 50);
        assert!(screen.contains("thread at src/session.rs:84"), "{screen}");

        for close in [KeyCode::Esc, KeyCode::Char('q')] {
            let mut h = menu_open();
            h.press(close);
            assert!(prepare(&mut h).is_none(), "{close:?} sent a write");
            assert!(!h.app.should_quit(), "{close:?} quit");
            let screen = h.screen(80, 24);
            assert!(!screen.contains("enter pick"), "{close:?}: {screen}");
            assert!(screen.contains("src/session.rs"), "the diff: {screen}");
        }
    }

    /// A resolved thread offers unresolve when GitHub allows it; when it
    /// does not, only reply (`review::thread_refusal`).
    #[test]
    fn a_resolved_thread_offers_unresolve_when_github_allows_it() {
        let mut h = menu(resolved(true), IconSet::Unicode);
        let screen = h.screen(80, 24);
        assert!(screen.contains("│ unresolve"), "{screen}");
        insta::assert_snapshot!("diff_thread_menu_resolved_80x24", screen);
        h.press(KeyCode::Down);
        h.press(KeyCode::Enter);
        let (target, kind) = prepare(&mut h).expect("unresolve");
        assert_eq!(kind, WriteKind::Unresolve);
        assert_eq!(target.thread.as_deref(), Some("T_1"));

        let mut h = menu(resolved(false), IconSet::Unicode);
        let screen = h.screen(80, 24);
        assert!(screen.contains("│›reply"), "{screen}");
        assert!(!screen.contains("│ unresolve"), "{screen}");
        assert!(!screen.contains("│ resolve"), "{screen}");
        h.press(KeyCode::Down);
        h.press(KeyCode::Enter);
        assert_eq!(prepare(&mut h).map(|p| p.1), Some(WriteKind::Reply));

        // Someone resolves the thread while the menu is open: the PR read
        // again changes what the menu offers.
        let mut h = menu_open();
        h.app.update(&Update::Pr(Box::new(resolved(true))));
        let screen = h.screen(80, 24);
        assert!(screen.contains("│ unresolve"), "{screen}");
    }

    /// The PR read again while the menu is open keeps the chosen write,
    /// never its row. "resolve" was chosen and the thread was resolved on
    /// GitHub: the menu closes and says why; Enter must not unresolve.
    /// "reply" was chosen: it stays chosen.
    #[test]
    fn a_fresh_read_keeps_the_chosen_write_not_its_row() {
        let mut h = menu_open();
        h.press(KeyCode::Down);
        h.app.update(&Update::Pr(Box::new(resolved(true))));
        let screen = h.screen(80, 24);
        assert!(screen.contains("the thread changed on GitHub"), "{screen}");
        assert!(!screen.contains("enter pick"), "{screen}");
        h.press(KeyCode::Enter);
        let sent = prepare(&mut h);
        assert!(
            !matches!(sent, Some((_, WriteKind::Unresolve))),
            "Enter unresolved a thread the user chose to resolve: {sent:?}"
        );

        let mut h = menu_open();
        h.app.update(&Update::Pr(Box::new(resolved(true))));
        h.press(KeyCode::Enter);
        assert_eq!(prepare(&mut h).map(|p| p.1), Some(WriteKind::Reply));
    }

    /// A fresh read without the menu's thread closes the menu and says
    /// so; Enter then sends nothing for that thread.
    #[test]
    fn a_thread_gone_from_a_fresh_read_closes_the_menu() {
        let mut h = menu_open();
        let mut gone = view(|_| {});
        gone.detail.as_mut().unwrap().threads.remove(0);
        h.app.update(&Update::Pr(Box::new(gone)));
        let screen = h.screen(80, 24);
        assert!(
            screen.contains("the thread is no longer in the PR"),
            "{screen}"
        );
        assert!(!screen.contains("enter pick"), "{screen}");
        h.press(KeyCode::Enter);
        assert!(prepare(&mut h).is_none());
    }

    /// Merged and closed PRs offer no review in the diff, as in the PR
    /// view (NEX-231 part 1); a comment and the thread menu stay.
    #[test]
    fn a_merged_pr_offers_no_approve_in_the_diff() {
        for state in [PrState::Merged, PrState::Closed] {
            let mut pr = view(|_| {});
            pr.summary.state = state;
            let mut h = diff(pr_view(pr));
            h.press(KeyCode::Char('v'));
            assert!(prepare(&mut h).is_none(), "{state:?}: v sent a write");
            h.press(KeyCode::Char('?'));
            let help = h.screen(120, 60);
            assert!(!help.contains(" approve "), "{state:?}\n{help}");
            assert!(help.contains("comment"), "{state:?}\n{help}");
            assert!(
                help.contains("reply or resolve a thread"),
                "{state:?}\n{help}"
            );
            h.press(KeyCode::Esc);
            assert_eq!(prepared_by(&mut h, 'c').1, WriteKind::Comment, "{state:?}");
        }
    }

    /// The diff opened from the list knows the PR's host ID only when
    /// the PR's detail comes: until then it offers no write.
    #[test]
    fn the_diff_offers_writes_once_the_pr_is_known() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('d'));
        let id = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::OpenDiff(id) => Some(id),
                _ => None,
            })
            .expect("d asks for the diff");
        h.app.update(&Update::Diff {
            id,
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(diff_view::sample())),
            current: true,
        });
        let _ = h.screen(80, 24);
        h.press(KeyCode::Char('c'));
        assert!(prepare(&mut h).is_none(), "c before the PR is known");
        h.app.update(&Update::Pr(Box::new(view(|_| {}))));
        assert_eq!(prepared_by(&mut h, 'c').1, WriteKind::Comment);
    }

    /// NEX-200: after a write from the diff, the PR read again shows in
    /// the diff and in the PR view below it; the thread stays chosen by
    /// its ID, so the next `a` acts on it again.
    #[test]
    fn a_write_from_the_diff_shows_in_the_diff_and_the_pr_view() {
        let mut h = menu_open();
        h.press(KeyCode::Down);
        h.press(KeyCode::Enter);
        writes::prepared(&mut h, writes::context(vec![]));
        h.press(KeyCode::Char('y'));
        let w = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Write(w) => Some(*w),
                _ => None,
            })
            .expect("y sends the write");
        assert_eq!(w.kind, WriteKind::Resolve);
        assert_eq!(w.target.thread.as_deref(), Some("T_1"));
        // The session reads the PR again and sends it, then the outcome.
        let fresh = view(|th| {
            th.is_resolved = true;
            th.viewer_can_resolve = Some(false);
            th.viewer_can_unresolve = Some(true);
        });
        h.app.update(&Update::Pr(Box::new(fresh)));
        h.app.update(&Update::Written {
            target: w.target,
            kind: w.kind,
            refresh_failed: None,
        });
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("done: resolve a thread on org/api-gateway#4812"),
            "{screen}"
        );
        // The diff took the fresh PR: the thread now offers unresolve.
        h.press(KeyCode::Char('a'));
        let screen = h.screen(80, 24);
        assert!(screen.contains("│ unresolve"), "{screen}");
        h.press(KeyCode::Esc);
        // The PR view below took it too.
        h.press(KeyCode::Esc);
        let screen = h.screen(200, 50);
        assert!(screen.contains("THREADS 0 open · 2 resolved"), "{screen}");
        assert!(screen.contains("✓ src/session.rs:84 resolved"), "{screen}");
    }
}

/// NEX-234: `:xray path`, one path in foldable sections.
mod xray_path_view {
    use super::*;
    use ngt_core::landed::{Ci, LandedRow, PrLink, Release, RevertLink};
    use ngt_core::overlap::{Files, Input, Why};
    use ngt_core::xray::path::{
        Ask, MergedPr, OwnersFile, PathKind, Review, Stored, StoredFacts, View, Window, build,
    };
    use ngt_proto::Mergeable;

    pub(super) const PATH: &str = "src/session/refresh.rs";

    pub(super) fn ask() -> Ask {
        Ask::new("org/api-gateway", PATH, None).unwrap()
    }

    fn open_pr(number: u64, title: &str, mergeable: Option<Mergeable>) -> PrSummary {
        let mut p = pr(
            "org/api-gateway",
            number,
            title,
            Some("mkoenig"),
            number as i64 * MIN,
            Some((Some(CiState::Success), Some(ReviewDecision::Approved))),
        );
        p.id.repo_db_id = 7;
        let d = p.details.as_mut().unwrap();
        d.base_ref = Some("main".into());
        d.mergeable = mergeable.map(|m| (m, NOW - 2 * MIN));
        p
    }

    pub(super) fn merged(number: u64, ago: i64, files: &[&str], total: u64) -> MergedPr {
        MergedPr {
            number,
            title: format!("Session change {number}"),
            author_kind: ngt_proto::AuthorKind::User,
            author: Some(
                if number.is_multiple_of(2) {
                    "lena-s"
                } else {
                    "mkoenig"
                }
                .into(),
            ),
            merged_at_ms: NOW - ago,
            merge_oid: Some(format!("{:0>40}", number)),
            files: files.iter().map(|f| (*f).to_owned()).collect(),
            files_total: total,
            reviews: vec![Review {
                login: Some("sam".into()),
                kind: ngt_proto::AuthorKind::User,
                state: "APPROVED".into(),
                at_ms: Some(NOW - ago - HOUR),
            }],
            reviews_total: 1,
        }
    }

    fn landed(oid: String, ci: Ci, release: Release, reverted: bool) -> LandedRow {
        LandedRow {
            repo: "org/api-gateway".into(),
            oid,
            headline: "x".into(),
            author_login: None,
            landed_at_ms: NOW - DAY,
            kind: "merge".into(),
            actor_login: None,
            position: 0,
            pr: PrLink::Unknown,
            ci,
            failed: vec![],
            red: vec![],
            release,
            reverts: RevertLink::None,
            reverted_by: if reverted {
                RevertLink::Commit {
                    oid: "f".repeat(40),
                    pr: PrLink::Pr(99),
                }
            } else {
                RevertLink::None
            },
            retention: ngt_core::ci::Retention::default(),
            pr_facts: None,
            size: None,
            passed_on_retry: vec![],
            timing: Default::default(),
        }
    }

    /// Two open PRs on the path (one conflicting), one not known; four
    /// merged PRs, two in the landed feed (one reverted), one with a cut
    /// list; CODEOWNERS with a team on the folder; files that change with
    /// it.
    pub(super) fn stored() -> Stored {
        let files = |paths: &[&str]| {
            Ok(Files {
                paths: paths.iter().map(|p| (*p).to_owned()).collect(),
                fetched_at_ms: NOW - 3 * MIN,
            })
        };
        let open = vec![
            Input {
                pr: open_pr(21, "Fix token refresh race", Some(Mergeable::Conflicting)),
                base: Some("main".into()),
                files: files(&[PATH, "tests/session.rs"]),
            },
            Input {
                pr: open_pr(22, "Retry refresh with backoff", Some(Mergeable::Mergeable)),
                base: Some("main".into()),
                files: files(&["src/session/refresh.rs"]),
            },
            Input {
                pr: open_pr(23, "Unrelated docs", Some(Mergeable::Mergeable)),
                base: Some("main".into()),
                files: files(&["README.md"]),
            },
            Input {
                pr: open_pr(24, "Rename the crate", None),
                base: Some("main".into()),
                files: Err(Why::Cut {
                    listed: 100,
                    total: 412,
                }),
            },
        ];
        let co = [PATH, "tests/session.rs", "src/session/store.rs"];
        let mut bot = merged(33, 3 * DAY, &co, 3);
        bot.author = Some("dependabot".into());
        bot.author_kind = ngt_proto::AuthorKind::Bot;
        let prs = vec![
            merged(31, 2 * HOUR, &co, 3),
            merged(32, DAY, &co, 3),
            bot,
            merged(34, 9 * DAY, &[PATH, "tests/session.rs"], 2),
        ];
        let mut landed_rows = std::collections::HashMap::new();
        for (m, ci, release, reverted) in [
            (&prs[0], Ci::Running, Release::NotYet, false),
            (
                &prs[1],
                Ci::Fail,
                Release::Tag {
                    name: "v2.4.0".into(),
                    prerelease: false,
                },
                true,
            ),
        ] {
            let oid = m.merge_oid.clone().unwrap();
            landed_rows.insert(oid.clone(), landed(oid, ci, release, reverted));
        }
        Stored {
            repo_id: Some(7),
            facts: Some(StoredFacts {
                branch: Some("main".into()),
                kind: Some((PathKind::File, NOW - 20 * MIN)),
                owners: OwnersFile::Text {
                    place: ".github/CODEOWNERS".into(),
                    text: "* @org/maintainers\n/src/session/ @org/auth-team @lena-s\n".into(),
                },
                owner_errors: Some(vec![]),
                fetched_at_ms: NOW - 20 * MIN,
            }),
            window: Some(Window {
                from_ms: NOW - 40 * DAY,
                to_ms: NOW - 20 * MIN,
                fetched_at_ms: NOW - 20 * MIN,
            }),
            open,
            open_problems: vec![],
            merged: prs,
            merged_cut: vec![merged(35, 5 * DAY, &["Cargo.lock"], 412)],
            landed: landed_rows,
            open_cut_touching: Default::default(),
        }
    }

    pub(super) fn view() -> View {
        build(&ask(), &stored(), NOW)
    }

    /// NEX-283: from 160 columns a PR's title stops at 72 cells, cut with
    /// the ellipsis, and the row ends sooner. Its facts end in one place,
    /// as the author starts in one place, whatever the facts' width.
    #[test]
    fn a_wide_path_caps_the_title_and_keeps_the_columns() {
        let mut v = view();
        v.open.prs[0].pr.title = long_title();
        let h = shown_with(IconSet::Unicode, v);
        let screen = h.screen(200, 50);
        assert_eq!(cut_cells(&screen, "A very"), 72, "{screen}");
        for row in ["#22 ", "#24 "] {
            assert_eq!(
                col(&screen, row, "mkoenig"),
                col(&screen, "A very", "mkoenig"),
                "{row}\n{screen}"
            );
        }
        assert!(col(&screen, "#22 ", "mkoenig") < 140, "{screen}");
        assert!(cut_cells(&h.screen(159, 50), "A very") > 72);
    }

    /// The bar, then the session's answer.
    pub(super) fn shown(icons: IconSet) -> Harness {
        shown_with(icons, view())
    }

    fn shown_with(icons: IconSet, view: View) -> Harness {
        let mut h = Harness::new(icons).with(normal());
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char(':'));
        type_text(&mut h, &format!("xray path org/api-gateway {PATH}"));
        h.press(KeyCode::Enter);
        assert!(
            commands_of(&mut h).contains(&Command::XrayPath {
                ask: ask(),
                refresh: false
            }),
            "asked for the path"
        );
        h.app.update(&Update::XrayPath {
            view: std::sync::Arc::new(view),
            reading: false,
        });
        h
    }

    #[test]
    fn path_80x24() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(80, 24));
    }

    #[test]
    fn path_200x50() {
        insta::assert_snapshot!(shown(IconSet::Unicode).screen(200, 50));
    }

    #[test]
    fn path_ascii_80x24() {
        insta::assert_snapshot!(shown(IconSet::Ascii).screen(80, 24));
    }

    /// NEX-259: the path view in colour: its section heads, the cursor
    /// and each state in its tone.
    #[test]
    fn path_painted() {
        let h = in_colour(|| shown(IconSet::Unicode));
        insta::assert_snapshot!(super::diff_view::painted(&h, 120, 40));
    }

    /// NEX-285: a merged PR's landed CI in ngt's words, as the open PRs'
    /// and landed's: never core's short words (`fail`, `pass`).
    #[test]
    fn merged_prs_say_ci_in_ngts_words() {
        let screen = shown(IconSet::Unicode).screen(200, 50);
        assert!(
            screen.contains("CI failing · v2.4.0 · reverted"),
            "{screen}"
        );
        assert!(screen.contains("CI running · not released"), "{screen}");
        assert!(!screen.contains("CI fail "), "{screen}");
    }

    /// Nothing read yet: each section says so and how to read it, never
    /// "none".
    #[test]
    fn a_path_never_read_says_so_in_each_section() {
        let stored = Stored {
            repo_id: None,
            ..Stored::default()
        };
        let h = shown_with(IconSet::Unicode, build(&ask(), &stored, NOW));
        let screen = h.screen(120, 30);
        assert!(
            screen.contains("not read on the default branch"),
            "{screen}"
        );
        assert!(
            screen.contains("not read: r reads the merged PRs"),
            "{screen}"
        );
        assert!(
            screen.contains("no open PR of this repo in your sections"),
            "{screen}"
        );
        assert!(!screen.contains("no merged PR touched it"), "{screen}");
        assert!(!screen.contains("no owner"), "{screen}");
    }

    /// Enter opens an open PR, finds a merged one, folds a section and
    /// opens the path view of a file that changes with it; `r` reads
    /// again from the host.
    #[test]
    fn enter_opens_and_folds_and_r_reads_again() {
        let mut h = shown(IconSet::Unicode);
        let _ = h.screen(120, 40);
        // The first row is the open PRs' heading; then #21.
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Enter);
        assert_eq!(h.opened_id().map(|id| id.number), Some(21));

        let mut h = shown(IconSet::Unicode);
        let _ = h.screen(120, 40);
        h.press(KeyCode::Char('}'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Enter);
        assert!(commands_of(&mut h).iter().any(|c| matches!(
            c,
            Command::Find(ngt_core::grammar::PrTarget::Ref { number: 31, full_name, .. }) if full_name == "org/api-gateway"
        )));

        let mut h = shown(IconSet::Unicode);
        let _ = h.screen(120, 40);
        h.press(KeyCode::Enter);
        let folded = h.screen(120, 40);
        assert!(!folded.contains("Fix token refresh race"), "{folded}");
        h.press(KeyCode::Char('G'));
        h.press(KeyCode::Enter);
        let cmds = commands_of(&mut h);
        assert!(
            cmds.iter().any(|c| matches!(c, Command::XrayPath { ask, refresh: false } if ask.path == "src/session/store.rs")),
            "{cmds:?}"
        );
        h.press(KeyCode::Char('r'));
        let cmds = commands_of(&mut h);
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Command::XrayPath { refresh: true, .. })),
            "{cmds:?}"
        );
    }

    /// A read that adds a newer merge keeps the cursor on the same PR:
    /// Enter acts on what the user chose, not on its old place.
    #[test]
    fn the_cursor_stays_on_its_pr_when_a_newer_merge_arrives() {
        let mut h = shown(IconSet::Unicode);
        let _ = h.screen(120, 40);
        h.press(KeyCode::Char('}'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        let _ = commands_of(&mut h);
        let mut more = stored();
        more.merged.insert(0, merged(36, HOUR, &[PATH], 1));
        h.app.update(&Update::XrayPath {
            view: std::sync::Arc::new(build(&ask(), &more, NOW)),
            reading: false,
        });
        let _ = h.screen(120, 40);
        h.press(KeyCode::Enter);
        let cmds = commands_of(&mut h);
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                Command::Find(ngt_core::grammar::PrTarget::Ref { number: 32, .. })
            )),
            "{cmds:?}"
        );
    }

    /// `T` in the diff opens the path view of the file on top.
    #[test]
    fn t_in_the_diff_opens_the_file_as_a_path() {
        let mut h = diff_view::diff_open(IconSet::Unicode);
        let _ = h.screen(120, 40);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('T'));
        let cmds = commands_of(&mut h);
        assert!(
            cmds.iter().any(
                |c| matches!(c, Command::XrayPath { ask, .. } if ask.repo == "org/api-gateway")
            ),
            "{cmds:?}"
        );
        assert!(h.waited(120, 40).contains("Reading the path"));
    }
}

/// NEX-252: with 24-bit colour and the terminal's own colours, the list
/// draws the selected row on a selection tone instead of reverse video,
/// and the key labels in the muted tone, on dark and on light.
/// Without the colours it falls back to reverse video and dim text.
#[test]
fn the_list_takes_its_tones_from_the_terminal() {
    use ngt_tui::theme::{Background, Colours};
    use ratatui::style::{Color, Modifier};
    let draw = |theme: Theme| {
        let h = Harness::themed(theme).with(normal());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| h.app.render(f)).unwrap();
        terminal.backend().buffer().clone()
    };
    let row_of = |buf: &ratatui::buffer::Buffer, text: &str| {
        (0..24)
            .find(|&y| {
                let line: String = (0..80).map(|x| buf[(x, y)].symbol().to_owned()).collect();
                line.contains(text)
            })
            .expect("drawn")
    };
    let plain = draw(Theme::new(IconSet::Unicode, true).truecolor(true));
    let y = row_of(&plain, "#4812");
    let reversed: Vec<u16> = (0..80)
        .filter(|&x| plain[(x, y)].modifier.contains(Modifier::REVERSED))
        .collect();
    assert!(reversed.len() > 40, "{reversed:?}");
    // The footer's first key label (NEX-253): ` enter open · …`.
    let (footer, open) = (23, 7);
    let label: String = (open..open + 4)
        .map(|x| plain[(x, footer)].symbol().to_owned())
        .collect();
    assert_eq!(label, "open");
    assert!(plain[(open, footer)].modifier.contains(Modifier::DIM));
    for (kind, colours) in [
        (
            Background::Dark,
            Colours {
                fg: [0xdc; 3],
                bg: [0x15, 0x19, 0x1f],
            },
        ),
        (
            Background::Light,
            Colours {
                fg: [0x10; 3],
                bg: [0xfa; 3],
            },
        ),
    ] {
        let toned = Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(Some(kind), Some(colours));
        let buf = draw(toned);
        assert_eq!(row_of(&buf, "#4812"), y);
        // The tone covers the cells reverse video covered, and no others.
        let toned_cells: Vec<u16> = (0..80)
            .filter(|&x| buf[(x, y)].bg == toned.selected.bg.unwrap())
            .collect();
        assert_eq!(toned_cells, reversed, "{kind:?}");
        assert!((0..80).all(|x| !buf[(x, y)].modifier.contains(Modifier::REVERSED)));
        assert_eq!(buf[(open, footer)].fg, toned.muted.fg.unwrap(), "{kind:?}");
        assert!(matches!(toned.muted.fg, Some(Color::Rgb(..))));
    }
}

/// NEX-280 (founder, 2026-11-03): a key that cannot act on the row under
/// the cursor, but can on other rows, keeps its cell, blank. Moving the
/// cursor between such rows moves no other key, in the grid or in the
/// footer.
#[test]
fn a_key_the_row_cannot_use_keeps_its_cell_blank() {
    // The grid's rows (large) or the footer line (small).
    let keys = |h: &Harness, w: u16, rows: u16| -> Vec<String> {
        let screen = h.screen(w, rows);
        let lines: Vec<&str> = screen.lines().collect();
        let keys = if rows >= 35 {
            &lines[2..8]
        } else {
            &lines[lines.len() - 1..]
        };
        keys.iter().map(|l| (*l).to_owned()).collect()
    };
    // Every cell is the same, or blank where the key was.
    let blanked = |with: &[String], without: &[String], gone: &[&str]| {
        let both = format!("{}\n--\n{}", with.join("\n"), without.join("\n"));
        for (a, b) in with.iter().zip(without) {
            assert_eq!(a.chars().count(), b.chars().count(), "{both}");
            assert!(
                a.chars().zip(b.chars()).all(|(x, y)| x == y || y == ' '),
                "a key moved:\n{both}"
            );
            // No `·` beside the blank: both separators are spaces.
            assert!(!b.contains("  ·") && !b.contains("·  "), "{both}");
        }
        for g in gone {
            assert!(with.iter().any(|l| l.contains(g)), "{g}:\n{both}");
            assert!(!without.iter().any(|l| l.contains(g)), "{g}:\n{both}");
        }
    };
    // 200x30: the small header with a wide footer (review of #392).
    for (w, rows) in [(200, 50), (200, 30), (80, 24)] {
        // `d` and `C` (NEX-289) have no room in the 80x24 footer.
        let large = |keys: &'static [&'static str]| if w >= 200 { keys } else { &[] };
        // Landed: the first commit has a PR, the third is a direct push.
        // Enter and `C` say "runs" in the same cells (NEX-290); `d` goes.
        let mut h = landed_view::opened(IconSet::Unicode);
        let with = keys(&h, w, rows);
        for _ in 0..2 {
            h.press(KeyCode::Char('j'));
        }
        let same = |l: &String| {
            l.replace("CI runs", "open PR")
                .replace("C runs  ", "C checks")
        };
        let direct: Vec<String> = keys(&h, w, rows).iter().map(same).collect();
        blanked(&with, &direct, large(&["d diff"]));
        // The red landing with a PR: only `C` changes its word.
        h.press(KeyCode::Char('k'));
        let red: Vec<String> = keys(&h, w, rows).iter().map(same).collect();
        assert_eq!(with, red);
        let go = [&["open PR"][..], large(&["d diff", "C checks"])].concat();
        // Activity: the first event's PR is not known, the second's is.
        let mut h = activity_view::opened(IconSet::Unicode);
        let without = keys(&h, w, rows);
        h.press(KeyCode::Char('j'));
        blanked(&keys(&h, w, rows), &without, &go);
        // The CI board: a PR, then a red branch (NEX-289).
        let mut h = ci_board::shown(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        let with = keys(&h, w, rows);
        for _ in 0..4 {
            h.press(KeyCode::Char('j'));
        }
        // `p`'s label is short in the footer: its blank cell is checked
        // by the place of the keys after it.
        blanked(&with, &keys(&h, w, rows), large(&["d diff"]));
        // Search: a PR hit, then a landed commit.
        let mut h = search_view::shown(IconSet::Unicode);
        h.press(KeyCode::Esc);
        let with = keys(&h, w, rows);
        for _ in 0..4 {
            h.press(KeyCode::Char('j'));
        }
        blanked(&with, &keys(&h, w, rows), large(&["d diff", "C checks"]));
        // The path view: a section's heading, then an open PR.
        let mut h = xray_path_view::shown(IconSet::Unicode);
        let _ = h.screen(w, rows);
        let without = keys(&h, w, rows);
        h.press(KeyCode::Char('j'));
        blanked(&keys(&h, w, rows), &without, large(&["d diff", "C checks"]));
        // Checks: `test (linux)` failed; a commit status has no log and
        // no run.
        let mut h = ci_view::shown(IconSet::Unicode);
        let with = keys(&h, w, rows);
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        blanked(&with, &keys(&h, w, rows), &["enter log", "R re-run"]);
    }
}

/// NEX-280 (review of #384): a key no row shown can use drops out, it
/// keeps no blank cell. Landed's Direct tab holds only direct pushes;
/// an activity feed whose PRs are all not known has no PR to open.
#[test]
fn a_key_no_row_can_use_drops_out() {
    // The footer's hints, with no gap a blank cell would leave.
    let footer = |h: &Harness| {
        let screen = h.screen(80, 24);
        let line = screen
            .lines()
            .last()
            .unwrap()
            .trim_matches('"')
            .trim()
            .to_owned();
        assert!(!line.contains("    "), "a blank cell: {line}");
        line
    };
    let mut h = landed_view::opened(IconSet::Unicode);
    assert!(footer(&h).contains("enter open PR"));
    h.press(KeyCode::Char('4'));
    assert!(
        h.screen(80, 24).contains("[4 Direct 2]"),
        "{}",
        h.screen(80, 24)
    );
    assert!(!footer(&h).contains("open PR"));
    let mut h = activity_view::opened(IconSet::Unicode);
    let mut feed = activity_view::feed();
    for r in &mut feed.rows {
        r.pr = None;
    }
    h.app.update(&Update::Activity(Box::new(feed)));
    h.press(KeyCode::Char('j'));
    assert!(!footer(&h).contains("open PR"));
}

/// NEX-253: the header by the terminal's size, and Ctrl-E.
mod header_size {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ngt_tui::keys::{Entry, Hint};

    fn ctrl_e(h: &mut Harness) {
        h.app
            .handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    }

    /// The large header's heading row, if it shows.
    fn grid(screen: &str) -> bool {
        screen
            .lines()
            .nth(2)
            .is_some_and(|l| l.contains("NAVIGATE") && l.contains("GO TO"))
    }

    /// From 120x35 every view has the large header: the context block,
    /// the four groups, and no label cut in the key columns. One column
    /// or one row less, the header is one line and the keys are in the
    /// footer. Help always shows; quit always in the footer, and in the
    /// grid where a row is free (founder, 2026-11-01).
    #[test]
    fn large_terminals_get_the_grid_and_small_ones_the_footer() {
        for (name, h) in every_view() {
            let screen = h.screen(120, 35);
            let lines: Vec<&str> = screen.lines().collect();
            let keys: String = lines[3..7]
                .iter()
                .map(|l| l.chars().skip(32).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(!keys.contains('⋯'), "{name}: a cut label\n{keys}");
            // Overlays and inputs show their own keys; every other view
            // offers quit and help (NEX-44, NEX-73).
            let own_keys = [
                "filter",
                "help",
                "bar",
                "file filter",
                "activity facets",
                "landed facets",
                "next facets",
                "ci facets",
                "confirm",
                "reviewer picker",
                "compare picker",
                "diff thread",
                "search",
                "reviewers",
            ];
            if !own_keys.contains(&name) {
                assert!(grid(&screen), "{name}:\n{screen}");
                // The view's own keys come first; help always shows
                // (founder, 2026-11-01). Quit only where a row is free.
                assert!(keys.contains("? all keys"), "{name}\n{screen}");
            }
            for (w, rows) in [(119, 35), (120, 34)] {
                let screen = h.screen(w, rows);
                assert!(!grid(&screen), "{name} at {w}x{rows}:\n{screen}");
            }
        }
        let list = Harness::new(IconSet::Unicode)
            .with(normal())
            .screen(120, 35);
        for want in [
            "account  torben@github.com",
            "showing  7 PRs",
            "? all keys",
            " quit ",
        ] {
            assert!(list.contains(want), "{want}:\n{list}");
        }
    }

    /// Ctrl-E keeps the small header on a large terminal and back; the
    /// session saves the choice for the account, and a saved choice
    /// applies when the views come. On a small terminal it says why the
    /// large header does not show.
    #[test]
    fn ctrl_e_switches_the_header_and_the_choice_is_kept() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        assert!(grid(&h.screen(200, 50)));
        let _ = commands_of(&mut h);
        ctrl_e(&mut h);
        assert!(commands_of(&mut h).contains(&Command::SmallHeader(true)));
        let small = h.screen(200, 50);
        assert!(!grid(&small), "{small}");
        assert!(
            small.lines().next().unwrap().contains("small header"),
            "{small}"
        );
        assert!(
            small.lines().last().unwrap().contains("? all keys"),
            "{small}"
        );
        ctrl_e(&mut h);
        assert!(commands_of(&mut h).contains(&Command::SmallHeader(false)));
        assert!(grid(&h.screen(200, 50)));

        let mut saved = Harness::new(IconSet::Unicode).with(normal());
        saved.app.update(&Update::Prefs(ngt_core::prefs::Prefs {
            small_header: true,
            ..Default::default()
        }));
        assert!(!grid(&saved.screen(200, 50)));

        let mut narrow = Harness::new(IconSet::Unicode).with(normal());
        let _ = narrow.screen(100, 30);
        ctrl_e(&mut narrow);
        ctrl_e(&mut narrow);
        let screen = narrow.screen(100, 30);
        assert!(
            screen.contains("the large header shows from 120x35"),
            "{screen}"
        );
    }

    /// The help and the bar take every key: no key shows under them, and
    /// the grid shows no group names over empty columns.
    #[test]
    fn overlays_offer_no_keys_under_them() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('?'));
        let small = h.screen(80, 24);
        assert!(!small.lines().last().unwrap().contains("q quit"), "{small}");
        let large = h.screen(200, 50);
        assert!(!grid(&large), "{large}");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char(':'));
        assert!(!grid(&h.screen(200, 50)));
    }

    /// A key the grid shows: where it is and the heading above it.
    struct Shown {
        entry: &'static Entry,
        hint: Hint,
        head: &'static str,
        x: usize,
        row: usize,
    }

    /// The keys the grid shows, each with the heading above it: the
    /// heading that starts last at or before the key.
    fn under(h: &Harness, screen: &str) -> Vec<Shown> {
        let lines: Vec<Vec<char>> = screen
            .lines()
            .map(|l| l.trim_matches('"').chars().collect())
            .collect();
        // `text` at `x` in `line`, as a whole word.
        let at = |line: &[char], x: usize, text: &str| {
            let n = text.chars().count();
            x > 0
                && line[x - 1] == ' '
                && line.len() >= x + n
                && line[x..x + n].iter().copied().eq(text.chars())
                && line.get(x + n).is_none_or(|c| *c == ' ')
        };
        let heads: Vec<(usize, &'static str)> = ["NAVIGATE", "ACT", "VIEW", "GO TO", "MORE"]
            .into_iter()
            .filter_map(|name| {
                (0..lines[2].len())
                    .find(|&x| at(&lines[2], x, name))
                    .map(|x| (x, name))
            })
            .collect();
        let mut shown = Vec::new();
        for (entry, hint) in h.app.hints() {
            if hint == Hint::Blank {
                continue;
            }
            let found = (0..4).find_map(|row| {
                let line = &lines[3 + row];
                (32..line.len())
                    .find(|&x| {
                        if !at(line, x, entry.hint) {
                            return false;
                        }
                        let from = x + entry.hint.chars().count();
                        let to = (from..line.len()).find(|&y| line[y] != ' ').unwrap_or(from);
                        to > from && [entry.label, entry.short].iter().any(|l| at(line, to, l))
                    })
                    .map(|x| (x, row))
            });
            if let Some((x, row)) = found {
                let head = heads
                    .iter()
                    .rev()
                    .find(|(start, _)| *start <= x)
                    .map_or("", |(_, name)| name);
                shown.push(Shown {
                    entry,
                    hint,
                    head,
                    x,
                    row,
                });
            }
        }
        shown
    }

    /// NEX-293 (founder, 2026-11-03): each key in the grid sits under
    /// its own group's heading or under MORE: no heading names a key of
    /// another group. Back, quit, help and a mode key always show, from
    /// 120 columns on; MORE shows only when it holds keys. Back, quit and
    /// help end their column at every width: the bottom rows of its last
    /// sub-column (review of #393).
    #[test]
    fn every_key_sits_under_its_group_or_more() {
        let filtered = |mut h: Harness, line: &str| {
            h.press(KeyCode::Char('/'));
            h.app.handle_paste(line);
            h.press(KeyCode::Enter);
            h
        };
        let mut typing = Harness::new(IconSet::Unicode).with(normal());
        typing.press(KeyCode::Char('/'));
        type_text(&mut typing, "api");
        let views = [
            ("list", Harness::new(IconSet::Unicode).with(normal())),
            (
                "list filtered",
                filtered(Harness::new(IconSet::Unicode).with(normal()), "api"),
            ),
            ("list typing", typing),
            ("pr view", opened_with(with_detail(MIN))),
            ("landed", landed_view::opened(IconSet::Unicode)),
            (
                "landed filtered",
                filtered(landed_view::opened(IconSet::Unicode), "ci:fail"),
            ),
            ("diff", diff_view::diff_open(IconSet::Unicode)),
            ("files pane", diff_view::focused(IconSet::Unicode)),
            ("checks", ci_view::shown(IconSet::Unicode)),
            ("runs", runs_view::shown(IconSet::Unicode)),
            ("activity", activity_view::opened(IconSet::Unicode)),
            ("x-ray", xray_view::tree(IconSet::Unicode)),
            ("next", next_view::with_queue(IconSet::Unicode)),
        ];
        for (name, h) in &views {
            for (w, rows) in [(120, 35), (160, 40), (200, 50)] {
                let screen = h.screen(w, rows);
                let shown = under(h, &screen);
                assert!(!shown.is_empty(), "{name} at {w}:\n{screen}");
                for s in &shown {
                    assert!(
                        s.head == s.entry.group.name() || s.head == "MORE",
                        "{name} at {w}: `{} {}` under {}:\n{screen}",
                        s.entry.hint,
                        s.entry.label,
                        s.head
                    );
                }
                for (e, hint) in h.app.hints() {
                    if matches!(hint, Hint::Pinned | Hint::Mode) {
                        assert!(
                            shown.iter().any(|s| s.entry.hint == e.hint),
                            "{name} at {w}: no `{} {}`:\n{screen}",
                            e.hint,
                            e.label
                        );
                    }
                }
                // Back, quit and help: the bottom rows of their column's
                // last sub-column.
                for pin in shown.iter().filter(|s| s.hint == Hint::Pinned) {
                    let same: Vec<&Shown> = shown.iter().filter(|s| s.head == pin.head).collect();
                    let pins = same.iter().filter(|s| s.hint == Hint::Pinned).count();
                    assert!(
                        pin.row + pins >= 4 && same.iter().all(|s| s.x <= pin.x),
                        "{name} at {w}: `{}` does not end {}:\n{screen}",
                        pin.entry.hint,
                        pin.head
                    );
                }
                let back = if h.app.depth() == 1 { "quit" } else { "back" };
                assert!(
                    shown
                        .iter()
                        .any(|s| s.entry.label == back && s.hint == Hint::Pinned)
                        || name.ends_with("filtered")
                        || name.ends_with("typing")
                        // Its mode key goes back to the diff.
                        || *name == "files pane",
                    "{name} at {w}: no {back}:\n{screen}"
                );
                // MORE over a key, or over a blank cell that keeps a
                // key's place (NEX-280).
                let more = screen.lines().nth(2).unwrap().contains(" MORE");
                let in_more = shown.iter().any(|s| s.head == "MORE");
                let blank = h.app.hints().iter().any(|(_, hint)| *hint == Hint::Blank);
                assert!(
                    (!in_more || more) && (!more || in_more || blank),
                    "{name} at {w}:\n{screen}"
                );
            }
        }
    }

    #[test]
    fn list_120x35() {
        let h = Harness::new(IconSet::Unicode).with(normal());
        insta::assert_snapshot!(h.screen(120, 35));
    }

    #[test]
    fn list_ascii_120x35() {
        let h = Harness::new(IconSet::Ascii).with(normal());
        insta::assert_snapshot!(h.screen(120, 35));
    }

    #[test]
    fn pr_view_120x35() {
        let h = opened_with(with_detail(MIN));
        insta::assert_snapshot!(h.screen(120, 35));
    }

    #[test]
    fn diff_120x35() {
        let h = diff_view::diff_open(IconSet::Unicode);
        insta::assert_snapshot!(h.screen(120, 35));
    }

    /// NEX-293: between 120 and about 190 columns each group has one
    /// column of keys; MORE holds what does not fit.
    #[test]
    fn diff_160x40() {
        let h = diff_view::diff_open(IconSet::Unicode);
        insta::assert_snapshot!(h.screen(160, 40));
    }
}

/// NEX-291 (founder 2026-11-03): every view fills the large header's
/// context block with its own facts, as landed does. A fact the view
/// does not know says so.
mod context_facts {
    use super::*;

    /// The context block's rows under the account, as drawn at 120x35.
    fn facts(h: &Harness) -> Vec<String> {
        let screen = h.screen(120, 35);
        let lines: Vec<&str> = screen.lines().collect();
        let head = lines
            .iter()
            .position(|l| l.contains("CONTEXT"))
            .unwrap_or_else(|| panic!("no context block:\n{screen}"));
        assert!(lines[head + 1].contains("account  torben@github.com"));
        lines[head + 2..head + 5]
            .iter()
            .map(|l| {
                let row: String = l.trim_matches('"').chars().skip(2).take(30).collect();
                row.trim_end().to_owned()
            })
            .collect()
    }

    /// The bar runs `command` from the list.
    fn ran(command: &str) -> Harness {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, command);
        h.press(KeyCode::Enter);
        h
    }

    fn pressed(key: char) -> Harness {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char(key));
        h
    }

    #[test]
    fn the_pr_view_says_its_state_ci_and_age() {
        assert_eq!(
            facts(&opened_with(with_detail(MIN))),
            ["state    open", "CI       failing", "updated  12m ago"]
        );
    }

    #[test]
    fn the_pr_views_unread_ci_is_not_known() {
        // mobile-ios: details never read.
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::End);
        h.press(KeyCode::Enter);
        assert_eq!(facts(&h)[1], "CI       not known");
    }

    #[test]
    fn the_diff_says_its_files_and_progress() {
        assert_eq!(
            facts(&diff_view::with_tree(IconSet::Unicode)),
            [
                "files    7, +40910 −40017",
                "seen     3 of 3 files",
                "viewed   2 of 7, 1 ?"
            ]
        );
    }

    #[test]
    fn the_diffs_unread_facts_are_not_known() {
        // GitHub's Viewed marks not read.
        assert_eq!(
            facts(&diff_view::diff_open(IconSet::Unicode))[2],
            "viewed   not known"
        );
        assert_eq!(
            facts(&pressed('d')),
            [
                "files    not known",
                "seen     not known",
                "viewed   not known"
            ]
        );
    }

    #[test]
    fn activity_says_what_it_shows_its_window_and_filter() {
        assert_eq!(
            facts(&activity_view::opened(IconSet::Unicode)),
            ["showing  7 events", "window   last 7 days", "filter   none"]
        );
    }

    #[test]
    fn activity_before_its_read_is_not_known() {
        let before = facts(&pressed('A'));
        assert_eq!(before[0], "showing  not known");
        assert!(before[1].starts_with("window   last "), "{before:?}");
    }

    #[test]
    fn next_says_what_waits_how_long_and_the_filter() {
        let mut s = next_view::shown();
        let d = s.queue.rows[0].pr.details.as_mut().expect("details");
        d.asked_at_ms = Some(NOW - 17 * HOUR);
        let mut h = next_view::opened(IconSet::Unicode);
        next_view::answered(&mut h, s, false, None);
        assert_eq!(
            facts(&h),
            [
                "showing  6 waiting, 1 snoozed",
                "oldest   waits 17h",
                "filter   none"
            ]
        );
    }

    #[test]
    fn next_without_a_request_time_is_not_known() {
        assert_eq!(
            facts(&next_view::with_queue(IconSet::Unicode))[1],
            "oldest   not known"
        );
        assert_eq!(
            facts(&next_view::opened(IconSet::Unicode)),
            ["showing  not known", "oldest   not known", "filter   none"]
        );
    }

    #[test]
    fn the_board_says_mains_and_my_prs() {
        assert_eq!(
            facts(&ci_board::shown(IconSet::Unicode)),
            [
                "main     2 red, 2 green, 1 ?",
                "my PRs   2 of 7 failing, 2 ?",
                "filter   none"
            ]
        );
    }

    #[test]
    fn the_board_before_its_read_is_not_known() {
        assert_eq!(
            facts(&ci_board::asked(IconSet::Unicode)),
            ["main     not known", "my PRs   not known", "filter   none"]
        );
    }

    #[test]
    fn the_checks_view_counts_its_checks() {
        assert_eq!(
            facts(&ci_view::shown(IconSet::Unicode)),
            ["checks   6", "failing  1", "running  1"]
        );
    }

    #[test]
    fn checks_not_read_are_not_known() {
        assert_eq!(
            facts(&pressed('C')),
            [
                "checks   not known",
                "failing  not known",
                "running  not known"
            ]
        );
    }

    #[test]
    fn the_job_log_says_its_lines_and_errors() {
        assert_eq!(
            facts(&ci_view::with_log(IconSet::Unicode, ci_view::job_log(0))),
            ["job      test (linux)", "lines    29", "errors   3 marked"]
        );
    }

    #[test]
    fn a_log_not_read_is_not_known() {
        let mut h = ci_view::shown(IconSet::Unicode);
        h.press(KeyCode::Char('l'));
        assert_eq!(
            facts(&h),
            [
                "job      test (linux)",
                "lines    not known",
                "errors   not known"
            ]
        );
    }

    #[test]
    fn the_xray_counts_commits_versions_and_threads() {
        assert_eq!(
            facts(&xray_view::versioned_tree(IconSet::Unicode)),
            // Two pushes, then commits whose pushes are not known.
            ["commits  3", "versions 2 + ?", "threads  3, 2 open"]
        );
    }

    #[test]
    fn the_xrays_unread_facts_are_not_known() {
        // A list stored before ngt read versions.
        assert_eq!(
            facts(&xray_view::tree(IconSet::Unicode))[1],
            "versions not known"
        );
        let mut h = opened();
        h.press(KeyCode::Char('T'));
        assert_eq!(
            facts(&h),
            [
                "commits  not known",
                "versions not known",
                "threads  not known"
            ]
        );
    }

    #[test]
    fn the_path_view_says_what_it_is_and_its_prs() {
        assert_eq!(
            facts(&xray_path_view::shown(IconSet::Unicode)),
            [
                "path     file",
                "open     2 PRs, 1 ?",
                "merged   4 in 30d, cut"
            ]
        );
    }

    #[test]
    fn a_path_not_read_is_not_known() {
        assert_eq!(
            facts(&ran("xray path org/api-gateway src/a.rs")),
            [
                "path     not known",
                "open     not known",
                "merged   not known"
            ]
        );
    }

    #[test]
    fn search_says_its_query_and_matches() {
        assert_eq!(
            facts(&search_view::shown(IconSet::Unicode)),
            ["query    token refresh", "PRs      42", "commits  2"]
        );
    }

    #[test]
    fn a_search_not_answered_is_not_known() {
        assert_eq!(
            facts(&ran("search token refresh")),
            [
                "query    token refresh",
                "PRs      not known",
                "commits  not known"
            ]
        );
    }

    #[test]
    fn overlap_counts_prs_groups_and_files() {
        assert_eq!(
            facts(&change_areas::shown(IconSet::Unicode)),
            [
                "overlap  4 of 9 PRs, 2 ?",
                "groups   2",
                "files    5 shared"
            ]
        );
    }

    #[test]
    fn overlap_before_its_read_is_not_known() {
        assert_eq!(
            facts(&change_areas::asked(IconSet::Unicode)),
            [
                "overlap  not known",
                "groups   not known",
                "files    not known"
            ]
        );
    }

    #[test]
    fn doctor_says_its_result() {
        assert_eq!(
            facts(&doctor_view::harness(IconSet::Unicode)),
            ["result   1 warning", "checks   8", "flags    --online"]
        );
    }

    #[test]
    fn doctor_before_its_run_is_not_known() {
        assert_eq!(
            facts(&ran("doctor")),
            ["result   not known", "checks   not known", "flags    none"]
        );
    }

    /// Review of #389: a value too long for its 20 cells is cut between
    /// parts, never inside a number.
    #[test]
    fn a_long_value_is_cut_between_parts() {
        let mut s = next_view::shown();
        let row = s.queue.rows[0].clone();
        let copy = |n: u64| {
            let mut r = row.clone();
            r.pr.id.number = 10_000 + n;
            r.pr.pr_ref.number = 10_000 + n;
            r
        };
        s.queue.rows = (0..15).map(copy).collect();
        s.snoozed = (15..27).map(copy).collect();
        let mut h = next_view::opened(IconSet::Unicode);
        next_view::answered(&mut h, s, false, None);
        assert_eq!(facts(&h)[0], "showing  15 waiting⋯");
    }

    /// Review of #389: a waiting request without a time may wait longer
    /// than the oldest one known.
    #[test]
    fn oldest_counts_requests_without_a_time() {
        let mut s = next_view::shown();
        let d = s.queue.rows[0].pr.details.as_mut().expect("details");
        d.asked_at_ms = Some(NOW - 17 * HOUR);
        s.queue.rows[1]
            .reasons
            .push(ngt_core::next::Reason::ReviewRequested);
        let mut h = next_view::opened(IconSet::Unicode);
        next_view::answered(&mut h, s, false, None);
        assert_eq!(facts(&h)[1], "oldest   waits 17h, 1 ?");
    }

    /// A search that never synced may hold more PRs that wait.
    #[test]
    fn next_waiting_is_unknown_while_a_search_never_synced() {
        let mut s = next_view::shown();
        s.queue.sources[0].1 = None;
        let mut h = next_view::opened(IconSet::Unicode);
        next_view::answered(&mut h, s, false, None);
        assert_eq!(facts(&h)[0], "showing  ? waiting, 1 snoozed");
    }

    /// Review of #389: a cut event list leaves the pushes not known; core
    /// then shows one group without a number.
    #[test]
    fn xray_versions_of_a_cut_timeline_are_not_known() {
        let mut h = xray_view::tree(IconSet::Unicode);
        h.app.update(&Update::Xray {
            id: with_detail(MIN).summary.id,
            stored: std::sync::Arc::new(xray_view::versioned_events(2)),
            reading: false,
            files_of: None,
        });
        assert_eq!(facts(&h)[1], "versions not known");
    }

    #[test]
    fn xray_says_cut_threads_and_an_older_head() {
        let mut h = xray_view::tree(IconSet::Unicode);
        let mut v = xray_view::pr();
        v.detail.as_mut().expect("detail").threads_total = 5;
        v.summary.details.as_mut().expect("details").head_sha = Some("d".repeat(40));
        h.app.update(&Update::Pr(Box::new(v)));
        assert_eq!(
            facts(&h),
            [
                "commits  3, old head",
                "versions not known",
                "threads  3 of 5, 2 open"
            ]
        );
    }

    #[test]
    fn checks_say_a_cut_list_and_an_older_head() {
        let mut v = ci_view::detail();
        v.summary.details.as_mut().expect("details").head_sha = Some("b".repeat(40));
        let d = v.detail.as_mut().expect("detail");
        d.head_sha = Some("a".repeat(40));
        d.checks_total = 140;
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('C'));
        h.app.update(&Update::Pr(Box::new(v)));
        assert_eq!(facts(&h)[0], "checks   6, old head⋯");
        // Without an older head, the cut shows whole.
        let mut v = ci_view::detail();
        v.detail.as_mut().expect("detail").checks_total = 140;
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.press(KeyCode::Char('C'));
        h.app.update(&Update::Pr(Box::new(v)));
        assert_eq!(facts(&h)[0], "checks   6, more not read");
    }

    #[test]
    fn a_log_read_from_its_end_says_so() {
        let h = ci_view::with_log(IconSet::Unicode, ci_view::job_log(6_000_000));
        assert!(facts(&h)[1].ends_with(", start cut"), "{:?}", facts(&h));
    }

    #[test]
    fn a_diff_says_a_cut_list_an_older_head_and_a_commit() {
        let mut d = diff_view::sample();
        d.files_total = 3000;
        let h = diff_view::diff_open_with(IconSet::Unicode, d);
        assert_eq!(facts(&h)[0], "files    5 of 3000");
        let mut h = diff_view::diff_open(IconSet::Unicode);
        h.app.update(&Update::Diff {
            id: queue()[0].id.clone(),
            diff: std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(diff_view::sample())),
            current: false,
        });
        assert_eq!(facts(&h)[0], "files    5, old head⋯");
        // A commit step: the PR's progress is not its.
        let mut h = diff_view::with_commits();
        h.press(KeyCode::Char('C'));
        diff_view::commit_arrives(&mut h, 0);
        let f = facts(&h);
        assert!(f[0].starts_with("files    "), "{f:?}");
        assert_eq!(f[1..], ["", ""]);
    }

    /// The list before its first read: no count yet, never 0.
    #[test]
    fn the_list_before_its_read_is_not_known() {
        assert_eq!(
            facts(&Harness::new(IconSet::Unicode))[0],
            "showing  not known"
        );
    }

    /// Landed before its first read: no count yet, never 0.
    #[test]
    fn landed_before_its_read_is_not_known() {
        assert_eq!(
            facts(&pressed('L')),
            ["showing  not known", "main     not known", "filter   none"]
        );
    }
}

/// Screens in colour for design review (NEX-251): `NGT_SHOTS=<dir> cargo
/// test -p ngt-tui --test render -- --ignored shots` writes HTML pages
/// of real frames with the terminal's tones, as on iTerm2's dark and
/// Terminal.app's light defaults. `NGT_SHOTS_THEME=<name>` draws them in
/// a built-in theme instead (NEX-306). Text snapshots cannot show colour.
mod shots {
    use super::*;
    use ngt_core::config::ThemeName;
    use ngt_tui::theme::{Background, Colours};
    use ratatui::style::{Color, Modifier};

    /// A terminal's default colours: fg, bg, then ANSI 0–15.
    struct Palette {
        name: &'static str,
        kind: Background,
        fg: [u8; 3],
        bg: [u8; 3],
        ansi: [u32; 16],
    }

    const ITERM_DARK: Palette = Palette {
        name: "iterm2-dark",
        kind: Background::Dark,
        fg: [0xdc, 0xdc, 0xdc],
        bg: [0x15, 0x19, 0x1f],
        ansi: [
            0x14191e, 0xb43c2a, 0x00c200, 0xc7c400, 0x2744c7, 0xc040be, 0x00c5c7, 0xc7c7c7,
            0x686868, 0xdd7975, 0x58e790, 0xece100, 0xa7abf2, 0xe17ee1, 0x60fdff, 0xffffff,
        ],
    };

    const TERMINAL_LIGHT: Palette = Palette {
        name: "terminal-light",
        kind: Background::Light,
        fg: [0, 0, 0],
        bg: [0xff, 0xff, 0xff],
        ansi: [
            0x000000, 0x990000, 0x00a600, 0x999900, 0x0000b2, 0xb200b2, 0x00a6b2, 0xbfbfbf,
            0x666666, 0xe50000, 0x00d900, 0xbfbf00, 0x0000ff, 0xe500e5, 0x00d8d8, 0xe5e5e5,
        ],
    };

    fn hex(c: [u8; 3]) -> String {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    }

    fn colour(c: Color, p: &Palette, default: [u8; 3]) -> String {
        let named = |i: usize| {
            let v = p.ansi[i];
            [(v >> 16) as u8, (v >> 8) as u8, v as u8]
        };
        hex(match c {
            Color::Reset => default,
            Color::Rgb(r, g, b) => [r, g, b],
            Color::Black => named(0),
            Color::Red => named(1),
            Color::Green => named(2),
            Color::Yellow => named(3),
            Color::Blue => named(4),
            Color::Magenta => named(5),
            Color::Cyan => named(6),
            Color::Gray => named(7),
            Color::DarkGray => named(8),
            Color::LightRed => named(9),
            Color::LightGreen => named(10),
            Color::LightYellow => named(11),
            Color::LightBlue => named(12),
            Color::LightMagenta => named(13),
            Color::LightCyan => named(14),
            Color::White => named(15),
            Color::Indexed(i) if usize::from(i) < 16 => named(usize::from(i)),
            _ => default,
        })
    }

    /// One frame as an HTML block, cell by cell; `classes` collects one
    /// CSS class per look.
    fn page(h: &Harness, w: u16, rows: u16, p: &Palette, classes: &mut Vec<String>) -> String {
        let backend = h.drawn(w, rows);
        let buf = backend.buffer();
        let mut out = format!(
            "<pre style=\"background:{};color:{};padding:12px;margin:0 0 18px;font:12px/1.35 Menlo,monospace\">",
            hex(p.bg),
            hex(p.fg)
        );
        for y in 0..rows {
            let mut run: Option<(String, String)> = None;
            for x in 0..w {
                let cell = &buf[(x, y)];
                let (mut fg, mut bg) = (colour(cell.fg, p, p.fg), colour(cell.bg, p, p.bg));
                if cell.modifier.contains(Modifier::REVERSED) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let mut style = format!("color:{fg};background:{bg};");
                if cell.modifier.contains(Modifier::BOLD) {
                    style.push_str("font-weight:bold;");
                }
                if cell.modifier.contains(Modifier::DIM) {
                    style.push_str("opacity:.55;");
                }
                if cell.modifier.contains(Modifier::ITALIC) {
                    style.push_str("font-style:italic;");
                }
                if cell.modifier.contains(Modifier::UNDERLINED) {
                    style.push_str("text-decoration:underline;");
                }
                let text = cell
                    .symbol()
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                // One span per run of cells that look the same.
                if run.as_ref().is_some_and(|(s, _)| *s == style) {
                    run.as_mut().unwrap().1.push_str(&text);
                } else {
                    if let Some((s, t)) = run.take() {
                        out.push_str(&span(classes, &s, &t));
                    }
                    run = Some((style, text));
                }
            }
            if let Some((s, t)) = run.take() {
                out.push_str(&span(classes, &s, &t));
            }
            out.push('\n');
        }
        out.push_str("</pre>");
        out
    }

    fn span(classes: &mut Vec<String>, style: &str, text: &str) -> String {
        let n = classes.iter().position(|c| c == style).unwrap_or_else(|| {
            classes.push(style.to_owned());
            classes.len() - 1
        });
        format!("<i class=c{n}>{text}</i>")
    }

    fn themed(p: &Palette) -> Theme {
        Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(Some(p.kind), Some(Colours { fg: p.fg, bg: p.bg }))
            .look(look(), false)
    }

    /// `NGT_SHOTS_THEME`: a built-in theme by its config name (NEX-306);
    /// the terminal's own colours without it.
    // A review tool, not the render path.
    #[allow(clippy::disallowed_methods)]
    fn look() -> ThemeName {
        let name = std::env::var("NGT_SHOTS_THEME").unwrap_or_default();
        ThemeName::ALL
            .into_iter()
            .find(|t| t.name() == name)
            .unwrap_or(ThemeName::Terminal)
    }

    /// Every other view, popup and state (NEX-287), from the fixtures of
    /// their own tests, built with this terminal's tones.
    fn views(p: &Palette) -> Vec<(&'static str, Harness, u16, u16)> {
        let t = themed(p);
        let view = |name, open: &dyn Fn() -> Harness| (name, in_theme(t, open), 120, 35);
        let popup = |name, open: &dyn Fn() -> Harness| (name, in_theme(t, open), 100, 24);
        let keys = |mut h: Harness, keys: &[KeyCode]| {
            for k in keys {
                h.press(*k);
            }
            h
        };
        let list = || Harness::new(IconSet::Unicode).with(normal());
        let in_tz = |mut h: Harness| {
            h.app
                .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
            h
        };
        vec![
            // NEX-292: a default branch of my world is red.
            view("main red", &|| red_badge::one(list())),
            view("main was red", &|| red_badge::stale_one(list())),
            // NEX-294: the PR view in two columns, at both ends of them.
            (
                "pr, two columns",
                in_theme(t, || opened_with(two_columns::reviewers())),
                200,
                45,
            ),
            (
                "pr, two columns",
                in_theme(t, || opened_with(readable_pr::rich())),
                160,
                40,
            ),
            view("activity", &|| activity_view::opened(IconSet::Unicode)),
            view(":next", &|| next_view::with_queue(IconSet::Unicode)),
            view("ci board", &|| ci_board::shown(IconSet::Unicode)),
            view("checks", &|| ci_view::shown(IconSet::Unicode)),
            view("job log", &|| {
                ci_view::with_log(IconSet::Unicode, ci_view::job_log(0))
            }),
            view("landing runs", &|| runs_view::shown(IconSet::Unicode)),
            view("landing runs reading", &|| {
                runs_view::reading(IconSet::Unicode)
            }),
            view("landing runs not read", &|| {
                runs_view::with(runs_view::unread())
            }),
            view("landing no runs", &|| {
                let none = ngt_core::landed::Ci::NoRuns;
                runs_view::with(runs_view::landing(vec![], none))
            }),
            view("x-ray", &|| xray_view::unfolded(IconSet::Unicode)),
            view("versions compare", &|| {
                xray_view::compare::shown(IconSet::Unicode, xray_view::compare::same_base(), true)
            }),
            view("path", &|| xray_path_view::shown(IconSet::Unicode)),
            view("search", &|| search_view::shown(IconSet::Unicode)),
            view("overlap", &|| change_areas::shown(IconSet::Unicode)),
            view("doctor", &|| doctor_view::harness(IconSet::Unicode)),
            view("help", &|| keys(list(), &[KeyCode::Char('?')])),
            popup("approve", &|| {
                let mut h = writes::loaded();
                h.press(KeyCode::Char('v'));
                writes::prepared(&mut h, writes::context(vec![]));
                h
            }),
            popup("merge", &|| merge_writes::merging(IconSet::Unicode)),
            popup("reviewer picker", &|| {
                let mut h = writes::loaded();
                h.press(KeyCode::Char('R'));
                let r = |login: &str| ngt_core::review::Reviewer {
                    login: login.into(),
                    id: format!("U_{login}"),
                };
                writes::prepared(&mut h, writes::context(vec![r("lena"), r("jdoe")]));
                h
            }),
            popup("facet picker", &|| keys(list(), &[KeyCode::Char('f')])),
            popup("sort picker", &|| keys(list(), &[KeyCode::Char('s')])),
            popup("copy menu", &|| keys(list(), &[KeyCode::Char('y')])),
            popup("file filter", &|| {
                keys(
                    diff_view::diff_open(IconSet::Unicode),
                    &[KeyCode::Char('f')],
                )
            }),
            // NEX-306: code in the theme's own syntax colours.
            ("diff code", diff_view::code_coloured(t), 100, 24),
            // NEX-296: `/` in the diff, filtered to the hunk with a match.
            view("diff search", &|| diff_view::searched(IconSet::Unicode)),
            popup("theme picker", &|| {
                let mut h = list();
                h.press(KeyCode::Char(':'));
                type_text(&mut h, "theme");
                h.press(KeyCode::Enter);
                h
            }),
            view("list loading", &|| Harness::new(IconSet::Unicode)),
            view("list empty", &|| {
                Harness::new(IconSet::Unicode).with(SectionView {
                    prs: vec![],
                    ..normal()
                })
            }),
            view("landed loading", &|| {
                keys(in_tz(list()), &[KeyCode::Char('L')])
            }),
            view("landed empty", &|| {
                let mut h = keys(in_tz(list()), &[KeyCode::Char('L')]);
                h.app
                    .update(&Update::Landed(Box::new(landed_view::quiet())));
                h
            }),
            view(":next loading", &|| next_view::opened(IconSet::Unicode)),
            view(":next empty", &|| {
                let mut h = next_view::opened(IconSet::Unicode);
                let mut s = next_view::shown();
                s.queue.rows.clear();
                s.snoozed.clear();
                next_view::answered(&mut h, s, false, None);
                h
            }),
        ]
    }

    #[test]
    #[ignore = "writes HTML for design review; set NGT_SHOTS"]
    // A review tool, not the render path: it writes its pages to disk.
    #[allow(clippy::disallowed_methods)]
    fn shots() {
        let Ok(dir) = std::env::var("NGT_SHOTS") else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        for p in [&ITERM_DARK, &TERMINAL_LIGHT] {
            let screens: Vec<(&str, Harness, u16, u16)> = vec![
                ("list", Harness::themed(themed(p)).with(normal()), 120, 35),
                // NEX-254: the preview with its cache answer, as in the
                // round 2 mockup.
                (
                    "preview",
                    {
                        let mut h = Harness::themed(themed(p)).with(normal());
                        h.screen(140, 35);
                        h.app.update(&Update::Preview {
                            id: queue()[0].id.clone(),
                            pr: Some(Box::new(for_the_head())),
                        });
                        h
                    },
                    140,
                    35,
                ),
                ("list", Harness::themed(themed(p)).with(normal()), 96, 24),
                // NEX-258: the diff with its files tree, as round 2
                // mockup 5.
                (
                    "diff",
                    {
                        let h = diff_view::with_tree_themed(themed(p));
                        h.screen(140, 35);
                        h
                    },
                    140,
                    35,
                ),
                // NEX-298: the same with the keys in the files pane.
                ("diff pane", diff_view::focused_in(themed(p)), 140, 35),
                // NEX-262: landed with a red branch, CI times and tags.
                (
                    "landed",
                    {
                        let mut h = Harness::themed(themed(p)).with(normal());
                        h.app
                            .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
                        h.press(KeyCode::Char('L'));
                        h.app.update(&Update::Landed(Box::new(landed_view::feed())));
                        h
                    },
                    120,
                    35,
                ),
                // NEX-257: the palette, as in the round 2 mockup.
                (
                    "palette",
                    {
                        let mut h = Harness::themed(themed(p)).with(normal());
                        h.app
                            .update(&Update::History(vec!["pr list --mine".into()]));
                        h.press(KeyCode::Char(':'));
                        h
                    },
                    120,
                    35,
                ),
                (
                    "filtered",
                    {
                        let mut h = Harness::themed(themed(p)).with(normal());
                        h.press(KeyCode::Char('/'));
                        type_text(&mut h, "author:mkoenig fix");
                        h.press(KeyCode::Enter);
                        h
                    },
                    96,
                    14,
                ),
                // Colour without the terminal's tones: the basic tier.
                (
                    "basic tier",
                    Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal()),
                    96,
                    14,
                ),
                (
                    "failed sync",
                    Harness::themed(themed(p)).with(SectionView {
                        key: ngt_core::session::Section::review_queue().key,
                        sync: Some(synced(14 * MIN, Some("rate limited (403)"))),
                        prs: queue(),
                    }),
                    96,
                    14,
                ),
                (
                    "pr",
                    {
                        let mut h = Harness::themed(themed(p)).with(normal());
                        h.press(KeyCode::Enter);
                        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
                        h
                    },
                    120,
                    35,
                ),
            ];
            let mut screens = screens;
            screens.extend(views(p));
            let mut classes = Vec::new();
            let mut body = String::new();
            for (name, h, w, rows) in &screens {
                body.push_str(&format!("<h3>{name} {w}x{rows}</h3>"));
                body.push_str(&page(h, *w, *rows, p, &mut classes));
            }
            let css: String = classes
                .iter()
                .enumerate()
                .map(|(n, c)| format!(".c{n}{{{c}}}"))
                .collect();
            let html = format!(
                "<!doctype html><meta charset=utf-8><style>i{{font-style:normal}}h3{{font:13px sans-serif}}{css}</style><body style=\"margin:16px\">{body}"
            );
            let name = match look() {
                ThemeName::Terminal => p.name.to_owned(),
                t => format!("{}-{}", t.name(), p.kind.name()),
            };
            std::fs::write(format!("{dir}/{name}.html"), html).unwrap();
        }
    }
}

/// NEX-286: one look in every view, as landed's: the view's title in
/// bold, details muted, rules in the rule tone, one kind of tabs.
mod one_look {
    use super::*;
    use ngt_tui::theme::{Background, Colours};
    use ratatui::buffer::{Buffer, Cell};
    use ratatui::style::{Color, Modifier};

    fn toned() -> Theme {
        Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(
                Some(Background::Dark),
                Some(Colours {
                    fg: [0xdc; 3],
                    bg: [0x15, 0x19, 0x1f],
                }),
            )
    }

    fn draw(h: &Harness, w: u16, rows: u16) -> Buffer {
        h.drawn(w, rows).buffer().clone()
    }

    fn line(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol().to_owned())
            .collect()
    }

    /// The cells of the first `text` below the header's top line.
    fn cells<'a>(buf: &'a Buffer, text: &str) -> Vec<&'a Cell> {
        for y in 1..buf.area.height {
            let l = line(buf, y);
            if let Some(byte) = l.find(text) {
                let x = l[..byte].chars().count() as u16;
                let n = text.chars().count() as u16;
                return (x..x + n).map(|x| &buf[(x, y)]).collect();
            }
        }
        panic!("no {text:?} below the top line");
    }

    /// The first row at or below `from` that is a rule of `min` cells
    /// or more, and its cells.
    fn rule_after(buf: &Buffer, from: u16, min: usize) -> Vec<&Cell> {
        (from..buf.area.height)
            .find(|&y| {
                let l = line(buf, y);
                let t = l.trim();
                t.chars().count() >= min && t.chars().all(|c| c == '─')
            })
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| &buf[(x, y)])
                    .filter(|c| c.symbol() == "─")
                    .collect()
            })
            .unwrap_or_else(|| panic!("no rule of {min} cells"))
    }

    fn row_of(buf: &Buffer, text: &str) -> u16 {
        (1..buf.area.height)
            .find(|&y| line(buf, y).contains(text))
            .unwrap_or_else(|| panic!("no row with {text:?}"))
    }

    /// Each view's title is bold, on no colour of its own (never bold
    /// on an ANSI colour), with the terminal's tones and in the basic
    /// tier. `at` finds the title's line; the title starts it.
    #[test]
    fn every_views_title_is_bold() {
        let pr = "Fix token refresh race in session middleware";
        type Open = fn() -> Harness;
        let views: [(&str, &str, &str, Open); 12] = [
            ("pr view", pr, pr, || opened_with(with_detail(MIN))),
            ("activity", "Activity · ◉", "Activity", || {
                activity_view::opened(IconSet::Unicode)
            }),
            ("ci board", "CI · 2 of 5", "CI", || {
                ci_board::shown(IconSet::Unicode)
            }),
            ("checks", pr, pr, || ci_view::shown(IconSet::Unicode)),
            ("job log", "test (linux) org", "test (linux)", || {
                ci_view::with_log(IconSet::Unicode, ci_view::job_log(0))
            }),
            ("overlap", "Overlap in", "Overlap", || {
                change_areas::shown(IconSet::Unicode)
            }),
            ("x-ray", pr, pr, || xray_view::unfolded(IconSet::Unicode)),
            ("compare", pr, pr, || {
                xray_view::compare::shown(IconSet::Unicode, xray_view::compare::same_base(), true)
            }),
            (
                "path",
                "src/session/refresh.rs",
                "src/session/refresh.rs",
                || xray_path_view::shown(IconSet::Unicode),
            ),
            ("doctor", ":doctor", ":doctor", || {
                doctor_view::harness(IconSet::Unicode)
            }),
            ("landed", "Landed ·", "Landed", || {
                landed_view::opened(IconSet::Unicode)
            }),
            (
                "runs",
                "Hotfix: header height",
                "Hotfix: header height",
                || runs_view::shown(IconSet::Unicode),
            ),
        ];
        for theme in [toned(), Theme::new(IconSet::Unicode, true)] {
            for (name, at, title, open) in views {
                let h = in_theme(theme, open);
                let buf = draw(&h, 120, 30);
                let all = cells(&buf, at);
                for cell in &all[..title.chars().count()] {
                    assert!(
                        cell.modifier.contains(Modifier::BOLD),
                        "{name}: {:?} of {title:?}",
                        cell.symbol()
                    );
                    assert_eq!(cell.fg, Color::Reset, "{name}: bold on a colour");
                }
            }
        }
    }

    /// The PR view's ref line is muted, as the preview's; its rules,
    /// activity's detail rule and a rule in a description are in the
    /// rule tone, as landed's (NEX-286).
    #[test]
    fn details_are_muted_and_rules_in_the_rule_tone() {
        let t = toned();
        let muted = t.muted.fg.expect("a muted tone");
        let rule = t.rule.fg.expect("a rule tone");
        assert_ne!(muted, rule);

        let mut view = with_detail(MIN);
        view.body = "Before the rule.\n\n---\n\nAfter the rule.".into();
        view.doc = std::sync::Arc::new(ngt_core::markdown::Doc::parse(&view.body));
        let h = in_theme(t, || opened_with(view));
        let buf = draw(&h, 120, 30);
        for cell in cells(&buf, "#4812 · open · by mkoenig") {
            assert_eq!(cell.fg, muted, "the ref line: {:?}", cell.symbol());
        }
        for cell in rule_after(&buf, 1, 100) {
            assert_eq!(cell.fg, rule, "the rule under the facts");
        }
        let body = row_of(&buf, "Before the rule.");
        for cell in rule_after(&buf, body, 20) {
            assert_eq!(cell.fg, rule, "the rule in the description");
        }

        let h = in_theme(t, || activity_view::opened(IconSet::Unicode));
        let buf = draw(&h, 120, 30);
        let detail = row_of(&buf, "Today 11:51 · cli/cli · refs/heads/trunk");
        for cell in rule_after(&buf, detail - 1, 100) {
            assert_eq!(cell.fg, rule, "activity's detail rule");
        }
        for cell in cells(&buf, "Today 11:51 · cli/cli") {
            assert_eq!(cell.fg, muted, "activity's detail: {:?}", cell.symbol());
        }
    }

    /// `:next`'s tabs look as landed's: the one on screen underlined
    /// with its count in the accent and no brackets, the others a faint
    /// number and a muted name, then a rule to the end (NEX-286).
    #[test]
    fn next_and_landed_draw_the_same_tabs() {
        let t = toned();
        for (name, open, on, count, other) in [
            (
                ":next",
                (|| next_view::with_queue(IconSet::Unicode)) as fn() -> Harness,
                "1 Waiting on me",
                " 6",
                "Snoozed",
            ),
            (
                "landed",
                || landed_view::opened(IconSet::Unicode),
                "1 All",
                " 5",
                "Reverts",
            ),
        ] {
            let h = in_theme(t, open);
            let buf = draw(&h, 120, 30);
            let y = row_of(&buf, on);
            let row = line(&buf, y);
            assert!(!row.contains('['), "{name}: {row}");
            let tab = cells(&buf, &format!("{on}{count}"));
            let (label, n) = tab.split_at(on.chars().count());
            for cell in label {
                assert!(cell.modifier.contains(Modifier::UNDERLINED), "{name}");
                assert_eq!(cell.fg, Color::Reset, "{name}");
            }
            assert_eq!(n[1].fg, t.accent.fg.unwrap(), "{name}: the count");
            for cell in cells(&buf, other) {
                assert_eq!(cell.fg, t.muted.fg.unwrap(), "{name}: {other}");
            }
            let x = row.chars().position(|c| c == '─').expect("a rule");
            assert_eq!(buf[(x as u16, y)].fg, t.rule.fg.unwrap(), "{name}");
            assert!(row.trim_end().ends_with('─'), "{name}: {row}");
        }
    }
}

/// NEX-254: the PR list as the first slice of the new design.
mod list_slice {
    use super::*;
    use ngt_tui::theme::{Background, Colours};
    use ratatui::buffer::Buffer;
    use ratatui::style::Modifier;

    fn toned() -> Theme {
        Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(
                Some(Background::Dark),
                Some(Colours {
                    fg: [0xdc; 3],
                    bg: [0x15, 0x19, 0x1f],
                }),
            )
    }

    fn draw(h: &Harness, w: u16, rows: u16) -> Buffer {
        h.drawn(w, rows).buffer().clone()
    }

    /// The first cell of `text` on row `y`.
    fn at(buf: &Buffer, y: u16, text: &str) -> u16 {
        let line: String = (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol().to_owned())
            .collect();
        let byte = line
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} in {line:?}"));
        line[..byte].chars().count() as u16
    }

    fn row_of(buf: &Buffer, text: &str) -> u16 {
        (0..buf.area.height)
            .find(|&y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect::<String>()
                    .contains(text)
            })
            .unwrap_or_else(|| panic!("no row with {text:?}"))
    }

    /// The title is the strongest text; repo, number, author and age are
    /// muted; a bot or an unknown author faint and italic; a draft's tag
    /// faint and its title muted. The active tab is underlined with its
    /// count in the accent, not in brackets; the cursor is `›`.
    #[test]
    fn the_list_reads_by_tone() {
        let t = toned();
        let h = Harness::themed(t).with(normal());
        let buf = draw(&h, 120, 24);
        let y = row_of(&buf, "#4807");
        let fg = |x: u16| buf[(x, y)].fg;
        assert_eq!(
            fg(at(&buf, y, "Add rate-limit")),
            ratatui::style::Color::Reset
        );
        for text in ["api-gateway", "#4807", "jdoe"] {
            assert_eq!(fg(at(&buf, y, text)), t.muted.fg.unwrap(), "{text}");
        }
        let bot = row_of(&buf, "#311");
        let cell = &buf[(at(&buf, bot, "(renovate)"), bot)];
        assert_eq!(cell.fg, t.faint.fg.unwrap());
        assert!(cell.modifier.contains(Modifier::ITALIC));
        let draft = row_of(&buf, "#9921");
        assert_eq!(
            buf[(at(&buf, draft, "draft"), draft)].fg,
            t.faint.fg.unwrap()
        );
        assert_eq!(
            buf[(at(&buf, draft, "Migrate"), draft)].fg,
            t.muted.fg.unwrap()
        );
        assert!(!row_text(&buf, draft).contains("[draft]"));

        let tabs = 1;
        let tab = &buf[(at(&buf, tabs, "1 Needs my review"), tabs)];
        assert!(tab.modifier.contains(Modifier::UNDERLINED));
        assert!(!row_text(&buf, tabs).contains('['));
        assert_eq!(
            buf[(at(&buf, tabs, " 7") + 1, tabs)].fg,
            t.accent.fg.unwrap()
        );

        let selected = row_of(&buf, "#4812");
        assert_eq!(buf[(0, selected)].symbol(), t.icons.cursor);
        assert_eq!(buf[(0, selected)].fg, t.accent.fg.unwrap());
    }

    fn row_text(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol().to_owned())
            .collect()
    }

    /// With colour, filter terms are chips on the surface tone and the
    /// narrowed count is in warn; without colour, brackets and the count
    /// in parentheses, as before.
    #[test]
    fn filter_terms_are_chips() {
        let t = toned();
        let mut h = Harness::themed(t).with(normal());
        h.press(KeyCode::Char('/'));
        type_text(&mut h, "author:mkoenig");
        h.press(KeyCode::Enter);
        let buf = draw(&h, 120, 24);
        let chip = at(&buf, 1, " author:mkoenig ");
        assert_eq!(buf[(chip, 1)].bg, t.surface.bg.unwrap());
        assert_eq!(buf[(at(&buf, 1, "1 of 7"), 1)].fg, t.warn.fg.unwrap());

        let mut plain = Harness::new(IconSet::Unicode).with(normal());
        plain.press(KeyCode::Char('/'));
        type_text(&mut plain, "author:mkoenig");
        plain.press(KeyCode::Enter);
        let screen = plain.screen(120, 24);
        assert!(screen.contains("/[author:mkoenig] (1 of 7)"), "{screen}");
    }

    /// With colour but without the terminal's tones (`faint` and `muted`
    /// are both dim there), tags and chips keep their brackets; so does
    /// a row the last sync did not see, dimmed as a whole, with tones.
    #[test]
    fn brackets_stay_where_the_tones_cannot_show() {
        let mut basic = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        let screen = basic.screen(120, 24);
        assert!(screen.contains("[draft] Migrate"), "{screen}");
        basic.press(KeyCode::Char('/'));
        type_text(&mut basic, "author:mkoenig");
        basic.press(KeyCode::Enter);
        let screen = basic.screen(120, 24);
        assert!(screen.contains("[author:mkoenig]"), "{screen}");

        let mut p = pr("org/app", 7, "Gone change", Some("lena"), MIN, None);
        p.is_draft = true;
        p.seen_ms = Some(NOW - 3 * 60 * MIN);
        let h = Harness::themed(toned()).with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(MIN, None)),
            prs: vec![p],
        });
        let screen = h.screen(120, 24);
        assert!(
            screen.contains("[not seen 3h] [draft] Gone change"),
            "{screen}"
        );
    }

    /// The banner leads with why the sync failed and when it tries again:
    /// at 80 columns the right end is cut, and the header says the age.
    #[test]
    fn the_banner_says_why_first() {
        let h = Harness::new(IconSet::Unicode).with(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: Some(synced(14 * MIN, Some("rate limited (403)"))),
            prs: queue(),
        });
        let screen = h.screen(80, 24);
        let banner = screen.lines().nth(2).unwrap_or_default();
        assert!(
            banner.starts_with("\" ! sync failed 3m ago: rate limited (403)"),
            "{screen}"
        );
        assert!(banner.contains("showing data from 14m ago"), "{screen}");
    }

    /// The row under the list shows only what makes the list incomplete
    /// and, when narrow, the account: the count is in the tab. With
    /// nothing to say it gives its line to the rows.
    #[test]
    fn the_row_under_the_list_shows_only_what_is_needed() {
        let h = Harness::new(IconSet::Unicode).with(normal());
        let wide = h.screen(120, 24);
        let lines: Vec<&str> = wide.lines().collect();
        assert!(!wide.contains("7 PRs"), "{wide}");
        // The footer, and just above it the last body row: no status.
        assert!(
            lines[lines.len() - 2].trim_matches(['"', ' ']).is_empty(),
            "{wide}"
        );
        let narrow = h.screen(80, 24);
        let lines: Vec<&str> = narrow.lines().collect();
        assert!(
            lines[lines.len() - 2].contains("torben@github.com"),
            "{narrow}"
        );
    }
}

/// NEX-254: the preview beside the list from 120x30. It reads the cache
/// only, takes the answer for the selected PR alone, and keeps the keys
/// on the list.
mod preview {
    use super::*;

    fn asked(h: &mut Harness) -> Vec<PrId> {
        h.app.ask_prefetch();
        commands_of(h)
            .into_iter()
            .filter_map(|c| match c {
                Command::Preview(id) => Some(id),
                _ => None,
            })
            .collect()
    }

    /// A list at `w`x`h` whose first PR's preview the cache answered.
    fn answered(w: u16, h: u16, icons: IconSet) -> Harness {
        let mut harness = Harness::new(icons).with(normal());
        harness.screen(w, h);
        assert_eq!(asked(&mut harness), [queue()[0].id.clone()]);
        harness.app.update(&Update::Preview {
            id: queue()[0].id.clone(),
            pr: Some(Box::new(for_the_head())),
        });
        harness
    }

    /// Review of #314: check counts and names show only for a detail of
    /// the row's head that is at least as new as the row's CI; a cut list
    /// says so; the detail's own age shows when it differs.
    #[test]
    fn counts_show_only_for_the_rows_head_and_state() {
        let answer = |h: &mut Harness, v: PrView| {
            h.app.update(&Update::Preview {
                id: queue()[0].id.clone(),
                pr: Some(Box::new(v)),
            });
            h.screen(200, 50)
        };
        let mut h = answered(200, 50, IconSet::Unicode);
        let mut other_head = for_the_head();
        other_head.detail.as_mut().unwrap().head_sha = Some("def".into());
        let mut unknown_head = for_the_head();
        unknown_head.detail.as_mut().unwrap().head_sha = None;
        let mut older = for_the_head();
        older.detail.as_mut().unwrap().checks_at_ms = NOW - 3 * HOUR;
        older.detail.as_mut().unwrap().fetched_at_ms = NOW - 3 * HOUR;
        for (what, v) in [
            ("another head", other_head),
            ("unknown head", unknown_head),
            ("older checks", older),
        ] {
            let screen = answer(&mut h, v);
            assert!(
                screen.contains("CI      ✗ failing · 2m ago"),
                "{what}\n{screen}"
            );
            assert!(!screen.contains("1 failed"), "{what}\n{screen}");
            assert!(!screen.contains("test (linux)"), "{what}\n{screen}");
        }
        assert!(
            h.screen(200, 50)
                .contains("data from 2m ago · detail from 3h ago"),
            "the older detail's age"
        );
        let mut cut = for_the_head();
        let d = cut.detail.as_mut().unwrap();
        d.checks_total = 140;
        d.threads_total = 180;
        let screen = answer(&mut h, cut);
        assert!(screen.contains("showing 5 of 140"), "{screen}");
        assert!(screen.contains("at least 1 open thread"), "{screen}");
    }

    #[test]
    fn preview_200x50() {
        let h = answered(200, 50, IconSet::Unicode);
        let screen = h.screen(200, 50);
        for text in [
            "✗ failing · 1 failing, 1 running, 1 not known, 1 passing, 1 skipped",
            "✗ test (linux)",
            "Review  ◦ review required · asked: org/platform",
            "Size    not known (not read for this head yet) · 1 open thread",
            "── DESCRIPTION ──",
            "Adds a mutex around the refresh.",
        ] {
            assert!(screen.contains(text), "{text}\n{screen}");
        }
        insta::assert_snapshot!(screen);
    }

    /// NEX-285: a row with nothing read says "not known", why in
    /// brackets, as the PR view; never "unknown".
    #[test]
    fn a_row_not_read_says_not_known() {
        let mut section = normal();
        section.prs[0].details = None;
        let mut h = Harness::new(IconSet::Unicode).with(section.clone());
        h.screen(200, 50);
        asked(&mut h);
        let mut nothing = with_detail(MIN);
        nothing.summary = section.prs[0].clone();
        nothing.detail = None;
        h.app.update(&Update::Preview {
            id: section.prs[0].id.clone(),
            pr: Some(Box::new(nothing)),
        });
        let screen = h.screen(200, 50);
        let pane: Vec<&str> = screen.lines().filter_map(|l| l.split('│').nth(1)).collect();
        let pane = pane.join("\n");
        for text in [
            "CI      ? not known (not read yet)",
            "Review  ? not known (not read yet)",
            "Merge   ? not known (not read for this head yet)",
            "Size    not known (not read for this head yet)",
        ] {
            assert!(pane.contains(text), "{text}\n{pane}");
        }
        assert!(!pane.contains("unknown"), "{pane}");
    }

    #[test]
    fn preview_ascii_120x35() {
        let h = answered(120, 35, IconSet::Ascii);
        insta::assert_snapshot!(h.screen(120, 35));
    }

    /// NEX-259: the preview pane in colour beside the list: its labels,
    /// the CI and review states in their tones, the description's rule.
    #[test]
    fn preview_painted() {
        let h = in_colour(|| answered(160, 40, IconSet::Unicode));
        insta::assert_snapshot!(super::diff_view::painted(&h, 160, 40));
    }

    /// Before the answer, the row's facts show and the description is
    /// being read; an answer for another PR changes nothing.
    #[test]
    fn only_the_selected_prs_answer_shows() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.screen(200, 50);
        asked(&mut h);
        let mut other = with_detail(MIN);
        other.summary = queue()[2].clone();
        h.app.update(&Update::Preview {
            id: queue()[2].id.clone(),
            pr: Some(Box::new(other)),
        });
        let screen = h.waited(200, 50);
        assert!(screen.contains("Reading the description"), "{screen}");
        assert!(screen.contains("CI      ✗ failing · 2m ago"), "{screen}");
        assert!(!screen.contains("Adds a mutex"), "{screen}");
    }

    /// `j` asks for the next PR once per frame, and its preview starts at
    /// the top; the same row asks again only when a sync stored it again.
    #[test]
    fn the_selection_asks_once_and_a_newer_row_asks_again() {
        let mut h = answered(200, 50, IconSet::Unicode);
        assert!(asked(&mut h).is_empty(), "nothing new");
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        assert_eq!(asked(&mut h), [queue()[2].id.clone()], "the latest only");
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Char('k'));
        asked(&mut h);
        let mut again = normal();
        again.prs[0].fetched_at_ms += MIN;
        h.app.update(&Update::Section(again.clone()));
        assert_eq!(asked(&mut h), [queue()[0].id.clone()]);
        // Back from the PR view: the cache may have changed (review of
        // #314); the list reads it again.
        h.press(KeyCode::Enter);
        h.press(KeyCode::Esc);
        h.app.update(&Update::Section(again));
        h.screen(200, 50);
        assert_eq!(asked(&mut h), [queue()[0].id.clone()]);
    }

    fn long_doc() -> std::sync::Arc<ngt_core::markdown::Doc> {
        let text: String = (1..=60).map(|n| format!("line {n}\n\n")).collect();
        std::sync::Arc::new(ngt_core::markdown::Doc::parse(&text))
    }

    /// `J` and `K` scroll the preview and stop at its end; the list's
    /// selection stays.
    #[test]
    fn shift_j_and_k_scroll_the_preview() {
        let mut h = answered(200, 34, IconSet::Unicode);
        let mut long = with_detail(MIN);
        long.doc = long_doc();
        h.app.update(&Update::Preview {
            id: queue()[0].id.clone(),
            pr: Some(Box::new(long)),
        });
        let top = h.screen(200, 34);
        for _ in 0..3 {
            h.press(KeyCode::Char('J'));
        }
        let moved = h.screen(200, 34);
        let title_row = |s: &str| s.lines().position(|l| l.contains("│ Fix token refresh"));
        assert!(title_row(&top).is_some(), "{top}");
        assert!(title_row(&moved).is_none(), "scrolled: {moved}");
        assert!(moved.contains("›✗"), "the list keeps its selection");
        // Many keys in one frame: `J` stops at the end, so one `K` moves.
        for _ in 0..500 {
            h.press(KeyCode::Char('J'));
        }
        h.press(KeyCode::Char('K'));
        let up = h.screen(200, 34);
        assert!(
            !up.contains("line 60") && up.contains("line 59"),
            "one row up from the end: {up}"
        );
        // Another PR's preview starts at its top.
        h.press(KeyCode::Char('j'));
        h.app.ask_prefetch();
        let mut next = with_detail(MIN);
        next.summary = queue()[1].clone();
        next.doc = long_doc();
        h.app.update(&Update::Preview {
            id: queue()[1].id.clone(),
            pr: Some(Box::new(next)),
        });
        let next = h.screen(200, 34);
        assert!(next.contains("│ Migrate settings page"), "{next}");
    }

    /// `p` hides the preview, saved per account; the list takes the
    /// width again. Without room, `p` is neither offered nor works.
    #[test]
    fn p_hides_the_preview_and_is_offered_only_with_room() {
        let mut h = answered(200, 50, IconSet::Unicode);
        h.press(KeyCode::Char('p'));
        assert!(commands_of(&mut h).contains(&Command::HidePreview(true)));
        let screen = h.screen(200, 50);
        assert!(screen.contains("preview hidden · p shows it"), "{screen}");
        assert!(!screen.contains("── DESCRIPTION"), "{screen}");
        assert!(asked(&mut h).is_empty(), "no reads while hidden");
        h.press(KeyCode::Char('p'));
        assert!(commands_of(&mut h).contains(&Command::HidePreview(false)));
        assert!(h.screen(200, 50).contains("── DESCRIPTION"));

        let mut small = Harness::new(IconSet::Unicode).with(normal());
        let screen = small.screen(119, 40);
        assert!(!screen.contains("p preview"), "{screen}");
        assert!(!screen.contains("── DESCRIPTION"), "{screen}");
        small.press(KeyCode::Char('p'));
        assert!(commands_of(&mut small).is_empty(), "nothing saved");
        // Wide but too short: room in the footer, and still not offered.
        let short = Harness::new(IconSet::Unicode)
            .with(normal())
            .screen(200, 29);
        assert!(!short.contains("── DESCRIPTION"), "{short}");
        assert!(!short.contains("p preview"), "{short}");
    }

    /// A PR the cache does not hold, and a read that failed, say so.
    #[test]
    fn a_missing_pr_and_a_failed_read_say_so() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.screen(200, 50);
        h.app.update(&Update::Preview {
            id: queue()[0].id.clone(),
            pr: None,
        });
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("Not in this account's cache. Press r to sync."),
            "{screen}"
        );
        h.app.update(&Update::PreviewFailed {
            id: queue()[0].id.clone(),
            message: "database is locked".into(),
        });
        let screen = h.screen(200, 50);
        assert!(
            screen.contains("✗ cannot read the cache: database is locked"),
            "{screen}"
        );
    }
}

/// NEX-255: change marks and fades in the PR list.
mod change_marks {
    use super::*;
    use ngt_tui::theme::{Background, Colours};
    use ratatui::buffer::Buffer;

    fn toned() -> Theme {
        Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(
                Some(Background::Dark),
                Some(Colours {
                    fg: [0xdc; 3],
                    bg: [0x15, 0x19, 0x1f],
                }),
            )
    }

    /// The queue after a sync: #4807's CI turned red (an escalation),
    /// #311 got a push (an update).
    fn synced_again() -> SectionView {
        let mut v = normal();
        let red = v.prs.iter_mut().find(|p| p.id.number == 4807).unwrap();
        red.details.as_mut().unwrap().ci_state = Some(CiState::Failure);
        let pushed = v.prs.iter_mut().find(|p| p.id.number == 311).unwrap();
        pushed.details.as_mut().unwrap().head_sha = Some("def".into());
        v
    }

    fn row(buf: &Buffer, text: &str) -> u16 {
        (0..buf.area.height)
            .find(|&y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .contains(text)
            })
            .unwrap_or_else(|| panic!("no row with {text}"))
    }

    fn draw(h: &Harness) -> Buffer {
        h.drawn(120, 24).buffer().clone()
    }

    /// NEX-278 (H2): the pages of a section's first sync are one first
    /// load: no marks, no chip, and every row in the list's order, not
    /// the order the pages came in. Later reads mark what changed.
    #[test]
    fn a_first_sync_in_pages_marks_nothing() {
        let done = normal();
        let numbers: Vec<u64> = done.prs.iter().map(|p| p.id.number).collect();
        let order = |buf: &Buffer| -> Vec<u16> {
            numbers.iter().map(|n| row(buf, &format!("#{n}"))).collect()
        };
        let own = order(&draw(&Harness::themed(toned()).with(done.clone())));
        let mut page = done.clone();
        // A failed first attempt: a status, but no whole sync yet.
        page.sync = Some(SyncStatus {
            last_synced_at_ms: None,
            ..synced(MIN, Some("timed out"))
        });
        // The first page holds the newest PRs; the rest come after.
        page.prs.retain(|p| matches!(p.id.number, 9921 | 311));
        let mut h = Harness::themed(toned()).with(page.clone());
        draw(&h);
        let mut more = done.clone();
        more.sync = None;
        h.app.update(&Update::Section(more));
        draw(&h);
        h.app.update(&Update::Section(done));
        let buf = draw(&h);
        let title: String = (0..120).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(!title.contains("✦"), "no chip: {title}");
        for y in 0..buf.area.height {
            assert_ne!(buf[(0, y)].symbol(), "✦", "row {y} marked");
        }
        assert_eq!(order(&buf), own, "the list's own order");
        // A read after the first whole sync marks what changed.
        h.app.update(&Update::Section(synced_again()));
        let buf = draw(&h);
        assert_eq!(buf[(0, row(&buf, "#4807"))].symbol(), "✦");
    }

    #[test]
    fn a_sync_marks_and_tints_changed_rows_then_fades_to_normal() {
        let mut h = Harness::themed(toned()).with(normal());
        // A first load marks nothing and needs no frame.
        let first = draw(&h);
        let y = row(&first, "#4807");
        assert_eq!(first[(0, y)].symbol(), " ");
        let normal_bg = first[(10, y)].bg;
        assert_eq!(h.app.next_frame_ms(), None, "no timer when nothing moves");

        h.app.update(&Update::Section(synced_again()));
        let buf = draw(&h);
        let (red, push) = (row(&buf, "#4807"), row(&buf, "#311"));
        assert_eq!(buf[(0, red)].symbol(), "✦");
        assert_eq!(buf[(0, push)].symbol(), "✦");
        let (red_bg, push_bg) = (buf[(10, red)].bg, buf[(10, push)].bg);
        assert!(red_bg != normal_bg && push_bg != normal_bg && red_bg != push_bg);
        // An unchanged row has neither.
        let calm = row(&buf, "#1204");
        assert_eq!(
            (buf[(0, calm)].symbol(), buf[(10, calm)].bg),
            (" ", normal_bg)
        );
        assert_eq!(
            h.app.next_frame_ms(),
            Some(NOW + ngt_tui::fx::UPDATE_HOLD_MS),
            "the update's hold ends first"
        );

        // Past both fades: the rows have their own style again, the
        // marks stay until seen, and no frame is due.
        h.app
            .set_now(NOW + ngt_tui::fx::ESCALATION_HOLD_MS + ngt_tui::fx::FADE_MS);
        let after = draw(&h);
        assert_eq!(after[(10, row(&after, "#4807"))].bg, normal_bg);
        assert_eq!(after[(10, row(&after, "#311"))].bg, normal_bg);
        assert_eq!(after[(0, row(&after, "#4807"))].symbol(), "✦");
        assert_eq!(h.app.next_frame_ms(), None);

        // Selecting the row clears its mark.
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        let seen = draw(&h);
        assert!(seen[(0, row(&seen, "#4807"))].symbol() != "✦");
        h.press(KeyCode::Char('k'));
        let left = draw(&h);
        assert_eq!(
            left[(0, row(&left, "#4807"))].symbol(),
            " ",
            "seen stays seen"
        );
    }

    /// Rows do not re-sort under the user while marks are pending: a row
    /// a sync made the newest keeps its place, a new row goes first;
    /// once every mark is seen, the next sync sorts as usual.
    #[test]
    fn rows_keep_their_place_while_marks_are_pending() {
        let order = |h: &Harness| {
            let screen = h.screen(120, 24);
            [4812u64, 9921, 4807, 311, 1204, 57, 2210, 77]
                .into_iter()
                .filter_map(|n| {
                    screen
                        .lines()
                        .position(|l| l.contains(&format!("#{n} ")))
                        .map(|y| (y, n))
                })
                .collect::<std::collections::BTreeMap<_, _>>()
                .into_values()
                .collect::<Vec<u64>>()
        };
        let mut h = Harness::themed(toned()).with(normal());
        let before = order(&h);
        assert_eq!(before, [4812, 9921, 4807, 311, 1204, 57, 2210]);
        // #2210, at the bottom, gets a comment and is now the newest.
        let mut next = normal();
        let late = next.prs.iter_mut().find(|p| p.id.number == 2210).unwrap();
        late.comments_count += 1;
        late.updated_at_ms = NOW;
        next.prs
            .push(pr("org/app", 77, "A new one", Some("lena"), 0, None));
        // The host lists the newest first.
        next.prs.sort_by_key(|p| std::cmp::Reverse(p.updated_at_ms));
        assert_eq!(next.prs[0].id.number, 2210);
        h.app.update(&Update::Section(next.clone()));
        assert_eq!(order(&h), [77, 4812, 9921, 4807, 311, 1204, 57, 2210]);
        // Seen: the cursor visits each changed row (77 is first, 2210 last).
        h.press(KeyCode::Char('G'));
        h.press(KeyCode::Char('g'));
        h.app.update(&Update::Section(next));
        let sorted = order(&h);
        assert_eq!(sorted[0], 2210, "the usual order: {sorted:?}");
    }

    /// A copy or a write that went through: its `✓` message flashes
    /// with the accent tint, then returns to the normal style; a frame is
    /// due only while it moves.
    #[test]
    fn a_confirmation_flashes_then_rests() {
        let mut h = Harness::themed(toned()).with(normal());
        draw(&h);
        h.app.update(&Update::Copied {
            text: "org/api-gateway#4812".into(),
            how: ngt_core::clip::Copied::Terminal,
        });
        let cell = |h: &Harness| {
            let buf = h.drawn(120, 24).buffer().clone();
            let x = (0..120)
                .find(|x| buf[(*x, 0)].symbol() == "✓")
                .expect("the ✓");
            buf[(x + 2, 0)].bg
        };
        let flashing = cell(&h);
        assert_ne!(flashing, ratatui::style::Color::Reset);
        assert_eq!(
            h.app.next_frame_ms(),
            Some(NOW + ngt_tui::fx::CONFIRM_HOLD_MS)
        );
        h.app
            .set_now(NOW + ngt_tui::fx::CONFIRM_HOLD_MS + ngt_tui::fx::CONFIRM_FADE_MS);
        assert_eq!(cell(&h), ratatui::style::Color::Reset);
        assert_eq!(h.app.next_frame_ms(), None);
    }

    /// More than 8 changed rows: no tints, a chip that counts the marks;
    /// another section's first read marks nothing.
    #[test]
    fn many_changes_give_a_chip_and_no_tints() {
        let mut many = normal();
        many.prs = (0..12)
            .map(|i| {
                pr(
                    "org/app",
                    100 + i,
                    "A change",
                    Some("lena"),
                    MIN,
                    Some((None, None)),
                )
            })
            .collect();
        let mut h = Harness::themed(toned()).with(many.clone());
        draw(&h);
        for p in &mut many.prs {
            p.comments_count += 1;
        }
        h.app.update(&Update::Section(many));
        let buf = draw(&h);
        let title: String = (0..120).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(title.contains("✦ 11 updated"), "{title}");
        assert_eq!(h.app.next_frame_ms(), None, "no tints, no timer");
    }
}

/// NEX-255: a wait the user started shows nothing for 300 ms, then a
/// static label, then the whole seconds so far. A frame timer runs only
/// while the view waits.
mod wait_label {
    use super::*;
    use ngt_tui::components::status::QUIET_MS;

    const LABEL: &str = "Reading the description⋯";

    #[test]
    fn a_wait_is_quiet_then_says_how_long_it_took() {
        let mut h = opened();
        assert!(!h.screen(80, 24).contains(LABEL), "quiet at first");
        assert_eq!(h.app.next_frame_ms(), Some(NOW + QUIET_MS));
        h.app.set_now(NOW + QUIET_MS);
        let screen = h.screen(80, 24);
        assert!(screen.contains(LABEL), "{screen}");
        assert!(!screen.contains("⋯ 0s"), "no count before 1 s: {screen}");
        assert_eq!(h.app.next_frame_ms(), Some(NOW + 1_000));
        h.app.set_now(NOW + 2_500);
        let screen = h.screen(80, 24);
        assert!(screen.contains(&format!("{LABEL} 2s")), "{screen}");
        assert_eq!(h.app.next_frame_ms(), Some(NOW + 3_000));
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        assert!(!h.screen(80, 24).contains("Reading"));
        assert_eq!(h.app.next_frame_ms(), None, "the data came: no timer");
    }

    /// Each row the cursor reaches starts its own wait: `j` held down
    /// never flashes the label.
    #[test]
    fn a_new_row_in_the_preview_starts_a_new_wait() {
        let mut h = Harness::new(IconSet::Unicode).with(normal());
        h.screen(200, 50);
        h.app.set_now(NOW + QUIET_MS);
        assert!(h.screen(200, 50).contains(LABEL));
        h.press(KeyCode::Char('j'));
        assert!(!h.screen(200, 50).contains(LABEL), "a new row is quiet");
        assert_eq!(h.app.next_frame_ms(), Some(NOW + 2 * QUIET_MS));
        let mut second = with_detail(MIN);
        second.summary = queue()[1].clone();
        h.app.update(&Update::Preview {
            id: queue()[1].id.clone(),
            pr: Some(Box::new(second)),
        });
        assert!(!h.screen(200, 50).contains("Reading"));
        assert_eq!(h.app.next_frame_ms(), None, "the answer came: no timer");
    }
}

/// NEX-256: built-in themes. Each paints the whole frame in its own
/// colours, follows the background, and keeps muted text readable on the
/// selected row.
mod themes_view {
    use super::*;
    use ngt_core::config::ThemeName;
    use ngt_tui::theme::Background;
    use ngt_tui::themes::{Scheme, scheme};
    use ratatui::buffer::Buffer;
    use ratatui::style::Color;

    fn theme(name: ThemeName, kind: Background, transparent: bool) -> Theme {
        Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .look(name, transparent)
            .with_background(Some(kind), None)
    }

    fn draw(h: &Harness, w: u16, rows: u16) -> Buffer {
        h.drawn(w, rows).buffer().clone()
    }

    fn rgb(c: Color) -> Option<[u8; 3]> {
        match c {
            Color::Rgb(r, g, b) => Some([r, g, b]),
            _ => None,
        }
    }

    /// Each cell's text, then a row of its colour's role (`.` the text
    /// colour, `m` muted, `f` faint, `r` rule, `a` accent, `g` good, `x`
    /// alert, `w` warn, `p` pending, `n` notable, `?` none of them), then
    /// one of its background's (`.` the theme's, `s` selection, `u`
    /// surface, `+` `-` diff tints) where it is not the theme's.
    fn roles(buf: &Buffer, s: &Scheme) -> String {
        let fg = |c: [u8; 3]| match c {
            c if c == s.fg => '.',
            c if c == s.muted => 'm',
            c if c == s.faint => 'f',
            c if c == s.rule => 'r',
            c if c == s.accent => 'a',
            c if c == s.good => 'g',
            c if c == s.alert => 'x',
            c if c == s.warn => 'w',
            c if c == s.pending => 'p',
            c if c == s.notable => 'n',
            _ => '?',
        };
        let bg = |c: [u8; 3]| match c {
            c if c == s.bg => '.',
            c if c == s.selection => 's',
            c if c == s.surface => 'u',
            c if c == s.added || c == s.added_word => '+',
            c if c == s.removed || c == s.removed_word => '-',
            _ => '?',
        };
        let mut out = String::new();
        for y in 0..buf.area.height {
            let (mut text, mut fgs, mut bgs) = (String::new(), String::new(), String::new());
            for x in 0..buf.area.width {
                let cell = &buf[(x, y)];
                text.push_str(cell.symbol());
                fgs.push(rgb(cell.fg).map_or('!', fg));
                bgs.push(rgb(cell.bg).map_or('!', bg));
            }
            out.push_str(text.trim_end());
            out.push('\n');
            for marks in [fgs, bgs] {
                let marks = marks.trim_end_matches('.');
                if !marks.is_empty() {
                    out.push_str(marks);
                    out.push('\n');
                }
            }
        }
        out
    }

    /// A painted snapshot per theme and variant: the PR list with a
    /// filter chip, its tabs and the selected row.
    #[test]
    fn each_theme_paints_the_list() {
        for name in ThemeName::ALL.into_iter().skip(1) {
            for kind in [Background::Dark, Background::Light] {
                let mut h = Harness::themed(theme(name, kind, false)).with(normal());
                h.press(KeyCode::Char('/'));
                type_text(&mut h, "ci:fail");
                h.press(KeyCode::Enter);
                let s = scheme(name, kind).unwrap();
                insta::assert_snapshot!(
                    format!("theme_{}_{}", name.name(), kind.name()),
                    roles(&draw(&h, 96, 12), &s)
                );
            }
        }
    }

    /// A built-in theme leaves no cell to the terminal's own colours,
    /// unless it is transparent: then only the background is the
    /// terminal's.
    #[test]
    fn a_theme_paints_every_cell() {
        for transparent in [false, true] {
            let mut h = Harness::themed(theme(ThemeName::Kanagawa, Background::Dark, transparent))
                .with(normal());
            h.press(KeyCode::Char('f'));
            let buf = draw(&h, 120, 30);
            let s = scheme(ThemeName::Kanagawa, Background::Dark).unwrap();
            let cells = || buf.content.iter();
            assert!(
                cells().all(|c| c.fg != Color::Reset),
                "fg left to the terminal"
            );
            let reset = cells().filter(|c| c.bg == Color::Reset).count();
            if transparent {
                assert!(
                    cells().all(|c| rgb(c.bg) != Some(s.bg)),
                    "transparent paints bg"
                );
                assert!(reset > 0);
            } else {
                assert_eq!(reset, 0, "bg left to the terminal");
            }
        }
    }

    /// The variant follows the background; until it is known, dark.
    #[test]
    fn the_variant_follows_the_background() {
        let bg = |t: Theme| {
            let h = Harness::themed(t).with(normal());
            rgb(draw(&h, 80, 10)[(79, 5)].bg)
        };
        let dark = scheme(ThemeName::Catppuccin, Background::Dark).unwrap().bg;
        let light = scheme(ThemeName::Catppuccin, Background::Light).unwrap().bg;
        let t = |kind| theme(ThemeName::Catppuccin, kind, false);
        assert_eq!(bg(t(Background::Dark)), Some(dark));
        assert_eq!(bg(t(Background::Light)), Some(light));
        let unknown = Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .look(ThemeName::Catppuccin, false);
        assert_eq!(bg(unknown), Some(dark));
    }

    /// Without 24-bit colour or with `NO_COLOR`, a built-in theme cannot
    /// draw: the terminal's own colours stay.
    #[test]
    fn a_theme_needs_24_bit_colour() {
        for t in [
            Theme::new(IconSet::Unicode, true).look(ThemeName::Primer, false),
            Theme::new(IconSet::Unicode, false)
                .truecolor(true)
                .look(ThemeName::Primer, false),
        ] {
            assert!(!t.painted());
            let h = Harness::themed(t).with(normal());
            assert!(draw(&h, 80, 10).content.iter().all(|c| rgb(c.bg).is_none()));
        }
    }

    /// On the selected row, muted and faint text meet their targets in
    /// every theme: where the theme's own tone does not, the next
    /// stronger one draws (design.md).
    #[test]
    fn the_selected_row_stays_readable() {
        let lum = |c: [u8; 3]| {
            let lin = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
        };
        let contrast = |a, b| {
            let (x, y) = (lum(a), lum(b));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        };
        let mut fixed = 0;
        for name in ThemeName::ALL.into_iter().skip(1) {
            for kind in [Background::Dark, Background::Light] {
                let s = scheme(name, kind).unwrap();
                let h = Harness::themed(theme(name, kind, false)).with(normal());
                let buf = draw(&h, 100, 12);
                for cell in buf
                    .content
                    .iter()
                    .filter(|c| rgb(c.bg) == Some(s.selection))
                {
                    let fg = rgb(cell.fg).unwrap();
                    if fg == s.muted {
                        assert!(contrast(fg, s.selection) >= 4.4, "{name:?} {kind:?} muted");
                    }
                    if fg == s.faint {
                        assert!(contrast(fg, s.selection) >= 2.9, "{name:?} {kind:?} faint");
                    }
                }
                fixed += usize::from(contrast(s.muted, s.selection) < 4.4);
            }
        }
        // The rule is not idle: some themes need it.
        assert!(fixed > 0);
    }
}

/// NEX-256: `:theme` lists the themes in a box at the lower right, over
/// the view without dimming it. Moving previews a theme at once; Enter
/// keeps it and asks the session to write it; Esc puts the old one back.
mod theme_picker {
    use super::*;
    use ngt_core::config::ThemeName;
    use ngt_tui::theme::Background;
    use ratatui::style::Color;

    fn opened(t: Theme) -> Harness {
        let mut h = Harness::themed(t).with(normal());
        h.press(KeyCode::Char(':'));
        type_text(&mut h, "theme");
        h.press(KeyCode::Enter);
        h
    }

    fn truecolor(set: IconSet) -> Theme {
        Theme::new(set, true)
            .truecolor(true)
            .with_background(Some(Background::Dark), None)
    }

    /// The background of a cell of the list, away from the box.
    fn list_bg(h: &Harness) -> Color {
        h.drawn(120, 30).buffer()[(2, 12)].bg
    }

    #[test]
    fn theme_picker_80x24() {
        insta::assert_snapshot!(opened(truecolor(IconSet::Unicode)).screen(80, 24));
    }

    #[test]
    fn theme_picker_200x50() {
        insta::assert_snapshot!(opened(truecolor(IconSet::Unicode)).screen(200, 50));
    }

    #[test]
    fn theme_picker_ascii_80x24() {
        insta::assert_snapshot!(opened(truecolor(IconSet::Ascii)).screen(80, 24));
    }

    /// Without 24-bit colour the picker says why no theme shows, and
    /// that Enter still saves one.
    #[test]
    fn theme_picker_without_truecolor_80x24() {
        insta::assert_snapshot!(opened(Theme::new(IconSet::Unicode, true)).screen(80, 24));
    }

    #[test]
    fn moving_previews_and_esc_restores() {
        let mut h = opened(truecolor(IconSet::Unicode));
        let before = list_bg(&h);
        assert_eq!(before, Color::Reset, "the terminal's own colours first");
        h.press(KeyCode::Char('j'));
        let primer = list_bg(&h);
        assert_ne!(primer, before, "j shows primer at once");
        h.press(KeyCode::Char('j'));
        assert_ne!(list_bg(&h), primer, "and kanagawa next");
        h.press(KeyCode::Esc);
        assert_eq!(list_bg(&h), before, "esc puts the old theme back");
        assert!(!h.screen(120, 30).contains("enter keeps"));
        assert!(
            commands_of(&mut h)
                .iter()
                .all(|c| !matches!(c, Command::SaveTheme(_)))
        );
    }

    #[test]
    fn enter_keeps_and_saves() {
        let mut h = opened(truecolor(IconSet::Unicode));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        let kanagawa = list_bg(&h);
        h.press(KeyCode::Enter);
        assert_eq!(list_bg(&h), kanagawa, "the theme stays");
        assert!(!h.screen(120, 30).contains("enter keeps"));
        assert!(
            commands_of(&mut h).contains(&Command::SaveTheme(ThemeName::Kanagawa)),
            "enter writes it"
        );
        h.app.update(&Update::ThemeSaved {
            name: ThemeName::Kanagawa,
            path: "/home/u/.config/ngt/config.toml".into(),
        });
        let top = h.screen(120, 30);
        assert!(top.contains("theme kanagawa saved to"), "{top}");
    }

    /// The picker says why no theme can draw: `NO_COLOR`, or a terminal
    /// without 24-bit colour; and a transparent theme whose background is
    /// not known yet shows no theme's colours and names the key.
    #[test]
    fn the_picker_says_why_no_theme_draws() {
        let screen = opened(Theme::new(IconSet::Unicode, false).truecolor(true)).screen(80, 24);
        assert!(screen.contains("NO_COLOR is set"), "{screen}");
        let screen = opened(Theme::new(IconSet::Unicode, true)).screen(80, 24);
        assert!(screen.contains("needs 24-bit colour"), "{screen}");
        let t = Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .look(ThemeName::Primer, true);
        let h = opened(t);
        let screen = h.screen(80, 24);
        assert!(screen.contains("variant    not known yet"), "{screen}");
        let row = screen
            .lines()
            .find(|l| l.contains("dimmed · light"))
            .unwrap();
        assert!(!row.contains('✓'), "no colours to show: {row}");
    }

    /// A short terminal drops the facts first, then scrolls the list so
    /// the chosen theme stays in the box.
    #[test]
    fn the_picker_fits_a_short_terminal() {
        let mut h = opened(truecolor(IconSet::Unicode));
        for _ in 0..4 {
            h.press(KeyCode::Char('j'));
        }
        let screen = h.screen(60, 9);
        assert!(!screen.contains("variant"), "{screen}");
        assert!(screen.contains("› catppuccin"), "{screen}");
    }

    /// The picker opens on the theme in use, so Enter at once keeps it.
    #[test]
    fn the_picker_opens_at_the_current_theme() {
        let t = truecolor(IconSet::Unicode).look(ThemeName::Everforest, false);
        let mut h = opened(t);
        h.press(KeyCode::Enter);
        assert!(commands_of(&mut h).contains(&Command::SaveTheme(ThemeName::Everforest)));
    }

    /// Every RGB colour in a frame comes from `name`'s dark palette:
    /// rows built before a theme change are built again with the new
    /// styles (`Theme::stamp`).
    fn only_colours_of(h: &Harness, w: u16, rows: u16, name: ThemeName) {
        let s = ngt_tui::themes::scheme(name, Background::Dark).unwrap();
        let mine = [
            s.bg,
            s.fg,
            s.muted,
            s.faint,
            s.rule,
            s.surface,
            s.selection,
            s.accent,
            s.good,
            s.alert,
            s.warn,
            s.pending,
            s.notable,
            s.added,
            s.added_word,
            s.removed,
            s.removed_word,
        ];
        let buf = h.drawn(w, rows).buffer().clone();
        for (i, cell) in buf.content.iter().enumerate() {
            for c in [cell.fg, cell.bg] {
                if let Color::Rgb(r, g, b) = c {
                    assert!(
                        mine.contains(&[r, g, b]),
                        "{name:?}: cell {i} has #{r:02x}{g:02x}{b:02x}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_theme_change_rebuilds_cached_rows() {
        // The PR view: its description and threads are cached rows.
        let mut h = Harness::themed(truecolor(IconSet::Unicode).look(ThemeName::Primer, false))
            .with(normal());
        h.press(KeyCode::Enter);
        h.app.update(&Update::Pr(Box::new(with_detail(MIN))));
        only_colours_of(&h, 120, 35, ThemeName::Primer);
        h.app.set_look(ThemeName::Kanagawa);
        only_colours_of(&h, 120, 35, ThemeName::Kanagawa);
        // The list's preview: its description is cached too.
        let mut h = Harness::themed(truecolor(IconSet::Unicode).look(ThemeName::Primer, false))
            .with(normal());
        h.screen(140, 35);
        // A heading, a link, code and a fold take role colours.
        let mut pr = for_the_head();
        pr.body = "## Why\n\nSee [the issue](https://example.com) and `lock()`.\n\n<!-- note -->\n\n```rust\nfn a() {}\n```".into();
        pr.doc = std::sync::Arc::new(ngt_core::markdown::Doc::parse(&pr.body));
        h.app.update(&Update::Preview {
            id: queue()[0].id.clone(),
            pr: Some(Box::new(pr)),
        });
        only_colours_of(&h, 140, 35, ThemeName::Primer);
        h.app.set_look(ThemeName::Kanagawa);
        only_colours_of(&h, 140, 35, ThemeName::Kanagawa);
    }
}

/// NEX-289: `d` and `C` on every PR row open the diff and the checks of
/// the row's PR in one step, through the list's own path
/// (`Action::Diff`, `Action::Ci`). Esc comes back to the same row.
mod go_to_keys {
    use super::*;
    use ngt_core::grammar::PrTarget;

    /// How a view reaches its row's PR.
    enum Via {
        /// The row holds the PR: Enter opens it, so it names the PR.
        Row,
        /// The row names the PR by number: the view finds it first.
        Find(PrTarget),
    }

    /// `d`, Esc, `C`, Esc, `d`, Esc on the chosen row (never the first
    /// row, so a cursor that went back to the top fails): each key opens
    /// its view of the row's PR on top, and Esc comes back to the view.
    /// The keys after an Esc open the same PR: the row stayed.
    fn opens_the_rows_pr(h: &mut Harness, via: Via) {
        let (depth, name) = (h.app.depth(), h.app.view_name());
        let _ = h.screen(200, 50);
        let found = queue()[3].clone();
        let id = match &via {
            Via::Row => {
                let _ = commands_of(h);
                h.press(KeyCode::Enter);
                let id = h.opened_id().expect("Enter opens the row's PR");
                h.press(KeyCode::Esc);
                id
            }
            Via::Find(_) => found.id.clone(),
        };
        assert_eq!((h.app.depth(), h.app.view_name()), (depth, name));
        for (key, view, asked) in [
            ('d', "Diff", Command::OpenDiff(id.clone())),
            ('C', "CI", Command::Open(id.clone())),
            ('d', "Diff", Command::OpenDiff(id.clone())),
        ] {
            let _ = commands_of(h);
            h.press(KeyCode::Char(key));
            if let Via::Find(target) = &via {
                let cmds = commands_of(h);
                assert!(
                    cmds.contains(&Command::Find(target.clone())),
                    "{key}: {cmds:?}"
                );
                assert_eq!(h.app.depth(), depth, "{key}: waits for the PR");
                h.app.update(&Update::Found {
                    target: target.clone(),
                    pr: Box::new(found.clone()),
                });
            }
            assert_eq!(h.app.view_name(), view, "{key}");
            assert_eq!(h.app.depth(), depth + 1, "{key}: on top of {name}");
            let cmds = commands_of(h);
            assert!(cmds.contains(&asked), "{key}: {cmds:?}");
            h.press(KeyCode::Esc);
            assert_eq!((h.app.depth(), h.app.view_name()), (depth, name), "{key}");
        }
    }

    fn target(repo: &str, number: u64) -> PrTarget {
        PrTarget::Ref {
            host: None,
            full_name: repo.into(),
            number,
        }
    }

    #[test]
    fn next() {
        let mut h = next_view::with_queue(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "d", "diff"));
        assert!(offers(&mut h, "C", "checks"));
        opens_the_rows_pr(&mut h, Via::Row);
    }

    /// A landing's PR is found by number. A commit without a known PR
    /// offers neither key; pressed anyway, each says why.
    #[test]
    fn landed() {
        let mut h = landed_view::opened(IconSet::Unicode);
        // Not red: on a red landing `C` opens its runs (NEX-290).
        let mut f = landed_view::feed();
        f.rows[1].ci = ngt_core::landed::Ci::Pass;
        h.app.update(&Update::Landed(Box::new(f)));
        h.press(KeyCode::Char('j'));
        opens_the_rows_pr(&mut h, Via::Find(target("org/api-gateway", 4812)));
        h.press(KeyCode::Char('C'));
        let screen = h.screen(200, 50);
        assert!(screen.contains("opening the checks of #4812"), "{screen}");
        // The direct push: `C` opens its runs (NEX-290), `d` nothing.
        h.press(KeyCode::Char('j'));
        assert!(!offers(&mut h, "d", "diff"));
        assert!(offers(&mut h, "C", "runs"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('d'));
        let top = h.screen(200, 50);
        assert!(
            top.contains("no PR: this commit was pushed to the branch directly"),
            "{top}"
        );
        assert!(commands_of(&mut h).is_empty());
    }

    /// An event's PR is found by number; one whose PR is not known
    /// offers neither key.
    #[test]
    fn activity() {
        let mut h = activity_view::opened(IconSet::Unicode);
        assert!(!offers(&mut h, "d", "diff"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('C'));
        assert!(commands_of(&mut h).is_empty());
        assert!(h.screen(200, 50).contains("this event's PR is not known"));
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "d", "diff"));
        opens_the_rows_pr(&mut h, Via::Find(target("cli/cli", 14437)));
    }

    /// `d` on a PR's row; a red branch has no PR. `C` stays Enter's
    /// other key there: it opens a branch's red commit too.
    #[test]
    fn ci_board() {
        let mut h = ci_board::shown(IconSet::Unicode);
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "d", "diff"));
        opens_the_rows_pr(&mut h, Via::Row);
        for _ in 0..4 {
            h.press(KeyCode::Char('j'));
        }
        assert!(!offers(&mut h, "d", "diff"));
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('d'));
        assert_eq!(h.app.view_name(), "CI board");
        assert!(commands_of(&mut h).is_empty());
    }

    /// A PR hit; a landed commit hit opens its PR through `:landed`.
    #[test]
    fn search() {
        let mut h = search_view::shown(IconSet::Unicode);
        // Out of the input: there `d` is a letter of the query.
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "d", "diff"));
        opens_the_rows_pr(&mut h, Via::Row);
        // Past the PR hits, to the first landed commit.
        for _ in 0..3 {
            h.press(KeyCode::Char('j'));
        }
        assert!(!offers(&mut h, "d", "diff"));
        assert!(!offers(&mut h, "C", "checks"));
    }

    #[test]
    fn overlap() {
        let mut h = change_areas::shown(IconSet::Unicode);
        let _ = h.screen(80, 24);
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "C", "checks"));
        opens_the_rows_pr(&mut h, Via::Row);
    }

    /// An open PR from its row, a merged one found by number; a section
    /// heading offers neither key.
    #[test]
    fn path() {
        let mut h = xray_path_view::shown(IconSet::Unicode);
        let _ = h.screen(120, 40);
        assert!(!offers(&mut h, "d", "diff"));
        h.press(KeyCode::Char('j'));
        assert!(offers(&mut h, "d", "diff"));
        opens_the_rows_pr(&mut h, Via::Row);
        h.press(KeyCode::Char('}'));
        h.press(KeyCode::Char('j'));
        opens_the_rows_pr(&mut h, Via::Find(target("org/api-gateway", 31)));
        // Review of #392: the find says what it does, and a failed find
        // says why.
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('d'));
        let top = |h: &Harness| {
            h.screen(200, 50)
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        assert!(top(&h).contains("opening the diff of #31"), "{}", top(&h));
        h.app.update(&Update::FindFailed {
            target: target("org/api-gateway", 31),
            code: "not_found",
            message: "org/api-gateway#31 was not found".into(),
        });
        assert!(top(&h).contains("#31 was not found"), "{}", top(&h));
        assert_eq!(h.app.view_name(), "path");
    }
}

/// NEX-292: the top line says which default branches of my world are red,
/// beside the freshness, in every view.
mod red_badge {
    use super::*;
    use ngt_core::ci::RedMain;
    use ratatui::style::Modifier;

    const REPO: &str = "org/api-gateway";

    fn red(mut h: Harness, red: Vec<RedMain>) -> Harness {
        h.app.update(&Update::RedMains(red));
        h
    }

    /// `org/api-gateway` is red, for 2 hours.
    pub(super) fn one(h: Harness) -> Harness {
        red(
            h,
            vec![RedMain {
                repo: REPO.into(),
                since_ms: Some(NOW - 2 * HOUR),
                synced_at_ms: Some(NOW),
            }],
        )
    }

    /// The same, but its last good sync was 14 hours ago, and it turned
    /// red 16 hours ago.
    pub(super) fn stale_one(h: Harness) -> Harness {
        red(
            h,
            vec![RedMain {
                repo: REPO.into(),
                since_ms: Some(NOW - 16 * HOUR),
                synced_at_ms: Some(NOW - 14 * HOUR),
            }],
        )
    }

    /// `n` red repos, each for its own time.
    fn many(h: Harness, n: i64) -> Harness {
        let at = |i| RedMain {
            repo: format!("org/repo-{i}"),
            since_ms: Some(NOW - (i + 1) * HOUR),
            synced_at_ms: Some(NOW),
        };
        red(h, (0..n).map(at).collect())
    }

    fn named(h: Harness, repo: &str) -> Harness {
        let one = RedMain {
            repo: repo.into(),
            since_ms: None,
            synced_at_ms: Some(NOW),
        };
        red(h, vec![one])
    }

    fn list() -> Harness {
        Harness::new(IconSet::Unicode).with(normal())
    }

    fn top(h: &Harness, w: u16, rows: u16) -> String {
        h.screen(w, rows)
            .lines()
            .next()
            .unwrap_or_default()
            .trim_matches('"')
            .trim_end()
            .to_owned()
    }

    #[test]
    fn at_each_width() {
        let h = one(list());
        insta::assert_snapshot!("red_badge_80x24", h.screen(80, 24));
        insta::assert_snapshot!("red_badge_120x35", h.screen(120, 35));
        insta::assert_snapshot!("red_badge_200x50", h.screen(200, 50));
        let ascii = one(Harness::new(IconSet::Ascii).with(normal()));
        insta::assert_snapshot!("red_badge_ascii_80x24", ascii.screen(80, 24));
    }

    /// The badge is in the role landed's red line has; the joint to the
    /// freshness is not.
    #[test]
    fn painted() {
        let h = one(Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal()));
        insta::assert_snapshot!("red_badge_painted", diff_view::painted(&h, 80, 24));
    }

    /// Without colour, bold marks it as in landed; the words say what.
    #[test]
    fn without_colour_the_words_carry_it() {
        let h = one(list());
        let backend = h.drawn(80, 24);
        let buf = backend.buffer();
        let row: Vec<&str> = (0..80).map(|x| buf[(x, 0)].symbol()).collect();
        let at = row.iter().position(|c| *c == "✗").expect("the badge") as u16;
        assert!(buf[(at, 0)].modifier.contains(Modifier::BOLD));
        assert!(top(&h, 80, 24).contains("✗ main red · org/api-gateway 2h · synced"));
        let ascii = one(Harness::new(IconSet::Ascii).with(normal()));
        assert!(top(&ascii, 80, 24).contains("x main red · org/api-gateway 2h · synced"));
    }

    /// Every view says it, at every width, beside its freshness. It
    /// changes nothing else: the breadcrumb, the freshness and every row
    /// stay as they were.
    #[test]
    fn every_view_says_it_and_nothing_moves() {
        for w in [80, 120, 200] {
            for (name, mut h, _) in status_row::views() {
                h.dwelt(w, 24);
                let before = h.screen(w, 24);
                let h = one(h);
                let after = h.screen(w, 24);
                let (b, a): (Vec<&str>, Vec<&str>) =
                    (before.lines().collect(), after.lines().collect());
                assert_eq!(a[1..], b[1..], "{name} at {w}: a row moved");
                assert!(a[0].contains("✗ main red"), "{name} at {w}\n{after}");
                let crumb = b[0].split("   ").next().unwrap_or_default();
                assert!(a[0].starts_with(crumb), "{name} at {w}: the crumb\n{after}");
                let fresh = status_row::fresh(b[0]);
                assert!(
                    a[0].trim_end_matches(['"', ' ']).ends_with(fresh),
                    "{name} at {w}: the freshness\n{before}\n{after}"
                );
            }
        }
    }

    /// One red branch names its repo; more say how many, with no repo
    /// and no time: which one would be a choice the reader cannot see.
    #[test]
    fn more_than_one_red_repo_is_a_count() {
        for w in [80, 200] {
            let h = many(list(), 3);
            let line = top(&h, w, 24);
            assert!(line.contains("✗ main red · 3 repos · synced"), "{line}");
            assert!(!line.contains("repo-"), "{line}");
        }
        let two = many(Harness::new(IconSet::Ascii).with(normal()), 2);
        assert!(top(&two, 80, 24).contains("x main red · 2 repos · synced"));
    }

    /// Green again: the top line is as it was. Between two reads the
    /// session says so with an empty list.
    #[test]
    fn it_goes_away_when_main_is_green_again() {
        let before = top(&list(), 80, 24);
        let h = one(list());
        assert_ne!(top(&h, 80, 24), before);
        let h = red(h, vec![]);
        assert_eq!(top(&h, 80, 24), before);
    }

    /// Unknown CI is not red: the session sends no branch for it
    /// (`unknown_ci_never_reaches_the_top_line`), and no branch is no
    /// badge. A red branch whose stored runs do not say how long shows
    /// no time.
    #[test]
    fn it_never_fills_a_gap() {
        assert!(!top(&red(list(), vec![]), 200, 24).contains("main red"));
        let line = top(&named(list(), REPO), 80, 24);
        assert!(
            line.contains("✗ main red · org/api-gateway · synced"),
            "{line}"
        );
    }

    /// At 80 columns the freshness is whole in all its states, beside
    /// each form of the badge: it takes no room from it, and a failed
    /// sync still says so.
    #[test]
    fn the_freshness_stays_whole_at_80() {
        let long = "o/".to_owned() + &"r".repeat(60);
        fn failed() -> Harness {
            Harness::new(IconSet::Unicode).with(SectionView {
                sync: Some(synced_failed()),
                ..normal()
            })
        }
        fn updating() -> Harness {
            let mut h = list();
            h.app.update(&Update::Syncing(true));
            h
        }
        let list: fn() -> Harness = list;
        for (name, state) in [("synced", list), ("failed", failed), ("updating", updating)] {
            let before = top(&state(), 80, 24);
            let fresh = status_row::fresh(&before).to_owned();
            assert!(!fresh.is_empty(), "{name}: {before}");
            for h in [one(state()), many(state(), 12), named(state(), &long)] {
                let line = top(&h, 80, 24);
                assert!(line.ends_with(&fresh), "{name}: {line}");
                assert!(line.contains("✗ main red"), "{name}: {line}");
            }
        }
    }

    fn synced_failed() -> SyncStatus {
        synced(MIN, Some("rate limited"))
    }

    /// The badge is in `alert`, as a failed read is, but it is no failed
    /// read: the freshness keeps the usual room. A failed read gets the
    /// wide one, so the same badge then takes its short form.
    #[test]
    fn it_does_not_read_as_a_failed_sync() {
        let long = "o/".to_owned() + &"r".repeat(60);
        let usual = named(list(), &long);
        let line = top(&usual, 120, 35);
        assert!(line.contains(&long), "{line}");
        let failed = Harness::new(IconSet::Unicode).with(SectionView {
            sync: Some(synced_failed()),
            ..normal()
        });
        let line = top(&named(failed, &long), 120, 35);
        assert!(!line.contains("rrr"), "{line}");
        assert!(line.contains("✗ main red · ✗"), "{line}");
    }

    /// Its form follows the freshness's room, not its words: `updating`
    /// moves it and never changes what it says. 38 cells of name fit at
    /// 80 columns, and 39 do not, however short the words are.
    #[test]
    fn updating_never_changes_what_it_says() {
        let name = |n: usize| "o/".to_owned() + &"r".repeat(n - 2);
        let (fits, not) = (name(38), name(39));
        for updating in [false, true] {
            let mut h = list();
            h.app.update(&Update::Syncing(updating));
            let h = named(h, &fits);
            let line = top(&h, 80, 24);
            assert!(line.contains(&fits), "{line}");
            let h = named(h, &not);
            let line = top(&h, 80, 24);
            assert!(!line.contains("rrr"), "{line}");
        }
    }

    /// With too little room the name goes whole, never a part of it;
    /// then the badge goes.
    #[test]
    fn it_gives_way_whole() {
        let long = "o/".to_owned() + &"r".repeat(60);
        let line = top(&named(list(), &long), 80, 24);
        assert!(line.contains("✗ main red · synced"), "{line}");
        assert!(!line.contains("rrr") && !line.contains('⋯'), "{line}");
        // Too narrow for `✗ main red`: nothing, not a cut of it.
        let tiny = top(&one(list()), 30, 24);
        assert!(!tiny.contains("main"), "{tiny}");
        let fresh = top(&list(), 30, 24);
        assert!(tiny.ends_with(status_row::fresh(&fresh)), "{tiny}");
    }

    /// A message goes first; the badge comes back with the next key.
    #[test]
    fn a_long_message_takes_its_room_until_the_next_key() {
        let mut h = one(list());
        h.app.update(&Update::CopyFailed {
            message: "x".repeat(70),
        });
        let line = top(&h, 80, 24);
        assert!(!line.contains("main red"), "{line}");
        assert!(line.contains("xxx"), "{line}");
        h.press(KeyCode::Char('j'));
        assert!(top(&h, 80, 24).contains("✗ main red · org/api-gateway 2h"));
    }

    /// Stale facts keep `was red` even when only the short badge fits.
    #[test]
    fn stale_badges_keep_their_words_in_each_form() {
        for icons in [IconSet::Unicode, IconSet::Ascii] {
            for repo in [REPO.to_owned(), "o/".to_owned() + &"r".repeat(200)] {
                for synced_at_ms in [None, Some(NOW - MIN - 1)] {
                    let mut h = red(
                        Harness::new(icons).with(normal()),
                        vec![RedMain {
                            repo: repo.clone(),
                            since_ms: None,
                            synced_at_ms,
                        }],
                    );
                    for updating in [false, true] {
                        h.app.update(&Update::Syncing(updating));
                        for w in [80, 120, 200] {
                            let line = top(&h, w, 24);
                            assert!(line.contains("main was red"), "{line}");
                        }
                    }
                    let tiny = top(&h, 30, 24);
                    assert!(!tiny.contains("main"), "{tiny}");
                    h.app.update(&Update::RedMains(vec![RedMain {
                        repo: repo.clone(),
                        since_ms: None,
                        synced_at_ms: Some(NOW),
                    }]));
                    assert!(!top(&h, 80, 24).contains("was red"));
                }
            }
        }
    }

    /// The stale state follows the `:ci` board's rule: past 60 s, by the
    /// stalest red repo. A red repo with no good sync at all is never
    /// current, and a read that runs does not change it.
    #[test]
    fn stale_data_is_known_by_the_board_s_rule() {
        use ngt_tui::components::status::RedBadge;
        let main = |n: i64, synced_at_ms| RedMain {
            repo: format!("o/r{n}"),
            since_ms: None,
            synced_at_ms,
        };
        let stale = |red: &[RedMain]| RedBadge::of(red).expect("a badge").stale(NOW);
        assert!(!stale(&[main(1, Some(NOW - MIN))]), "at the limit");
        assert!(stale(&[main(1, Some(NOW - MIN - 1))]), "past it");
        assert!(stale(&[main(1, Some(NOW)), main(2, Some(NOW - 3 * HOUR))]));
        assert!(stale(&[main(1, Some(NOW - 3 * HOUR)), main(2, Some(NOW))]));
        assert!(stale(&[main(1, None)]), "never synced");
        assert!(stale(&[main(1, Some(NOW)), main(2, None)]));
        assert!(!stale(&[main(1, Some(NOW)), main(2, Some(NOW))]));
    }

    #[test]
    fn stale_at_each_width() {
        let h = stale_one(list());
        insta::assert_snapshot!("red_badge_stale_80x24", h.screen(80, 24));
        insta::assert_snapshot!("red_badge_stale_200x50", h.screen(200, 50));
        let ascii = stale_one(Harness::new(IconSet::Ascii).with(normal()));
        insta::assert_snapshot!("red_badge_stale_ascii_80x24", ascii.screen(80, 24));
        let colour = Harness::themed(Theme::new(IconSet::Unicode, true)).with(normal());
        insta::assert_snapshot!(
            "red_badge_stale_painted",
            diff_view::painted(&stale_one(colour), 80, 24)
        );
    }

    /// Stale data says `was red` and when ngt last saw it red: the 14
    /// hours since the last sync, not the 16 it is red. The glyph stays.
    #[test]
    fn a_stale_badge_says_when_it_was_last_seen_red() {
        let line = top(&stale_one(list()), 80, 24);
        assert!(
            line.contains("✗ main was red · org/api-gateway 14h ago · synced"),
            "{line}"
        );
        let ascii = stale_one(Harness::new(IconSet::Ascii).with(normal()));
        let line = top(&ascii, 80, 24);
        assert!(line.contains("x main was red · org/api-gateway 14h ago"));
    }

    /// With no good sync at all there is no time to say.
    #[test]
    fn a_badge_with_no_good_sync_shows_no_time() {
        let never = RedMain {
            repo: REPO.into(),
            since_ms: Some(NOW - 2 * HOUR),
            synced_at_ms: None,
        };
        let line = top(&red(list(), vec![never]), 80, 24);
        assert!(
            line.contains("✗ main was red · org/api-gateway · synced"),
            "{line}"
        );
    }

    /// Several stale repos: the same words and the count, with no time.
    #[test]
    fn stale_repos_are_a_count() {
        let at = |i: i64| RedMain {
            repo: format!("org/repo-{i}"),
            since_ms: None,
            synced_at_ms: Some(NOW - (i + 2) * HOUR),
        };
        let line = top(&red(list(), (0..3).map(at).collect()), 80, 24);
        assert!(line.contains("✗ main was red · 3 repos · synced"), "{line}");
    }

    /// The frame judges staleness: with no new read, a badge turns stale
    /// when its sync passes the limit, and a newer read takes that back.
    #[test]
    fn a_badge_turns_stale_as_time_passes() {
        let mut h = one(list());
        assert!(top(&h, 200, 24).contains("✗ main red · org/api-gateway 2h"));
        h.app.set_now(NOW + 2 * MIN);
        let line = top(&h, 200, 24);
        assert!(
            line.contains("✗ main was red · org/api-gateway 2m ago"),
            "{line}"
        );
        h.app.set_now(NOW);
        assert!(top(&h, 200, 24).contains("✗ main red"));
    }

    /// `warn` in colour, never `alert`; without colour `warn` is plain,
    /// so the bold stays, and the words say the rest.
    #[test]
    fn a_stale_badge_is_warn_and_stays_bold_without_colour() {
        let cell = |theme: Theme| {
            let h = stale_one(Harness::themed(theme).with(normal()));
            let backend = h.drawn(80, 24);
            let buf = backend.buffer();
            let at = (0..80)
                .find(|x| buf[(*x, 0)].symbol() == "✗")
                .expect("the badge");
            buf[(at, 0)].clone()
        };
        let theme = Theme::new(IconSet::Unicode, true);
        assert_eq!(Some(cell(theme).fg), theme.warn.fg);
        assert_ne!(theme.warn.fg, theme.alert.fg);
        let plain = cell(Theme::new(IconSet::Unicode, false));
        assert!(plain.modifier.contains(Modifier::BOLD));
    }

    /// The stale whole form is longer, so it needs more room: 8 cells
    /// with its time, here. At 80 columns 26 cells of name fit and 27 do
    /// not, while the current form keeps 35. It drops to the short form,
    /// never to a cut name.
    #[test]
    fn stale_words_take_their_own_room() {
        let name = |n: usize| "o/".to_owned() + &"r".repeat(n - 2);
        let main = |repo: &str, synced: i64| RedMain {
            repo: repo.into(),
            since_ms: Some(NOW - 2 * HOUR),
            synced_at_ms: Some(synced),
        };
        let line = |repo: &str, synced| top(&red(list(), vec![main(repo, synced)]), 80, 24);
        let stale = NOW - 14 * HOUR;
        assert!(
            line(&name(35), NOW).contains(&name(35)),
            "the current form fits"
        );
        assert!(
            !line(&name(36), NOW).contains("rrr"),
            "the current form stops"
        );
        assert!(line(&name(26), stale).contains(&format!("{} 14h ago", name(26))));
        let over = line(&name(27), stale);
        assert!(over.contains("✗ main was red · synced"), "{over}");
        assert!(!over.contains("rrr") && !over.contains('⋯'), "{over}");
        assert!(!line(&name(35), stale).contains("rrr"));
    }

    /// The short form is 4 cells longer too: where `✗ main red` just
    /// fits, `✗ main was red` goes whole, and it fits with 4 more.
    #[test]
    fn the_short_stale_form_goes_whole() {
        let at = |w| top(&stale_one(list()), w, 24);
        assert!(top(&one(list()), 33, 24).contains("✗ main red ·"));
        assert!(
            !at(36).contains("main") && !at(36).contains('⋯'),
            "{}",
            at(36)
        );
        assert!(at(37).contains("✗ main was red ·"), "{}", at(37));
    }

    /// Stale in every view and at every width, nothing else moves.
    #[test]
    fn every_view_says_stale_and_nothing_moves() {
        for w in [80, 120, 200] {
            for (name, mut h, _) in status_row::views() {
                h.dwelt(w, 24);
                let before = h.screen(w, 24);
                let h = stale_one(h);
                let after = h.screen(w, 24);
                let (b, a): (Vec<&str>, Vec<&str>) =
                    (before.lines().collect(), after.lines().collect());
                assert_eq!(a[1..], b[1..], "{name} at {w}: a row moved");
                assert!(a[0].contains("✗ main was red"), "{name} at {w}\n{after}");
                let crumb = b[0].split("   ").next().unwrap_or_default();
                assert!(a[0].starts_with(crumb), "{name} at {w}: the crumb\n{after}");
                let fresh = status_row::fresh(b[0]);
                assert!(
                    a[0].trim_end_matches(['"', ' ']).ends_with(fresh),
                    "{name} at {w}: the freshness\n{before}\n{after}"
                );
            }
        }
    }

    /// A repo's name is host text: it is cleaned, once, when it comes.
    #[test]
    fn a_repo_name_is_cleaned() {
        let line = top(&named(list(), "o/app\u{202e}gpj"), 80, 24);
        assert!(line.contains("✗ main red · o/app"), "{line}");
        assert!(!line.contains('\u{202e}'), "{line}");
    }

    /// The old account's branches never show under the new account.
    #[test]
    fn another_account_drops_it() {
        let mut h = one(list());
        h.app.update(&Update::Account {
            label: "other@github.com".into(),
            previous: Some("torben@github.com".into()),
        });
        assert!(!top(&h, 200, 24).contains("main red"));
    }

    /// The same account connects again: what it knows stays.
    #[test]
    fn the_same_account_keeps_it() {
        let mut h = one(list());
        h.app.update(&Update::Account {
            label: "torben@github.com".into(),
            previous: None,
        });
        assert!(top(&h, 200, 24).contains("main red"));
    }
}
