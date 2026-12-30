//! A PR's description as lines for a terminal (NEX-161, ADR 0027).
//!
//! pulldown-cmark reads GitHub-flavoured markdown; this writer turns its
//! events into lines of marked text. Host text is cleaned here, so a
//! front-end only styles, folds and wraps. Nothing goes silently: an HTML
//! comment and a `<details>` block become a fold whose header says what
//! it holds, and a front-end can show the text in it. The session builds
//! the lines off the UI loop, with the PR (`cache::PrView::doc`).
//!
//! Hidden characters in code blocks (NEX-243) are counted, as in a diff
//! (`text::hidden_chars`, NEX-242): `clean_code` drops them, so each line
//! that held some and each block say so. A ```suggestion block says it
//! louder: GitHub's "Commit suggestion" applies its text as it is, hidden
//! characters too.

use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::text::{clean, hidden_chars, same_on_every_terminal, shown_code};

/// How a span of text looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Plain,
    Strong,
    Emphasis,
    Struck,
    Heading,
    /// Inline code and code blocks.
    Code,
    /// The text of a link, and an image's `[image: alt]`.
    Link,
    /// Text about the text: a link's address, a table's `|`.
    Dim,
    /// An HTML comment inside a line: its text. A front-end shows a
    /// marker in its place while the description is folded.
    Comment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub mark: Mark,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Text: a front-end wraps it.
    Text,
    /// A line of a code block: never wrapped.
    Code,
    /// A thematic break.
    Rule,
    /// Before a code block that holds hidden characters (NEX-243): how
    /// many, and whether the block is a ```suggestion. Its spans are
    /// empty; `hidden_words` says it.
    Hidden { chars: usize, suggestion: bool },
    /// The header of fold `n` (`Doc::folds`); its spans are empty.
    Fold(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    /// Before the first row: indents, quote marks and the list bullet.
    pub lead: String,
    /// Before each wrapped row after the first.
    pub hang: String,
    pub spans: Vec<Span>,
    /// The outermost closed fold this line is in: folded, it does not show.
    pub hidden_by: Option<usize>,
    /// A code line: the hidden characters `clean_code` took out of it
    /// (NEX-243). 0 for other lines.
    pub hidden: usize,
}

impl Line {
    /// No text and no header: a gap between blocks.
    pub fn is_blank(&self) -> bool {
        self.kind == Kind::Text && self.spans.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldKind {
    /// `<details>`: `summary` is its `<summary>`, or empty.
    Details,
    /// An HTML comment, as PR templates leave them.
    Comment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    pub kind: FoldKind,
    pub summary: String,
    /// `<details open>`: it shows its lines also when folded.
    pub open: bool,
    /// The lines in it, nested folds' lines too.
    pub lines: usize,
}

/// GitHub's task lists: `- [x]` items done, of all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tasks {
    pub done: usize,
    pub total: usize,
}

/// A description as lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Doc {
    pub lines: Vec<Line>,
    pub folds: Vec<Fold>,
    /// `None`: no task list.
    pub tasks: Option<Tasks>,
}

impl Doc {
    /// Read `body` as GitHub reads a PR description: tables, task lists,
    /// strikethrough and alerts; a line break stays a line break. A body
    /// that is `too_deep` shows its lines as they are.
    pub fn parse(body: &str) -> Self {
        let mut w = Writer::default();
        if too_deep(body) {
            for line in body.lines() {
                w.add(Mark::Plain, &shown(line));
                w.flush();
                w.gap = line.trim().is_empty();
            }
            return w.finish();
        }
        for event in Parser::new_ext(body, options()) {
            w.event(event);
        }
        w.finish()
    }

    /// Whether folding hides anything: a fold that is closed, or text in
    /// a comment inside a line.
    pub fn has_folds(&self) -> bool {
        self.folds.iter().any(|f| !f.open)
            || self
                .lines
                .iter()
                .any(|l| l.spans.iter().any(|s| s.mark == Mark::Comment))
    }
}

