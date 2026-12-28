//! Substrate, plated walls and copper apertures share the same drill coordinates.

use std::collections::BTreeMap;

use ecad_model::board::{Board, Drill, Via, ViaProtection};
use ecad_model::geometry::{BBox, Contour, Point};
use ecad_model::layer::{Layer, LayerSpan, Side};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::{clip::FloatClip, single::SingleFloatOverlay};
use i_overlay::string::clip::ClipRule;

use crate::analysis::HoleRef;
use crate::copper::Foil;
use crate::edges::Band;
use crate::levels::Levels;
use crate::mesh::{Mesh, Xy, circle, ring_area};
use crate::surface::{Region, around, bounds, clipped, face, filled_area};
use crate::sweep::sweep;
use crate::{Builder, SceneLayer, mat};

pub(super) struct Bore {
    /// What it was drilled for.
    pub hole: HoleRef,
    /// Finished aperture shared by the copper foils and shaft wall.
    pub ring: Vec<Xy>,
    pub span: LayerSpan,
    /// Unselected holes still cut the surrounding copper and nearby plated walls.
    draw_plating: bool,
    /// Whether the hole belongs to a via.
    pub(super) via: bool,
    /// A plated hole needs a wider opening in the laminate: slightly wider for a picture, by
    /// the thickness of the plating for analysis ([`crate::Plate::hole_wall`]).
    pub(super) clearance: Option<Vec<Xy>>,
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
        span_depths(self.span, stack, levels, false)
    }

    /// The depth cut in the body: [`Bore::depths`], except that a through hole pierces the
    /// whole laminate of the section, structural layers outside its outer foils included
    /// (a stiffener or a bare film over the first foil of a stack region).
    fn cut_depths(&self, stack: &[Foil], levels: &Levels) -> Option<(f64, f64)> {
        span_depths(self.span, stack, levels, is_through(self.span))
    }
}

/// Whether a span goes from one outer layer to the other.
pub(super) fn is_through(span: LayerSpan) -> bool {
    span.contains(Layer::TOP_COPPER) && span.contains(Layer::BOTTOM_COPPER)
}

