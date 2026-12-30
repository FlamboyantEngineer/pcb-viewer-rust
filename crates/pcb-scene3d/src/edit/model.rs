//! A model file and what is in it.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ecad_model::board::ModelFormat;

use super::EditError;
use super::overlap::reaches;
use super::reason::Obstacle;
use crate::Material;
use crate::archive::unpacked;
use crate::feature::{Feature, FeatureRef, Revision};
use crate::loaders::{LoadedModel, ModelError, ReadOptions, read_bytes_with, sniff_format};
use crate::math::{IDENTITY, Mat4, apply, cross, dot, sub};
use crate::mesh::Mesh;
use crate::step::source::{
    Body, BodyKind, Bounds, Edge, Face, Finding, Group, OpenLoop, Product, Source, Vec3, bounds,
};
use crate::step::{TOLERANCE_MM, encode, surgery, text_of};

/// Sizes of a model or a body.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Totals {
    /// Faces.
    pub faces: usize,
    /// Edges.
    pub edges: usize,
    /// Triangles.
    pub triangles: usize,
    /// The box around it, millimetres. Of a body in its own coordinates.
    pub bounds: Bounds,
    /// Volume in cubic millimetres, by the triangles, of what is a closed solid. An estimate where
    /// these leave gaps.
    pub volume: Option<f64>,
}

/// A body in an [`Inventory`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BodyEntry {
    /// Its id.
    pub id: u64,
    /// Its name; may be empty.
    pub name: String,
    /// A solid that the file has, faces, or triangles alone.
    pub kind: BodyKind,
    /// Whether every edge has a face on both sides.
    pub is_closed: bool,
    /// sRGB of the whole body, where the file gives one.
    pub color: Option<[f32; 4]>,
    /// The product whose shape it is.
    pub product: Option<u64>,
    /// Where it stands in the model.
    pub placements: Vec<Mat4>,
    /// How large it is.
    pub totals: Totals,
}

/// What a model holds, without its geometry.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Inventory {
    /// The revision that all ids belong to.
    pub revision: Revision,
    /// The format of the file.
    pub format: ModelFormat,
    /// Whether bodies, faces and edges can be fetched, edited and written on their own. A model
    /// without this can be replaced whole. What was edited comes back in the same format.
    pub has_exact_geometry: bool,
    /// Millimetres per unit of the file. Everything here is in millimetres.
    pub mm_per_unit: f64,
    /// The whole model in its own coordinates.
    pub totals: Totals,
    /// The bodies.
    pub bodies: Vec<BodyEntry>,
    /// The products of the file's assembly by id, with the bodies and products in each.
    pub products: BTreeMap<u64, Product>,
    /// Holes, openings made on purpose, faces that cannot be drawn and the like.
    pub findings: Vec<Finding>,
    /// Things that look like bodies of their own. A guess from the form, never from the file.
    pub inferred_groups: Vec<Group>,
}

/// A part of a model with what is around it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Fetched {
    /// The revision that all ids belong to.
    pub revision: Revision,
    /// The bodies of the faces: placement, unit and name.
    pub bodies: BTreeMap<u64, Body>,
    /// The faces asked for.
    pub faces: BTreeMap<u64, Face>,
    /// The faces next to them, to look at only: they are not part of what was asked for.
    pub context: BTreeMap<u64, Face>,
    /// The edges of all of these.
    pub edges: BTreeMap<u64, Edge>,
    /// The holes that these edges border.
    pub open_loops: Vec<OpenLoop>,
    /// How many of the faces asked for are still to come: ask again and skip those that came.
    pub remaining: usize,
}

/// A model file with what it holds.
pub struct Model {
    bytes: Arc<Vec<u8>>,
    format: ModelFormat,
    revision: Revision,
    pub(super) options: ReadOptions,
    /// Whether the text of a STEP file is in the Latin alphabet of old writers, not UTF-8.
    is_latin: bool,
    contents: Contents,
}

enum Contents {
    Exact(Box<Source>),
    Triangles(LoadedModel),
}