/// How GitHub reads a body: tables, task lists, strikethrough and
/// alerts.
pub(crate) fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_GFM
}

/// More quote and list marks than this on one line: nobody writes them.
const LINE_MARKS: usize = 100;
/// The parser's work on such a body: its marks times its lines. About
/// 3 ms at this limit.
const DEEP_WORK: usize = 1_000_000;

/// Whether to parse `body` would take long: for each line, the parser
/// goes through every quote and list that is open, and one line can open
/// thousands. 64 KB took 0.7 s. Call it before every `Parser::new_ext`
/// on host text.
pub(crate) fn too_deep(body: &str) -> bool {
    let mut marks = 0;
    let mut lines = 0;
    for line in body.lines() {
        lines += 1;
        let n = line_marks(line);
        if n > LINE_MARKS {
            marks += n;
        }
    }
    marks * lines > DEEP_WORK
}

/// The quote and list marks a line starts with (`> - 1. text` has 3). A
/// thematic break (`- - -`) has none.
fn line_marks(line: &str) -> usize {
    let mut rest = line.trim_start().as_bytes();
    let rule = |mark: u8| rest.iter().all(|&b| b == mark || b.is_ascii_whitespace());
    if rule(b'-') || rule(b'*') {
        return 0;
    }
    let mut n = 0;
    loop {
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let after = match rest.get(digits) {
            Some(b'>') if digits == 0 => &rest[1..],
            Some(b'-' | b'*' | b'+') if digits == 0 => &rest[1..],
            Some(b'.' | b')') if digits > 0 => &rest[digits + 1..],
            _ => return n,
        };
        let quote = rest[0] == b'>';
        let text = after.trim_ascii_start();
        if !quote && !after.is_empty() && text.len() == after.len() {
            return n;
        }
        n += 1;
        rest = text;
    }
}

/// A ```suggestion block: GitHub offers to commit its text as it is.
fn is_suggestion(kind: &CodeBlockKind<'_>) -> bool {
    matches!(kind, CodeBlockKind::Fenced(info)
        if info.split_whitespace().next() == Some("suggestion"))
}

/// What a code block's hidden characters are called on screen (NEX-243):
/// "3 hidden characters"; a suggestion says that it holds them.
pub fn hidden_words(chars: usize, suggestion: bool) -> String {
    let count = if chars == 1 {
        "1 hidden character".to_owned()
    } else {
        format!("{chars} hidden characters")
    };
    if suggestion {
        format!("suggestion holds {count}")
    } else {
        count
    }
}

/// The hidden characters of one code block in a body (NEX-243).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenCode {
    /// The block's first line (its opening fence) in the body, from 0, as
    /// `str::lines` counts them.
    pub start: usize,
    /// Each line of the block that holds hidden characters, as `start`
    /// counts, with how many; in order.
    pub lines: Vec<(usize, usize)>,
    pub chars: usize,
    /// A ```suggestion block.
    pub suggestion: bool,
}

impl HiddenCode {
    pub fn words(&self) -> String {
        hidden_words(self.chars, self.suggestion)
    }

    /// The hidden characters of body line `line`, if this block has any
    /// there.
    pub fn on(&self, line: usize) -> usize {
        self.lines
            .binary_search_by_key(&line, |(l, _)| *l)
            .map_or(0, |i| self.lines[i].1)
    }
}

