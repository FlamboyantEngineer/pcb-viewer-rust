//! Board layers in format-neutral terms.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::geometry::Coord;

/// The two faces of a board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Side {
    /// The component (front) side.
    #[default]
    Top,
    /// The solder (back) side.
    Bottom,
}

impl Side {
    /// The other side.
    #[must_use]
    pub fn flipped(self) -> Side {
        match self {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
        }
    }
}

/// A board layer.
///
/// Copper layers are numbered from the top: `Copper(0)` is the top layer and
/// [`Layer::BOTTOM_COPPER`] is always the bottom layer, whatever the layer count, so that a
/// two-layer board needs no renumbering. Inner layers are `Copper(1)`, `Copper(2)`, … in stack
/// order.
///
/// Identity of the other layers across readers: the well-known technical layers
/// (`Silkscreen`, `SolderMask`, `SolderPaste`, `Adhesive`, `Courtyard`, `Fabrication`,
/// `BoardOutline`) mean the same thing for every reader, whether the tool has a fixed layer for
/// them (KiCad `F.SilkS`, `F.CrtYd`, …) or a mechanical layer whose kind says so (Altium).
/// `Mechanical(n)` is the tool's numbered user or mechanical layer `n`, 1-based (KiCad
/// `User.n`, Altium `Mechanical n`); `Mechanical(0)` is KiCad's `Margin` layer. `User(n)` are
/// the remaining drawing layers that have no counterpart elsewhere (KiCad `Dwgs.User`,
/// `Cmts.User`, `Eco1.User`, `Eco2.User` as `User(0)` … `User(3)`).
///
/// In the serde form a side-carrying layer is `{"kind": "silkscreen", "index": "top"}`: the
/// `index` key holds the side for those layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(tag = "kind", content = "index", rename_all = "snake_case")
)]
pub enum Layer {
    /// A copper layer, see the type docs for numbering.
    Copper(u8),
    /// Silkscreen (legend).
    Silkscreen(Side),
    /// Solder mask openings.
    SolderMask(Side),
    /// Solder paste (stencil).
    SolderPaste(Side),
    /// Glue.
    Adhesive(Side),
    /// Component courtyard.
    Courtyard(Side),
    /// Fabrication/assembly drawing.
    Fabrication(Side),
    /// The board outline and internal cut-outs.
    BoardOutline,
    /// A numbered mechanical layer.
    Mechanical(u8),
    /// A numbered user drawing or comment layer.
    User(u8),
    /// Artwork drawn on a keep-out layer. A closed keep-out AREA is a
    /// [`crate::board::Zone`] with `keepout = true` on the layer it restricts, not this layer.
    KeepOut,
    /// Drill drawing and drill guide.
    Drill,
}

impl Layer {
    /// The top copper layer.
    pub const TOP_COPPER: Layer = Layer::Copper(0);
    /// The bottom copper layer.
    pub const BOTTOM_COPPER: Layer = Layer::Copper(u8::MAX);

    /// Whether this is a copper layer.
    pub fn is_copper(self) -> bool {
        matches!(self, Layer::Copper(_))
    }

    /// The side a layer belongs to, if it is a top or bottom layer.
    pub fn side(self) -> Option<Side> {
        match self {
            Layer::Copper(0) => Some(Side::Top),
            Layer::Copper(u8::MAX) => Some(Side::Bottom),
            Layer::Silkscreen(s)
            | Layer::SolderMask(s)
            | Layer::SolderPaste(s)
            | Layer::Adhesive(s)
            | Layer::Courtyard(s)
            | Layer::Fabrication(s) => Some(s),
            _ => None,
        }
    }

    /// The same kind of layer on the other side; layers without a side are unchanged.
    #[must_use]
    pub fn flipped(self) -> Layer {
        match self {
            Layer::Copper(0) => Layer::BOTTOM_COPPER,
            Layer::Copper(u8::MAX) => Layer::TOP_COPPER,
            Layer::Silkscreen(s) => Layer::Silkscreen(s.flipped()),
            Layer::SolderMask(s) => Layer::SolderMask(s.flipped()),
            Layer::SolderPaste(s) => Layer::SolderPaste(s.flipped()),
            Layer::Adhesive(s) => Layer::Adhesive(s.flipped()),
            Layer::Courtyard(s) => Layer::Courtyard(s.flipped()),
            Layer::Fabrication(s) => Layer::Fabrication(s.flipped()),
            other => other,
        }
    }

