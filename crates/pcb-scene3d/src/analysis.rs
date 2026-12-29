//! The board as closed solids of its physical parts, for analysis.
//!
//! [`crate::build_scene`] makes faces for a picture: copper without thickness inside the board,
//! hole walls without thickness, coats with gaps between them. [`build`] makes the bodies
//! instead: every dielectric layer, every island of copper, the wall of every plated hole, caps,
//! fills and plated edges, each with the thickness that the board gives. They do not overlap.
//! Each body has an id, its net, its layer and the objects of the board it comes from.
//!
//! Nothing is guessed in silence. A thickness that the board does not give is taken from
//! [`AnalysisOptions`] and named in [`Analysis::findings`], beside what is contradictory and what
//! is not built. Which materials the bodies have, what conducts and how to mesh them is up to the
//! caller: [`Solid::mesh`] is a closed surface to look at and to measure, not a mesh whose
//! quality has been checked for a solver.
//!
//! ```
//! use ecad_model::board::{Board, EdgeContour, PlatedEdge, Plating};
//! use ecad_model::geometry::{Contour, Point, mm};
//! use ecad_model::layer::LayerSpan;
//! use pcb_scene3d::analysis::{AnalysisOptions, Role, build};
//!
//! let board = Board {
//!     thickness: mm(1.6),
//!     copper_layer_count: 2,
//!     outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
//!     plated_edges: vec![PlatedEdge {
//!         contour: EdgeContour::Outline(0),
//!         part: Some([Point::ZERO, Point::from_mm(20.0, 0.0)]),
//!         net: None,
//!         span: LayerSpan::THROUGH,
//!         thickness: None,
//!     }],
//!     plating: Plating { edge: Some(mm(0.025)), ..Plating::default() },
//!     ..Board::default()
//! };
//! let analysis = build(&board, &AnalysisOptions::default());
//! let plating = analysis.solids.iter().find(|s| s.role == Role::EdgePlating).unwrap();
//! assert!((plating.volume() - 20.0 * 0.025 * plating.height()).abs() < 1e-6);
//! ```

mod contacts;
mod finding;
mod snapshot;
pub(crate) mod solids;
mod view;

use std::fmt;

use ecad_model::board::{Board, HoleFill, NetId, ValueSource};
use ecad_model::geometry::Point;
use ecad_model::layer::{Layer, Side};
use ecad_model::plane2d::ring_contains;

pub use finding::{EdgeProblem, Finding, Severity, Thickness};
pub use snapshot::AnalysisSnapshot;
pub use view::AnalysisView;

use crate::feature::Revision;
pub use crate::jobs::Progress;
use crate::jobs::Watch;
use crate::mesh::{Mesh, Xy, ring_area};
use crate::surface::Region;
use crate::{edges, levels};

/// How to build the solids. The thicknesses are used where the board gives none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnalysisOptions {
    /// Largest distance a chord may stray from a true arc, millimetres. It is independent of
    /// [`crate::SceneOptions::tolerance`], which is for pictures.
    pub tolerance: f64,
    /// Thickness of a copper foil, millimetres.
    pub foil: f64,
    /// Thickness of the copper on the walls of holes, millimetres.
    pub hole_wall: f64,
    /// Thickness of the copper that closes a capped hole, millimetres.
    pub cap: f64,
    /// Thickness of the copper on plated edges, millimetres.
    pub edge: f64,
}

impl Default for AnalysisOptions {
    fn default() -> Self {
        Self {
            tolerance: 0.001,
            foil: levels::DEFAULT_COPPER,
            hole_wall: edges::DEFAULT_PLATING,
            cap: edges::DEFAULT_PLATING,
            edge: edges::DEFAULT_PLATING,
        }
    }
}

/// A hole of the board, by what it was drilled for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", content = "index", rename_all = "snake_case")
)]
pub enum HoleRef {
    /// By index in [`Board::pads`].
    Pad(usize),
    /// By index in [`Board::vias`].
    Via(usize),
    /// By index in [`Board::holes`].
    Hole(usize),
}

impl HoleRef {
    /// The net of the pad or the via. A hole of its own has none.
    pub(crate) fn net(self, board: &Board) -> Option<NetId> {
        match self {
            Self::Pad(i) => board.pads.get(i)?.net,
            Self::Via(i) => board.vias.get(i)?.net,
            Self::Hole(_) => None,
        }
    }
}

impl fmt::Display for HoleRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Origin::from(*self).fmt(f)
    }
}

