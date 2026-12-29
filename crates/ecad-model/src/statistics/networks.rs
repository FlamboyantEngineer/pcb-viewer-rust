//! Copper, lengths and test access of each net.

use std::collections::{BTreeMap, BTreeSet, HashMap};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, millimetres, point};
use super::artwork::Pieces;
use super::boxes::Boxes;
use super::edges::{Edges, Gap};
pub use super::fabric::UncertainJoin;
use super::fabric::{Barrel, Fabric, PieceNets, Union};
use super::figures::{Completeness, Located, Share, least};
use super::holes::Bore;
use super::measure::{Land, SIDES, notes};
use super::solids::missing_dielectrics;
use super::{DetailOptions, Measurements};
use crate::board::{Graphic, NetId, TestPoint, Track};
use crate::fabrication::LandFunction;
use crate::geometry::{Point, Shape};
use crate::layer::{Layer, Side};
use crate::length::{stackup_copper_heights, track_length};
use crate::{Diagnostic, Owner, jobs};

/// The copper of a net on one layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct NetLayer {
    /// The layer.
    pub layer: Layer,
    /// The finished copper of the net on it.
    pub area_mm2: f64,
    /// The area times the thickness of the copper, without the caps of holes. `None` when the source does not give that.
    pub volume_mm3: Option<f64>,
}

/// From which sides the designated test points of a net can be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum TestAccess {
    /// The top only.
    Top,
    /// The bottom only.
    Bottom,
    /// The top and the bottom, by one test point or by several.
    Both,
    /// The source designates test points, and none of them is on the net.
    None,
    /// The source designates no test point on the whole board, which can mean that it does not say.
    #[default]
    Unknown,
}

/// One net.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct NetStatistics {
    /// The net, by index in [`Board::nets`](crate::Board::nets).
    pub net: NetId,
    /// Its name.
    pub name: String,
    /// Pins of parts. `None` when the source has no pins at all.
    pub pins: Option<usize>,
    /// Pads. `None` when the source does not say which copper is a pad.
    pub pads: Option<usize>,
    /// Vias. `None` when the source does not say which of the plated holes on the net are vias.
    pub vias: Option<usize>,
    /// Holes that are known to be plated, vias among them.
    pub plated_holes: usize,
    /// Holes on the net of which the source does not say whether they are plated. What they join is uncertain.
    pub holes_of_unknown_plating: usize,
    /// Its networks of copper that are known to be apart: those that remain when every uncertain join is one. More than one
    /// means that the net is not joined on this board.
    pub islands: usize,
    /// Its networks of copper by confirmed joins alone, at least as many. More than `islands` means that the source does not
    /// say whether the net is joined.
    pub confirmed_islands: usize,
    /// The layers with copper of the net, from the top.
    pub layers: Vec<NetLayer>,
    /// The finished copper of all layers.
    pub copper_mm2: f64,
    /// Its copper in the openings of the solder mask, on top and at the bottom. `None` without a solder mask layer.
    pub exposed_copper_mm2: [Option<f64>; 2],
    /// The copper in the layers. `None` when the thickness of one is unknown.
    pub layer_copper_mm3: Option<f64>,
    /// The copper on the walls of its plated holes, less what is in a layer, and over their ends. `None` when that of one is
    /// unknown.
    pub hole_copper_mm3: Option<f64>,
    /// Both.
    pub copper_mm3: Option<f64>,
    /// The centre lines of its tracks, or of its lines where copper is artwork, together.
    pub routed_length_mm: f64,
    /// The way through its plated holes, from the middle of the first copper layer of each to that of the last. `None`
    /// without the heights of the layers, and when it is not known of a hole whether it is plated or which layers it joins.
    pub vertical_length_mm: Option<f64>,
    /// The width of its narrowest track or line. `None` when it has none.
    pub min_conductor_width_um: Option<Located>,
    /// The smallest width times thickness of a track or line. `None` when it has none, or when the thickness of the
    /// copper of one is unknown.
    pub min_cross_section_mm2: Option<Located>,
    /// The shortest distance to copper of another known net on one layer, up to
    /// [`DetailOptions::reach_mm`](super::DetailOptions::reach_mm).
    pub min_clearance_um: Option<Located>,
    /// What that is worth. It counts the layers with copper of the net and of another one. Layers whose copper is unknown
    /// count for every net.
    pub clearance_completeness: Completeness,
    /// The net on the other side of that.
    pub clearance_to: Option<NetId>,
    /// The longest part of the barrel of a via beyond the copper that it joins, 0 when none has one. `None` when the net has
    /// no known via that joins something, or the layers have no heights.
    pub max_via_stub_mm: Option<Located>,
    /// Designated test points. `None` when the source designates none on the whole board.
    pub test_points: Option<usize>,
    /// Those that can be reached from the top and from the bottom. One that goes through the board counts in both.
    pub test_points_by_side: Option<[usize; 2]>,
    /// The sides they can be reached from.
    pub test_access: TestAccess,
}

/// How many networks of connected copper there are. A network is copper that touches or that plated holes and edges join.
/// The field that holds it says whether uncertain joins count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct NetworkCounts {
    /// All of them.
    pub networks: usize,
    /// Those that reach one pin. `None` when the source has no pins.
    pub single_pin: Option<usize>,
    /// Those that reach none, such as loose pieces of a pour, mounting pads and drawings in copper.
    pub isolated: Option<usize>,
}

