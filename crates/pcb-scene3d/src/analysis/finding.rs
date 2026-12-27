//! What the board does not say, says twice, or says and is not built.

use std::fmt;

use ecad_model::board::NetId;
use ecad_model::layer::Layer;

use super::{HoleRef, Origin};

/// What a finding means for the solids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    /// The board leaves it open and a value was taken.
    Assumed,
    /// The board lacks it, and what depends on it was left out or has no name.
    Missing,
    /// The board has it and it is not built.
    Unsupported,
    /// The board contradicts itself, or joins what it names apart.
    Invalid,
}

/// A thickness that the board does not give.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Thickness {
    /// Of a copper layer.
    Foil(Layer),
    /// Of the dielectric under a copper layer: what is left of the board was divided up.
    Dielectric(Layer),
    /// Of the copper on the walls of holes.
    HoleWall,
    /// Of the copper that closes capped holes.
    Cap,
    /// Of the copper on an edge, by index in `Board::plated_edges`.
    Edge(usize),
}

/// Why a plated edge, or a part of it, was not built.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum EdgeProblem {
    /// The board has no such contour, or it encloses nothing.
    NoContour,
    /// An end of the part is not on the contour.
    OffContour {
        /// How far away it is, millimetres.
        distance: f64,
    },
    /// The contour passes an end of the part more than once.
    Ambiguous,
    /// The part begins where it ends. The whole contour is given without a part.
    Empty,
    /// The layers are the same one, or the board does not have them.
    Span,
    /// The contour is not the edge of the board there: a cut-out took it away, or another
    /// outline goes on behind it. The rest was built.
    NotOnEdge {
        /// Length left out, millimetres.
        length: f64,
    },
}

/// One thing to know about the solids. Its text names objects by their index in the board.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Finding {
    /// No outline: the box around everything was taken for it.
    NoOutline,
    /// A thickness was taken from the options, or from what is left of the board.
    AssumedThickness {
        /// Of what.
        what: Thickness,
        /// The value used, millimetres.
        value: f64,
    },
    /// The gaps in an inner copper layer are filled with resin.
    ResinInGaps(Layer),
    /// Copper layers overlap in depth: their spacing is less than their thickness.
    LayersOverlap(Layer),
    /// A stack region without height or without copper has no solids of its own.
    RegionNotBuilt(usize),
    /// A plated hole that the edge of the board cuts open was plated before it was cut.
    Castellated(HoleRef),
    /// Filled or plugged holes, and the board does not say with what.
    FillMaterial {
        /// How many.
        holes: usize,
    },
    /// The depth of a plug is not known; it reaches a third into the hole.
    PlugDepth(HoleRef),
    /// A cap thicker than a quarter of its hole was thinned to that, so that both caps and a
    /// fill have room.
    CapThinned {
        /// The hole.
        hole: HoleRef,
        /// The thickness used, millimetres.
        thickness: f64,
    },
    /// A cap over a hole without a fill. The cap was built over the empty hole.
    CapWithoutFill(HoleRef),
    /// A via without a drill diameter joins its layers in the board and has no solid that does.
    ViaWithoutDrill(usize),
    /// A via between layers that the board does not have. It is not drilled.
    ViaSpan(usize),
    /// A hole between layers that the board does not have. It is drilled through.
    HoleSpan(usize),
    /// A zone without its poured copper.
    ZoneWithoutFill(usize),
    /// A track or a copper graphic without a width. It is not built.
    NoWidth(Origin),
    /// A plated edge that was left out, or a part of it.
    PlatedEdge {
        /// Index in `Board::plated_edges`.
        edge: usize,
        /// What is wrong.
        problem: EdgeProblem,
    },
    /// A plated edge without a net.
    EdgeWithoutNet(usize),
    /// Copper without a net on a layer.
    CopperWithoutNet {
        /// The layer.
        layer: Layer,
        /// How many solids.
        solids: usize,
    },
    /// Copper of two nets lies over each other. The first net keeps the shared area.
    NetsOverlap {
        /// The layer.
        layer: Layer,
        /// The nets.
        nets: [NetId; 2],
        /// The shared area, mm².
        area: f64,
    },
    /// Solids of several nets touch: a net tie or a short circuit.
    NetsJoined {
        /// The nets.
        nets: Vec<NetId>,
    },
    /// Solder mask, silkscreen, paste, surface finish and components are not built.
    CoatingsNotBuilt,
}

