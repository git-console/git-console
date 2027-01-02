//! Glyphs and styles. Views take every glyph from here, never from a literal
//! (ADR 0005). Borders count as glyphs. Colour is only an extra cue: every
//! state also has its own glyph (WCAG 1.4.1). `NO_COLOR` turns colour off.

use gic_core::config::{IconSet, Palette, ThemeName};
use gic_core::review::ReviewNow;
use gic_core::syntax::{Colour as SyntaxColour, Role};
use gic_proto::{CiState, ReviewDecision};
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::Block;

use crate::themes::Scheme;

/// Borders for consoles without box-drawing characters.
const ASCII_BORDER: border::Set<'static> = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

/// The glyphs a view can draw. Every glyph is one cell wide in a normal
/// terminal. The unicode set also avoids East Asian Ambiguous glyphs, which
/// terminals set to "ambiguous = wide" (common with CJK) draw two cells
/// wide; only the box-drawing border and rule remain, as in every TUI
/// (NEX-55). `icons = "ascii"` avoids them too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icons {
    /// Marks the selected row in a list.
    pub cursor: &'static str,
    pub border: border::Set<'static>,
    /// A horizontal rule, for title lines.
    pub rule: &'static str,
    pub ok: &'static str,
    pub bad: &'static str,
    pub error: &'static str,
    pub pending: &'static str,
    pub expected: &'static str,
    /// Reviewers approved, but GitHub gives no review decision (NEX-151).
    pub approved: &'static str,
    /// After GitHub's approved, when every approval is a bot's (NEX-248).
    pub by_bots: &'static str,
    /// The PR's head conflicts with its base (NEX-160).
    pub conflict: &'static str,
    /// Before the lines a PR removes (NEX-160).
    pub minus: &'static str,
    /// The host reported nothing (no checks, no review decision).
    pub none: &'static str,
    /// An issue closed as a duplicate (NEX-422).
    pub duplicate: &'static str,
    /// Not fetched yet: we do not know.
    pub unknown: &'static str,
    pub sort_desc: &'static str,
    /// An order with the smaller value first (NEX-159).
    pub sort_asc: &'static str,
    pub ellipsis: &'static str,
    /// More rows follow (the preview's edge, #642).
    pub more: &'static str,
    /// Between the parts of the breadcrumb.
    pub crumb: &'static str,
    /// After a pre-release's tag name (NEX-65). Not one cell in ascii.
    pub pre: &'static str,
    /// A file marked viewed on GitHub (NEX-156): `V` in both sets, faint;
    /// in warn when the file changed since (NEX-285).
    pub viewed: &'static str,
    /// The PR view's Journey line from its last stage to now, while its
    /// release waits (NEX-385). `╌`, not the mockup's `┄`, which is East
    /// Asian Ambiguous.
    pub not_yet: &'static str,
    /// Before a fold that hides lines, and one that shows them (NEX-161).
    pub folded: &'static str,
    pub unfolded: &'static str,
    /// Before the rest of a wrapped line (NEX-177).
    pub wrapped: &'static str,
    /// Beside a line of code with characters that do not show (NEX-242).
    pub hidden: &'static str,
    /// A row a sync changed, until it is selected (NEX-255). In the ascii
    /// set no other glyph of a row is `$`.
    pub mark: &'static str,
    /// After a count that went up, and one that went down (NEX-268). `⇡`
    /// and `⇣`, not the mockup's `↑` and `↓`, which are East Asian
    /// Ambiguous.
    pub up: &'static str,
    pub down: &'static str,
    /// A bar per hour (NEX-262), from none (a space) to the most. The
    /// unicode blocks are East Asian Ambiguous: the one exception to
    /// NEX-55, chosen by the founder (ADR 0005).
    pub bars: &'static [&'static str],
    /// An hour not read: no count, never 0 (NEX-262).
    pub not_read: &'static str,
    /// The activity heatmap's levels (NEX-263), from none (a space) to
    /// the most. The unicode shades are East Asian Ambiguous, as `bars`:
    /// the founder chose them (NEX-263); ascii ` .oO@`.
    pub shades: &'static [&'static str],
    /// The diff's overview rail (NEX-258): where the screen is, a stretch
    /// with nothing to mark, and one that adds and removes lines.
    pub rail_here: &'static str,
    /// A file in the diff's tree with some of its hunks seen (NEX-258);
    /// all seen is `ok`, none `expected`. `◒`, not `◐`, which is East
    /// Asian Ambiguous.
    pub partly: &'static str,
    pub rail_track: &'static str,
    pub rail_both: &'static str,
    /// Open PRs that close the same issue (NEX-261). `≃`, not the
    /// mockup's `≈`, which is East Asian Ambiguous.
    pub same_issue: &'static str,
    /// The diff's hunk rail (NEX-295, founder 2026-11-03: D1 a): beside
    /// each line of the current hunk, and of the other hunks. `▌` is East
    /// Asian Ambiguous, as `bars`: the founder chose it; ascii `|` `:`.
    pub hunk_here: &'static str,
    pub hunk_track: &'static str,
    /// A line of code that moved, in place of its sign (NEX-300, founder
    /// 2026-11-03: D7 a); ascii `>`.
    pub moved: &'static str,
    /// A followed change (NEX-438). `✶`, not `★`, which is East Asian
    /// Ambiguous.
    pub star: &'static str,
    /// Around the chosen one of a row of choices (the `:theme` picker's
    /// depths and modes, founder 2026-11-05): `‹hard›`.
    pub chosen: [&'static str; 2],
    /// The ascii set: its pass mark `+` reads as a wait beside `+18m`, so
    /// the PR view's Journey line says CI in words (NEX-385).
    pub ascii: bool,
}

/// The cells of a change's path: done, now, off, later, not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathIcons {
    pub done: &'static str,
    pub now: &'static str,
    pub off: &'static str,
    pub later: &'static str,
    pub unknown: &'static str,
}

impl Icons {
    /// The cells of a change's path (NEX-438), from the set's own CI
    /// glyphs (review of #887): done is ok, now is pending, off is bad,
    /// later is expected, so a cell and the row's C and R columns never
    /// say two things with one glyph. Each differs without colour.
    pub fn path(&self) -> PathIcons {
        PathIcons {
            done: self.ok,
            now: self.pending,
            off: self.bad,
            later: self.expected,
            unknown: self.unknown,
        }
    }

    pub fn for_set(set: IconSet) -> Self {
        let unicode = Self {
            cursor: "›",
            border: border::PLAIN,
            rule: "─",
            ok: "✓",
            bad: "✗",
            error: "!",
            pending: "◉",
            expected: "◦",
            approved: "☑",
            by_bots: "ᵇ",
            conflict: "↯",
            minus: "−",
            none: "-",
            duplicate: "=",
            unknown: "?",
            sort_desc: "▾",
            sort_asc: "▴",
            ellipsis: "⋯",
            more: "▾",
            crumb: "›",
            pre: "ᵖ",
            viewed: "V",
            not_yet: "╌",
            folded: "▸",
            unfolded: "▾",
            wrapped: "↪",
            hidden: "◌",
            mark: "✦",
            up: "⇡",
            down: "⇣",
            bars: &[" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"],
            not_read: "⋅",
            same_issue: "≃",
            shades: &[" ", "░", "▒", "▓", "█"],
            rail_here: "┃",
            partly: "◒",
            // `⋅`, not `·`, which is East Asian Ambiguous (ADR 0005).
            rail_track: "⋅",
            rail_both: "~",
            hunk_here: "▌",
            hunk_track: "╎",
            moved: "⇄",
            star: "✶",
            chosen: ["‹", "›"],
            ascii: false,
        };
        match set {
            IconSet::Unicode => unicode,
            // nf-fa-chevron_right. It needs a Nerd Font, so it is opt-in.
            IconSet::Nerd => Self {
                cursor: "\u{f054}",
                ..unicode
            },
            IconSet::Ascii => Self {
                cursor: ">",
                border: ASCII_BORDER,
                rule: "-",
                ok: "+",
                bad: "x",
                error: "!",
                pending: "*",
                expected: "o",
                approved: "a",
                // Not `*`: that is CI running in this set.
                by_bots: "b",
                conflict: "X",
                minus: "-",
                none: "-",
                duplicate: "=",
                unknown: "?",
                sort_desc: "v",
                sort_asc: "^",
                ellipsis: "~",
                more: "v",
                crumb: ">",
                pre: "+pre",
                viewed: "V",
                not_yet: ".",
                folded: ">",
                unfolded: "v",
                wrapped: ">",
                hidden: "%",
                // Not `*`: that is CI running in this set (review of #1001).
                mark: "$",
                up: "^",
                down: "v",
                bars: &[" ", ".", ":", "-", "=", "+", "*", "#"],
                not_read: "?",
                same_issue: "~",
                shades: &[" ", ".", "o", "O", "@"],
                rail_here: "#",
                partly: "~",
                rail_track: ".",
                rail_both: "~",
                hunk_here: "|",
                hunk_track: ":",
                moved: ">",
                // `*` is CI running in this set (review of #863).
                star: "&",
                chosen: ["<", ">"],
                ascii: true,
            },
        }
    }
}

/// Whether the terminal's background is dark or light (NEX-61).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    Dark,
    Light,
}