/// The code blocks of a markdown body (a comment, a review) that hold
/// hidden characters (NEX-243), read as `Doc::parse` reads a body. For a
/// body shown line by line: a view marks each line and says each count.
/// A body without any hidden character is not parsed; one that is
/// `too_deep` counts as one block.
pub fn hidden_code(body: &str) -> Vec<HiddenCode> {
    if hidden_chars(body, false) == 0 {
        return Vec::new();
    }
    if too_deep(body) {
        let lines: Vec<(usize, usize)> = body
            .split('\n')
            .map(|l| hidden_chars(l, false))
            .enumerate()
            .filter(|(_, n)| *n > 0)
            .collect();
        return vec![HiddenCode {
            start: 0,
            chars: lines.iter().map(|(_, n)| n).sum(),
            lines,
            suggestion: false,
        }];
    }
    let starts: Vec<usize> = std::iter::once(0)
        .chain(body.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line_of = |at: usize| starts.partition_point(|&s| s <= at).saturating_sub(1);
    let mut out = Vec::new();
    let mut open: Option<HiddenCode> = None;
    for (event, range) in Parser::new_ext(body, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                open = Some(HiddenCode {
                    start: line_of(range.start),
                    lines: Vec::new(),
                    chars: 0,
                    suggestion: is_suggestion(&kind),
                });
            }
            Event::Text(t) => {
                let Some(block) = open.as_mut() else {
                    continue;
                };
                let first = line_of(range.start);
                for (k, l) in t.split('\n').enumerate() {
                    let n = hidden_chars(l, false);
                    if n == 0 {
                        continue;
                    }
                    block.chars += n;
                    match block.lines.last_mut() {
                        Some((at, c)) if *at == first + k => *c += n,
                        _ => block.lines.push((first + k, n)),
                    }
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some(block) = open.take().filter(|b| b.chars > 0) {
                    out.push(block);
                }
            }
            _ => {}
        }
    }
    out
}

/// The code blocks with hidden characters of a PR's comments and reviews
/// (NEX-243), found off the UI loop with the PR (`cache::PrView::code`):
/// a view draws these bodies line by line, and builds some of their rows
/// every second. Only bodies that have such a block are in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodiesCode {
    /// Review thread comments, by `db_id`.
    pub thread_comments: std::collections::HashMap<u64, Vec<HiddenCode>>,
    /// Conversation comments, by `db_id`.
    pub comments: std::collections::HashMap<u64, Vec<HiddenCode>>,
    /// Reviews, by author and time.
    pub reviews: std::collections::HashMap<(Option<String>, Option<i64>), Vec<HiddenCode>>,
}

/// All hidden characters in a body's code blocks (`hidden_code`): what
/// a record's cleaned text leaves out of its code.
pub fn code_hidden_chars(body: &str) -> usize {
    hidden_code(body).iter().map(|b| b.chars).sum()
}

/// Text as it shows: cleaned, the same width on every terminal.
fn shown(s: &str) -> String {
    same_on_every_terminal(&clean(s))
}

/// A list item, or a block quote: what goes before its lines.
#[derive(Debug)]
enum Block {
    Quote,
    Item { bullet: String, used: bool },
}

/// The quotes, lists and folds that indent a line, at most: each line
/// holds its indent, so 16 KB of `>` before 16 KB of short lines made
/// 260 MB. Deeper text shows at this depth.
const NEST_MAX: usize = 32;

#[derive(Debug, Default)]
struct Writer {
    doc: Doc,
    /// The line being built.
    spans: Vec<Span>,
    marks: Vec<Mark>,
    blocks: Vec<Block>,
    /// How many of `blocks`, from the first, a line has shown.
    begun: usize,
    /// Each open list's next number; `None`: bullets.
    lists: Vec<Option<u64>>,
    /// Open folds, outermost first: the fold, and its first line.
    folds: Vec<(usize, usize)>,
    /// A gap goes before the next line.
    gap: bool,
    /// The code block being read.
    code: Option<String>,
    /// It is a ```suggestion block.
    suggestion: bool,
    /// The image being read: its alt text and address.
    image: Option<(String, String)>,
    /// The `<summary>` being read.
    summary: Option<String>,
    /// The HTML comment being read, and whether it sits inside a line.
    comment: Option<(String, bool)>,
    /// Cells so far in the table row.
    cells: usize,
    tasks: Tasks,
}