/// The part of a board a solid is a piece of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
pub enum Part {
    /// A layer of the stack that is no copper. `below` is the copper layer above it (`None` over
    /// the first one), `row` counts the layers from there down to the next copper.
    Dielectric {
        /// The copper layer above.
        below: Option<Layer>,
        /// Counts from 0.
        row: u16,
    },
    /// What fills the gaps in an inner copper layer.
    Resin {
        /// The layer.
        layer: Layer,
    },
    /// The copper of one net on a layer.
    Foil {
        /// The layer.
        layer: Layer,
        /// `None` for copper without a net.
        net: Option<NetId>,
    },
    /// The copper on the wall of a hole.
    HoleWall {
        /// The hole.
        hole: HoleRef,
    },
    /// The copper that closes a hole on a side.
    Cap {
        /// The hole.
        hole: HoleRef,
        /// The side.
        side: Side,
    },
    /// What fills a hole.
    Fill {
        /// The hole.
        hole: HoleRef,
    },
    /// What plugs a hole on a side.
    Plug {
        /// The hole.
        hole: HoleRef,
        /// The side.
        side: Side,
    },
    /// The copper on an edge.
    Edge {
        /// Index in [`Board::plated_edges`].
        edge: usize,
    },
}

/// Names a solid of one board. The same board gives the same ids, wherever a host places it: an
/// assembly of several boards needs its own number for each placement beside it. The indices in
/// it are those of the board, so an edit that moves them, or that splits copper, changes ids;
/// [`Analysis::revision`] tells one version from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SolidId {
    /// The stack region, by index in [`Board::stack_regions`]. `None` for the board's own stack.
    pub region: Option<usize>,
    /// What it is a piece of.
    pub part: Part,
    /// Counts the pieces from 0, sorted by the first object they come from, then by size.
    pub piece: u32,
}

impl fmt::Display for SolidId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let side = |side: &Side| match side {
            Side::Top => "top",
            Side::Bottom => "bottom",
        };
        if let Some(region) = self.region {
            write!(f, "region:{region}/")?;
        }
        match &self.part {
            Part::Dielectric { below, row } => {
                let above = below.map_or_else(|| "face".to_owned(), Layer::key);
                write!(f, "dielectric/{above}/{row}")?;
            }
            Part::Resin { layer } => write!(f, "resin/{}", layer.key())?,
            Part::Foil {
                layer,
                net: Some(net),
            } => write!(f, "foil/{}/net:{net}", layer.key())?,
            Part::Foil { layer, net: None } => write!(f, "foil/{}/no-net", layer.key())?,
            Part::HoleWall { hole } => write!(f, "wall/{hole}")?,
            Part::Cap { hole, side: s } => write!(f, "cap/{hole}/{}", side(s))?,
            Part::Fill { hole } => write!(f, "fill/{hole}")?,
            Part::Plug { hole, side: s } => write!(f, "plug/{hole}/{}", side(s))?,
            Part::Edge { edge } => write!(f, "edge/{edge}")?,
        }
        write!(f, "#{}", self.piece)
    }
}

/// What a solid is for. A host gives it a material by this, its layer and its stack row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
pub enum Role {
    /// Laminate, prepreg, bonding film or stiffener, or resin between inner copper.
    Dielectric,
    /// Copper foil with its finish and plating not told apart.
    Foil,
    /// Plated wall of a hole.
    HoleWall {
        /// Whether the routed edge cuts the hole open (a castellation).
        is_castellated: bool,
    },
    /// Copper that closes a hole.
    Cap,
    /// Plated edge.
    EdgePlating,
    /// What fills or plugs a hole.
    Fill {
        /// `None` when the board does not say what it is.
        material: Option<HoleFill>,
    },
}

impl Role {
    /// A stable name of its kind, the one in the serde form, such as `edge_plating`. [`fmt::Display`] has
    /// words for people, which tell a castellation from a whole wall and one fill from another.
    pub fn name(self) -> &'static str {
        match self {
            Self::Dielectric => "dielectric",
            Self::Foil => "foil",
            Self::HoleWall { .. } => "hole_wall",
            Self::Cap => "cap",
            Self::EdgePlating => "edge_plating",
            Self::Fill { .. } => "fill",
        }
    }

    /// Whether it is a conductor, `None` for a fill of unknown material.
    pub fn conducts(self) -> Option<bool> {
        match self {
            Self::Dielectric => Some(false),
            Self::Foil | Self::HoleWall { .. } | Self::Cap | Self::EdgePlating => Some(true),
            Self::Fill { material } => material.map(|f| f == HoleFill::Conductive),
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Dielectric => "dielectric",
            Self::Foil => "copper foil",
            Self::HoleWall {
                is_castellated: false,
            } => "hole wall",
            Self::HoleWall {
                is_castellated: true,
            } => "castellation",
            Self::Cap => "cap",
            Self::EdgePlating => "edge plating",
            Self::Fill { material: None } => "fill, unknown",
            Self::Fill {
                material: Some(HoleFill::Insulating),
            } => "fill, insulating",
            Self::Fill {
                material: Some(HoleFill::Conductive),
            } => "fill, conductive",
        })
    }
}

