//! Cuts the board into its bodies.
//!
//! A section of the board is a pile of slabs, each a copper layer or one dielectric. Within a
//! slab nothing changes along Z, so it is divided as a plane: holes come first, then the plating
//! on their walls, then the plating of edges, then copper, and the dielectric takes the rest.
//! What closes holes lies inside them and has depths of its own.

use std::collections::{BTreeMap, BTreeSet};

use ecad_model::board::{Board, NetId, ValueSource, ViaProtection, text_bbox};
use ecad_model::geometry::{Contour, Point, Shape};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use super::contacts::{SAME_HEIGHT, conductors, contacts, edge_box};
use super::finding::{Finding, Severity, Thickness};
use super::{
    Analysis, AnalysisOptions, HoleRef, Origin, Part, Role, Solid, SolidId, holds, region_area,
};
use crate::copper::Foil;
use crate::drills::{Bore, encloses, is_through};
use crate::edges::{Band, SAME_LINE, segments};
use crate::feature::Revision;
use crate::jobs::Watch;
use crate::levels::Levels;
use crate::mesh::Xy;
use crate::regions::{Section, is_built, run_jobs};
use crate::surface::{Region, bounds, clipped, combine, overlaps, wind};
use crate::sweep::{Flat, sweep};
use crate::{Builder, Overlay, Plate, SceneOptions};

/// Smallest piece that is kept, mm²: a square of 0.1 µm.
const LEAST_PIECE: f64 = 1e-8;

/// Smallest area that two nets share and that is reported, mm².
const LEAST_OVERLAP: f64 = 1e-6;

/// How far inside an object its samples lie, mm.
const SAMPLE_DEPTH: f64 = 1e-4;

/// A section that is the same from `bottom` to `top`: areas, each an outline counter-clockwise
/// followed by its holes clockwise.
struct Prism {
    bottom: f64,
    top: f64,
    region: Region,
}

/// Rings with their boxes, for asking whether points are inside without walking every ring.
pub(crate) struct Rings<'a>(Vec<(Flat, &'a Vec<Xy>)>);

impl<'a> Rings<'a> {
    pub fn of(rings: impl IntoIterator<Item = &'a Vec<Xy>>) -> Self {
        let boxed = |ring| Some((bounds(std::slice::from_ref(ring))?, ring));
        Self(rings.into_iter().filter_map(boxed).collect())
    }

    /// The rings that count for points in a box.
    fn near(&self, limits: &Flat) -> Self {
        let near = self.0.iter().filter(|(b, _)| overlaps(b, limits));
        Self(near.copied().collect())
    }

    pub fn contain(&self, p: Xy) -> bool {
        let here = self
            .0
            .iter()
            .filter(|(b, _)| overlaps(b, &[p[0], p[1], p[0], p[1]]));
        holds(here.map(|(_, ring)| *ring), p)
    }
}

fn positive(value: f64, fallback: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

/// One layer of a section, from the top down.
pub(crate) struct Slab {
    pub bottom: f64,
    pub top: f64,
    /// The copper layer, by index in the section's stack. `None` for a dielectric.
    pub foil: Option<usize>,
    /// The copper layer above a dielectric, and which one it is of those under it.
    place: (Option<Layer>, u16),
    /// Its row in the stack-up or in the layers of the region.
    row: Option<usize>,
    pub source: ValueSource,
}

/// The slabs of a section and what had to be assumed for them.
pub(crate) fn slabs(board: &Board, section: &Section<'_>, foil: f64) -> (Vec<Slab>, Vec<Finding>) {
    let rows: &[StackEntry] = section.region.map_or(&board.stackup, |r| &r.layers);
    let row_of = |layer| {
        let is_foil =
            |r: &StackEntry| r.material == StackMaterial::Copper && r.layer == Some(layer);
        rows.iter().position(is_foil)
    };
    let mut findings = Vec::new();
    let mut foils: Vec<Slab> = Vec::new();
    for (i, f) in (section.stack.iter().enumerate()).filter(|(_, f)| f.is_real) {
        let row = row_of(f.layer);
        let given = row.map(|r| rows[r].thickness).filter(|t| *t > 0);
        let thickness = given.map_or(foil, |t| t as f64 / 1e6);
        if given.is_none() {
            let what = Thickness::Foil { layer: f.layer };
            let value = thickness;
            findings.push(Finding::AssumedThickness { what, value });
        }
        // An outer foil lies on the laminate, an inner one is given by its middle.
        let (bottom, mut top) = match f.face {
            Some(Side::Top) => {
                let bottom = section.levels.laminate(Side::Top);
                (bottom, bottom + thickness)
            }
            Some(Side::Bottom) => {
                let top = section.levels.laminate(Side::Bottom);
                (top - thickness, top)
            }
            None => (f.z - thickness / 2.0, f.z + thickness / 2.0),
        };
        if let Some(above) = foils.last()
            && top > above.bottom
        {
            // Rounding of heights is no overlap.
            if top - above.bottom > 1e-6 {
                findings.push(Finding::LayersOverlap { layer: f.layer });
            }
            top = above.bottom;
        }
        foils.push(Slab {
            bottom: bottom.min(top),
            top,
            foil: Some(i),
            place: (None, 0),
            row,
            source: given.map_or(ValueSource::Estimate, |_| ValueSource::File),
        });
    }

    let mut slabs = Vec::new();
    let mut above: Option<(Option<usize>, Layer)> = None;
    let mut z = section.levels.laminate(Side::Top);
    let mut ends: Vec<Option<Slab>> = foils.into_iter().map(Some).collect();
    ends.push(None);
    for next in ends {
        let (bottom, below) = match &next {
            Some(f) => (f.top, f.row),
            None => (section.levels.laminate(Side::Bottom), Some(rows.len())),
        };
        if z - bottom > 1e-9 {
            // The dielectrics between the two copper rows share the gap by their thickness.
            let first = above.map_or(Some(0), |(row, _)| row.map(|r| r + 1));
            let between: Vec<usize> = (first.zip(below).map(|(a, b)| a..b))
                .unwrap_or_default()
                .filter(|&r| {
                    let is_dielectric = rows[r].material != StackMaterial::Copper;
                    is_dielectric && rows[r].material.structural() && rows[r].thickness > 0
                })
                .collect();
            let sum: f64 = between
                .iter()
                .map(|&r| rows[r].thickness as f64 / 1e6)
                .sum();
            let gap = z - bottom;
            let is_given = (sum - gap).abs() <= 1e-6;
            let layer = above.map(|(_, layer)| layer);
            if !is_given {
                findings.push(Finding::AssumedThickness {
                    what: Thickness::Dielectric {
                        layer: layer.unwrap_or(Layer::TOP_COPPER),
                    },
                    value: gap,
                });
            }
            let parts: Vec<(Option<usize>, f64)> = if between.is_empty() {
                vec![(None, gap)]
            } else {
                let share = |&r: &usize| (Some(r), rows[r].thickness as f64 / 1e6 * gap / sum);
                between.iter().map(share).collect()
            };
            let count = parts.len();
            for (i, (row, height)) in parts.into_iter().enumerate() {
                let end = if i + 1 == count { bottom } else { z - height };
                slabs.push(Slab {
                    bottom: end,
                    top: z,
                    foil: None,
                    place: (layer, i as u16),
                    row,
                    source: if is_given {
                        ValueSource::File
                    } else {
                        ValueSource::Estimate
                    },
                });
                z = end;
            }
        }
        if let Some(f) = next {
            z = f.bottom;
            above = f.foil.map(|i| (f.row, section.stack[i].layer));
            if f.top > f.bottom {
                slabs.push(f);
            }
        }
    }
    (slabs, findings)
}

/// A drilled hole within a section.
struct Shaft<'a> {
    bore: &'a Bore,
    /// The hole with the copper on its wall, or the hole alone when it is not plated.
    outer: &'a Vec<Xy>,
    bounds: [f64; 4],
    /// The slabs it is drilled through and the ones it is plated in, first and last.
    cut: (usize, usize),
    plated: Option<(usize, usize)>,
    /// Whether the edge of the section may cross it.
    is_at_edge: bool,
    /// The holes that may overlap it, by index.
    near: Vec<usize>,
}

