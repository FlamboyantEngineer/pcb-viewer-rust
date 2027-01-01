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
use std::sync::{Arc, OnceLock};

use ecad_model::Board;
use ecad_model::board::NetId;
use ecad_model::layer::{Layer, Side};
use ecad_model::plane::lacks_fill;
use ecad_model::plane2d::{distance, ring_contains};
use i_overlay::core::overlay_rule::OverlayRule;

use crate::analysis::solids::{
    Rings, Slab, area_of, builder, by_net, is_closed, is_erased, metal, positive, ring_region,
    slab_range, slabs, within,
};
use crate::analysis::{AnalysisOptions, Origin};
use crate::drills::{Bore, is_through};
use crate::edges::{Band, SAME_LINE, segments};
use crate::levels::Levels;
use crate::mesh::{Xy, ring_area, triangulated};
use crate::nearest::{Soup, V3};
use crate::regions::{Section, is_built};
use crate::surface::{Region, around, bounds, clipped, combine, overlaps};
use crate::sweep::Flat;
use crate::{Builder, SceneOptions, copper};
use plan::{End, Field, Space, Wall, bridged, edges, flat};
use rim::{Crossing, Leg, Level, Rim, Stop, Stretch, crossing, drop_of};
use span::Spans;

pub use bodies::{BodyPath, BodySpacing, Conductor, On, SpacingEnd, Surroundings, pieces};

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

