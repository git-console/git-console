//! A PR's diff (NEX-29): every file in one scroll, a header per file, and
//! `f` to jump to a file. Read-only by design: review comments belong in
//! the browser (founder, 2026-09-25).
//!
//! Core builds the rows off the UI loop (NEX-109); the view swaps them in,
//! and a frame draws only the visible rows.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ngt_core::cache::{PrSummary, ThreadRecord};
use ngt_core::diff::rows::{DiffRows, LineRow, Row};
use ngt_core::diff::{FileDiff, LineKind};
use ngt_core::session::{Command, Update};
use ngt_core::syntax::{LineColours, Run};
use ngt_core::web::Page;
use ngt_proto::PrId;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::popup::{Filter, Look, Step};
use super::text::{clean, clean_code_from, width};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{self, Entry, HELP_ONLY, Key};

const KEYS: &[Entry] = &[
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "scroll",
        priority: 1,
    },
    Entry {
        keys: &[Key::char('}'), Key::char('{')],
        hint: "}/{",
        label: "next/previous file",
        priority: 2,
    },
    Entry {
        keys: &[Key::char('f')],
        hint: "f",
        label: "files",
        priority: 3,
    },
    Entry {
        keys: &[
            Key::plain(KeyCode::PageDown),
            Key::char(' '),
            Key::ctrl('d'),
            Key::plain(KeyCode::PageUp),
            Key::ctrl('u'),
        ],
        hint: "pgdn/pgup",
        label: "page",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "first/last line",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[Key::char('h'), Key::char('l'), Key::char('0')],
        hint: "h/l/0",
        label: "scroll sideways",
        // Shown when there is room: a cut line ends in the ellipsis glyph.
        priority: 5,
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 4,
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 5,
    },
    crate::keys::COPY,
];

const SCROLL: usize = 0;
const FILE: usize = 1;
const PICK: usize = 2;
const PAGE: usize = 3;
const ENDS: usize = 4;
const SIDEWAYS: usize = 5;
const SYNC: usize = 6;
const BROWSE: usize = 7;

/// Columns `h` and `l` move.
const SIDE_STEP: usize = 8;

/// Where review threads sit: path, side (`LEFT`/`RIGHT`) and line.
type ThreadMarks = Vec<(String, bool, u64)>;

fn marks(threads: &[ThreadRecord]) -> ThreadMarks {
    threads
        .iter()
        .filter_map(|t| {
            let right = t.diff_side.as_deref() != Some("LEFT");
            t.line.map(|l| (t.path.clone(), right, l))
        })
        .collect()
}

pub struct DiffView {
    pr: PrSummary,
    /// The diff and its rows, built by core (NEX-109).
    diff: Option<Arc<DiffRows>>,
    /// The diff is for the PR's latest known head.
    current: bool,
    error: Option<String>,
    /// Rows with a review thread on their line.
    threads: HashSet<usize>,
    /// Threads per file, by index.
    file_threads: Vec<usize>,
    /// Syntax colour per row (NEX-72): `(start, end, colour)` over the
    /// chars of the line's text. `None` until it arrives, or when the line
    /// stays plain.
    paint: Vec<Option<Vec<(usize, usize, u8)>>>,
    marks: ThreadMarks,
    top: usize,
    left: usize,
    /// Rows the last frame showed, for paging.
    page: Cell<usize>,
    /// The `f` file picker: a filter over the files.
    picker: Option<Filter>,
    /// Files asked for syntax colour, for this diff (NEX-72).
    asked: HashSet<String>,
    /// Reading the files for syntax colour failed: why.
    colour_error: Option<String>,
    /// What the last key did (`o`, NEX-70), until the next key.
    said: Option<(String, bool)>,
}

impl DiffView {
    /// `threads`: the PR's review threads, to mark their lines. The PR's
    /// detail can bring them later (NEX-158: `d` in the list).
    pub fn new(pr: PrSummary, threads: &[ThreadRecord]) -> Self {
        let marks = marks(threads);
        Self {
            pr,
            diff: None,
            current: false,
            error: None,
            threads: HashSet::new(),
            file_threads: Vec::new(),
            paint: Vec::new(),
            marks,
            top: 0,
            left: 0,
            page: Cell::new(20),
            picker: None,
            asked: HashSet::new(),
            colour_error: None,
            said: None,
        }
    }

