//! Heights of the board's physical layers.
//!
//! The laminate body includes the structural films and inner copper. Each outer copper foil sits on a
//! laminate face with its authored thickness; finish, solder mask, silkscreen and paste sit on
//! the foil, and parts are seated on the paste, as KiCad's 3D viewer stacks them. Without a
//! stack-up the outer copper and mask take default thicknesses and the body is what remains of
//! the board thickness, so the mask surfaces stay `board.thickness` apart.

use ecad_model::board::{Board, StackRegion};
use ecad_model::layer::{Layer, Side, StackEntry, StackMaterial};

/// Outer copper thickness when the stack-up gives none, mm (1 oz, KiCad's default).
pub const DEFAULT_COPPER: f64 = 0.035;
/// Solder mask thickness when the stack-up gives none, mm (KiCad's 3D viewer default).
pub(crate) const DEFAULT_MASK: f64 = 0.025;
/// Thinnest coat drawn, mm, so that copper, mask film and raised mask stay apart in depth.
pub const MIN_MASK: f64 = 0.01;
/// Surface finish above the outer copper, mm.
pub const FINISH: f64 = 0.006;
/// Solder paste above the outer copper, mm (KiCad's 3D viewer paste thickness).
pub const PASTE: f64 = 0.04;
/// Gap between stacked coats drawn on top of each other, mm.
const GAP: f64 = 0.006;

/// The physical heights of one section of the board (the uniform board or a stack region),
/// scene millimetres with the board's midplane at zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Levels {
    /// Laminate faces, `[top, bottom]` by [`Side`].
    laminate: [f64; 2],
    /// Outer copper thickness on each side; zero where the section has no outer foil.
    copper: [f64; 2],
    /// Solder mask (or coverlay) thickness on each side.
    mask: [f64; 2],
}

fn sign(side: Side) -> f64 {
    match side {
        Side::Top => 1.0,
        Side::Bottom => -1.0,
    }
}

fn mm(nm: i64) -> f64 {
    nm as f64 / 1e6
}

/// The first positive thickness of the rows that match, in mm.
fn thickness<'a>(rows: impl IntoIterator<Item = &'a StackEntry>) -> Option<f64> {
    rows.into_iter().map(|r| mm(r.thickness)).find(|t| *t > 0.0)
}

fn coat<'a>(rows: impl IntoIterator<Item = &'a StackEntry>, side: Side) -> Option<f64> {
    thickness(rows.into_iter().filter(|r| {
        matches!(
            r.material,
            StackMaterial::SolderMask | StackMaterial::Coverlay
        ) && r.layer.is_none_or(|l| l == Layer::SolderMask(side))
    }))
    .map(|t| t.max(MIN_MASK))
}

impl Levels {
    /// The heights of the uniform board, with this thickness for outer copper that the stack-up
    /// gives none, mm. A face without copper has none.
    pub(crate) fn board(board: &Board, default_copper: f64) -> Self {
        let total = mm(if board.thickness > 0 {
            board.thickness
        } else {
            ecad_model::layer::DEFAULT_BOARD_THICKNESS
        });
        let outer = |side: Side| {
            thickness(board.stackup.iter().filter(|r| {
                r.material == StackMaterial::Copper && r.layer.and_then(Layer::side) == Some(side)
            }))
        };
        let copper = [Side::Top, Side::Bottom].map(|s| {
            let fallback = if crate::copper::is_bare(board, s) {
                0.0
            } else {
                default_copper
            };
            outer(s).unwrap_or(fallback)
        });
        let mask = [Side::Top, Side::Bottom].map(|s| {
            coat(
                board
                    .stackup
                    .iter()
                    .filter(|r| r.layer == Some(Layer::SolderMask(s))),
                s,
            )
            .unwrap_or(DEFAULT_MASK)
        });
        let body = Self::stackup_body(board).unwrap_or_else(|| {
            // What the outer copper and mask leave of the board thickness; a board too thin
            // for them keeps a quarter of its thickness as laminate.
            (total - copper.iter().sum::<f64>() - mask.iter().sum::<f64>()).max(total / 4.0)
        });
        Self {
            laminate: [body / 2.0, -body / 2.0],
            copper,
            mask,
        }
    }

