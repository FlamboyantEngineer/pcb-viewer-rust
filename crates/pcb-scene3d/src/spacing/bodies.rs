//! Clearance and creepage among boards and other bodies: component packages, a heat sink, an enclosure.
//!
//! A board alone has an exact answer ([`SpacingFinder::between`]). Bodies have any shape, so the ways around and
//! over them are searched on their triangles and then tightened. A way that is found is always one that is
//! there; `specs/SPACING.md` says how near it comes to the shortest one.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::ops::{ControlFlow, Deref};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ecad_model::board::{ComponentId, NetId};
use ecad_model::layer::Layer;

use crate::analysis::solids::{Rings, builder};
use crate::math::{IDENTITY, Mat4, apply, distance, rigid_inverse};
use crate::nearest::{Box3, Soup, V3, apart, around, moved};
use crate::sweep::Flat;

use super::air::Air;
use super::over::{Ground, Land, ON_SURFACE, Stop, TOUCH};
use super::skin::Skin;
use super::sleeve::Sleeve;
use super::{
    Copper, Halt, SpacingFinder, SpacingNote, SpacingOptions, SpacingPath, WallBelow,
    flat_triangles, keep, take_kept,
};

/// Lengths that differ by less are the same, millimetres.
const SAME: f64 = 1e-5;
/// How far a lead can be from the face of the board under its pad: the copper, the solder and the rounding of a
/// model, millimetres.
const ON_PAD: f64 = 0.15;
/// Metal that is this near to other metal of the same part is one with it, millimetres.
const JOINED: f64 = 0.01;

/// One of the two things that a way goes between: copper, bodies that conduct with it, or both.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpacingEnd {
    /// Nets of boards: the number that [`Surroundings::add_board`] gave, and the net.
    pub nets: Vec<(usize, NetId)>,
    /// Bodies, by the number that [`Surroundings::add_body`] gave: the leads on the pads of a net, or a housing.
    pub bodies: Vec<usize>,
}

/// What a way starts at, ends at or runs over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum On {
    /// Nothing but air.
    Air,
    /// A board, by its number.
    Board {
        /// The number of [`Surroundings::add_board`].
        board: usize,
    },
    /// A body.
    Body {
        /// The number of [`Surroundings::add_body`].
        body: usize,
    },
}

/// Something that conducts and is neither of the two ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum Conductor {
    /// Copper of a board.
    Copper {
        /// The number of the board.
        board: usize,
        /// Its net. `None` for copper without one.
        net: Option<NetId>,
    },
    /// A body that conducts.
    Body {
        /// Its number.
        body: usize,
    },
}

/// A shortest way among boards and bodies.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BodyPath {
    /// Its length, millimetres. 0 where the two ends touch.
    pub length: f64,
    /// Its corners from the first end to the second, in the frame that the bodies are placed in.
    pub points: Vec<V3>,
    /// What each line between two corners runs over.
    pub legs: Vec<On>,
    /// What it starts at and ends at: a board, for its copper, or a body.
    pub ends: [On; 2],
    /// The copper layer at each end. `None` for a body and for copper on a wall.
    pub layers: [Option<Layer>; 2],
    /// The other conductors that a creepage path runs over. What counts to a standard are the ways between them
    /// and the two ends.
    pub over: Vec<Conductor>,
}

/// The shortest ways between two ends among boards and bodies.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BodySpacing {
    /// The straight distance, through anything. `None` when an end has nothing.
    pub gap: Option<BodyPath>,
    /// The way through air. `None` when no air reaches one of them.
    pub clearance: Option<BodyPath>,
    /// The way over surfaces. `None` when no surface leads from one to the other.
    pub creepage: Option<BodyPath>,
    /// What was left out or assumed of the boards, each with its number.
    pub notes: Vec<(usize, SpacingNote)>,
}

/// Finds a way between copper of two nets on a board alone.
type OnBoard<'f, 'a> = dyn Fn(&SpacingFinder<'a>, &Copper, &Copper) -> Option<SpacingPath> + 'f;

/// The surfaces within a box, by board and whether they are bridges across openings.
type KeptSkins = RefCell<HashMap<(usize, bool), (Flat, Rc<Vec<Skin>>)>>;

/// A board that was prepared here or elsewhere.
enum Held<'a> {
    Own(Box<SpacingFinder<'a>>),
    Lent(&'a SpacingFinder<'a>),
}

impl<'a> Deref for Held<'a> {
    type Target = SpacingFinder<'a>;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Own(finder) => finder,
            Self::Lent(finder) => finder,
        }
    }
}

struct Placed<'a> {
    finder: Held<'a>,
    /// From the frame of the board's scene to that of the bodies.
    place: Mat4,
}

struct Body {
    triangles: Vec<[V3; 3]>,
    bounds: Box3,
    conducts: bool,
    skins: OnceLock<Vec<Skin>>,
}

impl Body {
    fn skins(&self) -> &[Skin] {
        self.skins.get_or_init(|| Skin::pieces(&self.triangles))
    }
}

/// Divides triangles into the pieces that hang together, as when all pins of a connector are one mesh.
pub fn pieces(triangles: &[[V3; 3]]) -> Vec<Vec<[V3; 3]>> {
    let skins = Skin::pieces(triangles);
    let own = |s: &Skin| {
        (0..s.triangles.len() as u32)
            .map(|t| s.triangle(t))
            .collect()
    };
    skins.iter().map(own).collect()
}