/// The copper of a net as triangles in the frame of the board's scene.
struct Shown {
    /// On the faces.
    faces: Vec<[V3; 3]>,
    /// On walls.
    walls: Vec<[V3; 3]>,
    /// All of it, also what is inside the board.
    all: Vec<[V3; 3]>,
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
}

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
    let boxes: Vec<_> = outer.iter().map(|shape| bounds(&shape[..1])).collect();
    let corners = inner.iter().filter_map(|shape| shape.first()?.first());
    corners.copied().find(|&p| {
        let at = [p[0], p[1], p[0], p[1]];
        let mut near = (outer.iter().zip(&boxes))
            .filter(|(_, b)| b.is_some_and(|b| overlaps(&b, &at)))
            .map(|(shape, _)| shape);
        near.any(|shape| Rings::of(shape).contain(p))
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
        let faces = areas.each_ref().map(|area| {
            let filled = is_bridging(options).then(|| bridged(area, options.bridged, tolerance));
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
        }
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
        let mut creepage = self.creepage(&from, &to);
        let mut clearance = self.clearance(&from, &to);
        if self.has_more(&from, &to, length_of(creepage.as_ref())) {
            [clearance, creepage] = Surroundings::on_one_board(self, nets, [clearance, creepage]);
        }
        if let Some(path) = &mut creepage {
            path.over = self.crossed(&b, path, &nets);
        }
        Some(Spacing {
            nets,
            gap: self.gap(&from, &to),
            clearance,
            creepage,
            notes: self.notes_for(&nets),
        })
    }

    /// Whether there can be ways of less than `limit` that go over more than one wall, or down into an opening that
    /// ends inside the board. Those on the faces and by one rim are found without this.
    fn has_more(&self, from: &Copper, to: &Copper, limit: f64) -> bool {
        // Copper that comes up to a face has all its ways from there.
        let [top, bottom] = self.heights;
        let is_inner = |s: &&Sheet| s.top < top - SAME_LINE && bottom + SAME_LINE < s.bottom;
        let is_inside = |copper: &Copper| {
            let mut inner = copper.sheets.iter().filter(is_inner);
            copper.strips.iter().any(|s| s.faces == [false; 2])
                || inner.any(|s| s.edges.nearest_in(&self.bare, SAME_LINE).is_some())
        };
        if is_inside(from) || is_inside(to) {
            return true;
        }
        let near = |copper: &Copper| {
            let near = copper.edges.nearest_in(&self.blind, limit);
            near.map(|n| n.distance)
        };
        !self.blind.is_empty() && near(from).zip(near(to)).is_some_and(|(a, b)| a + b < limit)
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

    /// The copper of a net on foils, on the walls of its holes and on edges.
    fn copper(&self, b: &Builder<'_>, net: NetId) -> Copper {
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
            let is_all = is_through(band.span);
            if let Some(range) = slab_range(band.span, stack, &self.slabs, is_all) {
                pillars.push((range, band.region.clone()));
            }
        }
        let mut areas = [Region::new(), Region::new()];
        let mut faces = [Soup::default(), Soup::default()];
        let mut sheets = Vec::new();
        for (i, slab) in self.slabs.iter().enumerate() {
            let Some(foil) = slab.foil.and_then(|f| stack.get(f)) else {
                continue;
            };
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
                continue;
            }
            let region = match side {
                Some(side) => clipped(drawn, &self.areas[side], &Region::new()),
                None => clipped(drawn, area, &self.openings(i)),
            };
            let edges = edges(region.iter().flatten());
            if let Some(side) = side {
                areas[side] = region.clone();
                faces[side] = edges.clone();
            }
            sheets.push(Sheet {
                bottom: slab.bottom,
                top: slab.top,
                layer: Some(foil.layer),
                edges,
                region,
            });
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
            let mut parts: Vec<Vec<&Vec<Xy>>> = vec![Vec::new(); spaces.len()];
            for shape in &areas[side] {
                let corner = shape.first().and_then(|ring| ring.first());
                if let Some(home) = corner.and_then(|&p| home_of(spaces, p)) {
                    parts[home].extend(shape);
                }
            }
            parts.into_iter().map(edges).collect()
        });
        Copper {
            net,
            strips: self.strips(&sheets),
            edges: edges(sheets.iter().flat_map(|s| s.region.iter().flatten())),
            sheets,
            areas,
            faces,
            parts,
        }
    }

    /// What shows in the walls below the rims.
    fn strips(&self, sheets: &[Sheet]) -> Vec<Strip> {
        let [top, bottom] = self.heights;
        let mut found: Vec<Strip> = Vec::new();
        // Walls that are plated come first, as they hide the edges of planes of their net.
        let mut order: Vec<usize> = (0..sheets.len()).collect();
        order.sort_by_key(|i| sheets[*i].layer.is_some());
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
                let Some(stretches) = ring.stretches(&of.edges) else {
                    continue;
                };
                let is_on = |wall: &&Strip| {
                    let edges = &sheets[wall.sheet].edges;
                    let is_at = |at| edges.is_within(flat(ring.at(at)), SAME_LINE);
                    wall.rim == rim
                        && wall.heights[0] <= heights[0] + SAME_LINE
                        && heights[1] - SAME_LINE <= wall.heights[1]
                        && stretches
                            .iter()
                            .all(|(a, b)| is_at(*a) && is_at(*b) && is_at(f64::midpoint(*a, *b)))
                };
                let plated = found.iter().filter(|s| sheets[s.sheet].layer.is_none());
                if of.layer.is_some() && plated.into_iter().any(|s| is_on(&s)) {
                    continue;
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

    /// The holes through a slab.
    fn openings(&self, slab: usize) -> Region {
        let stack = &self.section.stack;
        let cut = self.bores.iter().filter(|bore| {
            let is_all = is_through(bore.span);
            slab_range(bore.span, stack, &self.slabs, is_all).is_some_and(|r| within(r, slab))
        });
        cut.map(|bore| vec![bore.ring.clone()]).collect()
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

    fn triangles_of(&self, copper: &Copper) -> Shown {
        let mut faces = Vec::new();
        let mut walls = Vec::new();
        let mut all = Vec::new();
        for side in 0..2 {
            flat_triangles(
                &mut faces,
                &copper.areas[side],
                self.heights[side],
                side == 0,
            );
        }
        for sheet in &copper.sheets {
            for z in [sheet.top, sheet.bottom] {
                flat_triangles(&mut all, &sheet.region, z, true);
            }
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
        all.extend_from_slice(&faces);
        all.extend_from_slice(&walls);
        Shown { faces, walls, all }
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

    fn gap(&self, from: &Copper, to: &Copper) -> Option<SpacingPath> {
        let apart = |a: &Sheet, b: &Sheet| (a.bottom - b.top).max(b.bottom - a.top).max(0.0);
        let pairs = from
            .sheets
            .iter()
            .flat_map(|a| to.sheets.iter().map(move |b| (a, b)));
        let mut pairs: Vec<_> = pairs.map(|(a, b)| (apart(a, b), a, b)).collect();
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best = None;
        for (height, a, b) in pairs {
            let least = length_of(best.as_ref());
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
        for strip in copper.strips.iter().filter(|s| rims.contains(&s.rim)) {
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

    /// A way of no length where copper of one net lies in that of the other on a face.
    fn overlap(&self, from: &Copper, to: &Copper) -> Option<SpacingPath> {
        (0..2).find_map(|side| {
            let (a, b) = (&from.areas[side], &to.areas[side]);
            let p = covered(a, b).or_else(|| covered(b, a))?;
            Some(SpacingPath {
                length: 0.0,
                points: vec![self.place(p, self.heights[side])],
                layers: [self.outer_layer(side); 2],
                over: Vec::new(),
            })
        })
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
        let points: Vec<(Xy, f64)> = path
            .points
            .iter()
            .map(|p| ([p[0] - self.origin[0], p[1] - self.origin[1]], p[2]))
            .collect();
        for side in 0..2 {
            let on_face = |z: f64| (z - self.heights[side]).abs() < 1e-9;
            let legs: Vec<[Xy; 2]> = points
                .array_windows()
                .filter(|[p, q]| on_face(p.1) && on_face(q.1))
                .map(|[p, q]| [p.0, q.0])
                .collect();
            let layer = self.outer_layer(side);
            let foil = self.section.stack.iter().find(|f| Some(f.layer) == layer);
            let Some(foil) = foil.filter(|_| !legs.is_empty()) else {
                continue;
            };
            let limits = bounds(&legs.iter().map(|l| l.to_vec()).collect::<Vec<_>>());
            let way = Soup::new(legs.iter().map(|&[p, q]| [flat(p), flat(q), flat(q)]));
            for ((_, net), origins) in by_net(self.board, foil, is_other) {
                if found.contains(&net) {
                    continue;
                }
                let is_under = |origin: &Origin| {
                    let near = self.reach_of(b, *origin);
                    if near.zip(limits).is_none_or(|(a, b)| !overlaps(&a, &b)) {
                        return false;
                    }
                    let area = area_of(b, foil, *origin);
                    let edges = edges(area.iter().flatten());
                    way.nearest_in(&edges, 0.0).is_some()
                        || legs
                            .iter()
                            .any(|[p, _]| area.iter().any(|shape| Rings::of(shape).contain(*p)))
                };
                if origins.iter().any(is_under) {
                    found.insert(net);
                }
            }
        }
        // The wall that it goes down may be that of a plated hole.
        for [p, q] in points.array_windows::<2>() {
            if (p.1 - q.1).abs() < 1e-9 {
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

/// The parts that `filled` has more than `area`. Rounding and the chords of an arc leave thinner ones beside the walls of wide
/// openings, which are left out.
fn fillings(filled: &Region, area: &Region, tolerance: f64) -> Vec<Arc<Space>> {
    let all = combine(filled, area, OverlayRule::Difference).into_iter();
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
    all.filter(is_wide)
        .map(|shape| Arc::new(Space::over(&shape)))
        .collect()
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
    use ecad_model::board::{Drill, Hole, Net, Via};
    use ecad_model::geometry::{Contour, Point, mm};
    use ecad_model::layer::{LayerSpan, StackEntry, StackMaterial};

    use super::*;

    const DOWN: LayerSpan = LayerSpan {
        from: Layer::TOP_COPPER,
        to: Layer::Copper(1),
    };

    /// Whether two vias 10 mm apart are also asked for ways by more than one wall.
    fn has_more(between: impl Fn(&mut Board)) -> bool {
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
        let mut board = Board {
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
        };
        between(&mut board);
        let finder = SpacingFinder::new(&board, &SpacingOptions::default());
        let b = builder(&board, &finder.scene, &finder.options);
        let [from, to] = [0, 1].map(|net| finder.copper(&b, net));
        let known = finder.creepage(&from, &to);
        finder.has_more(&from, &to, length_of(known.as_ref()))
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
}
