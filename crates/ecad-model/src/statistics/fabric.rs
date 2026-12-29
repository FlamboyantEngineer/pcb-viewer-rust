//! Which copper of a finished board hangs together: connected pieces on each layer, joined by plated holes and edges.
//!
//! [`crate::ratsnest`] does this by net from the objects of a design. Here only the copper counts, so that it holds for
//! artwork without nets too.

use std::collections::{BTreeMap, BTreeSet};

use super::Measurements;
use super::area::{Region, Xy};
use super::edges::Edges;
use super::holes::Bore;
use super::measure::millimetres;
use crate::board::NetId;
use crate::fabrication::HoleFunction;
use crate::geometry::Point;
use crate::layer::{Layer, LayerSpan};
use crate::length::Sets;
use crate::{Owner, statistics::solids};

/// Copper this near to a wall or a land touches it, millimetres. It is above what rounding does to a corner.
const TOUCH: f64 = 1e-3;

/// The connected copper of one layer.
struct Sheet {
    layer: Layer,
    pieces: Vec<Region>,
    edges: Edges,
    /// The number of its first piece among those of all layers.
    first: usize,
}

impl Sheet {
    fn new(layer: Layer, copper: &Region, first: usize) -> Self {
        let pieces: Vec<Region> = copper.pieces().collect();
        Self {
            layer,
            edges: Edges::new(pieces.iter().enumerate()),
            pieces,
            first,
        }
    }

    /// The pieces whose boundary touches an area.
    fn touching(&self, area: &Region) -> Vec<usize> {
        let mut found = Vec::new();
        while let Some(gap) = self
            .edges
            .from_area(area, TOUCH, |tag| !found.contains(&tag))
        {
            found.push(gap.tag);
        }
        found
    }

    /// The piece that a place lies in.
    fn around(&self, p: Xy) -> Option<usize> {
        self.edges.around(p)
    }

    /// The pieces that an area touches or lies in.
    fn joined(&self, area: &Region) -> Vec<usize> {
        let mut found = self.touching(area);
        if found.is_empty() {
            let corner = area.rings().next().and_then(|r| r.first()).copied();
            found.extend(corner.and_then(|p| self.around(p)));
        }
        found.iter().map(|i| i + self.first).collect()
    }
}

/// What a plated hole joins.
pub(super) struct Barrel {
    /// Its place in the list of holes.
    pub bore: usize,
    pub center: Point,
    /// The copper layers of its span that no back drill took away, from the top, and the pieces that it touches there.
    pub layers: Vec<(Layer, Vec<usize>)>,
    /// Whether it is a via. `None` when the source does not say.
    pub is_via: Option<bool>,
    /// Whether the source says that the hole is plated, or that it only is taken to be.
    pub is_known: bool,
}

impl Barrel {
    /// All pieces that it touches.
    pub fn pieces(&self) -> impl Iterator<Item = usize> + '_ {
        self.layers.iter().flat_map(|(_, p)| p.iter().copied())
    }
}

/// The copper of a board as connected pieces, and which of them are one network.
pub(super) struct Fabric {
    sheets: Vec<Sheet>,
    count: usize,
    sets: Sets,
    pub barrels: Vec<Barrel>,
    /// The known nets of each piece.
    pub nets: Vec<BTreeSet<NetId>>,
}

/// Whether a plated hole is a via. A hole that ends inside the board is one.
fn is_via(measured: &Measurements<'_>, bore: &Bore) -> Option<bool> {
    match bore.owner {
        Owner::Pad(_) => return Some(false),
        Owner::Via(_) => return Some(true),
        _ => {}
    }
    match measured.hole_record(bore.owner).and_then(|r| r.function) {
        Some(HoleFunction::Via | HoleFunction::Microvia) => Some(true),
        Some(_) => Some(false),
        None => (bore.span != LayerSpan::THROUGH).then_some(true),
    }
}