/// Boards and bodies, each where it is, to be asked for the ways between two ends.
///
/// ```
/// use ecad_model::board::{Board, Net, Track};
/// use ecad_model::geometry::{Contour, Point, Shape, mm};
/// use ecad_model::layer::Layer;
/// use pcb_scene3d::mesh::Mesh;
/// use pcb_scene3d::math::IDENTITY;
/// use pcb_scene3d::spacing::{SpacingEnd, SpacingOptions, Surroundings};
///
/// let mut board = Board::new(2);
/// board.outlines = vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 20.0))];
/// board.nets = vec![Net::new("L")];
/// board.tracks = vec![Track {
///     net: Some(0),
///     ..Track::new(
///         Layer::TOP_COPPER,
///         mm(1.0),
///         Shape::Line { start: Point::from_mm(5.0, 10.0), end: Point::from_mm(15.0, 10.0) },
///     )
/// }];
/// // A metal lid 4 mm above the middle of the board. The origin is the first corner of the board here.
/// let mesh = Mesh::block("lid", [0.0, 0.0, 4.0], [20.0, 20.0, 5.0]);
/// let lid = mesh.indices.as_chunks::<3>().0.iter();
/// let lid = lid.map(|t| t.map(|i| mesh.positions[i as usize].map(f64::from)));
///
/// let mut all = Surroundings::new(&SpacingOptions::default());
/// let board = all.add_board(&board, &IDENTITY);
/// let lid = all.add_body(lid.collect(), true);
/// let live = SpacingEnd { nets: vec![(board, 0)], ..SpacingEnd::default() };
/// let case = SpacingEnd { bodies: vec![lid], ..SpacingEnd::default() };
/// let spacing = all.between(&live, &case);
/// // From the face of the laminate, which is 0.74 mm above the middle of this board of 1.6 mm.
/// assert!((spacing.clearance.unwrap().length - 3.26).abs() < 0.001);
/// assert!(spacing.creepage.is_none());
/// ```
pub struct Surroundings<'a> {
    options: SpacingOptions,
    boards: Vec<Placed<'a>>,
    bodies: Vec<Body>,
    /// See [`Self::end`].
    known: Mutex<Vec<(SpacingEnd, Arc<End>)>>,
    halt: Halt<'a>,
}

/// How many ends are kept with their triangles: those of one question. A plane of a large board takes a hundred megabytes.
const ENDS_KEPT: usize = 2;

/// The copper and the bodies of one end.
struct End {
    copper: Vec<(usize, Arc<Copper>)>,
    /// What air and surfaces reach.
    open: Soup,
    /// See [`Self::off_faces`].
    off_faces: OnceLock<Soup>,
    /// See [`Surroundings::whole`].
    whole: OnceLock<(Soup, Vec<On>)>,
    has_bodies: bool,
    /// What each triangle of `open` is of, and whether that is copper on a face of a board.
    owners: Vec<(On, bool)>,
}

impl End {
    fn owner(&self, triangle: usize) -> On {
        self.owners.get(triangle).map_or(On::Air, |(on, _)| *on)
    }

    /// What is open in the order that it was given in, with what each triangle is of.
    fn triangles(&self) -> impl Iterator<Item = ([V3; 3], (On, bool))> {
        let places = self.open.places().into_iter().zip(&self.owners);
        places.map(|(place, owner)| (self.open.at(place), *owner))
    }

    /// What is open without the copper on faces of boards.
    fn off_faces(&self) -> &Soup {
        self.off_faces.get_or_init(|| {
            let off = self.triangles().filter(|(_, (_, is_on_face))| !is_on_face);
            Soup::new(off.map(|(t, _)| t))
        })
    }

    /// What is at a point of it.
    fn at(&self, p: V3) -> On {
        let near = self.open.nearest_to(p, f64::INFINITY);
        near.map_or(On::Air, |n| self.owner(n.triangle_b))
    }
}

fn is_same(a: &Flat, b: &Flat) -> bool {
    a.iter().zip(b).all(|(a, b)| a.total_cmp(b).is_eq())
}

/// Whether a way of less than `limit` can come into a box.
fn is_near(bounds: &Box3, ends: [&End; 2], limit: f64) -> bool {
    is_between(bounds, ends.map(|e| e.open.bounds()), limit)
}

/// The same with the boxes around the two ends.
fn is_between(bounds: &Box3, ends: [Option<Box3>; 2], limit: f64) -> bool {
    let [a, b] = ends.map(|e| e.map_or(0.0, |e| apart(bounds, &e)).sqrt());
    a + b < limit
}

impl<'a> Surroundings<'a> {
    /// Without a board or a body yet.
    pub fn new(options: &SpacingOptions) -> Self {
        Self {
            options: *options,
            boards: Vec::new(),
            bodies: Vec::new(),
            known: Mutex::default(),
            halt: Halt::default(),
        }
    }

    /// Ends a search soon after another thread sets `flag`. What [`Self::between`] gives then is of no use: look at the
    /// flag before you take it.
    pub fn stop_by(&mut self, flag: &'a AtomicBool) {
        self.halt = Halt(Some(flag));
    }

    /// Forgets the ends that are kept: a number can now stand for something that was not there.
    fn forget(&mut self) {
        let known = self.known.get_mut();
        known.unwrap_or_else(PoisonError::into_inner).clear();
    }

    /// Adds a board and gives its number, counted from 0. `place` goes from board millimetres, with the height from the middle
    /// of the board, to the frame of the bodies. It turns and moves only.
    pub fn add_board(&mut self, board: &'a ecad_model::Board, place: &Mat4) -> usize {
        let mut finder = SpacingFinder::new(board, &self.options);
        finder.halt = self.halt;
        self.place(Held::Own(Box::new(finder)), place)
    }

