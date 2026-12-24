//! Split the physical board at stack boundaries before drilling and plating.
//! Each regional foil keeps its own logical layer ID even when an inner
//! conductor becomes an exposed face in the flexible section.

use ecad_model::board::StackRegion;
use ecad_model::layer::StackMaterial;
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use crate::copper::{self, Foil};
use crate::edges::Band;
use crate::levels::Levels;
use crate::mesh::{Xy, ring_area};
use crate::{Builder, Overlay};
use ecad_model::layer::Side;

pub(super) type Area = Vec<Vec<Vec<Xy>>>;

/// A part of the board with one stack.
pub(super) struct Section<'a> {
    /// The stack region, `None` for the board's own stack.
    pub region: Option<&'a StackRegion>,
    /// Its index in `Board::stack_regions`.
    pub index: Option<usize>,
    pub levels: Levels,
    pub stack: Vec<Foil>,
    pub area: Area,
}

impl<'a> Builder<'a> {
    pub(super) fn build_stack_regions(&mut self) {
        let whole = self.board_area();
        let (bands, _) = self.bands(&whole);
        for section in self.sections(whole) {
            self.enter(&section);
            self.build_section(&section.stack, &bands, &section.area);
        }
        self.region = None;
        self.levels = self.board_levels;
    }

    /// Builds what follows with the stack of a section.
    pub(super) fn enter(&mut self, section: &Section<'a>) {
        self.region = section.region;
        self.levels = section.levels;
    }

    /// The board area `remaining`, divided among the stack regions and the board's own stack.
    pub(super) fn sections(&self, mut remaining: Area) -> Vec<Section<'a>> {
        let mut sections = Vec::new();
        for (index, region) in self.board.stack_regions.iter().enumerate() {
            if !is_built(region) {
                continue;
            }
            let rings = self.polygon_region(&region.polygon);
            let area = remaining.overlay(&rings, OverlayRule::Intersect, FillRule::NonZero);
            if area.is_empty() {
                continue;
            }
            let levels = Levels::region(region, &self.board_levels);
            sections.push(Section {
                region: Some(region),
                index: Some(index),
                stack: self.regional_foils(region, &levels),
                levels,
                area,
            });
            remaining = remaining.overlay(&rings, OverlayRule::Difference, FillRule::NonZero);
        }
        if !self.board.stack_regions.is_empty() {
            // Rounded intersections along shared arcs can leave sub-micron
            // fragments. Do not extrude these into full-height mask walls.
            remaining.retain(|shape| shape.first().is_some_and(|r| ring_area(r).abs() > 1e-6));
        }
        if !remaining.is_empty() {
            sections.push(Section {
                region: None,
                index: None,
                levels: self.board_levels,
                stack: copper::stack(self.board, &self.board_levels),
                area: remaining,
            });
        }
        sections
    }

    fn build_section(&mut self, stack: &[Foil], bands: &[Band], area: &Area) {
        let bores = self.drills(stack);
        let Some(filter) = self.overlay else {
            // The body, each foil's surface and the barrels only read the board and push
            // their own meshes, so they are built side by side (on native targets) and
            // appended in the order a single thread would have produced them.
            let mut jobs = Vec::new();
            // A section of foils alone has no body; its height is rounding noise, if any.
            if self.levels.body() > 1e-9 {
                jobs.push(Job::Body);
            }
            if self.options.surface {
                jobs.extend((0..stack.len()).map(Job::Surface));
                jobs.extend([Job::Barrels, Job::EdgePlating, Job::Fills]);
            }
            let made = run_jobs(jobs.len(), |i| {
                let mut b = self.fork();
                match jobs[i] {
                    Job::Body => b.body(stack, &bores, bands, area),
                    Job::Surface(f) => b.surface(&stack[f], &bores, bands, area),
                    Job::Barrels => b.barrels(stack, &bores, area),
                    Job::EdgePlating => b.edge_plating(stack, &bores, bands, area),
                    Job::Fills => b.fills(stack, &bores, area),
                }
                b.scene.meshes
            });
            for meshes in made {
                self.scene.meshes.extend(meshes);
            }
            return;
        };
        let (layers, barrels) = match filter {
            Overlay::Net(net) => (net.layers.as_deref(), net.barrels),
            Overlay::Conductor(_) | Overlay::Pads(_) => (None, true),
        };
        for foil in stack {
            if layers.is_none_or(|l| l.contains(&foil.layer)) {
                self.surface(foil, &bores, bands, area);
            }
        }
        if barrels {
            self.barrels(stack, &bores, area);
            self.edge_plating(stack, &bores, bands, area);
        }
    }

    fn regional_foils(&self, region: &StackRegion, levels: &Levels) -> Vec<Foil> {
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
                    levels.copper(s)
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

/// Whether a stack region is built as a section of its own: it has a height and at least one
/// copper layer. The board's own stack goes on through any other region, and parts there are
/// seated on it.
pub(super) fn is_built(region: &StackRegion) -> bool {
    region.top > region.bottom
        && region
            .layers
            .iter()
            .any(|l| l.material == StackMaterial::Copper && l.layer.is_some())
}

/// One independent part of a board section.
#[derive(Clone, Copy)]
enum Job {
    Body,
    /// The surface of the foil at this index of the stack.
    Surface(usize),
    Barrels,
    /// The copper on plated edges.
    EdgePlating,
    /// What fills or plugs holes.
    Fills,
}

/// Most threads a board section is built on; more would only wait for its slowest part.
const SECTION_THREADS: usize = 8;

/// `make(0..count)`, in index order, on up to [`SECTION_THREADS`] threads, so a section takes
/// about as long as its slowest part (usually a plane layer) instead of the sum of its parts.
pub(super) fn run_jobs<T: Send>(count: usize, make: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(SECTION_THREADS);
    crate::jobs::run_indexed(&(0..count).collect::<Vec<_>>(), threads, make)
}