/// The nets by the access that designated test points give.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct TestAccessShares {
    /// Nets that only the top reaches.
    pub top: Share,
    /// Nets that only the bottom reaches.
    pub bottom: Share,
    /// Nets that both sides reach.
    pub both: Share,
    /// Nets without a designated test point.
    pub none: Share,
    /// Nets of which it is not known.
    pub unknown: Share,
}

/// Copper, lengths and test access of each net.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct NetworkStatistics {
    /// The nets of the source that have a name.
    pub named_nets: usize,
    /// Named nets with one pin. `None` when the source has no pins.
    pub single_pin_nets: Option<usize>,
    /// Named nets whose pins are known to be in more than one network, also if every uncertain join is one.
    pub divided_nets: Option<usize>,
    /// Other named nets whose pins no confirmed join connects: whether these are divided depends on uncertain joins. `None`
    /// when the source has no pins.
    pub possibly_divided_nets: Option<usize>,
    /// Networks with copper of a known net, by confirmed joins alone.
    pub named: NetworkCounts,
    /// Networks without any known net, by confirmed joins alone.
    pub anonymous: NetworkCounts,
    /// Networks with copper of a known net, if every uncertain join is one.
    pub possible_named: NetworkCounts,
    /// Networks without any known net, if every uncertain join is one.
    pub possible_anonymous: NetworkCounts,
    /// The holes that may join copper, but of which the source does not say whether they are plated or which layers they
    /// reach. Those that touch only one piece are not in it.
    pub uncertain_joins: Vec<UncertainJoin>,
    /// The finished copper of no known net.
    pub anonymous_copper_mm2: f64,
    /// Every net of the source, also those without copper, in its order.
    pub nets: Vec<NetStatistics>,
    /// Designated test points of the board, also those on no net. `None` when the source designates none.
    pub test_points: Option<usize>,
    /// Those that can be reached from the top and from the bottom.
    pub test_points_by_side: Option<[usize; 2]>,
    /// The nets with a name by test access.
    pub test_access: TestAccessShares,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

impl NetworkStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let board = measured.source;
        // The copper of the nets takes longest, and each layer has its own.
        measured.on_layers(|layer| {
            measured.net_copper(layer);
            measured.lands(layer);
        });
        let fabric = measured.fabric();
        let mut work = Work {
            measured,
            fabric,
            piece_nets: fabric.piece_nets(measured),
            nets: Vec::new(),
            pins: Pins::default(),
            under: Vec::new(),
            whole_nets: Vec::new(),
            unjoined: 0,
            unknown_spans: 0,
            out: Self::default(),
        };
        for (net, info) in board.nets.iter().enumerate() {
            work.nets.push(NetStatistics {
                net,
                name: info.name.clone(),
                ..NetStatistics::default()
            });
        }
        work.whole_nets = work.piece_nets.whole_nets(fabric, board.nets.len());
        work.pins();
        work.networks();
        work.copper();
        work.pads();
        work.holes();
        work.conductors();
        work.clearances(options);
        work.test_points();
        work.finish()
    }
}

/// What tells the part of one pin from another.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// By index in the board. Two parts can have one designator, or none.
    Component(usize),
    /// By a designator that no pad of the board has.
    Named(String),
}

/// Every pin of the board with its nets and the pieces of copper that it is on.
#[derive(Default)]
struct Pins {
    /// By part and number.
    found: BTreeMap<(Part, String), (BTreeSet<NetId>, BTreeSet<usize>)>,
    /// How many are on no copper.
    loose: usize,
}

impl Pins {
    fn add(&mut self, part: Part, number: &str, net: Option<NetId>, pieces: Vec<usize>) {
        if number.is_empty() {
            return;
        }
        let pin = self.found.entry((part, number.to_owned())).or_default();
        pin.0.extend(net);
        pin.1.extend(pieces);
    }
}

/// The parts of the pads with a designator and a number, and the places of those.
type Named<'a> = HashMap<(&'a str, &'a str), Vec<(usize, Point)>>;

/// The part of a pin that a netlist names: that of the nearest pad with this designator and number.
fn part_of(named: &Named<'_>, designator: &str, number: &str, place: Point) -> Option<Part> {
    if designator.is_empty() {
        return None;
    }
    let pads = named.get(&(designator, number)).into_iter().flatten();
    let far = |(_, p): &&(usize, Point)| p.distance(place);
    let nearest = pads.min_by(|a, b| far(a).total_cmp(&far(b)));
    let unknown = || Part::Named(designator.to_owned());
    Some(nearest.map_or_else(unknown, |(part, _)| Part::Component(*part)))
}

/// What tells one pad from another.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Pad(usize),
    /// A plated hole with its lands, by number of the barrel.
    Hole(usize),
    Flat(Layer, Point),
}

/// The networks of one union and the pins on them.
struct Counted {
    named: NetworkCounts,
    anonymous: NetworkCounts,
    /// How many networks have copper of each net.
    islands: BTreeMap<NetId, usize>,
    /// The nets whose pins are in more than one network.
    divided: BTreeSet<NetId>,
}

/// The copper that a hole gives a pin on some layers. Where the hole joins its layers without doubt that is all of it.
fn pieces_of_hole(barrel: &Barrel, layers: &[Layer]) -> Vec<usize> {
    let on_layers = barrel.layers.iter().filter(|(l, _)| layers.contains(l));
    let own: Vec<usize> = on_layers.flat_map(|(_, p)| p).copied().collect();
    if barrel.is_confirmed() || own.is_empty() {
        return barrel.pieces().collect();
    }
    own
}

