//! One rule for the columns of every list (#643, founder 2026-11-24): a
//! column takes the width of its longest value in the rows the view
//! holds, between a minimum and a cap, and the title takes the rest. A
//! view measures its rows when they change (`Repos`, `Sizes`, a widest
//! value per column), never in a frame: moving in the list moves no
//! column. `fit` then places the columns in a frame's width, with no
//! look at the rows.

mod cuts;

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;

use ngt_core::cache::Size;
use ngt_core::text::UNKNOWN_AUTHOR;
use ngt_proto::AuthorKind;
use ratatui::text::Span;

use super::landed::{TITLE_CAP, share_over};
use super::text::{BOT, NOT_YOU, YOU, clean, is_me, right, width};
use crate::theme::Theme;
use cuts::Place;

/// A title keeps this many cells: columns drop before it goes under,
/// until none is left to drop.
pub(crate) const TITLE_MIN: usize = 20;

/// A title this wide reads well: under it, columns that only add to a
/// row drop, then the others give their cells over their minimum.
pub(crate) const TITLE_GOOD: usize = 40;

/// Cells between two columns.
pub(crate) const GAP: usize = 2;

/// When a column drops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keep {
    Always,
    /// Until the title has `TITLE_MIN`, after the others.
    Last,
    /// Until the title has `TITLE_MIN`.
    Least,
    /// Until the title reads well.
    Good,
}

/// One column: its widest value and the cells it may take.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Col {
    widest: usize,
    /// It gives its cells over this many to a title that reads well.
    min: usize,
    /// It gives its cells over this many to a title of its least.
    least: usize,
    cap: usize,
    gap: usize,
    keep: Keep,
}

impl Col {
    /// `widest`: 0 when no row has a value, so the column does not show.
    /// `head`: the cells of its name over the rows.
    pub fn new(widest: usize, head: usize, cap: usize) -> Self {
        Self {
            widest: if widest == 0 { 0 } else { widest.max(head) },
            min: usize::MAX,
            least: usize::MAX,
            cap,
            gap: GAP,
            keep: Keep::Always,
        }
    }

    /// Of one width on every row: a time, an age.
    pub fn fixed(w: usize) -> Self {
        Self::new(w, w, w)
    }

    /// Gives its cells over `min` when the title is short.
    pub fn shrinks(self, min: usize) -> Self {
        Self { min, ..self }
    }

    /// After every column gave its cells over its minimum, gives those
    /// over `least` when the title has less than its least.
    pub fn cut_to(self, least: usize) -> Self {
        Self { least, ..self }
    }

    pub fn gap(self, gap: usize) -> Self {
        Self { gap, ..self }
    }

    /// Drops before the title goes under `TITLE_MIN`.
    pub fn least(self) -> Self {
        Self {
            keep: Keep::Least,
            ..self
        }
    }

    /// The same, after every `least` column.
    pub fn last(self) -> Self {
        Self {
            keep: Keep::Last,
            ..self
        }
    }

    /// Drops before the title gets too short to read well.
    pub fn good(self) -> Self {
        Self {
            keep: Keep::Good,
            ..self
        }
    }

    /// Not shown when `show` is false.
    pub fn when(self, show: bool) -> Self {
        Self {
            widest: if show { self.widest } else { 0 },
            ..self
        }
    }
}

/// The cells of the title and of each column, its gap included; 0: not
/// shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Grid<const N: usize> {
    pub title: usize,
    pub cols: [usize; N],
}

/// Places `columns`, in the order in which they drop, in `total` cells,
/// of which `lead` are the cursor, the glyphs and fixed blanks. First
/// the columns that only add to a row (`good`) drop, then each gives its
/// cells over its minimum, then a name is cut (`cut_to`), then the others
/// drop (`least`). From `ROOMY`
/// columns of `terminal` the title's cells over its cap go to columns
/// that a cap cut.
pub(crate) fn fit<const N: usize>(
    total: usize,
    terminal: usize,
    lead: usize,
    columns: [Col; N],
) -> Grid<N> {
    let title = Title {
        good: TITLE_GOOD,
        least: TITLE_MIN,
        cap: TITLE_CAP,
    };
    fit_for(total, terminal, lead, title, columns)
}

/// What the column that takes the rest keeps, when it is no title.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Title {
    pub good: usize,
    pub least: usize,
    pub cap: usize,
}

