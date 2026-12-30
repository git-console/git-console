//! The list of the send dialog (`w`): its rows, wrapped once per width and
//! decision, where it is scrolled to, and which rows a frame showed.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gic_core::triage::{Batch, BatchIssue, Write};
use gic_proto::IssueId;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::{cut, more_lines};
use crate::components::columns;
use crate::components::popup::with_cursor;
use crate::components::text::{clean, width, wrap, wrap_size};
use crate::theme::Theme;

/// Rows of a comment in the send dialog: the user wrote or chose it.
const COMMENT_ROWS: usize = 3;

/// The number of a write and the space after it.
const LEAD: usize = 7;

/// A changed issue of the list.
#[derive(Debug)]
pub(super) struct Changed {
    pub id: IssueId,
    /// Host text.
    pub reference: String,
    /// All its rows, and those that say that it changed and name it.
    block: Range<usize>,
    note: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Body,
    Muted,
    Warn,
    Notable,
}

#[derive(Debug)]
enum Row {
    Blank,
    Text(Role, String),
    /// An issue's last reference row, with its title.
    Issue(String, String),
    /// Its number, its words, and whether it stays out.
    Write(String, String, bool),
    Comment(String),
    /// How many lines of this comment are left: counted when it shows.
    Left(usize, usize),
    /// The first row of changed issue `.0`'s note: the cursor's place.
    Note(usize, String),
}

impl Row {
    fn line(&self, t: &Theme, left: impl Fn(usize, usize) -> usize) -> Line<'static> {
        let bar = t.icons.border.vertical_left;
        let comment = |s: String| Line::styled(format!("{}{bar} {s}", " ".repeat(LEAD)), t.muted);
        match self {
            Self::Blank => Line::raw(""),
            Self::Text(role, s) => {
                let style = match role {
                    Role::Body => t.body,
                    Role::Muted => t.muted,
                    Role::Warn => t.warn,
                    Role::Notable => t.notable,
                };
                Line::styled(format!(" {s}"), style)
            }
            Self::Issue(name, title) => Line::from(vec![
                Span::styled(format!(" {name}"), t.body),
                Span::styled(format!("  {title}"), t.muted),
            ]),
            Self::Write(lead, words, out) => Line::from(vec![
                Span::styled(lead.clone(), t.muted),
                Span::styled(words.clone(), if *out { t.faint } else { Style::new() }),
            ]),
            Self::Comment(s) => comment(s.clone()),
            Self::Left(issue, write) => comment(more_lines(left(*issue, *write), t)),
            Self::Note(_, s) => Line::styled(format!(" {s}"), t.warn),
        }
    }
}

/// Where an issue's rows are in the list.
#[derive(Debug)]
struct Block {
    /// Its rows. A blank one is above each block but the first.
    rows: Range<usize>,
    /// The number of its first write, less one.
    before: usize,
    /// Which changed issue it is.
    changed: Option<usize>,
}

/// The sizes of the list, for one width and one choice of kept issues. A
/// list can have thousands of rows: only those on the screen are built.
#[derive(Debug)]
struct Layout {
    room: usize,
    blocks: Vec<Block>,
    changed: Vec<Changed>,
    /// All rows: the blocks, and those at the end.
    rows: usize,
    widest: usize,
    /// How many writes `y` sends.
    steps: usize,
    /// Lines left of the comments that showed.
    left: RefCell<HashMap<(usize, usize), usize>>,
}

/// What an issue says, row by row: counted, or built.
trait Sink {
    /// Words of a role, wrapped.
    fn text(&mut self, role: Role, text: &str);
    /// The reference, and the title in what its last row leaves.
    fn name(&mut self, reference: &str, title: &str);
    /// A write with its number; `out`: it is not sent.
    fn write(&mut self, n: usize, out: bool, words: &str);
    /// The first rows of a comment, which is write `.0` of the issue.
    fn comment(&mut self, write: usize, body: &str);
    /// What changed since: changed issue `.0` of the list.
    fn note(&mut self, words: &str);
}

