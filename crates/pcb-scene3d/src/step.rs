//! STEP (ISO 10303-21, AP203/AP214/AP242) models: B-rep solids tessellated into meshes, and the triangles that
//! AP242 files have beside or in place of them.
//!
//! The text and its curves and surfaces are read here; the `truck` crates evaluate and tessellate
//! them. This module adds what ECAD models need on top: length units, face and solid colours from `STYLED_ITEM`s, and assembly
//! placements from `REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION`, so multi-part
//! manufacturer models land where they belong.

mod cone;
mod convert;
mod ends;
mod exchange;
mod geometry;
mod header;
mod join;
mod parts;
mod poles;
mod refine;
mod repair;
mod shell;
pub mod source;
pub(crate) mod surgery;
mod table;
mod tessellated;
mod tessellation;
pub(crate) mod text;
#[cfg(not(target_arch = "wasm32"))]
pub mod worker;

#[cfg(test)]
pub(crate) use exchange::READS;
use exchange::{EntityInstance, Parameter, Record};
use geometry::{ElementarySurface, StepSurface};
pub(crate) use join::join;
use parts::Products;
#[cfg(not(target_arch = "wasm32"))]
use parts::list;
pub(crate) use parts::part_id;
pub use parts::{RecolorError, StepPart, parts, recolor};
pub(crate) use refine::{Removal, refined};
use table::Table;

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;

use truck_meshalgo::prelude::*;
use truck_topology::compress::{CompressedFace, CompressedShell};

use crate::Material;
use crate::archive::unpacked;
use crate::loaders::{LoadedModel, ModelError, UNCOLORED, usable};
use crate::math::{IDENTITY, Mat4, apply, cross, dot, length, mul, normalize, rigid_inverse};
use crate::mesh::Mesh;

/// Default chord tolerance for tessellation, millimetres.
pub const TOLERANCE_MM: f64 = 0.01;

/// Triangles one file may give, all instances of its shells counted: a few assemblies reach
/// millions, and this many take about a gigabyte.
const MAX_TRIANGLES: usize = 10_000_000;

/// Bytes of names that the parts and bodies of one file may have together: each has a copy of its own, and they
/// can all stand for one product.
const MAX_NAMES: usize = 64 << 20;

/// Parameters that are looked through for the colour of one style, which has some twenty.
const MAX_STYLE: usize = 4096;

/// sRGB, like the colours the file carries.
pub(crate) const DEFAULT_COLOR: [f32; 4] = [0.55, 0.55, 0.57, 1.0];

/// Gives the model of a STEP file, with a chord tolerance in millimetres.
pub type ModelReader = Box<dyn Fn(&[u8], f64) -> Result<LoadedModel, ModelError> + Send + Sync>;

/// Gives the parts of a STEP file.
pub type PartsReader = Box<dyn Fn(&[u8]) -> Result<Vec<StepPart>, ModelError> + Send + Sync>;

/// What reads STEP files for this process: see [`set_reader`].
pub struct Reader {
    /// The model of a file, for [`read_bytes`](crate::loaders::read_bytes) and the loaders.
    pub model: ModelReader,
    /// The parts of a file, for [`parts()`].
    pub parts: PartsReader,
}

impl std::fmt::Debug for Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader").finish_non_exhaustive()
    }
}

static READER: OnceLock<Reader> = OnceLock::new();

/// Lets `reader` do all that [`read_bytes`](crate::loaders::read_bytes), the loaders and [`parts()`] do with STEP
/// files in this process from now on. A program that opens files of others can so have them read in a
/// process of its own, which it can stop (`step::worker`): libraries that place or draw models need not
/// know. The reader gets files unpacked. [`read`], [`source`] and [`crate::edit`] still read here.
///
/// # Errors
///
/// Gives `reader` back when there is one already.
pub fn set_reader(reader: Reader) -> Result<(), Reader> {
    READER.set(reader)
}

/// The model of a STEP file, from the reader of [`set_reader`] when there is one.
pub(crate) fn read_model(bytes: &[u8], tolerance_mm: f64) -> Result<LoadedModel, ModelError> {
    match READER.get() {
        Some(reader) => (reader.model)(bytes, tolerance_mm),
        None => read(bytes, tolerance_mm),
    }
}

/// The text of a STEP file. A byte that is not UTF-8 is taken for the character of ISO 8859-1.
pub(crate) fn decode(bytes: &[u8]) -> Cow<'_, str> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => Cow::Owned(bytes.iter().map(|b| char::from(*b)).collect()),
    };
    match header::mended(&text) {
        Some(mended) => Cow::Owned(mended),
        None => text,
    }
}

/// [`decode`], and whether the file is in ISO 8859-1, as [`encode`] asks.
pub(crate) fn text_of(bytes: &[u8]) -> (Cow<'_, str>, bool) {
    (decode(bytes), std::str::from_utf8(bytes).is_err())
}

/// An edited text as bytes, in the characters that the file is written in.
pub(crate) fn encode(text: &str, is_latin: bool) -> Vec<u8> {
    if is_latin {
        // Every character came from one byte, and all that edits add is in ASCII.
        text.chars().map(|c| c as u8).collect()
    } else {
        text.as_bytes().to_vec()
    }
}

/// Reads a STEP file, or a compressed one, into meshes in millimetres, one mesh per colour. Chords are off
/// their curves by at most `tolerance_mm`; [`TOLERANCE_MM`] is what the loaders use. Never asks the
/// reader of [`set_reader`].
///
/// # Errors
///
/// Why the file cannot be read.
pub fn read(bytes: &[u8], tolerance_mm: f64) -> Result<LoadedModel, ModelError> {
    let mut out = Loading::default();
    let bytes = unpacked(bytes)?;
    let text = decode(&bytes);
    let records = Records::read(&text)?;
    mesh_shells(&records, tolerance_mm, |_, shell| {
        out.add(&shell);
        Ok(())
    })?;
    usable(out.model)
}

/// A model under construction, with a mesh for each colour.
#[derive(Default)]
struct Loading {
    model: LoadedModel,
    by_color: HashMap<Option<[u32; 4]>, usize>,
}

impl Loading {
    fn add(&mut self, shell: &ShellMesh) {
        let out = &mut self.model;
        for face in shell.faces.iter().filter(|f| !f.is_thin) {
            let key = face.color.map(|c| c.map(|v| (v * 1000.0) as u32));
            let mi = *self.by_color.entry(key).or_insert_with(|| {
                let name = match face.color {
                    Some(_) => format!("step{}", out.materials.len()),
                    None => UNCOLORED.to_owned(),
                };
                let color = face.color.unwrap_or(DEFAULT_COLOR);
                let material = Material::from_srgb_f32(&name, color, 0.0, 0.5);
                let finish = face.finish.unwrap_or_default();
                out.materials.push(material.finished(finish));
                out.meshes.push(Mesh::new(
                    format!("step{}", out.meshes.len()),
                    out.materials.len() - 1,
                ));
                out.meshes.len() - 1
            });
            for pose in shell.instances {
                add_polygon(
                    &mut out.meshes[mi],
                    face.mesh,
                    face.orientation,
                    &pose.matrix,
                );
            }
        }
    }
}

/// A tessellated face of a shell.
struct FaceMesh<'a> {
    /// The `ADVANCED_FACE`, or the entity with the triangles.
    id: u64,
    color: Option<[f32; 4]>,
    /// The [`crate::refine::Finish`] that the file names with the colour.
    finish: Option<&'static str>,
    /// In the file's units, before placement.
    mesh: &'a PolygonMesh,
    orientation: bool,
    /// Whether it is too narrow to have triangles.
    is_thin: bool,
}

/// A tessellated shell and where it stands.
struct ShellMesh<'a> {
    id: u64,
    faces: Vec<FaceMesh<'a>>,
    /// The `EDGE_CURVE`s of the faces as chords, in the file's units.
    edges: Vec<(u64, &'a [Point3])>,
    instances: &'a [Instance],
}

