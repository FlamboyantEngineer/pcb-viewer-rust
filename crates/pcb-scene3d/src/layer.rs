//! The layers of a 3D scene that a viewer can switch.

use std::borrow::Cow;

use ecad_model::Board;
use ecad_model::layer::{Layer, Side};

/// A part of a 3D board that is shown and hidden as one. Sorted from the component face down to
/// the solder face, as a legend lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(into = "String", try_from = "String")
)]
pub enum SceneLayer {
    /// Models of the parts that are fitted.
    Models,
    /// Models of the parts that are not fitted (do not populate).
    NotFitted,
    /// The laminate, and every mesh that belongs to no other layer.
    Board,
    /// Solder paste on the top.
    TopPaste,
    /// Silkscreen on the top.
    TopSilkscreen,
    /// Solder mask on the top.
    TopMask,
    /// The top foil with its finish.
    TopCopper,
    /// An inner foil, numbered from 1 below the top one like [`Layer::Copper`].
    InnerCopper(u8),
    /// The bottom foil with its finish.
    BottomCopper,
    /// Solder mask on the bottom.
    BottomMask,
    /// Silkscreen on the bottom.
    BottomSilkscreen,
    /// Solder paste on the bottom.
    BottomPaste,
    /// The plated walls of vias and pad holes.
    Vias,
}

impl SceneLayer {
    /// The layer's stable name: that of [`crate::mesh::Mesh::layer_id`], `models` or
    /// `not_fitted`.
    pub fn id(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Self::Models => "models",
            Self::NotFitted => "not_fitted",
            Self::Board => "board",
            Self::TopPaste => "top_paste",
            Self::TopSilkscreen => "top_silkscreen",
            Self::TopMask => "top_soldermask",
            Self::TopCopper => "top_copper",
            Self::InnerCopper(n) => return Cow::Owned(format!("inner_copper_{n}")),
            Self::BottomCopper => "bottom_copper",
            Self::BottomMask => "bottom_soldermask",
            Self::BottomSilkscreen => "bottom_silkscreen",
            Self::BottomPaste => "bottom_paste",
            Self::Vias => "vias",
        })
    }

    /// The layer that [`Self::id`] names.
    pub fn from_id(id: &str) -> Option<Self> {
        Some(match id {
            "models" => Self::Models,
            "not_fitted" => Self::NotFitted,
            "board" => Self::Board,
            "top_paste" => Self::TopPaste,
            "top_silkscreen" => Self::TopSilkscreen,
            "top_soldermask" => Self::TopMask,
            "top_copper" => Self::TopCopper,
            "bottom_copper" => Self::BottomCopper,
            "bottom_soldermask" => Self::BottomMask,
            "bottom_silkscreen" => Self::BottomSilkscreen,
            "bottom_paste" => Self::BottomPaste,
            "vias" => Self::Vias,
            _ => Self::InnerCopper(id.strip_prefix("inner_copper_")?.parse().ok()?),
        })
    }

    /// The board layer it shows, whose [`Layer::key`] the 2D views use. `None` for the models,
    /// the laminate and the plated walls.
    pub fn layer(self) -> Option<Layer> {
        Some(match self {
            Self::Models | Self::NotFitted | Self::Board | Self::Vias => return None,
            Self::TopPaste => Layer::SolderPaste(Side::Top),
            Self::TopSilkscreen => Layer::Silkscreen(Side::Top),
            Self::TopMask => Layer::SolderMask(Side::Top),
            Self::TopCopper => Layer::TOP_COPPER,
            Self::InnerCopper(n) => Layer::Copper(n),
            Self::BottomCopper => Layer::BOTTOM_COPPER,
            Self::BottomMask => Layer::SolderMask(Side::Bottom),
            Self::BottomSilkscreen => Layer::Silkscreen(Side::Bottom),
            Self::BottomPaste => Layer::SolderPaste(Side::Bottom),
        })
    }

    /// Its name for a person. An inner foil has the name that `board` or its stack-up gives it.
    pub fn label(self, board: &Board) -> String {
        match self {
            Self::Models => "Models",
            Self::NotFitted => "DNP models",
            Self::Board => "Board",
            Self::TopPaste => "Top solder paste",
            Self::TopSilkscreen => "Top silkscreen",
            Self::TopMask => "Top solder mask",
            Self::TopCopper => "Top copper",
            Self::InnerCopper(n) => {
                let layer = Layer::Copper(n);
                let listed = board.layers.iter().filter(|l| l.layer == layer);
                let stacked = board.stackup.iter().filter(|l| l.layer == Some(layer));
                return listed
                    .map(|l| &l.name)
                    .chain(stacked.map(|l| &l.name))
                    .find(|name| !name.is_empty())
                    .cloned()
                    .unwrap_or_else(|| format!("Inner copper {n}"));
            }
            Self::BottomCopper => "Bottom copper",
            Self::BottomMask => "Bottom solder mask",
            Self::BottomSilkscreen => "Bottom silkscreen",
            Self::BottomPaste => "Bottom solder paste",
            Self::Vias => "Vias & holes",
        }
        .to_owned()
    }
}

