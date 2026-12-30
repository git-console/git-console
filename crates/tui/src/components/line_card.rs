//! The card under a line of the diff (NEX-234 part 2): the merged PR the
//! line came with, its threads on the file, and the commit, its release
//! and the commit the blame is of. Founder, 2026-11-24 (mockup
//! `launch-ux.html`, 5 A): a card, any key closes it.
//!
//! It words what `gic_core::xray::line` read. What is not read says so,
//! and what was read at another time than the blame says its own age.

use std::sync::Arc;

use gic_core::landed::{Placement, Release, RevertLink};
use gic_core::session::Command;
use gic_core::web::Page;
use gic_core::xray::line::{Ask, Blamed, CommitPr, Linked, Origin, Part, Stands, StandsOf, short};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::Ctx;
use super::status::{Wait, count};
use super::text::{author, clean, fit, line_width, prefix, width, wrap_line};
use crate::action::{Action, Goal};
use crate::format::ago;
use crate::subject::{PrAt, Subject};
use crate::theme::Theme;

pub const TITLE: &str = "why this line";
/// The card's widest, as the mockup draws it.
const MAX_WIDTH: usize = 93;
/// Below this many cells it starts at the diff's left edge.
const MIN_WIDTH: usize = 60;
/// The rows it can take: the diff scrolls to make room for them.
pub const ROWS: usize = 14;
/// Threads it names; the PR has the rest.
const THREADS: usize = 3;
/// PRs it names when several hold the commit; go to lists the rest.
const PRS: usize = 5;
/// Rows of one failure's words.
const FAILED_ROWS: usize = 2;

/// Which line the card is under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// A row of the diff.
    Row(usize),
    /// Line `.1` (new side) of the lines shown in gap `.0`.
    Ctx(usize, u32),
}

/// What the card says.
#[derive(Debug)]
enum What {
    /// The PR adds the line: its base has none to blame.
    Added,
    /// Asked; what was read so far.
    Asked(Box<Ask>, Option<Arc<Origin>>),
}

#[derive(Debug)]
pub struct Card {
    pub at: At,
    repo: String,
    /// The diff renames the file: its old path is not the one on screen.
    renamed: bool,
    what: What,
    wait: Wait,
}

/// A part of a row: text and its tone. Host text is cleaned.
type Words = (String, Style);

impl Card {
    /// The card of a line the PR adds.
    pub fn added(at: At, repo: &str) -> Self {
        Self {
            at,
            repo: repo.to_owned(),
            renamed: false,
            what: What::Added,
            wait: Wait::default(),
        }
    }

    /// The card of a line of the base, and the read it waits for.
    pub fn ask(at: At, repo: &str, renamed: bool, ask: Ask) -> (Self, Command) {
        let card = Self {
            at,
            repo: repo.to_owned(),
            renamed,
            what: What::Asked(Box::new(ask.clone()), None),
            wait: Wait::default(),
        };
        (card, Command::LineOrigin(Box::new(ask)))
    }

    /// Take an answer, if it is for this line.
    pub fn take(&mut self, origin: &Arc<Origin>) {
        if let What::Asked(ask, read) = &mut self.what
            && **ask == origin.ask
        {
            *read = Some(Arc::clone(origin));
        }
    }

    fn origin(&self) -> Option<&Origin> {
        match &self.what {
            What::Asked(_, Some(o)) => Some(o),
            _ => None,
        }
    }

    /// A part of it is still read.
    pub fn reading(&self) -> bool {
        match &self.what {
            What::Added => false,
            What::Asked(_, o) => o.as_ref().is_none_or(|o| o.reading()),
        }
    }

    /// The read the card waits for, again.
    pub fn read_again(&self) -> Option<Command> {
        match &self.what {
            What::Asked(ask, _) if self.reading() => Some(Command::LineOrigin(ask.clone())),
            _ => None,
        }
    }

    pub fn next_frame_ms(&self, now_ms: i64) -> Option<i64> {
        self.reading()
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten()
    }

    /// The PR `enter` opens.
    pub fn pr(&self) -> Option<&CommitPr> {
        self.origin()?.pr()
    }

    /// What Enter does.
    pub fn open(&self) -> Option<Action> {
        Some(PrAt::Number(&self.repo, self.pr()?.number).open(Goal::Pr))
    }

