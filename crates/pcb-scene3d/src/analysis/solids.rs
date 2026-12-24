//! Cuts the board into its bodies.
//!
//! A section of the board is a pile of slabs, each a copper layer or one dielectric. Within a
//! slab nothing changes along Z, so it is divided as a plane: holes come first, then the plating
//! on their walls, then the plating of edges, then copper, and the dielectric takes the rest.
//! What closes holes lies inside them and has depths of its own.

use std::collections::BTreeSet;

use ecad_model::board::{Board, NetId, ValueSource, text_bbox};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use super::contacts::{conductors, contacts, sweep};
use super::finding::{Finding, Severity, Thickness};
use super::{
    Analysis, AnalysisOptions, HoleRef, Origin, Part, Prism, Role, Solid, SolidId, region_area,
};
use crate::copper::Foil;
use crate::drills::{Bore, is_through};
use crate::edges::{Band, SAME_LINE, segments};
use crate::mesh::{Xy, contains};
use crate::regions::{Section, is_built, run_jobs};
use crate::surface::{Region, bounds, clipped, combine, overlaps, wind};
use crate::{Builder, Overlay, Plate, SceneOptions};

/// Most sides of a circle: the chord of a hole of 100 mm still stays within a micrometre.
const MOST_SIDES: usize = 720;

/// Smallest piece that is kept, mm²: a square of 0.1 µm.
const LEAST_PIECE: f64 = 1e-8;

/// Smallest area that two nets share and that is reported, mm².
const LEAST_OVERLAP: f64 = 1e-6;

/// How far inside an object its samples lie, mm.
const SAMPLE_DEPTH: f64 = 1e-4;

/// Whether a point is in an area.
pub(super) fn inside(region: &Region, p: Xy) -> bool {
    let holds = |shape: &Vec<Vec<Xy>>| shape.iter().filter(|r| contains(r, p)).count() % 2 == 1;
    region.iter().any(holds)
}

