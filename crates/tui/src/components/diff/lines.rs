//! The diff's line cursor: a line, or a range of lines, and the comment
//! on them (founder, 2027-01-02). The lines are kept by what they are, not
//! by their place on screen, so new rows above them move nothing.

use gic_core::review::{Place, place};
use ratatui::layout::Rect;

use super::*;

impl DiffView {
    /// The line cursor works here: on the PR's diff, and on the change
    /// since my review. A commit's lines and those between two versions
    /// have other numbers than the PR's.
    pub(super) fn has_lines(&self) -> bool {
        self.versions.is_none() && self.commit.is_none() && !self.files().is_empty()
    }

    /// The line of `item`, on the side the cursor stays on where there are
    /// two.
    fn line_of(&self, item: Item, old: bool) -> Option<line_card::At> {
        match item {
            Item::Pair(l, r, _) => {
                let sides = if old { [l, r] } else { [r, l] };
                let mut rows = sides.into_iter().flatten();
                rows.find_map(|x| self.line_at(Item::Row(x)))
            }
            item => self.line_at(item),
        }
    }

    /// The first and the last row that show line `at`. It looks on screen
    /// first: the cursor is nearly always there.
    fn rows_of(&self, at: line_card::At) -> Option<(usize, usize)> {
        let s = self.shown();
        let n = s.items.len();
        let shows = |p: &usize| self.shows_line(s.items[*p], at);
        let top = self.top.get().min(n);
        let end = (top + self.page.get() + 1).min(n);
        let p = (top..end).find(shows).or_else(|| (0..n).find(shows))?;
        let first = (0..p).rev().take_while(shows).last().unwrap_or(p);
        let last = (p + 1..n).take_while(shows).last().unwrap_or(p);
        Some((first, last))
    }

    /// The row the cursor's line starts at.
    pub(super) fn picked_row(&self) -> Option<usize> {
        let (first, _) = self.rows_of(self.picked.get()?.at)?;
        Some(first)
    }

    /// The cursor is on a row that shows two sides.
    pub(super) fn picked_pair(&self) -> bool {
        self.picked_row()
            .is_some_and(|p| matches!(self.shown().items[p], Item::Pair(..)))
    }

    /// The rows on screen that no sticky line covers.
    pub(super) fn screen(&self) -> std::ops::Range<usize> {
        let top = self.top.get();
        let s = self.shown();
        let end = (top + self.page.get().max(1) + 1).min(s.items.len());
        (top + self.covered(&s)).min(end)..end
    }

    /// The first line of `rows`.
    fn first_line(&self, mut rows: impl Iterator<Item = usize>) -> Option<line_card::At> {
        let old = self.picked.get().is_some_and(|p| p.old);
        let s = self.shown();
        rows.find_map(|p| self.line_of(*s.items.get(p)?, old))
    }

    /// The cursor goes to `at`, and a range ends.
    fn pick(&self, at: Option<line_card::At>) {
        let old = self.picked.get().is_some_and(|p| p.old);
        let from = None;
        self.picked.set(at.map(|at| Picked { at, from, old }));
    }

    /// The cursor on the first line from row `p` on.
    pub(super) fn pick_from(&self, p: usize) {
        if self.picked.get().is_some() {
            let n = self.shown().items.len();
            self.pick(self.first_line(p..n));
        }
    }

    /// The cursor on the diff's last line.
    pub(super) fn pick_last(&self) {
        let n = self.shown().items.len();
        self.pick(self.first_line((0..n).rev()));
    }