struct Work<'a, 'b> {
    measured: &'b Measurements<'a>,
    fabric: &'b Fabric,
    piece_nets: PieceNets,
    nets: Vec<NetStatistics>,
    pins: Pins,
    /// The pieces of copper under each land, in the order of [`Work::lands`]. Those of vias have none.
    under: Vec<Vec<usize>>,
    /// A piece of each net whose copper is all one network.
    whole_nets: Vec<Option<usize>>,
    /// Vias that join nothing, on layers of known heights.
    unjoined: usize,
    /// Holes on nets of which it is not known which layers they reach.
    unknown_spans: usize,
    out: NetworkStatistics,
}

/// The outer layers from which a place to test can be reached.
fn layers_of(point: &TestPoint) -> Vec<Layer> {
    let sides = SIDES.into_iter();
    let sides = sides.filter(|&s| point.side.is_none_or(|own| own == s));
    sides.map(Layer::outer_copper).collect()
}

fn is_named(net: &NetStatistics) -> bool {
    !net.name.is_empty()
}

/// Keeps the smaller of two values, the first one of equal ones.
fn keep_least(kept: &mut Option<Located>, found: Located) {
    *kept = least(kept.take().into_iter().chain([found]));
}

/// The two ends of a line and its length, millimetres.
fn line(measured: &Measurements<'_>, layer: Layer, shape: &Shape) -> Option<(f64, [Point; 2])> {
    let lines = shape.lines(measured.options.tolerance);
    let points = lines.first()?;
    let ends = [*points.first()?, *points.last()?];
    let length = match shape {
        Shape::Line { .. } | Shape::Arc { .. } => {
            track_length(&Track::new(layer, 0, shape.clone()))
        }
        Shape::Polyline { .. } | Shape::Bezier { .. } => {
            points.array_windows().map(|[a, b]| a.distance(*b)).sum()
        }
        _ => return None,
    };
    Some((length / 1e6, ends))
}

/// The copper of a net on one layer, and the side and the area of what the solder mask leaves open of it.
struct NetCopper {
    net: NetId,
    copper: NetLayer,
    open: Option<(Side, f64)>,
}

/// The copper of each net on a layer, and the area of that of none.
fn copper_of_nets(measured: &Measurements<'_>, layer: Layer) -> (Vec<NetCopper>, f64) {
    let thickness = measured.copper_thickness(layer);
    let caps = Pieces::of(&measured.covered_holes(layer));
    let sides = SIDES.into_iter();
    let side = sides.into_iter().find(|s| Layer::outer_copper(*s) == layer);
    let openings = side.and_then(|s| {
        let open = measured.unmasked_face(s)?;
        Some((s, Pieces::of(&open)))
    });
    let mut found = Vec::new();
    let mut others = Region::default();
    for (net, copper) in measured.net_copper(layer) {
        let Some(net) = *net else {
            others.add(copper.clone());
            continue;
        };
        let area = merged_area(copper);
        // What closes a hole is copper of the hole.
        let covered = caps.gathered(copper.bounds());
        let foil = if covered.is_empty() {
            area
        } else {
            copper.clone().less(&covered).area()
        };
        let volume = thickness.map(|t| foil * t);
        let open = openings.as_ref().and_then(|(side, openings)| {
            let near = openings.gathered(copper.bounds());
            (!near.is_empty()).then(|| (*side, merged_area(&copper.within(&near))))
        });
        found.push(NetCopper {
            net,
            copper: NetLayer {
                layer,
                area_mm2: area,
                volume_mm3: volume,
            },
            open,
        });
    }
    // What lies over copper of a net belongs to that, so the rest is not simply the area of the others.
    if !others.is_empty() {
        let mut known = Region::default();
        for (_, copper) in measured
            .net_copper(layer)
            .iter()
            .filter(|(n, _)| n.is_some())
        {
            known.add(copper.near(others.bounds(), 0.0));
        }
        others.erase(&known);
    }
    (found, others.area())
}

impl Work<'_, '_> {
    fn has_lands(&self) -> bool {
        let board = self.measured.source;
        !board.pads.is_empty() || !board.fabrication.lands.is_empty()
    }

    fn lands(&self) -> impl Iterator<Item = &Land> {
        let layers = self.measured.copper_layers().into_iter();
        layers.flat_map(|l| self.measured.lands(l))
    }

    /// Whether a land is that of a via: the source says so, or it says nothing and the land lies around one.
    fn is_of_via(&self, land: &Land) -> bool {
        match (land.function, land.owner) {
            (Some(function), _) => function == LandFunction::Via,
            (None, Owner::Pad(_)) => false,
            (None, _) => {
                let barrel = self.barrel_of(land);
                let barrel = barrel.and_then(|b| self.fabric.barrels.get(b));
                barrel.is_some_and(|b| b.is_via == Some(true))
            }
        }
    }

    /// The barrel whose hole a place lies in.
    fn barrel_at(&self, place: Point) -> Option<usize> {
        let can_join = |b: &Bore| self.measured.hole_plating(b) != Some(false);
        let bore = self.measured.hole_at(place, can_join)?;
        self.fabric.barrel(bore)
    }

    /// The barrel of the plated hole of a land.
    fn barrel_of(&self, land: &Land) -> Option<usize> {
        let can_join = |b: &Bore| self.measured.hole_plating(b) != Some(false);
        let bore = self.measured.hole_of(land, can_join)?;
        self.fabric.barrel(bore)
    }

