//! Takes for the README and launch videos (`docs/demo/README.md`):
//! the real app, driven by keys at a fixed time, with the scripted
//! session of `gic demo` (`gic_core::demo`), which answers each request
//! from its world: the org `world::ORG`, the viewer `ana-oc`. Each
//! frame is written as JSON cells for the studio page to draw.
//! `node docs/demo/record.mjs --takes` runs it; by hand:
//! `GIC_DEMO=<absolute dir>
//! GIC_SHOTS_THEME=cendre cargo test -p gic-tui --test render --
//! --ignored --exact shots::demo::demo`.
//!
//! `takes_hold` runs every take in the normal suite and writes
//! nothing: each named frame must show what its name says, and no
//! frame may show a real name or link.

use super::*;
use gic_core::demo::{self, world};
use std::collections::HashMap;

/// A flag of a style, as the studio reads it (`docs/demo/studio`).
const FLAGS: [Modifier; 5] = [
    Modifier::BOLD,
    Modifier::DIM,
    Modifier::ITALIC,
    Modifier::UNDERLINED,
    Modifier::CROSSED_OUT,
];

/// One recording: keys in, frames out.
struct Take {
    h: Harness,
    p: &'static Palette,
    w: u16,
    rows: u16,
    /// The session that answers the app: the world at `NOW`.
    demo: demo::Demo,
    /// The app's clock: `NOW`, until `wait` moves it on.
    now: i64,
    /// Keys pressed since the last frame.
    keys: Vec<String>,
    styles: Vec<String>,
    index: HashMap<String, usize>,
    frames: Vec<String>,
}

impl Take {
    /// The queue, the first frame: `start` (NEX-453). The app starts as
    /// `gic demo` does: with what the session sends before any request
    /// (the account, the first section, every tab's count).
    fn new(p: &'static Palette, w: u16, rows: u16) -> Self {
        // The header a new account has: the films show what one sees.
        let mut h = Harness::themed(themed(p)).one_line_header();
        h.app
            .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
        h.app.set_start(gic_core::config::Start::Queue);
        let demo = demo::Demo::film(NOW);
        for update in demo.start() {
            h.app.update(&update);
        }
        h.app
            .update(&Update::History(vec!["landed --since 3d".into()]));
        let mut take = Self {
            h,
            p,
            w,
            rows,
            demo,
            now: NOW,
            keys: Vec::new(),
            styles: Vec::new(),
            index: HashMap::new(),
            frames: Vec::new(),
        };
        take.settle();
        take.shot(
            "start",
            &["  queue ", "WAITING ON ME", "Following 11", "Shipped 8"],
        );
        take
    }

    /// Answer what the app asked for, as `gic demo`'s session does
    /// (`gic_core::demo`). A request the world does not hold fails the
    /// take: a frame after it would show a failure, not the view.
    fn answer(&mut self) {
        for c in commands_of(&mut self.h) {
            let answer = self.demo.answer(c.clone(), self.now);
            assert!(answer.held, "the demo world does not hold {c:?}");
            for update in &answer.updates {
                self.h.app.update(update);
            }
        }
    }

    /// Answer, draw once so the view asks for what it shows (the
    /// preview, colours), and answer that too.
    fn settle(&mut self) {
        self.h.app.set_now(self.now);
        for _ in 0..3 {
            self.answer();
            self.h.drawn(self.w, self.rows);
            self.h.app.ask_prefetch();
        }
        // Past the preview's dwell, then back to the take's time.
        self.answer();
        self.h.app.set_now(self.now + 1_000);
        self.h.drawn(self.w, self.rows);
        self.h.app.ask_prefetch();
        self.answer();
        self.h.app.set_now(self.now);
        self.h.drawn(self.w, self.rows);
        self.h.app.ask_prefetch();
        self.answer();
    }

    /// Press one key; its frame comes with the next `shot`.
    fn press(&mut self, code: KeyCode) -> &mut Self {
        self.h.press(code);
        self.settle();
        self.keys.push(name(code));
        self
    }

    /// Let `ms` pass with no key: a message in the header goes, and the
    /// session reads its world again, so no fact turns old on the way.
    fn wait(&mut self, ms: i64) -> &mut Self {
        self.now += ms;
        for update in self.demo.poll(self.now) {
            self.h.app.update(&update);
        }
        self.settle();
        self
    }

    /// The frame now, named `label` (empty: a step on the way to the
    /// next named frame), with the keys pressed since the last one. A
    /// named frame must show each text of `shows`.
    fn shot(&mut self, label: &str, shows: &[&str]) -> &mut Self {
        let keys = std::mem::take(&mut self.keys);
        let text = self.frame(label, &keys, "key");
        assert!(
            label.is_empty() || !shows.is_empty(),
            "frame {label} names no text to show"
        );
        for s in shows {
            assert!(
                text.contains(s),
                "frame {label} (keys {keys:?}) does not show {s:?}:\n{text}"
            );
        }
        self
    }

    /// Press one key, and name the frame after it.
    fn key(&mut self, code: KeyCode, label: &str, shows: &[&str]) -> &mut Self {
        self.press(code).shot(label, shows)
    }

    /// Press one key: a frame on the way.
    fn step(&mut self, code: KeyCode) -> &mut Self {
        self.press(code).shot("", &[])
    }