/// The records of a STEP file as [`convert`] reads them.
#[derive(Debug)]
struct Records<'a> {
    entities: Vec<EntityInstance<'a>>,
    /// The edges whose curve may go on beyond their vertices.
    trimmed: HashSet<u64>,
}

impl<'a> Records<'a> {
    fn read(text: &'a str) -> Result<Self, ModelError> {
        let mut entities = exchange::read(text)?;
        let trimmed = repair::simplify_curves(&mut entities);
        if !exchange::geometry_is_sound(&entities) {
            return Err(ModelError::Damaged);
        }
        repair::normalize_cone_angles(&mut entities);
        repair::normalize_directions(&mut entities);
        Ok(Self { entities, trimmed })
    }

    /// The records without the text that they were read from.
    fn into_owned(self) -> Records<'static> {
        let entities = self.entities.into_iter();
        Records {
            entities: entities.map(EntityInstance::into_owned).collect(),
            trimmed: self.trimmed,
        }
    }
}

/// Tessellates every shell of a STEP file, in the order of their ids, then takes the bodies that are triangles in the file.
/// An error of `each` ends it.
fn mesh_shells(
    records: &Records,
    tolerance_mm: f64,
    mut each: impl FnMut(&Index, ShellMesh) -> Result<(), ModelError>,
) -> Result<(), ModelError> {
    if !tolerance_mm.is_finite() || tolerance_mm <= 0.0 {
        return Err(ModelError::Unknown);
    }
    let Records { entities, trimmed } = records;
    let index = Index::new(entities);
    let fallback = index.length_scale();
    let colors = index.colors();
    let finishes = index.finishes();
    let placements = index
        .shell_placements(fallback)
        .ok_or(ModelError::TooLarge("assembly placements"))?;
    let unplaced = [Instance::new(fallback)];
    let mut triangles = 0usize;
    let mut count = |mesh: &PolygonMesh, instances: &[Instance]| {
        let own = mesh.faces().triangle_iter().count();
        triangles = triangles.saturating_add(own.saturating_mul(instances.len()));
        if triangles > MAX_TRIANGLES {
            return Err(ModelError::TooLarge("triangles"));
        }
        Ok(own)
    };
    let nothing = PolygonMesh::default();
    let mut add = |waiting: Waiting, meshed: tessellation::Meshed| {
        let reach = shell_reach(&meshed);
        let id = waiting.id;
        let shell_color = index
            .solid_of_shell
            .get(&id)
            .and_then(|s| colors.get(s))
            .or_else(|| colors.get(&id))
            .copied();
        let turned = index.turned_shells.contains(&id);
        let mut faces = Vec::with_capacity(meshed.faces.len());
        for (face, kept) in meshed.faces.iter().zip(&waiting.kept) {
            let Some(shown) = waiting.shown(face, *kept, &meshed, reach, &nothing) else {
                continue;
            };
            let (mesh, is_thin) = shown;
            let id = waiting.faces[kept.place];
            let color = colors.get(&id).copied().or(shell_color);
            faces.push(FaceMesh {
                id,
                color,
                finish: color.and_then(|c| finishes.get(&bits(c)).copied()),
                mesh,
                orientation: face.orientation != turned,
                is_thin,
            });
            count(mesh, waiting.instances)?;
        }
        let edges = waiting.edges.iter().zip(&meshed.edges);
        let shell = ShellMesh {
            id,
            faces,
            edges: edges.map(|(id, e)| (*id, e.curve.as_slice())).collect(),
            instances: waiting.instances,
        };
        each(&index, shell)
    };

    let mut batch = tessellation::Batch::default();
    let mut waiting: Vec<Waiting> = Vec::new();
    let mut mesh = |batch: &mut tessellation::Batch, waiting: &mut Vec<Waiting>| {
        for (waiting, meshed) in waiting.drain(..).zip(batch.mesh()?) {
            if let Some(meshed) = meshed {
                add(waiting, meshed)?;
            }
        }
        Ok::<_, ModelError>(())
    };
    let mut repeats = shell::Repeats::new();
    for id in shell::all(&index) {
        let converted = shell::convert(&index, trimmed, &mut repeats, id)?;
        let outlines = outlines(&converted.shell);
        let instances = placements.get(&id).map_or(&unplaced[..], Vec::as_slice);
        // Tessellate once at the finest tolerance required by any instance.
        let scale = instances
            .iter()
            .map(|pose| pose.mm_per_unit)
            .fold(0.0, f64::max);
        let tol = (tolerance_mm / scale).max(TOLERANCE);
        let prepared = catch_unwind(AssertUnwindSafe(|| {
            tessellation::prepare(converted.shell, tol, scale, &mut repeats)
        }));
        let Ok(prepared) = prepared else {
            continue;
        };
        let (prepared, kept) = prepared?;
        for edge in prepared.faces.iter().flat_map(|f| &f.boundaries).flatten() {
            let chords = tessellation::chords(&prepared.edges[edge.index].curve);
            repeats.chords(converted.edges[edge.index], chords)?;
        }
        let prepared = tessellation::Measured::new(prepared, tol);
        if batch.is_full_for(&prepared) {
            mesh(&mut batch, &mut waiting)?;
        }
        batch.push(prepared);
        waiting.push(Waiting {
            id,
            faces: converted.faces,
            edges: converted.edges,
            outlines,
            kept,
            instances,
            tol,
        });
    }
    mesh(&mut batch, &mut waiting)?;
    let mut numbers = tessellated::MAX_READ;
    for (&id, own) in index.triangulated_bodies()? {
        // Before any of it is made.
        for face in own {
            let left = numbers.checked_sub(index.triangle_numbers(*face));
            numbers = left.ok_or(ModelError::TooLarge("triangles"))?;
        }
        let instances = placements.get(&id).map_or(&unplaced[..], Vec::as_slice);
        let body_color = colors.get(&id).copied();
        let mut meshes = Vec::with_capacity(own.len());
        for face in own {
            let Some(mesh) = index.triangles(*face) else {
                continue;
            };
            if count(&mesh, instances)? > 0 {
                meshes.push((face.id, mesh));
            }
        }
        let faces = meshes.iter().map(|(id, mesh)| {
            let color = colors.get(id).copied().or(body_color);
            FaceMesh {
                id: *id,
                color,
                finish: color.and_then(|c| finishes.get(&bits(c)).copied()),
                mesh,
                orientation: true,
                is_thin: false,
            }
        });
        let shell = ShellMesh {
            id,
            faces: faces.collect(),
            edges: Vec::new(),
            instances,
        };
        each(&index, shell)?;
    }
    Ok(())
}

/// A colour without its transparency, to look it up by.
fn bits([r, g, b, _]: [f32; 4]) -> [u32; 3] {
    [r, g, b].map(f32::to_bits)
}

/// A shell that waits for its mesh.
struct Waiting<'a> {
    id: u64,
    /// The `ADVANCED_FACE` of each face.
    faces: Vec<u64>,
    /// The `EDGE_CURVE` of each edge.
    edges: Vec<u64>,
    outlines: Vec<Outline>,
    /// The faces that are meshed.
    kept: Vec<tessellation::Kept>,
    instances: &'a [Instance],
    tol: f64,
}

