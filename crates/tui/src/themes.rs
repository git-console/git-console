//! Built-in themes (NEX-256): fixed palettes for 24-bit colour, each a
//! dark and a light variant. The values are the upstream projects' own
//! (MIT; notices in `THIRD-PARTY-NOTICES.md`), mapped to gic's roles
//! (`docs/specs/design.md`). A colour that does not meet its contrast
//! target moves toward white on a dark ground and toward black on a light
//! one until it does: it keeps its hue, so a state stays a state
//! (NEX-306). A diff tint gives way toward the background until code on
//! it reads.
//!
//! - Primer: © GitHub, `@primer/primitives` v11 (dark dimmed, light).
//! - Kanagawa: © Tommaso Laurenzi, kanagawa.nvim (dragon, lotus).
//! - Everforest: © sainnhe, everforest (dark and light, medium).
//! - Catppuccin: © Catppuccin, palette (mocha, latte).
//! - Cendre: © aejkatappaja, cendre (hard, medium, soft). The word tints
//!   and the light variants are gic's own, derived from Cendre.
//!
//! Code takes each upstream's own syntax colours (`keyword` to `field`;
//! `gic_core::syntax::Role`), but never the added, removed or hunk colour
//! (NEX-155). Where upstream's colour for a role is one of those, the
//! role takes the next of upstream's own: Primer's keyword is its
//! colour-blind theme's orange, Everforest's and Catppuccin's are noted
//! at their tables.
//!
//! Cendre light (NEX-306): the ground is ash paper at hue 43°, the inks
//! warm charcoal, all in OKLCH. Each pigment and state keeps its upstream
//! hue. Its lightness is the highest that gives its target on the
//! selection, the darkest ground: 4.6:1, and more for the pigments, in
//! upstream's order of prominence (brass 5.5, ember 5.1, sap 5.0, cinder
//! 4.75, frost 4.6). Chroma is upstream's, as far as sRGB allows at that
//! lightness.
//!
//! It has three depths, as dark has (founder, 2026-11-05). Paper and ink
//! in OKLCH L and C: hard 0.971 and 0.008 on ink 0.255, medium 0.945 and
//! 0.011 on 0.285, soft 0.916 and 0.014 on 0.310. Darker paper is warmer
//! (more chroma). The other grounds keep their step from the paper:
//! surface −0.024, selection −0.053, rule −0.148. Each depth derives its
//! tones and pigments again on its own selection, so a darker paper has
//! darker pigments. Muted takes 5.1:1 there; faint 3.15:1 on the surface.

use std::sync::OnceLock;

use gic_core::config::ThemeName;

use crate::theme::{Background, blend, contrast};

/// One variant's colours, as `0xRRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Table {
    bg: u32,
    fg: u32,
    muted: u32,
    faint: u32,
    rule: u32,
    surface: u32,
    selection: u32,
    accent: u32,
    good: u32,
    alert: u32,
    warn: u32,
    pending: u32,
    notable: u32,
    added: u32,
    added_word: u32,
    removed: u32,
    removed_word: u32,
    /// Passes and added lines in the colour-blind palette: a blue.
    blind: u32,
    /// Code: keywords, functions, types, literals and fields. Comments
    /// take `muted`: `faint` is too weak on a diff tint.
    keyword: u32,
    function: u32,
    types: u32,
    literal: u32,
    field: u32,
}

/// A variant's colours after the contrast rule, as RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scheme {
    pub bg: [u8; 3],
    pub fg: [u8; 3],
    pub muted: [u8; 3],
    pub faint: [u8; 3],
    pub rule: [u8; 3],
    pub surface: [u8; 3],
    pub selection: [u8; 3],
    pub accent: [u8; 3],
    pub good: [u8; 3],
    pub alert: [u8; 3],
    pub warn: [u8; 3],
    pub pending: [u8; 3],
    pub notable: [u8; 3],
    pub added: [u8; 3],
    pub added_word: [u8; 3],
    pub removed: [u8; 3],
    pub removed_word: [u8; 3],
    /// Behind moved code (NEX-300), and with the colour-blind palette:
    /// its blue is the added lines'.
    pub moved: [u8; 3],
    pub blind_moved: [u8; 3],
    pub blind: [u8; 3],
    pub blind_added: [u8; 3],
    pub blind_added_word: [u8; 3],
    pub keyword: [u8; 3],
    pub function: [u8; 3],
    pub types: [u8; 3],
    pub literal: [u8; 3],
    pub field: [u8; 3],
    /// The code roles (keyword, function, type, literal, field) whose
    /// upstream colour is `blind`: decided before the contrast rule, which
    /// raises the same colour against other grounds.
    pub blind_code: [bool; 5],
    /// Muted and faint text on the selected row: the next stronger tone
    /// when the role's own misses its target there.
    pub selected_muted: [u8; 3],
    pub selected_faint: [u8; 3],
}