/// An object of the board that a solid comes from, by its index there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", content = "index", rename_all = "snake_case")
)]
pub enum Origin {
    /// In [`Board::pads`].
    Pad(usize),
    /// In [`Board::vias`].
    Via(usize),
    /// In [`Board::holes`].
    Hole(usize),
    /// In [`Board::tracks`].
    Track(usize),
    /// In [`Board::zones`].
    Zone(usize),
    /// In [`Board::graphics`].
    Graphic(usize),
    /// In [`Board::texts`].
    Text(usize),
    /// In [`Board::plated_edges`].
    PlatedEdge(usize),
    /// In [`Board::stackup`], or in the layers of the solid's stack region.
    StackRow(usize),
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, i) = match self {
            Self::Pad(i) => ("pad", i),
            Self::Via(i) => ("via", i),
            Self::Hole(i) => ("hole", i),
            Self::Track(i) => ("track", i),
            Self::Zone(i) => ("zone", i),
            Self::Graphic(i) => ("graphic", i),
            Self::Text(i) => ("text", i),
            Self::PlatedEdge(i) => ("plated edge", i),
            Self::StackRow(i) => ("stack row", i),
        };
        write!(f, "{name}:{i}")
    }
}

impl From<HoleRef> for Origin {
    fn from(hole: HoleRef) -> Self {
        match hole {
            HoleRef::Pad(i) => Self::Pad(i),
            HoleRef::Via(i) => Self::Via(i),
            HoleRef::Hole(i) => Self::Hole(i),
        }
    }
}

fn region_area(region: &Region) -> f64 {
    rings_area(region.iter().flatten())
}

/// The area between an outline and its holes, which wind the other way. Nothing has 0 and not the -0 that a
/// sum of no `f64` is.
fn rings_area<'a>(rings: impl Iterator<Item = &'a Vec<Xy>>) -> f64 {
    rings.fold(0.0, |area, ring| area + ring_area(ring))
}

/// Whether a point is in the area between an outline and its holes.
fn holds<'a>(rings: impl Iterator<Item = &'a Vec<Xy>>, p: Xy) -> bool {
    rings.filter(|ring| ring_contains(ring, p)).count() % 2 == 1
}

/// One closed body of the board: a prism with vertical walls.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Solid {
    /// Its name.
    pub id: SolidId,
    /// What it is for.
    pub role: Role,
    /// Its net. Only what the board says, also when it touches copper of a net.
    pub net: Option<NetId>,
    /// The copper layer of a foil, of resin between it, and of a cap.
    pub layer: Option<Layer>,
    /// The objects it comes from, sorted.
    pub origins: Vec<Origin>,
    /// The thickness it is specified by, millimetres: height of a layer or cap, thickness of the
    /// copper on a wall or edge. For a fill it is its height.
    pub thickness: f64,
    /// [`ValueSource::File`] when the board gives that thickness, [`ValueSource::Estimate`] when
    /// it comes from [`AnalysisOptions`] or from dividing up the board.
    pub thickness_source: ValueSource,
    /// Its lower end, in scene millimetres (PV-SCN-1).
    pub bottom: f64,
    /// Its upper end.
    pub top: f64,
    /// Its section in scene millimetres: the outline counter-clockwise, then its holes clockwise.
    pub rings: Vec<Vec<Xy>>,
}

impl Solid {
    /// Volume, mm³.
    pub fn volume(&self) -> f64 {
        self.area() * self.height()
    }

    /// Area of its section, mm². For a foil it is the copper seen from above.
    pub fn area(&self) -> f64 {
        rings_area(self.rings.iter())
    }

    /// The part of [`Self::area`] in a box of scene millimetres, such as a cell of a grid. The cells of a grid
    /// add up to the whole.
    pub fn area_in(&self, min: Xy, max: Xy) -> f64 {
        let limits = [min[0], min[1], max[0], max[1]];
        let rings = self.rings.iter().filter_map(|ring| {
            let around = crate::surface::bounds(std::slice::from_ref(ring))?;
            contacts::within(ring, &around, &limits)
        });
        rings.fold(0.0, |area, ring| area + ring_area(&ring))
    }

    /// Extent along Z, millimetres.
    pub fn height(&self) -> f64 {
        self.top - self.bottom
    }

    /// Whether a point is inside.
    pub fn contains(&self, [x, y, z]: [f64; 3]) -> bool {
        self.bottom < z && z < self.top && holds(self.rings.iter(), [x, y])
    }