impl Background {
    pub fn name(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

/// The background tints of changed diff lines (NEX-61): one behind a
/// changed line's code, a stronger one behind its changed words. GitHub's
/// own diff colours (Primer `diffBlob`); the dark ones are blended over
/// GitHub's dark background, as gic knows only dark or light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tints {
    pub added: Color,
    pub added_word: Color,
    pub removed: Color,
    pub removed_word: Color,
    /// Behind code that moved (NEX-300, founder 2026-11-03: D7): faint,
    /// 13% of the `new` tone, 8% on light. The colour-blind palette, whose blue is
    /// the added lines', takes a neutral one.
    pub moved: Color,
}

/// `0xRRGGBB` as a 24-bit colour.
const fn rgb(v: u32) -> Color {
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// A colour's RGB: its own, or the xterm default of a named one. The
/// terminal's palette can differ; a tint is a low share over the
/// background, so near enough (NEX-255).
fn rgb_of(c: Color) -> Option<[u8; 3]> {
    Some(match c {
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Red => [205, 0, 0],
        Color::Green => [0, 205, 0],
        Color::Yellow => [205, 205, 0],
        Color::Blue => [0, 0, 238],
        Color::Magenta => [205, 0, 205],
        Color::Cyan => [0, 205, 205],
        Color::LightRed => [255, 85, 85],
        Color::LightGreen => [85, 255, 85],
        Color::LightYellow => [255, 255, 85],
        Color::LightBlue => [92, 92, 255],
        Color::LightMagenta => [255, 85, 255],
        Color::LightCyan => [85, 255, 255],
        _ => return None,
    })
}

/// `a` over `b` at `alpha` (0: `b`, 1: `a`), per sRGB channel.
pub(crate) fn blend(a: [u8; 3], b: [u8; 3], alpha: f64) -> [u8; 3] {
    let mut out = [0; 3];
    for i in 0..3 {
        let v = f64::from(a[i]) * alpha + f64::from(b[i]) * (1.0 - alpha);
        out[i] = v.round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// WCAG 2 relative luminance of an sRGB colour.
fn luminance(c: [u8; 3]) -> f64 {
    let lin = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// WCAG 2 contrast ratio of two colours, 1 to 21.
pub(crate) fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// The terminal's background colour, as it answered OSC 11 (NEX-252):
/// `kind` picks the tints and hues; `rgb` and the text colour `fg` (OSC
/// 10), when it said that too, give the neutral tones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backdrop {
    pub kind: Background,
    pub rgb: [u8; 3],
    pub fg: Option<[u8; 3]>,
}

/// The terminal's text and background colours, both from its answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colours {
    pub fg: [u8; 3],
    pub bg: [u8; 3],
}

impl Backdrop {
    /// Both colours, when the terminal said both.
    pub fn colours(&self) -> Option<Colours> {
        Some(Colours {
            fg: self.fg?,
            bg: self.rgb,
        })
    }
}

/// Styles and glyphs for one run. Views take every style from a role
/// here, never a literal colour (`docs/specs/design.md`).
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub icons: Icons,
    /// Values, row titles, code: the terminal's own text colour.
    pub body: Style,
    /// A view's title: body text in bold, the one element in focus
    /// (NEX-252, NEX-286). Never with a colour: terminals draw an ANSI
    /// colour in bold as its bright variant.
    pub title: Style,
    /// A key in a hint; its label is `muted`.
    pub key: Style,
    /// The selected row: a selection tone behind it, or reverse video
    /// when the tones are not known.
    pub selected: Style,
    /// Labels and metadata: repo, number, author, age. At least 4.5:1 on
    /// the background and on the selection, where the tones are known.
    pub muted: Style,
    /// The least important text: column heads, the separators between
    /// hints. At least 3:1. A group's name takes [`Theme::head`].
    pub faint: Style,
    /// Separators and borders.
    pub rule: Style,
    /// Behind chips and panels.
    pub surface: Style,
    /// The one accent: the active tab, the cursor bar, links.
    pub accent: Style,
    pub good: Style,
    /// Only for data that may be incomplete or untrue (NEX-157): stale,
    /// cut, not known. Never for "new" or for key feedback.
    pub warn: Style,
    pub alert: Style,
    /// New since the user last looked (NEX-157).
    pub new: Style,
    /// Worth a look, not a problem: a force push, a change with no PR, a
    /// check that passed on retry (NEX-157, NEX-231).
    pub notable: Style,
    /// Running or waiting: CI that runs, a check or a merge queue that
    /// waits, an open thread (NEX-231). A fact, not a doubt: never `warn`.
    /// The same colour as `new`, as both share the pending glyph.
    pub pending: Style,
    /// Text that matches the `/` filter: underlined, so it shows without
    /// colour too (ADR 0005).
    pub matched: Style,
    /// Diff lines (NEX-29). The `+` and `-` markers tell them apart
    /// without colour.
    pub added: Style,
    pub removed: Style,
    pub hunk: Style,
    /// Diff syntax colour is on (NEX-72): not with `NO_COLOR`, not in the
    /// ascii set.
    pub syntax: bool,
    /// `[ui] motion` (NEX-255): whether a changed row's tint fades.
    pub motion: gic_core::config::Motion,
    /// The facts every role comes from (`apply`); private, so a role
    /// never goes stale. The terminal's background (NEX-61): from
    /// `[ui] background` (`mode`), or with `auto` from the terminal's
    /// answer (`heard`) once the probe is read, before keys. `None` is
    /// unknown: draw no tint, never guess.
    background: Option<Background>,
    /// The terminal's text and background colours, when it said both
    /// (NEX-252) and the mode is `auto`. `None`: the tones fall back to
    /// `DIM` and reverse video.
    colours: Option<Colours>,
    /// `[ui] background`: `auto` takes the terminal's answer; `dark` and
    /// `light` say the kind and give no colours.
    mode: gic_core::config::Background,
    /// What the terminal said, kept in every mode, so `auto` takes it at
    /// once (the `:theme` picker's `b`).
    heard: Heard,
    heard_colours: Option<Colours>,
    /// Colour is on and the terminal draws 24-bit colour (`COLORTERM`).
    truecolor: bool,
    /// The colour-blind palette is on (NEX-85).
    colorblind: bool,
    /// Colour is on: `NO_COLOR` is not set.
    color: bool,
    /// `[ui] theme` (NEX-256): a built-in palette, or the terminal's own.
    look: ThemeName,
    /// `[ui] transparent`: a built-in palette leaves the background to
    /// the terminal.
    transparent: bool,
    /// The built-in palette in use: only with colour and 24-bit colour.
    /// Its variant follows the background, dark until it is known.
    scheme: Option<Scheme>,
    /// New at each change of the roles: a view that keeps styled rows
    /// builds them again when it differs (NEX-256).
    stamp: u32,
}

/// What the terminal said about its background (`:doctor`, the
/// `:theme` picker).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// gic did not ask: `[ui] background` was set, or the terminal may
    /// not be asked (`terminal::may_ask_background`).
    NotAsked,
    /// Asked, and no answer came, or none that gic could read.
    NoAnswer,
    Answered(Background),
}

/// The neutral tones of one background (NEX-252).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tones {
    muted: [u8; 3],
    faint: [u8; 3],
    rule: [u8; 3],
    surface: [u8; 3],
    selection: [u8; 3],
}

/// Contrast targets (WCAG 2): muted text 4.5:1, faint text 3:1. A small
/// margin keeps rounding from dropping a tone under the line.
const MUTED_CONTRAST: f64 = 4.6;
const FAINT_CONTRAST: f64 = 3.1;

impl Theme {
    /// A section's or a group's name: `WAITING ON ME`, `CHECKS`, a day's
    /// head. It says what the rows under it are, so it is read, not only
    /// seen: at least 4.5:1, as `muted` (#29). Column heads stay `faint`.
    pub fn head(&self) -> Style {
        self.muted
    }

    /// `color: false` when `NO_COLOR` is set; glyphs still tell every state.
    pub fn new(set: IconSet, color: bool) -> Self {
        let mut theme = Self {
            icons: Icons::for_set(set),
            body: Style::new(),
            title: Style::new().add_modifier(Modifier::BOLD),
            key: Style::new(),
            selected: Style::new(),
            muted: Style::new(),
            faint: Style::new(),
            rule: Style::new(),
            surface: Style::new(),
            accent: Style::new(),
            good: Style::new(),
            warn: Style::new(),
            alert: Style::new(),
            new: Style::new(),
            notable: Style::new(),
            pending: Style::new(),
            matched: Style::new(),
            added: Style::new(),
            removed: Style::new(),
            hunk: Style::new(),
            syntax: color && set != IconSet::Ascii,
            motion: gic_core::config::Motion::default(),
            background: None,
            colours: None,
            mode: gic_core::config::Background::Auto,
            heard: Heard::NotAsked,
            heard_colours: None,
            truecolor: false,
            colorblind: false,
            color,
            look: ThemeName::Terminal,
            transparent: false,
            scheme: None,
            stamp: 0,
        };
        theme.apply();
        theme
    }

    /// `[ui] theme` and `[ui] transparent` (NEX-256).
    pub fn look(mut self, name: ThemeName, transparent: bool) -> Self {
        self.transparent = transparent;
        self.set_look(name);
        self
    }

