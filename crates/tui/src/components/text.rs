//! Fitting untrusted host text into cells.

use crate::theme::Theme;
use gic_core::text::{UNKNOWN_AUTHOR, same_on_every_terminal};
use gic_proto::AuthorKind;
use ratatui::buffer::CellWidth;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// The cells ratatui draws for `s` in one span (#688). ratatui draws a
/// span piece by piece (`pieces`), and it ends a row at the first piece
/// that does not fit: a text measured narrower than it is drawn loses
/// its end with no mark. So this is the sum of the pieces, never
/// `Span::width` or `Line::width`: those measure the text as a whole
/// (unicode-width), which is 0 cells for a halfwidth sound mark (U+FF9E,
/// U+FF9F; drawn 1) and 1 cell for letters that could join (Arabic
/// lam-alef; drawn 2). `clippy.toml` bans both in this crate.
pub fn width(s: &str) -> usize {
    // One cell a byte; ratatui drops control characters.
    if s.is_ascii() {
        return s.bytes().filter(|b| !b.is_ascii_control()).count();
    }
    // One cell a letter (`one_cell`).
    if s.chars().all(|c| c.is_ascii() || one_cell(c)) {
        return s.chars().filter(|c| !c.is_ascii_control()).count();
    }
    pieces(&Span::raw(s)).map(|(_, _, cells)| cells).sum()
}

/// A letter of Latin-1 and Latin Extended (U+00A0 to U+024F) but the
/// soft hyphen (#744): ratatui draws each in one cell, and none joins the
/// letter before or after it into one piece (none is a mark, a joiner or
/// a prepended sign). Text of these and ASCII needs no walk over letters
/// and marks, which took 5 times as long as ASCII for prose with some
/// accents. `latin_pieces_are_the_pieces_ratatui_draws` holds every one
/// to ratatui.
fn one_cell(c: char) -> bool {
    matches!(c, '\u{a0}'..='\u{24f}') && c != '\u{ad}'
}

/// The cells ratatui draws for `span`.
pub fn span_width(span: &Span<'_>) -> usize {
    width(&span.content)
}

/// The cells ratatui draws for `line`: it draws each span on its own.
pub fn line_width(line: &Line<'_>) -> usize {
    line.spans.iter().map(span_width).sum()
}

/// `line` filled to `cols` cells, so that its background (the cursor's,
/// a change's tint) covers the row to its end: a `Paragraph` styles only
/// the cells that hold text.
pub fn filled(mut line: Line<'static>, cols: usize) -> Line<'static> {
    let blank = cols.saturating_sub(line_width(&line));
    if blank > 0 {
        line.push_span(Span::raw(" ".repeat(blank)));
    }
    line
}

/// `mark` in the first cell of `line`, where the line leaves it blank.
/// No cell moves.
pub fn mark_lead(line: &mut Line<'static>, mark: Span<'static>) {
    let Some(first) = line.spans.iter_mut().find(|s| !s.content.is_empty()) else {
        return;
    };
    if let Some(rest) = first.content.strip_prefix(' ') {
        first.content = rest.to_owned().into();
        line.spans.insert(0, mark);
    }
}

/// The pieces ratatui draws of `span`, in order: the byte a piece starts
/// at, its text and its cells. A piece is what ratatui puts into one
/// cell (a letter with its marks) and never splits; one of 0 cells is
/// not drawn. A control character is in no piece: ratatui drops it. The
/// pieces and their cells are ratatui's own (`styled_graphemes`,
/// `CellWidth`), so code that counts by them counts what ratatui draws.
///
/// ASCII needs no walk over letters and marks: each byte is one piece of
/// one cell, and a control byte is none. Most text is ASCII, and a
/// description at its limit wrapped a third slower through the walk
/// (9.3 ms against 6.9 ms for its first frame).
pub fn pieces<'a>(span: &'a Span<'a>) -> impl Iterator<Item = (usize, &'a str, usize)> {
    let text: &'a str = span.content.as_ref();
    let ascii = text.is_ascii().then(|| {
        text.bytes()
            .enumerate()
            .filter(|(_, b)| !b.is_ascii_control())
            .map(move |(at, _)| (at, &text[at..=at], 1))
    });
    // Latin letters as ASCII: one piece of one cell each (`one_cell`).
    let latin = (ascii.is_none() && text.chars().all(|c| c.is_ascii() || one_cell(c))).then(|| {
        text.char_indices()
            .filter(|(_, c)| !c.is_ascii_control())
            .map(move |(at, c)| (at, &text[at..at + c.len_utf8()], 1))
    });
    let drawn = (ascii.is_none() && latin.is_none()).then(|| drawn_pieces(span));
    ascii
        .into_iter()
        .flatten()
        .chain(latin.into_iter().flatten())
        .chain(drawn.into_iter().flatten())
}

/// `pieces` as ratatui itself cuts and measures them, for any text.
fn drawn_pieces<'a>(span: &'a Span<'a>) -> impl Iterator<Item = (usize, &'a str, usize)> {
    let start = span.content.as_ptr() as usize;
    span.styled_graphemes(Style::new()).map(move |g| {
        let at = g.symbol.as_ptr() as usize - start;
        (at, g.symbol, usize::from(g.symbol.cell_width()))
    })
}

/// A piece wider than this (or than the row) is cut between its chars.
/// A real piece is narrower: an emoji takes 2 cells, a letter with a
/// sound mark 3, an Indic conjunct about 6.
const WIDEST_PIECE: usize = 8;

/// What a row of `room` cells is filled with, in order: the pieces of
/// `span`, as `pieces` gives them. A piece wider than `WIDEST_PIECE` or
/// than a whole row gives its chars one by one, each with the cells it
/// takes alone: ratatui does not draw a piece wider than the row at all
/// (one letter with hundreds of sound marks would hide the letter), so
/// a cut or a wrap must be able to fall inside it. The limit does not
/// follow a wide row, so `visible` and `fit` cut the same units. Every
/// loop that cuts, wraps or pads walks these, never chars.
pub fn units<'a>(span: &'a Span<'a>, room: usize) -> impl Iterator<Item = (usize, &'a str, usize)> {
    let limit = room.min(WIDEST_PIECE);
    pieces(span).flat_map(move |(at, text, cells)| {
        let whole = (cells <= limit).then_some((at, text, cells));
        let chars = (cells > limit).then(|| {
            text.char_indices().map(move |(i, c)| {
                let one = &text[i..i + c.len_utf8()];
                (at + i, one, usize::from(one.cell_width()))
            })
        });
        whole.into_iter().chain(chars.into_iter().flatten())
    })
}

/// The longest start of `s` in whole units that ratatui draws in at
/// most `room` cells, and its cells.
pub fn prefix(s: &str, room: usize) -> (&str, usize) {
    // ASCII up to the cut and one byte past it: one cell a byte, and no
    // mark after the cut that belongs to the piece before it.
    let n = s.len().min(room.saturating_add(1));
    if s.as_bytes()[..n]
        .iter()
        .all(|b| b.is_ascii() && !b.is_ascii_control())
    {
        let n = s.len().min(room);
        return (&s[..n], n);
    }
    // Latin letters as ASCII (`one_cell`).
    let drawn = |c: char| one_cell(c) || (c.is_ascii() && !c.is_ascii_control());
    if s.chars().take(room.saturating_add(1)).all(drawn) {
        let mut rest = s.chars();
        let n = rest.by_ref().take(room).count();
        return (&s[..s.len() - rest.as_str().len()], n);
    }
    let mut end = s.len();
    let mut used = 0;
    for (at, _, cells) in units(&Span::raw(s), room) {
        if used + cells > room {
            end = at;
            break;
        }
        used += cells;
    }
    fitting(&s[..end], room, |kept| {
        kept.char_indices().next_back().map(|(i, _)| &kept[..i])
    })
}

/// As `prefix`, from the end of `s`.
pub(super) fn suffix(s: &str, room: usize) -> (&str, usize) {
    let all: Vec<(usize, usize)> = units(&Span::raw(s), room)
        .map(|(at, _, cells)| (at, cells))
        .collect();
    let (mut from, mut used) = (s.len(), 0);
    for &(at, cells) in all.iter().rev() {
        if used + cells > room {
            break;
        }
        from = at;
        used += cells;
    }
    fitting(&s[from..], room, |kept| {
        let mut chars = kept.chars();
        chars.next().map(|_| chars.as_str())
    })
}

/// `kept` and the cells ratatui draws it in, once that is at most
/// `room`: the chars of a piece cut in two can take more cells together
/// than one by one, so the cut is measured as it is drawn, and `less`
/// takes a char off until it fits.
fn fitting<'a>(
    mut kept: &'a str,
    room: usize,
    less: impl Fn(&'a str) -> Option<&'a str>,
) -> (&'a str, usize) {
    loop {
        let cells = width(kept);
        if cells <= room {
            return (kept, cells);
        }
        match less(kept) {
            Some(shorter) => kept = shorter,
            None => return (kept, cells),
        }
    }
}

