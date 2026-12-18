//! Split the physical board at stack boundaries before drilling and plating.
//! Each regional foil keeps its own logical layer ID even when an inner
//! conductor becomes an exposed face in the flexible section.

use ecad_model::board::StackRegion;
use ecad_model::layer::StackMaterial;
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use crate::Builder;
use crate::copper::{self, Foil};
use crate::levels::Levels;
use crate::mesh::{Xy, ring_area};
use ecad_model::layer::Side;

type Area = Vec<Vec<Vec<Xy>>>;

impl Builder<'_> {
    pub(super) fn build_stack_regions(&mut self) {
        let mut remaining = self.board_area();
        for region in &self.board.stack_regions {
            if region.top <= region.bottom {
                continue;
            }
            let mut rings = self.polygon_rings(&region.polygon);
            for (index, ring) in rings.iter_mut().enumerate() {
                if (ring_area(ring) > 0.0) != (index == 0) {
                    ring.reverse();
                }
            }
            let area = remaining.overlay(&rings, OverlayRule::Intersect, FillRule::NonZero);
            if area.is_empty() {
                continue;
            }
            self.levels = Levels::region(region, &self.board_levels);
            let stack = self.regional_foils(region);
            if stack.is_empty() {
                continue;
            }
            self.region = Some(region);
            self.build_section(&stack, &area);
            remaining = remaining.overlay(&rings, OverlayRule::Difference, FillRule::NonZero);
        }
        self.region = None;
        self.levels = self.board_levels;
        if !self.board.stack_regions.is_empty() {
            // Rounded intersections along shared arcs can leave sub-micron
            // fragments. Do not extrude these into full-height mask walls.
            remaining.retain(|shape| shape.first().is_some_and(|r| ring_area(r).abs() > 1e-6));
        }
        if !remaining.is_empty() {
            self.build_section(&copper::stack(self.board, &self.levels), &remaining);
        }
    }

    fn build_section(&mut self, stack: &[Foil], area: &Area) {
        let bores = self.drills(stack);
        let Some(filter) = self.net else {
            self.body(stack, &bores, area);
            if self.options.surface {
                for foil in stack {
                    self.surface(foil, &bores, area);
                }
                self.barrels(stack, &bores, area);
            }
            return;
        };
        // One net's copper (`build_net_overlay`): no substrate, and only the layers asked for.
        for foil in stack {
            if filter
                .layers
                .as_ref()
                .is_none_or(|l| l.contains(&foil.layer))
            {
                self.surface(foil, &bores, area);
            }
        }
        if filter.barrels {
            self.barrels(stack, &bores, area);
        }
    }

    fn regional_foils(&self, region: &StackRegion) -> Vec<Foil> {
        let mut stack = Vec::new();
        let mut height = region.top;
        for entry in region.layers.iter().filter(|l| l.material.structural()) {
            let bottom = height - entry.thickness.max(0);
            if entry.material == StackMaterial::Copper
                && let Some(layer) = entry.layer
            {
                // The outermost foils form the section's faces, even when they are inner
                // layers of the board (a flexible tail).
                let face = if height == region.top {
                    Some(Side::Top)
                } else if bottom == region.bottom {
                    Some(Side::Bottom)
                } else {
                    None
                };
                let z = face.map_or((height as f64).midpoint(bottom as f64) / 1e6, |s| {
                    self.levels.copper(s)
                });
                stack.push(Foil {
                    layer,
                    z,
                    face,
                    negative_plane: ecad_draw::board::is_negative_plane(self.board, layer),
                });
            }
            height = bottom;
        }
        stack
    }
}