#[cfg(feature = "serde")]
impl From<SceneLayer> for String {
    fn from(layer: SceneLayer) -> Self {
        layer.id().into_owned()
    }
}

#[cfg(feature = "serde")]
impl TryFrom<String> for SceneLayer {
    type Error = String;

    fn try_from(id: String) -> Result<Self, String> {
        Self::from_id(&id).ok_or_else(|| format!("unknown 3D layer {id:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::layer::{LayerInfo, StackEntry};

    const FIXED: [SceneLayer; 12] = [
        SceneLayer::Models,
        SceneLayer::NotFitted,
        SceneLayer::Board,
        SceneLayer::TopPaste,
        SceneLayer::TopSilkscreen,
        SceneLayer::TopMask,
        SceneLayer::TopCopper,
        SceneLayer::BottomCopper,
        SceneLayer::BottomMask,
        SceneLayer::BottomSilkscreen,
        SceneLayer::BottomPaste,
        SceneLayer::Vias,
    ];

    /// PV-SCN-3.12
    #[test]
    fn every_layer_is_found_again_by_its_id() {
        for layer in FIXED
            .into_iter()
            .chain([1, 30].map(SceneLayer::InnerCopper))
        {
            assert_eq!(SceneLayer::from_id(&layer.id()), Some(layer));
        }
        for other in ["", "inner_copper_", "inner_copper_x", "Top copper"] {
            assert_eq!(SceneLayer::from_id(other), None, "{other}");
        }
        assert!(SceneLayer::TopCopper < SceneLayer::InnerCopper(1));
        assert!(SceneLayer::InnerCopper(2) < SceneLayer::BottomCopper);
        assert_eq!(SceneLayer::Vias.layer(), None);
        assert_eq!(
            SceneLayer::BottomMask.layer(),
            Some(Layer::SolderMask(Side::Bottom))
        );
    }

    /// PV-SCN-3.12
    #[test]
    fn an_inner_foil_has_the_name_the_board_gives_it() {
        let mut board = Board::default();
        let foil = SceneLayer::InnerCopper(1);
        assert_eq!(foil.label(&board), "Inner copper 1");
        board.stackup.push(StackEntry {
            layer: Some(Layer::Copper(1)),
            name: "GND plane".into(),
            ..StackEntry::default()
        });
        assert_eq!(foil.label(&board), "GND plane");
        board.layers.push(LayerInfo {
            layer: Layer::Copper(1),
            name: "In1.Cu".into(),
            color: None,
        });
        assert_eq!(foil.label(&board), "In1.Cu");
        assert_eq!(SceneLayer::InnerCopper(2).label(&board), "Inner copper 2");
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_layer_is_saved_as_its_id() {
        let shown = std::collections::BTreeMap::from([(SceneLayer::InnerCopper(3), false)]);
        let text = serde_json::to_string(&shown).unwrap();
        assert_eq!(text, r#"{"inner_copper_3":false}"#);
        assert_eq!(
            serde_json::from_str::<std::collections::BTreeMap<SceneLayer, bool>>(&text).unwrap(),
            shown
        );
    }
}