impl Writer {
    fn mark(&self) -> Mark {
        self.marks.last().copied().unwrap_or(Mark::Plain)
    }

    fn add(&mut self, mark: Mark, text: &str) {
        if text.is_empty() {
            return;
        }
        match self.spans.last_mut() {
            Some(last) if last.mark == mark => last.text.push_str(text),
            _ => self.spans.push(Span {
                mark,
                text: text.to_owned(),
            }),
        }
    }

    /// The outermost closed fold that holds the next line.
    fn hidden_by(&self) -> Option<usize> {
        self.folds
            .iter()
            .map(|(f, _)| *f)
            .find(|f| !self.doc.folds[*f].open)
    }

    fn prefix(&mut self) -> (String, String) {
        // A fold's lines sit under its header.
        let folds = self.folds.len().min(NEST_MAX);
        let mut lead = "  ".repeat(folds);
        let mut hang = lead.clone();
        for b in self.blocks.iter().take(NEST_MAX - folds) {
            match b {
                Block::Quote => {
                    lead.push_str("> ");
                    hang.push_str("> ");
                }
                Block::Item { bullet, used } => {
                    let blank = " ".repeat(bullet.len());
                    lead.push_str(if *used { &blank } else { bullet });
                    hang.push_str(&blank);
                }
            }
        }
        // The blocks before `begun` are used: a line in many of them does
        // not walk them again.
        for b in &mut self.blocks[self.begun..] {
            if let Block::Item { used, .. } = b {
                *used = true;
            }
        }
        self.begun = self.blocks.len();
        (lead, hang)
    }

    fn end_block(&mut self) {
        self.blocks.pop();
        self.begun = self.begun.min(self.blocks.len());
    }

    fn push(&mut self, kind: Kind, spans: Vec<Span>) {
        if std::mem::take(&mut self.gap) && self.doc.lines.last().is_some_and(|l| !l.is_blank()) {
            self.doc.lines.push(Line {
                kind: Kind::Text,
                lead: String::new(),
                hang: String::new(),
                spans: Vec::new(),
                hidden_by: self.hidden_by(),
                hidden: 0,
            });
        }
        let (lead, hang) = self.prefix();
        self.doc.lines.push(Line {
            kind,
            lead,
            hang,
            spans,
            hidden_by: self.hidden_by(),
            hidden: 0,
        });
    }

    /// End the line being built, if it holds anything.
    fn flush(&mut self) {
        if self.spans.iter().all(|s| s.text.trim().is_empty()) {
            self.spans.clear();
            return;
        }
        let mut spans = std::mem::take(&mut self.spans);
        if let Some(last) = spans.last_mut() {
            let end = last.text.trim_end().len();
            last.text.truncate(end);
        }
        self.push(Kind::Text, spans);
    }

    fn open_fold(&mut self, kind: FoldKind, open: bool) {
        self.flush();
        let n = self.doc.folds.len();
        self.doc.folds.push(Fold {
            kind,
            summary: String::new(),
            open,
            lines: 0,
        });
        self.push(Kind::Fold(n), Vec::new());
        self.folds.push((n, self.doc.lines.len()));
    }

    fn close_fold(&mut self) {
        self.flush();
        if let Some((n, start)) = self.folds.pop() {
            self.doc.folds[n].lines = self.doc.lines.len() - start;
            self.gap = true;
        }
    }

    fn text(&mut self, t: &str) {
        if let Some(code) = &mut self.code {
            code.push_str(t);
        } else if let Some((alt, _)) = &mut self.image {
            alt.push_str(t);
        } else if let Some(s) = &mut self.summary {
            s.push_str(t);
        } else {
            self.add(self.mark(), &shown(t));
        }
    }