    fn place(&mut self, finder: Held<'a>, place: &Mat4) -> usize {
        let [x, y] = finder.origin;
        let place = crate::math::mul(place, &crate::math::translate(x, y, 0.0));
        self.forget();
        self.boards.push(Placed { finder, place });
        self.boards.len() - 1
    }

    /// The triangles of a body. `None` for one that is not there.
    pub fn triangles(&self, body: usize) -> Option<&[[V3; 3]]> {
        self.bodies.get(body).map(|b| &b.triangles[..])
    }

    /// Adds a body and gives its number, counted from 0. Its triangles are where the body is. `conducts` says
    /// whether it is metal: a way over it is then told in [`BodyPath::over`].
    pub fn add_body(&mut self, triangles: Vec<[V3; 3]>, conducts: bool) -> usize {
        self.forget();
        self.bodies.push(Body {
            bounds: around(triangles.iter().flatten().copied()),
            triangles,
            conducts,
            skins: OnceLock::new(),
        });
        self.bodies.len() - 1
    }

    /// The nets that bodies of a component stand on with its pads, for each of `bodies` by its place in that list:
    /// those of its leads. A lead is no farther than 0.15 mm from a pad. `with_joined` takes those that touch leads
    /// of one net for a part of it, which is so when all of them are metal. `None` also for one that touches
    /// pads of several nets alike.
    ///
    /// A mesh with all pins of a part in one has to be divided into its [`pieces`] first.
    pub fn nets_of(
        &self,
        board: usize,
        component: ComponentId,
        bodies: &[usize],
        with_joined: bool,
    ) -> Vec<Option<NetId>> {
        let mut nets = vec![None; bodies.len()];
        let Some(placed) = self.boards.get(board) else {
            return nets;
        };
        let finder = &placed.finder;
        let b = builder(finder.board, &finder.scene, &finder.options);
        let own = finder
            .board
            .pads
            .iter()
            .filter(|p| p.component == Some(component));
        let mut lands: Vec<(NetId, Soup)> = Vec::new();
        for pad in own {
            let Some(net) = pad.net else {
                continue;
            };
            let mut land = Vec::new();
            for side in 0..2 {
                let layer = finder.outer_layer(side);
                if let Some(area) = layer.and_then(|l| b.pad_land(pad, l)) {
                    flat_triangles(&mut land, &area, finder.heights[side], side == 0);
                }
            }
            for t in &mut land {
                *t = t.map(|p| apply(&placed.place, p));
            }
            lands.push((net, Soup::new(land)));
        }
        let own: Vec<Option<(Soup, Box3)>> = bodies
            .iter()
            .map(|&i| {
                let body = self.bodies.get(i)?;
                let soup = Soup::new(body.triangles.iter().copied());
                Some((soup, body.bounds))
            })
            .collect();
        for (net, own) in nets.iter_mut().zip(&own) {
            let Some((soup, _)) = own else {
                continue;
            };
            let near = lands
                .iter()
                .filter_map(|(net, land)| Some((soup.nearest_in(land, ON_PAD)?.distance, *net)));
            let mut near: Vec<(f64, NetId)> = near.collect();
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            if let Some(&(least, first)) = near.first() {
                let mut alike = near.iter().take_while(|n| n.0 < least + JOINED);
                *net = alike.all(|n| n.1 == first).then_some(first);
            }
        }
        if !with_joined {
            return nets;
        }
        // From the leads on to what is joined to them, such as a pad below the body or a frame inside.
        let are_joined = |i: usize, k: usize| {
            let both = own[i].as_ref().zip(own[k].as_ref());
            both.is_some_and(|((a, around), (b, bounds))| {
                apart(around, bounds) <= JOINED * JOINED && a.nearest_in(b, JOINED).is_some()
            })
        };
        let on_pads = nets.clone();
        let mut is_known: Vec<bool> = on_pads.iter().map(Option::is_some).collect();
        for first in 0..nets.len() {
            if is_known[first] {
                continue;
            }
            is_known[first] = true;
            let (mut group, mut found) = (vec![first], BTreeSet::new());
            let mut next = 0;
            while let Some(&i) = group.get(next) {
                next += 1;
                for k in (0..nets.len()).filter(|k| *k != i) {
                    if (on_pads[k].is_some() || !is_known[k]) && are_joined(i, k) {
                        found.extend(on_pads[k]);
                        if !is_known[k] {
                            is_known[k] = true;
                            group.push(k);
                        }
                    }
                }
            }
            // What joins two nets, as the wire of a fuse does, is of neither.
            let net = found.first().filter(|_| found.len() == 1);
            for i in group {
                nets[i] = net.copied();
            }
        }
        nets
    }

    /// The copper and the bodies of an end. Those of the last question are kept until a board or a body is added, as the next
    /// one is often about one of them.
    fn end(&self, of: &SpacingEnd) -> Arc<End> {
        let known = || self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(end) = take_kept(&mut known(), |(own, _)| own == of) {
            return end.1;
        }
        let made = Arc::new(self.end_of(of));
        keep(&mut known(), (of.clone(), Arc::clone(&made)), ENDS_KEPT);
        made
    }

    fn end_of(&self, of: &SpacingEnd) -> End {
        let mut copper = Vec::new();
        let mut triangles: Vec<[V3; 3]> = Vec::new();
        let mut owners = Vec::new();
        for &(board, net) in &of.nets {
            let Some(placed) = self.boards.get(board) else {
                continue;
            };
            let finder = &placed.finder;
            if net >= finder.board.nets.len() {
                continue;
            }
            let b = builder(finder.board, &finder.scene, &finder.options);
            let own = finder.copper(&b, net);
            for (shown, is_on_face) in finder.shown_of(&own).into_iter().zip([true, false]) {
                owners.extend(std::iter::repeat_n(
                    (On::Board { board }, is_on_face),
                    shown.len(),
                ));
                triangles.extend(shown.iter().map(|t| t.map(|p| apply(&placed.place, p))));
            }
            copper.push((board, own));
        }
        for &body in &of.bodies {
            let own = self.triangles(body).unwrap_or_default();
            owners.extend(std::iter::repeat_n((On::Body { body }, false), own.len()));
            triangles.extend_from_slice(own);
        }
        End {
            copper,
            open: Soup::new(triangles),
            off_faces: OnceLock::new(),
            whole: OnceLock::new(),
            has_bodies: !of.bodies.is_empty(),
            owners,
        }
    }

