//! Bodies that a file gives as triangles: the tessellated geometry of AP242 (ISO 10303-42, `tessellated_item`).
//!
//! A `TESSELLATED_SOLID` or `TESSELLATED_SHELL` has faces, a `TESSELLATED_GEOMETRIC_SET` has faces and other sets, and each
//! face has triangles over the points of a `COORDINATES_LIST`. A body that is also there with exact surfaces is
//! left to these.

use std::collections::{BTreeMap, HashMap, HashSet};

use truck_meshalgo::prelude::*;

use super::exchange::{Parameter, Record};
use super::{Index, args, as_f64, as_ref, is_representation, refs};
use crate::math::{IDENTITY, Mat4, apply, direction, mul};

/// Deepest nesting of sets in sets.
const MAX_NESTING: usize = 16;

/// Sets and faces that are looked at in one file, each as often as it is used.
const MAX_ITEMS: usize = 2_000_000;

/// Numbers in the triangles, strips and fans of one file, those of a face each time it is used. A file of ten million
/// triangles has fewer.
pub(super) const MAX_READ: usize = 50_000_000;
/// What the mesh of a face takes beside its triangles, in numbers.
const FACE: usize = 40;

/// A face made of triangles.
#[derive(Debug, Clone, Copy)]
pub(super) struct Face {
    /// The entity with the triangles.
    pub id: u64,
    /// From its coordinates to those of its representation, in the units of the file.
    pub place: Mat4,
}

/// The records that have triangles, and where the numbers of their points stand: those of a face come after a link to
/// the exact one.
fn numbers_at(name: &str) -> Option<usize> {
    match name {
        "TRIANGULATED_FACE" | "COMPLEX_TRIANGULATED_FACE" => Some(5),
        "TRIANGULATED_SURFACE_SET" | "COMPLEX_TRIANGULATED_SURFACE_SET" => Some(4),
        _ => None,
    }
}

fn is_group(r: &Record) -> bool {
    matches!(
        r.name.as_str(),
        "TESSELLATED_SOLID" | "TESSELLATED_SHELL" | "TESSELLATED_GEOMETRIC_SET"
    )
}

fn list(p: Option<&Parameter>) -> &[Parameter] {
    match p {
        Some(Parameter::List(list)) => list,
        _ => &[],
    }
}

fn triple(p: &Parameter) -> Option<[f64; 3]> {
    match list(Some(p)) {
        [x, y, z] => Some([as_f64(x)?, as_f64(y)?, as_f64(z)?]),
        _ => None,
    }
}

/// A number that counts from 1, as the place from 0.
fn place(p: &Parameter) -> Option<usize> {
    match p {
        Parameter::Integer(n) => usize::try_from(*n).ok()?.checked_sub(1),
        _ => None,
    }
}

/// The way through the items of one file.
struct Walk {
    /// What is written on the model, not a part of it.
    notes: HashSet<u64>,
    /// The sets around the item.
    path: Vec<u64>,
    /// The faces of the body so far.
    faces: Vec<Face>,
    /// Items that may still be looked at.
    left: usize,
}