    /// Type `text` one key at a time, a frame after each.
    fn typed(&mut self, text: &str) -> &mut Self {
        for c in text.chars() {
            self.h.press(KeyCode::Char(c));
            self.settle();
            self.frame("", &[c.to_string()], "type");
        }
        self
    }

    fn style(&mut self, cell: &ratatui::buffer::Cell) -> usize {
        let p = self.p;
        let (mut fg, mut bg) = (colour(cell.fg, p, p.fg), colour(cell.bg, p, p.bg));
        if cell.modifier.contains(Modifier::REVERSED) {
            std::mem::swap(&mut fg, &mut bg);
        }
        let flags = FLAGS
            .iter()
            .enumerate()
            .filter(|(_, m)| cell.modifier.contains(**m))
            .map(|(i, _)| 1 << i)
            .sum::<u8>();
        let key = format!("[\"{fg}\",\"{bg}\",{flags}]");
        if let Some(i) = self.index.get(&key) {
            return *i;
        }
        self.styles.push(key.clone());
        self.index.insert(key, self.styles.len() - 1);
        self.styles.len() - 1
    }

    /// Keep the frame on screen as JSON runs of one style; its text,
    /// row by row, is returned. A wide glyph takes two columns: the
    /// cell after it is not written, or the browser moves the row.
    fn frame(&mut self, label: &str, keys: &[String], kind: &str) -> String {
        let backend = self.h.drawn(self.w, self.rows);
        let buf = backend.buffer().clone();
        let mut rows = Vec::new();
        let mut text = String::new();
        for y in 0..self.rows {
            let mut runs: Vec<(usize, String)> = Vec::new();
            let mut x = 0;
            while x < self.w {
                let cell = &buf[(x, y)];
                let s = self.style(cell);
                let t = cell.symbol();
                text.push_str(t);
                match runs.last_mut() {
                    Some((rs, rt)) if *rs == s => rt.push_str(t),
                    _ => runs.push((s, t.to_owned())),
                }
                x += ratatui::buffer::CellWidth::cell_width(t).max(1);
            }
            text.push('\n');
            let runs: Vec<String> = runs
                .iter()
                .map(|(s, t)| format!("[{s},{}]", json(t)))
                .collect();
            rows.push(format!("[{}]", runs.join(",")));
        }
        let lower = text.to_lowercase();
        for d in demo::DENIED {
            assert!(
                !lower.contains(d),
                "frame {label} (keys {keys:?}) shows {d:?}:\n{text}"
            );
        }
        let keys: Vec<String> = keys.iter().map(|k| json(k)).collect();
        self.frames.push(format!(
            "{{\"label\":{},\"kind\":\"{kind}\",\"keys\":[{}],\"rows\":[{}]}}",
            json(label),
            keys.join(","),
            rows.join(",\n")
        ));
        text
    }

    /// Write the take to `dir`, if one is given.
    // A recording tool, not the render path: it writes files.
    #[allow(clippy::disallowed_methods)]
    fn write(&self, dir: Option<&str>, name: &str) {
        assert!(
            self.keys.is_empty(),
            "take {name} ends on keys with no frame"
        );
        let Some(dir) = dir else {
            return;
        };
        let theme = look();
        let mode = self.p.kind.name();
        let file = format!("{dir}/{name}.{}-{mode}.json", theme.name());
        let body = format!(
            "{{\"take\":{},\"theme\":\"{}\",\"mode\":\"{mode}\",\"cols\":{},\"rows\":{},\"fg\":\"{}\",\"bg\":\"{}\",\"styles\":[{}],\"frames\":[\n{}\n]}}\n",
            json(name),
            theme.name(),
            self.w,
            self.rows,
            hex(self.p.fg),
            hex(self.p.bg),
            self.styles.join(","),
            self.frames.join(",\n")
        );
        std::fs::write(file, body).unwrap();
    }
}

