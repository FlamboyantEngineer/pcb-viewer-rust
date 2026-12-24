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
use std::ops::Range;

use truck_meshalgo::prelude::PolygonMesh;
use truck_meshalgo::prelude::*;

use super::{FaceMesh, Index, Parameter, Record, TOLERANCE_MM, add_polygon, args, as_ref, refs};
use super::{exchange, is_representation, read_shells};
use crate::math::{dot, normalize};
use crate::mesh::Mesh;

/// A part of a STEP model: a solid, or a feature standing on one of its faces.
#[derive(Debug, Clone)]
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
    /// Its `ADVANCED_FACE`s.
    pub(super) faces: Vec<u64>,
}

/// Lists the parts of a STEP file, or `None` when it does not read.
pub fn parts(text: &str) -> Option<Vec<StepPart>> {
    let mut out: Vec<StepPart> = Vec::new();
    let mut solids = 0;
    // The place of each solid's body in `out`, and the walls of the voids in it.
    let mut bodies: HashMap<u64, usize> = HashMap::new();
    let mut voids: Vec<(u64, Mesh, Vec<u64>)> = Vec::new();
    read_shells(text, TOLERANCE_MM, |index, shell| {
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
        let name = index.name_of_shell(shell.id);
        for (k, group) in features(index, &shell.faces).iter().enumerate() {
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
                id: if k == 0 {
                    solids.to_string()
                } else {
                    format!("{solids}.{k}")
                },
                name: name.clone(),
                color: color.and_then(|(c, _)| *c).map(|c| c.map(f32::from_bits)),
                mesh,
                faces: group.iter().map(|&i| shell.faces[i].id).collect(),
            });
        }
        Ok(())
    })
    .ok()?;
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
    (!out.is_empty()).then_some(out)
}

