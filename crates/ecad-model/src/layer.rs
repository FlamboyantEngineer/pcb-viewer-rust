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
/// In the serde form a numbered layer is `{"kind": "copper", "index": 0}`, a side-carrying
/// layer `{"kind": "silkscreen", "side": "top"}` and any other `{"kind": "board_outline"}`.
/// The side was written under `index` before round 2; that still reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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

/// A text that is no [`Layer::key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownLayer;

impl std::fmt::Display for UnknownLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not the key of a layer, such as top_copper or inner1_copper")
    }
}

impl std::error::Error for UnknownLayer {}

impl std::str::FromStr for Layer {
    type Err = UnknownLayer;

    /// The way back from [`Layer::key`], in any case.
    fn from_str(key: &str) -> Result<Self, UnknownLayer> {
        let key = key.to_ascii_lowercase();
        let sided = |side: Side, kind: &str| {
            Some(match kind {
                "copper" if side == Side::Top => Layer::TOP_COPPER,
                "copper" => Layer::BOTTOM_COPPER,
                "silkscreen" => Layer::Silkscreen(side),
                "solder_mask" => Layer::SolderMask(side),
                "solder_paste" => Layer::SolderPaste(side),
                "adhesive" => Layer::Adhesive(side),
                "courtyard" => Layer::Courtyard(side),
                "fabrication" => Layer::Fabrication(side),
                _ => return None,
            })
        };
        let number = |before: &str, after: &str| {
            let digits = key.strip_prefix(before)?.strip_suffix(after)?;
            digits.parse::<u8>().ok()
        };
        let layer = match key.as_str() {
            "board_outline" => Some(Layer::BoardOutline),
            "keep_out" => Some(Layer::KeepOut),
            "drill" => Some(Layer::Drill),
            other => {
                let top = other.strip_prefix("top_").map(|kind| (Side::Top, kind));
                let bottom = other.strip_prefix("bottom_");
                let side = top.or(bottom.map(|kind| (Side::Bottom, kind)));
                side.and_then(|(side, kind)| sided(side, kind))
                    .or_else(|| number("inner", "_copper").map(Layer::Copper))
                    .or_else(|| number("mechanical", "").map(Layer::Mechanical))
                    .or_else(|| number("user", "").map(Layer::User))
            }
        };
        // Only the exact key: `inner0_copper` and `user007` are none.
        layer.filter(|l| l.key() == key).ok_or(UnknownLayer)
    }
}

impl Layer {
    /// The layer that a common name stands for, in any case: KiCad's fixed names (`F.Cu`, `In2.Cu`, `B.SilkS`), Altium's
    /// default ones (`Top Layer`, `Bottom Overlay`), the extensions of Protel fabrication files (`gtl`, `gbs`), and
    /// short words (`top`, `outline`, `top silk`, `inner2`).
    ///
    /// This says nothing about a board: use [`Board::layer_named`](crate::Board::layer_named) for one.
    pub fn from_alias(name: &str) -> Option<Layer> {
        use Side::{Bottom, Top};
        let name = name.trim().to_ascii_lowercase();
        let number = |before: &str, after: &str| {
            let digits = name.strip_prefix(before)?.strip_suffix(after)?;
            digits.parse::<u8>().ok()
        };
        // Copper is numbered from the top, and the bottom has a number of its own.
        let inner = |n: u8| (n > 0 && n < u8::MAX).then_some(Layer::Copper(n));
        Some(match name.as_str() {
            "f.cu" | "top" | "top layer" | "top copper" | "gtl" => Layer::TOP_COPPER,
            "b.cu" | "bottom" | "bottom layer" | "bottom copper" | "gbl" => Layer::BOTTOM_COPPER,
            "f.silks" | "f.silkscreen" | "top overlay" | "top silkscreen" | "top silk" | "gto" => {
                Layer::Silkscreen(Top)
            }
            "b.silks" | "b.silkscreen" | "bottom overlay" | "bottom silkscreen" | "bottom silk"
            | "gbo" => Layer::Silkscreen(Bottom),
            "f.mask" | "top solder" | "top solder mask" | "top mask" | "gts" => {
                Layer::SolderMask(Top)
            }
            "b.mask" | "bottom solder" | "bottom solder mask" | "bottom mask" | "gbs" => {
                Layer::SolderMask(Bottom)
            }
            "f.paste" | "top paste" | "top solder paste" | "gtp" => Layer::SolderPaste(Top),
            "b.paste" | "bottom paste" | "bottom solder paste" | "gbp" => {
                Layer::SolderPaste(Bottom)
            }
            "f.adhes" | "f.adhesive" | "top adhesive" => Layer::Adhesive(Top),
            "b.adhes" | "b.adhesive" | "bottom adhesive" => Layer::Adhesive(Bottom),
            "f.crtyd" | "f.courtyard" | "top courtyard" => Layer::Courtyard(Top),
            "b.crtyd" | "b.courtyard" | "bottom courtyard" => Layer::Courtyard(Bottom),
            "f.fab" | "top fabrication" => Layer::Fabrication(Top),
            "b.fab" | "bottom fabrication" => Layer::Fabrication(Bottom),
            "edge.cuts" | "outline" | "edge" | "board outline" | "gko" => Layer::BoardOutline,
            "margin" => Layer::Mechanical(0),
            "dwgs.user" | "user.drawings" => Layer::User(0),
            "cmts.user" | "user.comments" => Layer::User(1),
            "eco1.user" | "user.eco1" => Layer::User(2),
            "eco2.user" | "user.eco2" => Layer::User(3),
            "keep-out" | "keep-out layer" | "keepout" => Layer::KeepOut,
            _ => {
                let copper = number("in", ".cu").or_else(|| number("inner", ""));
                let mechanical = number("user.", "").or_else(|| number("mechanical ", ""));
                return copper
                    .and_then(inner)
                    .or_else(|| mechanical.filter(|n| *n > 0).map(Layer::Mechanical));
            }
        })
    }
}

