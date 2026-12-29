//! The connected pieces of copper on each layer, and which lands and nets each has.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::area::{Region, Xy, millimetres};
use super::boxes::bounds_of;
use super::edges::Edges;
use super::measure::{Measurements, outer_layer};
use crate::board::NetId;
use crate::jobs;
use crate::layer::{Layer, Side};

/// Boxes this near to each other are one, millimetres. Both are rounded to less.
const TOUCH: f64 = 1e-3;

/// The finished copper of one layer in connected pieces.
pub(super) struct Split {
    pub regions: Vec<Region>,
    /// Their edges. A tag is a place in `regions`.
    pub edges: Edges,
}

impl Split {
    pub fn of(copper: &Region) -> Self {
        let regions: Vec<Region> = copper.pieces().collect();
        Self {
            edges: Edges::new(regions.iter().enumerate()),
            regions,
        }
    }
}

/// What is known of the pieces of one layer. Lists of pieces are in the order of those of `copper`.
pub(super) struct LayerPieces {
    pub copper: Arc<Split>,
    /// The known nets of the copper in each piece: several where a net tie or a short joins them.
    pub nets: Vec<Vec<NetId>>,
    /// Whether a piece has a land in it.
    pub has_land: Vec<bool>,
    /// The number of the first piece in [`Fabric`](super::fabric::Fabric), which has them in the same order.
    pub first: usize,
}

impl LayerPieces {
    pub fn all(measured: &Measurements<'_>) -> BTreeMap<Layer, Self> {
        let layers = measured.copper_layers();
        let own = |i: usize| Some((layers[i], Self::of(measured, layers[i])?));
        jobs::run(layers.len(), own).into_iter().flatten().collect()
    }

    fn of(measured: &Measurements<'_>, layer: Layer) -> Option<Self> {
        let copper = Arc::clone(measured.split(layer)?);
        let first = measured.fabric().first(layer)?;
        let edges = &copper.edges;
        let mut nets = vec![Vec::new(); copper.regions.len()];
        for feature in measured.features(layer) {
            let Some(net) = feature.net else { continue };
            for piece in on_pieces(edges, &feature.region) {
                let nets: &mut Vec<NetId> = &mut nets[piece];
                if let Err(place) = nets.binary_search(&net) {
                    nets.insert(place, net);
                }
            }
        }
        let mut has_land = vec![false; copper.regions.len()];
        for land in measured.lands(layer) {
            for piece in on_pieces(edges, &land.region) {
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
        Some(Self {
            copper,
            nets,
            has_land,
            first,
        })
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
        let sides = bounds_of(ring.iter().copied());
        let first = boxes.partition_point(|b| b[0] < sides[0] - TOUCH);
        let near = boxes
            .iter()
            .skip(first)
            .take_while(|b| b[0] <= sides[0] + TOUCH);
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
