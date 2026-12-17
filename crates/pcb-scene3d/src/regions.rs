//! Split the physical board at stack boundaries before drilling and plating.
//! Each regional foil keeps its own logical layer ID even when an inner
//! conductor becomes an exposed face in the flexible section.

use ecad_model::board::StackRegion;
use ecad_model::layer::StackMaterial;
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use crate::copper::{self, Foil};
use crate::mesh::{Xy, ring_area};
use crate::{Builder, Z_COPPER};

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
            let stack = self.regional_foils(region);
            if stack.is_empty() {
                continue;
            }
            self.region = Some(region);
            self.build_section(&stack, &area);
            remaining = remaining.overlay(&rings, OverlayRule::Difference, FillRule::NonZero);
        }
        self.region = None;
        if !self.board.stack_regions.is_empty() {
            // Rounded intersections along shared arcs can leave sub-micron
            // fragments. Do not extrude these into full-height mask walls.
            remaining.retain(|shape| shape.first().is_some_and(|r| ring_area(r).abs() > 1e-6));
        }
        if !remaining.is_empty() {
            self.build_section(&copper::stack(self.board, self.scene.thickness), &remaining);
        }
    }

    fn build_section(&mut self, stack: &[Foil], area: &Area) {
        let bores = self.drills(stack);
        self.body(stack, &bores, area);
        if self.options.surface {
            for foil in stack {
                self.surface(foil, &bores, area);
            }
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
                let z = if height == region.top {
                    height as f64 / 1e6 + Z_COPPER
                } else if bottom == region.bottom {
                    bottom as f64 / 1e6 - Z_COPPER
                } else {
                    (height as f64).midpoint(bottom as f64) / 1e6
                };
                stack.push(Foil {
                    layer,
                    z,
                    negative_plane: layer.side().is_none()
                        && self.board.negative_planes.contains(&layer),
                });
            }
            height = bottom;
        }
        stack
    }
}