    /// All of an end, also what is inside a board, with what each triangle is of.
    fn whole<'e>(&self, end: &'e End) -> &'e (Soup, Vec<On>) {
        end.whole.get_or_init(|| self.whole_of(end))
    }

    fn whole_of(&self, end: &End) -> (Soup, Vec<On>) {
        let mut triangles: Vec<[V3; 3]> = Vec::new();
        let mut owners = Vec::new();
        for (board, copper) in &end.copper {
            let place = &self.boards[*board].place;
            let own = SpacingFinder::sheets_of(copper);
            owners.extend(std::iter::repeat_n(On::Board { board: *board }, own.len()));
            triangles.extend(own.iter().map(|t| t.map(|p| apply(place, p))));
        }
        for (triangle, (on, _)) in end.triangles() {
            triangles.push(triangle);
            owners.push(on);
        }
        (Soup::new(triangles), owners)
    }

    /// The shortest ways between two ends. What is in both, or in one of them, stops no way and is no surface.
    pub fn between(&self, first: &SpacingEnd, second: &SpacingEnd) -> BodySpacing {
        if let Some(found) = self.on_bare_board(first, second) {
            return found;
        }
        let ends = [self.end(first), self.end(second)];
        if self.halt.is_set() {
            return BodySpacing::default();
        }
        let ends = [&*ends[0], &*ends[1]];
        let on_board: [&OnBoard<'_, 'a>; 2] =
            [&SpacingFinder::clearance, &SpacingFinder::best_creepage];
        let [clearance, creepage] = self.ways(first, second, ends, on_board);
        if self.halt.is_set() {
            return BodySpacing::default();
        }
        BodySpacing {
            gap: self.gap(ends),
            clearance,
            creepage,
            notes: self.notes_for(first, second),
        }
    }

    /// What is left out or assumed of each board, also of those that are not in the way.
    fn notes_for(&self, first: &SpacingEnd, second: &SpacingEnd) -> Vec<(usize, SpacingNote)> {
        let mut notes = Vec::new();
        for (i, placed) in self.boards.iter().enumerate() {
            let nets = first.nets.iter().chain(&second.nets);
            let nets: Vec<NetId> = nets.filter(|n| n.0 == i).map(|n| n.1).collect();
            let own = placed.finder.notes_for(&nets);
            notes.extend(own.into_iter().map(|n| (i, n)));
        }
        notes
    }

    /// The ways between two nets of one board when nothing else comes near to them. `None` when something may, as boxes tell
    /// it. The triangles of large planes take longer than the answer of the board alone.
    fn on_bare_board(&self, first: &SpacingEnd, second: &SpacingEnd) -> Option<BodySpacing> {
        let ([(board, a)], [(other, b)]) = (&first.nets[..], &second.nets[..]) else {
            return None;
        };
        if board != other || !first.bodies.is_empty() || !second.bodies.is_empty() {
            return None;
        }
        let placed = self.boards.get(*board)?;
        let finder = &placed.finder;
        let found = finder.between(*a, *b)?;
        let limit = found.creepage.as_ref()?.length;
        let ends = finder.boxes([*a, *b])?;
        let ends = ends.map(|own| Some(moved(&own, &placed.place)));
        let is_free = (0..self.boards.len())
            .filter(|i| i != board)
            .all(|i| !self.is_board_between(i, ends, limit))
            && (self.bodies.iter()).all(|body| !is_between(&body.bounds, ends, limit));
        if !is_free {
            return None;
        }
        let on = On::Board { board: *board };
        let path = |path: SpacingPath, leg: On| {
            let over = path
                .over
                .iter()
                .map(|&net| Conductor::Copper { board: *board, net });
            let mut over: Vec<Conductor> = over.collect();
            over.sort_unstable();
            BodyPath {
                over,
                ends: [on; 2],
                ..Self::on_board(placed, &path, leg)
            }
        };
        Some(BodySpacing {
            gap: found.gap.map(|p| path(p, On::Air)),
            clearance: found.clearance.map(|p| path(p, On::Air)),
            creepage: found.creepage.map(|p| path(p, on)),
            notes: self.notes_for(first, second),
        })
    }

    /// A way on a board where that is placed.
    fn on_board(placed: &Placed<'_>, path: &SpacingPath, leg: On) -> BodyPath {
        let origin = placed.finder.origin;
        let at = |p: &V3| apply(&placed.place, [p[0] - origin[0], p[1] - origin[1], p[2]]);
        let points: Vec<V3> = path.points.iter().map(at).collect();
        BodyPath {
            length: path.length,
            legs: vec![leg; points.len().saturating_sub(1)],
            points,
            ends: [leg; 2],
            layers: path.layers,
            over: Vec::new(),
        }
    }

    /// The clearance and the creepage of two nets of a board, which are no longer than the `known` ones.
    pub(super) fn on_one_board(
        finder: &'a SpacingFinder<'a>,
        nets: [NetId; 2],
        known: [Option<SpacingPath>; 2],
    ) -> [Option<SpacingPath>; 2] {
        let [first, second] = nets.map(|net| SpacingEnd {
            nets: vec![(0, net)],
            bodies: Vec::new(),
        });
        let mut best = known;
        // The ways without bridges come first and are still there with them, so that a bridge never makes one longer.
        for bridged in [0.0, finder.asked.bridged] {
            let mut all = Self::new(&SpacingOptions {
                bridged,
                ..finder.asked
            });
            all.halt = finder.halt;
            all.place(Held::Lent(finder), &IDENTITY);
            let [clearance, creepage] = best
                .each_ref()
                .map(|path| move |_: &SpacingFinder<'a>, _: &Copper, _: &Copper| path.clone());
            let ends = [all.end(&first), all.end(&second)];
            let found = all.ways(
                &first,
                &second,
                [&ends[0], &ends[1]],
                [&clearance, &creepage],
            );
            best = found.map(|path| {
                path.map(|path| SpacingPath {
                    length: path.length,
                    points: path.points,
                    layers: path.layers,
                    over: Vec::new(),
                })
            });
            if finder.asked.bridged <= 0.0 {
                break;
            }
        }
        best
    }

    /// The clearance and the creepage. `on_board` finds them on a board alone.
    fn ways(
        &self,
        first: &SpacingEnd,
        second: &SpacingEnd,
        ends: [&End; 2],
        on_board: [&OnBoard<'_, 'a>; 2],
    ) -> [Option<BodyPath>; 2] {
        let is_end = |body: usize| first.bodies.contains(&body) || second.bodies.contains(&body);
        let kept = KeptSkins::default();
        let has_bodies = (0..self.bodies.len()).any(|i| !is_end(i));
        let mut creepage = self.on_boards(ends, on_board[1]);
        // Only a possible way can bound either search. A bridge across a slot on the bare
        // board may go through a rib or another board in the assembly.
        if self.options.bridged > 0.0 && (has_bodies || self.boards.len() > 1) {
            creepage = creepage.filter(|path| {
                let limit = path.length + SAME;
                let boards = self.board_skins(ends, limit, false, &kept);
                let air = self.air(ends, &is_end, limit, &boards);
                air.all_free(&path.points)
            });
        }
        let limit = length_of(creepage.as_ref());
        let straight = ends[0].open.nearest_in(&ends[1].open, f64::INFINITY);
        // Ends that touch need no search.
        if let Some(near) = straight.filter(|n| n.distance < SAME && limit > SAME) {
            let stops = [(near.a, None), (near.b, None)];
            creepage = Some(self.path(ends, near.distance, &stops, |_| On::Air));
        }
        let limit = length_of(creepage.as_ref());
        let straight = straight.map(|n| n.distance);
        let size = self.size(ends);
        let search = |limit: f64, include_bodies: bool| {
            deepen(straight?, limit, 16.0 * size, |most| {
                if self.halt.is_set() {
                    return ControlFlow::Break(None);
                }
                match self.creepage(
                    ends,
                    &|i| is_end(i) || !include_bodies,
                    [most, limit],
                    &kept,
                ) {
                    // With all of the scene in reach, no longer way finds what does not hang together.
                    Err(Apart) if most > 2.0 * size => ControlFlow::Break(None),
                    Err(Apart) | Ok(None) => ControlFlow::Continue(()),
                    Ok(found) => ControlFlow::Break(found),
                }
            })
        };
        // A way over the boards alone is still there with bodies on them, and keeps the search among those short. A
        // body can only close a gap that is bridged.
        if self.options.bridged <= 0.0 && has_bodies {
            creepage = search(limit, false).or(creepage);
        }
        creepage = search(length_of(creepage.as_ref()), true).or(creepage);
        if let Some(path) = &mut creepage {
            path.over = self.crossed(path, first, second);
        }

        let limit = length_of(creepage.as_ref());
        let alone = self.on_boards(ends, on_board[0]);
        let clearance = straight.and_then(|straight| {
            deepen(straight, limit, 4.0 * size, |most| {
                if self.halt.is_set() {
                    return ControlFlow::Break(None);
                }
                match self.clearance(ends, &is_end, most, alone.as_ref(), &kept) {
                    None => ControlFlow::Continue(()),
                    found => ControlFlow::Break(found),
                }
            })
        });
        let clearance = clearance.or_else(|| {
            // Air reaches what a surface leads to.
            creepage.clone().map(|path| BodyPath {
                legs: vec![On::Air; path.legs.len()],
                over: Vec::new(),
                ..path
            })
        });
        [clearance, creepage]
    }

    /// The diagonal of a box around everything.
    fn size(&self, ends: [&End; 2]) -> f64 {
        let boards = self.boards.iter().filter_map(|placed| {
            let [x0, y0, x1, y1] = placed.finder.outline();
            (x0 <= x1).then(|| moved(&([x0, y0, 0.0], [x1, y1, 0.0]), &placed.place))
        });
        let open = ends.iter().filter_map(|e| e.open.bounds());
        let all = boards
            .chain(open)
            .chain(self.bodies.iter().map(|b| b.bounds));
        let (low, high) = around(all.flat_map(|b| [b.0, b.1]).filter(|p| p[0].is_finite()));
        distance(low, high)
    }

    fn gap(&self, ends: [&End; 2]) -> Option<BodyPath> {
        let [(from, of_from), (to, of_to)] = ends.map(|end| self.whole(end));
        let near = from.nearest_in(to, f64::INFINITY)?;
        let owners = [*of_from.get(near.triangle_a)?, *of_to.get(near.triangle_b)?];
        Some(BodyPath {
            length: near.distance,
            points: vec![near.a, near.b],
            legs: vec![On::Air],
            ends: owners,
            layers: [
                self.layer_at(ends[0], owners[0], near.a),
                self.layer_at(ends[1], owners[1], near.b),
            ],
            over: Vec::new(),
        })
    }

    /// The best way on a board alone, for each board that both ends have copper on.
    fn on_boards(&self, ends: [&End; 2], find: &OnBoard<'_, 'a>) -> Option<BodyPath> {
        let mut best: Option<BodyPath> = None;
        for (i, a) in &ends[0].copper {
            for (_, b) in ends[1].copper.iter().filter(|(k, _)| k == i) {
                let placed = &self.boards[*i];
                let Some(path) = find(&placed.finder, a, b) else {
                    continue;
                };
                if best.as_ref().is_none_or(|b| path.length < b.length) {
                    best = Some(Self::on_board(placed, &path, On::Board { board: *i }));
                }
            }
        }
        best
    }

    /// The part of the box of a board, in its frame, that ways of less than `limit` stay in. `None` when they do not
    /// come there.
    fn limits(place: &Mat4, ends: [&End; 2], limit: f64, all: Flat) -> Option<Flat> {
        let inverse = rigid_inverse(place);
        let mut limits = all;
        for end in ends {
            let (low, high) = moved(&end.open.bounds()?, &inverse);
            for i in 0..2 {
                limits[i] = limits[i].max(low[i] - limit - 1.0);
                limits[i + 2] = limits[i + 2].min(high[i] + limit + 1.0);
            }
        }
        (limits[0] < limits[2] && limits[1] < limits[3]).then_some(limits)
    }

    /// Whether a way of less than `limit` can come to a board, or over a gap to what lies on it.
    fn is_board_near(&self, board: usize, ends: [&End; 2], limit: f64) -> bool {
        self.is_board_between(board, ends.map(|e| e.open.bounds()), limit)
    }

    /// The same with the boxes around the two ends.
    fn is_board_between(&self, board: usize, ends: [Option<Box3>; 2], limit: f64) -> bool {
        let Some(placed) = self.boards.get(board) else {
            return false;
        };
        let [x0, y0, x1, y1] = placed.finder.outline();
        if x0 > x1 {
            return false;
        }
        let [top, bottom] = placed.finder.heights;
        let own = moved(&([x0, y0, bottom], [x1, y1, top]), &placed.place);
        let gap = TOUCH + placed.finder.coat() + self.options.bridged.max(0.0);
        is_between(&own, ends, limit + 2.0 * gap)
    }

    /// The surfaces of the boards that a way of less than `limit` can come to.
    fn board_skins(
        &self,
        ends: [&End; 2],
        limit: f64,
        bridges: bool,
        kept: &KeptSkins,
    ) -> Vec<(usize, Rc<Vec<Skin>>)> {
        let mut found = Vec::new();
        // Something else can be in what is filled.
        let is_alone = self.boards.len() < 2 && self.bodies.is_empty();
        for (i, placed) in self.boards.iter().enumerate() {
            if !self.is_board_near(i, ends, limit) {
                continue;
            }
            let all = placed.finder.outline();
            let Some(limits) = Self::limits(&placed.place, ends, limit, all) else {
                continue;
            };
            let known = kept.borrow().get(&(i, bridges)).cloned();
            if let Some((_, skins)) = known.filter(|(of, _)| is_same(of, &limits)) {
                found.push((i, skins));
                continue;
            }
            let copper = ends.iter().flat_map(|e| &e.copper);
            let copper = copper.filter(|(b, _)| *b == i).map(|(_, c)| &**c);
            let copper: Vec<&Copper> = copper.collect();
            let within = (!is_same(&limits, &all)).then_some(limits);
            let place = |own: Vec<[V3; 3]>| -> Vec<[V3; 3]> {
                let placed = own.iter().map(|t| t.map(|p| apply(&placed.place, p)));
                placed.collect()
            };
            let skins = if bridges {
                Skin::pieces(&place(placed.finder.bridges_within(within)))
            } else {
                let solids = placed.finder.surfaces_within(within, &copper).into_iter();
                let solids = solids.filter_map(|own| {
                    let skin = Skin::solid(&place(own.triangles))?;
                    let sleeve = |wall: WallBelow| {
                        let tier = placed.finder.tiers().get(wall.tier);
                        let filled = tier.filter(|_| is_alone).map_or(&[][..], |t| &t.filled);
                        Sleeve::new(wall, filled, &placed.place)
                    };
                    let walls = own.walls.into_iter().map(sleeve);
                    Some(skin.with_sleeves(walls.collect()))
                });
                solids.collect()
            };
            let skins = Rc::new(skins);
            kept.borrow_mut()
                .insert((i, bridges), (limits, Rc::clone(&skins)));
            found.push((i, skins));
        }
        found
    }

    /// A way of less than the first of the two limits. The second is the length of one that is known.
    fn creepage(
        &self,
        ends: [&End; 2],
        is_end: &dyn Fn(usize) -> bool,
        [limit, known]: [f64; 2],
        kept: &KeptSkins,
    ) -> Result<Option<BodyPath>, Apart> {
        let near = |i: &usize| !is_end(*i) && is_near(&self.bodies[*i].bounds, ends, limit);
        let near: Vec<usize> = (0..self.bodies.len()).filter(near).collect();
        let bridged = self.options.bridged;
        let reach = if bridged.is_finite() {
            bridged.max(TOUCH)
        } else {
            TOUCH
        };
        // Bodies change nothing about a board that they are not near to.
        let has_leads = ends.iter().any(|e| e.has_bodies);
        let is_board_near = |i: &usize| self.is_board_near(*i, ends, limit);
        let boards: Vec<usize> = (0..self.boards.len()).filter(is_board_near).collect();
        let is_bare = near.is_empty() && !has_leads && boards.len() < 2;
        // With bridges, the way that is known on a board alone is the shortest already.
        let is_own = |i: &usize| matches!(self.boards[*i].finder, Held::Own(_));
        if is_bare && bridged > 0.0 && boards.iter().any(is_own) {
            return Err(Apart);
        }
        let has_more = || {
            let mut pairs = (ends[0].copper.iter())
                .flat_map(|(_, a)| ends[1].copper.iter().map(move |(i, b)| (i, a, b)));
            pairs.any(|(i, a, b)| {
                let placed = self.boards.get(*i);
                placed.is_some_and(|placed| placed.finder.has_more(a, b, limit))
            })
        };
        if is_bare && !has_more() {
            return Err(Apart);
        }
        // Copper lies exactly on the surface, so nothing has to be brought together. What a way bridges on a board
        // alone are its narrow openings, which have spans across them.
        let (touch, reach) = if is_bare {
            (ON_SURFACE, ON_SURFACE)
        } else {
            (TOUCH, reach)
        };
        let boards = self.board_skins(ends, limit, false, kept);
        let coat = |on: On| match on {
            On::Board { board } if !is_bare => {
                (self.boards.get(board)).map_or(0.0, |b| b.finder.coat())
            }
            On::Board { .. } | On::Body { .. } | On::Air => 0.0,
        };
        let mut all: Vec<(On, &Skin)> = Vec::new();
        for (board, skins) in &boards {
            all.extend(skins.iter().map(|s| (On::Board { board: *board }, s)));
        }
        for &body in &near {
            let own = self.bodies[body].skins().iter();
            let own = own.filter(|s| is_near(&s.bounds(), ends, limit));
            all.extend(own.map(|s| (On::Body { body }, s)));
        }
        // The bridge is a surface for the search only. Unlike the board itself it can be
        // covered by a body, and it never blocks a way through the actual opening.
        let solids = all.iter().map(|(_, s)| *s).collect();
        let bridges = (bridged > 0.0).then(|| self.board_skins(ends, limit, true, kept));
        for (_, skins) in bridges.iter().flatten() {
            all.extend(skins.iter().map(|s| (On::Air, s)));
        }
        let coats: Vec<f64> = all.iter().map(|(on, _)| coat(*on)).collect();
        let reached = reached(&all, &coats, ends[0], [touch, reach]);
        let leads_there = |i: &usize| {
            let reach = reach.max(touch + coats[*i]);
            let near = all[*i].1.soup.nearest_in(&ends[1].open, reach);
            near.is_some()
        };
        if !reached.iter().any(leads_there) {
            return Err(Apart);
        }
        let grounds = reached.iter().map(|&i| Ground {
            skin: all[i].1,
            is_board: matches!(all[i].0, On::Board { .. }),
            coat: coats[i],
        });
        let land = Land {
            grounds: grounds.collect(),
            solids,
            ends: [&ends[0].open, &ends[1].open],
            off_faces: [ends[0].off_faces(), ends[1].off_faces()],
            touch,
            reach,
            halt: self.halt,
        };
        let of = |ground: Option<usize>| ground.map_or(On::Air, |g| all[reached[g]].0);
        let found = land.shortest(limit - SAME, limit >= known);
        Ok(found.map(|(length, stops)| self.path(ends, length, &stops, of)))
    }

    fn path(
        &self,
        ends: [&End; 2],
        length: f64,
        stops: &[Stop],
        of: impl Fn(Option<usize>) -> On,
    ) -> BodyPath {
        let mut points: Vec<V3> = Vec::new();
        let mut legs: Vec<On> = Vec::new();
        for (i, (p, ground)) in stops.iter().enumerate() {
            let on = of(*ground);
            if let Some(last) = points.last() {
                if distance(*last, *p) < 1e-7 {
                    if let Some(leg) = legs.last_mut().filter(|_| i + 1 < stops.len()) {
                        *leg = on;
                    }
                    continue;
                }
                // Three points on one line are two.
                if let [.., before, last] = points[..]
                    && let [.., a, b] = legs[..]
                    && a == b
                    && distance(before, last) + distance(last, *p) - distance(before, *p) < 1e-9
                {
                    points.pop();
                    legs.pop();
                }
            }
            points.push(*p);
            legs.push(on);
        }
        legs.pop();
        let at = |p: Option<&V3>, end: usize| p.map_or(On::Air, |p| ends[end].at(*p));
        let owners = [at(points.first(), 0), at(points.last(), 1)];
        let layer =
            |p: Option<&V3>, i: usize| p.and_then(|p| self.layer_at(ends[i], owners[i], *p));
        BodyPath {
            length,
            layers: [layer(points.first(), 0), layer(points.last(), 1)],
            points,
            legs,
            ends: owners,
            over: Vec::new(),
        }
    }

    /// The copper layer at a point of a board.
    fn layer_at(&self, end: &End, on: On, p: V3) -> Option<Layer> {
        let On::Board { board } = on else {
            return None;
        };
        let placed = self.boards.get(board)?;
        let [x, y, z] = apply(&rigid_inverse(&placed.place), p);
        if let Some(side) = placed
            .finder
            .heights
            .iter()
            .position(|h| (h - z).abs() < SAME)
        {
            return placed.finder.outer_layer(side);
        }
        // A plated wall passes through layers even where they have no copper of this net.
        let copper = end.copper.iter().filter(|(i, _)| *i == board);
        let sheets = copper.flat_map(|(_, c)| &c.sheets);
        let mut foils =
            sheets.filter(|s| s.layer.is_some() && s.bottom - SAME <= z && z <= s.top + SAME);
        foils
            .find(|s| {
                s.edges.is_within([x, y, 0.0], SAME)
                    || s.region
                        .iter()
                        .any(|shape| Rings::of(shape).contain([x, y]))
            })?
            .layer
    }

    fn air<'b>(
        &'b self,
        ends: [&'b End; 2],
        is_end: &dyn Fn(usize) -> bool,
        limit: f64,
        boards: &'b [(usize, Rc<Vec<Skin>>)],
    ) -> Air<'b> {
        let near = |i: &usize| !is_end(*i) && is_near(&self.bodies[*i].bounds, ends, limit);
        let bodies = (0..self.bodies.len())
            .filter(near)
            .flat_map(|i| self.bodies[i].skins());
        let bodies = bodies.filter(|s| is_near(&s.bounds(), ends, limit));
        let solids = boards.iter().flat_map(|(_, s)| s.iter()).chain(bodies);
        Air {
            solids: solids.collect(),
            ends: [&ends[0].open, &ends[1].open],
            halt: self.halt,
        }
    }

    fn clearance(
        &self,
        ends: [&End; 2],
        is_end: &dyn Fn(usize) -> bool,
        limit: f64,
        alone: Option<&BodyPath>,
        kept: &KeptSkins,
    ) -> Option<BodyPath> {
        let boards = self.board_skins(ends, limit, false, kept);
        let air = self.air(ends, is_end, limit, &boards);
        // Even a way between nets on one board can be blocked by another board.
        let alone = alone
            .filter(|path| path.length <= limit)
            .filter(|path| air.all_free(&path.points))
            .map(|path| BodyPath {
                legs: vec![On::Air; path.legs.len()],
                ..path.clone()
            });
        let limit = alone.as_ref().map_or(limit, |a| a.length);
        let Some((length, points)) = air.shortest(limit - SAME) else {
            return alone;
        };
        let stops: Vec<Stop> = points.into_iter().map(|p| (p, None)).collect();
        Some(self.path(ends, length, &stops, |_| On::Air))
    }

    /// The conductors under a creepage path that are of neither end.
    fn crossed(&self, path: &BodyPath, first: &SpacingEnd, second: &SpacingEnd) -> Vec<Conductor> {
        let mut found = Vec::new();
        for (i, placed) in self.boards.iter().enumerate() {
            let inverse = rigid_inverse(&placed.place);
            let finder = &placed.finder;
            let nets = first.nets.iter().chain(&second.nets);
            let nets: Vec<NetId> = nets.filter(|n| n.0 == i).map(|n| n.1).collect();
            let on = On::Board { board: i };
            let legs = path.points.array_windows::<2>().zip(&path.legs);
            let b = builder(finder.board, &finder.scene, &finder.options);
            for ([p, q], _) in legs.filter(|(_, leg)| **leg == on) {
                let leg = SpacingPath {
                    length: 0.0,
                    points: [p, q]
                        .map(|p| {
                            let [x, y, z] = apply(&inverse, *p);
                            // The faces are told by their exact heights.
                            let face = finder.heights.iter().find(|h| (*h - z).abs() < SAME);
                            finder.place([x, y], face.copied().unwrap_or(z))
                        })
                        .into(),
                    layers: [None; 2],
                    over: Vec::new(),
                };
                let nets = finder.crossed(&b, &leg, &nets).into_iter();
                found.extend(nets.map(|net| Conductor::Copper { board: i, net }));
            }
        }
        for leg in &path.legs {
            if let On::Body { body } = *leg
                && self.bodies[body].conducts
            {
                found.push(Conductor::Body { body });
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// Nothing leads from one end to the other over the surfaces that are near.
struct Apart;

/// Looks for a way of not much more than the straight distance first, then of twice that and so on, so that
/// only what is near is looked at. `most` ends it. A way of `limit` is known, and none is shorter than `straight`.
fn deepen<T>(
    straight: f64,
    limit: f64,
    most: f64,
    mut look: impl FnMut(f64) -> ControlFlow<Option<T>>,
) -> Option<T> {
    if limit <= straight + SAME {
        return None;
    }
    let mut within = 1.5 * straight + 1.0;
    loop {
        if let ControlFlow::Break(found) = look(within.min(limit)) {
            return found;
        }
        if within >= limit.min(most) {
            return None;
        }
        within *= 2.0;
    }
}

fn length_of(path: Option<&BodyPath>) -> f64 {
    path.map_or(f64::INFINITY, |p| p.length)
}

/// The surfaces that hang together with an end, over gaps of up to `reach` or `touch` and the coats of both, by index.
fn reached(all: &[(On, &Skin)], coats: &[f64], from: &End, [touch, reach]: [f64; 2]) -> Vec<usize> {
    let mut is_known = vec![false; all.len()];
    let mut found = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let bounds: Vec<Box3> = all.iter().map(|(_, s)| s.bounds()).collect();
    let mut spread = |soup: &Soup, around: &Box3, coat: f64, open: &mut Vec<usize>| {
        for (i, (_, skin)) in all.iter().enumerate() {
            let reach = reach.max(touch + coat + coats[i]);
            if !is_known[i]
                && apart(around, &bounds[i]) <= reach * reach
                && skin.soup.nearest_in(soup, reach).is_some()
            {
                is_known[i] = true;
                open.push(i);
            }
        }
    };
    if let Some(around) = from.open.bounds() {
        spread(&from.open, &around, 0.0, &mut open);
    }
    while let Some(i) = open.pop() {
        found.push(i);
        spread(&all[i].1.soup, &bounds[i], coats[i], &mut open);
    }
    found.sort_unstable();
    found
}