impl Waiting<'_> {
    /// What is drawn of a face and whether it has no width; `nothing` is for that.
    fn shown<'m>(
        &self,
        face: &'m CompressedFace<Option<PolygonMesh>>,
        kept: tessellation::Kept,
        meshed: &tessellation::Meshed,
        reach: Option<Reach>,
        nothing: &'m PolygonMesh,
    ) -> Option<(&'m PolygonMesh, bool)> {
        let Outline { edges, is_flat } = &self.outlines[kept.place];
        let outline = edges.iter().flat_map(|e| meshed.edges[*e].curve.as_slice());
        // Nothing of a flat face is beyond its edges, nor of a cone beyond its edges and tip.
        let own = match &kept.tip {
            Some(tip) => Reach::of(outline.clone().chain([tip]), 2.0 * self.tol),
            None if *is_flat => Reach::of(outline.clone(), self.tol),
            None => None,
        };
        let is_beyond = |mesh: &PolygonMesh| own.is_some_and(|r| !r.contains(mesh.positions()));
        let shown = match &face.surface {
            Some(mesh) if !is_beyond(mesh) => (mesh, false),
            // Between edges with the same chords there is nothing to trim a plane by.
            _ if *is_flat && is_line(outline, self.tol) => (nothing, true),
            _ => return None,
        };
        // A face whose trim was lost is meshed over its whole parameter range, which
        // for an extrusion with a long direction vector reaches far outside the part.
        let is_lost = |r: Reach| !r.contains(shown.0.positions());
        (!own.or(reach).is_some_and(is_lost)).then_some(shown)
    }
}

/// What bounds a face.
struct Outline {
    edges: Vec<usize>,
    /// Whether the face is on a plane.
    is_flat: bool,
}

/// The outline of each face of a shell.
fn outlines<C>(shell: &CompressedShell<Point3, C, StepSurface>) -> Vec<Outline> {
    let is_flat = |surface: &StepSurface| match surface {
        StepSurface::ElementarySurface(e) => matches!(**e, ElementarySurface::Plane(_)),
        _ => false,
    };
    let outline = |face: &CompressedFace<StepSurface>| Outline {
        edges: face.boundaries.iter().flatten().map(|e| e.index).collect(),
        is_flat: is_flat(&face.surface),
    };
    shell.faces.iter().map(outline).collect()
}

/// Whether all points lie on one straight line. Not when there are none.
fn is_line<'a>(points: impl Iterator<Item = &'a Point3> + Clone, tolerance: f64) -> bool {
    let Some(first) = points.clone().next() else {
        return false;
    };
    let away = |p: &&Point3| p.distance2(*first);
    let Some(last) = points.clone().max_by(|a, b| away(a).total_cmp(&away(b))) else {
        return false;
    };
    let along = last - first;
    let length = along.magnitude();
    let mut points = points;
    length > 0.0 && points.all(|p| along.cross(p - first).magnitude() <= tolerance * length)
}

/// A box that the points of a mesh stay in.
#[derive(Clone, Copy)]
struct Reach {
    lo: [f64; 3],
    hi: [f64; 3],
}