    /// A stable, readable name such as `top_copper`, `inner3_copper` or `bottom_silkscreen`.
    pub fn key(self) -> String {
        fn side(s: Side) -> &'static str {
            match s {
                Side::Top => "top",
                Side::Bottom => "bottom",
            }
        }
        match self {
            Layer::Copper(0) => "top_copper".into(),
            Layer::Copper(u8::MAX) => "bottom_copper".into(),
            Layer::Copper(n) => format!("inner{n}_copper"),
            Layer::Silkscreen(s) => format!("{}_silkscreen", side(s)),
            Layer::SolderMask(s) => format!("{}_solder_mask", side(s)),
            Layer::SolderPaste(s) => format!("{}_solder_paste", side(s)),
            Layer::Adhesive(s) => format!("{}_adhesive", side(s)),
            Layer::Courtyard(s) => format!("{}_courtyard", side(s)),
            Layer::Fabrication(s) => format!("{}_fabrication", side(s)),
            Layer::BoardOutline => "board_outline".into(),
            Layer::Mechanical(n) => format!("mechanical{n}"),
            Layer::User(n) => format!("user{n}"),
            Layer::KeepOut => "keep_out".into(),
            Layer::Drill => "drill".into(),
        }
    }
}

/// The copper layers a pad, via or hole spans, inclusive, in stack order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LayerSpan {
    /// The upper copper layer.
    pub from: Layer,
    /// The lower copper layer.
    pub to: Layer,
}

impl Default for LayerSpan {
    /// All copper, top to bottom.
    fn default() -> Self {
        Self::THROUGH
    }
}

impl LayerSpan {
    /// No copper, for example a stencil aperture defined as a surface mount pad.
    /// Non-copper endpoints never participate in an inclusive copper range, so this span
    /// contains no layer at all (not even [`Layer::Drill`]); any span with a non-copper end
    /// behaves the same.
    pub const NONE: LayerSpan = LayerSpan {
        from: Layer::Drill,
        to: Layer::Drill,
    };

    /// All copper, top to bottom.
    pub const THROUGH: LayerSpan = LayerSpan {
        from: Layer::TOP_COPPER,
        to: Layer::BOTTOM_COPPER,
    };

    /// Whether the span includes `layer`.
    pub fn contains(self, layer: Layer) -> bool {
        let (Layer::Copper(a), Layer::Copper(b), Layer::Copper(l)) = (self.from, self.to, layer)
        else {
            return false;
        };
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        (lo..=hi).contains(&l)
    }
}

/// What a stack-up entry is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum StackMaterial {
    /// A copper foil.
    Copper,
    /// Core or prepreg between copper layers.
    Dielectric,
    /// Solder mask coating.
    SolderMask,
    /// Silkscreen ink.
    Silkscreen,
    /// Solder paste stencil.
    SolderPaste,
    /// Insulating cover film on a flexible circuit.
    Coverlay,
    /// Structural bonding film.
    Adhesive,
    /// Reinforcement backing on a flexible circuit.
    Stiffener,
}

impl StackMaterial {
    /// Whether the material contributes to the core's finished thickness.
    pub fn structural(self) -> bool {
        matches!(
            self,
            Self::Copper | Self::Dielectric | Self::Adhesive | Self::Stiffener
        )
    }
}

/// One physical layer of the board, top to bottom.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct StackEntry {
    /// The logical layer, for copper, mask and silkscreen entries.
    pub layer: Option<Layer>,
    /// Material.
    pub material: StackMaterial,
    /// Thickness.
    pub thickness: Coord,
    /// Name in the source file.
    pub name: String,
    /// Color for display, when the source gives one (for example a mask color).
    pub color: Option<crate::geometry::Color>,
}

/// Display information about a layer used in a design.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LayerInfo {
    /// The layer.
    pub layer: Layer,
    /// Name in the source file, such as `F.Cu` or `Top Layer`.
    pub name: String,
    /// Display color the source file gives the layer, if any.
    pub color: Option<crate::geometry::Color>,
}

/// The default board thickness, 1.6 mm.
pub const DEFAULT_BOARD_THICKNESS: Coord = 1_600_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans() {
        assert!(LayerSpan::THROUGH.contains(Layer::Copper(3)));
        let blind = LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::Copper(1),
        };
        assert!(!blind.contains(Layer::BOTTOM_COPPER));
        assert!(!LayerSpan::THROUGH.contains(Layer::Silkscreen(Side::Top)));
    }

    #[test]
    fn flips() {
        assert_eq!(Layer::TOP_COPPER.flipped(), Layer::BOTTOM_COPPER);
        assert_eq!(Layer::Copper(2).flipped(), Layer::Copper(2));
        assert_eq!(
            Layer::Silkscreen(Side::Top).flipped(),
            Layer::Silkscreen(Side::Bottom)
        );
    }
}

#[test]
fn empty_span_never_adds_metal_on_either_face_or_inner_layers() {
    for i in 0..=u8::MAX {
        assert!(!LayerSpan::NONE.contains(Layer::Copper(i)));
    }
    assert!(!LayerSpan::NONE.contains(Layer::Drill));
}