/// Without the file and the geometry, which would hide all else.
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("format", &self.format)
            .field("revision", &self.revision)
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl Model {
    /// Reads a model file. A compressed STEP file is unpacked, and comes back unpacked from an edit.
    ///
    /// # Errors
    ///
    /// Why the file cannot be read, as [`read_bytes_with`] gives it.
    pub fn read(bytes: impl Into<Arc<Vec<u8>>>, format: ModelFormat) -> Result<Self, ModelError> {
        Self::read_with(bytes, format, ReadOptions::default())
    }

    /// [`Self::read`] for a file of triangles in another unit. The curves of a STEP file are always cut with the
    /// usual tolerance, for the checks of an edit count on it.
    ///
    /// # Errors
    ///
    /// As there.
    pub fn read_with(
        bytes: impl Into<Arc<Vec<u8>>>,
        format: ModelFormat,
        options: ReadOptions,
    ) -> Result<Self, ModelError> {
        let options = ReadOptions {
            step_tolerance_mm: TOLERANCE_MM,
            ..options
        };
        let mut bytes = bytes.into();
        let mut is_latin = false;
        let mut plain = unpacked(&bytes)?;
        let mut format = match format {
            ModelFormat::Unknown => sniff_format(&plain),
            f => f,
        };
        if format == ModelFormat::Iges {
            let made = crate::iges::to_step(&plain)?.step.into_bytes();
            drop(plain);
            bytes = Arc::new(made);
            plain = Cow::Borrowed(&bytes[..]);
            format = ModelFormat::Step;
        }
        let revision = Revision::of(&bytes);
        let contents = if format == ModelFormat::Step {
            let text;
            (text, is_latin) = text_of(&plain);
            Contents::Exact(Box::new(Source::read(&text)?))
        } else {
            Contents::Triangles(read_bytes_with(&plain, format, &options)?)
        };
        drop(plain);
        Ok(Self {
            bytes,
            format,
            revision,
            options,
            is_latin,
            contents,
        })
    }

    /// An edited text of this model as bytes, in the characters that the file is written in.
    pub(super) fn encode(&self, text: &str) -> Vec<u8> {
        encode(text, self.is_latin)
    }

    /// The file. Of an IGES file, the STEP file made from it.
    pub fn bytes(&self) -> &Arc<Vec<u8>> {
        &self.bytes
    }

    /// The format of [`Self::bytes`], told from the contents when it was given as unknown.
    pub fn format(&self) -> ModelFormat {
        self.format
    }

    /// Which contents it has.
    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// The exact geometry; `None` for a file that has triangles alone.
    pub fn source(&self) -> Option<&Source> {
        match &self.contents {
            Contents::Exact(source) => Some(source),
            Contents::Triangles(_) => None,
        }
    }

    /// The model as it is shown: what a loader makes of the same bytes. The first call takes what was
    /// made with the triangles; a later one reads the file again.
    ///
    /// # Errors
    ///
    /// Why nothing can be shown.
    pub fn meshes(&self) -> Result<LoadedModel, ModelError> {
        match &self.contents {
            Contents::Exact(source) => {
                source.shape(&AtomicBool::new(false))?;
                let shown = source.take_shown().filter(can_be_shown);
                shown.map_or_else(
                    || read_bytes_with(&self.bytes, self.format, &self.options),
                    Ok,
                )
            }
            Contents::Triangles(model) => Ok(model.clone()),
        }
    }

    /// Names a feature of this revision.
    pub fn reference(&self, feature: Feature, occurrence: usize) -> FeatureRef {
        FeatureRef {
            revision: self.revision,
            occurrence,
            feature,
        }
    }

    /// Lists what the model holds. Read this before fetching geometry.
    ///
    /// # Errors
    ///
    /// Why the geometry cannot be cut into triangles, by which sizes are measured.
    pub fn inventory(&self) -> Result<Inventory, ModelError> {
        let mut out = Inventory {
            revision: self.revision,
            format: self.format,
            has_exact_geometry: self.source().is_some_and(|s| {
                let mut bodies = s.bodies().values();
                bodies.any(|b| b.kind != BodyKind::Triangles)
            }),
            mm_per_unit: 1.0,
            totals: self.totals()?,
            bodies: Vec::new(),
            products: BTreeMap::new(),
            findings: Vec::new(),
            inferred_groups: Vec::new(),
        };
        match &self.contents {
            Contents::Exact(source) => {
                let first = source.bodies().values().next();
                out.mm_per_unit = first.map_or(1.0, |b| b.mm_per_unit);
                for (&id, body) in source.bodies() {
                    out.bodies.push(BodyEntry {
                        id,
                        name: body.name.clone(),
                        kind: body.kind,
                        is_closed: is_closed(source, id),
                        color: body.color,
                        product: body.product,
                        placements: body.placements.clone(),
                        totals: body_totals(source, id)?,
                    });
                }
                out.products.clone_from(source.products());
                out.findings = source.findings()?;
                out.inferred_groups = source.inferred_groups()?;
            }
            Contents::Triangles(model) => {
                out.mm_per_unit = match self.format {
                    ModelFormat::Wrl => self.options.vrml_unit_mm,
                    ModelFormat::Stl => self.options.stl_unit_mm,
                    _ => 1.0,
                };
                for (i, mesh) in model.meshes.iter().enumerate() {
                    let positions = mesh.positions.iter().map(|p| p.map(f64::from));
                    let material = model.materials.get(mesh.material);
                    out.bodies.push(BodyEntry {
                        id: i as u64 + 1,
                        name: mesh.name.clone(),
                        kind: BodyKind::Triangles,
                        is_closed: false,
                        color: material.map(Material::to_srgb),
                        product: None,
                        placements: vec![IDENTITY],
                        totals: Totals {
                            faces: 0,
                            edges: 0,
                            triangles: mesh.triangle_count(),
                            bounds: bounds(positions).unwrap_or_default(),
                            volume: None,
                        },
                    });
                }
            }
        }
        Ok(out)
    }

    /// The sizes of the whole model, in its coordinates.
    pub(super) fn totals(&self) -> Result<Totals, ModelError> {
        match &self.contents {
            Contents::Exact(source) => {
                let mut corners = Vec::new();
                let mut triangles = 0;
                let mut volume = Some(0.0);
                for (&id, body) in source.bodies() {
                    for face in source.faces_of(Feature::Body(id)) {
                        let own = source.triangles(face)?;
                        triangles += own.len() * body.placements.len();
                        for place in &body.placements {
                            let points = own.iter().flatten().map(|p| apply(place, *p));
                            corners.extend(bounds(points).into_iter().flat_map(|(a, b)| [a, b]));
                        }
                    }
                    let own = body_totals(source, id)?.volume;
                    volume = volume
                        .zip(own)
                        .map(|(sum, own)| sum + own * body.placements.len() as f64);
                }
                Ok(Totals {
                    faces: source.faces().len(),
                    edges: source.edges().len(),
                    triangles,
                    bounds: bounds(corners).ok_or(ModelError::Empty)?,
                    volume,
                })
            }
            Contents::Triangles(model) => {
                let positions = model.meshes.iter().flat_map(|m| &m.positions);
                Ok(Totals {
                    faces: 0,
                    edges: 0,
                    triangles: model.meshes.iter().map(Mesh::triangle_count).sum(),
                    bounds: bounds(positions.map(|p| p.map(f64::from))).ok_or(ModelError::Empty)?,
                    volume: None,
                })
            }
        }
    }

    /// The faces that reach into a box, in the coordinates of the model, with the placement in which
    /// they do. Select from these before editing. A face that cannot be drawn counts with the box
    /// around its edges.
    ///
    /// # Errors
    ///
    /// Why the geometry cannot be cut into triangles.
    pub fn faces_in(&self, (lo, hi): Bounds) -> Result<Vec<FeatureRef>, ModelError> {
        let mut out = Vec::new();
        let Some(source) = self.source() else {
            return Ok(out);
        };
        for (&id, body) in source.bodies() {
            for (occurrence, place) in body.placements.iter().enumerate() {
                for face in source.faces_of(Feature::Body(id)) {
                    let triangles = source.triangles(face)?;
                    let is_in = if triangles.is_empty() {
                        let edges = source.faces()[&face].edges();
                        let ends = edges.filter_map(|e| source.edges().get(&e.edge));
                        let ends = ends.flat_map(|e| e.ends).map(|p| apply(place, p));
                        bounds(ends)
                            .is_some_and(|(a, b)| (0..3).all(|k| a[k] <= hi[k] && b[k] >= lo[k]))
                    } else {
                        (triangles.iter()).any(|t| reaches(&t.map(|p| apply(place, p)), (lo, hi)))
                    };
                    if is_in {
                        out.push(self.reference(Feature::Face(face), occurrence));
                    }
                }
            }
        }
        Ok(out)
    }

    /// The faces of `features` with their loops and edges, and the faces around them, at most
    /// `limit` faces after the first `skip`. An edge gives the faces on its sides as context only,
    /// with the hole it borders.
    ///
    /// # Errors
    ///
    /// [`EditError::NotFound`] for features the model does not have.
    pub fn fetch(
        &self,
        features: &[Feature],
        skip: usize,
        limit: usize,
    ) -> Result<Fetched, EditError> {
        let source = self.exact(features)?;
        let asked: BTreeSet<u64> = features
            .iter()
            .filter(|f| !matches!(f, Feature::Edge(_)))
            .flat_map(|f| source.faces_of(*f))
            .collect();
        let own: BTreeSet<u64> = asked.iter().skip(skip).take(limit).copied().collect();
        let mut around = source.neighbours(&own);
        for edge in features.iter().filter(|f| matches!(f, Feature::Edge(_))) {
            around.extend(source.faces_of(*edge).iter().filter(|f| !own.contains(f)));
        }
        let read = |ids: &BTreeSet<u64>| -> BTreeMap<u64, Face> {
            let faces = ids.iter().filter_map(|id| source.faces().get_key_value(id));
            faces.map(|(id, f)| (*id, f.clone())).collect()
        };
        let (faces, context) = (read(&own), read(&around));
        let both = || faces.values().chain(context.values());
        let edges: BTreeMap<u64, Edge> = both()
            .flat_map(Face::edges)
            .filter_map(|e| Some((e.edge, source.edges().get(&e.edge)?.clone())))
            .collect();
        let shells: BTreeSet<u64> = both().map(|f| f.shell).collect();
        let bodies = shells
            .iter()
            .filter_map(|s| source.bodies().get_key_value(&source.shells().get(s)?.body))
            .map(|(id, b)| (*id, b.clone()));
        let holes = shells.iter().flat_map(|s| source.open_loops(*s));
        let borders = |l: &OpenLoop| l.edges.iter().any(|e| edges.contains_key(&e.edge));
        Ok(Fetched {
            revision: self.revision,
            bodies: bodies.collect(),
            open_loops: holes.filter(borders).collect(),
            remaining: asked.len().saturating_sub(skip + own.len()),
            faces,
            context,
            edges,
        })
    }

    /// The bodies and faces of `features` as a STEP file of their own, where they stand in the model
    /// and with the ids they have in it. Faces without the rest of their body become an open
    /// shell. Edit it in a CAD program and give it back as [`super::Geometry`] in
    /// [`super::Frame::Model`].
    ///
    /// # Errors
    ///
    /// [`EditError::NotFound`] for features the model does not have, and
    /// [`EditError::Unsupported`] for a file that uses the geometry in a way this cannot take apart.
    pub fn step_of(&self, features: &[Feature]) -> Result<Vec<u8>, EditError> {
        let source = self.exact(features)?;
        let mut bodies = BTreeSet::new();
        let mut faces = BTreeSet::new();
        for feature in features {
            match feature {
                Feature::Body(id) => {
                    bodies.insert(*id);
                }
                Feature::Shell(_) | Feature::Face(_) => faces.extend(source.faces_of(*feature)),
                Feature::Edge(_) => {}
            }
        }
        if bodies.is_empty() && faces.is_empty() {
            return Err(EditError::NotFound(features.to_vec()));
        }
        Ok(self.encode(&surgery::extract(source, &bodies, &faces)?))
    }

    /// The triangles of `features` in the coordinates of the model, one mesh for each face named by
    /// its id. [`LoadedModel::write_to`] makes compact bytes of it.
    ///
    /// # Errors
    ///
    /// [`EditError::NotFound`] for features the model does not have.
    pub fn meshes_of(&self, features: &[Feature]) -> Result<LoadedModel, EditError> {
        let source = self.exact(features)?;
        let mut out = LoadedModel::default();
        let faces: BTreeSet<u64> = features.iter().flat_map(|f| source.faces_of(*f)).collect();
        for id in faces {
            let face = &source.faces()[&id];
            let Some(body) = source.body_of(Feature::Face(id)) else {
                continue;
            };
            let color = face.color.unwrap_or(crate::step::DEFAULT_COLOR);
            let name = format!("face{id}");
            out.materials
                .push(Material::from_srgb_f32(&name, color, 0.0, 0.5));
            let mut mesh = Mesh::new(name, out.materials.len() - 1);
            for place in &source.bodies()[&body].placements {
                for t in source.triangles(id).map_err(EditError::Damaged)? {
                    let [a, b, c] = t.map(|p| apply(place, p));
                    mesh.triangle(a, b, c);
                }
            }
            out.meshes.push(mesh);
        }
        Ok(out)
    }

    /// The exact geometry, when it has all of `features`.
    fn exact(&self, features: &[Feature]) -> Result<&Source, EditError> {
        let missing = |source: Option<&Source>| -> Vec<Feature> {
            let has = |f: &&Feature| source.is_some_and(|s| super::has(s, **f));
            features.iter().filter(|f| !has(f)).copied().collect()
        };
        let source = self.source();
        match (source, missing(source)) {
            (Some(source), missing) if missing.is_empty() => Ok(source),
            (Some(_), missing) => Err(EditError::NotFound(missing)),
            (None, _) => Err(EditError::Unsupported(Obstacle::TrianglesAlone)),
        }
    }
}