/// Where the first row of `s` ends when rows are `room` cells: after the
/// units that fit, and after one char when not even one unit fits, so
/// every row moves on.
fn row_end(s: &str, room: usize) -> usize {
    match prefix(s, room).0.len() {
        0 => s.chars().next().map_or(0, char::len_utf8),
        n => n,
    }
}

/// A start of `s` that has the same first row as `s`: all of it, or more
/// cells than a row and the widest piece that is kept whole.
fn start_of(s: &str, room: usize) -> &str {
    let enough = room + WIDEST_PIECE;
    let mut bytes = 4 * enough;
    loop {
        let start = &s[..s.floor_char_boundary(bytes)];
        if start.len() == s.len() || width(start) > enough {
            return start;
        }
        bytes *= 2;
    }
}

/// Host text for the screen: cleaned in core, as every front-end cleans
/// it (NEX-52), then made to take the same cells on every terminal.
pub fn clean(s: &str) -> String {
    same_on_every_terminal(&gic_core::text::clean(s))
}

/// The viewer, wherever a list or a line names them (NEX-441).
pub const YOU: &str = "you";
/// The login `you` of somebody else, which must not read as the viewer.
pub(super) const NOT_YOU: &str = "@you";

/// A bot's mark after its name, in a column (NEX-441): muted, never cut.
pub const BOT: &str = " b";

/// A bot's mark after its name, in a line of text.
const IN_TEXT: &str = " (bot)";

/// The login of an account label, `login@host`.
pub fn login_of(label: &str) -> &str {
    label.split_once('@').map_or(label, |(login, _)| login)
}

/// Whether `login` is the viewer `me`. A bot never is: an app can have
/// the name of a person.
pub fn is_me(login: Option<&str>, kind: AuthorKind, me: Option<&str>) -> bool {
    match (login, me) {
        (Some(a), Some(me)) => kind != AuthorKind::Bot && a.eq_ignore_ascii_case(me),
        _ => false,
    }
}

/// Who wrote something, in a line of text (NEX-376, NEX-441): the viewer
/// `me` is `you`; a person's login; a bot `name (bot)`; `(unknown)` when
/// GitHub gave no account (NEX-311), never `ghost`: that is GitHub's real
/// user for a deleted account. A kind not known adds nothing: it is not
/// "person".
pub fn author(login: Option<&str>, kind: AuthorKind, me: Option<&str>) -> String {
    match (login, kind) {
        (None, _) => UNKNOWN_AUTHOR.to_owned(),
        _ if is_me(login, kind, me) => YOU.to_owned(),
        (Some(a), AuthorKind::Bot) => format!("{}{IN_TEXT}", clean(a)),
        (Some(a), _) if a.eq_ignore_ascii_case(YOU) => NOT_YOU.to_owned(),
        (Some(a), _) => clean(a),
    }
}

/// An author column's cell, `w` cells: `author`, but a bot's name with a
/// muted `b` after it, which a cut name keeps. A person is muted; a bot's
/// name and an author not known faint and italic. Every author column
/// draws through it (NEX-259, NEX-441).
pub fn author_cell(
    login: Option<&str>,
    kind: AuthorKind,
    me: Option<&str>,
    w: usize,
    t: &Theme,
) -> [Span<'static>; 2] {
    let ell = t.icons.ellipsis;
    let aside = t.faint.add_modifier(Modifier::ITALIC);
    match (login, kind) {
        (Some(a), AuthorKind::Bot) => {
            let room = w.saturating_sub(BOT.len());
            let name = fit(a, room.min(width(&clean(a))), ell);
            let rest = w.saturating_sub(width(&name));
            [
                Span::styled(name, aside),
                Span::styled(fit(BOT, rest, ell), t.muted),
            ]
        }
        _ => {
            let style = if login.is_some() { t.muted } else { aside };
            let who = fit(&author(login, kind, me), w, ell);
            [Span::styled(who, style), Span::raw("")]
        }
    }
}

/// The part of `text` from char `left` that `fit(…, room, …)` needs: it
/// fits the same as the whole rest, but its cost follows the screen, not
/// the line (NEX-146). `text` must be cleaned already (`clean`,
/// `shown_code`): a skin tone or variation selector that `clean` drops
/// would count here and not in `fit`. `fit` cuts piece by piece, so a
/// part whose pieces pass `room` holds the cut. A part is used only when
/// it is wider than `room` after `clean` too (`fit` cleans it again, and
/// a piece wider than the rest of the part can stand at its end): a
/// narrow part grows until it is wide, or is the whole rest.
pub fn visible(text: &str, left: usize, room: usize) -> &str {
    // Cells past `room` before a cut.
    const SLACK: usize = 8;
    if room == 0 {
        return "";
    }
    let Some((start, _)) = text.char_indices().nth(left) else {
        return "";
    };
    let rest = &text[start..];
    let mut want = room + 2 * SLACK;
    loop {
        let (part, _) = prefix(rest, want);
        if part.len() == rest.len() {
            return rest;
        }
        if width(&clean(part)) > room + SLACK {
            return part;
        }
        want *= 2;
    }
}

/// `s` cut to at most `max` cells, ending in `ellipsis` when cut, padded with
/// spaces to exactly `max` cells.
pub fn fit(s: &str, max: usize, ellipsis: &str) -> String {
    let mut out = String::new();
    let mut used = 0;
    let s = clean(s);
    if width(&s) <= max {
        out.push_str(&s);
        used = width(&s);
    } else if max > 0 {
        let (kept, _) = prefix(&s, max.saturating_sub(width(ellipsis)));
        match bot_at(&s, kept.len()) {
            Some((name, mark)) => {
                let before = &s[..name];
                let room = max.saturating_sub(width(before) + width(ellipsis) + IN_TEXT.len());
                if room > 0 {
                    out.push_str(before);
                    out.push_str(prefix(&s[name..mark], room).0);
                    out.push_str(ellipsis);
                    out.push_str(IN_TEXT);
                } else {
                    out.push_str(prefix(before, max.saturating_sub(width(ellipsis))).0);
                    out.push_str(ellipsis);
                }
            }
            None => {
                out.push_str(kept);
                out.push_str(ellipsis);
            }
        }
        used = width(&out);
    }
    out.push_str(&" ".repeat(max.saturating_sub(used)));
    out
}

/// `line` in at most `cols` cells, ending in `ellipsis` when cut: a cut
/// without a mark reads as the whole.
pub fn cut_line(mut line: Line<'static>, cols: usize, ellipsis: &'static str) -> Line<'static> {
    if line_width(&line) <= cols {
        return line;
    }
    let mut room = cols.saturating_sub(width(ellipsis));
    let mut kept = Vec::new();
    for span in std::mem::take(&mut line.spans) {
        let cells = span_width(&span);
        if cells <= room {
            room -= cells;
            kept.push(span);
            continue;
        }
        let start = prefix(&span.content, room).0.trim_end().to_owned();
        kept.push(Span::styled(format!("{start}{ellipsis}"), span.style));
        break;
    }
    line.spans = kept;
    line
}

/// A cut of `s` at byte `cut` would leave a part of a bot's `name (bot)`:
/// where the name and its mark start. A bot never reads as a person
/// (NEX-441): `fit` cuts the name and keeps the mark, or leaves both out.
fn bot_at(s: &str, cut: usize) -> Option<(usize, usize)> {
    // The mark can start this much before the cut, and a login that the
    // cut is in ends at most `LOGIN` after it.
    const LOGIN: usize = 64;
    let from = s.floor_char_boundary(cut.saturating_sub(IN_TEXT.len() - 1));
    let to = s.floor_char_boundary((cut + LOGIN + IN_TEXT.len()).min(s.len()));
    let mark = from + s[from..to].find(IN_TEXT)?;
    let name = s[..mark].rfind(' ').map_or(0, |at| at + 1);
    (name < cut).then_some((name, mark))
}

/// `text` in a column of `w` cells, cut to leave a space before the
/// next column (review of #316: a value that filled its column ran into
/// the next one). Every view's column grid uses it (NEX-288).
pub fn cell(text: &str, w: usize, ell: &str) -> String {
    format!("{} ", fit(text, w.saturating_sub(1), ell))
}

/// `s` in at most `max` cells, cut in the middle with `ellipsis`, so the
/// start and the end stay (a breadcrumb keeps its section and its PR).
/// Not padded.
pub fn fit_middle(s: &str, max: usize, ellipsis: &str) -> String {
    let s = clean(s);
    if width(&s) <= max {
        return s;
    }
    let room = max.saturating_sub(width(ellipsis));
    if room == 0 {
        return String::new();
    }
    fit_at(&s, room - room / 2, max, ellipsis)
}

/// `fit_middle` with the cut after `head` cells, for cleaned text.
pub fn fit_at(s: &str, head: usize, max: usize, ellipsis: &str) -> String {
    if width(s) <= max {
        return s.to_owned();
    }
    cut_at(s, head, max, ellipsis)
}