    fn id(&self) -> &PrId {
        &self.pr.id
    }

    /// Take a new diff: its rows are built (NEX-109); only the thread marks
    /// are found here, in the files that have threads. The view keeps its
    /// place: the same file, as near the same row as the new diff allows.
    fn set_diff(&mut self, diff: Arc<DiffRows>, current: bool) {
        let keep = self.file_at(self.top).map(|i| self.files()[i].path.clone());
        self.mark_rows(&diff);
        self.paint = vec![None; diff.rows.len()];
        self.diff = Some(diff);
        self.current = current;
        self.error = None;
        // New rows have no colour yet: ask again as files come into view.
        self.asked.clear();
        self.colour_error = None;
        let at = keep.and_then(|p| self.files().iter().position(|f| f.path == p));
        self.top = at.map_or(0, |i| self.file_rows()[i]).min(self.max_top());
    }

    /// The rows of `diff` that have a review thread on their line, and
    /// each file's count.
    fn mark_rows(&mut self, diff: &DiffRows) {
        self.threads.clear();
        self.file_threads = vec![0; diff.file_rows.len()];
        for (i, f) in diff.files().iter().enumerate() {
            let marks: Vec<(bool, u64)> = self
                .marks
                .iter()
                .filter(|(p, _, _)| *p == f.path)
                .map(|(_, right, line)| (*right, *line))
                .collect();
            if marks.is_empty() {
                continue;
            }
            let start = diff.file_rows[i];
            let end = diff
                .file_rows
                .get(i + 1)
                .copied()
                .unwrap_or(diff.rows.len());
            for (at, row) in diff.rows[start..end].iter().enumerate() {
                let Row::Line(l) = row else { continue };
                let on = |right: bool, n: Option<u32>| {
                    n.is_some_and(|n| marks.contains(&(right, u64::from(n))))
                };
                if on(true, l.new) || on(false, l.old) {
                    self.threads.insert(start + at);
                    self.file_threads[i] += 1;
                }
            }
        }
    }

    fn files(&self) -> &[FileDiff] {
        self.diff.as_ref().map_or(&[], |d| d.files())
    }

    fn rows(&self) -> &[Row] {
        self.diff.as_ref().map_or(&[], |d| d.rows.as_slice())
    }

    /// Row index of each file's header.
    fn file_rows(&self) -> &[usize] {
        self.diff.as_ref().map_or(&[], |d| d.file_rows.as_slice())
    }

    /// The file whose rows include `row`.
    fn file_at(&self, row: usize) -> Option<usize> {
        match self.file_rows().binary_search(&row) {
            Ok(i) => Some(i),
            Err(0) => None,
            Err(i) => Some(i - 1),
        }
    }

    fn max_top(&self) -> usize {
        self.rows().len().saturating_sub(1)
    }

    fn jump_file(&mut self, forward: bool) {
        let here = self.file_at(self.top);
        let target = match (here, forward) {
            (None, true) => Some(0),
            (Some(i), true) => Some(i + 1),
            // On a file's header, `{` goes to the file before; inside a
            // file, to its own header.
            (Some(i), false) if self.file_rows()[i] == self.top => i.checked_sub(1),
            (Some(i), false) => Some(i),
            (None, false) => None,
        };
        if let Some(&row) = target.and_then(|i| self.file_rows().get(i)) {
            self.top = row;
        }
    }

