//! The sizes and distances that new copper has to keep, which readers take from the design rules of a board and
//! routers and checks work with.

use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::board::{Board, DiffPair, NetId};
use crate::geometry::Coord;

/// Sizes of the copper of a net, in nanometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct NetRule {
    /// Least distance to other nets.
    pub clearance: Coord,
    /// Preferred track width.
    pub track_width: Coord,
    /// Preferred copper diameter of vias.
    pub via_diameter: Coord,
    /// Preferred hole diameter of vias.
    pub via_drill: Coord,
    /// Sizes for the two nets of a differential pair, when the source has them.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub pair: Option<PairRule>,
}

/// Sizes of the tracks of a differential pair, in nanometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PairRule {
    /// Preferred width of both tracks.
    pub width: Coord,
    /// Preferred space between the two. The two nets of a pair may come this near to each other where their clearance
    /// is larger.
    pub gap: Coord,
}

impl Default for NetRule {
    /// 0.2 mm tracks and clearance, 0.6 mm vias with a 0.3 mm hole.
    fn default() -> Self {
        Self {
            clearance: 200_000,
            track_width: 200_000,
            via_diameter: 600_000,
            via_drill: 300_000,
            pair: None,
        }
    }
}

/// The rules of a board that new copper has to keep.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Rules {
    /// For nets whose class is not in `classes`.
    pub default: NetRule,
    /// By the name of the net class ([`Net::class`](crate::board::Net::class)).
    pub classes: BTreeMap<String, NetRule>,
    /// Least distance of copper to the board edge.
    pub edge_clearance: Coord,
    /// Least distance between the walls of two holes.
    pub hole_to_hole: Coord,
}

impl Default for Rules {
    /// [`NetRule::default`], 0.3 mm to the edge and 0.25 mm between holes.
    fn default() -> Self {
        Self {
            default: NetRule::default(),
            classes: BTreeMap::new(),
            edge_clearance: 300_000,
            hole_to_hole: 250_000,
        }
    }
}

impl Rules {
    /// The sizes for a net: those of the most important of its classes
    /// ([`Net::all_classes`](crate::board::Net::all_classes)) that has a rule.
    pub fn of(&self, board: &Board, net: Option<NetId>) -> &NetRule {
        net.and_then(|n| board.nets.get(n))
            .and_then(|net| net.all_classes().find_map(|class| self.classes.get(class)))
            .unwrap_or(&self.default)
    }

    /// The least distance between copper of two nets: the larger clearance of the two, or the gap of their pair where
    /// that is less.
    pub fn clearance(&self, board: &Board, [a, b]: [Option<NetId>; 2]) -> Coord {
        let rules = [a, b].map(|net| self.of(board, net));
        let clearance = rules[0].clearance.max(rules[1].clearance);
        let (Some(a), Some(b)) = (a, b) else {
            return clearance;
        };
        let Some(gap) = rules
            .iter()
            .filter_map(|rule| rule.pair)
            .map(|pair| pair.gap)
            .max()
        else {
            return clearance;
        };
        let halves = |pair: &DiffPair| [[a, b], [b, a]].contains(&[pair.positive, pair.negative]);
        if gap < clearance && board.diff_pairs.iter().any(halves) {
            gap
        } else {
            clearance
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Net;

    #[test]
    fn a_net_in_several_classes_takes_the_first_rule_there_is() {
        // PV-BOARD-3.3, PV-BOARD-10.3
        let rule = |track_width| NetRule {
            track_width,
            ..NetRule::default()
        };
        let rules = Rules {
            classes: [("Power".into(), rule(400_000)), ("Fast".into(), rule(1))].into(),
            ..Rules::default()
        };
        let mut board = Board::new(2);
        board.nets.push(Net {
            class: Some("Digital".into()),
            classes: ["Digital", "Power", "Fast"].map(Into::into).into(),
            ..Net::new("VCC")
        });
        board.nets.push(Net::new("CLK"));
        assert_eq!(rules.of(&board, Some(0)).track_width, 400_000);
        assert_eq!(rules.of(&board, Some(1)), &rules.default);
        assert_eq!(rules.of(&board, None), &rules.default);
        let net = &board.nets[0];
        let all: Vec<_> = net.all_classes().collect();
        assert_eq!(all, ["Digital", "Power", "Fast"]);
        assert!(net.in_class("Power") && !net.in_class("power"));
        let one = Net {
            class: Some("Power".into()),
            ..Net::new("VIN")
        };
        assert!(one.in_class("Power"));
    }
}