pub(crate) fn within((first, last): (usize, usize), slab: usize) -> bool {
    (first..=last).contains(&slab)
}

/// The slabs between the outermost copper layers a span crosses, or all of the section. A span
/// that goes through everything has all of it too where that has a single copper layer, as in the
/// scene. Any other span has only the slab of the one layer it crosses.
pub(crate) fn slab_range(
    span: LayerSpan,
    stack: &[Foil],
    slabs: &[Slab],
    whole: bool,
) -> Option<(usize, usize)> {
    let foils = || {
        slabs
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Some((i, s.foil?)))
    };
    let mut crossed = foils().filter(|(_, f)| span.contains(stack[*f].layer));
    let (first, _) = crossed.next()?;
    if whole || (is_through(span) && foils().count() == 1) {
        return Some((0, slabs.len() - 1));
    }
    Some((first, crossed.next_back().map_or(first, |(last, _)| last)))
}

fn shafts<'a>(bores: &'a [Bore], section: &Section<'_>, slabs: &[Slab]) -> Vec<Shaft<'a>> {
    let mut out: Vec<Shaft<'a>> = Vec::new();
    for bore in bores {
        let outer = bore.clearance.as_ref().unwrap_or(&bore.ring);
        let whole = is_through(bore.span);
        let Some((bounds, cut)) = bounds(std::slice::from_ref(outer)).zip(slab_range(
            bore.span,
            &section.stack,
            slabs,
            whole,
        )) else {
            continue;
        };
        let is_plated = bore.clearance.is_some();
        let plated = slab_range(bore.span, &section.stack, slabs, false).filter(|_| is_plated);
        out.push(Shaft {
            bore,
            outer,
            bounds,
            cut,
            plated,
            is_at_edge: false,
            near: Vec::new(),
        });
    }
    let mut boxes: Vec<_> = out.iter().map(|s| s.bounds).collect();
    let rings = || section.area.iter().flatten();
    boxes.extend(rings().flat_map(|ring| segments(ring)).map(edge_box));
    let holes = out.len();
    sweep(&boxes, SAME_LINE, |i, j| {
        let is_met = overlaps(&boxes[i], &boxes[j]);
        if let Some(shaft) = out.get_mut(i.min(j)).filter(|_| i.max(j) >= holes) {
            shaft.is_at_edge |= is_met;
        }
    });
    // A hole outside the section, or in one of its cut-outs, is not drilled into it.
    let area = Rings::of(rings());
    out.retain(|s| s.is_at_edge || area.contain(s.bore.ring[0]));
    let boxes: Vec<_> = out.iter().map(|s| s.bounds).collect();
    sweep(&boxes, SAME_LINE, |i, j| {
        out[i].near.push(j);
        out[j].near.push(i);
    });
    // In their own order, whatever way the search went.
    for shaft in &mut out {
        shaft.near.sort_unstable();
    }
    out
}

/// A plated edge within a section.
struct Strip<'a> {
    band: &'a Band,
    slabs: (usize, usize),
}

/// The areas of one slab.
struct Layout {
    /// The walls of holes and the plating of edges, by index.
    walls: Vec<(usize, Region)>,
    strips: Vec<(usize, Region)>,
    /// Copper and its net, or the dielectric alone.
    foils: Vec<(Option<NetId>, Region, Vec<Vec<Origin>>)>,
    rest: Region,
    overlaps: Vec<([NetId; 2], f64)>,
}

pub(crate) fn ring_region(ring: &[Xy]) -> Region {
    vec![vec![ring.to_vec()]]
}

fn less(a: &Region, b: &Region) -> Region {
    if a.is_empty() || b.is_empty() {
        return a.clone();
    }
    combine(a, b, OverlayRule::Difference)
}

/// An area less what lies outside `area` and in `holes`. It stays the same, corner by corner, when
/// they only touch it.
fn cut(whole: Region, area: Option<&Region>, holes: &Region) -> Region {
    let mut lost = area.map_or_else(Region::new, |area| less(&whole, area));
    if !holes.is_empty() {
        lost.extend(combine(&whole, holes, OverlayRule::Intersect));
    }
    if !lost.iter().any(|shape| is_piece(shape)) {
        return whole;
    }
    let mut left = match area {
        Some(area) => clipped(whole, area, holes),
        None => less(&whole, holes),
    };
    left.retain(|shape| is_piece(shape));
    left
}

