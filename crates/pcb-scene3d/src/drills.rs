//! Substrate, plated walls and copper apertures share the same drill coordinates.

use std::collections::BTreeMap;

use ecad_model::board::{Drill, Via, ViaProtection};
use ecad_model::geometry::{Contour, Point};
use ecad_model::layer::{Layer, LayerSpan, Side};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::{clip::FloatClip, single::SingleFloatOverlay};
use i_overlay::string::clip::ClipRule;

use crate::copper::Foil;
use crate::levels::Levels;
use crate::mesh::{Mesh, Xy, circle, ring_area};
use crate::surface::{Region, around, bounds, clipped, face};
use crate::{Builder, mat};

pub(super) struct Bore {
    /// Finished aperture shared by the copper foils and shaft wall.
    pub ring: Vec<Xy>,
    pub span: LayerSpan,
    /// Unselected holes still cut the surrounding copper and nearby plated walls.
    draw_plating: bool,
    /// Whether the hole belongs to a via.
    pub(super) via: bool,
    /// A plated hole needs a slightly wider opening in the laminate.
    clearance: Option<Vec<Xy>>,
    /// What closes the hole.
    pub(super) protection: ViaProtection,
    /// The foils at the two ends of a capped hole, which the cap closes.
    caps: Option<[Layer; 2]>,
}

impl Bore {
    /// Whether the hole leaves the copper of `layer` whole: a cap is plated over it there.
    pub(super) fn capped_on(&self, layer: Layer) -> bool {
        self.caps.is_some_and(|ends| ends.contains(&layer))
    }

    /// The plated depth: between the outermost foils the span crosses. A section with a
    /// single foil (a one-sided flexible tail) is drilled from that foil through its
    /// laminate.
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

/// How far fill stays below a cap or an inner foil, millimetres, so that their faces do not
/// share a plane.
const FILL_GAP: f64 = 0.01;

// Limit the radial separation to 12 micrometres, or a quarter of a tiny hole's
// radius. The laminate wall must never coincide with the plated wall.
fn clearance(diameter_nm: i64) -> i64 {
    (diameter_nm / 8).min(12_000)
}

/// Fewest sides of a via's discs, however small it is.
const MIN_VIA_SIDES: usize = 16;

/// The diameter of the largest disc a via draws: its hole, its lands and its mask openings.
pub(super) fn widest_disc(via: &Via) -> i64 {
    let openings = [Side::Top, Side::Bottom]
        .into_iter()
        .filter_map(|s| via.mask_opening(s));
    via.layer_diameters
        .iter()
        .map(|(_, d)| *d)
        .chain([via.drill, via.diameter])
        .chain(openings)
        .max()
        .unwrap_or(0)
}

/// For each ring, whether its box overlaps the box of another ring. A sweep along the axis
/// on which the rings are spread wider.
fn crowded(rings: &[&Vec<Xy>]) -> Vec<bool> {
    let boxes: Vec<_> = rings
        .iter()
        .map(|r| bounds(std::slice::from_ref(*r)).unwrap_or([0.0; 4]))
        .collect();
    let spread = |k: usize| {
        let (lo, hi) = boxes
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), b| {
                (lo.min(b[k]), hi.max(b[k]))
            });
        hi - lo
    };
    let (along, across) = if spread(1) > spread(0) {
        (1, 0)
    } else {
        (0, 1)
    };
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_unstable_by(|&a, &b| boxes[a][along].total_cmp(&boxes[b][along]));
    let mut out = vec![false; boxes.len()];
    for (at, &i) in order.iter().enumerate() {
        let a = &boxes[i];
        for &j in &order[at + 1..] {
            let b = &boxes[j];
            if b[along] >= a[along + 2] {
                break;
            }
            if a[across] < b[across + 2] && b[across] < a[across + 2] {
                out[i] = true;
                out[j] = true;
            }
        }
    }
    out
}

fn ccw(mut ring: Vec<Xy>) -> Vec<Xy> {
    if ring_area(&ring) < 0.0 {
        ring.reverse();
    }
    ring
}