// Keywords: Primer's red is `alert`, so the orange of its colour-blind
// themes.
const PRIMER_DIMMED: Table = Table {
    bg: 0x212830,
    fg: 0xd1d7e0,
    muted: 0x9198a1,
    faint: 0x6a717b,
    rule: 0x3d444d,
    surface: 0x262c36,
    selection: 0x2d343e,
    accent: 0x6cb6ff,
    good: 0x57ab5a,
    alert: 0xf47067,
    warn: 0xc69026,
    pending: 0x07ace4,
    notable: 0xb687f7,
    added: 0x273834,
    added_word: 0x30543a,
    removed: 0x352c33,
    removed_word: 0x6f393b,
    blind: 0x6cb6ff,
    keyword: 0xe0823d,
    function: 0xdcbdfb,
    types: 0x6cb6ff,
    literal: 0x96d0ff,
    field: 0xf69d50,
};

const PRIMER_LIGHT: Table = Table {
    bg: 0xffffff,
    fg: 0x1f2328,
    muted: 0x59636e,
    faint: 0x818b98,
    rule: 0xd1d9e0,
    surface: 0xf6f8fa,
    selection: 0xeceef0,
    accent: 0x0969da,
    good: 0x1a7f37,
    alert: 0xd1242f,
    warn: 0x9a6700,
    pending: 0x006a80,
    notable: 0x8250df,
    added: 0xdafbe1,
    added_word: 0xaceebb,
    removed: 0xffebe9,
    removed_word: 0xffcecb,
    blind: 0x0969da,
    keyword: 0xbc4c00,
    function: 0x6639ba,
    types: 0x0550ae,
    literal: 0x0a3069,
    field: 0x953800,
};

// The colour-blind passes take `springBlue`: `dragonBlue2`, the accent,
// is too close to the keywords' `dragonViolet` once both are raised.
const KANAGAWA_DRAGON: Table = Table {
    bg: 0x181616,
    fg: 0xc5c9c5,
    muted: 0x9e9b93,
    faint: 0x737c73,
    rule: 0x393836,
    surface: 0x282727,
    selection: 0x223249,
    accent: 0x8ba4b0,
    good: 0x98bb6c,
    alert: 0xe46876,
    warn: 0xff9e3b,
    pending: 0x7aa89f,
    notable: 0xa292a3,
    added: 0x2b3328,
    added_word: 0x3d4a33,
    removed: 0x43242b,
    removed_word: 0x5f2f37,
    blind: 0x7fb4ca,
    keyword: 0x8992a7,
    function: 0x8ba4b0,
    types: 0x8ea4a2,
    literal: 0x8a9a7b,
    field: 0xa6a69c,
};

// Strings are `lotusGreen` upstream: that is `good` here. Literals take
// `lotusPink`, the numbers'. Types are `lotusAqua`, close to `pending`
// (the hunk colour): they take `lotusYellow2`, the operators'. The diff tints are upstream's `diff.add`
// and `diff.delete` hues, in steps that code reads on.
const KANAGAWA_LOTUS: Table = Table {
    bg: 0xf2ecbc,
    fg: 0x545464,
    muted: 0x6d6a61,
    faint: 0x88877f,
    rule: 0xa09cac,
    surface: 0xe7dba0,
    selection: 0xc9cbd1,
    accent: 0x4d699b,
    good: 0x6f894e,
    alert: 0xc84053,
    warn: 0xb35f00,
    pending: 0x5a7785,
    notable: 0x624c83,
    added: 0xd2ddb4,
    added_word: 0xc3d6b1,
    removed: 0xfdd7c4,
    removed_word: 0xfbbfab,
    blind: 0x4d699b,
    keyword: 0x624c83,
    function: 0x4d699b,
    types: 0x836f4a,
    literal: 0xb35b79,
    field: 0x5d57a3,
};

