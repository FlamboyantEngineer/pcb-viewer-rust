//! Which bodies of an assembly touch, nearly touch or are in the same place, from their geometry.
//!
//! A [`Geometry`] is the triangles of one body. An [`Assembly`] holds bodies at their places and
//! checks all pairs that come near each other; [`check_pair`] checks two bodies on their own.
//! [`Assembly::set_group`] leaves out the pairs within one part, and [`Scope`] all but those of one.
//!
//! ```
//! use std::sync::Arc;
//!
//! use pcb_scene3d::contact::{Assembly, Class, Geometry, Settings};
//! use pcb_scene3d::math::{IDENTITY, translate};
//! use pcb_scene3d::mesh::Mesh;
//!
//! let mut plate = Mesh::new("plate", 0);
//! plate.prism(&[vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]], 0.0, 2.0);
//! let plate = Arc::new(Geometry::from_meshes([(&plate, &IDENTITY)])?);
//!
//! let mut assembly = Assembly::new(Settings::default())?;
//! assembly.insert(1, 7, Arc::clone(&plate), IDENTITY)?;
//! assembly.insert(2, 7, plate, translate(4.0, 0.0, 2.0))?;
//! let report = assembly.check(&|_| true);
//! assert_eq!(report.pairs[0].class, Class::Touching);
//! assert!((report.pairs[0].area() - 60.0).abs() < 1e-3);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! What is found are candidates from geometry. Touching does not mean soldered, glued or
//! connected; that is for the host to decide.
//!
//! Specification: [contacts](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/CONTACTS.md).

mod assembly;
mod geometry;
mod overlap;
mod pair;
mod patch;

pub use assembly::{Assembly, AssemblyError, Coverage, Report, Scope, Stale};
pub use geometry::{Geometry, GeometryError, Surface, Validity};
pub use overlap::{Overlap, OverlapVolume};
pub use pair::check_pair;

pub use crate::jobs::Progress;
pub use crate::nearest::V3;

use std::fmt;

use patch::Placed;

/// Names a body within an assembly: any number of the host's own.
pub type BodyId = u64;

/// Names bodies that are not checked with each other, such as those of one board or subassembly: any
/// number of the host's own.
pub type GroupId = u64;

/// The distances that divide the classes, millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Settings {
    /// Up to this distance, and up to this depth, surfaces touch. It covers rounding, not how well
    /// parts are made: 0.001 by default.
    pub touch: f64,
    /// Up to this distance a gap is [`Class::WithinTolerance`]: 0.1 by default.
    pub gap: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            touch: 0.001,
            gap: 0.1,
        }
    }
}

impl Settings {
    /// Whether the distances can be used: finite, `touch` at least 0.0001 mm, the resolution of the
    /// positions of a large assembly, and `gap` no smaller than `touch`.
    pub fn is_valid(&self) -> bool {
        self.gap.is_finite() && self.touch >= 1e-4 && self.gap >= self.touch
    }
}

/// What the geometry of two bodies says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Class {
    /// Farther apart than [`Settings::gap`].
    Separated,
    /// Apart by more than [`Settings::touch`] and no more than [`Settings::gap`]. Nothing touches.
    WithinTolerance,
    /// Surfaces meet and no material is in the same place, to within [`Settings::touch`].
    Touching,
    /// Material of both is in the same place.
    Overlapping,
    /// The geometry does not allow an answer; [`PairResult::reason`] says why. Distances and
    /// contacts are given as far as they are known.
    Unresolved,
}

impl Class {
    /// All of them, what most needs a look first. This is the order of [`Report::worst_first`].
    pub const WORST_FIRST: [Self; 5] = [
        Self::Overlapping,
        Self::Unresolved,
        Self::Touching,
        Self::WithinTolerance,
        Self::Separated,
    ];

    /// A stable name, the one in the serde form, such as `within_tolerance`. [`fmt::Display`] has the words for
    /// people.
    pub fn name(self) -> &'static str {
        match self {
            Self::Separated => "separated",
            Self::WithinTolerance => "within_tolerance",
            Self::Touching => "touching",
            Self::Overlapping => "overlapping",
            Self::Unresolved => "unresolved",
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Separated => "Apart",
            Self::WithinTolerance => "Small gap",
            Self::Touching => "Touching",
            Self::Overlapping => "Overlap",
            Self::Unresolved => "Unresolved",
        })
    }
}

/// Why a pair is [`Class::Unresolved`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Reason {
    /// A body near the other has edges with a triangle on one side only, so what is inside it is not
    /// known: they may touch or overlap.
    OpenSurface,
    /// The surfaces cross by no more than triangles differ from the round surfaces they stand for.
    /// The true bodies may touch, fit or overlap.
    Approximation,
}