impl Index<'_> {
    /// The faces of every body that is there as triangles alone, by the item of a shape that it is. `None` for more
    /// than [`MAX_ITEMS`].
    pub(super) fn tessellated(&self) -> Option<BTreeMap<u64, Vec<Face>>> {
        let mut out = BTreeMap::new();
        // A file of exact surfaces alone needs neither the face index nor a walk of its representations.
        if !self
            .all()
            .any(|r| is_group(r) || numbers_at(&r.name).is_some())
        {
            return Some(out);
        }
        let mut notes = HashSet::new();
        let mut surfaces = HashSet::new();
        for r in self.all() {
            match r.name.as_str() {
                // Text and arrows of dimensions are triangles too.
                "TESSELLATED_ANNOTATION_OCCURRENCE" => {
                    notes.extend(args(r).get(2).and_then(as_ref));
                }
                "ADVANCED_FACE" | "FACE_SURFACE" => {
                    surfaces.extend(args(r).get(2).and_then(as_ref));
                }
                _ => {}
            }
        }
        let mut walk = Walk {
            notes,
            path: Vec::new(),
            faces: Vec::new(),
            left: MAX_ITEMS + 1,
        };
        for r in self.all().filter(|r| is_representation(r)) {
            let mut items = Vec::new();
            if let Some(list) = args(r).get(1) {
                refs(list, &mut items);
            }
            for item in items {
                if out.contains_key(&item) {
                    continue;
                }
                self.collect(item, IDENTITY, &mut walk);
                if walk.left == 0 {
                    return None;
                }
                let faces = std::mem::take(&mut walk.faces);
                if !faces.is_empty() && !self.is_exact_too(item, &faces, &surfaces) {
                    out.insert(item, faces);
                }
            }
        }
        Some(out)
    }

    /// Whether a body has exact surfaces in the file as well: it names them, or all of its faces do.
    fn is_exact_too(&self, body: u64, faces: &[Face], surfaces: &HashSet<u64>) -> bool {
        let records = self.records.get(&body).copied().unwrap_or_default();
        let link = records
            .iter()
            .filter(|r| r.name != "TESSELLATED_GEOMETRIC_SET" && is_group(r))
            .find_map(|r| args(r).get(2).and_then(as_ref));
        let is_there = |id: u64| {
            let records = self.records.get(&id).copied().unwrap_or_default();
            records.iter().any(|r| {
                r.name.ends_with("_SOLID_BREP")
                    || r.name.ends_with("_SHELL")
                    || matches!(r.name.as_str(), "BREP_WITH_VOIDS" | "FACETED_BREP")
            })
        };
        if link.is_some_and(is_there) {
            return true;
        }
        faces.iter().all(|face| {
            let Some((r, 5)) = self.triangulated(face.id) else {
                return false;
            };
            let link = args(r).get(4).and_then(as_ref);
            link.is_some_and(|link| self.face(link).is_some() || surfaces.contains(&link))
        })
    }

    /// The record with the triangles of a face, and where the numbers of its points are in it.
    fn triangulated(&self, id: u64) -> Option<(&Record, usize)> {
        let mut records = self.records.get(&id)?.iter();
        records.find_map(|r| Some((r, numbers_at(&r.name)?)))
    }

    /// Adds the faces of an item to `walk`.
    fn collect(&self, item: u64, at: Mat4, walk: &mut Walk) {
        // Repeated groups can spend most of the walk on cycles or annotations alone.
        walk.left = walk.left.saturating_sub(1);
        if walk.left == 0
            || walk.path.len() > MAX_NESTING
            || walk.path.contains(&item)
            || walk.notes.contains(&item)
        {
            return;
        }
        let records = self.records.get(&item).copied().unwrap_or_default();
        // Each use scans the records of a complex item, including any with no arguments.
        let arguments: usize = records.iter().map(|r| args(r).len()).sum();
        let extra = arguments + records.len().saturating_sub(1);
        walk.left = walk.left.saturating_sub(extra / 16);
        if walk.left == 0 {
            return;
        }
        let moved = self.record(item, "REPOSITIONED_TESSELLATED_ITEM");
        // Alone it has a name first; as a part of a complex entity it has the place only.
        let moved = moved.and_then(|r| args(r).iter().find_map(as_ref));
        let at = moved.map_or(at, |frame| mul(&at, &self.axis(frame, 1.0)));
        if self.triangulated(item).is_some() {
            walk.faces.push(Face {
                id: item,
                place: at,
            });
            return;
        }
        walk.path.push(item);
        for r in records.iter().filter(|r| is_group(r)) {
            let children = args(r).iter().find(|p| matches!(p, Parameter::List(_)));
            for child in list(children) {
                match as_ref(child) {
                    Some(child) => self.collect(child, at, walk),
                    None => walk.left = walk.left.saturating_sub(1),
                }
                if walk.left == 0 {
                    return;
                }
            }
        }
        walk.path.pop();
    }

    /// What [`Self::triangles`] takes: the numbers that it looks at, sound or not, and [`FACE`].
    pub(super) fn triangle_numbers(&self, face: Face) -> usize {
        let Some((r, at)) = self.triangulated(face.id) else {
            return 0;
        };
        let [first, second] = [at + 1, at + 2].map(|at| list(args(r).get(at)));
        let numbers: usize = if r.name.starts_with("COMPLEX") {
            let strips = first.iter().chain(second);
            strips.map(|s| 1 + list(Some(s)).len()).sum()
        } else {
            3 * first.len()
        };
        FACE + numbers
    }

    /// The triangles of a face, in the coordinates of its representation. Those that name a point which is not there
    /// are left out.
    pub(super) fn triangles(&self, face: Face) -> Option<PolygonMesh> {
        let (r, at) = self.triangulated(face.id)?;
        let a = args(r);
        let points = self.record(as_ref(a.get(1)?)?, "COORDINATES_LIST")?;
        let points = list(args(points).get(2));
        let normals = list(a.get(3));
        // Which point each number of a triangle means; without a list the number is that of the point.
        let numbers = list(a.get(at));
        let vertex = |n: usize| {
            let pos = if numbers.is_empty() {
                n
            } else {
                place(numbers.get(n)?)?
            };
            let nor = match normals.len() {
                1 => Some(0),
                count => (n < count).then_some(n),
            };
            let vertex = StandardVertex { pos, uv: None, nor };
            (pos < points.len()).then_some(vertex)
        };
        let mut faces: Vec<[StandardVertex; 3]> = Vec::new();
        let mut add = |corners: [&Parameter; 3]| {
            let [a, b, c] = corners.map(|p| place(p).and_then(vertex));
            if let (Some(a), Some(b), Some(c)) = (a, b, c)
                && a.pos != b.pos
                && b.pos != c.pos
                && c.pos != a.pos
            {
                faces.push([a, b, c]);
            }
        };
        if r.name.starts_with("COMPLEX") {
            for strip in list(a.get(at + 1)) {
                for (k, t) in list(Some(strip)).array_windows::<3>().enumerate() {
                    // Every other triangle of a strip runs the other way around.
                    let [a, b, c] = t.each_ref();
                    add(if k % 2 == 0 { [a, b, c] } else { [b, a, c] });
                }
            }
            for fan in list(a.get(at + 2)) {
                if let [center, rim @ ..] = list(Some(fan)) {
                    for [b, c] in rim.array_windows::<2>() {
                        add([center, b, c]);
                    }
                }
            }
        } else {
            for t in list(a.get(at + 1)) {
                if let [a, b, c] = list(Some(t)) {
                    add([a, b, c]);
                }
            }
        }
        // The same coordinate list can serve thousands of faces, and a face can be used as often. Copying the
        // lists into each mesh also puts unrelated points into the bounds of that face.
        let mut used_points = HashMap::new();
        let mut used_normals = HashMap::new();
        let mut positions = Vec::new();
        let mut directions = Vec::new();
        for vertex in faces.iter_mut().flatten() {
            let point = vertex.pos;
            vertex.pos = *used_points.entry(point).or_insert_with(|| {
                let p = triple(&points[point]).unwrap_or([f64::NAN; 3]);
                positions.push(Point3::from(apply(&face.place, p)));
                positions.len() - 1
            });
            let Some(normal) = vertex.nor else {
                continue;
            };
            vertex.nor = Some(*used_normals.entry(normal).or_insert_with(|| {
                let n = triple(&normals[normal]).unwrap_or([0.0; 3]);
                directions.push(Vector3::from(direction(&face.place, n)));
                directions.len() - 1
            }));
        }
        let attributes = StandardAttributes {
            positions,
            normals: directions,
            uv_coords: Vec::new(),
        };
        PolygonMesh::try_new(attributes, faces.into_iter().collect()).ok()
    }

    /// What kind of record a face of triangles is.
    pub(super) fn triangulated_name(&self, id: u64) -> &str {
        self.triangulated(id).map_or("", |(r, _)| r.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::super::exchange;
    use super::*;

    /// PV-MOD-6.1: an ignored item still counts each time its group is used.
    #[test]
    fn cycles_and_annotations_count_towards_the_walk_limit() {
        let source = "ISO-10303-21;HEADER;ENDSEC;DATA;
            #1=TESSELLATED_GEOMETRIC_SET('',(#1,#2,#3));
            #2=TRIANGULATED_FACE('',#4,4,(),$,(1,2,3),((1,2,3)));
            #3=TRIANGULATED_FACE('',#4,4,(),$,(1,2,3),((1,2,3)));
            ENDSEC;END-ISO-10303-21;";
        let entities = exchange::read(source).unwrap();
        let index = Index::new(&entities);
        let mut walk = Walk {
            notes: HashSet::from([2]),
            path: Vec::new(),
            faces: Vec::new(),
            left: 5,
        };
        index.collect(1, IDENTITY, &mut walk);
        assert_eq!(walk.left, 1);
        assert_eq!(walk.faces.len(), 1);
        assert_eq!(walk.faces[0].id, 3);
    }

    #[test]
    fn only_referenced_coordinates_belong_to_each_face() {
        let source = "ISO-10303-21;HEADER;ENDSEC;DATA;
            #1=COORDINATES_LIST('',5,((0.,0.,0.),(90.,1.,1.),(2.,0.,0.),(0.,2.,0.),(2.,2.,0.)));
            #2=TRIANGULATED_FACE('',#1,4,(),$,(5,4,1,3),((1,2,3),(1,3,4)));
            ENDSEC;END-ISO-10303-21;";
        let entities = exchange::read(source).unwrap();
        let index = Index::new(&entities);
        let mesh = index
            .triangles(Face {
                id: 2,
                place: IDENTITY,
            })
            .unwrap();
        assert_eq!(mesh.positions().len(), 4);
        assert!(mesh.positions().iter().all(|p| p.x <= 2.0));
        let triangles = mesh.faces().triangle_iter().map(|t| t.map(|v| v.pos));
        assert_eq!(triangles.collect::<Vec<_>>(), [[0, 1, 2], [0, 2, 3]]);
    }

    /// PV-MOD-3.15: a list of normals can be long and its face used often.
    #[test]
    fn only_referenced_normals_belong_to_each_face() {
        let many = ",(0.,0.,1.)".repeat(1000);
        let source = format!(
            "ISO-10303-21;HEADER;ENDSEC;DATA;
            #1=COORDINATES_LIST('',4,((0.,0.,0.),(2.,0.,0.),(0.,2.,0.),(2.,2.,0.)));
            #2=TRIANGULATED_FACE('',#1,4,((1.,0.,0.),(0.,1.,0.){many}),$,(),((3,2,4),(1,2,3)));
            #3=COMPLEX_TRIANGULATED_FACE('',#1,4,(),$,(),((1,2,3,4)),((1,2),(9,9,9)));
            ENDSEC;END-ISO-10303-21;"
        );
        let entities = exchange::read(&source).unwrap();
        let index = Index::new(&entities);
        let face = |id| Face {
            id,
            place: IDENTITY,
        };
        let mesh = index.triangles(face(2)).unwrap();
        let own = |v: &StandardVertex| {
            let n = mesh.normals()[v.nor.unwrap()];
            [n.x, n.y, n.z]
        };
        assert_eq!(mesh.normals().len(), 4);
        let second = mesh.faces().triangle_iter().nth(1).unwrap();
        let want = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        assert_eq!(second.each_ref().map(own), want);
        // What is looked at counts, also where no triangle comes of it.
        assert_eq!([2, 3].map(|id| index.triangle_numbers(face(id))), [46, 52]);
    }
}