    /// The copper at a place on some layers: that of the hole around it, or else that around it.
    fn pieces_at(&self, place: Point, layers: &[Layer]) -> Vec<usize> {
        let barrel = self.barrel_at(place);
        if let Some(barrel) = barrel.and_then(|b| self.fabric.barrels.get(b)) {
            return pieces_of_hole(barrel, layers);
        }
        let found = layers.iter().filter_map(|&l| self.fabric.at(l, place));
        found.collect()
    }

    /// The copper of a pin that is known by its place alone. Copper of other nets only is not its own: then it is on that
    /// of its net, where all of that is one network.
    fn pieces_of_pin(&self, net: Option<NetId>, found: Vec<usize>) -> Vec<usize> {
        let Some(net) = net else {
            return found;
        };
        let is_own = |p: &usize| {
            let nets = self.piece_nets.of(*p);
            nets.is_none_or(|nets| nets.is_empty() || nets.contains(&net))
        };
        if found.is_empty() || found.iter().any(is_own) {
            return found.into_iter().filter(is_own).collect();
        }
        self.whole_nets
            .get(net)
            .copied()
            .flatten()
            .into_iter()
            .collect()
    }

    fn pins(&mut self) {
        let board = self.measured.source;
        let mut pins = Pins::default();
        let mut named = Named::new();
        let mut by_pad: HashMap<usize, Vec<usize>> = HashMap::new();
        let under: Vec<Vec<usize>> = self
            .lands()
            .map(|land| {
                // Nothing asks for the copper under the land of a via, unless it is a pad.
                if self.is_of_via(land) && !matches!(land.owner, Owner::Pad(_)) {
                    return Vec::new();
                }
                self.fabric.under(land.layer, &land.region)
            })
            .collect();
        for (land, pieces) in self.lands().zip(&under) {
            if let Owner::Pad(i) = land.owner {
                by_pad.entry(i).or_default().extend(pieces);
            }
        }
        for barrel in &self.fabric.barrels {
            let bore = self.measured.bores.get(barrel.bore);
            for owner in bore.into_iter().flat_map(|b| &b.owners) {
                let Owner::Pad(i) = owner else {
                    continue;
                };
                let own = by_pad.entry(*i).or_default();
                // The lands of a pad are on it also when nothing says how far its wall goes.
                if barrel.is_confirmed() || own.is_empty() {
                    own.extend(barrel.pieces());
                }
            }
        }
        for (i, pad) in board.pads.iter().enumerate() {
            let part = pad.component.and_then(|c| board.components.get(c));
            let Some(part) = part.filter(|_| pad.copper.is_some()) else {
                continue;
            };
            let pieces = by_pad.remove(&i).unwrap_or_default();
            let Some(index) = pad.component else {
                continue;
            };
            let name = (part.designator.as_str(), pad.number.as_str());
            named.entry(name).or_default().push((index, pad.position));
            pins.add(Part::Component(index), &pad.number, pad.net, pieces);
        }
        for record in &board.fabrication.lands {
            let (Owner::Graphic(i), Some(pin)) = (record.owner, &record.pin) else {
                continue;
            };
            let Some(graphic) = board.graphics.get(i) else {
                continue;
            };
            let place = record.flash.as_ref().map(|f| f.position);
            let place = place.unwrap_or_else(|| graphic.shape.bbox().center());
            let mut pieces = self.pieces_at(place, &[graphic.layer]);
            pieces.extend(self.fabric.at(graphic.layer, place));
            let pieces = self.pieces_of_pin(graphic.net, pieces);
            if let Some(part) = part_of(&named, &pin.designator, &pin.pad, place) {
                pins.add(part, &pin.pad, graphic.net, pieces);
            }
        }
        for point in &board.test_points {
            let pieces = self.pieces_at(point.position, &layers_of(point));
            let pieces = self.pieces_of_pin(point.net, pieces);
            if let Some(part) = part_of(&named, &point.designator, &point.pin, point.position) {
                pins.add(part, &point.pin, point.net, pieces);
            }
        }
        pins.loose = pins.found.values().filter(|(_, p)| p.is_empty()).count();
        self.pins = pins;
        self.under = under;
    }

    /// Counts the networks of one union.
    fn count(&self, union: &Union) -> Counted {
        let has_pins = !self.pins.found.is_empty();
        let none = || NetworkCounts {
            networks: 0,
            single_pin: has_pins.then_some(0),
            isolated: has_pins.then_some(0),
        };
        let mut out = Counted {
            named: none(),
            anonymous: none(),
            islands: BTreeMap::new(),
            divided: BTreeSet::new(),
        };
        let mut reached: BTreeMap<usize, usize> = BTreeMap::new();
        let mut on_net: BTreeMap<NetId, BTreeSet<usize>> = BTreeMap::new();
        for (nets, pieces) in self.pins.found.values() {
            let networks = union.networks_of(pieces.iter().copied());
            for &network in &networks {
                *reached.entry(network).or_default() += 1;
            }
            for &net in nets {
                on_net.entry(net).or_default().extend(&networks);
            }
        }
        for (network, nets) in self.piece_nets.networks(union) {
            let counts = if nets.is_empty() {
                &mut out.anonymous
            } else {
                &mut out.named
            };
            counts.networks += 1;
            let pins = reached.get(&network).copied().unwrap_or(0);
            counts.single_pin = counts.single_pin.map(|n| n + usize::from(pins == 1));
            counts.isolated = counts.isolated.map(|n| n + usize::from(pins == 0));
            for net in nets {
                *out.islands.entry(net).or_default() += 1;
            }
        }
        let divided = on_net.into_iter().filter(|(_, own)| own.len() > 1);
        out.divided = divided.map(|(net, _)| net).collect();
        out
    }

