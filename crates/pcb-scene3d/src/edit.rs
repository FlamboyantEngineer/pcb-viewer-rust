//! Repairing component models from code: look at a model, fetch a part of it, give back other
//! geometry, check the outcome and use it.
//!
//! [`Model`] is a file with what it holds. [`Editor`] has the active one. [`Editor::stage`] makes a
//! [`Candidate`] from an [`Edit`] without touching it: the edited file, read back from its bytes,
//! with a [`Report`] and a [`Mapping`] from old to new features. [`Editor::accept`] makes it the
//! active model; dropping it discards it.
//!
//! STEP files are edited in their exact geometry, and what an edit does not touch keeps every byte.
//! Files of triangles can be looked at and replaced whole.
//!
//! The caller owns transport, approval, files and undo: keep the bytes of an old revision to go back
//! to it.
//!
//! ```no_run
//! use std::sync::atomic::AtomicBool;
//!
//! use ecad_model::board::ModelFormat;
//! use pcb_scene3d::edit::{Edit, Editor, Operation};
//! use pcb_scene3d::step::source::FindingKind;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut editor = Editor::open(std::fs::read("housing.step")?, ModelFormat::Step)?;
//! let findings = editor.model().inventory()?.findings;
//! let hole = findings.iter().find(|f| f.kind == FindingKind::MissingFace);
//! if let Some(hole) = hole {
//!     let edit = Edit {
//!         revision: editor.model().revision(),
//!         occurrence: None,
//!         operation: Operation::Close { faces: Vec::new(), edges: hole.edges() },
//!     };
//!     let candidate = editor.stage(&edit, &AtomicBool::new(false))?;
//!     if candidate.report().is_acceptable() {
//!         let accepted = editor.accept(candidate)?;
//!         std::fs::write("housing-closed.step", &accepted.bytes[..])?;
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Specification: [editing component models](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/MODEL-EDIT.md).

mod check;
mod map;
mod model;
mod overlap;
mod reason;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ecad_model::board::ModelFormat;

pub use check::{Check, CheckKind, Report, State};
pub use map::{Fate, Mapping};
pub use model::{BodyEntry, Fetched, Inventory, Model, Totals};
pub use reason::{Inferred, Mismatch, Missing, Obstacle};

use crate::archive::unpacked;
use crate::feature::{Feature, Revision};
use crate::loaders::ModelError;
use crate::math::{IDENTITY, Mat4, mul, rigid_inverse};
use crate::step::source::{BodyKind, Source};
use crate::step::surgery::{self, Edited};

/// The coordinates that geometry is given in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    /// Those of the model, where the assembly of the file has placed the body. A part fetched with
    /// [`Model::step_of`] is in these.
    Model,
    /// Those of the body itself, before it is placed.
    Body,
}

/// Geometry from outside.
#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    /// A STEP file, or a compressed one.
    pub step: Arc<Vec<u8>>,
    /// Millimetres per unit of the file. It has to be what the file itself says and that of the
    /// body it is for: lengths are not converted.
    pub mm_per_unit: f64,
    /// Its coordinates.
    pub frame: Frame,
}

/// What to change.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Operation {
    /// Puts another file in place of the whole model.
    ReplaceModel {
        /// The file. One of triangles has the unit that the active model was read with.
        bytes: Arc<Vec<u8>>,
        /// Its format.
        format: ModelFormat,
    },
    /// Puts the bodies of a file in place of one or more bodies.
    ReplaceBodies {
        /// The bodies that go.
        bodies: Vec<u64>,
        /// The bodies that come.
        with: Geometry,
    },
    /// Closes holes with flat faces. With `faces`, takes these out first.
    Close {
        /// Faces to replace; none for a hole that is there.
        faces: Vec<u64>,
        /// All edges of the holes, or none for those that `faces` leave.
        edges: Vec<u64>,
    },
    /// Sews faces from outside into a hole, in place of `faces` when there are some.
    Patch {
        /// Faces to replace; none for a hole that is there.
        faces: Vec<u64>,
        /// All edges of the holes, or none for those that `faces` leave.
        edges: Vec<u64>,
        /// The new faces: one shell, whose open edges are those of the hole.
        with: Geometry,
    },
    /// Cuts a solid along closed loops of its edges, and closes both sides with the same flat faces.
    /// What then hangs together by nothing else becomes a solid each.
    Split {
        /// The solid.
        body: u64,
        /// The edges to cut along. Without any, the edit is refused with the cuts that the form
        /// suggests ([`EditError::Ambiguous`]).
        edges: Vec<u64>,
        /// Names for the solids, each by a face that it has.
        names: Vec<(u64, String)>,
    },
}