/// Writes sRGB colours for parts of a STEP file (from [`parts`]) into its text, and leaves
/// everything else in it as it was. `None` when the file does not read or has no
/// representation to attach a colour to, or when a part has no faces
/// or a colour is not finite. Colours are clamped to 0..=1.
pub fn recolor(text: &str, colors: &[(&StepPart, [f32; 4])]) -> Option<String> {
    let unusable = |(part, color): &(&StepPart, [f32; 4])| {
        part.faces.is_empty() || !color.iter().all(|v| v.is_finite())
    };
    if colors.iter().any(unusable) {
        return None;
    }
    let data = exchange::read(text)?;
    let index = Index::new(&data.entities);
    let statements = statements(text)?;
    let context = index.records.keys().find_map(|&id| {
        let r = index.records[&id].iter().find(|r| is_representation(r))?;
        let context = as_ref(args(r).get(2)?)?;
        index
            .record(context, "GEOMETRIC_REPRESENTATION_CONTEXT")
            .is_some_and(|c| matches!(args(c).first(), Some(Parameter::Integer(3))))
            .then_some(context)
    })?;
    // Items that carry a style already get the new one in place, as others may refer to them.
    let mut styled: HashMap<u64, Vec<u64>> = HashMap::new();
    for (&id, records) in &index.records {
        for r in records {
            if matches!(r.name.as_str(), "STYLED_ITEM" | "OVER_RIDING_STYLED_ITEM")
                && let Some(item) = args(r).get(2).and_then(as_ref)
            {
                styled.entry(item).or_default().push(id);
            }
        }
    }
    // Free ids, more than any file has faces to colour.
    let last = *index.records.keys().next_back()?;
    last.checked_add(u64::from(u32::MAX))?;
    let mut next = last + 1;
    let mut added = String::new();
    let mut changed: BTreeMap<usize, String> = BTreeMap::new();
    let mut items = Vec::new();
    let mut new = |added: &mut String, entity: String| {
        let id = next;
        next += 1;
        let _ = writeln!(added, "#{id}={entity};");
        id
    };
    for (part, color) in colors {
        // A STEP real has a decimal point and no lower case exponent.
        let [r, g, b, a] = color.map(|v| v.clamp(0.0, 1.0));
        let rgb = new(&mut added, format!("COLOUR_RGB('',{r:.9},{g:.9},{b:.9})"));
        let fill = new(&mut added, format!("FILL_AREA_STYLE_COLOUR('',#{rgb})"));
        let fill = new(&mut added, format!("FILL_AREA_STYLE('',(#{fill}))"));
        let mut side = format!(
            "#{}",
            new(&mut added, format!("SURFACE_STYLE_FILL_AREA(#{fill})"))
        );
        if a < 1.0 {
            let clear = new(
                &mut added,
                format!("SURFACE_STYLE_TRANSPARENT({:.9})", 1.0 - a),
            );
            let shade = format!(
                "SURFACE_STYLE_RENDERING_WITH_PROPERTIES(.NORMAL_SHADING.,#{rgb},(#{clear}))"
            );
            let _ = write!(side, ",#{}", new(&mut added, shade));
        }
        let side = new(&mut added, format!("SURFACE_SIDE_STYLE('',({side}))"));
        let usage = new(&mut added, format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
        let style = new(
            &mut added,
            format!("PRESENTATION_STYLE_ASSIGNMENT((#{usage}))"),
        );
        for face in &part.faces {
            match styled.get(face) {
                Some(ids) => {
                    for id in ids {
                        let entity = format!("#{id}=STYLED_ITEM('',(#{style}),#{face});");
                        changed.insert(statements.at(*id)?, entity);
                    }
                }
                None => items.push(new(
                    &mut added,
                    format!("STYLED_ITEM('',(#{style}),#{face})"),
                )),
            }
        }
    }
    if !items.is_empty() {
        let list: Vec<String> = items.iter().map(|i| format!("#{i}")).collect();
        // Lines of a STEP file are kept short.
        let list = list
            .chunks(10)
            .map(|c| c.join(","))
            .collect::<Vec<_>>()
            .join(",\n");
        new(
            &mut added,
            format!(
                "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({list}),#{context})"
            ),
        );
    }
    let mut out = String::with_capacity(text.len() + added.len());
    let mut from = 0;
    for (i, entity) in changed {
        let span = &statements.spans[i].1;
        out.push_str(&text[from..span.start]);
        out.push_str(&entity);
        from = span.end;
    }
    out.push_str(&text[from..statements.end]);
    out.push_str(&added);
    out.push_str(&text[statements.end..]);
    Some(out)
}

/// Groups the faces of a shell into its body, first, and the features that stand on it.
fn features(index: &Index, faces: &[FaceMesh]) -> Vec<Vec<usize>> {
    // The edges of each face; those of a flat face's inner loops apart.
    let mut around: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut inside: Vec<(usize, Vec<u64>)> = Vec::new();
    for (i, face) in faces.iter().enumerate() {
        for (edges, inner) in index.loops(face.id) {
            for &e in &edges {
                around.entry(e).or_default().push(i);
            }
            if inner {
                inside.push((i, edges));
            }
        }
    }
    let cut: HashSet<u64> = inside.iter().flat_map(|(_, e)| e.iter().copied()).collect();
    let mut group: Vec<usize> = (0..faces.len()).collect();
    for (_, sharing) in around.iter().filter(|(e, _)| !cut.contains(e)) {
        for pair in sharing.windows(2) {
            join(&mut group, pair[0], pair[1]);
        }
    }
    // Put back what goes into the face, or lies flush with it.
    let mut stands = Vec::new();
    for (face, edges) in &inside {
        let Some(other) = (edges.iter().flat_map(|e| &around[e])).find(|f| *f != face) else {
            continue;
        };
        let (a, b) = (root(&mut group, *face), root(&mut group, *other));
        if a != b {
            stands.push((*face, *other));
        }
    }
    let raised: Vec<bool> = stands
        .iter()
        .map(|&(face, other)| {
            let feature = root(&mut group, other);
            let members = (0..faces.len()).filter(|&i| root(&mut group, i) == feature);
            rises(&faces[face], members.map(|i| faces[i].mesh))
        })
        .collect();
    for (&(face, other), raised) in stands.iter().zip(raised) {
        if !raised {
            join(&mut group, face, other);
        }
    }
    let corners = inside_corners(faces);
    let mut groups: Vec<Vec<usize>> = members(&mut group)
        .into_iter()
        .flat_map(|g| slender(faces, &around, &corners, &g))
        .collect();
    groups.sort_by_key(|g| g[0]);
    let size = |g: &Vec<usize>| g.iter().map(|&i| area(faces[i].mesh)).sum::<f64>();
    let body = (0..groups.len()).max_by(|&a, &b| size(&groups[a]).total_cmp(&size(&groups[b])));
    if let Some(body) = body {
        let body = groups.remove(body);
        groups.insert(0, body);
    }
    groups
}

/// The members of each group, by their first.
fn members(group: &mut [usize]) -> Vec<Vec<usize>> {
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..group.len() {
        groups.entry(root(group, i)).or_default().push(i);
    }
    groups.into_values().collect()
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
    let mut edges: HashMap<_, Vec<Side>> = HashMap::new();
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
/// corners only, at a joint that is small against their length. The rest comes first.
fn slender(
    faces: &[FaceMesh],
    around: &HashMap<u64, Vec<usize>>,
    corners: &Corners,
    group: &[usize],
) -> Vec<Vec<usize>> {
    let place: HashMap<usize, usize> = group.iter().enumerate().map(|(k, &i)| (i, k)).collect();
    let mut patch: Vec<usize> = (0..group.len()).collect();
    for sharing in around.values() {
        for (k, a) in sharing.iter().enumerate() {
            for b in &sharing[k + 1..] {
                if !corners.contains_key(&(*a.min(b), *a.max(b)))
                    && let (Some(&a), Some(&b)) = (place.get(a), place.get(b))
                {
                    join(&mut patch, a, b);
                }
            }
        }
    }
    let total: f64 = group.iter().map(|&i| area(faces[i].mesh)).sum();
    let mut rest = Vec::new();
    let mut out = vec![Vec::new()];
    for members in members(&mut patch) {
        let members: Vec<usize> = members.into_iter().map(|k| group[k]).collect();
        let own: HashSet<usize> = members.iter().copied().collect();
        let joint = corners
            .iter()
            .filter(|((a, b), _)| own.contains(a) != own.contains(b))
            .flat_map(|(_, points)| points);
        let joint = Extent::of(joint).diagonal();
        let size = Extent::of(members.iter().flat_map(|&i| faces[i].mesh.positions())).diagonal();
        let small = members.iter().map(|&i| area(faces[i].mesh)).sum::<f64>() < total / 2.0;
        // Fewer than four faces and the joint do not make a solid thing.
        if members.len() >= 4 && small && joint > 0.0 && joint <= SLENDER * size {
            out.push(members);
        } else {
            rest.extend(members);
        }
    }
    rest.sort_unstable();
    out[0] = rest;
    out.retain(|g| !g.is_empty());
    out
}

/// The box around some points.
struct Extent([Point3; 2]);

impl Extent {
    fn of<'a>(points: impl Iterator<Item = &'a Point3>) -> Self {
        let start = [f64::INFINITY, f64::NEG_INFINITY].map(|v| Point3::new(v, v, v));
        Self(points.fold(start, |[mut lo, mut hi], p| {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
            [lo, hi]
        }))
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
            dot(n, n).sqrt() / 2.0
        })
        .sum()
}