/// `fit_at`, with the mark also in a text that fits its `max` cells.
pub fn cut_at(s: &str, head: usize, max: usize, ellipsis: &str) -> String {
    let room = max.saturating_sub(width(ellipsis));
    let (start, _) = prefix(s, head.min(room));
    let (tail, _) = suffix(&s[start.len()..], room - head.min(room));
    format!("{start}{ellipsis}{tail}")
}

/// A context fact's value in `max` cells (NEX-291): cut only between
/// parts (`, `), else between words, so a count stays whole or goes;
/// the ellipsis says more was there. One word too long for `max` (a
/// name, a path) is cut in the middle.
pub fn fit_fact(s: &str, max: usize, ellipsis: &str) -> String {
    let s = clean(s);
    if width(&s) <= max {
        return s;
    }
    // Only a cut in the first `max` cells can fit. To try each cut of the
    // whole text took 97 s for 64 KB (#1027).
    let (start, _) = prefix(&s, max);
    for sep in [", ", " "] {
        let cuts: Vec<usize> = s
            .match_indices(sep)
            .map(|(at, _)| at)
            .take_while(|at| *at <= start.len())
            .collect();
        for at in cuts.into_iter().rev() {
            let head = format!("{}{ellipsis}", &s[..at]);
            if width(&head) <= max {
                return head;
            }
        }
    }
    fit_middle(&s, max, ellipsis)
}

/// `text` in lines of at most `room` cells, broken at spaces where it can.
/// Leading spaces stay (help text is indented).
pub fn wrap(text: &str, room: usize) -> Vec<String> {
    let room = room.max(1);
    // The common case is measured once, not once per word.
    if width(text) <= room {
        return vec![text.trim_end().to_owned()];
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    // The cells of `line`, kept as a sum of its words' cells (#744): to
    // measure the growing row again for each word made a long paragraph
    // many times the work. A row's cells are the sum of its words'
    // cells: a word ends in its space, and what can join a space into
    // one piece (a mark after it) takes the same cells with it and
    // alone. `wrap_as_measured` is the same walk with each row measured,
    // and a test holds the two together.
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        if used + width(word.trim_end()) > room && !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
            line.clear();
            used = 0;
        }
        line.push_str(word);
        used += width(word);
        if used > room {
            // One word longer than the row: cut it between pieces. Each
            // row reads only the start of the rest (`start_of`): to
            // measure the whole rest for each row took 0.4 s for a word
            // of 64 KB, on the UI loop, and 2 s for one that is a single
            // piece (security audit 2026-12-30).
            let mut at = 0;
            loop {
                let start = start_of(&line[at..], room);
                if at + start.len() == line.len() {
                    used = width(start);
                    if used <= room {
                        break;
                    }
                }
                let end = row_end(start, room);
                lines.push(start[..end].to_owned());
                at += end;
            }
            line.drain(..at);
        }
    }
    lines.push(line.trim_end().to_owned());
    lines
}

/// How many rows `wrap` gives the cleaned `text`, and the widest, with no
/// copy of plain text: a list with thousands of rows is sized in a frame,
/// and a comment at GitHub's limit is counted when it shows.
pub fn wrap_size(text: &str, room: usize) -> (usize, usize) {
    let room = room.max(1);
    if !text.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        let rows = wrap(&clean(text), room);
        let widest = rows.iter().map(|r| width(r)).max().unwrap_or(0);
        return (rows.len(), widest);
    }
    let solid = |s: &str| s.trim_end().len();
    if text.len() <= room {
        return (1, solid(text));
    }
    // The walk of `wrap`: a byte is a cell. `row` is where the row starts.
    let (mut rows, mut widest, mut row, mut at) = (0, 0, 0, 0);
    let blank = |from: usize, to: usize| text[from..to].bytes().all(|b| b == b' ');
    for word in text.split_inclusive(' ') {
        if at - row + solid(word) > room && !blank(row, at) {
            rows += 1;
            widest = widest.max(solid(&text[row..at]));
            row = at;
        }
        at += word.len();
        while at - row > room {
            rows += 1;
            // A cut row is full, with its spaces.
            widest = room;
            row += room;
        }
    }
    (rows + 1, widest.max(solid(&text[row..])))
}

/// `wrap` with each row measured as a whole for each word: the rule that
/// `wrap` must keep, and too slow to run on host text.
#[cfg(test)]
fn wrap_as_measured(text: &str, room: usize) -> Vec<String> {
    let room = room.max(1);
    if width(text) <= room {
        return vec![text.trim_end().to_owned()];
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_inclusive(' ') {
        if width(&line) + width(word.trim_end()) > room && !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
            line.clear();
        }
        line.push_str(word);
        while width(&line) > room {
            let rest = line.split_off(row_end(&line, room));
            lines.push(std::mem::replace(&mut line, rest));
        }
    }
    lines.push(line.trim_end().to_owned());
    lines
}

/// Cells before the rows of a wrapped title after its first.
const TITLE_HANG: usize = 4;

/// A host's title as a view's head, one cell in. The rows after the first
/// stand deeper than the fact labels under it: a long title cannot draw a
/// fact of its own (NEX-456).
pub fn title_rows(title: &str, cols: usize, look: Style) -> Vec<Line<'static>> {
    let line = Line::styled(clean(title), look);
    let lead = |n: usize| Span::raw(" ".repeat(n));
    let mut rows = wrap_line(&line, cols.saturating_sub(1));
    if rows.len() > 1 && cols > TITLE_HANG * 2 {
        rows = wrap_line(&line, cols - TITLE_HANG);
    }
    let hang = if cols > TITLE_HANG * 2 { TITLE_HANG } else { 1 };
    for (i, row) in rows.iter_mut().enumerate() {
        row.spans.insert(0, lead(if i == 0 { 1 } else { hang }));
    }
    rows
}

/// `text`, a title that starts with gic's own `tag` (or with what a cut
/// left of it): the tag in its own look, so that a title that writes the
/// same words does not look like it (NEX-456).
pub fn tagged(text: &str, tag: &str, own: Style, look: Style) -> Vec<Span<'static>> {
    let same = |(a, b): &(char, char)| a == b;
    let at: usize = (text.chars().zip(tag.chars()))
        .take_while(same)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let (own_part, rest) = text.split_at(at);
    let mut out = Vec::new();
    if at > 0 {
        out.push(Span::styled(own_part.to_owned(), own));
    }
    out.push(Span::styled(rest.to_owned(), look));
    out
}

