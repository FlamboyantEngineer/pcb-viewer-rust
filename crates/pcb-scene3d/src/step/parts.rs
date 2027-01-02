//! The parts of a STEP model, to tell a connector's pins from its housing and to colour them.
//!
//! Many manufacturers join everything into one solid without colours. Its features still show
//! where one thing stands on another: a pin comes out of the middle of a flat face, whose trim
//! has an inner loop around it. Cutting the solid at such loops gives the pins; what goes into
//! the face instead, a pocket or a hole, stays with it. A pin that leaves over a slot or a step
//! has no such loop, but it is slender and meets the rest in inside corners only.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::ops::Range;

use ecad_model::sets::Sets;
use truck_meshalgo::prelude::PolygonMesh;
use truck_meshalgo::prelude::*;

use super::text::Draft;
use super::{
    FaceMesh, Index, Parameter, Record, TOLERANCE_MM, add_polygon, all_refs, args, as_ref, refs,
};
use super::{Records, decode, encode, exchange, is_representation, mesh_shells, text_of};
use crate::archive::unpacked;
use crate::loaders::ModelError;
use crate::loaders::packed::parts as packed;
use crate::math::{dot, length, normalize};
use crate::mesh::Mesh;

/// A part of a STEP model: a solid, or a feature standing on one of its faces.
#[derive(Debug, Clone, PartialEq)]
pub struct StepPart {
    /// `1`, `2`, … for the solids, in file order (a void belongs to its solid), and `1.1`, `1.2`, …
    /// for the features that stand on solid 1. The same file always gives the same ids.
    pub id: String,
    /// The solid's name in the file, or its product's; may be empty.
    pub name: String,
    /// sRGB colour of most of its surface; `None` when the file gives none.
    pub color: Option<[f32; 4]>,
    /// Its surface in millimetres, every instance of it.
    pub mesh: Mesh,
    /// Its `ADVANCED_FACE`s, or the entities with its triangles.
    pub(crate) faces: Vec<u64>,
}

impl StepPart {
    /// Writes the parts of a file, or why there are none, in a binary form that [`Self::read_answer`]
    /// reads: the answer of a process that reads STEP files for another one
    /// ([`set_reader`](super::set_reader)).
    ///
    /// # Errors
    ///
    /// When `w` fails, or a list has more than `u32::MAX` entries.
    pub fn write_answer(
        answer: &Result<Vec<Self>, ModelError>,
        w: &mut impl Write,
    ) -> io::Result<()> {
        packed::write_answer(answer, w)
    }

    /// Reads what [`Self::write_answer`] wrote, from at most `limit` bytes, with the checks of
    /// [`LoadedModel::read_from`](crate::loaders::LoadedModel::read_from).
    ///
    /// # Errors
    ///
    /// As there. The refusal of a file is no error of this kind.
    pub fn read_answer(r: impl Read, limit: u64) -> io::Result<Result<Vec<Self>, ModelError>> {
        packed::read_answer(r, limit)
    }
}

/// Lists the parts of a STEP file, or of a compressed one. The reader of
/// [`set_reader`](super::set_reader) does it when there is one.
///
/// # Errors
///
/// Why the file cannot be read.
pub fn parts(bytes: &[u8]) -> Result<Vec<StepPart>, ModelError> {
    match super::READER.get() {
        Some(reader) => (reader.parts)(&unpacked(bytes)?),
        None => list(bytes),
    }
}

