//! Keystroke to repaint (NEX-12, ADR 0014), in wall-clock time: a key
//! through the app, then one frame drawn and encoded, on a full list at
//! 200x50. The instruction-count gate (`benches/frame.rs`) catches small
//! regressions; this test is the backstop against the 16 ms budget itself.
//!
//! Release builds only: unoptimized ratatui is about 13x slower. CI runs it
//! with `cargo test --profile bench`: release with symbols (NEX-359).

// The budget helpers print the times they measure, also when a test passes.
#![allow(clippy::print_stderr)]

#[path = "support/doctor.rs"]
mod doctor_fixture;
#[path = "support/queue.rs"]
mod queue;

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use gic_tui::terminal::draw_synced;

const BUDGET: Duration = Duration::from_millis(16);

/// Timing tests run one at a time: in parallel they share the CPU, and a
/// test measures its neighbours (as in `crates/gic/tests/terminal.rs`).
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

// Test only: the lock orders whole tests, never a frame.
#[allow(clippy::disallowed_methods)]
fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    // Moves repaint two rows; jumps repaint the whole list.
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("key to frame", times);
}

/// NEX-256: a built-in theme paints every cell after each frame; moves
/// and jumps over the full list still repaint within the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_with_a_built_in_theme_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.set_look(gic_core::config::ThemeName::Kanagawa);
    assert!(app.painted());
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("key to frame with a theme", times);
}

/// NEX-41: each letter typed into `/` filters 1,000 rows and repaints within
/// the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_filter_keystroke_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Char('/')));
    let text = "refresh path retries 12";
    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..20 {
        for c in text.chars() {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(KeyCode::Char(c)));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            times.push(start.elapsed());
        }
        for _ in text.chars() {
            app.handle_key(KeyEvent::from(KeyCode::Backspace));
        }
    }
    within_budget("filter key to frame", times);
}

/// NEX-321: under a scope that keeps most repos and leaves some out, a
/// `/` keystroke and a change of scope each filter the full list and
/// repaint within the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_under_a_scope_repaints_within_budget() {
    use gic_core::scope::{Active, Scope};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let scope = |filter: &str| Active::On(std::sync::Arc::new(Scope::parse(None, filter).unwrap()));
    let wide = scope(
        "org:example-org|other-org -repo:example-org/service-01|example-org/service-02 -repo:svc",
    );
    let narrow = scope("repo:example-org/service-03|example-org/service-04");
    app.update(&gic_core::session::Update::Scope(wide.clone()));
    let mut times = typed_filter(&mut app, &mut term, "refresh path retries 12");
    for i in 0..40 {
        let start = Instant::now();
        let next = if i % 2 == 0 { &narrow } else { &wide };
        app.update(&gic_core::session::Update::Scope(next.clone()));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    }
    within_budget("key to frame under a scope", times);
}

/// NEX-405: nine sections (what the number keys reach), each at the list
/// limit with a repo of its own per row, under a scope. The tabs count
/// every section again when the filter, the scope or the sizes change:
/// each such key or arrival repaints within the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn tab_counts_at_the_section_limit_repaint_within_budget() {
    use gic_core::cache::SectionSize;
    use gic_core::scope::{Active, Scope};
    use gic_core::session::{LIST_LIMIT, Section, Update};
    let _serial = serial();
    let mut sections = Section::defaults();
    for i in sections.len()..9 {
        sections.push(Section::new(&format!("Label {i}"), &format!("is:open label:l{i}")).unwrap());
    }
    let Update::Section(view) = queue::review_queue(Vec::new()) else {
        unreachable!("a section")
    };
    let sizes: Vec<SectionSize> = sections
        .iter()
        .map(|s| SectionSize {
            key: s.key.clone(),
            sync: view.sync.clone(),
            rows_of: (0..LIST_LIMIT)
                .map(|r| gic_core::scope::RowsOf::of_repo(format!("example-org/service-{r:04}"), 1))
                .collect(),
        })
        .collect();
    let sizes = Update::SectionSizes(sizes);
    let (mut app, mut term) = queue::app_with_sections(sections);
    let scope = |filter: &str| Active::On(std::sync::Arc::new(Scope::parse(None, filter).unwrap()));
    let wide = scope("org:example-org -repo:example-org/service-0001|example-org/service-0002");
    let narrow = scope("repo:example-org/service-0003|example-org/service-0004");
    app.update(&Update::Scope(wide.clone()));
    app.update(&sizes);
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(screen.contains("2 My PRs 998 "), "{screen}");
    let mut times = typed_filter(&mut app, &mut term, "refresh path retries 12");
    for i in 0..40 {
        let start = Instant::now();
        let next = if i % 2 == 0 { &narrow } else { &wide };
        app.update(&Update::Scope(next.clone()));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    }
    for _ in 0..40 {
        let start = Instant::now();
        app.update(&sizes);
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    }
    within_budget("tab counts at the section limit", times);
}

/// The selected row's text on a 200x50 frame: the row in reverse video,
/// up to the preview (NEX-254), whose text beside it changes when the
/// row moves.
fn selected_row(app: &gic_tui::app::App) -> Option<String> {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    term.draw(|f| app.render(f)).unwrap();
    let buf = term.backend().buffer();
    (0..50).find_map(|y| {
        let reversed = buf[(1, y)]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED);
        reversed.then(|| {
            (0..200)
                .map(|x| buf[(x, y)].symbol())
                .take_while(|s| *s != "│")
                .collect()
        })
    })
}

/// NEX-211: a sync's page of 1,000 PRs arrives while the user has a `/`
/// filter and a selection: the arrival (the update and its frame) fits
/// the budget, and the selection stays on its PR. Each page puts a new PR
/// that the filter takes above the chosen one, so the PR's place moves.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_section_arriving_under_a_filter_and_a_selection_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    for key in "/refresh 12"
        .chars()
        .map(KeyCode::Char)
        .chain([KeyCode::Enter])
    {
        app.handle_key(KeyEvent::from(key));
    }
    for _ in 0..3 {
        app.handle_key(KeyEvent::from(KeyCode::Char('j')));
    }
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    let chosen = selected_row(&app).expect("a selected row");
    let mut prs: Vec<_> = (0..gic_core::session::LIST_LIMIT as u64)
        .map(queue::pr)
        .collect();
    let mut times = Vec::new();
    for page in 0..20u64 {
        // A new PR with "12" in its number, updated last: the top row.
        let mut new = queue::pr(1_120 + page);
        new.updated_at_ms = queue::NOW + 1 + page as i64;
        prs.insert(0, new);
        prs.truncate(gic_core::session::LIST_LIMIT);
        let update = queue::review_queue(prs.clone());
        let start = Instant::now();
        app.update(&update);
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
        assert_eq!(
            selected_row(&app).as_deref(),
            Some(chosen.as_str()),
            "page {page}: the selection left its PR"
        );
    }
    eprintln!("section under a filter: first {:?}", times[0]);
    within_budget("section under a filter", times);
}

/// NEX-159: the state tokens (`ci:`, `review:`, `is:conflict`, `org:`,
/// `|`) filter 1,000 rows with drafts hidden and repaint within the frame
/// budget. `ci:` reads the CI as shown, which checks the retention.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_filter_keystroke_with_state_tokens_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::new(
        KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    ));
    app.handle_key(KeyEvent::from(KeyCode::Char('/')));
    let text = "ci:fail|pending -is:conflict review:required|changes org:example author:a|b";
    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..10 {
        for c in text.chars() {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(KeyCode::Char(c)));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            times.push(start.elapsed());
        }
        for _ in text.chars() {
            app.handle_key(KeyEvent::from(KeyCode::Backspace));
        }
    }
    within_budget("state filter key to frame", times);
}

/// NEX-159: the bar ranks the most values the session sends (1,000
/// repos, 500 logins, 200 PRs) on each key within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_bar_keystroke_with_full_values_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let values = gic_core::complete::Values {
        repos: (0..1_000)
            .map(|n| format!("example-org/service-{n}"))
            .collect(),
        logins: (0..500).map(|n| format!("author-{n}")).collect(),
        prs: (0..200)
            .map(|n| {
                (
                    format!("example-org/service-{n}#{n}"),
                    format!("Refactor the session token refresh path ({n})"),
                )
            })
            .collect(),
        labels: Vec::new(),
    };
    app.update(&gic_core::session::Update::Values(std::sync::Arc::new(
        values,
    )));
    let mut times: Vec<Duration> = Vec::new();
    for line in [
        "activity --repo service-9",
        "pr show service-1",
        "xray pr refresh",
    ] {
        app.handle_key(KeyEvent::from(KeyCode::Char(':')));
        for _ in 0..10 {
            for c in line.chars() {
                let start = Instant::now();
                app.handle_key(KeyEvent::from(KeyCode::Char(c)));
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                times.push(start.elapsed());
            }
            for _ in line.chars() {
                app.handle_key(KeyEvent::from(KeyCode::Backspace));
            }
        }
        app.handle_key(KeyEvent::from(KeyCode::Esc));
    }
    within_budget("bar values key to frame", times);
}

/// NEX-352: `:xray path` completes from the most paths the cache sends
/// for a repo (`PATHS_KEPT`): a deep tree, and one folder of 5,000
/// files, with names of varied length. Each key lists one folder's
/// children, narrowed, within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_bar_keystroke_with_the_most_paths_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let flat = 5_000;
    let mut paths: Vec<String> = (0..flat)
        .map(|n| format!("generated/fixture-{n}{}.json", "-long".repeat(n % 7)))
        .collect();
    let mut n = 0;
    'tree: for a in 0..40 {
        for b in 0..25 {
            for c in 0..40 {
                if paths.len() == gic_core::complete::PATHS_KEPT {
                    break 'tree;
                }
                paths.push(format!(
                    "src/module-{a}/{}sub-{b}/file-{c}.rs",
                    "nested/".repeat(n % 3)
                ));
                n += 1;
            }
        }
    }
    assert_eq!(paths.len(), gic_core::complete::PATHS_KEPT);
    paths.sort_unstable();
    let key = |app: &mut gic_tui::app::App, c: char| {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    };
    let mut times: Vec<Duration> = Vec::new();
    for word in ["generated/fixture-49", "src/module-3/sub-1", "fi"] {
        app.handle_key(KeyEvent::from(KeyCode::Char(':')));
        for c in "xray path org/big ".chars() {
            key(&mut app, c);
        }
        app.update(&gic_core::session::Update::RepoPaths(std::sync::Arc::new(
            gic_core::complete::RepoPaths {
                repo: "org/big".into(),
                paths: paths.clone(),
                cut: true,
                failed: false,
                known: true,
            },
        )));
        for _ in 0..10 {
            for c in word.chars() {
                let start = Instant::now();
                key(&mut app, c);
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                times.push(start.elapsed());
            }
            for _ in word.chars() {
                app.handle_key(KeyEvent::from(KeyCode::Backspace));
            }
        }
        app.handle_key(KeyEvent::from(KeyCode::Esc));
    }
    // The paths were offered: a dropped answer makes every key cheap.
    app.handle_key(KeyEvent::from(KeyCode::Char(':')));
    for c in "xray path org/big generated/fixture-4999".chars() {
        key(&mut app, c);
    }
    app.update(&gic_core::session::Update::RepoPaths(std::sync::Arc::new(
        gic_core::complete::RepoPaths {
            repo: "org/big".into(),
            paths,
            cut: true,
            failed: false,
            known: true,
        },
    )));
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(
        screen.contains("› generated/fixture-4999-long.json"),
        "{screen}"
    );
    within_budget("bar paths key to frame", times);
}

/// NEX-257: opening the `:` palette lists this view's actions, the PRs
/// opened last, the commands and a full history (500 lines), and `#`
/// and `@` look through the most values the session sends (200 PRs,
/// 1,000 repos), each key within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn opening_the_palette_with_full_values_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let values = gic_core::complete::Values {
        repos: (0..1_000)
            .map(|n| format!("example-org/service-{n}"))
            .collect(),
        logins: (0..500).map(|n| format!("author-{n}")).collect(),
        prs: (0..200)
            .map(|n| {
                (
                    format!("example-org/service-{n}#{n}"),
                    format!("Refactor the session token refresh path ({n})"),
                )
            })
            .collect(),
        labels: (0..500).map(|n| format!("area: service {n}")).collect(),
    };
    app.update(&gic_core::session::Update::Values(std::sync::Arc::new(
        values,
    )));
    let history = (0..gic_core::history::MAX_LINES)
        .map(|n| format!("pr show org/repo-{n}#{n} --section 'My PRs'"))
        .collect();
    app.update(&gic_core::session::Update::History(history));
    let mut times: Vec<Duration> = Vec::new();
    let mut timed = |app: &mut gic_tui::app::App, key: KeyEvent| {
        let start = Instant::now();
        app.handle_key(key);
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    };
    for _ in 0..20 {
        timed(&mut app, KeyEvent::from(KeyCode::Char(':')));
        for _ in 0..5 {
            timed(&mut app, KeyEvent::from(KeyCode::Down));
        }
        for line in ["#1", "@service-9"] {
            for c in line.chars() {
                timed(&mut app, KeyEvent::from(KeyCode::Char(c)));
            }
            for _ in line.chars() {
                timed(&mut app, KeyEvent::from(KeyCode::Backspace));
            }
        }
        timed(&mut app, KeyEvent::from(KeyCode::Esc));
    }
    within_budget("palette key to frame", times);
}

/// NEX-179: the `/` popup ranks the most values the session sends
/// (1,000 repos, 500 logins, 500 labels: `cache::read`'s limits) on each
/// key over the full list, with Tab and the arrows, within the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_filter_keystroke_with_full_values_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let values = gic_core::complete::Values {
        repos: (0..1_000)
            .map(|n| format!("example-org/service-{n}"))
            .collect(),
        logins: (0..500).map(|n| format!("author-{n}")).collect(),
        prs: Vec::new(),
        labels: (0..500).map(|n| format!("area: service {n}")).collect(),
    };
    app.update(&gic_core::session::Update::Values(std::sync::Arc::new(
        values,
    )));
    let mut times = typed_filter(&mut app, &mut term, "repo:service-9 label:serv @author-4");
    let mut timed = |app: &mut gic_tui::app::App, key: KeyEvent| {
        let start = Instant::now();
        app.handle_key(key);
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    };
    for _ in 0..10 {
        timed(&mut app, KeyEvent::from(KeyCode::Char('/')));
        for c in "label:".chars() {
            timed(&mut app, KeyEvent::from(KeyCode::Char(c)));
        }
        for _ in 0..20 {
            timed(&mut app, KeyEvent::from(KeyCode::Down));
        }
        timed(&mut app, KeyEvent::from(KeyCode::Tab));
        timed(&mut app, KeyEvent::from(KeyCode::Esc));
    }
    within_budget("filter values key to frame", times);
}

/// NEX-42: each letter typed into the `:` bar completes, ranks by a full
/// history (500 lines) and repaints within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_bar_keystroke_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let history = (0..gic_core::history::MAX_LINES)
        .map(|n| format!("pr show org/repo-{n}#{n} --section 'My PRs'"))
        .collect();
    app.update(&gic_core::session::Update::History(history));
    app.handle_key(KeyEvent::from(KeyCode::Char(':')));
    let text = "pr list --section my";
    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..20 {
        for c in text.chars() {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(KeyCode::Char(c)));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            times.push(start.elapsed());
        }
        for _ in text.chars() {
            app.handle_key(KeyEvent::from(KeyCode::Backspace));
        }
    }
    within_budget("bar key to frame", times);
}

/// Each key of `/`, `text` typed, every letter deleted again and Esc,
/// ten times over: how long each took to its frame (NEX-159).
fn typed_filter(app: &mut gic_tui::app::App, term: &mut queue::Sink, text: &str) -> Vec<Duration> {
    let mut times = Vec::new();
    let mut timed = |app: &mut gic_tui::app::App, key: KeyEvent| {
        let start = Instant::now();
        app.handle_key(key);
        draw_synced(term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    };
    for _ in 0..10 {
        timed(app, KeyEvent::from(KeyCode::Char('/')));
        for c in text.chars() {
            timed(app, KeyEvent::from(KeyCode::Char(c)));
        }
        timed(app, KeyEvent::from(KeyCode::Enter));
        timed(app, KeyEvent::from(KeyCode::Char('j')));
        timed(app, KeyEvent::from(KeyCode::Char('/')));
        for _ in text.chars() {
            timed(app, KeyEvent::from(KeyCode::Backspace));
        }
        timed(app, KeyEvent::from(KeyCode::Esc));
    }
    times
}

/// #643: 1,000 repos of two orgs whose names share their ends, cut to a
/// narrow column, in the list, `:next` and the CI board: the arrival, and
/// the first frame at another width, find each one's cut again. A ref has
/// a width for each length of its number.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn many_alike_repos_repaint_within_budget() {
    use gic_core::session::Update;
    let _serial = serial();
    let pr = |i: usize| {
        let mut pr = queue::pr(i as u64);
        let org = ["acme", "beta"][i % 2];
        pr.pr_ref.full_name = format!("{org}/platform-service-{i:03}-production-worker");
        pr.pr_ref.number = [7, 42, 512, 9_311][i % 4];
        pr
    };
    let prs: Vec<_> = (0..gic_core::session::LIST_LIMIT).map(pr).collect();
    let alike = |what: &str, app: &mut gic_tui::app::App, update: Update| {
        let (mut wide, mut narrow) = (queue::sink(200, 50), queue::sink(80, 24));
        let (mut arrivals, mut resizes) = (Vec::new(), Vec::new());
        for _ in 0..RUNS {
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut narrow, |f| app.render_linked(f)).unwrap();
            arrivals.push(start.elapsed());
            // New rows: no width is known yet.
            app.update(&update);
            draw_synced(&mut wide, |f| app.render_linked(f)).unwrap();
            let start = Instant::now();
            draw_synced(&mut narrow, |f| app.render_linked(f)).unwrap();
            resizes.push(start.elapsed());
        }
        within_budget(&format!("{what} of alike repos: arrival"), arrivals);
        within_budget(&format!("{what} of alike repos: a new width"), resizes);
    };

    let (mut app, _) = queue::app_with_full_list();
    alike("list", &mut app, queue::review_queue(prs.clone()));

    let (mut app, _) = queue::app_with_full_list();
    let mut shown = (*open_full_next(&mut app, false)).clone();
    shown.queue.rows.truncate(prs.len());
    for (row, pr) in shown.queue.rows.iter_mut().zip(&prs) {
        row.pr = pr.clone();
    }
    let next = Update::Next {
        shown: std::sync::Arc::new(shown),
        syncing: false,
        problem: None,
    };
    alike("next", &mut app, next);

    let (mut app, _) = queue::app_with_full_list();
    for c in ":ci".chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let mine = prs.into_iter().map(|pr| gic_core::ci::BoardRow {
        pr,
        ci: gic_proto::CiState::Failure,
        detail: None,
    });
    let board = gic_core::ci::CiBoard {
        mine: mine.collect(),
        mine_total: gic_core::session::LIST_LIMIT,
        ..Default::default()
    };
    let board = Update::CiBoard(std::sync::Arc::new(board));
    alike("CI board", &mut app, board);
}

/// The fewest runs a gate times. A step that happens once in a test
/// (an arrival, a tab switch, a first frame) is timed this often too.
const RUNS: usize = 20;

/// The one gate for every time in this file (NEX-402): the median and
/// one run near the slow end of the sorted `times` are within the
/// budget, and the slowest run never decides. A shared runner can stall
/// one frame: on CI one of 20 arrivals took 16.4 ms against a median of
/// 2.6 ms. The run near the end is the second slowest under 200 runs
/// (rank 19 of 20), and the p99 from 200 on (rank 397 of 400). It is
/// named by its rank (#934): the 19th of 20 is no p99, and it passes
/// with one run over the budget. The line says how many were over. A
/// real regression slows most runs and still fails; precision stays
/// with the instruction counts of `benches/frame.rs`.
fn within_budget(what: &str, mut times: Vec<Duration>) {
    let n = times.len();
    assert!(n >= RUNS, "{what}: {n} runs timed, the gate needs {RUNS}");
    times.sort();
    let at = (n * 99 / 100).min(n - 2);
    let (median, near_max, max) = (times[n / 2], times[at], times[n - 1]);
    let rank = format!("rank {} of {n}", at + 1);
    let over = times.iter().filter(|t| **t >= BUDGET).count();
    let said = format!(
        "{what}: median {median:?}, {rank} {near_max:?}, max {max:?}, \
         {over} of {n} not under {BUDGET:?}"
    );
    eprintln!("{said}");
    assert!(median < BUDGET, "the median is over the budget: {said}");
    assert!(near_max < BUDGET, "{rank} is over the budget: {said}");
}

/// `update` arrives `RUNS` times: how long each took to its frame. The
/// app takes the same answer in again in full, as it takes a new one.
fn timed_arrivals(
    app: &mut gic_tui::app::App,
    term: &mut queue::Sink,
    update: &gic_core::session::Update,
) -> Vec<Duration> {
    (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            app.update(update);
            draw_synced(term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect()
}

/// `key` opens a tab and `back` leaves it, `RUNS` times: how long each
/// `key` took to its frame. The tab shows at the end.
fn timed_switches(
    app: &mut gic_tui::app::App,
    term: &mut queue::Sink,
    key: char,
    back: char,
) -> Vec<Duration> {
    (0..RUNS)
        .map(|run| {
            if run > 0 {
                app.handle_key(KeyEvent::from(KeyCode::Char(back)));
            }
            let start = Instant::now();
            app.handle_key(KeyEvent::from(KeyCode::Char(key)));
            draw_synced(term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect()
}

/// A step that a view takes once (its first frame, its first answer,
/// each larger answer of a read in steps) plays in `RUNS` fresh views
/// (#660): a second run in the same view does less work, and one run
/// alone lets one stalled frame decide. `play` builds a view and times
/// its steps. Gives the last view and, for each step, its times over the
/// views: each step goes through its own `within_budget`.
fn timed_in_fresh_views<V, const N: usize>(
    mut play: impl FnMut() -> (V, [Duration; N]),
) -> (V, [Vec<Duration>; N]) {
    let mut steps: [Vec<Duration>; N] = std::array::from_fn(|_| Vec::with_capacity(RUNS));
    let mut view = None;
    for _ in 0..RUNS {
        // The view before goes first: never two at their limit at once.
        drop(view.take());
        let (next, times) = play();
        for (step, time) in steps.iter_mut().zip(times) {
            step.push(time);
        }
        view = Some(next);
    }
    (view.expect("RUNS is not 0"), steps)
}

/// NEX-389: `/` in a view at its limit. Each key of `text` typed and
/// deleted (`typed_filter`); then, with `text` applied, each move and
/// each arrival of `arrive`: the rows are laid out again under it. The
/// screen must show the filter and `shows`, or the gate times nothing.
fn filter_budget(
    what: &str,
    app: &mut gic_tui::app::App,
    term: &mut queue::Sink,
    (text, shows): (&str, &str),
    arrive: &gic_core::session::Update,
) {
    within_budget(
        &format!("{what}: filter keys"),
        typed_filter(app, term, text),
    );
    // `typed_filter` leaves a longer text applied: clear it, apply `text`.
    app.handle_key(KeyEvent::from(KeyCode::Esc));
    app.handle_key(KeyEvent::from(KeyCode::Char('/')));
    for c in text.chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(
        screen.contains(&format!("/{text} (")) && screen.contains(shows),
        "{screen}"
    );
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::PageDown,
        KeyCode::Char('g'),
    ];
    let moves: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget(&format!("{what}: moves under the filter"), moves);
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            app.update(arrive);
            draw_synced(term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget(&format!("{what}: arrival under the filter"), arrivals);
}

/// The full list, with each row its own author (`author-1` is a part of
/// `author-10`, so each facet's word keeps several rows) and three of 300
/// labels: the most facets a list can have.
fn app_with_many_facets() -> (gic_tui::app::App, queue::Sink) {
    use gic_core::cache::Label;
    let (mut app, mut term) = queue::app_with_full_list();
    let rows: Vec<_> = (0..gic_core::session::LIST_LIMIT as u64)
        .map(|i| {
            let mut p = queue::pr(i);
            p.author_login = Some(format!("author-{i}"));
            p.labels = [
                format!("label-{}", i % 300),
                format!("area/{}", i % 7),
                "good first issue".to_owned(),
            ]
            .into_iter()
            .map(|name| Label {
                name,
                color: "000000".into(),
            })
            .collect();
            p
        })
        .collect();
    app.update(&gic_core::session::Update::Section(
        gic_core::cache::SectionView {
            key: gic_core::session::Section::review_queue().key,
            sync: None,
            prs: rows,
        },
    ));
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    (app, term)
}

/// NEX-159: `f` at the list limit. Opening it counts the facets of 1,000
/// rows; each letter typed finds in them; a choice filters the list.
/// NEX-399: it counts every field of `/` (the fixture holds each CI,
/// review, kind and draft state), and a move in it, or a state value
/// chosen, repaints too. Each repaints within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_facet_popup_at_the_list_limit_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = app_with_many_facets();
    let mut times: Vec<Duration> = Vec::new();
    let mut timed = |app: &mut gic_tui::app::App, key: KeyEvent| {
        let start = Instant::now();
        app.handle_key(key);
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    };
    for _ in 0..10 {
        timed(&mut app, KeyEvent::from(KeyCode::Char('f')));
        for c in "author-1".chars() {
            timed(&mut app, KeyEvent::from(KeyCode::Char(c)));
        }
        // Adds `author:author-1`, then takes it out again.
        timed(&mut app, KeyEvent::from(KeyCode::Enter));
        timed(&mut app, KeyEvent::from(KeyCode::Char('f')));
        for c in "author-1".chars() {
            timed(&mut app, KeyEvent::from(KeyCode::Char(c)));
        }
        timed(&mut app, KeyEvent::from(KeyCode::Enter));
        timed(&mut app, KeyEvent::from(KeyCode::Char('f')));
        for key in [KeyCode::PageDown, KeyCode::PageDown, KeyCode::Down] {
            timed(&mut app, KeyEvent::from(key));
        }
        for key in [KeyCode::PageUp, KeyCode::Up] {
            timed(&mut app, KeyEvent::from(key));
        }
        timed(&mut app, KeyEvent::from(KeyCode::Esc));
        // Adds `ci:unknown`, then takes it out again.
        for _ in 0..2 {
            timed(&mut app, KeyEvent::from(KeyCode::Char('f')));
            for c in "ci:unknown".chars() {
                timed(&mut app, KeyEvent::from(KeyCode::Char(c)));
            }
            timed(&mut app, KeyEvent::from(KeyCode::Enter));
        }
    }
    within_budget("facet key to frame", times);
    // The picker counted the state fields: `ci:unknown` was there to add.
    app.handle_key(KeyEvent::from(KeyCode::Char('f')));
    for c in "ci:unknown".chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(screen.contains("[ci:unknown]"), "{screen}");
}

/// NEX-159: `s` at the list limit: each order sorts 1,000 rows in memory,
/// and each key repaints within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn sorting_the_list_at_its_limit_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = app_with_many_facets();
    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..10 {
        // Each order, then "reverse".
        for at in 0..=gic_core::sort::By::ALL.len() {
            for key in std::iter::once(KeyCode::Char('s'))
                .chain(std::iter::repeat_n(KeyCode::Char('j'), at))
                .chain(std::iter::once(KeyCode::Enter))
            {
                let start = Instant::now();
                app.handle_key(KeyEvent::from(key));
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                times.push(start.elapsed());
            }
            // Keys on a sorted list.
            for key in [KeyCode::Char('G'), KeyCode::Char('g')] {
                let start = Instant::now();
                app.handle_key(KeyEvent::from(key));
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                times.push(start.elapsed());
            }
        }
    }
    within_budget("sort key to frame", times);
}

/// NEX-29: with a 5,000-line diff open, a scroll or a jump repaints within
/// the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_large_diff_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::{FileDiff, FileStatus, PrDiff};
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    // 50 files of 100 lines each: 5,000 lines. Two in three are a
    // removed and an added line changed in place: the worst case for
    // word-level changes (NEX-47), which are found when the diff arrives.
    let lines: Vec<String> = (0..100)
        .map(|i| match i % 3 {
            0 => format!("     let value_{i} = compute(input, {i}); // a line of ordinary width"),
            1 => format!("-    let value_{i} = compute(input, {i}); // a line of ordinary width"),
            _ => {
                format!("+    let value_{i} = compute(input, {i} + 1); // a line of ordinary width")
            }
        })
        .collect();
    let (old, new) = (
        lines.iter().filter(|l| !l.starts_with('+')).count(),
        lines.iter().filter(|l| !l.starts_with('-')).count(),
    );
    let patch = format!("@@ -1,{old} +1,{new} @@\n{}", lines.join("\n"));
    let files = (0..50)
        .map(|i| FileDiff {
            path: format!("src/module_{i}/file.rs"),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 33,
            deletions: 33,
            patch: Some(patch.clone()),
            blob_oid: None,
        })
        .collect();
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    let id = queue::pr(0).id;
    // Parsing and word-level changes run once, in the session's worker
    // (NEX-109); the view only takes the rows in.
    let rows = std::sync::Arc::new(gic_core::diff::rows::DiffRows::new(PrDiff {
        head_oid: "a".repeat(40),
        base_oid: "b".repeat(40),
        base_ref: None,
        files,
        files_total: 50,
        fetched_at_ms: 0,
        blob_oids_known: true,
    }));
    let arrival = gic_core::session::Update::Diff {
        id,
        diff: rows,
        current: true,
    };
    within_budget(
        "diff taken in on arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    // Syntax colour for every line (NEX-72), as the session sends it:
    // taking it in fits the budget too. The worker's own time is not on
    // this thread.
    let text: String = lines
        .iter()
        .filter(|l| !l.starts_with('-'))
        .map(|l| format!("{}\n", &l[1..]))
        .collect();
    let hunks = gic_core::diff::parse_patch(&patch).unwrap();
    let colours = gic_core::syntax::colour_file("file.rs", &hunks, Some(&text))
        .unwrap()
        .unwrap();
    let painted = gic_core::session::Update::Colours {
        id: queue::pr(0).id,
        head_oid: "a".repeat(40),
        files: (0..50)
            .map(|i| (format!("src/module_{i}/file.rs"), colours.clone()))
            .collect(),
    };
    within_budget(
        "syntax colour taken in",
        timed_arrivals(&mut app, &mut term, &painted),
    );
    // The diff is on screen, not "Loading": the timing measures real rows.
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    assert!(check.backend().to_string().contains("src/module_0/file.rs"));
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('}'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("diff key to frame", times);
}

/// The line cursor on a diff of 80,000 lines, with a range from its first
/// line to the last of a large file: each key, and the frame it draws. The
/// range's other end is far off the screen.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_line_cursor_on_a_large_diff_repaints_within_budget() {
    use gic_core::diff::{FileDiff, FileStatus, PrDiff};
    use gic_core::session::Update;
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let lines: Vec<String> = (0..40_000)
        .map(|i| match i % 3 {
            0 => format!("     let value_{i} = compute(input, {i}); // a line of ordinary width"),
            1 => format!("-    let value_{i} = compute(input, {i}); // a line of ordinary width"),
            _ => format!("+    let value_{i} = compute(input, {i} + 1); // a line of some width"),
        })
        .collect();
    let patch = format!("@@ -1,26667 +1,26667 @@\n{}", lines.join("\n"));
    let files = (0..2)
        .map(|i| FileDiff {
            path: format!("src/module_{i}/file.rs"),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 13_333,
            deletions: 13_333,
            patch: Some(patch.clone()),
            blob_oid: None,
        })
        .collect();
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    app.update(&Update::Diff {
        id: queue::pr(0).id,
        diff: std::sync::Arc::new(gic_core::diff::rows::DiffRows::new(PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files,
            files_total: 2,
            fetched_at_ms: 0,
            blob_oids_known: true,
        })),
        current: true,
    });
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    // The end of the diff, then up: the range's start goes far below.
    for c in ['J', 'G', 'K', 'K'] {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    }
    for _ in 0..2_000 {
        app.handle_key(KeyEvent::from(KeyCode::Char('K')));
    }
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    for (what, key) in [("K", 'K'), ("J", 'J'), ("j", 'j')] {
        let times = (0..RUNS)
            .map(|_| {
                let start = Instant::now();
                app.handle_key(KeyEvent::from(KeyCode::Char(key)));
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                start.elapsed()
            })
            .collect();
        within_budget(&format!("the line cursor, {what}"), times);
    }
}

/// The card under a line (NEX-234 part 2), full and with the longest
/// text, on a diff of 80,000 lines: opening it, its answer and the key
/// that closes it.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_line_card_on_a_large_diff_repaints_within_budget() {
    use gic_core::diff::{FileDiff, FileStatus, PrDiff};
    use gic_core::landed::{Placement, PrLink, Release, RevertLink};
    use gic_core::session::Update;
    use gic_core::xray::line::{
        Ask, BlameCommit, Blamed, CommitPr, CommitPrs, Origin, Part, Stands, StandsOf, Thread,
        Threads,
    };
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let lines: Vec<String> = (0..100)
        .map(|i| match i % 3 {
            0 => format!("     let value_{i} = compute(input, {i}); // a line of ordinary width"),
            1 => format!("-    let value_{i} = compute(input, {i}); // a line of ordinary width"),
            _ => format!("+    let value_{i} = compute(input, {i} + 1); // a line of some width"),
        })
        .collect();
    let patch = format!("@@ -1,67 +1,67 @@\n{}", lines.join("\n"));
    let files = (0..800)
        .map(|i| FileDiff {
            path: format!("src/module_{i}/file.rs"),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 33,
            deletions: 33,
            patch: Some(patch.clone()),
            blob_oid: None,
        })
        .collect();
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    let id = queue::pr(0).id;
    app.update(&Update::Diff {
        id: id.clone(),
        diff: std::sync::Arc::new(gic_core::diff::rows::DiffRows::new(PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files,
            files_total: 800,
            fetched_at_ms: 0,
            blob_oids_known: true,
        })),
        current: true,
    });
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    // As core sends them: a title of GitHub's 256 characters, a thread's
    // words cut to 200, and text that must be measured.
    let long = "ſchöne 日本語 words ".repeat(16);
    let cut: String = long.chars().take(200).collect();
    let ask = Ask {
        id,
        head: "a".repeat(40),
        base: "b".repeat(40),
        path: "src/module_0/file.rs".into(),
        line: 1,
    };
    let thread = Thread {
        author: Some("lena".into()),
        author_kind: gic_proto::AuthorKind::User,
        text: Some(cut),
        hidden: false,
        resolved: false,
    };
    let commit = BlameCommit {
        oid: "c".repeat(40),
        headline: long.clone(),
        author: Some(long.clone()),
        committed_at_ms: 1,
    };
    let full = Origin {
        base: Part::Known("d".repeat(40), 1),
        blamed: Part::Known(Blamed::Commit(commit), 1),
        prs: Part::Known(
            CommitPrs {
                prs: vec![CommitPr {
                    number: 4311,
                    title: Some(long.clone()),
                    author: Some("jo".into()),
                    author_kind: gic_proto::AuthorKind::User,
                    merged: true,
                    merged_at_ms: Some(1),
                    merge_oid: None,
                }],
                more: false,
            },
            2,
        ),
        threads: Part::Known(
            Threads {
                on_path: vec![thread; 100],
                read: 100,
                total: 400,
            },
            3,
        ),
        stands: Some((
            StandsOf::Pr(4311),
            Stands {
                placement: Placement::Release(Release::Tag {
                    name: long,
                    prerelease: true,
                }),
                reverted_by: RevertLink::Commit {
                    oid: "e".repeat(40),
                    pr: PrLink::Pr(4400),
                },
                releases_at_ms: Some(4),
            },
        )),
        ..Origin::new(ask)
    };
    let full = Update::LineOrigin(std::sync::Arc::new(full));
    let (mut opens, mut answers, mut closes) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..4 * RUNS {
        // The first line of the first file, then of a place far down.
        app.handle_key(KeyEvent::from(KeyCode::Char('g')));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        let start = Instant::now();
        app.handle_key(KeyEvent::from(KeyCode::Char('p')));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        opens.push(start.elapsed());
        let start = Instant::now();
        app.update(&full);
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        answers.push(start.elapsed());
        if i + 1 == 4 * RUNS {
            break;
        }
        let key = [KeyCode::Char('j'), KeyCode::Char('G'), KeyCode::Esc][i % 3];
        let start = Instant::now();
        app.handle_key(KeyEvent::from(key));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        closes.push(start.elapsed());
    }
    // The card is on screen, full: the timing measures real rows.
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(
        screen.contains("#4311") && screen.contains("and 97 more"),
        "{screen}"
    );
    within_budget("line card, opened", opens);
    within_budget("line card, its answer", answers);
    within_budget("line card, a key that closes it", closes);
}

