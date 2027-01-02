//! The diff's line cursor: a line, or a range of lines, and the comment
//! on them (founder, 2027-01-02). The lines are kept by what they are, not
//! by their place on screen, so new rows above them move nothing.

use gic_core::review::{Place, place};
use ratatui::layout::Rect;

use super::*;

/// The lines a comment on the choice covers.
struct Chosen {
    /// From one row of the diff to another, in its own order. `None`: an
    /// end is a line that `e` added.
    rows: Option<(usize, usize)>,
    /// The first and the last row that show an end.
    shown: (usize, usize),
    /// Side by side, the lines of one side only: the old one for `true`.
    side: Option<bool>,
}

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

    /// The sides of the diff that have line `at`: the old one, the new one.
    fn sides(&self, at: line_card::At) -> (bool, bool) {
        match at {
            line_card::At::Row(r) => match self.row_at(r) {
                Some(Row::Line(l)) => (l.old.is_some(), l.new.is_some()),
                _ => (false, false),
            },
            line_card::At::Ctx(..) => (true, true),
        }
    }

    /// The side that line `at` is on: its only one, else `old`.
    fn side_of(&self, at: line_card::At, old: bool) -> bool {
        match self.sides(at) {
            (true, false) => true,
            (false, true) => false,
            _ => old,
        }
    }

    /// The side a comment on the chosen lines counts on, where one has them
    /// all: a range of removed lines and the unchanged line under it has
    /// old numbers. `None`: it goes from one side to the other.
    fn comment_side(&self, pick: Picked) -> Option<bool> {
        let ends = [Some(pick.at), pick.from];
        let only = |want| ends.iter().flatten().any(|at| self.sides(*at) == want);
        match (only((true, false)), only((false, true))) {
            (true, true) => None,
            (true, false) => Some(true),
            (false, true) => Some(false),
            (false, false) => Some(pick.old && self.picked_pair()),
        }
    }

    /// The ends of the choice in the diff's own order: side by side, a
    /// removed line can show under an added one that comes after it.
    fn ends(&self, pick: Picked) -> (line_card::At, line_card::At) {
        let (a, b) = (pick.from.unwrap_or(pick.at), pick.at);
        let row = |at| self.rows_of(at).map(|(first, _)| first);
        let after = match (a, b) {
            (line_card::At::Row(x), line_card::At::Row(y)) => x > y,
            _ => row(a) > row(b),
        };
        if after { (b, a) } else { (a, b) }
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
        match at {
            Some(at) => self.put(at, None, old),
            None => self.picked.set(None),
        }
    }

    /// The cursor on `at`. In one column the line gives the side, so the
    /// split view goes on from there.
    fn put(&self, at: line_card::At, from: Option<line_card::At>, old: bool) {
        self.picked.set(Some(Picked { at, from, old }));
        if !self.picked_pair() {
            let old = self.side_of(at, false);
            self.picked.set(Some(Picked { at, from, old }));
        }
    }

    /// The cursor on the first line from row `p` on.
    pub(super) fn pick_from(&self, p: usize) {
        if self.picked.get().is_some() {
            let n = self.shown().items.len();
            self.pick(self.first_line(p..n));
        }
    }

    /// The first row with a line from the hunk head at row `h` on: the
    /// next hunk's where `_` folds this one's.
    pub(super) fn hunk_line(&self, s: &Shown, h: usize) -> Option<usize> {
        (h..s.items.len()).find(|&p| self.line_at(s.items[p]).is_some())
    }

    /// After a key that had a cursor (`was`) and left none: `c` is about
    /// the whole pull request again.
    pub(super) fn say_no_line(&mut self, was: bool) {
        if was && self.picked.get().is_none() {
            self.note("no line to choose here: J chooses one again");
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
        // A range that grows stays on its side.
        let old = if grow {
            self.side_of(pick.at, pick.old)
        } else {
            pick.old
        };
        let next = {
            let s = self.shown();
            let other = |p: usize| {
                let item = s.items[p];
                let at = self.line_of(item, old).filter(|a| *a != pick.at)?;
                let beside = grow && matches!(item, Item::Pair(..));
                (!beside || self.side_of(at, old) == old).then_some(at)
            };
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
        self.put(next, from.filter(|f| *f != next), old);
        self.show_picked(CURSOR_MARGIN, self.page.get() + 1);
        // A range can start far off the screen.
        if let Some(n) = self.picked_count() {
            self.note(&format!("{n} lines chosen"));
        }
    }

    /// How many lines the range has.
    fn picked_count(&self) -> Option<usize> {
        let pick = self.picked.get()?;
        pick.from?;
        let chosen = self.chosen_lines(pick)?;
        let s = self.shown();
        // The lines `e` added show between the diff's own.
        let added = s.items[chosen.shown.0..=chosen.shown.1]
            .iter()
            .filter(|it| matches!(it, Item::Ctx(_, _, 0)))
            .count();
        let own = match chosen.rows {
            Some((a, b)) => (a..=b)
                .filter(|r| self.line_at(Item::Row(*r)).is_some())
                .filter(|r| self.in_choice(&chosen, line_card::At::Row(*r), 0))
                .count(),
            None => s.items[chosen.shown.0..=chosen.shown.1]
                .iter()
                .filter(|it| matches!(it, Item::Row(_) | Item::Pair(_, _, 0)))
                .filter(|it| self.line_at(**it).is_some())
                .count(),
        };
        Some(own + added)
    }

    /// What the comment on the choice covers: the colour, the count and
    /// the comment all come from here.
    fn chosen_lines(&self, pick: Picked) -> Option<Chosen> {
        let (a, b) = self.ends(pick);
        let (x, y) = (self.rows_of(a)?, self.rows_of(b)?);
        Some(Chosen {
            rows: match (a, b) {
                (line_card::At::Row(a), line_card::At::Row(b)) => Some((a, b)),
                _ => None,
            },
            shown: (x.0.min(y.0), x.1.max(y.1)),
            side: self.comment_side(pick).filter(|_| self.picked_pair()),
        })
    }

    /// Line `at`, which shows in row `p`, is one of the chosen lines.
    fn in_choice(&self, chosen: &Chosen, at: line_card::At, p: usize) -> bool {
        let between = match (at, chosen.rows) {
            (line_card::At::Row(r), Some((a, b))) => (a..=b).contains(&r),
            _ => (chosen.shown.0..=chosen.shown.1).contains(&p),
        };
        between && chosen.side.is_none_or(|old| self.side_of(at, old) == old)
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
        let same = at == pick.at && pick.old != old && self.side_of(at, old) != old;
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

    /// Rows `first..=last` of a line are on `screen`: its first one, where
    /// the cursor shows, or any one when they are too many for it.
    fn on(screen: &std::ops::Range<usize>, (first, last): (usize, usize)) -> bool {
        let tall = last - first + 1 >= screen.len();
        screen.contains(&first) || tall && first < screen.end && last >= screen.start
    }

    /// After a key that is not the cursor's: it stays on its line while the
    /// line is on screen, else it goes to the nearest line there.
    pub(super) fn follow_screen(&mut self) {
        let Some(pick) = self.picked.get() else {
            return;
        };
        let screen = self.screen();
        let at = self.rows_of(pick.at);
        if at.is_some_and(|rows| Self::on(&screen, rows)) {
            // `_` or `/` hid the other end: what shows is what is chosen.
            if pick.from.is_some_and(|f| self.rows_of(f).is_none()) {
                self.put(pick.at, None, pick.old);
                self.note("the other end of the range is hidden: one line is chosen");
            }
            return;
        }
        // The sticky rows cover the last one: the end of the diff.
        if screen.is_empty() {
            return self.pick_last();
        }
        let line = if at.is_some_and(|(first, _)| first >= screen.end) {
            self.first_line(screen.rev())
        } else {
            self.first_line(screen)
        };
        self.pick(line);
    }

    /// The row of the chosen thread, while it is on screen.
    pub(super) fn chosen_row(&self, s: &Shown) -> Option<usize> {
        let chosen = self.chosen.as_deref()?;
        self.screen()
            .find(|p| matches!(s.items[*p], Item::Thread(k) if self.list[k].node_id == chosen))
    }

    /// `n` and the other thread keys: the cursor goes to the line the
    /// chosen thread is on.
    pub(super) fn follow_thread(&mut self) {
        if self.picked.get().is_none() {
            return;
        }
        let row = self.chosen_row(&self.shown());
        let Some(thread) = row else {
            return self.follow_screen();
        };
        // Other threads of the line can be between it and this one.
        let line = self.first_line((0..thread).rev());
        let fits = |at| {
            self.rows_of(at)
                .is_some_and(|(first, _)| thread - first + 3 <= self.page.get())
        };
        self.pick(line.filter(|at| fits(*at)));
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
        if pick.from.is_some_and(|f| self.rows_of(f).is_none()) {
            self.put(pick.at, None, pick.old);
        }
        // Space reads a line with more rows than the screen page by page.
        if margin == 0 && Self::on(&self.screen(), (first, last)) {
            return;
        }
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
    /// takes of a row `cols` wide after the rail: in the split view, those
    /// of its side. The cursor's own row is the `bool`.
    pub(super) fn picked_cells(
        &self,
        height: usize,
        cols: usize,
    ) -> Vec<(usize, std::ops::Range<usize>, bool)> {
        let Some(pick) = self.picked.get().filter(|_| self.pane.is_none()) else {
            return Vec::new();
        };
        let (Some((first, _)), Some(chosen)) = (self.rows_of(pick.at), self.chosen_lines(pick))
        else {
            return Vec::new();
        };
        let s = self.shown();
        let top = self.top.get();
        let (left, right) = side_width(cols);
        let (old, new) = (0..1 + left, 2 + left..3 + left + right);
        let screen = top + self.covered(&s)..(top + height).min(s.items.len());
        // The rest of a long line: its first row is over the screen.
        let cursor = first.max(screen.start);
        let mut cells = Vec::new();
        for p in screen {
            let has = |at| self.in_choice(&chosen, at, p);
            let mut add = |at, cols| {
                if has(at) {
                    cells.push((p - top, cols, p == cursor));
                }
            };
            match s.items[p] {
                // An unchanged line, on one side or on both.
                Item::Pair(Some(x), Some(y), _) if x == y => {
                    let at = line_card::At::Row(x);
                    match chosen.side {
                        Some(true) => add(at, old.clone()),
                        Some(false) => add(at, new.clone()),
                        None => add(at, 0..cols),
                    }
                }
                Item::Pair(l, r, _) => {
                    let line = |x: Option<usize>| self.line_at(Item::Row(x?));
                    if let Some(at) = line(l) {
                        add(at, old.clone());
                    }
                    if let Some(at) = line(r) {
                        add(at, new.clone());
                    }
                }
                item => {
                    if let Some(at) = self.line_at(item) {
                        add(at, 0..cols);
                    }
                }
            }
        }
        cells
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
    /// there.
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
        let (a, b) = self.ends(pick);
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
        let old_side = self.comment_side(pick) == Some(true);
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
    use super::super::tests::{asked, thread_on, view_with};
    use super::*;
    use gic_core::cache::ThreadRecord;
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

    /// A view of one file with `patch`, and `threads` on it.
    fn view_of(patch: &str, threads: &[ThreadRecord]) -> DiffView {
        let mut v = view_with(threads);
        v.node_id = Some("PR_1".into());
        v.set_diff(one_file("a", patch), true);
        v.cols.set(60);
        v.page.set(11);
        v
    }

    fn one_file(head: &str, patch: &str) -> Arc<DiffRows> {
        let mut d = diff(head).diff.clone();
        d.files.truncate(1);
        d.files[0].patch = Some(patch.into());
        d.files_total = 1;
        Arc::new(DiffRows::new(d))
    }

    /// The lines of `patch` that a comment on `place` covers, by their row
    /// in the diff: on one side only, or from one side to the other all of
    /// them, as GitHub shows a range.
    fn covered(v: &DiffView, place: &Place, split: bool) -> Vec<usize> {
        let d = v.diff.as_ref().unwrap();
        let line = |r: usize| match &d.rows[r] {
            Row::Line(l) => Some((l.old, l.new)),
            _ => None,
        };
        let row = |want: DiffLine| {
            let is = |(old, new): (Option<u32>, Option<u32>)| match want {
                DiffLine::Old(n) => old == Some(n),
                DiffLine::New(n) => new == Some(n),
            };
            (0..d.rows.len())
                .find(|r| line(*r).is_some_and(is))
                .unwrap()
        };
        let (a, b) = (place.start.unwrap_or(place.line), place.line);
        let on = |(old, new): (Option<u32>, Option<u32>)| match (a, b) {
            _ if !split => true,
            (DiffLine::Old(_), DiffLine::Old(_)) => old.is_some(),
            (DiffLine::New(_), DiffLine::New(_)) => new.is_some(),
            _ => true,
        };
        (row(a)..=row(b))
            .filter(|r| line(*r).is_some_and(on))
            .collect()
    }

    /// The rows of the diff that are coloured.
    fn coloured(v: &DiffView, cols: usize) -> Vec<usize> {
        let (left, _) = side_width(cols);
        let s = v.shown();
        let mut rows: Vec<usize> = v
            .picked_cells(60, cols)
            .into_iter()
            .map(|(p, cells, _)| match s.items[v.top.get() + p] {
                Item::Row(r) => r,
                Item::Pair(_, r, _) if cells.start > left => r.unwrap(),
                Item::Pair(l, _, _) => l.unwrap(),
                other => panic!("{other:?}"),
            })
            .collect();
        rows.sort_unstable();
        rows
    }

    /// What is coloured is what the comment covers, after any keys and in
    /// both layouts: the user reads the one and sends the other. The header
    /// counts the same lines.
    #[test]
    fn the_coloured_lines_are_those_the_comment_covers() {
        let mut checked = 0;
        for patch in [
            "@@ -1,3 +1,3 @@\n one\n-two\n-three\n+TWO\n+THREE",
            // Uneven changes: a row with one side only.
            "@@ -1,3 +1,2 @@\n-a\n-b\n+x\n z",
            "@@ -1,2 +1,3 @@\n-a\n+x\n+y\n z",
            "@@ -1,2 +1,2 @@\n-a\n+x\n k\n@@ -8,2 +8,2 @@\n k\n-b\n+y",
        ] {
            let keys = ['j', 'J', 'K', 'h', 'l', '|'];
            for n in 0..keys.len().pow(5) {
                let mut v = view_of(patch, &[]);
                v.page.set(40);
                v.mode = Mode::Unified;
                let mut typed = String::from("J");
                press(&mut v, "J");
                let mut n = n;
                for _ in 0..5 {
                    let key = keys[n % keys.len()];
                    n /= keys.len();
                    typed.push(key);
                    if key == '|' {
                        v.mode = match v.mode {
                            Mode::Split => Mode::Unified,
                            _ => Mode::Split,
                        };
                        v.reshow();
                        v.show_picked(0, 41);
                    } else {
                        press(&mut v, &key.to_string());
                    }
                }
                let case = format!("{typed} on {patch:?}");
                let place = v.chosen_place().unwrap_or_else(|e| panic!("{case}: {e}"));
                let want = covered(&v, &place, v.mode == Mode::Split);
                let words = place.words();
                assert_eq!(coloured(&v, 60), want, "{case}: {words}");
                if let Some(count) = v.picked_count() {
                    assert_eq!(count, want.len(), "{case}: {words}");
                }
                let cursor = v.picked_cells(60, 60).iter().filter(|c| c.2).count();
                assert!(cursor > 0, "{case}");
                checked += 1;
            }
        }
        assert_eq!(checked, 4 * 6usize.pow(5));
    }

    /// Side by side, a range that grows stays on its side: a row with no
    /// line there is passed over.
    #[test]
    fn a_range_stays_on_its_side() {
        for (patch, keys, want) in [
            (
                "@@ -1,3 +1,2 @@\n-a\n-b\n+x\n z",
                "JJ",
                "a.rs, lines 1 to 2",
            ),
            (
                "@@ -1,2 +1,3 @@\n-a\n+x\n+y\n z",
                "JhJ",
                "a.rs, old lines 1 to 2",
            ),
        ] {
            let mut v = view_of(patch, &[]);
            v.mode = Mode::Split;
            press(&mut v, keys);
            assert_eq!(words(&mut v), want, "{keys}");
        }
    }

    /// In one column the line gives the side: back side by side, an
    /// unchanged line has its new number again.
    #[test]
    fn one_column_forgets_the_old_side() {
        let mut v = view();
        v.mode = Mode::Split;
        press(&mut v, "Jh");
        assert_eq!(words(&mut v), "a.rs, old line 1");
        for (mode, keys) in [(Mode::Unified, "jk"), (Mode::Split, "")] {
            v.mode = mode;
            v.reshow();
            press(&mut v, keys);
            assert_eq!(words(&mut v), "a.rs, line 1", "{mode:?}");
        }
    }

    /// A range with an end that `_` or `/` hides is one line again, and
    /// says so: the comment never covers lines you do not see.
    #[test]
    fn a_hidden_end_ends_the_range() {
        let patch = "@@ -1 +1 @@\n-a b\n+a  b\n@@ -8,2 +8,2 @@\n k\n-b\n+y";
        for keys in ["JjJJ", "jjjjJKKK"] {
            let mut v = view_of(patch, &[]);
            press(&mut v, keys);
            assert!(words(&mut v).contains(" to "), "{keys}");
            press(&mut v, "_");
            let all = v.picked.get().unwrap();
            assert_eq!(all.from, None, "{keys}");
            assert_eq!(coloured(&v, 60).len(), 1, "{keys}");
            assert!(!words(&mut v).contains(" to "), "{keys}");
        }
        let mut v = view_of(patch, &[]);
        press(&mut v, "JjJJ_");
        let said = &v.said.as_ref().unwrap().0;
        assert!(said.contains("one line is chosen"), "{said}");
    }

    /// `U` and `[` go to the hunk they name, also where hunks follow each
    /// other with no line between, or where `_` folds one.
    #[test]
    fn hunk_keys_put_the_cursor_in_their_hunk() {
        let patch = "@@ -1 +0,0 @@\n-a\n@@ -5 +3,0 @@\n-b\n@@ -9 +6,0 @@\n-c";
        for (keys, want) in [
            ("JU", "a.rs, old line 5"),
            ("JUU", "a.rs, old line 9"),
            ("JU[", "a.rs, old line 1"),
            ("J]", "a.rs, old line 5"),
            ("J]]", "a.rs, old line 9"),
            ("J]][", "a.rs, old line 5"),
        ] {
            let mut v = view_of(patch, &[]);
            press(&mut v, keys);
            assert_eq!(words(&mut v), want, "{keys}");
        }
        // The hunk between is only spaces: `_` folds it to its head.
        let patch = "@@ -1 +0,0 @@\n-a\n@@ -5 +4 @@\n-b c\n+b  c\n@@ -9 +7,0 @@\n-d";
        for (keys, want) in [("J_]", "a.rs, old line 9"), ("J_][", "a.rs, old line 1")] {
            let mut v = view_of(patch, &[]);
            press(&mut v, keys);
            assert_eq!(words(&mut v), want, "{keys}");
        }
        // Nothing but a folded hunk below: the cursor stays.
        let patch = "@@ -1 +0,0 @@\n-a\n@@ -5 +4 @@\n-b c\n+b  c";
        let mut v = view_of(patch, &[]);
        press(&mut v, "J_]");
        assert_eq!(v.said.as_ref().unwrap().0, "this is the last hunk");
        assert_eq!(words(&mut v), "a.rs, old line 1");
    }

    /// Space reads a line that wraps to more rows than the screen page by
    /// page, and then goes on.
    #[test]
    fn space_gets_past_a_long_line() {
        let patch = format!("@@ -0,0 +1,3 @@\n+{}\n+next\n+last", "word ".repeat(300));
        let mut v = view_of(&patch, &[]);
        v.wrap = true;
        press(&mut v, "J");
        let mut tops = vec![v.top.get()];
        for _ in 0..20 {
            press(&mut v, " ");
            v.show_picked(0, 12);
            let rows = v.picked_cells(12, 60);
            let (n, top) = (v.shown().items.len(), v.top.get());
            let at = v.picked.get();
            assert!(rows.iter().any(|r| r.2), "no cursor: {top} of {n}, {at:?}");
            tops.push(v.top.get());
        }
        // Page by page, then it stays at the end.
        assert!(tops[..4].windows(2).all(|w| w[0] < w[1]), "{tops:?}");
        assert_eq!(words(&mut v), "a.rs, line 3", "{tops:?}");
    }

    /// `/` puts its first match on top and the cursor with it.
    #[test]
    fn slash_takes_the_cursor_to_its_match() {
        let mut v = view();
        press(&mut v, "J/line 5");
        let (_, answer) = asked(&mut v);
        v.update(&answer);
        let top = v.top.get();
        v.show_picked(0, 12);
        assert_eq!(v.top.get(), top, "the frame does not scroll back");
        v.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(words(&mut v), "c.rs, line 1");
        // Also where its own line still shows, far from the match.
        press(&mut v, "G");
        assert_eq!(words(&mut v), "c.rs, line 60");
        press(&mut v, "/0");
        let (_, answer) = asked(&mut v);
        v.update(&answer);
        v.show_picked(0, 12);
        assert_eq!(v.top.get(), top);
        v.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(words(&mut v), "c.rs, line 1");
        // The arrow keys scroll while the text is typed.
        press(&mut v, "/");
        for n in 1..=20 {
            v.handle_key(KeyEvent::from(KeyCode::Down));
            v.show_picked(0, 12);
            assert!(v.top.get() >= top + n, "{n}");
        }
    }

    /// `n` and the other thread keys: the cursor is on the thread's line,
    /// also with another thread of that line between them.
    #[test]
    fn a_thread_key_puts_the_cursor_on_its_line() {
        let on = |id: &str, line| thread_on(id, "a.rs", Some(line), false, &["Why?"]);
        let patch = "@@ -1,4 +1,4 @@\n one\n two\n three\n four";
        let mut v = view_of(patch, &[on("A", 2), on("B", 2), on("C", 4)]);
        for (keys, want) in [
            ("Jn", "a.rs, line 2"),
            ("n", "a.rs, line 2"),
            ("n", "a.rs, line 4"),
            ("N", "a.rs, line 2"),
        ] {
            press(&mut v, keys);
            v.show_picked(0, 12);
            assert_eq!(words(&mut v), want, "{keys}");
        }
    }

    /// A key that leaves no line to choose says so: `c` is about the whole
    /// pull request again.
    #[test]
    fn a_cursor_that_ends_says_so() {
        let mut v = view();
        let mut d = diff("a").diff.clone();
        d.files[2].patch = None;
        v.set_diff(Arc::new(DiffRows::new(d)), true);
        press(&mut v, "J}}");
        assert!(v.picked.get().is_none());
        let said = &v.said.as_ref().unwrap().0;
        assert_eq!(said, "no line to choose here: J chooses one again");
        press(&mut v, "gJ~");
        assert!(v.said.is_none(), "Esc ends it on purpose");
        // Another order of the files.
        let mut v = view();
        press(&mut v, "J");
        let mut d = DiffRows::new(diff("a").diff.clone());
        d.order = d.order.next();
        v.set_diff(Arc::new(d), true);
        let said = &v.said.as_ref().unwrap().0;
        assert!(said.contains("choose the lines again"), "{said}");
    }

    /// `y` and the other keys for a file act on the cursor's.
    #[test]
    fn the_subject_is_the_cursors_file() {
        let mut v = view();
        press(&mut v, "Jjjjjjj");
        assert_eq!(words(&mut v), "b.rs, line 8");
        assert_eq!(v.file_at(v.top.get()), Some(0), "a.rs is on top");
        assert_eq!(v.subject().path, Some(("o/r", "b.rs")));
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