    /// Change the theme, as the `:theme` picker does while it previews.
    pub fn set_look(&mut self, name: ThemeName) {
        self.look = name;
        self.apply();
    }

    /// `[ui] transparent`, as the `:theme` picker's `t` changes it.
    pub fn set_transparent(&mut self, on: bool) {
        self.transparent = on;
        self.apply();
    }

    /// `[ui] background` (founder, 2026-11-05): `dark` and `light` say
    /// the kind and give no colours, as at start; `auto` takes what the
    /// terminal said.
    pub fn set_mode(&mut self, mode: gic_core::config::Background) {
        self.mode = mode;
        self.resolve();
    }

    /// `set_mode` for a theme being built.
    pub fn with_mode(mut self, mode: gic_core::config::Background) -> Self {
        self.set_mode(mode);
        self
    }

    /// `[ui] background` as in use now.
    pub fn mode(&self) -> gic_core::config::Background {
        self.mode
    }

    /// What the terminal said about its background.
    pub fn heard(&self) -> Heard {
        self.heard
    }

    /// The background from the mode and the terminal's answer.
    fn resolve(&mut self) {
        use gic_core::config::Background as Mode;
        (self.background, self.colours) = match (self.mode, self.heard) {
            (Mode::Dark, _) => (Some(Background::Dark), None),
            (Mode::Light, _) => (Some(Background::Light), None),
            (Mode::Auto, Heard::Answered(kind)) => (Some(kind), self.heard_colours),
            (Mode::Auto, Heard::NotAsked | Heard::NoAnswer) => (None, None),
        };
        self.apply();
    }

    /// The theme the user chose, drawn or not.
    pub fn look_name(&self) -> ThemeName {
        self.look
    }

    /// A built-in palette draws: colour and 24-bit colour are on.
    pub fn painted(&self) -> bool {
        self.scheme.is_some()
    }

    /// A built-in palette can draw here: colour and 24-bit colour.
    pub fn can_paint(&self) -> bool {
        self.color && self.truecolor
    }

    /// The `[ui] transparent` setting.
    pub fn transparent(&self) -> bool {
        self.transparent
    }

    /// A fact that a read changed has a static mark for the rest of the
    /// visit (founder, 2026-12-10), only without colour and in the ascii
    /// set: elsewhere the tint says it (NEX-409).
    pub fn marks_changes(&self) -> bool {
        // The same two facts turn syntax colour off.
        !self.syntax
    }

    /// Changes with every change of the roles (the theme, the
    /// background): a key for rows built with this theme's styles.
    pub fn stamp(&self) -> u32 {
        self.stamp
    }

    /// `[ui] motion` (NEX-255).
    pub fn motion(mut self, motion: gic_core::config::Motion) -> Self {
        self.motion = motion;
        self
    }

    /// The terminal draws 24-bit colour (NEX-61). Not with `NO_COLOR`.
    pub fn truecolor(mut self, on: bool) -> Self {
        self.truecolor = on && self.color;
        self.apply();
        self
    }

    /// The colour-blind palette (NEX-85): pass and added in blue, not
    /// green, as GitHub's colour-blind themes do. Red stays red: red and
    /// blue stay apart for red-green colour blindness. No colour stays
    /// no colour.
    pub fn palette(mut self, palette: Palette) -> Self {
        self.colorblind = palette == Palette::Colorblind;
        self.apply();
        self
    }

    /// The terminal's answer (NEX-61, NEX-252): its background's kind
    /// (`None`: no answer), and its text and background colours when it
    /// said both. It draws with `[ui] background = "auto"`.
    pub fn set_background(&mut self, kind: Option<Background>, colours: Option<Colours>) {
        self.heard = kind.map_or(Heard::NoAnswer, Heard::Answered);
        self.heard_colours = colours;
        self.resolve();
    }

    /// `set_background` for a theme being built.
    pub fn with_background(mut self, kind: Option<Background>, colours: Option<Colours>) -> Self {
        self.set_background(kind, colours);
        self
    }

    /// The terminal's background, once known.
    pub fn background(&self) -> Option<Background> {
        self.background
    }

    /// Colour is on (`NO_COLOR` is not set): marks that need no colour,
    /// such as brackets around a chip, can give way to tones.
    pub fn has_colour(&self) -> bool {
        self.color
    }

    /// The style of gic's own tag before or after a title, in `tone`.
    /// Without colour it is bold: a title that says `[approved]` itself
    /// must not look like one (NEX-456).
    pub fn tag(&self, tone: Style) -> Style {
        if self.color {
            tone
        } else {
            tone.add_modifier(Modifier::BOLD)
        }
    }

    /// `tag` beside a title that is muted too (a draft's, a dim row's):
    /// only the weight tells them apart.
    pub fn muted_tag(&self) -> Style {
        self.muted.add_modifier(Modifier::BOLD)
    }

    /// The tones come from the terminal's colours (the full tier).
    pub fn toned(&self) -> bool {
        self.tones().is_some()
    }

    /// `hue`'s colour over `under` (a row's background: `None` is the
    /// terminal's own) at `alpha`, for a change tint (NEX-255). Only in
    /// the full tier: a tint needs both colours as RGB, never a guess.
    pub fn tint(&self, hue: Style, under: Option<Color>, alpha: f64) -> Option<Color> {
        self.tones()?;
        let bg = match under {
            Some(Color::Rgb(r, g, b)) => [r, g, b],
            None | Some(Color::Reset) => match self.scheme {
                // A transparent theme sits on the terminal's background.
                Some(s) if !self.transparent => s.bg,
                _ => self.colours?.bg,
            },
            Some(_) => return None,
        };
        let [r, g, b] = blend(rgb_of(hue.fg?)?, bg, alpha);
        Some(Color::Rgb(r, g, b))
    }

    /// The largest share of `hue`, at most `most`, whose `tint` the body
    /// colour still reads on (4.5:1). 0: none, or no tints here.
    pub fn readable_share(&self, hue: Style, most: f64) -> f64 {
        let Some(words) = self.scheme.map(|s| s.fg).or(self.colours.map(|c| c.fg)) else {
            return 0.0;
        };
        let reads = |share: f64| match self.tint(hue, None, share) {
            Some(Color::Rgb(r, g, b)) => contrast(words, [r, g, b]) >= 4.5,
            _ => false,
        };
        (1..=(most * 100.0) as u32)
            .rev()
            .map(|percent| f64::from(percent) / 100.0)
            .find(|share| reads(*share))
            .unwrap_or(0.0)
    }

    /// Every role from the facts: colour, 24-bit colour, the palette and
    /// the background. Hues stay the terminal's own named colours, so its
    /// theme applies; on a known background each takes the variant that
    /// reads best on vanilla terminals (doc 39 §9): no ANSI blue as text
    /// on dark, no ANSI yellow, cyan or green on light.
    fn apply(&mut self) {
        static STAMPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        self.stamp = STAMPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // A transparent theme draws on the terminal's background: only
        // once its kind is known, never a guess.
        let kind = match self.background {
            Some(kind) => Some(kind),
            None if self.transparent => None,
            None => Some(Background::Dark),
        };
        self.scheme = match kind {
            Some(kind) if self.color && self.truecolor => crate::themes::scheme(self.look, kind),
            _ => None,
        };
        if let Some(s) = self.scheme {
            self.apply_scheme(s);
            return;
        }
        let color = self.color;
        let fg = |c: Color| {
            if color {
                Style::new().fg(c)
            } else {
                Style::new()
            }
        };
        let dark = self.background == Some(Background::Dark);
        let light = self.background == Some(Background::Light);
        let red = if dark { Color::LightRed } else { Color::Red };
        let magenta = if dark {
            Color::LightMagenta
        } else {
            Color::Magenta
        };
        // Cyan reads badly on light backgrounds (iTerm2 light: 2.1:1):
        // Primer's teal with 24-bit colour, else blue, unless blue already
        // marks the colour-blind palette's passes.
        let cyan = match (light, self.truecolor, self.colorblind) {
            (false, _, _) => Color::Cyan,
            (true, true, _) => rgb(0x006a80),
            (true, false, false) => Color::Blue,
            (true, false, true) => Color::Cyan,
        };
        // A light background needs darker green and yellow than ANSI
        // gives (iTerm2 light: 2.3:1 and 1.8:1); only 24-bit colour can
        // say it. These are GitHub's own (Primer light).
        let green = if light && self.truecolor {
            rgb(0x1a7f37)
        } else {
            Color::Green
        };
        let yellow = if light && self.truecolor {
            rgb(0x9a6700)
        } else {
            Color::Yellow
        };
        let blue = match (dark, light && self.truecolor) {
            (true, _) => Color::LightBlue,
            (false, true) => rgb(0x0969da),
            (false, false) => Color::Blue,
        };
        let good = if self.colorblind { blue } else { green };
        self.body = Style::new();
        self.title = self.body.add_modifier(Modifier::BOLD);
        self.key = Style::new();
        self.good = fg(good);
        self.added = fg(good);
        self.warn = fg(yellow);
        // Without colour, bold marks an alert: the glyph and word say
        // what, bold says it matters (doc 39 §9). With colour, never bold
        // on an ANSI colour: terminals then draw its bright variant.
        self.alert = if color {
            fg(red)
        } else {
            Style::new().add_modifier(Modifier::BOLD)
        };
        self.removed = fg(red);
        self.new = fg(cyan);
        self.pending = fg(cyan);
        self.hunk = fg(cyan);
        self.accent = fg(cyan);
        self.notable = fg(magenta);
        // ANSI yellow cannot be read on a light background: there the
        // match is underlined text, unless 24-bit colour gives Primer's.
        self.matched = if light && !self.truecolor {
            Style::new().add_modifier(Modifier::UNDERLINED)
        } else {
            fg(yellow).add_modifier(Modifier::UNDERLINED)
        };
        let c = |v: [u8; 3]| Color::Rgb(v[0], v[1], v[2]);
        match self.tones() {
            Some(t) => {
                self.muted = Style::new().fg(c(t.muted));
                self.faint = Style::new().fg(c(t.faint));
                self.rule = Style::new().fg(c(t.rule));
                self.surface = Style::new().bg(c(t.surface));
                self.selected = Style::new().bg(c(t.selection));
            }
            None => {
                self.muted = Style::new().add_modifier(Modifier::DIM);
                self.faint = Style::new().add_modifier(Modifier::DIM);
                self.rule = Style::new();
                self.surface = Style::new();
                self.selected = Style::new().add_modifier(Modifier::REVERSED);
            }
        }
    }