/// The depths between the outermost foils a span crosses, or of the `whole` section. A span that
/// goes through everything has the whole section too where that has a single foil. Of any other
/// span with one foil here there is nothing between foils.
fn span_depths(
    span: LayerSpan,
    stack: &[Foil],
    levels: &Levels,
    whole: bool,
) -> Option<(f64, f64)> {
    let mut crossed = stack.iter().filter(|f| span.contains(f.layer));
    let top = crossed.next()?.z;
    let last = crossed.next_back();
    let bottom = last.map_or(top, |f| f.z);
    let (bottom, top) = if whole || (stack.len() == 1 && is_through(span)) {
        (
            levels.laminate(Side::Bottom).min(bottom),
            levels.laminate(Side::Top).max(top),
        )
    } else {
        (bottom, top)
    };
    (bottom < top).then_some((bottom, top))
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

/// For each ring, whether its box overlaps the box of another ring.
fn crowded(rings: &[&Vec<Xy>]) -> Vec<bool> {
    let boxes: Vec<_> = rings
        .iter()
        .map(|r| bounds(std::slice::from_ref(*r)).unwrap_or([0.0; 4]))
        .collect();
    let mut out = vec![false; boxes.len()];
    sweep(&boxes, 0.0, |i, j| {
        let (a, b) = (&boxes[i], &boxes[j]);
        // Boxes that only touch do not overlap.
        if (0..2).all(|k| a[k] < b[k + 2] && b[k] < a[k + 2]) {
            out[i] = true;
            out[j] = true;
        }
    });
    out
}

pub(super) fn ccw(mut ring: Vec<Xy>) -> Vec<Xy> {
    if ring_area(&ring) < 0.0 {
        ring.reverse();
    }
    ring
}

/// Smallest area that an outline has to enclose, mm²: less is what rounding leaves of a line.
const LEAST_BOARD: f64 = 1e-6;

/// Whether an outline encloses a board. One that was not closed or that runs back on itself does not.
pub(super) fn encloses(outline: &Contour, tolerance: f64) -> bool {
    let ring = outline.flatten(tolerance);
    let first = ring.first().copied().unwrap_or_default();
    let ring = ring.into_iter().map(|p| crate::scene_xy(p, first));
    let area = filled_area(vec![ring.collect()]);
    area.iter().flatten().map(|r| ring_area(r)).sum::<f64>() > LEAST_BOARD
}

/// The box around the outlines that enclose a board. `None` when there are none: the board is taken as
/// one without an outline.
pub(super) fn outline_box(board: &Board, tolerance: f64) -> Option<BBox> {
    let mut all = BBox::EMPTY;
    let outlines = board.outlines.iter().filter(|o| encloses(o, tolerance));
    for outline in outlines {
        all.union(&outline.bbox());
    }
    (!all.is_empty()).then_some(all)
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
        let mut add = |hole: HoleRef,
                       drill: Drill,
                       position: Point,
                       rotation: f64,
                       plated: bool,
                       show,
                       span: LayerSpan,
                       protection| {
            if drill.diameter <= 0 || !self.is_drilled(hole) {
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
                let extra = 2 * self.wall_of(drill.diameter);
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
                hole,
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
                    HoleRef::Pad(i),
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
        for (i, h) in self.board.holes.iter().enumerate() {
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
                    HoleRef::Hole(i),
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
        for (i, v) in self.board.vias.iter().enumerate() {
            // Missing or coincident endpoints cannot identify a drilled depth.
            let drilled = if self.region.is_some() {
                crosses_section(v.span)
            } else {
                in_stack(v.span)
            };
            if v.drill > 0 && drilled && self.is_drilled(HoleRef::Via(i)) {
                let ring = self.via_disc(v, v.drill);
                if bounds(std::slice::from_ref(&ring)).is_none_or(|b| self.off_board(&b)) {
                    continue;
                }
                let cut = v.drill.saturating_add(2 * self.wall_of(v.drill));
                bores.push(Bore {
                    hole: HoleRef::Via(i),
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

    fn is_drilled(&self, hole: HoleRef) -> bool {
        self.drilled.is_none_or(|holes| holes.contains(&hole))
    }

    /// How much wider than the hole the opening in the laminate is, on each side.
    fn wall_of(&self, diameter: i64) -> i64 {
        self.plating
            .hole_wall
            .unwrap_or_else(|| clearance(diameter))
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
    /// an edge or another cut-out; a cut-out that no outline contains is taken out of all. Without
    /// an outline that encloses anything it is the box around everything.
    pub(super) fn board_area(&self) -> Vec<Vec<Vec<Xy>>> {
        let board = self.board;
        if self.limit.is_none() {
            let b = content_box(board);
            if b.is_empty() {
                return Vec::new();
            }
            let outline = vec![vec![self.ring(&Contour::rect(b.min, b.max))]];
            let cutouts: Vec<_> = board.cutouts.iter().map(|c| ccw(self.ring(c))).collect();
            return outline.overlay(&cutouts, OverlayRule::Difference, FillRule::NonZero);
        }
        ecad_draw::board::board_area_with(board, |c| self.ring(c))
    }

    pub(super) fn body(&mut self, stack: &[Foil], bores: &[Bore], bands: &[Band], area: &Region) {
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
        // Plating takes the place of the laminate at the edge.
        let mut set_back = Vec::new();
        for band in bands {
            if let Some((bottom, top)) = self.band_depths(band, stack) {
                levels.extend([bottom, top]);
                set_back.push((bottom, top, &band.region));
            }
        }
        levels.sort_unstable_by(f64::total_cmp);
        levels.dedup();
        let mut sections = Vec::new();
        for &[lo, hi] in levels.array_windows::<2>() {
            let holes: Vec<_> = cuts
                .iter()
                .filter(|(a, b, _)| *a < hi && *b > lo)
                .map(|(_, _, ring)| (*ring).clone())
                .collect();
            let mut current = area.overlay(&holes, OverlayRule::Difference, FillRule::NonZero);
            let plated: Region = (set_back.iter())
                .filter(|(a, b, _)| *a < hi && *b > lo)
                .flat_map(|(_, _, region)| (*region).clone())
                .collect();
            if !plated.is_empty() {
                current = current.overlay(&plated, OverlayRule::Difference, FillRule::NonZero);
            }
            sections.push((lo, hi, current));
        }
        stacked(&mut faces, &mut edges, &sections);
        self.scene.meshes.extend([faces, edges]);
    }

    /// The depths of a plated edge within the laminate.
    fn band_depths(&self, band: &Band, stack: &[Foil]) -> Option<(f64, f64)> {
        let whole = is_through(band.span);
        let (bottom, top) = span_depths(band.span, stack, &self.levels, whole)?;
        let bottom = bottom.max(self.levels.laminate(Side::Bottom));
        let top = top.min(self.levels.laminate(Side::Top));
        (bottom < top).then_some((bottom, top))
    }

    /// The plated edges between the outer foils, which reach over them ([`Builder::surface`]).
    pub(super) fn edge_plating(
        &mut self,
        stack: &[Foil],
        bores: &[Bore],
        bands: &[Band],
        area: &Region,
    ) {
        let mut plating = Mesh::new("edge_plating", mat::COPPER).on(SceneLayer::Vias);
        let holes: Region = bores.iter().map(|b| vec![b.ring.clone()]).collect();
        for band in bands {
            if let Some((bottom, top)) = self.band_depths(band, stack) {
                for shape in clipped(band.region.clone(), area, &holes) {
                    plating.prism(&shape, bottom, top);
                }
            }
        }
        self.scene.meshes.push(plating);
    }

    pub(super) fn barrels(&mut self, stack: &[Foil], bores: &[Bore], area: &[Vec<Vec<Xy>>]) {
        let mut plated = Mesh::new("hole_plating", mat::COPPER).on(SceneLayer::Vias);
        let mut barrels = Mesh::new("via_barrels", mat::COPPER).on(SceneLayer::Vias);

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
        let mut fill = Mesh::new("via_fill", mat::VIA_FILL).on(SceneLayer::Vias);
        let area = area.to_vec();
        for ((_, up), (z, discs)) in faces {
            face(&mut fill, &clipped(discs, &area, &Vec::new()), z, up);
        }
        self.scene.meshes.push(fill);
    }
}

/// The box around all that a board has beside its outlines.
fn content_box(board: &Board) -> BBox {
    if board.outlines.iter().all(Contour::is_empty) {
        return board.bbox();
    }
    let without = Board {
        cutouts: board.cutouts.clone(),
        texts: board.texts.clone(),
        holes: board.holes.clone(),
        pads: board.pads.clone(),
        tracks: board.tracks.clone(),
        vias: board.vias.clone(),
        graphics: board.graphics.clone(),
        zones: board.zones.clone(),
        ..Board::default()
    };
    without.bbox()
}

/// A body given as its sections from the bottom up: walls into `edges`, the rest into `faces`.
/// Where the section changes, only the floors and ceilings that show get a face; no sheet spans
/// the solid.
pub(super) fn stacked(faces: &mut Mesh, edges: &mut Mesh, sections: &[(f64, f64, Region)]) {
    let mut previous: Option<(f64, &Region)> = None;
    for (lo, hi, current) in sections {
        let below = previous.filter(|(top, below)| top.total_cmp(lo).is_eq() && !below.is_empty());
        if let Some((top, region)) = previous.filter(|_| below.is_none()) {
            face(faces, region, top, true);
        }
        if let Some((_, below)) = below {
            let less =
                |a: &Region, b: &Region| a.overlay(b, OverlayRule::Difference, FillRule::NonZero);
            face(faces, &less(below, current), *lo, true);
            face(faces, &less(current, below), *lo, false);
        } else {
            face(faces, current, *lo, false);
        }
        for shape in current {
            for (i, ring) in shape.iter().enumerate() {
                edges.wall(ring, *lo, *hi, i == 0);
            }
        }
        previous = Some((*hi, current));
    }
    if let Some((top, region)) = previous {
        face(faces, region, top, true);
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