/// `fit`, for a list whose rest is another column than a title.
pub(crate) fn fit_for<const N: usize>(
    total: usize,
    terminal: usize,
    lead: usize,
    Title { good, least, cap }: Title,
    columns: [Col; N],
) -> Grid<N> {
    let mut cols = columns.map(|c| match c.widest {
        0 => 0,
        w => w.min(c.cap) + c.gap,
    });
    let used = |cols: &[usize; N]| lead + cols.iter().sum::<usize>();
    let title = |cols: &[usize; N]| total.saturating_sub(used(cols));
    for i in 0..N {
        if columns[i].keep == Keep::Good && title(&cols) < good {
            cols[i] = 0;
        }
    }
    let mut give = |keeps: usize, min: fn(&Col) -> usize| {
        for (i, c) in columns.iter().enumerate() {
            // More than `keeps`, when the columns alone are wider than
            // the row.
            let short = (used(&cols) + keeps).saturating_sub(total);
            cols[i] -= short.min(cols[i].saturating_sub(min(c).saturating_add(c.gap)));
        }
    };
    give(good, |c| c.min);
    give(least, |c| c.least);
    for keep in [Keep::Least, Keep::Last] {
        for i in 0..N {
            if columns[i].keep == keep && title(&cols) < least {
                cols[i] = 0;
            }
        }
    }
    let mut rest = title(&cols);
    let mut grow: Vec<(&mut usize, usize)> = cols
        .iter_mut()
        .zip(&columns)
        .filter(|(w, _)| **w > 0)
        .map(|(w, c)| (w, c.widest + c.gap))
        .collect();
    share_over(terminal, cap, &mut rest, &mut grow);
    Grid { title: rest, cols }
}

/// The repos of a view's rows. The org drops only when every row has the
/// same one; else every row shows `org/repo`.
#[derive(Debug, Clone, Default)]
pub(crate) struct Repos {
    org: Option<String>,
    mixed: bool,
    /// Each repo once, as first seen: GitHub names ignore case.
    all: Vec<String>,
    /// The widest `org/repo`, and the widest name alone.
    full: usize,
    name: usize,
    /// The place of each name in `all`, in lower case.
    index: HashMap<String, usize>,
    /// The names as the rows show them.
    texts: OnceCell<Vec<String>>,
    /// Where the names are cut to a width with a mark of its cells, found
    /// when a frame first needs it.
    cuts: RefCell<HashMap<(usize, usize), Cuts>>,
}

/// The place of each name in `all` at one width.
type Cuts = Rc<Vec<Place>>;

/// More widths than a frame cuts to: a resize can ask for many.
const CUTS_KEPT: usize = 16;