/// NEX-296: `/` in a diff of 80,000 lines, 1 in 50 holding the match and
/// 1 in 20 not ASCII. Each key while typing and the answer's arrival fit
/// a frame: the search runs in the session's worker, timed apart here.
/// Then keys on the filtered diff, and Esc back to every file.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_search_in_a_diff_of_80000_lines_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::rows::DiffRows;
    use gic_core::diff::{FileDiff, FileStatus, PrDiff};
    use gic_core::session::{Command, Update};
    let (mut app, mut term, mut rx) = queue::app_with_full_list_and_commands();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    // 80 files of 10 hunks of 100 lines: context, removed and added in
    // turn, of varied length.
    let line = |f: usize, h: usize, i: usize| {
        let n = (f * 10 + h) * 100 + i;
        let code = if n % 50 == 7 {
            format!("let guard_{n} = self.lock.lock(); // Guard it")
        } else if n % 20 == 3 {
            format!("let größe_{n} = maß({n}); // ✓ {}", "ü".repeat(n % 9))
        } else {
            format!(
                "let value_{n} = compute(input, {n});{}",
                " // note".repeat(n % 7)
            )
        };
        let sign = [' ', '-', '+'][i % 3];
        format!("{sign}    {code}")
    };
    let files: Vec<FileDiff> = (0..80)
        .map(|f| {
            let hunks: String = (0..10)
                .map(|h| {
                    let lines: Vec<String> = (0..100).map(|i| line(f, h, i)).collect();
                    let old = lines.iter().filter(|l| !l.starts_with('+')).count();
                    let new = lines.iter().filter(|l| !l.starts_with('-')).count();
                    let at = h * 200 + 1;
                    format!(
                        "@@ -{at},{old} +{at},{new} @@ fn part_{h}\n{}\n",
                        lines.join("\n")
                    )
                })
                .collect();
            FileDiff {
                path: format!("src/module_{f}/file.rs"),
                previous_path: None,
                status: FileStatus::Modified,
                additions: 330,
                deletions: 330,
                patch: Some(hunks.trim_end().to_owned()),
                blob_oid: None,
            }
        })
        .collect();
    let rows = std::sync::Arc::new(DiffRows::new(PrDiff {
        head_oid: "a".repeat(40),
        base_oid: "b".repeat(40),
        base_ref: None,
        files_total: files.len() as u64,
        files,
        fetched_at_ms: 0,
        blob_oids_known: true,
    }));
    let lines = rows
        .rows
        .iter()
        .filter(|r| matches!(r, gic_core::diff::rows::Row::Line(_)))
        .count();
    assert_eq!(lines, 80_000);
    app.update(&Update::Diff {
        id: queue::pr(0).id,
        diff: rows,
        current: true,
    });
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    while rx.try_recv().is_ok() {}
    let mut times = Vec::new();
    // A key, its frame and what the loop sends after it, as the main
    // loop runs them.
    fn step(
        app: &mut gic_tui::app::App,
        term: &mut queue::Sink,
        times: &mut Vec<Duration>,
        key: KeyEvent,
    ) {
        let start = Instant::now();
        app.handle_key(key);
        draw_synced(term, |f| app.render_linked(f)).unwrap();
        app.ask_prefetch();
        times.push(start.elapsed());
    }
    let mut worker = Vec::new();
    for round in 0..10 {
        step(
            &mut app,
            &mut term,
            &mut times,
            KeyEvent::from(KeyCode::Char('/')),
        );
        for c in "guard".chars() {
            step(
                &mut app,
                &mut term,
                &mut times,
                KeyEvent::from(KeyCode::Char(c)),
            );
        }
        step(
            &mut app,
            &mut term,
            &mut times,
            KeyEvent::from(KeyCode::Enter),
        );
        // The newest search, answered as the session answers it.
        let asked = std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|c| match c {
                Command::DiffSearch {
                    seq,
                    rows,
                    threads,
                    query,
                } => Some((seq, rows, threads, query)),
                _ => None,
            })
            .last()
            .expect("the diff asks for a search");
        let (seq, rows, threads, query) = asked;
        assert_eq!(query, "guard");
        let start = Instant::now();
        let found = gic_core::diff::find::search(&rows, &threads, &query);
        worker.push(start.elapsed());
        if round == 0 {
            assert_eq!(found.matches, 1_600 + 1_600, "guard and Guard on each line");
        }
        let update = Update::DiffSearched {
            seq,
            found: Ok(std::sync::Arc::new(found)),
        };
        let start = Instant::now();
        app.update(&update);
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
        if round == 0 {
            let mut check =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
            check.draw(|f| app.render(f)).unwrap();
            let screen = check.backend().to_string();
            assert!(
                screen.contains("3200 matches in 800 of 800 hunks, 80 of 80 files"),
                "{screen}"
            );
        }
        for i in 0..30 {
            let keys = [
                KeyCode::Char('j'),
                KeyCode::Char(']'),
                KeyCode::PageDown,
                KeyCode::Char('}'),
                KeyCode::Char('G'),
                KeyCode::Char('g'),
            ];
            step(
                &mut app,
                &mut term,
                &mut times,
                KeyEvent::from(keys[i % keys.len()]),
            );
        }
        step(
            &mut app,
            &mut term,
            &mut times,
            KeyEvent::from(KeyCode::Esc),
        );
    }
    worker.sort();
    eprintln!(
        "search of 80,000 lines in the worker: median {:?}, max {:?}",
        worker[worker.len() / 2],
        worker[worker.len() - 1]
    );
    within_budget("diff search key to frame", times);
}

/// The diff of `queue::app_with_every_thread`'s PR: thread t on line
/// 10 + t of its own file.
fn every_thread_diff() -> std::sync::Arc<gic_core::diff::rows::DiffRows> {
    use gic_core::diff::{FileDiff, FileStatus, PrDiff};
    // Every thread's line, and 10 more.
    let n = queue::EVERY_THREAD + 20;
    let lines: Vec<String> = (1..=n)
        .map(|i| format!(" let value_{i} = compute(input, {i}); // a line of ordinary width"))
        .collect();
    let patch = format!("@@ -1,{n} +1,{n} @@\n{}", lines.join("\n"));
    let files = (0..queue::EVERY_THREAD)
        .map(|t| FileDiff {
            path: format!("src/module_{}/file_{t}.rs", t % 7),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 0,
            deletions: 0,
            patch: Some(patch.clone()),
            blob_oid: None,
        })
        .collect();
    std::sync::Arc::new(gic_core::diff::rows::DiffRows::new(PrDiff {
        head_oid: "a".repeat(40),
        base_oid: "b".repeat(40),
        base_ref: None,
        files,
        files_total: queue::EVERY_THREAD,
        fetched_at_ms: 0,
        blob_oids_known: true,
    }))
}

/// NEX-231 (as NEX-146): a thread whose first comment is one 4 MiB line.
/// Its folded row in the diff shows the start of that line; each frame
/// measures only what the row shows.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_diff_thread_with_a_huge_first_line_repaints_within_budget() {
    let _serial = serial();
    let long = format!("✓{}", "x".repeat(4 * 1024 * 1024));
    let (mut app, mut term) = queue::app_with_every_thread_first(&long);
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    app.update(&gic_core::session::Update::Diff {
        id: queue::pr(0).id,
        diff: every_thread_diff(),
        current: true,
    });
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    // The first thread's row is on screen, with the start of its text.
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    assert!(check.backend().to_string().contains("✓xxxx"));
    let keys = [KeyCode::Char('j'), KeyCode::Char('k')];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("diff thread with a huge first line", times);
}

/// NEX-205: the diff of a PR at the PR view's limit (`EVERY_THREAD`
/// threads of 50 comments, one per file) shows each thread under its line. The diff's
/// arrival, `n`, Enter (unfolding 50 comments), scrolls and jumps each
/// repaint within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_diff_with_every_thread_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_every_thread();
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    let arrival = gic_core::session::Update::Diff {
        id: queue::pr(0).id,
        diff: every_thread_diff(),
        current: true,
    };
    within_budget(
        "diff with threads taken in and drawn",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    // The threads are on screen, under their lines.
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    app.handle_key(KeyEvent::from(KeyCode::Char('n')));
    check.draw(|f| app.render(f)).unwrap();
    assert!(check.backend().to_string().contains("reviewer0"));
    let keys = [
        KeyCode::Char('n'),
        KeyCode::Enter,
        KeyCode::Char('j'),
        KeyCode::Char('n'),
        KeyCode::Enter,
        KeyCode::PageDown,
        KeyCode::Char('N'),
        KeyCode::Enter,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("diff with threads key to frame", times);
    // NEX-301: `b` unfolds every thread's text, and folds it. Keys while
    // it shows; `w` and `s` build the rows again.
    let keys = [
        KeyCode::Char('b'),
        KeyCode::Char('j'),
        KeyCode::Char('w'),
        KeyCode::Char('s'),
        KeyCode::Char('n'),
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..210)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("diff with all thread text, key to frame", times);
    app.handle_key(KeyEvent::from(KeyCode::Char('b')));
    check.draw(|f| app.render(f)).unwrap();
    assert!(
        check.backend().to_string().contains("the text of 150"),
        "{}",
        check.backend()
    );
}

/// #657: `b` in the diff of a PR at the PR view's limit when each of its
/// 7,500 comments is 2,200 characters long (16 MB of text). The threads
/// near the screen wrap in the key's frame; the others wrap in the
/// frames after it, a share in each. The first `b`, each of those
/// frames, a new width, and the keys once all the text shows fit one
/// frame each. A view takes its first `b` once: each run is a fresh
/// view. Before, the first `b` or a new width wrapped all of it in one
/// frame: 128 ms.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_first_b_on_long_thread_text_repaints_within_budget() {
    let _serial = serial();
    let lines =
        "This needs a lock around the refresh, or two requests race when the token expires. ";
    let more = format!("\n\n{}", lines.repeat(6)).repeat(4);
    assert!((2_000..2_400).contains(&more.len()), "{}", more.len());
    let diff = every_thread_diff();
    // A frame that is due now: the view asks for it while text waits.
    let due = |app: &gic_tui::app::App| app.next_frame_ms().is_some_and(|at| at <= queue::NOW);
    let (mut first, mut rest, mut frames_of) = (Vec::new(), Vec::new(), Vec::new());
    let mut view = None;
    for _ in 0..RUNS {
        drop(view.take());
        let (mut app, mut term) = queue::app_with_every_thread_longer(&more);
        app.handle_key(KeyEvent::from(KeyCode::Char('d')));
        app.update(&gic_core::session::Update::Diff {
            id: queue::pr(0).id,
            diff: std::sync::Arc::clone(&diff),
            current: true,
        });
        app.handle_key(KeyEvent::from(KeyCode::Char('n')));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        assert!(!due(&app), "nothing waits before the key");
        let start = Instant::now();
        app.handle_key(KeyEvent::from(KeyCode::Char('b')));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        first.push(start.elapsed());
        let mut frames = 0;
        while due(&app) {
            let start = Instant::now();
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            rest.push(start.elapsed());
            frames += 1;
            assert!(frames < 1_000, "the text never ends wrapping");
        }
        frames_of.push(frames);
        view = Some((app, term));
    }
    let (mut app, mut term) = view.expect("RUNS is not 0");
    within_budget("diff with long thread text: the first b", first);
    within_budget(
        "diff with long thread text: a frame while the rest wraps",
        rest,
    );
    // The text is more than one frame's share in each view.
    eprintln!("diff with long thread text: frames until all text wrapped: {frames_of:?}");
    assert!(frames_of.iter().all(|n| *n > 10), "{frames_of:?}");
    // All of it shows: the last comment of the last thread is at the end.
    let screen = |app: &gic_tui::app::App| {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        t.draw(|f| app.render(f)).unwrap();
        t.backend().to_string()
    };
    app.handle_key(KeyEvent::from(KeyCode::Char('G')));
    let shown = screen(&app);
    assert!(shown.contains("Comment 49 on thread 149"), "{shown}");
    assert!(shown.contains("the token expires."), "{shown}");
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('n'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('N'),
        KeyCode::PageUp,
        KeyCode::Char('g'),
        KeyCode::Char('w'),
        KeyCode::Char('s'),
        KeyCode::Char('b'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("diff with long thread text: key to frame", times);
    assert!(!due(&app), "the kept lines show at once");
    // A new width wraps every thread again: 20 frames, each a column
    // narrower than the one before. Each is as the first `b`: a thread
    // keeps its lines for one width only.
    let widths: Vec<Duration> = (0..RUNS)
        .map(|run| {
            let width = 199 - u16::try_from(run).unwrap();
            let mut narrow = queue::sink(width, 50);
            let start = Instant::now();
            draw_synced(&mut narrow, |f| app.render_linked(f)).unwrap();
            let took = start.elapsed();
            assert!(due(&app), "the text waits again at {width} columns");
            took
        })
        .collect();
    within_budget("diff with long thread text: a new width", widths);
}

/// #744: one thread at GitHub's limit: 50 comments of 65 KB of prose with
/// some accents (3.2 MB). Its text wraps over several frames, comment by
/// comment. In a fresh view, `b` with the thread on screen and the frames
/// after it; in another, Enter on the thread, then the keys that page
/// through its text to its end, with the frames that wrap the rest
/// between them. Each fits one frame. Before, `b` or Enter wrapped all
/// of it in one frame: 60 ms.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_thread_at_the_limit_unfolds_within_budget() {
    let _serial = serial();
    let words = "The refresh needs a lock für Größe, and a naïve retry does not help. ";
    let paragraph = format!("\n\n{}", words.repeat(13));
    let mut more = String::new();
    while more.len() + paragraph.len() < 65_536 - 200 {
        more.push_str(&paragraph);
    }
    assert!((64_000..65_336).contains(&more.len()), "{}", more.len());
    let diff = every_thread_diff();
    // A frame that is due now: the view asks for it while text waits.
    let due = |app: &gic_tui::app::App| app.next_frame_ms().is_some_and(|at| at <= queue::NOW);
    let screen = |app: &gic_tui::app::App| {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        t.draw(|f| app.render(f)).unwrap();
        t.backend().to_string()
    };
    // The diff with the thread chosen, on screen.
    let open = || {
        let (mut app, mut term) = queue::app_with_one_long_thread(&more);
        app.handle_key(KeyEvent::from(KeyCode::Char('d')));
        app.update(&gic_core::session::Update::Diff {
            id: queue::pr(0).id,
            diff: std::sync::Arc::clone(&diff),
            current: true,
        });
        app.handle_key(KeyEvent::from(KeyCode::Char('n')));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        assert!(!due(&app), "nothing waits before the key");
        (app, term)
    };
    let timed = |app: &mut gic_tui::app::App, term: &mut queue::Sink, key: KeyCode| {
        let start = Instant::now();
        app.handle_key(KeyEvent::from(key));
        draw_synced(term, |f| app.render_linked(f)).unwrap();
        start.elapsed()
    };
    let (mut frames, mut pages) = (Vec::new(), Vec::new());
    let ((app, _term), [b, enter]) = timed_in_fresh_views(|| {
        let b = {
            let (mut app, mut term) = open();
            let b = timed(&mut app, &mut term, KeyCode::Char('b'));
            let mut n = 0;
            while due(&app) {
                let start = Instant::now();
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                frames.push(start.elapsed());
                n += 1;
                assert!(n < 1_000, "the text never ends wrapping");
            }
            b
        };
        let (mut app, mut term) = open();
        let enter = timed(&mut app, &mut term, KeyCode::Enter);
        // Page to the line under the thread; a frame that is due comes
        // between two keys.
        let (mut last, mut n) = (false, 0);
        loop {
            pages.push(timed(&mut app, &mut term, KeyCode::PageDown));
            if due(&app) {
                let start = Instant::now();
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                frames.push(start.elapsed());
            } else {
                let shown = screen(&app);
                last |= shown.contains("Comment 49 on thread 0");
                if shown.contains("value_11 = compute") {
                    break;
                }
            }
            n += 1;
            assert!(n < 2_000, "the thread's end never comes");
        }
        assert!(last, "the last comment showed");
        ((app, term), [b, enter])
    });
    assert!(!due(&app), "all of the text wrapped");
    eprintln!(
        "thread at the limit: {} frames while it wrapped, {} pages",
        frames.len(),
        pages.len()
    );
    within_budget("thread at the limit: b", b);
    within_budget("thread at the limit: Enter", enter);
    within_budget("thread at the limit: a frame while it wraps", frames);
    within_budget("thread at the limit: a page through it", pages);
}

/// NEX-109: a 20,000-line diff (100 files of 100 changed line pairs,
/// about 640 KB, a size GitHub's `pulls/{n}/files` returns) arrives, then
/// a key: both fit one frame. Building its rows takes longer than a frame,
/// so the session's worker does it; the UI loop only swaps them in.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_big_diff_arrives_and_a_key_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::rows::DiffRows;
    use gic_core::diff::{FileDiff, FileStatus, PrDiff};
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    let lines: Vec<String> = (0..100)
        .flat_map(|i| {
            [
                format!("-    let value_{i} = compute(input, {i}); // a line of ordinary width"),
                format!(
                    "+    let value_{i} = compute(input, {i} + 1); // a line of ordinary width"
                ),
            ]
        })
        .collect();
    let patch = format!("@@ -1,100 +1,100 @@\n{}", lines.join("\n"));
    let diff = |n: usize| PrDiff {
        head_oid: format!("{n:040}"),
        base_oid: "b".repeat(40),
        base_ref: None,
        files: (0..100)
            .map(|i| FileDiff {
                path: format!("src/module_{i}/file.rs"),
                previous_path: None,
                status: FileStatus::Modified,
                additions: 100,
                deletions: 100,
                patch: Some(patch.clone()),
                blob_oid: None,
            })
            .collect(),
        files_total: 100,
        fetched_at_ms: 0,
        blob_oids_known: true,
    };
    let mut times = Vec::new();
    for n in 0..20 {
        let start = Instant::now();
        let rows = std::sync::Arc::new(DiffRows::new(diff(n)));
        let worker = start.elapsed();
        if n == 0 {
            let lines = rows.rows.len();
            eprintln!("big diff: {lines} rows, built by the worker in {worker:?}");
        }
        let start = Instant::now();
        app.update(&gic_core::session::Update::Diff {
            id: queue::pr(0).id,
            diff: rows,
            current: true,
        });
        app.handle_key(KeyEvent::from(KeyCode::Char('j')));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    }
    // The diff is on screen, not "Loading".
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(screen.contains("100 files"), "{screen}");
    within_budget("big diff arrival, key and frame", times);
}

/// NEX-156: the file tree at GitHub's limit, 3,000 files in nested
/// folders, some generated, with the Viewed marks of every file. The
/// diff and the marks arrive, then `}` and `n` move through the tree:
/// each fits one frame.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_file_tree_at_its_limit_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::rows::DiffRows;
    use gic_core::diff::{FileDiff, FileStatus, PrDiff, Viewed, ViewedFiles};
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    let path = |i: usize| match i % 10 {
        0 => format!("crates/c{}/Cargo.lock", i / 10),
        _ => format!("crates/c{}/src/m{}/f{i}.rs", i / 100, i / 10),
    };
    let files: Vec<FileDiff> = (0..3_000)
        .map(|i| FileDiff {
            path: path(i),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 3,
            deletions: 1,
            patch: Some("@@ -1,2 +1,4 @@\n a\n-b\n+c\n+d\n+e".into()),
            blob_oid: None,
        })
        .collect();
    let head = "e".repeat(40);
    let diff = PrDiff {
        head_oid: head.clone(),
        base_oid: "b".repeat(40),
        base_ref: None,
        files_total: 3_000,
        files,
        fetched_at_ms: 0,
        blob_oids_known: true,
    };
    let viewed = ViewedFiles {
        head_oid: head,
        files: (0..3_000)
            .map(|i| {
                let v = if i % 7 == 0 {
                    Viewed::Unviewed
                } else {
                    Viewed::Viewed
                };
                (path(i), v)
            })
            .collect(),
        complete: true,
        fetched_at_ms: 0,
    };
    let start = Instant::now();
    let rows = std::sync::Arc::new(DiffRows::new(diff));
    eprintln!("tree: built by the worker in {:?}", start.elapsed());
    let id = queue::pr(0).id;
    let diff = gic_core::session::Update::Diff {
        id: id.clone(),
        diff: rows,
        current: true,
    };
    let viewed = gic_core::session::Update::Viewed {
        id,
        viewed: std::sync::Arc::new(viewed),
    };
    let arrivals = (0..RUNS)
        .map(|run| {
            if run > 0 {
                // `t` hides the files pane again: each run opens it.
                app.handle_key(KeyEvent::from(KeyCode::Char('t')));
            }
            let start = Instant::now();
            app.update(&diff);
            app.update(&viewed);
            app.handle_key(KeyEvent::from(KeyCode::Char('t')));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("tree: diff and marks arrive, t, frame", arrivals);
    let mut times = Vec::new();
    for i in 0..200 {
        let key = if i % 2 == 0 { '}' } else { 'n' };
        let start = Instant::now();
        app.handle_key(KeyEvent::from(KeyCode::Char(key)));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    }
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    // NEX-258: from 140 columns the files pane holds the Viewed count.
    assert!(screen.contains("FILES 3000 · 2571 viewed"), "{screen}");
    assert!(screen.contains("Cargo.lock"), "{screen}");
    within_budget("tree key to frame", times);
}

/// A diff of `files` arrives, then `keys` one by one: the arrival and
/// each key fit one frame. Returns the screen at the end.
fn diff_budget(
    what: &str,
    files: Vec<gic_core::diff::FileDiff>,
    first: &[KeyEvent],
    keys: &[KeyEvent],
) -> String {
    use gic_core::diff::PrDiff;
    use gic_core::diff::rows::DiffRows;
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    let rows = std::sync::Arc::new(DiffRows::new(PrDiff {
        head_oid: "a".repeat(40),
        base_oid: "b".repeat(40),
        base_ref: None,
        files_total: files.len() as u64,
        files,
        fetched_at_ms: 0,
        blob_oids_known: true,
    }));
    let arrival = gic_core::session::Update::Diff {
        id: queue::pr(0).id,
        diff: rows,
        current: true,
    };
    within_budget(
        &format!("{what}: arrival"),
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    for key in first {
        app.handle_key(*key);
    }
    let times = (0..300)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(keys[i % keys.len()]);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget(what, times);
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    check.backend().to_string()
}

/// NEX-300: a diff at the cap of moves, 10,000 lines moved in blocks of
/// 10 with an edit after each, so every block has a head. The rows with
/// their moves are built off the UI loop; also when every line is the
/// same, which no anchor matches.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_diff_of_moved_code_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::rows::DiffRows;
    use gic_core::diff::{FileDiff, FileStatus, PrDiff, moves};
    let n = moves::MAX_CHANGED / 2;
    let files = |same: bool| -> Vec<FileDiff> {
        [('-', "src/old.rs"), ('+', "src/new.rs")]
            .into_iter()
            .map(|(sign, path)| {
                let lines: Vec<String> = (0..n)
                    // The old file holds the blocks the other way round:
                    // else they are one move.
                    .map(|i| match sign {
                        '-' => (n - 1 - i) / 11 * 11 + i % 11,
                        _ => i,
                    })
                    .map(|i| match (same, i % 11) {
                        (true, _) => format!("{sign}}}"),
                        // The edit: not the same text on the two sides.
                        (_, 10) => format!("{sign}    edited_{i} ({sign});"),
                        _ => format!("{sign}    let value_{i} = compute(first, second, {i});"),
                    })
                    .collect();
                let (head, adds) = if sign == '+' {
                    (format!("@@ -0,0 +1,{n} @@"), n as u64)
                } else {
                    (format!("@@ -1,{n} +0,0 @@"), 0)
                };
                FileDiff {
                    path: path.into(),
                    previous_path: None,
                    status: FileStatus::Modified,
                    additions: adds,
                    deletions: n as u64 - adds,
                    patch: Some(format!("{head}\n{}", lines.join("\n"))),
                    blob_oid: None,
                }
            })
            .collect()
    };
    for same in [false, true] {
        let start = Instant::now();
        let rows = DiffRows::new(PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files: files(same),
            files_total: 2,
            fetched_at_ms: 0,
            blob_oids_known: true,
        });
        let built = start.elapsed();
        let found = rows.moves.list.len();
        eprintln!("moves: {} changed lines in {built:?}, {found} moves", 2 * n);
        assert_eq!(rows.moves.checked, moves::Checked::All);
        assert_eq!(found > 900, !same);
        // Coarse: the worker's build, on a machine that does other work.
        assert!(built.as_millis() < 1000, "{built:?}");
    }
    let key = |c| KeyEvent::from(KeyCode::Char(c));
    let screen = diff_budget(
        "diff of moved code",
        files(false),
        &[],
        &[key('j'), key(' '), key('}'), key('{'), key('G'), key('g')],
    );
    assert!(screen.contains("moved to src/new.rs"), "{screen}");
}

/// NEX-146: minified code in a diff, a 4 MiB line changed, with a
/// non-ASCII char at its start, next to one hunk of 20,000 lines. Each
/// key, scrolling right too, measures only what the screen shows.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_diff_with_a_huge_line_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::{FileDiff, FileStatus};
    let long = format!("✓{}", "x".repeat(4 * 1024 * 1024));
    let table: Vec<String> = (0..20_000)
        .map(|i| format!("+row {i} of a generated table"))
        .collect();
    let file = |path: &str, patch: String| FileDiff {
        path: path.into(),
        previous_path: None,
        status: FileStatus::Modified,
        additions: 1,
        deletions: 1,
        patch: Some(patch),
        blob_oid: None,
    };
    let files = vec![
        file(
            "src/bundle.js",
            format!("@@ -1,1 +1,1 @@\n-{long}\n+{long}y"),
        ),
        file(
            "src/table.rs",
            format!("@@ -0,0 +1,20000 @@\n{}", table.join("\n")),
        ),
    ];
    let key = |c| KeyEvent::from(KeyCode::Char(c));
    let keys = [
        key('l'),
        key('l'),
        key('j'),
        key('h'),
        key('}'),
        key('G'),
        key('g'),
    ];
    let screen = diff_budget("huge line diff", files, &[], &keys);
    // The diff is on screen: the last key, `g`… or `G`, shows a file.
    assert!(
        screen.contains("table.rs") || screen.contains("bundle.js"),
        "{screen}"
    );
}