    fn networks(&mut self) {
        let confirmed = self.count(&self.fabric.confirmed);
        let possible = self.count(&self.fabric.possible);
        for (net, row) in self.nets.iter_mut().enumerate() {
            let islands = |of: &Counted| of.islands.get(&net).copied().unwrap_or(0);
            row.islands = islands(&possible);
            row.confirmed_islands = islands(&confirmed);
        }
        self.out.named = confirmed.named;
        self.out.anonymous = confirmed.anonymous;
        self.out.possible_named = possible.named;
        self.out.possible_anonymous = possible.anonymous;
        self.out.uncertain_joins = self.fabric.uncertain_joins(self.measured, &self.piece_nets);
        if self.pins.found.is_empty() {
            return;
        }
        let mut pins: BTreeMap<NetId, usize> = BTreeMap::new();
        for &net in self.pins.found.values().flat_map(|(nets, _)| nets) {
            *pins.entry(net).or_default() += 1;
        }
        for (net, row) in self.nets.iter_mut().enumerate() {
            row.pins = Some(pins.get(&net).copied().unwrap_or(0));
        }
        let named = || self.nets.iter().filter(|n| is_named(n));
        self.out.single_pin_nets = Some(named().filter(|n| n.pins == Some(1)).count());
        let divided = named()
            .filter(|n| possible.divided.contains(&n.net))
            .count();
        let unproven = named().filter(|n| confirmed.divided.contains(&n.net));
        self.out.divided_nets = Some(divided);
        // Each net that is divided in any case is so by confirmed joins too.
        self.out.possibly_divided_nets = Some(unproven.count().saturating_sub(divided));
    }

    fn copper(&mut self) {
        let measured = self.measured;
        for row in &mut self.nets {
            row.layer_copper_mm3 = Some(0.0);
            row.exposed_copper_mm2 = SIDES.map(|s| measured.exposed(s).map(|_| 0.0));
        }
        let mut nameless = 0.0;
        for (nets, others) in measured.on_layers(|layer| copper_of_nets(measured, layer)) {
            for found in nets {
                let Some(row) = self.nets.get_mut(found.net) else {
                    continue;
                };
                row.copper_mm2 += found.copper.area_mm2;
                let volume = found.copper.volume_mm3;
                row.layer_copper_mm3 = row.layer_copper_mm3.zip(volume).map(|(a, b)| a + b);
                if let Some((side, open)) = found.open {
                    let sum = &mut row.exposed_copper_mm2[side as usize];
                    *sum = sum.map(|s| s + open);
                }
                row.layers.push(found.copper);
            }
            nameless += others;
        }
        // A plane over the whole board has no object and so no net, but it is copper all the same.
        let planes = measured.copper_layers().into_iter().filter(|&l| {
            crate::plane::is_negative_plane(measured.source, l) && measured.features(l).is_empty()
        });
        let planes: f64 = planes
            .filter_map(|l| measured.copper_area(l))
            .map(merged_area)
            .sum();
        self.out.anonymous_copper_mm2 = nameless + planes;
    }

    /// Counts the pads of each net. The lands of one hole are one pad.
    fn pads(&mut self) {
        let has_lands = self.has_lands();
        let mut pads: BTreeMap<NetId, BTreeSet<Place>> = BTreeMap::new();
        for land in self.lands() {
            let Some(net) = land.net.filter(|_| !self.is_of_via(land)) else {
                continue;
            };
            let place = match (land.owner, self.barrel_of(land)) {
                (Owner::Pad(i), _) => Place::Pad(i),
                (_, Some(barrel)) => Place::Hole(barrel),
                (_, None) => Place::Flat(land.layer, land.position),
            };
            pads.entry(net).or_default().insert(place);
        }
        for (net, row) in self.nets.iter_mut().enumerate() {
            row.pads = has_lands.then(|| pads.get(&net).map_or(0, BTreeSet::len));
        }
    }

