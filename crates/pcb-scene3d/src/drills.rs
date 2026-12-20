//! Substrate, plated walls and copper apertures share the same drill coordinates.

use ecad_model::board::{Drill, NetId, Via};
use ecad_model::geometry::{Contour, Point};
use ecad_model::layer::{Layer, LayerSpan, Side};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::{clip::FloatClip, single::SingleFloatOverlay};
use i_overlay::string::clip::ClipRule;

use crate::copper::Foil;
use crate::levels::Levels;
use crate::mesh::{Mesh, Xy, circle, ring_area};
use crate::{Builder, mat};

pub(super) struct Bore<'a> {
    /// Finished aperture shared by the copper foils and shaft wall.
    pub ring: Vec<Xy>,
    pub span: LayerSpan,
    pub plated: bool,
    pub(super) via: Option<&'a Via>,
    /// Net of the pad or via that owns the hole.
    pub(super) net: Option<NetId>,
    /// Via centre in scene millimetres (unused for other bores).
    center: Xy,
    /// A plated hole needs a slightly wider opening in the laminate.
    clearance: Option<Vec<Xy>>,
}

impl Bore<'_> {
    /// Outer edge of a via's land on `layer`, around the via's own centre: its per-layer
    /// diameter, none where that is no larger than the drill ([`Via::land_on`], as in 2D).
    pub(super) fn via_land(&self, layer: Layer) -> Option<Vec<Xy>> {
        let via = self.via?;
        let diameter = via.land_on(layer)?;
        Some(self.via_disc(diameter))
    }

    /// The solder mask opening over a via on `side`, `None` when the mask covers it.
    pub(super) fn via_window(&self, side: Side) -> Option<Vec<Xy>> {
        let diameter = self.via?.mask_opening(side).filter(|d| *d > 0)?;
        Some(self.via_disc(diameter))
    }

    fn via_disc(&self, diameter: i64) -> Vec<Xy> {
        circle(self.center, diameter as f64 / 2e6, self.ring.len())
    }

    /// The plated depth: between the outermost foils the span crosses. A section with a
    /// single foil (a one-sided flexible tail) is drilled from that foil through its
    /// laminate (S4-4).
    fn depths(&self, stack: &[Foil], levels: &Levels) -> Option<(f64, f64)> {
        self.span_depths(stack, levels, false)
    }

    /// The depth cut in the body: [`Bore::depths`], except that a through hole pierces the
    /// whole laminate of the section, structural layers outside its outer foils included
    /// (a stiffener or a bare film over the first foil of a stack region).
    fn cut_depths(&self, stack: &[Foil], levels: &Levels) -> Option<(f64, f64)> {
        let through =
            self.span.contains(Layer::TOP_COPPER) && self.span.contains(Layer::BOTTOM_COPPER);
        self.span_depths(stack, levels, through)
    }

    fn span_depths(&self, stack: &[Foil], levels: &Levels, whole: bool) -> Option<(f64, f64)> {
        let mut crossed = stack.iter().filter(|f| self.span.contains(f.layer));
        let top = crossed.next()?.z;
        let (bottom, top) = match crossed.next_back() {
            Some(bottom) if !whole => (bottom.z, top),
            last => {
                let bottom = last.map_or(top, |f| f.z);
                (
                    levels.laminate(Side::Bottom).min(bottom),
                    levels.laminate(Side::Top).max(top),
                )
            }
        };
        (bottom < top).then_some((bottom, top))
    }
}

// Limit the radial separation to 12 micrometres, or a quarter of a tiny hole's
// radius. The laminate wall must never coincide with the plated wall.
fn clearance(diameter_nm: i64) -> i64 {
    (diameter_nm / 8).min(12_000)
}

fn ccw(mut ring: Vec<Xy>) -> Vec<Xy> {
    if ring_area(&ring) < 0.0 {
        ring.reverse();
    }
    ring
}

