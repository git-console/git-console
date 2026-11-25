//! Takes for the README and launch videos (`docs/demo/README.md`):
//! the real app, driven by keys at a fixed time, with a scripted
//! session that answers each request from a demo world (`world`: the
//! org `ochre-labs`, the viewer `ana-oc`). Each frame is written as
//! JSON cells for the studio page to draw. `node docs/demo/record.mjs
//! --takes` runs it; by hand: `NGT_DEMO=<absolute dir>
//! NGT_SHOTS_THEME=cendre cargo test -p ngt-tui --test render --
//! --ignored --exact shots::demo::demo`.
//!
//! `takes_hold` runs every take in the normal suite and writes
//! nothing: each named frame must show what its name says, and no
//! frame may show a real name or link.

use super::*;
use ngt_core::ci_log::LogRows;
use ngt_core::diff::rows::DiffRows;
use std::collections::HashMap;
use std::sync::Arc;

mod world;

/// Text no frame may show, in lower case: the founder's login, and a
/// link to GitHub. The account's label (`<viewer>@github.com`) has no
/// slash.
const DENIED: [&str; 2] = ["torben", "github.com/"];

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
    /// The app's clock: `NOW`, until `wait` moves it on.
    now: i64,
    /// Keys pressed since the last frame.
    keys: Vec<String>,
    styles: Vec<String>,
    index: HashMap<String, usize>,
    frames: Vec<String>,
}

impl Take {
    /// The review queue, the first frame: `start`.
    fn new(p: &'static Palette, w: u16, rows: u16) -> Self {
        let mut h = Harness::themed(themed(p));
        h.app.update(&Update::Account {
            label: format!("{}@github.com", world::ME),
            previous: None,
        });
        h.app
            .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
        h.app
            .update(&Update::History(vec!["landed --since 3d".into()]));
        let mut take = Self {
            h,
            p,
            w,
            rows,
            now: NOW,
            keys: Vec::new(),
            styles: Vec::new(),
            index: HashMap::new(),
            frames: Vec::new(),
        };
        take.h.app.update(&Update::Section(world::section()));
        take.settle();
        take.shot("start", &[" ngt    ", "Needs my review 6"]);
        take
    }