/// A change of a model.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    /// The contents that the ids in the operation belong to.
    pub revision: Revision,
    /// The placement that is meant, when the assembly of the file places a body several times. An
    /// edit changes the body in all places, so with several of them this has to be `None`, which
    /// means all.
    pub occurrence: Option<usize>,
    /// The change.
    pub operation: Operation,
}

/// Why an edit was not made. The active model is as it was.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", content = "details", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum EditError {
    /// The edit is for other contents than the active ones.
    Stale {
        /// What the edit or the candidate was made for.
        given: Revision,
        /// The active one.
        active: Revision,
    },
    /// The model does not have these.
    NotFound(Vec<Feature>),
    /// The body stands in several places of the file, and the edit names one of them.
    Shared {
        /// The body.
        body: u64,
        /// How many places.
        placements: usize,
    },
    /// The geometry is in another unit than the edit says or the body needs. Write it with
    /// `needed` millimetres per unit.
    Units {
        /// Millimetres per unit of the geometry.
        given: f64,
        /// Millimetres per unit that it should have.
        needed: f64,
    },
    /// The edit does not say enough.
    Ambiguous {
        /// What is missing.
        reason: Missing,
        /// Edges that could be meant. None of them was chosen.
        candidates: Vec<Vec<u64>>,
    },
    /// New and old geometry do not meet.
    Boundary {
        /// Why.
        reason: Mismatch,
        /// The edges of the model it is about.
        edges: Vec<u64>,
        /// How far apart they are, where that is the reason.
        gap_mm: Option<f64>,
    },
    /// Something in the file that this cannot edit.
    Unsupported(Obstacle),
    /// The geometry given does not read.
    Damaged(ModelError),
    /// The edited file does not read back.
    Reimport(ModelError),
    /// The caller stopped it.
    Cancelled,
    /// The checks found a mistake, so the candidate cannot be accepted.
    Rejected(Vec<Check>),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |edges: &[u64]| {
            let edges: Vec<String> = edges.iter().map(|e| format!("#{e}")).collect();
            edges.join(", ")
        };
        match self {
            Self::Stale { given, active } => {
                write!(
                    f,
                    "made for revision {given}, but {active} is active: read it again"
                )
            }
            Self::NotFound(what) => {
                let what: Vec<String> = what.iter().map(ToString::to_string).collect();
                write!(f, "not in this revision of the model: {}", what.join(", "))
            }
            Self::Shared { body, placements } => write!(
                f,
                "body #{body} stands in {placements} places of the file and changes in all of \
                 them: name no occurrence to agree"
            ),
            Self::Units { given, needed } => write!(
                f,
                "the geometry has {given} mm per unit and {needed} are needed: write it again in \
                 that unit"
            ),
            Self::Ambiguous { reason, candidates } => {
                write!(f, "{reason}")?;
                for edges in candidates {
                    write!(f, "; possible: {}", list(edges))?;
                }
                Ok(())
            }
            Self::Boundary {
                reason,
                edges,
                gap_mm,
            } => {
                write!(f, "{reason}: {}", list(edges))?;
                gap_mm.map_or(Ok(()), |gap| write!(f, " ({gap:.4} mm apart)"))
            }
            Self::Unsupported(why) => write!(f, "{why}"),
            Self::Damaged(why) => write!(f, "the geometry given: {why}"),
            Self::Reimport(why) => write!(f, "the edited file does not read back: {why}"),
            Self::Cancelled => f.write_str("stopped"),
            Self::Rejected(checks) => {
                f.write_str("the edited model did not pass:")?;
                for check in checks {
                    write!(f, " {};", check.message)?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for EditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Damaged(why) | Self::Reimport(why) => Some(why),
            Self::Stale { .. }
            | Self::NotFound(_)
            | Self::Shared { .. }
            | Self::Units { .. }
            | Self::Ambiguous { .. }
            | Self::Boundary { .. }
            | Self::Unsupported(_)
            | Self::Cancelled
            | Self::Rejected(_) => None,
        }
    }
}