// Keywords are red, functions green and strings aqua upstream: those are
// `alert`, `good` and `pending` here. Code takes orange (the operators'),
// blue and purple (the numbers').
const EVERFOREST_DARK: Table = Table {
    bg: 0x2d353b,
    fg: 0xd3c6aa,
    muted: 0x9da9a0,
    faint: 0x859289,
    rule: 0x4f585e,
    surface: 0x343f44,
    selection: 0x3d484d,
    accent: 0x7fbbb3,
    good: 0xa7c080,
    alert: 0xe67e80,
    warn: 0xdbbc7f,
    pending: 0x83c092,
    notable: 0xd699b6,
    added: 0x425047,
    added_word: 0x3a573c,
    removed: 0x514045,
    removed_word: 0x664a50,
    blind: 0x7fbbb3,
    keyword: 0xe69875,
    function: 0x7fbbb3,
    types: 0xdbbc7f,
    literal: 0xd699b6,
    field: 0xd3c6aa,
};

const EVERFOREST_LIGHT: Table = Table {
    bg: 0xfdf6e3,
    fg: 0x5c6a72,
    muted: 0x667476,
    faint: 0x829181,
    rule: 0xe0dcc7,
    surface: 0xf4f0d9,
    selection: 0xeaedc8,
    accent: 0x3a94c5,
    good: 0x8da101,
    alert: 0xf85552,
    warn: 0xdfa000,
    pending: 0x35a77c,
    notable: 0xdf69ba,
    added: 0xeff3d1,
    added_word: 0xebf0ae,
    removed: 0xffeee8,
    removed_word: 0xffe4db,
    blind: 0x3a94c5,
    keyword: 0xf57d26,
    function: 0x3a94c5,
    types: 0xdfa000,
    literal: 0xdf69ba,
    field: 0x5c6a72,
};

// Strings are green upstream: that is `good` here. Literals take peach,
// the style guide's numbers and constants.
const CATPPUCCIN_MOCHA: Table = Table {
    bg: 0x1e1e2e,
    fg: 0xcdd6f4,
    muted: 0xa6adc8,
    faint: 0x7f849c,
    rule: 0x45475a,
    surface: 0x313244,
    selection: 0x3b3d4f,
    accent: 0x89b4fa,
    good: 0xa6e3a1,
    alert: 0xf38ba8,
    warn: 0xf9e2af,
    pending: 0x94e2d5,
    notable: 0xcba6f7,
    added: 0x394545,
    added_word: 0x475950,
    removed: 0x493446,
    removed_word: 0x5e3f53,
    blind: 0x89b4fa,
    keyword: 0xcba6f7,
    function: 0x89b4fa,
    types: 0xf9e2af,
    literal: 0xfab387,
    field: 0xeba0ac,
};

const CATPPUCCIN_LATTE: Table = Table {
    bg: 0xeff1f5,
    fg: 0x4c4f69,
    muted: 0x5c5f77,
    faint: 0x7c7f93,
    rule: 0xbcc0cc,
    surface: 0xccd0da,
    selection: 0xdee0e6,
    accent: 0x1e66f5,
    good: 0x40a02b,
    alert: 0xd20f39,
    warn: 0xdf8e1d,
    pending: 0x179299,
    notable: 0x8839ef,
    added: 0xcce1cd,
    added_word: 0xbad9b8,
    removed: 0xeacdd7,
    removed_word: 0xe8b8c6,
    blind: 0x1e66f5,
    keyword: 0x8839ef,
    function: 0x1e66f5,
    types: 0xdf8e1d,
    literal: 0xfe640b,
    field: 0xe64553,
};