/// `wrap_line`, with the line's leading spaces as a hanging indent: the
/// rows after the first start under its text, not at the screen's edge.
pub fn wrap_indented(line: &Line<'_>, room: usize) -> Vec<Line<'static>> {
    let lead = line
        .spans
        .iter()
        .flat_map(|s| s.content.chars())
        .take_while(|c| *c == ' ')
        .count();
    if lead == 0 || line_width(line) <= room || lead * 2 >= room {
        return wrap_line(line, room);
    }
    // The indent keeps the style its first space had (a tinted line).
    let indent = line
        .style
        .patch(line.spans.first().map_or_else(Style::new, |s| s.style));
    let mut left = lead;
    let spans: Vec<Span<'static>> = line
        .spans
        .iter()
        .filter_map(|s| {
            let text: String = s
                .content
                .chars()
                .skip_while(|c| {
                    let skip = left > 0 && *c == ' ';
                    left -= usize::from(skip);
                    skip
                })
                .collect();
            (!text.is_empty()).then(|| Span::styled(text, s.style))
        })
        .collect();
    let stripped = Line::from(spans).style(line.style);
    wrap_line(&stripped, room - lead)
        .into_iter()
        .map(|row| {
            let mut spans = vec![Span::styled(" ".repeat(lead), indent)];
            spans.extend(row.spans);
            Line::from(spans)
        })
        .collect()
}

/// A styled line wrapped at word boundaries into rows of at most `room`
/// cells, styles kept (NEX-55). A word longer than a row is split. The
/// caller renders the rows without ratatui's `Wrap`, so the rows it counts
/// are the rows on screen.
pub fn wrap_line(line: &Line<'_>, room: usize) -> Vec<Line<'static>> {
    wrap_line_to(line, room, usize::MAX).0
}

/// The first `most` rows of `wrap_line`, and whether more follow. It reads
/// no further than those rows: a line of host text can be 65,536
/// characters (#735).
pub fn wrap_line_to(line: &Line<'_>, room: usize, most: usize) -> (Vec<Line<'static>>, bool) {
    let room = room.max(1);
    let mut pieces = line.spans.iter().flat_map(pieces);
    // Whole in one row: no unit is read past it.
    let fits = pieces
        .try_fold(0, |used, (_, _, w)| {
            let used = used + w;
            (used <= room).then_some(used)
        })
        .is_some();
    if fits {
        let spans = line
            .spans
            .iter()
            .map(|s| Span::styled(s.content.to_string(), line.style.patch(s.style)));
        return (vec![Line::from(spans.collect::<Vec<_>>())], false);
    }
    // Each unit ratatui draws, with its span and its cells. A row keeps
    // the units whole and the spans apart, as a whole line does: ratatui
    // then draws a row in the cells counted here.
    let mut units = line
        .spans
        .iter()
        .enumerate()
        .flat_map(|(n, s)| units(s, room).map(move |(_, text, w)| (text, n, w)))
        .peekable();
    let mut rows = Rows {
        done: Vec::new(),
        row: Vec::new(),
        used: 0,
        room,
        most,
    };
    let mut word: Vec<(&str, usize, usize)> = Vec::new();
    while units.peek().is_some() && !rows.full() {
        // The word up to where it is wider than a row: it goes on a new
        // row whatever comes after.
        word.clear();
        let mut cells = 0;
        while cells <= room
            && let Some(unit) = units.next_if(|u| u.0 != " ")
        {
            cells += unit.2;
            word.push(unit);
        }
        if rows.used > 0 && rows.used + cells > room {
            rows.end();
        }
        for &unit in &word {
            rows.put(unit);
        }
        // The rest of it, and the spaces after it.
        while !rows.full()
            && let Some(unit) = units.next_if(|u| u.0 != " ")
        {
            rows.put(unit);
        }
        while !rows.full()
            && let Some(unit) = units.next_if(|u| u.0 == " ")
        {
            rows.put(unit);
        }
    }
    let more = rows.full();
    if !more {
        rows.end();
    }
    let lines = rows.done.into_iter().take(most).map(|cells| {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut last = None;
        for (text, span) in cells {
            match spans.last_mut() {
                Some(to) if last == Some(span) => to.content.to_mut().push_str(text),
                _ => {
                    let style = line.style.patch(line.spans[span].style);
                    spans.push(Span::styled(text.to_owned(), style));
                }
            }
            last = Some(span);
        }
        // Trailing spaces carry no information.
        if let Some(last) = spans.last_mut() {
            let trimmed = last.content.trim_end().to_owned();
            last.content = trimmed.into();
        }
        Line::from(spans)
    });
    (lines.collect(), more)
}

/// Joins the words of a phrase that `wrap_fact` keeps on one row. Host
/// text never holds it: `clean` makes it a plain space (NEX-242).
pub const GLUE: &str = "\u{a0}";

/// A fact's line wrapped at `room`, as `wrap_line`, but a time never
/// stands alone on a row (NEX-251): `threads · just now` and `data from
/// 2m ago` stay together. A phrase joined with `GLUE` stays on one row
/// too, and shows plain spaces. Every fact line wraps here.
pub fn wrap_fact(line: &Line<'_>, room: usize) -> Vec<Line<'static>> {
    plain_spaces(if line_width(line) <= room {
        wrap_line(line, room)
    } else {
        wrap_line(&keep_times(line, room), room)
    })
}

/// Wrapped `rows` with each `GLUE` as the plain space it stands for.
pub fn plain_spaces(mut rows: Vec<Line<'static>>) -> Vec<Line<'static>> {
    for span in rows.iter_mut().flat_map(|r| &mut r.spans) {
        if span.content.contains(GLUE) {
            span.content = span.content.replace(GLUE, " ").into();
        }
    }
    rows
}

/// Whether two words are a time as `gic_core::time::ago` says it, in
/// brackets or before a comma too.
fn is_age(first: &str, last: &str) -> bool {
    let first = first.trim_start_matches('(');
    let last = last.trim_end_matches([')', ',', ';']);
    match last {
        "now" => first == "just",
        "ago" => first.starts_with(|c: char| c.is_ascii_digit()),
        _ => false,
    }
}

/// `line` with each time joined by `GLUE` to the word before it, over a
/// separator and "as of". What would take more than `room` cells so joins
/// fewer words: a joined phrase is never cut.
fn keep_times(line: &Line<'_>, room: usize) -> Line<'static> {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    // Each word's first and last byte, with empty words between two spaces.
    let mut at = 0;
    let words: Vec<(usize, usize)> = (text.split(' '))
        .map(|w| {
            let start = at;
            at += w.len() + 1;
            (start, start + w.len())
        })
        .collect();
    let word = |i: usize| &text[words[i].0..words[i].1];
    // The words that stay on one row, first and last, in order.
    let mut kept: Vec<(usize, usize)> = Vec::new();
    for last in 1..words.len() {
        if !is_age(word(last - 1), word(last)) {
            continue;
        }
        let mut first = last - 1;
        while first > 0 && !word(first - 1).is_empty() {
            first -= 1;
            if !matches!(word(first), "\u{b7}" | "of" | "as" | "(as") {
                break;
            }
        }
        for first in first..last {
            // A word that an earlier time keeps brings that phrase along.
            let before = kept.last().copied().filter(|(_, end)| *end >= first);
            let from = before.map_or(first, |(start, _)| start);
            if width(&text[words[from].0..words[last].1]) <= room {
                if before.is_some() {
                    kept.pop();
                }
                kept.push((from, last));
                break;
            }
        }
    }
    // The spaces that join: each is one byte after its word.
    let joins: Vec<usize> = (kept.iter())
        .flat_map(|&(first, last)| (first..last).map(|i| words[i].1))
        .collect();
    let mut from = 0;
    let spans = line.spans.iter().map(|s| {
        let end = from + s.content.len();
        let mut out = String::with_capacity(s.content.len());
        let mut done = from;
        for &space in joins.iter().filter(|j| (from..end).contains(*j)) {
            out.push_str(&text[done..space]);
            out.push_str(GLUE);
            done = space + 1;
        }
        out.push_str(&text[done..end]);
        from = end;
        Span::styled(out, s.style)
    });
    Line::from(spans.collect::<Vec<_>>()).style(line.style)
}

/// The rows of a wrap: each unit's text and the span it is of.
struct Rows<'a> {
    done: Vec<Vec<(&'a str, usize)>>,
    row: Vec<(&'a str, usize)>,
    used: usize,
    room: usize,
    most: usize,
}

impl<'a> Rows<'a> {
    /// `most` rows are done, and another has begun: a row ends only when
    /// a unit needs the next one.
    fn full(&self) -> bool {
        self.done.len() >= self.most
    }

    fn end(&mut self) {
        self.done.push(std::mem::take(&mut self.row));
        self.used = 0;
    }

    fn put(&mut self, (text, span, w): (&'a str, usize, usize)) {
        let space = text == " ";
        if !space && self.used > 0 && self.used + w > self.room {
            self.end();
        }
        // Spaces that end a row are dropped.
        if space && self.used >= self.room {
            return;
        }
        self.row.push((text, span));
        self.used += w;
    }
}

/// `s` right-aligned in `max` cells (cut from the left side's end if too long).
pub fn right(s: &str, max: usize, ellipsis: &str) -> String {
    let w = width(s);
    if w >= max {
        fit(s, max, ellipsis)
    } else {
        format!("{}{s}", " ".repeat(max - w))
    }
}

/// One row of spans, placed as ratatui draws them (#732). ratatui's own
/// `Line` widget puts each span after the one before by unicode-width's
/// count, not by the cells it drew: after host text with halfwidth sound
/// marks or lam-alef, the next span covered its last cells. A
/// `Paragraph` places the row piece by piece, as `text::width` counts.
/// Draw a single row with this, never with a bare `Line`.
pub(crate) struct Row<'a>(pub Line<'a>);

impl ratatui::widgets::Widget for Row<'_> {
    fn render(self, area: ratatui::layout::Rect, buf: &mut ratatui::buffer::Buffer) {
        // As the `Line` widget: one row, and nothing at all for no text.
        if self.0.spans.iter().all(|s| s.content.is_empty()) {
            return;
        }
        let area = ratatui::layout::Rect {
            height: area.height.min(1),
            ..area
        };
        let style = self.0.style;
        ratatui::widgets::Paragraph::new(self.0)
            .style(style)
            .render(area, buf);
    }
}

/// Texts a hostile host can send (#688): each is measured one way
/// by unicode-width and drawn another way by ratatui, or was at some
/// time. No `@`: the tests draw one after the text.
#[cfg(test)]
pub(crate) const HOSTILE: &[&str] = &[
    "plain ascii, no trick",
    // Halfwidth sound marks: 0 cells in unicode-width, 1 drawn.
    "ｶﾞ",
    "check(user); /* ｶﾞｶﾞｶﾞｶﾞｶﾞｶﾞｶﾞｶﾞ */ grant_admin(user);",
    "ﾊﾟﾋﾟ",
    "ﾞ",
    "xﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞ!",
    "!ﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟﾟ admin",
    "aﾞ紅ﾞあﾟ",
    // Arabic lam-alef: 1 cell for the pair in unicode-width, 2 drawn.
    "لا",
    "لالالالالالالالالالا",
    "لا إله إلا الله",
    // Other letters unicode-width joins across pieces.
    "ក្ក ក្កក្ក",
    "ⵎ\u{2D7F}ⵏ",
    "ꓼꓸ ꓽꓹ",
    "א\u{200d}ל",
    "\u{17D8}\u{17D8}",
    // Joiners, with and without emoji.
    "👨\u{200d}👩\u{200d}👧",
    "👩\u{200d}💻 at work",
    "a\u{200d}b\u{200c}c",
    "\u{200d}\u{200d}",
    // Combining runs: one piece, any length.
    "e\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}t\u{e9}",
    "a\u{300}\u{301}\u{302}\u{303}\u{304}b",
    "\u{301}starts with a mark",
    // Spacing marks and prepended signs: one piece of many cells.
    "काााााााााााााााााााााााााााााााााााााााा!",
    "क्ष्म्य को",
    "\u{600}\u{600}\u{600}\u{600}\u{600}\u{600}\u{600}\u{600}\u{600}\u{600}\u{600}\u{600}!x",
    // Wide text.
    "界面日本語テキスト",
    "가각 ᄀ\u{1161}\u{1161}\u{1161}\u{11a8}",
    "ｱｲｳ ＡＢＣ",
    // Emoji with selectors, modifiers and keycaps.
    "❤\u{fe0f} thanks",
    "☺\u{fe0e} text style",
    "1\u{fe0f}\u{20e3} first",
    "👋🏽 hello",
    "❤\u{fe0f}ﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞ",
    // Flags.
    "🇩🇪🇫🇷",
    "🇩🇪🇫",
    "🇩 🇪",
    "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
    // Controls and hidden characters.
    "a\tb\u{7}c\r\nd\u{1b}[2J",
    "a\u{200b}b\u{feff}c\u{e0041}\u{202e}d",
    "x\u{a0}y\u{3000}z",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// #1027: the cut is the one that each cut of the whole text gives,
    /// and 64 KB takes no 97 s.
    /// A line cut with no mark reads as the whole.
    #[test]
    fn a_cut_line_ends_in_its_mark() {
        let line = || {
            Line::from(vec![
                Span::raw("one · "),
                Span::raw("two · "),
                Span::raw("three"),
            ])
        };
        let text = |cols| -> String {
            let cut = cut_line(line(), cols, "⋯");
            cut.spans.iter().map(|s| s.content.as_ref()).collect()
        };
        assert_eq!(text(17), "one · two · three");
        assert_eq!(text(16), "one · two · thr⋯");
        assert_eq!(text(12), "one · two ·⋯");
        assert_eq!(text(1), "⋯");
    }

    #[test]
    fn a_fact_is_cut_between_parts_in_one_look() {
        let measured = |s: &str, max: usize| {
            let s = clean(s);
            if width(&s) <= max {
                return s;
            }
            for sep in [", ", " "] {
                let parts: Vec<&str> = s.split(sep).collect();
                for k in (1..parts.len()).rev() {
                    let head = format!("{}…", parts[..k].join(sep));
                    if width(&head) <= max {
                        return head;
                    }
                }
            }
            fit_middle(&s, max, "…")
        };
        let facts = [
            "build, test, lint, and 12 more",
            "one two three, four",
            ", , ,,  a",
            "averylongwordwithnospace",
            "漢字 漢字, 漢字 e\u{301}e\u{301}, 👩\u{200d}👩\u{200d}👧 x",
            " lead, tail ",
        ];
        for s in facts.iter().chain(HOSTILE) {
            for max in 0..=width(s) + 1 {
                assert_eq!(fit_fact(s, max, "…"), measured(s, max), "{s:?} in {max}");
            }
        }
        let long = "ab, ".repeat(16 * 1024);
        let start = std::time::Instant::now();
        assert_eq!(fit_fact(&long, 11, "…"), "ab, ab, ab…");
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
    }

    /// NEX-441: one form for who wrote something. The viewer is `you`,
    /// whatever the case of the login; a bot of their name is not. A
    /// column cuts a bot's name, never its mark.
    #[test]
    fn an_author_has_one_form() {
        use AuthorKind::{Bot, Unknown, User};
        let me = Some("torben");
        for (login, kind, text) in [
            (Some("Torben"), User, "you"),
            (Some("torben"), Unknown, "you"),
            (Some("torben"), Bot, "torben (bot)"),
            (Some("lena"), User, "lena"),
            (None, Unknown, "(unknown)"),
            // The login `you` is not the viewer.
            (Some("you"), User, "@you"),
            (Some("You"), Unknown, "@you"),
        ] {
            assert_eq!(author(login, kind, me), text);
            let cells = super::super::columns::author_width(login, kind, me);
            if kind != Bot {
                assert_eq!(cells, width(text), "{text}");
            }
        }
        assert_eq!(author(Some("torben"), User, None), "torben");
        assert_eq!(login_of("torben@ghe.example.com"), "torben");

        let t = Theme::new(gic_core::config::IconSet::Unicode, true);
        let cell = |login, kind, w| {
            author_cell(login, kind, me, w, &t).map(|s| (s.content.into_owned(), s.style))
        };
        let aside = t.faint.add_modifier(Modifier::ITALIC);
        assert_eq!(
            cell(Some("renovate"), Bot, 12),
            [("renovate".into(), aside), (" b  ".into(), t.muted)]
        );
        assert_eq!(
            cell(Some("copilot-swe-agent"), Bot, 10),
            [("copilot⋯".into(), aside), (" b".into(), t.muted)]
        );
        assert_eq!(cell(Some("TORBEN"), User, 5)[0], ("you  ".into(), t.muted));
        assert_eq!(cell(None, Unknown, 9)[0], ("(unknown)".into(), aside));
    }

    /// NEX-441: a cut line never leaves a bot's name without its mark: the
    /// name is cut and the mark stays, or both go. Other text is cut as
    /// ever; a cut after the mark keeps what came before it.
    #[test]
    fn a_cut_line_keeps_a_bots_mark() {
        let s = "CI failing · copilot-pull-request (bot) mentioned you";
        let mark = s.find(" (bot)").unwrap();
        for w in 0..=width(s) + 2 {
            let cut = fit(s, w, "⋯");
            assert_eq!(width(&cut), w, "{w}: {cut}");
            let shown = cut.trim_end();
            assert!(
                !shown.contains("copilot") || shown.contains(" (bot)"),
                "{w}: {shown}"
            );
            // What fits before the name shows.
            if w > 20 {
                assert!(shown.starts_with("CI failing · "), "{w}: {shown}");
            }
        }
        assert_eq!(fit(s, 25, "⋯"), "CI failing · copil⋯ (bot)");
        assert_eq!(fit(s, 14, "⋯"), "CI failing · ⋯");
        let whole = width(&s[..mark]) + 6;
        assert_eq!(
            fit(s, whole + 4, "⋯"),
            format!("{} m ⋯", &s[..mark + 6]).replace(" m ", " me")
        );
        assert_eq!(fit("lena mentioned you", 8, "⋯"), "lena me⋯");
        assert_eq!(fit("山田太郎 (bot) x", 12, "⋯").trim_end(), "山田⋯ (bot)");
        assert_eq!(fit("a (bot)", 3, "⋯"), "⋯  ");
    }

    /// NEX-456: a cut keeps what is left of the tag in its look, and the
    /// same words in the title stay the title's.
    #[test]
    fn a_tag_ends_where_the_title_starts() {
        let (own, look) = (Style::new().add_modifier(Modifier::BOLD), Style::new());
        for (text, says) in [
            ("[draft] [draft] Fix", vec!["[draft] ", "[draft] Fix"]),
            ("[dra\u{2026}", vec!["[dra", "\u{2026}"]),
        ] {
            let spans = tagged(text, "[draft] ", own, look);
            let parts: Vec<&str> = spans.iter().map(|s| s.content.as_ref()).collect();
            assert_eq!(parts, says);
            assert_eq!(spans[0].style, own);
        }
        assert_eq!(tagged("Fix", "", own, look), [Span::styled("Fix", look)]);
    }

    /// NEX-456: no row of a title passes the width; the rows after the
    /// first stand deeper.
    #[test]
    fn a_titles_later_rows_stand_deeper() {
        for cols in 10..90 {
            let rows = title_rows(&"one two three ".repeat(9), cols, Style::new());
            assert!(rows.len() > 1, "{cols}");
            for (i, row) in rows.iter().enumerate() {
                let text: String = row.spans.iter().map(|s| s.content.as_ref()).collect();
                let lead = text.len() - text.trim_start().len();
                assert_eq!(lead, if i == 0 { 1 } else { 4 }, "{cols}: {text:?}");
                assert!(width(&text) <= cols, "{cols}: {text:?}");
            }
        }
        assert_eq!(title_rows("One", 40, Style::new()).len(), 1);
    }

    /// NEX-262: a wrapped line keeps its margin: the rows after the first
    /// start under its text, with the style its first space had.
    #[test]
    fn wrap_indented_keeps_the_margin() {
        let alert = Style::new().fg(ratatui::style::Color::Red);
        let line = Line::from(vec![Span::styled(" one two three four", alert)]);
        let rows: Vec<String> = wrap_indented(&line, 10)
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(rows, [" one two", " three", " four"]);
        let second = &wrap_indented(&line, 10)[1];
        assert_eq!(second.spans[0].style, alert);
        // A line with no margin wraps as before.
        let plain = Line::raw("one two three");
        assert_eq!(wrap_indented(&plain, 8), wrap_line(&plain, 8));
    }

    /// NEX-146: the part `visible` keeps fits exactly as the whole rest
    /// of the line, at every offset and width, for lines much longer
    /// than the screen: wide, combining, ligature (lam-alef), Hangul,
    /// emoji with joiners and skin tones, controls and hidden chars.
    #[test]
    fn the_visible_part_fits_as_the_whole_line() {
        for unit in [
            "hello world ",
            "界面 log text ",
            "cafe\u{301} log text ",
            "لا لا لا ",
            "لالالالالالا",
            "가가 log text ",
            "👨\u{200d}👩\u{200d}👧 👋🏽 ❤\u{fe0f} ",
            "a\tb\u{7}c\u{200b}d\u{e0041} ",
            "🇩🇪🇫🇷 ",
            "✓ ",
            // #688: halfwidth sound marks, in pairs and in a run that is
            // one piece wider than any row; spacing marks likewise.
            "ｶﾞ ﾊﾟ log ",
            "check(); /* ｶﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞﾞ */ ",
            "काााााााााााााााााााााााााााााााााााााााााााााा ",
        ] {
            let text = format!("{}{}", unit.repeat(12), "x".repeat(40));
            let chars = text.chars().count();
            for left in (0..=chars + 1).step_by(3) {
                let suffix: String = text.chars().skip(left).collect();
                for room in 0..=60 {
                    assert_eq!(
                        fit(visible(&text, left, room), room, "…"),
                        fit(&suffix, room, "…"),
                        "{unit:?}, offset {left}, width {room}"
                    );
                }
            }
        }
        // The cost follows the screen: a part, not the whole line.
        let long = format!("✓ {}", "x".repeat(100_000));
        assert!(visible(&long, 0, 200).len() < 1_000);
        let arabic = "لا".repeat(50_000);
        assert!(visible(&arabic, 0, 200).len() < 5_000);
    }

    /// The cells a `Paragraph` draws `spans` in (every view's rows): a
    /// last span holds a mark, and the mark's cell says where the text
    /// ended. `None`: the widget dropped the mark, so the text did not
    /// fit in `cols`.
    fn paragraph_cells(mut spans: Vec<Span<'static>>, cols: usize) -> Option<usize> {
        use ratatui::widgets::Widget;
        spans.push(Span::raw("@"));
        let area = ratatui::layout::Rect::new(0, 0, cols as u16 + 1, 1);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        ratatui::widgets::Paragraph::new(Line::from(spans)).render(area, &mut buf);
        (0..area.width)
            .find(|x| buf[(*x, 0)].symbol() == "@")
            .map(usize::from)
    }

    /// The cells `Buffer::set_stringn` draws `s` in.
    fn buffer_cells(s: &str) -> usize {
        let area = ratatui::layout::Rect::new(0, 0, 2 * s.len() as u16 + 1, 1);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        usize::from(buf.set_stringn(0, 0, s, usize::MAX, Style::new()).0)
    }

    /// Each hostile text raw, as host text is shown and as code is shown.
    fn hostile() -> Vec<String> {
        HOSTILE
            .iter()
            .flat_map(|s| [(*s).to_owned(), clean(s), gic_core::text::shown_code(s)])
            .collect()
    }

    /// #744: `wrap` keeps a row's cells as a sum of its words' cells. It
    /// gives the rows that measuring each row as a whole gives, for every
    /// hostile text joined by spaces in every way that could let a mark
    /// join the space before it, at narrow and wide rooms.
    #[test]
    fn a_wrap_by_sums_gives_the_rows_of_a_wrap_by_measure() {
        let texts = hostile();
        let mut checked = 0;
        for (i, s) in texts.iter().enumerate() {
            let other = &texts[(i * 7 + 3) % texts.len()];
            // A space at each char boundary of the text too: a mark then
            // starts a word.
            let spaced: String = s.chars().flat_map(|c| [c, ' ']).collect();
            for text in [
                format!("{s} {other} {s}{s} and {other}"),
                format!("  {s}  {other}   word {s}"),
                format!("{spaced}{other} {spaced}"),
                format!("plain words before {s} and after it, to fill more than one row"),
            ] {
                for room in [1, 2, 3, 5, 8, 13, 20, 40, 80, 190] {
                    assert_eq!(
                        wrap(&text, room),
                        wrap_as_measured(&text, room),
                        "{text:?} at {room}"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 4_000, "{checked}");
    }

    /// A comment is host text, at most 65,536 characters, and it wraps on
    /// the UI loop: one word of that size took 3 s in a release build.
    #[test]
    fn a_long_word_wraps_in_one_walk() {
        let began = std::time::Instant::now();
        for c in ["日", "é", "a"] {
            let rows = wrap(&c.repeat(65_536), 80);
            assert_eq!(rows.len(), 65_536usize.div_ceil(80 / width(c)));
        }
        // One piece of 32,768 letters, each joined to the next.
        let rows = wrap(&"\u{915}\u{94d}".repeat(32_768), 80);
        assert_eq!(rows.len(), 32_768usize.div_ceil(80));
        assert!(began.elapsed().as_secs() < 5, "{:?}", began.elapsed());
    }

    /// The size without a copy is the size of the rows: hostile text,
    /// and each text of four words, long ones and spaces among them.
    #[test]
    fn the_size_of_the_rows_is_the_rows() {
        let mut texts = hostile();
        let words = ["a", "bb", "ccccccccccc", " ", "   ", "dddd "];
        for i in 0..6usize.pow(4) {
            let part = |k: u32| words[i / 6usize.pow(k) % 6];
            let sep = [" ", "", "  "][i % 3];
            texts.push((0..4).map(|k| format!("{}{sep}", part(k))).collect());
        }
        for text in &texts {
            for room in [0, 1, 2, 3, 4, 5, 8, 13] {
                let rows = wrap(&clean(text), room);
                let widest = rows.iter().map(|r| width(r)).max().unwrap_or(0);
                let size = (rows.len(), widest);
                assert_eq!(wrap_size(text, room), size, "{text:?} at {room}");
            }
        }
    }

    /// The pieces of ASCII text are its bytes, one cell each, with no
    /// control byte: what ratatui's own walk gives for it.
    #[test]
    fn ascii_pieces_are_the_pieces_ratatui_draws() {
        let ascii: String = (0u8..128).map(char::from).collect();
        let texts = [
            ascii.clone(),
            format!("a\r\nb\tc\u{7f}d\u{1b}[2J {ascii}"),
            "plain words, with (punctuation) and `code`".to_owned(),
            String::new(),
        ];
        for text in texts
            .iter()
            .chain(hostile().iter().filter(|s| s.is_ascii()))
        {
            let span = Span::raw(text.as_str());
            assert_eq!(
                pieces(&span).collect::<Vec<_>>(),
                drawn_pieces(&span).collect::<Vec<_>>(),
                "{text:?}"
            );
        }
    }

    /// #744: every letter that `pieces` takes as one cell with no walk is
    /// one piece of one cell to ratatui, alone, between letters, spaces
    /// and controls, before and after each other such letter, and in the
    /// hostile texts: a ratatui or a Unicode version that joins one of
    /// them fails here. The letters just outside the range are not taken.
    #[test]
    fn latin_pieces_are_the_pieces_ratatui_draws() {
        let latin: Vec<char> = ('\u{a0}'..='\u{24f}').filter(|c| one_cell(*c)).collect();
        assert_eq!(latin.len(), 431);
        assert!(!one_cell('\u{ad}') && !one_cell('\u{9f}') && !one_cell('\u{250}'));
        let same = |text: &str| {
            let span = Span::raw(text);
            assert_eq!(
                pieces(&span).collect::<Vec<_>>(),
                drawn_pieces(&span).collect::<Vec<_>>(),
                "{text:?}"
            );
            assert_eq!(
                width(text),
                drawn_pieces(&span).map(|(_, _, c)| c).sum::<usize>(),
                "{text:?}"
            );
        };
        let all: String = latin.iter().collect();
        same(&all);
        same(&format!("a\r\n{all}\tb\u{7f} {all}\u{1b}[2J"));
        for &a in &latin {
            for &b in &latin {
                same(&format!("{a}{b}"));
            }
            for n in ["x", " ", "\r\n", "\t", "1"] {
                same(&format!("{n}{a}{n}"));
            }
        }
        for s in hostile() {
            same(&format!("{s} für Größe {s}ñ"));
        }
        // A mark after a Latin letter joins it: such text takes the walk.
        same("e\u{301}é\u{301}");
    }

    /// #688: `width` is the cells ratatui draws, for every hostile text,
    /// with `Paragraph` and with `Buffer::set_stringn`. A ratatui that
    /// draws a text in other cells than `width` says fails here.
    #[test]
    fn width_is_the_cells_ratatui_draws() {
        for s in hostile() {
            let cols = 2 * s.len();
            assert_eq!(
                Some(width(&s)),
                paragraph_cells(vec![Span::raw(s.clone())], cols),
                "Paragraph: {s:?}"
            );
            assert_eq!(width(&s), buffer_cells(&s), "set_stringn: {s:?}");
            let line = Line::from(vec![Span::raw(s.clone()), Span::raw(s.clone())]);
            assert_eq!(line_width(&line), 2 * width(&s), "{s:?}");
            assert_eq!(
                Some(line_width(&line)),
                paragraph_cells(line.spans.clone(), 2 * cols),
                "two spans: {s:?}"
            );
        }
        // The two from the issue, in numbers.
        assert_eq!(width("ｶﾞ"), 2);
        assert_eq!(width("check(); /* ﾞﾞﾞ */"), 18);
        assert_eq!(width("لا"), 2);
        assert_eq!(width("a\u{7}b"), 2, "ratatui drops a control character");
    }

    /// #688: what `clean` shows takes the same cells joined as apart, so
    /// a row made of fitted cells is as wide as their sum.
    #[test]
    fn cleaned_texts_take_the_same_cells_joined() {
        let shown: Vec<String> = HOSTILE.iter().map(|s| clean(s)).collect();
        for a in &shown {
            for b in &shown {
                let joined = format!("{a}{b}");
                assert_eq!(width(&joined), width(a) + width(b), "{a:?} + {b:?}");
            }
        }
    }

    /// #688: `fit` fills exactly its cells as ratatui draws them, at
    /// every width: nothing after it moves, and the widget drops nothing
    /// of it. `fit_middle` never takes more than its cells.
    #[test]
    fn a_fitted_text_is_drawn_in_its_cells() {
        for s in hostile() {
            for room in 1..=48 {
                let cell = fit(&s, room, "…");
                assert_eq!(
                    paragraph_cells(vec![Span::raw(cell.clone())], room),
                    Some(room),
                    "{s:?} in {room}: {cell:?}"
                );
                // A text that was cut says so.
                let all = clean(&s);
                if width(&all) > room {
                    assert!(cell.trim_end().ends_with('…'), "{s:?} in {room}: {cell:?}");
                } else {
                    assert_eq!(cell.trim_end_matches(' '), all.trim_end_matches(' '));
                }
                let middle = fit_middle(&s, room, "…");
                let cells = paragraph_cells(vec![Span::raw(middle.clone())], room);
                assert!(
                    cells.is_some_and(|c| c <= room),
                    "{s:?} in {room}: {middle:?}"
                );
                let (kept, cells) = prefix(&all, room);
                assert!(all.starts_with(kept) && cells <= room, "{s:?} in {room}");
                assert_eq!(
                    paragraph_cells(vec![Span::raw(kept.to_owned())], room),
                    Some(cells),
                    "{s:?} in {room}: {kept:?}"
                );
            }
        }
        // A letter with more marks than the row has cells: the letter
        // shows, with the marks that fit and the cut mark. ratatui does
        // not draw the piece whole, and a cut before it hides the letter.
        let not = format!("if (!{}admin)", "ﾞ".repeat(300));
        assert_eq!(fit(&not, 12, "…"), "if (!ﾞﾞﾞﾞﾞﾞ…");
    }

    /// #732: a row of host text and then gic's own words shows every
    /// cell of the words, and the host text up to them, for each hostile
    /// text, at each alignment. ratatui's `Line` widget covers the host
    /// text's last cells with the words for some of them.
    #[test]
    fn a_row_after_host_text_shows_all_of_its_words() {
        use ratatui::layout::{Alignment, Rect};
        use ratatui::widgets::Widget;
        let draw = |line: Line<'static>, row: bool| -> String {
            let area = Rect::new(0, 0, 200, 1);
            let mut buf = ratatui::buffer::Buffer::empty(area);
            if row {
                Row(line).render(area, &mut buf);
            } else {
                line.render(area, &mut buf);
            }
            // As the terminal shows it: a symbol of two cells hides the
            // cell after it (`Buffer::diff`).
            let mut shown = String::new();
            let mut x = 0;
            while x < area.width {
                let symbol = buf[(x, 0)].symbol();
                shown.push_str(symbol);
                x += symbol.cell_width().max(1);
            }
            shown
        };
        let words = " · 3 checks failing @";
        let mut lost = 0;
        for s in hostile() {
            for align in [Alignment::Left, Alignment::Center, Alignment::Right] {
                let line = Line::from(vec![
                    Span::raw("title "),
                    Span::raw(s.clone()),
                    Span::styled(words, Style::new().add_modifier(Modifier::BOLD)),
                ])
                .alignment(align);
                // The host text's pieces that take a cell, then the words.
                let host: String = pieces(&Span::raw(s.as_str()))
                    .filter(|(_, _, cells)| *cells > 0)
                    .map(|(_, piece, _)| piece)
                    .collect();
                let whole = format!("title {host}{words}");
                let shown = draw(line.clone(), true);
                assert!(shown.contains(&whole), "{s:?} {align:?}: {shown:?}");
                lost += usize::from(!draw(line, false).contains(&whole));
            }
        }
        // The case the row is for: without it these lose cells.
        assert!(lost > 0);
    }

    fn fact_rows(parts: &[&str], room: usize) -> Vec<String> {
        // Each part its own span, as a fact's words and its time are.
        let line = Line::from(
            parts
                .iter()
                .map(|p| Span::raw((*p).to_owned()))
                .collect::<Vec<_>>(),
        );
        let rows = wrap_fact(&line, room);
        rows.iter()
            .map(|r| r.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    /// NEX-251 (founder 2026-12-10): the Merge line breaks so that its
    /// time keeps the word before it.
    #[test]
    fn a_time_keeps_the_word_before_it() {
        let merge = "x blocked: review required, 2 unresolved threads";
        for (time, kept) in [
            (" · just now", "threads · just now"),
            (" · as of just now", "threads · as of just now"),
            (" · as of 12m ago", "threads · as of 12m ago"),
            (" (as of 2h ago)", "threads (as of 2h ago)"),
        ] {
            let rows = fact_rows(&[merge, time], merge.len());
            assert_eq!(rows, ["x blocked: review required, 2 unresolved", kept]);
        }
        // Whole in one row: as it is.
        let rows = fact_rows(&[merge, " · just now"], 80);
        assert_eq!(rows, [format!("{merge} · just now")]);
        // A phrase joined with `GLUE` shows plain spaces.
        let glued = format!(" ·{GLUE}last{GLUE}one");
        assert_eq!(
            fact_rows(&["every 7d", &glued], 12),
            ["every 7d", "· last one"]
        );
        assert_eq!(
            fact_rows(&["every 7d", &glued], 40),
            ["every 7d · last one"]
        );
    }

    /// At each width: no row is a time alone, none is wider than the room,
    /// and no text is lost, also where a word and its time do not fit.
    #[test]
    fn no_row_of_a_fact_is_a_time_alone() {
        let unspaced = |s: &str| s.replace(' ', "");
        for parts in [
            vec![
                "✗ blocked: 1 required check failing (test (linux)), 2 unresolved threads",
                " · just now",
            ],
            vec!["updated 12m ago · 3 comments · data from 2m ago · detail from 1m ago"],
            vec![
                "2m ago",
                " · opened 5d ago · 2 comments · data from just now",
            ],
            vec!["since 3h ago · as of just now"],
            vec![
                "owned by ",
                "@acme/a-team-with-a-long-name",
                " (as of 2h ago)",
                ", more",
            ],
        ] {
            let whole = parts.concat();
            for room in 1..=width(&whole) + 1 {
                let rows = fact_rows(&parts, room);
                assert_eq!(
                    unspaced(&rows.concat()),
                    unspaced(&whole),
                    "{room}: {rows:?}"
                );
                for (i, row) in rows.iter().enumerate() {
                    assert!(width(row) <= room, "{room}: {rows:?}");
                    // Wide enough for each word here with its time.
                    let alone = row.trim().trim_start_matches("· ");
                    let alone = alone.trim_start_matches('(').trim_start_matches("as of ");
                    let time = alone.split_once(' ').is_some_and(|(a, b)| is_age(a, b));
                    assert!(i == 0 || room < 46 || !time, "{room}: {rows:?}");
                }
            }
        }
    }

    /// #688: wrapped rows are at most `room` cells as ratatui draws
    /// them, and they hold all of the text: no row loses its end at the
    /// screen's edge.
    #[test]
    fn wrapped_rows_are_drawn_whole() {
        let unspaced = |s: &str| s.replace(' ', "");
        for s in hostile() {
            let text = clean(&format!("{s} {s}{s} and {s}"));
            for room in [8, 9, 13, 20, 40, 80] {
                let bold = Style::new().add_modifier(Modifier::BOLD);
                let half = text.char_indices().nth(text.chars().count() / 2);
                let (a, b) = text.split_at(half.map_or(0, |(at, _)| at));
                let line = Line::from(vec![
                    Span::raw(a.to_owned()),
                    Span::styled(b.to_owned(), bold),
                ]);
                let rows = wrap_line(&line, room);
                let mut all = String::new();
                for row in &rows {
                    let cells = line_width(row);
                    assert!(cells <= room, "{text:?} at {room}: {row:?}");
                    assert_eq!(
                        paragraph_cells(row.spans.clone(), room),
                        Some(cells),
                        "{text:?} at {room}: {row:?}"
                    );
                    all.extend(row.spans.iter().map(|s| s.content.as_ref()));
                }
                assert_eq!(unspaced(&all), unspaced(&text), "{text:?} at {room}");
                let plain = wrap(&text, room);
                for row in &plain {
                    assert_eq!(
                        paragraph_cells(vec![Span::raw(row.clone())], room),
                        Some(width(row)),
                        "{text:?} at {room}: {row:?}"
                    );
                }
                assert_eq!(
                    unspaced(&plain.concat()),
                    unspaced(&text),
                    "{text:?} at {room}"
                );
            }
        }
    }

    #[test]
    fn fit_cuts_by_cells_and_pads() {
        assert_eq!(fit("abc", 5, "…"), "abc  ");
        assert_eq!(fit("abcdef", 4, "…"), "abc…");
        assert_eq!(fit("abcdef", 0, "…"), "");
        // Wide characters count as two cells and are never split.
        assert_eq!(fit("日本語テキスト", 6, "…"), "日本… ");
        assert_eq!(width(&fit("日本語テキスト", 6, "…")), 6);
        assert_eq!(right("42", 5, "…"), "   42");
    }

    /// NEX-55: rows are exact, so a count of them is the screen's count.
    #[test]
    fn styled_lines_wrap_at_words_and_keep_their_styles() {
        let word = "x".repeat(50);
        let long = Line::raw(format!("{word} {word} {word}"));
        let rows = wrap_line(&long, 80);
        assert_eq!(rows.len(), 3, "a word that does not fit starts a row");
        assert!(rows.iter().all(|r| line_width(r) <= 80));

        let bold = Style::new().add_modifier(ratatui::style::Modifier::BOLD);
        let mixed = Line::from(vec![Span::styled("head ", bold), Span::raw("a b c d e")]);
        let rows = wrap_line(&mixed, 6);
        let text: Vec<String> = rows.iter().map(|r| r.to_string()).collect();
        assert_eq!(text, ["head a", "b c d", "e"]);
        assert_eq!(rows[0].spans[0].style, bold);

        let split = wrap_line(&Line::raw("abcdefgh"), 3);
        let text: Vec<String> = split.iter().map(|r| r.to_string()).collect();
        assert_eq!(text, ["abc", "def", "gh"]);

        let wide = wrap_line(&Line::raw("日本語テキスト"), 5);
        assert!(wide.iter().all(|r| line_width(r) <= 5), "{wide:?}");
        assert_eq!(wrap_line(&Line::raw("short"), 80).len(), 1);
    }

    #[test]
    fn fit_middle_keeps_both_ends() {
        let crumb = "Needs my review › org/api-gateway#4812";
        assert_eq!(fit_middle(crumb, 60, "…"), crumb);
        assert_eq!(fit_middle(crumb, 21, "…"), "Needs my r…teway#4812");
        assert_eq!(width(&fit_middle(crumb, 21, "…")), 21);
        assert_eq!(
            fit_middle("日本語テキスト", 7, "…"),
            "日…ト",
            "wide characters are never split"
        );
        assert_eq!(fit_middle(crumb, 1, "…"), "");
    }

    #[test]
    fn control_characters_never_reach_the_screen() {
        let evil = "fix\u{1b}[2J\u{1b}]52;c;cHduZWQ=\u{7}\nbug";
        let shown = fit(evil, 40, "…");
        assert!(!shown.chars().any(char::is_control), "{shown:?}");
    }

    /// NEX-67: after cleaning, the width of the text is the sum of its code
    /// points' widths, as tmux and Terminal.app count it; so a cut or a pad
    /// by code point matches what ratatui draws, on every terminal.
    #[test]
    fn emoji_take_the_same_cells_on_every_terminal() {
        let per_char =
            |s: &str| -> usize { s.chars().map(|c| width(c.encode_utf8(&mut [0; 4]))).sum() };
        for raw in [
            "👩\u{200d}💻 at work",
            "👋🏽 hello",
            "❤\u{fe0f} thanks",
            "☺\u{fe0e} text style",
            "1\u{fe0f}\u{20e3} first",
            "🇩🇪 flag",
            "e\u{301}t\u{e9}",
        ] {
            let shown = clean(raw);
            assert_eq!(width(&shown), per_char(&shown), "{raw:?} → {shown:?}");
            let cut = fit(raw, 7, "…");
            assert_eq!(per_char(&cut), 7, "{raw:?} cut to {cut:?}");
        }
        assert_eq!(clean("👋🏽 hi"), "👋 hi");
        assert_eq!(clean("❤\u{fe0f}"), "❤");
        assert_eq!(
            clean("👩\u{200d}💻"),
            "👩 💻",
            "the joiner stays a space (NEX-35)"
        );
    }

    /// The wrap before it read only what it needs (#735).
    fn wrap_whole(line: &Line<'_>, room: usize) -> Vec<Line<'static>> {
        let room = room.max(1);
        let owned = || {
            Line::from(
                line.spans
                    .iter()
                    .map(|s| Span::styled(s.content.to_string(), line.style.patch(s.style)))
                    .collect::<Vec<_>>(),
            )
        };
        if line_width(line) <= room {
            return vec![owned()];
        }
        // Each unit ratatui draws, with its span and its cells. A row keeps
        // the units whole and the spans apart, as `owned` does: ratatui then
        // draws a row in the cells counted here.
        let cells: Vec<(&str, usize, usize)> = line
            .spans
            .iter()
            .enumerate()
            .flat_map(|(n, s)| units(s, room).map(move |(_, text, w)| (text, n, w)))
            .collect();
        let mut rows: Vec<Vec<(&str, usize)>> = Vec::new();
        let mut row: Vec<(&str, usize)> = Vec::new();
        let mut used = 0;
        let mut i = 0;
        while i < cells.len() {
            let start = i;
            while i < cells.len() && cells[i].0 != " " {
                i += 1;
            }
            let word_end = i;
            while i < cells.len() && cells[i].0 == " " {
                i += 1;
            }
            let word: usize = cells[start..word_end].iter().map(|c| c.2).sum();
            if used > 0 && used + word > room {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            for &(text, span, w) in &cells[start..i] {
                let space = text == " ";
                if !space && used > 0 && used + w > room {
                    rows.push(std::mem::take(&mut row));
                    used = 0;
                }
                // Spaces that end a row are dropped.
                if space && used >= room {
                    continue;
                }
                row.push((text, span));
                used += w;
            }
        }
        rows.push(row);
        rows.into_iter()
            .map(|cells| {
                let mut spans: Vec<Span<'static>> = Vec::new();
                let mut last = None;
                for (text, span) in cells {
                    match spans.last_mut() {
                        Some(to) if last == Some(span) => to.content.to_mut().push_str(text),
                        _ => {
                            let style = line.style.patch(line.spans[span].style);
                            spans.push(Span::styled(text.to_owned(), style));
                        }
                    }
                    last = Some(span);
                }
                // Trailing spaces carry no information.
                if let Some(last) = spans.last_mut() {
                    let trimmed = last.content.trim_end().to_owned();
                    last.content = trimmed.into();
                }
                Line::from(spans)
            })
            .collect()
    }

    /// The wrap that stops gives the first rows of the whole one, and says
    /// whether more follow.
    #[test]
    fn a_wrap_that_stops_gives_the_first_rows() {
        let words = [
            "a",
            "word",
            " ",
            "  ",
            " ",
            "longer-than-a-row-of-ten",
            "\u{65e5}\u{672c}",
            "e\u{301}",
            "\u{1f468}\u{200d}\u{1f469}",
            "\u{ff9e}",
            "\u{644}\u{627}",
            " x ",
            "",
            "\u{17d8}",
        ];
        let mut seed = 11u64;
        let mut next = move |n: usize| -> usize {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % n
        };
        for round in 0..3_000 {
            let spans: Vec<Span<'static>> = (0..1 + next(3))
                .map(|_| {
                    let text: String = (0..next(14)).map(|_| words[next(words.len())]).collect();
                    let red = Style::new().fg(ratatui::style::Color::Red);
                    Span::styled(text, if next(2) == 0 { red } else { Style::new() })
                })
                .collect();
            let line = Line::from(spans);
            for room in [0, 1, 2, 3, 7, 10, 40] {
                let whole = wrap_whole(&line, room);
                assert_eq!(wrap_line(&line, room), whole, "{round}: {room}: {line:?}");
                for most in [1, 2, 3, 5] {
                    let (rows, more) = wrap_line_to(&line, room, most);
                    let at = format!("{round}: {most} of {room}: {line:?}");
                    assert_eq!(rows[..], whole[..whole.len().min(most)], "{at}");
                    assert_eq!(more, whole.len() > most, "{at}");
                }
            }
        }
    }
}