    /// Every role from a built-in palette (NEX-256): fixed 24-bit
    /// colours, so the terminal's own palette does not apply.
    fn apply_scheme(&mut self, s: Scheme) {
        let c = |v: [u8; 3]| Color::Rgb(v[0], v[1], v[2]);
        let fg = |v: [u8; 3]| Style::new().fg(c(v));
        let good = if self.colorblind { s.blind } else { s.good };
        self.body = Style::new();
        self.title = self.body.add_modifier(Modifier::BOLD);
        self.key = Style::new();
        self.good = fg(good);
        self.added = fg(good);
        self.warn = fg(s.warn);
        self.alert = fg(s.alert);
        self.removed = fg(s.alert);
        // New and pending share the pending glyph, so its colour too;
        // hunks take it, so code (which may take the accent) never does.
        self.new = fg(s.pending);
        self.pending = fg(s.pending);
        self.hunk = fg(s.pending);
        self.accent = fg(s.accent);
        self.notable = fg(s.notable);
        self.matched = fg(s.warn).add_modifier(Modifier::UNDERLINED);
        self.muted = fg(s.muted);
        self.faint = fg(s.faint);
        self.rule = fg(s.rule);
        self.surface = Style::new().bg(c(s.surface));
        self.selected = Style::new().bg(c(s.selection));
    }

    /// Paint a built-in palette's own colours into a drawn frame
    /// (NEX-256): the text colour where a view left the terminal's, and
    /// the background unless `[ui] transparent` is set. On the selected
    /// row, a muted or faint tone that does not meet its target there
    /// takes the next stronger one (design.md). Popups clear their area
    /// to the terminal's colours, so this runs once over the whole frame.
    pub fn paint(&self, buf: &mut Buffer) {
        let Some(s) = self.scheme else {
            return;
        };
        let c = |v: [u8; 3]| Color::Rgb(v[0], v[1], v[2]);
        let (fg, bg, selection) = (c(s.fg), c(s.bg), c(s.selection));
        let (muted, faint) = (c(s.muted), c(s.faint));
        let (selected_muted, selected_faint) = (c(s.selected_muted), c(s.selected_faint));
        for cell in &mut buf.content {
            if cell.fg == Color::Reset {
                cell.fg = fg;
            }
            if cell.bg == Color::Reset && !self.transparent {
                cell.bg = bg;
            }
            if cell.bg == selection {
                if cell.fg == muted {
                    cell.fg = selected_muted;
                } else if cell.fg == faint {
                    cell.fg = selected_faint;
                }
            }
        }
    }

    /// The neutral tones (NEX-252), only with 24-bit colour and the
    /// terminal's own text and background colours: never a guess. Each
    /// tone blends the text colour into the background, as Codex does
    /// (doc 39 §9): muted and faint start at a fixed share of the text
    /// colour and move toward it until they meet their target on the
    /// selection, the closer of the two backgrounds they are drawn on.
    /// A terminal whose own text does not meet the muted target on the
    /// selection, or a background no tone can meet its target on, keeps
    /// the basic tier: `DIM` and reverse video.
    fn tones(&self) -> Option<Tones> {
        if let Some(s) = self.scheme {
            return Some(Tones {
                muted: s.muted,
                faint: s.faint,
                rule: s.rule,
                surface: s.surface,
                selection: s.selection,
            });
        }
        if !self.truecolor {
            return None;
        }
        let Colours { fg, bg } = self.colours?;
        let dark = self.background? == Background::Dark;
        let selection = blend(fg, bg, if dark { 0.16 } else { 0.11 });
        if contrast(fg, selection) < MUTED_CONTRAST {
            return None;
        }
        let reach = |from: u32, target: f64| {
            (from..=100)
                .map(|i| blend(fg, bg, f64::from(i) / 100.0))
                .find(|c| contrast(*c, selection) >= target)
        };
        Some(Tones {
            muted: reach(62, MUTED_CONTRAST)?,
            faint: reach(45, FAINT_CONTRAST)?,
            rule: blend(fg, bg, 0.22),
            surface: blend(fg, bg, if dark { 0.07 } else { 0.05 }),
            selection,
        })
    }

    /// The diff's line tints (NEX-61), only with 24-bit colour and a known
    /// background: never a guess. The colour-blind palette tints added
    /// lines blue, as it draws them; removed lines stay red.
    pub fn tints(&self) -> Option<Tints> {
        if let Some(s) = self.scheme {
            let c = |v: [u8; 3]| Color::Rgb(v[0], v[1], v[2]);
            // The colour-blind palette tints added lines in its blue.
            let (added, added_word) = if self.colorblind {
                (s.blind_added, s.blind_added_word)
            } else {
                (s.added, s.added_word)
            };
            return Some(Tints {
                added: c(added),
                added_word: c(added_word),
                removed: c(s.removed),
                removed_word: c(s.removed_word),
                moved: c(if self.colorblind {
                    s.blind_moved
                } else {
                    s.moved
                }),
            });
        }
        if !self.truecolor {
            return None;
        }
        let (added, added_word, removed, removed_word, moved) =
            match (self.background?, self.colorblind) {
                (Background::Dark, false) => (0x12261e, 0x1a4a29, 0x25181c, 0x6b2b2b, 0x0b292f),
                (Background::Dark, true) => (0x132339, 0x1e4273, 0x25181c, 0x6b2b2b, 0x21262d),
                (Background::Light, false) => (0xdafbe1, 0xaceebb, 0xffebe9, 0xffcecb, 0xeaf4f6),
                (Background::Light, true) => (0xddf4ff, 0xb6e3ff, 0xffebe9, 0xffcecb, 0xeff2f5),
            };
        Some(Tints {
            added: rgb(added),
            added_word: rgb(added_word),
            removed: rgb(removed),
            removed_word: rgb(removed_word),
            moved: rgb(moved),
        })
    }

    /// The style of a run of code (NEX-72). A built-in theme colours its
    /// role (NEX-306). Else `colour.index` picks one of the 16 named
    /// colours, so the terminal's theme applies. Code never takes the
    /// colour of added or removed lines (NEX-155): core's theme avoids red
    /// and green, the tables keep off them, and the colour-blind palette's
    /// blue becomes the text colour.
    pub fn syntax_colour(&self, colour: SyntaxColour) -> Style {
        const NAMED: [Color; 16] = [
            Color::Black,
            Color::Red,
            Color::Green,
            Color::Yellow,
            Color::Blue,
            Color::Magenta,
            Color::Cyan,
            Color::Gray,
            Color::DarkGray,
            Color::LightRed,
            Color::LightGreen,
            Color::LightYellow,
            Color::LightBlue,
            Color::LightMagenta,
            Color::LightCyan,
            Color::White,
        ];
        if let Some(s) = self.scheme {
            let ([r, g, b], blind) = match colour.role {
                // Comments take muted: faint is too weak on a diff tint.
                Role::Comment => (s.muted, false),
                Role::Keyword => (s.keyword, s.blind_code[0]),
                Role::Function => (s.function, s.blind_code[1]),
                Role::Type => (s.types, s.blind_code[2]),
                Role::Literal => (s.literal, s.blind_code[3]),
                Role::Field => (s.field, s.blind_code[4]),
            };
            // The colour-blind palette's passes take the theme's blue:
            // code in that blue takes the text colour.
            if self.colorblind && blind {
                return Style::new();
            }
            return Style::new().fg(Color::Rgb(r, g, b));
        }
        let Some(index) = colour.index else {
            return Style::new();
        };
        let c = NAMED
            .get(usize::from(index))
            .copied()
            .unwrap_or(Color::Indexed(index));
        let family = |c: Color| match c {
            Color::LightRed => Color::Red,
            Color::LightGreen => Color::Green,
            Color::LightBlue => Color::Blue,
            c => c,
        };
        let good = if self.colorblind {
            Color::Blue
        } else {
            Color::Green
        };
        if [good, Color::Red].contains(&family(c)) {
            return Style::new();
        }
        Style::new().fg(c)
    }