    /// The page `o` opens and `y` copies: the PR, else the commit.
    pub fn page(&self) -> Option<Page> {
        let repo = self.repo.clone();
        match self.pr() {
            Some(pr) => Some(Page::Pr {
                repo,
                number: pr.number,
                files: false,
            }),
            None => Some(Page::Commit {
                repo,
                oid: self.origin()?.commit()?.oid.clone(),
            }),
        }
    }

    /// What `.` leads from. `path`: the diff's file.
    pub fn subject<'a>(&'a self, path: Option<(&'a str, &'a str)>) -> Subject<'a> {
        let pr = self.pr();
        Subject {
            pr: pr.map(|p| PrAt::Number(&self.repo, p.number)),
            author: pr.and_then(|p| p.author.as_deref()),
            holds: (self.origin()).map(|o| (self.repo.as_str(), o.merged(), pr.map(|p| p.number))),
            path,
            ..Subject::default()
        }
    }

    /// The card's frame in an area `cols` wide, its left edge under the
    /// code (`indent`), and its width.
    fn place(cols: usize, indent: usize) -> (usize, usize) {
        let left = if cols >= indent + MIN_WIDTH {
            indent
        } else {
            0
        };
        (left, (cols - left).min(MAX_WIDTH))
    }

    /// The rows of the card in an area `cols` wide, with its border.
    pub fn lines(&self, cols: usize, indent: usize, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let (_, wide) = Self::place(cols, indent);
        // Inside the border, after a space on each side.
        self.rows(wide.saturating_sub(4), ctx)
    }

    /// Draw `rows` (from `lines`) in `area`, which is as high as the card.
    pub fn render(
        rows: Vec<Line<'static>>,
        frame: &mut Frame,
        area: Rect,
        indent: usize,
        t: &Theme,
    ) {
        let (left, wide) = Self::place(usize::from(area.width), indent);
        let cells = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
        let rect = Rect {
            x: area.x + cells(left),
            width: cells(wide),
            ..area
        };
        frame.render_widget(Clear, rect);
        let rows: Vec<Line> = rows
            .into_iter()
            .map(|mut l| {
                l.spans.insert(0, Span::raw(" "));
                l
            })
            .collect();
        frame.render_widget(Paragraph::new(rows).block(t.block(TITLE)), rect);
    }

    fn rows(&self, room: usize, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out = Vec::new();
        match &self.what {
            What::Added => out.extend(packed(
                &[
                    ("this PR adds the line".into(), t.body),
                    ("its base has no line to blame".into(), t.muted),
                ],
                room,
                t,
            )),
            What::Asked(_, None) => out.push(self.waiting("the merge base", room, ctx)),
            What::Asked(_, Some(o)) => self.origin_rows(o, room, ctx, &mut out),
        }
        out.push(self.keys(room, t));
        out
    }

    /// A part still on its way, as every view says it: blank for 300 ms.
    fn waiting(&self, what: &str, room: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let ell = ctx.theme.icons.ellipsis;
        let label = super::form::waiting_part(&self.wait, what, ctx);
        Line::styled(short_of(label.trim_start(), room, ell), ctx.theme.muted)
    }

    fn origin_rows(&self, o: &Origin, room: usize, ctx: &Ctx<'_>, out: &mut Vec<Line<'static>>) {
        let t = ctx.theme;
        let wait = |what: &str| self.waiting(what, room, ctx);
        let base = match &o.base {
            Part::Wait => return out.push(wait("the merge base")),
            Part::Failed(why) => {
                let what = "the merge base was not read";
                return out.extend(failed(what, why, room, t));
            }
            Part::Known(base, _) => short(base).to_owned(),
        };
        let (commit, blame_at) = match &o.blamed {
            Part::Wait => return out.push(wait(&format!("the blame at {base}"))),
            Part::Failed(why) => {
                let what = format!("the blame at {base} was not read");
                return out.extend(failed(&what, why, room, t));
            }
            Part::Known(Blamed::NoBlame, at) => {
                let path = clean(&o.ask.path);
                out.extend(packed(
                    &[
                        (format!("GitHub gives no blame at {base} for"), t.body),
                        (path, t.body),
                        (
                            "not known why: a binary file, a submodule, or not there".into(),
                            t.muted,
                        ),
                        (format!("read {}", ago(ctx.now_ms, *at)), t.muted),
                    ],
                    room,
                    t,
                ));
                return;
            }
            Part::Known(Blamed::NotCovered, at) => {
                out.extend(packed(
                    &[
                        (
                            format!("GitHub's blame at {base} has no line {}", o.ask.line),
                            t.body,
                        ),
                        ("not known".into(), t.muted),
                        (format!("read {}", ago(ctx.now_ms, *at)), t.muted),
                    ],
                    room,
                    t,
                ));
                return;
            }
            Part::Known(Blamed::Commit(c), at) => (c, *at),
        };
        let read = ago(ctx.now_ms, blame_at);
        // A fact read at another time than the blame says when.
        let aged = |what: &str, at: i64| {
            let own = ago(ctx.now_ms, at);
            (own != read).then(|| (format!("{what} read {own}"), t.muted))
        };
        let oid = short(&commit.oid).to_owned();
        match &o.prs {
            Part::Wait => out.push(wait(&format!("the PR of {oid}"))),
            Part::Failed(why) => {
                let what = format!("the PR of {oid} was not read");
                out.extend(failed(&what, why, room, t));
                out.extend(linked_rows(o, room, ctx));
            }
            Part::Known(prs, at) => {
                out.extend(pr_rows(o, prs.more, aged("PR", *at), &oid, room, ctx));
            }
        }
        // Without its one PR, the commit speaks for itself.
        if o.pr().is_none() && !matches!(o.prs, Part::Wait) {
            // It can be a git name, who the viewer never is.
            let who = author(
                commit.author.as_deref(),
                gic_proto::AuthorKind::Unknown,
                None,
            );
            let headline = clean(&commit.headline);
            let meta = format!(
                "by {who}, committed {}",
                ago(ctx.now_ms, commit.committed_at_ms)
            );
            out.extend(titled(None, &headline, vec![(meta, t.muted)], room, t));
        }
        let mut facts: Vec<Words> = vec![(oid, t.muted)];
        // While a read can still name it, no word: not "not known".
        match &o.stands {
            Some((of, stands)) => {
                facts.extend(stands_words(*of, stands, t));
                facts.extend(stands.releases_at_ms.and_then(|at| aged("releases", at)));
            }
            None if o.reading() => {}
            None => facts.push(("release not known".into(), t.muted)),
        }
        facts.push((format!("blame at {base} (this PR's merge base)"), t.muted));
        facts.push((format!("read {read}"), t.muted));
        out.extend(packed(&facts, room, t));
        let Some(pr) = o.pr() else {
            return;
        };
        match &o.threads {
            Part::Wait => out.push(wait(&format!("the threads of #{}", pr.number))),
            Part::Failed(why) => {
                let what = format!("the threads of #{} were not read", pr.number);
                out.extend(failed(&what, why, room, t));
            }
            Part::Known(threads, at) => {
                let path = (o.ask.path.as_str(), self.renamed);
                thread_rows(threads, pr, path, aged("threads", *at), room, ctx, out);
            }
        }
    }

    /// The card's keys, as the mockup has them: those that act.
    fn keys(&self, room: usize, t: &Theme) -> Line<'static> {
        let mut keys: Vec<(&str, &str)> = Vec::new();
        if self.pr().is_some() {
            keys.push(("enter", "open the PR"));
        }
        if self.page().is_some() {
            keys.push(("y", "copy"));
        }
        if self.origin().is_some_and(|o| !o.merged().is_empty()) {
            keys.push((".", "go to"));
        }
        keys.push(("esc", "close"));
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut used = 0;
        for (key, does) in keys.into_iter().rev() {
            // `esc close` stays; the others give way from the left.
            let cells = width(key) + 1 + width(does) + if used == 0 { 0 } else { 3 };
            if used > 0 && used + cells > room {
                break;
            }
            let mut part = vec![
                Span::styled(key.to_owned(), t.key),
                Span::styled(format!(" {does}"), t.muted),
            ];
            if used > 0 {
                part.push(Span::raw("   "));
            }
            part.append(&mut spans);
            spans = part;
            used += cells;
        }
        Line::from(spans)
    }
}