    /// Its closed surface with normals to the outside, named by its id.
    pub fn mesh(&self, material: usize) -> Mesh {
        let mut mesh = Mesh::new(self.id.to_string(), material).on(view::layer_of(self.id.part));
        mesh.prism(&self.rings, self.bottom, self.top);
        mesh
    }
}

/// Two solids that touch over an area.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Contact {
    /// Indices in [`Analysis::solids`], the smaller first.
    pub solids: [usize; 2],
    /// Shared area, mm².
    pub area: f64,
}

/// Solids that conduct and are joined by contacts.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Conductor {
    /// Indices in [`Analysis::solids`], sorted.
    pub solids: Vec<usize>,
    /// The nets of its solids, sorted. More than one is a net tie or a short circuit.
    pub nets: Vec<NetId>,
}

/// The physical parts of one board.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Analysis {
    /// The board point at the origin of the coordinates, as in [`crate::Scene::origin`].
    pub origin: Point,
    /// Finished thickness of the board, millimetres.
    pub thickness: f64,
    /// Tells this geometry from another. It follows from the solids alone, so the same board and
    /// options give the same number in every run.
    pub revision: Revision,
    /// The bodies, sorted by id.
    pub solids: Vec<Solid>,
    /// Which conductors and fills touch each other. Dielectrics are left out.
    pub contacts: Vec<Contact>,
    /// The solids that conduct, grouped by what touches. A fill of unknown material joins none.
    pub conductors: Vec<Conductor>,
    /// What was assumed, is missing, contradictory or not built.
    pub findings: Vec<Finding>,
}

impl Analysis {
    /// The solid with an id.
    pub fn solid(&self, id: SolidId) -> Option<&Solid> {
        let at = self.solids.binary_search_by_key(&id, |s| s.id).ok()?;
        self.solids.get(at)
    }

    /// The conductor a solid belongs to, both by index.
    pub fn conductor_of(&self, solid: usize) -> Option<usize> {
        let mut conductors = self.conductors.iter();
        conductors.position(|c| c.solids.binary_search(&solid).is_ok())
    }
}

/// Builds the solids of a board, their contacts and the findings.
///
/// Solder mask, silkscreen, paste, surface finish and components are not part of it. It works on as many threads as
/// [`crate::jobs::threads`] says.
#[expect(
    clippy::missing_panics_doc,
    reason = "only a host that says no stops the work, and there is none"
)]
pub fn build(board: &Board, options: &AnalysisOptions) -> Analysis {
    build_while(board, options, &|_| true).expect("nothing stops it")
}

/// As [`build`], for a host that shows how far it is or wants to end it early, as when another board is opened.
///
/// `keep_going` is asked again and again, from several threads. When it says no the work ends soon, and there is no
/// analysis. [`Progress::total`] counts the layers and what lies between them; it grows once, when the solids are
/// there and their contacts are looked for.
///
/// ```
/// use std::sync::atomic::{AtomicBool, Ordering};
///
/// use ecad_model::board::Board;
/// use pcb_scene3d::analysis::{AnalysisOptions, build_while};
///
/// // Another thread clears it when the board is closed.
/// let is_wanted = AtomicBool::new(true);
/// let go_on = |_| is_wanted.load(Ordering::Relaxed);
/// let analysis = build_while(&Board::default(), &AnalysisOptions::default(), &go_on);
/// assert!(analysis.is_some());
/// ```
pub fn build_while(
    board: &Board,
    options: &AnalysisOptions,
    keep_going: &(dyn Fn(Progress) -> bool + Sync),
) -> Option<Analysis> {
    solids::analyse(board, options, &Watch::new(keep_going, 0, 0))
}

/// The solids of a board with only some of its holes, without looking for contacts.
#[cfg(feature = "step")]
pub(crate) fn solids_with(
    board: &Board,
    options: &AnalysisOptions,
    drilled: &std::collections::BTreeSet<HoleRef>,
) -> Vec<Solid> {
    let watch = Watch::new(&|_| true, 0, 0);
    solids::bodies(board, options, Some(drilled), &watch).map_or_else(Vec::new, |b| b.solids)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-SOLID-2.5
    #[test]
    fn a_point_on_an_edge_has_the_side_that_it_has_in_two_dimensions() {
        let ring = vec![[0.0, 0.0], [7.0, 3.0], [0.0, 3.0]];
        // The slanted edge at two heights, where rounding decides.
        for (p, is_inside) in [([1.4, 0.6], true), ([2.8, 1.2], true), ([5.6, 2.4], true)] {
            assert_eq!(holds([&ring].into_iter(), p), is_inside);
        }
        assert!(holds([&ring].into_iter(), [1.0, 2.0]));
    }
}