fn root(group: &mut [usize], mut i: usize) -> usize {
    while group[i] != i {
        group[i] = group[group[i]];
        i = group[i];
    }
    i
}

fn join(group: &mut [usize], a: usize, b: usize) {
    let (a, b) = (root(group, a), root(group, b));
    // The earlier face stands for the group, whatever the order of joining.
    group[a.max(b)] = a.min(b);
}

impl Index<'_> {
    /// The edges of each loop of a face, and whether it is an inner loop of a flat face.
    fn loops(&self, face: u64) -> Vec<(Vec<u64>, bool)> {
        let Some(a) = self.record(face, "ADVANCED_FACE").map(args) else {
            return Vec::new();
        };
        let flat = (a.get(2).and_then(as_ref)).is_some_and(|s| self.record(s, "PLANE").is_some());
        let mut bounds = Vec::new();
        if let Some(list) = a.get(1) {
            refs(list, &mut bounds);
        }
        // Some writers name no outer loop; then none can be said to be an inner one.
        let named = (bounds.iter()).any(|b| self.record(*b, "FACE_OUTER_BOUND").is_some());
        bounds
            .iter()
            .filter_map(|&b| {
                let outer = self.record(b, "FACE_OUTER_BOUND");
                let bound = outer.or_else(|| self.record(b, "FACE_BOUND"))?;
                let edges = self.record(as_ref(args(bound).get(1)?)?, "EDGE_LOOP")?;
                let mut oriented = Vec::new();
                refs(args(edges).get(1)?, &mut oriented);
                let edges = oriented.iter().filter_map(|&o| {
                    let r = self.record(o, "ORIENTED_EDGE")?;
                    args(r).get(3).and_then(as_ref)
                });
                Some((edges.collect(), flat && named && outer.is_none()))
            })
            .collect()
    }

    /// The name of the solid a shell belongs to, or of the product it represents.
    pub(super) fn name_of_shell(&self, shell: u64) -> String {
        let text = |r: &Record, i: usize| match args(r).get(i) {
            Some(Parameter::String(s)) if !s.trim().is_empty() => Some(decoded(s.trim())),
            _ => None,
        };
        let solid = self.solid_of_shell.get(&shell).copied().unwrap_or(shell);
        let own = (self.records.get(&solid).into_iter().flatten()).find_map(|r| text(r, 0));
        own.or_else(|| {
            self.product_of(solid)
                .and_then(|r| text(r, 0).or_else(|| text(r, 1)))
        })
        .unwrap_or_default()
    }

    /// The product whose shape holds an item.
    fn product_of(&self, item: u64) -> Option<&Record> {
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
            .flat_map(|(&id, rs)| rs.iter().map(move |r| (id, *r)));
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
        for r in at.iter().filter_map(|id| index.records.get(id)).flatten() {
            refs(&r.parameter, &mut deeper);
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

/// Where the entities of the first data section stand in the text.
pub(super) struct Statements {
    pub(super) spans: Vec<(u64, Range<usize>)>,
    /// Where the section ends.
    pub(super) end: usize,
}

impl Statements {
    fn at(&self, id: u64) -> Option<usize> {
        self.spans.iter().position(|(i, _)| *i == id)
    }
}

/// Finds the statements of the first data section: from `#` to `;`, outside strings and
/// comments.
pub(super) fn statements(text: &str) -> Option<Statements> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut in_data = false;
    let mut start = None;
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'\'' => i += text[i + 1..].find('\'')? + 1,
            b'/' if bytes.get(i + 1) == Some(&b'*') => i += text[i + 2..].find("*/")? + 3,
            b';' => {
                let from = start.take().unwrap_or(i);
                let statement = text[from..i].trim();
                if statement == "ENDSEC" && in_data {
                    return Some(Statements { spans, end: from });
                }
                if statement == "DATA" || statement.starts_with("DATA(") {
                    in_data = true;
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
    None
}

#[cfg(test)]
mod tests {
    use super::decoded;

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