/// `s` in at most `room` cells, not padded.
fn short_of(s: &str, room: usize, ellipsis: &str) -> String {
    if prefix(s, room).0.len() == s.len() {
        s.to_owned()
    } else {
        fit(s, room, ellipsis)
    }
}

/// Parts joined by ` · `, broken between parts; a part wider than a row
/// is cut.
fn packed(parts: &[Words], room: usize, t: &Theme) -> Vec<Line<'static>> {
    let mut rows: Vec<Line<'static>> = Vec::new();
    for (text, style) in parts {
        let text = short_of(text, room, t.icons.ellipsis);
        let fits = rows
            .last()
            .is_some_and(|l| line_width(l) + 3 + width(&text) <= room);
        match rows.last_mut().filter(|_| fits) {
            Some(row) => row
                .spans
                .extend([Span::styled(" · ", t.faint), Span::styled(text, *style)]),
            None => rows.push(Line::from(Span::styled(text, *style))),
        }
    }
    rows
}

/// A title after its number, then `meta`: on the title's row when they
/// fit, else under it. The title gives way, its number does not.
fn titled(
    number: Option<u64>,
    title: &str,
    meta: Vec<Words>,
    room: usize,
    t: &Theme,
) -> Vec<Line<'static>> {
    let lead = number.map_or(String::new(), |n| format!("#{n} "));
    let text = short_of(title, room.saturating_sub(width(&lead)), t.icons.ellipsis);
    let mut first = Line::from(vec![Span::styled(lead, t.body), Span::styled(text, t.body)]);
    let mut rows = packed(&meta, room, t);
    if rows.len() == 1 && line_width(&first) + 3 + line_width(&rows[0]) <= room {
        first.spans.push(Span::styled(" · ", t.faint));
        first.spans.append(&mut rows.remove(0).spans);
    }
    rows.insert(0, first);
    rows
}