/// NEX-242: a 4 MiB line full of hidden characters (a variation selector
/// and a bidi override every 12 bytes), changed. The count is made with
/// the rows, so the arrival and each key still fit one frame.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_diff_with_hidden_characters_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::{FileDiff, FileStatus};
    let n = 4 * 1024 * 1024 / 12;
    let long = format!("✓{}", "xxxxxx\u{FE01}\u{202E}".repeat(n));
    let files = vec![FileDiff {
        path: "src/rules.md".into(),
        previous_path: None,
        status: FileStatus::Modified,
        additions: 1,
        deletions: 1,
        patch: Some(format!("@@ -1,1 +1,1 @@\n-{long}\n+{long}y")),
        blob_oid: None,
    }];
    let key = |c| KeyEvent::from(KeyCode::Char(c));
    let keys = [key('l'), key('l'), key('j'), key('h'), key('k')];
    let screen = diff_budget("hidden characters diff", files, &[], &keys);
    assert!(
        screen.contains(&format!("{} hidden characters", 4 * n)),
        "{screen}"
    );
}

/// NEX-206: a file of about 512 KB (GitHub's limit for a blob's text),
/// 15,000 lines with a 100 KB non-ASCII line, shown whole around 50
/// hunks. Its arrival and each key fit one frame.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_whole_file_around_its_hunks_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::rows::DiffRows;
    use gic_core::diff::{FileDiff, FileStatus, FileText, PrDiff};
    use gic_core::session::Update;
    let line = |n: usize| {
        if n == 7_000 {
            format!("✓{}", "é".repeat(50_000))
        } else {
            format!("line {n} of a long file, with some code;")
        }
    };
    let text: String = (1..=15_000).map(|n| format!("{}\n", line(n))).collect();
    let patch: Vec<String> = (0..50)
        .map(|k| {
            let s = 300 * k + 150;
            format!(
                "@@ -{s},3 +{s},3 @@ fn f{k}\n {}\n-old\n+{}\n {}",
                line(s),
                line(s + 1),
                line(s + 2)
            )
        })
        .collect();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    app.handle_key(KeyEvent::from(KeyCode::Char('d')));
    app.update(&Update::Diff {
        id: queue::pr(0).id,
        diff: std::sync::Arc::new(DiffRows::new(PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files: vec![FileDiff {
                path: "src/long.rs".into(),
                previous_path: None,
                status: FileStatus::Modified,
                additions: 50,
                deletions: 50,
                patch: Some(patch.join("\n")),
                blob_oid: None,
            }],
            files_total: 1,
            fetched_at_ms: 0,
            blob_oids_known: true,
        })),
        current: true,
    });
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    // `E` asks for the text; it shows whole when it comes.
    app.handle_key(KeyEvent::from(KeyCode::Char('E')));
    let file = std::sync::Arc::new(FileText::new("src/long.rs", &text, true));
    let arrival = Update::Context {
        id: queue::pr(0).id,
        head_oid: "a".repeat(40),
        path: "src/long.rs".into(),
        text: file,
    };
    within_budget(
        "whole file: arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    let key = |c| KeyEvent::from(KeyCode::Char(c));
    let keys = [
        key('j'),
        key(']'),
        KeyEvent::from(KeyCode::PageDown),
        key('G'),
        key('g'),
        key('w'),
        key('s'),
    ];
    let times = (0..300)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(keys[i % keys.len()]);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("whole file", times);
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(
        screen.contains("line 1 of a long file"),
        "shown whole: {screen}"
    );
}

/// NEX-233: a versions diff of two 512 KB files (GitHub's cap on blob
/// text) with a change every 10 lines, and one of a 4 MiB minified line
/// (beyond the cap, so the view never meets more). Built as the session
/// builds it, off the UI loop; the arrival and each key fit one frame.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_versions_diff_of_large_blobs_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::{Blob, FileStatus};
    use gic_core::session::Update;
    use gic_core::xray::compare::{CompareFile, Lines};
    use gic_core::xray::version_diff::{Text, build};
    use gic_tui::components::diff::{DiffView, Versions};
    let line = |n: usize, v: &str| format!("    let value_{n} = compute(input, {n}){v}; // code\n");
    let mut old = String::new();
    let mut new = String::new();
    let mut n = 0;
    while old.len() < 512 * 1024 - 100 {
        old.push_str(&line(n, ""));
        new.push_str(&line(n, if n % 10 == 0 { " + 1" } else { "" }));
        n += 1;
    }
    let long = format!("✓{}", "x".repeat(4 * 1024 * 1024));
    let cases = [
        ("versions diff, 512 KB files", "src/big.rs", old, new),
        (
            "versions diff, 4 MiB line",
            "dist/bundle.js",
            format!("{long}\n"),
            format!("{long}y\n"),
        ),
    ];
    for (what, path, old, new) in cases {
        let f = CompareFile {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            dir: false,
            a_blob: Some("1".repeat(40)),
            b_blob: Some("2".repeat(40)),
            lines: Lines::NotCounted,
            from_base: None,
        };
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let start = Instant::now();
        let (diff, job) = build(
            &f,
            &a,
            &b,
            &Text::Blob(Blob::Text(old)),
            &Text::Blob(Blob::Text(new)),
            None,
            0,
            Duration::from_secs(30),
        );
        eprintln!(
            "{what}: {} rows, built by the worker in {:?}",
            diff.rows.rows.len(),
            start.elapsed()
        );
        // As the session sends it (NEX-347): built off the UI loop.
        let start_row = gic_core::xray::compare_diff::rows_start(&diff.rows, 0).unwrap();
        let whole = std::sync::Arc::new(gic_core::xray::compare_diff::of(
            &a,
            &b,
            vec![(f.clone(), Some(diff))],
            false,
        ));
        // A view takes its first answer once: the same answer again skips
        // the texts it took. So each run is a fresh view (#660).
        let ((mut app, mut term), [arrival]) = timed_in_fresh_views(|| {
            let (mut app, mut term) = queue::app_with_full_list();
            app.handle_key(KeyEvent::from(KeyCode::Enter));
            app.handle_action(gic_tui::action::Action::Push(Box::new(DiffView::versions(
                queue::pr(0),
                Versions {
                    a: a.clone(),
                    a_label: "v2".into(),
                    b: b.clone(),
                    b_label: "v3".into(),
                    path: path.into(),
                    paths: vec![path.into()],
                },
                None,
            ))));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            let start = Instant::now();
            app.update(&Update::CompareDiff {
                id: queue::pr(0).id,
                a: a.clone(),
                b: b.clone(),
                whole: std::sync::Arc::clone(&whole),
            });
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            ((app, term), [start.elapsed()])
        });
        within_budget(&format!("{what}: arrival"), arrival);
        // The colours come after, from the colour worker.
        let start = Instant::now();
        let colours = job.unwrap().run();
        eprintln!("{what}: coloured by the worker in {:?}", start.elapsed());
        // The Rust file takes colour; the 4 MiB line is past syntax
        // colour's line limit and stays plain.
        assert_eq!(colours.painted.is_some(), path.ends_with(".rs"), "{what}");
        let colour_cells = |app: &gic_tui::app::App| {
            let mut t =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
            t.draw(|f| app.render(f)).unwrap();
            t.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.fg)
                .collect::<std::collections::HashSet<_>>()
                .len()
        };
        let before = colour_cells(&app);
        let colours = std::sync::Arc::new(gic_core::xray::compare_diff::relative(
            path.into(),
            colours,
            start_row,
        ));
        let arrival = Update::CompareColours {
            id: queue::pr(0).id,
            a: "a".repeat(40),
            b: "b".repeat(40),
            colours,
        };
        within_budget(
            &format!("{what}: colours arrival"),
            timed_arrivals(&mut app, &mut term, &arrival),
        );
        if path.ends_with(".rs") {
            assert!(colour_cells(&app) > before, "{what}: the colours show");
        }
        let key = |c| KeyEvent::from(KeyCode::Char(c));
        let keys = [
            key('j'),
            key(']'),
            KeyEvent::from(KeyCode::PageDown),
            key('l'),
            key('G'),
            key('g'),
            key('E'),
            key('w'),
            key('s'),
        ];
        let times = (0..300)
            .map(|i| {
                let start = Instant::now();
                app.handle_key(keys[i % keys.len()]);
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                start.elapsed()
            })
            .collect();
        within_budget(what, times);
        let mut check =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        let screen = check.backend().to_string();
        assert!(screen.contains("v2..v3"), "{screen}");
    }
}

/// NEX-247: a patch of patches after a rebase, of the patches of four
/// 512 KB texts (its colour from those texts): the PR changes every 10th
/// line, the newer version writes every 20th
/// of those differently, and the new base added a line at the top (every
/// number moves). And one of a 4 MiB minified line. Built as the session
/// builds it, off the UI loop; the arrival, the colours and each key fit
/// one frame.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_patch_of_patches_of_large_blobs_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::FileStatus;
    use gic_core::session::Update;
    use gic_core::xray::compare::Size;
    use gic_core::xray::compare::{CompareFile, Lines};
    use gic_core::xray::interdiff::{Patch, build};
    use gic_core::xray::version_diff::hunks;
    use gic_tui::components::diff::{DiffView, Versions};
    let line = |n: usize, v: &str| format!("    let value_{n} = compute(input, {n}){v}; // code\n");
    let (mut a_base, mut a, mut b) = (String::new(), String::new(), String::from("// new\n"));
    let mut n = 0;
    while a_base.len() < 512 * 1024 - 100 {
        a_base.push_str(&line(n, ""));
        let changed = match n % 20 {
            0 => (" + 1", " + 2"),
            10 => (" + 1", " + 1"),
            _ => ("", ""),
        };
        a.push_str(&line(n, changed.0));
        b.push_str(&line(n, changed.1));
        n += 1;
    }
    let b_base = format!("// new\n{a_base}");
    let long = format!("✓{}", "x".repeat(4 * 1024 * 1024));
    let cases = [
        (
            "patch of patches, 512 KB files",
            "src/big.rs",
            [a_base, a, b_base, b],
        ),
        (
            "patch of patches, 4 MiB line",
            "dist/bundle.js",
            [
                format!("{long}\n"),
                format!("{long}y\n"),
                format!("// new\n{long}\n"),
                format!("// new\n{long}z\n"),
            ],
        ),
    ];
    for (what, path, texts) in cases {
        let f = CompareFile {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            dir: false,
            a_blob: Some("1".repeat(40)),
            b_blob: Some("2".repeat(40)),
            lines: Lines::NotCounted,
            from_base: Some(false),
        };
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        // Each version's own change, as GitHub's compare sends it.
        let own = |old: &str, new: &str| {
            let h = hunks(old, new, Duration::from_secs(30)).unwrap();
            let size = Size {
                additions: h.additions,
                deletions: h.deletions,
            };
            (Patch::Hunks(h.hunks), Some(size))
        };
        let (pa, sa) = own(&texts[0], &texts[1]);
        let (pb, sb) = own(&texts[2], &texts[3]);
        let start = Instant::now();
        let (diff, job) = build(
            &f,
            &a,
            &b,
            (&pa, sa),
            (&pb, sb),
            texts.map(Some),
            0,
            Duration::from_secs(30),
        );
        eprintln!(
            "{what}: {} rows, built by the worker in {:?}",
            diff.rows.rows.len(),
            start.elapsed()
        );
        assert!(diff.rows.rows.len() > 3, "{what}: lines to show");
        // As the session sends it (NEX-347): built off the UI loop.
        let start_row = gic_core::xray::compare_diff::rows_start(&diff.rows, 0).unwrap();
        let whole = std::sync::Arc::new(gic_core::xray::compare_diff::of(
            &a,
            &b,
            vec![(f.clone(), Some(diff))],
            false,
        ));
        // A view takes its first answer once: the same answer again skips
        // the texts it took. So each run is a fresh view (#660).
        let ((mut app, mut term), [arrival]) = timed_in_fresh_views(|| {
            let (mut app, mut term) = queue::app_with_full_list();
            app.handle_key(KeyEvent::from(KeyCode::Enter));
            app.handle_action(gic_tui::action::Action::Push(Box::new(DiffView::versions(
                queue::pr(0),
                Versions {
                    a: a.clone(),
                    a_label: "v2".into(),
                    b: b.clone(),
                    b_label: "v3".into(),
                    path: path.into(),
                    paths: vec![path.into()],
                },
                None,
            ))));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            let start = Instant::now();
            app.update(&Update::CompareDiff {
                id: queue::pr(0).id,
                a: a.clone(),
                b: b.clone(),
                whole: std::sync::Arc::clone(&whole),
            });
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            ((app, term), [start.elapsed()])
        });
        within_budget(&format!("{what}: arrival"), arrival);
        let start = Instant::now();
        let colours = job.unwrap().run();
        eprintln!("{what}: coloured by the worker in {:?}", start.elapsed());
        // The Rust file takes colour; the 4 MiB line stays plain.
        assert_eq!(colours.painted.is_some(), path.ends_with(".rs"), "{what}");
        let colours = std::sync::Arc::new(gic_core::xray::compare_diff::relative(
            path.into(),
            colours,
            start_row,
        ));
        let arrival = Update::CompareColours {
            id: queue::pr(0).id,
            a: a.clone(),
            b: b.clone(),
            colours,
        };
        within_budget(
            &format!("{what}: colours arrival"),
            timed_arrivals(&mut app, &mut term, &arrival),
        );
        let key = |c| KeyEvent::from(KeyCode::Char(c));
        let keys = [
            key('j'),
            key(']'),
            KeyEvent::from(KeyCode::PageDown),
            key('l'),
            key('G'),
            key('g'),
            key('w'),
            key('s'),
        ];
        let times = (0..300)
            .map(|i| {
                let start = Instant::now();
                app.handle_key(keys[i % keys.len()]);
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                start.elapsed()
            })
            .collect();
        within_budget(what, times);
        let mut check =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        let screen = check.backend().to_string();
        assert!(screen.contains("base moved"), "{screen}");
    }
}

/// NEX-347: the whole compare as one diff at its limit: 300 files (the
/// compare's `MAX_FILES`), each GitHub's patch of 100 changed line pairs
/// (60,000 rows). The files come as the session reads them: the chosen
/// one, then the rest in steps; each step's arrival fits one frame, and
/// keeps the file in view. Then `}`, `{`, `j`, a page, `t` and the ends
/// fit one frame each.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_whole_compare_at_its_limit_repaints_within_budget() {
    let _serial = serial();
    use gic_core::diff::{Blob, FileStatus};
    use gic_core::session::Update;
    use gic_core::xray::compare::{CompareFile, Lines, MAX_FILES};
    use gic_core::xray::compare_diff::of;
    use gic_core::xray::version_diff::{FilePatch, Text, build};
    use gic_tui::components::diff::{DiffView, Versions};
    let (a, b) = ("a".repeat(40), "b".repeat(40));
    let lines: Vec<String> = (0..100)
        .flat_map(|i| {
            [
                format!("-    let value_{i} = compute(input, {i}); // a line of ordinary width"),
                format!(
                    "+    let value_{i} = compute(input, {i} + 1); // a line of ordinary width"
                ),
            ]
        })
        .collect();
    let patch = format!("@@ -1,100 +1,100 @@\n{}", lines.join("\n"));
    let files: Vec<CompareFile> = (0..MAX_FILES)
        .map(|i| CompareFile {
            path: format!("src/module_{i:03}/file.rs"),
            previous_path: None,
            status: FileStatus::Modified,
            dir: false,
            a_blob: Some("1".repeat(40)),
            b_blob: Some("2".repeat(40)),
            lines: Lines::Counted {
                additions: 100,
                deletions: 100,
            },
            from_base: None,
        })
        .collect();
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    let start = Instant::now();
    let read: Vec<_> = files
        .iter()
        .map(|f| {
            build(
                f,
                &a,
                &b,
                &Text::Absent,
                &Text::Blob(Blob::Binary),
                Some(FilePatch {
                    patch: patch.clone(),
                    additions: 100,
                    deletions: 100,
                }),
                0,
                Duration::from_secs(30),
            )
            .0
        })
        .collect();
    // The steps as the session sends them: the chosen file (the 150th)
    // first, then the files after it and those before it.
    let chosen = 150;
    let order: Vec<usize> = (chosen..MAX_FILES).chain(0..chosen).collect();
    let read_at = [1, 40, 80, 120, 160, 200, 240, 280, MAX_FILES];
    let steps = read_at.map(|n| {
        let done: std::collections::HashSet<usize> = order[..n].iter().copied().collect();
        let parts = (0..MAX_FILES)
            .map(|i| (files[i].clone(), done.contains(&i).then(|| read[i].clone())))
            .collect();
        std::sync::Arc::new(of(&a, &b, parts, n < MAX_FILES))
    });
    eprintln!(
        "whole compare: {} rows, built by the worker in {:?}",
        steps[steps.len() - 1].rows.rows.len(),
        start.elapsed()
    );
    let screen = |app: &gic_tui::app::App| {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        t.draw(|f| app.render(f)).unwrap();
        t.backend().to_string()
    };
    // Each step is another answer, larger than the one before, and a view
    // takes each once. So the steps play in fresh views (#660).
    let ((mut app, mut term), arrivals) = timed_in_fresh_views(|| {
        let (mut app, mut term) = queue::app_with_full_list();
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        app.handle_action(gic_tui::action::Action::Push(Box::new(DiffView::versions(
            queue::pr(0),
            Versions {
                a: a.clone(),
                a_label: "v2".into(),
                b: b.clone(),
                b_label: "v3".into(),
                path: paths[chosen].clone(),
                paths: paths.clone(),
            },
            None,
        ))));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        let times = steps.each_ref().map(|whole| {
            let start = Instant::now();
            app.update(&Update::CompareDiff {
                id: queue::pr(0).id,
                a: a.clone(),
                b: b.clone(),
                whole: std::sync::Arc::clone(whole),
            });
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            let took = start.elapsed();
            let shown = screen(&app);
            assert!(shown.contains("src/module_150/file.rs  +100"), "{shown}");
            took
        });
        ((app, term), times)
    });
    // Each step must fit, so each has its own gate: never one over all
    // steps, which lets the smaller steps hide the largest.
    for (n, times) in read_at.iter().zip(arrivals) {
        within_budget(
            &format!("whole compare: arrival with {n} of {MAX_FILES} files"),
            times,
        );
    }
    let key = |c| KeyEvent::from(KeyCode::Char(c));
    let keys = [
        key('}'),
        key('j'),
        KeyEvent::from(KeyCode::PageDown),
        key('{'),
        key('}'),
        key('t'),
        key(']'),
        key('G'),
        key('g'),
        key('t'),
    ];
    let times = (0..300)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(keys[i % keys.len()]);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("whole compare", times);
    assert!(screen(&app).contains("FILES 300"));
}

/// GitHub's limit of 3,000 files, as the pane lists them.
fn most_files() -> Vec<gic_core::diff::FileDiff> {
    use gic_core::diff::{FileDiff, FileStatus};
    (0..3_000)
        .map(|i| FileDiff {
            path: format!("crates/c{}/src/m{}/f{i}.rs", i / 100, i / 10),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 3,
            deletions: 1,
            patch: Some("@@ -1,2 +1,2 @@\n a\n-b\n+c".into()),
            blob_oid: None,
        })
        .collect()
}

/// NEX-146, NEX-298: the pane's name filter at GitHub's limit of 3,000
/// files. Each typed char, Backspace and Down fit one frame.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_file_filter_at_its_limit_repaints_within_budget() {
    let _serial = serial();
    let key = |c| KeyEvent::from(KeyCode::Char(c));
    let back = KeyEvent::from(KeyCode::Backspace);
    let down = KeyEvent::from(KeyCode::Down);
    // Tab and `/` open it; then text is typed, moved through and erased.
    let keys = [key('s'), key('r'), key('c'), down, down, back, back, back];
    let first = [KeyEvent::from(KeyCode::Tab), key('/')];
    let screen = diff_budget("file filter", most_files(), &first, &keys);
    assert!(screen.contains("3000 of 3000"), "{screen}");
}

/// NEX-298: the pane's cursor at the same limit. A move builds nothing of
/// the diff, and the pane stays on the cursor.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_move_in_the_files_pane_repaints_within_budget() {
    let _serial = serial();
    let key = |c| KeyEvent::from(KeyCode::Char(c));
    let keys = [key('j'), key('j'), key('j'), key('k'), key('G'), key('g')];
    let first = [KeyEvent::from(KeyCode::Tab)];
    let screen = diff_budget("files pane", most_files(), &first, &keys);
    assert!(screen.contains("FILES 3000"), "{screen}");
    assert!(screen.contains('›'), "{screen}");
}

/// Include opening the picker: it counts the values on a key.
fn facet_budget(app: &mut gic_tui::app::App, term: &mut queue::Sink) {
    let mut times = Vec::new();
    for _ in 0..20 {
        let start = Instant::now();
        app.handle_key(KeyEvent::from(KeyCode::Char('f')));
        draw_synced(term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
        app.handle_key(KeyEvent::from(KeyCode::Esc));
    }
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    app.handle_key(KeyEvent::from(KeyCode::Char('f')));
    check.draw(|f| app.render(f)).unwrap();
    assert!(check.backend().to_string().contains("enter add or remove"));
    app.handle_key(KeyEvent::from(KeyCode::Esc));
    within_budget("feed facet opening key to frame", times);
}

/// NEX-49: the feed at its expanded limit (5,000 rows over 90 days): building the
/// rows on arrival and every keystroke fit the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_activity_feed_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    // NEX-339: most rows with a PR and its title, each PR its own.
    let arrival = open_full_activity(&mut app, |i| (i % 3 != 2).then_some(i as u64 + 1));
    within_budget(
        "activity: arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    assert!(check.backend().to_string().contains("org/repo-0"));
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            // The main loop asks after each frame: the PRs ahead
            // (NEX-381).
            app.ask_prefetch();
            start.elapsed()
        })
        .collect();
    within_budget("activity: key to frame", times);
    facet_budget(&mut app, &mut term);
    // #837: `f` reuses its count until the rows change. The first `f`
    // after a change counts over every row shown, and must fit too.
    let times = (0..RUNS)
        .map(|_| {
            app.update(&arrival);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            let start = Instant::now();
            app.handle_key(KeyEvent::from(KeyCode::Char('f')));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            let took = start.elapsed();
            app.handle_key(KeyEvent::from(KeyCode::Esc));
            took
        })
        .collect();
    within_budget("feed facet first opening after a change", times);
    // Reopening on a remembered value far down the picker must also
    // fit, and the selected value must remain visible after scrolling.
    let last_ref = format!("feature-{}", gic_core::events::MAX_FEED_LIMIT - 1);
    app.handle_key(KeyEvent::from(KeyCode::Char('f')));
    for c in last_ref.chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Esc));
    facet_budget(&mut app, &mut term);
    app.handle_key(KeyEvent::from(KeyCode::Char('f')));
    check.draw(|f| app.render(f)).unwrap();
    assert!(check.backend().to_string().contains(&last_ref));
    app.handle_key(KeyEvent::from(KeyCode::Esc));
    // NEX-159: `/` with the view's own fields, typed at the list limit.
    within_budget(
        "activity filter key to frame",
        typed_filter(
            &mut app,
            &mut term,
            "org:org -kind:push|merge @user1 is:new ref:feature-1",
        ),
    );
    app.handle_key(KeyEvent::from(KeyCode::Esc));
    // NEX-339: plain words read every row's PR title.
    within_budget(
        "activity title filter key to frame",
        typed_filter(&mut app, &mut term, "race module 49"),
    );
    app.handle_key(KeyEvent::from(KeyCode::Esc));
    // The TITLE column shows, and the picker finds a PR by its title.
    let mut wide = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 40)).unwrap();
    wide.draw(|f| app.render(f)).unwrap();
    let screen = wide.backend().to_string();
    assert!(screen.contains("TITLE"), "{screen}");
    let found = typed_facet(&mut app, &mut term, "module 4999");
    wide.draw(|f| app.render(f)).unwrap();
    let screen = wide.backend().to_string();
    assert!(
        screen.contains("4999  1  Fix the race in module 4999"),
        "{screen}"
    );
    within_budget("activity facet typing key to frame", found);
}

/// Type `text` into the open `f` picker, delete it and type it again, a
/// frame after each key.
fn typed_facet(app: &mut gic_tui::app::App, term: &mut queue::Sink, text: &str) -> Vec<Duration> {
    app.handle_key(KeyEvent::from(KeyCode::Char('f')));
    let typed = text.chars().map(KeyCode::Char);
    let deleted = text.chars().map(|_| KeyCode::Backspace);
    typed
        .clone()
        .chain(deleted)
        .chain(typed)
        .map(|key| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(key));
            draw_synced(term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect()
}

/// NEX-314: activity's "By PR" tab at the feed's limit (5,000 events:
/// 2,500 of 50 PR numbers over 23 repos, and 2,500 branches whose PR is
/// not known). The
/// switch, the arrival of a feed while it shows, every key, the facet
/// picker and the `/` filter fit the frame budget: the groups are built
/// when the rows change, never in a frame.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_by_pr_tab_of_a_full_activity_feed_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let arrival = open_full_activity(&mut app, |i| (i % 2 == 0).then_some((i % 100) as u64 + 1));
    let switched = timed_switches(&mut app, &mut term, '2', '1');
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    // 50 PR numbers over 23 repos, and 2,500 branches.
    assert!(screen.contains("2 By PR 3650"), "{screen}");
    assert!(screen.contains("feature-1 "), "{screen}");
    within_budget("by PR: switch", switched);
    // A feed that arrives while the tab shows: built on arrival.
    within_budget(
        "by PR: arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("by PR key to frame", times);
    facet_budget(&mut app, &mut term);
    within_budget(
        "by PR filter key to frame",
        typed_filter(
            &mut app,
            &mut term,
            "org:org -kind:push|merge @user1 ref:feature-1",
        ),
    );
    // The filter really applied to the groups.
    check.draw(|f| app.render(f)).unwrap();
    assert!(check.backend().to_string().contains("By PR"));
}

/// Open activity with its feed at its expanded limit (5,000 rows over
/// 90 days); `pr` links an event to a PR. Returns the feed's arrival,
/// to time it again.
fn open_full_activity(
    app: &mut gic_tui::app::App,
    pr: impl Fn(usize) -> Option<u64>,
) -> gic_core::session::Update {
    use gic_core::events::{Feed, MAX_FEED_LIMIT};
    app.set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
    app.handle_key(KeyEvent::from(KeyCode::Char('A')));
    let mut filter = gic_core::events::Filter::default();
    while filter.limit < MAX_FEED_LIMIT {
        app.update(&gic_core::session::Update::Activity(Box::new(Feed {
            filter: filter.clone(),
            total: MAX_FEED_LIMIT as u64,
            ..Feed::default()
        })));
        app.handle_key(KeyEvent::from(KeyCode::Char('m')));
        filter = filter.older(MAX_FEED_LIMIT as u64).unwrap();
    }
    let arrival = gic_core::session::Update::Activity(Box::new(full_activity_feed(pr)));
    app.update(&arrival);
    arrival
}

/// The feed `open_full_activity` sends: 5,000 rows over 90 days, at the
/// filter `m` widened to.
fn full_activity_feed(pr: impl Fn(usize) -> Option<u64>) -> gic_core::events::Feed {
    use gic_core::events::{EventRecord, Feed, FeedRow, MAX_FEED_LIMIT};
    let step = 90 * 24 * 3_600_000 / MAX_FEED_LIMIT as i64;
    let rows = (0..MAX_FEED_LIMIT)
        .map(|i| FeedRow {
            event: EventRecord {
                key: format!("activity:{i}"),
                // Each repo its own ID, as `repo` names it.
                repo_db_id: (i % 23) as u64 + 1,
                kind: ["push", "pr_merge", "force_push"][i % 3].into(),
                git_ref: format!("refs/heads/feature-{i}"),
                before_oid: Some("a".repeat(40)),
                after_oid: Some("b".repeat(40)),
                actor_login: Some(format!("user{}", i % 17)),
                actor_db_id: Some(1),
                actor_kind: gic_proto::AuthorKind::Unknown,
                occurred_at: String::new(),
                occurred_at_ms: queue::NOW - i as i64 * step,
            },
            repo: format!("org/repo-{}", i % 23),
            seq: i as i64,
            pr: pr(i),
            commits: None,
            pr_size: None,
            pr_size_later: false,
            // A title for each PR, of varied length (NEX-339).
            pr_title: pr(i).map(|n| {
                format!(
                    "Fix the {} in module {n}{}",
                    ["race", "lock", "cache"][i % 3],
                    " and more".repeat(i % 7)
                )
            }),
            pr_branch: false,
            on_default: false,
            pr_merged: false,
            new: i % 5 == 0,
        })
        .collect();
    let mut filter = gic_core::events::Filter::default();
    while filter.limit < MAX_FEED_LIMIT {
        filter = filter.older(MAX_FEED_LIMIT as u64).unwrap();
    }
    Feed {
        filter,
        rows,
        total: MAX_FEED_LIMIT as u64,
        repos: 23,
        synced_at_ms: Some(queue::NOW),
        since_ms: Some(queue::NOW - 90 * 24 * 3_600_000),
        // NEX-263: four weeks of heat, every hour read, so the heatmap
        // draws on the tall screen below.
        heat: gic_core::events::Heat {
            first_ms: (queue::NOW / 3_600_000 - 28 * 24 + 1) * 3_600_000,
            hours: (0..28 * 24).map(|h| Some(h % 7)).collect(),
        },
        ..Feed::default()
    }
}

/// NEX-50: the landed list at its expanded limit (2,000 commits over 30 days):
/// building the rows on arrival and every keystroke fit the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_landed_list_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let arrival = open_full_landed(&mut app);
    within_budget(
        "landed: arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(screen.contains("org/repo-0"));
    // NEX-313: the heads and the summary are on screen, or the gate times
    // nothing of them.
    assert!(screen.contains("· released "), "{screen}");
    assert!(screen.contains("Unreleased "), "{screen}");
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            // The main loop asks after each frame: the PRs ahead
            // (NEX-381).
            app.ask_prefetch();
            start.elapsed()
        })
        .collect();
    within_budget("landed: key to frame", times);
    facet_budget(&mut app, &mut term);
    // NEX-159: `/` with the view's own fields, typed at the list limit.
    within_budget(
        "landed filter key to frame",
        typed_filter(
            &mut app,
            &mut term,
            "-ci:fail|unknown @user1 -is:direct kind:merge repo:repo-1",
        ),
    );
}

/// NEX-441: `.` over landed at its limit: the list is built when it
/// opens, and each typed key filters and draws it.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_go_to_picker_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let arrival = open_full_landed(&mut app);
    app.update(&arrival);
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    app.handle_key(KeyEvent::from(KeyCode::Char('G')));
    let timed = |app: &mut gic_tui::app::App, term: &mut queue::Sink, code| {
        let start = Instant::now();
        app.handle_key(KeyEvent::from(code));
        draw_synced(term, |f| app.render_linked(f)).unwrap();
        start.elapsed()
    };
    let (mut opened, mut typed) = (Vec::new(), Vec::new());
    for _ in 0..RUNS {
        opened.push(timed(&mut app, &mut term, KeyCode::Char('.')));
        for c in "runs on 0000".chars() {
            typed.push(timed(&mut app, &mut term, KeyCode::Char(c)));
        }
        app.handle_key(KeyEvent::from(KeyCode::Esc));
    }
    within_budget("go to: open", opened);
    within_budget("go to: key to frame", typed);
    app.handle_key(KeyEvent::from(KeyCode::Char('.')));
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(screen.contains("┌ go to"), "{screen}");
}

/// The landed row `i` of `open_full_landed`: every third has a PR, the
/// others none or one not known.
fn full_landed_pr(i: usize) -> gic_core::landed::PrLink {
    use gic_core::landed::PrLink;
    [PrLink::Pr(i as u64 + 1), PrLink::None, PrLink::Unknown][i % 3]
}

/// The chain number of landed row `i` of `open_full_landed` (NEX-313):
/// newest highest, so each repo's rows go down its chain.
fn full_landed_seq(i: usize) -> i64 {
    10_000 - i as i64
}