impl Finding {
    /// What it means for the solids.
    pub fn severity(&self) -> Severity {
        match self {
            Self::AssumedThickness { .. }
            | Self::ResinInGaps(_)
            | Self::Castellated(_)
            | Self::CapThinned { .. }
            | Self::PlugDepth(_) => Severity::Assumed,
            Self::NoOutline
            | Self::FillMaterial { .. }
            | Self::ViaWithoutDrill(_)
            | Self::ZoneWithoutFill(_)
            | Self::NoWidth(_)
            | Self::EdgeWithoutNet(_)
            | Self::CopperWithoutNet { .. } => Severity::Missing,
            Self::CoatingsNotBuilt | Self::RegionNotBuilt(_) => Severity::Unsupported,
            Self::LayersOverlap(_)
            | Self::CapWithoutFill(_)
            | Self::ViaSpan(_)
            | Self::HoleSpan(_)
            | Self::PlatedEdge { .. }
            | Self::NetsOverlap { .. }
            | Self::NetsJoined { .. } => Severity::Invalid,
        }
    }
}

impl fmt::Display for Thickness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Foil(layer) => write!(f, "copper layer {}", layer.key()),
            Self::Dielectric(layer) => write!(f, "the dielectric under {}", layer.key()),
            Self::HoleWall => f.write_str("the copper on hole walls"),
            Self::Cap => f.write_str("the caps of holes"),
            Self::Edge(edge) => write!(f, "the copper on plated edge {edge}"),
        }
    }
}

impl fmt::Display for EdgeProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoContour => f.write_str("its contour does not exist"),
            Self::OffContour { distance } => {
                write!(f, "an end is {distance:.3} mm away from the contour")
            }
            Self::Ambiguous => f.write_str("the contour passes an end more than once"),
            Self::Empty => f.write_str("it begins where it ends"),
            Self::Span => f.write_str("the board does not have its layers"),
            Self::NotOnEdge { length } => {
                write!(f, "{length:.3} mm of it is not on the edge of the board")
            }
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoOutline => f.write_str("the board has no outline, its box was used"),
            Self::AssumedThickness { what, value } => {
                write!(f, "no thickness for {what}, {value:.4} mm was used")
            }
            Self::ResinInGaps(layer) => {
                write!(f, "gaps in {} were filled with resin", layer.key())
            }
            Self::LayersOverlap(layer) => {
                write!(f, "{} overlaps the copper layer above it", layer.key())
            }
            Self::RegionNotBuilt(i) => {
                write!(f, "stack region {i} has no height or no copper")
            }
            Self::Castellated(hole) => {
                write!(f, "{hole} is cut open by the edge, after plating")
            }
            Self::FillMaterial { holes } => {
                write!(f, "no material for the fill of {holes} holes")
            }
            Self::PlugDepth(hole) => {
                write!(
                    f,
                    "no depth for the plug of {hole}, a third of the hole was used"
                )
            }
            Self::CapThinned { hole, thickness } => write!(
                f,
                "the caps of {hole} are {thickness:.4} mm thick, a quarter of the hole"
            ),
            Self::CapWithoutFill(hole) => write!(f, "{hole} is capped and not filled"),
            Self::ViaWithoutDrill(i) => write!(f, "via:{i} has no drill, so no wall"),
            Self::ViaSpan(i) => {
                write!(
                    f,
                    "via:{i} joins layers the board does not have, not drilled"
                )
            }
            Self::HoleSpan(i) => {
                write!(
                    f,
                    "hole:{i} ends on layers the board does not have, drilled through"
                )
            }
            Self::ZoneWithoutFill(i) => write!(f, "zone:{i} has no poured copper"),
            Self::NoWidth(origin) => write!(f, "{origin} has no width, not built"),
            Self::PlatedEdge { edge, problem } => write!(f, "plated edge {edge}: {problem}"),
            Self::EdgeWithoutNet(edge) => write!(f, "plated edge {edge} has no net"),
            Self::CopperWithoutNet { layer, solids } => {
                write!(
                    f,
                    "{solids} pieces of copper on {} have no net",
                    layer.key()
                )
            }
            Self::NetsOverlap { layer, nets, area } => write!(
                f,
                "nets {} and {} share {area:.4} mm² on {}",
                nets[0],
                nets[1],
                layer.key()
            ),
            Self::NetsJoined { nets } => write!(f, "copper of nets {nets:?} touches"),
            Self::CoatingsNotBuilt => f.write_str(
                "solder mask, silkscreen, paste, surface finish and components are not built",
            ),
        }
    }
}