impl Reason {
    /// A stable name, the one in the serde form: `open_surface` or `approximation`. [`fmt::Display`] has the words for
    /// people.
    pub fn name(self) -> &'static str {
        match self {
            Self::OpenSurface => "open_surface",
            Self::Approximation => "approximation",
        }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::OpenSurface => "a surface is open",
            Self::Approximation => "fit finer than the triangles",
        })
    }
}

/// A surface of a body in one revision of its geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SurfaceRef {
    /// The body.
    pub body: BodyId,
    /// The revision of its geometry the surface belongs to.
    pub revision: u64,
    /// The surface.
    pub surface: Surface,
    /// One triangle of it that takes part, by its place in the geometry.
    pub triangle: usize,
}

/// How two bodies touch at one place.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
pub enum ContactShape {
    /// Over an area.
    Face {
        /// Area in contact, mm².
        area: f64,
        /// The area in convex pieces that do not overlap, in the frame of the assembly.
        polygons: Vec<Vec<V3>>,
    },
    /// Along a line, or a strip narrower than the touching distance.
    Line {
        /// Length in contact, millimetres.
        length: f64,
        /// The line in straight pieces.
        segments: Vec<[V3; 2]>,
    },
    /// At a point.
    Point {
        /// The point.
        at: V3,
    },
}

/// A place where two bodies touch.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Contact {
    /// The surfaces that meet, in the order of the bodies of the pair.
    pub surfaces: [SurfaceRef; 2],
    /// What they share.
    pub shape: ContactShape,
}

impl Contact {
    /// The area as triangles: corners and three numbers for each. Empty for a line or a point.
    pub fn triangles(&self) -> (Vec<V3>, Vec<u32>) {
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        if let ContactShape::Face { polygons, .. } = &self.shape {
            for polygon in polygons {
                let first = positions.len() as u32;
                positions.extend_from_slice(polygon);
                for k in 2..polygon.len() as u32 {
                    indices.extend([first, first + k - 1, first + k]);
                }
            }
        }
        (positions, indices)
    }
}

/// What was found out about two bodies.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PairResult {
    /// The bodies, the lower number first.
    pub bodies: [BodyId; 2],
    /// The revisions of their geometry this holds for.
    pub revisions: [u64; 2],
    /// What the geometry says.
    pub class: Class,
    /// Why there is no answer, for [`Class::Unresolved`].
    pub reason: Option<Reason>,
    /// Least distance between the surfaces, millimetres: 0 where they touch or cross. For a body
    /// within the material of the other it is the distance to the skin around it.
    pub separation: f64,
    /// The points that distance lies between, one on each body.
    pub witness: [V3; 2],
    /// The surfaces those points are on.
    pub surfaces: [SurfaceRef; 2],
    /// Where they touch, areas first. Only for touching and unresolved pairs.
    pub contacts: Vec<Contact>,
    /// What is in both, for [`Class::Overlapping`].
    pub overlap: Option<Overlap>,
    /// How far the distance may be off because round surfaces are given as triangles, millimetres:
    /// also by a round place that is farther apart than [`Self::separation`] by less than it may be
    /// off. 0 when only flat surfaces take part.
    pub uncertainty: f64,
}

impl PairResult {
    /// Area in contact, mm².
    pub fn area(&self) -> f64 {
        let areas = self.contacts.iter().map(|c| match c.shape {
            ContactShape::Face { area, .. } => area,
            ContactShape::Line { .. } | ContactShape::Point { .. } => 0.0,
        });
        // A sum of no `f64` is -0.
        areas.fold(0.0, |all, area| all + area)
    }

    /// Whether the class is the same for every distance within [`Self::uncertainty`]. An unresolved
    /// pair is not certain.
    pub fn is_certain(&self, settings: &Settings) -> bool {
        let (low, high) = (
            self.separation - self.uncertainty,
            self.separation + self.uncertainty,
        );
        match self.class {
            Class::Separated => low > settings.gap,
            Class::WithinTolerance => low > settings.touch && high <= settings.gap,
            Class::Touching => self.uncertainty <= settings.touch,
            Class::Overlapping => true,
            Class::Unresolved => false,
        }
    }
}

impl Contact {
    fn new(a: Placed<'_>, b: Placed<'_>, (s, t): (usize, usize), shape: ContactShape) -> Self {
        Self {
            surfaces: [a.surface(s), b.surface(t)],
            shape,
        }
    }
}