/// The copper layers a pad, via or hole spans, inclusive, in stack order. Both ends are copper
/// layers; "no copper" is expressed by the owner's `Option<LayerSpan>` being `None` (there is
/// no empty-span sentinel). A span with a non-copper end contains no layer.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum StackMaterial {
    /// A copper foil.
    Copper,
    /// Core or prepreg between copper layers.
    #[default]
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
#[derive(Debug, Clone, PartialEq, Default)]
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
    /// Relative permittivity (Er, Dk) of a dielectric, solder mask or coverlay entry, when the
    /// source gives one (KiCad `epsilon_r`, Altium `DIELCONST`). Used to estimate propagation
    /// delay ([`crate::length`]).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub dielectric_constant: Option<f64>,
    /// Loss tangent (Df), when the source gives one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub loss_tangent: Option<f64>,
    /// Whether a dielectric is a cured core or a prepreg, when the source says so.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub kind: Option<crate::stackup::DielectricKind>,
    /// What the layer is made of, in the words of the source, such as `FR4` or `PP-006`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "String::is_empty")
    )]
    pub substance: String,
    /// The thickness is fixed, because an impedance depends on it (KiCad `locked`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub thickness_locked: bool,
    /// The other electrical, thermal and mechanical figures that the source has for the material.
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "crate::stackup::MaterialProperties::is_empty"
        )
    )]
    pub properties: crate::stackup::MaterialProperties,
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
    /// What the layer is for, in the words of the source, where [`LayerInfo::layer`] does not say it: the X2 file
    /// function of a Gerber file (`Vcut,Top`), or the type of an ODB++ row (`ROUT`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub function: Option<String>,
}

impl LayerInfo {
    /// A layer with its name, without a colour or a function.
    pub fn new(layer: Layer, name: impl Into<String>) -> Self {
        Self {
            layer,
            name: name.into(),
            color: None,
            function: None,
        }
    }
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
    fn every_key_leads_back_to_its_layer() {
        // PV-CONV-6.9
        let sides = [Side::Top, Side::Bottom];
        let sided = [
            Layer::Silkscreen,
            Layer::SolderMask,
            Layer::SolderPaste,
            Layer::Adhesive,
            Layer::Courtyard,
            Layer::Fabrication,
        ];
        let sided = sided.iter().flat_map(|of| sides.map(of));
        let numbered = [Layer::Copper, Layer::Mechanical, Layer::User];
        let numbered = numbered.iter().flat_map(|of| (0..=u8::MAX).map(of));
        let single = [Layer::BoardOutline, Layer::KeepOut, Layer::Drill];
        for layer in sided.chain(numbered).chain(single) {
            let key = layer.key();
            assert_eq!(key.parse(), Ok(layer), "{key}");
            assert_eq!(key.to_uppercase().parse(), Ok(layer), "{key}");
        }
        for wrong in [
            "",
            "copper",
            "inner0_copper",
            "inner_copper",
            "user07",
            "top",
            "drill ",
        ] {
            assert_eq!(wrong.parse::<Layer>(), Err(UnknownLayer), "{wrong}");
        }
    }

