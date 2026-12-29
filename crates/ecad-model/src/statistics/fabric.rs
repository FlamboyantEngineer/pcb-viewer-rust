//! Which copper of a finished board hangs together: connected pieces on each layer, joined by plated holes and edges.
//!
//! [`crate::ratsnest`] does this by net from the objects of a design. Here only the copper counts, so that it holds for
//! artwork without nets too.
//!
//! A hole of which the source does not say whether it is plated, or which layers it reaches, is an uncertain join. So there
//! are two unions of the pieces: one by confirmed joins alone, and one that takes every uncertain join as one.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::Measurements;
use super::area::{Region, Xy, millimetres};
use super::holes::Bore;
use super::pieces::{LayerPieces, Split};
use crate::board::NetId;
use crate::geometry::Point;
use crate::layer::Layer;
use crate::sets::Sets;
use crate::{Owner, statistics::solids};

/// Copper this near to a wall or a land touches it, millimetres. It is above what rounding does to a corner.
const TOUCH: f64 = 1e-3;

/// The connected copper of one layer.
struct Sheet {
    layer: Layer,
    copper: Arc<Split>,
    /// The number of its first piece among those of all layers.
    first: usize,
}

impl Sheet {
    /// The piece that a place lies in.
    fn around(&self, p: Xy) -> Option<usize> {
        self.copper.edges.around(p)
    }

    /// The pieces that an area touches or lies in.
    fn joined(&self, area: &Region) -> Vec<usize> {
        let mut found = self.copper.edges.touching(area, TOUCH);
        if found.is_empty() {
            let corner = area.rings().next().and_then(|r| r.first()).copied();
            found.extend(corner.and_then(|p| self.around(p)));
        }
        found.iter().map(|i| i + self.first).collect()
    }
}

/// A hole that is plated or may be, and what it joins.
pub(super) struct Barrel {
    /// Its place in the list of holes.
    pub bore: usize,
    pub center: Point,
    /// The copper layers of its span that no back drill is known to have taken away, from the top, and the pieces that it
    /// touches there.
    pub layers: Vec<(Layer, Vec<usize>)>,
    /// Whether it is a via. `None` when the source does not say.
    pub is_via: Option<bool>,
    /// Whether it is known to be plated, or only can be.
    pub is_known: bool,
    /// Whether the layers that its wall reaches are known: its span, and that of a back drill over it.
    pub is_span_known: bool,
    /// The pieces that its wall surely ends at: all of them when it is confirmed, and else those on the layers that no
    /// doubtful drill over it can reach.
    pub joined: Vec<usize>,
}

impl Barrel {
    /// All pieces that it touches.
    pub fn pieces(&self) -> impl Iterator<Item = usize> + '_ {
        self.layers.iter().flat_map(|(_, p)| p.iter().copied())
    }

    /// Whether it is certain that it joins the copper that it touches.
    pub fn is_confirmed(&self) -> bool {
        self.is_known && self.is_span_known
    }
}

/// Whether a hole or a plated edge joins a piece of copper to another layer. The larger value is the better evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reach {
    No,
    Possible,
    Confirmed,
}

/// A hole that may join copper: nothing says whether it is plated, or which layers it reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct UncertainJoin {
    /// The hole.
    pub hole: Owner,
    /// Its centre.
    pub position: Point,
    /// Whether the source does not say if it is plated.
    pub is_plating_unknown: bool,
    /// Whether the source does not say which layers it joins, or how far a back drill over it goes.
    pub is_span_unknown: bool,
    /// How many networks of confirmed joins it would make one. With 1 it changes no count, because confirmed joins connect
    /// its copper already.
    pub networks: usize,
    /// The known nets of these networks, by index in [`Board::nets`](crate::Board::nets).
    pub nets: Vec<NetId>,
    /// Whether two of these networks have known nets and none in common. Then the hole is unplated, or a short.
    pub is_conflicting: bool,
}

/// Which pieces are one network: the number of the network of each, which is that of one of its pieces.
pub(super) struct Union(Vec<usize>);

impl Union {
    fn of(sets: &mut Sets, count: usize) -> Self {
        Self((0..count).map(|piece| sets.find(piece)).collect())
    }

    /// The network of a piece.
    pub fn network(&self, piece: usize) -> Option<usize> {
        self.0.get(piece).copied()
    }

    /// The networks of some pieces.
    pub fn networks_of(&self, pieces: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        let networks = pieces.into_iter().filter_map(|p| self.network(p));
        networks.collect()
    }
}