/// All that the list says of `i`, whose writes have the numbers after `n`.
fn say(i: &BatchIssue, out: bool, n: &mut usize, sink: &mut impl Sink) {
    sink.name(&i.reference, &i.title);
    if let Some(why) = &i.refused {
        sink.text(Role::Warn, &format!("  not sent: {why}"));
        return;
    }
    let mut texts = comments(&i.writes);
    for l in &i.lines {
        *n += usize::from(!out);
        sink.write(*n, out, l);
        if l.starts_with("comment on ")
            && let Some((write, body)) = texts.next()
        {
            sink.comment(write, body);
        }
    }
    for note in &i.notes {
        sink.text(Role::Notable, &format!("       {note}"));
    }
    if !i.leaves.is_empty() {
        let words = format!("       not taken back: {}", i.leaves.join(", "));
        sink.text(Role::Notable, &words);
    }
    if let Some(what) = &i.changed {
        let state = if out {
            "held: it is not sent"
        } else {
            "kept: it is sent"
        };
        sink.note(&format!(
            "! {} changed since you decided: {what}. {state}",
            i.reference
        ));
    }
}

/// `i` is held: it changed, and it is not kept.
fn held(i: &BatchIssue, kept: &HashSet<IssueId>) -> bool {
    i.changed.is_some() && !kept.contains(&i.id)
}

/// Cells before a write's words.
fn lead(n: usize, out: bool) -> String {
    if out {
        "    -  ".to_owned()
    } else {
        format!("  {n:>3}  ")
    }
}

/// How many rows, the widest, and where the note is.
struct Sized {
    room: usize,
    rows: usize,
    widest: usize,
    note: Range<usize>,
}

impl Sized {
    fn add(&mut self, text: &str, room: usize, lead: usize) {
        let (rows, widest) = wrap_size(text, room);
        self.rows += rows;
        self.widest = self.widest.max(lead + widest);
    }
}

impl Sink for Sized {
    fn text(&mut self, _: Role, text: &str) {
        self.add(text, self.room, 1);
    }

    fn name(&mut self, reference: &str, title: &str) {
        self.add(reference, self.room, 1);
        // With its title, at most.
        let whole = 1 + columns::cells(reference) + 2 + columns::cells(title);
        self.widest = self.widest.max(whole.min(self.room));
    }

    fn write(&mut self, n: usize, out: bool, words: &str) {
        let lead = if out { LEAD } else { lead(n, out).len() };
        self.add(words, self.room.saturating_sub(LEAD), lead);
    }

    fn comment(&mut self, _: usize, body: &str) {
        let room = comment_room(self.room);
        let (rows, widest) = first_size(body, room, COMMENT_ROWS + 2);
        self.rows += rows.min(COMMENT_ROWS + 1);
        self.widest = self.widest.max(LEAD + 2 + widest);
        if rows > COMMENT_ROWS + 1 {
            // The count has at most the digits of the length.
            let more = more_cells(body.len());
            self.widest = self.widest.max(LEAD + 2 + more);
        }
    }

    fn note(&mut self, words: &str) {
        let start = self.rows;
        self.text(Role::Warn, words);
        self.note = start..self.rows;
    }
}

/// The rows themselves.
struct Built<'a> {
    room: usize,
    rows: Vec<Row>,
    /// Which issue of the batch, and which changed one.
    issue: usize,
    changed: usize,
    t: &'a Theme,
}

impl Built<'_> {
    fn wrapped(&mut self, text: &str, room: usize, mut row: impl FnMut(usize, String) -> Row) {
        let rows = wrap(&clean(text), room).into_iter().enumerate();
        self.rows.extend(rows.map(|(k, s)| row(k, s)));
    }
}