/// An edited model that is not active yet. Drop it to discard the edit.
#[derive(Debug)]
pub struct Candidate {
    base: Revision,
    model: Model,
    report: Report,
    mapping: Mapping,
    changed: Vec<Feature>,
}

impl Candidate {
    /// The edited model, read back from its bytes. For a preview show it beside or in place of
    /// the active one: [`Model::meshes`] is what a loader makes of the bytes.
    pub fn model(&self) -> &Model {
        &self.model
    }

    /// What was checked.
    pub fn report(&self) -> &Report {
        &self.report
    }

    /// What became of the features of the active model.
    pub fn mapping(&self) -> &Mapping {
        &self.mapping
    }

    /// The faces of the edited model that are new, for a preview to point out.
    pub fn changed(&self) -> &[Feature] {
        &self.changed
    }
}

/// A model that was made the active one.
#[derive(Debug)]
pub struct Accepted {
    /// The new revision.
    pub revision: Revision,
    /// The file.
    pub bytes: Arc<Vec<u8>>,
    /// Its format.
    pub format: ModelFormat,
    /// What became of the features of the model before: use it to bind materials, probes and
    /// contacts again.
    pub mapping: Mapping,
}

/// The active model of one placed component or instance, and the way to change it.
#[derive(Debug, Clone)]
pub struct Editor {
    model: Arc<Model>,
}

/// Edits a model that was read with [`Model::read_with`].
impl From<Model> for Editor {
    fn from(model: Model) -> Self {
        Self {
            model: Arc::new(model),
        }
    }
}

impl Editor {
    /// Reads a model to edit.
    ///
    /// # Errors
    ///
    /// Why the file cannot be read.
    pub fn open(bytes: impl Into<Arc<Vec<u8>>>, format: ModelFormat) -> Result<Self, ModelError> {
        Model::read(bytes, format).map(Self::from)
    }

    /// The active model.
    pub fn model(&self) -> &Arc<Model> {
        &self.model
    }

    /// Makes the edit on a copy, writes that to bytes, reads these again and checks what comes out.
    /// The active model stays. Set `stop` from another thread to give up; the work ends at the next
    /// shell or check.
    ///
    /// # Errors
    ///
    /// Why there is no edited model. One that is there may still have failed a check:
    /// see [`Report::is_acceptable`].
    pub fn stage(&self, edit: &Edit, stop: &AtomicBool) -> Result<Candidate, EditError> {
        let active = &*self.model;
        if edit.revision != active.revision() {
            return Err(EditError::Stale {
                given: edit.revision,
                active: active.revision(),
            });
        }
        let going = || {
            if stop.load(Ordering::Relaxed) {
                Err(EditError::Cancelled)
            } else {
                Ok(())
            }
        };
        going()?;
        // A stopped reader gives an error of its own.
        let or_stopped = |why: ModelError, or: fn(ModelError) -> EditError| {
            going().err().unwrap_or_else(|| or(why))
        };
        let (edited, model) = if let Operation::ReplaceModel { bytes, format } = &edit.operation {
            let model = Model::read_with(Arc::clone(bytes), *format, active.options);
            let model = model.map_err(EditError::Damaged)?;
            (None, model)
        } else {
            let source = active.source();
            let source = source.ok_or(EditError::Unsupported(Obstacle::TrianglesAlone))?;
            (source.shape(stop)).map_err(|why| or_stopped(why, EditError::Damaged))?;
            let touched = targets(active, &edit.operation);
            if has_triangles(source, touched.iter().copied()) {
                return Err(EditError::Unsupported(Obstacle::TrianglesAlone));
            }
            let edited = edited(source, edit, stop)?;
            going()?;
            let bytes = active.encode(&edited.text);
            let model = Model::read(bytes, ModelFormat::Step).map_err(EditError::Reimport)?;
            (Some(edited), model)
        };
        going()?;
        if let Some(source) = model.source() {
            (source.shape(stop)).map_err(|why| or_stopped(why, EditError::Reimport))?;
        }
        let targets = targets(active, &edit.operation);
        let report = check::report(active, &model, edited.as_ref(), &targets, stop)?;
        let mapping =
            map::mapping(active, &model, edited.as_ref(), &targets).map_err(EditError::Reimport)?;
        let changed = match (&edited, model.source()) {
            (Some(edited), _) => edited.faces.iter().map(|f| Feature::Face(*f)).collect(),
            (None, Some(source)) => source.faces().keys().map(|f| Feature::Face(*f)).collect(),
            (None, None) => Vec::new(),
        };
        going()?;
        Ok(Candidate {
            base: active.revision(),
            model,
            report,
            mapping,
            changed,
        })
    }