    /// A bordered block with a title, drawn with this theme's border glyphs.
    pub fn block(&self, title: &str) -> Block<'static> {
        // A matte frame over the view (the round 2 mockup, NEX-257): the
        // border faint. The title keeps its tone: a dialog's title can be
        // its outcome ("nothing was sent", review of #330).
        Block::bordered()
            .border_set(self.icons.border)
            .border_style(self.faint)
            .title(Line::styled(block_title(title), self.body))
    }

    /// A popup's frame (NEX-259, founder 2026-11-02): the title names the
    /// popup; its keys go on the bottom border as the hint line gives
    /// them (`enter pick · esc close`): the key, then what it does.
    pub fn popup(&self, title: &str, keys: &[(&str, &str)]) -> Block<'static> {
        let mut spans = vec![Span::raw(" ")];
        for (i, (key, does)) in keys.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" · ", self.faint));
            }
            spans.push(Span::styled((*key).to_owned(), self.key));
            spans.push(Span::styled(format!(" {does}"), self.muted));
        }
        spans.push(Span::raw(" "));
        self.block(title).title_bottom(Line::from(spans))
    }

    /// Glyph and style for CI state. `None` inside `Some`: no checks.
    /// Outer `None`: not fetched.
    pub fn ci(&self, ci: Option<Option<CiState>>) -> (&'static str, Style) {
        let i = &self.icons;
        match ci {
            None => (i.unknown, self.muted),
            Some(None) => (i.none, self.muted),
            Some(Some(CiState::Success)) => (i.ok, self.good),
            Some(Some(CiState::Failure)) => (i.bad, self.alert),
            Some(Some(CiState::Error)) => (i.error, self.alert),
            Some(Some(CiState::Pending)) => (i.pending, self.pending),
            Some(Some(CiState::Expected)) => (i.expected, self.pending),
        }
    }

    /// Glyph and style for the review state (NEX-151). With no decision
    /// from GitHub, a change request shows as one, and approvals get
    /// their own glyph: they are not GitHub's "approved".
    pub fn review(&self, review: ReviewNow) -> (&'static str, Style) {
        let i = &self.icons;
        match review {
            ReviewNow::Unknown => (i.unknown, self.muted),
            ReviewNow::Decision(ReviewDecision::Approved) => (i.ok, self.good),
            ReviewNow::Decision(ReviewDecision::ChangesRequested) => (i.bad, self.alert),
            ReviewNow::Decision(ReviewDecision::ReviewRequired) => (i.expected, Style::new()),
            ReviewNow::NoDecision(o) if o.changes_requested > 0 => (i.bad, self.alert),
            // A bot's approval alone is not "approved" (NEX-237).
            ReviewNow::NoDecision(o) if o.approved_counted() > 0 => (i.approved, self.good),
            ReviewNow::NoDecision(_) => (i.none, self.muted),
        }
    }
}