    /// `J` and `K`, and `j` and `k` while the cursor is on: the next line.
    /// `grow`: the lines between stay chosen. With no cursor it goes to the
    /// first line on screen.
    pub(super) fn move_line(&mut self, down: bool, grow: bool) {
        // One thing is chosen at a time.
        self.chosen = None;
        let Some((pick, (first, last))) = self
            .picked
            .get()
            .and_then(|p| Some((p, self.rows_of(p.at)?)))
        else {
            self.pick(self.first_line(self.screen()));
            if self.picked.get().is_none() {
                self.note("no line on screen");
            }
            return;
        };
        let next = {
            let s = self.shown();
            let other = |p: usize| self.line_of(s.items[p], pick.old).filter(|a| *a != pick.at);
            if down {
                (last + 1..s.items.len()).find_map(other)
            } else {
                (0..first).rev().find_map(other)
            }
        };
        let Some(next) = next else {
            return self.note(if down {
                "this is the last line"
            } else {
                "this is the first line"
            });
        };
        let file = |at| self.old_line(at).map(|(i, _)| i);
        if grow && file(next) != file(pick.at) {
            return self.note("a comment is on lines of one file");
        }
        let from = grow.then(|| pick.from.unwrap_or(pick.at));
        self.picked.set(Some(Picked {
            at: next,
            from: from.filter(|f| *f != next),
            ..pick
        }));
        self.show_picked(CURSOR_MARGIN, self.page.get() + 1);
        // A range can start far off the screen.
        if let Some(n) = self.picked_count() {
            self.note(&format!("{n} lines chosen"));
        }
    }

    /// The rows that start a line of the range.
    fn picked_count(&self) -> Option<usize> {
        let pick = self.picked.get()?;
        let (a, b) = (self.rows_of(pick.at)?, self.rows_of(pick.from?)?);
        let s = self.shown();
        let starts = s.items[a.0.min(b.0)..=a.1.max(b.1)].iter().filter(|it| {
            !matches!(
                it,
                Item::Wrap(..) | Item::Pair(_, _, 1..) | Item::Ctx(_, _, 1..)
            )
        });
        Some(
            starts
                .filter(|it| self.line_of(**it, pick.old).is_some())
                .count(),
        )
    }

    /// `h` and `l` where the lines show side by side: the old or the new
    /// side of the same rows.
    pub(super) fn pick_side(&mut self, old: bool) {
        let Some(pick) = self.picked.get() else {
            return;
        };
        let to = |at| {
            let (p, _) = self.rows_of(at)?;
            self.line_of(self.shown().items[p], old)
        };
        let Some(at) = to(pick.at) else {
            return;
        };
        let same = at == pick.at && pick.old != old && !self.both_sides(at);
        let from = pick.from.and_then(to).filter(|f| *f != at);
        self.picked.set(Some(Picked { at, from, old }));
        if same {
            self.note(if old {
                "no old line beside this one"
            } else {
                "no new line beside this one"
            });
        }
    }

    /// An unchanged line: it is on both sides.
    fn both_sides(&self, at: line_card::At) -> bool {
        match at {
            line_card::At::Row(r) => {
                matches!(self.row_at(r), Some(Row::Line(l)) if l.old.is_some() && l.new.is_some())
            }
            line_card::At::Ctx(..) => true,
        }
    }

    /// After a key that is not the cursor's: it stays on its line while the
    /// line is on screen, else it goes to the nearest line there.
    pub(super) fn follow_screen(&self) {
        let Some(pick) = self.picked.get() else {
            return;
        };
        let screen = self.screen();
        let at = self.rows_of(pick.at).map(|(first, _)| first);
        if at.is_some_and(|p| screen.contains(&p)) {
            return;
        }
        let line = if at.is_some_and(|p| p >= screen.end) {
            self.first_line(screen.rev())
        } else {
            self.first_line(screen)
        };
        self.pick(line);
    }

    /// `n` and the other thread keys: the cursor goes to the line the
    /// chosen thread is on.
    pub(super) fn follow_thread(&self) {
        if self.picked.get().is_none() {
            return;
        }
        let screen = self.screen();
        let line = {
            let s = self.shown();
            let chosen = self.chosen.as_deref();
            let row = screen.clone().find(|&p| {
                matches!(s.items[p], Item::Thread(k)
                    if chosen == Some(self.list[k].node_id.as_str()))
            });
            row.map(|p| (screen.start..p).rev())
        };
        let line = line.and_then(|rows| self.first_line(rows));
        self.pick(line.or_else(|| self.first_line(screen)));
    }

