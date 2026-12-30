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

use std::collections::{BTreeMap, BTreeSet};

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
use crate::mesh::{Mesh, Xy, ring_area};
use crate::nearest::{Soup, V3};
use crate::regions::{Section, is_built};
use crate::surface::{Region, around, bounds, clipped, combine, overlaps};
use crate::sweep::Flat;
use crate::{Builder, SceneOptions, copper};
use plan::{End, Field, Space, Wall, bridged, edges, flat};
use rim::{Crossing, Leg, Level, Rim, Stop, crossing, drop_of};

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
    sheets: Vec<Sheet>,
    /// The edges of all of them.
    edges: Soup,
    /// The copper on the top and the bottom face.
    areas: [Region; 2],
    /// Its edges.
    faces: [Soup; 2],
    /// The same divided among [`SpacingFinder::faces`].
    parts: [Vec<Soup>; 2],
}

/// Asks one board for the ways between its nets. What does not depend on the nets is made once.
pub struct SpacingFinder<'a> {
    board: &'a Board,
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
        let mut openings: [Region; 3] = Default::default();
        for bore in bores.iter().filter(|b| !is_closed(b.protection)) {
            let is_all = is_through(bore.span);
            let Some((from, to)) = slab_range(bore.span, &section.stack, &slabs, is_all) else {
                continue;
            };
            let reaches = [from == 0, to == last, from == 0 && to == last];
            for (openings, _) in openings.iter_mut().zip(reaches).filter(|(_, r)| *r) {
                openings.push(vec![bore.ring.clone()]);
            }
        }
        let [top, bottom, through] =
            openings.map(|o| clipped(section.area.clone(), &section.area, &o));
        let areas = [top, bottom];
        let faces = areas.each_ref().map(|area| {
            let filled = (options.bridged > 0.0 && options.bridged.is_finite())
                .then(|| bridged(area, options.bridged, tolerance));
            let shapes = filled.as_ref().unwrap_or(area).iter();
            shapes.map(|shape| Space::over(shape)).collect::<Vec<_>>()
        });
        let rings = through.iter().flatten().filter(|r| r.len() > 2);
        let rims: Vec<Rim> = rings.map(|r| Rim::new(r.clone())).collect();
        let homes = rims
            .iter()
            .map(|rim| [0, 1].map(|side| home_of(&faces[side], rim.at(0.0))))
            .collect();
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
            options: analysis,
            slabs,
            bores,
            bands,
            areas,
            faces,
            heights: [Side::Top, Side::Bottom].map(|s| levels.laminate(s)),
            rims,
            homes,
            voids: voids(&through),
            origin: [origin.x as f64 / 1e6, origin.y as f64 / 1e6],
            notes,
            section,
            scene,
        }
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
        if let Some(path) = &mut creepage {
            path.over = self.crossed(&b, path, &nets);
        }
        Some(Spacing {
            nets,
            gap: self.gap(&from, &to),
            clearance: self.clearance(&from, &to),
            creepage,
            notes: self.notes_for(&nets),
        })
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

    fn outer_layer(&self, side: usize) -> Option<Layer> {
        let is_there = |s: &&Slab| s.foil.is_some();
        let slab = if side == 0 {
            self.slabs.iter().find(is_there)
        } else {
            self.slabs.iter().rfind(is_there)
        };
        Some(self.section.stack.get(slab?.foil?)?.layer)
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
            edges: edges(sheets.iter().flat_map(|s| s.region.iter().flatten())),
            sheets,
            areas,
            faces,
            parts,
        }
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

    /// The copper of a net as triangles in the frame of the board's scene: what is open to air or to the surface,
    /// and all of it.
    fn triangles_of(&self, copper: &Copper) -> [Vec<[V3; 3]>; 2] {
        let mut open = Vec::new();
        let mut all = Vec::new();
        for side in 0..2 {
            flat_triangles(
                &mut open,
                &copper.areas[side],
                self.heights[side],
                side == 0,
            );
        }
        let [top, bottom] = self.heights;
        let rims = edges(self.rims.iter().map(Rim::ring));
        for sheet in &copper.sheets {
            for z in [sheet.top, sheet.bottom] {
                flat_triangles(&mut all, &sheet.region, z, true);
            }
            let (low, high) = (sheet.bottom.max(bottom), sheet.top.min(top));
            if high - low <= SAME_LINE {
                continue;
            }
            for [a, b] in sheet.region.iter().flatten().flat_map(|r| segments(r)) {
                let middle = [0, 1].map(|i| f64::midpoint(a[i], b[i]));
                if rims.is_within(flat(middle), SAME_LINE) {
                    open.extend(panel(a, b, low, high));
                }
            }
        }
        all.extend_from_slice(&open);
        [open, all]
    }

    /// The faces and walls of the board within a box, or just the spans across its narrow openings.
    /// Spans can carry creepage but have no material and make no joint with a body in the opening.
    fn faces_within(
        &self,
        limits: Option<Flat>,
        copper: &[&Copper],
        bridges: bool,
    ) -> Vec<[V3; 3]> {
        let mut found = Vec::new();
        let limits = limits.map(|[x0, y0, x1, y1]| {
            let ring: Vec<Xy> = crate::mesh::rectangle([x0, y0], [x1, y1]);
            vec![vec![ring]]
        });
        for side in 0..2 {
            let mut area = if bridges {
                let filled = self.faces[side]
                    .iter()
                    .map(|s| s.walls.iter().map(|w| w.ring.clone()).collect())
                    .collect();
                combine(&filled, &self.areas[side], OverlayRule::Difference)
            } else {
                self.areas[side].clone()
            };
            if let Some(limits) = &limits {
                area = clipped(area, limits, &Region::new());
            }
            // The outlines of the copper become edges.
            let own: Region = copper.iter().flat_map(|c| c.areas[side].clone()).collect();
            let z = self.heights[side];
            if !own.is_empty() {
                let under = clipped(own.clone(), &area, &Region::new());
                flat_triangles(&mut found, &under, z, side == 0);
                let all = area.clone();
                area = clipped(area, &all, &own);
            }
            flat_triangles(&mut found, &area, z, side == 0);
        }
        if bridges {
            return found;
        }
        let [top, bottom] = self.heights;
        for [a, b] in self.rims.iter().flat_map(|r| segments(r.ring())) {
            let around = bounds(&[vec![a, b]]);
            let limits = limits.as_ref().and_then(|l| bounds(&l[0]));
            if limits.zip(around).is_none_or(|(l, a)| overlaps(&l, &a)) {
                found.extend(panel(a, b, bottom, top));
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

    /// The copper of a net that shows in the wall below a rim, at the heights where it begins and ends. That on
    /// a face is not among it.
    fn in_wall<'c>(&self, copper: &'c Copper, rims: &[usize]) -> Vec<(f64, &'c Sheet)> {
        let [top, bottom] = self.heights;
        let mut found = Vec::new();
        for sheet in &copper.sheets {
            let heights = [sheet.top, sheet.bottom];
            let mut inside = (heights.into_iter())
                .filter(|z| bottom + SAME_LINE < *z && *z < top - SAME_LINE)
                .peekable();
            let shows = |&rim: &usize| {
                let rim = &self.rims[rim].edges;
                sheet.edges.nearest_in(rim, SAME_LINE).is_some()
            };
            if inside.peek().is_some() && rims.iter().any(shows) {
                found.extend(inside.map(|z| (z, sheet)));
            }
        }
        found
    }

    /// The levels of a net at a rim: its copper on the two faces, with how that reaches the rim, and what
    /// shows in the wall.
    fn levels<'c, 'f: 'c>(
        &self,
        faces: [Option<(&'c Soup, Leg<'c, 'f>)>; 2],
        shown: &'c [(f64, &'c Sheet)],
    ) -> Vec<Level<'c, 'f>> {
        let faces = faces.into_iter().enumerate().filter_map(|(side, face)| {
            let (copper, leg) = face?;
            Some(Level {
                key: side,
                z: self.heights[side],
                face: Some(side),
                copper,
                leg,
            })
        });
        let walls = shown.iter().enumerate().map(|(key, (z, sheet))| Level {
            key,
            z: *z,
            face: None,
            copper: &sheet.edges,
            leg: Leg::Wall,
        });
        faces.chain(walls).collect()
    }

    fn layer_of(&self, level: &Level<'_, '_>, shown: &[(f64, &Sheet)]) -> Option<Layer> {
        match level.face {
            Some(side) => self.outer_layer(side),
            None => shown.get(level.key)?.1.layer,
        }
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
            let shown = [from, to].map(|c| self.in_wall(c, &void.rims));
            let [starts, ends] = [(from, &shown[0]), (to, &shown[1])].map(|(copper, shown)| {
                let faces = copper.faces.each_ref();
                let faces = faces.map(|f| (!f.is_empty()).then_some((f, Leg::Air)));
                self.levels(faces, shown)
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
            nearer(
                &mut best,
                self.path(&found, [&starts, &ends], [&shown[0], &shown[1]], &bends),
            );
        }
        best
    }

    /// The corners of a way by the rims. `bends` are those between its two stops, with the part of the way
    /// between them that is behind each.
    fn path(
        &self,
        found: &Crossing,
        levels: [&[Level<'_, '_>]; 2],
        shown: [&[(f64, &Sheet)]; 2],
        bends: &[(Xy, f64)],
    ) -> SpacingPath {
        let [a, b] = [0, 1].map(|end| &levels[end][found.levels[end]]);
        let [p, q] = found.stops.map(|s| s.at);
        let mut points: Vec<V3> = Vec::new();
        points.extend(a.way(p).into_iter().map(|p| self.place(p, a.z)));
        points.push(self.place(p, a.z));
        let height = |part: f64| a.z + (b.z - a.z) * part;
        points.extend(bends.iter().map(|&(p, part)| self.place(p, height(part))));
        points.push(self.place(q, b.z));
        points.extend(b.way(q).into_iter().rev().map(|p| self.place(p, b.z)));
        points.dedup_by(|a, b| crate::math::distance(*a, *b) < 1e-9);
        SpacingPath {
            length: found.cost,
            points,
            layers: [self.layer_of(a, shown[0]), self.layer_of(b, shown[1])],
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
            let limit = length_of(best.as_ref());
            let shown = [from, to].map(|c| self.in_wall(c, &[i]));
            let [starts, ends] = [0, 1].map(|net| self.levels(on_faces(net, i), &shown[net]));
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
            let shown = [from, to].map(|c| self.in_wall(c, &[i]));
            let [starts, ends] = [0, 1].map(|net| self.levels(on_faces(net, i), &shown[net]));
            let run = |a: &Stop, b: &Stop, _: f64| Some(rim.between(a.along, b.along).abs());
            if let Some(found) = crossing(&[(i, rim)], &starts, &ends, limit, &run) {
                let bends = rim.corners(found.stops[0].along, found.stops[1].along);
                nearer(
                    &mut best,
                    self.path(&found, [&starts, &ends], [&shown[0], &shown[1]], &bends),
                );
            }
        }
        best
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

/// Adds a flat area as triangles that look up or down.
fn flat_triangles(found: &mut Vec<[V3; 3]>, area: &Region, z: f64, up: bool) {
    let mut mesh = Mesh::new("", 0);
    crate::surface::face(&mut mesh, area, z, up);
    let corner = |i: &u32| mesh.positions.get(*i as usize).map(|p| p.map(f64::from));
    let triangles = mesh.indices.as_chunks::<3>().0.iter();
    found.extend(triangles.filter_map(|[a, b, c]| {
        // The height is exact, so that the face and the copper on it are one plane.
        Some([corner(a)?, corner(b)?, corner(c)?].map(|[x, y, _]| [x, y, z]))
    }));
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
