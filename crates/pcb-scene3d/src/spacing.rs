//! The shortest clearance and the shortest creepage distance between two nets of a board, in 3D.
//!
//! *Clearance* is the shortest way through air: over a face of the board, through an open hole or slot, or
//! around an edge. *Creepage* is the shortest way over the surface of the board: along a face and around the
//! openings in it, down the wall of a hole or down an edge. Copper inside the board has neither where nothing
//! opens it. The *gap* is the shortest straight distance between the copper of the two nets on any layers,
//! through whatever is between them.
//!
//! Solder mask counts as absent. [`SpacingFinder`] looks at the bare board, and [`Surroundings`] also at packages,
//! housings and other boards. Copper of other nets counts as bare surface;
//! [`SpacingPath::over`] names the nets that a creepage path runs over.
//!
//! ```
//! use ecad_model::board::{Board, Net, Track};
//! use ecad_model::geometry::{Contour, Point, Shape, mm};
//! use ecad_model::layer::Layer;
//! use pcb_scene3d::spacing::{SpacingFinder, SpacingOptions};
//!
//! let line = |net, y| Track {
//!     net: Some(net),
//!     ..Track::new(
//!         Layer::TOP_COPPER,
//!         mm(1.0),
//!         Shape::Line { start: Point::from_mm(5.0, y), end: Point::from_mm(15.0, y) },
//!     )
//! };
//! let mut board = Board::new(2);
//! board.outlines = vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 20.0))];
//! board.nets = vec![Net::new("L"), Net::new("N")];
//! board.tracks = vec![line(0, 5.0), line(1, 11.0)];
//! // A slot of 1 mm between the two, longer than they are.
//! board.cutouts = vec![Contour::rect(Point::from_mm(3.0, 7.5), Point::from_mm(17.0, 8.5))];
//!
//! let finder = SpacingFinder::new(&board, &SpacingOptions::default());
//! let spacing = finder.between(0, 1).unwrap();
//! assert!((spacing.clearance.unwrap().length - 5.0).abs() < 1e-6);
//! // Around the end of the slot: twice from a round end of a track to a corner of the slot, and its width.
//! let around = 2.0 * (2.0_f64.hypot(2.5) - 0.5) + 1.0;
//! assert!((spacing.creepage.unwrap().length - around).abs() < 0.01);
//! ```

mod air;
mod bodies;
mod over;
mod plan;
mod rim;
mod skin;
mod sleeve;
mod span;

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ecad_model::Board;
use ecad_model::board::NetId;
use ecad_model::layer::{Layer, Side};
use ecad_model::plane::lacks_fill;
use ecad_model::plane2d::{along, distance, less, ring_contains};
use i_overlay::core::overlay_rule::OverlayRule;

use crate::analysis::solids::{
    Rings, Slab, area_of, builder, by_net, is_closed, is_erased, metal, positive, ring_region,
    slab_range, slabs, within,
};
use crate::analysis::{AnalysisOptions, Origin};
use crate::drills::{Bore, is_through};
use crate::edges::{Band, SAME_LINE, segments};
use crate::jobs;
use crate::levels::Levels;
use crate::mesh::{Xy, ring_area, triangulated};
use crate::nearest::{Box3, Soup, V3};
use crate::regions::{Section, is_built};
use crate::surface::{Region, around, bounds, clipped, combine, overlaps, wind};
use crate::sweep::Flat;
use crate::{Builder, SceneOptions, copper};
use plan::{End, Field, Space, Wall, bridged, edges, flat, without_hairs};
use rim::{Crossing, Leg, Level, Rim, Stop, Stretch, crossing, drop_of};
use span::Spans;

pub use bodies::{BodyPath, BodySpacing, Conductor, On, SpacingEnd, Surroundings, pieces};

/// What ends a search before it is done, if anything.
#[derive(Clone, Copy, Default)]
struct Halt<'a>(Option<&'a AtomicBool>);

impl Halt<'_> {
    fn is_set(self) -> bool {
        self.0.is_some_and(|flag| flag.load(Ordering::Relaxed))
    }
}

/// How to look for the shortest ways.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct SpacingOptions {
    /// Largest distance of a chord from its arc, millimetres. The default is 0.001.
    pub tolerance: f64,
    /// Slots, notches and holes narrower than this do not make a creepage path longer: it crosses them in a
    /// straight line, as IEC 60664-1 has it for its distance X. That is 0.25, 1 or 1.5 mm for the pollution
    /// degrees 1, 2 and 3. The default is 0, which follows every wall.
    pub bridged: f64,
}

impl Default for SpacingOptions {
    fn default() -> Self {
        Self {
            tolerance: 0.001,
            bridged: 0.0,
        }
    }
}

/// A shortest way between two nets.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SpacingPath {
    /// Its length, millimetres. 0 where the copper of the two nets touches.
    pub length: f64,
    /// Its corners from the first net to the second: x and y in board millimetres, and the height above the
    /// middle of the board.
    pub points: Vec<V3>,
    /// The copper layer at each end. `None` for copper on the wall of a hole or on an edge.
    pub layers: [Option<Layer>; 2],
    /// The other nets whose copper a creepage path runs over, and `None` for copper without a net. As that copper
    /// conducts, what counts to a standard are the ways between it and the two nets.
    pub over: Vec<Option<NetId>>,
}

/// What a [`Spacing`] does not take into account, or takes from a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum SpacingNote {
    /// The board has no outline: its edge is the box around what is on it.
    NoOutline,
    /// The stack-up does not give all heights, and some are the usual ones.
    AssumedHeights,
    /// Areas with a stack of their own count with the heights and layers of the rest of the board.
    StackRegions,
    /// A zone of one of the nets has no stored fill, so its copper is missing.
    ZoneWithoutFill {
        /// By index in [`Board::zones`].
        zone: usize,
    },
}

/// The shortest ways between two nets.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Spacing {
    /// The nets, as they were asked for.
    pub nets: [NetId; 2],
    /// The straight distance between their copper, through anything. `None` when a net has no copper.
    pub gap: Option<SpacingPath>,
    /// The way through air. `None` when no air reaches one of them.
    pub clearance: Option<SpacingPath>,
    /// The way over the surface of the board. `None` when a net does not come to the surface, or
    /// when the two are on boards that do not hang together.
    pub creepage: Option<SpacingPath>,
    /// What was left out or assumed.
    pub notes: Vec<SpacingNote>,
}

/// An opening through the board, or all that is around it.
struct Void {
    space: Space,
    /// The rims in it, by index in [`SpacingFinder::rims`].
    rims: Vec<usize>,
}

/// An opening that ends inside the board.
struct Pit {
    /// The lowest and the highest place of it.
    heights: [f64; 2],
    ring: Vec<Xy>,
    is_plated: bool,
    /// Whether no way goes down into it: see [`Pit::is_deep`].
    is_idle: bool,
}

impl Pit {
    /// Whether it goes through all of a tier.
    fn is_in(&self, tier: &Tier) -> bool {
        let middle = f64::midpoint(tier.bottom, tier.top);
        self.heights[0] < middle && middle < self.heights[1]
    }

    /// Whether the way down and up again is longer than any around it.
    fn is_deep(&self) -> bool {
        let round: f64 = segments(&self.ring).map(|[a, b]| distance(a, b)).sum();
        round / 2.0 <= 2.0 * (self.heights[1] - self.heights[0])
    }
}

/// The laminate between two heights with the same openings all the way.
struct Tier {
    bottom: f64,
    top: f64,
    area: Region,
    /// The edges of the area.
    walls: Soup,
    /// What is filled of its openings, as they are narrow.
    filled: Vec<Arc<Space>>,
}

/// Copper that shows in the wall below a rim.
struct Strip {
    rim: usize,
    /// By index in [`Copper::sheets`].
    sheet: usize,
    /// The lowest and the highest place of it on the wall.
    heights: [f64; 2],
    /// Whether it comes up to copper on the faces.
    faces: [bool; 2],
    /// Where it begins and ends along the rim.
    stretches: Vec<Stretch>,
}

/// The copper of one net at one height.
struct Sheet {
    bottom: f64,
    top: f64,
    layer: Option<Layer>,
    region: Region,
    edges: Soup,
}

/// The copper of one net.
struct Copper {
    net: NetId,
    sheets: Vec<Sheet>,
    /// The edges of all of them.
    edges: Soup,
    /// The copper on the top and the bottom face.
    areas: [Region; 2],
    /// Its edges.
    faces: [Soup; 2],
    /// The same divided among [`SpacingFinder::faces`].
    parts: [Vec<Soup>; 2],
    /// What shows in the walls of openings through the board and at its edge.
    strips: Vec<Strip>,
    /// For each rim the strips below it, by index in [`Self::strips`].
    at_rims: BTreeMap<usize, Vec<usize>>,
    /// Where copper inside the board shows, seen from above: the parts of walls with a strip that comes to no face, and
    /// the openings that end inside the board and that no way goes down into.
    shown: Soup,
}

/// The surface of a part of the board in the frame of its scene.
#[derive(Default)]
struct Surface {
    triangles: Vec<[V3; 3]>,
    walls: Vec<WallBelow>,
}

impl Surface {
    /// Adds a wall below all others, or makes the one that it goes on from longer.
    fn add_wall(&mut self, ring: &Vec<Xy>, [bottom, top]: [f64; 2], tier: usize) {
        let around = bounds(std::slice::from_ref(ring));
        let is_above = |wall: &&mut WallBelow| {
            let is_near = |a: f64, b: f64| (a - b).abs() <= SAME_LINE;
            let is_around = |(a, b): (Flat, Flat)| a.iter().zip(b).all(|(a, b)| is_near(*a, b));
            is_near(wall.heights[0], top)
                && wall.around.zip(around).is_some_and(is_around)
                && is_same_ring(&wall.ring, ring)
        };
        if let Some(above) = self.walls.iter_mut().find(is_above) {
            above.heights[0] = bottom;
            return;
        }
        self.walls.push(WallBelow {
            ring: ring.clone(),
            around,
            heights: [bottom, top],
            tier,
        });
    }
}