/// `what: why`, the host's words cleaned, in at most `FAILED_ROWS`.
fn failed(what: &str, why: &str, room: usize, t: &Theme) -> Vec<Line<'static>> {
    let line = Line::styled(format!("{what}: {}", clean(why)), t.warn);
    let mut rows = wrap_line(&line, room);
    if rows.len() > FAILED_ROWS {
        rows.truncate(FAILED_ROWS);
        if let Some(last) = rows.last_mut() {
            let text: String = last.spans.iter().map(|s| s.content.as_ref()).collect();
            let cut = prefix(&text, room.saturating_sub(1)).0.to_owned();
            *last = Line::styled(format!("{cut}{}", t.icons.ellipsis), t.warn);
        }
    }
    rows
}

fn pr_rows(
    o: &Origin,
    more: bool,
    age: Option<Words>,
    oid: &str,
    room: usize,
    ctx: &Ctx<'_>,
) -> Vec<Line<'static>> {
    let t = ctx.theme;
    if let Some(pr) = o.pr() {
        let who = author(pr.author.as_deref(), pr.author_kind, ctx.me);
        let merged = match pr.merged_at_ms {
            Some(at) => format!("merged {}", ago(ctx.now_ms, at)),
            None => "merged".into(),
        };
        let mut meta = vec![(format!("by {who}"), t.muted), (merged, t.muted)];
        meta.extend(age);
        let title = pr.title.as_deref().map_or("title not known".into(), clean);
        return titled(Some(pr.number), &title, meta, room, t);
    }
    let names = |prs: &[CommitPr]| {
        let mut words: Vec<String> = prs
            .iter()
            .take(PRS)
            .map(|p| format!("#{}", p.number))
            .collect();
        if prs.len() > PRS {
            words.push(format!("{} more", prs.len() - PRS));
        }
        if more {
            words.push("GitHub has more than it listed".into());
        }
        words.join(", ")
    };
    let all = o.prs.known().map_or(&[][..], |p| &p.prs);
    let mut parts: Vec<Words> = match (o.merged(), all) {
        ([], []) if more => vec![(
            format!("the PR of {oid} is not known: GitHub listed none of this repo"),
            t.body,
        )],
        // Not "pushed directly": GitHub links no PR to some commits that
        // came in one (cli/cli `5bc6d22`, 2019).
        ([], []) => vec![(format!("GitHub links no PR to {oid}"), t.body)],
        ([], open) => vec![
            (format!("no merged PR holds {oid}"), t.body),
            (format!("not merged: {}", names(open)), t.muted),
        ],
        (merged, _) => vec![
            (
                format!(
                    "{} {oid}: {}",
                    count(merged.len() as u64, "merged PR holds", "merged PRs hold"),
                    names(merged)
                ),
                t.body,
            ),
            ("GitHub does not say which wrote the line".into(), t.muted),
        ],
    };
    parts.extend(age);
    packed(&parts, room, t)
}

