//! The copper that plating adds outside the copper layers: walls and caps of holes, and edges.
//!
//! Mass and nets take it from here, so that the holes of all nets have the copper that the board has in them.

use std::collections::{BTreeMap, HashMap};

use super::Measurements;
use super::area::{Moments, Region, Xy};
use super::back_drills::Part;
use super::boxes::Boxes;
use super::holes::{Bore, row_of};
use super::solids::{self, Solid};
use crate::board::PlatedEdge;
use crate::layer::{Layer, LayerSpan, StackMaterial};
use crate::plane2d::nearest_on;

/// Less wall than this beside the copper of a layer is rounding, square millimetres.
const ROUNDING: f64 = 1e-6;

/// An area of the board with one stack.
pub(super) struct Section {
    /// The area with a stack of its own, by index. `None` for the stack of the board.
    pub region: Option<usize>,
    place: Place,
}

/// Where a section is.
enum Place {
    /// A part of a board with an outline.
    Board(Region),
    /// An area with a stack of its own on a board without an outline.
    Inside(Region),
    /// The rest of a board without an outline: all but the areas with a stack of their own.
    Outside(Region),
}

impl Section {
    /// All of the board with its own stack.
    pub fn whole(measured: &Measurements<'_>) -> Self {
        let board = measured.board.clone();
        Self {
            region: None,
            place: board.map_or_else(|| Place::Outside(Region::default()), Place::Board),
        }
    }

    /// The board there. `None` without an outline.
    pub fn board(&self) -> Option<&Region> {
        match &self.place {
            Place::Board(area) => Some(area),
            Place::Inside(_) | Place::Outside(_) => None,
        }
    }

    /// The part of an area in this section, without overlaps. Each place is in one section.
    pub fn clip(&self, region: &Region) -> Region {
        match &self.place {
            Place::Board(area) | Place::Inside(area) => region.within(area),
            Place::Outside(others) => region.clone().less(others).merged(),
        }
    }
}

/// The copper of one hole outside the layers.
#[derive(Clone, Copy)]
pub(super) struct HoleCopper {
    /// The wall, without the part in the copper of a layer. `None` when it is unknown.
    pub wall: Option<Solid>,
    /// The copper that closes the two ends, which is nothing without a cap. `None` when it is unknown.
    pub cap: Option<Solid>,
}

/// The copper at the height of one copper layer of a section.
#[derive(Clone, Copy)]
pub(super) struct FoilCopper {
    /// The copper of the layer, without the caps of holes.
    pub own: Moments,
    /// The walls and plated edges that are in it.
    pub shared: Moments,
}

/// What plating adds to a board.
pub(super) struct Plated {
    /// The place that all moments are about.
    pub origin: Xy,
    /// The stack of the board first. There is none without a stack-up.
    pub sections: Vec<Section>,
    /// One for each hole, in the order of `Measurements::bores`.
    pub holes: Vec<HoleCopper>,
    /// One for each plated edge. `None` when its thickness or its place is unknown.
    pub edges: Vec<Option<Solid>>,
    /// The copper on each plated edge, seen from above.
    pub bands: Vec<Region>,
    /// By number of the section and of the slab in it. A layer without a known area is not there.
    pub foils: BTreeMap<(usize, usize), FoilCopper>,
}

/// Whose copper a shape is.
#[derive(Clone, Copy)]
enum Item {
    Hole(usize),
    Edge(usize),
}

/// Plated copper that stands at the same heights.
struct Group {
    span: LayerSpan,
    /// The spans that back drills took away.
    removed: Vec<LayerSpan>,
    items: Vec<Item>,
    /// The copper seen from above.
    metal: Region,
}

/// The connected pieces of a part of a group, each with its item and its moments.
type Parts = Vec<(Item, Moments)>;