impl Sink for Built<'_> {
    fn text(&mut self, role: Role, text: &str) {
        self.wrapped(text, self.room, |_, s| Row::Text(role, s));
    }

    fn name(&mut self, reference: &str, title: &str) {
        self.text(Role::Body, reference);
        // The title is not sent: it takes what the last row leaves.
        if let Some(Row::Text(_, last)) = self.rows.last_mut() {
            let free = self.room.saturating_sub(width(last) + 3);
            if free > 3 {
                let title = cut(&clean(title), free, self.t.icons.ellipsis);
                let name = std::mem::take(last);
                self.rows.pop();
                self.rows.push(Row::Issue(name, title));
            }
        }
    }

    fn write(&mut self, n: usize, out: bool, words: &str) {
        let first = lead(n, out);
        self.wrapped(words, self.room.saturating_sub(LEAD), |k, s| {
            let lead = if k == 0 {
                first.clone()
            } else {
                " ".repeat(LEAD)
            };
            Row::Write(lead, s, out)
        });
    }

    fn comment(&mut self, write: usize, body: &str) {
        // One row more than the cut takes none.
        let mut first = first_rows(body, comment_room(self.room), COMMENT_ROWS + 2);
        let more = first.len() > COMMENT_ROWS + 1;
        if more {
            first.truncate(COMMENT_ROWS);
        }
        self.rows.extend(first.into_iter().map(Row::Comment));
        if more {
            self.rows.push(Row::Left(self.issue, write));
        }
    }

    fn note(&mut self, words: &str) {
        let of = self.changed;
        self.wrapped(words, self.room, |k, s| match k {
            0 => Row::Note(of, s),
            _ => Row::Text(Role::Warn, s),
        });
    }
}

/// The last rows of the list.
const END: &str = "Each write is sent once, in this order. Nothing is sent until you press y.";

/// The start of `line` that holds its first `want` rows at `room`, and no
/// more than they take: a comment can have 65,536 characters.
fn start_of(line: &str, room: usize, want: usize) -> &str {
    let mut take = (want + 2) * room.max(1);
    loop {
        let part = &line[..line.floor_char_boundary(take)];
        // The last row of a part can end too early.
        if part.len() == line.len() || wrap_size(part, room).0 > want + 1 {
            return part;
        }
        take *= 2;
    }
}

/// The first `n` rows of `text` at `room`.
fn first_rows(text: &str, room: usize, n: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(n);
    for line in text.lines() {
        let want = n - out.len();
        let part = clean(start_of(line, room, want));
        out.extend(wrap(&part, room).into_iter().take(want));
        if out.len() == n {
            break;
        }
    }
    out
}

/// How many rows `first_rows` gives, and the widest of them at most.
fn first_size(text: &str, room: usize, n: usize) -> (usize, usize) {
    let mut out = (0, 0);
    for line in text.lines() {
        let (rows, widest) = wrap_size(start_of(line, room, n - out.0), room);
        out = (n.min(out.0 + rows), out.1.max(widest));
        if out.0 == n {
            break;
        }
    }
    out
}

/// The cells of a comment's last row, for `n` lines left.
fn more_cells(n: usize) -> usize {
    "~ ".len() + columns::number(n as u64) - 1 + " more lines".len()
}

/// The comments of a decision, in the order of their steps.
fn comments(writes: &[Write]) -> impl Iterator<Item = (usize, &str)> {
    writes.iter().enumerate().filter_map(|(k, w)| match w {
        Write::Comment { body, .. } => Some((k, body.as_str())),
        _ => None,
    })
}

fn comment_room(room: usize) -> usize {
    room.saturating_sub(LEAD + 2)
}

impl Layout {
    fn new(batch: &Batch, kept: &HashSet<IssueId>, room: usize) -> Self {
        let mut blocks: Vec<Block> = Vec::with_capacity(batch.issues.len());
        let mut changed: Vec<Changed> = Vec::new();
        let (mut steps, mut rows, mut widest) = (0, 0, 0);
        for i in &batch.issues {
            rows += usize::from(!blocks.is_empty());
            let before = steps;
            let mut size = Sized {
                room,
                rows,
                widest,
                note: 0..0,
            };
            say(i, held(i, kept), &mut steps, &mut size);
            let block = rows..size.rows;
            let is_changed = i.changed.is_some() && i.refused.is_none();
            blocks.push(Block {
                rows: block.clone(),
                before,
                changed: is_changed.then_some(changed.len()),
            });
            if is_changed {
                changed.push(Changed {
                    id: i.id.clone(),
                    reference: i.reference.clone(),
                    block,
                    note: size.note,
                });
            }
            (rows, widest) = (size.rows, size.widest);
        }
        let (end, end_w) = wrap_size(END, room);
        Self {
            room,
            blocks,
            changed,
            rows: rows + 1 + end,
            widest: widest.max(1 + end_w),
            steps,
            left: RefCell::default(),
        }
    }