impl Builder<'_> {
    pub(super) fn drills(&self, stack: &[Foil]) -> Vec<Bore> {
        let mut bores = Vec::new();
        // A span is drilled only between copper layers of the stack; anything else (a
        // drill file naming layers the board does not have) is drilled through.
        let in_stack = |span: LayerSpan| {
            span.from != span.to
                && [span.from, span.to]
                    .iter()
                    .all(|&l| stack.iter().any(|f| f.layer == l))
        };
        let mut add = |drill: Drill,
                       position: Point,
                       rotation: f64,
                       plated: bool,
                       show,
                       span: LayerSpan,
                       protection| {
            if drill.diameter <= 0 {
                return;
            }
            let reach = drill.slot_length.unwrap_or(0).max(drill.diameter) as f64 / 2.0
                + (drill.offset.x as f64).hypot(drill.offset.y as f64);
            if self.off_board(&around(self.xy(position), reach / 1e6)) {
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
                draw_plating: plated && show,
                via: false,
                clearance,
                protection,
                caps: None,
            });
        };
        for (i, p) in self.board.pads.iter().enumerate() {
            if let Some(d) = p.drill {
                add(
                    d,
                    p.position,
                    p.rotation,
                    p.has_plated_hole(),
                    self.includes_pad(i, p.net),
                    LayerSpan::THROUGH,
                    ViaProtection::default(),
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
                add(
                    h.drill,
                    h.position,
                    0.0,
                    h.drill.plated,
                    self.overlay.is_none(),
                    span,
                    h.protection,
                );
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
                let ring = self.via_disc(v, v.drill);
                if bounds(std::slice::from_ref(&ring)).is_none_or(|b| self.off_board(&b)) {
                    continue;
                }
                let cut = v.drill.saturating_add(2 * clearance(v.drill));
                bores.push(Bore {
                    ring,
                    span: v.span,
                    draw_plating: self.on_net(v.net),
                    via: true,
                    clearance: Some(self.via_disc(v, cut)),
                    protection: v.protection,
                    caps: None,
                });
            }
        }
        for bore in bores.iter_mut().filter(|b| b.protection.capped) {
            let mut crossed = stack.iter().filter(|f| bore.span.contains(f.layer));
            bore.caps = crossed.next().map(|first| {
                let last = crossed.next_back().unwrap_or(first);
                [first.layer, last.layer]
            });
        }
        bores
    }

    /// A disc around a via: its land on a layer ([`Via::land_on`], as in 2D), its mask
    /// opening or its hole. All discs of one via have the corners of its widest one, so that
    /// lands and shaft meet and the widest is still round within the tolerance.
    pub(super) fn via_disc(&self, via: &Via, diameter: i64) -> Vec<Xy> {
        let sides = self
            .circle_segments(widest_disc(via) as f64 / 2e6)
            .max(MIN_VIA_SIDES);
        circle(self.xy(via.position), diameter as f64 / 2e6, sides)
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

    pub(super) fn body(&mut self, stack: &[Foil], bores: &[Bore], area: &[Vec<Vec<Xy>>]) {
        let top_face = self.levels.laminate(Side::Top);
        let bottom_face = self.levels.laminate(Side::Bottom);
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

    pub(super) fn barrels(&mut self, stack: &[Foil], bores: &[Bore], area: &[Vec<Vec<Xy>>]) {
        let mut plated = Mesh::new("hole_plating", mat::COPPER);
        let mut barrels = Mesh::new("via_barrels", mat::COPPER);

        // A hole that runs into another one (the chords of a routed arc, nibbled slots) has
        // no wall inside it. Only those holes go through the extra clip.
        let rings: Vec<_> = bores.iter().map(|b| &b.ring).collect();
        let meets_other = crowded(&rings);
        let cuts: Vec<_> = bores
            .iter()
            .zip(&meets_other)
            .filter(|(_, meets)| **meets)
            .filter_map(|(b, _)| Some((b.cut_depths(stack, &self.levels)?, &b.ring)))
            .collect();

        // Batch bores by span so a dense board needs only one clip per depth.
        let group = |b: &Bore| (b.via, b.span.from, b.span.to);
        let mut sorted: Vec<_> = bores
            .iter()
            .zip(&meets_other)
            .filter(|(b, _)| b.draw_plating)
            .collect();
        sorted.sort_by_key(|(b, _)| group(b));
        for batch in sorted.chunk_by(|a, b| group(a.0) == group(b.0)) {
            let first = batch[0].0;
            let Some((bottom, top)) = first.depths(stack, &self.levels) else {
                continue;
            };
            let shaft = if first.via { &mut barrels } else { &mut plated };
            let paths = |crowded: bool| -> Vec<Vec<Xy>> {
                batch
                    .iter()
                    .filter(|(_, meets)| **meets == crowded)
                    .map(|(b, _)| closed(&b.ring))
                    .collect()
            };
            shaft_walls(shaft, &paths(false), area, bottom, top);
            let crowded = paths(true);
            if crowded.is_empty() {
                continue;
            }
            // A blind hole opens the wall only over its own depth.
            let mut depths = vec![bottom, top];
            depths.extend(
                cuts.iter()
                    .flat_map(|((lo, hi), _)| [*lo, *hi])
                    .filter(|z| *z > bottom && *z < top),
            );
            depths.sort_unstable_by(f64::total_cmp);
            depths.dedup();
            for &[lo, hi] in depths.array_windows::<2>() {
                let open: Vec<_> = cuts
                    .iter()
                    .filter(|((a, b), _)| *a < hi && *b > lo)
                    .map(|(_, ring)| (*ring).clone())
                    .collect();
                // Each ring runs along the edge of its own hole, so what stays is the part
                // on the outline of the united opening. In `i_overlay`, an inverted rule
                // keeps the boundary when `boundary_included` is off.
                let rule = ClipRule {
                    invert: true,
                    boundary_included: false,
                };
                let outline = crowded.clip_by(&open, FillRule::NonZero, rule);
                shaft_walls(shaft, &outline, area, lo, hi);
            }
        }
        self.scene.meshes.extend([plated, barrels]);
    }
}

impl Builder<'_> {
    /// The faces of what fills or plugs holes. Its sides lie on the plated walls and are not
    /// drawn. A plug reaches a third of the way into its hole.
    pub(super) fn fills(&mut self, stack: &[Foil], bores: &[Bore], area: &[Vec<Vec<Xy>>]) {
        // Faces at one height, in one direction, are clipped together. Heights are finite, and
        // whole nanometres order them.
        let mut faces: BTreeMap<(i64, bool), (f64, Region)> = BTreeMap::new();
        for bore in bores {
            let ViaProtection {
                filled,
                capped,
                plugged,
                ..
            } = bore.protection;
            if !filled && plugged == [false; 2] {
                continue;
            }
            let Some((bottom, top)) = bore.depths(stack, &self.levels) else {
                continue;
            };
            let depth = top - bottom;
            let gap = FILL_GAP.min(depth / 10.0);
            let mut crossed = stack.iter().filter(|f| bore.span.contains(f.layer));
            let first = crossed.next();
            let last = crossed.next_back().or(first);
            // At an open face of the board the fill is ground flush with the copper.
            let inset = |foil: Option<&Foil>| {
                let flush = !capped && foil.is_some_and(|f| f.face.is_some());
                if flush { 0.0 } else { gap }
            };
            let (upper, lower) = (top - inset(first), bottom + inset(last));
            let mut add = |z: f64, up: bool| {
                let at = faces.entry(((z * 1e6).round() as i64, up));
                at.or_insert_with(|| (z, Vec::new()))
                    .1
                    .push(vec![bore.ring.clone()]);
            };
            if filled {
                add(upper, true);
                add(lower, false);
                continue;
            }
            if plugged[Side::Top as usize] {
                add(upper, true);
                add(top - depth / 3.0, false);
            }
            if plugged[Side::Bottom as usize] {
                add(lower, false);
                add(bottom + depth / 3.0, true);
            }
        }
        let mut fill = Mesh::new("via_fill", mat::VIA_FILL);
        let area = area.to_vec();
        for ((_, up), (z, discs)) in faces {
            face(&mut fill, &clipped(discs, &area, &Vec::new()), z, up);
        }
        self.scene.meshes.push(fill);
    }
}

/// The ring as a path that ends where it starts.
fn closed(ring: &[Xy]) -> Vec<Xy> {
    ring.iter().chain(ring.first()).copied().collect()
}

/// Walls along the parts of `paths` inside `area`, with the hole on the left of each path.
/// The paths are clipped, not filled discs: at a routed edge or cut-out each castellation
/// stays open, without a chord across its mouth.
fn shaft_walls(shaft: &mut Mesh, paths: &[Vec<Xy>], area: &[Vec<Vec<Xy>>], lo: f64, hi: f64) {
    if paths.is_empty() {
        return;
    }
    let rule = ClipRule {
        invert: false,
        boundary_included: false,
    };
    for path in paths.clip_by(&area, FillRule::NonZero, rule) {
        // Clipping keeps the direction of a path; the material is on its right.
        for &[a, b] in path.array_windows::<2>() {
            shaft.wall_panel(b, a, lo, hi);
        }
    }
}
