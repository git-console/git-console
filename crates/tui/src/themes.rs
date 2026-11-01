//! Built-in themes (NEX-256): fixed palettes for 24-bit colour, each a
//! dark and a light variant. The values are the upstream projects' own
//! (MIT; notices in `THIRD-PARTY-NOTICES.md`), mapped to ngt's roles
//! (`docs/specs/design.md`). A colour that does not meet its contrast
//! target on the theme's background and surface moves toward the text
//! colour until it does (founder, 2026-11-01); a diff tint gives way
//! toward the background until code on it reads.
//!
//! - Primer: © GitHub, `@primer/primitives` v11 (dark dimmed, light).
//! - Kanagawa: © Tommaso Laurenzi, kanagawa.nvim (dragon, lotus).
//! - Everforest: © sainnhe, everforest (dark and light, medium).
//! - Catppuccin: © Catppuccin, palette (mocha, latte).

use ngt_core::config::ThemeName;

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
}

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
};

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
    pending: 0x8ea4a2,
    notable: 0xa292a3,
    added: 0x2b3328,
    added_word: 0x3d4a33,
    removed: 0x43242b,
    removed_word: 0x5f2f37,
};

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
    added: 0xd8daa9,
    added_word: 0xc7cf8f,
    removed: 0xedcba5,
    removed_word: 0xe6b48c,
};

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
    added_word: 0x4f6152,
    removed: 0x514045,
    removed_word: 0x664a50,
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
    good: 0x849715,
    alert: 0xf85552,
    warn: 0xac8b2c,
    pending: 0x39a07b,
    notable: 0xd369b4,
    added: 0xf0f1d2,
    added_word: 0xe5e6c5,
    removed: 0xfde3da,
    removed_word: 0xfadbd0,
};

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
    removed: 0xe9c4cf,
    removed_word: 0xe8b8c6,
};

/// Contrast targets on the theme's background, with the margin the
/// terminal's tones use: text and hues 4.5:1, faint 3:1.
const TEXT: f64 = 4.6;
const FAINT: f64 = 3.1;

/// The variant of `name` for `kind`; `None` for the terminal's own.
pub fn scheme(name: ThemeName, kind: Background) -> Option<Scheme> {
    let dark = kind == Background::Dark;
    let t = match name {
        ThemeName::Terminal => return None,
        ThemeName::Primer if dark => PRIMER_DIMMED,
        ThemeName::Primer => PRIMER_LIGHT,
        ThemeName::Kanagawa if dark => KANAGAWA_DRAGON,
        ThemeName::Kanagawa => KANAGAWA_LOTUS,
        ThemeName::Everforest if dark => EVERFOREST_DARK,
        ThemeName::Everforest => EVERFOREST_LIGHT,
        ThemeName::Catppuccin if dark => CATPPUCCIN_MOCHA,
        ThemeName::Catppuccin => CATPPUCCIN_LATTE,
    };
    let rgb = |v: u32| [(v >> 16) as u8, (v >> 8) as u8, v as u8];
    let (fg, bg, surface) = (rgb(t.fg), rgb(t.bg), rgb(t.surface));
    // Text and states sit on the background and on chips and banners
    // (the surface): each meets its target on both.
    let raise = |v: u32, target: f64| reach(rgb(v), fg, &[bg, surface], target);
    // A diff tint gives way toward the background until the code on it
    // reads.
    let tint = |v: u32| {
        (0..=50)
            .map(|i| blend(bg, rgb(v), f64::from(i) / 50.0))
            .find(|x| contrast(fg, *x) >= TEXT)
            .unwrap_or(bg)
    };
    Some(Scheme {
        bg,
        fg,
        muted: raise(t.muted, TEXT),
        faint: raise(t.faint, FAINT),
        rule: rgb(t.rule),
        surface,
        selection: rgb(t.selection),
        accent: raise(t.accent, TEXT),
        good: raise(t.good, TEXT),
        alert: raise(t.alert, TEXT),
        warn: raise(t.warn, TEXT),
        pending: raise(t.pending, TEXT),
        notable: raise(t.notable, TEXT),
        added: tint(t.added),
        added_word: tint(t.added_word),
        removed: tint(t.removed),
        removed_word: tint(t.removed_word),
    })
}

/// `c`, moved toward `fg` in steps of 2% until it meets `target` on
/// each of `on`; `fg` itself if nothing on the way does.
fn reach(c: [u8; 3], fg: [u8; 3], on: &[[u8; 3]], target: f64) -> [u8; 3] {
    (0..=50)
        .map(|i| blend(fg, c, f64::from(i) / 50.0))
        .find(|x| on.iter().all(|b| contrast(*x, *b) >= target))
        .unwrap_or(fg)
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
            }
        }
        // A colour that passes keeps its upstream value.
        let primer = scheme(ThemeName::Primer, Background::Light).unwrap();
        assert_eq!(primer.good, [0x1a, 0x7f, 0x37]);
        // Catppuccin latte's green fails upstream (3.0:1): it is raised.
        let latte = scheme(ThemeName::Catppuccin, Background::Light).unwrap();
        assert_ne!(latte.good, [0x40, 0xa0, 0x2b]);
    }

    #[test]
    fn the_terminal_has_no_scheme() {
        assert_eq!(scheme(ThemeName::Terminal, Background::Dark), None);
    }
}