    /// The rows at `on`.
    fn build(
        &self,
        batch: &Batch,
        kept: &HashSet<IssueId>,
        on: Range<usize>,
        t: &Theme,
    ) -> Vec<Row> {
        let first = self.blocks.partition_point(|b| b.rows.end <= on.start);
        let mut out: Vec<Row> = Vec::with_capacity(on.len() + 16);
        // The row that `out` starts at.
        let mut from = None;
        for (at, b) in self.blocks.iter().enumerate().skip(first) {
            if b.rows.start > on.end {
                break;
            }
            if at > 0 {
                from.get_or_insert(b.rows.start - 1);
                out.push(Row::Blank);
            }
            from.get_or_insert(b.rows.start);
            let mut built = Built {
                room: self.room,
                rows: Vec::with_capacity(b.rows.len()),
                issue: at,
                changed: b.changed.unwrap_or(0),
                t,
            };
            let mut n = b.before;
            let i = &batch.issues[at];
            say(i, held(i, kept), &mut n, &mut built);
            debug_assert_eq!(built.rows.len(), b.rows.len(), "{}", i.reference);
            out.append(&mut built.rows);
        }
        let last = self.blocks.last().map_or(0, |b| b.rows.end);
        if on.end > last {
            from.get_or_insert(last);
            out.push(Row::Blank);
            let end = wrap(END, self.room).into_iter();
            out.extend(end.map(|s| Row::Text(Role::Muted, s)));
        }
        let skip = on.start - from.unwrap_or(on.start).min(on.start);
        out.into_iter().skip(skip).take(on.len()).collect()
    }

    /// How many lines the dialog leaves of this comment.
    fn left(&self, batch: &Batch, issue: usize, write: usize) -> usize {
        if let Some(n) = self.left.borrow().get(&(issue, write)) {
            return *n;
        }
        let room = comment_room(self.room);
        let n = match &batch.issues[issue].writes[write] {
            Write::Comment { body, .. } => (body.lines())
                .map(|l| wrap_size(l, room).0)
                .sum::<usize>()
                .saturating_sub(COMMENT_ROWS),
            _ => 0,
        };
        self.left.borrow_mut().insert((issue, write), n);
        n
    }
}

/// The list on the screen. `y` waits until each of its rows was there, as
/// it is now.
#[derive(Debug, Default)]
pub(super) struct SendList {
    layout: Option<Layout>,
    /// What it says changed since.
    stale: bool,
    /// The first row on the screen, and how many are.
    top: usize,
    page: usize,
    /// The rows a frame showed, wrapped at `room`.
    seen: Vec<bool>,
    room: usize,
    /// The changed issue that `k` and `d` are for, when it shows.
    choice: usize,
    /// The one that the last frame showed as that.
    drawn: Option<usize>,
}

/// What is above and below the rows on the screen.
pub(super) struct Rest {
    pub below: usize,
    pub unread_above: usize,
    pub unread_below: usize,
    pub above: usize,
}

impl SendList {
    /// Wrap the list, when its width or what it sends changed.
    pub fn lay_out(&mut self, batch: &Batch, kept: &HashSet<IssueId>, room: usize) {
        let current = self.layout.as_ref().is_some_and(|l| l.room == room);
        if current && !std::mem::take(&mut self.stale) {
            return;
        }
        let layout = Layout::new(batch, kept, room);
        // Other rows: none of them was on the screen yet.
        if self.room != room || self.seen.len() != layout.rows {
            self.room = room;
            self.seen = vec![false; layout.rows];
        }
        self.layout = Some(layout);
    }

    fn changed(&self) -> &[Changed] {
        self.layout.as_ref().map_or(&[], |l| &l.changed)
    }

    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn widest(&self) -> usize {
        self.layout.as_ref().map_or(0, |l| l.widest)
    }

    pub fn steps(&self) -> usize {
        self.layout.as_ref().map_or(0, |l| l.steps)
    }

    pub fn any_changed(&self) -> bool {
        !self.changed().is_empty()
    }