/// Open landed with its list at its expanded limit (2,000 commits over
/// 30 days), with release heads between the rows (NEX-313). Returns the
/// feed's arrival, to time it again.
fn open_full_landed(app: &mut gic_tui::app::App) -> gic_core::session::Update {
    open_full_landed_with(app, 0)
}

/// `open_full_landed`, read under a scope that hides `outside` repos
/// (NEX-325).
fn open_full_landed_with(app: &mut gic_tui::app::App, outside: u64) -> gic_core::session::Update {
    use gic_core::landed::{Ci, Feed, LandedRow, MAX_FEED_LIMIT, PrLink, Release};
    app.set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
    app.handle_key(KeyEvent::from(KeyCode::Char('L')));
    let step = 30 * 24 * 3_600_000 / MAX_FEED_LIMIT as i64;
    let rows = (0..MAX_FEED_LIMIT)
        .map(|i| LandedRow {
            closes: Vec::new(),
            followed: None,
            reverted_at_ms: None,
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            // NEX-313: on each repo's chain, newest highest.
            seq: Some(full_landed_seq(i)),
            rewritten: false,
            released_after_ms: (i % 4 == 0).then_some(i as i64 * 60_000),
            fetched_at_ms: 0,
            repo: format!("org/repo-{}", i % 23),
            oid: format!("{:040x}", i),
            headline: format!("Change number {i} to the service layer"),
            author_login: Some(format!("user{}", i % 17)),
            landed_at_ms: queue::NOW - i as i64 * step,
            kind: ["push", "pr_merge", "merge_queue_merge"][i % 3].into(),
            actor_login: Some(format!("user{}", i % 17)),
            position: (i % 2) as u32,
            pr: full_landed_pr(i),
            ci: [Ci::Pass, Ci::Fail, Ci::Running, Ci::Unknown][i % 4],
            failed: if i % 4 == 1 {
                vec!["Lint".into(), "Tests".into()]
            } else {
                vec![]
            },
            // Red rows explain themselves in a footer (NEX-68).
            red: if i % 4 == 1 {
                ["Lint", "Tests"]
                    .iter()
                    .map(|name| gic_core::landed::RedWorkflow {
                        name: (*name).into(),
                        red_since: Some(format!("{:040x}", i + 2)),
                        last_green: Some(format!("{:040x}", i + 5)),
                        green_before: false,
                        runs_from_ms: Some(queue::NOW - 30 * 24 * 3_600_000),
                        changes: (0..5)
                            .map(|k| gic_core::landed::Change {
                                oid: format!("{:040x}", i + k),
                                pr: PrLink::Pr(i as u64 + k as u64 + 1),
                            })
                            .collect(),
                        changes_total: 12,
                        green_again: Some(format!("{:040x}", i.saturating_sub(1))),
                        green_on_retry: None,
                        still_red: false,
                        first_red_at_ms: None,
                        last_run_ms: None,
                        no_run_after: None,
                        not_named_after: None,
                    })
                    .collect()
            } else {
                vec![]
            },
            release: match i % 4 {
                0 => Release::Tag {
                    name: format!("v1.{}.0-rc.{i}", i / 40),
                    prerelease: i % 8 == 0,
                },
                1 => Release::NotYet,
                2 => Release::NoReleases,
                _ => Release::Unknown,
            },
            reverts: gic_core::landed::RevertLink::None,
            reverts_also: Vec::new(),
            reverted_by: gic_core::landed::RevertLink::None,
            revert: gic_core::landed::RevertState::None,
            retention: gic_core::ci::Retention::default(),
            pr_facts: None,
            size: None,
            ci_on: None,
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec![],
            retry_not_known: false,
            timing: Default::default(),
            failed_checks: Vec::new(),
            stable: None,
        })
        .collect();
    let mut filter = gic_core::landed::Filter::default();
    while filter.limit < MAX_FEED_LIMIT {
        app.update(&gic_core::session::Update::Landed(Box::new(Feed {
            filter: filter.clone(),
            total: MAX_FEED_LIMIT as u64,
            ..Feed::default()
        })));
        app.handle_key(KeyEvent::from(KeyCode::Char('m')));
        filter = filter.older(MAX_FEED_LIMIT as u64).unwrap();
    }
    let feed = Feed {
        filter,
        rows,
        total: MAX_FEED_LIMIT as u64,
        repos: 23,
        synced_at_ms: Some(queue::NOW),
        since_ms: queue::NOW - 30 * 24 * 3_600_000,
        complete_since_ms: Some(queue::NOW - 90 * 24 * 3_600_000),
        // NEX-262: the hourly bar of 30 days, a red branch and CI times.
        facts: Some(gic_core::landed::WindowFacts {
            hours: gic_core::landed::Hours {
                first_ms: queue::NOW - 30 * 24 * 3_600_000,
                hours: (0..721)
                    .map(|i| gic_core::landed::Hour {
                        landed: i % 9,
                        red: i % 17 == 0,
                        read: i % 50 != 0,
                    })
                    .collect(),
            },
            took: (0..23)
                .map(|r| {
                    let green = |m: i64| gic_core::landed::CiTiming {
                        took_ms: Some(m * 60_000),
                        actions: gic_core::landed::Actions::Green,
                        ..Default::default()
                    };
                    let times: Vec<_> = (1..=25).map(green).collect();
                    (
                        format!("org/repo-{r}"),
                        gic_core::landed::Took::of(r, &times),
                    )
                })
                .collect(),
            reverted: 3,
            // NEX-316: the Health tab at its limit.
            health: full_health().into(),
            // NEX-313: a release at every fourth landing of each repo, so
            // about 500 heads go between the rows.
            releases: (0..23)
                .map(|r| gic_core::landed::RepoReleases {
                    repo: format!("org/repo-{r}"),
                    source: Some(gic_core::landed::TagSource::Releases),
                    placed: (0..MAX_FEED_LIMIT)
                        .filter(|i| i % 23 == r && (i / 23) % 4 == 1)
                        .map(|i| gic_core::landed::StoredTag {
                            tag: gic_core::landed::Tag {
                                name: format!("v1.{}.{r}", i / 92),
                                commit_oid: format!("{:040x}", i),
                                at_ms: queue::NOW - i as i64 * step + 3_600_000,
                                prerelease: i % 3 == 0,
                                latest: false,
                            },
                            moving: false,
                            base_seq: Some(full_landed_seq(i)),
                            branch_point: None,
                        })
                        .collect(),
                    unreleased: gic_core::landed::Unreleased::Known(gic_core::landed::Waiting {
                        tag: format!("v1.0.{r}"),
                        prerelease: false,
                        released_at_ms: Some(queue::NOW - 3_600_000),
                        commits: r as u64 + 1,
                        oldest_landed_ms: Some(queue::NOW - r as i64 * 3_600_000),
                        read_ms: queue::NOW,
                    }),
                    read_failed: r == 7,
                    rhythm: gic_core::release_rhythm::Rhythm::NotRead,
                    tip: None,
                    // NEX-426: every head names the issues its release fixed:
                    // ten, with more not known on every other one.
                    fixed: (0..MAX_FEED_LIMIT)
                        .filter(|i| i % 23 == r && (i / 23) % 4 == 1)
                        .map(|i| {
                            Some(gic_core::landed::ReleaseFixes {
                                issues: (0..10)
                                    .map(|k| {
                                        (format!("org/repo-{}", (r + k) % 23), 1_000 + k as u64)
                                    })
                                    .collect(),
                                whole: i % 2 == 0,
                            })
                        })
                        .collect(),
                })
                .collect(),
            ..Default::default()
        }),
        outside,
        ..Feed::default()
    };
    let arrival = gic_core::session::Update::Landed(Box::new(feed));
    app.update(&arrival);
    arrival
}

/// The Health tab's checks at their limit (NEX-316): 12 checks in each
/// of the 23 repos, each red twice a day over the 30 days, with landings
/// skipped inside, so the chosen check's preview lists 60 streaks.
fn full_health() -> gic_core::landed::health::Health {
    use gic_core::landed::PrLink;
    use gic_core::landed::health::{Check, Health, How, Now, Point, Skip, Streak};
    let at = |n: usize| Point {
        oid: format!("{n:040x}"),
        pr: PrLink::Pr(n as u64 + 1),
        landed_at_ms: queue::NOW - n as i64 * 12 * 3_600_000,
    };
    let checks = (0..23 * 12)
        .map(|i| Check {
            repo: format!("org/repo-{}", i % 23),
            name: format!("Workflow number {} of the build", i / 23),
            actions: i % 3 != 0,
            now: if i % 7 == 0 { Now::Red } else { Now::Green },
            since: Some(at(1)),
            streaks: (0..60)
                .map(|k| Streak {
                    from: at(k + 1),
                    start_known: k % 9 != 0,
                    to: (k > 0 || i % 7 != 0)
                        .then(|| (at(k), if k % 4 == 0 { How::Retry } else { How::Commit })),
                    cut: k % 13 == 0,
                    not_current: None,
                    last_red_ms: at(k + 1).landed_at_ms,
                    red: 3,
                    skipped: (0..5)
                        .map(|j| {
                            (
                                at(k + 1),
                                [Skip::Cancelled, Skip::NoRun, Skip::NotNamed][j % 3],
                            )
                        })
                        .collect(),
                })
                .collect(),
            retries: (i % 3 != 0).then_some(4),
            complete: i % 5 != 0,
        })
        .collect();
    Health { checks }
}

/// NEX-316: the Health tab with every check of the window and a preview
/// of 60 streaks: each key repaints within the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_the_landed_health_tab_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let arrival = open_full_landed(&mut app);
    within_budget(
        "landed health: arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    let switched = timed_switches(&mut app, &mut term, '7', '1');
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    // The rows, the legend and the preview's streaks are on screen, or
    // the gate times nothing of them.
    assert!(screen.contains("RED FOR"), "{screen}");
    assert!(screen.contains("Workflow number"), "{screen}");
    assert!(screen.contains("Window  red 60 times"), "{screen}");
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("landed health: tab", switched);
    within_budget("landed health: key to frame", times);
}

/// NEX-325: activity (Events and By PR) and landed at their row limits,
/// read under a scope that hides two repos. The scoped feed's arrival,
/// each key, `/` and a change of scope fit the frame budget, with the
/// counts of what the scope hides on screen.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_feeds_under_a_scope_repaint_within_budget() {
    use gic_core::scope::{Active, Scope};
    use gic_core::session::Update;
    let _serial = serial();
    let scope = |name: &str, filter: &str| {
        Active::On(std::sync::Arc::new(
            Scope::parse(Some(name.into()), filter).unwrap(),
        ))
    };
    let work = scope("work", "org/* -org/hidden-1 -org/hidden-2");
    let wider = scope("wider", "org/* -org/hidden-1");
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let moves = |app: &mut gic_tui::app::App, term: &mut queue::Sink| -> Vec<Duration> {
        (0..400)
            .map(|i| {
                let start = Instant::now();
                app.handle_key(KeyEvent::from(keys[i % keys.len()]));
                draw_synced(term, |f| app.render_linked(f)).unwrap();
                start.elapsed()
            })
            .collect()
    };
    let rescoped = |app: &mut gic_tui::app::App, term: &mut queue::Sink| -> Vec<Duration> {
        (0..40)
            .map(|i| {
                let start = Instant::now();
                app.update(&Update::Scope(
                    if i % 2 == 0 { &wider } else { &work }.clone(),
                ));
                draw_synced(term, |f| app.render_linked(f)).unwrap();
                start.elapsed()
            })
            .collect()
    };
    let screen = |app: &gic_tui::app::App| {
        let mut check =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        check.backend().to_string()
    };
    let (mut app, mut term) = queue::app_with_full_list();
    app.update(&Update::Scope(work.clone()));

    // Activity.
    let pr = |i: usize| i.is_multiple_of(2).then_some((i % 100) as u64 + 1);
    open_full_activity(&mut app, pr);
    let mut feed = full_activity_feed(pr);
    feed.outside = 2;
    let arrived = timed_arrivals(&mut app, &mut term, &Update::Activity(Box::new(feed)));
    let shown = screen(&app);
    assert!(shown.contains("· 2 repos outside scope work"), "{shown}");
    assert!(shown.contains("your repos in scope work"), "{shown}");
    within_budget("activity under a scope: arrival", arrived);
    within_budget(
        "activity under a scope key to frame",
        moves(&mut app, &mut term),
    );
    within_budget(
        "activity under a scope filter key to frame",
        typed_filter(
            &mut app,
            &mut term,
            "org:org -kind:push @user1 ref:feature-1",
        ),
    );
    app.handle_key(KeyEvent::from(KeyCode::Esc));
    within_budget(
        "activity scope change to frame",
        rescoped(&mut app, &mut term),
    );
    let switched = timed_switches(&mut app, &mut term, '2', '1');
    let shown = screen(&app);
    assert!(shown.contains("2 By PR"), "{shown}");
    assert!(shown.contains("outside scope work"), "{shown}");
    within_budget("by PR under a scope: switch", switched);
    within_budget(
        "by PR under a scope key to frame",
        moves(&mut app, &mut term),
    );

    // Landed.
    app.update(&Update::Scope(work.clone()));
    let arrival = open_full_landed_with(&mut app, 2);
    within_budget(
        "landed under a scope: arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    let shown = screen(&app);
    assert!(shown.contains("· 2 repos outside scope work"), "{shown}");
    within_budget(
        "landed under a scope key to frame",
        moves(&mut app, &mut term),
    );
    within_budget(
        "landed under a scope filter key to frame",
        typed_filter(
            &mut app,
            &mut term,
            "-ci:fail @user1 kind:merge repo:repo-1",
        ),
    );
    app.handle_key(KeyEvent::from(KeyCode::Esc));
    within_budget(
        "landed scope change to frame",
        rescoped(&mut app, &mut term),
    );
}

/// NEX-320: a full list, every tab counted by author and labels at the
/// section limit, and full activity and landed feeds, under a scope of people:
/// each key, arrival and change of scope fits the frame budget. With
/// `--actor` the top line asks each row whether it is outside.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_views_under_a_people_scope_repaint_within_budget() {
    use gic_core::cache::SectionSize;
    use gic_core::scope::{Active, RowsOf, Scope};
    use gic_core::session::{LIST_LIMIT, Section, Update};
    let _serial = serial();
    let scope = |line: &str| {
        Active::On(std::sync::Arc::new(
            Scope::parse(Some("team".into()), line).unwrap(),
        ))
    };
    let team = scope("org/* -author-kind:bot -@renovate|dependabot -actor:ci -@User16");
    // As many hidden labels as a scope takes: each is asked of every row.
    let other = scope(&format!(
        "@user|author author-kind:user|bot -actor:user16 -@user15 {}",
        most_labels("wip")
    ));
    let screen = |app: &gic_tui::app::App| {
        let mut check =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        check.backend().to_string()
    };
    let moves = |app: &mut gic_tui::app::App, term: &mut queue::Sink| -> Vec<Duration> {
        let keys = [
            KeyCode::Char('j'),
            KeyCode::PageDown,
            KeyCode::Char('G'),
            KeyCode::Char('g'),
        ];
        (0..400)
            .map(|i| {
                let start = Instant::now();
                app.handle_key(KeyEvent::from(keys[i % keys.len()]));
                draw_synced(term, |f| app.render_linked(f)).unwrap();
                start.elapsed()
            })
            .collect()
    };
    let rescoped = |app: &mut gic_tui::app::App, term: &mut queue::Sink| -> Vec<Duration> {
        (0..40)
            .map(|i| {
                let start = Instant::now();
                let next = if i % 2 == 0 { &other } else { &team };
                app.update(&Update::Scope(next.clone()));
                draw_synced(term, |f| app.render_linked(f)).unwrap();
                start.elapsed()
            })
            .collect()
    };

    // The list, and nine tabs at the section limit with an author per row.
    let mut sections = Section::defaults();
    for i in sections.len()..9 {
        sections.push(Section::new(&format!("Label {i}"), &format!("is:open label:l{i}")).unwrap());
    }
    let Update::Section(view) = queue::review_queue(Vec::new()) else {
        unreachable!("a section")
    };
    let sizes = Update::SectionSizes(
        sections
            .iter()
            .enumerate()
            .map(|(at, s)| SectionSize {
                key: s.key.clone(),
                sync: view.sync.clone(),
                rows_of: (0..LIST_LIMIT)
                    .map(|r| RowsOf {
                        author: Some(format!("Author-{r}")),
                        kind: gic_proto::AuthorKind::User,
                        // No two rows share a label list.
                        labels: vec![
                            "bug".into(),
                            "Needs triage".into(),
                            format!("area: {at}-{r}"),
                        ],
                        ..RowsOf::of_repo(format!("example-org/service-{r:04}"), 1)
                    })
                    .collect(),
            })
            .collect(),
    );
    let (mut app, mut term) = queue::app_with_sections(sections);
    app.update(&Update::Scope(other.clone()));
    app.update(&sizes);
    let mut times = typed_filter(&mut app, &mut term, "refresh path retries 12");
    times.extend(rescoped(&mut app, &mut term));
    within_budget("list and tabs under a people scope", times);

    // Activity, all its rows in the scope: the dearest read.
    app.update(&Update::Scope(other.clone()));
    let pr = |i: usize| i.is_multiple_of(2).then_some((i % 100) as u64 + 1);
    open_full_activity(&mut app, pr);
    let mut feed = full_activity_feed(pr);
    feed.events_outside = 1_234;
    let arrived = timed_arrivals(&mut app, &mut term, &Update::Activity(Box::new(feed)));
    let shown = screen(&app);
    assert!(
        shown.contains("· 1234 events outside scope team"),
        "{shown}"
    );
    within_budget("activity under a people scope: arrival", arrived);
    within_budget(
        "activity under a people scope key to frame",
        moves(&mut app, &mut term),
    );
    within_budget(
        "activity people scope change to frame",
        rescoped(&mut app, &mut term),
    );

    // Landed.
    let arrival = open_full_landed_with(&mut app, 2);
    let Update::Landed(mut feed) = arrival else {
        unreachable!("landed")
    };
    feed.commits_outside = 567;
    let arrival = Update::Landed(feed);
    within_budget(
        "landed under a people scope: arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    let shown = screen(&app);
    assert!(
        shown.contains("· 2 repos, 567 commits outside scope team"),
        "{shown}"
    );
    within_budget(
        "landed under a people scope key to frame",
        moves(&mut app, &mut term),
    );
    within_budget(
        "landed people scope change to frame",
        rescoped(&mut app, &mut term),
    );
}

/// `-label:` terms of the most labels a scope takes, every other one with
/// an upper-case letter, and none on any row: each row is asked them all.
fn most_labels(name: &str) -> String {
    let names: Vec<String> = (0..gic_core::scope::LABELS)
        .map(|i| match i % 2 {
            0 => format!("{name} {i}"),
            _ => format!("Not {name} {i}"),
        })
        .collect();
    format!("-label:\"{}\"", names.join("|"))
}

/// NEX-320 (review of #990): the `S` picker over a full list whose PRs have
/// three labels each, with twelve named scopes of the most labels a scope
/// takes: opening it, each key of a label word and each move fit the frame
/// budget, with the counts of every row on screen.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_scope_picker_with_the_most_labels_repaints_within_budget() {
    use gic_core::scope::Scope;
    use gic_core::session::{LIST_LIMIT, Update};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let prs = (0..LIST_LIMIT).map(|i| {
        let mut pr = queue::pr(i as u64);
        pr.labels = [
            "bug".to_owned(),
            "Needs triage".to_owned(),
            format!("area: {i}"),
        ]
        .map(|name| gic_core::cache::Label {
            name,
            color: "ededed".into(),
        })
        .to_vec();
        pr
    });
    app.update(&queue::review_queue(prs.collect()));
    app.update(&Update::Values(std::sync::Arc::new(
        gic_core::complete::Values {
            labels: (0..500).map(|n| format!("area: {n}")).collect(),
            ..Default::default()
        },
    )));
    let named = (0..12).map(|i| {
        let line = most_labels(&format!("wip{i}"));
        Scope::parse(Some(format!("scope{i}")), &line).unwrap()
    });
    app.set_scopes(named.collect());
    let (mut opened, mut typed) = (Vec::new(), Vec::new());
    for _ in 0..RUNS {
        let mut timed = |app: &mut gic_tui::app::App, key: KeyCode, times: &mut Vec<Duration>| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(key));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            times.push(start.elapsed());
        };
        timed(&mut app, KeyCode::Char('S'), &mut opened);
        for c in "-label:area".chars() {
            timed(&mut app, KeyCode::Char(c), &mut typed);
        }
        for _ in 0..4 {
            timed(&mut app, KeyCode::Down, &mut typed);
        }
        let mut check =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        let shown = check.backend().to_string();
        assert!(shown.contains("hide label  "), "{shown}");
        assert!(shown.contains(" in, "), "{shown}");
        app.handle_key(KeyEvent::from(KeyCode::Esc));
    }
    within_budget("scope picker with the most labels: open", opened);
    within_budget("scope picker with the most labels: key to frame", typed);
}

/// NEX-290: a landing's runs. A commit holds few runs; 2,000 is the
/// landed list's own limit, far above any real commit. Names differ in
/// length, one in every eleven is not ASCII, and states and times vary.
/// The rows' widths are measured when they arrive, never in a frame.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_runs_view_repaints_within_budget() {
    let _serial = serial();
    use gic_core::landed::{
        Ci, Feed, LandedRow, LandingRuns, MAX_FEED_LIMIT, PrLink, Release, RunJobs, WorkflowRun,
    };
    use gic_core::rerun::JobInfo;
    use gic_core::session::Update;
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Char('L')));
    let oid = "a".repeat(40);
    app.update(&Update::Landed(Box::new(Feed {
        filter: gic_core::landed::Filter::default(),
        rows: vec![LandedRow {
            closes: Vec::new(),
            followed: None,
            reverted_at_ms: None,
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            seq: None,
            rewritten: false,
            released_after_ms: None,
            fetched_at_ms: 0,
            repo: "org/repo".into(),
            oid: oid.clone(),
            headline: "Fix the build".into(),
            author_login: None,
            landed_at_ms: queue::NOW,
            kind: "push".into(),
            actor_login: None,
            position: 0,
            pr: PrLink::None,
            ci: Ci::Fail,
            failed: vec![],
            red: vec![],
            release: Release::Unknown,
            reverts: gic_core::landed::RevertLink::None,
            reverts_also: Vec::new(),
            reverted_by: gic_core::landed::RevertLink::None,
            revert: gic_core::landed::RevertState::None,
            retention: gic_core::ci::Retention::default(),
            pr_facts: None,
            size: None,
            ci_on: None,
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec![],
            retry_not_known: false,
            timing: Default::default(),
            failed_checks: Vec::new(),
            stable: None,
        }],
        total: 1,
        ..Feed::default()
    })));
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let runs: Vec<WorkflowRun> = (0..MAX_FEED_LIMIT as u64)
        .map(|i| WorkflowRun {
            run_id: i + 1,
            workflow_id: i + 1,
            name: if i % 11 == 0 {
                format!("テスト ✓ {i}")
            } else {
                format!("{} {i}", "Workflow".repeat(1 + (i % 9) as usize))
            },
            event: if i % 3 == 0 { "merge_group" } else { "push" }.into(),
            head_sha: oid.clone(),
            status: if i % 7 == 0 {
                "in_progress"
            } else {
                "completed"
            }
            .into(),
            conclusion: match i % 7 {
                0 => None,
                1 => Some("failure".into()),
                2 => Some("action_required".into()),
                _ => Some("success".into()),
            },
            attempt: 1,
            attempt_given: true,
            created_at_ms: queue::NOW - 3_600_000,
            started_at_ms: Some(queue::NOW - 3_600_000),
            updated_at_ms: Some(queue::NOW - (i as i64 % 50) * 60_000),
        })
        .collect();
    // NEX-304: each failing run shows ten failing jobs.
    let jobs: Vec<RunJobs> = runs
        .iter()
        .filter(|r| r.conclusion.as_deref() == Some("failure"))
        .map(|r| RunJobs {
            run_id: r.run_id,
            total: 12,
            failed: (0..10)
                .map(|j| JobInfo {
                    id: r.run_id * 100 + j,
                    name: format!("test ({} ✓ {j}, {})", "os".repeat(1 + j as usize), r.run_id),
                    status: "completed".into(),
                    conclusion: Some("failure".into()),
                    started_at_ms: Some(queue::NOW - 3_600_000),
                    completed_at_ms: Some(queue::NOW - 3_000_000),
                })
                .collect(),
        })
        .collect();
    let answer = std::sync::Arc::new(LandingRuns {
        repo: "org/repo".into(),
        oid,
        runs,
        replaced: 0,
        ci: Ci::Fail,
        landed_at_ms: Some(queue::NOW),
        headline: None,
        retention: gic_core::ci::Retention::default(),
        synced_at_ms: Some(queue::NOW),
        complete: true,
        settled: true,
        sync_failed: false,
        failed_checks: Vec::new(),
        ci_on: None,
        jobs,
    });
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            app.update(&Update::LandingRuns(answer.clone()));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    assert!(check.backend().to_string().contains("Workflow"));
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("runs: arrival", arrivals);
    within_budget("runs: key to frame", times);
}

/// NEX-55: the PR view wraps its lines itself on every frame. A long
/// description (2,000 lines, many wider than the screen) still repaints
/// within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_long_pr_view_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let word = "w".repeat(30);
    let body: Vec<String> = (0..2_000)
        .map(|i| format!("line {i}: {word} {word} {word} {word} {word} {word} {word} {word}"))
        .collect();
    app.update(&gic_core::session::Update::Pr(Box::new(
        gic_core::cache::PrView {
            drift: None,
            standing: None,
            summary: queue::pr(0),
            body: body.join("\n"),
            code: Default::default(),
            doc: std::sync::Arc::new(gic_core::markdown::Doc::parse(&body.join("\n"))),
            node_id: "PR_0".into(),
            detail: None,
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        },
    )));
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("pr view: key to frame", times);
}

/// NEX-387: the `B` list at its limit. The merged-PR store holds a
/// repo's 30 days, up to 20 pages of 50 PRs a read; 2,000 PRs, each
/// touching the PR's files, is past it. Moving, jumping and paging in the
/// open list, and the Base row with it, fit the frame budget; so do its
/// `/` filter and a read that ends under it (NEX-411).
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_base_moved_list_repaints_within_budget() {
    use gic_core::drift::{Drift, DriftPr, Moved, Prs, Touch};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let checked: Vec<DriftPr> = (0..2_000u64)
        .map(|i| DriftPr {
            number: 10_000 + i,
            title: format!("Rework the session store, part {i}: {}", "w".repeat(80)),
            author: Some(format!("author-{}", i % 40)),
            author_kind: gic_proto::AuthorKind::User,
            merged_at_ms: 1_790_000_000_000 - i as i64 * 60_000,
            merge_oid: None,
            touch: Touch::Yes(
                (0..3)
                    .map(|f| format!("src/a/deep/path/to/module_{f}/file_{i}.rs"))
                    .collect(),
            ),
        })
        .collect();
    let mut pr = long_pr(queue::pr(0));
    pr.drift = Some(Drift::Read(Box::new(Moved {
        base: "main".into(),
        tip_oid: "d".repeat(40),
        merge_base_oid: "b".repeat(40),
        merge_base_at_ms: Some(1_789_000_000_000),
        read_at_ms: 1_790_000_000_000,
        commits: 2_000,
        first_parent: true,
        host_commits: 2_400,
        without_pr: Some(0),
        prs: Prs {
            total: Some(2_000),
            not_known: None,
            checked,
            complete: true,
            own_files: true,
        },
        failed: None,
        prs_failed: None,
        base_is_default: true,
    })));
    let arrive = gic_core::session::Update::Pr(Box::new(pr));
    app.update(&arrive);
    app.handle_key(KeyEvent::from(KeyCode::Char('B')));
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("base moved list: key to frame", times);
    // NEX-411: its `/`, and a read that ends under the filter.
    filter_budget(
        "base moved list",
        &mut app,
        &mut term,
        ("part 1999", "#11999"),
        &arrive,
    );
}

/// NEX-73: the PR view at its limit (ADR 0017, #411: `EVERY_THREAD`
/// threads of 50 comments, and 100 checks). Moving between threads (`n`), scrolling and jumping
/// fit the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_pr_view_with_every_thread_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_every_thread();
    since_a_visit(&mut app, &mut term);
    let keys = [
        KeyCode::Char('n'),
        KeyCode::Char('j'),
        KeyCode::Char('n'),
        KeyCode::PageDown,
        KeyCode::Char('N'),
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("pr view with every thread: key to frame", times);
}

/// NEX-315: the PR view's last visit, 30 minutes ago: about half of
/// what the view shows is new and marked, as in a real visit. Its first
/// frame with the marks is drawn.
fn since_a_visit(app: &mut gic_tui::app::App, term: &mut queue::Sink) {
    app.update(&gic_core::session::Update::PrOpened {
        id: queue::pr(0).id,
        opened: Some(gic_core::seen::Opened {
            at_ms: queue::NOW - 30 * 60_000,
            data_ms: queue::NOW - 30 * 60_000,
            head: Some("0ld".into()),
        }),
        left: 0,
    });
    draw_synced(term, |f| app.render_linked(f)).unwrap();
    // The marks are on: else every frame skips them, and the gate times
    // nothing new.
    let mut shown = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    shown.draw(|f| app.render(f)).unwrap();
    let screen = shown.backend().to_string();
    assert!(screen.contains("new since you looked 30m ago"), "{screen}");
}

/// NEX-151: the PR view with every review at its limit (100 approvals,
/// each with GitHub's longest text). The rows above the threads are built
/// again when a second passes (their ages); here every frame is in a new
/// second, so every frame builds them. At 200 columns in two columns,
/// and at 150 in one (NEX-294): the narrower facts column wraps more.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_pr_view_with_every_review_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut wide) = queue::app_with_every_review();
    // The Checked block lists the reviews (#856): else the gate times
    // one `not known` row.
    let checked = queue::every_review_view().checked.unwrap();
    assert!(checked.reviews.known().is_some(), "{:?}", checked.reviews);
    since_a_visit(&mut app, &mut wide);
    let narrow = ratatui::Terminal::with_options(
        ratatui::backend::CrosstermBackend::new(std::io::sink()),
        ratatui::TerminalOptions {
            viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 150, 50)),
        },
    )
    .unwrap();
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    for (columns, mut term) in [("two columns", wide), ("one column", narrow)] {
        let times: Vec<Duration> = (0..200)
            .map(|i| {
                app.set_now(queue::NOW + (i as i64 + 1) * 1_000);
                let start = Instant::now();
                app.handle_key(KeyEvent::from(keys[i % keys.len()]));
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                start.elapsed()
            })
            .collect();
        within_budget(
            &format!("pr view with every review, {columns}: key to frame"),
            times,
        );
    }
}