/// What a loader asks of a model.
fn can_be_shown(model: &LoadedModel) -> bool {
    let mut coordinates = model
        .meshes
        .iter()
        .flat_map(|m| m.positions.iter().flatten());
    !model.is_empty() && coordinates.all(|v| v.is_finite())
}

/// Whether every edge of a body has a face on both sides.
pub(super) fn is_closed(source: &Source, body: u64) -> bool {
    let Some(read) = source.bodies().get(&body) else {
        return true;
    };
    // Triangles do not say which edges they share.
    read.kind != BodyKind::Triangles
        && read.shells.iter().all(|shell| {
            let uses = source.uses(*shell, &BTreeSet::new());
            uses.values()
                .all(|u| matches!(u[..], [(_, a), (_, b)] if a != b))
        })
}

/// The triangles of a body in its own coordinates, each with its face.
pub(super) fn triangles_of(
    source: &Source,
    body: u64,
) -> Result<Vec<(u64, [Vec3; 3])>, ModelError> {
    let mut out = Vec::new();
    for face in source.faces_of(Feature::Body(body)) {
        out.extend(source.triangles(face)?.iter().map(|t| (face, *t)));
    }
    Ok(out)
}

pub(super) fn body_totals(source: &Source, body: u64) -> Result<Totals, ModelError> {
    let triangles = triangles_of(source, body)?;
    let faces = source.faces_of(Feature::Body(body));
    let edges: BTreeSet<u64> = faces
        .iter()
        .flat_map(|f| source.faces()[f].edges().map(|e| e.edge))
        .collect();
    let around = bounds(triangles.iter().flat_map(|(_, t)| *t));
    let around = around.unwrap_or_default();
    Ok(Totals {
        faces: faces.len(),
        edges: edges.len(),
        triangles: triangles.len(),
        bounds: around,
        // From a point near the body to keep the digits.
        volume: volume_from(source, body, around.0)?,
    })
}

