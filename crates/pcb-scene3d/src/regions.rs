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
            // The body, each foil's surface and the barrels only read the board and push
            // their own meshes, so they are built side by side (on native targets) and
            // appended in the order a single thread would have produced them.
            let mut jobs = vec![Job::Body];
            if self.options.surface {
                jobs.extend((0..stack.len()).map(Job::Surface));
                jobs.push(Job::Barrels);
            }
            let made = run_jobs(jobs.len(), |i| {
                let mut b = self.fork();
                match jobs[i] {
                    Job::Body => b.body(stack, &bores, area),
                    Job::Surface(f) => b.surface(&stack[f], &bores, area),
                    Job::Barrels => b.barrels(stack, &bores, area),
                }
                b.scene.meshes
            });
            for meshes in made {
                self.scene.meshes.extend(meshes);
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

/// One independent part of a board section.
#[derive(Clone, Copy)]
enum Job {
    Body,
    /// The surface of the foil at this index of the stack.
    Surface(usize),
    Barrels,
}

/// `make(0..count)`, in index order. On native targets the calls share up to eight threads,
/// so a section takes about as long as its slowest part (usually a plane layer) instead of
/// the sum of its parts; WebAssembly (one thread) runs them in turn.
fn run_jobs<T: Send>(count: usize, make: impl Fn(usize) -> T + Sync) -> Vec<T> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(8)
            .min(count);
        if threads > 1 {
            use std::sync::atomic::{AtomicUsize, Ordering};
            let next = AtomicUsize::new(0);
            let run = || {
                let mut out = Vec::new();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= count {
                        break out;
                    }
                    out.push((i, make(i)));
                }
            };
            let mut all = std::thread::scope(|scope| {
                let workers: Vec<_> = (1..threads)
                    .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, run).ok())
                    .collect();
                // If the host cannot start a helper, this thread drains the queue itself.
                let mut all = run();
                for w in workers {
                    all.extend(w.join().expect("board section worker panicked"));
                }
                all
            });
            all.sort_unstable_by_key(|(i, _)| *i);
            return all.into_iter().map(|(_, t)| t).collect();
        }
    }
    (0..count).map(make).collect()
}