/// #669, #891: the PR view with every review at its limit, in review
/// (beside the review wait of 100 merged PRs), merged at main CI and
/// while unreleased, with the number of each stage under its Path.
/// The rows above the threads, that row with them, are built again in
/// each new second; here every frame is in one. The numbers come with
/// the read: the frame reads nothing.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_pr_view_with_the_numbers_that_wait_repaints_within_budget() {
    use gic_core::main_ci_time::{Expected, PushList, PushRun, Waiting};
    use gic_core::standing::{MainCi, Stage, Standing, Track};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_every_review();
    const DAY: i64 = 86_400_000;
    let read = queue::NOW - 60_000;
    // 20 green landings in 10 days, and the waiting commit's run.
    let mut runs: Vec<PushRun> = (0..20u64)
        .map(|i| {
            let at = read - (i as i64 + 1) * DAY / 2;
            PushRun {
                repo_db_id: 1,
                run_id: i + 1,
                workflow_id: 1,
                head_sha: format!("{:040x}", i + 1),
                created_at_ms: at,
                attempt: 1,
                status: "completed".into(),
                first_started_ms: Some(at + 5_000),
                first_ended_ms: Some(at + 600_000 + i as i64 * 30_000),
                first_conclusion: Some("success".into()),
            }
        })
        .collect();
    runs.push(PushRun {
        run_id: 999,
        head_sha: "b".repeat(40),
        created_at_ms: queue::NOW - 720_000,
        status: "in_progress".into(),
        first_started_ms: None,
        first_ended_ms: None,
        first_conclusion: None,
        ..runs[0].clone()
    });
    let list = PushList {
        start_ms: Some(read - 40 * DAY),
        read_ms: Some(read),
        retention: gic_core::ci::Retention::of(90),
    };
    let waiting = Waiting {
        ci_oid: "b".repeat(40),
        landed_at_ms: queue::NOW - 840_000,
    };
    let ci = Expected::of(&runs, list, Some(&waiting), queue::NOW).unwrap();
    assert!(matches!(ci, Expected::Usual(_)), "{ci:?}");
    // 5 stable releases a week apart.
    let tags: Vec<gic_core::landed::StoredTag> = (0..5i64)
        .map(|i| gic_core::landed::StoredTag {
            tag: gic_core::landed::Tag {
                name: format!("v2.9{i}.0"),
                commit_oid: "9".repeat(40),
                at_ms: read - 2 * DAY - (4 - i) * 7 * DAY,
                prerelease: false,
                latest: false,
            },
            moving: false,
            base_seq: Some(20 + i),
            branch_point: None,
        })
        .collect();
    let state = gic_core::landed::TagState {
        bare: None,
        source: Some(gic_core::landed::TagSource::Releases),
        synced_ms: Some(read),
        complete_from_ms: Some(read - 31 * DAY),
        only_prereleases: false,
    };
    let rhythm = gic_core::release_rhythm::of(tags.iter().map(|t| (1, t)), &state);
    // #891: the newest 100 merged PRs, the most one read takes.
    let review = {
        use gic_core::review_wait::{MergedPr, Read, Review, StoredPr, Wait};
        let prs: Vec<StoredPr> = (1..=100u64)
            .map(|i| {
                let created = read - DAY - i as i64 * 3_600_000;
                StoredPr {
                    repo_db_id: 1,
                    pr: MergedPr {
                        number: i,
                        created_at_ms: created,
                        merged_at_ms: created + DAY / 2,
                        author: Some("author".into()),
                        switches: Vec::new(),
                        switches_total: 0,
                        reviews: vec![Review {
                            login: Some("reviewer".into()),
                            kind: gic_proto::AuthorKind::User,
                            state: "APPROVED".into(),
                            at_ms: Some(created + i as i64 * 60_000),
                        }],
                        reviews_total: 1,
                    },
                }
            })
            .collect();
        let window = gic_core::stats::Window {
            from_ms: read - 30 * DAY,
            to_ms: read,
        };
        let last = Read {
            branch: "main".into(),
            window: Some(window),
            whole: true,
            read_ms: read,
        };
        Wait::of(&prs, Some(&last), "main").unwrap()
    };
    assert!(
        matches!(review, gic_core::review_wait::Wait::Usual(_)),
        "{review:?}"
    );
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    for (stage, says) in [
        (Stage::Review, "merged PRs here"),
        (Stage::MainCi, "usually done by"),
        (Stage::Unreleased, "new release lines about every"),
    ] {
        let mut view = queue::every_review_view();
        if stage == Stage::Review {
            view.review_wait = Some(review.clone());
        } else {
            view.summary.state = gic_proto::PrState::Merged;
        }
        view.standing = Some(Standing {
            stage,
            track: Track::On,
            ci: MainCi::NotKnown,
            ci_unknown: None,
            since_ms: Some(queue::NOW - 840_000),
            as_of_ms: Some(queue::NOW),
            old_ms: None,
            old_after_ms: None,
            release: None,
            via: None,
            prerelease: None,
        });
        view.main_ci_time = Some(ci.clone());
        view.landing = Some(gic_core::landed::PrLanding {
            branch: Some("main".into()),
            synced: true,
            rhythm: Some(rhythm.clone()),
            ..Default::default()
        });
        app.update(&gic_core::session::Update::Pr(Box::new(view)));
        let mut shown =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        app.handle_key(KeyEvent::from(KeyCode::Char('g')));
        shown.draw(|f| app.render(f)).unwrap();
        let screen = shown.backend().to_string();
        assert!(screen.contains(says), "{stage:?}: {screen}");
        let times: Vec<Duration> = (0..200)
            .map(|i| {
                app.set_now(queue::NOW + (i as i64 + 1) * 1_000);
                let start = Instant::now();
                app.handle_key(KeyEvent::from(keys[i % keys.len()]));
                draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                start.elapsed()
            })
            .collect();
        within_budget(
            &format!("pr view with its number at {stage:?}: key to frame"),
            times,
        );
    }
}

/// NEX-409: the PR view with every review at its limit, as a new read
/// turns CI red and brings a new review and 8 new comments, in the full
/// colour tier: each frame of their tints' fade builds the rows above
/// the threads again.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_pr_view_with_fading_facts_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_every_review();
    app.set_background(
        Some(gic_tui::theme::Background::Dark),
        Some(gic_tui::theme::Colours {
            fg: [0xdc; 3],
            bg: [0x15, 0x19, 0x1f],
        }),
    );
    let mut view = queue::every_review_view();
    view.summary.details.as_mut().unwrap().ci_state = Some(gic_proto::CiState::Pending);
    app.update(&gic_core::session::Update::Pr(Box::new(view.clone())));
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    view.summary.details.as_mut().unwrap().ci_state = Some(gic_proto::CiState::Failure);
    let d = view.detail.as_mut().unwrap();
    let mut review = d.reviews[0].clone();
    review.author_login = Some("reviewer-new".into());
    d.reviews.push(review);
    let c = d.conversation.as_mut().unwrap();
    for (i, comment) in c.comments.iter_mut().rev().take(8).enumerate() {
        comment.db_id = 9_000 + i as u64;
        comment.created_at_ms = queue::NOW + i as i64;
    }
    c.total += 8;
    app.update(&gic_core::session::Update::Pr(Box::new(view)));
    // The CI line is tinted: else the gate times no tint.
    let mut shown = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    shown.draw(|f| app.render(f)).unwrap();
    let buf = shown.backend().buffer();
    let tinted = (0..50).any(|y| {
        let row: String = (0..200).map(|x| buf[(x, y)].symbol()).collect();
        row.starts_with(" CI ")
            && row.contains(" failing")
            && buf[(2, y)].bg != ratatui::style::Color::Reset
    });
    assert!(tinted, "the CI line is tinted");
    fading("pr view: fading facts", &mut app, &mut term);
}

/// NEX-31: the CI view at its limit: 2,000 checks (20 pages of 100, the
/// most a detail fetch stores) in 20 workflows. Their arrival, which
/// groups and sorts them on the UI loop, and every key fit the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_ci_view_repaints_within_budget() {
    use gic_core::cache::{CheckKind, CheckRecord, PrDetailView, PrView};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Char('C')));
    let checks: Vec<CheckRecord> = (0..2_000u64)
        .map(|i| CheckRecord {
            app_id: None,
            is_required: None,
            key: format!("run:{i}"),
            kind: CheckKind::Run,
            name: format!("job {i} (ubuntu-latest, stable)"),
            workflow: Some(format!("Workflow {}", i % 20)),
            event: Some("pull_request".into()),
            status: Some("COMPLETED".into()),
            conclusion: Some(if i % 7 == 0 { "FAILURE" } else { "SUCCESS" }.into()),
            started_at_ms: Some(1_000),
            completed_at_ms: Some(61_000),
            url: None,
            attempt: None,
            description: None,
        })
        .collect();
    let view = PrView {
        drift: None,
        standing: None,
        summary: queue::pr(0),
        body: String::new(),
        code: Default::default(),
        doc: std::sync::Arc::new(gic_core::markdown::Doc::parse("")),
        node_id: "PR_0".into(),
        since_review: None,
        landing: None,
        detail: Some(PrDetailView {
            pending_review: None,
            asks: None,
            base_oid: None,
            ci_state: None,
            life: None,
            stack_layers: None,
            fetched_at_ms: 1,
            pr_updated_at_ms: None,
            checks_at_ms: 1,
            // Known, so that each read compares what is gone.
            head_sha: Some("abc".into()),
            checks_total: checks.len() as u64,
            // Each with a bar (NEX-263).
            check_medians: vec![
                Some(gic_core::cache::CheckMedian {
                    ms: 60_000,
                    p90_ms: None,
                    runs: 10,
                });
                checks.len()
            ],
            run_again: Vec::new(),
            checks,
            events_known: true,
            merge: None,
            reviews: vec![],
            requested_reviewers: vec![],
            requested_total: 0,
            threads: vec![],
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: None,
            opinions: None,
            conversation: None,
        }),
        files: None,
        overlap: None,
        checked: None,
        main_ci_time: None,
        review_wait: None,
    };
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            app.update(&gic_core::session::Update::Pr(Box::new(view.clone())));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let first_arrival = arrivals[0];
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    eprintln!("ci view: arrival first {first_arrival:?}");
    within_budget("ci view: arrival", arrivals);
    within_budget("ci view: key to frame", times);
    // Founder, 2026-12-10: the checks that passed are folded; `b` opens
    // them, and every check has its row. Each key fits both ways.
    let drawn = |app: &gic_tui::app::App| {
        let mut check =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        check.backend().to_string()
    };
    assert!(drawn(&app).contains("passed · b shows them"));
    let folds: Vec<Duration> = (0..41)
        .map(|_| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(KeyCode::Char('b')));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("ci view: folds", folds);
    let screen = drawn(&app);
    assert!(!screen.contains("b shows them") && screen.contains("median 1m 00s"));
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("ci view: unfolded, key to frame", times);
    app.handle_key(KeyEvent::from(KeyCode::Char('b')));
    // Half of the checks are gone from a read, then back in the next.
    let mut half = view.clone();
    let d = half.detail.as_mut().unwrap();
    d.checks.truncate(1_000);
    d.check_medians.truncate(1_000);
    d.checks_total = 1_000;
    let lost: Vec<Duration> = (0..20)
        .map(|_| {
            app.update(&gic_core::session::Update::Pr(Box::new(view.clone())));
            let fewer = gic_core::session::Update::Pr(Box::new(half.clone()));
            let start = Instant::now();
            app.update(&fewer);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    assert!(drawn(&app).contains("1000 checks gone"));
    within_budget("ci view: checks gone", lost);
    app.update(&gic_core::session::Update::Pr(Box::new(view.clone())));
    // NEX-389: `/` at the same limit.
    let arrive = gic_core::session::Update::Pr(Box::new(view.clone()));
    filter_budget(
        "ci view",
        &mut app,
        &mut term,
        ("job 1", "job 1 ("),
        &arrive,
    );
    // NEX-409: 8 checks fail in a new read, in the full colour tier:
    // each frame of their tints' fade, with keys between. The `/` filter
    // stays: the 8 are among the rows it shows.
    app.set_background(
        Some(gic_tui::theme::Background::Dark),
        Some(gic_tui::theme::Colours {
            fg: [0xdc; 3],
            bg: [0x15, 0x19, 0x1f],
        }),
    );
    let mut failed = view;
    let d = failed.detail.as_mut().unwrap();
    let shown = |c: &gic_core::cache::CheckRecord| {
        c.name.starts_with("job 1")
            && c.workflow.as_deref() == Some("Workflow 0")
            && c.conclusion.as_deref() == Some("SUCCESS")
    };
    for c in d.checks.iter_mut().filter(|c| shown(c)).take(8) {
        c.conclusion = Some("FAILURE".into());
    }
    app.update(&gic_core::session::Update::Pr(Box::new(failed)));
    // The top: the first group, where the 8 now fail.
    app.handle_key(KeyEvent::from(KeyCode::Char('g')));
    fading("ci view: fading checks", &mut app, &mut term);
}

/// NEX-268: every comment count of the full list moved: the sync and each
/// key with the arrows on screen fit the budget. Then 8 counts moved: each
/// frame of their fade, with a key.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_moved_counts_of_a_full_list_repaint_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.set_background(
        Some(gic_tui::theme::Background::Dark),
        Some(gic_tui::theme::Colours {
            fg: [0xdc; 3],
            bg: [0x15, 0x19, 0x1f],
        }),
    );
    // Without the preview the list shows CMT.
    app.handle_key(KeyEvent::from(KeyCode::Char('p')));
    let rows = |more: u64, moved: u64| {
        let prs = (0..gic_core::session::LIST_LIMIT as u64).map(|i| {
            let mut p = queue::pr(i);
            p.comments_count += if i < moved { more } else { 0 };
            p
        });
        queue::review_queue(prs.collect())
    };
    let all = u64::MAX;
    app.update(&rows(0, all));
    let arrivals: Vec<Duration> = (1..=20)
        .map(|n| {
            let read = rows(n % 2 + 1, all);
            let start = Instant::now();
            app.update(&read);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let shown = check.backend().to_string();
    let arrows = shown.matches(['⇡', '⇣']).count();
    assert!(arrows > 30, "{arrows} arrows on screen");
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("moved counts: arrival", arrivals);
    within_budget("moved counts: key to frame", times);
    // 8 counts went down: their cells fade.
    app.handle_key(KeyEvent::from(KeyCode::Char('g')));
    app.update(&rows(9, 8));
    app.update(&rows(8, 8));
    fading("moved counts: fading", &mut app, &mut term);
}

/// NEX-268: the badge pulses over the full list: each frame of the pulse,
/// with a key, fits the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_badges_pulse_repaints_within_budget() {
    use gic_core::session::Update;
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.set_background(
        Some(gic_tui::theme::Background::Dark),
        Some(gic_tui::theme::Colours {
            fg: [0xdc; 3],
            bg: [0x15, 0x19, 0x1f],
        }),
    );
    app.update(&Update::RedMains(vec![gic_core::ci::RedMain {
        repo: "org/api-gateway".into(),
        since_ms: Some(queue::NOW - 60_000),
        synced_at_ms: Some(queue::NOW),
    }]));
    // That it ends is asserted in `render.rs`: here the preview asks for
    // frames too.
    let keys = [KeyCode::Char('j'), KeyCode::Char('k')];
    let steps = gic_tui::fx::PULSE_STEPS * gic_tui::fx::PULSE_CYCLES;
    let step_ms = gic_tui::fx::PULSE_MS / gic_tui::fx::PULSE_STEPS;
    let mut times = Vec::new();
    for run in 0..4 {
        app.update(&Update::MainTurnedRed);
        for step in 0..=steps {
            let now = queue::NOW + run * 10_000 + step * step_ms;
            app.set_now(now);
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[step as usize % 2]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            times.push(start.elapsed());
            let next = app.next_frame_ms();
            let due = next.is_some_and(|at| at <= now + step_ms);
            assert!(due || step == steps, "step {step}: the pulse runs");
        }
    }
    within_budget("badge pulse: key to frame", times);
}

/// Frames every 100 ms through the hold and the fade of the tints a read
/// started (NEX-409), with keys between: each fits the budget, and no
/// frame is due after.
fn fading(what: &str, app: &mut gic_tui::app::App, term: &mut queue::Sink) {
    let start_ms = queue::NOW;
    draw_synced(term, |f| app.render_linked(f)).unwrap();
    assert!(app.next_frame_ms().is_some(), "{what}: the tints run");
    let keys = [KeyCode::Char('j'), KeyCode::Char('k')];
    let mut times = Vec::new();
    for i in 0..40 {
        app.set_now(start_ms + i * 100);
        let start = Instant::now();
        app.handle_key(KeyEvent::from(keys[i as usize % 2]));
        draw_synced(term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
    }
    within_budget(what, times);
}

/// NEX-32: `:search` at its limit: 200 PR hits, each with a long snippet,
/// and 200 landed commits.
/// Their arrival and every key, typing included, fit the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_search_repaints_within_budget() {
    use gic_core::search::{CommitHit, Field, Found, Hit, Part, Snippet};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    for c in ":search token".chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let hits: Vec<Hit> = (0..gic_core::search::LIMIT as u64)
        .map(queue::pr)
        .map(|pr| Hit {
            read_at_ms: pr.fetched_at_ms,
            pr,
            field: Some(Field::Body),
            snippet: Snippet {
                parts: vec![
                    Part {
                        text: "the session ".repeat(4),
                        hit: false,
                    },
                    Part {
                        text: "token".into(),
                        hit: true,
                    },
                    Part {
                        text: " refresh path retries with back-off ".repeat(3),
                        hit: false,
                    },
                ],
                cut_start: true,
                cut_end: true,
            },
            words: true,
            by: None,
            oid: None,
        })
        .collect();
    let commits: Vec<CommitHit> = (0..gic_core::search::LIMIT as u64)
        .map(|i| CommitHit {
            pr_author_association: None,
            repo: format!("example-org/service-{:02}", i % 37),
            oid: format!("{i:040x}"),
            headline: format!("Refresh the session token before it expires ({i})"),
            snippet: Snippet {
                parts: vec![
                    Part {
                        text: "Refresh the session ".into(),
                        hit: false,
                    },
                    Part {
                        text: "token".into(),
                        hit: true,
                    },
                    Part {
                        text: " before it expires".into(),
                        hit: false,
                    },
                ],
                cut_start: false,
                cut_end: false,
            },
            pr: gic_core::landed::PrLink::Pr(100 + i),
            author: None,
            pr_author: None,
            landed_at_ms: queue::NOW - i as i64 * 3_600_000,
            words: true,
        })
        .collect();
    let found = Found {
        total: 5_000,
        hits,
        commits,
        commits_total: 900,
        ..Default::default()
    };
    let arrivals: Vec<Duration> = (1..=20u64)
        .map(|seq| {
            // Each answer is for the newest query the view sent.
            app.handle_key(KeyEvent::from(KeyCode::Char(if seq % 2 == 0 {
                'x'
            } else {
                'y'
            })));
            let update = gic_core::session::Update::Searched {
                seq: seq + 1,
                found: std::sync::Arc::new(found.clone()),
            };
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let first_arrival = arrivals[0];
    let keys = [
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Up,
        KeyCode::Char('z'),
        KeyCode::Backspace,
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    eprintln!("search: arrival first {first_arrival:?}");
    within_budget("search: arrival", arrivals);
    within_budget("search: key to frame", times);
}

/// NEX-31, NEX-162: the `:ci` board at its limit: 1,000 failing PRs
/// (the list limit of the author search), each with a detail of 60
/// checks, 200 red default branches and 1,000 PRs in a merge queue. Its
/// arrival and every key fit the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_ci_board_repaints_within_budget() {
    use gic_core::cache::{CheckKind, CheckRecord, PrDetailView};
    use gic_core::ci::{BoardRow, BranchRow, CiBoard, QueueRow, RedSince};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Char(':')));
    app.handle_key(KeyEvent::from(KeyCode::Char('c')));
    app.handle_key(KeyEvent::from(KeyCode::Char('i')));
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let checks: Vec<CheckRecord> = (0..60u64)
        .map(|i| CheckRecord {
            app_id: None,
            is_required: None,
            key: format!("run:{i}"),
            kind: CheckKind::Run,
            name: format!("job {i} (ubuntu-latest, stable)"),
            workflow: Some(format!("Workflow {}", i % 6)),
            event: Some("pull_request".into()),
            status: Some("COMPLETED".into()),
            conclusion: Some(if i % 7 == 0 { "FAILURE" } else { "SUCCESS" }.into()),
            started_at_ms: Some(1_000),
            completed_at_ms: Some(61_000),
            url: None,
            attempt: None,
            description: None,
        })
        .collect();
    let detail = PrDetailView {
        pending_review: None,
        asks: None,
        base_oid: None,
        ci_state: None,
        life: None,
        stack_layers: None,
        fetched_at_ms: 1,
        pr_updated_at_ms: None,
        checks_at_ms: 1,
        head_sha: None,
        checks_total: checks.len() as u64,
        check_medians: Vec::new(),
        run_again: Vec::new(),
        checks,
        events_known: true,
        merge: None,
        reviews: vec![],
        requested_reviewers: vec![],
        requested_total: 0,
        threads: vec![],
        threads_total: 0,
        thread_commits: Default::default(),
        merge_oid: None,
        opinions: None,
        conversation: None,
    };
    let tip = |i: usize| gic_core::landed::LandedRow {
        closes: Vec::new(),
        followed: None,
        reverted_at_ms: None,
        repo_db_id: 1,
        mapped_seq: 1,
        new: false,
        seq: None,
        rewritten: false,
        released_after_ms: None,
        fetched_at_ms: 0,
        repo: format!("org/repo-{i}"),
        oid: format!("{i:040x}"),
        headline: "Merge pull request #1 from org/branch".into(),
        author_login: Some("lena".into()),
        landed_at_ms: queue::NOW - i as i64 * 60_000,
        kind: "pr_merge".into(),
        actor_login: None,
        position: 0,
        pr: gic_core::landed::PrLink::Pr(1),
        ci: gic_core::landed::Ci::Fail,
        failed: (0..8).map(|w| format!("Workflow {w}")).collect(),
        release: gic_core::landed::Release::Unknown,
        red: vec![],
        reverts: gic_core::landed::RevertLink::None,
        reverts_also: Vec::new(),
        reverted_by: gic_core::landed::RevertLink::None,
        revert: gic_core::landed::RevertState::None,
        retention: gic_core::ci::Retention::default(),
        pr_facts: Some(gic_core::landed::PrFacts {
            title: "Rewrite the session cache to keep tokens per account".into(),
            author_login: Some("sam".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            person_reviewed: None,
        }),
        size: None,
        ci_on: None,
        cancelled: vec![],
        checks: Vec::new(),
        passed_on_retry: vec![],
        retry_not_known: false,
        timing: Default::default(),
        failed_checks: Vec::new(),
        stable: None,
    };
    let board = CiBoard {
        mine: (0..gic_core::session::LIST_LIMIT as u64)
            .map(|i| {
                let mut pr = queue::pr(i);
                let mut detail = detail.clone();
                // Checks of the row's head and state: their counts show
                // after the state (founder, 2026-12-10).
                if let Some(d) = pr.details.as_mut() {
                    d.head_sha = Some("abc".into());
                    detail.head_sha = d.head_sha.clone();
                    detail.ci_state = Some(d.ci_state);
                }
                BoardRow {
                    pr,
                    ci: gic_proto::CiState::Failure,
                    detail: Some(detail),
                }
            })
            .collect(),
        mine_total: gic_core::session::LIST_LIMIT,
        // Synced, so each arrival compares its rows with the ones before.
        mine_sync: Some(gic_core::cache::SyncStatus {
            last_attempt_at_ms: queue::NOW,
            last_synced_at_ms: Some(queue::NOW),
            last_synced_end_ms: None,
            complete: Some(true),
            read_all: Some(true),
            total: Some(gic_core::session::LIST_LIMIT as u64),
            last_error: None,
            next_allowed_at_ms: None,
            hidden: None,
            waiting_error: None,
            asks_error: None,
            since_error: None,
            links_error: None,
        }),
        landed_synced_at_ms: Some(queue::NOW),
        red: (0..200)
            .map(|i| BranchRow {
                tip: tip(i),
                newer: 3,
                red_since: RedSince::Commit {
                    oid: "7".repeat(40),
                    at_ms: Some(queue::NOW - 3_600_000),
                },
            })
            .collect(),
        branches: 200,
        queue: (0..gic_core::session::LIST_LIMIT as u64)
            .map(|i| QueueRow {
                pr: queue::pr(i),
                entry: gic_core::merge::QueueEntry {
                    position: i as u32 + 1,
                    state: "QUEUED".into(),
                    eta_secs: Some(600),
                },
                read_at_ms: queue::NOW,
            })
            .collect(),
        ..CiBoard::default()
    };
    // The session builds each board off the UI loop, and the view hands
    // the one before to a thread that frees it.
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let update = gic_core::session::Update::CiBoard(std::sync::Arc::new(board.clone()));
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let first_arrival = arrivals[0];
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    eprintln!("ci board: arrival first {first_arrival:?}");
    within_budget("ci board: arrival", arrivals);
    within_budget("ci board: key to frame", times);
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(screen.contains("✗ 9 ✓ 51"), "{screen}");
    facet_budget(&mut app, &mut term);
    // NEX-159: `/` with the view's own fields, typed at the list limit.
    within_budget(
        "ci board filter key to frame",
        typed_filter(
            &mut app,
            &mut term,
            "-kind:branch ci:fail|running @author org:example",
        ),
    );
}

/// NEX-31: a job's log at its limit: the last 4 MiB read, about 30,000
/// lines. Its arrival (laid out before it reaches the UI loop) and every
/// key, errors included, fit the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_job_log_repaints_within_budget() {
    let _serial = serial();
    let mut text = String::with_capacity(4 * 1024 * 1024);
    let mut i = 0;
    while text.len() < 4 * 1024 * 1024 - 200 {
        let line = if i % 500 == 499 {
            "##[error]Process completed with exit code 1.".to_owned()
        } else {
            format!(
                "\tgithub.com/org/app/pkg{i} some test output line {} with more words",
                "x".repeat(i % 80)
            )
        };
        text.push_str(&format!("2026-09-24T10:02:31.0200000Z {line}\n"));
        i += 1;
    }
    // NEX-413: `/` over every row; `pkg12` keeps a few hundred.
    job_log_budget(text, Some(("pkg12", "pkg12")));
}

/// NEX-413: the most rows 4 MiB can hold: each line only its time and a
/// few words, about 110,000 rows. `/` compares each on every key.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_filter_key_in_a_log_of_short_lines_repaints_within_budget() {
    let _serial = serial();
    let mut text = String::with_capacity(4 * 1024 * 1024);
    let mut i = 0;
    while text.len() < 4 * 1024 * 1024 - 200 {
        text.push_str(&format!("2026-09-24T10:02:31.0200000Z ok {i}\n"));
        i += 1;
    }
    job_log_budget(text, Some(("ok 4", "ok 4")));
}

/// CI can print a large JSON value or minified source on one line. The
/// same 4 MiB window must fit as one ASCII line or many short lines.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_long_log_line_repaints_within_budget() {
    let _serial = serial();
    // NEX-413 review: `/x` matches each of its 4 million chars; the
    // search takes one step per row, not one per match.
    job_log_budget("x".repeat(4 * 1024 * 1024), Some(("x", "x")));
}

/// NEX-146: one non-ASCII character before the screen's edge, as a test
/// reporter's `✓` before a long JSON payload, must not make the frame
/// measure the whole line. Emoji and a screen of 100 KB lines too.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_long_unicode_log_line_repaints_within_budget() {
    let _serial = serial();
    job_log_budget(format!("✓ {}", "x".repeat(4 * 1024 * 1024)), None);
    job_log_budget("🚀".repeat(1024 * 1024), None);
    job_log_budget("界面".repeat(700 * 1024), None);
    let line = format!("✓ {}\n", "x".repeat(100 * 1024));
    job_log_budget(line.repeat(41), None);
}

/// The log of `text` opened, then each key timed; with `filter` (the
/// text typed, a text the screen shows with it), `/` too (NEX-413).
fn job_log_budget(text: String, filter: Option<(&str, &str)>) {
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Char('C')));
    let checks = vec![gic_core::cache::CheckRecord {
        app_id: None,
        is_required: None,
        key: "run:9".into(),
        kind: gic_core::cache::CheckKind::Run,
        name: "test".into(),
        workflow: Some("CI".into()),
        event: Some("pull_request".into()),
        status: Some("COMPLETED".into()),
        conclusion: Some("FAILURE".into()),
        started_at_ms: Some(1),
        completed_at_ms: Some(2),
        url: None,
        attempt: None,
        description: None,
    }];
    app.update(&gic_core::session::Update::Pr(Box::new(
        gic_core::cache::PrView {
            drift: None,
            standing: None,
            summary: queue::pr(0),
            body: String::new(),
            code: Default::default(),
            doc: std::sync::Arc::new(gic_core::markdown::Doc::parse("")),
            node_id: "PR_0".into(),
            since_review: None,
            landing: None,
            detail: Some(gic_core::cache::PrDetailView {
                pending_review: None,
                asks: None,
                base_oid: None,
                ci_state: None,
                life: None,
                stack_layers: None,
                fetched_at_ms: 1,
                pr_updated_at_ms: None,
                checks_at_ms: 1,
                head_sha: None,
                checks_total: 1,
                check_medians: Vec::new(),
                run_again: Vec::new(),
                checks,
                events_known: true,
                merge: None,
                reviews: vec![],
                requested_reviewers: vec![],
                requested_total: 0,
                threads: vec![],
                threads_total: 0,
                thread_commits: Default::default(),
                merge_oid: None,
                opinions: None,
                conversation: None,
            }),
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        },
    )));
    app.handle_key(KeyEvent::from(KeyCode::Char('l')));
    let rows = std::sync::Arc::new(gic_core::ci_log::LogRows::new(&gic_core::ci::JobLog {
        total: text.len() as u64,
        bytes: text.into_bytes(),
        start: 0,
    }));
    eprintln!(
        "log: {} rows, {} errors",
        rows.rows.len(),
        rows.errors.len()
    );
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            app.update(&gic_core::session::Update::JobLog {
                job_id: 9,
                log: rows.clone(),
            });
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let first_arrival = arrivals[0];
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('n'),
        KeyCode::Char('t'),
        KeyCode::Char('G'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..300)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    eprintln!("log view: arrival first {first_arrival:?}");
    within_budget("log view: arrival", arrivals);
    within_budget("log view: key to frame", times);
    if let Some(filter) = filter {
        let arrive = gic_core::session::Update::JobLog {
            job_id: 9,
            log: rows,
        };
        filter_budget("log view", &mut app, &mut term, filter, &arrive);
    }
}

/// The most a read gives a PR (NEX-261): 3 issues, each closed by 10
/// open PRs, so each row has 3 group lines under it.
fn with_groups(mut pr: gic_core::cache::PrSummary) -> gic_core::cache::PrSummary {
    use gic_core::links::{ISSUES_READ, Issue, LinkingPr, Links, PRS_READ};
    let linking = |n: usize| LinkingPr {
        node_id: format!("PR_{n}"),
        repo: "example-org/service-01".into(),
        number: 20_000 + n as u64,
        title: "Retry token refresh on 401 with a backoff that grows".into(),
        author: Some("copilot-swe-agent".into()),
        author_kind: gic_proto::AuthorKind::Bot,
        draft: n.is_multiple_of(2),
        created_at_ms: queue::NOW,
        review: Some(None),
        ci: Some(Some(gic_proto::CiState::Pending)),
        row: None,
        head_oid: None,
    };
    if let Some(d) = pr.details.as_mut() {
        d.links = Some((
            Links {
                issues: (0..ISSUES_READ)
                    .map(|i| Issue {
                        repo: "example-org/tracker".into(),
                        number: 4_000 + i as u64,
                        prs: (0..PRS_READ).map(linking).collect(),
                        more: true,
                    })
                    .collect(),
                more_issues: true,
            },
            queue::NOW,
        ));
    }
    pr
}

/// NEX-64: `:next` at its limit, three searches of `LIST_LIMIT` PRs each
/// with two reasons, and 3 groups each (NEX-261). Its arrival and every
/// key fit the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_next_view_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let shown = open_full_next(&mut app, true);
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let update = gic_core::session::Update::Next {
                shown: std::sync::Arc::clone(&shown),
                syncing: false,
                problem: None,
            };
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let first_arrival = arrivals[0];
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('Z'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    eprintln!("next: arrival first {first_arrival:?}");
    within_budget("next: arrival", arrivals);
    within_budget("next: key to frame", times);
    facet_budget(&mut app, &mut term);
    // NEX-159: `/` with the view's own fields, typed at the list limit.
    within_budget(
        "next filter key to frame",
        typed_filter(
            &mut app,
            &mut term,
            "reason:review-requested|re-review -is:new ci:fail org:example",
        ),
    );
}