/// The wall of a plated hole in a slab: the ring around the hole, cut by the edge of the board
/// and by other holes. Where two walls overlap, the first one stays.
fn wall(shafts: &[Shaft<'_>], at: usize, slab: usize, area: &Region) -> Region {
    let shaft = &shafts[at];
    let mut hole = shaft.bore.ring.clone();
    hole.reverse();
    let ring: Region = vec![vec![shaft.outer.clone(), hole]];
    let others = shaft.near.iter().map(|&i| (i, &shafts[i]));
    let taken = others
        .filter(|(_, other)| within(other.cut, slab))
        .map(|(i, other)| {
            let is_first = i < at && other.plated.is_some_and(|p| within(p, slab));
            let ring = if is_first {
                other.outer
            } else {
                &other.bore.ring
            };
            vec![ring.clone()]
        })
        .collect();
    cut(ring, shaft.is_at_edge.then_some(area), &taken)
}

/// Whether something closes a hole or a part of it.
pub(crate) fn is_closed(p: ViaProtection) -> bool {
    p.filled || p.capped || p.plugged != [false; 2]
}

/// The section of what closes a hole, for each slab of a range: the finished hole, less every open
/// hole that runs into it there. Where two closed holes overlap, the first one stays.
fn closures(
    shafts: &[Shaft<'_>],
    at: usize,
    (first, last): (usize, usize),
    area: &Region,
) -> Vec<Region> {
    let shaft = &shafts[at];
    let mut before = None;
    let mut out: Vec<Region> = Vec::new();
    for slab in first..=last {
        let takes = |i: usize| {
            let other = &shafts[i];
            within(other.cut, slab) && (i < at || !is_closed(other.bore.protection))
        };
        let others: Vec<usize> = shaft.near.iter().copied().filter(|&i| takes(i)).collect();
        if let Some(same) = out.last().filter(|_| before.as_ref() == Some(&others)) {
            out.push(same.clone());
            continue;
        }
        let taken = (others.iter())
            .map(|&i| vec![shafts[i].bore.ring.clone()])
            .collect();
        let disc = ring_region(&shaft.bore.ring);
        out.push(cut(disc, shaft.is_at_edge.then_some(area), &taken));
        before = Some(others);
    }
    out
}

/// The objects with copper on a layer, by their net. Copper without a net comes last.
pub(crate) fn by_net(board: &Board, foil: &Foil) -> BTreeMap<(bool, Option<NetId>), Vec<Origin>> {
    let layer = foil.layer;
    let mut nets: BTreeMap<_, Vec<Origin>> = BTreeMap::new();
    let mut add = |net: Option<NetId>, origin| {
        nets.entry((net.is_none(), net)).or_default().push(origin);
    };
    for (i, zone) in board.zones.iter().enumerate() {
        if zone.layer == layer && zone.keepout.is_none() {
            add(zone.net, Origin::Zone(i));
        }
    }
    if foil.negative_plane {
        // What is drawn on it is taken away from the plane, and it has no lands.
        if nets.is_empty() {
            nets.insert((true, None), Vec::new());
        }
        return nets;
    }
    for (i, track) in board.tracks.iter().enumerate() {
        if track.layer == layer {
            add(track.net, Origin::Track(i));
        }
    }
    for (i, g) in board.graphics.iter().enumerate() {
        let is_drawn = g.filled || !g.stroke.is_none();
        if g.layer == layer && g.keepout.is_none() && !g.clear && is_drawn {
            add(g.net, Origin::Graphic(i));
        }
    }
    for (i, pad) in board.pads.iter().enumerate() {
        if pad.copper.is_some_and(|span| span.contains(layer)) {
            add(pad.net, Origin::Pad(i));
        }
    }
    for (i, via) in board.vias.iter().enumerate() {
        if via.span.contains(layer) {
            add(via.net, Origin::Via(i));
        }
    }
    let mut texts = board.texts.iter();
    if texts.any(|t| t.layer == layer && t.text.visible) {
        nets.entry((true, None)).or_default();
    }
    nets
}

/// The area that an object of [`by_net`] covers, wound so that outlines add up.
pub(crate) fn area_of(b: &Builder<'_>, foil: &Foil, origin: Origin) -> Region {
    let board = b.board;
    let mut area = match origin {
        Origin::Zone(i) if foil.negative_plane => {
            let rings = ecad_draw::board::zone_area(&board.zones[i]).map(|c| b.ring(c));
            crate::surface::filled_area(rings.collect())
        }
        Origin::Zone(i) => {
            let fill = board.zones[i].fill.iter();
            fill.flat_map(|p| b.polygon_region(p)).collect()
        }
        Origin::Track(i) => {
            let track = &board.tracks[i];
            b.shape_polygons(&track.shape, false, track.width)
        }
        Origin::Graphic(i) => b.graphic_polygons(&board.graphics[i]),
        Origin::Pad(i) => {
            let pad = &board.pads[i];
            let is_near = !b.off_board(&b.pad_bounds(pad));
            let land = is_near.then(|| b.pad_land(pad, foil.layer)).flatten();
            land.unwrap_or_default()
        }
        Origin::Via(i) => {
            let via = &board.vias[i];
            let land = via.land_on(foil.layer);
            let land = land.filter(|_| !b.off_board(&b.via_bounds(via)));
            land.map_or_else(Region::new, |land| ring_region(&b.via_disc(via, land)))
        }
        Origin::Hole(_) | Origin::Text(_) | Origin::PlatedEdge(_) | Origin::StackRow(_) => {
            Region::new()
        }
    };
    wind(&mut area);
    area
}

/// Points just inside an outline that runs counter-clockwise: along its longest edges, where a
/// track is clear of the holes at its ends, and spread around it.
fn samples(ring: &[Xy]) -> Vec<Xy> {
    let length = |[a, b]: &[Xy; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
    let mut edges: Vec<[Xy; 2]> = segments(ring).filter(|e| length(e) > 0.0).collect();
    let step = edges.len().div_ceil(8).max(1);
    let spread: Vec<_> = edges.iter().copied().step_by(step).collect();
    edges.sort_by(|a, b| length(b).total_cmp(&length(a)));
    edges.truncate(3);
    let point = |edge: [Xy; 2], t: f64| {
        let [a, b] = edge;
        let (dx, dy, len) = (b[0] - a[0], b[1] - a[1], length(&edge));
        [
            a[0] + dx * t - dy / len * SAMPLE_DEPTH,
            a[1] + dy * t + dx / len * SAMPLE_DEPTH,
        ]
    };
    let long = (edges.into_iter()).flat_map(|e| [0.25, 0.5, 0.75].map(|t| point(e, t)));
    long.chain(spread.into_iter().map(|e| point(e, 0.5)))
        .collect()
}

/// For each island of copper of a net, the objects that it is made of.
fn origins(
    b: &Builder<'_>,
    foil: &Foil,
    net: Option<NetId>,
    objects: &[(Origin, Region)],
    islands: &Region,
) -> Vec<Vec<Origin>> {
    let mut found: Vec<BTreeSet<Origin>> = vec![BTreeSet::new(); islands.len()];
    let boxes: Vec<_> = islands.iter().map(|shape| bounds(&shape[..1])).collect();
    let rings: Vec<_> = islands.iter().map(Rings::of).collect();
    for (origin, area) in objects {
        for shape in area {
            let Some(own) = bounds(shape) else { continue };
            let points = shape.first().map(|ring| samples(ring)).unwrap_or_default();
            for i in 0..islands.len() {
                if boxes[i].is_none_or(|b| !overlaps(&b, &own)) || found[i].contains(origin) {
                    continue;
                }
                // Samples of an outline thinner than their depth lie beside it.
                let [x0, y0, x1, y1] = own;
                let d = SAMPLE_DEPTH;
                let near = rings[i].near(&[x0 - d, y0 - d, x1 + d, y1 + d]);
                if points.iter().any(|p| near.contain(*p)) {
                    found[i].insert(*origin);
                }
            }
        }
    }
    // A sample can miss an island that something else cut off its object.
    for (i, island) in islands.iter().enumerate() {
        if !found[i].is_empty() {
            continue;
        }
        let island = vec![island.clone()];
        for (origin, area) in objects {
            let mut own = area.iter().filter_map(|s| bounds(s));
            if own.any(|a| boxes[i].is_some_and(|b| overlaps(&a, &b)))
                && region_area(&combine(area, &island, OverlayRule::Intersect)) > LEAST_PIECE
            {
                found[i].insert(*origin);
            }
        }
        if found[i].is_empty() && net.is_none() {
            let texts = b.board.texts.iter().enumerate();
            let here = texts.filter(|(_, t)| t.layer == foil.layer && t.text.visible);
            for (at, t) in here {
                let limits = text_bbox(&t.text);
                let ([x0, y0], [x1, y1]) = (b.xy(limits.min), b.xy(limits.max));
                if boxes[i].is_some_and(|b| overlaps(&b, &[x0, y0, x1, y1])) {
                    found[i].insert(Origin::Text(at));
                }
            }
        }
    }
    found.into_iter().map(|o| o.into_iter().collect()).collect()
}

/// The places that more than one of the regions covers, each of which winds once around its area.
fn covered_twice(regions: &[(Option<NetId>, Region)]) -> Region {
    let mut all: Region = regions.iter().flat_map(|(_, r)| r.clone()).collect();
    let Some([x0, y0, x1, y1]) = box_of(all.iter().filter_map(|shape| bounds(&shape[..1]))) else {
        return all;
    };
    // A frame the other way around takes one from every winding.
    all.push(vec![vec![[x0, y0], [x0, y1], [x1, y1], [x1, y0]]]);
    all.overlay(&Region::new(), OverlayRule::Subject, FillRule::Positive)
}

/// The box around boxes.
fn box_of(boxes: impl Iterator<Item = Flat>) -> Option<Flat> {
    boxes.reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// Takes the area that a net shares with an earlier one from it.
fn part_nets(foils: &mut [(Option<NetId>, Region)]) -> Vec<([NetId; 2], f64)> {
    let twice = covered_twice(foils);
    if region_area(&twice) <= LEAST_OVERLAP {
        return Vec::new();
    }
    // Only nets that both reach one of the places are compared.
    let mut boxes: Vec<_> = twice.iter().filter_map(|spot| bounds(spot)).collect();
    let mut nets_at: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); boxes.len()];
    let mut net_of = Vec::new();
    for (net, (_, region)) in foils.iter().enumerate() {
        for own in region.iter().filter_map(|shape| bounds(&shape[..1])) {
            boxes.push(own);
            net_of.push(net);
        }
    }
    sweep(&boxes, SAME_LINE, |i, j| {
        let (spot, shape) = (i.min(j), i.max(j));
        if let Some(nets) = nets_at.get_mut(spot)
            && let Some(at) = shape.checked_sub(boxes.len() - net_of.len())
        {
            nets.insert(net_of[at]);
        }
    });
    let mut pairs = BTreeSet::new();
    for nets in &nets_at {
        for &later in nets {
            pairs.extend(nets.range(..later).map(|&first| (later, first)));
        }
    }
    let mut overlaps = Vec::new();
    for (later, first) in pairs {
        let both = combine(&foils[later].1, &foils[first].1, OverlayRule::Intersect);
        let area = region_area(&both);
        if area <= LEAST_OVERLAP {
            continue;
        }
        foils[later].1 = less(&foils[later].1, &foils[first].1);
        if let (Some(a), Some(b)) = (foils[first].0, foils[later].0) {
            overlaps.push(([a, b], area));
        }
    }
    overlaps
}

/// The copper of one layer by net, before holes are taken out, with the objects it is made of.
/// `None` when it was stopped.
fn artwork(b: &Builder<'_>, foil: &Foil, area: &Region, watch: &Watch<'_>) -> Option<Vec<Artwork>> {
    let is_erased = is_erased(b.board, foil.layer);
    (by_net(b.board, foil).into_iter())
        .map(|((_, net), origins)| {
            let objects = origins.into_iter().map(|o| (o, area_of(b, foil, o)));
            let objects: Vec<_> = watch.go().then(|| objects.collect())?;
            Some(Artwork {
                net,
                metal: metal(b, foil, area, net, &objects, is_erased),
                objects,
            })
        })
        .collect()
}

/// Whether clear artwork takes from what was drawn before it, so that the order counts.
pub(crate) fn is_erased(board: &Board, layer: Layer) -> bool {
    let mut texts = board.texts.iter();
    let mut graphics = board.graphics.iter();
    texts.any(|t| t.layer == layer && t.text.visible && t.knockout)
        || graphics.any(|g| g.layer == layer && g.clear && g.keepout.is_none())
}

/// The copper of a net on a layer, before holes are taken out, from its objects with their areas.
pub(crate) fn metal(
    b: &Builder<'_>,
    foil: &Foil,
    area: &Region,
    net: Option<NetId>,
    objects: &[(Origin, Region)],
    is_erased: bool,
) -> Region {
    let layer = foil.layer;
    let has_text = || {
        let mut texts = b.board.texts.iter();
        texts.any(|t| t.layer == layer && t.text.visible)
    };
    if !is_erased && !foil.negative_plane && (net.is_some() || !has_text()) {
        return objects.iter().flat_map(|(_, area)| area.clone()).collect();
    }
    let mut own = b.fork();
    own.overlay = Some(Overlay::Conductor(net));
    if foil.negative_plane {
        return own.negative_plane(layer, area);
    }
    let mut metal = own.artwork(layer);
    let lands = objects
        .iter()
        .filter(|(o, _)| matches!(o, Origin::Pad(_) | Origin::Via(_)));
    metal.extend(lands.flat_map(|(_, land)| land.clone()));
    metal
}

struct Artwork {
    net: Option<NetId>,
    metal: Region,
    objects: Vec<(Origin, Region)>,
}

/// The areas of one slab, or `None` when it was stopped.
fn layout(
    b: &Builder<'_>,
    section: &Section<'_>,
    slab: usize,
    slabs: &[Slab],
    shafts: &[Shaft<'_>],
    strips: &[Strip<'_>],
    watch: &Watch<'_>,
) -> Option<Layout> {
    let area = &section.area;
    // Everything of holes, with the copper on their walls.
    let mut taken = Region::new();
    let mut walls = Vec::new();
    for (i, shaft) in shafts.iter().enumerate() {
        if !within(shaft.cut, slab) {
            continue;
        }
        let is_plated = shaft.plated.is_some_and(|p| within(p, slab));
        let ring = if is_plated {
            shaft.outer
        } else {
            &shaft.bore.ring
        };
        taken.push(vec![ring.clone()]);
        if is_plated {
            let region = wall(shafts, i, slab, area);
            if !region.is_empty() {
                walls.push((i, region));
            }
        }
    }
    let mut plated: Vec<(usize, Region)> = Vec::new();
    for (i, strip) in strips
        .iter()
        .enumerate()
        .filter(|(_, s)| within(s.slabs, slab))
    {
        let mut region = clipped(strip.band.region.clone(), area, &taken);
        for (_, earlier) in &plated {
            region = less(&region, earlier);
        }
        region.retain(|shape| is_piece(shape));
        if !region.is_empty() {
            plated.push((i, region));
        }
    }
    taken.extend(plated.iter().flat_map(|(_, region)| region.clone()));

    let mut foils = Vec::new();
    let mut shared = Vec::new();
    let foil = slabs[slab].foil.map(|f| &section.stack[f]);
    if let Some(foil) = foil {
        let mut copper = Vec::new();
        let mut objects = Vec::new();
        let taken_boxes: Vec<_> = taken.iter().map(|shape| bounds(shape)).collect();
        for art in artwork(b, foil, area, watch)? {
            if !watch.go() {
                return None;
            }
            let metal = clipped(art.metal, area, &Region::new());
            let boxes = || metal.iter().filter_map(|shape| bounds(&shape[..1]));
            let Some(all) = box_of(boxes()) else { continue };
            let boxes: Vec<_> = boxes().collect();
            let meets = |t: &Flat| overlaps(&all, t) && boxes.iter().any(|b| overlaps(b, t));
            let near: Region = (taken.iter().zip(&taken_boxes))
                .filter(|(_, t)| t.as_ref().is_some_and(meets))
                .map(|(shape, _)| shape.clone())
                .collect();
            let metal = less(&metal, &near);
            if !metal.is_empty() {
                copper.push((art.net, metal));
                objects.push(art.objects);
            }
        }
        shared = part_nets(&mut copper);
        for ((net, mut metal), objects) in copper.into_iter().zip(objects) {
            metal.retain(|shape| is_piece(shape));
            let origins = origins(b, foil, net, &objects, &metal);
            foils.push((net, metal, origins));
        }
    }
    // An outer layer has nothing between its copper.
    let is_open = foil.is_some_and(|f| f.face.is_some());
    let rest = if is_open {
        Region::new()
    } else {
        taken.extend(foils.iter().flat_map(|(_, region, _)| region.clone()));
        let mut rest = less(area, &taken);
        rest.retain(|shape| is_piece(shape));
        rest
    };
    Some(Layout {
        walls,
        strips: plated,
        foils,
        rest,
        overlaps: shared,
    })
}

/// Whether a shape is more than what rounding leaves between two areas that share an edge: a
/// strip much narrower than two lines that count as one.
fn is_piece(shape: &[Vec<Xy>]) -> bool {
    let area: f64 = shape.iter().map(|ring| crate::mesh::ring_area(ring)).sum();
    let around: f64 = (shape.iter().flat_map(|ring| segments(ring)))
        .map(|[a, b]| (b[0] - a[0]).hypot(b[1] - a[1]))
        .sum();
    area > LEAST_PIECE.max(around * SAME_LINE / 2.0)
}

/// Joins sections that go on unchanged. Each shape of one that is left is a body: they touch where
/// they are one.
fn joined(mut prisms: Vec<Prism>) -> Vec<Prism> {
    prisms.sort_by(|a, b| a.bottom.total_cmp(&b.bottom));
    let mut out: Vec<Prism> = Vec::new();
    for p in prisms {
        match out.last_mut() {
            Some(last) if p.bottom - last.top <= SAME_HEIGHT && last.region == p.region => {
                last.top = p.top;
            }
            _ => out.push(p),
        }
    }
    out
}

/// Everything about a solid but its body.
#[derive(Clone)]
struct Label {
    part: Part,
    role: Role,
    net: Option<NetId>,
    layer: Option<Layer>,
    origins: Vec<Origin>,
    /// `None` when it is the height of the body.
    thickness: Option<f64>,
    source: ValueSource,
}

struct Collector<'a> {
    board: &'a Board,
    options: AnalysisOptions,
    /// The area of the whole board, before it is divided among its stack regions.
    area: Region,
    region: Option<usize>,
    solids: Vec<Solid>,
    findings: Vec<Finding>,
    /// Holes with a fill or plug of unknown material.
    unknown_fills: BTreeSet<HoleRef>,
}

impl Collector<'_> {
    fn push(&mut self, label: &Label, prisms: Vec<Prism>) {
        for Prism {
            bottom,
            top,
            region,
        } in joined(prisms)
        {
            self.solids.extend(region.into_iter().map(|rings| Solid {
                id: SolidId {
                    region: self.region,
                    part: label.part,
                    piece: 0,
                },
                role: label.role,
                net: label.net,
                layer: label.layer,
                origins: label.origins.clone(),
                thickness: label.thickness.unwrap_or(top - bottom),
                thickness_source: label.source,
                bottom,
                top,
                rings,
            }));
        }
    }

    fn note(&mut self, finding: Finding) {
        if !self.findings.contains(&finding) {
            self.findings.push(finding);
        }
    }

    fn assume(&mut self, what: Thickness, value: f64) {
        self.note(Finding::AssumedThickness { what, value });
    }

    fn net_of(&self, hole: HoleRef) -> Option<NetId> {
        match hole {
            HoleRef::Pad(i) => self.board.pads.get(i)?.net,
            HoleRef::Via(i) => self.board.vias.get(i)?.net,
            HoleRef::Hole(_) => None,
        }
    }

    /// Builds one section: its slabs side by side, then the bodies that cross them. `None` when it was
    /// stopped.
    fn section(
        &mut self,
        b: &Builder<'_>,
        section: &Section<'_>,
        bands: &[Band],
        watch: &Watch<'_>,
    ) -> Option<()> {
        self.region = section.index;
        let (slabs, findings) = slabs(self.board, section, self.options.foil);
        for finding in findings {
            self.note(finding);
        }
        let bores = b.drills(&section.stack);
        let shafts = shafts(&bores, section, &slabs);
        let strips: Vec<Strip<'_>> = bands
            .iter()
            .filter_map(|band| {
                let whole = is_through(band.span);
                let slabs = slab_range(band.span, &section.stack, &slabs, whole)?;
                Some(Strip { band, slabs })
            })
            .collect();
        let layouts = run_jobs(slabs.len(), |i| {
            watch.try_step(|| layout(&b.fork(), section, i, &slabs, &shafts, &strips, watch))
        });
        let layouts: Vec<Layout> = layouts.into_iter().collect::<Option<_>>()?;
        let mut walls: Vec<Vec<Prism>> = shafts.iter().map(|_| Vec::new()).collect();
        let mut plating: Vec<Vec<Prism>> = strips.iter().map(|_| Vec::new()).collect();
        for (slab, layout) in slabs.iter().zip(layouts) {
            let prism = |region| Prism {
                bottom: slab.bottom,
                top: slab.top,
                region,
            };
            for (i, region) in layout.walls {
                walls[i].push(prism(region));
            }
            for (i, region) in layout.strips {
                plating[i].push(prism(region));
            }
            let layer = slab.foil.map(|f| section.stack[f].layer);
            let row = slab.row.map(Origin::StackRow);
            let label = Label {
                part: match layer {
                    Some(layer) => Part::Resin { layer },
                    None => Part::Dielectric {
                        below: slab.place.0,
                        row: slab.place.1,
                    },
                },
                role: Role::Dielectric,
                net: None,
                layer,
                origins: row.into_iter().collect(),
                thickness: None,
                source: slab.source,
            };
            if let Some(layer) = layer.filter(|_| !layout.rest.is_empty()) {
                self.note(Finding::ResinInGaps { layer });
            }
            self.push(&label, vec![prism(layout.rest)]);
            let Some(layer) = layer else { continue };
            for (nets, area) in layout.overlaps {
                self.note(Finding::NetsOverlap { layer, nets, area });
            }
            for (net, region, origins) in layout.foils {
                if net.is_none() && !region.is_empty() {
                    let solids = region.len();
                    self.note(Finding::CopperWithoutNet { layer, solids });
                }
                for (shape, mut origins) in region.into_iter().zip(origins) {
                    origins.extend(row);
                    let label = Label {
                        part: Part::Foil { layer, net },
                        role: Role::Foil,
                        net,
                        origins,
                        ..label.clone()
                    };
                    self.push(&label, vec![prism(vec![shape])]);
                }
            }
        }
        for (strip, prisms) in strips.iter().zip(plating) {
            self.plated_edge(strip.band, prisms);
        }
        for (i, prisms) in walls.into_iter().enumerate() {
            self.hole_wall(&shafts[i], prisms);
            self.closed_hole(&shafts, i, section, &slabs);
        }
        Some(())
    }

    fn plated_edge(&mut self, band: &Band, prisms: Vec<Prism>) {
        if prisms.is_empty() {
            return;
        }
        if band.is_assumed {
            self.assume(Thickness::Edge { edge: band.edge }, band.thickness);
        }
        if band.net.is_none() {
            self.note(Finding::EdgeWithoutNet { edge: band.edge });
        }
        let label = Label {
            part: Part::Edge { edge: band.edge },
            role: Role::EdgePlating,
            net: band.net,
            layer: None,
            origins: vec![Origin::PlatedEdge(band.edge)],
            thickness: Some(band.thickness),
            source: if band.is_assumed {
                ValueSource::Estimate
            } else {
                ValueSource::File
            },
        };
        self.push(&label, prisms);
    }

    fn hole_wall(&mut self, shaft: &Shaft<'_>, prisms: Vec<Prism>) {
        if prisms.is_empty() {
            return;
        }
        let hole = shaft.bore.hole;
        // Cut open: a part of the hole itself is off the board.
        let is_castellated = shaft.is_at_edge && {
            let disc = ring_region(&shaft.bore.ring);
            region_area(&less(&disc, &self.area)) > LEAST_PIECE
        };
        if is_castellated {
            self.note(Finding::Castellated { hole });
        }
        let given = self.board.plating.hole_wall.filter(|t| *t > 0);
        let thickness = given.map_or(self.options.hole_wall, |t| t as f64 / 1e6);
        if given.is_none() {
            self.assume(Thickness::HoleWall, thickness);
        }
        let label = Label {
            part: Part::HoleWall { hole },
            role: Role::HoleWall { is_castellated },
            net: self.net_of(hole),
            layer: None,
            origins: vec![hole.into()],
            thickness: Some(thickness),
            source: given.map_or(ValueSource::Estimate, |_| ValueSource::File),
        };
        self.push(&label, prisms);
    }

    /// What fills, plugs and caps a hole. It lies inside the finished hole, flush with the outer
    /// faces of the copper at its ends.
    fn closed_hole(
        &mut self,
        shafts: &[Shaft<'_>],
        at: usize,
        section: &Section<'_>,
        slabs: &[Slab],
    ) {
        let shaft = &shafts[at];
        let protection = shaft.bore.protection;
        let is_plugged = !protection.filled && protection.plugged != [false; 2];
        if !(protection.filled || protection.capped || is_plugged) {
            return;
        }
        let hole = shaft.bore.hole;
        // The end of an unplated hole is that of its cut.
        let (first, last) = shaft.plated.unwrap_or(shaft.cut);
        let (top, bottom) = (slabs[first].top, slabs[last].bottom);
        let sections = closures(shafts, at, (first, last), &section.area);
        let body = |(low, high): (f64, f64)| -> Vec<Prism> {
            let slabs = slabs[first..=last].iter().zip(&sections);
            let part = slabs.map(|(slab, region)| Prism {
                bottom: slab.bottom.max(low),
                top: slab.top.min(high),
                region: region.clone(),
            });
            part.filter(|p| p.bottom < p.top).collect()
        };
        let ends = [first, last].map(|s| slabs[s].foil.map(|f| section.stack[f].layer));
        let label = Label {
            part: Part::Fill { hole },
            role: Role::Fill {
                material: self.board.plating.fill,
            },
            net: None,
            layer: None,
            origins: vec![hole.into()],
            thickness: None,
            source: ValueSource::File,
        };
        let mut open = (bottom, top);
        if protection.capped {
            let given = self.board.plating.cap.filter(|t| *t > 0);
            let wanted = given.map_or(self.options.cap, |t| t as f64 / 1e6);
            if given.is_none() {
                self.assume(Thickness::Cap, wanted);
            }
            // Two caps leave room for the fill in the thinnest board.
            let cap = wanted.min((top - bottom) / 4.0);
            let is_thinned = cap < wanted;
            if is_thinned {
                let thickness = cap;
                self.note(Finding::CapThinned { hole, thickness });
            }
            if !protection.filled {
                self.note(Finding::CapWithoutFill { hole });
            }
            open = (bottom + cap, top - cap);
            for (side, layer, depths) in [
                (Side::Top, ends[0], (open.1, top)),
                (Side::Bottom, ends[1], (bottom, open.0)),
            ] {
                let label = Label {
                    part: Part::Cap { hole, side },
                    role: Role::Cap,
                    net: self.net_of(hole),
                    layer,
                    thickness: Some(cap),
                    source: if is_thinned || given.is_none() {
                        ValueSource::Estimate
                    } else {
                        ValueSource::File
                    },
                    ..label.clone()
                };
                self.push(&label, body(depths));
            }
        }
        if protection.filled {
            self.push(&label, body(open));
        }
        if is_plugged {
            // As deep as the scene draws them (PV-SCN-3.13).
            let deep = (open.1 - open.0) / 3.0;
            let ends = [(open.1 - deep, open.1), (open.0, open.0 + deep)];
            for (side, ends) in [Side::Top, Side::Bottom].into_iter().zip(ends) {
                if protection.plugged[side as usize] {
                    let label = Label {
                        part: Part::Plug { hole, side },
                        source: ValueSource::Estimate,
                        ..label.clone()
                    };
                    self.push(&label, body(ends));
                }
            }
            self.note(Finding::PlugDepth { hole });
        }
        if self.board.plating.fill.is_none() && (protection.filled || is_plugged) {
            self.unknown_fills.insert(hole);
        }
    }

    /// What the board leaves out or contradicts, whatever its section.
    fn check_board(&mut self) {
        let board = self.board;
        let tolerance = self.options.tolerance * 1e6;
        let is_board = |outline: &Contour| encloses(outline, tolerance);
        if !board.outlines.iter().any(is_board) {
            self.note(Finding::NoOutline);
        }
        for (outline, contour) in board.outlines.iter().enumerate() {
            if !is_board(contour) {
                self.note(Finding::OutlineWithoutArea { outline });
            }
        }
        for (i, region) in board.stack_regions.iter().enumerate() {
            if !is_built(region) {
                self.note(Finding::RegionNotBuilt { region: i });
            }
        }
        let layers = board.copper_layers();
        let is_known = |span: LayerSpan| {
            is_through(span)
                || (span.from != span.to
                    && layers.contains(&span.from)
                    && layers.contains(&span.to))
        };
        for (i, via) in board.vias.iter().enumerate() {
            if via.drill <= 0 {
                self.note(Finding::ViaWithoutDrill { via: i });
            } else if !is_known(via.span) {
                self.note(Finding::ViaSpan { via: i });
            }
        }
        for (i, hole) in board.holes.iter().enumerate() {
            if hole.span.is_some_and(|span| !is_known(span)) {
                self.note(Finding::HoleSpan { hole: i });
            }
        }
        for (i, track) in board.tracks.iter().enumerate() {
            if track.layer.is_copper() && track.width <= 0 {
                self.note(Finding::NoWidth {
                    origin: Origin::Track(i),
                });
            }
        }
        for (i, g) in board.graphics.iter().enumerate() {
            let is_open = matches!(
                g.shape,
                Shape::Line { .. }
                    | Shape::Arc { .. }
                    | Shape::Polyline { .. }
                    | Shape::Bezier { .. }
            );
            let is_line = g.stroke.width == 0 && (is_open || !g.filled);
            if g.layer.is_copper() && g.keepout.is_none() && is_line {
                self.note(Finding::NoWidth {
                    origin: Origin::Graphic(i),
                });
            }
        }
        for (i, zone) in board.zones.iter().enumerate() {
            let is_poured = zone.keepout.is_none() && zone.layer.is_copper();
            let is_plane = ecad_draw::board::is_negative_plane(board, zone.layer);
            if is_poured && !is_plane && zone.fill.is_empty() {
                self.note(Finding::ZoneWithoutFill { zone: i });
            }
        }
    }

    /// Sorts the solids and counts the pieces of each part.
    fn number(&mut self, axis: [Xy; 2]) {
        // The first object of a piece does not depend on where the board is or how it is turned.
        let own = |s: &Solid| {
            let first = s.origins.iter().find(|o| !matches!(o, Origin::StackRow(_)));
            (s.id, first.is_none(), first.copied())
        };
        let mut placed: Vec<_> = (self.solids.drain(..))
            .map(|s| (Place::of(&s, axis), s))
            .collect();
        placed.sort_by_key(|(_, s)| own(s));
        for alike in placed.chunk_by_mut(|(_, a), (_, b)| own(a) == own(b)) {
            arrange(alike, 0);
        }
        for (_, mut solid) in placed {
            if let Some(last) = self.solids.last()
                && (last.id.region, last.id.part) == (solid.id.region, solid.id.part)
            {
                solid.id.piece = last.id.piece + 1;
            }
            self.solids.push(solid);
        }
    }
}

/// What orders the pieces of one object. All of it turns with the board.
struct Place {
    /// The largest first, then the highest, then along the first edge of the board and away
    /// from it.
    keys: [f64; 4],
    /// How far two keys may be apart and still count as one.
    slack: [f64; 4],
}

impl Place {
    fn of(solid: &Solid, [from, to]: [Xy; 2]) -> Self {
        let (mut area, mut around, mut sum) = (0.0, 0.0, [0.0; 2]);
        for [a, b] in solid.rings.iter().flat_map(|ring| segments(ring)) {
            let [a, b] = [a, b].map(|p| [p[0] - from[0], p[1] - from[1]]);
            let twice = a[0] * b[1] - b[0] * a[1];
            area += twice / 2.0;
            around += (b[0] - a[0]).hypot(b[1] - a[1]);
            sum = [0, 1].map(|k| sum[k] + (a[k] + b[k]) * twice / 6.0);
        }
        let [x, y] = sum.map(|v| v / area);
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let len = dx.hypot(dy);
        let height = solid.height();
        Self {
            keys: [
                -area * height,
                -solid.top,
                (x * dx + y * dy) / len,
                (y * dx - x * dy) / len,
            ],
            slack: [
                around * SAME_LINE * height,
                SAME_HEIGHT,
                SAME_LINE,
                SAME_LINE,
            ],
        }
    }
}

/// Sorts by a key, and those that have the same but for rounding by the next one.
fn arrange(pieces: &mut [(Place, Solid)], key: usize) {
    if key == 4 || pieces.len() < 2 {
        return;
    }
    pieces.sort_by(|(a, _), (b, _)| a.keys[key].total_cmp(&b.keys[key]));
    let same = |(a, _): &(Place, Solid), (b, _): &(Place, Solid)| {
        b.keys[key] - a.keys[key] <= a.slack[key]
    };
    for run in pieces.chunk_by_mut(same) {
        arrange(run, key + 1);
    }
}

/// The revision of the bytes that say what the solids are.
pub(super) fn revision(solids: &[Solid]) -> Revision {
    let number = |v: f64| v.to_bits().to_le_bytes();
    Revision::over(solids.iter().flat_map(|solid| {
        let ends = [solid.bottom, solid.top].into_iter().flat_map(number);
        let rings = solid.rings.iter().flat_map(move |ring| {
            let count = (ring.len() as u64).to_le_bytes();
            (count.into_iter()).chain(ring.iter().flatten().copied().flat_map(number))
        });
        let id = solid.id.to_string().into_bytes();
        id.into_iter().chain(ends).chain(rings)
    }))
}

/// The bodies of a board, sorted by id, and what was found on the way.
pub(super) struct Bodies {
    pub solids: Vec<Solid>,
    findings: Vec<Finding>,
    origin: Point,
    thickness: f64,
}

/// A builder that keeps true dimensions.
pub(crate) fn builder<'a>(
    board: &'a Board,
    scene: &'a SceneOptions,
    options: &AnalysisOptions,
) -> Builder<'a> {
    let mut b = Builder::new(board, scene, None);
    b.for_analysis = true;
    b.board_levels = Levels::board(board, options.foil);
    b.levels = b.board_levels;
    let wall = (board.plating.hole_wall.filter(|t| *t > 0))
        .unwrap_or_else(|| (options.hole_wall * 1e6).round() as i64);
    b.plating = Plate {
        hole_wall: Some(wall),
        edge: options.edge,
    };
    b
}

/// Cuts a board into its bodies, with all of its holes or only those of `drilled`. `None` when it was stopped.
pub(super) fn bodies(
    board: &Board,
    options: &AnalysisOptions,
    drilled: Option<&BTreeSet<HoleRef>>,
    watch: &Watch<'_>,
) -> Option<Bodies> {
    let default = AnalysisOptions::default();
    let options = AnalysisOptions {
        tolerance: positive(options.tolerance, default.tolerance),
        foil: positive(options.foil, default.foil),
        hole_wall: positive(options.hole_wall, default.hole_wall),
        cap: positive(options.cap, default.cap),
        edge: positive(options.edge, default.edge),
    };
    let scene = SceneOptions {
        tolerance: options.tolerance,
        ..SceneOptions::default()
    };
    let mut b = builder(board, &scene, &options);
    b.drilled = drilled;
    let whole = b.board_area();
    let mut collector = Collector {
        board,
        options,
        area: whole.clone(),
        region: None,
        solids: Vec::new(),
        findings: Vec::new(),
        unknown_fills: BTreeSet::new(),
    };
    collector.check_board();
    let (bands, problems) = b.bands(&whole);
    for (edge, problem) in problems {
        collector.note(Finding::PlatedEdge { edge, problem });
    }
    let sections = b.sections(whole);
    let layers = |section| slabs(board, section, options.foil).0.len();
    watch.expect(sections.iter().map(layers).sum());
    for section in sections {
        b.enter(&section);
        collector.section(&b, &section, &bands, watch)?;
    }
    let holes = collector.unknown_fills.len();
    if holes > 0 {
        collector.note(Finding::FillMaterial { holes });
    }
    let outline = board.outlines.first().map(|c| b.ring(c));
    let mut corners = outline.iter().flatten().copied();
    let first = corners.next().unwrap_or([0.0; 2]);
    let second = corners.find(|p| (p[0] - first[0]).hypot(p[1] - first[1]) > SAME_LINE);
    collector.number([first, second.unwrap_or([first[0] + 1.0, first[1]])]);
    Some(Bodies {
        solids: collector.solids,
        findings: collector.findings,
        origin: b.scene.origin,
        thickness: b.scene.thickness,
    })
}

/// `None` when it was stopped.
pub(super) fn analyse(
    board: &Board,
    options: &AnalysisOptions,
    watch: &Watch<'_>,
) -> Option<Analysis> {
    let Bodies {
        solids,
        mut findings,
        origin,
        thickness,
    } = bodies(board, options, None, watch)?;
    let contacts = contacts(&solids, watch)?;
    let conductors = conductors(&solids, &contacts);
    for conductor in conductors.iter().filter(|c| c.nets.len() > 1) {
        let nets = conductor.nets.clone();
        findings.push(Finding::NetsJoined { nets });
    }
    findings.push(Finding::CoatingsNotBuilt);
    findings.sort_by_key(|f| std::cmp::Reverse::<Severity>(f.severity()));
    Some(Analysis {
        origin,
        thickness,
        revision: revision(&solids),
        solids,
        contacts,
        conductors,
        findings,
    })
}