impl Repos {
    pub fn of<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let mut out = Self::default();
        // Rows of one repo often follow each other.
        let mut last = "";
        for name in names {
            if name != last || last.is_empty() {
                if let Entry::Vacant(new) = out.index.entry(name.to_ascii_lowercase()) {
                    new.insert(out.all.len());
                    out.add(name);
                }
                last = name;
            }
        }
        out
    }

    fn add(&mut self, full: &str) {
        self.all.push(full.to_owned());
        self.full = self.full.max(cells(full));
        let Some((org, name)) = full.split_once('/') else {
            self.mixed = true;
            self.name = self.name.max(cells(full));
            return;
        };
        self.name = self.name.max(cells(name));
        match &self.org {
            Some(seen) => self.mixed |= !seen.eq_ignore_ascii_case(org),
            None => self.org = Some(org.to_owned()),
        }
    }

    /// Every row has the same org, which its name leaves out.
    pub fn one_org(&self) -> bool {
        !self.mixed && self.org.is_some()
    }

    /// The only repo of the rows.
    pub fn only(&self) -> Option<&str> {
        match self.all.as_slice() {
            [one] => Some(one),
            _ => None,
        }
    }

    /// The widest name as the rows show it.
    pub fn widest(&self) -> usize {
        if self.one_org() { self.name } else { self.full }
    }

    /// The cells that keep every name whole (`named_of`), where the rows
    /// show two orgs; else 0.
    fn named(&self) -> usize {
        if self.one_org() {
            return 0;
        }
        let all = self.all.iter().map(|f| self.named_of(f));
        all.max().unwrap_or(0)
    }

    /// The cells that keep `full`'s name whole as the rows show it, with
    /// one letter of its org and the cut mark.
    pub fn named_of(&self, full: &str) -> usize {
        let shown = self.shown(full);
        match shown.split_once('/') {
            Some((_, name)) => cells(shown).min(cells(name) + "o~/".len()),
            None => cells(shown),
        }
    }

    /// The REPO column of a list, which gives its cells over `min`. Of two
    /// orgs, it gives those of the org first, and those of a name only
    /// when the title would go under its least.
    pub fn col(&self, head: &str, cap: usize, min: usize) -> Col {
        Col::new(self.widest(), head.len(), cap)
            .shrinks(self.named().min(cap).max(min))
            .cut_to(min)
    }

    /// `full` as the rows show it. A repo of no row (a fix in another
    /// one) keeps another org.
    pub fn shown<'a>(&self, full: &'a str) -> &'a str {
        match (full.split_once('/'), &self.org) {
            (Some((org, name)), Some(all)) if self.one_org() && org.eq_ignore_ascii_case(all) => {
                name
            }
            _ => full,
        }
    }

    /// `full` as the rows show it in at most `w` cells. The org is cut
    /// first, the name only when it does not fit; no other repo of the
    /// rows has the two ends of a cut one where a place allows it.
    fn name(&self, full: &str, w: usize, ell: &str) -> String {
        let shown = clean(self.shown(full));
        if width(&shown) <= w {
            return shown;
        }
        let mark = width(ell);
        let Some(&i) = self.index.get(&full.to_ascii_lowercase()) else {
            return Place::first(&shown, w, mark).cut(&shown, w, ell);
        };
        let kept = self.cuts.borrow().get(&(w, mark)).cloned();
        let cuts = kept.unwrap_or_else(|| {
            let texts = self
                .texts
                .get_or_init(|| self.all.iter().map(|f| clean(self.shown(f))).collect());
            let cuts = Rc::new(cuts::places(texts, w, mark));
            let mut all = self.cuts.borrow_mut();
            if all.len() >= CUTS_KEPT {
                all.clear();
            }
            all.insert((w, mark), Rc::clone(&cuts));
            cuts
        });
        cuts[i].cut(&shown, w, ell)
    }

    /// `full` as the rows show it in `w` cells, padded.
    pub fn cell(&self, full: &str, w: usize, ell: &str) -> String {
        super::text::fit(&self.name(full, w, ell), w, ell)
    }

    /// `repo#12`, or `repo c0ffeec` (`end`), in at most `w` cells, not
    /// padded. The repo gives way: the end tells two items of one repo
    /// apart.
    pub fn with(&self, full: &str, end: &str, w: usize, ell: &str) -> String {
        let room = w.saturating_sub(width(end));
        format!("{}{end}", self.name(full, room, ell))
    }

    /// `repo#12` in at most `w` cells, not padded.
    pub fn numbered(&self, full: &str, number: u64, w: usize, ell: &str) -> String {
        self.with(full, &format!("#{number}"), w, ell)
    }
}

/// The digits of `n`, and of `#n` with its mark.
pub(crate) fn number(n: u64) -> usize {
    n.checked_ilog10().map_or(1, |d| d as usize + 1) + 1
}

/// The cells of host text `s` on the screen: `width(&clean(s))`, with no
/// copy for plain text, which most names are.
pub(crate) fn cells(s: &str) -> usize {
    if s.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        s.len()
    } else {
        width(&clean(s))
    }
}

/// The cells that `text::author_cell` needs, with no copy for a plain
/// login.
pub(crate) fn author_width(login: Option<&str>, kind: AuthorKind, me: Option<&str>) -> usize {
    match (login, kind) {
        (None, _) => UNKNOWN_AUTHOR.len(),
        _ if is_me(login, kind, me) => YOU.len(),
        (Some(a), AuthorKind::Bot) => cells(a) + BOT.len(),
        (Some(a), _) if a.eq_ignore_ascii_case(YOU) => NOT_YOU.len(),
        (Some(a), _) => cells(a),
    }
}

/// The widest counts of a SIZE column: `+120  −30`, each half right
/// aligned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Sizes {
    added: usize,
    removed: usize,
}

impl Sizes {
    pub fn add(&mut self, s: Size) {
        self.added = self.added.max(1 + compact(s.additions).len());
        self.removed = self.removed.max(1 + compact(s.deletions).len());
    }

    /// The column's cells: its counts, or its head alone.
    pub fn width(self) -> usize {
        let counts = match self.added {
            0 => 0,
            a => a + 1 + self.removed,
        };
        counts.max("SIZE".len())
    }