impl Group {
    /// Shares out an area of the group over its items. Where the copper of two holes overlaps, one of them has it, so
    /// that nothing counts twice.
    fn parts(
        &self,
        measured: &Measurements<'_>,
        filed: &Boxes,
        area: &Region,
        origin: Xy,
    ) -> Parts {
        let of = |piece: &Region| {
            let &place = piece.rings().next()?.first()?;
            let item = match self.items.first()? {
                Item::Edge(i) => Item::Edge(*i),
                Item::Hole(_) => {
                    let near = filed.near(piece.bounds(), ROUNDING);
                    let far = |i: usize| {
                        let bore = measured.bores.get(i);
                        bore.map_or(f64::INFINITY, |b| from_wall(b, place))
                    };
                    Item::Hole(near.min_by(|&a, &b| far(a).total_cmp(&far(b)))?)
                }
            };
            Some((item, piece.moments(origin)))
        };
        area.pieces().filter_map(|piece| of(&piece)).collect()
    }
}

/// How far a place is from the wall of a hole, millimetres.
fn from_wall(bore: &Bore, [x, y]: Xy) -> f64 {
    let [a, b] = nearest_on(bore.axis(), [x, y]);
    ((x - a).hypot(y - b) - bore.radius()).abs()
}

/// Holes filed with room for the copper around them.
fn filed(measured: &Measurements<'_>, items: &[Item]) -> Boxes {
    let boxes = items.iter().filter_map(|item| {
        let Item::Hole(i) = *item else {
            return None;
        };
        Some((i, measured.wall(measured.bores.get(i)?).outer.bounds()))
    });
    Boxes::new(boxes)
}

/// A sum that is unknown when a part of it is.
fn add(sum: &mut Option<Solid>, part: Option<Solid>) {
    *sum = sum.zip(part).map(|(mut sum, part)| {
        sum.add(&part, 1.0);
        sum
    });
}

impl Plated {
    pub fn of(measured: &Measurements<'_>) -> Self {
        let board = measured.source;
        let middle = measured.board.as_ref().map(Region::bounds);
        let origin = middle.map_or([0.0; 2], |b| {
            [f64::midpoint(b[0], b[2]), f64::midpoint(b[1], b[3])]
        });
        let has_stack = solids::has_stack(&board.stackup);
        let holes = measured.bores.iter().map(|bore| {
            let is_known = has_stack && measured.wall(bore).is_known;
            let is_closed = !bore.protection.capped || has_stack;
            HoleCopper {
                wall: is_known.then(Solid::default),
                cap: is_closed.then(Solid::default),
            }
        });
        let bands: Vec<Option<Region>> = edge_bands(measured);
        let is_open = |band: &Option<Region>| has_stack && band.is_some();
        let mut out = Self {
            origin,
            sections: Vec::new(),
            holes: holes.collect(),
            edges: bands
                .iter()
                .map(|b| is_open(b).then(Solid::default))
                .collect(),
            bands: bands.into_iter().map(Option::unwrap_or_default).collect(),
            foils: BTreeMap::new(),
        };
        if has_stack {
            out.sections = sections(measured);
            let groups = out.groups(measured);
            for number in 0..out.sections.len() {
                out.add_section(measured, number, &groups);
                out.add_caps(measured, number);
            }
        }
        out
    }

    /// The known walls and edges, by the layers that they pass.
    fn groups(&mut self, measured: &Measurements<'_>) -> Vec<Group> {
        let mut places: HashMap<(LayerSpan, Vec<LayerSpan>), usize> = HashMap::new();
        let mut groups: Vec<Group> = Vec::new();
        for (i, bore) in measured.bores.iter().enumerate() {
            let removed: Vec<LayerSpan> = measured.back_drills.over(bore).collect();
            let wall = measured.wall(bore);
            let Some(inner) = wall.inner.filter(|_| wall.is_known) else {
                continue;
            };
            let drilled = measured.back_drilled().hole(bore);
            if drilled.is_some_and(|d| d.cut.is_none()) {
                self.unknown_wall(i);
                continue;
            }
            let metal = wall.outer.less(&inner);
            if metal.is_empty() {
                continue;
            }
            // Its wall may pass other layers than the usual ones.
            let Some(span) = measured.hole_span(bore) else {
                self.unknown_wall(i);
                continue;
            };
            let place = places.entry((span, removed.clone()));
            let place = *place.or_insert_with(|| {
                groups.push(Group {
                    span,
                    removed,
                    items: Vec::new(),
                    metal: Region::default(),
                });
                groups.len() - 1
            });
            if let Some(group) = groups.get_mut(place) {
                group.items.push(Item::Hole(i));
                group.metal.add(metal);
            }
        }
        let edges = measured.source.plated_edges.iter().zip(&self.bands);
        groups.extend(edges.enumerate().map(|(i, (edge, band))| Group {
            span: edge.span,
            removed: Vec::new(),
            items: vec![Item::Edge(i)],
            metal: band.clone(),
        }));
        groups
    }