/// The volume that the triangles of a body enclose, by the divergence theorem seen from a point.
/// `None` for one that is no solid, not closed or not wholly drawn.
pub(super) fn volume_from(
    source: &Source,
    body: u64,
    from: Vec3,
) -> Result<Option<f64>, ModelError> {
    let is_solid = |b: &Body| b.kind == BodyKind::Solid;
    if !source.bodies().get(&body).is_some_and(is_solid) || !is_closed(source, body) {
        return Ok(None);
    }
    let mut sum = 0.0;
    for face in source.faces_of(Feature::Body(body)) {
        if !source.is_drawn(face)? {
            return Ok(None);
        }
        for t in source.triangles(face)? {
            let [a, b, c] = t.map(|p| sub(p, from));
            sum += dot(a, cross(b, c)) / 6.0;
        }
    }
    Ok(Some(sum))
}

#[cfg(test)]
#[allow(dead_code, reason = "the test here uses a part of it")]
#[path = "../../tests/support/solid.rs"]
mod solid;

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::edit::{Edit, Editor, Operation};
    use crate::loaders::read_bytes;
    use crate::step::READS;

    /// PV-REPAIR-2.6
    #[test]
    fn a_file_is_read_once_for_all_that_is_asked_of_it() {
        let reads = |work: &mut dyn FnMut()| {
            let before = READS.get();
            work();
            READS.get() - before
        };
        let whole = solid::housing(true, &[]);
        let step = whole.step.into_bytes();
        let shown = read_bytes(&step, ModelFormat::Step).expect("reads");
        let mut editor = None;
        let count = reads(&mut || {
            let open = Editor::open(step.clone(), ModelFormat::Step).expect("reads");
            open.model().inventory().expect("an inventory");
            assert_eq!(open.model().meshes(), Ok(shown.clone()));
            editor = Some(open);
        });
        assert_eq!(count, 1);
        let editor = editor.expect("just made");
        let edit = Edit {
            revision: editor.model().revision(),
            occurrence: None,
            operation: Operation::Close {
                faces: vec![whole.side],
                edges: Vec::new(),
            },
        };
        let count = reads(&mut || {
            let candidate = editor.stage(&edit, &AtomicBool::new(false));
            let candidate = candidate.expect("a candidate");
            candidate.model().meshes().expect("triangles");
        });
        assert_eq!(count, 1);
        // What was handed out is made again.
        assert_eq!(editor.model().meshes(), Ok(shown));
    }

    #[test]
    fn a_file_is_read_once_for_its_pieces() {
        let step = solid::housing(true, &[]).step.into_bytes();
        let before = READS.get();
        let found = crate::refine::pieces(&step, ModelFormat::Step).expect("pieces");
        assert_eq!(READS.get() - before, 1);
        assert_eq!(found.parts[0].id, "1");
    }
}