/// [`parts`], read here in any case.
pub(super) fn list(bytes: &[u8]) -> Result<Vec<StepPart>, ModelError> {
    let mut out: Vec<StepPart> = Vec::new();
    let mut solids = 0;
    // The place of each solid's body in `out`, and the walls of the voids in it.
    let mut bodies: HashMap<u64, usize> = HashMap::new();
    let mut voids: Vec<(u64, Mesh, Vec<u64>)> = Vec::new();
    let bytes = unpacked(bytes)?;
    let text = decode(&bytes);
    let records = Records::read(&text)?;
    mesh_shells(&records, TOLERANCE_MM, |index, shell| {
        if shell.faces.is_empty() {
            return Ok(());
        }
        let solid = index.solid_of_shell.get(&shell.id).copied();
        if let Some(solid) = solid
            && index.void_shells.contains(&shell.id)
        {
            let mut mesh = Mesh::new(String::new(), 0);
            for face in &shell.faces {
                for pose in shell.instances {
                    add_polygon(&mut mesh, face.mesh, face.orientation, &pose.matrix);
                }
            }
            let faces = shell.faces.iter().map(|f| f.id).collect();
            voids.push((solid, mesh, faces));
            return Ok(());
        }
        solids += 1;
        bodies.insert(solid.unwrap_or(shell.id), out.len());
        let name = index.name_of_shell(shell.id)?;
        for (k, group) in features(index, &shell.faces).iter().enumerate() {
            index.count_name(name.len())?;
            let mut mesh = Mesh::new(String::new(), 0);
            let mut areas: BTreeMap<Option<[u32; 4]>, f64> = BTreeMap::new();
            for &i in group {
                let face = &shell.faces[i];
                for pose in shell.instances {
                    add_polygon(&mut mesh, face.mesh, face.orientation, &pose.matrix);
                }
                *areas
                    .entry(face.color.map(|c| c.map(f32::to_bits)))
                    .or_default() += area(face.mesh);
            }
            let color = (areas.iter()).max_by(|a, b| a.1.total_cmp(b.1));
            out.push(StepPart {
                id: part_id(solids, k),
                name: name.clone(),
                color: color.and_then(|(c, _)| *c).map(|c| c.map(f32::from_bits)),
                mesh,
                faces: group.iter().map(|&i| shell.faces[i].id).collect(),
            });
        }
        Ok(())
    })?;
    for (solid, wall, faces) in voids {
        // Without its outer shell a solid has no body, and nothing to see of the void.
        let Some(body) = bodies.get(&solid).and_then(|&at| out.get_mut(at)) else {
            continue;
        };
        let mesh = &mut body.mesh;
        let first = mesh.positions.len() as u32;
        mesh.positions.extend(wall.positions);
        mesh.normals.extend(wall.normals);
        mesh.indices.extend(wall.indices.iter().map(|i| first + i));
        body.faces.extend(faces);
    }
    if out.is_empty() {
        return Err(ModelError::Empty);
    }
    Ok(out)
}

/// The [`StepPart::id`] of group `k` of a solid, whose body is the first group.
pub(crate) fn part_id(solid: usize, k: usize) -> String {
    if k == 0 {
        solid.to_string()
    } else {
        format!("{solid}.{k}")
    }
}

/// Why [`recolor`] gives no file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RecolorError {
    /// The file cannot be read.
    Model(ModelError),
    /// Two entities of the file have the same number, so that no other text can name one of them.
    SameNumber,
    /// The file has no representation of a shape in space that a colour could belong to.
    NoShape,
    /// The part with this id has no faces.
    NoFaces(String),
    /// The colour for the part with this id has a number that is not finite.
    NotFinite(String),
}

impl std::fmt::Display for RecolorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Model(why) => write!(f, "{why}"),
            Self::SameNumber => f.write_str("two entities of the file have the same number"),
            Self::NoShape => f.write_str("the file has no shape that a colour could belong to"),
            Self::NoFaces(part) => write!(f, "part {part} has no faces to colour"),
            Self::NotFinite(part) => {
                write!(
                    f,
                    "the colour of part {part} has a number that is not finite"
                )
            }
        }
    }
}

impl std::error::Error for RecolorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Model(why) => Some(why),
            Self::SameNumber | Self::NoShape | Self::NoFaces(_) | Self::NotFinite(_) => None,
        }
    }
}

impl From<ModelError> for RecolorError {
    fn from(why: ModelError) -> Self {
        Self::Model(why)
    }
}

/// Writes sRGB colours for parts of a STEP file (from [`parts`]) into it, and leaves everything
/// else in it as it was, byte for byte. A compressed file comes back unpacked. Colours are clamped
/// to 0..=1.
///
/// # Errors
///
/// Why the colours cannot be written. None of them is then.
pub fn recolor(bytes: &[u8], colors: &[(&StepPart, [f32; 4])]) -> Result<Vec<u8>, RecolorError> {
    for (part, color) in colors {
        if part.faces.is_empty() {
            return Err(RecolorError::NoFaces(part.id.clone()));
        }
        if !color.iter().all(|v| v.is_finite()) {
            return Err(RecolorError::NotFinite(part.id.clone()));
        }
    }
    // A STEP real has a decimal point and no lower case exponent.
    let colors: Vec<(&[u64], String, f32)> = (colors.iter())
        .map(|(part, color)| {
            let [r, g, b, a] = color.map(|v| v.clamp(0.0, 1.0));
            let rgb = format!("COLOUR_RGB('',{r:.9},{g:.9},{b:.9})");
            (&part.faces[..], rgb, a)
        })
        .collect();
    let bytes = unpacked(bytes)?;
    let (text, is_latin) = text_of(&bytes);
    Ok(encode(&paint(&text, &colors)?, is_latin))
}