    /// All of changed issue `c` is on the screen: its rows, or, when they
    /// are more than a screen, those that name it and say its state.
    fn shows(&self, c: usize) -> bool {
        let Some(c) = self.changed().get(c) else {
            return false;
        };
        let part = if c.block.len() <= self.page {
            &c.block
        } else {
            &c.note
        };
        part.start >= self.top && part.end <= self.top + self.page
    }

    /// The choice stays on the screen: the nearest changed issue that
    /// shows, when it left.
    fn settle(&mut self) {
        if self.shows(self.choice) {
            return;
        }
        let near = (0..self.changed().len())
            .filter(|c| self.shows(*c))
            .min_by_key(|c| c.abs_diff(self.choice));
        self.choice = near.unwrap_or(self.choice);
    }

    /// The frame has `page` rows for the list.
    pub fn fit(&mut self, page: usize) {
        self.page = page;
        self.scroll(0);
    }

    pub fn scroll(&mut self, by: isize) {
        let last = self.seen.len().saturating_sub(self.page);
        self.top = self.top.saturating_add_signed(by).min(last);
        self.settle();
    }

    pub fn page_by(&mut self, down: bool) {
        let by = self.page.cast_signed();
        self.scroll(if down { by } else { -by });
    }

    /// The next changed issue when it shows, else a line of the list.
    pub fn step(&mut self, down: bool) {
        let next = if down {
            Some(self.choice + 1)
        } else {
            self.choice.checked_sub(1)
        };
        match next {
            Some(next) if self.shows(self.choice) && self.shows(next) => self.choice = next,
            _ => self.scroll(if down { 1 } else { -1 }),
        }
    }

    /// The changed issue that `k` and `d` act on: the one that the last
    /// frame showed as chosen, and that still is.
    pub fn chosen(&self) -> Option<&Changed> {
        let c = self.drawn.filter(|c| *c == self.choice && self.shows(*c))?;
        self.changed().get(c)
    }

    /// The chosen one is kept: its rows say something else, so none of
    /// them was on the screen.
    pub fn keep_chosen(&mut self) {
        let Some(block) = self.chosen().map(|c| c.block.clone()) else {
            return;
        };
        self.seen[block].fill(false);
        self.drawn = None;
        self.stale = true;
    }