    /// The layers of a hole are unknown, or what back drills left of its wall.
    fn unknown_wall(&mut self, hole: usize) {
        if let Some(hole) = self.holes.get_mut(hole) {
            hole.wall = None;
        }
    }

    fn item(&mut self, item: Item) -> Option<&mut Option<Solid>> {
        match item {
            Item::Hole(i) => self.holes.get_mut(i).map(|h| &mut h.wall),
            Item::Edge(i) => self.edges.get_mut(i),
        }
    }

    /// Adds what stands in one section.
    fn add_section(&mut self, measured: &Measurements<'_>, number: usize, groups: &[Group]) {
        let Some(section) = self.sections.get(number) else {
            return;
        };
        let slabs = measured.slabs(section.region);
        let is_uniform = self.sections.len() == 1;
        let origin = self.origin;
        let mut foils: Vec<Option<Region>> = Vec::new();
        for slab in &slabs {
            let is_copper = slab.entry.material == StackMaterial::Copper;
            let layer = slab.entry.layer.filter(|_| is_copper);
            foils.push(layer.and_then(|l| foil(measured, l, section, is_uniform)));
        }
        for (at, foil) in foils.iter().enumerate() {
            if let Some(foil) = foil {
                let own = foil.moments(origin);
                let shared = Moments::default();
                self.foils.insert((number, at), FoilCopper { own, shared });
            }
        }
        for group in groups {
            let Some(section) = self.sections.get(number) else {
                return;
            };
            let metal = section.clip(&group.metal);
            if metal.is_rounding() {
                continue;
            }
            let filed = filed(measured, &group.items);
            let flat = group.parts(measured, &filed, &metal, origin);
            let passed = slabs.iter().zip(&foils).enumerate();
            let passed = passed.filter(|(_, (slab, _))| {
                slab.entry.material.structural() && slab.has_wall(group.span, &group.removed)
            });
            for (at, (slab, foil)) in passed {
                let is_copper = slab.entry.material == StackMaterial::Copper;
                // A layer that is not where its stack says has heights all the same, for its volume.
                let heights = slab.heights.or(slab.thickness.map(|t| [0.0, t]));
                let heights = heights.filter(|_| !is_copper || foil.is_some());
                let beside: Option<Parts> = foil.as_ref().map(|foil| {
                    let bare = metal.clone().less(foil).merged();
                    group.parts(measured, &filed, &bare, origin)
                });
                if let (Some(beside), Some(foil)) = (&beside, self.foils.get_mut(&(number, at))) {
                    let sum = |parts: &Parts| {
                        let none = Moments::default();
                        parts.iter().fold(none, |sum, (_, m)| sum.plus(*m, 1.0))
                    };
                    let shared = sum(&flat).plus(sum(beside), -1.0);
                    foil.shared = foil.shared.plus(shared, 1.0);
                }
                for &(item, moments) in beside.as_ref().unwrap_or(&flat) {
                    let part = heights.map(|z| Solid::prism(moments, z));
                    let is_nothing = part.is_none() && moments.area <= ROUNDING;
                    if let Some(sum) = self.item(item).filter(|_| !is_nothing) {
                        add(sum, part);
                    }
                }
            }
        }
    }

