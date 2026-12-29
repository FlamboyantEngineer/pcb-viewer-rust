//! The connected pieces of copper on each layer, and which holes, lands and nets each has.

use std::collections::BTreeMap;

use super::area::{Region, Xy};
use super::edges::Edges;
use super::measure::{Measurements, millimetres, outer_layer};
use crate::board::NetId;
use crate::fabrication::Evidence;
use crate::layer::{Layer, Side};
use crate::length::Sets;

/// Copper this near to the wall of a hole touches it, millimetres. Both are rounded to less.
const TOUCH: f64 = 1e-3;

/// The pieces of one layer. Lists of pieces are in the order of `regions`, and a tag of `edges` is a place in it.
pub(super) struct LayerPieces {
    pub regions: Vec<Region>,
    pub edges: Edges,
    /// The known nets of the copper in each piece: several where a net tie or a short joins them.
    pub nets: Vec<Vec<NetId>>,
    /// Whether a piece has a land in it.
    pub has_land: Vec<bool>,
    /// What each piece is joined with by plated holes, over all layers: pieces of one number are one conductor. A hole
    /// of unknown plating counts as plated.
    pub conductors: Vec<usize>,
    /// The pieces that the wall of each hole touches, for the holes of [`Measurements::bores`].
    pub touched: Vec<Vec<usize>>,
}

/// Whether the wall of a hole conducts. `None` where the reader says that it does not know.
pub(super) fn is_plated(measured: &Measurements<'_>, bore: usize) -> Option<bool> {
    let bore = measured.bores.get(bore)?;
    let record = measured.hole_record(bore.owner);
    let is_known = record.is_none_or(|r| r.plating != Evidence::Unknown);
    is_known.then_some(bore.drill.plated)
}

impl LayerPieces {
    pub fn all(measured: &Measurements<'_>) -> BTreeMap<Layer, Self> {
        let layers = measured.copper_layers().into_iter();
        let mut all: BTreeMap<Layer, Self> = layers
            .filter_map(|layer| {
                Some((
                    layer,
                    Self::of(measured, layer, measured.copper_area(layer)?),
                ))
            })
            .collect();
        let count = all.values().map(|l| l.regions.len()).sum();
        let mut sets = Sets::new(count);
        for bore in 0..measured.bores.len() {
            if is_plated(measured, bore) == Some(false) {
                continue;
            }
            let mut first = None;
            let mut before = 0;
            for layer in all.values() {
                for piece in layer.touched.get(bore).into_iter().flatten() {
                    sets.join(*first.get_or_insert(before + piece), before + piece);
                }
                before += layer.regions.len();
            }
        }
        let mut before = 0;
        for layer in all.values_mut() {
            let count = layer.regions.len();
            layer.conductors = (before..before + count).map(|i| sets.find(i)).collect();
            before += count;
        }
        all
    }

    fn of(measured: &Measurements<'_>, layer: Layer, copper: &Region) -> Self {
        let regions: Vec<Region> = copper.pieces().collect();
        let edges = Edges::new(regions.iter().enumerate());
        let mut nets = vec![Vec::new(); regions.len()];
        for feature in measured.features(layer) {
            let Some(net) = feature.net else { continue };
            for piece in on_pieces(&edges, &feature.region) {
                let nets: &mut Vec<NetId> = &mut nets[piece];
                if let Err(place) = nets.binary_search(&net) {
                    nets.insert(place, net);
                }
            }
        }
        let mut has_land = vec![false; regions.len()];
        for land in measured.lands(layer) {
            for piece in on_pieces(&edges, &land.region) {
                has_land[piece] = true;
            }
        }
        for point in &measured.source.test_points {
            let sides = [Side::Top, Side::Bottom].into_iter();
            let is_reached = |s: Side| outer_layer(s) == layer && point.side.is_none_or(|p| p == s);
            if sides.into_iter().any(is_reached)
                && let Some(piece) = edges.around(millimetres(point.position))
            {
                has_land[piece] = true;
            }
        }
        let touched = measured.bores.iter().map(|bore| {
            if bore.span.contains(layer) {
                touching(&edges, &measured.hole(bore), millimetres(bore.center))
            } else {
                Vec::new()
            }
        });
        Self {
            touched: touched.collect(),
            conductors: Vec::new(),
            has_land,
            nets,
            edges,
            regions,
        }
    }

    /// Whether two pieces are known to belong to different nets.
    pub fn differ(&self, a: usize, b: usize) -> bool {
        are_apart(&self.nets[a], &self.nets[b]) == Some(true)
    }
}

/// The regions with those of some drilled holes filled that lie wholly in their copper.
pub(super) fn filled<'a>(
    regions: &[Region],
    holes: impl IntoIterator<Item = &'a Region>,
) -> Vec<Region> {
    let mut boxes: Vec<[f64; 4]> = holes.into_iter().map(Region::bounds).collect();
    boxes.sort_by(|a, b| a[0].total_cmp(&b[0]));
    // A hole in the copper with the box of a drilled one is the drilled one: copper drawn around it stands off.
    let is_drilled = |ring: &[Xy]| {
        let none = [f64::INFINITY; 2];
        let low = ring
            .iter()
            .fold(none, |b, p| [b[0].min(p[0]), b[1].min(p[1])]);
        let high = ring
            .iter()
            .fold(none.map(|v| -v), |b, p| [b[0].max(p[0]), b[1].max(p[1])]);
        let sides = [low[0], low[1], high[0], high[1]];
        let first = boxes.partition_point(|b| b[0] < low[0] - TOUCH);
        let near = boxes
            .iter()
            .skip(first)
            .take_while(|b| b[0] <= low[0] + TOUCH);
        near.into_iter()
            .any(|b| b.iter().zip(sides).all(|(a, b)| (a - b).abs() <= TOUCH))
    };
    regions.iter().map(|r| r.filled(is_drilled)).collect()
}

/// Whether two lists of nets have none in common. `None` where one of them is not known.
pub(super) fn are_apart(a: &[NetId], b: &[NetId]) -> Option<bool> {
    let is_known = !a.is_empty() && !b.is_empty();
    is_known.then(|| !a.iter().any(|net| b.contains(net)))
}

/// The pieces that some shapes are part of.
fn on_pieces(edges: &Edges, region: &Region) -> Vec<usize> {
    /// Places to look at in one shape. More tell the parts of one that a hole or the edge of the board cuts up.
    const PLACES: usize = 8;
    let mut found: Vec<usize> = Vec::new();
    for shape in region.pieces() {
        for place in shape.places_inside(PLACES) {
            found.extend(edges.around(place));
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// The pieces that touch the wall of a hole, or cover it as a cap does.
fn touching(edges: &Edges, hole: &Region, center: Xy) -> Vec<usize> {
    let mut found: Vec<usize> = edges.around(center).into_iter().collect();
    while let Some(gap) = edges.from_area(hole, TOUCH, |tag| !found.contains(&tag)) {
        found.push(gap.tag);
    }
    found
}