/// Gives faces a colour, written as a `COLOUR_RGB` and its opacity.
pub(super) fn paint(text: &str, colors: &[(&[u64], String, f32)]) -> Result<String, RecolorError> {
    let entities = exchange::read(text)?;
    let index = Index::new(&entities);
    let mut draft = Draft::new(text).ok_or(RecolorError::SameNumber)?;
    let context = index.records.ids().find_map(|id| {
        let r = index.records.of(id).iter().find(|r| is_representation(r))?;
        let context = as_ref(args(r).get(2)?)?;
        index
            .record(context, "GEOMETRIC_REPRESENTATION_CONTEXT")
            .is_some_and(|c| matches!(args(c).first(), Some(Parameter::Integer(3))))
            .then_some(context)
    });
    let context = context.ok_or(RecolorError::NoShape)?;
    // Items that carry a style already get the new one in place, as others may refer to them.
    let mut styled: HashMap<u64, Vec<u64>> = HashMap::new();
    for (id, records) in index.records.iter() {
        for r in records {
            if matches!(&*r.name, "STYLED_ITEM" | "OVER_RIDING_STYLED_ITEM")
                && let Some(item) = args(r).get(2).and_then(as_ref)
            {
                styled.entry(item).or_default().push(id);
            }
        }
    }
    let mut items = Vec::new();
    for (faces, color, a) in colors {
        let rgb = draft.add(color);
        let fill = draft.add(&format!("FILL_AREA_STYLE_COLOUR('',#{rgb})"));
        let fill = draft.add(&format!("FILL_AREA_STYLE('',(#{fill}))"));
        let fill = draft.add(&format!("SURFACE_STYLE_FILL_AREA(#{fill})"));
        let mut side = format!("#{fill}");
        if *a < 1.0 {
            let clear = draft.add(&format!("SURFACE_STYLE_TRANSPARENT({:.9})", 1.0 - a));
            let shade = draft.add(&format!(
                "SURFACE_STYLE_RENDERING_WITH_PROPERTIES(.NORMAL_SHADING.,#{rgb},(#{clear}))"
            ));
            let _ = write!(side, ",#{shade}");
        }
        let side = draft.add(&format!("SURFACE_SIDE_STYLE('',({side}))"));
        let usage = draft.add(&format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
        let style = draft.add(&format!("PRESENTATION_STYLE_ASSIGNMENT((#{usage}))"));
        for face in *faces {
            let entity = format!("STYLED_ITEM('',(#{style}),#{face})");
            match styled.get(face) {
                Some(ids) => {
                    for id in ids {
                        draft.set(*id, format!("#{id}={entity};"));
                    }
                }
                None => items.push(format!("#{}", draft.add(&entity))),
            }
        }
    }
    if !items.is_empty() {
        // Lines of a STEP file are kept short.
        let list = items.chunks(10).map(|c| c.join(",")).collect::<Vec<_>>();
        draft.add(&format!(
            "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({}),#{context})",
            list.join(",\n")
        ));
    }
    Ok(draft.finish())
}

/// Groups the faces of a shell into its body, first, and the features that stand on it.
pub(super) fn features(index: &Index, faces: &[FaceMesh]) -> Vec<Vec<usize>> {
    // Faces of triangles name no edges that they share.
    if faces.iter().all(|f| index.face(f.id).is_none()) {
        return vec![(0..faces.len()).collect()];
    }
    // The edges of each face; those of a flat face's inner loops apart.
    let mut around: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut inside: Vec<(usize, Vec<u64>)> = Vec::new();
    for (i, face) in faces.iter().enumerate() {
        let surface = index.face(face.id).and_then(|f| as_ref(args(f).get(2)?));
        let is_flat = surface.is_some_and(|s| index.record(s, "PLANE").is_some());
        let loops = index.loops(face.id).unwrap_or_default();
        // Some writers name no outer loop; then none can be said to be an inner one.
        let is_named = loops.iter().any(|l| l.is_outer);
        for outline in loops {
            let edges: Vec<u64> = outline.edges.iter().map(|e| e.edge).collect();
            for &e in &edges {
                around.entry(e).or_default().push(i);
            }
            if is_flat && is_named && !outline.is_outer {
                inside.push((i, edges));
            }
        }
    }
    let cut: HashSet<u64> = inside.iter().flat_map(|(_, e)| e.iter().copied()).collect();
    let mut group = Sets::new(faces.len());
    for (_, sharing) in around.iter().filter(|(e, _)| !cut.contains(e)) {
        for pair in sharing.windows(2) {
            group.join(pair[0], pair[1]);
        }
    }
    // Put back what goes into the face, or lies flush with it.
    let mut stands = Vec::new();
    for (face, edges) in &inside {
        let Some(other) = (edges.iter().flat_map(|e| &around[e])).find(|f| *f != face) else {
            continue;
        };
        if group.find(*face) != group.find(*other) {
            stands.push((*face, *other));
        }
    }
    let things = members(&mut group, faces.len());
    let raised: Vec<bool> = stands
        .iter()
        .map(|&(face, other)| {
            let feature = things[&group.find(other)].iter();
            rises(&faces[face], feature.map(|&i| faces[i].mesh))
        })
        .collect();
    for (&(face, other), raised) in stands.iter().zip(raised) {
        if !raised {
            group.join(face, other);
        }
    }
    let areas: Vec<f64> = faces.iter().map(|f| area(f.mesh)).collect();
    let mut groups = slender(faces, &areas, &around, &mut group);
    groups.sort_by_key(|g| g[0]);
    let size = |g: &Vec<usize>| g.iter().map(|&i| areas[i]).sum::<f64>();
    let sizes: Vec<f64> = groups.iter().map(size).collect();
    let body = (0..groups.len()).max_by(|&a, &b| sizes[a].total_cmp(&sizes[b]));
    if let Some(body) = body {
        let body = groups.remove(body);
        groups.insert(0, body);
    }
    groups
}

/// The members of each group of `0..count`, by the one that stands for it, which is its first.
fn members(group: &mut Sets, count: usize) -> BTreeMap<usize, Vec<usize>> {
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..count {
        groups.entry(group.find(i)).or_default().push(i);
    }
    groups
}

/// Pairs of faces that meet in an inside corner, and the ends of the edges between them.
type Corners = HashMap<(usize, usize), Vec<Point3>>;

/// An edge of a triangle as one face has it.
struct Side {
    face: usize,
    /// Of the triangle, outward.
    normal: [f64; 3],
    /// The triangle's third corner.
    across: Point3,
    ends: [Point3; 2],
}

fn inside_corners(faces: &[FaceMesh]) -> Corners {
    let extent = Extent::of(faces.iter().flat_map(|f| f.mesh.positions()));
    let grid = (extent.diagonal() * 1e-6).max(f64::MIN_POSITIVE);
    let key = |p: Point3| [p.x, p.y, p.z].map(|v| (v / grid).round() as i64);
    // Sorted, for the order in which lengths are added up decides a near tie.
    let mut edges: BTreeMap<_, Vec<Side>> = BTreeMap::new();
    for (i, face) in faces.iter().enumerate() {
        let positions = face.mesh.positions();
        for t in face.mesh.faces().triangle_iter() {
            let t = t.map(|v| positions[v.pos]);
            let n = normalize(cross_of(t).map(|v| if face.orientation { v } else { -v }));
            for k in 0..3 {
                let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                let (ka, kb) = (key(a), key(b));
                edges
                    .entry((ka.min(kb), ka.max(kb)))
                    .or_default()
                    .push(Side {
                        face: i,
                        normal: n,
                        across: c,
                        ends: [a, b],
                    });
            }
        }
    }
    // Lengths of the inside and other corners between two faces; the longer kind counts.
    let mut lengths: HashMap<(usize, usize), ([f64; 2], Vec<Point3>)> = HashMap::new();
    for sharing in edges.values() {
        let [one, two] = &sharing[..] else {
            continue;
        };
        let (f, g, ends) = (one.face, two.face, one.ends);
        if f == g {
            continue;
        }
        let up = two.across - ends[0];
        let inside = dot([up.x, up.y, up.z], one.normal) > 0.02 * up.magnitude();
        let (sum, points) = lengths.entry((f.min(g), f.max(g))).or_default();
        sum[usize::from(inside)] += (ends[1] - ends[0]).magnitude();
        points.extend(ends);
    }
    lengths
        .into_iter()
        .filter(|(_, ([other, inside], _))| inside > other)
        .map(|(pair, (_, points))| (pair, points))
        .collect()
}

/// How large the joint of a slender feature may be against the feature.
const SLENDER: f64 = 0.5;

/// Splits off what stands out of a group like a pin: faces that meet the rest in inside
/// corners only, at a joint that is small against their length. The rest of a group comes before
/// what was split off it.
fn slender(
    faces: &[FaceMesh],
    areas: &[f64],
    around: &HashMap<u64, Vec<usize>>,
    group: &mut Sets,
) -> Vec<Vec<usize>> {
    let corners = inside_corners(faces);
    // The faces of a group that meet other than in inside corners. All groups go at once, for a
    // connector has hundreds.
    let mut patch = Sets::new(faces.len());
    for sharing in around.values() {
        for (k, &a) in sharing.iter().enumerate() {
            for &b in &sharing[k + 1..] {
                if group.find(a) == group.find(b) && !corners.contains_key(&(a.min(b), a.max(b))) {
                    patch.join(a, b);
                }
            }
        }
    }
    let mut joints: HashMap<usize, Extent> = HashMap::new();
    for (&(a, b), points) in &corners {
        let (a, b) = (patch.find(a), patch.find(b));
        if a != b {
            for own in [a, b] {
                joints.entry(own).or_default().add(points);
            }
        }
    }
    let mut totals = vec![0.0; faces.len()];
    for (i, area) in areas.iter().enumerate() {
        totals[group.find(i)] += area;
    }
    let mut out: BTreeMap<usize, Vec<Vec<usize>>> = BTreeMap::new();
    for (first, members) in members(&mut patch, faces.len()) {
        let of = group.find(first);
        let joint = joints.get(&first).map_or(0.0, Extent::diagonal);
        let size = || Extent::of(members.iter().flat_map(|&i| faces[i].mesh.positions()));
        let small = members.iter().map(|&i| areas[i]).sum::<f64>() < totals[of] / 2.0;
        let split = out.entry(of).or_insert_with(|| vec![Vec::new()]);
        // Fewer than four faces and the joint do not make a solid thing.
        if members.len() >= 4 && small && joint > 0.0 && joint <= SLENDER * size().diagonal() {
            split.push(members);
        } else {
            split[0].extend(members);
        }
    }
    for split in out.values_mut() {
        split[0].sort_unstable();
    }
    let groups = out.into_values().flatten();
    groups.filter(|g| !g.is_empty()).collect()
}

/// The box around some points.
struct Extent([Point3; 2]);

/// Around nothing.
impl Default for Extent {
    fn default() -> Self {
        Self([f64::INFINITY, f64::NEG_INFINITY].map(|v| Point3::new(v, v, v)))
    }
}

impl Extent {
    fn of<'a>(points: impl IntoIterator<Item = &'a Point3>) -> Self {
        let mut out = Self::default();
        out.add(points);
        out
    }

    fn add<'a>(&mut self, points: impl IntoIterator<Item = &'a Point3>) {
        let [lo, hi] = &mut self.0;
        for p in points {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }

    /// 0 without any points.
    fn diagonal(&self) -> f64 {
        let [lo, hi] = self.0;
        if lo.x > hi.x {
            0.0
        } else {
            (hi - lo).magnitude()
        }
    }
}

