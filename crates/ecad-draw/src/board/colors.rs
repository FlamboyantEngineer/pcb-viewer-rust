//! The colours of a board drawing.

use std::collections::BTreeMap;

use ecad_model::Board;
use ecad_model::board::ViaProtection;
use ecad_model::layer::{Layer, Side};

use crate::{Owner, Rgba};

/// Display colour of a layer: the values of KiCad's default theme, so that a board looks as it
/// does there (recorded in `THIRD-PARTY.md`).
pub fn layer_color(layer: Layer) -> Rgba {
    Rgba::hex(match layer {
        Layer::Copper(0) => 0xc8_3434,
        Layer::Copper(u8::MAX) => 0x4d_7fc4,
        Layer::Copper(n) => [
            0x7f_c87f, 0xce_7d2c, 0x4f_cbcb, 0xdb_628b, 0xa7_a5c6, 0x28_cccc,
        ][(n as usize - 1) % 6],
        Layer::Silkscreen(Side::Top) => 0xf2_eda1,
        Layer::Silkscreen(Side::Bottom) => 0xe8_b2a7,
        Layer::SolderMask(Side::Top) => 0xd8_64ff,
        Layer::SolderMask(Side::Bottom) => 0x02_ffee,
        Layer::SolderPaste(_) => 0xb4_a0a0,
        Layer::Adhesive(_) => 0x84_8484,
        Layer::Courtyard(Side::Top) => 0xff_26e2,
        Layer::Courtyard(Side::Bottom) => 0x26_e9ff,
        Layer::Fabrication(Side::Top) => 0xaf_afaf,
        Layer::Fabrication(Side::Bottom) => 0x58_5d84,
        Layer::BoardOutline => 0xd0_d2cd,
        Layer::Mechanical(_) => 0xc2_c200,
        Layer::User(_) => 0xc2_c2c2,
        Layer::KeepOut => 0xff_4040,
        Layer::Drill => 0xe3_b72e,
    })
}

/// The colours of a board drawing. A colour with alpha 0 paints nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardColors {
    /// Behind the board.
    pub background: Rgba,
    /// The board area under all layers.
    pub substrate: Rgba,
    /// The laminate of flexible stack regions, over the substrate.
    pub flex: Rgba,
    /// Colours of layers, before those of the file and of [`layer_color`].
    pub layers: BTreeMap<Layer, Rgba>,
    /// Layers not in [`layers`](Self::layers) take the colour the file gives them, when it does.
    /// Otherwise they have that of [`layer_color`].
    pub source_layers: bool,
    /// Alpha of copper that is not on the side in view, so that what lies behind shows through.
    pub rear_copper_alpha: u8,
    /// An open plated hole, which its copper surrounds.
    pub hole: Rgba,
    /// An open hole without plating: no copper has to set it off from the board.
    pub hole_unplated: Rgba,
    /// A hole filled with resin.
    pub hole_filled: Rgba,
    /// A filled hole with copper plated over it.
    pub hole_capped: Rgba,
    /// A hole that only a plug closes.
    pub hole_plugged: Rgba,
    /// The copper on plated edges.
    pub edge_plating: Rgba,
    /// The text on pads.
    pub label: Rgba,
    /// The rim around the text on pads, which keeps it readable on any colour.
    pub label_rim: Rgba,
}

impl BoardColors {
    /// The colours of KiCad's default theme.
    pub fn kicad() -> Self {
        Self {
            background: Rgba::hex(0x00_1023),
            substrate: Rgba::hex(0x0b_2a1a),
            flex: Rgba::hex(0xd8_b472).with_alpha(150),
            layers: BTreeMap::new(),
            source_layers: true,
            rear_copper_alpha: 170,
            hole: Rgba::hex(0x1a_1a1a),
            hole_unplated: Rgba::hex(0x1a_c4d2),
            hole_filled: Rgba::hex(0xb9_b4a6),
            hole_capped: Rgba::hex(0xd8_a657),
            hole_plugged: Rgba::hex(0x6f_6b63),
            edge_plating: Rgba::hex(0xd8_a657),
            label: Rgba::hex(0xff_ffff),
            label_rim: Rgba::hex(0),
        }
    }

    /// The colour of `layer` of `board`, seen from `front`.
    pub(super) fn layer(&self, board: &Board, layer: Layer, front: Side) -> Rgba {
        let source = || {
            let info = board.layers.iter().find(|i| i.layer == layer)?;
            info.color.filter(|_| self.source_layers).map(Rgba::from)
        };
        let chosen = self.layers.get(&layer).copied();
        let color = chosen.or_else(source).unwrap_or_else(|| layer_color(layer));
        if layer.is_copper() && layer.side() != Some(front) {
            color.with_alpha(self.rear_copper_alpha)
        } else {
            color
        }
    }

    /// The colour of a hole by what closes it, `None` for an open one.
    fn closed_hole(&self, protection: ViaProtection) -> Option<Rgba> {
        if protection.capped {
            Some(self.hole_capped)
        } else if protection.filled {
            Some(self.hole_filled)
        } else if protection.plugged != [false; 2] {
            Some(self.hole_plugged)
        } else {
            None
        }
    }

    /// The colour of the hole of `owner` where it is not that of an open plated hole, which is
    /// the colour of the layer.
    pub(super) fn own_hole(&self, board: &Board, owner: Owner) -> Option<Rgba> {
        let unplated = |plated: bool| (!plated).then_some(self.hole_unplated);
        match owner {
            Owner::Pad(i) => unplated(board.pads.get(i)?.has_plated_hole()),
            Owner::Via(i) => self.closed_hole(board.vias.get(i)?.protection),
            Owner::Hole(i) => {
                let hole = board.holes.get(i)?;
                self.closed_hole(hole.protection)
                    .or_else(|| unplated(hole.drill.plated))
            }
            _ => None,
        }
    }
}

impl Default for BoardColors {
    fn default() -> Self {
        Self::kicad()
    }
}

/// The colour [`BoardColors::kicad`] has for a hole by what closes it, `None` for an open one: a
/// drawing then has the colour of the layer, or a brighter one where the hole is not plated.
/// Solder mask over a hole does not change it: the mask layers show that.
pub fn hole_color(protection: &ViaProtection) -> Option<Rgba> {
    BoardColors::kicad().closed_hole(*protection)
}