/// Whether two rings have the same points in the same order, from whichever on.
fn is_same_ring(a: &[Xy], b: &[Xy]) -> bool {
    let is_near = |p: Xy, q: Xy| distance(p, q) <= SAME_LINE;
    let Some(first) = a.first() else {
        return b.is_empty();
    };
    let Some(shift) = b.iter().position(|p| is_near(*first, *p)) else {
        return false;
    };
    let same = b.iter().cycle().skip(shift);
    a.len() == b.len() && a.iter().zip(same).all(|(p, q)| is_near(*p, *q))
}

/// The wall of an opening, or the edge of the board, as far down as it stays the same.
struct WallBelow {
    ring: Vec<Xy>,
    /// The box around the ring.
    around: Option<Flat>,
    /// The lowest and the highest place of it.
    heights: [f64; 2],
    /// The highest one that it is in, by index in [`SpacingFinder::tiers`].
    tier: usize,
}

/// Asks one board for the ways between its nets. What does not depend on the nets is made once.
pub struct SpacingFinder<'a> {
    board: &'a Board,
    asked: SpacingOptions,
    options: AnalysisOptions,
    scene: SceneOptions,
    section: Section<'a>,
    slabs: Vec<Slab>,
    bores: Vec<Bore>,
    bands: Vec<Band>,
    /// The area of the board on each face, less the openings there.
    areas: [Region; 2],
    /// The same as places to go over: one for each part of the board that hangs together.
    faces: [Vec<Space>; 2],
    /// The heights of the faces, under the copper.
    heights: [f64; 2],
    rims: Vec<Rim>,
    /// For each rim the parts of the faces that end there.
    homes: Vec<[Option<usize>; 2]>,
    voids: Vec<Void>,
    /// The area of the board less the openings through all of it.
    through: Region,
    /// Those openings as they were drilled.
    holes: Region,
    /// The openings that end inside the board.
    pits: Vec<Pit>,
    /// See [`Self::layer_area`].
    layer_areas: OnceLock<Vec<Arc<Region>>>,
    /// See [`Self::tiers`] and [`Self::solids`].
    tiers: OnceLock<Vec<Tier>>,
    solids: OnceLock<Vec<Space>>,
    /// See [`Self::fillings`].
    fillings: OnceLock<Vec<Arc<Space>>>,
    /// The rims that an opening which ends inside the board cuts into, so that the wall below is not whole.
    cut_rims: BTreeSet<usize>,
    /// The edges of the openings that end inside the board and that a way may go down into, and the rims that they
    /// cut into.
    blind: Soup,
    /// The edges of the others that are not plated: they can show inner copper.
    bare: Soup,
    /// The scene's origin, board millimetres.
    origin: Xy,
    notes: Vec<SpacingNote>,
    /// See [`Self::copper`].
    known: Mutex<Vec<Arc<Copper>>>,
    halt: Halt<'a>,
}