/// Whether a feature comes out of the flat face it starts on, rather than going into it.
fn rises<'a>(face: &FaceMesh, feature: impl Iterator<Item = &'a PolygonMesh>) -> bool {
    let positions = face.mesh.positions();
    let Some(normal) = (face.mesh.faces().triangle_iter())
        .map(|t| cross_of(t.map(|v| positions[v.pos])))
        .max_by(|a, b| dot(*a, *a).total_cmp(&dot(*b, *b)))
    else {
        return false;
    };
    let normal = normalize(if face.orientation {
        normal
    } else {
        normal.map(|v| -v)
    });
    let along = |p: &Point3| dot([p.x, p.y, p.z], normal);
    let level = along(&positions[0]);
    let (lowest, highest) = feature
        .flat_map(|m| m.positions().iter().map(along))
        .fold((0.0_f64, 0.0_f64), |(lo, hi), h| {
            (lo.min(h - level), hi.max(h - level))
        });
    highest > -lowest
}

fn cross_of([a, b, c]: [Point3; 3]) -> [f64; 3] {
    let n = (b - a).cross(c - a);
    [n.x, n.y, n.z]
}

fn area(mesh: &PolygonMesh) -> f64 {
    let positions = mesh.positions();
    (mesh.faces().triangle_iter())
        .map(|t| {
            let n = cross_of(t.map(|v| positions[v.pos]));
            length(n) / 2.0
        })
        .sum()
}