/// A block's title with a space on each side (#732). ratatui gives a
/// block's title the cells unicode-width counts, and cuts what it draws
/// there: host text that draws wider lost its end. Spaces after it make
/// the count the cells drawn.
pub(crate) fn block_title(title: &str) -> String {
    let text = format!(" {title} ");
    #[allow(clippy::disallowed_methods)] // The count ratatui gives the title.
    let counted = ratatui::text::Span::raw(text.as_str()).width();
    let more = crate::components::text::width(&text).saturating_sub(counted);
    format!("{text}{}", " ".repeat(more))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #732: a block's title shows the whole host text, also one that
    /// ratatui counts narrower than it draws.
    #[test]
    fn a_block_title_shows_all_of_its_host_text() {
        use ratatui::layout::Rect;
        use ratatui::widgets::Widget;
        let theme = Theme::new(IconSet::Unicode, true);
        let top = |block: Block<'_>| -> String {
            let area = Rect::new(0, 0, 200, 3);
            let mut buf = ratatui::buffer::Buffer::empty(area);
            block.render(area, &mut buf);
            (0..area.width).map(|x| buf[(x, 0)].symbol()).collect()
        };
        let mut cut = 0;
        for s in crate::components::text::HOSTILE {
            let title = format!("{s}@");
            let shown = top(theme.block(&title));
            assert!(shown.contains('@'), "{s:?}: {shown:?}");
            cut += usize::from(!top(Block::bordered().title(format!(" {title} "))).contains('@'));
        }
        // Without the spaces, some lose their end.
        assert!(cut > 0);
    }

    /// A run of code in palette colour `index`.
    fn code(index: u8) -> SyntaxColour {
        SyntaxColour {
            index: Some(index),
            role: Role::Function,
        }
    }

    /// NEX-85: the colour-blind palette turns green into blue, and only
    /// that. Without colour it adds none.
    #[test]
    fn the_colorblind_palette_swaps_green_for_blue() {
        let blind = Theme::new(IconSet::Unicode, true).palette(Palette::Colorblind);
        assert_eq!(
            (blind.good.fg, blind.added.fg),
            (Some(Color::Blue), Some(Color::Blue))
        );
        assert_eq!(blind.removed.fg, Some(Color::Red));
        assert_eq!(blind.alert.fg, Some(Color::Red));
        assert_eq!(blind.warn.fg, Some(Color::Yellow));
        let plain = Theme::new(IconSet::Unicode, false).palette(Palette::Colorblind);
        assert_eq!((plain.good.fg, plain.added.fg), (None, None));
        let default = Theme::new(IconSet::Unicode, true).palette(Palette::Default);
        assert_eq!(default.good.fg, Some(Color::Green));
        // NEX-155: code never takes the colour of added lines; blue code
        // keeps blue only where blue does not mark them.
        assert_eq!(blind.syntax_colour(code(4)).fg, None);
        assert_eq!(default.syntax_colour(code(4)).fg, Some(Color::Blue));
        assert_eq!(default.syntax_colour(code(2)).fg, None);
        assert_eq!(blind.syntax_colour(code(3)).fg, Some(Color::Yellow));
    }

    fn rgb_of(style: Style, bg: bool) -> [u8; 3] {
        match if bg { style.bg } else { style.fg } {
            Some(Color::Rgb(r, g, b)) => [r, g, b],
            other => panic!("not a 24-bit colour: {other:?}"),
        }
    }

    fn toned(kind: Background, fg: [u8; 3], bg: [u8; 3]) -> Theme {
        Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(Some(kind), Some(Colours { fg, bg }))
    }

    /// NEX-252: on the defaults of vanilla terminals (doc 39 §9), the
    /// tones blend the terminal's own text colour into its background,
    /// meet their targets on the background and on the selection, and
    /// stay quieter than the text itself. Nothing is bold.
    #[test]
    fn tones_meet_their_contrast_on_vanilla_terminals() {
        for (name, kind, fg, bg) in [
            (
                "iTerm2 dark",
                Background::Dark,
                [0xdc; 3],
                [0x15, 0x19, 0x1f],
            ),
            ("Windows Terminal", Background::Dark, [0xcc; 3], [0x0c; 3]),
            ("Ghostty", Background::Dark, [0xff; 3], [0x28, 0x2c, 0x34]),
            (
                "Catppuccin mocha",
                Background::Dark,
                [0xcd, 0xd6, 0xf4],
                [0x1e, 0x1e, 0x2e],
            ),
            ("Terminal.app light", Background::Light, [0; 3], [0xff; 3]),
            ("iTerm2 light", Background::Light, [0x10; 3], [0xfa; 3]),
            (
                "VS Code light",
                Background::Light,
                [0x3b; 3],
                [0xfa, 0xfa, 0xfd],
            ),
        ] {
            let t = toned(kind, fg, bg);
            assert!(t.toned(), "{name}");
            let selection = rgb_of(t.selected, true);
            assert!(
                !t.selected.add_modifier.contains(Modifier::REVERSED),
                "{name}"
            );
            for (role, target) in [(t.muted, 4.5), (t.head(), 4.5), (t.faint, 3.0)] {
                let c = rgb_of(role, false);
                for under in [bg, selection] {
                    assert!(contrast(c, under) >= target, "{name}: {c:?} on {under:?}");
                }
                // Never louder than the terminal's own text.
                assert!(contrast(c, bg) <= contrast(fg, bg), "{name}: {c:?}");
            }
            assert!(contrast(rgb_of(t.faint, false), bg) < contrast(rgb_of(t.muted, false), bg));
            assert_ne!(rgb_of(t.surface, true), bg, "{name}");
            for style in [t.body, t.key, t.alert, t.matched, t.muted] {
                assert!(!style.add_modifier.contains(Modifier::BOLD), "{name}");
            }
            // An alert differs from plain text: the header reads a failed
            // sync by its style (`App::render_header`).
            assert_ne!(t.alert, Style::new());
        }
    }

    /// NEX-300: on the tint of moved code the terminal's text and the
    /// fixed colours of added code read, and the tint is not the added
    /// or removed lines'.
    #[test]
    fn code_reads_on_the_tint_of_moves() {
        for (kind, fg) in [
            (Background::Dark, [0xcc; 3]),
            (Background::Light, [0x3b; 3]),
        ] {
            for palette in [Palette::Default, Palette::Colorblind] {
                let t = Theme::new(IconSet::Unicode, true)
                    .truecolor(true)
                    .palette(palette)
                    .with_background(Some(kind), None);
                let k = t.tints().unwrap();
                let moved = rgb_of(Style::new().bg(k.moved), true);
                assert!(contrast(fg, moved) >= 7.0, "{kind:?} {palette:?}");
                if kind == Background::Light {
                    let added = rgb_of(t.added, false);
                    assert!(contrast(added, moved) >= 4.5, "{palette:?}");
                }
                assert!(![k.added, k.added_word, k.removed].contains(&k.moved));
            }
        }
    }

    /// NEX-252: where the terminal's own text cannot meet the muted target
    /// on a selection, no tone can: low-contrast themes (Solarized) and
    /// mid-grey backgrounds keep the basic tier, never a tone that fails
    /// or a label louder than the text.
    #[test]
    fn low_contrast_terminals_keep_the_basic_tier() {
        for (name, kind, fg, bg) in [
            (
                "Solarized dark",
                Background::Dark,
                [0x83, 0x94, 0x96],
                [0x00, 0x2b, 0x36],
            ),
            (
                "Solarized light",
                Background::Light,
                [0x65, 0x7b, 0x83],
                [0xfd, 0xf6, 0xe3],
            ),
            ("mid grey", Background::Light, [0; 3], [0x78; 3]),
            (
                "Terminal.app Grass",
                Background::Dark,
                [0xff, 0xf0, 0xa5],
                [0x13, 0x77, 0x3d],
            ),
        ] {
            let t = toned(kind, fg, bg);
            assert!(!t.toned(), "{name}");
            assert_eq!(t.muted, Style::new().add_modifier(Modifier::DIM), "{name}");
            assert_eq!(
                t.selected,
                Style::new().add_modifier(Modifier::REVERSED),
                "{name}"
            );
        }
    }

    /// NEX-252: without the terminal's colours, or without 24-bit colour,
    /// the tones are never guessed: dim text and reverse video. `NO_COLOR`
    /// gives no colour at all, whatever the background.
    #[test]
    fn tones_need_the_terminals_colours_and_truecolor() {
        let dark = Some(Background::Dark);
        let colours = Some(Colours {
            fg: [0xdc; 3],
            bg: [0x15, 0x19, 0x1f],
        });
        for t in [
            Theme::new(IconSet::Unicode, true).truecolor(true),
            Theme::new(IconSet::Unicode, true)
                .truecolor(true)
                .with_background(dark, None),
            Theme::new(IconSet::Unicode, true).with_background(dark, colours),
            Theme::new(IconSet::Unicode, true)
                .truecolor(true)
                .with_background(None, colours),
        ] {
            assert!(!t.toned());
            assert_eq!(t.muted, Style::new().add_modifier(Modifier::DIM));
            assert_eq!(t.selected, Style::new().add_modifier(Modifier::REVERSED));
            assert_eq!(t.surface, Style::new());
        }
        let plain = Theme::new(IconSet::Unicode, false)
            .truecolor(true)
            .with_background(dark, colours);
        for style in [
            plain.muted,
            plain.faint,
            plain.accent,
            plain.good,
            plain.warn,
            plain.alert,
            plain.selected,
        ] {
            assert_eq!((style.fg, style.bg), (None, None));
        }
        assert_eq!(plain.alert, Style::new().add_modifier(Modifier::BOLD));
    }

    /// NEX-252: hues stay the terminal's named colours, in the variant
    /// that reads on its background: light red on dark (ANSI red is 3.0:1
    /// on iTerm2's default); on light, Primer's green, yellow and teal
    /// when 24-bit colour can say them, else blue for cyan. The
    /// colour-blind palette's blue never doubles as the pending colour.
    #[test]
    fn hues_follow_the_background() {
        let t = |kind, truecolor, palette| {
            Theme::new(IconSet::Unicode, true)
                .palette(palette)
                .truecolor(truecolor)
                .with_background(kind, None)
        };
        let (dark, light) = (Some(Background::Dark), Some(Background::Light));
        let d = t(dark, false, Palette::Default);
        assert_eq!(
            (d.alert.fg, d.removed.fg, d.good.fg, d.pending.fg),
            (
                Some(Color::LightRed),
                Some(Color::LightRed),
                Some(Color::Green),
                Some(Color::Cyan)
            )
        );
        let l = t(light, true, Palette::Default);
        assert_eq!(
            (l.good.fg, l.warn.fg, l.pending.fg, l.accent.fg),
            (
                Some(rgb(0x1a7f37)),
                Some(rgb(0x9a6700)),
                Some(rgb(0x006a80)),
                Some(rgb(0x006a80))
            )
        );
        let l16 = t(light, false, Palette::Default);
        assert_eq!(
            (l16.good.fg, l16.warn.fg, l16.pending.fg),
            (Some(Color::Green), Some(Color::Yellow), Some(Color::Blue))
        );
        // ANSI yellow cannot be read on light: the match is underlined.
        assert_eq!(l16.matched, Style::new().add_modifier(Modifier::UNDERLINED));
        let unknown = t(None, true, Palette::Default);
        assert_eq!(
            (unknown.alert.fg, unknown.good.fg, unknown.pending.fg),
            (Some(Color::Red), Some(Color::Green), Some(Color::Cyan))
        );
        for (kind, truecolor) in [(dark, false), (light, false), (light, true), (None, false)] {
            let blind = t(kind, truecolor, Palette::Colorblind);
            assert_ne!(blind.good.fg, blind.pending.fg, "{kind:?} {truecolor}");
            assert_ne!(blind.good.fg, Some(Color::Green));
        }
        let blind = t(dark, false, Palette::Colorblind);
        assert_eq!(blind.good.fg, Some(Color::LightBlue));
        // Code never takes either shade of the added or removed colour.
        assert_eq!(blind.syntax_colour(code(12)).fg, None);
        assert_eq!(d.syntax_colour(code(9)).fg, None);
        assert_eq!(d.syntax_colour(code(10)).fg, None);
    }

    /// NEX-61: 24-bit colour only with colour on; the background is
    /// unknown until the config or the terminal says it.
    #[test]
    fn truecolor_needs_colour_and_the_background_starts_unknown() {
        let on = Theme::new(IconSet::Unicode, true);
        assert_eq!(on.background, None);
        assert!(on.truecolor(true).truecolor);
        assert!(!on.truecolor(false).truecolor);
        assert!(
            !Theme::new(IconSet::Unicode, false)
                .truecolor(true)
                .truecolor
        );
    }

    #[test]
    fn every_glyph_is_one_cell_and_unknown_differs_from_none() {
        for set in [IconSet::Unicode, IconSet::Nerd, IconSet::Ascii] {
            let i = Icons::for_set(set);
            for g in [
                i.cursor,
                i.rule,
                i.ok,
                i.bad,
                i.error,
                i.pending,
                i.expected,
                i.approved,
                i.by_bots,
                i.conflict,
                i.minus,
                i.none,
                i.unknown,
                i.sort_desc,
                i.sort_asc,
                i.ellipsis,
                i.more,
                i.viewed,
                i.not_yet,
                i.folded,
                i.unfolded,
                i.hidden,
                i.up,
                i.down,
                i.star,
                i.path().done,
                i.path().now,
                i.path().off,
                i.path().later,
                i.path().unknown,
            ] {
                assert_eq!(crate::components::text::width(g), 1, "{set:?} {g:?}");
            }
            assert_ne!(i.none, i.unknown, "{set:?}");
            // NEX-151: approvals with no decision are not GitHub's
            // "approved", nor "none".
            assert!(
                ![i.ok, i.bad, i.expected, i.none, i.unknown].contains(&i.approved),
                "{set:?}"
            );
            // NEX-160: a conflict is no other state.
            assert!(
                ![
                    i.ok, i.bad, i.error, i.expected, i.none, i.unknown, i.approved
                ]
                .contains(&i.conflict),
                "{set:?}"
            );
        }
        assert_eq!(
            crate::components::text::width(Icons::for_set(IconSet::Unicode).pre),
            1
        );
        assert!(Icons::for_set(IconSet::Ascii).pre.is_ascii());
        for g in [
            Icons::for_set(IconSet::Ascii).ok,
            Icons::for_set(IconSet::Ascii).bad,
        ] {
            assert!(g.is_ascii());
        }
    }

    /// Review of #1001: the mark of a change stands beside a CI glyph, in
    /// the cursor's cell: it is none of them.
    #[test]
    fn the_mark_of_a_change_is_no_other_glyph_of_a_row() {
        for set in [IconSet::Unicode, IconSet::Nerd, IconSet::Ascii] {
            let i = Icons::for_set(set);
            let row = [
                i.cursor,
                i.ok,
                i.bad,
                i.error,
                i.pending,
                i.expected,
                i.approved,
                i.none,
                i.unknown,
                i.conflict,
                i.star,
                i.duplicate,
                i.folded,
                i.unfolded,
            ];
            assert!(!row.contains(&i.mark), "{set:?}: {}", i.mark);
        }
    }

    /// East Asian Ambiguous code points from U+00A0 to U+2BFF (Unicode 15,
    /// EastAsianWidth.txt). Terminals set to "ambiguous = wide", as many CJK
    /// setups are, draw these two cells wide (NEX-55).
    const AMBIGUOUS: &[(u32, u32)] = &[
        (0x00A1, 0x00A1),
        (0x00A4, 0x00A4),
        (0x00A7, 0x00A8),
        (0x00AA, 0x00AA),
        (0x00AD, 0x00AE),
        (0x00B0, 0x00B4),
        (0x00B6, 0x00BA),
        (0x00BC, 0x00BF),
        (0x00C6, 0x00C6),
        (0x00D0, 0x00D0),
        (0x00D7, 0x00D8),
        (0x00DE, 0x00E1),
        (0x00E6, 0x00E6),
        (0x00E8, 0x00EA),
        (0x00EC, 0x00ED),
        (0x00F0, 0x00F0),
        (0x00F2, 0x00F3),
        (0x00F7, 0x00FA),
        (0x00FC, 0x00FC),
        (0x00FE, 0x00FE),
        (0x0101, 0x0101),
        (0x0111, 0x0111),
        (0x0113, 0x0113),
        (0x011B, 0x011B),
        (0x0126, 0x0127),
        (0x012B, 0x012B),
        (0x0131, 0x0133),
        (0x0138, 0x0138),
        (0x013F, 0x0142),
        (0x0144, 0x0144),
        (0x0148, 0x014B),
        (0x014D, 0x014D),
        (0x0152, 0x0153),
        (0x0166, 0x0167),
        (0x016B, 0x016B),
        (0x01CE, 0x01CE),
        (0x01D0, 0x01D0),
        (0x01D2, 0x01D2),
        (0x01D4, 0x01D4),
        (0x01D6, 0x01D6),
        (0x01D8, 0x01D8),
        (0x01DA, 0x01DA),
        (0x01DC, 0x01DC),
        (0x0251, 0x0251),
        (0x0261, 0x0261),
        (0x02C4, 0x02C4),
        (0x02C7, 0x02C7),
        (0x02C9, 0x02CB),
        (0x02CD, 0x02CD),
        (0x02D0, 0x02D0),
        (0x02D8, 0x02DB),
        (0x02DD, 0x02DD),
        (0x02DF, 0x02DF),
        (0x0300, 0x036F),
        (0x0391, 0x03A1),
        (0x03A3, 0x03A9),
        (0x03B1, 0x03C1),
        (0x03C3, 0x03C9),
        (0x0401, 0x0401),
        (0x0410, 0x044F),
        (0x0451, 0x0451),
        (0x2010, 0x2010),
        (0x2013, 0x2016),
        (0x2018, 0x2019),
        (0x201C, 0x201D),
        (0x2020, 0x2022),
        (0x2024, 0x2027),
        (0x2030, 0x2030),
        (0x2032, 0x2033),
        (0x2035, 0x2035),
        (0x203B, 0x203B),
        (0x203E, 0x203E),
        (0x2074, 0x2074),
        (0x207F, 0x207F),
        (0x2081, 0x2084),
        (0x20AC, 0x20AC),
        (0x2103, 0x2103),
        (0x2105, 0x2105),
        (0x2109, 0x2109),
        (0x2113, 0x2113),
        (0x2116, 0x2116),
        (0x2121, 0x2122),
        (0x2126, 0x2126),
        (0x212B, 0x212B),
        (0x2153, 0x2154),
        (0x215B, 0x215E),
        (0x2160, 0x216B),
        (0x2170, 0x2179),
        (0x2189, 0x2189),
        (0x2190, 0x2199),
        (0x21B8, 0x21B9),
        (0x21D2, 0x21D2),
        (0x21D4, 0x21D4),
        (0x21E7, 0x21E7),
        (0x2200, 0x2200),
        (0x2202, 0x2203),
        (0x2207, 0x2208),
        (0x220B, 0x220B),
        (0x220F, 0x220F),
        (0x2211, 0x2211),
        (0x2215, 0x2215),
        (0x221A, 0x221A),
        (0x221D, 0x2220),
        (0x2223, 0x2223),
        (0x2225, 0x2225),
        (0x2227, 0x222C),
        (0x222E, 0x222E),
        (0x2234, 0x2237),
        (0x223C, 0x223D),
        (0x2248, 0x2248),
        (0x224C, 0x224C),
        (0x2252, 0x2252),
        (0x2260, 0x2261),
        (0x2264, 0x2267),
        (0x226A, 0x226B),
        (0x226E, 0x226F),
        (0x2282, 0x2283),
        (0x2286, 0x2287),
        (0x2295, 0x2295),
        (0x2299, 0x2299),
        (0x22A5, 0x22A5),
        (0x22BF, 0x22BF),
        (0x2312, 0x2312),
        (0x2460, 0x24E9),
        (0x24EB, 0x254B),
        (0x2550, 0x2573),
        (0x2580, 0x258F),
        (0x2592, 0x2595),
        (0x25A0, 0x25A1),
        (0x25A3, 0x25A9),
        (0x25B2, 0x25B3),
        (0x25B6, 0x25B7),
        (0x25BC, 0x25BD),
        (0x25C0, 0x25C1),
        (0x25C6, 0x25C8),
        (0x25CB, 0x25CB),
        (0x25CE, 0x25D1),
        (0x25E2, 0x25E5),
        (0x25EF, 0x25EF),
        (0x2605, 0x2606),
        (0x2609, 0x2609),
        (0x260E, 0x260F),
        (0x261C, 0x261C),
        (0x261E, 0x261E),
        (0x2640, 0x2640),
        (0x2642, 0x2642),
        (0x2660, 0x2661),
        (0x2663, 0x2665),
        (0x2667, 0x266A),
        (0x266C, 0x266D),
        (0x266F, 0x266F),
        (0x269E, 0x269F),
        (0x26BF, 0x26BF),
        (0x26C6, 0x26CD),
        (0x26CF, 0x26D3),
        (0x26D5, 0x26E1),
        (0x26E3, 0x26E3),
        (0x26E8, 0x26E9),
        (0x26EB, 0x26F1),
        (0x26F4, 0x26F4),
        (0x26F6, 0x26F9),
        (0x26FB, 0x26FC),
        (0x26FE, 0x26FF),
        (0x273D, 0x273D),
        (0x2776, 0x277F),
        (0x2B56, 0x2B59),
    ];

    /// NEX-55: no status glyph is drawn two cells wide in a CJK terminal.
    /// Only the box-drawing border and rule may be ambiguous.
    #[test]
    fn status_glyphs_are_not_ambiguous_width() {
        let ambiguous = |c: char| {
            let c = c as u32;
            AMBIGUOUS.iter().any(|(a, b)| (*a..=*b).contains(&c))
        };
        for set in [IconSet::Unicode, IconSet::Ascii] {
            let i = Icons::for_set(set);
            for g in [
                i.cursor,
                i.ok,
                i.bad,
                i.error,
                i.pending,
                i.expected,
                i.approved,
                i.by_bots,
                i.conflict,
                i.minus,
                i.none,
                i.unknown,
                i.sort_desc,
                i.sort_asc,
                i.ellipsis,
                i.more,
                i.crumb,
                i.pre,
                i.viewed,
                i.not_yet,
                i.folded,
                i.unfolded,
                i.hidden,
                i.not_read,
                i.mark,
                i.up,
                i.down,
                i.rail_track,
                i.rail_both,
                i.partly,
                i.same_issue,
                i.hunk_track,
                i.moved,
                i.star,
                i.path().done,
                i.path().now,
                i.path().off,
                i.path().later,
                i.path().unknown,
                i.chosen[0],
                i.chosen[1],
            ] {
                assert!(!g.chars().any(ambiguous), "{set:?} {g:?}");
            }
            // The bars, the heatmap's shades and the hunk rail are the
            // exceptions (NEX-262, NEX-263, NEX-295, ADR 0005): the ascii
            // set has none.
            if set == IconSet::Ascii {
                assert!(i.bars.iter().all(|b| !b.chars().any(ambiguous)));
                assert!(i.shades.iter().all(|b| !b.chars().any(ambiguous)));
                assert!(!i.hunk_here.chars().any(ambiguous));
            }
            assert!(i.bars.len() >= 8 && i.bars[0] == " ", "{set:?}");
            assert!(i.shades.len() >= 3 && i.shades[0] == " ", "{set:?}");
        }
        assert!(ambiguous('●') && ambiguous('–') && !ambiguous('◉'));
        // NEX-295: `▌` is ambiguous; `╎` is not, unlike `│`.
        assert!(ambiguous('▌') && !ambiguous('╎'));
    }

    fn themed(name: ThemeName, kind: Option<Background>, transparent: bool) -> Theme {
        Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .look(name, transparent)
            .with_background(kind, None)
    }

    /// NEX-256: a transparent theme draws on the terminal's background,
    /// so only once its kind is known; until then the terminal's colours
    /// stay. Its tints blend over the terminal's colour, never a guess.
    #[test]
    fn a_transparent_theme_waits_for_the_background() {
        assert!(!themed(ThemeName::Primer, None, true).painted());
        assert!(themed(ThemeName::Primer, None, false).painted());
        let t = themed(ThemeName::Primer, Some(Background::Light), true);
        assert!(t.painted());
        assert_eq!(t.tint(t.accent, None, 0.3), None);
        let mut t = t;
        let colours = Colours {
            fg: [0; 3],
            bg: [0xff; 3],
        };
        t.set_background(Some(Background::Light), Some(colours));
        assert!(t.tint(t.accent, None, 0.3).is_some());
    }

    /// Founder, 2026-11-05: `[ui] background` picks the kind. A set mode
    /// gives no colours, as at start; `auto` takes what the terminal
    /// said, kept while another mode was on. Each change is a new stamp.
    #[test]
    fn the_mode_picks_the_background() {
        use gic_core::config::Background as Mode;
        let colours = Colours {
            fg: [0; 3],
            bg: [0xff; 3],
        };
        let mut t = Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_mode(Mode::Dark);
        assert_eq!(
            (t.background(), t.heard()),
            (Some(Background::Dark), Heard::NotAsked)
        );
        t.set_background(Some(Background::Light), Some(colours));
        assert_eq!(t.background(), Some(Background::Dark), "the mode wins");
        assert!(!t.toned(), "a set mode gives no colours");
        let stamp = t.stamp();
        t.set_mode(Mode::Auto);
        assert_ne!(t.stamp(), stamp);
        assert_eq!(t.background(), Some(Background::Light));
        assert!(t.toned(), "auto takes the terminal's colours");
        t.set_mode(Mode::Light);
        assert!(!t.toned());
        t.set_background(None, None);
        t.set_mode(Mode::Auto);
        assert_eq!((t.background(), t.heard()), (None, Heard::NoAnswer));
    }

    /// NEX-268: while the main red badge pulses, its words are in the body
    /// colour, and read at the peak: in every built-in theme, with both
    /// palettes, and on vanilla terminals.
    #[test]
    fn the_badges_words_read_at_the_peak() {
        let terminals = [
            (Background::Dark, [0xdc; 3], [0x15, 0x19, 0x1f]),
            (Background::Dark, [0xcc; 3], [0x0c; 3]),
            (Background::Light, [0; 3], [0xff; 3]),
            (Background::Light, [0x3b; 3], [0xfa, 0xfa, 0xfd]),
        ];
        for palette in [Palette::Default, Palette::Colorblind] {
            for name in ThemeName::ALL {
                for (kind, fg, bg) in terminals {
                    let t = themed(name, Some(kind), false)
                        .with_background(Some(kind), Some(Colours { fg, bg }))
                        .palette(palette);
                    // The peak: half of the first cycle.
                    let peak = crate::fx::pulse(0, crate::fx::PULSE_MS / 2, &t).colour;
                    let under = rgb_of(Style::new().bg(peak.expect("a tint")), true);
                    let (words, own) = t.scheme.map_or((fg, bg), |s| (s.fg, s.bg));
                    let ratio = contrast(words, under);
                    assert!(ratio >= 4.5, "{name:?} {kind:?} {palette:?}: {ratio:.2}");
                    assert!(contrast(own, under) > 1.05, "{name:?} {kind:?}: it shows");
                }
            }
        }
    }

    /// NEX-286: a view's title is bold in every tier and theme, and has
    /// no colour of its own: bold on an ANSI colour draws its bright
    /// variant.
    #[test]
    fn the_title_is_bold_without_a_colour_in_every_tier() {
        let mut themes = vec![
            Theme::new(IconSet::Unicode, false),
            Theme::new(IconSet::Unicode, true),
            toned(Background::Dark, [0xdc; 3], [0x15, 0x19, 0x1f]),
            toned(Background::Light, [0; 3], [0xff; 3]),
        ];
        for name in ThemeName::ALL {
            for kind in [Background::Dark, Background::Light] {
                themes.push(themed(name, Some(kind), false));
            }
        }
        for t in themes {
            assert_eq!(t.title, Style::new().add_modifier(Modifier::BOLD));
            assert_eq!(t.body, Style::new());
        }
    }

    /// NEX-256: code in a theme never takes the colour of passing,
    /// failing, added, removed or a hunk head, also with the colour-blind
    /// palette, whose passes take the theme's blue: not even a near copy.
    #[test]
    fn theme_code_keeps_off_the_state_colours() {
        for palette in [Palette::Default, Palette::Colorblind] {
            for name in ThemeName::ALL.into_iter().skip(1) {
                for kind in [Background::Dark, Background::Light] {
                    let t = themed(name, Some(kind), false).palette(palette);
                    let taken = [t.good.fg, t.alert.fg, t.added.fg, t.removed.fg, t.hunk.fg];
                    for role in ROLES {
                        let c = t.syntax_colour(SyntaxColour { index: None, role }).fg;
                        // Not even a near copy: the contrast rule can raise
                        // one upstream colour to two close ones (NEX-306).
                        let near = |o: &Option<Color>| match (c, *o) {
                            (Some(Color::Rgb(a, b, c)), Some(Color::Rgb(x, y, z))) => {
                                [a.abs_diff(x), b.abs_diff(y), c.abs_diff(z)]
                                    .into_iter()
                                    .max()
                                    .is_some_and(|d| d <= 16)
                            }
                            (c, o) => c.is_some() && c == o,
                        };
                        assert!(
                            !taken.iter().any(near),
                            "{name:?} {kind:?} {palette:?} {role:?}: {c:?}"
                        );
                    }
                }
            }
        }
        let blind =
            themed(ThemeName::Kanagawa, Some(Background::Dark), false).palette(Palette::Colorblind);
        // Kanagawa's passes take springBlue, not its accent (NEX-306).
        assert_eq!(blind.good.fg, Some(rgb(0x7fb4ca)));
        assert_ne!(blind.good.fg, blind.alert.fg);
    }

    /// The HSL hue of `c`, in degrees.
    fn hue([r, g, b]: [u8; 3]) -> f64 {
        let (r, g, b) = (f64::from(r), f64::from(g), f64::from(b));
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        if max == min {
            return 0.0;
        }
        let d = max - min;
        let h = if max == r {
            (g - b) / d % 6.0
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h * 60.0).rem_euclid(360.0)
    }

    const ROLES: [Role; 6] = [
        Role::Comment,
        Role::Keyword,
        Role::Function,
        Role::Type,
        Role::Literal,
        Role::Field,
    ];

    /// NEX-306: a built-in theme colours code by role, in its own colours,
    /// not the terminal's. Cendre takes upstream's map: brass functions,
    /// ember fields, sap literals, cinder keywords, frost types.
    #[test]
    fn a_theme_colours_code_by_its_role() {
        let t = themed(ThemeName::Cendre, Some(Background::Dark), false);
        let fg = |role, index| {
            let index = Some(index);
            t.syntax_colour(SyntaxColour { index, role }).fg
        };
        assert_eq!(fg(Role::Function, 4), Some(rgb(0xfcba81)));
        assert_eq!(fg(Role::Field, 3), Some(rgb(0xea9875)));
        assert_eq!(fg(Role::Literal, 3), Some(rgb(0x99af6b)));
        assert_eq!(fg(Role::Keyword, 5), Some(rgb(0xd1766e)));
        // Frost misses 4.5:1 on the removed tint: it moves toward white
        // and keeps its hue.
        let Some(Color::Rgb(r, g, b)) = fg(Role::Type, 3) else {
            panic!("types: no 24-bit colour");
        };
        assert_ne!((r, g, b), (0x4e, 0x89, 0xa2));
        assert!(r < g && g < b && r > 0x4e, "types: {r} {g} {b}");
        assert_eq!(fg(Role::Comment, 8), t.muted.fg);
        // Every theme gives every role a 24-bit colour of its own table.
        for name in ThemeName::ALL.into_iter().skip(1) {
            for kind in [Background::Dark, Background::Light] {
                let t = themed(name, Some(kind), false);
                for role in ROLES {
                    let c = t.syntax_colour(SyntaxColour { index: None, role }).fg;
                    assert!(
                        matches!(c, Some(Color::Rgb(..))),
                        "{name:?} {kind:?} {role:?}"
                    );
                }
            }
        }
    }

    /// NEX-306: the colour-blind palette gives passes and added lines a
    /// blue in every theme, also where the accent is no blue (Cendre's
    /// ember would read as the fail colour). Its tint is that blue too.
    #[test]
    fn the_colorblind_palette_takes_each_themes_blue() {
        for name in ThemeName::ALL.into_iter().skip(1) {
            for kind in [Background::Dark, Background::Light] {
                let t = themed(name, Some(kind), false).palette(Palette::Colorblind);
                let Some(Color::Rgb(r, g, b)) = t.good.fg else {
                    panic!("{name:?} {kind:?}: no 24-bit colour");
                };
                // Everforest's blue is its aqua-blue (172°).
                let hue = hue([r, g, b]);
                assert!(
                    (165.0..=260.0).contains(&hue),
                    "{name:?} {kind:?}: pass is no blue: {hue:.0}°"
                );
                assert_eq!(t.added.fg, t.good.fg);
                assert_ne!(t.good.fg, t.alert.fg);
                let tints = t.tints().unwrap();
                let plain = themed(name, Some(kind), false).tints().unwrap();
                assert_ne!(tints.added, plain.added, "{name:?} {kind:?}");
                assert_eq!(tints.removed, plain.removed, "{name:?} {kind:?}");
            }
        }
    }
}