    /// The column of a SIZE.
    pub fn col(self) -> Col {
        Col::fixed(self.width())
    }

    /// `size` in the column's cells, `?` when it is not known. `later`:
    /// the size at a later head than the row's, muted.
    pub fn spans(self, size: Option<Size>, later: bool, t: &Theme) -> Vec<Span<'static>> {
        let ell = t.icons.ellipsis;
        let Some(s) = size else {
            return vec![Span::styled(right("?", self.width(), ell), t.muted)];
        };
        let (added, removed) = if later {
            (t.muted, t.muted)
        } else {
            (t.added, t.removed)
        };
        let plus = format!("+{}", compact(s.additions));
        let minus = format!("{}{}", t.icons.minus, compact(s.deletions));
        vec![
            Span::styled(
                right(&plus, self.width().saturating_sub(1 + self.removed), ell),
                added,
            ),
            Span::raw(" "),
            Span::styled(right(&minus, self.removed, ell), removed),
        ]
    }
}

use crate::format::compact;

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::text::{author_cell, cut_at, fit_at, prefix};
    use super::*;

    fn repos(names: &[&str]) -> Repos {
        Repos::of(names.iter().copied())
    }

    #[test]
    fn the_org_drops_only_when_every_row_has_it() {
        let one = repos(&["ochre-labs/web-app", "ochre-labs/infra", "Ochre-Labs/infra"]);
        assert_eq!(one.shown("ochre-labs/web-app"), "web-app");
        assert_eq!(one.widest(), 7);
        let two = repos(&["ochre-labs/web-app", "ochre-labs/infra", "cli/cli"]);
        for full in ["ochre-labs/web-app", "ochre-labs/infra", "cli/cli"] {
            assert_eq!(two.shown(full), full);
        }
        assert_eq!(two.widest(), 18);
        // Two orgs with one name: the name alone would tell nothing.
        let same = repos(&["a/app", "b/app"]);
        assert_eq!(
            (same.shown("a/app"), same.shown("b/app")),
            ("a/app", "b/app")
        );
        assert_eq!(one.shown("cli/cli"), "cli/cli", "another org's repo");
        // No row: nothing to say; a name without an org stays whole.
        assert_eq!(repos(&[]).widest(), 0);
        assert_eq!(repos(&["bare", "org/app"]).shown("org/app"), "org/app");
    }

    /// The search before it was fast, over the texts: a repo is clear when
    /// no other repo has its two ends.
    fn slow_cuts(texts: &[String], w: usize, ell: &str) -> Vec<String> {
        // Only its own repo of the rows has a text's two ends.
        let clear = |i: usize, cut: &str| {
            let Some((head, tail)) = cut.split_once(ell) else {
                return false;
            };
            let mut all = texts.iter().enumerate();
            all.all(|(k, t)| k == i || !has_ends(t, head, tail))
        };
        let mut out: Vec<String> = texts.iter().map(|t| cut(t, w, ell)).collect();
        // Repos with no clear text, by the text they share.
        let mut alike: HashMap<String, Vec<usize>> = HashMap::new();
        for i in 0..texts.len() {
            if width(&texts[i]) <= w || clear(i, &out[i]) {
                continue;
            }
            let apart = others(w, width(ell))
                .filter_map(|at| at.cut(&texts[i], w, ell))
                .find(|cut| clear(i, cut));
            match apart {
                Some(cut) => out[i] = cut,
                None => alike.entry(out[i].clone()).or_default().push(i),
            }
        }
        // No place is clear for them: the one that tells the most apart.
        for group in alike.into_values().filter(|g| g.len() > 1) {
            let mut most = 1;
            for at in others(w, width(ell)) {
                let cuts: Option<Vec<String>> =
                    group.iter().map(|&i| at.cut(&texts[i], w, ell)).collect();
                let Some(cuts) = cuts else { continue };
                let apart = cuts.iter().collect::<HashSet<_>>().len();
                if apart > most {
                    most = apart;
                    for (&i, cut) in group.iter().zip(cuts) {
                        out[i] = cut;
                    }
                }
            }
        }
        out
    }

    /// `shown` (`org/repo`, or a repo alone) or its name starts with `head`
    /// and ends with `tail`.
    fn has_ends(shown: &str, head: &str, tail: &str) -> bool {
        let has = |s: &str| {
            s.len() >= head.len() + tail.len() && s.starts_with(head) && s.ends_with(tail)
        };
        has(shown) || shown.split_once('/').is_some_and(|(_, name)| has(name))
    }

    /// `shown` in `w` cells. `org/repo` is `o~/repo`, then `~repo`, then the
    /// repo with both ends: a text without the org always has the mark. A
    /// repo of the one org is cut at its end.
    fn cut(shown: &str, w: usize, ell: &str) -> String {
        let Some((org, name)) = shown.split_once('/') else {
            return fit_at(shown, w, w, ell);
        };
        let mark = width(ell);
        let spare = w.checked_sub(width(name) + mark);
        match spare {
            Some(0) => format!("{ell}{name}"),
            Some(room) => format!("{}{ell}/{name}", prefix(org, room - 1).0),
            None => cut_at(name, w.saturating_sub(mark).div_ceil(2), w, ell),
        }
    }

    /// Another place for a cut.
    #[derive(Debug, Clone, Copy)]
    enum At {
        /// In the org, after this many of its cells.
        Org(usize),
        /// In the name, after this many cells of it, with no org.
        Name(usize),
        /// In `org/repo`, after this many cells.
        Whole(usize),
    }

    impl At {
        fn cut(self, shown: &str, w: usize, ell: &str) -> Option<String> {
            match (self, shown.split_once('/')) {
                (At::Org(head), Some((org, name))) => {
                    let room = w.checked_sub(width(name) + "/".len())?;
                    let fits = head + width(ell) <= room;
                    fits.then(|| format!("{}/{name}", fit_at(org, head, room, ell)))
                }
                (At::Org(_), None) => None,
                (At::Name(head), Some((_, name))) if width(name) >= w => {
                    Some(cut_at(name, head, w, ell))
                }
                (At::Name(_), Some(_)) => None,
                (At::Name(head) | At::Whole(head), _) => Some(fit_at(shown, head, w, ell)),
            }
        }
    }

    /// The places to try for a text that two repos have: in the org from its
    /// end, then in the name from its middle out, then anywhere.
    fn others(w: usize, mark: usize) -> impl Iterator<Item = At> {
        let room = w.saturating_sub(mark);
        let middle = room / 2;
        let out = move || {
            (0..=room)
                .flat_map(move |d| [middle.checked_add(d), middle.checked_sub(d)])
                .flatten()
                .filter(move |h| *h <= room)
        };
        (0..room)
            .rev()
            .map(At::Org)
            .chain(out().map(At::Name))
            .chain(out().map(At::Whole))
    }

    /// The fast search finds what the slow one finds.
    #[test]
    fn the_search_by_hashes_finds_the_same_cuts() {
        // A few letters, so ends are often alike.
        let mut seed = 7u64;
        let mut next = move |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % n
        };
        for round in 0..400 {
            let orgs = 1 + next(4);
            let mut names: Vec<String> = Vec::new();
            for _ in 0..2 + next(14) {
                let mut word = |most: u64| -> String {
                    let len = 1 + next(most);
                    (0..len)
                        .map(|_| ["a", "b", "ab-", "-service"][next(4) as usize])
                        .collect()
                };
                let (name, org) = (word(6), word(3));
                let org = if next(3) == 0 {
                    org
                } else {
                    format!("org-{}", next(orgs))
                };
                let full = format!("{org}/{name}");
                if !names.contains(&full) {
                    names.push(full);
                }
            }
            let r = Repos::of(names.iter().map(String::as_str));
            let texts: Vec<String> = r.all.iter().map(|f| clean(r.shown(f))).collect();
            for w in 1..30 {
                let slow = slow_cuts(&texts, w, "~");
                for (i, text) in texts.iter().enumerate() {
                    let want = if width(text) <= w { text } else { &slow[i] };
                    assert_eq!(&r.name(&names[i], w, "~"), want, "{round}: {w}: {texts:?}");
                }
            }
        }
    }

    /// The org is cut first, then the name's middle.
    #[test]
    fn a_long_name_keeps_both_ends_and_its_number() {
        let two = repos(&["ochre-labs/infra-terraform-modules", "cli/cli"]);
        let cell = |w| two.cell("ochre-labs/infra-terraform-modules", w, "~");
        assert_eq!(cell(33), "ochre-la~/infra-terraform-modules");
        assert_eq!(cell(26), "o~/infra-terraform-modules");
        assert_eq!(cell(25), "~/infra-terraform-modules");
        // The org is gone: the mark says so, also at the name's own width.
        assert_eq!(cell(24), "~infra-terraform-modules");
        assert_eq!(cell(23), "infra-terra~orm-modules");
        let cut = two.cell("ochre-labs/infra-terraform-modules", 16, "~");
        assert_eq!(width(&cut), 16);
        assert!(
            cut.starts_with("inf") && cut.trim_end().ends_with("les"),
            "{cut}"
        );
        let cut = two.numbered("ochre-labs/infra-terraform-modules", 4812, 16, "~");
        assert_eq!(width(&cut), 16);
        assert!(cut.ends_with("#4812"), "{cut}");
        assert_eq!(two.numbered("cli/cli", 7, 12, "~"), "cli/cli#7");
        assert_eq!(two.numbered("cli/cli", 7, usize::MAX, "~"), "cli/cli#7");
    }

    /// Two repos are never cut to one text where a cut tells them apart.
    #[test]
    fn two_repos_are_not_cut_to_the_same_text() {
        // The review's: the middle cut gave both `org/a~teway`.
        let names = ["org/api-gateway", "org/app-gateway", "cli/cli"];
        let r = repos(&names);
        for w in 9..15 {
            let cuts: HashSet<String> = names.iter().map(|n| r.cell(n, w, "~")).collect();
            assert_eq!(cuts.len(), 3, "{w}: {cuts:?}");
            assert!(cuts.iter().all(|c| width(c) == w), "{w}: {cuts:?}");
        }
        // One name in two orgs: the org's end tells them apart.
        let names = ["ochre-labs-eu/web-app", "ochre-labs-us/web-app", "cli/cli"];
        let r = repos(&names);
        for w in 11..21 {
            let (a, b) = (r.cell(names[0], w, "~"), r.cell(names[1], w, "~"));
            assert_ne!(a, b, "{w}");
            assert!(a.trim_end().ends_with("/web-app"), "{w}: {a}");
        }
        // Four names that differ in two places: no text has the ends of
        // another repo, where one cut can hold both places; else the most
        // of them read apart.
        let four = [
            "acme/platform-eu-customer-v1-service",
            "acme/platform-eu-customer-v2-service",
            "acme/platform-us-customer-v1-service",
            "acme/platform-us-customer-v2-service",
        ];
        for other in ["beta/cli", "acme/cli"] {
            let r = repos(&[&four[..], &[other]].concat());
            for w in 11..30 {
                let cuts: Vec<String> = four.iter().map(|n| r.cell(n, w, "~")).collect();
                let apart: HashSet<&String> = cuts.iter().collect();
                assert!(apart.len() >= if w < 20 { 2 } else { 4 }, "{w}: {cuts:?}");
                for cut in cuts.iter().filter(|_| w >= 20) {
                    let (head, tail) = cut.trim_end().split_once('~').expect("cut");
                    let fits = |n: &&&str| {
                        let name = &n["acme/".len()..];
                        [**n, name]
                            .iter()
                            .any(|s| s.starts_with(head) && s.ends_with(tail))
                    };
                    assert_eq!(four.iter().filter(fits).count(), 1, "{w}: {cut}");
                }
            }
        }
        // Only the letters in the middle differ.
        let names = [
            "o/the-service-a-for-production",
            "o/the-service-b-for-production",
        ];
        let r = repos(&names);
        for w in 16..28 {
            assert_ne!(r.cell(names[0], w, "~"), r.cell(names[1], w, "~"), "{w}");
        }
    }

    /// An author's cells are its cell's, whatever its letters: the cell
    /// is whole in them, and cut in one less.
    #[test]
    fn an_authors_width_is_its_cells() {
        for login in [
            None,
            Some("ana"),
            Some("山田"),
            Some("e\u{301}\u{7}x"),
            Some(""),
        ] {
            for kind in AuthorKind::ALL.iter().copied() {
                for me in [None, Some("ANA")] {
                    let t = crate::Theme::new(ngt_core::config::IconSet::Unicode, true);
                    let cell = |w| {
                        let spans = author_cell(login, kind, me, w, &t);
                        spans.map(|s| s.content.into_owned()).concat()
                    };
                    let w = author_width(login, kind, me);
                    let (whole, wide) = (cell(w), cell(w + 3));
                    assert_eq!(width(&whole), w, "{login:?} {kind:?} {me:?}");
                    assert_eq!(wide.trim_end(), whole.trim_end());
                    assert_eq!(wide, format!("{whole}   "));
                }
            }
        }
    }

    /// Wide and combining characters count as the screen draws them.
    #[test]
    fn cells_are_what_the_screen_draws() {
        for (s, w) in [
            ("plain-name", 10),
            ("日本語", 6),
            ("e\u{301}te\u{301}", 3),
            ("👋🏽", 2),
            ("", 0),
        ] {
            assert_eq!(cells(s), w, "{s:?}");
            assert_eq!(cells(s), width(&clean(s)), "{s:?}");
        }
    }

    fn grid(total: usize) -> Grid<3> {
        fit(
            total,
            total,
            4,
            [
                Col::new(14, 6, 24).good(),
                Col::new(30, 4, 28).shrinks(10).least(),
                Col::new(9, 3, 9).shrinks(3),
            ],
        )
    }

    /// The extra column drops, then the others shrink, then they drop:
    /// the title keeps `TITLE_GOOD`, then `TITLE_MIN`, and the row is
    /// never wider than its room.
    #[test]
    fn columns_give_way_in_order_and_the_title_keeps_its_least() {
        assert_eq!(
            grid(120),
            Grid {
                title: 59,
                cols: [16, 30, 11]
            }
        );
        assert_eq!(
            grid(101),
            Grid {
                title: 40,
                cols: [16, 30, 11]
            }
        );
        assert_eq!(
            grid(100),
            Grid {
                title: 55,
                cols: [0, 30, 11]
            }
        );
        assert_eq!(
            grid(80),
            Grid {
                title: 40,
                cols: [0, 25, 11]
            },
            "shrinks"
        );
        assert_eq!(
            grid(52),
            Grid {
                title: 31,
                cols: [0, 12, 5]
            }
        );
        assert_eq!(
            grid(40),
            Grid {
                title: 31,
                cols: [0, 0, 5]
            },
            "drops"
        );
        for total in 0..300 {
            let g = grid(total);
            let used = 4 + g.title + g.cols.iter().sum::<usize>();
            assert!(used <= total.max(4 + g.cols[2]), "{total}: {g:?}");
            if total >= 33 {
                assert!(g.title >= TITLE_MIN, "{total}: {g:?}");
            }
        }
    }

    /// Columns wider than the row by themselves give all they can, before
    /// one drops.
    #[test]
    fn columns_wider_than_the_row_shrink_before_one_drops() {
        let g = fit(
            80,
            80,
            8,
            [
                Col::fixed(10).least(),
                Col::new(28, 2, 32).shrinks(16),
                Col::new(43, 14, 80).shrinks(16).last(),
            ],
        );
        assert_eq!(
            g,
            Grid {
                title: 24,
                cols: [12, 18, 18]
            }
        );
        let g = fit(80, 80, 8, [Col::new(100, 4, 200).shrinks(16)]);
        assert_eq!(g.title, TITLE_GOOD, "no more than it takes");
    }

    /// A longer value widens its column up to its cap; a value in no row
    /// shows no column.
    #[test]
    fn a_column_takes_its_longest_value() {
        let of = |w| fit(120, 120, 2, [Col::new(w, 4, 20)]).cols[0];
        assert_eq!((of(0), of(1), of(4), of(9), of(50)), (0, 6, 6, 11, 22));
        // From `ROOMY` the cells over the title's cap go to a cut column.
        let roomy = fit(200, 200, 2, [Col::new(50, 4, 20)]);
        assert_eq!(roomy.cols[0], 52);
        assert_eq!(roomy.title, super::super::landed::TITLE_CAP);
    }

    #[test]
    fn a_size_column_takes_its_widest_counts() {
        let size = |a, d| Size {
            additions: a,
            deletions: d,
            changed_files: 1,
        };
        let mut s = Sizes::default();
        assert_eq!(s.width(), 4, "its head");
        s.add(size(7, 3));
        s.add(size(1_200, 40));
        assert_eq!(s.width(), "+1.2k −40".chars().count());
        let t = Theme::new(ngt_core::config::IconSet::Unicode, false);
        let text =
            |v: Vec<Span<'static>>| -> String { v.iter().map(|s| s.content.as_ref()).collect() };
        assert_eq!(text(s.spans(Some(size(7, 3)), false, &t)), "   +7  −3");
        assert_eq!(text(s.spans(None, false, &t)), "        ?");
    }
}