impl Index<'_> {
    /// The name of the solid a shell belongs to, or of the product it represents.
    pub(super) fn name_of_shell(&self, shell: u64) -> Result<String, ModelError> {
        fn text<'a>(r: &'a Record, i: usize) -> Option<&'a str> {
            match args(r).get(i) {
                Some(Parameter::String(s)) => Some(s.trim()).filter(|s| !s.is_empty()),
                _ => None,
            }
        }
        let solid = self.solid_of_shell.get(&shell).copied().unwrap_or(shell);
        let records = self.records.of(solid);
        let own = records.iter().find_map(|r| text(r, 0));
        let of_product = || {
            let product = self.product_of(solid)?;
            text(product, 0).or_else(|| text(product, 1))
        };
        let name = own.or_else(of_product).unwrap_or_default();
        self.count_name(name.len())?;
        Ok(decoded(name))
    }

    /// Counts a name that is given out.
    fn count_name(&self, bytes: usize) -> Result<(), ModelError> {
        let left = self.names.get().checked_sub(bytes);
        self.names.set(left.ok_or(ModelError::TooLarge("names"))?);
        Ok(())
    }

    /// The product whose shape holds an item.
    fn product_of(&self, item: u64) -> Option<&Record<'_>> {
        self.record(self.product_id_of(item)?, "PRODUCT")
    }

    pub(super) fn product_id_of(&self, item: u64) -> Option<u64> {
        let products = self.products.get_or_init(|| Products::new(self));
        let shapes = products.shapes_of(item)?;
        products.of_shapes(self, shapes)
    }
}