    /// The rows on the screen.
    pub fn draw(
        &mut self,
        batch: &Batch,
        kept: &HashSet<IssueId>,
        t: &Theme,
    ) -> Vec<Line<'static>> {
        self.drawn = (self.shows(self.choice)).then_some(self.choice);
        let Some(layout) = &self.layout else {
            return Vec::new();
        };
        let several = layout.changed.len() > 1;
        (layout.build(batch, kept, self.on(), t).iter())
            .map(|r| {
                let line = r.line(t, |i, w| layout.left(batch, i, w));
                match r {
                    Row::Note(c, _) if several && self.drawn == Some(*c) => with_cursor(line, t),
                    _ => line,
                }
            })
            .collect()
    }

    /// The rows on the screen.
    fn on(&self) -> Range<usize> {
        self.top..(self.top + self.page).min(self.seen.len())
    }

    /// The frame showed them: they count as seen.
    pub fn showed(&mut self) {
        let on = self.on();
        self.seen[on].fill(true);
    }

    /// No frame shows it: a screen too small.
    pub fn hide(&mut self) {
        self.drawn = None;
    }

    pub fn read(&self) -> bool {
        self.seen.iter().all(|s| *s)
    }

    pub fn rest(&self) -> Rest {
        let end = (self.top + self.page).min(self.seen.len());
        let unread = |rows: &[bool]| rows.iter().filter(|s| !**s).count();
        Rest {
            above: self.top,
            below: self.seen.len() - end,
            unread_above: unread(&self.seen[..self.top]),
            unread_below: unread(&self.seen[end..]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first rows are those of the whole text, also where a row takes
    /// more bytes or fewer cells than it has letters.
    #[test]
    fn the_first_rows_are_those_of_the_whole() {
        let texts = [
            "word ".repeat(500),
            "x".repeat(3_000),
            "日本語のタイトル ".repeat(200),
            "e\u{301}".repeat(2_000),
            "👩‍👩‍👧‍👦".repeat(200),
            format!("{}end of it", " ".repeat(3_000)),
            format!("{}\n\nshort\n{}", "a b ".repeat(90), "c ".repeat(400)),
            "one\ntwo\nthree".into(),
            String::new(),
        ];
        for text in &texts {
            for room in [1, 5, 20, 70] {
                let whole: Vec<String> = (text.lines())
                    .flat_map(|l| wrap(&clean(l), room))
                    .take(5)
                    .collect();
                assert_eq!(first_rows(text, room, 5), whole, "{room}: {text:?}");
                let widest = whole.iter().map(|r| width(r)).max().unwrap_or(0);
                let size = first_size(text, room, 5);
                assert_eq!(size.0, whole.len(), "{room}: {text:?}");
                assert!(size.1 >= widest, "{room}: {size:?} {text:?}");
            }
        }
    }

    /// The sizes are those of the rows: at each width, held and kept, with
    /// each kind of row and hostile text, for the whole list and a window
    /// of it.
    #[test]
    fn the_sizes_are_those_of_the_rows() {
        use gic_core::config::IconSet;
        let t = Theme::new(IconSet::Unicode, false);
        let odd = [
            "plain words",
            "日本語の タイトル",
            "a\u{202e}b\u{1b}[31m c",
            "x",
        ];
        let odd = odd.map(|o: &str| o.repeat(9));
        let comment = |body: &str| Write::Comment {
            body: body.into(),
            asks_info: false,
        };
        let issues: Vec<BatchIssue> = (0..12)
            .map(|n: usize| {
                let o = &odd[n % 4];
                BatchIssue {
                    id: IssueId {
                        host: gic_proto::Host::github_com(),
                        repo_db_id: 1,
                        number: n as u64,
                    },
                    reference: format!("org/{o}#{n}"),
                    title: o.repeat(n),
                    lines: vec![
                        format!("comment on {o}"),
                        format!("lock {o}"),
                        "comment on it".into(),
                    ],
                    notes: vec![o.clone(); n % 3],
                    leaves: vec![o.clone(); n % 2],
                    writes: vec![comment(&format!("{o}\n\n").repeat(n)), comment(o)],
                    changed: n.is_multiple_of(2).then(|| o.clone()),
                    refused: (n % 5 == 4).then(|| o.clone()),
                }
            })
            .collect();
        let all: HashSet<IssueId> = issues.iter().map(|i| i.id.clone()).collect();
        let batch = Batch {
            read_at_ms: 0,
            viewer: "me".into(),
            issues,
        };
        for kept in [HashSet::new(), all] {
            for room in [18, 20, 33, 47, 60, 76] {
                let l = Layout::new(&batch, &kept, room);
                let rows = l.build(&batch, &kept, 0..l.rows, &t);
                let texts = |rows: &[Row]| -> Vec<String> {
                    (rows.iter())
                        .map(|r| r.line(&t, |i, w| l.left(&batch, i, w)).to_string())
                        .collect()
                };
                let whole = texts(&rows);
                assert_eq!(whole.len(), l.rows, "{room}");
                let widest = whole.iter().map(|r| width(r)).max().unwrap_or(0);
                assert!(l.widest >= widest, "{room}: {} {widest}", l.widest);
                // The writes are numbered as they are sent.
                let numbers: Vec<usize> = (rows.iter())
                    .filter_map(|r| match r {
                        Row::Write(lead, ..) => lead.trim().parse().ok(),
                        _ => None,
                    })
                    .collect();
                assert_eq!(numbers, (1..=l.steps).collect::<Vec<_>>(), "{room}");
                for from in 0..l.rows {
                    let on = from..(from + 7).min(l.rows);
                    let part = texts(&l.build(&batch, &kept, on.clone(), &t));
                    assert_eq!(part, whole[on.clone()], "{room}: {on:?}");
                }
                for (c, changed) in l.changed.iter().enumerate() {
                    let at = changed.note.start;
                    assert!(matches!(rows[at], Row::Note(n, _) if n == c), "{room}: {c}");
                    assert!(matches!(
                        rows[changed.block.start],
                        Row::Issue(..) | Row::Text(Role::Body, _)
                    ));
                }
            }
        }
    }
}