/// NEX-438: the Following tab at its limit, with the longest words, as
/// the list and beside its preview. Its arrival and every key fit the
/// budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_following_tab_repaints_within_budget() {
    use gic_core::followed::{FollowedRow, FollowedView, LIMIT, What};
    use gic_core::standing::{Follow, MainCi, Off, Stage, Standing, Track, Unknown};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let rows: Vec<FollowedRow> = (0..LIMIT as u64)
        .map(|i| {
            let number = 10_000 + i;
            let track = match i % 3 {
                0 => Track::Off(Off::LeftQueue(Some("failed checks ".repeat(20)))),
                1 => Track::Unknown(Unknown::NotLanded),
                _ => Track::On,
            };
            let repo = format!("example-org-{}/service-{:02}", i % 7, i % 40);
            let what = if i % 5 == 0 {
                let mut issue = full_issue(i as usize);
                issue.id.number = number;
                issue.record.number = number;
                What::Issue(issue.id.clone(), Some(Box::new(issue)))
            } else {
                let mut pr = queue::pr(i);
                pr.id.number = number;
                pr.title = "Retry token refresh on 401 with a backoff that grows ".repeat(5);
                What::Pr(pr.id.clone(), Some(Box::new(pr)))
            };
            FollowedRow {
                what,
                repo,
                follow: Follow::Chosen,
                past_end: false,
                title: None,
                standing: Some(Standing {
                    stage: Stage::Queue,
                    track,
                    ci: MainCi::NotKnown,
                    ci_unknown: None,
                    since_ms: Some(queue::NOW - (i as i64 * 7_919 % 500) * 60_000),
                    as_of_ms: Some(queue::NOW),
                    old_ms: (i % 4 == 0).then_some(queue::NOW - 3_600_000),
                    old_after_ms: None,
                    release: None,
                    via: Some(gic_core::standing::Via::MergeQueue),
                    prerelease: None,
                }),
                waits: None,
                fix_row: None,
            }
        })
        .collect();
    let view = std::sync::Arc::new(FollowedView {
        rows,
        read_at_ms: Some(queue::NOW),
        held_out: None,
        problem: None,
    });
    let update = gic_core::session::Update::Followed(view);
    app.update(&update);
    app.handle_key(KeyEvent::from(KeyCode::Char('F')));
    assert_eq!(app.view_name(), "Queue");
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("following: arrival", arrivals);
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Tab,
        KeyCode::Char('F'),
        KeyCode::Char('p'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("following: key to frame", times);
}

/// #670: the queue with as many followed changes off track as the limit
/// holds, each a row with the words of its standing, and the top line's
/// count of them. Core's queue, the arrival of both and every key fit the
/// budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_next_full_of_changes_off_track_repaints_within_budget() {
    use gic_core::followed::{FollowedRow, FollowedView, LIMIT, What};
    use gic_core::next::{Inputs, Shown, derive};
    use gic_core::standing::{Follow, MainCi, Off, Stage, Standing, Track};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let mut shown = (*open_full_next(&mut app, false)).clone();
    // After the queue's PRs: each is a row of its own.
    let from = 3 * gic_core::session::LIST_LIMIT as u64;
    let rows: Vec<FollowedRow> = (from..from + LIMIT as u64)
        .map(|i| {
            let mut pr = queue::pr(i);
            pr.state = gic_proto::PrState::Merged;
            let why = match i % 3 {
                0 => Off::MainRedSince,
                1 => Off::MainFailing,
                _ => Off::Reverted(Some(i)),
            };
            FollowedRow {
                repo: pr.pr_ref.full_name.clone(),
                what: What::Pr(pr.id.clone(), Some(Box::new(pr))),
                follow: Follow::Chosen,
                past_end: false,
                title: None,
                standing: Some(Standing {
                    stage: Stage::Unreleased,
                    track: Track::Off(why),
                    ci: MainCi::Failed,
                    ci_unknown: None,
                    since_ms: Some(queue::NOW - i as i64 * 1_000),
                    as_of_ms: Some(queue::NOW),
                    old_ms: None,
                    old_after_ms: None,
                    release: None,
                    via: None,
                    prerelease: None,
                }),
                waits: None,
                fix_row: None,
            }
        })
        .collect();
    let view = std::sync::Arc::new(FollowedView {
        rows,
        read_at_ms: Some(queue::NOW),
        held_out: Some(0),
        problem: None,
    });
    let inputs = Inputs {
        followed: Some(std::sync::Arc::clone(&view)),
        ..Inputs::default()
    };
    // Core derives the rows off the UI loop; they must not hold it either.
    let mut derived = Vec::new();
    let mut off = Vec::new();
    for _ in 0..20 {
        let inputs = inputs.clone();
        let start = Instant::now();
        off = derive(inputs, queue::NOW).rows;
        derived.push(start.elapsed());
    }
    within_budget("next, off track: core's rows", derived);
    assert_eq!(off.len(), LIMIT);
    shown.queue.rows.extend(off);
    let shown: std::sync::Arc<Shown> = std::sync::Arc::new(shown);
    let followed = gic_core::session::Update::Followed(view);
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let next = gic_core::session::Update::Next {
                shown: std::sync::Arc::clone(&shown),
                syncing: false,
                problem: None,
            };
            let start = Instant::now();
            app.update(&followed);
            app.update(&next);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("next, off track: arrival", arrivals);
    let keys = [
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::PageUp,
        KeyCode::Char('j'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("next, off track: key to frame", times);
}

/// NEX-440: the Shipped tab with a census of 5,000 PRs (a busy account's
/// 90 days held about 2,000; doc 72), every outcome, long titles and
/// repo names. Its arrival, the moves, the `f` picker and a typed filter
/// fit the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_shipped_tab_repaints_within_budget() {
    use gic_core::cache::RepoRecord;
    use gic_core::shipped::{CensusPr, Kind, Listed, Row, Search, Stored};
    use gic_core::standing::{MainCi, Off, Stage, Standing, Track, Unknown};
    use gic_proto::PrState;
    const ROWS: u64 = 5_000;
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let rows: Vec<Row> = (0..ROWS)
        .map(|i| {
            let (state, stage, track) = match i % 6 {
                0 => (PrState::Merged, Stage::Released, Track::On),
                1 => (
                    PrState::Merged,
                    Stage::Unreleased,
                    Track::Off(Off::MainRedSince),
                ),
                2 => (
                    PrState::Merged,
                    Stage::Landed,
                    Track::Unknown(Unknown::ReleaseNotKnown),
                ),
                3 => (
                    PrState::Open,
                    Stage::Review,
                    Track::Off(Off::ChecksFail(Some(3))),
                ),
                4 => (PrState::Open, Stage::Review, Track::On),
                _ => (PrState::Closed, Stage::Closed, Track::On),
            };
            let listed = Listed {
                merged: state == PrState::Merged,
                closed: state == PrState::Closed,
                created: true,
                open_before: false,
            };
            let repo_id = 1 + i % 40;
            let full_name = format!(
                "example-org-{}/service-with-a-long-name-{repo_id:02}",
                i % 7
            );
            Row {
                id: gic_proto::PrId {
                    host: gic_proto::Host::github_com(),
                    repo_db_id: repo_id,
                    number: 10_000 + i,
                },
                pr: CensusPr {
                    repo: RepoRecord {
                        db_id: repo_id,
                        node_id: format!("R_{repo_id}"),
                        full_name: full_name.clone(),
                        is_private: false,
                    },
                    number: 10_000 + i,
                    node_id: format!("PR_{i}"),
                    url: format!("https://github.com/{full_name}/pull/{}", 10_000 + i),
                    state,
                    is_draft: false,
                    created_at_ms: queue::NOW - (i as i64 * 7_919 % 90) * 86_400_000,
                    merged_at_ms: (state == PrState::Merged)
                        .then_some(queue::NOW - i as i64 * 60_000),
                    closed_at_ms: (state != PrState::Open)
                        .then_some(queue::NOW - i as i64 * 60_000),
                    head_ref: Some(format!("codex/fix-{i}")),
                    base_ref: Some("main".into()),
                    merge_oid: None,
                    labels: vec!["agent".into(), format!("area-{}", i % 30)],
                    labels_whole: true,
                },
                listed,
                standing: Some(Standing {
                    stage,
                    track,
                    ci: MainCi::Passed,
                    ci_unknown: None,
                    since_ms: Some(queue::NOW - (i as i64 * 7_919 % 500) * 60_000),
                    as_of_ms: Some(queue::NOW),
                    old_ms: None,
                    old_after_ms: None,
                    release: (stage == Stage::Released).then(|| format!("v2.{}.0", i % 300)),
                    via: None,
                    prerelease: None,
                }),
                release_unknown: false,
                title: (i % 9 != 0)
                    .then(|| "Retry token refresh on 401 with a backoff that grows ".repeat(5)),
                // An approved PR: its row draws the approval mark too.
                open_row: (state == PrState::Open).then(|| Box::new(queue::pr(i * 20 + 1))),
            }
        })
        .collect();
    let search = |kind, n| Search {
        kind,
        total: n,
        read: n,
        hidden: 0,
    };
    let census = std::sync::Arc::new(Stored {
        days: 90,
        from_ms: queue::NOW - 90 * 86_400_000,
        to_ms: queue::NOW,
        read_at_ms: queue::NOW,
        scopes: "repo".into(),
        searches: vec![
            search(Kind::Merged, ROWS / 2),
            search(Kind::Closed, ROWS / 6),
            search(Kind::Created, ROWS),
            search(Kind::OpenBefore, 0),
        ],
        rows,
    });
    let followed = std::sync::Arc::new(gic_core::followed::FollowedView {
        rows: Vec::new(),
        read_at_ms: Some(queue::NOW),
        held_out: Some(0),
        problem: None,
    });
    app.update(&gic_core::session::Update::Followed(followed));
    app.handle_key(KeyEvent::from(KeyCode::Char('F')));
    app.handle_key(KeyEvent::from(KeyCode::Char('4')));
    let update = gic_core::session::Update::Shipped {
        census: Some(census),
        days: 30,
        syncing: false,
        problem: None,
    };
    // The window asked for is the tab's (30 days by default).
    let arrivals = timed_arrivals(&mut app, &mut term, &update);
    within_budget("shipped: arrival", arrivals);
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('f'),
        KeyCode::Esc,
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("shipped: key to frame", times);
    within_budget(
        "shipped filter key to frame",
        typed_filter(
            &mut app,
            &mut term,
            "is:not-seen-in-release service-with-a-long-name-07",
        ),
    );
}

/// #669, #903: the Following tab at its limit, every row waiting on a
/// review, main CI or a release with its repo's number, which its preview
/// says. The numbers come with the read: the frame reads nothing. Its
/// arrival and every key fit the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_following_tab_with_the_numbers_that_wait_repaints_within_budget() {
    use gic_core::followed::{FollowedRow, FollowedView, LIMIT, Waits, What};
    use gic_core::main_ci_time::{Expected, PushList, PushRun, Waiting};
    use gic_core::standing::{Follow, MainCi, Stage, Standing, Track};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    const DAY: i64 = 86_400_000;
    let read = queue::NOW - 60_000;
    // 20 green landings in 10 days, and the waiting commit's run.
    let mut runs: Vec<PushRun> = (0..20u64)
        .map(|i| {
            let at = read - (i as i64 + 1) * DAY / 2;
            PushRun {
                repo_db_id: 1,
                run_id: i + 1,
                workflow_id: 1,
                head_sha: format!("{:040x}", i + 1),
                created_at_ms: at,
                attempt: 1,
                status: "completed".into(),
                first_started_ms: Some(at + 5_000),
                first_ended_ms: Some(at + 600_000 + i as i64 * 30_000),
                first_conclusion: Some("success".into()),
            }
        })
        .collect();
    runs.push(PushRun {
        run_id: 999,
        head_sha: "b".repeat(40),
        created_at_ms: queue::NOW - 720_000,
        status: "in_progress".into(),
        first_started_ms: None,
        first_ended_ms: None,
        first_conclusion: None,
        ..runs[0].clone()
    });
    let list = PushList {
        start_ms: Some(read - 40 * DAY),
        read_ms: Some(read),
        retention: gic_core::ci::Retention::of(90),
    };
    let waiting = Waiting {
        ci_oid: "b".repeat(40),
        landed_at_ms: queue::NOW - 840_000,
    };
    let ci = Expected::of(&runs, list, Some(&waiting), queue::NOW).unwrap();
    assert!(matches!(ci, Expected::Usual(_)), "{ci:?}");
    // 5 stable releases a week apart.
    let tags: Vec<gic_core::landed::StoredTag> = (0..5i64)
        .map(|i| gic_core::landed::StoredTag {
            tag: gic_core::landed::Tag {
                name: format!("v2.9{i}.0"),
                commit_oid: "9".repeat(40),
                at_ms: read - 2 * DAY - (4 - i) * 7 * DAY,
                prerelease: false,
                latest: false,
            },
            moving: false,
            base_seq: Some(20 + i),
            branch_point: None,
        })
        .collect();
    let state = gic_core::landed::TagState {
        bare: None,
        source: Some(gic_core::landed::TagSource::Releases),
        synced_ms: Some(read),
        complete_from_ms: Some(read - 31 * DAY),
        only_prereleases: false,
    };
    let rhythm = gic_core::release_rhythm::of(tags.iter().map(|t| (1, t)), &state);
    // #903: the newest 100 merged PRs, the most one read takes.
    let review = {
        use gic_core::review_wait::{MergedPr, Read, Review, StoredPr, Wait};
        let prs: Vec<StoredPr> = (1..=100u64)
            .map(|i| {
                let created = read - DAY - i as i64 * 3_600_000;
                StoredPr {
                    repo_db_id: 1,
                    pr: MergedPr {
                        number: i,
                        created_at_ms: created,
                        merged_at_ms: created + DAY / 2,
                        author: Some("author".into()),
                        switches: Vec::new(),
                        switches_total: 0,
                        reviews: vec![Review {
                            login: Some("reviewer".into()),
                            kind: gic_proto::AuthorKind::User,
                            state: "APPROVED".into(),
                            at_ms: Some(created + i as i64 * 60_000),
                        }],
                        reviews_total: 1,
                    },
                }
            })
            .collect();
        let last = Read {
            branch: "main".into(),
            window: Some(gic_core::stats::Window {
                from_ms: read - 30 * DAY,
                to_ms: read,
            }),
            whole: true,
            read_ms: read,
        };
        Wait::of(&prs, Some(&last), "main").unwrap()
    };
    assert!(
        matches!(review, gic_core::review_wait::Wait::Usual(_)),
        "{review:?}"
    );
    let rows: Vec<FollowedRow> = (0..LIMIT as u64)
        .map(|i| {
            let mut pr = queue::pr(i);
            pr.id.number = 10_000 + i;
            pr.title = "Retry token refresh on 401 with a backoff that grows ".repeat(5);
            let (stage, waits) = match i % 3 {
                0 => (
                    Stage::MainCi,
                    Waits::MainCi {
                        expected: Box::new(ci.clone()),
                        branch: Some("main".into()),
                    },
                ),
                1 => (Stage::Unreleased, Waits::Release(rhythm.clone())),
                _ => (Stage::Review, Waits::Review(Box::new(review.clone()))),
            };
            FollowedRow {
                what: What::Pr(pr.id.clone(), Some(Box::new(pr))),
                repo: format!("example-org-{}/service-{:02}", i % 7, i % 40),
                follow: Follow::Chosen,
                past_end: false,
                title: None,
                standing: Some(Standing {
                    stage,
                    track: Track::On,
                    ci: MainCi::NotKnown,
                    ci_unknown: None,
                    since_ms: Some(queue::NOW - (i as i64 * 7_919 % 500) * 60_000),
                    as_of_ms: Some(queue::NOW),
                    old_ms: None,
                    old_after_ms: None,
                    release: None,
                    via: None,
                    prerelease: None,
                }),
                waits: Some(waits),
                fix_row: None,
            }
        })
        .collect();
    let view = std::sync::Arc::new(FollowedView {
        rows,
        read_at_ms: Some(queue::NOW),
        held_out: Some(0),
        problem: None,
    });
    let update = gic_core::session::Update::Followed(view);
    app.update(&update);
    app.handle_key(KeyEvent::from(KeyCode::Char('F')));
    assert_eq!(app.view_name(), "Queue");
    let mut shown = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    shown.draw(|f| app.render(f)).unwrap();
    let screen = shown.backend().to_string();
    assert!(
        screen.contains("usually done by")
            || screen.contains("new release lines about every")
            || screen.contains("merged PRs here"),
        "{screen}"
    );
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("following with its numbers: arrival", arrivals);
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            app.set_now(queue::NOW + (i as i64 + 1) * 1_000);
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("following with its numbers: key to frame", times);
}

/// NEX-426: `:next` at its limit with YOUR ISSUES full too: both issue
/// searches at `LIST_LIMIT` issues, each row with every rule (two
/// failing fixes, a review asked, and three who asked me), over the full
/// PR queue. Its arrival, every key, and `/` typed with an issue reason
/// fit the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_next_with_a_full_issue_lane_repaints_within_budget() {
    use gic_core::next::issues::{Asked, FixNeed, FixReason};
    use gic_core::next::{IssueRow, IssueSource, IssueUnknown};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let full = open_full_next(&mut app, false);
    let mut shown = (*full).clone();
    let need = |need, n: u64| FixReason {
        need,
        repo_db_id: 1,
        repo: "org/repo-1".into(),
        number: n,
        since_ms: None,
    };
    shown.queue.issues = (0..2 * gic_core::session::LIST_LIMIT)
        .map(|i| IssueRow {
            issue: full_issue(i),
            fixes: vec![
                need(FixNeed::CiFailed, 30_000 + i as u64),
                need(FixNeed::CiFailed, 40_000 + i as u64),
                need(FixNeed::ReviewAsked, 50_000 + i as u64),
            ],
            asked: Some(Asked {
                first_ms: queue::NOW - (i as i64 + 1) * 60_000,
                newest_ms: queue::NOW - 60_000,
                by: vec![
                    (
                        Some("lena-ochre-of-a-long-org".into()),
                        gic_proto::AuthorKind::User,
                    ),
                    (Some("github-actions".into()), gic_proto::AuthorKind::Bot),
                    (Some("max-ochre".into()), gic_proto::AuthorKind::User),
                ],
            }),
            standing: None,
            covered: false,
        })
        .collect();
    shown.queue.issue_unknown = IssueUnknown {
        fix: 3,
        asks: 4,
        issues: 5,
        ids: Default::default(),
    };
    shown.queue.issue_sources = IssueSource::ALL.iter().map(|s| (*s, None)).collect();
    let shown = std::sync::Arc::new(shown);
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let update = gic_core::session::Update::Next {
                shown: std::sync::Arc::clone(&shown),
                syncing: false,
                problem: None,
            };
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::PageUp,
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("next with issues: arrival", arrivals);
    within_budget("next with issues: key to frame", times);
    within_budget(
        "next with issues: filter key to frame",
        typed_filter(&mut app, &mut term, "reason:asked|fix-ci-failed org:org"),
    );
}

/// #962: `:next` at its limit with the whole follow set: every PR row
/// and issue row draws the cells of its path, a followed one its star
/// too (PR rows and some issue rows), a muted one its blank; a quarter
/// of the standings are old facts (the muted tone). Its arrival, every
/// key and the filter fit the budget. A frame drawn before the timed
/// runs shows the cells, so the gate cannot pass without them.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_next_with_every_rows_path_repaints_within_budget() {
    use gic_core::followed::{FollowedRow, FollowedView, LIMIT, What};
    use gic_core::next::IssueRow;
    use gic_core::standing::{Follow, MainCi, Off, Stage, Standing, Track};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let full = open_full_next(&mut app, false);
    let standing = |i: u64| Standing {
        stage: [
            Stage::Review,
            Stage::Queue,
            Stage::MainCi,
            Stage::Unreleased,
        ][i as usize % 4],
        track: match i % 3 {
            0 => Track::Off(Off::ChecksFail(Some(2))),
            _ => Track::On,
        },
        ci: MainCi::Passed,
        ci_unknown: None,
        since_ms: Some(queue::NOW - 60_000),
        as_of_ms: Some(queue::NOW),
        old_ms: i.is_multiple_of(4).then_some(queue::NOW - 3_600_000),
        old_after_ms: None,
        release: None,
        via: None,
        prerelease: None,
    };
    let mut shown = (*full).clone();
    for (i, row) in (shown.queue.rows.iter_mut())
        .chain(shown.snoozed.iter_mut())
        .enumerate()
    {
        row.standing = Some(standing(i as u64));
    }
    shown.queue.issues = (0..2 * gic_core::session::LIST_LIMIT)
        .map(|i| IssueRow {
            issue: full_issue(i),
            fixes: Vec::new(),
            asked: None,
            standing: (!i.is_multiple_of(5)).then(|| standing(i as u64)),
            covered: false,
        })
        .collect();
    // The set holds the first rows: followed, every tenth muted; and the
    // first issues, followed.
    const ISSUES: usize = 20;
    let mut rows: Vec<FollowedRow> = (shown.queue.rows.iter().take(LIMIT - ISSUES))
        .enumerate()
        .map(|(i, row)| FollowedRow {
            what: What::Pr(row.pr.id.clone(), Some(Box::new(row.pr.clone()))),
            repo: row.pr.pr_ref.full_name.clone(),
            follow: match i % 10 {
                0 => Follow::Muted,
                _ => Follow::Chosen,
            },
            past_end: false,
            standing: Some(standing(i as u64 + 1)),
            title: None,
            waits: None,
            fix_row: None,
        })
        .collect();
    rows.extend(
        (shown.queue.issues.iter().take(ISSUES))
            .enumerate()
            .map(|(i, row)| FollowedRow {
                what: What::Issue(row.issue.id.clone(), Some(Box::new(row.issue.clone()))),
                repo: row.issue.record.repo.full_name.clone(),
                follow: Follow::Chosen,
                past_end: false,
                standing: Some(standing(i as u64 + 2)),
                title: None,
                waits: None,
                fix_row: None,
            }),
    );
    app.update(&gic_core::session::Update::Followed(std::sync::Arc::new(
        FollowedView {
            rows,
            read_at_ms: Some(queue::NOW),
            held_out: Some(0),
            problem: None,
        },
    )));
    let update = gic_core::session::Update::Next {
        shown: std::sync::Arc::new(shown),
        syncing: false,
        problem: None,
    };
    // Once, outside the timed runs: the frame draws the cells.
    app.update(&update);
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    let cells = [
        "◉◦◦◦",
        "✗◦◦◦",
        "✓◉◦◦",
        "✓✗◦◦",
        "✓✓◉◦",
        "✓✓✗◦",
        "✓✓✓◉",
        "✓✓✓✗",
    ];
    let drawn = (screen.lines())
        .filter(|l| cells.iter().any(|c| l.contains(c)))
        .count();
    assert!(drawn > 10, "{drawn} rows with cells:\n{screen}");
    assert!(screen.contains('✶'), "a followed row's star:\n{screen}");
    let arrivals = timed_arrivals(&mut app, &mut term, &update);
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::PageUp,
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("next with every path: arrival", arrivals);
    within_budget("next with every path: key to frame", times);
    within_budget(
        "next with every path: filter key to frame",
        typed_filter(&mut app, &mut term, "reason:changes|blocked org:example"),
    );
}

/// `:next` opened, and its queue at its limit, not sent yet: three
/// searches of `LIST_LIMIT` PRs each with two reasons, and with `groups`
/// 3 groups each (NEX-261). Every row is in one lane, in this order.
fn open_full_next(
    app: &mut gic_tui::app::App,
    groups: bool,
) -> std::sync::Arc<gic_core::next::Shown> {
    use gic_core::merge::Blocker;
    use gic_core::next::{NextQueue, NextRow, Reason, Shown, Source, Unknown};
    for c in ":next".chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let limit = 3 * gic_core::session::LIST_LIMIT as u64;
    let rows: Vec<NextRow> = (0..limit)
        .map(|i| NextRow {
            // Every row measures its gates for the reasons' width (NEX-261).
            gates: vec![
                gic_core::next::Gate::WorkflowsWaiting(2),
                gic_core::next::Gate::ApprovedByBotsOnly,
                gic_core::next::Gate::ReReviewAsked,
            ],
            pr: if groups {
                with_groups(queue::pr(i))
            } else {
                queue::pr(i)
            },
            reasons: vec![
                Reason::ChangesRequestedOnMine,
                Reason::Blocked(vec![Blocker::Conflicts, Blocker::BehindBase]),
            ],
            // Old facts: the longest age column (NEX-126); not seen by
            // the last sync: the longest tag (NEX-140).
            facts_at_ms: Some(0),
            not_seen_since_ms: Some(0),
            looked: None,
            stale: false,
            reply_mark: None,
            ask_mark: None,
            unsent_mark: None,
            off_mark: None,
            move_since_ms: None,
            standing: None,
            // Both approval tags (#672): the longest title tags.
            approvals: gic_core::checked::HeadApprovals {
                old: Some(true),
                bots_only: Some(true),
                why: None,
                after_request: None,
            },
        })
        .collect();
    std::sync::Arc::new(Shown {
        queue: NextQueue {
            rows: rows[..rows.len() - 100].to_vec(),
            unknown: Unknown::default(),
            sources: Source::ALL.iter().map(|s| (*s, None)).collect(),
            ..Default::default()
        },
        snoozed: rows[rows.len() - 100..].to_vec(),
        ..Default::default()
    })
}

/// NEX-153: the doctor view at its limit: 100 cached accounts, each with
/// its sections, and a check per account. The report arrives and a key
/// repaints within the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_doctor_view_repaints_within_budget() {
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    for c in ":doctor --online".chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let shown = doctor_fixture::shown(doctor_fixture::report(100, 1_790_000_000_000));
    assert!(shown.text.lines().count() > 600, "a long report");
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let update = gic_core::session::Update::Doctor(std::sync::Arc::clone(&shown));
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let first_arrival = arrivals[0];
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::PageUp,
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    eprintln!("doctor: arrival first {first_arrival:?}");
    within_budget("doctor: arrival", arrivals);
    within_budget("doctor: key to frame", times);
}

/// NEX-161: the PR view at its limit with GitHub's longest description
/// (65,536 characters of template markdown: comments, details, tasks,
/// code, one 8 KB line) and 50 conversation comments. The first frame,
/// `n`, scrolling, `b` (which wraps the whole description) and the
/// outline fit the frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_pr_view_with_a_long_description_repaints_within_budget() {
    use gic_core::cache::{Conversation, ConversationComment};
    let _serial = serial();
    let mut body = String::new();
    let mut i = 0;
    while body.len() < 60_000 {
        body.push_str(&format!(
            "<!--\nTemplate note {i}: describe the change.\n-->\n## Part {i}\n\n- [x] tests {i}\n- [ ] docs {i}\n\n<details>\n<summary>Logs {i}</summary>\n\n```\nerror[E0308]: mismatched types at src/lib.rs:{i}:5\n```\n\n</details>\n\nThe refresh path **races** when [two requests](https://example.com/{i}) expire at once.\n\n"
        ));
        i += 1;
    }
    body.push_str(&"word ".repeat(1_600));
    body.truncate(65_536);
    let conversation = Conversation {
        comments: (0..50)
            .map(|c| ConversationComment {
                db_id: 1_000 + c,
                author_login: Some(format!("user{c}")),
                author_kind: if c % 4 == 0 {
                    gic_proto::AuthorKind::Bot
                } else {
                    gic_proto::AuthorKind::User
                },
                author_association: None,
                body: format!("Comment {c} on the PR.\nWith a second line."),
                created_at_ms: queue::NOW - (c as i64) * 60_000,
                minimized: c % 5 == 0,
                minimized_reason: (c % 5 == 0).then(|| "OUTDATED".into()),
            })
            .collect(),
        total: 80,
        reviews: None,
    };
    // The session's worker parses it; timed here for ADR 0027.
    let start = Instant::now();
    let doc = gic_core::markdown::Doc::parse(&body);
    eprintln!(
        "64 KB description parsed in {:?} ({} lines)",
        start.elapsed(),
        doc.lines.len()
    );
    // A view draws its first frame once. So each run is a fresh view
    // (#660).
    let ((mut app, mut term), [first]) = timed_in_fresh_views(|| {
        let (app, mut term) = queue::app_with_every_thread_and(&body, Some(conversation.clone()));
        let start = Instant::now();
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        ((app, term), [start.elapsed()])
    });
    let keys = [
        KeyCode::Char('n'),
        KeyCode::Char('j'),
        KeyCode::Char('b'),
        KeyCode::PageDown,
        KeyCode::Char('N'),
        KeyCode::Char('G'),
        KeyCode::Char('b'),
        KeyCode::Char('g'),
        KeyCode::Char('t'),
        KeyCode::Esc,
    ];
    // `b` keeps each thread's rows for both fold states: only the first
    // `b` into each state builds them (6 ms at this limit, every time
    // before).
    let mut folds = Vec::new();
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            let took = start.elapsed();
            if keys[i % keys.len()] == KeyCode::Char('b') {
                folds.push(took);
            }
            took
        })
        .collect();
    let mut again = folds[2..].to_vec();
    again.sort();
    let fold = again[again.len() / 2];
    eprintln!("pr view with a long description: b again: median {fold:?}");
    assert!(
        fold < BUDGET / 4,
        "b again: median {fold:?} ≥ {:?}",
        BUDGET / 4
    );
    within_budget("pr view with a long description: first frame", first);
    within_budget("pr view with a long description: key to frame", times);
}

/// NEX-173: the overlap map at its limit: 1,000 open PRs with 100 files
/// each, on one base, ten of each PR's files shared with others, and 50
/// PRs not known. Its arrival (rows laid out on the UI loop) and every key
/// fit the budget. The grouping runs on the cache thread; its time is
/// printed.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_overlap_map_repaints_within_budget() {
    use gic_core::overlap::{Files, Input, Why};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Char('O')));
    let n = gic_core::session::LIST_LIMIT as u64;
    let inputs: Vec<Input> = (0..n + 50)
        .map(|i| {
            let mut pr = queue::pr(i);
            pr.id.repo_db_id = 1;
            let files = if i >= n {
                Err(Why::Cut {
                    listed: 100,
                    total: 300,
                })
            } else {
                let mut paths: Vec<String> = (0..90)
                    .map(|k| format!("crates/pr{i}/src/module_{k}/file.rs"))
                    .chain((0..10).map(|k| format!("shared/area_{}/mod.rs", (i * 7 + k) % 400)))
                    .collect();
                paths.sort();
                Ok(Files {
                    paths,
                    fetched_at_ms: 1,
                })
            };
            Input {
                pr,
                base: Some("main".into()),
                files,
            }
        })
        .collect();
    let start = Instant::now();
    let map = gic_core::overlap::map(inputs, 2, vec![]);
    let grouping = start.elapsed();
    assert!(map.groups.len() > 100, "{} groups", map.groups.len());
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let update = gic_core::session::Update::Overlap(std::sync::Arc::new(map.clone()));
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let first_arrival = arrivals[0];
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    eprintln!(
        "overlap: {} groups grouped in {grouping:?}; arrival first {first_arrival:?}",
        map.groups.len()
    );
    within_budget("overlap: arrival", arrivals);
    within_budget("overlap: key to frame", times);
    // NEX-389: `/` at the same limit.
    let arrive = gic_core::session::Update::Overlap(std::sync::Arc::new(map));
    filter_budget(
        "overlap",
        &mut app,
        &mut term,
        ("area_1", "area_1"),
        &arrive,
    );
}