/// How the items of a file belong to its products, collected once for all of them.
#[derive(Default)]
pub(super) struct Products {
    /// The representations that list each item, in id order.
    holders: HashMap<u64, Vec<u64>>,
    /// The plain links of each representation: the link's place in the file, and the other end.
    links: HashMap<u64, Vec<(usize, u64)>>,
    /// The first product definition shape of each representation, and its place in the file.
    definitions: HashMap<u64, (usize, u64)>,
    /// The product by the representations that list an item; many items share these.
    known: RefCell<HashMap<Vec<u64>, Option<u64>>>,
}

impl Products {
    fn new(index: &Index) -> Self {
        let mut out = Self::default();
        let records = index
            .records
            .iter()
            .flat_map(|(id, rs)| rs.iter().map(move |r| (id, r)));
        for (place, (id, r)) in records.enumerate() {
            let a = args(r);
            if is_representation(r)
                && let Some(list) = a.get(1)
            {
                let mut items = Vec::new();
                refs(list, &mut items);
                for item in items {
                    let holders = out.holders.entry(item).or_default();
                    if holders.last() != Some(&id) {
                        holders.push(id);
                    }
                }
            }
            if r.name == "SHAPE_REPRESENTATION_RELATIONSHIP"
                && let [_, _, a, b] = a
                && let (Some(a), Some(b)) = (as_ref(a), as_ref(b))
            {
                out.links.entry(a).or_default().push((place, b));
                out.links.entry(b).or_default().push((place, a));
            }
            if r.name == "SHAPE_DEFINITION_REPRESENTATION"
                && let (Some(shape), Some(definition)) =
                    (a.get(1).and_then(as_ref), a.first().and_then(as_ref))
            {
                out.definitions.entry(shape).or_insert((place, definition));
            }
        }
        out
    }

    fn shapes_of(&self, item: u64) -> Option<&Vec<u64>> {
        self.holders.get(&item)
    }