    /// Core, structural films and inner copper. A copper-only stack
    /// provides no spacing information, so it needs the fallback depths.
    pub(crate) fn stackup_body(board: &Board) -> Option<f64> {
        let mut core = 0.0;
        let mut inner = 0.0;
        for r in &board.stackup {
            match r.material {
                StackMaterial::Dielectric | StackMaterial::Adhesive | StackMaterial::Stiffener => {
                    core += mm(r.thickness.max(0));
                }
                StackMaterial::Copper if r.layer.and_then(Layer::side).is_none() => {
                    inner += mm(r.thickness.max(0));
                }
                _ => {}
            }
        }
        (core > 0.0).then_some(core + inner)
    }

    /// The heights of a stack region. `region.top` and `region.bottom` bound its structural
    /// layers, outer copper included; mask or coverlay rows outside them give the coats, the
    /// board's own coats otherwise.
    pub(crate) fn region(region: &StackRegion, board: &Self) -> Self {
        let structural: Vec<&StackEntry> = region
            .layers
            .iter()
            .filter(|l| l.material.structural())
            .collect();
        let first = region.layers.iter().position(|l| l.material.structural());
        let last = region.layers.iter().rposition(|l| l.material.structural());
        let foil = |row: Option<&&StackEntry>| {
            row.filter(|r| r.material == StackMaterial::Copper)
                .map(|r| mm(r.thickness.max(0)))
        };
        let top = foil(structural.first()).unwrap_or(0.0);
        // A lone foil is the whole section: it is taken off one face only.
        let bottom = if structural.len() == 1 {
            0.0
        } else {
            foil(structural.last()).unwrap_or(0.0)
        };
        let (above, below) = match (first, last) {
            (Some(f), Some(l)) => (&region.layers[..f], &region.layers[l + 1..]),
            _ => (&region.layers[..0], &region.layers[..0]),
        };
        Self {
            laminate: [mm(region.top) - top, mm(region.bottom) + bottom],
            copper: [top, bottom],
            mask: [
                coat(above, Side::Top).unwrap_or(board.mask[0]),
                coat(below, Side::Bottom).unwrap_or(board.mask[1]),
            ],
        }
    }

    /// The laminate face.
    pub(crate) fn laminate(&self, side: Side) -> f64 {
        self.laminate[side as usize]
    }

    /// The thickness of the body between the laminate faces.
    pub(crate) fn body(&self) -> f64 {
        self.laminate[0] - self.laminate[1]
    }

    /// The outer surface of the outer copper foil.
    pub(crate) fn copper(&self, side: Side) -> f64 {
        self.laminate(side) + sign(side) * self.copper[side as usize]
    }

    /// The surface finish on exposed copper.
    pub(crate) fn finish(&self, side: Side) -> f64 {
        self.copper(side) + sign(side) * FINISH
    }

    /// The outer surface of the solder mask, where it covers copper.
    pub(crate) fn mask(&self, side: Side) -> f64 {
        self.copper(side) + sign(side) * self.mask[side as usize]
    }

    /// The solder mask film over bare laminate, half its thickness below [`Levels::mask`].
    pub(crate) fn film(&self, side: Side) -> f64 {
        self.copper(side) + sign(side) * self.mask[side as usize] / 2.0
    }

    /// Silkscreen ink, on the mask.
    pub(crate) fn silk(&self, side: Side) -> f64 {
        self.mask(side) + sign(side) * GAP
    }

    /// The top of the solder paste.
    pub(crate) fn paste(&self, side: Side) -> f64 {
        self.copper(side) + sign(side) * PASTE.max(self.mask[side as usize] + 2.0 * GAP)
    }