/// Cendre's hard depth. The word tints are gic's: `add` and `del` at the
/// same hue, 0.085 lighter in OKLCH and at twice the chroma. A pending
/// check takes `hint`, so `info` is free for the colour-blind palette.
const CENDRE_HARD: Table = Table {
    bg: 0x171311,
    fg: 0xe6d5c2,
    muted: 0xa09384,
    faint: 0x73665b,
    rule: 0x463e3a,
    surface: 0x201b19,
    selection: 0x2f1e17,
    accent: 0xea9875,
    good: 0x43b16a,
    alert: 0xd25780,
    warn: 0xf4a21c,
    pending: 0x20c9cb,
    notable: 0x9480ba,
    added: 0x202515,
    added_word: 0x323d18,
    removed: 0x301d1b,
    removed_word: 0x532b27,
    blind: 0x58bdff,
    keyword: 0xd1766e,
    function: 0xfcba81,
    types: 0x4e89a2,
    literal: 0x99af6b,
    field: 0xea9875,
};

/// Only the grounds and tints differ between Cendre's depths.
const CENDRE_MEDIUM: Table = Table {
    bg: 0x1d1917,
    rule: 0x4e4541,
    surface: 0x26211f,
    selection: 0x36241d,
    added: 0x262c1b,
    added_word: 0x38441e,
    removed: 0x372321,
    removed_word: 0x5b312d,
    ..CENDRE_HARD
};

const CENDRE_SOFT: Table = Table {
    bg: 0x231f1d,
    rule: 0x554c48,
    surface: 0x2d2725,
    selection: 0x3d2b23,
    added: 0x2d3221,
    added_word: 0x404b25,
    removed: 0x3e2a28,
    removed_word: 0x633935,
    ..CENDRE_HARD
};

/// gic's own, derived from Cendre: see the head of this file. The
/// brightest paper and the strongest ink.
const CENDRE_LIGHT_HARD: Table = Table {
    bg: 0xfaf4f1,
    fg: 0x2b201c,
    muted: 0x685b51,
    faint: 0x908277,
    rule: 0xcdc3be,
    surface: 0xf3ece9,
    selection: 0xf4dfd6,
    accent: 0x9b4318,
    good: 0x08723a,
    alert: 0xba2462,
    warn: 0x8a5906,
    pending: 0x066e70,
    notable: 0x6f5699,
    added: 0xeaf3d7,
    added_word: 0xd5e8ae,
    removed: 0xffe5e3,
    removed_word: 0xfecec9,
    blind: 0x08699b,
    keyword: 0xa5413c,
    function: 0x844a07,
    types: 0x2f6a82,
    literal: 0x51660c,
    field: 0x9b4318,
};

/// Warmer, darker paper than hard, and a softer ink.
const CENDRE_LIGHT_MEDIUM: Table = Table {
    bg: 0xf4ebe7,
    fg: 0x332722,
    muted: 0x62564b,
    faint: 0x8b7d72,
    rule: 0xc6bab5,
    surface: 0xece3df,
    selection: 0xedd6cc,
    accent: 0x943d10,
    good: 0x026d37,
    alert: 0xb31a5c,
    warn: 0x835401,
    pending: 0x03696b,
    notable: 0x6a5193,
    added: 0xe2ebcf,
    added_word: 0xcde0a6,
    removed: 0xf8dcd9,
    removed_word: 0xfbc4be,
    blind: 0x016394,
    keyword: 0x9f3b37,
    function: 0x7e4501,
    types: 0x29647c,
    literal: 0x4c6102,
    field: 0x943d10,
};

/// The warmest, darkest paper and the softest ink.
const CENDRE_LIGHT_SOFT: Table = Table {
    bg: 0xece0dc,
    fg: 0x3a2d27,
    muted: 0x5c5045,
    faint: 0x84766b,
    rule: 0xbfb0aa,
    surface: 0xe5d8d4,
    selection: 0xe5ccc2,
    accent: 0x8d3705,
    good: 0x006632,
    alert: 0xac0e56,
    warn: 0x7c4f00,
    pending: 0x036264,
    notable: 0x644b8c,
    added: 0xd8e1c6,
    added_word: 0xc3d69d,
    removed: 0xefd2d0,
    removed_word: 0xf1bab5,
    blind: 0x015d8b,
    keyword: 0x983431,
    function: 0x754001,
    types: 0x225e76,
    literal: 0x465a00,
    field: 0x8d3705,
};