    /// Vias, plated holes, their copper, the way through them and what of them is not used.
    fn holes(&mut self) {
        let measured = self.measured;
        let heights = copper_heights(measured);
        let height = |layer: Layer| {
            let heights = heights.as_ref()?;
            let found = heights.iter().find(|(l, _)| *l == layer);
            found.map(|(_, depth)| depth / 1e6)
        };
        let copper = &measured.plated().holes;
        // Those without a stub, because they join nothing.
        let mut unjoined = 0;
        for row in &mut self.nets {
            row.vias = Some(0);
            row.hole_copper_mm3 = Some(0.0);
            row.vertical_length_mm = heights.as_ref().map(|_| 0.0);
        }
        // Copper that a component uses is not only the land of a via.
        let mut used: BTreeSet<usize> = BTreeSet::new();
        for (land, pieces) in self.lands().zip(&self.under) {
            if !self.is_of_via(land) {
                used.extend(pieces);
            }
        }
        let fabric = self.fabric;
        for barrel in &fabric.barrels {
            let Some(bore) = measured.bores.get(barrel.bore) else {
                continue;
            };
            let is_open = !bore.conflicts.net;
            let own = measured.hole_net(bore);
            let net = own.or_else(|| self.piece_nets.net_of(barrel.pieces()).filter(|_| is_open));
            let Some(row) = net.and_then(|n| self.nets.get_mut(n)) else {
                continue;
            };
            if !barrel.is_span_known {
                self.unknown_spans += 1;
            }
            if barrel.is_known {
                row.plated_holes += 1;
            } else {
                row.holes_of_unknown_plating += 1;
            }
            row.vias = row
                .vias
                .zip(barrel.is_via)
                .map(|(count, is_via)| count + usize::from(is_via));
            let ends = barrel.layers.first().zip(barrel.layers.last());
            let depths = ends.and_then(|(a, b)| Some([height(a.0)?, height(b.0)?]));
            // Without the layers that a wall reaches there is no way through it and no stub.
            let depths = depths.filter(|_| barrel.is_confirmed());
            let way = depths.map(|[a, b]| b - a);
            row.vertical_length_mm = row.vertical_length_mm.zip(way).map(|(a, b)| a + b);
            let copper = copper.get(barrel.bore).filter(|_| barrel.is_confirmed());
            let copper = copper.and_then(|c| Some(c.wall?.volume + c.cap?.volume));
            row.hole_copper_mm3 = row.hole_copper_mm3.zip(copper).map(|(a, b)| a + b);
            let Some([top, bottom]) = depths.filter(|_| barrel.is_via == Some(true)) else {
                continue;
            };
            let is_used = |pieces: &[usize]| {
                let mut pieces = pieces.iter();
                pieces.any(|p| used.contains(p) || !fabric.is_bare_land(*p, barrel.center))
            };
            let joined = barrel.layers.iter().filter(|(_, p)| is_used(p));
            let joined: Vec<f64> = joined.filter_map(|(l, _)| height(*l)).collect();
            let Some((first, last)) = joined.first().zip(joined.last()) else {
                unjoined += 1;
                continue;
            };
            let stub = (first - top).max(bottom - last);
            let is_longer = |old: &Located| stub > old.value;
            if row.max_via_stub_mm.as_ref().is_none_or(is_longer) {
                let at = barrel.center;
                row.max_via_stub_mm = Some(Located::new(stub, None, [at; 2], vec![bore.owner]));
            }
        }
        for row in &mut self.nets {
            let both = row.layer_copper_mm3.zip(row.hole_copper_mm3);
            row.copper_mm3 = both.map(|(a, b)| a + b);
        }
        self.unjoined = unjoined;
    }

    /// Tracks, and lines of the artwork that are no part of a land.
    fn conductors(&mut self) {
        let measured = self.measured;
        let board = measured.source;
        let records = board.fabrication.lands.iter();
        let of_lands: BTreeSet<usize> = records
            .flat_map(|r| {
                let first = match r.owner {
                    Owner::Graphic(i) => Some(i),
                    _ => None,
                };
                first.into_iter().chain(r.more.iter().copied())
            })
            .collect();
        let tracks = board.tracks.iter().enumerate().map(|(i, t)| {
            let owner = Owner::Track(i);
            (owner, t.layer, t.width, &t.shape, t.net)
        });
        let is_line = |g: &Graphic| !g.filled && !g.clear && g.keepout.is_none();
        let graphics = board.graphics.iter().enumerate();
        let graphics = graphics
            .filter(|(i, g)| is_line(g) && !of_lands.contains(i))
            .map(|(i, g)| (Owner::Graphic(i), g.layer, g.stroke.width, &g.shape, g.net));
        let mut thicknesses: BTreeMap<Layer, Option<f64>> = BTreeMap::new();
        for layer in measured.copper_layers() {
            let is_positive = !crate::plane::is_negative_plane(board, layer);
            if is_positive {
                thicknesses.insert(layer, measured.copper_thickness(layer));
            }
        }
        let mut open: BTreeSet<NetId> = BTreeSet::new();
        for (owner, layer, width, shape, net) in tracks.chain(graphics) {
            let Some(thickness) = thicknesses.get(&layer).filter(|_| width > 0) else {
                continue;
            };
            let Some((net, row)) = net.and_then(|n| Some((n, self.nets.get_mut(n)?))) else {
                continue;
            };
            let Some((length, ends)) = line(measured, layer, shape) else {
                continue;
            };
            // A dot of the pen is no conductor.
            if length <= 0.0 {
                continue;
            }
            row.routed_length_mm += length;
            let width = width as f64;
            let narrow = Located::new(width / 1e3, Some(layer), ends, vec![owner]);
            keep_least(&mut row.min_conductor_width_um, narrow);
            match thickness {
                Some(t) => {
                    let section = Located::new(width / 1e6 * t, Some(layer), ends, vec![owner]);
                    keep_least(&mut row.min_cross_section_mm2, section);
                }
                None => {
                    open.insert(net);
                }
            }
        }
        for net in open {
            if let Some(row) = self.nets.get_mut(net) {
                row.min_cross_section_mm2 = None;
            }
        }
    }