/// The copper of a board as connected pieces, and which of them are one network.
pub(super) struct Fabric {
    sheets: Vec<Sheet>,
    pub barrels: Vec<Barrel>,
    /// The networks by confirmed joins alone.
    pub confirmed: Union,
    /// The networks when every uncertain join is one.
    pub possible: Union,
    /// The barrels that are uncertain joins, by number, with the pieces that they may join.
    doubtful: Vec<(usize, Vec<usize>)>,
    reach: Vec<Reach>,
    /// Plated edges that join nothing here, because their place on the board is not to be found.
    unplaced_edges: usize,
}

/// The known nets of each piece of a [`Fabric`]. The copper of each net takes long, and not every part asks for them.
pub(super) struct PieceNets(Vec<BTreeSet<NetId>>);

/// The unplated holes at each centre where one is wider than a plated one, the widest first.
fn wider_drills<'a>(measured: &'a Measurements<'_>) -> HashMap<Point, Vec<&'a Bore>> {
    let mut out: HashMap<Point, Vec<&Bore>> = HashMap::new();
    let bores = measured.bores.iter();
    for bore in bores.filter(|b| measured.back_drills.is_wider(b)) {
        out.entry(bore.place).or_default().push(bore);
    }
    for drills in out.values_mut() {
        drills.sort_by_key(|b| std::cmp::Reverse(b.drill.diameter));
    }
    out
}

fn join(sets: &mut Sets, pieces: &[usize]) {
    for pair in pieces.windows(2) {
        sets.join(pair[0], pair[1]);
    }
}

impl Fabric {
    pub fn new(measured: &Measurements<'_>) -> Self {
        let mut sheets = Vec::new();
        let mut count = 0;
        let split = measured.on_layers(|layer| Some((layer, Arc::clone(measured.split(layer)?))));
        for (layer, copper) in split.into_iter().flatten() {
            let first = count;
            count += copper.regions.len();
            sheets.push(Sheet {
                layer,
                copper,
                first,
            });
        }
        let mut sets = Sets::new(count);
        let mut out = Self {
            sheets,
            barrels: Vec::new(),
            confirmed: Union(Vec::new()),
            possible: Union(Vec::new()),
            doubtful: Vec::new(),
            reach: vec![Reach::No; count],
            unplaced_edges: 0,
        };
        out.add_barrels(measured, &mut sets);
        out.join_edges(measured, &mut sets);
        out.confirmed = Union::of(&mut sets, count);
        for (_, pieces) in &out.doubtful {
            join(&mut sets, pieces);
        }
        out.possible = Union::of(&mut sets, count);
        out
    }

    /// Finds the nets of each piece from the copper of the nets.
    pub fn piece_nets(&self, measured: &Measurements<'_>) -> PieceNets {
        let mut out = vec![BTreeSet::new(); self.reach.len()];
        for sheet in &self.sheets {
            for (net, copper) in measured.net_copper(sheet.layer) {
                let Some(net) = *net else {
                    continue;
                };
                for part in copper.pieces() {
                    // Copper of the net can lie inside a piece that other objects make larger, but nearly always the
                    // first corner is on its boundary.
                    let corner = part.rings().next().and_then(|r| r.first()).copied();
                    let near =
                        corner.and_then(|p| sheet.copper.edges.from_place(p, TOUCH, |_| true));
                    let piece = near
                        .map(|gap| gap.tag)
                        .or_else(|| corner.and_then(|p| sheet.around(p)));
                    if let Some(nets) = piece.and_then(|p| out.get_mut(p + sheet.first)) {
                        nets.insert(net);
                    }
                }
            }
        }
        PieceNets(out)
    }