/// NEX-33: the tree at its limits: 250 commits (GitHub lists no more),
/// 300 threads with long first comments spread over them (one a single
/// line of 4 MiB), a gone commit
/// and unknown ones, every commit's files read (one commit with 3,000,
/// GitHub's cap, the others 30), every commit unfolded. The arrival (a
/// new tree built) and each key, folds too, stay inside the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_tree_repaints_within_budget() {
    full_tree(false);
}

/// NEX-233: the same tree with 51 versions over its 250 commits: the
/// first replaced by a force push, then 50 force pushes of 5 commits
/// each, with CI on each head and 100 reviews, and a base change after
/// each force push (NEX-401): 50 rows between the versions, each with
/// its line of commits that left (NEX-427): five (three shown and a
/// count), none, or not known.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_tree_with_versions_repaints_within_budget() {
    full_tree(true);
}

fn full_tree(with_versions: bool) {
    let _serial = serial();
    let (mut app, mut term, arrive) = tree_app(with_versions);
    app.update(&arrive);
    // Unfold every group from the last one up: a folded group above is
    // one row.
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    app.handle_key(KeyEvent::from(KeyCode::Char('G')));
    for _ in 0..if with_versions { 420 } else { 260 } {
        app.handle_key(KeyEvent::from(KeyCode::Char('l')));
        app.handle_key(KeyEvent::from(KeyCode::Char('k')));
    }
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            app.update(&arrive);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let first_arrival = arrivals[0];
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('h'),
        KeyCode::Char('l'),
        KeyCode::Char('g'),
        KeyCode::Char('l'),
        KeyCode::Char('h'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let what = format!("tree (versions: {with_versions})");
    eprintln!("{what}: arrival first {first_arrival:?}");
    within_budget(&format!("{what}: arrival"), arrivals);
    within_budget(&format!("{what}: key to frame"), times);
    // NEX-389: `/` at the same limit: a third of the files match.
    filter_budget("tree", &mut app, &mut term, ("file_1", "file_1"), &arrive);
}

/// NEX-233: two versions of the tree above compared, at the limits: 300
/// of the PR's files (with the 300 threads on them; no line counts after
/// a new base) and 300 files only the new base changed, unfolded. The
/// arrival and each key stay inside the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_compare_repaints_within_budget() {
    use gic_core::session::Update;
    use gic_core::xray::compare::{Compare, CompareFile, How, Lines};
    let _serial = serial();
    let (mut app, mut term, arrive) = tree_app(true);
    app.update(&arrive);
    let Update::Xray { id, .. } = &arrive else {
        unreachable!()
    };
    let oid = |c: u64| format!("{c:040x}");
    // `c` on the first version, where the newest is chosen; `g` and Enter:
    // the second.
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    for k in ['g', 'c', 'g'] {
        app.handle_key(KeyEvent::from(KeyCode::Char(k)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    assert_eq!(app.view_name(), gic_tui::components::compare::NAME);
    // The PR's files with the size of the PR's own change (NEX-247).
    let own = Lines::Own(gic_core::xray::compare::Own {
        now: gic_core::xray::compare::Size {
            additions: 12,
            deletions: 3,
        },
        was: gic_core::xray::compare::Size {
            additions: 10,
            deletions: 2,
        },
    });
    let file = |path: String, from_base: bool| CompareFile {
        path,
        previous_path: None,
        status: gic_core::diff::FileStatus::Modified,
        dir: false,
        a_blob: Some(oid(1)),
        b_blob: Some(oid(2)),
        lines: if from_base { Lines::NotCounted } else { own },
        from_base: Some(from_base),
    };
    let mut files: Vec<CompareFile> = (0..300)
        .map(|f| file(format!("src/module_{}/file_{f}.rs", f % 7), false))
        .chain((0..300).map(|f| file(format!("vendor/upstream/lib_{f}/mod.rs"), true)))
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let compare = Compare {
        a: oid(9_000),
        b: oid(4),
        base_oid: oid(8_000),
        a_base: Some(oid(7_000)),
        b_base: Some(oid(7_001)),
        how: How::NewBase,
        files,
        complete: true,
        fetched_at_ms: queue::NOW,
        own_complete: Some(true),
    };
    let shown = Update::Compare {
        id: id.clone(),
        a: oid(9_000),
        b: oid(4),
        compare: Some(std::sync::Arc::new(compare)),
        reading: false,
        counting: false,
        slow: Vec::new(),
        budget_reached: false,
    };
    app.update(&shown);
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    app.handle_key(KeyEvent::from(KeyCode::Char('l')));
    // The compare is on screen, its base's files unfolded: the timing
    // measures real rows.
    let screen = |app: &gic_tui::app::App| {
        let mut check =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        check.backend().to_string()
    };
    let top = screen(&app);
    assert!(
        top.contains("300 files · +3600 −900 (was +3000 −600) the PR's own change"),
        "{top}"
    );
    app.handle_key(KeyEvent::from(KeyCode::Char('G')));
    let end = screen(&app);
    assert!(end.contains("vendor/upstream/lib_99/mod.rs"), "{end}");
    app.handle_key(KeyEvent::from(KeyCode::Char('g')));
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            app.update(&shown);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
        KeyCode::Char('h'),
        KeyCode::Char('l'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("compare: arrival", arrivals);
    within_budget("compare: key to frame", times);
}

/// The app with `full_tree`'s PR open in the tree, and the tree's
/// arrival (not yet sent).
fn tree_app(with_versions: bool) -> (gic_tui::app::App, queue::Sink, gic_core::session::Update) {
    use gic_core::cache::{CommentRecord, PrView, ThreadRecord};
    use gic_core::session::Update;
    use gic_core::xray::{Commit, CommitFile, CommitFiles, CommitList, Stored};
    let (mut app, term) = queue::app_with_every_thread_arrived();
    let oid = |c: u64| format!("{c:040x}");
    let threads: Vec<ThreadRecord> = (0..300)
        .map(|t| ThreadRecord {
            node_id: format!("PRRT_{t}"),
            path: format!("src/module_{}/file_{}.rs", t % 7, t % 30),
            line: Some(10 + t),
            original_line: Some(10 + t),
            start_line: None,
            diff_side: Some("RIGHT".into()),
            is_resolved: t % 3 == 0,
            is_outdated: t % 5 == 0,
            comments: vec![CommentRecord {
                db_id: t + 1,
                author_login: Some(format!("reviewer{}", t % 5)),
                author_kind: gic_proto::AuthorKind::User,
                // Thread 0 (on screen at the top): one line of 4 MiB with a
                // non-ASCII char, which only a cut keeps cheap (NEX-228).
                body: if t == 0 {
                    format!("✓ {}", "lock ".repeat(800_000))
                } else {
                    "This needs a lock around the refresh, or the token races. ".repeat(40)
                },
                created_at_ms: queue::NOW - t as i64 * 60_000,
                published_at_ms: None,
                diff_hunk: String::new(),
                author_association: None,
                state: None,
                minimized: None,
                minimized_reason: None,
            }],
            comments_total: 4,
            viewer_can_resolve: None,
            viewer_can_unresolve: None,
        })
        .collect();
    // Most on a listed commit; some on a gone one, some not asked.
    let thread_commits = threads
        .iter()
        .enumerate()
        .filter(|(t, _)| t % 50 != 7)
        .map(|(t, th)| {
            let c = if t % 40 == 3 { 9_999 } else { t as u64 % 250 };
            (th.node_id.clone(), Some(oid(c)))
        })
        .collect();
    let mut pr = PrView {
        drift: None,
        standing: None,
        summary: queue::pr(0),
        body: String::new(),
        code: Default::default(),
        doc: std::sync::Arc::new(gic_core::markdown::Doc::parse("")),
        node_id: "PR_0".into(),
        detail: None,
        since_review: None,
        landing: None,
        files: None,
        overlap: None,
        checked: None,
        main_ci_time: None,
        review_wait: None,
    };
    let mut detail = gic_core::cache::PrDetailView {
        pending_review: None,
        asks: None,
        base_oid: None,
        ci_state: None,
        life: None,
        stack_layers: None,
        pr_updated_at_ms: None,
        fetched_at_ms: queue::NOW,
        head_sha: Some(oid(249)),
        checks: vec![],
        checks_total: 0,
        check_medians: Vec::new(),
        run_again: Vec::new(),
        events_known: true,
        merge: None,
        reviews: vec![],
        requested_reviewers: vec![],
        requested_total: 0,
        threads,
        threads_total: 300,
        thread_commits,
        merge_oid: Some(None),
        checks_at_ms: queue::NOW,
        opinions: None,
        conversation: None,
    };
    detail.head_sha = Some(oid(249));
    pr.detail = Some(detail);
    app.update(&Update::Pr(Box::new(pr.clone())));
    app.handle_key(KeyEvent::from(KeyCode::Char('T')));
    let commits: Vec<Commit> = (0..250)
        .map(|c| Commit {
            oid: oid(c),
            headline: format!("Commit {c}: move the refresh lock out of the hot path, again"),
            author_name: Some("Lena Schmidt".into()),
            author_login: Some(format!("author{}", c % 4)),
            authored_at_ms: Some(queue::NOW - c as i64 * 3_600_000),
            committed_at_ms: queue::NOW,
            additions: c * 3,
            deletions: c,
            changed_files: Some(if c == 0 { 3_000 } else { 30 }),
            facts: None,
        })
        .collect();
    let files = (0..250)
        .map(|c| {
            (
                oid(c),
                CommitFiles {
                    files: (0..if c == 0 { 3_000 } else { 30 })
                        .map(|f| CommitFile {
                            path: format!("src/module_{}/file_{f}.rs", f % 7),
                            previous_path: None,
                            status: gic_core::diff::FileStatus::Modified,
                            lines: Some(gic_core::xray::LineCounts {
                                additions: f,
                                deletions: 1,
                            }),
                            patch: None,
                        })
                        .collect(),
                    complete: true,
                    fetched_at_ms: queue::NOW,
                    patches: false,
                },
            )
        })
        .collect();
    let mut list = CommitList {
        head_oid: oid(249),
        commits,
        total: 250,
        fetched_at_ms: queue::NOW,
        versions: None,
    };
    let versions = with_versions.then(|| {
        use gic_core::xray::versions::{
            CiState, CommitFacts, EventKind, Facts, MyReview, Review, ReviewState, TimelineEvent,
        };
        for (i, c) in list.commits.iter_mut().enumerate() {
            c.facts = Some(CommitFacts {
                ci: (i % 5 == 4).then_some(CiState::Success),
                parent_count: 1,
                first_parent: i.checked_sub(1).map(|p| oid(p as u64)),
            });
        }
        // The timeline's limit (100 events): each force push, then a
        // base change half an hour later (NEX-401), a row between the
        // versions.
        let events: Vec<TimelineEvent> = (0..50u64)
            .flat_map(|k| {
                let at_ms = queue::NOW - (50 - k as i64) * 3_600_000;
                let base =
                    |branch: u64| Some(format!("release/2026-{branch:02}-hotfix-for-a-long-name"));
                [
                    TimelineEvent {
                        id: format!("HRFPE_{k}"),
                        kind: EventKind::HeadForcePush,
                        at_ms,
                        actor: Some(format!("pusher{}", k % 3)),
                        before: Some(if k == 0 { oid(9_000) } else { oid(5 * k - 1) }),
                        before_headline: None,
                        before_ci: None,
                        after: Some(oid(5 * k + 4)),
                        after_ci: None,
                        from_ref: None,
                        to_ref: None,
                        automatic: false,
                    },
                    TimelineEvent {
                        id: format!("BRCE_{k}"),
                        kind: EventKind::BaseChange,
                        at_ms: at_ms + 1_800_000,
                        actor: Some(format!("pusher{}", k % 3)),
                        before: None,
                        before_headline: None,
                        before_ci: None,
                        after: None,
                        after_ci: None,
                        from_ref: base(k),
                        to_ref: base(k + 1),
                        automatic: false,
                    },
                ]
            })
            .collect();
        let reviews: Vec<Review> = (0..100u64)
            .map(|r| Review {
                id: format!("PRR_{r}"),
                author: Some(format!("reviewer{}", r % 5)),
                state: ReviewState::Commented,
                submitted_at_ms: Some(queue::NOW - (100 - r as i64) * 60_000),
                commit: Some(oid(r * 2 % 250)),
            })
            .collect();
        let facts = Facts {
            base_oid: oid(8_000),
            base_ref: None,
            opened_at_ms: queue::NOW - 60 * 3_600_000,
            events_listed: 100,
            events_total: 100,
            events,
            reviews_listed: 100,
            reviews_total: 120,
            reviews,
        };
        let mine = MyReview::At {
            oid: oid(100),
            at_ms: queue::NOW - 20 * 3_600_000,
        };
        let v = gic_core::xray::Versions::derive(&list, &facts, None, &mine);
        assert_eq!(v.versions.len(), 51);
        list.versions = Some(facts);
        v
    });
    let left = if with_versions {
        (0..50u64)
            .filter(|k| k % 3 != 2)
            .map(|k| {
                let n = if k % 3 == 0 { 5 } else { 0 };
                let oids = (0..n).map(|i| oid(7_000 + 5 * k + i)).collect();
                (format!("BRCE_{k}"), oids)
            })
            .collect()
    } else {
        Default::default()
    };
    let stored = std::sync::Arc::new(Stored {
        left,
        steps: Default::default(),
        commits: Some(list),
        files,
        versions,
    });
    let arrive = Update::Xray {
        id: pr.summary.id.clone(),
        stored,
        reading: false,
        files_of: None,
    };
    (app, term, arrive)
}

/// NEX-234: the path view at its limits: 300 open PRs on the path, 500
/// merged PRs on it with 50 files each (from 1,000 search results, at the
/// page budget), 200 co-change rows (the cap) and a hand per author. The
/// arrival (rows laid out on the UI loop) and every key, folds and
/// section jumps too, fit the budget. The view is built on the cache
/// thread; its time is printed.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_full_path_view_repaints_within_budget() {
    use gic_core::overlap::{Files, Input};
    use gic_core::xray::path::{
        Ask, MergedPr, OwnersFile, PathKind, Review, Stored, StoredFacts, Window, build,
    };
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let path = "src/session/refresh.rs";
    for c in format!(":xray path example-org/service {path}").chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let ask = Ask::new("example-org/service", path, None).unwrap();
    let open: Vec<Input> = (0..300u64)
        .map(|i| {
            let mut pr = queue::pr(i);
            pr.id.repo_db_id = 1;
            Input {
                pr,
                base: Some("main".into()),
                files: Ok(Files {
                    paths: vec![path.into(), format!("src/other_{i}.rs")],
                    fetched_at_ms: 1,
                }),
            }
        })
        .collect();
    let merged: Vec<MergedPr> = (0..500u64)
        .map(|i| {
            let mut files: Vec<String> = (0..49)
                .map(|k| format!("crates/area_{}/src/file_{k}.rs", (i + k) % 230))
                .collect();
            files.push(path.into());
            MergedPr {
                number: 10_000 + i,
                title: format!("Refresh the session token before it expires ({i}) ").repeat(3),
                author: Some(format!("author-{}", i % 60)),
                author_kind: gic_proto::AuthorKind::User,
                merged_at_ms: queue::NOW - i as i64 * 3_600_000,
                merge_oid: None,
                files,
                files_total: 50,
                reviews: (0..20)
                    .map(|r| Review {
                        login: Some(format!("reviewer-{}", (i + r) % 80)),
                        kind: gic_proto::AuthorKind::Bot,
                        state: "APPROVED".into(),
                        at_ms: Some(queue::NOW - i as i64 * 3_600_000 - 1),
                    })
                    .collect(),
                reviews_total: 20,
            }
        })
        .collect();
    let stored = Stored {
        repo_id: Some(1),
        facts: Some(StoredFacts {
            branch: Some("main".into()),
            kind: Some((PathKind::File, queue::NOW)),
            owners: OwnersFile::Text {
                place: ".github/CODEOWNERS".into(),
                text: (0..5_000)
                    .map(|i| format!("/crates/area_{i}/ @org/team-{i}\n"))
                    .collect(),
            },
            owner_errors: Some(vec![]),
            fetched_at_ms: queue::NOW,
        }),
        window: Some(Window {
            from_ms: 0,
            to_ms: queue::NOW,
            fetched_at_ms: queue::NOW,
        }),
        open,
        merged,
        ..Stored::default()
    };
    let start = Instant::now();
    let view = build(&ask, &stored, queue::NOW + 1);
    let built = start.elapsed();
    assert_eq!(
        view.co_change.rows.len(),
        gic_core::xray::path::CO_CHANGE_ROWS
    );
    assert_eq!((view.open.prs.len(), view.merged.rows.len()), (300, 500));
    let arrivals: Vec<Duration> = (0..20)
        .map(|_| {
            let update = gic_core::session::Update::XrayPath {
                view: std::sync::Arc::new(view.clone()),
                reading: false,
            };
            let start = Instant::now();
            app.update(&update);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let keys = [
        KeyCode::Char('j'),
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('{'),
        KeyCode::Enter,
        KeyCode::Enter,
        KeyCode::Char('g'),
        KeyCode::Char('}'),
        KeyCode::PageDown,
    ];
    let times: Vec<Duration> = (0..270)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    eprintln!("path: built in {built:?}");
    within_budget("path view: arrival", arrivals);
    within_budget("path view key to frame", times);
    // NEX-389: `/` at the same limit: every merged PR matches.
    let arrive = gic_core::session::Update::XrayPath {
        view: std::sync::Arc::new(view),
        reading: false,
    };
    filter_budget(
        "path view",
        &mut app,
        &mut term,
        ("session", "Refresh the session"),
        &arrive,
    );
}

/// #6: a folder with the most CODEOWNERS rules a view holds, all shown.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_folder_with_the_most_rules_repaints_within_budget() {
    use gic_core::xray::path::{
        Ask, FOLDER_RULES, OwnersFile, PathKind, Stored, StoredFacts, build,
    };
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    for c in ":xray path example-org/service crates".chars() {
        app.handle_key(KeyEvent::from(KeyCode::Char(c)));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let ask = Ask::new("example-org/service", "crates", None).unwrap();
    let stored = Stored {
        repo_id: Some(1),
        facts: Some(StoredFacts {
            branch: Some("main".into()),
            kind: Some((PathKind::Folder, queue::NOW)),
            owners: OwnersFile::Text {
                place: ".github/CODEOWNERS".into(),
                text: (0..FOLDER_RULES)
                    .map(|i| format!("/crates/area_{i}/src/ @org/team-{i} @org/all\n"))
                    .collect(),
            },
            owner_errors: Some(vec![]),
            fetched_at_ms: queue::NOW,
        }),
        ..Stored::default()
    };
    let view = std::sync::Arc::new(build(&ask, &stored, queue::NOW + 1));
    let arrive = gic_core::session::Update::XrayPath {
        view,
        reading: false,
    };
    app.update(&arrive);
    // Two headings, the owners' heading and its 5 rules, then the row
    // that shows all.
    app.handle_key(KeyEvent::from(KeyCode::Char('g')));
    for _ in 0..8 {
        app.handle_key(KeyEvent::from(KeyCode::Char('j')));
    }
    app.handle_key(KeyEvent::from(KeyCode::Enter));
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(screen.contains("/crates/area_9/src/"), "all show: {screen}");
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        // To the row after the rules: the first 5 again, then all.
        KeyCode::Char('}'),
        KeyCode::Char('k'),
        KeyCode::Enter,
        KeyCode::Enter,
    ];
    let times: Vec<Duration> = (0..240)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("folder rules key to frame", times);
    filter_budget(
        "folder rules",
        &mut app,
        &mut term,
        ("area", "area_"),
        &arrive,
    );
}

/// NEX-254: the list's preview at 200x50. Each `j` selects the next PR,
/// and its answer arrives with a 2,000-line description and 100 checks;
/// `J` scrolls it. Key, answer and frame stay within the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_preview_of_a_long_pr_repaints_within_budget() {
    use gic_core::cache::{CheckKind, CheckRecord, PrDetailView, PrView};
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let word = "w".repeat(30);
    let body: Vec<String> = (0..2_000)
        .map(|i| format!("line {i}: {word} {word} {word} {word} {word} {word} {word} {word}"))
        .collect();
    let body = body.join("\n");
    let doc = std::sync::Arc::new(gic_core::markdown::Doc::parse(&body));
    let checks: Vec<CheckRecord> = (0..100)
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
            started_at_ms: Some(queue::NOW - 600_000),
            completed_at_ms: Some(queue::NOW - 300_000),
            url: None,
            attempt: None,
            description: None,
        })
        .collect();
    let view = |n: u64| PrView {
        drift: None,
        standing: None,
        summary: queue::pr(n),
        body: body.clone(),
        code: Default::default(),
        doc: doc.clone(),
        node_id: format!("PR_{n}"),
        detail: Some(PrDetailView {
            pending_review: None,
            asks: None,
            base_oid: None,
            ci_state: None,
            life: None,
            stack_layers: None,
            pr_updated_at_ms: None,
            fetched_at_ms: queue::NOW,
            head_sha: None,
            checks: checks.clone(),
            checks_total: 100,
            check_medians: Vec::new(),
            run_again: Vec::new(),
            events_known: true,
            merge: None,
            reviews: vec![],
            requested_reviewers: vec![],
            requested_total: 0,
            threads: vec![],
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: Some(None),
            checks_at_ms: queue::NOW,
            opinions: None,
            conversation: None,
        }),
        since_review: None,
        landing: None,
        files: None,
        overlap: None,
        checked: None,
        main_ci_time: None,
        review_wait: None,
    };
    let mut selected = 0;
    let times: Vec<Duration> = (0..300)
        .map(|i| {
            let answer = Box::new(view(selected + 1));
            let start = Instant::now();
            if i % 3 == 2 {
                app.handle_key(KeyEvent::from(KeyCode::Char('J')));
            } else {
                app.handle_key(KeyEvent::from(KeyCode::Char('j')));
                selected += 1;
                // The main loop asks after each key: only an asked read
                // is taken.
                app.ask_prefetch();
                app.update(&gic_core::session::Update::Preview {
                    id: queue::pr(selected).id,
                    pr: Some(Box::new((*answer).into())),
                });
            }
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    // An answer the pane dropped would make every frame cheap.
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(
        screen.contains("line 1: "),
        "the pane holds an answer: {screen}"
    );
    within_budget("preview: key to frame", times);
}

/// A PR with a 2,000-line description and 100 checks: the preview's
/// largest answer.
fn long_pr(summary: gic_core::cache::PrSummary) -> gic_core::cache::PrView {
    use gic_core::cache::{CheckKind, CheckRecord, PrDetailView, PrView};
    let word = "w".repeat(30);
    let body: Vec<String> = (0..2_000)
        .map(|i| format!("line {i}: {word} {word} {word} {word} {word} {word} {word} {word}"))
        .collect();
    let body = body.join("\n");
    let doc = std::sync::Arc::new(gic_core::markdown::Doc::parse(&body));
    let checks: Vec<CheckRecord> = (0..100)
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
            started_at_ms: Some(queue::NOW - 600_000),
            completed_at_ms: Some(queue::NOW - 300_000),
            url: None,
            attempt: None,
            description: None,
        })
        .collect();
    PrView {
        drift: None,
        standing: None,
        node_id: format!("PR_{}", summary.id.number),
        summary,
        body,
        code: Default::default(),
        doc,
        detail: Some(PrDetailView {
            pending_review: None,
            asks: None,
            base_oid: None,
            ci_state: None,
            life: None,
            stack_layers: None,
            pr_updated_at_ms: None,
            fetched_at_ms: queue::NOW,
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
            threads: vec![],
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: Some(None),
            checks_at_ms: queue::NOW,
            opinions: None,
            conversation: None,
        }),
        since_review: None,
        landing: None,
        files: None,
        overlap: None,
        checked: None,
        main_ci_time: None,
        review_wait: None,
    }
}

/// Unchanged cache reads still arrive after syncs. Keep the long body
/// and 2,000 current checks (the provider limit) within budget on both
/// refreshes and scrolls.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn unchanged_preview_refreshes_repaint_within_budget() {
    use gic_core::session::Update;
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let mut rows: Vec<_> = (0..gic_core::session::LIST_LIMIT as u64)
        .map(queue::pr)
        .collect();
    let row = &mut rows[1];
    row.details.as_mut().unwrap().head_sha = Some("a".repeat(40));
    let mut view = long_pr(row.clone());
    let detail = view.detail.as_mut().unwrap();
    detail.head_sha = Some("a".repeat(40));
    let template = &detail.checks[0];
    // GitHub reads at most DETAIL_PAGES (20) pages of 100 checks.
    detail.checks = (0..2_000)
        .map(|i| {
            let mut check = template.clone();
            check.key = format!("run:{}", i + 1);
            check.name = format!("job {i}");
            check.conclusion = Some(if i % 10 == 0 { "FAILURE" } else { "SUCCESS" }.into());
            check
        })
        .collect();
    detail.checks_total = 2_000;
    app.update(&queue::review_queue(rows));
    app.handle_key(KeyEvent::from(KeyCode::Char('j')));
    app.ask_prefetch();
    let answer = Update::Preview {
        id: view.summary.id.clone(),
        pr: Some(Box::new(view.clone().into())),
    };
    app.update(&answer);
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    let times = (0..300)
        .map(|i| {
            // Each cache read parses a new document; equal text must reuse
            // the wrapped rows even without shared document identity.
            let mut read: gic_core::cache::PrPreview = view.clone().into();
            read.doc = std::sync::Arc::new(gic_core::markdown::Doc::parse(&view.body));
            let update = Update::Preview {
                id: view.summary.id.clone(),
                pr: Some(Box::new(read)),
            };
            let start = Instant::now();
            if i % 2 == 0 {
                app.update(&update);
            } else {
                app.handle_key(KeyEvent::from(KeyCode::Char(if i % 4 == 1 {
                    'J'
                } else {
                    'K'
                })));
            }
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(
        screen.contains("200 failing") && screen.contains("1800 passing"),
        "{screen}"
    );
    assert!(screen.contains("line 1:"), "{screen}");
    within_budget("unchanged preview refresh and scroll", times);
}

/// Key to frame through `keys`, with the preview's read asked after each
/// frame and `answer` (for the selected row's index) sent at once. The
/// answer is built before the clock starts: the session builds it, not
/// the frame. Each read then fails a refresh: time the retained content
/// and its warning too.
fn preview_times(
    app: &mut gic_tui::app::App,
    term: &mut queue::Sink,
    keys: &[KeyCode],
    mut answer: impl FnMut(usize) -> gic_core::session::Update,
) -> Vec<Duration> {
    let mut selected = 0;
    let mut times: Vec<Duration> = (0..300)
        .map(|i| {
            let key = keys[i % keys.len()];
            let update = (key == KeyCode::Char('j')).then(|| {
                selected += 1;
                answer(selected)
            });
            let failure = update.as_ref().map(|u| {
                use gic_core::session::Update;
                match u {
                    Update::Preview { id, .. } => Update::PreviewFailed {
                        id: id.clone(),
                        message: "refresh failed".into(),
                    },
                    Update::PreviewNumber { pr, .. } => Update::PreviewNumberFailed {
                        pr: pr.clone(),
                        message: "refresh failed".into(),
                        from_host: false,
                    },
                    Update::LandingRuns(r) => Update::LandingRunsFailed {
                        repo: r.repo.clone(),
                        oid: r.oid.clone(),
                        message: "refresh failed".into(),
                    },
                    _ => unreachable!("a preview answer"),
                }
            });
            let start = Instant::now();
            app.handle_key(KeyEvent::from(key));
            if let Some(update) = update {
                app.ask_prefetch();
                app.update(&update);
            }
            if let Some(failure) = failure {
                app.update(&failure);
            }
            draw_synced(term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    times.sort();
    times
}

/// The pane beside the rows, and below them (#642).
const PREVIEW_SIZES: [(u16, u16); 2] = [(200, 50), (149, 60)];

/// Founder 2026-11-05: landed and activity at their row limits with the
/// preview beside the rows at 200x50, and below them at 149x60 (#642).
/// Each `j` selects the next row, and its PR arrives
/// with a 2,000-line description, or its commit's runs; `J` scrolls.
/// Key, answer and frame stay within the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_feed_previews_repaint_within_budget() {
    use gic_core::landed::{LandingRuns, PrLink, WorkflowRun};
    use gic_core::session::{PrNumber, Update};
    let _serial = serial();
    let keys = [KeyCode::Char('j'), KeyCode::Char('j'), KeyCode::Char('J')];
    let runs = |repo: String, oid: String| LandingRuns {
        runs: (0..20)
            .map(|k| WorkflowRun {
                run_id: k + 1,
                workflow_id: k + 1,
                name: format!("workflow {k}"),
                event: "push".into(),
                head_sha: "e".repeat(40),
                status: "completed".into(),
                conclusion: Some(if k % 4 == 0 { "failure" } else { "success" }.into()),
                attempt: 1,
                attempt_given: true,
                created_at_ms: queue::NOW - 600_000,
                started_at_ms: Some(queue::NOW - 600_000),
                updated_at_ms: Some(queue::NOW - 60_000),
            })
            .collect(),
        repo,
        oid,
        replaced: 3,
        ci: gic_core::landed::Ci::Fail,
        landed_at_ms: Some(queue::NOW - 3_600_000),
        headline: Some("Change the service layer".into()),
        retention: Default::default(),
        synced_at_ms: Some(queue::NOW),
        complete: true,
        settled: true,
        sync_failed: false,
        failed_checks: Vec::new(),
        ci_on: Some("e".repeat(40)),
        jobs: Vec::new(),
    };

    for (w, h) in PREVIEW_SIZES {
        let (mut app, _) = queue::app_with_full_list();
        let mut term = queue::sink(w, h);
        open_full_landed(&mut app);
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        let times = preview_times(&mut app, &mut term, &keys, |i| {
            // The rows are newest first, as `open_full_landed` built them.
            let repo = format!("org/repo-{}", i % 23);
            match full_landed_pr(i) {
                PrLink::Pr(number) => Update::PreviewNumber {
                    pr: PrNumber { repo, number },
                    view: Some(Box::new(long_pr(queue::pr(number)).into())),
                },
                PrLink::None | PrLink::Unknown => {
                    Update::LandingRuns(std::sync::Arc::new(runs(repo, format!("{:040x}", i))))
                }
            }
        });
        let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        let screen = check.backend().to_string();
        assert!(
            screen.contains("line 1: ") || screen.contains("Runs    "),
            "the pane holds an answer: {screen}"
        );
        assert!(
            screen.contains("Refresh failed"),
            "the retained preview has a warning: {screen}"
        );
        within_budget(&format!("landed preview {w}x{h} key to frame"), times);

        let (mut app, _) = queue::app_with_full_list();
        let mut term = queue::sink(w, h);
        open_full_activity(&mut app, |i| (i % 2 == 0).then_some(i as u64 + 1));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        let times = preview_times(&mut app, &mut term, &keys, |i| {
            let repo = format!("org/repo-{}", i % 23);
            if i % 2 == 0 {
                Update::PreviewNumber {
                    pr: PrNumber {
                        repo,
                        number: i as u64 + 1,
                    },
                    view: Some(Box::new(long_pr(queue::pr(i as u64 + 1)).into())),
                }
            } else {
                Update::LandingRuns(std::sync::Arc::new(runs(repo, "b".repeat(40))))
            }
        });
        within_budget(&format!("activity preview {w}x{h} key to frame"), times);
    }
}

/// Founder 2026-11-05, part 2: `:next` at its limit with the preview
/// beside the rows at 200x50, and below them at 149x60 (#642). Each `j` selects the next row, and its PR arrives from the
/// cache with a 2,000-line description; `J` scrolls. Key, answer and
/// frame stay within the budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_next_preview_repaints_within_budget() {
    use gic_core::session::Update;
    let _serial = serial();
    let keys = [KeyCode::Char('j'), KeyCode::Char('j'), KeyCode::Char('J')];
    for (w, h) in PREVIEW_SIZES {
        let (mut app, _) = queue::app_with_full_list();
        let mut term = queue::sink(w, h);
        // No groups: each `j` is a row.
        let shown = open_full_next(&mut app, false);
        app.update(&Update::Next {
            shown: std::sync::Arc::clone(&shown),
            syncing: false,
            problem: None,
        });
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        let times = preview_times(&mut app, &mut term, &keys, |i| {
            let pr = &shown.queue.rows[i].pr;
            Update::Preview {
                id: pr.id.clone(),
                pr: Some(Box::new(long_pr(pr.clone()).into())),
            }
        });
        let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        let screen = check.backend().to_string();
        assert!(
            screen.contains("line 1: "),
            "the pane holds an answer: {screen}"
        );
        within_budget(&format!("next preview {w}x{h} key to frame"), times);
    }
}

/// NEX-255: a full list while 8 changed rows fade, in the full colour
/// tier: each frame of the fade, with keys between, stays within the
/// budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_list_with_fading_rows_repaints_within_budget() {
    use gic_core::session::LIST_LIMIT;
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.set_background(
        Some(gic_tui::theme::Background::Dark),
        Some(gic_tui::theme::Colours {
            fg: [0xdc; 3],
            bg: [0x15, 0x19, 0x1f],
        }),
    );
    let mut prs: Vec<_> = (0..LIST_LIMIT as u64).map(queue::pr).collect();
    for p in prs.iter_mut().take(8) {
        p.comments_count += 1;
    }
    app.update(&queue::review_queue(prs));
    let mut moved = false;
    let keys = [KeyCode::Char('j'), KeyCode::Char('k')];
    let mut times = Vec::new();
    // Every 100 ms through hold and fade, and past it.
    for i in 0..40 {
        app.set_now(queue::NOW + i * 100);
        let start = Instant::now();
        app.handle_key(KeyEvent::from(keys[i as usize % 2]));
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        times.push(start.elapsed());
        moved |= app.next_frame_ms().is_some();
    }
    assert!(moved, "the rows faded");
    // The preview still waits for its read, which no session answers
    // here, and its label asks for frames (NEX-255): hide it to see the
    // fades alone.
    app.update(&gic_core::session::Update::Prefs(gic_core::prefs::Prefs {
        hide_preview: true,
        ..Default::default()
    }));
    assert_eq!(app.next_frame_ms(), None, "the fades are done");
    within_budget("fading rows", times);
}

/// The issues view's row `i` at the list limit (NEX-422): titles of each
/// length, every FIX state and ship tag, labels, assignees and a fix in
/// another repo.
fn full_issue(i: usize) -> gic_core::cache::StoredIssue {
    use gic_core::cache::{Label, RepoRecord, StoredIssue};
    use gic_core::issues::{
        Actor, FixPr, Fixes, IssueLinkRepo, IssueRecord, Ship, StateReason, SubIssues,
    };
    use gic_proto::{AuthorKind, CiState, IssueId, IssueState, PrState, ReviewDecision};
    let repo_id = 1 + (i % 23) as u64;
    let repo = RepoRecord {
        db_id: repo_id,
        node_id: format!("R_{repo_id}"),
        full_name: format!("org/repo-{repo_id}"),
        is_private: false,
    };
    let number = 10_000 + i as u64;
    let closed = i % 4 == 3;
    let fix = |n: u64, state: PrState| FixPr {
        title: None,
        node_id: format!("PR_{n}"),
        repo: IssueLinkRepo {
            db_id: repo_id,
            full_name: repo.full_name.clone(),
        },
        number: n,
        state,
        is_draft: n.is_multiple_of(5),
        created_at_ms: queue::NOW - 86_400_000,
        merged_at_ms: (state == PrState::Merged).then_some(queue::NOW - 3_600_000),
        merge_oid: (state == PrState::Merged).then(|| format!("{n:040x}")),
        review_decision: Some(ReviewDecision::Approved),
        review_known: n.is_multiple_of(3),
        ci_state: Some(if n.is_multiple_of(7) {
            CiState::Failure
        } else {
            CiState::Success
        }),
        ci_known: true,
        row: None,
        head_oid: None,
        author_login: Some(format!("author-{}", n % 40)),
        author_kind: if n.is_multiple_of(11) {
            AuthorKind::Bot
        } else {
            AuthorKind::User
        },
    };
    let prs: Vec<FixPr> = (0..i % 3)
        .map(|k| {
            let state = match (closed, k) {
                (true, 0) => PrState::Merged,
                (_, 1) => PrState::Closed,
                _ => PrState::Open,
            };
            fix(20_000 + (i * 3 + k) as u64, state)
        })
        .collect();
    let total = prs.len() as u64 + u64::from(i.is_multiple_of(17));
    StoredIssue {
        id: IssueId {
            host: gic_proto::Host::github_com(),
            repo_db_id: repo_id,
            number,
        },
        record: IssueRecord {
            repo: repo.clone(),
            number,
            node_id: format!("I_{i}"),
            title: format!(
                "{} issue {i}",
                "Sessions drop after token refresh ".repeat(1 + i % 5)
            ),
            body: None,
            state: if closed {
                IssueState::Closed
            } else {
                IssueState::Open
            },
            state_reason: closed.then_some(if i % 8 == 3 {
                StateReason::NotPlanned
            } else {
                StateReason::Completed
            }),
            state_reason_known: true,
            issue_type: Some(Some("Bug".into())),
            status: None,
            // NEX-426: the read's limit of 20 fields, every kind, three
            // single selects for the row's tags, and more than read.
            fields: Some(gic_core::issues::IssueFields {
                total: 23,
                items: (0..20)
                    .map(|k| {
                        use gic_core::issues::FieldKind;
                        let kind = [
                            FieldKind::SingleSelect,
                            FieldKind::Text,
                            FieldKind::Number,
                            FieldKind::Date,
                            FieldKind::MultiSelect,
                            FieldKind::SingleSelect,
                            FieldKind::Text,
                        ][k % 7];
                        gic_core::issues::IssueField {
                            name: format!("Field number {k} of the org"),
                            kind,
                            values: match kind {
                                FieldKind::MultiSelect => {
                                    (0..4).map(|o| format!("option-{o}")).collect()
                                }
                                FieldKind::Text => vec!["a longer text value ".repeat(4)],
                                _ => vec![format!("P{}", (i + k) % 4)],
                            },
                        }
                    })
                    .collect(),
            }),
            author_login: Some(format!("user{}", i % 50)),
            author_kind: AuthorKind::User,
            author_association: "MEMBER".into(),
            labels: (0..3)
                .map(|k| Label {
                    name: format!("label-{}", (i + k) % 300),
                    color: "ededed".into(),
                })
                .collect(),
            labels_total: 3,
            assignees: vec![Actor {
                login: format!("user{}", i % 30),
                kind: AuthorKind::User,
            }],
            assignees_total: 1,
            comments_total: Some(i as u64 % 40),
            thumbs_up: Some(i as u64 % 9),
            sub_issues: Some(SubIssues {
                total: 7,
                completed: 3,
            }),
            dependencies: None,
            parent: Some(None),
            duplicate_of: Some(None),
            created_at_ms: queue::NOW - 30 * 86_400_000,
            updated_at_ms: queue::NOW - i as i64 * 60_000,
            host_updated_at: "2026-09-24T10:00:00Z".into(),
            closed_at_ms: closed.then_some(queue::NOW - 86_400_000),
            fixes: (!i.is_multiple_of(13)).then_some(Fixes { total, prs }),
            closer: None,
        },
        fetched_at_ms: queue::NOW - 60_000,
        fixes_at_ms: Some(queue::NOW - 60_000),
        moved_to: None,
        ship: match i % 4 {
            0 => Ship::In {
                release: format!("v3.{}.0", i % 20),
                prerelease: false,
                reverted_by: None,
                reverted_unknown: false,
                only_prereleases: false,
            },
            1 => Ship::NotReleased,
            _ => Ship::NotMerged,
        },
        ship_at: None,
        state_read: None,
    }
}

/// NEX-422: the issues view at its list limit (`ISSUES_LIMIT`): the tab's
/// arrival, every key with the preview's description read and drawn, the
/// tab switch, the facet picker and the `/` filter on the Flow facts.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_issues_view_at_its_limit_repaints_within_budget() {
    use gic_core::session::{ISSUES_LIMIT, Update};
    use std::sync::Arc;
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Char('I')));
    let tabs = gic_core::issues::Tab::defaults();
    let issues: Vec<_> = (0..ISSUES_LIMIT).map(full_issue).collect();
    let sync = gic_core::cache::SyncStatus {
        last_attempt_at_ms: queue::NOW,
        last_synced_at_ms: Some(queue::NOW),
        last_synced_end_ms: None,
        complete: Some(true),
        read_all: Some(true),
        total: Some(ISSUES_LIMIT as u64),
        last_error: None,
        next_allowed_at_ms: None,
        hidden: None,
        waiting_error: None,
        asks_error: None,
        since_error: None,
        links_error: None,
    };
    let arrival = Update::IssueTab {
        key: tabs[0].key.clone(),
        view: Arc::new(gic_core::cache::IssueTabView {
            sync: Some(sync.clone()),
            issues: issues.clone(),
        }),
    };
    app.update(&Update::IssueTabSizes(
        tabs.iter()
            .map(|t| gic_core::cache::IssueTabSize {
                key: t.key.clone(),
                sync: Some(sync.clone()),
                rows_of: (1..=23)
                    .map(|r| {
                        gic_core::scope::RowsOf::of_repo(format!("org/repo-{r}"), ISSUES_LIMIT / 23)
                    })
                    .collect(),
            })
            .collect(),
    ));
    within_budget(
        "issues: arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    // The preview of every row: a long description, read once per row,
    // built before the clock starts (crates/tui/AGENTS.md).
    let body = "Under load, about 1 in 200 requests gets a 401 right after the token refresh. "
        .repeat(400);
    let doc = Arc::new(gic_core::markdown::Doc::parse(&body));
    let answers: Vec<Update> = issues
        .iter()
        .map(|i| Update::IssuePreview {
            id: i.id.clone(),
            preview: Some(Arc::new(gic_core::cache::IssuePreview {
                issue: i.clone(),
                doc: doc.clone(),
                reply: Some(gic_core::issues::Reply::NotKnown),
                moved_ref: None,
            })),
        })
        .collect();
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            app.ask_prefetch();
            start.elapsed()
        })
        .collect();
    within_budget("issues: key to frame", times);
    // Each move's answer arrives and draws.
    let reads: Vec<Duration> = (0..RUNS)
        .map(|i| {
            app.handle_key(KeyEvent::from(KeyCode::Char('j')));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            app.ask_prefetch();
            let answer = &answers[(i + 1).min(ISSUES_LIMIT - 1)];
            let start = Instant::now();
            app.update(answer);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(screen.contains("DESCRIPTION"), "{screen}");
    assert!(screen.contains("Under load, about 1 in 200"), "{screen}");
    within_budget("issues: preview arrival", reads);
    within_budget(
        "issues: tab switch",
        timed_switches(&mut app, &mut term, '1', '2'),
    );
    facet_budget(&mut app, &mut term);
    within_budget(
        "issues: filter key to frame",
        typed_filter(
            &mut app,
            &mut term,
            "fix:merged|failing -is:closed ship:released repo:repo-1 @user1",
        ),
    );
}
/// `n` rows of triage, `body` and the last comments' `reply` in each.
fn full_triage(n: usize, body: &str, reply: &str) -> gic_core::triage::Queue {
    use gic_core::triage::{Can, RepoState, Rules, Said, Staged, TriageFacts, Write};
    use gic_proto::{AuthorKind, IssueState};
    const DAY: i64 = 86_400_000;
    let rows: Vec<gic_core::triage::Row> = (0..n)
        .map(|i| {
            let mut issue = full_issue(i);
            let r = &mut issue.record;
            r.state = IssueState::Open;
            r.state_reason = None;
            r.closed_at_ms = None;
            r.closer = None;
            r.author_association = if i % 9 == 0 { "FIRST_TIMER" } else { "NONE" }.into();
            r.created_at_ms = queue::NOW - (1 + (i % 20) as i64) * DAY;
            r.updated_at_ms = queue::NOW - (i % 20) as i64 * DAY / 2;
            r.body = Some(body.to_owned());
            let said: Vec<Said> = (0..10)
                .map(|k| Said {
                    node_id: format!("C_{i}_{k}"),
                    login: Some(format!("user-{}", (i + k) % 50)),
                    kind: if k % 4 == 0 {
                        AuthorKind::Bot
                    } else {
                        AuthorKind::User
                    },
                    association: if (i + k) % 7 == 0 { "MEMBER" } else { "NONE" }.into(),
                    at_ms: r.created_at_ms + k as i64 * 3_600_000,
                    minimized: false,
                })
                .collect();
            let facts = TriageFacts {
                comments_total: 10 + (i % 3) as u64,
                recent: said[7..]
                    .iter()
                    .map(|s| (s.node_id.clone(), reply.to_owned()))
                    .collect(),
                said,
                acts: Vec::new(),
                acts_total: 0,
                suggestions: Some(Vec::new()),
                can: Can::default(),
                locked: false,
            };
            let rules = Rules {
                window_ms: 30 * DAY,
                ..Rules::default()
            };
            let judged = gic_core::triage::judge(&issue.record, &facts, &rules, None, queue::NOW);
            let tags = gic_core::triage::tags(&issue.record, &facts);
            gic_core::triage::Row {
                staged: (i % 13 == 0).then(|| Staged {
                    issue: issue.id.clone(),
                    seq: i as i64 + 1,
                    decided_at_ms: queue::NOW,
                    seen_updated: String::new(),
                    writes: vec![Write::Lock],
                    leaves: Vec::new(),
                    sending: false,
                }),
                issue,
                facts,
                judged,
                tags,
                similar: Vec::new(),
                facts_at_ms: queue::NOW,
                known: gic_core::triage::Known::Current,
                open_at_ms: queue::NOW,
            }
        })
        .collect();
    let (lanes, on_reporter, _, snoozed) = gic_core::triage::lanes(rows, &[], queue::NOW);
    let repos: Vec<RepoState> = (1..=23)
        .map(|r| RepoState {
            full_name: format!("org/repo-{r}"),
            repo_db_id: r,
            private: false,
            permission: Some("WRITE".into()),
            gone: false,
            triaged: true,
            creation_policy: Some("ALL".into()),
            sync: None,
            stored: 100,
            intake: None,
            needs_info: None,
            intake_unknown: true,
            needs_info_unknown: true,
            labels: (0..100).map(|l| format!("area: part {l}")).collect(),
            labels_total: 140,
            issue_types: Some(vec!["Bug".into(), "Feature".into()]),
        })
        .collect();
    gic_core::triage::Queue {
        lanes,
        on_reporter,
        on_reporter_unknown: 0,
        decisions_not_shown: 0,
        snoozed,
        repos,
        unknown_repos: 0,
        synced_at_ms: Some(queue::NOW),
        sync: None,
        warn_ms: 3 * DAY,
        alert_ms: 7 * DAY,
        window_ms: 30 * DAY,
    }
}

/// #735: the preview below the triage rows, with a description and three
/// comments at GitHub's limit, each of one line: a new row (its text is
/// wrapped), the same row scrolled, an answer, and over 150 columns.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn the_triage_pane_at_its_limit_repaints_within_budget() {
    let _serial = serial();
    // Words of one and two cells, and one with a mark.
    let line = "The PDF \u{2014} the invoice\u{2019}s \u{65e5}\u{672c} e\u{301}tage ";
    let text: String = line.chars().cycle().take(65_536).collect();
    let q = full_triage(100, &text, &text);
    let arrival = gic_core::session::Update::TriageQueue(std::sync::Arc::new(q));
    for (w, h) in [(149, 60), (120, 30), (200, 50)] {
        let (mut app, _) = queue::app_with_full_list();
        app.handle_key(KeyEvent::from(KeyCode::Char('I')));
        app.handle_key(KeyEvent::from(KeyCode::Char('4')));
        let mut term = queue::sink(w, h);
        let what = |step: &str| format!("triage pane at {w}x{h}: {step}");
        let arrivals = timed_arrivals(&mut app, &mut term, &arrival);
        within_budget(&what("arrival"), arrivals);
        let mut press = |keys: &[char], runs: usize| -> Vec<Duration> {
            (0..runs)
                .map(|i| {
                    let start = Instant::now();
                    app.handle_key(KeyEvent::from(KeyCode::Char(keys[i % keys.len()])));
                    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
                    start.elapsed()
                })
                .collect()
        };
        within_budget(&what("a new row"), press(&['j'], 60));
        within_budget(&what("scrolled"), press(&['J', 'J', 'J', 'K'], 200));
        let mut other = queue::sink(if w < 150 { 160 } else { 140 }, h);
        let resizes = (0..RUNS * 2).map(|i| {
            let term = if i % 2 == 0 { &mut other } else { &mut term };
            let start = Instant::now();
            draw_synced(term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        });
        within_budget(&what("over 150 columns"), resizes.collect());
        let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        check.draw(|f| app.render(f)).unwrap();
        let screen = check.backend().to_string();
        assert!(screen.contains("The PDF"), "{screen}");
    }
}

/// NEX-424: the Triage tab with a full queue: 23 repos at their limit of
/// 100 issues (`triage::REPO_LIMIT`), in every lane, each with ten
/// comments read, a long description, tags and a staged decision on
/// some. The queue's arrival, every key with the preview drawn, a mark,
/// and a picker over the repo's labels.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_full_triage_queue_repaints_within_budget() {
    use gic_core::session::Update;
    use std::sync::Arc;
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    app.handle_key(KeyEvent::from(KeyCode::Char('I')));
    app.handle_key(KeyEvent::from(KeyCode::Char('4')));
    let body = "Since v3.8.0 the PDF invoice no longer shows our EU VAT number. \
                See https://example.com/a for the steps.\n"
        .repeat(60);
    let n = 23 * gic_core::triage::REPO_LIMIT;
    let q = full_triage(n, &body, &"A long reply. ".repeat(40));
    let waiting = q.waiting();
    assert!(waiting > 1000, "{waiting} rows wait");
    let arrival = Update::TriageQueue(Arc::new(q));
    within_budget(
        "triage: arrival",
        timed_arrivals(&mut app, &mut term, &arrival),
    );
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('G'),
        KeyCode::Char('k'),
        KeyCode::Char('g'),
        KeyCode::Char(' '),
    ];
    let times: Vec<Duration> = (0..400)
        .map(|i| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("triage: key to frame", times);
    let mut check = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 50)).unwrap();
    check.draw(|f| app.render(f)).unwrap();
    let screen = check.backend().to_string();
    assert!(screen.contains("WHO SPOKE"), "{screen}");
    assert!(screen.contains("DESCRIPTION"), "{screen}");
    // The labels picker over 100 labels: open, move, close.
    let picker: Vec<Duration> = (0..RUNS)
        .flat_map(|_| [KeyCode::Char('l'), KeyCode::Char('j'), KeyCode::Esc])
        .map(|k| {
            let start = Instant::now();
            app.handle_key(KeyEvent::from(k));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    within_budget("triage: labels picker", picker);
    send_budget(&mut app, &mut term);
}

/// The send dialog at its limit (re-check of #751): 500 staged decisions,
/// each with a comment at GitHub's limit, half of them changed since.
/// Its arrival, each way to scroll, a kept one and a resize.
fn send_budget(app: &mut gic_tui::app::App, term: &mut queue::Sink) {
    use gic_core::session::Update;
    use gic_core::triage::{Batch, BatchIssue, Write};
    use std::sync::Arc;
    let body = |i: usize| {
        let line = format!("Thanks for the report {i}: it ships with the next release. ");
        // One long paragraph, or many short ones.
        let sep = if i.is_multiple_of(2) { "" } else { "\n" };
        (line + sep).repeat(1_100)
    };
    let issues = (0..500)
        .map(|i| BatchIssue {
            id: gic_proto::IssueId {
                host: gic_proto::Host::github_com(),
                repo_db_id: 1,
                number: 1_000 + i as u64,
            },
            reference: format!("example-org/service-{:02}#{}", i % 40, 1_000 + i),
            title: "Retry token refresh on 401 with a backoff that grows".into(),
            lines: vec![
                format!("comment on example-org/service-{:02}#{}", i % 40, 1_000 + i),
                format!(
                    "add the labels `kind/bug`, `area/networking`, `priority/critical` to \
                     example-org/service-{:02}#{}",
                    i % 40,
                    1_000 + i
                ),
            ],
            notes: vec!["who can read it: everyone".into()],
            leaves: vec!["the comment".into()],
            writes: vec![
                Write::Comment {
                    body: body(i),
                    asks_info: false,
                },
                Write::Lock,
            ],
            changed: i
                .is_multiple_of(2)
                .then(|| "jo (member) commented 1m ago".into()),
            refused: None,
        })
        .collect();
    let prepared = Update::TriagePrepared(Arc::new(Batch {
        read_at_ms: queue::NOW,
        viewer: "torben".into(),
        issues,
    }));
    let mut step = |app: &mut gic_tui::app::App, what: &mut dyn FnMut(&mut gic_tui::app::App)| {
        let start = Instant::now();
        what(app);
        draw_synced(term, |f| app.render_linked(f)).unwrap();
        start.elapsed()
    };
    let arrivals: Vec<Duration> = (0..RUNS)
        .map(|_| {
            app.handle_key(KeyEvent::from(KeyCode::Char('w')));
            let t = step(app, &mut |app| app.update(&prepared));
            app.handle_key(KeyEvent::from(KeyCode::Esc));
            t
        })
        .collect();
    within_budget("triage send: arrival", arrivals);
    app.handle_key(KeyEvent::from(KeyCode::Char('w')));
    app.update(&prepared);
    step(app, &mut |_| {});
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char(' '),
        KeyCode::Up,
    ];
    let times: Vec<Duration> = (0..200)
        .map(|i| {
            step(app, &mut |app| {
                app.handle_key(KeyEvent::from(keys[i % 4]));
            })
        })
        .collect();
    within_budget("triage send: key to frame", times);
    // Up, to changed ones that are not kept yet: `k` wraps the list again.
    let kept: Vec<Duration> = (0..RUNS)
        .map(|_| {
            for _ in 0..3 {
                step(app, &mut |app| {
                    app.handle_key(KeyEvent::from(KeyCode::PageUp));
                });
            }
            step(app, &mut |app| {
                app.handle_key(KeyEvent::from(KeyCode::Char('k')));
            })
        })
        .collect();
    within_budget("triage send: keep", kept);
    app.handle_key(KeyEvent::from(KeyCode::Esc));
}