    /// Answer what the app asked for, as the session would from the
    /// cache of the demo's world. A request the world cannot answer
    /// fails the take: a frame after it would show a view that waits.
    fn answer(&mut self) {
        for c in commands_of(&mut self.h) {
            let update = match c {
                Command::Open(id) => Update::Pr(Box::new(world::pr_view(id.number))),
                Command::Preview(id) => Update::Preview {
                    pr: Some(Box::new(world::pr_view(id.number).into())),
                    id,
                },
                Command::PreviewNumber(pr) => Update::PreviewNumber {
                    view: Some(Box::new(world::pr_view(pr.number).into())),
                    pr,
                },
                Command::Next { .. } => Update::Next {
                    shown: Arc::new(world::next()),
                    syncing: false,
                    problem: None,
                },
                Command::OpenDiff(id) => {
                    self.h.app.update(&Update::Diff {
                        id: id.clone(),
                        diff: Arc::new(DiffRows::ordered(world::diff(), world::ORDER)),
                        current: true,
                    });
                    Update::Viewed {
                        id,
                        viewed: Arc::new(world::viewed()),
                    }
                }
                Command::Xray { id, .. } => Update::Xray {
                    id,
                    stored: Arc::new(world::xray()),
                    reading: false,
                    files_of: None,
                },
                Command::Landed { .. } => Update::Landed(Box::new(world::landed())),
                Command::LandingRuns { repo, oid } => {
                    Update::LandingRuns(Arc::new(world::runs(&repo, &oid)))
                }
                Command::RunJobs {
                    repo,
                    run_id,
                    attempt,
                    ..
                } => Update::RunJobs {
                    repo,
                    run_id,
                    attempt,
                    list: ngt_core::rerun::JobList::Final,
                    jobs: Arc::new(world::jobs(run_id)),
                },
                Command::CiBoard => Update::CiBoard(Arc::new(world::board())),
                Command::JobLog { job_id, .. } => Update::JobLog {
                    job_id,
                    log: Arc::new(LogRows::new(&world::log(job_id))),
                },
                Command::Search { seq, query } => {
                    assert_eq!(query, "lock", "the world holds hits for `lock` only");
                    Update::Searched {
                        seq,
                        found: Arc::new(world::found()),
                    }
                }
                Command::Activity { .. } => Update::Activity(Box::new(world::activity())),
                Command::Find(target) => match &target {
                    ngt_core::grammar::PrTarget::Ref { number, .. } => Update::Found {
                        pr: Box::new(world::pr(*number)),
                        target,
                    },
                    other => panic!("the demo world finds PRs by number only: {other:?}"),
                },
                Command::Colour { id, paths, .. } => Update::Colours {
                    id,
                    head_oid: world::head(4812),
                    files: world::colours(&paths),
                },
                Command::Prepare { target, kind } => Update::Prepared {
                    target,
                    kind,
                    context: world::context(),
                },
                // What the user did or saw, kept for later: no answer.
                Command::Prefetch(_)
                | Command::FeedOnScreen(_)
                | Command::Close
                | Command::Remember(_)
                | Command::Looked { .. }
                | Command::LandedLooked { .. }
                | Command::SeenHunks { .. }
                | Command::LeftPr { .. }
                | Command::DiffLeft(_) => continue,
                other => panic!("the demo world does not answer {other:?}"),
            };
            self.h.app.update(&update);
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

    /// Let `ms` pass with no key: a message in the header goes.
    fn wait(&mut self, ms: i64) -> &mut Self {
        self.now += ms;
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
        for d in DENIED {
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
    t.step(Char(':'))
        .typed("next")
        .key(Enter, "next", &["ngt · next ", "WAITING ON ME"]);
    t.key(Char('L'), "landed", &["ngt · landed ", "main red in"]);
    t.step(Esc);
    t.step(Enter)
        .key(Char('d'), "diff", &["#4812 › diff ", "src/session.rs"]);
    t.write(dir, "social");
}

/// The takes of 35 rows, `w` columns wide; `end` ends each name.
fn takes_at(p: &'static Palette, w: u16, end: &str, dir: Option<&str>) {
    // The hero loop: queue, why, one PR, its diff, what landed,
    // what is red, search, and back to the queue.
    let mut t = Take::new(p, w, 35);
    t.step(Char(':'))
        .typed("next")
        .key(Enter, "next", &["ngt · next ", "WAITING ON ME"]);
    t.key(Enter, "pr", &["ngt · next › #4812 "]);
    t.key(
        Char('d'),
        "diff",
        &["ngt · next › #4812 › diff ", "src/session.rs"],
    );
    t.key(Char('L'), "landed", &["ngt · landed ", "main red in"]);
    t.step(Char(':'))
        .typed("ci")
        .key(Enter, "ci", &["ngt · ci ", "branches red"]);
    t.step(Char(':'))
        .typed("search lock")
        .key(Enter, "search", &["ngt · search ", "search lock"]);
    t.step(Esc)
        .key(Esc, "end", &[" ngt    ", "Needs my review 6"]);
    t.write(dir, &format!("hero{end}"));

    // Why a PR waits, and its history: commits, versions, threads.
    let mut t = Take::new(p, w, 35);
    t.step(Char(':'))
        .typed("next")
        .key(Enter, "next", &["ngt · next ", "WAITING ON ME"]);
    t.key(Enter, "pr", &["ngt · next › #4812 "]);
    t.key(
        Char('T'),
        "xray",
        &["ngt · next › #4812 › x-ray ", "›▸ v1 "],
    );
    // Unfold v1, the version I reviewed, then its gone head: my
    // thread on it.
    t.step(Char('l')).step(Char('j')).step(Char('j'));
    t.key(
        Char('l'),
        "xray2",
        &["no longer in the PR (force push", ":85 ana-oc · 1d ago"],
    );
    t.write(dir, &format!("next{end}"));

    // What landed, the red landing, its runs, the failed job's log at
    // its first error, once the "reading" message went.
    let mut t = Take::new(p, w, 35);
    t.key(Char('L'), "landed", &["ngt · landed ", "main red in"]);
    t.step(Char('n')).step(Char('n')).key(
        Char('n'),
        "red",
        &["Tests first failed here", "Bump the TLS crate to 0.24"],
    );
    t.key(Char('C'), "runs", &["runs ", "✗ Tests"]);
    t.press(Enter)
        .wait(ngt_tui::components::status::MESSAGE_MS)
        .shot("log", &["› log test (linux)", "error 1 of 3"]);
    t.write(dir, &format!("landed{end}"));

    // A review: the diff, the next open thread, approve, cancel.
    let mut t = Take::new(p, w, 35);
    t.key(Enter, "pr", &["Needs my review › #4812 "]);
    t.key(
        Char('d'),
        "diff",
        &["Needs my review › #4812 › diff ", "src/session.rs"],
    );
    t.key(Char('n'), "thread", &["›          ▸ ◉ ana-oc"]);
    t.key(
        Char('v'),
        "approve",
        &["Approve ochre-labs/api-gateway#4812"],
    );
    t.key(Esc, "cancelled", &["cancelled; nothing was sent"]);
    t.write(dir, &format!("review{end}"));

    // Activity, and the theme picker.
    let mut t = Take::new(p, w, 35);
    t.key(
        Char('A'),
        "activity",
        &["ngt · activity ", "since you looked"],
    );
    t.step(Esc);
    t.step(Char(':'))
        .typed("theme")
        .key(Enter, "theme", &["┌ theme "]);
    t.key(Esc, "back", &[" ngt    ", "Needs my review 6"]);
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
        .key(Enter, "ci", &["ngt · ci ", "branches red"]);
    t.step(Char(':'))
        .typed("next")
        .key(Enter, "next", &["ngt · next ", "WAITING ON ME"]);
    t.write(dir, &format!("speed{end}"));
}

/// The takes hold in the normal suite: every take, one palette, every
/// check, no file.
#[test]
fn takes_hold() {
    takes(&ITERM_DARK, None);
}

#[test]
#[ignore = "writes the demo takes; set NGT_DEMO"]
// A recording tool, not the render path: it writes files.
#[allow(clippy::disallowed_methods)]
fn demo() {
    let Ok(dir) = std::env::var("NGT_DEMO") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for p in [&ITERM_DARK, &TERMINAL_LIGHT] {
        takes(p, Some(&dir));
    }
}