    fn clearances(&mut self, options: &DetailOptions) {
        let layers = self.measured.copper_layers().into_iter();
        let unknown = layers.filter(|l| self.measured.copper_area(*l).is_none());
        let none = Completeness::of(Some(options.stated_reach()), false, 0, 0);
        let none = none.leaving_out(unknown.count());
        for row in &mut self.nets {
            row.clearance_completeness = none;
        }
        for layer in self.measured.copper_layers() {
            let nets = self.measured.net_copper(layer);
            let known = || {
                nets.iter()
                    .filter_map(|(net, copper)| Some(((*net)?, copper)))
            };
            let edges = Edges::new(known());
            let has_other = known().nth(1).is_some();
            let shared = self.piece_nets.shared_nets(self.fabric, layer);
            let inside = overlaps(known().filter(|(net, _)| shared.contains(net)), &edges);
            // The least clearance of each net on the layers above bounds the search on this one.
            let of_net = |net: NetId| self.nets.get(net)?.min_clearance_um.as_ref();
            let rows: Vec<(NetId, &Region)> = known().collect();
            let gaps = jobs::run(rows.len(), |i| {
                let (net, copper) = rows[i];
                let old = of_net(net).map(|l| l.value / 1e3);
                let reach = old.unwrap_or(options.reach()).min(options.reach());
                let inside = inside.get(&net).copied();
                inside.or_else(|| edges.from_area(copper, reach, |tag| tag != net))
            });
            for ((net, _), gap) in rows.into_iter().zip(gaps) {
                let Some(row) = self.nets.get_mut(net) else {
                    continue;
                };
                let old = row.min_clearance_um.as_ref().map(|l| l.value / 1e3);
                if has_other {
                    // Beyond a value that was found already nothing is looked for.
                    let is_measured = gap.is_some() || old.is_some();
                    let on_layer = [usize::from(is_measured), usize::from(!is_measured)];
                    let on_layer = Completeness::of(None, is_measured, on_layer[0], on_layer[1]);
                    row.clearance_completeness = row.clearance_completeness.and(on_layer);
                }
                let Some(gap) = gap else {
                    continue;
                };
                if old.is_none_or(|old| gap.width < old) {
                    row.min_clearance_um = Some(Located::new(
                        gap.width * 1e3,
                        Some(layer),
                        [gap.from, gap.to].map(point),
                        Vec::new(),
                    ));
                    row.clearance_to = Some(gap.tag);
                }
            }
        }
    }

    /// Designated test points: lands that the source calls so, and places to test that are no pin of a part.
    fn test_points(&mut self) {
        /// The net, and the sides from which it can be reached.
        type Place = (Option<NetId>, [bool; 2]);
        type Key = (Option<Owner>, Option<usize>, Point);
        let mut places: BTreeMap<Key, Place> = BTreeMap::new();
        let mut lands: Vec<(Key, Side, &Land)> = Vec::new();
        for side in SIDES {
            let layer = Layer::outer_copper(side);
            for land in self.measured.lands(layer) {
                if land.function != Some(LandFunction::Test) {
                    continue;
                }
                let barrel = self.barrel_of(land);
                let is_pad = matches!(land.owner, Owner::Pad(_));
                let key = match barrel.filter(|_| !is_pad) {
                    Some(barrel) => (None, Some(barrel), Point::ZERO),
                    // Lands of artwork at one place on two sides are two, unless a hole joins them.
                    None => (Some(land.owner), None, land.position),
                };
                let on = || {
                    self.piece_nets
                        .net_of(self.fabric.under(layer, &land.region))
                };
                let place = places.entry(key).or_default();
                place.0 = place.0.or(land.net).or_else(on);
                place.1[side as usize] = true;
                lands.push((key, side, land));
            }
        }
        let boxes = lands.iter().map(|(_, _, land)| land.region.bounds());
        let filed = Boxes::new(boxes.enumerate());
        for point in &self.measured.source.test_points {
            if !point.designator.is_empty() || !point.pin.is_empty() {
                continue;
            }
            let sides = SIDES.map(|s| point.side.is_none_or(|own| own == s));
            let on = || {
                self.piece_nets
                    .net_of(self.pieces_at(point.position, &layers_of(point)))
            };
            let at @ [x, y] = millimetres(point.position);
            let is_there = |(_, side, land): &&(Key, Side, &Land)| {
                let is_near = land.position.distance(point.position) <= SAME_PLACE;
                sides[*side as usize] && (is_near || land.region.contains(at))
            };
            let near = filed.near([x, y, x, y], 0.0).filter_map(|i| lands.get(i));
            // The land says from which sides it can be reached.
            if let Some((key, _, _)) = near.into_iter().find(is_there) {
                let place = places.entry(*key).or_default();
                place.0 = place.0.or(point.net).or_else(on);
                continue;
            }
            let barrel = self.barrel_at(point.position);
            let key = match barrel.map(|b| (None, Some(b), Point::ZERO)) {
                Some(key) if places.contains_key(&key) => key,
                _ => (None, None, point.position),
            };
            let place = places.entry(key).or_default();
            place.0 = place.0.or(point.net).or_else(on);
            for (own, side) in place.1.iter_mut().zip(sides) {
                *own |= side;
            }
        }
        if !places.is_empty() {
            for row in &mut self.nets {
                row.test_points = Some(0);
                row.test_points_by_side = Some([0; 2]);
            }
        }
        let mut sums = [0; 2];
        for (net, sides) in places.values() {
            let count = sides.map(usize::from);
            sums = [sums[0] + count[0], sums[1] + count[1]];
            if let Some(row) = net.and_then(|n| self.nets.get_mut(n)) {
                row.test_points = row.test_points.map(|n| n + 1);
                let by_side = row.test_points_by_side.as_mut();
                for (sum, one) in by_side.into_iter().flatten().zip(count) {
                    *sum += one;
                }
            }
        }
        self.out.test_points = (!places.is_empty()).then_some(places.len());
        self.out.test_points_by_side = (!places.is_empty()).then_some(sums);
        for row in &mut self.nets {
            row.test_access = match row.test_points_by_side {
                None => TestAccess::Unknown,
                Some([0, 0]) => TestAccess::None,
                Some([_, 0]) => TestAccess::Top,
                Some([0, _]) => TestAccess::Bottom,
                Some(_) => TestAccess::Both,
            };
        }
    }