    fn event(&mut self, event: Event<'_>) {
        // Text in a comment is HTML until `-->`, whatever markdown sees.
        if self.comment.is_some() {
            match event {
                Event::Html(t) | Event::InlineHtml(t) | Event::Text(t) | Event::Code(t) => {
                    return self.html(&t, true);
                }
                Event::SoftBreak | Event::HardBreak => return self.html("\n", true),
                _ => {}
            }
        }
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => self.text(&t),
            Event::Code(t) if self.image.is_some() || self.summary.is_some() => self.text(&t),
            Event::Code(t) => self.add(Mark::Code, &shown(&t)),
            Event::InlineMath(t) | Event::DisplayMath(t) => self.text(&t),
            Event::Html(t) => self.html(&t, true),
            Event::InlineHtml(t) => self.html(&t, false),
            Event::FootnoteReference(t) => self.text(&format!("[^{t}]")),
            Event::SoftBreak | Event::HardBreak => match &mut self.summary {
                Some(s) => s.push(' '),
                None => self.flush(),
            },
            Event::Rule => {
                self.flush();
                self.push(Kind::Rule, Vec::new());
                self.gap = true;
            }
            Event::TaskListMarker(done) => {
                self.tasks.total += 1;
                if done {
                    self.tasks.done += 1;
                }
                self.add(Mark::Plain, if done { "[x] " } else { "[ ] " });
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {}
            Tag::Heading { .. } => {
                self.flush();
                self.gap = true;
                self.marks.push(Mark::Heading);
            }
            Tag::BlockQuote(kind) => {
                self.flush();
                self.blocks.push(Block::Quote);
                // GitHub's alerts (`> [!NOTE]`) show their kind.
                let title = match kind {
                    None => None,
                    Some(BlockQuoteKind::Note) => Some("Note"),
                    Some(BlockQuoteKind::Tip) => Some("Tip"),
                    Some(BlockQuoteKind::Important) => Some("Important"),
                    Some(BlockQuoteKind::Warning) => Some("Warning"),
                    Some(BlockQuoteKind::Caution) => Some("Caution"),
                };
                if let Some(title) = title {
                    self.add(Mark::Strong, title);
                    self.flush();
                }
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                self.code = Some(String::new());
                self.suggestion = is_suggestion(&kind);
            }
            Tag::HtmlBlock => self.flush(),
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
            }
            Tag::Item => {
                self.flush();
                let bullet = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let b = format!("{n}. ");
                        *n += 1;
                        b
                    }
                    _ => "- ".to_owned(),
                };
                self.blocks.push(Block::Item {
                    bullet,
                    used: false,
                });
            }
            Tag::Table(_) => self.flush(),
            Tag::TableHead => {
                self.cells = 0;
                self.marks.push(Mark::Strong);
            }
            Tag::TableRow => self.cells = 0,
            Tag::TableCell => {
                if self.cells > 0 {
                    self.add(Mark::Dim, " | ");
                }
                self.cells += 1;
            }
            Tag::Emphasis => self.marks.push(Mark::Emphasis),
            Tag::Strong => self.marks.push(Mark::Strong),
            Tag::Strikethrough => self.marks.push(Mark::Struck),
            Tag::Link { .. } => self.marks.push(Mark::Link),
            Tag::Image { dest_url, .. } => self.image = Some((String::new(), dest_url.to_string())),
            Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Superscript
            | Tag::Subscript
            | Tag::MetadataBlock(_) => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.flush();
                self.gap = true;
            }
            TagEnd::Heading(_) => {
                self.marks.pop();
                self.flush();
                self.gap = true;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.end_block();
                self.gap = true;
            }
            TagEnd::CodeBlock => {
                let code = self.code.take().unwrap_or_default();
                let lines: Vec<&str> = code
                    .strip_suffix('\n')
                    .unwrap_or(&code)
                    .split('\n')
                    .collect();
                let hidden: Vec<usize> = lines.iter().map(|l| hidden_chars(l, false)).collect();
                let chars: usize = hidden.iter().sum();
                if chars > 0 {
                    let suggestion = self.suggestion;
                    self.push(Kind::Hidden { chars, suggestion }, Vec::new());
                }
                for (l, hidden) in lines.into_iter().zip(hidden) {
                    let spans = vec![Span {
                        mark: Mark::Code,
                        text: shown_code(l),
                    }];
                    self.push(Kind::Code, spans);
                    if let Some(line) = self.doc.lines.last_mut() {
                        line.hidden = hidden;
                    }
                }
                self.gap = true;
            }
            TagEnd::HtmlBlock => self.flush(),
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                // A nested list ends inside its item: no gap there.
                self.gap = self.lists.is_empty();
            }
            TagEnd::Item => {
                self.flush();
                // An empty item still shows its bullet.
                if let Some(Block::Item { used: false, .. }) = self.blocks.last() {
                    self.push(Kind::Text, Vec::new());
                }
                self.end_block();
            }
            TagEnd::Table => self.gap = true,
            TagEnd::TableHead => {
                self.marks.pop();
                self.flush();
            }
            TagEnd::TableRow => self.flush(),
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link => {
                self.marks.pop();
            }
            TagEnd::Image => {
                if let Some((alt, url)) = self.image.take() {
                    let alt = shown(alt.trim());
                    let label = if alt.is_empty() {
                        "[image]".to_owned()
                    } else {
                        format!("[image: {alt}]")
                    };
                    self.add(Mark::Link, &label);
                    self.add(Mark::Dim, &format!(" {}", shown(&url)));
                }
            }
            TagEnd::TableCell
            | TagEnd::FootnoteDefinition
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::MetadataBlock(_) => {}
        }
    }

    /// Raw HTML: comments, the tags that fold or break lines, and text.
    /// A tag is markup, not text: other tags go, their text stays.
    fn html(&mut self, mut rest: &str, block: bool) {
        loop {
            if let Some((text, _)) = &mut self.comment {
                match rest.find("-->") {
                    Some(i) => {
                        text.push_str(&rest[..i]);
                        rest = &rest[i + 3..];
                        self.end_comment();
                        continue;
                    }
                    None => {
                        text.push_str(rest);
                        return;
                    }
                }
            }
            let Some(i) = rest.find('<') else {
                return self.html_text(rest);
            };
            self.html_text(&rest[..i]);
            rest = &rest[i..];
            if let Some(after) = rest.strip_prefix("<!--") {
                let inline = !block || self.spans.iter().any(|s| !s.text.trim().is_empty());
                self.comment = Some((String::new(), inline));
                rest = after;
                continue;
            }
            match rest.find('>') {
                Some(j) => {
                    self.tag(&rest[1..j]);
                    rest = &rest[j + 1..];
                }
                None => return self.html_text(rest),
            }
        }
    }

    /// Text between tags: white space folds to one space, as in a browser.
    fn html_text(&mut self, t: &str) {
        if t.is_empty() {
            return;
        }
        let folded: String = t
            .split(|c: char| c.is_whitespace())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let lead = t.starts_with(char::is_whitespace) && !self.spans.is_empty();
        let tail = t.ends_with(char::is_whitespace) && !folded.is_empty();
        let text = format!(
            "{}{folded}{}",
            if lead { " " } else { "" },
            if tail { " " } else { "" }
        );
        if text.trim().is_empty() && self.summary.is_none() && self.spans.is_empty() {
            return;
        }
        self.text(&text);
    }

    fn end_comment(&mut self) {
        let Some((text, inline)) = self.comment.take() else {
            return;
        };
        if inline {
            let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
            self.add(Mark::Comment, &shown(&folded));
            return;
        }
        self.open_fold(FoldKind::Comment, false);
        let lines: Vec<&str> = text
            .trim_matches(|c| c == '\n' || c == '\r')
            .lines()
            .collect();
        for l in lines {
            let spans = vec![Span {
                mark: Mark::Dim,
                text: shown(l.trim_end()),
            }];
            self.push(Kind::Text, spans);
        }
        self.close_fold();
    }

    fn tag(&mut self, inner: &str) {
        let closing = inner.starts_with('/');
        let body = inner.trim_start_matches('/');
        let name: String = body
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let attrs = &body[name.len()..];
        let toggle = |w: &mut Self, mark: Mark| {
            if closing {
                if w.marks.last() == Some(&mark) {
                    w.marks.pop();
                }
            } else {
                w.marks.push(mark);
            }
        };
        match name.as_str() {
            "details" if !closing => {
                let open = attr(attrs, "open").is_some();
                self.open_fold(FoldKind::Details, open);
            }
            "details" => {
                if self
                    .folds
                    .last()
                    .is_some_and(|(n, _)| self.doc.folds[*n].kind == FoldKind::Details)
                {
                    self.close_fold();
                }
            }
            "summary" if !closing => self.summary = Some(String::new()),
            "summary" => {
                let Some(s) = self.summary.take() else {
                    return;
                };
                let s = shown(&s.split_whitespace().collect::<Vec<_>>().join(" "));
                match self.folds.last() {
                    Some((n, _)) if self.doc.folds[*n].summary.is_empty() => {
                        self.doc.folds[*n].summary = s;
                    }
                    // A summary outside a `<details>` is text.
                    _ => {
                        self.add(self.mark(), &s);
                        self.flush();
                    }
                }
            }
            "img" if !closing => {
                let alt = attr(attrs, "alt").unwrap_or_default();
                let src = attr(attrs, "src").unwrap_or_default();
                let alt = shown(alt.trim());
                let label = if alt.is_empty() {
                    "[image]".to_owned()
                } else {
                    format!("[image: {alt}]")
                };
                self.add(Mark::Link, &label);
                if !src.is_empty() {
                    self.add(Mark::Dim, &format!(" {}", shown(&src)));
                }
            }
            "br" | "p" | "div" | "li" | "tr" | "ul" | "ol" | "table" | "hr" | "h1" | "h2"
            | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre" => self.flush(),
            "b" | "strong" => toggle(self, Mark::Strong),
            "i" | "em" => toggle(self, Mark::Emphasis),
            "code" | "kbd" => toggle(self, Mark::Code),
            "s" | "del" | "strike" => toggle(self, Mark::Struck),
            _ => {}
        }
    }

    fn finish(mut self) -> Doc {
        // An open comment or tag hides the rest of the text on GitHub:
        // here it ends as a fold, with that text in it.
        if self.comment.is_some() {
            self.end_comment();
        }
        if let Some(s) = self.summary.take() {
            self.add(Mark::Plain, &shown(&s));
        }
        while !self.folds.is_empty() {
            self.close_fold();
        }
        self.flush();
        while self.doc.lines.last().is_some_and(Line::is_blank) {
            self.doc.lines.pop();
        }
        self.doc.tasks = (self.tasks.total > 0).then_some(self.tasks);
        self.doc
    }
}

/// The value of attribute `name` in a tag's attributes; `Some("")` for
/// one with no value (`open`).
fn attr(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let key_end = rest
            .find(|c: char| c.is_whitespace() || c == '=' || c == '/')
            .unwrap_or(rest.len());
        let key = &rest[..key_end];
        rest = rest[key_end..].trim_start();
        let value = if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let (v, next) = match after.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let body = &after[1..];
                    let end = body.find(q).unwrap_or(body.len());
                    (&body[..end], body.get(end + 1..).unwrap_or(""))
                }
                _ => {
                    let end = after.find(char::is_whitespace).unwrap_or(after.len());
                    (&after[..end], &after[end..])
                }
            };
            rest = next;
            v
        } else {
            ""
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(value.to_owned());
        }
    }
}

#[cfg(test)]
mod tests;
