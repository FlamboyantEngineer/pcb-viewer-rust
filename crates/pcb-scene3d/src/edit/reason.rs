//! What an edit chose by itself, and why one was not made, for a host to tell apart.

use std::fmt;

use crate::step::source::Vec3;

/// Something that an edit chose. All other geometry is from the file or from the caller.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum Inferred {
    /// A flat face, fitted to the edges around it.
    Plane {
        /// The face, in the edited model.
        face: u64,
        /// A point of its plane in the coordinates of the body, millimetres.
        origin: Vec3,
        /// Its normal, away from the material.
        normal: Vec3,
        /// How far the edges are off the plane at most, millimetres.
        off_mm: f64,
    },
    /// A surface model without a hole left is a solid now.
    MadeSolid {
        /// The body.
        body: u64,
    },
}

impl fmt::Display for Inferred {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plane { origin, normal, .. } => {
                let ([x, y, z], [a, b, c]) = (origin, normal);
                write!(
                    f,
                    "flat face through ({x:.4}, {y:.4}, {z:.4}) mm facing ({a:.4}, {b:.4}, {c:.4}), fitted to \
                     the edges around it"
                )
            }
            Self::MadeSolid { .. } => {
                f.write_str("the surface model is closed now and was made a solid")
            }
        }
    }
}

/// What an edit leaves open ([`super::EditError::Ambiguous`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum Missing {
    /// The bodies, faces or edges to change.
    Target,
    /// The hole, by its edges, or the faces to replace. The candidates are the holes that are there.
    Hole,
    /// The edges to cut along. The candidates are the cuts that the form suggests.
    Cut,
}

impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Target => "name what to change",
            Self::Hole => "name the edges of the hole to close, or the faces to replace",
            Self::Cut => {
                "name the edges to cut along; where the form suggests a cut it is listed, but nothing in the \
                 file confirms it"
            }
        })
    }
}

/// Why new and old geometry do not meet ([`super::EditError::Boundary`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum Mismatch {
    /// The edges do not come back to where they start.
    OpenLoop,
    /// The edges lie on a line.
    NoArea,
    /// No flat face fits the edges.
    NotFlat,
    /// A loop within another one runs the same way.
    NestedLoops,
    /// The edges given are not all of the hole's; these are the others.
    MoreEdges,
    /// These edges are of no hole of the shell.
    NoHoleHere,
    /// Nothing is open where the edit is to close something.
    NoHole,
    /// The faces and edges are of several shells.
    SeveralShells,
    /// An open edge of the patch has none of the hole beside it.
    PatchEdge {
        /// The edge, in the file of the patch.
        edge: u64,
    },
    /// Edges of the hole have none of the patch beside them.
    PatchTooSmall,
    /// The patch has its inside out.
    PatchTurned,
    /// The edges are of another body than the one to split.
    OtherBody,
    /// The cut does not take the body apart, or not along all of it.
    NoCut,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OpenLoop => "these edges do not close a loop",
            Self::NoArea => "these edges enclose no area",
            Self::NotFlat => "these edges do not lie in a plane; give the face as STEP",
            Self::NestedLoops => {
                "one loop lies in another and runs the same way, so that neither is a hole"
            }
            Self::MoreEdges => "the hole has these edges too",
            Self::NoHoleHere => "these edges have a face on both sides, or are not in the shell",
            Self::NoHole => "there is no hole here",
            Self::SeveralShells => "the faces and edges are not all of one shell",
            Self::PatchEdge { edge } => {
                return write!(
                    f,
                    "edge #{edge} of the patch meets no edge of the hole; the nearest one is named"
                );
            }
            Self::PatchTooSmall => "the patch does not reach these edges",
            Self::PatchTurned => {
                "the outside of the patch faces into the body; turn its faces over"
            }
            Self::OtherBody => "these edges are not of the body",
            Self::NoCut => {
                "the body stays in one piece, or falls into pieces that do not meet along the whole cut"
            }
        })
    }
}

/// What an edit cannot take apart ([`super::EditError::Unsupported`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum Obstacle {
    /// The model is of triangles, without exact geometry.
    TrianglesAlone,
    /// Two entities of the file have the same number.
    SameNumber,
    /// Another entity uses what would be removed.
    StillUsed {
        /// The one that uses it.
        by: u64,
        /// Its name in the file, such as `PRODUCT`.
        entity: String,
    },
    /// The patch has several shells.
    PatchOfSeveralShells,
    /// Cones of the geometry given measure their angles in another unit than the file.
    AngleUnit,
    /// The body to split has voids.
    Voids,
    /// The body to split is no closed solid.
    NotClosed,
    /// The bodies to replace stand in several parts of the assembly.
    SeveralParts,
    /// Bodies of the geometry given have an entity in common and stand apart.
    SharedByBodies {
        /// The bodies.
        bodies: [u64; 2],
        /// The entity.
        entity: u64,
    },
    /// An axis of the geometry given is not written out, so that it cannot be turned.
    NoAxis {
        /// The entity without it.
        entity: u64,
    },
    /// A body of the geometry given, or the one it is for, stands in several places, so that its
    /// coordinates in the model are not clear.
    SeveralPlaces {
        /// The body, in the geometry given.
        body: u64,
    },
}

impl fmt::Display for Obstacle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TrianglesAlone => "a model of triangles alone can only be replaced whole",
            Self::SameNumber => "two entities of the file have the same number",
            Self::StillUsed { by, entity } => {
                return write!(f, "#{by} {entity} still needs what would be removed");
            }
            Self::PatchOfSeveralShells => "the patch has to be the faces of one shell",
            Self::AngleUnit => {
                "the geometry has cones and measures angles in another unit than the file"
            }
            Self::Voids => "a body with voids cannot be split",
            Self::NotClosed => "only a closed solid can be split; close its holes first",
            Self::SeveralParts => {
                "the bodies are not in one part of the assembly; replace them one by one"
            }
            Self::SharedByBodies {
                bodies: [a, b],
                entity,
            } => {
                return write!(
                    f,
                    "bodies #{a} and #{b} of the geometry share #{entity} and stand apart; give them one by one"
                );
            }
            Self::NoAxis { entity } => {
                return write!(
                    f,
                    "#{entity} of the geometry leaves out its axis; give the geometry in the frame of the body"
                );
            }
            Self::SeveralPlaces { body } => {
                return write!(
                    f,
                    "body #{body} of the geometry, or the one it is for, stands in several places, so that its \
                     coordinates in the model are not clear; give it once and in the frame of the body"
                );
            }
        })
    }
}