    /// Scroll so the cursor's line is on screen, `margin` rows from its
    /// edges where there are more. At each frame, with no margin: a new
    /// size or new rows never hide it. A line that is gone (`/` or `_`
    /// hides it) gives the first line on screen.
    pub(super) fn show_picked(&self, margin: usize, height: usize) {
        let Some(pick) = self.picked.get() else {
            return;
        };
        let Some((first, last)) = self.rows_of(pick.at) else {
            return self.pick(self.first_line(self.screen()));
        };
        let (n, covered) = {
            let s = self.shown();
            (s.items.len(), self.covered(&s))
        };
        let top = self.top.get();
        let margin = margin.min(height / 4);
        // Two sticky lines at most cover the first rows.
        let highest = first.saturating_sub(2);
        // A line with more rows than the screen shows its first ones.
        let last = last.min(first + height.saturating_sub(3));
        let low = (last + margin).min(n.saturating_sub(1));
        if first < top + covered + margin && top > 0 {
            self.top.set(highest.saturating_sub(margin).min(top));
        } else if low >= top + height {
            self.top.set((low + 1 - height).min(highest));
        }
    }

    /// The chosen lines on screen, each with its row there and the cells it
    /// takes of a row `cols` wide after the rail: in the split view, one
    /// side. The cursor's own row is the `bool`.
    pub(super) fn picked_cells(
        &self,
        height: usize,
        cols: usize,
    ) -> Vec<(usize, std::ops::Range<usize>, bool)> {
        let Some(pick) = self.picked.get().filter(|_| self.pane.is_none()) else {
            return Vec::new();
        };
        let Some((first, last)) = self.rows_of(pick.at) else {
            return Vec::new();
        };
        let (from, to) = match pick.from.and_then(|f| self.rows_of(f)) {
            Some((a, b)) => (a.min(first), b.max(last)),
            None => (first, last),
        };
        let s = self.shown();
        let top = self.top.get();
        let (left, right) = side_width(cols);
        let (old, new) = (0..1 + left, 2 + left..3 + left + right);
        let screen = top + self.covered(&s)..(top + height).min(s.items.len());
        screen
            .filter(|p| (from..=to).contains(p))
            .filter_map(|p| {
                let item = s.items[p];
                let at = self.line_of(item, pick.old)?;
                let cells = match (item, at) {
                    (Item::Pair(l, r, _), line_card::At::Row(x)) if l != r => {
                        if l == Some(x) {
                            old.clone()
                        } else {
                            new.clone()
                        }
                    }
                    (Item::Pair(..), _) if pick.old => old.clone(),
                    (Item::Pair(..), _) => new.clone(),
                    _ => 0..cols,
                };
                Some((p - top, cells, p == first))
            })
            .collect()
    }

    /// Draw the chosen lines over the rows: the cursor in the first column,
    /// as in every view.
    pub(super) fn render_picked(
        &self,
        frame: &mut Frame,
        area: Rect,
        ctx: &Ctx<'_>,
        lead: usize,
        cols: usize,
    ) {
        let t = ctx.theme;
        let cell = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
        for (n, cells, cursor) in self.picked_cells(usize::from(area.height), cols) {
            let y = area.y + cell(n);
            let rect = Rect {
                x: area.x + cell(lead + cells.start),
                y,
                width: cell(cells.len()),
                height: 1,
            };
            let buf = frame.buffer_mut();
            buf.set_style(rect.intersection(area), t.selected);
            if cursor {
                buf.set_stringn(area.x, y, t.icons.cursor, lead, t.key);
                ctx.select_row(area, n);
            }
        }
    }

    /// `c` on the chosen lines.
    pub(super) fn comment_lines(&mut self) -> Action {
        match self.chosen_place() {
            Ok(place) => self.prepare(WriteKind::LineComment, None, Some(place)),
            Err(why) => {
                self.note(&why);
                Action::Consumed
            }
        }
    }