/// What gic's landed history links, when GitHub's answer was not read: it
/// is one choice, so never the PR of the line.
fn linked_rows(o: &Origin, room: usize, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
    let t = ctx.theme;
    let Some((linked, at)) = &o.linked else {
        return Vec::new();
    };
    let says = match linked {
        Linked::Pr { number, title } => {
            let title = title
                .as_deref()
                .map_or(String::new(), |t| format!(" {}", clean(t)));
            format!("gic's landed history links #{number}{title}")
        }
        Linked::None => "gic's landed history links no PR".into(),
    };
    packed(
        &[
            (says, t.body),
            ("it can miss some".into(), t.muted),
            (format!("read {}", ago(ctx.now_ms, *at)), t.muted),
        ],
        room,
        t,
    )
}

/// Where the commit stands, or its PR, as every view says it (#662).
fn stands_words(of: StandsOf, s: &Stands, t: &Theme) -> Vec<Words> {
    let by = super::landed::revert_words("reverted by", &s.reverted_by);
    let mut facts = super::landed::placement_facts(&s.placement, by, &t.icons, |p| match p {
        Placement::Release(Release::NotYet) => "in no release yet".into(),
        Placement::Release(Release::NoReleases) => "the repo has no release".into(),
        Placement::Release(Release::Unknown) => "release not known".into(),
        Placement::RevertNotKnown => "release not known: a later commit may revert it".into(),
        Placement::Release(Release::Tag { .. }) => {
            format!("in {}", super::landed::placement_text(p, 40, &t.icons))
        }
        p => super::landed::placement_text(p, 40, &t.icons),
    });
    // The repo's fact is no PR's.
    if let (StandsOf::Pr(n), Some(first)) = (of, facts.first_mut())
        && s.placement != Placement::Release(Release::NoReleases)
    {
        *first = format!("#{n} {first}");
    }
    let reverted = matches!(s.reverted_by, RevertLink::Commit { .. });
    let tone = if reverted { t.warn } else { t.muted };
    facts.into_iter().map(|f| (f, tone)).collect()
}