    #[test]
    fn common_names_of_all_tools_mean_the_same_layer() {
        // PV-CONV-6.10
        for name in ["F.Cu", "f.cu", "Top Layer", "top", "GTL", "Top copper"] {
            assert_eq!(Layer::from_alias(name), Some(Layer::TOP_COPPER), "{name}");
        }
        for (name, layer) in [
            ("In2.Cu", Layer::Copper(2)),
            ("inner2", Layer::Copper(2)),
            ("gtp", Layer::SolderPaste(Side::Top)),
            ("Bottom Overlay", Layer::Silkscreen(Side::Bottom)),
            ("F.Adhes", Layer::Adhesive(Side::Top)),
            ("User.3", Layer::Mechanical(3)),
            ("Mechanical 13", Layer::Mechanical(13)),
            ("Edge.Cuts", Layer::BoardOutline),
        ] {
            assert_eq!(Layer::from_alias(name), Some(layer), "{name}");
        }
        for wrong in ["", "In0.Cu", "In255.Cu", "GND", "silkscreen"] {
            assert_eq!(Layer::from_alias(wrong), None, "{wrong}");
        }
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

#[cfg(feature = "serde")]
mod serde_impl {
    use super::{Layer, Side};
    use serde::de::Error as _;
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    impl Layer {
        fn parts(self) -> (&'static str, Option<u8>, Option<Side>) {
            match self {
                Layer::Copper(n) => ("copper", Some(n), None),
                Layer::Silkscreen(s) => ("silkscreen", None, Some(s)),
                Layer::SolderMask(s) => ("solder_mask", None, Some(s)),
                Layer::SolderPaste(s) => ("solder_paste", None, Some(s)),
                Layer::Adhesive(s) => ("adhesive", None, Some(s)),
                Layer::Courtyard(s) => ("courtyard", None, Some(s)),
                Layer::Fabrication(s) => ("fabrication", None, Some(s)),
                Layer::BoardOutline => ("board_outline", None, None),
                Layer::Mechanical(n) => ("mechanical", Some(n), None),
                Layer::User(n) => ("user", Some(n), None),
                Layer::KeepOut => ("keep_out", None, None),
                Layer::Drill => ("drill", None, None),
            }
        }
    }

    impl Serialize for Layer {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            let (kind, index, side) = self.parts();
            let mut m =
                s.serialize_map(Some(1 + usize::from(index.is_some() || side.is_some())))?;
            m.serialize_entry("kind", kind)?;
            if let Some(i) = index {
                m.serialize_entry("index", &i)?;
            }
            if let Some(side) = side {
                m.serialize_entry("side", &side)?;
            }
            m.end()
        }
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum IndexOrSide {
        Index(u8),
        Side(Side),
    }

    #[derive(Deserialize)]
    struct Repr {
        kind: String,
        #[serde(default)]
        index: Option<IndexOrSide>,
        #[serde(default)]
        side: Option<Side>,
    }

    impl<'de> Deserialize<'de> for Layer {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            let r = Repr::deserialize(d)?;
            let (index, old_side) = match r.index {
                Some(IndexOrSide::Index(i)) => (Some(i), None),
                Some(IndexOrSide::Side(s)) => (None, Some(s)),
                None => (None, None),
            };
            let side = r.side.or(old_side);
            let need_index = || index.ok_or_else(|| D::Error::missing_field("index"));
            let need_side = || side.ok_or_else(|| D::Error::missing_field("side"));
            Ok(match r.kind.as_str() {
                "copper" => Layer::Copper(need_index()?),
                "silkscreen" => Layer::Silkscreen(need_side()?),
                "solder_mask" => Layer::SolderMask(need_side()?),
                "solder_paste" => Layer::SolderPaste(need_side()?),
                "adhesive" => Layer::Adhesive(need_side()?),
                "courtyard" => Layer::Courtyard(need_side()?),
                "fabrication" => Layer::Fabrication(need_side()?),
                "board_outline" => Layer::BoardOutline,
                "mechanical" => Layer::Mechanical(need_index()?),
                "user" => Layer::User(need_index()?),
                "keep_out" => Layer::KeepOut,
                "drill" => Layer::Drill,
                other => {
                    return Err(D::Error::unknown_variant(
                        other,
                        &[
                            "copper",
                            "silkscreen",
                            "solder_mask",
                            "solder_paste",
                            "adhesive",
                            "courtyard",
                            "fabrication",
                            "board_outline",
                            "mechanical",
                            "user",
                            "keep_out",
                            "drill",
                        ],
                    ));
                }
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn layers_name_their_side_and_still_read_the_old_index_key() {
            let all = [
                Layer::Copper(3),
                Layer::BOTTOM_COPPER,
                Layer::Silkscreen(Side::Bottom),
                Layer::SolderMask(Side::Top),
                Layer::SolderPaste(Side::Top),
                Layer::Adhesive(Side::Bottom),
                Layer::Courtyard(Side::Top),
                Layer::Fabrication(Side::Bottom),
                Layer::BoardOutline,
                Layer::Mechanical(13),
                Layer::User(2),
                Layer::KeepOut,
                Layer::Drill,
            ];
            for l in all {
                let json = serde_json::to_string(&l).unwrap();
                assert_eq!(serde_json::from_str::<Layer>(&json).unwrap(), l, "{json}");
            }
            assert_eq!(
                serde_json::to_string(&Layer::Silkscreen(Side::Top)).unwrap(),
                r#"{"kind":"silkscreen","side":"top"}"#
            );
            assert_eq!(
                serde_json::to_string(&Layer::Copper(0)).unwrap(),
                r#"{"kind":"copper","index":0}"#
            );
            assert_eq!(
                serde_json::to_string(&Layer::KeepOut).unwrap(),
                r#"{"kind":"keep_out"}"#
            );
            // The layout written before round 2.
            assert_eq!(
                serde_json::from_str::<Layer>(r#"{"kind":"solder_mask","index":"bottom"}"#)
                    .unwrap(),
                Layer::SolderMask(Side::Bottom)
            );
            assert!(serde_json::from_str::<Layer>(r#"{"kind":"silkscreen"}"#).is_err());
            assert!(serde_json::from_str::<Layer>(r#"{"kind":"nonsense"}"#).is_err());
        }
    }
}
