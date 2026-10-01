//! Native stacked PRs (NEX-39): where a PR sits in its stack, read-only.
//! GitHub's stacks are a public preview (2026-07-30); the docs say so.
//! Position 1 is next to the stack's base. Merged and closed layers stay
//! in the stack and count in its size, so "layer 2 of 7" alone can hide a
//! merged layer below: the PR view counts the layers below by state.

use ngt_proto::PrState;

/// A PR's place in its stack, as the host said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The stack's number in its repo (from the issue and PR numbers).
    pub number: u64,
    /// Layers in the stack, merged and closed ones too.
    pub size: u64,
    /// 1 is next to the base.
    pub position: u64,
    /// The branch the whole stack targets.
    pub base_ref: String,
}

/// One layer of a stack, from a detail read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub position: u64,
    pub number: u64,
    pub state: PrState,
    pub draft: bool,
}

/// The layers of one stack, as one detail read got them: maybe not all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layers {
    pub number: u64,
    pub size: u64,
    pub layers: Vec<Layer>,
}

impl Layers {
    /// The layers below `place`, where PR `number` sits; `None` when they
    /// are of another stack, size or order than the place (the place was
    /// read later), or not all were read.
    pub fn below(&self, place: &Place, number: u64) -> Option<Below> {
        let here = self
            .layers
            .iter()
            .any(|l| l.position == place.position && l.number == number);
        (here && self.number == place.number && self.size == place.size)
            .then(|| below(&self.layers, place))
            .flatten()
    }
}

/// The layers below a PR, by state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Below {
    pub merged: u64,
    pub open: u64,
    pub draft: u64,
    pub closed: u64,
}

/// The layers below `place`; `None` when not all of them were read.
fn below(layers: &[Layer], place: &Place) -> Option<Below> {
    let below: Vec<&Layer> = layers
        .iter()
        .filter(|l| l.position < place.position)
        .collect();
    // Positions run from 1: each one below must be there once.
    let all = (1..place.position).all(|p| below.iter().filter(|l| l.position == p).count() == 1);
    all.then(|| {
        below.iter().fold(Below::default(), |mut b, l| {
            match (l.state, l.draft) {
                (PrState::Merged, _) => b.merged += 1,
                (PrState::Closed, _) => b.closed += 1,
                (PrState::Open, true) => b.draft += 1,
                (PrState::Open, false) => b.open += 1,
            }
            b
        })
    })
}

impl Below {
    /// "1 merged, 2 open below", or "nothing below" for the first layer.
    pub fn words(&self) -> String {
        let parts: Vec<String> = [
            (self.merged, "merged"),
            (self.open, "open"),
            (self.draft, "draft"),
            (self.closed, "closed"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, w)| format!("{n} {w}"))
        .collect();
        if parts.is_empty() {
            "nothing below".into()
        } else {
            format!("{} below", parts.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(position: u64, state: PrState, draft: bool) -> Layer {
        Layer {
            position,
            number: 100 + position,
            state,
            draft,
        }
    }

    fn place(position: u64) -> Place {
        Place {
            number: 99,
            size: 4,
            position,
            base_ref: "main".into(),
        }
    }

    #[test]
    fn layers_below_are_counted_by_state() {
        let layers = [
            layer(3, PrState::Open, false),
            layer(1, PrState::Merged, false),
            layer(2, PrState::Open, true),
            layer(4, PrState::Closed, false),
        ];
        let got = below(&layers, &place(3)).unwrap();
        assert_eq!(got.words(), "1 merged, 1 draft below");
        assert_eq!(below(&layers, &place(1)).unwrap().words(), "nothing below");
    }

    /// Layers of another stack, size or order than the place's say
    /// nothing.
    #[test]
    fn layers_of_another_read_are_not_used() {
        let layers = Layers {
            number: 99,
            size: 4,
            layers: vec![
                layer(1, PrState::Merged, false),
                layer(2, PrState::Open, false),
            ],
        };
        assert!(layers.below(&place(2), 102).is_some());
        let grown = Place {
            size: 5,
            ..place(2)
        };
        assert_eq!(layers.below(&grown, 102), None);
        let other = Place {
            number: 98,
            ..place(2)
        };
        assert_eq!(layers.below(&other, 102), None);
        // The PR moved in its stack since the layers were read.
        assert_eq!(layers.below(&place(2), 103), None);
    }

    /// A layer below that was not read makes the count unknown, never 0.
    #[test]
    fn a_missing_layer_below_is_unknown() {
        let layers = [
            layer(1, PrState::Merged, false),
            layer(3, PrState::Open, false),
        ];
        assert_eq!(below(&layers, &place(3)), None);
        assert_eq!(below(&layers, &place(2)).unwrap().words(), "1 merged below");
    }
}
