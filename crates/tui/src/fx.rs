//! Motion (NEX-255, doc 39 §10 and §13): a changed row's tint, as a pure
//! function of time, so a frame drawn late, a row scrolled away or a
//! test clock all give the same step. Effects run only in the full
//! colour tier and never move anything: navigation, popups and tabs do
//! not animate. A frame timer runs only while a tint still changes.

use gic_core::changes::Change;
use gic_core::config::Motion;
use ratatui::style::Color;

use crate::theme::Theme;

/// An escalation's tint holds this long, an update's this long; then
/// both fade in `STEPS` eased steps over `FADE_MS` (founder, round 2).
pub const ESCALATION_HOLD_MS: i64 = 2_000;
pub const UPDATE_HOLD_MS: i64 = 1_500;
pub const FADE_MS: i64 = 1_000;
pub const STEPS: i64 = 8;
/// A confirmed write's tint: short, as a result of the user's own act.
pub const CONFIRM_HOLD_MS: i64 = 150;
pub const CONFIRM_FADE_MS: i64 = 600;
/// Reduced motion: the tint stays, still, this long, or as long as its
/// full effect when that is shorter.
pub const REDUCED_MS: i64 = 2_500;

/// The main red badge's pulse (NEX-268): one cycle rises and falls in
/// `PULSE_STEPS` eased steps. Then the badge is static.
pub const PULSE_MS: i64 = 600;
pub const PULSE_CYCLES: i64 = 2;
pub const PULSE_STEPS: i64 = 8;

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
    fade(hue, hold, FADE_MS, share, since_ms, now_ms, under, t)
}

/// A write that went through (doc 39 §13): its `✓` message gets the
/// accent tint for `CONFIRM_HOLD_MS`, then a `CONFIRM_FADE_MS` fade.
pub fn confirm(since_ms: i64, now_ms: i64, under: Option<Color>, t: &Theme) -> Tint {
    fade(
        t.accent,
        CONFIRM_HOLD_MS,
        CONFIRM_FADE_MS,
        UPDATE_SHARE,
        since_ms,
        now_ms,
        under,
        t,
    )
}

/// The pulse of an escalation on the top line, from `since_ms`: only full
/// motion in the full colour tier has it. Its peak is the escalation's
/// share, or less where the body colour would not read on that.
pub fn pulse(since_ms: i64, now_ms: i64, t: &Theme) -> Tint {
    let step_ms = PULSE_MS / PULSE_STEPS;
    let step = (now_ms - since_ms).max(0) / step_ms;
    if t.motion != Motion::Full || step >= PULSE_STEPS * PULSE_CYCLES {
        return OFF;
    }
    let x = (step % PULSE_STEPS) as f64 / PULSE_STEPS as f64;
    let level = ease(1.0 - (2.0 * x - 1.0).abs());
    let share = t.readable_share(t.alert, ESCALATION_SHARE);
    match t.tint(t.alert, None, share * level) {
        Some(colour) if share > 0.0 => Tint {
            // Each cycle starts and ends on the badge's own style.
            colour: (level > 0.0).then_some(colour),
            next_ms: Some(since_ms + (step + 1) * step_ms),
        },
        _ => OFF,
    }
}

/// `hue` over `under` at `share`, held `hold_ms`, then faded in `STEPS`
/// eased steps over `fade_ms`; the last step is the normal style.
#[allow(clippy::too_many_arguments)]
fn fade(
    hue: ratatui::style::Style,
    hold_ms: i64,
    fade_ms: i64,
    share: f64,
    since_ms: i64,
    now_ms: i64,
    under: Option<Color>,
    t: &Theme,
) -> Tint {
    let elapsed = (now_ms - since_ms).max(0);
    let still = REDUCED_MS.min(hold_ms + fade_ms);
    let at = |alpha: f64, next_ms: Option<i64>| match t.tint(hue, under, alpha) {
        Some(colour) => Tint {
            colour: Some(colour),
            next_ms,
        },
        None => OFF,
    };
    match t.motion {
        Motion::None => OFF,
        Motion::Reduced if elapsed < still => at(share, Some(since_ms + still)),
        Motion::Reduced => OFF,
        Motion::Full if elapsed < hold_ms => at(share, Some(since_ms + hold_ms)),
        Motion::Full => {
            // Step 1 starts as the hold ends; the last step is the
            // normal style.
            let step = (elapsed - hold_ms) * STEPS / fade_ms + 1;
            if step >= STEPS {
                return OFF;
            }
            let left = 1.0 - ease(step as f64 / STEPS as f64);
            at(
                share * left,
                Some(since_ms + hold_ms + step * fade_ms / STEPS),
            )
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
    use gic_core::config::IconSet;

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

    /// NEX-268: the pulse rises and falls twice in 1.2 s, in steps that
    /// each differ from the last, and asks for no frame after. Reduced
    /// motion, none, and fewer colours have no pulse and no timer.
    #[test]
    fn the_pulse_runs_two_cycles_and_stops() {
        let t = toned(Motion::Full);
        let mut ms = 0;
        let mut seen = vec![pulse(0, 0, &t).colour];
        while let Some(next) = pulse(0, ms, &t).next_ms {
            assert!(next > ms);
            ms = next;
            seen.push(pulse(0, ms, &t).colour);
        }
        assert_eq!(ms, PULSE_MS * PULSE_CYCLES);
        assert_eq!(seen.len() as i64, PULSE_STEPS * PULSE_CYCLES + 1);
        assert!(seen.windows(2).all(|w| w[0] != w[1]), "{seen:?}");
        let own: Vec<_> = (0..seen.len()).filter(|i| seen[*i].is_none()).collect();
        assert_eq!(own, [0, 8, 16], "a cycle starts and ends on its own style");
        assert_eq!(pulse(0, ms + 60_000, &t), OFF);
        for t in [
            toned(Motion::Reduced),
            toned(Motion::None),
            Theme::new(IconSet::Unicode, true),
            Theme::new(IconSet::Unicode, false),
        ] {
            for ms in [0, 75, 300, 900] {
                assert_eq!(pulse(0, ms, &t), OFF);
            }
        }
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
        // A short effect stays still only as long as its full run.
        let short = CONFIRM_HOLD_MS + CONFIRM_FADE_MS;
        let c = confirm(0, 0, None, &reduced);
        assert!(c.colour.is_some() && c.next_ms == Some(short), "{c:?}");
        assert_eq!(confirm(0, short, None, &reduced), OFF);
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