/// Contrast targets on the theme's background, with the margin the
/// terminal's tones use: text and hues 4.5:1, faint 3:1.
const TEXT: f64 = 4.6;
const FAINT: f64 = 3.1;

/// The table of `name` for `kind`; `None` for the terminal's own.
fn table(name: ThemeName, kind: Background) -> Option<Table> {
    let dark = kind == Background::Dark;
    Some(match name {
        ThemeName::Terminal => return None,
        ThemeName::Primer if dark => PRIMER_DIMMED,
        ThemeName::Primer => PRIMER_LIGHT,
        ThemeName::Kanagawa if dark => KANAGAWA_DRAGON,
        ThemeName::Kanagawa => KANAGAWA_LOTUS,
        ThemeName::Everforest if dark => EVERFOREST_DARK,
        ThemeName::Everforest => EVERFOREST_LIGHT,
        ThemeName::Catppuccin if dark => CATPPUCCIN_MOCHA,
        ThemeName::Catppuccin => CATPPUCCIN_LATTE,
        ThemeName::Cendre if dark => CENDRE_HARD,
        ThemeName::CendreMedium if dark => CENDRE_MEDIUM,
        ThemeName::CendreSoft if dark => CENDRE_SOFT,
        ThemeName::Cendre => CENDRE_LIGHT_HARD,
        ThemeName::CendreMedium => CENDRE_LIGHT_MEDIUM,
        ThemeName::CendreSoft => CENDRE_LIGHT_SOFT,
    })
}

/// The variant of `name` for `kind`; `None` for the terminal's own. Each
/// is built once: the `:theme` picker asks for every theme in each frame.
pub fn scheme(name: ThemeName, kind: Background) -> Option<Scheme> {
    static BUILT: [[OnceLock<Scheme>; 2]; ThemeName::ALL.len()] =
        [const { [const { OnceLock::new() }; 2] }; ThemeName::ALL.len()];
    let t = table(name, kind)?;
    let cell = &BUILT[name as usize][usize::from(kind == Background::Dark)];
    Some(*cell.get_or_init(|| build(&t, kind)))
}

/// `t` after the contrast rule.
fn build(t: &Table, kind: Background) -> Scheme {
    let rgb = |v: u32| [(v >> 16) as u8, (v >> 8) as u8, v as u8];
    let (fg, bg, surface, selection) = (rgb(t.fg), rgb(t.bg), rgb(t.surface), rgb(t.selection));
    // A diff tint gives way toward the background until the code on it
    // reads.
    let tint = |c: [u8; 3]| {
        (0..=50)
            .map(|i| blend(bg, c, f64::from(i) / 50.0))
            .find(|x| contrast(fg, *x) >= TEXT)
            .unwrap_or(bg)
    };
    let (added, added_word) = (tint(rgb(t.added)), tint(rgb(t.added_word)));
    let (removed, removed_word) = (tint(rgb(t.removed)), tint(rgb(t.removed_word)));
    let blind_added = tint(blend(rgb(t.blind), bg, 0.15));
    let blind_added_word = tint(blend(rgb(t.blind), bg, 0.3));
    let ink = match kind {
        Background::Dark => [0xff; 3],
        Background::Light => [0; 3],
    };
    let tone = |v: u32, target: f64| reach(rgb(v), ink, &[bg, surface], target);
    // States sit on the background, on chips and banners (the surface)
    // and on the selected row; added and removed text on its own tint.
    let state = |v: u32, tint: [u8; 3]| reach(rgb(v), ink, &[bg, surface, selection, tint], TEXT);
    // Code sits on the background and on the line tints.
    let code = |v: u32| reach(rgb(v), ink, &[bg, added, removed], TEXT);
    let codes = [t.keyword, t.function, t.types, t.literal, t.field].map(code);
    let pending = state(t.pending, bg);
    let (good, alert) = (state(t.good, added), state(t.alert, removed));
    let blind = state(t.blind, blind_added);
    // Moved code is every colour of code on a faint tint, or its line's
    // colour: the tint gives way until each of them reads.
    let on_moved = [codes.as_slice(), &[fg, good, alert, blind]].concat();
    let under_moved = |hue: [u8; 3], alpha: f64| {
        (0..=20)
            .map(|i| blend(hue, bg, alpha * (1.0 - f64::from(i) / 20.0)))
            .find(|x| on_moved.iter().all(|c| contrast(*c, *x) >= TEXT))
            .unwrap_or(bg)
    };
    let muted = tone(t.muted, TEXT);
    let faint = tone(t.faint, FAINT);
    let selected_muted = if contrast(muted, selection) >= TEXT - 0.1 {
        muted
    } else {
        fg
    };
    let selected_faint = if contrast(faint, selection) >= FAINT - 0.1 {
        faint
    } else {
        selected_muted
    };
    Scheme {
        bg,
        fg,
        muted,
        faint,
        rule: rgb(t.rule),
        surface,
        selection,
        accent: state(t.accent, bg),
        good,
        alert,
        warn: state(t.warn, bg),
        pending,
        notable: state(t.notable, bg),
        added,
        added_word,
        removed,
        removed_word,
        moved: under_moved(pending, 0.13),
        blind_moved: under_moved(fg, 0.1),
        blind,
        blind_added,
        blind_added_word,
        keyword: codes[0],
        function: codes[1],
        types: codes[2],
        literal: codes[3],
        field: codes[4],
        blind_code: [t.keyword, t.function, t.types, t.literal, t.field].map(|c| c == t.blind),
        selected_muted,
        selected_faint,
    }
}