impl Fabric {
    pub fn new(measured: &Measurements<'_>) -> Self {
        let mut sheets = Vec::new();
        let mut count = 0;
        for layer in measured.copper_layers() {
            if let Some(copper) = measured.copper_area(layer) {
                let sheet = Sheet::new(layer, copper, count);
                count += sheet.pieces.len();
                sheets.push(sheet);
            }
        }
        let mut out = Self {
            sheets,
            count,
            sets: Sets::new(count),
            barrels: Vec::new(),
            nets: vec![BTreeSet::new(); count],
        };
        out.name_pieces(measured);
        out.add_barrels(measured);
        out.join_edges(measured);
        out
    }

    /// Finds the nets of each piece from the copper of the nets.
    fn name_pieces(&mut self, measured: &Measurements<'_>) {
        for sheet in &self.sheets {
            for (net, copper) in measured.net_copper(sheet.layer) {
                let Some(net) = *net else {
                    continue;
                };
                for part in copper.pieces() {
                    // Copper of the net can lie inside a piece that other objects make larger, but nearly always the
                    // first corner is on its boundary.
                    let corner = part.rings().next().and_then(|r| r.first()).copied();
                    let near = corner.and_then(|p| sheet.edges.from_place(p, TOUCH, |_| true));
                    let piece = near
                        .map(|gap| gap.tag)
                        .or_else(|| corner.and_then(|p| sheet.around(p)));
                    if let Some(nets) = piece.and_then(|p| self.nets.get_mut(p + sheet.first)) {
                        nets.insert(net);
                    }
                }
            }
        }
    }

    fn add_barrels(&mut self, measured: &Measurements<'_>) {
        let subtracts = measured.options.subtract_holes;
        for (index, bore) in measured.bores.iter().enumerate() {
            if !bore.drill.plated {
                continue;
            }
            let hole = measured.hole(bore);
            let mut layers = Vec::new();
            for sheet in &self.sheets {
                if !bore.span.contains(sheet.layer)
                    || measured.back_drills.remove(bore, sheet.layer)
                {
                    continue;
                }
                let mut pieces = Vec::new();
                if !(subtracts && bore.opens(sheet.layer)) {
                    let over = sheet.around(millimetres(bore.center));
                    pieces.extend(over.map(|i| i + sheet.first));
                }
                for i in sheet.touching(&hole) {
                    if !pieces.contains(&(i + sheet.first)) {
                        pieces.push(i + sheet.first);
                    }
                }
                layers.push((sheet.layer, pieces));
            }
            let barrel = Barrel {
                bore: index,
                center: bore.center,
                layers,
                is_via: is_via(measured, bore),
                is_known: measured.hole_plating(bore) == Some(true),
            };
            let pieces: Vec<usize> = barrel.pieces().collect();
            let nets = pieces.iter().filter_map(|&p| self.nets.get(p)).flatten();
            let nets: BTreeSet<NetId> = nets.copied().collect();
            // Copper of two nets around a hole that only is taken to be plated says that it is not.
            if barrel.is_known || nets.len() < 2 {
                self.join(&pieces);
            }
            self.barrels.push(barrel);
        }
    }

    /// Copper plated on an edge joins what reaches it.
    fn join_edges(&mut self, measured: &Measurements<'_>) {
        for edge in &measured.source.plated_edges {
            let Some(path) = solids::edge_path(measured, edge) else {
                continue;
            };
            // A pen of 2 µm on the edge reaches copper that ends there.
            let band = Region::stroke(&path, 2_000, measured.options.tolerance).merged();
            let layers = self.sheets.iter().filter(|s| edge.span.contains(s.layer));
            let pieces: Vec<usize> = layers.flat_map(|s| s.joined(&band)).collect();
            self.join(&pieces);
        }
    }

    fn join(&mut self, pieces: &[usize]) {
        for pair in pieces.windows(2) {
            self.sets.join(pair[0], pair[1]);
        }
    }