    /// Adds the caps of holes in one section. They lie inside the hole, flush with the outer faces of the copper.
    fn add_caps(&mut self, measured: &Measurements<'_>, number: usize) {
        let Some(section) = self.sections.get(number) else {
            return;
        };
        let slabs = measured.slabs(section.region);
        let cap = measured.source.plating.cap.filter(|&t| t > 0);
        let cap = cap.map(|t| t as f64 / 1e6);
        // By the part of the board and the ends that have a cap.
        let mut groups: Vec<((Part, [bool; 2]), Group)> = Vec::new();
        for (i, bore) in measured.bores.iter().enumerate() {
            if !bore.protection.capped {
                continue;
            }
            let inside = measured.inside(bore);
            if inside.cap_volume() == Some(0.0) {
                continue;
            }
            let is_known = inside.cap_volume().is_some();
            let place = inside.part.zip(inside.caps).filter(|_| is_known);
            let Some((key, inner)) = place.zip(measured.wall(bore).inner) else {
                if let Some(hole) = self.holes.get_mut(i) {
                    hole.cap = None;
                }
                continue;
            };
            let new = || {
                let group = Group {
                    span: key.0.layers,
                    removed: Vec::new(),
                    items: Vec::new(),
                    metal: Region::default(),
                };
                (key, group)
            };
            if let Some((_, group)) = row_of(&mut groups, |(k, _)| *k == key, new) {
                group.items.push(Item::Hole(i));
                group.metal.add(inner);
            }
        }
        for ((part, caps), group) in &groups {
            let area = section.clip(&group.metal);
            let filed = filed(measured, &group.items);
            let faces = part.faces(&slabs);
            for (item, flat) in group.parts(measured, &filed, &area, self.origin) {
                let part = cap.map(|t| {
                    // Without heights the volume is known all the same.
                    let [low, high] = faces.unwrap_or([0.0, t]);
                    let ends = [[high - t, high], [low, low + t]];
                    let mut sum = Solid::default();
                    for (end, is_there) in ends.into_iter().zip(caps) {
                        sum.add(&Solid::prism(flat, end), f64::from(*is_there));
                    }
                    sum
                });
                let Item::Hole(i) = item else {
                    continue;
                };
                if let Some(hole) = self.holes.get_mut(i) {
                    add(&mut hole.cap, part);
                }
            }
        }
    }
}

/// The areas with a stack of their own, after the rest of the board.
fn sections(measured: &Measurements<'_>) -> Vec<Section> {
    let mut rest = Section::whole(measured).place;
    let mut out = Vec::new();
    for (i, region) in solids::regional_stacks(measured.source) {
        let own = Region::polygon(&region.polygon, measured.options.tolerance);
        // Of areas that overlap the first one has the place.
        let (place, left) = match rest {
            Place::Board(board) => (
                Place::Board(board.within(&own)),
                Place::Board(board.less(&own).merged()),
            ),
            Place::Inside(others) | Place::Outside(others) => {
                let mut taken = others.clone();
                taken.add(own.clone());
                (
                    Place::Inside(own.less(&others)),
                    Place::Outside(taken.merged()),
                )
            }
        };
        out.push(Section {
            region: Some(i),
            place,
        });
        rest = left;
    }
    let of_board = Section {
        region: None,
        place: rest,
    };
    out.insert(0, of_board);
    out
}

/// The copper of a layer in a section, without the caps of holes.
fn foil(
    measured: &Measurements<'_>,
    layer: Layer,
    section: &Section,
    is_uniform: bool,
) -> Option<Region> {
    let copper = measured.copper_area(layer)?;
    let own = if is_uniform {
        copper.clone()
    } else {
        section.clip(copper)
    };
    let covered = measured.covered_holes(layer);
    if covered.is_empty() {
        Some(own)
    } else {
        Some(own.less(&covered).merged())
    }
}

/// The copper on each plated edge, seen from above. It lies inside the outline. `None` when its thickness or its place is
/// unknown.
fn edge_bands(measured: &Measurements<'_>) -> Vec<Option<Region>> {
    let board = measured.source;
    if board.plated_edges.is_empty() {
        return Vec::new();
    }
    let holes = measured.all_holes(|b| b.drill.plated);
    let band = |edge: &PlatedEdge| {
        let path = solids::edge_path(measured, edge)?;
        let thickness = edge.thickness.or(board.plating.edge).filter(|&t| t > 0)?;
        let width = thickness.saturating_mul(2);
        let band = Region::stroke(&path, width, measured.options.tolerance);
        Some(band.within(measured.board.as_ref()?).less(&holes))
    };
    board.plated_edges.iter().map(band).collect()
}

impl Measurements<'_> {
    /// The openings of holes that the finished copper of a layer runs over. That copper is their caps.
    pub(super) fn covered_holes(&self, layer: Layer) -> Region {
        let subtracts = self.options.subtract_holes;
        self.all_holes(|b| b.span.contains(layer) && !(subtracts && b.opens(layer)))
    }
}