/// `c`, moved toward `ink` in steps of 2% until it meets `target` on
/// each of `on`; `ink` itself if nothing on the way does.
fn reach(c: [u8; 3], ink: [u8; 3], on: &[[u8; 3]], target: f64) -> [u8; 3] {
    (0..=50)
        .map(|i| blend(ink, c, f64::from(i) / 50.0))
        .find(|x| on.iter().all(|b| contrast(*x, *b) >= target))
        .unwrap_or(ink)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every variant meets its targets on its own background: text and
    /// hues 4.5:1, faint 3:1 (design.md). Upstream colours that fail are
    /// raised; the others stay as they are.
    #[test]
    fn every_variant_meets_its_targets() {
        for name in ThemeName::ALL.into_iter().skip(1) {
            for kind in [Background::Dark, Background::Light] {
                let s = scheme(name, kind).unwrap();
                for (role, c) in [
                    ("fg", s.fg),
                    ("muted", s.muted),
                    ("accent", s.accent),
                    ("good", s.good),
                    ("alert", s.alert),
                    ("warn", s.warn),
                    ("pending", s.pending),
                    ("notable", s.notable),
                ] {
                    for on in [s.bg, s.surface] {
                        let ratio = contrast(c, on);
                        assert!(ratio >= 4.5, "{name:?} {kind:?} {role}: {ratio:.2}");
                    }
                }
                assert!(contrast(s.faint, s.bg) >= 3.0, "{name:?} {kind:?} faint");
                // Code reads on every diff tint.
                for tint in [s.added, s.added_word, s.removed, s.removed_word] {
                    let ratio = contrast(s.fg, tint);
                    assert!(ratio >= 4.5, "{name:?} {kind:?} tint: {ratio:.2}");
                }
                // Every colour of code reads on moved code's tint, which
                // can be told from the background (NEX-300).
                for tint in [s.moved, s.blind_moved] {
                    for c in [
                        s.fg, s.good, s.alert, s.blind, s.keyword, s.function, s.types, s.literal,
                        s.field,
                    ] {
                        let ratio = contrast(c, tint);
                        assert!(ratio >= 4.4, "{name:?} {kind:?} moved: {ratio:.2}");
                    }
                    assert_ne!(tint, s.bg, "{name:?} {kind:?}");
                }
            }
        }
        // A colour that passes keeps its upstream value. Primer light's
        // green misses on the selected row and its own tint: it is raised.
        let primer = scheme(ThemeName::Primer, Background::Light).unwrap();
        assert_eq!(primer.pending, [0x00, 0x6a, 0x80]);
        assert_ne!(primer.good, [0x1a, 0x7f, 0x37]);
        // Catppuccin latte's green fails upstream (3.0:1): it is raised.
        let latte = scheme(ThemeName::Catppuccin, Background::Light).unwrap();
        assert_ne!(latte.good, [0x40, 0xa0, 0x2b]);
    }

    /// Founder, 2026-11-05: Cendre light has three depths. Hard has the
    /// brightest paper and the strongest ink; medium and soft are
    /// warmer, darker paper. Every ground and pigment differs.
    #[test]
    fn cendre_light_has_three_depths() {
        let light = |n| scheme(n, Background::Light).unwrap();
        let depths = [
            ThemeName::Cendre,
            ThemeName::CendreMedium,
            ThemeName::CendreSoft,
        ]
        .map(light);
        // Brightness as contrast with black; warmth as red over blue.
        let bright = |s: &Scheme| contrast(s.bg, [0; 3]);
        let ink = |s: &Scheme| contrast(s.fg, s.bg);
        let warm = |s: &Scheme| i32::from(s.bg[0]) - i32::from(s.bg[2]);
        for pair in depths.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            assert!(bright(a) > bright(b), "darker paper");
            assert!(ink(a) > ink(b), "softer ink");
            assert!(warm(a) < warm(b), "warmer paper");
            for (x, y) in [
                (a.bg, b.bg),
                (a.fg, b.fg),
                (a.surface, b.surface),
                (a.selection, b.selection),
                (a.accent, b.accent),
                (a.good, b.good),
                (a.keyword, b.keyword),
            ] {
                assert_ne!(x, y);
            }
        }
        // Visibly apart side by side: the papers differ by more than a
        // rounding step.
        assert!(bright(&depths[0]) / bright(&depths[2]) > 1.1);
    }

    #[test]
    fn the_terminal_has_no_scheme() {
        assert_eq!(scheme(ThemeName::Terminal, Background::Dark), None);
    }

    /// NEX-306: code reads on the background and on both line tints, and
    /// each state on the selected row, in every variant.
    #[test]
    fn code_and_states_read_where_they_are_drawn() {
        for name in ThemeName::ALL.into_iter().skip(1) {
            for kind in [Background::Dark, Background::Light] {
                let s = scheme(name, kind).unwrap();
                let code = [s.keyword, s.function, s.types, s.literal, s.field];
                for c in code {
                    for on in [s.bg, s.added, s.removed] {
                        let ratio = contrast(c, on);
                        assert!(ratio >= 4.5, "{name:?} {kind:?} code: {ratio:.2}");
                    }
                }
                let states = [s.accent, s.good, s.alert, s.warn, s.pending, s.notable];
                for c in states {
                    let ratio = contrast(c, s.selection);
                    assert!(ratio >= 4.5, "{name:?} {kind:?} selected: {ratio:.2}");
                }
                assert!(contrast(s.good, s.added) >= 4.5, "{name:?} {kind:?}");
                assert!(contrast(s.alert, s.removed) >= 4.5, "{name:?} {kind:?}");
            }
        }
    }

    /// NEX-306: a raised colour moves toward white or black, so it keeps
    /// its hue: a state stays the state it was. (Toward the text colour,
    /// Catppuccin latte's green turned grey-blue.)
    #[test]
    fn a_raised_colour_keeps_its_hue() {
        let rgb = |v: u32| [(v >> 16) as u8, (v >> 8) as u8, v as u8];
        let mut raised = 0;
        for name in ThemeName::ALL.into_iter().skip(1) {
            for kind in [Background::Dark, Background::Light] {
                let (t, s) = (table(name, kind).unwrap(), scheme(name, kind).unwrap());
                let pairs = [
                    (t.accent, s.accent),
                    (t.good, s.good),
                    (t.alert, s.alert),
                    (t.warn, s.warn),
                    (t.pending, s.pending),
                    (t.notable, s.notable),
                    (t.keyword, s.keyword),
                    (t.function, s.function),
                    (t.types, s.types),
                    (t.literal, s.literal),
                ];
                for (from, to) in pairs {
                    let from = rgb(from);
                    if from == to {
                        continue;
                    }
                    raised += 1;
                    let turn = (hue(from) - hue(to)).abs();
                    let turn = turn.min(360.0 - turn);
                    assert!(
                        turn <= 6.0,
                        "{name:?} {kind:?} {from:?} → {to:?}: {turn:.1}°"
                    );
                }
            }
        }
        assert!(raised > 0, "no colour was raised");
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
}
