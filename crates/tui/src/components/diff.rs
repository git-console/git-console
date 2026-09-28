//! A PR's diff (NEX-29): every file in one scroll, a header per file, and
//! `f` to jump to a file. Read-only by design: review comments belong in
//! the browser (founder, 2026-09-25).
//!
//! Rows are built once per diff, so a frame draws only the visible rows.

use std::cell::Cell;
use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ngt_core::cache::{PrSummary, ThreadRecord};
use ngt_core::diff::{Changed, FileDiff, LineKind, PrDiff, pairs, parse_patch, word_changes};
use ngt_core::session::{Command, Update};
use ngt_core::syntax::{LineColours, Run};
use ngt_core::web::Page;
use ngt_proto::PrId;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::input::{LineInput, Outcome};
use super::text::{clean, clean_code, clean_code_from, width};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{self, Entry, HELP_ONLY, Key};
use crate::theme::Theme;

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

/// One row of the scroll.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    /// A file's header; the index into `files`.
    File(usize),
    /// Why a file shows no lines.
    Note(String),
    Hunk(String),
    Line {
        kind: LineKind,
        old: Option<u32>,
        new: Option<u32>,
        /// The text as shown: cleaned once, when the diff arrives.
        text: String,
        /// A review thread is on this line.
        thread: bool,
        /// Char ranges of `text` that changed against its paired line
        /// (NEX-47); empty when the line has no partner.
        changed: Changed,
        /// The line as GitHub sent it: syntax colour is found on it.
        raw: String,
        /// Syntax colour (NEX-72): `(start, end, colour)` over the chars
        /// of `text`. `None` until it arrives, or when the line stays
        /// plain.
        paint: Option<Vec<(usize, usize, u8)>>,
    },
}

/// Where review threads sit: path, side (`LEFT`/`RIGHT`) and line.
type ThreadMarks = Vec<(String, bool, u64)>;

/// The `f` file picker: a filter over the files.
struct Picker {
    input: LineInput,
    cursor: usize,
}

pub struct DiffView {
    pr: PrSummary,
    diff: Option<PrDiff>,
    /// The diff is for the PR's latest known head.
    current: bool,
    error: Option<String>,
    rows: Vec<Row>,
    /// Row index of each file's header.
    file_rows: Vec<usize>,
    /// Threads per file, by index.
    file_threads: Vec<usize>,
    marks: ThreadMarks,
    top: usize,
    left: usize,
    /// Rows the last frame showed, for paging.
    page: Cell<usize>,
    picker: Option<Picker>,
    /// Files asked for syntax colour, for this diff (NEX-72).
    asked: HashSet<String>,
    /// Reading the files for syntax colour failed: why.
    colour_error: Option<String>,
    /// What the last key did (`o`, NEX-70), until the next key.
    said: Option<(String, bool)>,
}