fn name(code: KeyCode) -> String {
    match code {
        KeyCode::Char(' ') => "space".into(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "⏎".into(),
        KeyCode::Esc => "esc".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::BackTab => "⇧tab".into(),
        KeyCode::Up => "↑".into(),
        KeyCode::Down => "↓".into(),
        KeyCode::Left => "←".into(),
        KeyCode::Right => "→".into(),
        other => format!("{other:?}"),
    }
}

fn json(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

use KeyCode::{Char, Enter, Esc};

/// Every take, in one palette, written to `dir` if one is given.
/// Labels are the films' contract (`docs/demo/films.js`); each named
/// frame checks what it shows, so a key that moved fails here.
fn takes(p: &'static Palette, dir: Option<&str>) {
    takes_at(p, 120, "", dir);
    // The 16:9 films: wide enough for the preview beside the rows.
    takes_at(p, 156, "_wide", dir);

    // A small terminal: the queue, what landed, one diff.
    let mut t = Take::new(p, 96, 30);
    t.shot("next", &["  queue ", "WAITING ON ME"]);
    t.key(Char('L'), "landed", &["  landed ", "main red in"]);
    t.step(Esc);
    t.step(Enter)
        .key(Char('d'), "diff", &["#4812 › diff ", "src/session.rs"]);
    t.write(dir, "social");
}

/// The takes of 35 rows, `w` columns wide; `end` ends each name.
fn takes_at(p: &'static Palette, w: u16, end: &str, dir: Option<&str>) {
    // The hero loop: queue, why, one PR, its diff, what landed,
    // what is red, search, and back to the queue. Every tab of the
    // queue knows its count, and its last lane is on the screen.
    let mut t = Take::new(p, w, 35);
    t.shot(
        "next",
        &[
            "  queue ",
            "WAITING ON ME",
            "READY TO MERGE",
            "billing#1212",
            "Following 11",
            "Shipped 8",
        ],
    );
    t.key(Enter, "pr", &["· queue › #4812 "]);
    t.key(
        Char('d'),
        "diff",
        &["· queue › #4812 › diff ", "src/session.rs"],
    );
    t.key(Char('L'), "landed", &["  landed ", "main red in"]);
    t.step(Char(':'))
        .typed("ci")
        .key(Enter, "ci", &["  CI ", "branches red"]);
    t.step(Char(':'))
        .typed("search lock")
        .key(Enter, "search", &["· search ", "search lock"]);
    t.step(Esc).key(Esc, "end", &["  queue ", "WAITING ON ME"]);
    t.write(dir, &format!("hero{end}"));

    // Why a PR waits, and its history: commits, versions, threads.
    let mut t = Take::new(p, w, 35);
    t.shot("next", &["  queue ", "WAITING ON ME"]);
    t.key(Enter, "pr", &["· queue › #4812 "]);
    t.key(Char('T'), "xray", &["· queue › #4812 › x-ray ", "›▸ v1 "]);
    // Unfold v1, the version I reviewed, then its gone head: my
    // thread on it.
    t.step(Char('l')).step(Char('j')).step(Char('j'));
    t.key(
        Char('l'),
        "xray2",
        &["no longer in the PR (force push", ":85 you · 1d ago"],
    );
    t.write(dir, &format!("next{end}"));

    // What landed, the red landing, its runs, the failed job's log at
    // its first error, once the "reading" message went.
    let mut t = Take::new(p, w, 35);
    t.key(Char('L'), "landed", &["  landed ", "main red in"]);
    t.step(Char('n')).step(Char('n')).key(
        Char('n'),
        "red",
        &["Tests first failed here", "Bump the TLS crate to 0.24"],
    );
    t.key(Char('C'), "runs", &["runs ", "✗ Tests"]);
    t.press(Enter)
        .wait(gic_tui::components::status::MESSAGE_MS)
        .shot("log", &["› log test (linux)", "error 1 of 3"]);
    t.write(dir, &format!("landed{end}"));

    // One change's way after its merge: what I follow, mine whose CI on
    // main failed, its path, that run, its log, and what came of my PRs.
    let mut t = Take::new(p, w, 35);
    t.key(
        Char('F'),
        "following",
        &["Following 11", "OFF TRACK", "ON THE WAY", "ARRIVED"],
    );
    t.key(
        Char('j'),
        "chosen",
        &["OFF TRACK", "› api-gateway#4809", "its CI on main fails"],
    );
    t.key(
        Enter,
        "pr",
        &[
            "› #4809 ",
            "✓ PR ─ ✓ merge ─ ✗ main CI ─ ◦ release",
            "its CI on main fails",
            "failing: Tests",
        ],
    );
    t.key(Char('.'), "goto", &["go to ", "CI runs"]);
    t.step(Char('c'))
        .key(Enter, "runs", &["› #4809 › ", "runs ", "✗ Tests"]);
    t.press(Enter)
        .wait(gic_tui::components::status::MESSAGE_MS)
        .shot("log", &["› log test (linux)", "error 1 of 3"]);
    t.step(Esc)
        .step(Esc)
        .key(Esc, "back", &["OFF TRACK", "#4809"]);
    t.key(
        Char('4'),
        "shipped",
        &[
            "Shipped 8",
            "8 opened → 4 merged → 2 released",
            "released in v2.14.0",
            "not seen in a release  2",
            "its CI on main fails",
        ],
    );
    t.step(Char('j')).key(
        Char('j'),
        "mine",
        &["not seen in a release  2", "› api-gateway#4809"],
    );
    t.write(dir, &format!("follow{end}"));

    // A review: the diff, the next open thread, approve, cancel.
    let mut t = Take::new(p, w, 35);
    t.key(Enter, "pr", &["· queue › #4812 "]);
    t.key(
        Char('d'),
        "diff",
        &["· queue › #4812 › diff ", "src/session.rs"],
    );
    t.key(Char('n'), "thread", &["›          ▸ ◉ you · 1d ago"]);
    t.key(
        Char('v'),
        "approve",
        &[&format!("Approve {}/api-gateway#4812", world::ORG)],
    );
    t.key(Esc, "cancelled", &["cancelled; nothing was sent"]);
    t.write(dir, &format!("review{end}"));

    // Activity, and the theme picker.
    let mut t = Take::new(p, w, 35);
    t.key(Char('A'), "activity", &["  activity ", "since you looked"]);
    t.step(Esc);
    t.step(Char(':'))
        .typed("theme")
        .key(Enter, "theme", &["┌ theme "]);
    t.key(Esc, "back", &["  queue ", "WAITING ON ME"]);
    t.write(dir, &format!("tour{end}"));

    // How it feels: from view to view, one key each.
    let mut t = Take::new(p, w, 35);
    t.step(Char('j')).step(Char('j')).step(Char('j'));
    t.step(Char('k')).step(Char('k')).step(Char('k'));
    t.step(Enter).step(Char('d')).step(Char('n')).step(Esc);
    t.step(Esc).step(Char('L')).step(Char('n')).step(Char('n'));
    t.step(Char('n')).step(Char('A')).step(Char('j'));
    t.step(Char(':'))
        .typed("ci")
        .key(Enter, "ci", &["  CI ", "branches red"]);
    t.step(Char(':'))
        .typed("next")
        .key(Enter, "next", &["  queue ", "WAITING ON ME"]);
    t.write(dir, &format!("speed{end}"));
}

/// The takes hold in the normal suite: every take, one palette, every
/// check, no file.
#[test]
fn takes_hold() {
    takes(&ITERM_DARK, None);
}

#[test]
#[ignore = "writes the demo takes; set GIC_DEMO"]
// A recording tool, not the render path: it writes files.
#[allow(clippy::disallowed_methods)]
fn demo() {
    let Ok(dir) = std::env::var("GIC_DEMO") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for p in [&ITERM_DARK, &TERMINAL_LIGHT] {
        takes(p, Some(&dir));
    }
}

/// `gic demo` as the binary runs it (#673): the app in demo mode, with
/// the answers of the live session at `NOW`.
struct Live {
    h: Harness,
    demo: demo::Demo,
    /// The app's clock: `NOW`, until `poll` moves it on.
    now: i64,
    w: u16,
    rows: u16,
    /// What the app asked the session for, in order.
    asked: Vec<Command>,
}

impl Live {
    /// The demo on the PR list, for the tests that begin there.
    fn new(icons: IconSet, w: u16, rows: u16) -> Self {
        Self::starting(gic_core::config::Start::Prs, icons, w, rows)
    }

    fn starting(start: gic_core::config::Start, icons: IconSet, w: u16, rows: u16) -> Self {
        let mut h = Harness::new(icons).one_line_header();
        h.app.set_demo(true);
        h.app
            .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
        h.app.set_start(start);
        let demo = demo::Demo::live(NOW);
        for update in demo.start() {
            h.app.update(&update);
        }
        let mut live = Self {
            h,
            demo,
            now: NOW,
            w,
            rows,
            asked: Vec::new(),
        };
        live.settle();
        live
    }

    /// Answer what the app asked for, held or not, as the session does.
    fn answer(&mut self) {
        for c in commands_of(&mut self.h) {
            for update in self.demo.answer(c.clone(), self.now).updates {
                self.h.app.update(&update);
            }
            self.asked.push(c);
        }
    }

    /// As `Take::settle`: answer, draw, and answer what the frame asks.
    fn settle(&mut self) {
        let now = self.now;
        for now in [now, now, now, now + 1_000, now] {
            self.answer();
            self.h.app.set_now(now);
            self.h.drawn(self.w, self.rows);
            self.h.app.ask_prefetch();
        }
        self.answer();
    }

    /// Press one key and give the screen after it.
    fn press(&mut self, code: KeyCode) -> String {
        self.h.press(code);
        self.settle();
        self.h.screen(self.w, self.rows)
    }

    /// The clock moves to the session's next poll: it reads its world
    /// again, and the views take it in. Gives the screen after it.
    fn poll(&mut self) -> String {
        self.now += i64::try_from(demo::POLL.as_millis()).unwrap();
        self.h.app.set_now(self.now);
        for update in self.demo.poll(self.now) {
            self.h.app.update(&update);
        }
        self.answer();
        self.h.screen(self.w, self.rows)
    }

    /// Type a line into the `:` bar and run it.
    fn run(&mut self, line: &str) -> String {
        self.press(Char(':'));
        for c in line.chars() {
            self.press(Char(c));
        }
        self.press(Enter)
    }
}

/// NEX-449: Following and Shipped say the same of one open PR. Shipped
/// said "in review" of an approved one.
#[test]
fn the_demo_s_open_prs_stand_the_same_on_both_tabs() {
    let row = |screen: &str, pr: &str| {
        let line = (screen.lines().find(|l| l.contains(pr)))
            .unwrap_or_else(|| panic!("no {pr}: {screen}"));
        line.to_owned()
    };
    let mut l = Live::new(IconSet::Unicode, 200, 50);
    let following = l.press(Char('F'));
    let shipped = l.press(Char('4'));
    for (pr, says) in [
        ("billing#1212", "ready to merge"),
        ("api-gateway#4815", "in review"),
    ] {
        for screen in [&following, &shipped] {
            assert!(row(screen, pr).contains(says), "{pr}: {screen}");
        }
    }
    // One change has one time, too: a release was `2h ago` in Following
    // and `21h ago`, its merge, in Shipped. Following's preview
    // stands right of its rows.
    let since = |screen: &str, pr: &str| {
        let line = row(screen, pr);
        let words: Vec<&str> = line.split('\u{2502}').next().unwrap().split(' ').collect();
        let words: Vec<&str> = words.into_iter().filter(|w| !w.is_empty()).collect();
        match words.iter().position(|w| *w == "ago") {
            Some(at) => words[at - 1].to_owned(),
            None => "?".to_owned(),
        }
    };
    let mine = [
        ("api-gateway#4798", "2h"),
        ("billing#1201", "17h"),
        ("api-gateway#4809", "25m"),
        ("billing#1207", "49m"),
        ("web-app#9935", "3h"),
        ("api-gateway#4815", "1d"),
        ("infra#318", "4m"),
        ("billing#1212", "1h"),
    ];
    for (pr, time) in mine {
        assert_eq!(
            (&*since(&following, pr), &*since(&shipped, pr)),
            (time, time),
            "{pr}: {shipped}"
        );
    }
}

/// The header's top line. The test backend quotes each line.
fn top_line(screen: &str) -> &str {
    screen.lines().next().unwrap_or_default().trim_matches('"')
}

/// NEX-453: what `gic demo` opens with, and what a place opened from
/// there looks like: the top line marks it, and Esc goes back.
#[test]
fn the_demo_starts_on_the_queue() {
    let start = |icons, w, rows| Live::starting(gic_core::config::Start::Queue, icons, w, rows);
    for (name, icons, w, rows) in [
        ("demo_start_80x24", IconSet::Unicode, 80, 24),
        ("demo_start_200x50", IconSet::Unicode, 200, 50),
        ("demo_start_ascii_80x24", IconSet::Ascii, 80, 24),
    ] {
        insta::assert_snapshot!(name, start(icons, w, rows).h.screen(w, rows));
    }
    let mut live = start(IconSet::Unicode, 120, 35);
    let first = live.h.screen(120, 35);
    let landed = live.press(Char('L'));
    assert!(
        top_line(&landed).contains("Q queue  I issues  [landed]"),
        "{landed}"
    );
    assert!(landed.contains("esc back"), "{landed}");
    let pr = live.press(Enter);
    assert!(top_line(&pr).contains("· landed › #"), "{pr}");
    live.press(Esc);
    assert_eq!(live.press(Esc), first);
    assert!(
        first.contains("esc PR list") && first.contains("q quit"),
        "{first}"
    );
}

#[test]
fn the_demo_s_list_says_demo_data() {
    insta::assert_snapshot!(
        "demo_list_80x24",
        Live::new(IconSet::Unicode, 80, 24).h.screen(80, 24)
    );
    insta::assert_snapshot!(
        "demo_list_200x50",
        Live::new(IconSet::Unicode, 200, 50).h.screen(200, 50)
    );
    insta::assert_snapshot!(
        "demo_list_ascii_80x24",
        Live::new(IconSet::Ascii, 80, 24).h.screen(80, 24)
    );
}

/// The hero's width: the preview's Merge line wraps, and its time
/// stays on one row with its separator ("· just now", never "·" or
/// "just" at a row's end).
#[test]
fn the_demo_s_preview_keeps_a_time_on_one_row() {
    let screen = Live::new(IconSet::Unicode, 120, 35).h.screen(120, 35);
    assert!(
        !screen.lines().any(|l| {
            let l = l.trim_end_matches('"').trim_end();
            l.ends_with(" just") || l.ends_with(" ·")
        }),
        "{screen}"
    );
    insta::assert_snapshot!("demo_list_120x35", screen);
}

/// A write's dialog at 80x24, and its `y`: the mark stays beside the
/// answer.
#[test]
fn the_demo_s_write_asks_and_keeps_the_mark() {
    let mut live = Live::new(IconSet::Unicode, 80, 24);
    live.press(Enter);
    insta::assert_snapshot!("demo_write_asks_80x24", live.press(Char('c')));
    insta::assert_snapshot!("demo_write_refused_80x24", live.press(Char('y')));
}

/// Every screen of the demo says "demo data" in its top line, at every
/// size, also under an overlay and beside a message; and no screen
/// shows a text the demo must never show (the takes' guard).
#[test]
fn every_screen_of_the_demo_says_demo_data() {
    use KeyCode::Tab;
    // Each walk starts on the list.
    let walks: &[&[KeyCode]] = &[
        // A PR, its diff, a thread, a write key, the copy menu, help.
        &[
            Enter,
            Char('d'),
            Char('n'),
            Char('v'),
            Char('y'),
            Char('o'),
            Char('e'),
            Char('?'),
            Esc,
            Char('/'),
            Char('l'),
            Enter,
        ],
        // Its history, its checks and a job's log.
        &[Enter, Char('T'), Char('l'), Char('j'), Char('l'), Esc],
        &[Enter, Char('C'), Enter, Char('R')],
        // Another PR's diff, history and a compare.
        &[Char('j'), Char('d'), Esc, Enter, Char('T'), Char('i')],
        // The tabs, the copy menu, the browser, the overlap map.
        &[Tab, Tab, Tab, Char('y'), Char('o'), Char('O'), Char('r')],
        // What landed, a red landing, its runs and log; activity.
        &[
            Char('L'),
            Char('n'),
            Char('C'),
            Enter,
            Esc,
            Esc,
            Char('A'),
            Char('j'),
            Enter,
        ],
        // Issues and triage.
        &[Char('I'), Tab, Char('4'), Char('w'), Char('r')],
        &[Char('I'), Char('j'), Enter, Char('?'), Esc, Esc],
        // Following, a change off track, where it leads; Shipped.
        &[
            Char('F'),
            Char('j'),
            Char('j'),
            Enter,
            Char('.'),
            Esc,
            Esc,
            Char('4'),
            Char('y'),
            Esc,
            Char('r'),
            Char('o'),
            Enter,
        ],
    ];
    let org = world::ORG;
    let lines = [
        "next",
        "ci",
        "search lock",
        "search rustls",
        "doctor",
        "theme",
        &format!("issue {org}/api-gateway#4775"),
        &format!("issue {org}/api-gateway#7"),
        &format!("scope repo:{org}/infra"),
        &format!("pr show {org}/api-gateway#4801"),
        "pr show someone/else#1",
        &format!("landed --repo {org}/infra"),
        &format!("xray path {org}/api-gateway src"),
        &format!("pr approve {org}/api-gateway#4812"),
        "shipped --since 7d",
        "demo",
    ];
    for (w, rows) in [(80, 24), (120, 35), (200, 50)] {
        let check = |screen: &str, at: &str| {
            assert!(
                top_line(screen).starts_with(" gic demo data "),
                "{at} at {w}x{rows}: no mark:\n{screen}"
            );
            let lower = screen.to_lowercase();
            for denied in demo::DENIED {
                assert!(
                    !lower.contains(denied),
                    "{at} at {w}x{rows} shows {denied:?}:\n{screen}"
                );
            }
        };
        for (n, walk) in walks.iter().enumerate() {
            let mut live = Live::new(IconSet::Unicode, w, rows);
            check(&live.h.screen(w, rows), "the list");
            for (step, key) in walk.iter().enumerate() {
                check(
                    &live.press(*key),
                    &format!("walk {n}, key {step} ({key:?})"),
                );
            }
            assert!(live.h.app.links().is_empty(), "walk {n}: a link");
        }
        for line in lines {
            let mut live = Live::new(IconSet::Unicode, w, rows);
            check(&live.run(line), &format!(":{line}"));
            // A key in the view it opened, and the way back.
            check(&live.press(Char('j')), &format!(":{line}, j"));
            check(&live.press(Esc), &format!(":{line}, esc"));
        }
    }
}

/// A write key opens its real dialog in the demo, so it can be learnt
/// there, in the PR view, the diff and the bar. `y` says "demo data:
/// nothing is sent", and the session is asked for no write and no
/// editor, also after something turned read-only mode off. Esc leaves
/// the dialog as everywhere.
#[test]
fn a_write_in_the_demo_asks_and_sends_nothing() {
    let mut live = Live::new(IconSet::Unicode, 120, 35);
    live.h.app.set_read_only(false);
    live.press(Enter);
    let asks = |screen: &str, what: &str| {
        assert!(
            screen.contains("confirm · demo data: nothing is sent"),
            "no dialog:\n{screen}"
        );
        assert!(screen.contains(what), "not {what:?}:\n{screen}");
    };
    let said = |screen: &str| {
        assert!(top_line(screen).contains(demo::NO_WRITE), "{screen}");
        assert!(!screen.contains("confirm · "), "{screen}");
    };
    for (key, what) in [
        ('v', "Approve "),
        ('X', "Request changes on "),
        ('c', "Comment on "),
        ('x', "Close "),
    ] {
        asks(&live.press(Char(key)), what);
        assert!(live.h.app.take_edit().is_none(), "{key} opened an editor");
        assert!(!live.press(Esc).contains("confirm · "));
        asks(&live.press(Char(key)), what);
        said(&live.press(Char('y')));
    }
    // What GitHub refuses is refused here in the same words.
    let blocked = live.press(Char('m'));
    assert!(blocked.contains("nothing was sent"), "{blocked}");
    assert!(blocked.contains("blocked: "), "{blocked}");
    live.press(Esc);
    live.press(Char('d'));
    asks(&live.press(Char('v')), "Approve ");
    live.press(Esc);
    // `a` on a thread offers reply and resolve: both are writes.
    live.press(Char('n'));
    live.press(Char('a'));
    asks(&live.press(Enter), demo::EXAMPLE_TEXT);
    said(&live.press(Char('y')));
    let bar = live.run(&format!("pr approve {}/api-gateway#4812", world::ORG));
    asks(&bar, "Approve ");
    said(&live.press(Char('y')));
    // My own PR that can merge.
    let own = live.run(&format!("pr merge {}/billing#1212", world::ORG));
    asks(&own, "quash");
    said(&live.press(Char('y')));
    let writes: Vec<&Command> = live
        .asked
        .iter()
        .filter(|c| {
            matches!(
                c,
                Command::Write(_)
                    | Command::PrepareViewed(_)
                    | Command::SendViewed(_)
                    | Command::PrepareRerun { .. }
                    | Command::Rerun(_)
                    | Command::TriagePrepare { .. }
                    | Command::TriageSend { .. }
                    | Command::Browse(_)
                    | Command::Copy { .. }
            )
        })
        .collect();
    assert!(writes.is_empty(), "{writes:?}");
    assert!(live.asked.iter().any(|c| matches!(c, Command::Open(_))));
}

/// Enter on a red branch of the CI board leads to the failing job's log,
/// and the feed's own words lead to its branch events: a dead end in the
/// demo reads as a dead end of the app.
#[test]
fn the_demo_s_feeds_answer_their_filters() {
    let mut live = Live::new(IconSet::Unicode, 120, 35);
    live.press(Char('M'));
    let board = live.press(Char('j'));
    assert!(board.contains("red since"), "{board}");
    let landed = live.press(Enter);
    assert!(landed.contains("Tighten CORS"), "{landed}");
    assert!(!landed.contains(demo::NOT_HELD), "{landed}");
    live.press(Char('C'));
    let log = live.press(Enter);
    assert!(top_line(&log).contains("› log"), "{log}");
    assert!(!log.contains(demo::NOT_HELD), "{log}");
    assert!(log.contains("FAILED"), "{log}");
    let all = live.run(&format!("landed --repo {}/billing --since 7d", world::ORG));
    assert!(
        all.contains("billing") && !all.contains("api-gateway"),
        "{all}"
    );
    let branches = live.run("activity --type branch");
    assert!(branches.contains("branch"), "{branches}");
    assert!(!branches.contains(demo::NOT_HELD), "{branches}");
    let nowhere = live.run("landed --repo nobody/nothing");
    assert!(nowhere.contains(demo::NOT_HELD), "{nowhere}");
}

/// One PR that is ready to merge: the queue, Following and Shipped say it
/// with the same words and the same time. Two of them said `?` and `open`.
#[test]
fn a_ready_pr_has_one_time_on_every_tab() {
    let start = gic_core::config::Start::Queue;
    let mut live = Live::starting(start, IconSet::Unicode, 120, 50);
    let mut seen = vec![live.h.screen(120, 50)];
    seen.extend(['3', '4'].map(|tab| live.press(Char(tab))));
    for screen in seen {
        let row = (screen.lines())
            .find(|l| l.contains("billing#1212"))
            .unwrap_or_else(|| panic!("{screen}"));
        let words: Vec<&str> = row.split_whitespace().collect();
        let words = words.join(" ");
        assert!(words.contains("ready to merge 1h"), "{screen}");
    }
}

/// Two first-time readers could not get from a failing check to its
/// log, nor to what changed since their review, and at 80 columns the log
/// cut the file and the line from the error. Each place now names its
/// key, and the log's head holds the whole error.
#[test]
fn a_reader_finds_the_log_and_the_change_since_a_review() {
    let start = gic_core::config::Start::Queue;
    let live = Live::starting(start, IconSet::Unicode, 80, 24);
    let queue = live.h.screen(80, 24);
    let row = (queue.lines())
        .find(|l| l.contains("api-gateway#4812"))
        .unwrap();
    assert!(row.contains("1 thread waits"), "{queue}");
    let row = (queue.lines())
        .find(|l| l.contains("billing#1204"))
        .unwrap();
    assert!(row.contains("3 commits since"), "{queue}");

    let mut live = Live::new(IconSet::Unicode, 120, 50);
    let pr = live.press(Enter);
    assert!(pr.contains("· C opens the log"), "{pr}");
    assert!(
        pr.contains("SINCE YOUR REVIEW (1d ago, on 291f83f) · D its diff"),
        "{pr}"
    );
    assert!(
        pr.contains("3 files differ · 3 more not in the PR's diff"),
        "{pr}"
    );
    let since = live.press(Char('D'));
    assert!(
        since.contains("since your review (291f83f..46ac200"),
        "{since}"
    );
    // `i` and Esc leave it as always: the whole PR, then the PR view.
    assert!(!live.press(Char('i')).contains("since your review ("));
    live.press(Esc);

    let mut live = Live::new(IconSet::Unicode, 80, 24);
    live.press(Enter);
    live.press(Char('C'));
    let log = live.press(Enter);
    assert!(log.contains("src/middleware/auth.rs:118:9"), "{log}");
    insta::assert_snapshot!("demo_log_80x24", log);
}

/// `c` on the version I reviewed compares it with the newest: a reader
/// took the next one for all that changed.
#[test]
fn a_compare_from_my_reviewed_version_goes_to_the_newest() {
    let mut live = Live::new(IconSet::Unicode, 120, 35);
    live.press(Enter);
    live.press(Char('T'));
    live.press(Char('c'));
    let compare = live.press(Enter);
    assert!(compare.contains("v1..v4"), "{compare}");
}

/// The CI board lists the branches to look at, and counts the others: its
/// title says 5.
#[test]
fn the_ci_board_counts_the_branches_it_leaves_out() {
    let mut live = Live::new(IconSet::Unicode, 120, 35);
    let board = live.press(Char('M'));
    assert!(board.contains("1 of 5 branches red"), "{board}");
    assert!(board.contains("DEFAULT BRANCHES · 3 more pass"), "{board}");
}

/// #994: the demo reads its world again every 15 s, and nothing in it
/// changed. Five minutes on one screen: no view marks a row, a review
/// or a comment as new that it did not mark at first, and activity
/// keeps its marks since I looked.
#[test]
fn a_refresh_of_the_demo_marks_nothing_new() {
    // The word alone, and not the one in a title of the world ("the new
    // router"), which a column can cut.
    let marks = |screen: &str| {
        let words: Vec<&str> = screen.split_whitespace().collect();
        let new = (words.windows(2)).filter(|w| w[1] == "new" && w[0] != "the");
        new.count() + screen.matches('✦').count()
    };
    let checks = |walk: &str, live: &mut Live, first: &str| {
        for n in 1..=20 {
            let screen = live.poll();
            assert_eq!(
                marks(&screen),
                marks(first),
                "{walk} after {n} polls:\n{screen}\nat first:\n{first}"
            );
        }
    };
    let walks: &[&[KeyCode]] = &[
        &[],
        &[Enter],
        &[Enter, Char('C')],
        &[Enter, Char('T')],
        &[Char('L')],
        &[Char('L'), Enter],
        &[Char('A')],
        &[Char('F')],
        &[Char('F'), Char('4')],
        &[Char('I')],
    ];
    for walk in walks {
        let mut live = Live::new(IconSet::Unicode, 200, 50);
        let mut first = live.h.screen(200, 50);
        for key in *walk {
            first = live.press(*key);
        }
        if *walk == [Char('A')] {
            assert!(marks(&first) > 0, "activity marks nothing:\n{first}");
        }
        checks(&format!("{walk:?}"), &mut live, &first);
    }
    let show = format!("pr show {}/api-gateway#4809", world::ORG);
    for line in ["next", "ci", &show] {
        let mut live = Live::new(IconSet::Unicode, 200, 50);
        let first = live.run(line);
        checks(line, &mut live, &first);
    }
}

/// NEX-440: in the demo no tab of `:next` says `?`: Shipped's census is
/// there from the first frame, and each window has its own.
#[test]
fn every_tab_of_the_demo_s_queue_knows_its_count() {
    let mut live = Live::new(IconSet::Unicode, 120, 35);
    let next = live.run("next");
    assert!(next.contains("3 Following 11   4 Shipped 8 "), "{next}");
    let week = live.run("shipped --since 7d");
    assert!(
        week.contains("[4 Shipped 8] · last 7 days ") && week.contains("8 of 8 PRs read"),
        "{week}"
    );
}

/// The issues view knows each tab's count on its first tab, and a snooze in
/// Triage says how long the demo keeps it: no cache holds it.
#[test]
fn the_demo_s_triage_counts_at_once_and_keeps_a_snooze_for_the_run() {
    let mut live = Live::new(IconSet::Unicode, 120, 35);
    let first = live.press(Char('I'));
    assert!(first.contains(" 4 Triage 3 "), "{first}");
    live.press(Char('4'));
    let picker = live.press(Char('z'));
    assert!(picker.contains("Kept for this run."), "{picker}");
    assert!(!picker.contains("cache"), "{picker}");
}

/// Outside the demo nothing changed: read-only mode keeps its own
/// words, no screen says "demo data", and refs are links.
#[test]
fn read_only_mode_keeps_its_words_outside_the_demo() {
    let mut h = Harness::new(IconSet::Unicode).with(world::section(world::Time::film(NOW)));
    h.app.set_read_only(true);
    let screen = h.screen(120, 35);
    assert!(!screen.contains(demo::MARK), "{screen}");
    assert!(!h.app.links().is_empty(), "the list's refs are links");
    h.press(Char('m'));
    let screen = h.screen(120, 35);
    assert!(
        top_line(&screen).contains("read-only mode: gic sends no writes"),
        "{screen}"
    );
    assert!(!screen.contains("demo data"), "{screen}");
}

/// A third first-time reader took "changes requested" for work still to
/// do, though the branch had moved since; and the checks of a merged PR
/// were a dead end when CI failed on main after the merge.
#[test]
fn a_reader_sees_what_came_after_a_review_and_after_the_merge() {
    let start = gic_core::config::Start::Queue;
    let wide = Live::starting(start, IconSet::Unicode, 120, 50)
        .h
        .screen(120, 50);
    assert!(wide.contains("changes requested, pushed since"), "{wide}");
    let slim = Live::starting(start, IconSet::Unicode, 80, 50)
        .h
        .screen(80, 50);
    for why in ["pushed since review", "main red since ", "main CI fails "] {
        assert!(slim.contains(why), "{why}: {slim}");
    }

    let mut live = Live::new(IconSet::Unicode, 120, 35);
    let pr = live.run(&format!("pr {}/web-app#9935", world::ORG));
    assert!(pr.contains("changes requested · pushed since"), "{pr}");

    let checks = live.run(&format!("ci {}/api-gateway#4790", world::ORG));
    let red = "CI failed on main after the merge (Tests) · C opens those runs";
    assert!(checks.contains(red), "{checks}");
    insta::assert_snapshot!("demo_checks_red_after_merge_120x35", checks);
    let runs = live.press(Char('C'));
    assert!(top_line(&runs).contains("runs"), "{runs}");
    assert!(!runs.contains(demo::NOT_HELD), "{runs}");
}

/// A key that does nothing says why, and a demo that keeps no theme is no
/// failure.
#[test]
fn a_reader_hears_what_a_key_did() {
    let mut live = Live::new(IconSet::Unicode, 80, 24);
    live.run("landed");
    let said = live.press(Char('*'));
    assert!(said.contains("first: * follows it there"), "{said}");

    live.run("theme light");
    let said = live.h.screen(80, 24);
    assert!(
        said.contains("theme changed · the demo saves nothing"),
        "{said}"
    );
}