    /// Files matching the picker's text, as indices.
    fn picked(&self, query: &str) -> Vec<usize> {
        let q = query.to_lowercase();
        self.files()
            .iter()
            .enumerate()
            .filter(|(_, f)| q.is_empty() || f.path.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect()
    }

    fn picker_key(&mut self, key: KeyEvent) -> Action {
        let Some(mut p) = self.picker.take() else {
            return Action::None;
        };
        match p.key(key, |q| self.picked(q).len()) {
            Step::Open => self.picker = Some(p),
            Step::Closed => {}
            Step::Chosen(row) => {
                if let Some(i) = row.and_then(|r| self.picked(p.query()).get(r).copied()) {
                    self.top = self.file_rows()[i];
                }
            }
        }
        Action::Consumed
    }

    /// Syntax colour for the lines of one file, in the order of its rows.
    /// All lines or none: one file never mixes coloured lines with plain
    /// ones (NEX-155).
    fn set_colours(&mut self, path: &str, lines: &[LineColours]) {
        let Some(d) = self.diff.clone() else {
            return;
        };
        let Some(i) = d.files().iter().position(|f| f.path == path) else {
            return;
        };
        let start = d.file_rows[i];
        let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
        let rows = d.rows[start..end]
            .iter()
            .enumerate()
            .filter_map(|(at, r)| match r {
                Row::Line(l) => Some((start + at, l)),
                _ => None,
            });
        let mut painted = Vec::new();
        let mut lines = lines.iter();
        for (at, l) in rows {
            let paint = lines
                .next()
                .and_then(Option::as_deref)
                .and_then(|runs| paint_of(&l.raw, &l.text, runs));
            match paint {
                Some(p) => painted.push((at, p)),
                None if l.kind == LineKind::NoNewline => {}
                None => return,
            }
        }
        for (at, p) in painted {
            if let Some(slot) = self.paint.get_mut(at) {
                *slot = Some(p);
            }
        }
    }

    fn header_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let Some(d) = self.diff.as_ref().map(|d| &d.diff) else {
            return match &self.error {
                Some(e) => Line::styled(format!(" {} {}", t.icons.bad, clean(e)), t.alert),
                None => Line::styled(
                    format!(
                        " Loading the diff of {}{}",
                        self.pr.pr_ref, t.icons.ellipsis
                    ),
                    t.dim,
                ),
            };
        };
        let (adds, dels) = d
            .files
            .iter()
            .fold((0, 0), |(a, r), f| (a + f.additions, r + f.deletions));
        let head: String = d.head_oid.chars().take(7).collect();
        let mut spans = vec![
            Span::styled(format!(" {} ", self.pr.pr_ref), t.title),
            Span::raw(format!(
                "· {} {} · ",
                d.files_total,
                if d.files_total == 1 { "file" } else { "files" }
            )),
            Span::styled(format!("+{adds}"), t.added),
            Span::raw(" "),
            Span::styled(format!("-{dels}"), t.removed),
            Span::styled(
                format!(
                    " · on {head} · fetched {}",
                    ago(ctx.now_ms, d.fetched_at_ms)
                ),
                t.dim,
            ),
        ];
        if !d.complete() {
            spans.push(Span::styled(
                format!(
                    " · GitHub lists {} of {} files",
                    d.files.len(),
                    d.files_total
                ),
                t.warn,
            ));
        }
        if let Some((text, bad)) = &self.said {
            let style = if *bad { t.alert } else { t.dim };
            spans.push(Span::styled(format!(" · {}", clean(text)), style));
        }
        if let Some(e) = self.colour_error.as_ref().filter(|_| t.syntax) {
            spans.push(Span::styled(
                format!(" · no syntax colour: {}", clean(e)),
                t.warn,
            ));
        }
        if let Some(e) = &self.error {
            spans.push(Span::styled(
                format!(" · {} update failed: {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        } else if !self.current {
            spans.push(Span::styled(
                format!(
                    " · the PR has moved; loading the new diff{}",
                    t.icons.ellipsis
                ),
                t.warn,
            ));
        }
        Line::from(spans)
    }

    /// Row `at` of the scroll.
    fn row_line(
        &self,
        at: usize,
        row: &Row,
        ctx: &Ctx<'_>,
        num_w: usize,
        cols: usize,
    ) -> Line<'static> {
        let t = ctx.theme;
        match row {
            Row::File(i) => {
                let f = &self.files()[*i];
                let name = match &f.previous_path {
                    Some(old) if *old != f.path => {
                        format!("{} {} {}", clean(old), t.icons.crumb, clean(&f.path))
                    }
                    _ => clean(&f.path),
                };
                let threads = match self.file_threads.get(*i) {
                    Some(0) | None => String::new(),
                    Some(1) => " · 1 thread".into(),
                    Some(n) => format!(" · {n} threads"),
                };
                let head = format!(
                    "{} {} {name}  +{} -{}{threads} ",
                    t.icons.rule,
                    f.status.letter(),
                    f.additions,
                    f.deletions
                );
                let fill = cols.saturating_sub(width(&head));
                Line::styled(format!("{head}{}", t.icons.rule.repeat(fill)), t.title)
            }
            Row::Note(text) => Line::styled(format!("   {}", clean(text)), t.dim),
            Row::Hunk(h) => Line::styled(format!(" {}", clean(h)), t.hunk),
            Row::Line(LineRow {
                kind,
                old,
                new,
                text,
                changed,
                ..
            }) => {
                let num = |n: &Option<u32>| n.map_or(String::new(), |n| n.to_string());
                let (mark, style) = match kind {
                    LineKind::Added => ("+", t.added),
                    LineKind::Removed => ("-", t.removed),
                    LineKind::Context => (" ", Style::new()),
                    LineKind::NoNewline => (" ", t.dim),
                };
                // A line wider than the screen says so; h/l scroll it
                // (NEX-55).
                let prefix = 1 + 2 * num_w + 2 + 2;
                let room = cols.saturating_sub(prefix);
                let cut =
                    room > 0 && width(&text.chars().skip(self.left).collect::<String>()) > room;
                let max = if cut { room - 1 } else { usize::MAX };
                let gutter = if self.threads.contains(&at) {
                    Span::styled(t.icons.pending, t.warn)
                } else {
                    Span::raw(" ")
                };
                // A changed line is marked outside its code: its numbers and
                // sign take the line's colour, so syntax colour never hides
                // it (NEX-155).
                let numbers = match kind {
                    LineKind::Added | LineKind::Removed => style,
                    LineKind::Context | LineKind::NoNewline => t.dim,
                };
                let mut spans = vec![
                    gutter,
                    Span::styled(
                        format!("{:>num_w$} {:>num_w$} ", num(old), num(new)),
                        numbers,
                    ),
                    Span::styled(format!("{mark} "), style),
                ];
                // Syntax colour replaces the line's colour in the code
                // (NEX-72). A file has it on every line or on none
                // (`set_colours`): until it arrives, the code takes the
                // line's colour.
                let paint = self
                    .paint
                    .get(at)
                    .and_then(Option::as_deref)
                    .filter(|_| t.syntax);
                // Changed words in reverse video, in the line's own colour:
                // seen without colour, in ascii, on light and dark
                // backgrounds (NEX-47, NEX-155).
                let changed_style = style.add_modifier(Modifier::REVERSED);
                let mut body: Vec<Span<'static>> = Vec::new();
                let mut used = 0;
                for (i, c) in text.chars().enumerate().skip(self.left) {
                    let w = width(c.encode_utf8(&mut [0; 4]));
                    if used + w > max {
                        break;
                    }
                    used += w;
                    let want = if changed.iter().any(|r| r.contains(&i)) {
                        changed_style
                    } else {
                        match paint {
                            None => style,
                            Some(p) => p
                                .iter()
                                .find(|(a, b, _)| (*a..*b).contains(&i))
                                .map_or(Style::new(), |(_, _, c)| t.syntax_colour(*c)),
                        }
                    };
                    match body.last_mut() {
                        Some(last) if last.style == want => last.content.to_mut().push(c),
                        _ => body.push(Span::styled(c.to_string(), want)),
                    }
                }
                spans.extend(body);
                if cut {
                    spans.push(Span::styled(t.icons.ellipsis, t.dim));
                }
                Line::from(spans)
            }
        }
    }

    fn render_picker(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, p: &Filter) {
        let lines = self
            .picked(p.query())
            .into_iter()
            .enumerate()
            .map(|(n, i)| {
                let f = &self.files()[i];
                let line = Line::raw(format!(
                    " {} {}  +{} -{}",
                    f.status.letter(),
                    clean(&f.path),
                    f.additions,
                    f.deletions
                ));
                (line, Some(n))
            })
            .collect();
        let look = Look {
            title: "files · type to filter · enter jumps · esc closes",
            prefix: " f ",
            max_width: 80,
            max_rows: 15,
            empty: " No file matches.",
        };
        p.render(frame, area, ctx.theme, &look, lines);
    }
}

/// Syntax colour runs of `raw` moved onto the chars of `text`, the line as
/// shown (a tab shows as four chars). `None` if `text` is not `raw`
/// cleaned: then the colours would land on the wrong chars.
fn paint_of(raw: &str, text: &str, runs: &[Run]) -> Option<Vec<(usize, usize, u8)>> {
    // Most lines: no tab and no dropped char, so each char stays in place.
    let from: Vec<usize> = if !raw.contains('\t') && raw.chars().count() == text.chars().count() {
        (0..raw.chars().count()).collect()
    } else {
        let (shown, from) = clean_code_from(raw);
        if shown != text {
            return None;
        }
        from
    };
    let mut out: Vec<(usize, usize, u8)> = Vec::new();
    for (k, i) in from.into_iter().enumerate() {
        let Some(run) = runs
            .iter()
            .find(|r| (r.start as usize..r.end as usize).contains(&i))
        else {
            continue;
        };
        match out.last_mut() {
            Some(last) if last.1 == k && last.2 == run.colour => last.1 = k + 1,
            _ => out.push((k, k + 1, run.colour)),
        }
    }
    Some(out)
}

impl Component for DiffView {
    fn name(&self) -> &'static str {
        "Diff"
    }

    fn say(&mut self, text: String, bad: bool) {
        self.said = Some((text, bad));
    }

    fn typing(&self) -> bool {
        self.picker.is_some()
    }

    fn crumb(&self) -> Option<String> {
        Some("diff".into())
    }

    fn chosen_pr(&self) -> Option<&PrSummary> {
        Some(&self.pr)
    }

    fn shows_its_ref(&self) -> bool {
        true
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::OpenDiff(self.id().clone()))
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        match index {
            FILE | PICK => !self.file_rows().is_empty(),
            _ => true,
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        self.said = None;
        if self.picker.is_some() {
            return self.picker_key(key);
        }
        keys::dispatch(self, key)
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        match self.picker.as_mut() {
            Some(p) => {
                p.paste(text);
                Action::Consumed
            }
            None => Action::None,
        }
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        let page = self.page.get().max(1);
        let half = (page / 2).max(1);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match (index, key.code) {
            (SCROLL, KeyCode::Char('k') | KeyCode::Up) => self.top = self.top.saturating_sub(1),
            (SCROLL, _) => self.top = (self.top + 1).min(self.max_top()),
            (FILE, KeyCode::Char('{')) => self.jump_file(false),
            (FILE, _) => self.jump_file(true),
            (PICK, _) => {
                self.picker = Some(Filter::default());
            }
            (PAGE, KeyCode::PageUp) => self.top = self.top.saturating_sub(page),
            (PAGE, KeyCode::Char('u')) if ctrl => self.top = self.top.saturating_sub(half),
            (PAGE, KeyCode::Char('d')) if ctrl => self.top = (self.top + half).min(self.max_top()),
            (PAGE, _) => self.top = (self.top + page).min(self.max_top()),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.top = 0,
            (ENDS, _) => self.top = self.rows().len().saturating_sub(page).min(self.max_top()),
            (SIDEWAYS, KeyCode::Char('h')) => self.left = self.left.saturating_sub(SIDE_STEP),
            (SIDEWAYS, KeyCode::Char('l')) => self.left += SIDE_STEP,
            (SIDEWAYS, _) => self.left = 0,
            (SYNC, _) => return Action::Send(Command::OpenDiff(self.id().clone())),
            // Line comments belong in the browser (founder, 2026-09-25).
            (BROWSE, _) => {
                return Action::Send(Command::Browse(Page::Pr {
                    repo: self.pr.pr_ref.full_name.clone(),
                    number: self.pr.pr_ref.number,
                    files: true,
                }));
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Diff { id, diff, current } if id == self.id() => {
                self.set_diff(Arc::clone(diff), *current);
            }
            Update::DiffFailed { id, message } if id == self.id() => {
                self.error = Some(message.clone());
            }
            // The PR's detail, read after the diff opened, or fresher:
            // its threads mark their lines (NEX-158).
            Update::Pr(view) if view.summary.id == *self.id() => {
                let Some(detail) = &view.detail else { return };
                let marks = marks(&detail.threads);
                if marks != self.marks {
                    self.marks = marks;
                    if let Some(diff) = self.diff.clone() {
                        self.mark_rows(&diff);
                    }
                }
            }
            Update::Colours {
                id,
                head_oid,
                files,
            } if id == self.id()
                && self
                    .diff
                    .as_ref()
                    .is_some_and(|d| d.diff.head_oid == *head_oid) =>
            {
                for (path, lines) in files {
                    self.set_colours(path, lines);
                }
            }
            Update::ColoursFailed { id, message } if id == self.id() => {
                self.colour_error = Some(message.clone());
            }
            _ => {}
        }
    }

    fn wants_colour(&mut self) -> Option<Command> {
        let d = self.diff.as_ref()?;
        // The files on screen and on the next page.
        let first = self.file_at(self.top).unwrap_or(0);
        let last = self
            .file_at(self.top + 2 * self.page.get())
            .unwrap_or(first);
        let paths: Vec<String> = d
            .files()
            .get(first..=last)?
            .iter()
            .filter(|f| f.patch.is_some() && !self.asked.contains(&f.path))
            .map(|f| f.path.clone())
            .collect();
        if paths.is_empty() {
            return None;
        }
        self.asked.extend(paths.iter().cloned());
        Some(Command::Colour {
            id: self.id().clone(),
            paths,
        })
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let [head, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        frame.render_widget(self.header_line(ctx), head);
        let height = usize::from(body.height);
        self.page.set(height.saturating_sub(1).max(1));
        if self.diff.as_ref().is_some_and(|d| d.files().is_empty()) {
            frame.render_widget(Line::styled("   No changed files.", ctx.theme.dim), body);
        }
        // Line numbers as wide as the largest in the diff.
        let num_w = self.diff.as_ref().map_or(1, |d| d.number_width);
        let cols = usize::from(body.width);
        let lines: Vec<Line> = self
            .rows()
            .iter()
            .enumerate()
            .skip(self.top)
            .take(height)
            .map(|(at, r)| self.row_line(at, r, ctx, num_w, cols))
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        if let Some(p) = &self.picker {
            self.render_picker(frame, body, ctx, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_core::diff::{FileStatus, PrDiff};
    use ngt_proto::{Host, PrRef, PrState};

    fn pr() -> PrSummary {
        PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 2,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "o/r".into(),
                number: 2,
            },
            title: "t".into(),
            author_login: None,
            author_is_bot: false,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            fetched_at_ms: 0,
            details: None,
            seen_ms: None,
        }
    }

    fn file(path: &str, patch: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: Some(patch.into()),
            blob_oid: None,
        }
    }

    /// The rows as core builds them off the UI loop.
    fn rows(diff: PrDiff) -> Arc<DiffRows> {
        Arc::new(DiffRows::new(diff))
    }

    fn view() -> DiffView {
        let mut v = DiffView::new(pr(), &[]);
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![
                    file("a.rs", "@@ -1,2 +1,2 @@\n x\n-y\n+z"),
                    file("b.rs", "@@ -5 +5 @@\n-p\n+q"),
                    file("c.rs", "@@ -1 +1 @@\n-m\n+n"),
                ],
                files_total: 3,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        v
    }

    fn press(v: &mut DiffView, code: KeyCode) {
        v.handle_key(KeyEvent::from(code));
    }

    #[test]
    fn braces_jump_between_files() {
        let mut v = view();
        assert_eq!(v.file_rows(), [0, 5, 9]);
        press(&mut v, KeyCode::Char('}'));
        assert_eq!(v.top, 5);
        press(&mut v, KeyCode::Char('}'));
        press(&mut v, KeyCode::Char('}'));
        assert_eq!(v.top, 9, "stays on the last file");
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('{'));
        assert_eq!(v.top, 9, "inside a file: to its own header");
        press(&mut v, KeyCode::Char('{'));
        assert_eq!(v.top, 5);
    }

    #[test]
    fn the_picker_filters_and_jumps() {
        let mut v = view();
        press(&mut v, KeyCode::Char('f'));
        for c in "c.r".chars() {
            press(&mut v, KeyCode::Char(c));
        }
        press(&mut v, KeyCode::Enter);
        assert!(v.picker.is_none());
        assert_eq!(v.top, 9);
    }

    /// A new diff keeps the view on the same file.
    #[test]
    fn a_new_diff_keeps_the_file_in_view() {
        let mut v = view();
        press(&mut v, KeyCode::Char('}'));
        let mut next = v.diff.as_ref().unwrap().diff.clone();
        next.files.insert(0, file("0.rs", "@@ -1 +1 @@\n-a\n+b"));
        v.set_diff(rows(next), true);
        assert_eq!(
            v.file_at(v.top)
                .map(|i| v.files()[i].path.clone())
                .as_deref(),
            Some("b.rs")
        );
    }

    #[test]
    fn threads_mark_their_lines_on_the_right_side() {
        let thread = |side: &str, line| ThreadRecord {
            node_id: "T".into(),
            path: "a.rs".into(),
            line: Some(line),
            original_line: None,
            start_line: None,
            diff_side: Some(side.into()),
            is_resolved: false,
            is_outdated: false,
            comments: vec![],
            comments_total: 0,
            viewer_can_resolve: None,
        };
        let marked = |threads: &[ThreadRecord]| {
            let mut v = DiffView::new(pr(), threads);
            v.set_diff(view().diff.unwrap(), true);
            let lines: Vec<(LineKind, bool)> = v
                .rows()
                .iter()
                .enumerate()
                .filter_map(|(at, r)| match r {
                    Row::Line(l) => Some((l.kind, v.threads.contains(&at))),
                    _ => None,
                })
                .take(3)
                .collect();
            (lines, v.file_threads[0])
        };
        use LineKind::*;
        // Line 2 of the new file is the added line; of the old, the removed.
        assert_eq!(
            marked(&[thread("RIGHT", 2)]),
            (vec![(Context, false), (Removed, false), (Added, true)], 1)
        );
        assert_eq!(
            marked(&[thread("LEFT", 2)]),
            (vec![(Context, false), (Removed, true), (Added, false)], 1)
        );
    }

    /// NEX-155: a file takes syntax colour on every line or on none, so it
    /// never mixes coloured lines with plain ones.
    #[test]
    fn a_file_takes_colour_on_every_line_or_none() {
        let run = || {
            Some(vec![Run {
                start: 0,
                end: 1,
                colour: 3,
            }])
        };
        let mut v = view();
        v.set_colours("a.rs", &[run(), None, run()]);
        assert!(v.paint.iter().all(Option::is_none));
        v.set_colours("a.rs", &[run(), run(), run()]);
        assert_eq!(v.paint.iter().filter(|p| p.is_some()).count(), 3);
    }

    /// NEX-47: word-level changes are found once, when the diff arrives,
    /// and kept in the rows; a frame only reads them.
    #[test]
    fn changed_words_are_found_when_the_diff_arrives() {
        let mut v = DiffView::new(pr(), &[]);
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("a.rs", "@@ -1,2 +1,2 @@\n x\n-call(a)\n+call(a, b)")],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        let changed: Vec<(LineKind, Vec<(usize, usize)>)> = v
            .rows()
            .iter()
            .filter_map(|r| match r {
                Row::Line(l) => {
                    Some((l.kind, l.changed.iter().map(|r| (r.start, r.end)).collect()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            changed,
            [
                (LineKind::Context, vec![]),
                (LineKind::Removed, vec![]),
                (LineKind::Added, vec![(6, 9)]),
            ]
        );
    }
}