impl DiffView {
    /// `threads`: the PR's review threads, to mark their lines.
    pub fn new(pr: PrSummary, threads: &[ThreadRecord]) -> Self {
        let marks = threads
            .iter()
            .filter_map(|t| {
                let right = t.diff_side.as_deref() != Some("LEFT");
                t.line.map(|l| (t.path.clone(), right, l))
            })
            .collect();
        Self {
            pr,
            diff: None,
            current: false,
            error: None,
            rows: Vec::new(),
            file_rows: Vec::new(),
            file_threads: Vec::new(),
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

    /// Build the rows once per diff. The view keeps its place: the same
    /// file, as near the same row as the new diff allows.
    fn set_diff(&mut self, diff: PrDiff, current: bool) {
        let keep = self.file_at(self.top).map(|i| self.files()[i].path.clone());
        let mut rows = Vec::new();
        let mut file_rows = Vec::new();
        let mut file_threads = Vec::new();
        for (i, f) in diff.files.iter().enumerate() {
            file_rows.push(rows.len());
            rows.push(Row::File(i));
            let before = rows.len();
            push_file(&mut rows, f, &self.marks);
            file_threads.push(
                rows[before..]
                    .iter()
                    .filter(|r| matches!(r, Row::Line { thread: true, .. }))
                    .count(),
            );
        }
        self.rows = rows;
        self.file_rows = file_rows;
        self.file_threads = file_threads;
        self.diff = Some(diff);
        self.current = current;
        self.error = None;
        // New rows have no colour yet: ask again as files come into view.
        self.asked.clear();
        self.colour_error = None;
        let at = keep.and_then(|p| self.files().iter().position(|f| f.path == p));
        self.top = at.map_or(0, |i| self.file_rows[i]).min(self.max_top());
    }

    fn files(&self) -> &[FileDiff] {
        self.diff.as_ref().map_or(&[], |d| d.files.as_slice())
    }

    /// The file whose rows include `row`.
    fn file_at(&self, row: usize) -> Option<usize> {
        match self.file_rows.binary_search(&row) {
            Ok(i) => Some(i),
            Err(0) => None,
            Err(i) => Some(i - 1),
        }
    }

    fn max_top(&self) -> usize {
        self.rows.len().saturating_sub(1)
    }

    fn jump_file(&mut self, forward: bool) {
        let here = self.file_at(self.top);
        let target = match (here, forward) {
            (None, true) => Some(0),
            (Some(i), true) => Some(i + 1),
            // On a file's header, `{` goes to the file before; inside a
            // file, to its own header.
            (Some(i), false) if self.file_rows[i] == self.top => i.checked_sub(1),
            (Some(i), false) => Some(i),
            (None, false) => None,
        };
        if let Some(&row) = target.and_then(|i| self.file_rows.get(i)) {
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
        let Some(p) = self.picker.as_mut() else {
            return Action::None;
        };
        match p.input.handle_key(key) {
            Outcome::Changed => p.cursor = 0,
            Outcome::Cancel => self.picker = None,
            Outcome::Other => match key.code {
                KeyCode::Down => p.cursor += 1,
                KeyCode::Up => p.cursor = p.cursor.saturating_sub(1),
                _ => {}
            },
            Outcome::Submit => {
                let query = p.input.value().to_owned();
                let cursor = p.cursor;
                let picked = self.picked(&query);
                if let Some(&i) = picked.get(cursor.min(picked.len().saturating_sub(1))) {
                    self.top = self.file_rows[i];
                }
                self.picker = None;
            }
            Outcome::Moved => {}
        }
        if let Some(query) = self.picker.as_ref().map(|p| p.input.value().to_owned()) {
            let n = self.picked(&query).len();
            if let Some(p) = self.picker.as_mut() {
                p.cursor = p.cursor.min(n.saturating_sub(1));
            }
        }
        Action::Consumed
    }

    /// Syntax colour for the lines of one file, in the order of its rows.
    fn set_colours(&mut self, path: &str, lines: &[LineColours]) {
        let Some(i) = self.files().iter().position(|f| f.path == path) else {
            return;
        };
        let end = self
            .file_rows
            .get(i + 1)
            .copied()
            .unwrap_or(self.rows.len());
        let rows = self.rows[self.file_rows[i]..end]
            .iter_mut()
            .filter(|r| matches!(r, Row::Line { .. }));
        for (row, colours) in rows.zip(lines) {
            if let (
                Row::Line {
                    raw, text, paint, ..
                },
                Some(runs),
            ) = (row, colours)
            {
                *paint = paint_of(raw, text, runs);
            }
        }
    }

    fn header_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let Some(d) = &self.diff else {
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

    fn row_line(&self, row: &Row, ctx: &Ctx<'_>, num_w: usize, cols: usize) -> Line<'static> {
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
            Row::Line {
                kind,
                old,
                new,
                text,
                thread,
                changed,
                paint,
                ..
            } => {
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
                let gutter = if *thread {
                    Span::styled(t.icons.pending, t.warn)
                } else {
                    Span::raw(" ")
                };
                let mut spans = vec![
                    gutter,
                    Span::styled(format!("{:>num_w$} {:>num_w$} ", num(old), num(new)), t.dim),
                    Span::styled(format!("{mark} "), style),
                ];
                // Syntax colour replaces the line's colour; the sign keeps
                // it (doc 18: colour only on the signs, NEX-72).
                let paint = paint.as_deref().filter(|_| t.syntax);
                // Changed words in reverse video: seen without colour, in
                // ascii, on light and dark backgrounds (NEX-47).
                let mut body: Vec<Span<'static>> = Vec::new();
                let mut used = 0;
                for (i, c) in text.chars().enumerate().skip(self.left) {
                    let w = width(c.encode_utf8(&mut [0; 4]));
                    if used + w > max {
                        break;
                    }
                    used += w;
                    let on = changed.iter().any(|r| r.contains(&i));
                    let base = match paint {
                        None => style,
                        Some(p) => p
                            .iter()
                            .find(|(a, b, _)| (*a..*b).contains(&i))
                            .map_or(Style::new(), |(_, _, c)| Theme::syntax_colour(*c)),
                    };
                    let want = if on {
                        base.add_modifier(Modifier::REVERSED)
                    } else {
                        base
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

    fn render_picker(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, p: &Picker) {
        let t = ctx.theme;
        let picked = self.picked(p.input.value());
        let width = area.width.saturating_sub(4).min(80);
        let height = u16::try_from(picked.len().min(15) + 4)
            .unwrap_or(u16::MAX)
            .min(area.height.saturating_sub(2));
        let rect = Rect {
            x: area.x + (area.width.saturating_sub(width)) / 2,
            y: area.y + (area.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        frame.render_widget(Clear, rect);
        let block = t.block("files · type to filter · enter jumps · esc closes");
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        if inner.height < 2 {
            return;
        }
        let [field, _, list] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(inner);
        p.input
            .render(frame, field, Span::styled(" f ", t.key), Style::new());
        let skip = p
            .cursor
            .saturating_sub(usize::from(list.height).saturating_sub(1));
        let lines: Vec<Line> = picked
            .iter()
            .enumerate()
            .skip(skip)
            .map(|(n, &i)| {
                let f = &self.files()[i];
                let line = Line::raw(format!(
                    " {} {}  +{} -{}",
                    f.status.letter(),
                    clean(&f.path),
                    f.additions,
                    f.deletions
                ));
                if n == p.cursor {
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        if lines.is_empty() {
            frame.render_widget(Line::styled(" No file matches.", t.dim), list);
        } else {
            frame.render_widget(Paragraph::new(lines), list);
        }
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

/// The rows of one file: its note, or its hunks and lines.
fn push_file(rows: &mut Vec<Row>, f: &FileDiff, marks: &ThreadMarks) {
    if let Some(reason) = f.no_patch_reason() {
        rows.push(Row::Note(reason));
        return;
    }
    let patch = f.patch.as_deref().unwrap_or_default();
    match parse_patch(patch) {
        Err(e) => rows.push(Row::Note(format!("cannot show this patch: {e}"))),
        Ok(hunks) => {
            for h in hunks {
                rows.push(Row::Hunk(h.header));
                // Word-level changes of paired lines, on the text as shown
                // (NEX-47). Computed here, once per diff, never per frame.
                let shown: Vec<String> = h.lines.iter().map(|l| clean_code(&l.text)).collect();
                let mut changed: Vec<Changed> = vec![Vec::new(); h.lines.len()];
                for (r, a) in pairs(&h.lines) {
                    if let Some((old, new)) = word_changes(&shown[r], &shown[a]) {
                        changed[r] = old;
                        changed[a] = new;
                    }
                }
                for ((l, text), changed) in h.lines.into_iter().zip(shown).zip(changed) {
                    let on = |right: bool, n: Option<u32>| {
                        n.is_some_and(|n| {
                            marks.iter().any(|(p, r, line)| {
                                *p == f.path && *r == right && *line == u64::from(n)
                            })
                        })
                    };
                    let thread = on(true, l.new) || on(false, l.old);
                    rows.push(Row::Line {
                        kind: l.kind,
                        old: l.old,
                        new: l.new,
                        text,
                        thread,
                        changed,
                        raw: l.text,
                        paint: None,
                    });
                }
            }
        }
    }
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
            FILE | PICK => !self.file_rows.is_empty(),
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
                if p.input.paste(text) == Outcome::Changed {
                    p.cursor = 0;
                }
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
                self.picker = Some(Picker {
                    input: LineInput::default(),
                    cursor: 0,
                });
            }
            (PAGE, KeyCode::PageUp) => self.top = self.top.saturating_sub(page),
            (PAGE, KeyCode::Char('u')) if ctrl => self.top = self.top.saturating_sub(half),
            (PAGE, KeyCode::Char('d')) if ctrl => self.top = (self.top + half).min(self.max_top()),
            (PAGE, _) => self.top = (self.top + page).min(self.max_top()),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.top = 0,
            (ENDS, _) => self.top = self.rows.len().saturating_sub(page).min(self.max_top()),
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
                self.set_diff((**diff).clone(), *current);
            }
            Update::DiffFailed { id, message } if id == self.id() => {
                self.error = Some(message.clone());
            }
            Update::Colours {
                id,
                head_oid,
                files,
            } if id == self.id() && self.diff.as_ref().is_some_and(|d| d.head_oid == *head_oid) => {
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
            .files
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
        if self.diff.as_ref().is_some_and(|d| d.files.is_empty()) {
            frame.render_widget(Line::styled("   No changed files.", ctx.theme.dim), body);
        }
        // Line numbers as wide as the largest in the diff.
        let num_w = self
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Line { old, new, .. } => old.max(new).map(|n| n.to_string().len()),
                _ => None,
            })
            .max()
            .unwrap_or(1);
        let cols = usize::from(body.width);
        let lines: Vec<Line> = self
            .rows
            .iter()
            .skip(self.top)
            .take(height)
            .map(|r| self.row_line(r, ctx, num_w, cols))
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
    use ngt_core::diff::FileStatus;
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

    fn view() -> DiffView {
        let mut v = DiffView::new(pr(), &[]);
        v.set_diff(
            PrDiff {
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
            },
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
        assert_eq!(v.file_rows, [0, 5, 9]);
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
        let mut next = v.diff.clone().unwrap();
        next.files.insert(0, file("0.rs", "@@ -1 +1 @@\n-a\n+b"));
        v.set_diff(next, true);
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
        };
        let marked = |threads: &[ThreadRecord]| {
            let mut v = DiffView::new(pr(), threads);
            v.set_diff(view().diff.unwrap(), true);
            let lines: Vec<(LineKind, bool)> = v
                .rows
                .iter()
                .filter_map(|r| match r {
                    Row::Line { kind, thread, .. } => Some((*kind, *thread)),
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

    /// NEX-47: word-level changes are found once, when the diff arrives,
    /// and kept in the rows; a frame only reads them.
    #[test]
    fn changed_words_are_found_when_the_diff_arrives() {
        let mut v = DiffView::new(pr(), &[]);
        v.set_diff(
            PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("a.rs", "@@ -1,2 +1,2 @@\n x\n-call(a)\n+call(a, b)")],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            },
            true,
        );
        let changed: Vec<(LineKind, Vec<(usize, usize)>)> = v
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Line { kind, changed, .. } => {
                    Some((*kind, changed.iter().map(|r| (r.start, r.end)).collect()))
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