impl<'a> Builder<'a> {
    pub(super) fn drills(&self, stack: &[Foil]) -> Vec<Bore<'a>> {
        let mut bores = Vec::new();
        // A span is drilled only between copper layers of the stack; anything else (a
        // drill file naming layers the board does not have) is drilled through.
        let in_stack = |span: LayerSpan| {
            span.from != span.to
                && [span.from, span.to]
                    .iter()
                    .all(|&l| stack.iter().any(|f| f.layer == l))
        };
        let mut add =
            |drill: Drill, position: Point, rotation: f64, plated: bool, net, span: LayerSpan| {
                if drill.diameter <= 0 {
                    return;
                }
                let ring = ccw(self.ring(&drill.contour(position, rotation)));
                if ring.len() < 3 {
                    return;
                }
                let clearance = plated.then(|| {
                    // Grow both dimensions of a slot equally. This leaves the two
                    // arc centres and the straight section in their original places.
                    let extra = 2 * clearance(drill.diameter);
                    let cut = Drill {
                        diameter: drill.diameter.saturating_add(extra),
                        slot_length: drill.slot_length.map(|n| n.saturating_add(extra)),
                        ..drill
                    };
                    // Use the same angular subdivision for both concentric contours.
                    let tol = self.tol_nm * cut.diameter as f64 / drill.diameter as f64;
                    ccw(cut
                        .contour(position, rotation)
                        .flatten(tol)
                        .into_iter()
                        .map(|p| self.xy(p))
                        .collect())
                });
                bores.push(Bore {
                    ring,
                    span,
                    plated,
                    via: None,
                    net,
                    center: [0.0; 2],
                    clearance,
                });
            };
        for p in &self.board.pads {
            if let Some(d) = p.drill {
                add(
                    d,
                    p.position,
                    p.rotation,
                    p.has_plated_hole(),
                    p.net,
                    LayerSpan::THROUGH,
                );
            }
        }
        // In a stack region a through via keeps its board span (`Top..Bottom`) although the
        // section lacks some of those layers: it is drilled where it crosses two of the
        // section's foils, or the only one (S4-3, S4-4).
        let crosses_section = |span: LayerSpan| {
            let through = span.contains(Layer::TOP_COPPER) && span.contains(Layer::BOTTOM_COPPER);
            (through && stack.len() == 1)
                || stack
                    .iter()
                    .filter(|f| span.contains(f.layer))
                    .nth(1)
                    .is_some()
        };
        // A missing endpoint in a flex section does not invalidate a span
        // declared for the whole board. Apply the same depth rule as vias.
        let board_layers = self.region.map(|_| self.board.copper_layers());
        for h in &self.board.holes {
            let span = h
                .span
                .filter(|s| {
                    board_layers.as_ref().map_or_else(
                        || in_stack(*s),
                        |layers| {
                            s.from != s.to && layers.contains(&s.from) && layers.contains(&s.to)
                        },
                    )
                })
                .unwrap_or(LayerSpan::THROUGH);
            if self.region.is_none() || crosses_section(span) {
                add(h.drill, h.position, 0.0, h.drill.plated, None, span);
            }
        }
        for v in &self.board.vias {
            // Missing or coincident endpoints cannot identify a drilled depth.
            let drilled = if self.region.is_some() {
                crosses_section(v.span)
            } else {
                in_stack(v.span)
            };
            if v.drill > 0 && drilled {
                let center = self.xy(v.position);
                let radius = v.drill as f64 / 2e6;
                let gap = clearance(v.drill) as f64 / 1e6;
                bores.push(Bore {
                    ring: circle(center, radius, 16),
                    span: v.span,
                    plated: true,
                    via: Some(v),
                    net: v.net,
                    center,
                    clearance: Some(circle(center, radius + gap, 16)),
                });
            }
        }
        bores
    }

    /// Board material before drilling, with CCW outlines and CW holes. Each outline loses
    /// the cut-outs nested directly in it, so a board island inside a cut-out (a board in
    /// its panel frame) stays solid. Boolean subtraction also handles cut-outs that cross
    /// an edge or another cut-out; a cut-out that no outline contains is taken out of all.
    pub(super) fn board_area(&self) -> Vec<Vec<Vec<Xy>>> {
        let board = self.board;
        if board.outlines.is_empty() {
            let b = board.bbox();
            if b.is_empty() {
                return Vec::new();
            }
            let outline = vec![vec![self.ring(&Contour::rect(b.min, b.max))]];
            let cutouts: Vec<_> = board.cutouts.iter().map(|c| ccw(self.ring(c))).collect();
            return outline.overlay(&cutouts, OverlayRule::Difference, FillRule::NonZero);
        }
        ecad_draw::board::board_area_with(board, |c| self.ring(c))
    }

    pub(super) fn body(&mut self, stack: &[Foil], bores: &[Bore<'_>], area: &[Vec<Vec<Xy>>]) {
        let top_face = self.levels.laminate(ecad_model::layer::Side::Top);
        let bottom_face = self.levels.laminate(ecad_model::layer::Side::Bottom);
        let substrate = if self.region.is_some_and(|r| r.is_flex) {
            mat::FLEX
        } else {
            mat::LAMINATE
        };
        let mut faces = Mesh::new("board_faces", substrate);
        let mut edges = Mesh::new("board_edges", substrate);

        // Cut only the material a drill crosses. Through drills need a single
        // section; blind and buried drills introduce breaks at their endpoints.
        let mut levels = vec![bottom_face, top_face];
        let mut cuts = Vec::with_capacity(bores.len());
        for bore in bores {
            if let Some((bottom, top)) = bore.cut_depths(stack, &self.levels) {
                let lo = bottom.max(bottom_face);
                let hi = top.min(top_face);
                if lo < hi {
                    levels.extend([lo, hi]);
                    cuts.push((lo, hi, bore.clearance.as_ref().unwrap_or(&bore.ring)));
                }
            }
        }
        levels.sort_unstable_by(f64::total_cmp);
        levels.dedup();
        let mut previous: Vec<Vec<Vec<Xy>>> = Vec::new();
        for &[lo, hi] in levels.array_windows::<2>() {
            let holes: Vec<_> = cuts
                .iter()
                .filter(|(a, b, _)| *a < hi && *b > lo)
                .map(|(_, _, ring)| (*ring).clone())
                .collect();
            let current = area.overlay(&holes, OverlayRule::Difference, FillRule::NonZero);
            // At a change in the drilled section only its exposed floors and
            // ceilings get end faces. No internal sheets span the solid core.
            if previous.is_empty() {
                for shape in &current {
                    faces.flat(shape, lo, false);
                }
            } else {
                for shape in previous.overlay(&current, OverlayRule::Difference, FillRule::NonZero)
                {
                    faces.flat(&shape, lo, true);
                }
                for shape in current.overlay(&previous, OverlayRule::Difference, FillRule::NonZero)
                {
                    faces.flat(&shape, lo, false);
                }
            }
            for shape in &current {
                for (i, ring) in shape.iter().enumerate() {
                    edges.wall(ring, lo, hi, i == 0);
                }
            }
            previous = current;
        }
        for shape in &previous {
            faces.flat(shape, top_face, true);
        }
        self.scene.meshes.extend([faces, edges]);
    }

    pub(super) fn barrels(&mut self, stack: &[Foil], bores: &[Bore<'_>], area: &[Vec<Vec<Xy>>]) {
        let mut plated = Mesh::new("hole_plating", mat::COPPER);
        let mut barrels = Mesh::new("via_barrels", mat::COPPER);

        // Clip the wall paths, not filled discs. At a routed edge or cutout
        // each castellation must remain open, without a chord across its mouth.
        // Batch bores by span so a dense board needs only one clip per depth.
        let group = |b: &Bore| (b.via.is_some(), b.span.from, b.span.to);
        let mut sorted: Vec<_> = bores
            .iter()
            .filter(|b| b.plated && self.on_net(b.net))
            .collect();
        sorted.sort_by_key(|b| group(b));
        for batch in sorted.chunk_by(|a, b| group(a) == group(b)) {
            let first = batch[0];
            let Some((bottom, top)) = first.depths(stack, &self.levels) else {
                continue;
            };
            let shaft = if first.via.is_some() {
                &mut barrels
            } else {
                &mut plated
            };
            let paths: Vec<_> = batch
                .iter()
                .map(|b| {
                    let mut path = b.ring.clone();
                    path.push(path[0]);
                    path
                })
                .collect();
            let rule = ClipRule {
                invert: false,
                boundary_included: false,
            };
            for path in paths.clip_by(&area, FillRule::NonZero, rule) {
                if path.first() == path.last() {
                    shaft.wall(&path, bottom, top, false);
                    continue;
                }
                // Clipping preserves CCW paths. Reverse each remaining segment
                // to point its wall normal into the finished hole.
                for &[[ax, ay], [bx, by]] in path.array_windows::<2>() {
                    let a = [ax, ay, bottom];
                    let b = [bx, by, bottom];
                    let c = [ax, ay, top];
                    let d = [bx, by, top];
                    shaft.triangle(b, a, c);
                    shaft.triangle(b, c, d);
                }
            }
        }
        self.scene.meshes.extend([plated, barrels]);
    }
}