fn positive(value: f64, fallback: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

/// One layer of a section, from the top down.
struct Slab {
    bottom: f64,
    top: f64,
    /// The copper layer, by index in the section's stack. `None` for a dielectric.
    foil: Option<usize>,
    /// The copper layer above a dielectric, and which one it is of those under it.
    place: (Option<Layer>, u16),
    /// Its row in the stack-up or in the layers of the region.
    row: Option<usize>,
    source: ValueSource,
}

/// The slabs of a section and what had to be assumed for them.
fn slabs(board: &Board, section: &Section<'_>, foil: f64) -> (Vec<Slab>, Vec<Finding>) {
    let rows: &[StackEntry] = section.region.map_or(&board.stackup, |r| &r.layers);
    let row_of = |layer| {
        let is_foil =
            |r: &StackEntry| r.material == StackMaterial::Copper && r.layer == Some(layer);
        rows.iter().position(is_foil)
    };
    let mut findings = Vec::new();
    let mut foils: Vec<Slab> = Vec::new();
    for (i, f) in section.stack.iter().enumerate() {
        let row = row_of(f.layer);
        let given = row.map(|r| rows[r].thickness).filter(|t| *t > 0);
        let thickness = given.map_or(foil, |t| t as f64 / 1e6);
        if given.is_none() {
            let what = Thickness::Foil(f.layer);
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
                findings.push(Finding::LayersOverlap(f.layer));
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
                    what: Thickness::Dielectric(layer.unwrap_or(Layer::TOP_COPPER)),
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

fn within((first, last): (usize, usize), slab: usize) -> bool {
    (first..=last).contains(&slab)
}

/// The slabs between the outermost copper layers a span crosses. A hole with one copper layer
/// to cross goes through everything, as in the scene.
fn slab_range(
    span: LayerSpan,
    stack: &[Foil],
    slabs: &[Slab],
    whole: bool,
) -> Option<(usize, usize)> {
    let all = (0, slabs.len().checked_sub(1)?);
    let mut crossed = (slabs.iter().enumerate())
        .filter(|(_, s)| s.foil.is_some_and(|f| span.contains(stack[f].layer)))
        .map(|(i, _)| i);
    let first = crossed.next()?;
    match crossed.next_back() {
        Some(last) if !whole => Some((first, last)),
        _ => Some(all),
    }
}

fn shafts<'a>(bores: &'a [Bore], section: &Section<'_>, slabs: &[Slab]) -> Vec<Shaft<'a>> {
    let area_edges: Vec<[Xy; 2]> = (section.area.iter().flatten())
        .flat_map(|ring| segments(ring))
        .collect();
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
        let is_at_edge = area_edges
            .iter()
            .any(|e| crate::surface::bounds(&[e.to_vec()]).is_some_and(|b| overlaps(&b, &bounds)));
        // A hole outside the section, or in one of its cut-outs, is not drilled into it.
        if !is_at_edge && !inside(&section.area, bore.ring[0]) {
            continue;
        }
        out.push(Shaft {
            bore,
            outer,
            bounds,
            cut,
            plated,
            is_at_edge,
            near: Vec::new(),
        });
    }
    let boxes: Vec<_> = out.iter().map(|s| s.bounds).collect();
    sweep(&boxes, |i, j| {
        out[i].near.push(j);
        out[j].near.push(i);
    });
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

fn ring_region(ring: &[Xy]) -> Region {
    vec![vec![ring.to_vec()]]
}

fn less(a: &Region, b: &Region) -> Region {
    if a.is_empty() || b.is_empty() {
        return a.clone();
    }
    combine(a, b, OverlayRule::Difference)
}

/// The wall of a plated hole in a slab: the ring around the hole, cut by the edge of the board
/// and by other holes. Where two walls overlap, the first one stays.
fn wall(shafts: &[Shaft<'_>], at: usize, slab: usize, area: &Region) -> Region {
    let shaft = &shafts[at];
    let mut hole = shaft.bore.ring.clone();
    hole.reverse();
    let ring: Region = vec![vec![shaft.outer.clone(), hole]];
    let others: Vec<usize> = (shaft.near.iter().copied())
        .filter(|&i| within(shafts[i].cut, slab))
        .collect();
    if !shaft.is_at_edge && others.is_empty() {
        return ring;
    }
    let taken: Region = others
        .into_iter()
        .map(|i| {
            let other = &shafts[i];
            let is_first = i < at && other.plated.is_some_and(|p| within(p, slab));
            let ring = if is_first {
                other.outer
            } else {
                &other.bore.ring
            };
            vec![ring.clone()]
        })
        .collect();
    clipped(ring, area, &taken)
}

/// Copper objects on a layer with one net, or without, and the areas they cover.
fn objects(b: &Builder<'_>, foil: &Foil) -> Vec<(Origin, Region)> {
    let board = b.board;
    let layer = foil.layer;
    let mut out = Vec::new();
    for (i, zone) in board.zones.iter().enumerate() {
        if zone.layer != layer || zone.keepout.is_some() || !b.on_net(zone.net) {
            continue;
        }
        let area = if foil.negative_plane {
            let rings = ecad_draw::board::zone_area(zone).map(|c| b.ring(c));
            crate::surface::filled_area(rings.collect())
        } else {
            (zone.fill.iter())
                .flat_map(|p| b.polygon_region(p))
                .collect()
        };
        out.push((Origin::Zone(i), area));
    }
    if foil.negative_plane {
        // What is drawn on it is taken away from the plane, and it has no lands.
        return out;
    }
    for (i, track) in board.tracks.iter().enumerate() {
        if track.layer == layer && b.on_net(track.net) {
            let area = b.shape_polygons(&track.shape, false, track.width);
            out.push((Origin::Track(i), area));
        }
    }
    for (i, g) in board.graphics.iter().enumerate() {
        let is_drawn = g.filled || !g.stroke.is_none();
        if g.layer == layer && g.keepout.is_none() && !g.clear && is_drawn && b.on_net(g.net) {
            out.push((Origin::Graphic(i), b.graphic_polygons(g)));
        }
    }
    out.extend(lands(b, layer));
    out
}

/// The lands of pads and vias on a layer.
fn lands(b: &Builder<'_>, layer: Layer) -> Vec<(Origin, Region)> {
    let board = b.board;
    let pads = (board.pads.iter().enumerate())
        .filter(|(_, pad)| b.on_net(pad.net) && !b.off_board(&b.pad_bounds(pad)))
        .filter_map(|(i, pad)| Some((Origin::Pad(i), b.pad_land(pad, layer)?)));
    let vias = (board.vias.iter().enumerate())
        .filter(|(_, via)| b.on_net(via.net) && !b.off_board(&b.via_bounds(via)))
        .filter_map(|(i, via)| {
            let land = via.land_on(layer)?;
            Some((Origin::Via(i), ring_region(&b.via_disc(via, land))))
        });
    pads.chain(vias).collect()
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

/// For each island of copper, the objects that it is made of.
fn origins(b: &Builder<'_>, foil: &Foil, islands: &Region) -> Vec<Vec<Origin>> {
    let mut found: Vec<BTreeSet<Origin>> = vec![BTreeSet::new(); islands.len()];
    let boxes: Vec<_> = islands.iter().map(|shape| bounds(shape)).collect();
    let mut objects = objects(b, foil);
    for (origin, area) in &mut objects {
        wind(area);
        for shape in area.iter() {
            let Some(own) = bounds(shape) else { continue };
            let near: Vec<usize> = (0..islands.len())
                .filter(|&i| boxes[i].is_some_and(|b| overlaps(&b, &own)))
                .collect();
            let points = shape.first().map(|ring| samples(ring)).unwrap_or_default();
            for i in near {
                let island = std::slice::from_ref(&islands[i]).to_vec();
                if !found[i].contains(origin) && points.iter().any(|p| inside(&island, *p)) {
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
        for (origin, area) in &objects {
            let meets = area
                .iter()
                .filter_map(|s| bounds(s))
                .zip(boxes[i].iter().cycle());
            if meets.into_iter().any(|(a, b)| overlaps(&a, b))
                && region_area(&combine(area, &island, OverlayRule::Intersect)) > LEAST_PIECE
            {
                found[i].insert(*origin);
            }
        }
        if found[i].is_empty() && b.on_net(None) {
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

/// The nets with copper on a layer, copper without a net last.
fn nets_on(board: &Board, foil: &Foil) -> Vec<Option<NetId>> {
    let layer = foil.layer;
    let mut nets = BTreeSet::new();
    let zones = board.zones.iter().filter(|z| z.keepout.is_none());
    nets.extend(zones.filter(|z| z.layer == layer).map(|z| z.net));
    if foil.negative_plane {
        if nets.is_empty() {
            nets.insert(None);
        }
    } else {
        nets.extend(
            board
                .tracks
                .iter()
                .filter(|t| t.layer == layer)
                .map(|t| t.net),
        );
        let drawn = board
            .graphics
            .iter()
            .filter(|g| !g.clear && g.layer == layer);
        nets.extend(drawn.map(|g| g.net));
        let reaches = |span: Option<LayerSpan>| span.is_some_and(|s| s.contains(layer));
        nets.extend(
            board
                .pads
                .iter()
                .filter(|p| reaches(p.copper))
                .map(|p| p.net),
        );
        nets.extend(
            board
                .vias
                .iter()
                .filter(|v| reaches(Some(v.span)))
                .map(|v| v.net),
        );
        let mut texts = board.texts.iter();
        if texts.any(|t| t.layer == layer && t.text.visible) {
            nets.insert(None);
        }
    }
    let mut nets: Vec<_> = nets.into_iter().collect();
    nets.sort_by_key(|net| (net.is_none(), *net));
    nets
}

/// Takes the area that a net shares with an earlier one from it.
fn part_nets(foils: &mut [(Option<NetId>, Region)]) -> Vec<([NetId; 2], f64)> {
    // On one grid, area covered twice is what the two rules disagree about.
    let all: Region = foils.iter().flat_map(|(_, r)| r.clone()).collect();
    let covered = |rule| region_area(&all.overlay(&Region::new(), OverlayRule::Subject, rule));
    if covered(FillRule::NonZero) - covered(FillRule::EvenOdd) <= LEAST_OVERLAP {
        return Vec::new();
    }
    let boxes: Vec<(usize, [f64; 4])> = (foils.iter().enumerate())
        .flat_map(|(i, (_, region))| region.iter().filter_map(move |s| Some((i, bounds(s)?))))
        .collect();
    let mut pairs = BTreeSet::new();
    sweep(
        &boxes.iter().map(|(_, b)| *b).collect::<Vec<_>>(),
        |i, j| {
            let (a, b) = (boxes[i].0, boxes[j].0);
            if a != b {
                pairs.insert((a.max(b), a.min(b)));
            }
        },
    );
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

fn layout(
    b: &Builder<'_>,
    section: &Section<'_>,
    slab: usize,
    slabs: &[Slab],
    shafts: &[Shaft<'_>],
    strips: &[Strip<'_>],
) -> Layout {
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
            let mut region = wall(shafts, i, slab, area);
            region.retain(|shape| is_piece(shape));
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
        let taken_boxes: Vec<_> = taken.iter().map(|shape| bounds(shape)).collect();
        for net in nets_on(b.board, foil) {
            let mut own = b.fork();
            own.overlay = Some(Overlay::Conductor(net));
            let mut metal = if foil.negative_plane {
                own.negative_plane(foil.layer, area)
            } else {
                own.artwork(foil.layer)
            };
            if !foil.negative_plane {
                metal.extend(
                    lands(&own, foil.layer)
                        .into_iter()
                        .flat_map(|(_, land)| land),
                );
            }
            let metal = clipped(metal, area, &Region::new());
            let boxes: Vec<_> = metal.iter().filter_map(|shape| bounds(shape)).collect();
            let near: Region = (taken.iter().zip(&taken_boxes))
                .filter(|(_, t)| t.is_some_and(|t| boxes.iter().any(|b| overlaps(b, &t))))
                .map(|(shape, _)| shape.clone())
                .collect();
            let metal = less(&metal, &near);
            if !metal.is_empty() {
                copper.push((net, metal));
            }
        }
        shared = part_nets(&mut copper);
        for (net, mut metal) in copper {
            metal.retain(|shape| is_piece(shape));
            let mut own = b.fork();
            own.overlay = Some(Overlay::Conductor(net));
            let origins = origins(&own, foil, &metal);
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
    Layout {
        walls,
        strips: plated,
        foils,
        rest,
        overlaps: shared,
    }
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

/// Joins sections that go on unchanged, and gives the bodies: one for each shape when all depths
/// have the same, otherwise one for each shape at each depth. They touch where they are one.
fn bodies(mut prisms: Vec<Prism>) -> Vec<Vec<Prism>> {
    prisms.sort_by(|a, b| a.bottom.total_cmp(&b.bottom));
    let mut joined: Vec<Prism> = Vec::new();
    for p in prisms {
        match joined.last_mut() {
            Some(last) if last.top.total_cmp(&p.bottom).is_eq() && last.region == p.region => {
                last.top = p.top;
            }
            _ => joined.push(p),
        }
    }
    (joined.into_iter())
        .flat_map(|p| {
            let Prism {
                bottom,
                top,
                region,
            } = p;
            region.into_iter().map(move |shape| {
                vec![Prism {
                    bottom,
                    top,
                    region: vec![shape],
                }]
            })
        })
        .collect()
}

/// Everything about a solid but its body.
#[derive(Clone)]
struct Label {
    part: Part,
    role: Role,
    net: Option<NetId>,
    layer: Option<Layer>,
    origins: Vec<Origin>,
    thickness: f64,
    source: ValueSource,
}

struct Collector<'a> {
    board: &'a Board,
    options: AnalysisOptions,
    region: Option<usize>,
    solids: Vec<Solid>,
    findings: Vec<Finding>,
    /// Holes with a fill or plug of unknown material.
    unknown_fills: usize,
}

impl Collector<'_> {
    fn push(&mut self, label: &Label, prisms: Vec<Prism>) {
        for body in bodies(prisms) {
            self.solids.push(Solid {
                id: SolidId {
                    region: self.region,
                    part: label.part,
                    piece: 0,
                },
                role: label.role,
                net: label.net,
                layer: label.layer,
                origins: label.origins.clone(),
                thickness: label.thickness,
                thickness_source: label.source,
                prisms: body,
            });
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

    /// Builds one section: its slabs side by side, then the bodies that cross them.
    fn section(&mut self, b: &Builder<'_>, section: &Section<'_>, bands: &[Band]) {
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
            layout(&b.fork(), section, i, &slabs, &shafts, &strips)
        });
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
                    Some(layer) => Part::Resin(layer),
                    None => Part::Dielectric {
                        below: slab.place.0,
                        row: slab.place.1,
                    },
                },
                role: Role::Dielectric,
                net: None,
                layer,
                origins: row.into_iter().collect(),
                thickness: slab.top - slab.bottom,
                source: slab.source,
            };
            if let Some(layer) = layer.filter(|_| !layout.rest.is_empty()) {
                self.note(Finding::ResinInGaps(layer));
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
                        part: Part::Foil(layer, net),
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
            self.hole_wall(&shafts[i], &section.area, prisms);
            self.closed_hole(&shafts, i, section, &slabs);
        }
    }

    fn plated_edge(&mut self, band: &Band, prisms: Vec<Prism>) {
        if prisms.is_empty() {
            return;
        }
        if band.is_assumed {
            self.assume(Thickness::Edge(band.edge), band.thickness);
        }
        if band.net.is_none() {
            self.note(Finding::EdgeWithoutNet(band.edge));
        }
        let label = Label {
            part: Part::Edge(band.edge),
            role: Role::EdgePlating,
            net: band.net,
            layer: None,
            origins: vec![Origin::PlatedEdge(band.edge)],
            thickness: band.thickness,
            source: if band.is_assumed {
                ValueSource::Estimate
            } else {
                ValueSource::File
            },
        };
        self.push(&label, prisms);
    }

    fn hole_wall(&mut self, shaft: &Shaft<'_>, area: &Region, prisms: Vec<Prism>) {
        if prisms.is_empty() {
            return;
        }
        let hole = shaft.bore.hole;
        // Cut open: a part of the hole itself is off the board.
        let is_castellated = shaft.is_at_edge && {
            let disc = ring_region(&shaft.bore.ring);
            region_area(&less(&disc, area)) > LEAST_PIECE
        };
        if is_castellated {
            self.note(Finding::Castellated(hole));
        }
        let given = self.board.plating.hole_wall.filter(|t| *t > 0);
        let thickness = given.map_or(self.options.hole_wall, |t| t as f64 / 1e6);
        if given.is_none() {
            self.assume(Thickness::HoleWall, thickness);
        }
        let label = Label {
            part: Part::HoleWall(hole),
            role: Role::HoleWall { is_castellated },
            net: self.net_of(hole),
            layer: None,
            origins: vec![hole.into()],
            thickness,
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
        let others: Region = (shaft.near.iter())
            .filter(|&&i| i < at)
            .map(|&i| vec![shafts[i].bore.ring.clone()])
            .collect();
        let disc = ring_region(&shaft.bore.ring);
        let region = if shaft.is_at_edge || !others.is_empty() {
            clipped(disc, &section.area, &others)
        } else {
            disc
        };
        let ends = [first, last].map(|s| slabs[s].foil.map(|f| section.stack[f].layer));
        let label = Label {
            part: Part::Fill(hole),
            role: Role::Fill(self.board.plating.fill),
            net: None,
            layer: None,
            origins: vec![hole.into()],
            thickness: 0.0,
            source: ValueSource::File,
        };
        let mut open = (bottom, top);
        if protection.capped {
            let given = self.board.plating.cap.filter(|t| *t > 0);
            let wanted = given.map_or(self.options.cap, |t| t as f64 / 1e6);
            // Two caps leave room for the fill in the thinnest board.
            let cap = wanted.min((top - bottom) / 4.0);
            if given.is_none() {
                self.assume(Thickness::Cap, cap);
            }
            if !protection.filled {
                self.note(Finding::CapWithoutFill(hole));
            }
            open = (bottom + cap, top - cap);
            for (side, layer, (bottom, top)) in [
                (Side::Top, ends[0], (open.1, top)),
                (Side::Bottom, ends[1], (bottom, open.0)),
            ] {
                let label = Label {
                    part: Part::Cap(hole, side),
                    role: Role::Cap,
                    net: self.net_of(hole),
                    layer,
                    thickness: cap,
                    source: given.map_or(ValueSource::Estimate, |_| ValueSource::File),
                    ..label.clone()
                };
                let region = region.clone();
                self.push(
                    &label,
                    vec![Prism {
                        bottom,
                        top,
                        region,
                    }],
                );
            }
        }
        let depth = open.1 - open.0;
        let mut add = |part, (bottom, top): (f64, f64), source| {
            let label = Label {
                part,
                thickness: top - bottom,
                source,
                ..label.clone()
            };
            let region = region.clone();
            self.push(
                &label,
                vec![Prism {
                    bottom,
                    top,
                    region,
                }],
            );
        };
        if protection.filled {
            add(Part::Fill(hole), open, ValueSource::File);
        }
        if is_plugged {
            // As deep as the scene draws them (PV-SCN-3.13).
            let deep = depth / 3.0;
            let ends = [(open.1 - deep, open.1), (open.0, open.0 + deep)];
            for (side, ends) in [Side::Top, Side::Bottom].into_iter().zip(ends) {
                if protection.plugged[side as usize] {
                    add(Part::Plug(hole, side), ends, ValueSource::Estimate);
                }
            }
            self.note(Finding::PlugDepth(hole));
        }
        if self.board.plating.fill.is_none() && (protection.filled || is_plugged) {
            self.unknown_fills += 1;
        }
    }

    /// What the board leaves out or contradicts, whatever its section.
    fn check_board(&mut self) {
        let board = self.board;
        if board
            .outlines
            .iter()
            .all(ecad_model::geometry::Contour::is_empty)
        {
            self.note(Finding::NoOutline);
        }
        for (i, region) in board.stack_regions.iter().enumerate() {
            if !is_built(region) {
                self.note(Finding::RegionNotBuilt(i));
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
                self.note(Finding::ViaWithoutDrill(i));
            } else if !is_known(via.span) {
                self.note(Finding::ViaSpan(i));
            }
        }
        for (i, hole) in board.holes.iter().enumerate() {
            if hole.span.is_some_and(|span| !is_known(span)) {
                self.note(Finding::HoleSpan(i));
            }
        }
        for (i, zone) in board.zones.iter().enumerate() {
            let is_poured = zone.keepout.is_none() && zone.layer.is_copper();
            let is_plane = ecad_draw::board::is_negative_plane(board, zone.layer);
            if is_poured && !is_plane && zone.fill.is_empty() {
                self.note(Finding::ZoneWithoutFill(i));
            }
        }
    }

    /// Sorts the solids and counts the pieces of each part.
    fn number(&mut self) {
        let lowest = |s: &Solid| {
            let points = s
                .prisms
                .iter()
                .flat_map(|p| p.region.iter().flatten().flatten());
            points.fold([f64::INFINITY; 2], |a, p| if *p < a { *p } else { a })
        };
        // The first object of a piece does not depend on where the board is or how it is turned.
        let mut keyed: Vec<_> = (self.solids.drain(..))
            .map(|s| {
                let size = (s.volume() * 1e9).round() as i64;
                let own = s.origins.iter().find(|o| !matches!(o, Origin::StackRow(_)));
                let depth = s.depths().1;
                let key = (s.id, own.is_none(), own.copied(), std::cmp::Reverse(size));
                (key, depth, lowest(&s), s)
            })
            .collect();
        keyed.sort_by(|a, b| {
            (a.0.cmp(&b.0))
                .then(b.1.total_cmp(&a.1))
                .then(a.2[0].total_cmp(&b.2[0]))
                .then(a.2[1].total_cmp(&b.2[1]))
        });
        for (.., solid) in keyed {
            let mut solid = solid;
            if let Some(last) = self.solids.last()
                && (last.id.region, last.id.part) == (solid.id.region, solid.id.part)
            {
                solid.id.piece = last.id.piece + 1;
            }
            self.solids.push(solid);
        }
    }
}

/// FNV-1a over what the solids are, the same on every machine.
fn revision(solids: &[Solid]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for solid in solids {
        add(solid.id.to_string().as_bytes());
        for prism in &solid.prisms {
            add(&prism.bottom.to_bits().to_le_bytes());
            add(&prism.top.to_bits().to_le_bytes());
            for ring in prism.region.iter().flatten() {
                add(&(ring.len() as u64).to_le_bytes());
                for v in ring.iter().flatten() {
                    add(&v.to_bits().to_le_bytes());
                }
            }
        }
    }
    hash
}

pub(super) fn analyse(board: &Board, options: &AnalysisOptions) -> Analysis {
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
    let mut b = Builder::new(board, &scene, None);
    b.most_sides = MOST_SIDES;
    let wall = (board.plating.hole_wall.filter(|t| *t > 0))
        .unwrap_or_else(|| (options.hole_wall * 1e6).round() as i64);
    b.plating = Plate {
        hole_wall: Some(wall),
        edge: options.edge,
    };
    let mut collector = Collector {
        board,
        options,
        region: None,
        solids: Vec::new(),
        findings: Vec::new(),
        unknown_fills: 0,
    };
    collector.check_board();
    let whole = b.board_area();
    let (bands, problems) = b.bands(&whole);
    for (edge, problem) in problems {
        collector.note(Finding::PlatedEdge { edge, problem });
    }
    for section in b.sections(whole) {
        b.enter(&section);
        collector.section(&b, &section, &bands);
    }
    if collector.unknown_fills > 0 {
        let holes = collector.unknown_fills;
        collector.note(Finding::FillMaterial { holes });
    }
    collector.number();
    let Collector {
        solids,
        mut findings,
        ..
    } = collector;
    let contacts = contacts(&solids);
    let conductors = conductors(&solids, &contacts);
    for conductor in conductors.iter().filter(|c| c.nets.len() > 1) {
        let nets = conductor.nets.clone();
        findings.push(Finding::NetsJoined { nets });
    }
    findings.push(Finding::CoatingsNotBuilt);
    findings.sort_by_key(|f| std::cmp::Reverse::<Severity>(f.severity()));
    Analysis {
        origin: b.scene.origin,
        thickness: b.scene.thickness,
        revision: revision(&solids),
        solids,
        contacts,
        conductors,
        findings,
    }
}