    /// Makes a candidate the active model, in one step. On an error nothing has changed.
    ///
    /// # Errors
    ///
    /// [`EditError::Stale`] when another model became active since it was staged, and
    /// [`EditError::Rejected`] when a check failed.
    pub fn accept(&mut self, candidate: Candidate) -> Result<Accepted, EditError> {
        if candidate.base != self.model.revision() {
            return Err(EditError::Stale {
                given: candidate.base,
                active: self.model.revision(),
            });
        }
        if !candidate.report.is_acceptable() {
            let failed = candidate.report.checks.into_iter();
            return Err(EditError::Rejected(
                failed.filter(|c| c.state == State::Failed).collect(),
            ));
        }
        self.model = Arc::new(candidate.model);
        Ok(Accepted {
            revision: self.model.revision(),
            bytes: Arc::clone(self.model.bytes()),
            format: self.model.format(),
            mapping: candidate.mapping,
        })
    }
}

/// The bodies that an operation may change.
fn targets(model: &Model, operation: &Operation) -> BTreeSet<u64> {
    let Some(source) = model.source() else {
        return BTreeSet::new();
    };
    match operation {
        Operation::ReplaceModel { .. } => source.bodies().keys().copied().collect(),
        Operation::ReplaceBodies { bodies, .. } => bodies.iter().copied().collect(),
        Operation::Split { body, .. } => BTreeSet::from([*body]),
        Operation::Close { faces, edges } | Operation::Patch { faces, edges, .. } => {
            let faces = faces.iter().map(|f| Feature::Face(*f));
            let edges = edges.iter().map(|e| Feature::Edge(*e));
            faces
                .chain(edges)
                .filter_map(|f| source.body_of(f))
                .collect()
        }
    }
}

/// Whether one of the bodies is made of triangles.
fn has_triangles(source: &Source, bodies: impl IntoIterator<Item = u64>) -> bool {
    let mut kinds = bodies.into_iter().filter_map(|b| source.bodies().get(&b));
    kinds.any(|b| b.kind == BodyKind::Triangles)
}

fn edited(source: &Source, edit: &Edit, stop: &AtomicBool) -> Result<Edited, EditError> {
    let shape = source.shape(stop).map_err(EditError::Damaged)?;
    let set = |ids: &[u64], kind: fn(u64) -> Feature| -> Result<BTreeSet<u64>, EditError> {
        let missing = ids.iter().map(|id| kind(*id)).filter(|f| !has(source, *f));
        let missing: Vec<Feature> = missing.collect();
        if missing.is_empty() {
            Ok(ids.iter().copied().collect())
        } else {
            Err(EditError::NotFound(missing))
        }
    };
    // The body whose frame and unit count, after its occurrence was looked at.
    let checked = |body: Option<u64>| -> Result<u64, EditError> {
        let Some((id, read)) = body.and_then(|b| Some((b, source.bodies().get(&b)?))) else {
            return Err(EditError::Ambiguous {
                reason: Missing::Target,
                candidates: Vec::new(),
            });
        };
        let placements = read.placements.len();
        match edit.occurrence {
            Some(at) if at >= placements => Err(EditError::NotFound(vec![Feature::Body(id)])),
            Some(_) if placements > 1 => Err(EditError::Shared {
                body: id,
                placements,
            }),
            _ => Ok(id),
        }
    };
    let of_region = |faces: &BTreeSet<u64>, edges: &BTreeSet<u64>| {
        let first = (faces.first().map(|f| Feature::Face(*f)))
            .or_else(|| edges.first().map(|e| Feature::Edge(*e)));
        first.and_then(|f| source.body_of(f))
    };
    match &edit.operation {
        // The caller has taken this one, which names no part.
        Operation::ReplaceModel { .. } => Err(EditError::Ambiguous {
            reason: Missing::Target,
            candidates: Vec::new(),
        }),
        Operation::ReplaceBodies { bodies, with } => {
            let bodies = set(bodies, Feature::Body)?;
            for body in &bodies {
                checked(Some(*body))?;
            }
            let first = checked(bodies.first().copied())?;
            let with = given(source, first, with)?;
            surgery::replace(source, &bodies, &with)
        }
        Operation::Close { faces, edges } => {
            let (faces, edges) = (set(faces, Feature::Face)?, set(edges, Feature::Edge)?);
            if faces.is_empty() && edges.is_empty() {
                return Err(holes(source));
            }
            checked(of_region(&faces, &edges))?;
            surgery::close(source, shape, &faces, &edges)
        }
        Operation::Patch { faces, edges, with } => {
            let (faces, edges) = (set(faces, Feature::Face)?, set(edges, Feature::Edge)?);
            if faces.is_empty() && edges.is_empty() {
                return Err(holes(source));
            }
            let body = checked(of_region(&faces, &edges))?;
            let with = given(source, body, with)?;
            let with_shape = with.shape(stop).map_err(EditError::Damaged)?;
            surgery::sew(source, shape, (&faces, &edges), (&with, with_shape))
        }
        Operation::Split { body, edges, names } => {
            set(&[*body], Feature::Body)?;
            let edges = set(edges, Feature::Edge)?;
            checked(Some(*body))?;
            surgery::split(source, shape, *body, &edges, names)
        }
    }
}