    /// Finds what the holes join, and joins what is certain.
    fn add_barrels(&mut self, measured: &Measurements<'_>, sets: &mut Sets) {
        let subtracts = measured.options.subtract_holes;
        let copper_layers = measured.copper_layers();
        let wider_drills = wider_drills(measured);
        for (index, bore) in measured.bores.iter().enumerate() {
            let plating = measured.hole_plating(bore);
            if plating == Some(false) {
                continue;
            }
            let drills = &measured.back_drills;
            let is_doubtful = drills.are_doubtful(bore);
            let passed = copper_layers.iter().copied();
            let passed: Vec<Layer> = passed
                .filter(|&l| bore.span.contains(l) && !drills.surely_remove(bore, l))
                .collect();
            // The measured copper ends at the wall of a back drill also on layers that this one may not reach.
            let wider = wider_drills.get(&bore.place).filter(|_| is_doubtful);
            let own = measured.hole(bore);
            let mut layers = Vec::new();
            let mut all: Vec<usize> = Vec::new();
            // Runs of layers that no doubtful drill can reach stay joined, whatever is true of the others.
            let is_plated = plating == Some(true);
            let is_span_known = measured.hole_span(bore).is_some();
            let is_sure = |l: Layer| drills.remove(bore, l) == Some(false);
            let spanned = copper_layers.iter().copied();
            let spanned: Vec<Layer> = spanned.filter(|&l| bore.span.contains(l)).collect();
            // A drill that takes a layer in the middle parts those on its two sides.
            let runs = spanned.chunk_by(|&a, &b| is_sure(a) && is_sure(b));
            let runs = runs.filter(|run| run.iter().all(|&l| is_sure(l)));
            let mut joined: Vec<(&[Layer], Vec<usize>)> = if is_plated && is_span_known {
                runs.map(|run| (run, Vec::new())).collect()
            } else {
                Vec::new()
            };
            for sheet in self.sheets.iter().filter(|s| passed.contains(&s.layer)) {
                let mut pieces = Vec::new();
                if !(subtracts && bore.opens(sheet.layer)) {
                    let over = sheet.around(millimetres(bore.center));
                    pieces.extend(over.map(|i| i + sheet.first));
                }
                let mut wider = wider.into_iter().flatten();
                let widest = wider.find(|b| b.span.contains(sheet.layer));
                let widest = widest.map(|b| measured.hole(b));
                for i in sheet.copper.edges.touching(widest.unwrap_or(own), TOUCH) {
                    if !pieces.contains(&(i + sheet.first)) {
                        pieces.push(i + sheet.first);
                    }
                }
                all.extend(&pieces);
                let mut runs = joined.iter_mut();
                if let Some((_, own)) = runs.find(|(run, _)| run.contains(&sheet.layer)) {
                    own.extend(&pieces);
                }
                if drills.remove(bore, sheet.layer) != Some(true) {
                    layers.push((sheet.layer, pieces));
                }
            }
            if passed.len() > 1 {
                self.set_reach(&all, false);
            }
            for (run, own) in &joined {
                join(sets, own);
                if run.len() > 1 {
                    self.set_reach(own, true);
                }
            }
            let barrel = Barrel {
                bore: index,
                center: bore.center,
                layers,
                // A pad has the hole that it shares with a via.
                is_via: match bore.owner {
                    Owner::Pad(_) => Some(false),
                    _ => measured.is_known_via(bore),
                },
                is_known: is_plated,
                is_span_known: is_span_known && !is_doubtful,
                joined: joined.into_iter().flat_map(|(_, own)| own).collect(),
            };
            if !barrel.is_confirmed() {
                self.doubtful.push((self.barrels.len(), all));
            }
            self.barrels.push(barrel);
        }
    }

    /// Copper plated on an edge joins what reaches it.
    fn join_edges(&mut self, measured: &Measurements<'_>, sets: &mut Sets) {
        for edge in &measured.source.plated_edges {
            let Some(path) = solids::edge_path(measured, edge) else {
                self.unplaced_edges += 1;
                continue;
            };
            // A pen of 2 µm on the edge reaches copper that ends there.
            let band = Region::stroke(&path, 2_000, measured.options.tolerance).merged();
            let layers = self.sheets.iter().filter(|s| edge.span.contains(s.layer));
            let pieces: Vec<usize> = layers.flat_map(|s| s.joined(&band)).collect();
            let layers = measured.copper_layers().into_iter();
            if layers.filter(|&l| edge.span.contains(l)).count() > 1 {
                self.set_reach(&pieces, true);
            }
            join(sets, &pieces);
        }
    }

    /// The note on the plated edges without a place, for [`notes`](super::measure::notes).
    pub fn edge_note(&self) -> (usize, &'static str, &'static str) {
        (
            self.unplaced_edges,
            "plated-edge",
            "An end of a plated edge is not on its contour, the contour passes it twice, or there is no such contour. What \
             the edge joins is unknown.",
        )
    }

    fn set_reach(&mut self, pieces: &[usize], is_confirmed: bool) {
        let found = if is_confirmed {
            Reach::Confirmed
        } else {
            Reach::Possible
        };
        for &piece in pieces {
            if let Some(reach) = self.reach.get_mut(piece) {
                *reach = found.max(*reach);
            }
        }
    }

