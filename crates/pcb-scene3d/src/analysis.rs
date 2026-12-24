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
mod solids;
mod view;

use std::fmt;

use ecad_model::board::{Board, HoleFill, NetId, ValueSource};
use ecad_model::geometry::Point;
use ecad_model::layer::{Layer, Side};

pub use finding::{EdgeProblem, Finding, Severity, Thickness};
pub use view::AnalysisView;

use crate::feature::Revision;
use crate::mesh::{Mesh, ring_area};
use crate::surface::Region;
use crate::{drills, edges, levels};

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
pub enum HoleRef {
    /// By index in [`Board::pads`].
    Pad(usize),
    /// By index in [`Board::vias`].
    Via(usize),
    /// By index in [`Board::holes`].
    Hole(usize),
}

impl fmt::Display for HoleRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pad(i) => write!(f, "pad:{i}"),
            Self::Via(i) => write!(f, "via:{i}"),
            Self::Hole(i) => write!(f, "hole:{i}"),
        }
    }
}

/// The part of a board a solid is a piece of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
    Resin(Layer),
    /// The copper of one net on a layer. `None` is copper without a net.
    Foil(Layer, Option<NetId>),
    /// The copper on the wall of a hole.
    HoleWall(HoleRef),
    /// The copper that closes a hole on a side.
    Cap(HoleRef, Side),
    /// What fills a hole.
    Fill(HoleRef),
    /// What plugs a hole on a side.
    Plug(HoleRef, Side),
    /// The copper on an edge, by index in [`Board::plated_edges`].
    Edge(usize),
}

/// Names a solid of one board. The same board gives the same ids, wherever a host places it: an
/// assembly of several boards needs its own number for each placement beside it. The indices in
/// it are those of the board, so an edit that moves them, or that splits copper, changes ids;
/// [`Analysis::revision`] tells one version from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
            Part::Resin(layer) => write!(f, "resin/{}", layer.key())?,
            Part::Foil(layer, Some(net)) => write!(f, "foil/{}/net:{net}", layer.key())?,
            Part::Foil(layer, None) => write!(f, "foil/{}/no-net", layer.key())?,
            Part::HoleWall(hole) => write!(f, "wall/{hole}")?,
            Part::Cap(hole, s) => write!(f, "cap/{hole}/{}", side(s))?,
            Part::Fill(hole) => write!(f, "fill/{hole}")?,
            Part::Plug(hole, s) => write!(f, "plug/{hole}/{}", side(s))?,
            Part::Edge(edge) => write!(f, "edge/{edge}")?,
        }
        write!(f, "#{}", self.piece)
    }
}

/// What a solid is for. A host gives it a material by this, its layer and its stack row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// What fills or plugs a hole; `None` when the board does not say what it is.
    Fill(Option<HoleFill>),
}

impl Role {
    /// Whether it is a conductor, `None` for a fill of unknown material.
    pub fn conducts(self) -> Option<bool> {
        match self {
            Self::Dielectric => Some(false),
            Self::Foil | Self::HoleWall { .. } | Self::Cap | Self::EdgePlating => Some(true),
            Self::Fill(fill) => fill.map(|f| f == HoleFill::Conductive),
        }
    }
}

/// An object of the board that a solid comes from, by its index there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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

impl From<HoleRef> for Origin {
    fn from(hole: HoleRef) -> Self {
        match hole {
            HoleRef::Pad(i) => Self::Pad(i),
            HoleRef::Via(i) => Self::Via(i),
            HoleRef::Hole(i) => Self::Hole(i),
        }
    }
}

/// A section that is the same from `bottom` to `top`.
#[derive(Debug, Clone, PartialEq)]
pub struct Prism {
    /// Lower end, millimetres.
    pub bottom: f64,
    /// Upper end, millimetres.
    pub top: f64,
    /// Areas, each an outline counter-clockwise followed by its holes clockwise.
    pub region: Region,
}

fn region_area(region: &Region) -> f64 {
    region.iter().flatten().map(|ring| ring_area(ring)).sum()
}

impl Prism {
    /// Area of the section, mm².
    pub fn area(&self) -> f64 {
        region_area(&self.region)
    }
}

/// One closed body of the board.
#[derive(Debug, Clone, PartialEq)]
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
    /// The body, in scene millimetres (PV-SCN-1), from the bottom up. They meet at their ends.
    pub prisms: Vec<Prism>,
}

impl Solid {
    /// Volume, mm³.
    pub fn volume(&self) -> f64 {
        let prisms = self.prisms.iter();
        prisms.map(|p| p.area() * (p.top - p.bottom)).sum()
    }

    /// Lowest and highest point, millimetres.
    pub fn depths(&self) -> (f64, f64) {
        let ends = |(lo, hi): (f64, f64), p: &Prism| (lo.min(p.bottom), hi.max(p.top));
        (self.prisms.iter()).fold((f64::INFINITY, f64::NEG_INFINITY), ends)
    }

    /// Extent along Z, millimetres.
    pub fn height(&self) -> f64 {
        let (lo, hi) = self.depths();
        (hi - lo).max(0.0)
    }

    /// Whether a point is inside.
    pub fn contains(&self, [x, y, z]: [f64; 3]) -> bool {
        (self.prisms.iter()).any(|p| p.bottom < z && z < p.top && solids::inside(&p.region, [x, y]))
    }

    /// Its closed surface with normals to the outside, named by its id.
    pub fn mesh(&self, material: usize) -> Mesh {
        let mut mesh = Mesh::new(self.id.to_string(), material);
        let mut walls = Mesh::default();
        let sections: Vec<_> = (self.prisms.iter())
            .map(|p| (p.bottom, p.top, p.region.clone()))
            .collect();
        drills::stacked(&mut mesh, &mut walls, &sections);
        mesh.append(&walls);
        mesh
    }
}

/// Two solids that touch over an area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    /// Indices in [`Analysis::solids`], the smaller first.
    pub solids: [usize; 2],
    /// Shared area, mm².
    pub area: f64,
}

/// Solids that conduct and are joined by contacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conductor {
    /// Indices in [`Analysis::solids`], sorted.
    pub solids: Vec<usize>,
    /// The nets of its solids, sorted. More than one is a net tie or a short circuit.
    pub nets: Vec<NetId>,
}

/// The physical parts of one board.
#[derive(Debug, Clone, PartialEq)]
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
/// Solder mask, silkscreen, paste, surface finish and components are not part of it.
pub fn build(board: &Board, options: &AnalysisOptions) -> Analysis {
    solids::analyse(board, options)
}