    fn finish(self) -> NetworkStatistics {
        let notes = self.notes();
        let nets = self.nets;
        let named = || nets.iter().filter(|n| is_named(n));
        let share = |access| {
            let own = named().filter(|n| n.test_access == access);
            Share::of(own.count(), named().count())
        };
        NetworkStatistics {
            named_nets: named().count(),
            test_access: TestAccessShares {
                top: share(TestAccess::Top),
                bottom: share(TestAccess::Bottom),
                both: share(TestAccess::Both),
                none: share(TestAccess::None),
                unknown: share(TestAccess::Unknown),
            },
            nets,
            notes,
            ..self.out
        }
    }

    fn notes(&self) -> Vec<Diagnostic> {
        let board = self.measured.source;
        let count =
            |which: &dyn Fn(&NetStatistics) -> bool| self.nets.iter().filter(|n| which(n)).count();
        let has_stack = copper_heights(self.measured).is_some();
        let unknown = self.fabric.barrels.iter().filter(|b| !b.is_known);
        let is_drawn =
            |g: &Graphic| g.layer.is_copper() && g.net.is_some() && !g.filled && !g.clear;
        let has_nets = !self.nets.is_empty();
        let copper = has_nets || self.out.anonymous.networks > 0;
        let once = usize::from;
        let found = [
            (
                once(!has_nets && copper),
                "no-nets",
                "The source has no nets, so networks are only counted.",
            ),
            (
                once(self.pins.found.is_empty() && copper),
                "no-pins",
                "The source has no pins of parts, so nets with one pin and isolated networks are unknown.",
            ),
            (
                self.measured
                    .bores
                    .iter()
                    .filter(|b| b.conflicts.net)
                    .count(),
                "conflicting-net",
                "The objects that describe one hole have different nets. It counts for none of them.",
            ),
            (
                self.pins.loose,
                "pin-without-copper",
                "No finished copper lies at a pin.",
            ),
            (
                once(!self.has_lands() && copper),
                "no-lands",
                "The source does not say which copper is a pad.",
            ),
            (
                count(&|n| n.vias.is_none()),
                "unnamed-holes",
                "The source does not say whether the plated holes of a net are vias, so its stubs are unknown too.",
            ),
            (
                unknown.count(),
                "unknown-plating",
                "The source does not say whether a hole is plated. What it joins is uncertain, and what the plating adds is \
                 unknown.",
            ),
            (
                self.unknown_spans,
                "unknown-span",
                "The source does not say which layers a hole or a back drill over it reaches. What it joins, its copper, \
                 the way through it and its stub are unknown.",
            ),
            (
                self.out
                    .uncertain_joins
                    .iter()
                    .filter(|j| j.networks > 1)
                    .count(),
                "uncertain-joins",
                "Whether a hole joins networks is not known. They count as apart, and as joined in the possible counts.",
            ),
            (
                self.unjoined,
                "unjoined-vias",
                "A via joins nothing, so nothing tells which part of it is a stub.",
            ),
            (
                once(has_nets && !has_stack),
                "copper-heights",
                "The source does not give the thickness of all layers, so there is no length through holes and no stub.",
            ),
            (
                count(&|n| n.layer_copper_mm3.is_none()),
                "copper-thickness",
                "The thickness of the copper on a layer of a net is unknown.",
            ),
            (
                count(&|n| n.hole_copper_mm3.is_none()),
                "hole-wall",
                "The copper in the holes of a net is unknown.",
            ),
            (
                board.graphics.iter().filter(|g| is_drawn(g)).count(),
                "drawn-lines",
                "Lines of the artwork count as conductors, whatever they were drawn for.",
            ),
            (
                once(has_nets && self.out.test_points.is_none()),
                "test-access",
                "The source designates no test points. Pins of a netlist are not counted as such.",
            ),
        ];
        notes(found)
    }
}

/// The area of a region whose shapes do not overlap.
fn merged_area(region: &Region) -> f64 {
    region.moments([0.0; 2]).area
}

/// A record this near to the middle of a land is at the same place, nanometres.
const SAME_PLACE: f64 = 10_000.0;

/// The depths of the middles of the copper layers. `None` when the source does not give the thickness of a layer that
/// counts.
fn copper_heights(measured: &Measurements<'_>) -> Option<Vec<(Layer, f64)>> {
    let mut slabs = measured.slabs(None).into_iter();
    let is_known = slabs.all(|s| s.thickness.is_some() || !s.entry.material.structural());
    let is_known = is_known && missing_dielectrics(&measured.source.stackup) == 0;
    is_known.then(|| stackup_copper_heights(measured.source))?
}

/// The nets whose copper lies in that of another one, and those others, each with a way of no length to the other. The
/// boundaries of the two can be far apart.
fn overlaps<'a>(
    nets: impl Iterator<Item = (NetId, &'a Region)>,
    edges: &Edges,
) -> BTreeMap<NetId, Gap> {
    let mut out = BTreeMap::new();
    for (net, copper) in nets {
        for piece in copper.pieces() {
            let Some(&place) = piece.rings().next().and_then(|r| r.first()) else {
                continue;
            };
            for other in edges.containing(place) {
                if other != net {
                    let gap = |tag| Gap {
                        width: 0.0,
                        from: place,
                        to: place,
                        tag,
                    };
                    out.entry(net).or_insert_with(|| gap(other));
                    out.entry(other).or_insert_with(|| gap(net));
                }
            }
        }
    }
    out
}