    /// The uncertain joins of more than one piece, in the order of the holes.
    pub fn uncertain_joins(
        &self,
        measured: &Measurements<'_>,
        nets: &PieceNets,
    ) -> Vec<UncertainJoin> {
        let named = nets.networks(&self.confirmed);
        let joins = self.doubtful.iter().filter(|(_, pieces)| pieces.len() > 1);
        let joins = joins.filter_map(|(barrel, pieces)| {
            let barrel = self.barrels.get(*barrel)?;
            let networks = self.confirmed.networks_of(pieces.iter().copied());
            let nets: Vec<&BTreeSet<NetId>> =
                networks.iter().filter_map(|n| named.get(n)).collect();
            let known = || nets.iter().filter(|n| !n.is_empty());
            let is_conflicting = known().any(|a| known().any(|b| a.is_disjoint(b)));
            let nets: BTreeSet<NetId> = nets.iter().copied().flatten().copied().collect();
            Some(UncertainJoin {
                hole: measured.bores.get(barrel.bore)?.owner,
                position: barrel.center,
                is_plating_unknown: !barrel.is_known,
                is_span_unknown: !barrel.is_span_known,
                networks: networks.len(),
                nets: nets.into_iter().collect(),
                is_conflicting,
            })
        });
        joins.collect()
    }

    /// Whether something joins each piece of a layer to another layer, in the order of the pieces of its copper.
    pub fn reach(&self, layer: Layer) -> &[Reach] {
        let sheet = self.sheets.iter().find(|s| s.layer == layer);
        let own = sheet.and_then(|s| self.reach.get(s.first..s.first + s.copper.regions.len()));
        own.unwrap_or_default()
    }

    /// The number of the first piece of a layer. `None` where its copper is unknown.
    pub fn first(&self, layer: Layer) -> Option<usize> {
        Some(self.sheets.iter().find(|s| s.layer == layer)?.first)
    }

    /// The number of the barrel of a hole, by the number of the hole.
    pub fn barrel(&self, bore: usize) -> Option<usize> {
        self.barrels.binary_search_by_key(&bore, |b| b.bore).ok()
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

    /// Whether a piece is a disc around a place and nothing more, like a land that no conductor reaches.
    pub fn is_bare_land(&self, piece: usize, center: Point) -> bool {
        let of = self.sheets.iter().rev().find(|s| s.first <= piece);
        let region = of.and_then(|s| s.copper.regions.get(piece - s.first));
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

impl PieceNets {
    /// The known nets of a piece: several where a net tie or a short joins them.
    pub fn of(&self, piece: usize) -> Option<&BTreeSet<NetId>> {
        self.0.get(piece)
    }

    /// Those of the pieces of one layer, in their order.
    pub fn on(&self, pieces: &LayerPieces) -> &[BTreeSet<NetId>] {
        let end = pieces.first + pieces.copper.regions.len();
        self.0.get(pieces.first..end).unwrap_or_default()
    }

    /// A piece of each of `count` nets whose copper is all in one network of confirmed joins.
    pub fn whole_nets(&self, fabric: &Fabric, count: usize) -> Vec<Option<usize>> {
        let mut networks: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); count];
        for (nets, network) in self.0.iter().zip(&fabric.confirmed.0) {
            for &net in nets {
                if let Some(own) = networks.get_mut(net) {
                    own.insert(*network);
                }
            }
        }
        // The number of a network is that of one of its pieces.
        let only = |own: BTreeSet<usize>| own.first().copied().filter(|_| own.len() == 1);
        networks.into_iter().map(only).collect()
    }

    /// The networks of one of the two unions with their known nets.
    pub fn networks(&self, union: &Union) -> BTreeMap<usize, BTreeSet<NetId>> {
        let mut out: BTreeMap<usize, BTreeSet<NetId>> = BTreeMap::new();
        for (nets, &network) in self.0.iter().zip(&union.0) {
            out.entry(network).or_default().extend(nets);
        }
        out
    }

    /// The nets that touch or lie in copper of another known net on a layer.
    pub fn shared_nets(&self, fabric: &Fabric, layer: Layer) -> BTreeSet<NetId> {
        let sheet = fabric.sheets.iter().find(|s| s.layer == layer);
        let own = sheet.map(|s| s.first..s.first + s.copper.regions.len());
        let own = own.and_then(|range| self.0.get(range));
        let shared = own.into_iter().flatten().filter(|nets| nets.len() > 1);
        shared.flatten().copied().collect()
    }

    /// The one known net of some pieces. `None` when they have none or several.
    pub fn net_of(&self, pieces: impl IntoIterator<Item = usize>) -> Option<NetId> {
        let mut nets = pieces.into_iter().filter_map(|p| self.0.get(p)).flatten();
        let first = *nets.next()?;
        nets.all(|n| *n == first).then_some(first)
    }
}