fn thread_rows(
    threads: &gic_core::xray::line::Threads,
    pr: &CommitPr,
    (path, renamed): (&str, bool),
    age: Option<Words>,
    room: usize,
    ctx: &Ctx<'_>,
    out: &mut Vec<Line<'static>>,
) {
    let t = ctx.theme;
    let cut = u64::try_from(threads.read).is_ok_and(|n| n < threads.total);
    let of = || {
        format!(
            "the first {} of {} threads read",
            threads.read, threads.total
        )
    };
    if threads.on_path.is_empty() {
        let mut parts = vec![(
            format!("no thread on {} in #{}", clean(path), pr.number),
            t.muted,
        )];
        if cut {
            parts.push((of(), t.warn));
        }
        parts.extend(age);
        out.extend(packed(&parts, room, t));
        return;
    }
    // By path: in that PR the file can have had another name.
    let n = count(threads.on_path.len() as u64, "thread", "threads");
    let n = if renamed {
        format!("{n} under {}", clean(path))
    } else {
        format!("{n} under this path")
    };
    for (i, th) in threads.on_path.iter().take(THREADS).enumerate() {
        let who = author(th.author.as_deref(), th.author_kind, ctx.me);
        let state = if th.resolved { "resolved" } else { "open" };
        // Who wrote it takes at most half a row, the words the rest.
        let meta = short_of(&format!("  {who}, {state}"), room / 2, t.icons.ellipsis);
        let text = match (&th.text, th.hidden) {
            (_, true) => "hidden on GitHub".to_owned(),
            (Some(text), _) => format!("\"{}\"", clean(text)),
            (None, _) => "no text to show".to_owned(),
        };
        let mut spans = Vec::new();
        if i == 0 {
            // Beside the count when the words fit there whole, else under.
            let beside = width(&n) + 2 + width(&text) + width(&meta) <= room;
            let lead = if beside { format!("{n}: ") } else { n.clone() };
            let lead = Span::styled(short_of(&lead, room, t.icons.ellipsis), t.notable);
            if beside {
                spans.push(lead);
            } else {
                out.push(Line::from(lead));
            }
        }
        let left = room.saturating_sub(width(&meta));
        let text = match text.strip_suffix('"') {
            Some(body) if width(&text) > left => format!(
                "{}\"",
                short_of(body, left.saturating_sub(1), t.icons.ellipsis)
            ),
            _ => short_of(&text, left, t.icons.ellipsis),
        };
        let state = if th.resolved { t.muted } else { t.notable };
        spans.extend([Span::styled(text, t.body), Span::styled(meta, state)]);
        out.push(Line::from(spans));
    }
    let mut parts = Vec::new();
    if threads.on_path.len() > THREADS {
        let more = threads.on_path.len() - THREADS;
        parts.push((format!("and {more} more in #{}", pr.number), t.muted));
    }
    if cut {
        parts.push((of(), t.warn));
    }
    parts.extend(age);
    out.extend(packed(&parts, room, t));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_core::config::IconSet;
    use gic_core::xray::line::{BlameCommit, CommitPrs, Thread, Threads};
    use gic_proto::{AuthorKind, Host, PrId};

    /// Host text is cleaned in the rows themselves (a screen test cannot
    /// see it: ratatui drops controls), and no row is wider than its room
    /// at any width.
    #[test]
    fn the_rows_hold_clean_text_and_fit() {
        let bad = "x\u{1b}]0;t\u{7}\u{202e}\u{200b}日本\u{ff9e}語 ";
        // Cut, and not cut.
        rows_hold_clean_text(&bad.repeat(9));
        rows_hold_clean_text(bad);
    }

    fn rows_hold_clean_text(bad: &str) {
        let bad = bad.to_owned();
        let ask = Ask {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 2,
            },
            head: "a".repeat(40),
            base: "b".repeat(40),
            path: bad.clone(),
            line: 3,
        };
        let pr = |number| CommitPr {
            number,
            title: Some(bad.clone()),
            author: Some(bad.clone()),
            author_kind: AuthorKind::Unknown,
            merged: true,
            merged_at_ms: Some(5),
            merge_oid: None,
        };
        let th = Thread {
            author: Some(bad.clone()),
            author_kind: AuthorKind::User,
            text: Some(bad.clone()),
            hidden: false,
            resolved: false,
        };
        let commit = BlameCommit {
            oid: "c".repeat(40),
            headline: bad.clone(),
            author: Some(bad.clone()),
            committed_at_ms: 1,
        };
        let whole = Origin {
            base: Part::Known("d".repeat(40), 1),
            blamed: Part::Known(Blamed::Commit(commit), 1),
            prs: Part::Known(
                CommitPrs {
                    prs: vec![pr(7)],
                    more: false,
                },
                1,
            ),
            threads: Part::Known(
                Threads {
                    on_path: vec![th.clone(), th],
                    read: 1,
                    total: 9,
                },
                1,
            ),
            stands: Some((
                StandsOf::Pr(7),
                Stands {
                    placement: Placement::Release(Release::Tag {
                        name: bad.clone(),
                        prerelease: true,
                    }),
                    reverted_by: RevertLink::Commit {
                        oid: "e".repeat(40),
                        pr: gic_core::landed::PrLink::Pr(9),
                    },
                    releases_at_ms: Some(1),
                },
            )),
            ..Origin::new(ask.clone())
        };
        let parts = [
            whole.clone(),
            Origin {
                prs: Part::Known(
                    CommitPrs {
                        prs: vec![pr(7), pr(8)],
                        more: true,
                    },
                    1,
                ),
                ..whole.clone()
            },
            Origin {
                prs: Part::Failed(bad.clone()),
                linked: Some((
                    Linked::Pr {
                        number: 7,
                        title: Some(bad.clone()),
                    },
                    1,
                )),
                ..whole.clone()
            },
            Origin {
                blamed: Part::Known(Blamed::NoBlame, 1),
                ..whole.clone()
            },
            Origin {
                threads: Part::Known(
                    Threads {
                        on_path: vec![],
                        read: 1,
                        total: 1,
                    },
                    1,
                ),
                ..whole
            },
        ];
        let theme = Theme::new(IconSet::Unicode, false);
        let links = crate::components::Links::default();
        let selection = std::cell::Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: 90_000,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        for o in parts {
            let (mut card, _) = Card::ask(At::Row(0), "o/r", true, ask.clone());
            card.take(&Arc::new(o));
            for cols in 0..=160 {
                let (_, wide) = Card::place(cols, 12);
                for line in card.lines(cols, 12, &ctx) {
                    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
                    let room = wide.saturating_sub(4);
                    assert!(line_width(&line) <= room.max(9), "{cols}: {text}");
                    assert!(
                        !text.contains(['\u{1b}', '\u{7}', '\u{202e}', '\u{200b}']),
                        "{text:?}"
                    );
                }
            }
        }
    }
}
