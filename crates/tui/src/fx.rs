//! Motion (NEX-255, doc 39 §10 and §13): a changed row's tint, as a pure
//! function of time, so a frame drawn late, a row scrolled away or a
//! test clock all give the same step. Effects run only in the full
//! colour tier and never move anything: navigation, popups and tabs do
//! not animate. A frame timer runs only while a tint still changes.

use ngt_core::changes::Change;
use ngt_core::config::Motion;
use ratatui::style::Color;

use crate::theme::Theme;

/// An escalation's tint holds this long, an update's this long; then
/// both fade in `STEPS` eased steps over `FADE_MS` (founder, round 2).
pub const ESCALATION_HOLD_MS: i64 = 2_000;
pub const UPDATE_HOLD_MS: i64 = 1_500;
pub const FADE_MS: i64 = 1_000;
pub const STEPS: i64 = 8;
/// Reduced motion: the tint stays, still, this long.
pub const REDUCED_MS: i64 = 2_500;

/// The hue's share over the row's background: calm, not glaring.
const ESCALATION_SHARE: f64 = 0.30;
const UPDATE_SHARE: f64 = 0.22;

/// A row's tint at a moment, and when it next changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tint {
    /// `None`: the row's normal style.
    pub colour: Option<Color>,
    /// When to draw again for the next step; `None`: it never changes.
    pub next_ms: Option<i64>,
}

const OFF: Tint = Tint {
    colour: None,
    next_ms: None,
};

/// The tint of a row that changed `since_ms`, at `now_ms`, over `under`
/// (the row's own background: the selection's, or `None`).
pub fn tint(change: Change, since_ms: i64, now_ms: i64, under: Option<Color>, t: &Theme) -> Tint {
    let (hue, hold, share) = match change {
        Change::Escalation => (t.alert, ESCALATION_HOLD_MS, ESCALATION_SHARE),
        Change::Update => (t.accent, UPDATE_HOLD_MS, UPDATE_SHARE),
    };
    let elapsed = (now_ms - since_ms).max(0);
    let at = |alpha: f64, next_ms: Option<i64>| match t.tint(hue, under, alpha) {
        Some(colour) => Tint {
            colour: Some(colour),
            next_ms,
        },
        None => OFF,
    };
    match t.motion {
        Motion::None => OFF,
        Motion::Reduced if elapsed < REDUCED_MS => at(share, Some(since_ms + REDUCED_MS)),
        Motion::Reduced => OFF,
        Motion::Full if elapsed < hold => at(share, Some(since_ms + hold)),
        Motion::Full => {
            // Step 1 starts as the hold ends; the last step is the row's
            // own style.
            let step = (elapsed - hold) * STEPS / FADE_MS + 1;
            if step >= STEPS {
                return OFF;
            }
            let left = 1.0 - ease(step as f64 / STEPS as f64);
            at(share * left, Some(since_ms + hold + step * FADE_MS / STEPS))
        }
    }
}

/// Ease in and out (smoothstep): slow at both ends.
fn ease(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Background, Colours};
    use ngt_core::config::IconSet;

    fn toned(motion: Motion) -> Theme {
        Theme::new(IconSet::Unicode, true)
            .truecolor(true)
            .with_background(
                Some(Background::Dark),
                Some(Colours {
                    fg: [0xdc; 3],
                    bg: [0x15, 0x19, 0x1f],
                }),
            )
            .motion(motion)
    }

    /// NEX-255: an update holds its tint, fades in 8 steps, each a little
    /// nearer the background, and ends exactly on the row's own style;
    /// the next frame is due only while it changes.
    #[test]
    fn a_tint_holds_fades_in_steps_and_ends_on_the_normal_style() {
        let t = toned(Motion::Full);
        let at = |ms: i64| tint(Change::Update, 0, ms, None, &t);
        let held = at(0);
        assert!(held.colour.is_some());
        assert_eq!(held.next_ms, Some(UPDATE_HOLD_MS));
        assert_eq!(at(UPDATE_HOLD_MS - 1).colour, held.colour);
        let mut last = held.colour;
        let mut steps = 0;
        let mut ms = UPDATE_HOLD_MS;
        while let Some(colour) = at(ms).colour {
            assert_ne!(Some(colour), last, "each step moves");
            last = Some(colour);
            steps += 1;
            ms = at(ms).next_ms.unwrap();
        }
        assert_eq!(steps, STEPS - 1, "the last of 8 steps is the normal style");
        assert_eq!(at(UPDATE_HOLD_MS + FADE_MS), OFF);
        assert_eq!(at(UPDATE_HOLD_MS + FADE_MS + 60_000), OFF, "no timer after");
        // An escalation holds longer, in the alert hue.
        let red = tint(Change::Escalation, 0, UPDATE_HOLD_MS, None, &t);
        assert!(red.colour.is_some() && red.colour != held.colour);
    }

    /// Reduced motion: still, then off; none: never; no tint without the
    /// terminal's colours (basic tier) or without colour.
    #[test]
    fn reduced_none_and_basic_tiers_do_not_fade() {
        let reduced = toned(Motion::Reduced);
        let a = tint(Change::Update, 0, 0, None, &reduced);
        let b = tint(Change::Update, 0, REDUCED_MS - 1, None, &reduced);
        assert!(a.colour.is_some() && a == b);
        assert_eq!(a.next_ms, Some(REDUCED_MS));
        assert_eq!(tint(Change::Update, 0, REDUCED_MS, None, &reduced), OFF);
        assert_eq!(tint(Change::Update, 0, 0, None, &toned(Motion::None)), OFF);
        let basic = Theme::new(IconSet::Unicode, true);
        assert_eq!(tint(Change::Escalation, 0, 0, None, &basic), OFF);
        assert_eq!(
            tint(
                Change::Escalation,
                0,
                0,
                None,
                &Theme::new(IconSet::Unicode, false)
            ),
            OFF
        );
    }
}