    /// The number of the barrel of a hole, by the number of the hole.
    pub fn barrel(&self, bore: usize) -> Option<usize> {
        self.barrels.binary_search_by_key(&bore, |b| b.bore).ok()
    }

    /// A piece of each of `count` nets whose copper is all in one network.
    pub fn whole_nets(&mut self, count: usize) -> Vec<Option<usize>> {
        let mut networks: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); count];
        for (piece, nets) in self.nets.iter().enumerate() {
            for &net in nets {
                if let Some(own) = networks.get_mut(net) {
                    own.insert(self.sets.find(piece));
                }
            }
        }
        // The number of a network is that of one of its pieces.
        let only = |own: BTreeSet<usize>| own.first().copied().filter(|_| own.len() == 1);
        networks.into_iter().map(only).collect()
    }

    /// The network of a piece.
    pub fn network(&mut self, piece: usize) -> usize {
        self.sets.find(piece)
    }

    /// The networks with their known nets.
    pub fn networks(&mut self) -> BTreeMap<usize, BTreeSet<NetId>> {
        let mut out: BTreeMap<usize, BTreeSet<NetId>> = BTreeMap::new();
        for piece in 0..self.count {
            let network = self.sets.find(piece);
            let nets = out.entry(network).or_default();
            nets.extend(self.nets.get(piece).into_iter().flatten());
        }
        out
    }

    /// The nets that touch or lie in copper of another known net on a layer.
    pub fn shared_nets(&self, layer: Layer) -> BTreeSet<NetId> {
        let sheet = self.sheets.iter().find(|s| s.layer == layer);
        let own = sheet.map(|s| s.first..s.first + s.pieces.len());
        let own = own.and_then(|range| self.nets.get(range));
        let shared = own.into_iter().flatten().filter(|nets| nets.len() > 1);
        shared.flatten().copied().collect()
    }

    /// The pieces on a layer that a land touches or lies in.
    pub fn under(&self, layer: Layer, area: &Region) -> Vec<usize> {
        let sheet = self.sheets.iter().find(|s| s.layer == layer);
        sheet.map_or_else(Vec::new, |s| s.joined(area))
    }

    /// The piece on a layer around a place.
    pub fn at(&self, layer: Layer, place: Point) -> Option<usize> {
        let sheet = self.sheets.iter().find(|s| s.layer == layer)?;
        let piece = sheet.around(millimetres(place))?;
        Some(piece + sheet.first)
    }

    /// The one known net of some pieces. `None` when they have none or several.
    pub fn net_of(&self, pieces: impl IntoIterator<Item = usize>) -> Option<NetId> {
        let mut nets = pieces
            .into_iter()
            .filter_map(|p| self.nets.get(p))
            .flatten();
        let first = *nets.next()?;
        nets.all(|n| *n == first).then_some(first)
    }

    /// Whether a piece is a disc around a place and nothing more, like a land that no conductor reaches.
    pub fn is_bare_land(&self, piece: usize, center: Point) -> bool {
        let of = self.sheets.iter().rev().find(|s| s.first <= piece);
        let region = of.and_then(|s| s.pieces.get(piece - s.first));
        let Some(outline) = region.and_then(|r| r.rings().next()) else {
            return false;
        };
        let [x, y] = millimetres(center);
        // The middles of the edges tell a round shape from a square one.
        let next = outline.iter().cycle().skip(1);
        let middles = outline.iter().zip(next);
        let middles = middles.map(|(a, b)| [0, 1].map(|k| f64::midpoint(a[k], b[k])));
        let mut places = outline.iter().copied().chain(middles);
        let (mut least, mut most) = (f64::INFINITY, 0.0_f64);
        // A pour under many holes is told by its first few corners.
        places.all(|p| {
            let far = (p[0] - x).hypot(p[1] - y);
            (least, most) = (least.min(far), most.max(far));
            most - least <= most * 0.01
        })
    }
}