    /// Where component frames are seated: on the paste over the outer copper, as KiCad's
    /// 3D viewer seats footprints.
    pub(crate) fn seat(&self, side: Side) -> f64 {
        self.paste(side)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::geometry::mm as nm;

    fn row(material: StackMaterial, layer: Option<Layer>, t: f64) -> StackEntry {
        StackEntry {
            layer,
            material,
            thickness: nm(t),
            name: String::new(),
            color: None,
            ..Default::default()
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn without_a_stackup_the_mask_surfaces_are_the_board_thickness_apart() {
        let board = Board {
            thickness: nm(1.6),
            ..Board::default()
        };
        let l = Levels::board(&board, DEFAULT_COPPER);
        assert!(near(l.mask(Side::Top) - l.mask(Side::Bottom), 1.6));
        assert!(near(
            l.copper(Side::Top) - l.laminate(Side::Top),
            DEFAULT_COPPER
        ));
        assert!(near(l.body(), 1.6 - 2.0 * (DEFAULT_COPPER + DEFAULT_MASK)));
        // Each coat sits outside the one below it.
        for side in [Side::Top, Side::Bottom] {
            let s = sign(side);
            let order = [
                l.laminate(side),
                l.copper(side),
                l.film(side),
                l.mask(side),
                l.silk(side),
            ];
            assert!(
                order.array_windows::<2>().all(|[a, b]| s * b > s * a),
                "{order:?}"
            );
            assert!(s * l.finish(side) > s * l.copper(side));
            assert!(s * l.paste(side) > s * l.silk(side));
            assert!(near(l.seat(side), l.paste(side)));
        }
        // A board too thin for the default coats keeps some laminate.
        let thin = Levels::board(
            &Board {
                thickness: nm(0.1),
                ..Board::default()
            },
            DEFAULT_COPPER,
        );
        assert!(near(thin.body(), 0.025));
        // A board with no thickness uses the default one.
        let default = Levels::board(&Board::default(), DEFAULT_COPPER);
        assert!(near(
            default.mask(Side::Top) - default.mask(Side::Bottom),
            1.6
        ));
    }

    #[test]
    fn the_body_is_dielectric_plus_inner_copper() {
        use StackMaterial::{Copper, Dielectric, SolderMask};
        // KiCad's `demos/video` stack-up: 4 × 35 µm copper, 3 × 480.066 µm dielectric, 2 × 10 µm
        // mask; its thickness 1.600198 mm is the sum of all of them.
        let board = Board {
            thickness: nm(1.600_198),
            stackup: vec![
                row(SolderMask, Some(Layer::SolderMask(Side::Top)), 0.01),
                row(Copper, Some(Layer::TOP_COPPER), 0.035),
                row(Dielectric, None, 0.480_066),
                row(Copper, Some(Layer::Copper(1)), 0.035),
                row(Dielectric, None, 0.480_066),
                row(Copper, Some(Layer::Copper(2)), 0.035),
                row(Dielectric, None, 0.480_066),
                row(Copper, Some(Layer::BOTTOM_COPPER), 0.035),
                row(SolderMask, Some(Layer::SolderMask(Side::Bottom)), 0.01),
            ],
            ..Board::default()
        };
        let l = Levels::board(&board, DEFAULT_COPPER);
        assert!(near(l.laminate(Side::Top), 0.755_099));
        assert!(near(l.laminate(Side::Bottom), -0.755_099));
        assert!(near(l.copper(Side::Top), 0.790_099));
        assert!(near(l.mask(Side::Top), 0.800_099));
        assert!(near(l.mask(Side::Top) - l.mask(Side::Bottom), 1.600_198));
        // Authored outer copper of another weight is used as written; mask defaults.
        let mut heavy = board;
        heavy.stackup[1].thickness = nm(0.07);
        heavy.stackup.pop();
        let l = Levels::board(&heavy, DEFAULT_COPPER);
        assert!(near(l.copper(Side::Top) - l.laminate(Side::Top), 0.07));
        assert!(near(
            l.laminate(Side::Bottom) - l.copper(Side::Bottom),
            0.035
        ));
        assert!(near(
            l.copper(Side::Bottom) - l.mask(Side::Bottom),
            DEFAULT_MASK
        ));
    }

    #[test]
    fn a_region_seats_its_outer_foils_inside_its_structural_bounds() {
        use StackMaterial::{Copper, Coverlay, Dielectric};
        let board = Levels::board(&Board::default(), DEFAULT_COPPER);
        let region = StackRegion {
            name: String::new(),
            stack_name: String::new(),
            is_flex: true,
            polygon: ecad_model::geometry::Polygon::default(),
            layers: vec![
                row(Coverlay, None, 0.05),
                row(Copper, Some(Layer::TOP_COPPER), 0.02),
                row(Dielectric, None, 0.1),
                row(Copper, Some(Layer::BOTTOM_COPPER), 0.02),
            ],
            materials: Vec::new(),
            top: nm(0.07),
            bottom: nm(-0.07),
        };
        let l = Levels::region(&region, &board);
        assert!(near(l.copper(Side::Top), 0.07) && near(l.laminate(Side::Top), 0.05));
        assert!(near(l.copper(Side::Bottom), -0.07) && near(l.laminate(Side::Bottom), -0.05));
        assert!(near(l.mask(Side::Top), 0.12));
        assert!(near(l.mask(Side::Bottom), -0.07 - DEFAULT_MASK));
    }
}