    /// The `PRODUCT` that representations stand for, themselves or through plain links.
    fn of_shapes(&self, index: &Index, shapes: &Vec<u64>) -> Option<u64> {
        if let Some(known) = self.known.borrow().get(shapes) {
            return *known;
        }
        // The links are followed in file order, once each.
        let mut all: HashSet<u64> = HashSet::new();
        let mut open = BinaryHeap::new();
        let mut at = None;
        let mut fresh = shapes.clone();
        loop {
            for shape in fresh.drain(..).filter(|s| all.insert(*s)) {
                let links = self.links.get(&shape).into_iter().flatten();
                open.extend(links.filter(|l| Some(l.0) > at).map(|l| Reverse(*l)));
            }
            let Some(Reverse((place, shape))) = open.pop() else {
                break;
            };
            at = Some(place);
            fresh.push(shape);
        }
        let definition = all.iter().filter_map(|s| self.definitions.get(s)).min();
        let product = definition.and_then(|&(_, shape)| product_of_definition(index, shape));
        self.known.borrow_mut().insert(shapes.clone(), product);
        product
    }
}

/// The product of a product definition shape.
pub(super) fn product_of_definition(index: &Index, shape: u64) -> Option<u64> {
    // Definition shape, definition, formation, product.
    let mut at = vec![shape];
    for _ in 0..4 {
        if let Some(&product) = at.iter().find(|&&id| index.record(id, "PRODUCT").is_some()) {
            return Some(product);
        }
        let mut deeper = Vec::new();
        for r in at.iter().filter_map(|id| index.records.get(*id)) {
            for r in r {
                all_refs(r, &mut deeper);
            }
        }
        at = deeper;
    }
    None
}

/// The text of a string whose characters outside ASCII are written as control directives of
/// ISO 10303-21. A directive that is not complete stays as it is written.
pub(super) fn decoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some((read, after)) = directive(rest) {
            out.push_str(&read);
            rest = after;
        } else {
            out.push('\\');
        }
    }
    out.push_str(rest);
    out
}

/// What the directive after a reverse solidus stands for, and the text after it.
fn directive(text: &str) -> Option<(String, &str)> {
    if let Some(after) = text.strip_prefix('\\') {
        return Some(("\\".to_owned(), after));
    }
    if let Some(after) = text.strip_prefix("S\\") {
        // The upper half of ISO 8859-1.
        let c = after.chars().next().filter(char::is_ascii)?;
        return Some((char::from(c as u8 | 0x80).to_string(), &after[1..]));
    }
    if let Some(after) = text.strip_prefix("X\\") {
        let (code, after) = after.split_at_checked(2)?;
        return Some((
            char::from(u8::try_from(hex(code)?).ok()?).to_string(),
            after,
        ));
    }
    if let Some(after) = text.strip_prefix("X2\\") {
        let (codes, after) = after.split_once("\\X0\\")?;
        let units: Option<Vec<u16>> = (codes.as_bytes().chunks(4))
            .map(|c| u16::try_from(hex(std::str::from_utf8(c).ok()?)?).ok())
            .collect();
        return (codes.len() % 4 == 0)
            .then(|| String::from_utf16(&units?).ok())
            .flatten()
            .map(|read| (read, after));
    }
    if let Some(after) = text.strip_prefix("X4\\") {
        let (codes, after) = after.split_once("\\X0\\")?;
        let read: Option<String> = (codes.as_bytes().chunks(8))
            .map(|c| char::from_u32(hex(std::str::from_utf8(c).ok()?)?))
            .collect();
        return (codes.len() % 8 == 0).then_some((read?, after));
    }
    // `P?\` picks the alphabet of `S`; only the first one is known here.
    let after = text.strip_prefix('P')?;
    let after = after.strip_prefix(|c: char| c.is_ascii_uppercase())?;
    Some((String::new(), after.strip_prefix('\\')?))
}

fn hex(digits: &str) -> Option<u32> {
    let all = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit());
    all.then(|| u32::from_str_radix(digits, 16).ok()).flatten()
}

/// Where the entities of the data sections stand in the text.
pub(super) struct Statements {
    pub(super) spans: Vec<(u64, Range<usize>)>,
    /// Where the last section ends.
    pub(super) end: usize,
}