#[cfg(test)]
thread_local! {
    /// How many times the copper of a net was put together on this thread.
    static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many nets a [`SpacingFinder`] keeps the copper of: enough for a list of nets against one or two others.
const NETS_KEPT: usize = 4;

/// The part that a point is in: the innermost one whose outline holds it.
fn home_of(spaces: &[Space], p: Xy) -> Option<usize> {
    if spaces.len() == 1 {
        return Some(0);
    }
    let outlines = spaces.iter().enumerate();
    let holding = outlines.filter_map(|(i, s)| {
        let outline = s.walls.first()?;
        outline
            .holds(p)
            .then(|| (i, ring_area(&outline.ring).abs()))
    });
    holding.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

/// Whether narrow openings count as filled.
fn is_bridging(options: &SpacingOptions) -> bool {
    options.bridged > 0.0 && options.bridged.is_finite()
}

fn nearer(best: &mut Option<SpacingPath>, found: SpacingPath) {
    if best.as_ref().is_none_or(|b| found.length < b.length) {
        *best = Some(found);
    }
}

fn length_of(best: Option<&SpacingPath>) -> f64 {
    best.map_or(f64::INFINITY, |b| b.length)
}

/// A point of `inner` that is in `outer`, for areas whose edges do not cross.
fn covered(outer: &Region, inner: &Region) -> Option<Xy> {
    let boxes = outer.iter().map(|shape| bounds(&shape[..1]));
    let outer: Vec<_> = (outer.iter().zip(boxes))
        .map(|(shape, around)| (shape, around, OnceCell::new()))
        .collect();
    let corners = inner.iter().filter_map(|shape| shape.first()?.first());
    corners.copied().find(|&p| {
        let at = [p[0], p[1], p[0], p[1]];
        let mut near = (outer.iter()).filter(|(_, b, _)| b.is_some_and(|b| overlaps(&b, &at)));
        near.any(|(shape, _, rings)| rings.get_or_init(|| Rings::of(*shape)).contain(p))
    })
}

impl<'a> SpacingFinder<'a> {
    /// Prepares a board.
    pub fn new(board: &'a Board, options: &SpacingOptions) -> Self {
        let tolerance = positive(options.tolerance, SpacingOptions::default().tolerance);
        let analysis = AnalysisOptions {
            tolerance,
            ..AnalysisOptions::default()
        };
        let scene = SceneOptions {
            tolerance,
            ..SceneOptions::default()
        };
        let b = builder(board, &scene, &analysis);
        let area = b.board_area();
        let levels: Levels = b.board_levels;
        let section = Section {
            region: None,
            index: None,
            stack: copper::stack(board, &levels),
            levels,
            area,
        };
        let (slabs, findings) = slabs(board, &section, analysis.foil);
        let bores = b.drills(&section.stack);
        let (bands, _) = b.bands(&section.area);

        let last = slabs.len().saturating_sub(1);
        let heights = [Side::Top, Side::Bottom].map(|s| levels.laminate(s));
        let mut openings: [Region; 3] = Default::default();
        let mut pits: Vec<Pit> = Vec::new();
        for bore in bores.iter().filter(|b| !is_closed(b.protection)) {
            let is_all = is_through(bore.span);
            let Some((from, to)) = slab_range(bore.span, &section.stack, &slabs, is_all) else {
                continue;
            };
            let reaches = [from == 0, to == last, from == 0 && to == last];
            if reaches[0] != reaches[1] {
                let (low, high) = if reaches[0] {
                    (slabs[to].bottom.max(heights[1]), heights[0])
                } else {
                    (heights[1], slabs[from].top.min(heights[0]))
                };
                // One through an outer foil alone opens no laminate.
                if high - low <= SAME_LINE {
                    continue;
                }
                pits.push(Pit {
                    heights: [low, high],
                    ring: bore.ring.clone(),
                    is_plated: bore.clearance.is_some(),
                    is_idle: false,
                });
            }
            for (openings, _) in openings.iter_mut().zip(reaches).filter(|(_, r)| *r) {
                openings.push(vec![bore.ring.clone()]);
            }
        }
        let [top, bottom, through] = openings
            .each_ref()
            .map(|o| clipped(section.area.clone(), &section.area, o));
        let areas = [top, bottom];
        // Most boards have the same openings on both faces.
        let mut filled: Option<Region> = None;
        let faces = [0, 1].map(|side| {
            let area = &areas[side];
            if is_bridging(options) && (side == 0 || areas[0] != areas[1]) {
                filled = Some(bridged(area, options.bridged, tolerance));
            }
            let shapes = filled.as_ref().unwrap_or(area).iter();
            shapes.map(|shape| Space::over(shape)).collect::<Vec<_>>()
        });
        let rings = through.iter().flatten().filter(|r| r.len() > 2);
        let rims: Vec<Rim> = rings.map(|r| Rim::new(r.clone())).collect();
        let homes = rims
            .iter()
            .map(|rim| [0, 1].map(|side| home_of(&faces[side], rim.at(0.0))))
            .collect();
        let (cut_rims, is_met) = rims_cut(&rims, &pits);
        let is_met = is_met.into_iter().zip(meeting(&pits));
        for (pit, (is_cutting, is_meeting)) in pits.iter_mut().zip(is_met) {
            pit.is_idle = pit.is_deep() && !is_cutting && !is_meeting;
        }
        let of = |is_idle: bool| pits.iter().filter(move |p| p.is_idle == is_idle);
        let cut = cut_rims.iter().map(|i| rims[*i].ring());
        let blind = edges(of(false).map(|pit| &pit.ring).chain(cut));
        let bare = edges(of(true).filter(|p| !p.is_plated).map(|pit| &pit.ring));
        let mut notes = Vec::new();
        if b.limit.is_none() {
            notes.push(SpacingNote::NoOutline);
        }
        if !findings.is_empty() {
            notes.push(SpacingNote::AssumedHeights);
        }
        if board.stack_regions.iter().any(is_built) {
            notes.push(SpacingNote::StackRegions);
        }
        let origin = b.scene.origin;
        Self {
            board,
            asked: *options,
            options: analysis,
            slabs,
            bores,
            bands,
            areas,
            faces,
            heights,
            rims,
            homes,
            voids: voids(&through),
            through,
            holes: openings[2].clone(),
            pits,
            layer_areas: OnceLock::new(),
            tiers: OnceLock::new(),
            solids: OnceLock::new(),
            fillings: OnceLock::new(),
            cut_rims,
            blind,
            bare,
            origin: [origin.x as f64 / 1e6, origin.y as f64 / 1e6],
            notes,
            section,
            scene,
            known: Mutex::default(),
            halt: Halt::default(),
        }
    }

    /// Ends a search soon after another thread sets `flag`. What [`Self::between`] gives then is of no use: look at the
    /// flag before you take it.
    pub fn stop_by(&mut self, flag: &'a AtomicBool) {
        self.halt = Halt(Some(flag));
    }

    /// What is around each opening, from the top down. Openings that end inside the board make more than one.
    fn tiers(&self) -> &[Tier] {
        self.tiers.get_or_init(|| {
            let area = &self.section.area;
            let mut tiers = tiers(area, &self.through, self.heights, &self.holes, &self.pits);
            for tier in tiers.iter_mut().filter(|_| is_bridging(&self.asked)) {
                tier.filled = self.filled_in(tier);
            }
            tiers
        })
    }

    /// The parts of the board that hang together.
    fn solids(&self) -> &[Space] {
        let of = || self.through.iter().map(|s| Space::over(s)).collect();
        self.solids.get_or_init(of)
    }

    /// How far over its faces a part lies that stands on the board: on the copper, the solder mask and the paste.
    fn coat(&self) -> f64 {
        let levels = &self.section.levels;
        let coats = [Side::Top, Side::Bottom].map(|s| (levels.seat(s) - levels.laminate(s)).abs());
        coats[0].max(coats[1])
    }

    /// The shortest ways between two nets. `None` when they are the same or not both on the board.
    pub fn between(&self, first: NetId, second: NetId) -> Option<Spacing> {
        let count = self.board.nets.len();
        if first == second || first >= count || second >= count {
            return None;
        }
        let nets = [first, second];
        let b = builder(self.board, &self.scene, &self.options);
        let [from, to] = nets.map(|net| self.copper(&b, net));
        let (from, to) = (&*from, &*to);
        if self.halt.is_set() {
            return None;
        }
        let mut creepage = self.creepage(from, to);
        let mut clearance = self.clearance(from, to);
        if self.halt.is_set() {
            return None;
        }
        if self.has_more(from, to, length_of(creepage.as_ref())) {
            [clearance, creepage] = Surroundings::on_one_board(self, nets, [clearance, creepage]);
        }
        if let Some(path) = &mut creepage {
            path.over = self.crossed(&b, path, &nets);
        }
        Some(Spacing {
            nets,
            gap: self.gap(from, to, length_of(clearance.as_ref())),
            clearance,
            creepage,
            notes: self.notes_for(&nets),
        })
    }

    /// Whether there can be ways of less than `limit` that go over more than one wall, or down into an opening that
    /// ends inside the board. Those on the faces and by one rim are found without this.
    fn has_more(&self, from: &Copper, to: &Copper, limit: f64) -> bool {
        // Copper that comes up to a face has all its ways from there. A way ends on the edge of copper, so it is no shorter
        // than the distance to the nearest edge, seen from above.
        let is_by_wall =
            |own: &Copper, other: &Copper| own.shown.nearest_in(&other.edges, limit).is_some();
        if is_by_wall(from, to) || is_by_wall(to, from) {
            return true;
        }
        let near = |copper: &Copper| {
            let near = copper.edges.nearest_in(&self.blind, limit);
            near.map(|n| n.distance)
        };
        !self.blind.is_empty() && near(from).zip(near(to)).is_some_and(|(a, b)| a + b < limit)
    }

    /// The boxes around the copper of two nets in the frame of the board's scene. `None` when one has none.
    fn boxes(&self, nets: [NetId; 2]) -> Option<[Box3; 2]> {
        let b = builder(self.board, &self.scene, &self.options);
        let [top, bottom] = self.heights;
        let [a, b] = nets.map(|net| self.copper(&b, net).edges.bounds());
        let high = |(low, high): Box3| ([low[0], low[1], bottom], [high[0], high[1], top]);
        Some([high(a?), high(b?)])
    }

    /// What is left out or assumed when these nets are asked for.
    fn notes_for(&self, nets: &[NetId]) -> Vec<SpacingNote> {
        let mut notes = self.notes.clone();
        for (zone, z) in self.board.zones.iter().enumerate() {
            if z.net.is_some_and(|n| nets.contains(&n)) && lacks_fill(self.board, z) {
                notes.push(SpacingNote::ZoneWithoutFill { zone });
            }
        }
        notes
    }

    /// A point of the scene in board millimetres.
    fn place(&self, [x, y]: Xy, z: f64) -> V3 {
        [x + self.origin[0], y + self.origin[1], z]
    }

    /// The copper layer on a face. `None` for a bare one.
    fn outer_layer(&self, side: usize) -> Option<Layer> {
        let foils = self.slabs.iter().filter_map(|s| s.foil);
        let mut foils = foils.filter_map(|foil| self.section.stack.get(foil));
        let foil = foils.find(|f| f.face.is_some_and(|s| s as usize == side))?;
        Some(foil.layer)
    }

    /// The copper of a net on foils, on the walls of its holes and on edges. That of the nets asked for last is kept. The
    /// board is borrowed for as long as that, so it stays as it was.
    fn copper(&self, b: &Builder<'_>, net: NetId) -> Arc<Copper> {
        let known = || self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(copper) = take_kept(&mut known(), |copper| copper.net == net) {
            return copper;
        }
        let made = Arc::new(self.copper_of(b, net));
        keep(&mut known(), Arc::clone(&made), NETS_KEPT);
        made
    }

    fn band_range(&self, band: &Band) -> Option<(usize, usize)> {
        slab_range(
            band.span,
            &self.section.stack,
            &self.slabs,
            is_through(band.span),
        )
    }

    fn copper_of(&self, b: &Builder<'_>, net: NetId) -> Copper {
        #[cfg(test)]
        MADE.set(MADE.get() + 1);
        let stack = &self.section.stack;
        let area = &self.section.area;
        // What goes through several slabs, with the first and the last of them.
        let mut pillars: Vec<((usize, usize), Region)> = Vec::new();
        for bore in &self.bores {
            let Some(outer) = bore
                .clearance
                .as_ref()
                .filter(|_| bore.hole.net(self.board) == Some(net))
            else {
                continue;
            };
            if let Some(range) = slab_range(bore.span, stack, &self.slabs, false) {
                let hole = ring_region(&bore.ring);
                let is_filled = bore.protection.capped;
                let hole = if is_filled { Region::new() } else { hole };
                pillars.push((range, clipped(ring_region(outer), area, &hole)));
            }
        }
        for band in self.bands.iter().filter(|b| b.net == Some(net)) {
            if let Some(range) = self.band_range(band) {
                pillars.push((range, band.region.clone()));
            }
        }
        let sheet_of = |i: usize| -> Option<(Option<usize>, Sheet)> {
            let slab = self.slabs.get(i)?;
            let foil = slab.foil.and_then(|f| stack.get(f))?;
            let own = by_net(self.board, foil, |n| n == Some(net)).remove(&(false, Some(net)));
            let mut drawn = Region::new();
            if let Some(origins) = own {
                let objects = origins.into_iter().map(|o| (o, area_of(b, foil, o)));
                let objects: Vec<_> = objects.collect();
                let is_erased = is_erased(self.board, foil.layer);
                drawn = metal(b, foil, area, Some(net), &objects, is_erased);
            }
            let side = foil.face.map(|s| s as usize);
            if side.is_some() {
                let through = pillars.iter().filter(|(range, _)| within(*range, i));
                drawn.extend(through.flat_map(|(_, region)| region.clone()));
            }
            if drawn.is_empty() {
                return None;
            }
            let open = match side {
                Some(side) => &self.areas[side],
                None => self.layer_area(i),
            };
            let region = clipped_near(drawn, open);
            let sheet = Sheet {
                bottom: slab.bottom,
                top: slab.top,
                layer: Some(foil.layer),
                edges: edges(region.iter().flatten()),
                region,
            };
            Some((side, sheet))
        };
        let made = jobs::run(self.slabs.len(), sheet_of);
        let mut areas = [Region::new(), Region::new()];
        let mut faces = [Soup::default(), Soup::default()];
        let mut sheets = Vec::new();
        for (side, sheet) in made.into_iter().flatten() {
            if let Some(side) = side {
                areas[side] = sheet.region.clone();
                faces[side] = sheet.edges.clone();
            }
            sheets.push(sheet);
        }
        let mut by_range: BTreeMap<(usize, usize), Region> = BTreeMap::new();
        for (range, region) in pillars {
            by_range.entry(range).or_default().extend(region);
        }
        sheets.extend(by_range.into_iter().map(|((first, last), region)| Sheet {
            bottom: self.slabs[last].bottom,
            top: self.slabs[first].top,
            layer: None,
            edges: edges(region.iter().flatten()),
            region,
        }));
        sheets.retain(|s| !s.edges.is_empty());
        let parts = [0, 1].map(|side| {
            let spaces = &self.faces[side];
            if spaces.len() == 1 {
                return vec![faces[side].clone()];
            }
            let mut parts: Vec<Vec<&Vec<Xy>>> = vec![Vec::new(); spaces.len()];
            for shape in &areas[side] {
                let corner = shape.first().and_then(|ring| ring.first());
                if let Some(home) = corner.and_then(|&p| home_of(spaces, p)) {
                    parts[home].extend(shape);
                }
            }
            parts.into_iter().map(edges).collect()
        });
        // Either takes a while for a net with planes on many layers.
        let edges_of_all = OnceLock::new();
        let all = || edges(sheets.iter().flat_map(|s| s.region.iter().flatten()));
        let strips = jobs::run(2, |i| {
            if i == 0 {
                return self.strips(&sheets);
            }
            edges_of_all.get_or_init(all);
            Vec::new()
        });
        let edges = edges_of_all.into_inner().unwrap_or_else(all);
        let strips: Vec<Strip> = strips.into_iter().flatten().collect();
        Copper {
            net,
            shown: self.shown(&sheets, &strips),
            at_rims: by_rim(&strips),
            strips,
            edges,
            sheets,
            areas,
            faces,
            parts,
        }
    }

    /// See [`Copper::shown`].
    fn shown(&self, sheets: &[Sheet], strips: &[Strip]) -> Soup {
        let [top, bottom] = self.heights;
        let inner = strips.iter().filter(|s| s.faces == [false; 2]);
        let mut found: Vec<[V3; 3]> = Vec::new();
        for strip in inner {
            let rim = &self.rims[strip.rim];
            // Each stretch is on one side of the ring.
            found.extend(strip.stretches.iter().map(|&(from, to)| {
                let [a, b] = [from, to].map(|at| flat(rim.at(at)));
                [a, b, b]
            }));
        }
        let is_inner = |s: &&Sheet| s.top < top - SAME_LINE && bottom + SAME_LINE < s.bottom;
        for sheet in sheets.iter().filter(is_inner) {
            if sheet.edges.nearest_in(&self.bare, SAME_LINE).is_none() {
                continue;
            }
            let bare = self.pits.iter().filter(|p| p.is_idle && !p.is_plated);
            for pit in bare.map(|pit| edges([&pit.ring])) {
                if sheet.edges.nearest_in(&pit, SAME_LINE).is_some() {
                    found.extend((0..pit.len() as u32).map(|i| pit.at(i)));
                }
            }
        }
        Soup::new(found)
    }

    /// What shows in the walls below the rims.
    fn strips(&self, sheets: &[Sheet]) -> Vec<Strip> {
        let [top, bottom] = self.heights;
        let mut found: Vec<Strip> = Vec::new();
        // Walls that are plated come first, as they hide the edges of planes of their net.
        let mut order: Vec<usize> = (0..sheets.len()).collect();
        order.sort_by_key(|i| sheets[*i].layer.is_some());
        // By rim, with whether the whole ring is plated.
        let mut plated: BTreeMap<usize, Vec<(usize, bool)>> = BTreeMap::new();
        for sheet in order {
            let of = &sheets[sheet];
            let heights = [of.bottom.max(bottom), of.top.min(top)];
            let ends = [
                top - heights[1] <= SAME_LINE,
                heights[0] - bottom <= SAME_LINE,
            ];
            let is_flat = heights[1] - heights[0] <= SAME_LINE;
            // An outer foil is on the face and not on the wall.
            if is_flat && ends != [false; 2] {
                continue;
            }
            for (rim, ring) in self.rims.iter().enumerate() {
                let hiding = plated.get(&rim).filter(|_| of.layer.is_some());
                let hiding = hiding.into_iter().flatten();
                let hiding = hiding.filter_map(|(i, is_whole)| Some((found.get(*i)?, *is_whole)));
                let hiding = hiding.filter(|(wall, _)| {
                    wall.heights[0] <= heights[0] + SAME_LINE
                        && heights[1] - SAME_LINE <= wall.heights[1]
                });
                let hiding: Vec<(&Strip, bool)> = hiding.collect();
                if hiding.iter().any(|(_, is_whole)| *is_whole) {
                    continue;
                }
                let Some(stretches) = ring.stretches(&of.edges) else {
                    continue;
                };
                let is_on = |(wall, _): &(&Strip, bool)| {
                    let edges = &sheets[wall.sheet].edges;
                    let is_at = |at| edges.is_within(flat(ring.at(at)), SAME_LINE);
                    (stretches.iter())
                        .all(|(a, b)| is_at(*a) && is_at(*b) && is_at(f64::midpoint(*a, *b)))
                };
                if hiding.iter().any(is_on) {
                    continue;
                }
                if of.layer.is_none() {
                    let is_whole = ring.is_covered(&stretches);
                    plated.entry(rim).or_default().push((found.len(), is_whole));
                }
                found.push(Strip {
                    rim,
                    sheet,
                    heights,
                    faces: [0, 1].map(|side| ends[side] && self.outer_layer(side).is_some()),
                    stretches,
                });
            }
        }
        found
    }

    /// The area of the board in a slab inside it, less the holes through that, also those that are closed. Slabs with the
    /// same holes share it.
    fn layer_area(&self, slab: usize) -> &Region {
        let all = self.layer_areas.get_or_init(|| {
            let stack = &self.section.stack;
            let ranges = self
                .bores
                .iter()
                .map(|bore| slab_range(bore.span, stack, &self.slabs, is_through(bore.span)));
            let ranges: Vec<_> = ranges.collect();
            let cut_in = |slab: usize| -> Vec<bool> {
                let is_cut = |r: &Option<(usize, usize)>| r.is_some_and(|r| within(r, slab));
                ranges.iter().map(is_cut).collect()
            };
            let mut known: Vec<(Vec<bool>, Arc<Region>)> = Vec::new();
            let mut area_of = |slab: usize| {
                let cut = cut_in(slab);
                if let Some((_, area)) = known.iter().find(|(own, _)| *own == cut) {
                    return Arc::clone(area);
                }
                let holes = self.bores.iter().zip(&cut).filter(|(_, is_cut)| **is_cut);
                let holes: Region = holes.map(|(bore, _)| vec![bore.ring.clone()]).collect();
                let area = &self.section.area;
                let area = Arc::new(clipped(area.clone(), area, &holes));
                known.push((cut, Arc::clone(&area)));
                area
            };
            (0..self.slabs.len()).map(&mut area_of).collect()
        });
        &all[slab]
    }

    /// The box around the board in the frame of its scene, turned inside out when it has no area.
    fn outline(&self) -> Flat {
        let rings = self.rims.iter().map(|r| r.edges.bounds());
        let nothing = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        rings.flatten().fold(nothing, |b, (low, high)| {
            [
                b[0].min(low[0]),
                b[1].min(low[1]),
                b[2].max(high[0]),
                b[3].max(high[1]),
            ]
        })
    }

    /// The upper and the lower sides of the copper of a net as triangles in the frame of the board's scene.
    fn sheets_of(copper: &Copper) -> Vec<[V3; 3]> {
        let mut found = Vec::new();
        for sheet in &copper.sheets {
            for z in [sheet.top, sheet.bottom] {
                flat_triangles(&mut found, &sheet.region, z, true);
            }
        }
        found
    }

    /// The copper of a net that shows, on the faces and on walls, in the same frame.
    fn shown_of(&self, copper: &Copper) -> [Vec<[V3; 3]>; 2] {
        let mut faces = Vec::new();
        let mut walls = Vec::new();
        for side in 0..2 {
            flat_triangles(
                &mut faces,
                &copper.areas[side],
                self.heights[side],
                side == 0,
            );
        }
        for sheet in &copper.sheets {
            for tier in self.tiers() {
                let (low, high) = (sheet.bottom.max(tier.bottom), sheet.top.min(tier.top));
                if high - low <= SAME_LINE {
                    continue;
                }
                for [a, b] in sheet.region.iter().flatten().flat_map(|r| segments(r)) {
                    let middle = [0, 1].map(|i| f64::midpoint(a[i], b[i]));
                    if tier.walls.is_within(flat(middle), SAME_LINE) {
                        walls.extend(panel(a, b, low, high));
                    }
                }
            }
        }
        [faces, walls]
    }

    /// The spans across the narrow openings of the faces, within a box. They can carry creepage but have no material
    /// and make no joint with a body in the opening.
    fn bridges_within(&self, limits: Option<Flat>) -> Vec<[V3; 3]> {
        let mut found = Vec::new();
        for side in 0..2 {
            let filled = self.faces[side].iter().map(Space::rings).collect();
            let spans = combine(&filled, &self.areas[side], OverlayRule::Difference);
            let spans = cut(&spans, limits);
            flat_triangles(&mut found, &spans, self.heights[side], side == 0);
        }
        found
    }

    /// The parts of the board that hang together, or what is in a box of them. The sides of the box close them where it
    /// cuts. The outlines of `copper` become edges on the faces.
    fn surfaces_within(&self, limits: Option<Flat>, copper: &[&Copper]) -> Vec<Surface> {
        let mut found: Vec<Surface> = Vec::new();
        found.resize_with(self.solids().len(), Surface::default);
        let mut add = |area: &Region, z: f64, up: bool| {
            for shape in area {
                let corner = shape.first().and_then(|ring| ring.first());
                let solid = corner.and_then(|p| home_of(self.solids(), *p));
                if let Some(found) = solid.and_then(|i| found.get_mut(i)) {
                    flat_triangles(&mut found.triangles, std::slice::from_ref(shape), z, up);
                }
            }
        };
        let areas: Vec<Region> = self.tiers().iter().map(|t| cut(&t.area, limits)).collect();
        for (side, area) in [areas.first(), areas.last()].into_iter().enumerate() {
            let Some(area) = area else {
                continue;
            };
            let z = self.heights[side];
            let own: Region = copper.iter().flat_map(|c| c.areas[side].clone()).collect();
            if own.is_empty() {
                add(area, z, side == 0);
            } else {
                add(&clipped(own.clone(), area, &Region::new()), z, side == 0);
                add(&clipped(area.clone(), area, &own), z, side == 0);
            }
        }
        // The floors of the openings that end inside the board.
        for (tiers, [above, below]) in self.tiers().array_windows::<2>().zip(areas.array_windows())
        {
            let z = tiers[1].top;
            add(&combine(below, above, OverlayRule::Difference), z, true);
            add(&combine(above, below, OverlayRule::Difference), z, false);
        }
        for (i, (tier, area)) in self.tiers().iter().zip(&areas).enumerate() {
            for shape in area {
                let corner = shape.first().and_then(|ring| ring.first());
                let solid = corner.and_then(|p| home_of(self.solids(), *p));
                let Some(found) = solid.and_then(|i| found.get_mut(i)) else {
                    continue;
                };
                let sides = shape.iter().flat_map(|ring| segments(ring));
                let sides = sides.flat_map(|[a, b]| panel(a, b, tier.bottom, tier.top));
                found.triangles.extend(sides);
                for ring in shape.iter().filter(|ring| ring.len() > 2) {
                    found.add_wall(ring, [tier.bottom, tier.top], i);
                }
            }
        }
        found
    }

    /// The gap is no longer than the `known` clearance, which keeps the search short.
    fn gap(&self, from: &Copper, to: &Copper, known: f64) -> Option<SpacingPath> {
        let apart = |a: &Sheet, b: &Sheet| (a.bottom - b.top).max(b.bottom - a.top).max(0.0);
        let pairs = from
            .sheets
            .iter()
            .flat_map(|a| to.sheets.iter().map(move |b| (a, b)));
        let mut pairs: Vec<_> = pairs.map(|(a, b)| (apart(a, b), a, b)).collect();
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best = None;
        for (height, a, b) in pairs {
            let least = length_of(best.as_ref()).min(known + SAME_LINE);
            if height >= least {
                break;
            }
            let most = (least * least - height * height).max(0.0).sqrt();
            let found = a.edges.nearest_in(&b.edges, most);
            let is_met = found.is_some_and(|n| n.distance <= 0.0);
            let inside = || covered(&a.region, &b.region).or_else(|| covered(&b.region, &a.region));
            let (flat, p, q) = match (if is_met { None } else { inside() }, found) {
                (Some(p), _) => (0.0, p, p),
                (None, Some(n)) => (n.distance, [n.a[0], n.a[1]], [n.b[0], n.b[1]]),
                (None, None) => continue,
            };
            // At the faces that look at each other, or halfway up where both are at one height.
            let (z, w) = if a.bottom > b.top {
                (a.bottom, b.top)
            } else if b.bottom > a.top {
                (a.top, b.bottom)
            } else {
                let z = f64::midpoint(a.bottom.max(b.bottom), a.top.min(b.top));
                (z, z)
            };
            nearer(
                &mut best,
                SpacingPath {
                    length: flat.hypot(height),
                    points: vec![self.place(p, z), self.place(q, w)],
                    layers: [a.layer, b.layer],
                    over: Vec::new(),
                },
            );
        }
        best
    }

    /// The levels of a net at some rims: its copper on the two faces, with how that reaches the rims, and what
    /// shows in the walls.
    fn levels<'c, 'f: 'c>(
        &self,
        copper: &'c Copper,
        faces: [Option<(&'c Soup, Leg<'c, 'f>)>; 2],
        rims: &[usize],
    ) -> Vec<Level<'c, 'f>> {
        let faces = faces.into_iter().enumerate().filter_map(|(side, face)| {
            let (copper, leg) = face?;
            Some(Level {
                heights: [self.heights[side]; 2],
                faces: [side == 0, side == 1],
                layer: self.outer_layer(side),
                copper,
                leg,
                marks: Vec::new(),
            })
        });
        let mut levels: Vec<_> = faces.collect();
        // A sheet that shows at several rims is one level.
        let mut walls: BTreeMap<usize, Level<'c, 'f>> = BTreeMap::new();
        let here = rims.iter().filter_map(|rim| copper.at_rims.get(rim));
        let mut here: Vec<usize> = here.flatten().copied().collect();
        here.sort_unstable();
        for strip in here.iter().filter_map(|i| copper.strips.get(*i)) {
            let sheet = &copper.sheets[strip.sheet];
            let level = walls.entry(strip.sheet).or_insert_with(|| Level {
                heights: strip.heights,
                faces: strip.faces,
                layer: sheet.layer,
                copper: &sheet.edges,
                leg: Leg::Wall,
                marks: Vec::new(),
            });
            let ends = strip.stretches.iter().flat_map(|(from, to)| [*from, *to]);
            level.marks.extend(ends.map(|at| (strip.rim, at)));
        }
        levels.extend(walls.into_values());
        levels
    }

    /// A way of no length where copper of one net lies in that of the other on a face, or in the wall of an open hole.
    fn overlap(&self, from: &Copper, to: &Copper) -> Option<SpacingPath> {
        let on_face = (0..2).find_map(|side| {
            let (a, b) = (&from.areas[side], &to.areas[side]);
            let p = covered(a, b).or_else(|| covered(b, a))?;
            Some(SpacingPath {
                length: 0.0,
                points: vec![self.place(p, self.heights[side])],
                layers: [self.outer_layer(side); 2],
                over: Vec::new(),
            })
        });
        on_face.or_else(|| {
            let back = || {
                self.in_wall(to, from).map(|path| SpacingPath {
                    layers: [path.layers[1], path.layers[0]],
                    ..path
                })
            };
            self.in_wall(from, to).or_else(back)
        })
    }

    /// A way of no length where copper of `other` runs into the plating of an open hole of `own`. The air of the hole and the
    /// surface in it reach that.
    fn in_wall(&self, own: &Copper, other: &Copper) -> Option<SpacingPath> {
        let stack = &self.section.stack;
        let bores = self.bores.iter().filter(|b| !is_closed(b.protection));
        let bores = bores.filter(|b| b.hole.net(self.board) == Some(own.net));
        for bore in bores {
            let Some(outer) = &bore.clearance else {
                continue;
            };
            let range = slab_range(bore.span, stack, &self.slabs, is_through(bore.span));
            let Some((first, last)) = range.filter(|r| r.0 == 0 || r.1 + 1 == self.slabs.len())
            else {
                continue;
            };
            let Some([x0, y0, x1, y1]) = bounds(std::slice::from_ref(outer)) else {
                continue;
            };
            let middle = [f64::midpoint(x0, x1), f64::midpoint(y0, y1)];
            let reach = distance(middle, [x1, y1]);
            if !other.edges.is_within(flat(middle), reach + SAME_LINE) {
                continue;
            }
            let heights = [self.slabs[last].bottom, self.slabs[first].top];
            let plating = clipped(
                ring_region(outer),
                &self.section.area,
                &ring_region(&bore.ring),
            );
            let wall = edges(plating.iter().flatten());
            for sheet in &other.sheets {
                let (low, high) = (sheet.bottom.max(heights[0]), sheet.top.min(heights[1]));
                if high - low <= SAME_LINE {
                    continue;
                }
                let met = wall.nearest_in(&sheet.edges, SAME_LINE);
                let met = met.map(|n| [n.a[0], n.a[1]]);
                let Some(p) = met.or_else(|| covered(&plating, &sheet.region)) else {
                    continue;
                };
                let z = f64::midpoint(low, high).clamp(self.heights[1], self.heights[0]);
                return Some(SpacingPath {
                    length: 0.0,
                    points: vec![self.place(p, z)],
                    layers: [None, sheet.layer],
                    over: Vec::new(),
                });
            }
        }
        None
    }

    fn clearance(&self, from: &Copper, to: &Copper) -> Option<SpacingPath> {
        let mut best = self.overlap(from, to);
        for side in 0..2 {
            let (a, b) = (&from.faces[side], &to.faces[side]);
            if let Some(n) = a.nearest_in(b, f64::INFINITY) {
                let z = self.heights[side];
                let ends = [n.a, n.b].map(|p| self.place([p[0], p[1]], z));
                let path = SpacingPath {
                    length: n.distance,
                    points: ends.into(),
                    layers: [self.outer_layer(side); 2],
                    over: Vec::new(),
                };
                nearer(&mut best, path);
            }
        }
        for void in &self.voids {
            if self.halt.is_set() {
                break;
            }
            let [starts, ends] = [from, to].map(|copper| {
                let faces = copper.faces.each_ref();
                let faces = faces.map(|f| (!f.is_empty()).then_some((f, Leg::Air)));
                self.levels(copper, faces, &void.rims)
            });
            if starts.is_empty() || ends.is_empty() {
                continue;
            }
            let limit = length_of(best.as_ref());
            let rims: Vec<_> = void.rims.iter().map(|&i| (i, &self.rims[i])).collect();
            let least = |levels: &[Level<'_, '_>]| least_to(levels, &rims, limit);
            let legs = least(&starts).zip(least(&ends));
            if legs.is_none_or(|(a, b)| a + b + drop_of(&starts, &ends) >= limit) {
                continue;
            }
            let run = |a: &Stop, b: &Stop, most: f64| {
                if void.space.bar(a.at, b.at).is_none() {
                    return Some(distance(a.at, b.at));
                }
                let field = Field::new(&void.space, End::Point(a.at), End::Point(b.at), most);
                field.reach(b.at, most).map(|(cost, _)| cost)
            };
            let Some(found) = crossing(&rims, &starts, &ends, limit, &run) else {
                continue;
            };
            let [a, b] = found.stops;
            let field = Field::new(
                &void.space,
                End::Point(a.at),
                End::Point(b.at),
                f64::INFINITY,
            );
            let way = field.reach(b.at, f64::INFINITY);
            let mut between = way.map_or_else(Vec::new, |(_, from)| field.way(from));
            between.push(b.at);
            let run: Vec<f64> = between
                .array_windows()
                .map(|&[p, q]| distance(p, q))
                .collect();
            let whole: f64 = run.iter().sum();
            let mut done = 0.0;
            let mut bends = Vec::new();
            for (p, long) in between.iter().skip(1).zip(&run) {
                done += long;
                bends.push((*p, done / whole));
            }
            bends.pop();
            nearer(&mut best, self.path(&found, [&starts, &ends], &bends));
        }
        best
    }

    /// The corners of a way by the rims. `bends` are those between its two stops, with the part of the way
    /// between them that is behind each.
    fn path(
        &self,
        found: &Crossing,
        levels: [&[Level<'_, '_>]; 2],
        bends: &[(Xy, f64)],
    ) -> SpacingPath {
        let [a, b] = [0, 1].map(|end| &levels[end][found.levels[end]]);
        let [p, q] = found.stops.map(|s| s.at);
        let mut points: Vec<V3> = Vec::new();
        let [from, to] = a.nearest_heights(b);
        points.extend(a.way(p).into_iter().map(|p| self.place(p, from)));
        points.push(self.place(p, from));
        let height = |part: f64| from + (to - from) * part;
        points.extend(bends.iter().map(|&(p, part)| self.place(p, height(part))));
        points.push(self.place(q, to));
        points.extend(b.way(q).into_iter().rev().map(|p| self.place(p, to)));
        points.dedup_by(|a, b| crate::math::distance(*a, *b) < 1e-9);
        SpacingPath {
            length: found.cost,
            points,
            layers: [a.layer, b.layer],
            over: Vec::new(),
        }
    }

    fn creepage(&self, from: &Copper, to: &Copper) -> Option<SpacingPath> {
        let mut best = self.overlap(from, to);
        // The ways over each part of the faces from one net towards the other, for all that is asked below.
        let fields = [(from, to), (to, from)].map(|(copper, other)| {
            [0, 1].map(|side| {
                let parts = self.faces[side].iter().zip(&copper.parts[side]);
                let field = |(space, edges)| {
                    Field::new(
                        space,
                        End::Edges(edges),
                        End::Edges(&other.edges),
                        f64::INFINITY,
                    )
                };
                parts.map(field).collect::<Vec<_>>()
            })
        });
        for side in 0..2 {
            for (part, field) in fields[0][side].iter().enumerate() {
                if self.halt.is_set() {
                    return None;
                }
                let (a, b) = (&from.parts[side][part], &to.parts[side][part]);
                let limit = length_of(best.as_ref());
                if a.is_empty() || b.is_empty() {
                    continue;
                }
                if let Some((length, way)) = field.to_edges(a, b, limit) {
                    let z = self.heights[side];
                    let path = SpacingPath {
                        length,
                        points: way.into_iter().map(|p| self.place(p, z)).collect(),
                        layers: [self.outer_layer(side); 2],
                        over: Vec::new(),
                    };
                    nearer(&mut best, path);
                }
            }
        }
        // The copper of a net on the faces that end at a rim, with the ways over them.
        let nets = [from, to];
        let on_faces = |net: usize, rim: usize| {
            [0, 1].map(|side| {
                let part = self.homes[rim][side]?;
                let copper = &nets[net].parts[side][part];
                (!copper.is_empty()).then(|| (copper, Leg::Face(&fields[net][side][part])))
            })
        };
        // The rims with the least that a way by them can cost, and what one by some of their places does.
        let mut open: Vec<(f64, f64, usize)> = Vec::new();
        for (i, rim) in self.rims.iter().enumerate() {
            if self.halt.is_set() {
                return None;
            }
            if self.cut_rims.contains(&i) {
                continue;
            }
            let limit = length_of(best.as_ref());
            let [starts, ends] = [0, 1].map(|net| self.levels(nets[net], on_faces(net, i), &[i]));
            let drop = drop_of(&starts, &ends);
            let rims = [(i, rim)];
            let legs = least_to(&starts, &rims, limit).zip(least_to(&ends, &rims, limit));
            if let Some((a, b)) = legs.filter(|(a, b)| a + b + drop < limit) {
                let by = rim.least_by([&from.edges, &to.edges]);
                open.push((by, a + b + drop, i));
            }
        }
        // A good way early on leaves little to look at after it.
        open.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        for (_, least, i) in open {
            if self.halt.is_set() {
                return None;
            }
            let limit = length_of(best.as_ref());
            if least >= limit {
                continue;
            }
            let rim = &self.rims[i];
            let [starts, ends] = [0, 1].map(|net| self.levels(nets[net], on_faces(net, i), &[i]));
            let spans = Spans::new(rim, self.fillings());
            let run = |a: &Stop, b: &Stop, most: f64| spans.run(rim, [a.along, b.along], most);
            if let Some(found) = crossing(&[(i, rim)], &starts, &ends, limit, &run) {
                let [a, b] = &found.stops;
                let bends = spans.corners(rim, [a.along, b.along]);
                nearer(&mut best, self.path(&found, [&starts, &ends], &bends));
            }
        }
        best
    }

    /// What is filled of the openings through the board and of the notches at its edge, as they are narrow.
    fn fillings(&self) -> &[Arc<Space>] {
        self.fillings.get_or_init(|| {
            if !is_bridging(&self.asked) {
                return Vec::new();
            }
            let sides = if self.pits.is_empty() { 1 } else { 2 };
            let of = |side: usize| {
                let filled = self.faces[side].iter().map(Space::rings).collect();
                fillings(&filled, &self.through, self.options.tolerance)
            };
            // Most of them are on both faces.
            let mut known = HashSet::new();
            let key = |filling: &Arc<Space>| -> Vec<[u64; 2]> {
                let points = filling.rings().into_iter().flatten();
                points.map(|p| p.map(f64::to_bits)).collect()
            };
            let all = (0..sides).flat_map(of);
            all.filter(|filling| known.insert(key(filling))).collect()
        })
    }

    /// The same between two heights, with the openings that end inside the board.
    fn filled_in(&self, tier: &Tier) -> Vec<Arc<Space>> {
        let pits = self.pits.iter().filter(|p| !p.is_idle && p.is_in(tier));
        let pits: Region = pits.map(|p| vec![p.ring.clone()]).collect();
        if pits.is_empty() {
            return self.fillings().to_vec();
        }
        let area = clipped(self.through.clone(), &self.through, &pits);
        let filled = bridged(&area, self.asked.bridged, self.options.tolerance);
        fillings(&filled, &area, self.options.tolerance)
    }

    /// The shortest creepage on the board alone, also by several walls where openings are bridged. What is on the board
    /// can be in the way of it.
    fn best_creepage(&self, from: &Copper, to: &Copper) -> Option<SpacingPath> {
        let known = self.creepage(from, to);
        if !is_bridging(&self.asked) || !self.has_more(from, to, length_of(known.as_ref())) {
            return known;
        }
        let [_, creepage] = Surroundings::on_one_board(self, [from.net, to.net], [None, known]);
        creepage
    }

    /// The other nets whose copper is under a creepage path.
    fn crossed(&self, b: &Builder<'_>, path: &SpacingPath, nets: &[NetId]) -> Vec<Option<NetId>> {
        let is_other = |net: Option<NetId>| !net.is_some_and(|n| nets.contains(&n));
        let mut found = BTreeSet::new();
        let mut points: Vec<(Xy, f64)> = path
            .points
            .iter()
            .map(|p| ([p[0] - self.origin[0], p[1] - self.origin[1]], p[2]))
            .collect();
        // Touching nets have a single point, which can itself be on other copper.
        if let [point] = &points[..] {
            points.push(*point);
        }
        for side in 0..2 {
            let layer = self.outer_layer(side);
            let Some(foil) = self.section.stack.iter().find(|f| Some(f.layer) == layer) else {
                continue;
            };
            let z = self.heights[side];
            let (way, starts) = projected(&points, z, z);
            let Some(([x0, y0, _], [x1, y1, _])) = way.bounds() else {
                continue;
            };
            // Two lines that cross are some rounding apart.
            let limits = [
                x0 - SAME_LINE,
                y0 - SAME_LINE,
                x1 + SAME_LINE,
                y1 + SAME_LINE,
            ];
            for ((_, net), origins) in by_net(self.board, foil, is_other) {
                if found.contains(&net) {
                    continue;
                }
                let is_under = |origin: &Origin| {
                    self.reach_of(b, *origin)
                        .is_some_and(|a| overlaps(&a, &limits))
                        && runs_over(&way, &starts, &area_of(b, foil, *origin))
                };
                if origins.iter().any(is_under) {
                    found.insert(net);
                }
            }
        }
        for band in &self.bands {
            if !is_other(band.net) || found.contains(&band.net) {
                continue;
            }
            let Some((first, last)) = self.band_range(band) else {
                continue;
            };
            let (way, starts) = projected(&points, self.slabs[last].bottom, self.slabs[first].top);
            if !way.is_empty() && runs_over(&way, &starts, &band.region) {
                found.insert(band.net);
            }
        }
        // The wall that it goes down may be that of a plated hole.
        for [p, q] in points.array_windows::<2>() {
            if (p.1 - q.1).abs() <= SAME_LINE {
                continue;
            }
            let plated = self.bores.iter().filter(|b| b.clearance.is_some());
            for bore in plated {
                let near = bounds(std::slice::from_ref(&bore.ring));
                let at = around(p.0, SAME_LINE);
                if near.is_some_and(|b| overlaps(&b, &at))
                    && edges([&bore.ring]).is_within(flat(p.0), SAME_LINE)
                {
                    found.insert(bore.hole.net(self.board));
                }
            }
        }
        found.into_iter().filter(|net| is_other(*net)).collect()
    }

    /// A box around an object of the board, in scene millimetres.
    fn reach_of(&self, b: &Builder<'_>, origin: Origin) -> Option<Flat> {
        let (area, pen) = match origin {
            Origin::Pad(i) => return Some(b.pad_bounds(self.board.pads.get(i)?)),
            Origin::Via(i) => return Some(b.via_bounds(self.board.vias.get(i)?)),
            Origin::Zone(i) => (self.board.zones.get(i)?.outline.bbox(), 0),
            Origin::Track(i) => {
                let track = self.board.tracks.get(i)?;
                (track.shape.bbox(), track.width)
            }
            Origin::Graphic(i) => {
                let graphic = self.board.graphics.get(i)?;
                (graphic.shape.bbox(), graphic.stroke.width)
            }
            Origin::Hole(_) | Origin::Text(_) | Origin::PlatedEdge(_) | Origin::StackRow(_) => {
                return None;
            }
        };
        let ([x0, y0], [x1, y1]) = (b.xy(area.min), b.xy(area.max));
        let pen = pen.max(0) as f64 / 1e6;
        Some([x0 - pen, y0 - pen, x1 + pen, y1 + pen])
    }
}

/// A slanted way can cross an edge above or below its plating. Keep only the part of each leg
/// between the two heights before looking down on it.
fn projected(points: &[(Xy, f64)], low: f64, high: f64) -> (Soup, Vec<Xy>) {
    let mut starts = Vec::new();
    let legs = points.array_windows().filter_map(|&[p, q]| {
        let ((a, z), (b, h)) = if p.1 <= q.1 { (p, q) } else { (q, p) };
        if h < low - SAME_LINE || z > high + SAME_LINE {
            return None;
        }
        let at = |height: f64| along(a, less(b, a), (height.clamp(z, h) - z) / (h - z));
        let start = if z < low - SAME_LINE { at(low) } else { a };
        let end = if h > high + SAME_LINE { at(high) } else { b };
        starts.push(start);
        Some([flat(start), flat(end), flat(end)])
    });
    (Soup::new(legs), starts)
}

/// A leg wholly inside a shape meets none of its edges.
fn runs_over(way: &Soup, starts: &[Xy], area: &Region) -> bool {
    way.nearest_in(&edges(area.iter().flatten()), SAME_LINE)
        .is_some()
        || area.iter().any(|shape| {
            let rings = Rings::of(shape);
            starts.iter().any(|&p| rings.contain(p))
        })
}

/// The parts that `filled` has more than `area`. Rounding and the chords of an arc leave thinner ones beside the walls of wide
/// openings, which are left out.
fn fillings(filled: &Region, area: &Region, tolerance: f64) -> Vec<Arc<Space>> {
    let is_wide = |shape: &Vec<Vec<Xy>>| {
        let long = |ring: &Vec<Xy>| -> f64 {
            let next = ring.iter().cycle().skip(1);
            ring.iter().zip(next).map(|(a, b)| distance(*a, *b)).sum()
        };
        let around: f64 = shape.iter().map(long).sum();
        let holes: f64 = shape.iter().skip(1).map(|ring| ring_area(ring).abs()).sum();
        let area = shape.first().map_or(0.0, |ring| ring_area(ring).abs()) - holes;
        area > tolerance / 2.0 * around
    };
    let all = combine(filled, area, OverlayRule::Difference);
    let found = jobs::run(all.len(), |i| {
        let shape = &all[i];
        if is_wide(shape) {
            return vec![shape.clone()];
        }
        // The filled corner of a wide opening can have such a thin part along the whole wall, which makes it look thin.
        let mut parts = without_hairs(shape);
        parts.retain(is_wide);
        parts
    });
    let found = found.iter().flatten();
    found.map(|shape| Arc::new(Space::over(shape))).collect()
}

/// Adds a flat area as triangles that look up or down.
fn flat_triangles(found: &mut Vec<[V3; 3]>, area: &[Vec<Vec<Xy>>], z: f64, up: bool) {
    for shape in area {
        triangulated(shape, &mut |corners, triangles| {
            let corner = |i: u32| corners.get(i as usize).map(|[x, y]| [*x, *y, z]);
            found.extend(triangles.as_chunks::<3>().0.iter().filter_map(|t| {
                let [a, b, c] = [corner(t[0])?, corner(t[1])?, corner(t[2])?];
                let is_up = ring_area(&[a, b, c].map(|p| [p[0], p[1]])) > 0.0;
                Some(if is_up == up { [a, b, c] } else { [a, c, b] })
            }));
        });
    }
}

/// The part of some shapes that is in an area. Openings of the area that are at none of them are not looked at: a board can
/// have ten thousand of them.
fn clipped_near(mut shapes: Region, area: &Region) -> Region {
    let boxes = shapes.iter().filter_map(|shape| bounds(shape));
    let boxes = boxes.map(|[x0, y0, x1, y1]| [flat([x0, y0]), flat([x1, y1]), flat([x1, y1])]);
    let boxes = Soup::new(boxes);
    let is_near = |ring: &Vec<Xy>| {
        bounds(std::slice::from_ref(ring)).is_some_and(|around| {
            let meets =
                |(low, high): &(V3, V3)| overlaps(&[low[0], low[1], high[0], high[1]], &around);
            let end = boxes.search(meets, |own, _| {
                let own = [own[0][0], own[0][1], own[1][0], own[1][1]];
                if overlaps(&own, &around) {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            });
            end.is_break()
        })
    };
    let near = area.iter().map(|shape| {
        let rings = shape
            .iter()
            .enumerate()
            .filter(|(i, ring)| *i == 0 || is_near(ring));
        rings.map(|(_, ring)| ring.clone()).collect()
    });
    let near: Region = near.collect();
    wind(&mut shapes);
    combine(&shapes, &near, OverlayRule::Intersect)
}

/// The part of an area in a box.
fn cut(area: &Region, limits: Option<Flat>) -> Region {
    let Some([x0, y0, x1, y1]) = limits else {
        return area.clone();
    };
    let limits = vec![vec![crate::mesh::rectangle([x0, y0], [x1, y1])]];
    clipped(area.clone(), &limits, &Region::new())
}

/// The laminate of a board from the top down, divided where an opening ends. `through` is the area less the openings
/// `holes`, which go through all of it.
fn tiers(
    area: &Region,
    through: &Region,
    [top, bottom]: [f64; 2],
    holes: &Region,
    pits: &[Pit],
) -> Vec<Tier> {
    let mut heights: Vec<f64> = pits.iter().flat_map(|p| p.heights).collect();
    heights.extend([top, bottom]);
    heights.sort_by(|a, b| b.total_cmp(a));
    heights.dedup_by(|a, b| (*a - *b).abs() <= SAME_LINE);
    let tier = |&[top, bottom]: &[f64; 2]| {
        let middle = f64::midpoint(top, bottom);
        let here = pits
            .iter()
            .filter(|p| p.heights[0] < middle && middle < p.heights[1]);
        let here: Region = here.map(|p| vec![p.ring.clone()]).collect();
        let area = if here.is_empty() {
            through.clone()
        } else {
            clipped(area.clone(), area, &[&holes[..], &here].concat())
        };
        Tier {
            bottom,
            top,
            walls: edges(area.iter().flatten()),
            filled: Vec::new(),
            area,
        }
    };
    heights.array_windows().map(tier).collect()
}

/// The rims that openings which end inside the board cut into or are around, and whether each of these does.
fn rims_cut(rims: &[Rim], pits: &[Pit]) -> (BTreeSet<usize>, Vec<bool>) {
    let boxes = rims.iter().map(|rim| {
        let [x0, y0, x1, y1] = bounds(std::slice::from_ref(rim.ring()))?;
        Some([
            x0 - SAME_LINE,
            y0 - SAME_LINE,
            x1 + SAME_LINE,
            y1 + SAME_LINE,
        ])
    });
    let boxes: Vec<Option<Flat>> = boxes.collect();
    let mut found = BTreeSet::new();
    let cuts = |pit: &Pit| {
        let ring = &pit.ring;
        let Some(around) = bounds(std::slice::from_ref(ring)) else {
            return false;
        };
        let own = OnceCell::new();
        let near = rims.iter().zip(&boxes).enumerate();
        let near = near.filter(|(_, (_, b))| b.is_some_and(|b| overlaps(&b, &around)));
        let cut = near.filter(|(_, (rim, _))| {
            let own = own.get_or_init(|| edges([ring]));
            rim.edges.nearest_in(own, SAME_LINE).is_some() || ring_contains(ring, rim.at(0.0))
        });
        let cut: Vec<usize> = cut.map(|(i, _)| i).collect();
        found.extend(&cut);
        !cut.is_empty()
    };
    let is_cutting = pits.iter().map(cuts).collect();
    (found, is_cutting)
}

/// Whether the box around each opening meets that of another one.
fn meeting(pits: &[Pit]) -> Vec<bool> {
    let boxes = pits.iter().enumerate().filter_map(|(i, pit)| {
        let [x0, y0, x1, y1] = bounds(std::slice::from_ref(&pit.ring))?;
        Some((i, [x0, y0, x1 + SAME_LINE, y1 + SAME_LINE]))
    });
    let mut boxes: Vec<(usize, Flat)> = boxes.collect();
    boxes.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
    let mut found = vec![false; pits.len()];
    for (at, (i, own)) in boxes.iter().enumerate() {
        let next = boxes[at + 1..].iter().take_while(|(_, b)| b[0] <= own[2]);
        for (k, _) in next.filter(|(_, b)| overlaps(own, b)) {
            found[*i] = true;
            found[*k] = true;
        }
    }
    found
}

/// One of the things that are kept, which becomes the one used last.
fn take_kept<T: Clone>(kept: &mut [T], is_it: impl Fn(&T) -> bool) -> Option<T> {
    let at = kept.iter().position(is_it)?;
    kept[at..].rotate_left(1);
    kept.last().cloned()
}

/// Keeps one more thing, and no more than `most`: the one not used for the longest time goes.
fn keep<T>(kept: &mut Vec<T>, made: T, most: usize) {
    let over = (kept.len() + 1).saturating_sub(most);
    kept.drain(..over.min(kept.len()));
    kept.push(made);
}

/// Strips by the rim that they are below.
fn by_rim(strips: &[Strip]) -> BTreeMap<usize, Vec<usize>> {
    let mut found: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, strip) in strips.iter().enumerate() {
        found.entry(strip.rim).or_default().push(i);
    }
    found
}

/// An upright wall that looks to the right of the way from `a` to `b`.
fn panel(a: Xy, b: Xy, low: f64, high: f64) -> [[V3; 3]; 2] {
    let at = |p: Xy, z: f64| [p[0], p[1], z];
    let [p, q, r, s] = [at(a, low), at(b, low), at(b, high), at(a, high)];
    [[p, q, r], [p, r, s]]
}

/// The least distance from levels to rims, seen from above.
fn least_to(levels: &[Level<'_, '_>], rims: &[(usize, &Rim)], limit: f64) -> Option<f64> {
    let mut best = None;
    for (level, (_, rim)) in levels.iter().flat_map(|l| rims.iter().map(move |r| (l, r))) {
        let most = best.unwrap_or(limit);
        let near = level.copper.nearest_in(&rim.edges, most);
        best = near.map(|n| n.distance).or(best);
    }
    best
}

/// The openings of an area, and what is around it. Rims are counted in the order of the rings.
fn voids(area: &Region) -> Vec<Void> {
    let mut rings = Vec::new();
    for shape in area {
        let own = shape.iter().enumerate().filter(|(_, r)| r.len() > 2);
        rings.extend(own.map(|(i, ring)| (ring, i == 0)));
    }
    let outlines: Vec<(usize, &Vec<Xy>)> = (rings.iter().enumerate())
        .filter(|(_, (_, is_outline))| *is_outline)
        .map(|(i, (ring, _))| (i, *ring))
        .collect();
    let holes = rings.iter().enumerate().filter(|(_, (_, o))| !o);
    let make = |hole: Option<(usize, &Vec<Xy>)>| {
        let inside = outlines.iter().filter(|(_, outline)| {
            let corner = outline.first();
            hole.is_none_or(|(_, hole)| corner.is_some_and(|&p| ring_contains(hole, p)))
        });
        let mut walls: Vec<Wall> = hole
            .and_then(|(_, ring)| Wall::new(ring.clone(), true))
            .into_iter()
            .collect();
        let mut rims: Vec<usize> = hole.iter().map(|(i, _)| *i).collect();
        for (i, ring) in inside {
            walls.extend(Wall::new((*ring).clone(), false));
            rims.push(*i);
        }
        Void {
            space: Space::new(walls),
            rims,
        }
    };
    let mut voids = vec![make(None)];
    voids.extend(holes.map(|(i, (ring, _))| make(Some((i, *ring)))));
    voids
}

#[cfg(test)]
mod tests {
    use ecad_model::board::{Drill, Hole, Net, Via, Zone};
    use ecad_model::geometry::{Contour, Point, Polygon, mm};
    use ecad_model::layer::{LayerSpan, StackEntry, StackMaterial};

    use super::*;

    const DOWN: LayerSpan = LayerSpan {
        from: Layer::TOP_COPPER,
        to: Layer::Copper(1),
    };

    /// Whether the first two nets are also asked for ways by more than one wall. They have a via each, 10 mm apart, and
    /// what `between` adds.
    fn has_more(between: impl Fn(&mut Board)) -> bool {
        let mut board = board();
        between(&mut board);
        let finder = SpacingFinder::new(&board, &SpacingOptions::default());
        let b = builder(&board, &finder.scene, &finder.options);
        let [from, to] = [0, 1].map(|net| finder.copper(&b, net));
        let known = finder.creepage(&from, &to);
        finder.has_more(&from, &to, length_of(known.as_ref()))
    }

    fn board() -> Board {
        let row = |material, layer, thickness| StackEntry {
            layer,
            material,
            thickness: mm(thickness),
            ..StackEntry::default()
        };
        let foil = |layer| row(StackMaterial::Copper, Some(layer), 0.035);
        let core = || row(StackMaterial::Dielectric, None, 0.7);
        let via = |net, x, span| Via {
            net: Some(net),
            span,
            ..Via::new(Point::from_mm(x, 5.0), mm(0.6), mm(0.3))
        };
        Board {
            outlines: vec![Contour::rect(
                Point::from_mm(0.0, 0.0),
                Point::from_mm(20.0, 10.0),
            )],
            copper_layer_count: 3,
            stackup: vec![
                foil(Layer::TOP_COPPER),
                core(),
                foil(Layer::Copper(1)),
                core(),
                foil(Layer::BOTTOM_COPPER),
            ],
            thickness: mm(1.505),
            nets: ["L", "N", "PE"].map(Net::new).into(),
            vias: vec![via(0, 5.0, LayerSpan::THROUGH), via(1, 15.0, DOWN)],
            ..Board::new(2)
        }
    }

    /// Copper of a net on a layer between two corners.
    fn bar(net: usize, layer: Layer, from: [f64; 2], to: [f64; 2]) -> Zone {
        let [from, to] = [from, to].map(|[x, y]| Point::from_mm(x, y));
        let outline = Contour::rect(from, to);
        Zone {
            net: Some(net),
            fill: vec![Polygon::simple(outline.clone())],
            ..Zone::new(layer, outline)
        }
    }

    /// PV-SPACE-3.10
    #[test]
    fn only_openings_that_can_shorten_a_way_are_searched_for_more_ways() {
        let small = |board: &mut Board| {
            for column in 0..8 {
                for row in 0..9 {
                    let at = Point::from_mm(6.5 + f64::from(column), 1.0 + f64::from(row));
                    board.vias.push(Via {
                        net: Some(2),
                        span: DOWN,
                        ..Via::new(at, mm(0.6), mm(0.3))
                    });
                }
            }
        };
        assert!(!has_more(small), "around each is shorter than down and up");
        let groove = |board: &mut Board| {
            board.holes.push(Hole {
                position: Point::from_mm(10.0, 5.0),
                drill: Drill {
                    diameter: mm(1.0),
                    slot_length: Some(mm(8.0)),
                    slot_rotation: 90.0,
                    ..Drill::default()
                },
                span: Some(DOWN),
                ..Hole::default()
            });
        };
        assert!(has_more(groove), "the floor can be shorter than around");
    }

    /// PV-SPACE-3.9
    #[test]
    fn copper_in_a_wall_is_searched_for_more_ways_only_near_the_other_net() {
        // An inner plane of the first net that shows at the right edge, and a hole without plating in it. It leaves the via
        // of the other net out.
        let plane = |board: &mut Board| {
            board.zones.extend([
                bar(0, Layer::Copper(1), [9.0, 1.0], [14.0, 9.0]),
                bar(0, Layer::Copper(1), [16.0, 1.0], [20.0, 9.0]),
            ]);
            board.holes.push(Hole {
                position: Point::from_mm(11.0, 7.0),
                drill: Drill {
                    diameter: mm(0.6),
                    ..Drill::default()
                },
                ..Hole::default()
            });
            board
                .zones
                .push(bar(0, Layer::TOP_COPPER, [5.0, 4.5], [7.0, 5.5]));
        };
        let far = |board: &mut Board| {
            plane(board);
            board
                .zones
                .push(bar(1, Layer::TOP_COPPER, [7.5, 4.5], [8.0, 5.5]));
        };
        assert!(!has_more(far), "nets 0.5 mm apart, and the walls 3 mm away");
        let near = |board: &mut Board| {
            far(board);
            board
                .zones
                .push(bar(1, Layer::TOP_COPPER, [19.0, 4.5], [19.8, 5.5]));
        };
        assert!(has_more(near), "0.2 mm from the edge");
        let at_hole = |board: &mut Board| {
            far(board);
            board
                .zones
                .push(bar(1, Layer::TOP_COPPER, [11.5, 6.5], [12.0, 7.5]));
        };
        assert!(has_more(at_hole), "0.2 mm from the hole");
    }

    /// PV-SPACE-1.1
    #[test]
    fn the_copper_of_a_net_is_put_together_once_for_a_list_of_others() {
        let mut board = board();
        board.nets = (0..8).map(|i| Net::new(format!("N{i}"))).collect();
        for net in 2..8 {
            let x = 1.0 + 2.0 * net as f64;
            board
                .zones
                .push(bar(net, Layer::TOP_COPPER, [x, 1.0], [x + 1.0, 2.0]));
        }
        let options = SpacingOptions::default();
        let finder = SpacingFinder::new(&board, &options);
        MADE.set(0);
        let all: Vec<_> = (1..8).map(|net| finder.between(0, net)).collect();
        assert_eq!(MADE.get(), 8, "each net once");
        assert!(finder.known.lock().unwrap().len() <= NETS_KEPT);
        assert_eq!(finder.between(7, 0).unwrap().nets, [7, 0]);
        assert_eq!(MADE.get(), 8, "both are kept");
        for (net, known) in (1..8).zip(&all) {
            let own = SpacingFinder::new(&board, &options).between(0, net);
            assert_eq!(&own, known, "net {net}");
        }
    }

    /// PV-SPACE-1.7
    #[test]
    fn a_finder_ends_when_it_is_told_to() {
        let mut board = board();
        board.nets = (0..2).map(|i| Net::new(format!("N{i}"))).collect();
        for (net, x) in [(0, 1.0), (1, 8.0)] {
            board
                .zones
                .push(bar(net, Layer::TOP_COPPER, [x, 1.0], [x + 1.0, 2.0]));
        }
        let stop = AtomicBool::new(false);
        let mut finder = SpacingFinder::new(&board, &SpacingOptions::default());
        finder.stop_by(&stop);
        assert!(finder.between(0, 1).is_some());
        stop.store(true, Ordering::Relaxed);
        assert_eq!(finder.between(0, 1), None);
    }

    /// PV-SPACE-3.6: the filled corner of a wide opening counts also where rounding leaves a hair of it along the wall.
    #[test]
    fn a_filled_corner_with_a_hair_along_the_wall_is_kept() {
        let plate = crate::mesh::rectangle([-5.0, -5.0], [15.0, 15.0]);
        let hole = crate::mesh::rectangle([0.0, 0.0], [9.0, 9.0]);
        let filled = vec![[0.1, 1e-7], [9.0, 0.0], [9.0, 9.0], [0.0, 9.0], [0.0, 0.1]];
        let [area, filled] = [hole, filled].map(|ring| {
            let mut area = vec![vec![plate.clone(), ring]];
            wind(&mut area);
            area
        });
        let found = fillings(&filled, &area, 1e-3);
        let boxes: Vec<&Flat> = found.iter().map(|f| f.walls[0].bounds()).collect();
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        assert!(boxes[0][2] < 0.11 && boxes[0][3] < 0.11, "{boxes:?}");
        // The hair alone is nothing that is filled.
        let hole = vec![[0.0, 1e-7], [9.0, 0.0], [9.0, 9.0], [0.0, 9.0]];
        let mut hair = vec![vec![plate, hole]];
        wind(&mut hair);
        assert!(fillings(&hair, &area, 1e-3).is_empty());
    }
}