    /// The chosen lines as GitHub names them, or why it takes no comment
    /// there. Both ends count on one side when they can: a range of
    /// removed lines and the unchanged line under it has old numbers.
    fn chosen_place(&self) -> Result<Place, String> {
        const ELSEWHERE: &str = "the PR's diff does not show this line: i goes back to it";
        let pick = self.picked.get().ok_or("no line is chosen")?;
        let d = self.diff.as_ref().ok_or("the diff is not here yet")?;
        // Since my review the new side is the PR's, and the PR's diff has
        // the lines GitHub takes.
        let pr = match &self.since {
            Some(s) if s.how.is_some() => s.pr.as_ref().map(|(pr, _)| pr).ok_or(ELSEWHERE)?,
            _ => d,
        };
        if pr.diff.head_oid != d.diff.head_oid {
            return Err("the PR has new commits: i goes back to its diff".into());
        }
        let row = |at| self.rows_of(at).map(|(first, _)| first);
        let (mut a, mut b) = (pick.from.unwrap_or(pick.at), pick.at);
        if row(a) > row(b) {
            std::mem::swap(&mut a, &mut b);
        }
        let (file, _) = self.old_line(a).ok_or(ELSEWHERE)?;
        let numbers = |at| match at {
            line_card::At::Row(r) => match self.row_at(r) {
                // A patch of patches has other numbers.
                Some(Row::Line(l)) if l.inner.is_none() => {
                    let old = l.old.filter(|_| !self.narrowed());
                    if old.or(l.new).is_some() {
                        Ok((old, l.new))
                    } else {
                        Err(ELSEWHERE)
                    }
                }
                _ => Err(ELSEWHERE),
            },
            line_card::At::Ctx(..) => {
                Err("GitHub takes comments on the diff's own lines only, not on lines e added")
            }
        };
        let (a, b) = (numbers(a)?, numbers(b)?);
        let only = |f: fn(&(Option<u32>, Option<u32>)) -> bool| f(&a) || f(&b);
        let (removed, added) = (only(|n| n.1.is_none()), only(|n| n.0.is_none()));
        let old_side = !added && (removed || (pick.old && self.picked_pair()));
        let line = |(old, new): (Option<u32>, Option<u32>)| {
            let (old, new) = (old.map(DiffLine::Old), new.map(DiffLine::New));
            if old_side { old.or(new) } else { new.or(old) }
        };
        let (a, b) = (line(a).ok_or(ELSEWHERE)?, line(b).ok_or(ELSEWHERE)?);
        let path = &d.files()[file].path;
        place(&pr.diff, path, (a != b).then_some(a), b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_core::diff::PrDiff;
    use gic_proto::{Host, PrRef, PrState};

    fn pr() -> PrSummary {
        let host = Host::github_com();
        PrSummary {
            id: PrId {
                host: host.clone(),
                repo_db_id: 1,
                number: 2,
            },
            pr_ref: PrRef {
                host,
                full_name: "o/r".into(),
                number: 2,
            },
            title: "t".into(),
            author_login: None,
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            fetched_at_ms: 0,
            details: None,
            seen_ms: None,
        }
    }

    fn diff(head: &str) -> Arc<DiffRows> {
        let file = |path: &str, patch: &str| FileDiff {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 2,
            deletions: 2,
            patch: Some(patch.into()),
            blob_oid: None,
        };
        let long: String = (1..=60).map(|n| format!("\n+line {n}")).collect();
        Arc::new(DiffRows::new(PrDiff {
            head_oid: head.repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files: vec![
                file(
                    "a.rs",
                    "@@ -1,4 +1,4 @@\n one\n-two\n-three\n+TWO\n+THREE\n four",
                ),
                file("b.rs", "@@ -8,2 +8,1 @@\n eight\n-nine"),
                file("c.rs", &format!("@@ -0,0 +1,60 @@{long}")),
            ],
            files_total: 3,
            fetched_at_ms: 0,
            blob_oids_known: true,
        }))
    }

    fn view() -> DiffView {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.node_id = Some("PR_1".into());
        v.set_diff(diff("a"), true);
        v.page.set(11);
        v
    }

    fn press(v: &mut DiffView, keys: &str) -> Action {
        let mut last = Action::None;
        for c in keys.chars() {
            let code = match c {
                '~' => KeyCode::Esc,
                c => KeyCode::Char(c),
            };
            last = v.handle_key(KeyEvent::from(code));
        }
        last
    }

    /// The lines `c` comments on now, in words.
    fn words(v: &mut DiffView) -> String {
        match press(v, "c") {
            Action::Send(Command::Prepare { target, kind }) => {
                assert_eq!(target.seen_head.as_deref(), Some("a".repeat(40).as_str()));
                match target.place {
                    Some(place) => {
                        assert_eq!(kind, WriteKind::LineComment);
                        place.words()
                    }
                    None => {
                        assert_eq!(kind, WriteKind::Comment);
                        "the PR".into()
                    }
                }
            }
            _ => format!("note: {}", v.said.as_ref().unwrap().0),
        }
    }

    /// `J` puts the cursor on the first line, `j` and `k` move it, `J` and
    /// `K` choose more, and `c` comments on exactly those lines. Without a
    /// cursor `c` comments on the PR, as before.
    #[test]
    fn keys_choose_the_lines_a_comment_is_on() {
        for (keys, want) in [
            ("", "the PR"),
            ("J", "a.rs, line 1"),
            ("K", "a.rs, line 1"),
            ("Jj", "a.rs, old line 2"),
            ("Jjjj", "a.rs, line 2"),
            ("Jjjjk", "a.rs, old line 3"),
            // Removed lines alone, and with the unchanged one over them.
            ("JjJ", "a.rs, old lines 2 to 3"),
            ("JJJ", "a.rs, old lines 1 to 3"),
            ("JjjjJJ", "a.rs, lines 2 to 4"),
            // A change whole: from the old file to the new one.
            ("JjJJJ", "a.rs, old line 2 to line 3"),
            // Upwards, back to one line, and a range that `j` ends.
            ("JjjjjK", "a.rs, lines 2 to 3"),
            ("JjjjjKJ", "a.rs, line 3"),
            ("JjJJj", "a.rs, line 3"),
            // The next file's line alone; no range over two files.
            ("Jjjjjjj", "b.rs, line 8"),
            ("JjjjjjJ", "a.rs, line 4"),
            ("J~", "the PR"),
            ("JJJ~", "the PR"),
        ] {
            let mut v = view();
            press(&mut v, keys);
            assert_eq!(words(&mut v), want, "{keys}");
        }
        let mut v = view();
        press(&mut v, "JjjjjjJ");
        assert_eq!(
            v.said.as_ref().unwrap().0,
            "a comment is on lines of one file"
        );
        // A range says how long it is: it can start off the screen.
        let mut v = view();
        press(&mut v, "JJJ");
        assert_eq!(v.said.as_ref().unwrap().0, "3 lines chosen");
        press(&mut v, "j");
        assert!(v.said.is_none());
    }

    /// Side by side, `h` and `l` go to the other side of the row, `j` stays
    /// on that side, and unchanged lines count on it.
    #[test]
    fn in_split_h_and_l_pick_the_side() {
        for (keys, want) in [
            ("Jj", "a.rs, line 2"),
            ("Jjh", "a.rs, old line 2"),
            ("Jjhj", "a.rs, old line 3"),
            ("Jjhl", "a.rs, line 2"),
            ("JjJ", "a.rs, lines 2 to 3"),
            ("JjJh", "a.rs, old lines 2 to 3"),
            ("JJJh", "a.rs, old lines 1 to 3"),
            ("Jh", "a.rs, old line 1"),
        ] {
            let mut v = view();
            v.mode = Mode::Split;
            press(&mut v, keys);
            assert_eq!(words(&mut v), want, "{keys}");
        }
    }

    /// The cursor is always on a line you see: the view follows it, and it
    /// follows every other move of the view.
    #[test]
    fn the_cursor_stays_on_screen() {
        let mut v = view();
        let seen = |v: &DiffView| v.screen().contains(&v.picked_row().unwrap());
        press(&mut v, "J");
        for _ in 0..67 {
            press(&mut v, "j");
            assert!(seen(&v), "top {}", v.top.get());
        }
        assert_eq!(words(&mut v), "c.rs, line 60");
        for _ in 0..67 {
            press(&mut v, "k");
            assert!(seen(&v), "top {}", v.top.get());
        }
        assert_eq!(words(&mut v), "a.rs, line 1");
        assert_eq!(v.top.get(), 0);
        for (keys, want) in [
            // A page on, a page back: the nearest line on screen.
            (" ", "c.rs, line 1"),
            ("gJ", "a.rs, old lines 1 to 2"),
            ("G", "c.rs, line 60"),
            ("g", "a.rs, line 1"),
            // The next hunk and the next file: their first line.
            ("]", "b.rs, line 8"),
            ("]", "c.rs, line 1"),
            ("j[", "c.rs, line 1"),
            ("[", "b.rs, line 8"),
            ("g}", "b.rs, line 8"),
        ] {
            press(&mut v, keys);
            assert!(seen(&v), "{keys}");
            assert_eq!(words(&mut v), want, "{keys}");
        }
        // A smaller screen: the view goes to the cursor.
        press(&mut v, "gjjjj");
        v.page.set(3);
        v.show_picked(0, 4);
        assert!(seen(&v));
        assert_eq!(words(&mut v), "a.rs, line 3");
    }

    /// The chosen lines are of the diff on screen: the same diff read again
    /// keeps them, new commits end them and say so, and lines that `e` adds
    /// take no comment, as GitHub answers.
    #[test]
    fn new_commits_end_the_choice() {
        let mut v = view();
        press(&mut v, "JjJ");
        v.set_diff(diff("a"), true);
        assert_eq!(words(&mut v), "a.rs, old lines 2 to 3");
        v.set_diff(diff("c"), true);
        assert!(v.picked.get().is_none());
        let said = &v.said.as_ref().unwrap().0;
        assert_eq!(said, "the PR has new commits: choose the lines again");

        let v = view();
        v.picked.set(Some(Picked {
            at: line_card::At::Ctx(0, 1),
            from: None,
            old: false,
        }));
        let why = v.chosen_place().unwrap_err();
        assert!(why.contains("not on lines e added"), "{why}");
    }

    /// The keys say what they do while the cursor is on, and a commit's
    /// diff or two versions' offers no cursor: their lines are not the
    /// PR's.
    #[test]
    fn the_keys_name_what_they_do() {
        let label = |v: &DiffView, i: usize| v.keymap()[i].label;
        let mut v = view();
        assert!(v.available(LINES) && !v.available(CLEAR));
        assert_eq!(label(&v, COMMENT), "comment on the pull request");
        press(&mut v, "J");
        assert!(v.available(CLEAR));
        assert_eq!(label(&v, COMMENT), "comment on the chosen lines");
        assert_eq!(label(&v, SIDEWAYS), "scroll sideways");
        v.mode = Mode::Split;
        v.reshow();
        assert_eq!(label(&v, SIDEWAYS), "the old or the new side");
        press(&mut v, "~");
        assert_eq!(label(&v, COMMENT), "comment on the pull request");
        v.versions = Some(Versions {
            a: "a".into(),
            a_label: "v1".into(),
            b: "b".into(),
            b_label: "v2".into(),
            path: "a.rs".into(),
            paths: vec!["a.rs".into()],
        });
        assert!(!v.available(LINES));
    }
}