/// NEX-423: the issue view at a long conversation: the newest 1,000
/// comments a read keeps (10 pages of 100), each a few lines of markdown,
/// 100 timeline events between them (the newest 100 a read keeps), and a
/// description at GitHub's limit (65,536 characters), in lines wider than
/// the screen. Its arrival, a key on it, `b` (every text again), a new
/// visit's marks and the per-second rebuild of the ages each fit the
/// frame budget.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_keystroke_in_a_long_issue_view_repaints_within_budget() {
    use gic_core::cache::{IssuePage, StoredIssueDetail};
    use gic_core::grammar::IssueTarget;
    use gic_core::issues::{Actor, IssueComment, Timeline, TimelineItem};
    use gic_core::session::Update;
    use gic_proto::AuthorKind;
    let _serial = serial();
    let (mut app, mut term) = queue::app_with_full_list();
    let mut issue = full_issue(1);
    let word = "w".repeat(30);
    let mut body: Vec<String> = Vec::new();
    let mut size = 0;
    for i in 0.. {
        let line = format!("line {i}: {word} {word} {word} {word} {word} {word}");
        if size + line.len() + 1 > 65_536 {
            break;
        }
        size += line.len() + 1;
        body.push(line);
    }
    issue.record.body = Some(body.join("\n"));
    let comments: Vec<IssueComment> = (0..1_000)
        .map(|i| IssueComment {
            node_id: format!("IC_{i}"),
            author_login: Some(format!("user{}", i % 60)),
            author_kind: if i % 9 == 0 { AuthorKind::Bot } else { AuthorKind::User },
            author_association: if i % 3 == 0 { "MEMBER" } else { "NONE" }.into(),
            body: format!(
                "Comment {i}: the refresh **still** drops sessions.\n\n- step one {word}\n- step two\n\n```\nlog line {i} {word} {word}\n```"
            ),
            created_at_ms: queue::NOW - 20 * 86_400_000 + i as i64 * 1_000_000,
            updated_at_ms: queue::NOW,
            is_minimized: i % 50 == 0,
            minimized_reason: (i % 50 == 0).then(|| "SPAM".into()),
        })
        .collect();
    let events: Vec<TimelineItem> = (0..100)
        .map(|i| TimelineItem {
            kind: ["labeled", "assigned", "connected"][i % 3].into(),
            at_ms: queue::NOW - 20 * 86_400_000 + i as i64 * 9_000_000,
            actor: Some(Actor {
                login: format!("user{}", i % 7),
                kind: AuthorKind::User,
            }),
            subject: Some(format!("label-{i}")),
        })
        .collect();
    let docs = comments
        .iter()
        .map(|c| std::sync::Arc::new(gic_core::markdown::Doc::parse(&c.body)))
        .collect();
    let target = IssueTarget::Id(issue.id.clone());
    let page = Update::IssuePage {
        target: target.clone(),
        page: Some(std::sync::Arc::new(IssuePage {
            doc: std::sync::Arc::new(gic_core::markdown::Doc::parse(&body.join("\n"))),
            issue,
            detail: Some(StoredIssueDetail {
                fetched_at_ms: queue::NOW - 60_000,
                issue_updated_ms: None,
                comments_total: 1_000,
                comments,
                older: false,
                timeline: Timeline {
                    total: 100,
                    items: events,
                },
            }),
            comment_docs: docs,
            related: None,
            parent: None,
            landing: None,
            moved_ref: None,
            intake: None,
        })),
    };
    app.handle_action(gic_tui::action::Action::OpenIssue(
        Box::new(target.clone()),
        None,
    ));
    draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
    // Each arrival a new read: a new page, so every text is built again.
    let arrivals: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let fresh = match &page {
                Update::IssuePage { target, page } => Update::IssuePage {
                    target: target.clone(),
                    page: page.as_ref().map(|p| std::sync::Arc::new((**p).clone())),
                },
                _ => unreachable!(),
            };
            let start = Instant::now();
            app.update(&fresh);
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    // The visit: 500 comments new since it.
    app.update(&Update::IssueOpened {
        target,
        opened: Some(gic_core::seen::Opened {
            at_ms: queue::NOW - 10 * 86_400_000,
            data_ms: queue::NOW - 10 * 86_400_000,
            head: None,
        }),
        left: 0,
    });
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('n'),
        KeyCode::Char('G'),
        KeyCode::Char('N'),
        KeyCode::Char('g'),
        KeyCode::Char('b'),
    ];
    let times: Vec<Duration> = (0..210)
        .map(|i| {
            // Each run a new second: the ages are built again.
            app.set_now(queue::NOW + i as i64 * 1_000);
            let start = Instant::now();
            app.handle_key(KeyEvent::from(keys[i % keys.len()]));
            draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
            start.elapsed()
        })
        .collect();
    let screen = {
        // Tall enough for the facts with 20 issue fields (NEX-426).
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 80)).unwrap();
        t.draw(|f| app.render(f)).unwrap();
        t.backend().to_string()
    };
    assert!(
        screen.contains("CONVERSATION") || screen.contains("Comment"),
        "{screen}"
    );
    within_budget("issue view: arrival", arrivals);
    within_budget("issue view: key to frame", times);
}

/// NEX-297: every file of a diff at GitHub's limit marked Viewed and not
/// sent yet: `V` and other keys, the question about them, and the report
/// when each file is refused for a reason of its own.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn viewed_marks_at_the_limit_repaint_within_budget() {
    let _serial = serial();
    use gic_core::diff::rows::DiffRows;
    use gic_core::diff::{FileDiff, FileStatus, PrDiff};
    use gic_core::session::Update;
    use gic_core::viewed::{Outcome, Plan, Sent};
    use gic_tui::action::Action;
    use gic_tui::components::diff::DiffView;
    let (mut app, mut term, mut commands) = queue::app_with_full_list_and_commands();
    let pr = queue::pr(0);
    let view =
        DiffView::new(pr.clone(), &[], std::sync::Arc::default()).with_node_id(Some("PR_1".into()));
    app.handle_action(Action::Push(Box::new(view)));
    let files: Vec<FileDiff> = (0..3_000)
        .map(|i| FileDiff {
            path: format!("crates/c{}/src/m{}/f{i}.rs", i / 100, i / 10),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 3,
            deletions: 1,
            patch: Some("@@ -1,2 +1,4 @@\n a\n-b\n+c\n+d\n+e".into()),
            blob_oid: None,
        })
        .collect();
    app.update(&Update::Diff {
        id: pr.id.clone(),
        diff: std::sync::Arc::new(DiffRows::new(PrDiff {
            head_oid: "e".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files_total: 3_000,
            files,
            fetched_at_ms: 0,
            blob_oids_known: true,
        })),
        current: true,
    });
    let key = |c| KeyEvent::from(KeyCode::Char(c));
    let mut frame = |app: &mut gic_tui::app::App, k: KeyEvent| {
        while commands.try_recv().is_ok() {}
        let start = Instant::now();
        app.handle_key(k);
        draw_synced(&mut term, |f| app.render_linked(f)).unwrap();
        start.elapsed()
    };
    for _ in 0..2_900 {
        app.handle_key(key('V'));
    }
    let times = (0..200)
        .map(|i| frame(&mut app, key(['V', 'j', '}', 'u'][i % 4])))
        .collect();
    within_budget("viewed marks: key to frame", times);
    let check = |app: &gic_tui::app::App| {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        t.draw(|f| app.render(f)).unwrap();
        t.backend().to_string()
    };
    let screen = check(&app);
    assert!(screen.contains(" to send"), "{screen}");

    // The question, and each key in it: `j` does nothing there.
    let asks = (0..RUNS)
        .map(|_| {
            let took = frame(&mut app, KeyEvent::from(KeyCode::Esc));
            assert!(app.dialog_open());
            app.handle_key(key('n'));
            app.handle_key(key(']'));
            took
        })
        .collect();
    within_budget("viewed marks: leave to question", asks);
    app.handle_key(KeyEvent::from(KeyCode::Esc));
    let screen = check(&app);
    assert!(screen.contains("files Viewed on GitHub?"), "{screen}");
    let plan = app.marks_asked().expect("the question").clone();
    app.update(&Update::ViewedPrepared(Box::new(plan.clone())));
    let times = (0..100).map(|_| frame(&mut app, key('j'))).collect();
    within_budget("viewed marks: question key to frame", times);

    app.handle_key(key('y'));
    let sent = |plan: &Plan| Sent {
        files: plan
            .marks
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let why = format!("refused {i}: {}", "a long reason ".repeat(8));
                (m.clone(), Outcome::Failed(why))
            })
            .collect(),
        moved_to: None,
        token_refused: false,
    };
    let report = Update::ViewedSent {
        pr: plan.pr.clone(),
        sent: sent(&plan),
        refresh_failed: None,
    };
    let start = Instant::now();
    app.update(&report);
    let took = start.elapsed();
    assert!(took.as_millis() < 16, "the report took {took:?}");
    let times = (0..100).map(|_| frame(&mut app, key('j'))).collect();
    within_budget("viewed marks: report key to frame", times);
    let screen = check(&app);
    assert!(screen.contains("more, for other reasons"), "{screen}");
}