/// Finds the statements of the data sections: from `#` to `;`, outside strings and
/// comments.
pub(super) fn statements(text: &str) -> Option<Statements> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    // Where a data section ended, of which another one may follow at once.
    let mut end = None;
    let mut in_data = false;
    let mut start = None;
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'/' if bytes.get(i + 1) == Some(&b'*') => match text[i + 2..].find("*/") {
                Some(at) => i += at + 3,
                None => break,
            },
            b'\'' => match text[i + 1..].find('\'') {
                Some(at) => i += at + 1,
                None => break,
            },
            b';' => {
                let from = start.take().unwrap_or(i);
                let statement = text[from..i].trim();
                if statement == "ENDSEC" && in_data {
                    in_data = false;
                    end = Some(from);
                } else if is_data(statement) {
                    in_data = true;
                } else if end.is_some() && !in_data {
                    break;
                } else if let Some(rest) = statement.strip_prefix('#') {
                    let digits = rest
                        .find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(rest.len());
                    if let Ok(id) = rest[..digits].parse() {
                        spans.push((id, from..i + 1));
                    }
                }
            }
            b if !b.is_ascii_whitespace() && start.is_none() => start = Some(i),
            _ => {}
        }
        i += 1;
    }
    // One without an end is not a section.
    end.filter(|_| !in_data)
        .map(|end| Statements { spans, end })
}

/// Whether a statement begins a data section.
fn is_data(statement: &str) -> bool {
    let after = statement.strip_prefix("DATA").map(str::trim_start);
    after.is_some_and(|rest| rest.is_empty() || rest.starts_with('('))
}

#[cfg(test)]
mod tests {
    use truck_meshalgo::prelude::*;

    use super::{FaceMesh, decoded, inside_corners};

    /// PV-MOD-3.4: a flat face and one that stands on it along three edges and hangs below it along three others.
    /// Both kinds are as long as each other but for rounding.
    #[test]
    fn a_near_tie_of_corners_has_one_answer() {
        let (mut flat, mut upright) = (Vec::new(), Vec::new());
        for (y, height) in [(0.0, 0.5), (5.0, -0.5)] {
            for (k, long) in [0.1, 0.2, 0.3].into_iter().enumerate() {
                let y = y + k as f64;
                let (a, b) = (Point3::new(0.0, y, 0.0), Point3::new(long, y, 0.0));
                flat.extend([a, b, Point3::new(0.0, y + 0.5, 0.0)]);
                upright.extend([b, a, Point3::new(0.0, y, height)]);
            }
        }
        let mesh = |positions: Vec<Point3>| {
            let triangles = (0..positions.len() / 3).map(|t| [0, 1, 2].map(|k| 3 * t + k));
            let faces = Faces::from_iter(triangles);
            let attributes = StandardAttributes {
                positions,
                ..StandardAttributes::default()
            };
            PolygonMesh::new(attributes, faces)
        };
        let meshes = [mesh(flat), mesh(upright)];
        let faces = meshes.each_ref().map(|mesh| FaceMesh {
            id: 1,
            color: None,
            finish: None,
            mesh,
            orientation: true,
            is_thin: false,
        });
        let first = inside_corners(&faces).len();
        assert!((0..100).all(|_| inside_corners(&faces).len() == first));
    }

    /// SM8-16: the control directives of ISO 10303-21.
    #[test]
    fn names_are_decoded() {
        for (text, want) in [
            ("Geh\\X2\\00E4\\X0\\use", "Geh\u{e4}use"),
            ("Geh\\S\\duse", "Geh\u{e4}use"),
            ("Geh\\X\\E4use", "Geh\u{e4}use"),
            ("\\X2\\D83DDE0000B5\\X0\\!", "\u{1f600}\u{b5}!"),
            ("\\X4\\0001F600\\X0\\", "\u{1f600}"),
            ("a\\\\X\\\\b", "a\\X\\b"),
            ("\\PA\\\\S\\d", "\u{e4}"),
            // Cut short, or no directive.
            ("\\X2\\00E4", "\\X2\\00E4"),
            ("\\X2\\00E\\X0\\", "\\X2\\00E\\X0\\"),
            ("\\X2\\D83D\\X0\\", "\\X2\\D83D\\X0\\"),
            ("\\X\\E", "\\X\\E"),
            ("\\S\\", "\\S\\"),
            ("a\\b\\", "a\\b\\"),
            ("\\X\\\u{e4}", "\\X\\\u{e4}"),
        ] {
            assert_eq!(decoded(text), want, "{text}");
        }
    }
}