fn has(source: &Source, feature: Feature) -> bool {
    match feature {
        Feature::Body(id) => source.bodies().contains_key(&id),
        Feature::Shell(id) => source.shells().contains_key(&id),
        Feature::Face(id) => source.faces().contains_key(&id),
        Feature::Edge(id) => source.edges().contains_key(&id),
    }
}

/// Every hole, for an edit that names none.
fn holes(source: &Source) -> EditError {
    let loops = source.shells().keys().flat_map(|s| source.open_loops(*s));
    EditError::Ambiguous {
        reason: Missing::Hole,
        candidates: loops
            .map(|l| l.edges.iter().map(|e| e.edge).collect())
            .collect(),
    }
}

/// Reads geometry from outside, in the unit and the frame of a body.
fn given(source: &Source, body: u64, geometry: &Geometry) -> Result<Source, EditError> {
    let bytes = unpacked(&geometry.step).map_err(EditError::Damaged)?;
    let text = crate::step::decode(&bytes);
    let read = Source::read(&text).map_err(EditError::Damaged)?;
    if has_triangles(&read, read.bodies().keys().copied()) {
        return Err(EditError::Unsupported(Obstacle::TrianglesAlone));
    }
    let target = &source.bodies()[&body];
    let same = |a: f64, b: f64| (a - b).abs() <= 1e-9 * a.abs().max(b.abs());
    for part in read.bodies().values() {
        if !same(part.mm_per_unit, geometry.mm_per_unit) {
            return Err(EditError::Units {
                given: part.mm_per_unit,
                needed: geometry.mm_per_unit,
            });
        }
    }
    if !same(geometry.mm_per_unit, target.mm_per_unit) {
        return Err(EditError::Units {
            given: geometry.mm_per_unit,
            needed: target.mm_per_unit,
        });
    }
    let near = |a: &Mat4, b: &Mat4| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1e-9);
    // The ways that bodies of the geometry go, seen from the target, and which one each goes.
    let mut ways = vec![IDENTITY];
    let mut way_of: BTreeMap<u64, usize> = BTreeMap::new();
    for (&id, part) in read.bodies() {
        // In each of its places, or each of the target's.
        let to: Vec<Mat4> = match geometry.frame {
            Frame::Body => part.placements.clone(),
            Frame::Model if part.placements.len() == target.placements.len() => {
                let pairs = part.placements.iter().zip(&target.placements);
                pairs.map(|(p, t)| mul(&rigid_inverse(t), p)).collect()
            }
            Frame::Model => {
                let all = target.placements.iter().flat_map(|t| {
                    let from = rigid_inverse(t);
                    part.placements.iter().map(move |p| mul(&from, p))
                });
                all.collect()
            }
        };
        let first = to.first().copied().unwrap_or(IDENTITY);
        if !to.iter().all(|m| near(m, &first)) {
            return Err(EditError::Unsupported(Obstacle::SeveralPlaces { body: id }));
        }
        let known = ways.iter().position(|m| near(m, &first));
        way_of.insert(id, known.unwrap_or(ways.len()));
        if known.is_none() {
            ways.push(first);
        }
    }
    if ways.len() == 1 {
        return Ok(read);
    }
    let text = surgery::moved(&read, &ways, &way_of)?;
    let mut moved = Source::read(&text).map_err(EditError::Damaged)?;
    moved.unplace();
    Ok(moved)
}