impl Reach {
    /// The box around some points, with a margin. `None` without a point.
    fn of<'a>(points: impl Iterator<Item = &'a Point3>, margin: f64) -> Option<Self> {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in points {
            for k in 0..3 {
                if p[k].is_finite() {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        (0..3).all(|k| lo[k] <= hi[k]).then(|| Self {
            lo: lo.map(|v| v - margin),
            hi: hi.map(|v| v + margin),
        })
    }

    fn contains(self, points: &[Point3]) -> bool {
        points
            .iter()
            .all(|p| (0..3).all(|k| (self.lo[k]..=self.hi[k]).contains(&p[k]) || !p[k].is_finite()))
    }
}

/// The box around the vertices and edges of a meshed shell, grown by its diagonal: a face mesh may
/// bulge past its trim (a dome, a cylinder) but never this far.
fn shell_reach(
    shell: &CompressedShell<Point3, PolylineCurve<Point3>, Option<PolygonMesh>>,
) -> Option<Reach> {
    let points = shell
        .vertices
        .iter()
        .chain(shell.edges.iter().flat_map(|e| e.curve.0.iter()));
    let Reach { lo, hi } = Reach::of(points.clone(), 0.0)?;
    let diagonal = (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f64>().sqrt();
    // A shell made of one tiny feature still gets some room.
    Reach::of(points, diagonal.max(1e-3))
}

/// Whether `v` can serve as a direction: finite and not (nearly) zero.
fn usable_direction(v: [f64; 3]) -> bool {
    v.iter().all(|c| c.is_finite()) && length(v) >= 1e-9
}

/// Whether `reference` gives a placement with axis `axis` its X direction: a usable direction
/// whose part perpendicular to the axis is not (nearly) zero.
fn usable_reference(axis: [f64; 3], reference: [f64; 3]) -> bool {
    if !usable_direction(reference) {
        return false;
    }
    let z = normalize(axis);
    let d = dot(reference, z);
    let perpendicular = [
        reference[0] - d * z[0],
        reference[1] - d * z[1],
        reference[2] - d * z[2],
    ];
    length(perpendicular) >= 1e-9 * length(reference)
}

/// Bring both parameters to [0, 1] before the mesher projects 3D trim loops
/// onto a spline. On narrow parameter domains, its absolute UV tolerances can
/// otherwise cause excessive subdivision at a closed seam. This affine change
/// leaves the 3D control points, weights and chord tolerance intact.
fn normalize_spline_domain(surface: &mut StepSurface) {
    let (u, v) = match surface {
        StepSurface::NurbsSurface(s) => s.knot_vecs(),
        StepSurface::BSplineSurface(s) => s.knot_vecs(),
        _ => return,
    };
    // The geometry library rejects normalization of a degenerate knot range.
    if [u, v]
        .iter()
        .any(|k| !k.range_length().is_finite() || k.range_length().so_small())
    {
        return;
    }
    match surface {
        StepSurface::NurbsSurface(s) => {
            s.knot_normalize();
        }
        StepSurface::BSplineSurface(s) => {
            s.knot_normalize();
        }
        _ => {}
    }
}

fn add_polygon(mesh: &mut Mesh, poly: &PolygonMesh, orientation: bool, m: &Mat4) {
    let pos = poly.positions();
    let nor = poly.normals();
    let mut linear = *m;
    linear[12] = 0.0;
    linear[13] = 0.0;
    linear[14] = 0.0;
    let sign = if orientation { 1.0 } else { -1.0 };
    for tri in poly.faces().triangle_iter() {
        let mut p = tri.map(|v| {
            let q = pos[v.pos];
            apply(m, [q.x, q.y, q.z])
        });
        let mut n = tri.map(|v| {
            let q = nor.get(v.nor?)?;
            Some(apply(&linear, [q.x * sign, q.y * sign, q.z * sign]))
        });
        if !orientation {
            p.swap(1, 2);
            n.swap(1, 2);
        }
        mesh.triangle_with_normals(p, n);
    }
}

/// The entities this module reads itself, by id.
struct Index<'a> {
    /// One, or those of a complex entity.
    records: Table<'a>,
    /// The solid or surface model that owns each shell.
    solid_of_shell: HashMap<u64, u64>,
    /// Shells that are the wall of a void in a solid.
    void_shells: HashSet<u64>,
    /// Shells used with their faces turned over (`ORIENTED_CLOSED_SHELL` with `.F.`).
    turned_shells: HashSet<u64>,
    /// The faces of the bodies that are there as triangles alone. `None` when there are too many.
    triangulated: Option<BTreeMap<u64, Vec<tessellated::Face>>>,
    products: OnceCell<Products>,
    /// Bytes of names that may still be given out.
    names: Cell<usize>,
    /// The length unit of each context that was asked for.
    scales: RefCell<HashMap<u64, Option<f64>>>,
}

fn args<'a>(r: &'a Record<'a>) -> &'a [Parameter<'a>] {
    &r.args
}

fn as_ref(p: &Parameter) -> Option<u64> {
    match p {
        Parameter::Ref(i) => Some(*i),
        _ => None,
    }
}

fn as_f64(p: &Parameter) -> Option<f64> {
    match p {
        Parameter::Real(v) => Some(*v),
        Parameter::Integer(v) => Some(*v as f64),
        Parameter::Typed(value) => as_f64(value),
        _ => None,
    }
}

fn refs(p: &Parameter, out: &mut Vec<u64>) {
    match p {
        Parameter::Ref(i) => out.push(*i),
        Parameter::List(v) => v.iter().for_each(|q| refs(q, out)),
        Parameter::Typed(value) => refs(value, out),
        _ => {}
    }
}

/// [`refs`] of the first `left` parameters.
fn some_refs(p: &Parameter, out: &mut Vec<u64>, left: &mut usize) {
    let Some(next) = left.checked_sub(1) else {
        return;
    };
    *left = next;
    match p {
        Parameter::Ref(i) => out.push(*i),
        Parameter::List(v) => {
            for q in v {
                if *left == 0 {
                    return;
                }
                some_refs(q, out, left);
            }
        }
        Parameter::Typed(value) => some_refs(value, out, left),
        _ => {}
    }
}

/// The entities a record names.
fn all_refs(r: &Record, out: &mut Vec<u64>) {
    r.args.iter().for_each(|p| refs(p, out));
}

impl<'a> Index<'a> {
    fn new(entities: &'a [EntityInstance<'a>]) -> Self {
        let records = Table::new(entities);
        let mut solid_of_shell = HashMap::new();
        let mut void_shells = HashSet::new();
        let mut turned_shells = HashSet::new();
        // The shell that a solid names, itself or through an oriented one.
        let mut resolve = |named: u64| {
            let own = records.of(named);
            let oriented = own
                .iter()
                .find(|r| matches!(&*r.name, "ORIENTED_CLOSED_SHELL" | "ORIENTED_OPEN_SHELL"));
            let Some(a) = oriented.map(args) else {
                return named;
            };
            let shell = a.get(2).and_then(as_ref).unwrap_or(named);
            if repair::is_false(a.get(3)) {
                turned_shells.insert(shell);
            }
            shell
        };
        for (id, rs) in records.iter() {
            for r in rs {
                match &*r.name {
                    "MANIFOLD_SOLID_BREP" | "BREP_WITH_VOIDS" => {
                        if let Some(shell) = args(r).get(1).and_then(as_ref) {
                            solid_of_shell.insert(resolve(shell), id);
                        }
                        let mut voids = Vec::new();
                        if r.name == "BREP_WITH_VOIDS"
                            && let Some(list) = args(r).get(2)
                        {
                            refs(list, &mut voids);
                        }
                        for shell in voids {
                            let shell = resolve(shell);
                            if let Entry::Vacant(owner) = solid_of_shell.entry(shell) {
                                owner.insert(id);
                                void_shells.insert(shell);
                            }
                        }
                    }
                    // Open and closed shells of a surface model are placed and coloured
                    // through the model, like the shell of a solid.
                    "SHELL_BASED_SURFACE_MODEL" => {
                        let mut shells = Vec::new();
                        if let Some(items) = args(r).get(1) {
                            refs(items, &mut shells);
                        }
                        for shell in shells {
                            solid_of_shell.entry(resolve(shell)).or_insert(id);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut out = Self {
            records,
            solid_of_shell,
            void_shells,
            turned_shells,
            triangulated: None,
            products: OnceCell::new(),
            names: Cell::new(MAX_NAMES),
            scales: RefCell::default(),
        };
        out.triangulated = out.tessellated();
        // Such a body is placed, coloured and named as its own shell.
        let bodies = out.triangulated.iter().flatten().map(|(id, _)| (*id, *id));
        out.solid_of_shell.extend(bodies);
        out
    }

    /// The bodies that are there as triangles alone, with their faces.
    fn triangulated_bodies(&self) -> Result<&BTreeMap<u64, Vec<tessellated::Face>>, ModelError> {
        let bodies = self.triangulated.as_ref();
        bodies.ok_or(ModelError::TooLarge("tessellated items"))
    }

    fn record(&self, id: u64, name: &str) -> Option<&'a Record<'a>> {
        self.records.record(id, name)
    }

    /// The records of all entities, in the order of their ids.
    fn all(&self) -> impl Iterator<Item = &'a Record<'a>> {
        self.records.iter().flat_map(|(_, records)| records.iter())
    }

    /// The record of a face. Some programs write the more general name.
    fn face(&self, id: u64) -> Option<&'a Record<'a>> {
        self.record(id, "ADVANCED_FACE")
            .or_else(|| self.record(id, "FACE_SURFACE"))
    }

    /// Millimetres per coordinate for a length unit. Angle and solid-angle
    /// units often share the same assignment list.
    fn unit_scale(&self, id: u64) -> Option<f64> {
        self.unit_scale_within(id, MAX_UNIT_CHAIN)
    }

    fn unit_scale_within(&self, id: u64, chain: usize) -> Option<f64> {
        self.record(id, "LENGTH_UNIT")?;
        if let Some(si) = self.record(id, "SI_UNIT") {
            let prefix = match args(si).first() {
                Some(Parameter::Enumeration(p)) => &**p,
                _ => "",
            };
            return Some(match prefix {
                "MILLI" => 1.0,
                "CENTI" => 10.0,
                "DECI" => 100.0,
                "MICRO" => 0.001,
                "NANO" => 1e-6,
                "KILO" => 1e6,
                _ => 1000.0,
            });
        }
        let a = args(self.record(id, "CONVERSION_BASED_UNIT")?);
        if let Some(Parameter::String(name)) = a.first() {
            match name.trim().to_ascii_uppercase().as_str() {
                "INCH" | "IN" => return Some(25.4),
                "FOOT" | "FT" => return Some(304.8),
                "MIL" | "THOU" => return Some(0.0254),
                _ => {}
            }
        }
        // Any other name is free text; the unit is a number of another one.
        let measure = self.records.get(a.get(1).and_then(as_ref)?)?;
        let [value, unit, ..] = measure
            .iter()
            .filter(|r| r.name.ends_with("MEASURE_WITH_UNIT"))
            .map(args)
            .find(|a| a.len() >= 2)?
        else {
            return None;
        };
        let scale =
            as_f64(value)? * self.unit_scale_within(as_ref(unit)?, chain.checked_sub(1)?)?;
        (scale.is_finite() && scale > 0.0).then_some(scale)
    }

    fn context_scale(&self, context: u64) -> Option<f64> {
        // Many representations share a context, which can list many units.
        if let Some(known) = self.scales.borrow().get(&context) {
            return *known;
        }
        let scale = self.scale_of_context(context);
        self.scales.borrow_mut().insert(context, scale);
        scale
    }

    fn scale_of_context(&self, context: u64) -> Option<f64> {
        let assigned = self.record(context, "GLOBAL_UNIT_ASSIGNED_CONTEXT")?;
        let mut units = Vec::new();
        refs(args(assigned).first()?, &mut units);
        units.into_iter().find_map(|unit| self.unit_scale(unit))
    }

    /// Some exporters omit the representation or its context. Prefer a 3D
    /// assignment to a loose declaration, breaking ties in entity order.
    fn length_scale(&self) -> f64 {
        self.records
            .ids()
            .find_map(|id| {
                let geometry = self.record(id, "GEOMETRIC_REPRESENTATION_CONTEXT")?;
                if !matches!(args(geometry).first(), Some(Parameter::Integer(3))) {
                    return None;
                }
                self.context_scale(id)
            })
            .or_else(|| self.records.ids().find_map(|id| self.context_scale(id)))
            .or_else(|| self.records.ids().find_map(|id| self.unit_scale(id)))
            .unwrap_or(1.0)
    }

    fn representation_scale(&self, rep: u64) -> Option<f64> {
        let r = self
            .records
            .get(rep)?
            .iter()
            .find(|r| is_representation(r))?;
        self.context_scale(as_ref(args(r).get(2)?)?)
    }

    /// Colour of each styled item (a face, shell or solid). Over-riding styles win.
    fn colors(&self) -> HashMap<u64, [f32; 4]> {
        let mut base = HashMap::new();
        let mut over = HashMap::new();
        for r in self.all() {
            let target = match &*r.name {
                "STYLED_ITEM" => &mut base,
                "OVER_RIDING_STYLED_ITEM" => &mut over,
                _ => continue,
            };
            let a = args(r);
            let (Some(styles), Some(item)) = (a.get(1), a.get(2).and_then(as_ref)) else {
                continue;
            };
            let mut start = Vec::new();
            refs(styles, &mut start);
            if let Some(c) = self.find_color(&start) {
                target.insert(item, c);
            }
        }
        base.extend(over);
        base
    }

    /// The finishes that colours of the file name, by the colour.
    fn finishes(&self) -> HashMap<[u32; 3], &'static str> {
        let colors = self.all().filter(|r| r.name == "COLOUR_RGB");
        let named = colors.filter_map(|r| {
            let Some(Parameter::String(name)) = args(r).first() else {
                return None;
            };
            let id = crate::refine::finish(name)?.id;
            let v: Vec<f32> = (args(r).iter().skip(1))
                .filter_map(|v| as_f64(v).map(|v| v as f32))
                .collect();
            let [r, g, b, ..] = v[..] else {
                return None;
            };
            Some((bits([r, g, b, 1.0]), id))
        });
        named.collect()
    }

    fn find_color(&self, start: &[u64]) -> Option<[f32; 4]> {
        let mut stack: Vec<u64> = start.to_vec();
        // Styles can share an entity that is none and has no end.
        let mut left = MAX_STYLE;
        let mut seen = HashSet::new();
        let mut color = None;
        let mut transparency = 0.0f32;
        while let Some(id) = stack.pop() {
            if seen.len() >= 64 || left == 0 {
                break;
            }
            if !seen.insert(id) {
                continue;
            }
            let Some(rs) = self.records.get(id) else {
                continue;
            };
            for r in rs {
                let a = args(r);
                match &*r.name {
                    "COLOUR_RGB" if color.is_none() => {
                        let v: Vec<f64> = a.iter().skip(1).filter_map(as_f64).collect();
                        if v.len() >= 3 {
                            color = Some([v[0] as f32, v[1] as f32, v[2] as f32]);
                        }
                    }
                    "DRAUGHTING_PRE_DEFINED_COLOUR" if color.is_none() => {
                        if let Some(Parameter::String(n)) = a.first() {
                            color = predefined(n);
                        }
                    }
                    "SURFACE_STYLE_TRANSPARENT" => {
                        transparency = a.first().and_then(as_f64).unwrap_or(0.0) as f32;
                    }
                    // Curve styles colour edges, not faces.
                    "CURVE_STYLE" => {}
                    _ => {
                        for p in a {
                            some_refs(p, &mut stack, &mut left);
                        }
                    }
                }
            }
        }
        color.map(|[r, g, b]| [r, g, b, 1.0 - transparency.clamp(0.0, 1.0)])
    }

    /// The coordinates of the `DIRECTION` (or `CARTESIAN_POINT`) that `p` names.
    fn direction(&self, p: Option<&Parameter>) -> Option<[f64; 3]> {
        self.records.direction(p)
    }

    /// The coordinates of a `CARTESIAN_POINT` or `DIRECTION` in space.
    fn triple(&self, id: u64) -> Option<[f64; 3]> {
        self.direction(Some(&Parameter::Ref(id)))
    }

    fn axis(&self, id: u64, mm_per_unit: f64) -> Mat4 {
        let Some(r) = self.record(id, "AXIS2_PLACEMENT_3D") else {
            return IDENTITY;
        };
        let a = args(r);
        let o = self
            .direction(a.get(1))
            .filter(|o| o.iter().all(|c| c.is_finite()))
            .unwrap_or([0.0; 3])
            .map(|v| v * mm_per_unit);
        // Degenerate directions fall back to the defaults, as for the geometry (S4-2).
        let z = normalize(
            self.direction(a.get(2))
                .filter(|z| usable_direction(*z))
                .unwrap_or([0.0, 0.0, 1.0]),
        );
        // The standard's default: X, or Y where the axis is X.
        let x0 = self
            .direction(a.get(3))
            .into_iter()
            .chain([[1.0, 0.0, 0.0]])
            .find(|x| usable_reference(z, *x))
            .unwrap_or([0.0, 1.0, 0.0]);
        let d = dot(x0, z);
        let x = normalize([x0[0] - d * z[0], x0[1] - d * z[1], x0[2] - d * z[2]]);
        let y = cross(z, x);
        [
            x[0], x[1], x[2], 0.0, y[0], y[1], y[2], 0.0, z[0], z[1], z[2], 0.0, o[0], o[1], o[2],
            1.0,
        ]
    }

    /// What a `PRODUCT_DEFINITION_SHAPE` is the shape of.
    fn defined_by(&self, shape: u64) -> Option<u64> {
        let r = self.record(shape, "PRODUCT_DEFINITION_SHAPE")?;
        args(r).get(2).and_then(as_ref)
    }

    /// Each representation that is the shape of something, such as a product, with that.
    fn defined_shapes(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        let all = self.all();
        let all = all.filter(|r| r.name == "SHAPE_DEFINITION_REPRESENTATION");
        all.filter_map(|r| {
            let a = args(r);
            Some((as_ref(a.get(1)?)?, self.defined_by(as_ref(a.first()?)?)?))
        })
    }

    /// Match each placement to its parent and child products. STEP writers can
    /// serialize the relationship in either direction, even within one assembly.
    fn parent_first_relationships(&self) -> HashSet<u64> {
        let definition = |shape| self.defined_by(shape);
        let products: HashMap<_, _> = self.defined_shapes().collect();
        self.all()
            .filter_map(|r| {
                if r.name != "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION" {
                    return None;
                }
                let relation = as_ref(args(r).first()?)?;
                let occurrence = definition(as_ref(args(r).get(1)?)?)?;
                let usage = args(self.record(occurrence, "NEXT_ASSEMBLY_USAGE_OCCURRENCE")?);
                let parent = as_ref(usage.get(3)?)?;
                let child = as_ref(usage.get(4)?)?;
                let pair = args(self.record(relation, "REPRESENTATION_RELATIONSHIP")?);
                let first = as_ref(pair.get(2)?)?;
                let second = as_ref(pair.get(3)?)?;
                (parent != child
                    && products.get(&first) == Some(&parent)
                    && products.get(&second) == Some(&child))
                .then_some(relation)
            })
            .collect()
    }

    /// A solid can be listed in both a standalone shape and an instanced
    /// assembly. Only the latter tells us where to place it in the product. `None` when the
    /// assembly is too large or too deep to place all of it.
    fn shell_placements(&self, fallback: f64) -> Option<HashMap<u64, Vec<Instance>>> {
        let mut owners: HashMap<u64, Vec<u64>> = HashMap::new();
        let mut up = Links::new();
        let parent_first = self.parent_first_relationships();
        for (id, rs) in self.records.iter() {
            for r in rs.iter().filter(|r| is_representation(r)) {
                if let Some(items) = args(r).get(1) {
                    let mut ids = Vec::new();
                    refs(items, &mut ids);
                    for item in ids {
                        owners.entry(item).or_default().push(id);
                        if let Some((part, m)) = self.mapped_item(item, id, fallback) {
                            up.entry(part).or_default().push((id, Some(m)));
                        }
                    }
                }
            }
            let Some(rel) = rs.iter().find(|r| {
                matches!(
                    &*r.name,
                    "REPRESENTATION_RELATIONSHIP" | "SHAPE_REPRESENTATION_RELATIONSHIP"
                ) && args(r).len() >= 4
            }) else {
                continue;
            };
            let a = args(rel);
            let (Some(r1), Some(r2)) = (as_ref(&a[2]), as_ref(&a[3])) else {
                continue;
            };
            let with_t = rs
                .iter()
                .find(|r| r.name == "REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION");
            if let Some(t) = with_t.and_then(|r| args(r).first().and_then(as_ref)) {
                let m = self.defined_transform(t, [r1, r2], fallback);
                if parent_first.contains(&id) {
                    up.entry(r2)
                        .or_default()
                        .push((r1, Some(rigid_inverse(&m))));
                } else {
                    up.entry(r1).or_default().push((r2, Some(m)));
                }
            } else {
                // Plain product shape and B-rep links share one coordinate frame.
                up.entry(r1).or_default().push((r2, None));
                up.entry(r2).or_default().push((r1, None));
            }
        }
        // A product can have a shape for each of its bodies, of which a placement names one only. All are in the
        // frame of the product.
        let mut first_of: HashMap<u64, u64> = HashMap::new();
        for (shape, product) in self.defined_shapes() {
            let first = *first_of.entry(product).or_insert(shape);
            if first != shape {
                up.entry(first).or_default().push((shape, None));
                up.entry(shape).or_default().push((first, None));
            }
        }

        let mut out = HashMap::new();
        let mut ascent = Ascent {
            up: &up,
            budget: WALK_BUDGET,
            turns: 100 * WALK_BUDGET,
            expanded: HashSet::new(),
            incomplete: false,
        };
        for (&shell, &solid) in &self.solid_of_shell {
            let mut found = Found::default();
            let mut standalone = None;
            for &rep in [solid, shell]
                .iter()
                .filter_map(|item| owners.get(item))
                .flatten()
            {
                let scale = self.representation_scale(rep);
                standalone = standalone.or(scale);
                let local = Instance::new(scale.unwrap_or(fallback));
                ascent.expanded.clear();
                walk_up(rep, local, false, &mut ascent, &mut vec![rep], &mut found);
                if ascent.incomplete {
                    return None;
                }
            }
            if found.instances.is_empty() {
                let scale = standalone.unwrap_or(fallback);
                found.instances.push(Instance::new(scale));
            }
            out.insert(shell, found.instances);
        }
        Some(out)
    }

    /// The placement that an `ITEM_DEFINED_TRANSFORMATION` gives the first of two related
    /// representations in the second.
    fn defined_transform(&self, id: u64, [r1, r2]: [u64; 2], fallback: f64) -> Mat4 {
        let Some(given) = self.record(id, "ITEM_DEFINED_TRANSFORMATION") else {
            return IDENTITY;
        };
        let a = args(given);
        // The source and destination origins can use different units.
        let axis = |i, rep| {
            a.get(i).and_then(as_ref).map_or(IDENTITY, |id| {
                self.axis(id, self.representation_scale(rep).unwrap_or(fallback))
            })
        };
        mul(&axis(3, r2), &rigid_inverse(&axis(2, r1)))
    }

    /// The representation a `MAPPED_ITEM` in the items of representation `whole` places there,
    /// and its placement. A target other than an `AXIS2_PLACEMENT_3D` is not read.
    fn mapped_item(&self, item: u64, whole: u64, fallback: f64) -> Option<(u64, Mat4)> {
        let a = args(self.record(item, "MAPPED_ITEM")?);
        let (map, target) = (as_ref(a.get(1)?)?, as_ref(a.get(2)?)?);
        let map = args(self.record(map, "REPRESENTATION_MAP")?);
        let (origin, part) = (as_ref(map.first()?)?, as_ref(map.get(1)?)?);
        for frame in [origin, target] {
            self.record(frame, "AXIS2_PLACEMENT_3D")?;
        }
        // Each side has its own units, as for an `ITEM_DEFINED_TRANSFORMATION`.
        let scale = |rep| self.representation_scale(rep).unwrap_or(fallback);
        let from = rigid_inverse(&self.axis(origin, scale(part)));
        Some((part, mul(&self.axis(target, scale(whole)), &from)))
    }
}

/// Longest chain of length units defined by others, against cycles.
const MAX_UNIT_CHAIN: usize = 4;

fn is_representation(r: &Record) -> bool {
    r.name.ends_with("SHAPE_REPRESENTATION")
        || matches!(
            &*r.name,
            "REPRESENTATION" | "TESSELLATED_SHAPE_REPRESENTATION_WITH_ACCURACY_PARAMETERS"
        )
}

#[derive(Clone, Copy)]
struct Instance {
    mm_per_unit: f64,
    matrix: Mat4,
}

impl Instance {
    fn new(scale: f64) -> Self {
        Self {
            mm_per_unit: scale,
            matrix: crate::math::scale(scale, scale, scale),
        }
    }
}

// A real assembly placement at the origin still counts as an instance.
// A plain representation link alone does not.
type Links = HashMap<u64, Vec<(u64, Option<Mat4>)>>;

/// Steps of [`walk_up`] one file may take: each step is one placement link, so this is far
/// beyond any real assembly, and it bounds a link graph built to multiply paths.
const WALK_BUDGET: usize = 200_000;

/// Deepest nesting of an assembly, its plain links counted.
const MAX_ASSEMBLY_DEPTH: usize = 32;

/// The placements of one shell, each once.
#[derive(Default)]
struct Found {
    instances: Vec<Instance>,
    keys: HashSet<[i64; 16]>,
}

/// The state of the placement walk of one file.
struct Ascent<'a> {
    up: &'a Links,
    /// Steps left for the whole file.
    budget: usize,
    /// Links back to where the walk comes from that may still be passed over.
    turns: usize,
    /// The (representation, placed, matrix) states already expanded from the current start:
    /// reaching one again by another path finds the same placements.
    expanded: HashSet<(u64, bool, [i64; 16])>,
    /// Set when a limit ended the walk before all placements were found.
    incomplete: bool,
}

/// A matrix rounded to the 1e-9 that tells placements apart.
fn matrix_key(m: &Mat4) -> [i64; 16] {
    // `as` saturates, and maps NaN to 0.
    m.map(|v| (v * 1e9).round() as i64)
}

fn walk_up(
    rep: u64,
    acc: Instance,
    placed: bool,
    ascent: &mut Ascent<'_>,
    path: &mut Vec<u64>,
    found: &mut Found,
) {
    if path.len() > MAX_ASSEMBLY_DEPTH || ascent.budget == 0 {
        ascent.incomplete = true;
    }
    if ascent.incomplete {
        return;
    }
    ascent.budget -= 1;
    if !ascent
        .expanded
        .insert((rep, placed, matrix_key(&acc.matrix)))
    {
        return;
    }
    let up = ascent.up;
    let mut leaf = true;
    for &(parent, relation) in up.get(&rep).into_iter().flatten() {
        if path.contains(&parent) {
            // Most links go both ways. They are no steps, but there can be as many of them at each step.
            ascent.turns = ascent.turns.saturating_sub(1);
            if ascent.turns == 0 {
                ascent.incomplete = true;
                return;
            }
            continue;
        }
        leaf = false;
        let matrix = relation.map_or(acc.matrix, |m| mul(&m, &acc.matrix));
        path.push(parent);
        walk_up(
            parent,
            Instance { matrix, ..acc },
            placed || relation.is_some(),
            ascent,
            path,
            found,
        );
        path.pop();
    }
    if leaf && placed && found.keys.insert(matrix_key(&acc.matrix)) {
        found.instances.push(acc);
    }
}

fn predefined(name: &str) -> Option<[f32; 3]> {
    Some(match name.to_ascii_lowercase().as_str() {
        "red" => [1.0, 0.0, 0.0],
        "green" => [0.0, 1.0, 0.0],
        "blue" => [0.0, 0.0, 1.0],
        "yellow" => [1.0, 1.0, 0.0],
        "magenta" => [1.0, 0.0, 1.0],
        "cyan" => [0.0, 1.0, 1.0],
        "black" => [0.0, 0.0, 0.0],
        "white" => [1.0, 1.0, 1.0],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASSEMBLY: &str = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION((''),'2;1');
FILE_NAME('a','',(''),(''),'','','');
FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));
ENDSEC;
DATA;
#1 = CARTESIAN_POINT('',(0.,0.,0.));
#2 = DIRECTION('',(0.,0.,1.));
#3 = DIRECTION('',(1.,0.,0.));
#4 = AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5 = CARTESIAN_POINT('',(10.,0.,0.));
#6 = AXIS2_PLACEMENT_3D('',#5,#2,#3);
#7 = CARTESIAN_POINT('',(0.,5.,0.));
#8 = DIRECTION('',(0.,1.,0.));
#9 = AXIS2_PLACEMENT_3D('',#7,#2,#8);
#10 = CLOSED_SHELL('',(#98));
#11 = MANIFOLD_SOLID_BREP('',#10);
#12 = ADVANCED_BREP_SHAPE_REPRESENTATION('',(#11,#4),#99);
#13 = SHAPE_REPRESENTATION('',(#4),#99);
#14 = SHAPE_REPRESENTATION_RELATIONSHIP('','',#13,#12);
#15 = SHAPE_REPRESENTATION('',(#4,#6,#9),#99);
#16 = ITEM_DEFINED_TRANSFORMATION('','',#4,#6);
#17 = ( REPRESENTATION_RELATIONSHIP('','',#13,#15) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#16) SHAPE_REPRESENTATION_RELATIONSHIP() );
#18 = ITEM_DEFINED_TRANSFORMATION('','',#4,#9);
#19 = ( REPRESENTATION_RELATIONSHIP('','',#13,#15) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#18) SHAPE_REPRESENTATION_RELATIONSHIP() );
#20 = COLOUR_RGB('',0.2,0.4,0.6);
#21 = FILL_AREA_STYLE_COLOUR('',#20);
#22 = FILL_AREA_STYLE('',(#21));
#23 = SURFACE_STYLE_FILL_AREA(#22);
#24 = SURFACE_SIDE_STYLE('',(#23));
#25 = SURFACE_STYLE_USAGE(.BOTH.,#24);
#26 = PRESENTATION_STYLE_ASSIGNMENT((#25));
#27 = STYLED_ITEM('color',(#26),#11);
#30 = ( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) );
ENDSEC;
END-ISO-10303-21;
";

    fn index_of(text: &str) -> Vec<EntityInstance<'static>> {
        let read = exchange::read(text).unwrap();
        read.into_iter().map(EntityInstance::into_owned).collect()
    }

    fn part(extra: &str) -> Vec<EntityInstance<'static>> {
        let (header, _) = ASSEMBLY.split_once("#12 =").unwrap();
        index_of(&format!("{header}{extra}\nENDSEC;\nEND-ISO-10303-21;"))
    }

    #[test]
    fn unassigned_metre_definition_cannot_enlarge_a_millimetre_part() {
        for unused in [12, 70] {
            let entities = part(&format!("
#{unused} = (LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT($,.METRE.));
#30 = (LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));
#31 = (NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.));
#40 = (GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#31,#30)) REPRESENTATION_CONTEXT('','3D'));
#50 = ADVANCED_BREP_SHAPE_REPRESENTATION('',(#4,#11),#40);"));
            let index = Index::new(&entities);
            let fallback = index.length_scale();
            assert!((fallback - 1.0).abs() < 1e-12);
            let poses = index.shell_placements(fallback).unwrap();
            assert_eq!(poses[&10].len(), 1);
            let pose = poses[&10][0];
            assert!((pose.mm_per_unit - 1.0).abs() < 1e-12);
            assert_eq!(apply(&pose.matrix, [15.0, 3.0, 2.0]), [15.0, 3.0, 2.0]);
        }
    }

    #[test]
    fn a_standalone_copy_does_not_replace_or_duplicate_the_assembly_rotation() {
        for bare in [12, 70] {
            let entities = part(&format!("
#{bare} = SHAPE_REPRESENTATION('',(#11),#99);
#20 = ADVANCED_BREP_SHAPE_REPRESENTATION('',(#4,#11),#99);
#21 = DIRECTION('',(0.,-1.,0.));
#22 = AXIS2_PLACEMENT_3D('',#1,#21,#3);
#23 = SHAPE_REPRESENTATION('',(#22),#99);
#24 = ITEM_DEFINED_TRANSFORMATION('','',#4,#22);
#25 = (REPRESENTATION_RELATIONSHIP('','',#20,#23) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#24) SHAPE_REPRESENTATION_RELATIONSHIP());"));
            let index = Index::new(&entities);
            let poses = index.shell_placements(index.length_scale()).unwrap();
            assert_eq!(poses[&10].len(), 1);
            // The assembly brings the package's local Y axis upright.
            let m = &poses[&10][0].matrix;
            assert_eq!(apply(m, [0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]);
            assert_eq!(apply(m, [0.0, 0.0, 1.0]), [0.0, -1.0, 0.0]);
        }
    }

    #[test]
    fn part_coordinates_and_assembly_origins_use_their_own_units() {
        let entities = part("
#20 = (LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));
#21 = (LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.CENTI.,.METRE.));
#22 = (GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#20)) REPRESENTATION_CONTEXT('','3D'));
#23 = (GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#21)) REPRESENTATION_CONTEXT('','3D'));
#24 = ADVANCED_BREP_SHAPE_REPRESENTATION('',(#6,#11),#23);
#25 = SHAPE_REPRESENTATION('',(#6),#22);
#26 = ITEM_DEFINED_TRANSFORMATION('','',#6,#6);
#27 = (REPRESENTATION_RELATIONSHIP('','',#24,#25) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#26) SHAPE_REPRESENTATION_RELATIONSHIP());");
        let index = Index::new(&entities);
        let poses = index.shell_placements(index.length_scale()).unwrap();
        let pose = &poses[&10][0];
        assert!((pose.mm_per_unit - 10.0).abs() < 1e-12);
        // A vertex one centimetre from the child origin placed at 10 mm.
        assert_eq!(apply(&pose.matrix, [11.0, 0.0, 0.0]), [20.0, 0.0, 0.0]);
    }

    #[test]
    fn places_assembly_instances() {
        let entities = index_of(ASSEMBLY);
        let index = Index::new(&entities);
        assert!((index.length_scale() - 1.0).abs() < 1e-12);
        let placements = index.shell_placements(index.length_scale()).unwrap();
        let mut at: Vec<[f64; 3]> = placements[&10]
            .iter()
            .map(|pose| apply(&pose.matrix, [1.0, 0.0, 0.0]))
            .collect();
        at.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(at.len(), 2, "{at:?}");
        // Second instance is turned a quarter turn (X axis along +Y) and moved to (0, 5).
        assert!((at[0][0]).abs() < 1e-9 && (at[0][1] - 6.0).abs() < 1e-9);
        assert!((at[1][0] - 11.0).abs() < 1e-9 && at[1][1].abs() < 1e-9);
    }

    #[test]
    fn both_placement_orders_use_child_to_parent_coordinates() {
        // First occurrence uses a child-first translation. The second supplies
        // a parent-first rotation and translation for the same child solid.
        let entities = part("
#12 = ADVANCED_BREP_SHAPE_REPRESENTATION('',(#11,#4),#99);
#13 = SHAPE_REPRESENTATION('',(#4),#99);
#14 = SHAPE_REPRESENTATION_RELATIONSHIP('','',#13,#12);
#15 = SHAPE_REPRESENTATION('',(#4,#6,#9),#99);
#16 = ITEM_DEFINED_TRANSFORMATION('','',#4,#6);
#17 = ( REPRESENTATION_RELATIONSHIP('','',#13,#15) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#16) SHAPE_REPRESENTATION_RELATIONSHIP() );
#18 = ITEM_DEFINED_TRANSFORMATION('','',#9,#4);
#19 = ( REPRESENTATION_RELATIONSHIP('','',#15,#13) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#18) SHAPE_REPRESENTATION_RELATIONSHIP() );
#31 = PRODUCT_DEFINITION_SHAPE('','',#61);
#32 = PRODUCT_DEFINITION_SHAPE('','',#62);
#33 = SHAPE_DEFINITION_REPRESENTATION(#31,#15);
#34 = SHAPE_DEFINITION_REPRESENTATION(#32,#13);
#35 = NEXT_ASSEMBLY_USAGE_OCCURRENCE('A','A','',#61,#62,'');
#36 = NEXT_ASSEMBLY_USAGE_OCCURRENCE('B','B','',#61,#62,'');
#37 = PRODUCT_DEFINITION_SHAPE('','',#35);
#38 = PRODUCT_DEFINITION_SHAPE('','',#36);
#39 = CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#17,#37);
#40 = CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#19,#38);");
        let placements = Index::new(&entities).shell_placements(1.0).unwrap();
        let actual = placements[&10]
            .iter()
            .map(|pose| apply(&pose.matrix, [1.0, 0.0, 0.0]))
            .collect::<Vec<_>>();
        assert_eq!(actual, [[11.0, 0.0, 0.0], [0.0, 6.0, 0.0]]);
    }

    #[test]
    fn normalizing_a_short_closed_sweep_preserves_the_surface_and_seam() {
        use truck_geometry::prelude::{BSplineSurface, KnotVec, NurbsSurface};
        let knots = (
            KnotVec::bezier_knot(3),
            KnotVec::from(vec![0., 0., 0.0004, 0.0004]),
        );
        let rail = |x, y, w| vec![Vector4::new(x, y, 0., w), Vector4::new(x, y, w, w)];
        let patch = BSplineSurface::new(
            knots,
            vec![
                rail(1., 0., 1.),
                rail(0., 2., 0.8),
                rail(0., -2., 0.8),
                rail(1., 0., 1.),
            ],
        );
        let mut surface = StepSurface::NurbsSurface(Box::new(NurbsSurface::new(patch)));
        let before = surface.subs(0.25, 0.0002);
        normalize_spline_domain(&mut surface);
        assert_eq!(surface.try_range_tuple(), (Some((0., 1.)), Some((0., 1.))));
        assert_near!(surface.subs(0.25, 0.5), before);
        assert_near!(surface.subs(0., 0.8), surface.subs(1., 0.8));
    }

    #[test]
    fn surface_edges_use_their_spatial_curve_when_available() {
        let mut entities = part(
            "
#20=SURFACE_CURVE('',#21,(#22,#23),.PCURVE_S1.);
#24=SEAM_CURVE('',#25,(#26,#27),.PCURVE_S2.);
#28=SURFACE_CURVE('',$,(#29,#30),.PCURVE_S1.);",
        );
        assert!(repair::simplify_curves(&mut entities).is_empty());
        let index = Index::new(&entities);
        for (id, kind, expected) in [
            (20, "SURFACE_CURVE", "CURVE_3D"),
            (24, "SEAM_CURVE", "CURVE_3D"),
            (28, "SURFACE_CURVE", "PCURVE_S1"),
        ] {
            let entity = index.record(id, kind).unwrap();
            assert!(matches!(&args(entity)[3],Parameter::Enumeration(name) if name == expected));
        }
    }

    #[test]
    fn a_cone_uses_the_assigned_plane_angle_unit() {
        for (unit, expected) in [(20, std::f64::consts::FRAC_PI_4), (21, 45.0)] {
            let mut entities = part(&format!("
#20=(CONVERSION_BASED_UNIT('DEGREE',#40) NAMED_UNIT(*) PLANE_ANGLE_UNIT());
#21=(NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.));
#22=(GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#{unit})) REPRESENTATION_CONTEXT('','3D'));
#23=CONICAL_SURFACE('',#4,1.,45.);"));
            repair::normalize_cone_angles(&mut entities);
            let index = Index::new(&entities);
            let angle = as_f64(&args(index.record(23, "CONICAL_SURFACE").unwrap())[3]).unwrap();
            assert!((angle - expected).abs() < 1e-12);
        }
    }

    #[test]
    fn surface_model_shells_follow_their_assembly_placement() {
        // An IPC-wizard pin-1 disc: an open shell in a surface model whose representation
        // is placed at (-2, -2.5, 0.001) in the part (S3-3).
        let entities = part("
#12 = OPEN_SHELL('',(#98));
#13 = SHELL_BASED_SURFACE_MODEL('',(#12));
#14 = COLOUR_RGB('',1.,1.,1.);
#15 = FILL_AREA_STYLE_COLOUR('',#14);
#16 = FILL_AREA_STYLE('',(#15));
#17 = SURFACE_STYLE_FILL_AREA(#16);
#18 = SURFACE_SIDE_STYLE('',(#17));
#19 = SURFACE_STYLE_USAGE(.BOTH.,#18);
#20 = PRESENTATION_STYLE_ASSIGNMENT((#19));
#21 = STYLED_ITEM('',(#20),#13);
#22 = MANIFOLD_SURFACE_SHAPE_REPRESENTATION('',(#4,#13),#99);
#23 = CARTESIAN_POINT('',(-2.,-2.5,0.001));
#24 = AXIS2_PLACEMENT_3D('',#23,#2,#3);
#25 = SHAPE_REPRESENTATION('',(#4,#24),#99);
#26 = ITEM_DEFINED_TRANSFORMATION('','',#4,#24);
#27 = (REPRESENTATION_RELATIONSHIP('','',#22,#25) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#26) SHAPE_REPRESENTATION_RELATIONSHIP());");
        let index = Index::new(&entities);
        assert_eq!(index.solid_of_shell[&12], 13);
        let poses = index.shell_placements(1.0).unwrap();
        assert_eq!(poses[&12].len(), 1);
        let at = apply(&poses[&12][0].matrix, [0.42, 4.08, 1.75]);
        assert!(
            (at[0] + 1.58).abs() < 1e-9 && (at[1] - 1.58).abs() < 1e-9,
            "{at:?}"
        );
        assert!((at[2] - 1.751).abs() < 1e-9);
        assert!((index.colors()[&13][0] - 1.0).abs() < 1e-6);
    }

    /// S6-5: links that repeat between the same representations multiply the paths up an
    /// assembly (4^31 here); each state is expanded once and the whole walk has a budget.
    #[test]
    fn repeated_assembly_links_do_not_multiply_the_work() {
        use std::fmt::Write as _;
        let mut extra = String::from(
            "#12 = ADVANCED_BREP_SHAPE_REPRESENTATION('',(#11,#4),#99);\n\
             #13 = ITEM_DEFINED_TRANSFORMATION('','',#4,#4);\n",
        );
        let mut id = 100;
        let mut child = 12;
        for _ in 0..31 {
            let parent = id;
            id += 1;
            writeln!(extra, "#{parent} = SHAPE_REPRESENTATION('',(#4),#99);").unwrap();
            for _ in 0..4 {
                writeln!(
                    extra,
                    "#{id} = ( REPRESENTATION_RELATIONSHIP('','',#{child},#{parent}) \
                     REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#13) \
                     SHAPE_REPRESENTATION_RELATIONSHIP() );"
                )
                .unwrap();
                id += 1;
            }
            child = parent;
        }
        let entities = part(&extra);
        let index = Index::new(&entities);
        let start = std::time::Instant::now();
        let poses = index.shell_placements(1.0).unwrap();
        assert!(start.elapsed().as_secs_f64() < 1.0, "{:?}", start.elapsed());
        assert_eq!(poses[&10].len(), 1);
        assert_eq!(
            apply(&poses[&10][0].matrix, [1.0, 2.0, 3.0]),
            [1.0, 2.0, 3.0]
        );
    }

    #[test]
    fn reads_solid_colour() {
        let entities = index_of(ASSEMBLY);
        let index = Index::new(&entities);
        let c = index.colors()[&11];
        assert!(
            (c[0] - 0.2).abs() < 1e-6 && (c[2] - 0.6).abs() < 1e-6 && (c[3] - 1.0).abs() < 1e-6
        );
        assert_eq!(index.solid_of_shell[&10], 11);
    }
}
