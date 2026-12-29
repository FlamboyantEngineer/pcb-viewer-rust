//! The bodies, volumes and faces of a model: what a caller can choose to give it a material.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use ecad_model::board::ModelFormat;

use super::skin::Skin;
use super::{Area, Finish, Read, RefineError, Vec3, bounds, color_of, finish, key_of, open};
use crate::Material;
#[cfg(feature = "step")]
use crate::loaders::ModelError;
use crate::loaders::{LoadedModel, UNCOLORED};
use crate::math::{Mat4, add, apply, cross, dot, length, normal_transform, normalize, scaled, sub};
use crate::union::{join, root};

/// The form of a face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FaceShape {
    /// A plane.
    Flat,
    /// Anything else.
    Curved,
}

/// A face of a model. In a triangle model it is the triangles that make up one flat or smooth surface.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ModelFace {
    /// The place in [`Pieces::parts`] of the part that it belongs to.
    pub part: usize,
    /// Flat or curved.
    pub shape: FaceShape,
    /// The way it faces, outward. `None` for one that goes around, such as a cylinder.
    pub normal: Option<[f64; 3]>,
    /// Square millimetres, in one place of it.
    pub area: f64,
    /// The corners of the box around it, millimetres.
    pub bounds: [[f64; 3]; 2],
    /// Its colour in the file, as [`ColorUse::key`](super::ColorUse::key).
    pub color: String,
    /// Its surface, in every place that the file puts it.
    pub triangles: Vec<[[f64; 3]; 3]>,
}

/// A body of a model, or a volume that stands on one of its faces, such as a pin.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ModelPart {
    /// `1`, `2`, … for the bodies and `1.1`, `1.2`, … for what stands on body 1. In a STEP file these are
    /// the ids of [`StepPart`](crate::step::StepPart).
    pub id: String,
    /// The name in the file; may be empty.
    pub name: String,
    /// Its faces, as places in [`Pieces::faces`].
    pub faces: Range<usize>,
}

/// Two faces that meet.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Link {
    faces: [usize; 2],
    /// Between the ways that they face, degrees.
    angle: f64,
    /// Whether they meet in an inside corner, as a pin and the housing that it comes out of.
    is_inside: bool,
}

/// How far [`Pieces::spread`] goes from face to face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spread {
    /// Over edges where the surface turns by at most so many degrees.
    Smooth(f64),
    /// Over all edges but inside corners and those between two faces in one plane: from any face of a
    /// pin to all of it.
    ToInsideCorners,
}

/// Which faces to choose. Each thing that is given has to fit; the default is every face.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Select {
    /// Only among these pieces, written as for [`Pieces::find`].
    pub within: Vec<String>,
    /// The low and the high corner of a box, millimetres, that holds the whole face.
    pub inside: Option<[[f64; 3]; 2]>,
    /// The same for a box that the face only has to reach into.
    pub touching: Option<[[f64; 3]; 2]>,
    /// A direction, and how many degrees a face may look away from it.
    pub facing: Option<([f64; 3], f64)>,
    /// Flat or curved.
    pub shape: Option<FaceShape>,
    /// The smallest area, square millimetres.
    pub min_area: Option<f64>,
    /// The largest area, square millimetres.
    pub max_area: Option<f64>,
    /// The colour in the file, as [`ColorUse::key`](super::ColorUse::key).
    pub color: Option<String>,
}

/// The pieces of a model, in the frame of its file until [`Self::place`] moves them.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Pieces {
    /// The bodies, each followed by the volumes on it.
    pub parts: Vec<ModelPart>,
    /// The faces, part by part. The face at place 0 is `f1`.
    pub faces: Vec<ModelFace>,
    links: Vec<Link>,
}

/// Lists the bodies, volumes and faces of a model file. The same bytes always give the same ids.
///
/// # Errors
///
/// [`RefineError::Model`] when the file does not read.
pub fn pieces(bytes: &[u8], format: ModelFormat) -> Result<Pieces, RefineError> {
    Ok(match open(bytes, format)? {
        #[cfg(feature = "step")]
        Read::Step(source, _) => Found::of_step(&source)?.pieces,
        Read::Triangles(model) => Found::of_meshes(&model, &Skin::of_meshes(&model)).pieces,
    })
}

/// The pieces with what they are made of in the file.
pub(super) struct Found {
    pub pieces: Pieces,
    /// The `ADVANCED_FACE` of each face.
    #[cfg(feature = "step")]
    pub ids: Vec<u64>,
    /// The faces of the [`Skin`] that make up each face of a triangle model.
    pub own: Vec<Vec<usize>>,
}

/// A face before it is known in which order they go.
struct Draft {
    face: ModelFace,
    #[cfg(feature = "step")]
    id: u64,
    own: Vec<usize>,
}

impl Found {
    fn new(parts: Vec<(String, String, Vec<Draft>)>) -> Self {
        let mut pieces = Pieces::default();
        let mut own = Vec::new();
        #[cfg(feature = "step")]
        let mut ids = Vec::new();
        for (id, name, faces) in parts {
            let first = pieces.faces.len();
            for mut draft in faces {
                draft.face.part = pieces.parts.len();
                pieces.faces.push(draft.face);
                own.push(draft.own);
                #[cfg(feature = "step")]
                ids.push(draft.id);
            }
            let faces = first..pieces.faces.len();
            pieces.parts.push(ModelPart { id, name, faces });
        }
        let all: Vec<&[[Vec3; 3]]> = pieces.faces.iter().map(|f| &f.triangles[..]).collect();
        pieces.links = links_of(&all);
        Self {
            pieces,
            #[cfg(feature = "step")]
            ids,
            own,
        }
    }

    #[cfg(feature = "step")]
    pub fn of_step(source: &crate::step::source::Source) -> Result<Self, RefineError> {
        use crate::math::IDENTITY;
        use crate::step::{part_id, source::Surface};

        let shape = source.shape(&std::sync::atomic::AtomicBool::new(false))?;
        let body_of = |shell: u64| {
            let shell = source.shells().get(&shell)?;
            source.bodies().get(&shell.body)
        };
        let is_void = |shell: &u64| source.shells().get(shell).is_some_and(|s| s.is_void);
        // Numbered as in `step::parts`: each shell but the voids, which belong to the body around them.
        let mut parts: Vec<(String, String, Vec<u64>)> = Vec::new();
        let outer = shape.groups.iter().filter(|(shell, _)| !is_void(shell));
        for (n, (&shell, groups)) in outer.enumerate() {
            let body = body_of(shell);
            for (k, group) in groups.iter().enumerate() {
                let mut faces = group.clone();
                if k == 0 {
                    let shells = body.into_iter().flat_map(|b| &b.shells);
                    let voids = shells.filter(|s| is_void(s));
                    let walls = voids.filter_map(|s| shape.groups.get(s));
                    faces.extend(walls.flatten().flatten());
                }
                let name = body.map_or_else(String::new, |b| b.name.clone());
                parts.push((part_id(n + 1, k), name, faces));
            }
        }
        let mut out = Vec::new();
        for (part, name, own) in parts {
            let mut faces = Vec::new();
            for id in own {
                let (Some(face), Some(own)) = (source.faces().get(&id), shape.faces.get(&id))
                else {
                    continue;
                };
                let body = body_of(face.shell);
                let places = body.map_or(&[][..], |b| &b.placements);
                let places = if places.is_empty() {
                    &[IDENTITY]
                } else {
                    places
                };
                let placed = |m: &Mat4| own.iter().map(|t| t.map(|p| apply(m, p))).collect();
                let all: Vec<Vec<[Vec3; 3]>> = places.iter().map(placed).collect();
                let is_flat = matches!(face.surface, Surface::Plane(_));
                let color = |c| Material::from_srgb_f32("", c, 0.0, 0.5);
                let material = face.color.map(color);
                faces.push(Draft {
                    face: face_of(&all, is_flat, material.as_ref()),
                    id,
                    own: Vec::new(),
                });
            }
            if !faces.is_empty() {
                out.push((part, name, faces));
            }
        }
        if out.is_empty() {
            return Err(ModelError::Empty.into());
        }
        Ok(Self::new(out))
    }

    pub fn of_meshes(model: &LoadedModel, skin: &Skin) -> Self {
        let count = skin.faces.len();
        // What hangs together is a body.
        let mut bodies: Vec<usize> = (0..count).collect();
        for side in &skin.sides {
            // More than two faces meet where two bodies touch: the shapes of the file tell them apart.
            let is_shared = side.len() > 2;
            for (i, a) in side.iter().enumerate() {
                let others = side.iter().skip(i + 1);
                for b in others.filter(|b| !is_shared || mesh_at(skin, *a) == mesh_at(skin, **b)) {
                    join(&mut bodies, *a, *b);
                }
            }
        }
        let body_of: Vec<usize> = (0..count).map(|f| root(&mut bodies, f)).collect();
        // The surface of a body can be turned inside out in these files.
        let mut volume = vec![0.0; count];
        for (face, body) in skin.faces.iter().zip(&body_of) {
            volume[*body] += (face.triangles.iter())
                .map(|[a, b, c]| dot(*a, cross(*b, *c)))
                .sum::<f64>();
        }
        let sign = |f: usize| if volume[body_of[f]] < 0.0 { -1.0 } else { 1.0 };
        let volumes = volumes_of(skin, &sign);

        // The flat pieces of a rounded surface are one face.
        let all: Vec<&[[Vec3; 3]]> = skin.faces.iter().map(|f| &f.triangles[..]).collect();
        let mut patches: Vec<usize> = (0..count).collect();
        for link in links_of(&all) {
            let [a, b] = link.faces;
            let (small, large) = (
                skin.faces[a].area.min(skin.faces[b].area),
                skin.faces[a].area.max(skin.faces[b].area),
            );
            let same = volumes[a] == volumes[b] && mesh_at(skin, a) == mesh_at(skin, b);
            if same && link.angle < ROUND_DEG && large <= ALIKE * small {
                join(&mut patches, a, b);
            }
        }
        let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for f in 0..count {
            members.entry(root(&mut patches, f)).or_default().push(f);
        }
        let mut by_body: BTreeMap<usize, BTreeMap<usize, Vec<Draft>>> = BTreeMap::new();
        for (first, own) in members {
            let is_turned = sign(first) < 0.0;
            let outward = |&[a, b, c]: &[Vec3; 3]| if is_turned { [a, c, b] } else { [a, b, c] };
            let triangles = own.iter().flat_map(|f| &skin.faces[*f].triangles);
            let material = mesh_at(skin, first).and_then(|m| model.meshes.get(m));
            let material = material.and_then(|m| model.materials.get(m.material));
            let triangles = triangles.map(outward).collect();
            let face = face_of(&[triangles], own.len() == 1, material);
            let draft = Draft {
                face,
                #[cfg(feature = "step")]
                id: 0,
                own,
            };
            let volumes_in = by_body.entry(body_of[first]).or_default();
            volumes_in.entry(volumes[first]).or_default().push(draft);
        }
        let mut parts = Vec::new();
        for (body, volumes) in by_body.into_values().enumerate() {
            let mut volumes: Vec<Vec<Draft>> = volumes.into_values().collect();
            let size = |v: &[Draft]| v.iter().map(|d| d.face.area).sum::<f64>();
            // The largest one is the body, and the others stand on it. The first of equal ones counts.
            let main = (0..volumes.len()).rev().max_by(|a, b| {
                let [a, b] = [a, b].map(|i| size(&volumes[*i]));
                a.total_cmp(&b)
            });
            let first = volumes.remove(main.unwrap_or(0));
            let name = |faces: &[Draft]| {
                let cell = faces.first().and_then(|d| d.own.first());
                let cell = cell.and_then(|f| skin.faces[*f].cells.first());
                cell.map_or_else(String::new, |c| model.meshes[c.0].name.clone())
            };
            parts.push(((body + 1).to_string(), name(&first), first));
            for (k, faces) in volumes.into_iter().enumerate() {
                parts.push((format!("{}.{}", body + 1, k + 1), name(&faces), faces));
            }
        }
        Self::new(parts)
    }

    /// The finish of each face that an area names. A later area goes over an earlier one.
    pub fn painted(&self, areas: &[Area]) -> Result<BTreeMap<usize, &'static Finish>, RefineError> {
        let mut out = BTreeMap::new();
        for area in areas {
            let finish =
                finish(&area.finish).ok_or_else(|| RefineError::NoFinish(area.finish.clone()))?;
            let faces = self.pieces.find(&area.pieces)?;
            out.extend(faces.into_iter().map(|f| (f, finish)));
        }
        Ok(out)
    }
}

/// Largest turn between two flat pieces of one rounded surface, degrees: a circle of twelve.
const ROUND_DEG: f64 = 31.0;
/// Most turn between two faces in one plane, degrees.
const SEAM_DEG: f64 = 0.5;
/// Least turn at an inside corner, degrees.
const CORNER_DEG: f64 = 35.0;
/// How many times as large one of them can be.
const ALIKE: f64 = 8.0;
/// How far something stands out of a face at least, mm.
const RISES_MM: f64 = 1e-3;

/// The mesh that a face of a triangle model is in.
fn mesh_at(skin: &Skin, face: usize) -> Option<usize> {
    skin.faces[face].cells.first().map(|c| c.0)
}

fn face_of(places: &[Vec<[Vec3; 3]>], is_flat: bool, material: Option<&Material>) -> ModelFace {
    let (mut whole, mut area) = ([0.0; 3], 0.0);
    for [a, b, c] in places.iter().take(1).flatten() {
        let twice = cross(sub(*b, *a), sub(*c, *a));
        whole = add(whole, twice);
        area += length(twice) / 2.0;
    }
    let is_one_way = length(whole) > 1.4 * area && area > 0.0;
    let (lo, hi) = bounds(places.iter().flatten().flatten().copied());
    let material = material.filter(|m| m.name != UNCOLORED);
    ModelFace {
        part: 0,
        shape: if is_flat {
            FaceShape::Flat
        } else {
            FaceShape::Curved
        },
        // One that stands in several places faces more than one way.
        normal: (is_one_way && places.len() == 1).then(|| normalize(whole)),
        area,
        bounds: [lo, hi],
        color: material.map_or_else(|| super::NO_COLOR.to_owned(), |m| key_of(color_of(m))),
        triangles: places.iter().flatten().copied().collect(),
    }
}

/// For each face of a triangle model the volume that it belongs to. A volume stands out of a flat face,
/// which goes on around it. What goes into the face, as a hole, stays with it.
fn volumes_of(skin: &Skin, sign: &impl Fn(usize) -> f64) -> Vec<usize> {
    let mut own = skin.groups();
    let count = own.iter().max().map_or(0, |m| m + 1);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (face, group) in own.iter().enumerate() {
        members[*group].push(face);
    }
    let mut joined: Vec<usize> = (0..count).collect();
    for (i, face) in skin.faces.iter().enumerate() {
        let (Some(normal), Some(at)) = (face.flat, face.triangles.first()) else {
            continue;
        };
        let normal = scaled(normal, sign(i));
        for ring in face.rings.iter().filter(|r| r.is_inner) {
            let beside: BTreeSet<usize> = (ring.edges.iter())
                .flat_map(|e| &skin.sides[*e])
                .map(|f| own[*f])
                .filter(|g| *g != own[i])
                .collect();
            for group in beside {
                let points = members[group]
                    .iter()
                    .flat_map(|f| &skin.faces[*f].triangles);
                let heights = points.flatten().map(|p| dot(sub(*p, at[0]), normal));
                let (low, high) =
                    heights.fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(v), h.max(v)));
                if low < -RISES_MM || high < RISES_MM {
                    join(&mut joined, own[i], group);
                }
            }
        }
    }
    for group in &mut own {
        *group = root(&mut joined, *group);
    }
    own
}

/// The faces that meet along the sides of their triangles.
fn links_of(faces: &[&[[Vec3; 3]]]) -> Vec<Link> {
    /// To a tenth of a micrometre.
    fn key(p: Vec3) -> [i64; 3] {
        p.map(|v| (v * 1e4).round() as i64)
    }
    struct Side {
        face: usize,
        normal: Vec3,
        /// The corner across the side.
        far: Vec3,
        long: f64,
    }
    let mut sides: HashMap<[[i64; 3]; 2], Vec<Side>> = HashMap::new();
    for (face, triangles) in faces.iter().enumerate() {
        for t in *triangles {
            let normal = normalize(cross(sub(t[1], t[0]), sub(t[2], t[0])));
            for k in 0..3 {
                let (a, b, far) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                let mut ends = [key(a), key(b)];
                ends.sort_unstable();
                if ends[0] != ends[1] {
                    let long = length(sub(b, a));
                    sides.entry(ends).or_default().push(Side {
                        face,
                        normal,
                        far,
                        long,
                    });
                }
            }
        }
    }
    // The length of the common edge, the angle and how much is an inside corner, both by the length.
    let mut met: BTreeMap<[usize; 2], [f64; 3]> = BTreeMap::new();
    for side in sides.values() {
        // Two bodies touch where more than two faces meet.
        let meet: BTreeSet<usize> = side.iter().map(|s| s.face).collect();
        let is_shared = meet.len() > 2;
        for (i, a) in side.iter().enumerate() {
            for b in side[i + 1..].iter().filter(|b| b.face != a.face) {
                let angle = dot(a.normal, b.normal).clamp(-1.0, 1.0).acos().to_degrees();
                // Seen from the plane of one, the other one rises in an inside corner.
                let rises = dot(a.normal, sub(b.far, a.far)) + dot(b.normal, sub(a.far, b.far));
                // A bend is no corner: its flat pieces turn by less.
                let is_inside = is_shared || rises > 0.0 && angle > CORNER_DEG;
                let sum = met.entry([a.face.min(b.face), a.face.max(b.face)]);
                let sum = sum.or_default();
                sum[0] += a.long;
                sum[1] += a.long * angle;
                sum[2] += if is_inside { a.long } else { 0.0 };
            }
        }
    }
    let links = met.into_iter().map(|(faces, [long, angle, inside])| Link {
        faces,
        angle: angle / long,
        is_inside: inside * 2.0 > long,
    });
    links.collect()
}

impl Pieces {
    /// The faces that some texts name: a part (`1`, `1.2`), parts in a row (`1.2-1.9`), every part
    /// whose id starts so (`1.*`, or `*` for all), a face (`f12`) or faces in a row (`f12-f40`). Several can
    /// stand in one text with commas.
    ///
    /// # Errors
    ///
    /// [`RefineError::NoPiece`] for a text that names nothing in the model.
    pub fn find<S: AsRef<str>>(&self, names: &[S]) -> Result<BTreeSet<usize>, RefineError> {
        let mut out = BTreeSet::new();
        for name in names.iter().flat_map(|n| n.as_ref().split(',')) {
            let name = name.trim();
            let found = self.named(name);
            let found = found.ok_or_else(|| RefineError::NoPiece(name.to_owned()))?;
            out.extend(found);
        }
        Ok(out)
    }

    fn named(&self, name: &str) -> Option<Vec<usize>> {
        let number = |t: &str| {
            let t = t.trim().trim_start_matches(['f', 'F']);
            let at = t.parse::<usize>().ok()?.checked_sub(1)?;
            (at < self.faces.len()).then_some(at)
        };
        if name.starts_with(['f', 'F']) {
            let (from, to) = name.split_once('-').unwrap_or((name, name));
            let (from, to) = (number(from)?, number(to)?);
            return (from <= to).then(|| (from..=to).collect());
        }
        if let Some((from, to)) = name.split_once('-') {
            let at = |id: &str| self.parts.iter().position(|p| p.id == id.trim());
            let parts = self.parts.get(at(from)?..=at(to)?)?;
            return Some(parts.iter().flat_map(|p| p.faces.clone()).collect());
        }
        let start = name.strip_suffix('*');
        let parts = self.parts.iter().filter(|p| match start {
            Some(start) => p.id.starts_with(start),
            None => p.id == name,
        });
        let faces: Vec<usize> = parts.flat_map(|p| p.faces.clone()).collect();
        (!faces.is_empty()).then_some(faces)
    }

    /// Names some faces as [`Self::find`] reads them, with parts for those that are chosen whole.
    pub fn names(&self, faces: &BTreeSet<usize>) -> Vec<String> {
        if !faces.is_empty() && faces.len() == self.faces.len() {
            return vec!["*".to_owned()];
        }
        let mut out = Vec::new();
        let mut row: Option<Range<usize>> = None;
        let close = |row: Option<Range<usize>>, out: &mut Vec<String>| {
            if let Some(r) = row {
                out.push(if r.len() == 1 {
                    format!("f{}", r.end)
                } else {
                    format!("f{}-f{}", r.start + 1, r.end)
                });
            }
        };
        let is_whole = |p: &ModelPart| p.faces.clone().all(|f| faces.contains(&f));
        let mut parts = self.parts.as_slice();
        while let [part, rest @ ..] = parts {
            parts = rest;
            let more = rest.iter().take_while(|p| is_whole(p)).count();
            if is_whole(part) {
                close(row.take(), &mut out);
                // Two are as short one by one.
                if let (Some(last), 2..) = (more.checked_sub(1).and_then(|i| rest.get(i)), more) {
                    out.push(format!("{}-{}", part.id, last.id));
                    parts = rest.get(more..).unwrap_or_default();
                } else {
                    out.push(part.id.clone());
                }
                continue;
            }
            for f in part.faces.clone().filter(|f| faces.contains(f)) {
                match &mut row {
                    Some(r) if r.end == f => r.end = f + 1,
                    _ => close(row.replace(f..f + 1), &mut out),
                }
            }
        }
        close(row, &mut out);
        out
    }

    /// The faces that fit.
    ///
    /// # Errors
    ///
    /// As [`Self::find`], for [`Select::within`].
    pub fn select(&self, by: &Select) -> Result<BTreeSet<usize>, RefineError> {
        const NEAR_MM: f64 = 1e-3;
        let among = if by.within.is_empty() {
            (0..self.faces.len()).collect()
        } else {
            self.find(&by.within)?
        };
        let fits = |f: &usize| {
            let Some(face) = self.faces.get(*f) else {
                return false;
            };
            let [lo, hi] = face.bounds;
            let is_inside = |[low, high]: [Vec3; 2]| {
                (0..3).all(|k| lo[k] >= low[k] - NEAR_MM && hi[k] <= high[k] + NEAR_MM)
            };
            let reaches = |[low, high]: [Vec3; 2]| {
                let meets = |t: &[Vec3; 3]| {
                    let (lo, hi) = bounds(t.iter().copied());
                    (0..3).all(|k| hi[k] >= low[k] - NEAR_MM && lo[k] <= high[k] + NEAR_MM)
                };
                face.triangles.iter().any(meets)
            };
            let faces_so = |(way, degrees): (Vec3, f64)| {
                let near = degrees.to_radians().cos() - 1e-9;
                (face.normal).is_some_and(|n| dot(n, normalize(way)) >= near)
            };
            by.inside.is_none_or(is_inside)
                && by.touching.is_none_or(reaches)
                && by.facing.is_none_or(faces_so)
                && by.shape.is_none_or(|s| s == face.shape)
                && by.min_area.is_none_or(|a| face.area >= a)
                && by.max_area.is_none_or(|a| face.area <= a)
                && (by.color.as_ref()).is_none_or(|c| face.color.eq_ignore_ascii_case(c))
        };
        Ok(among.into_iter().filter(fits).collect())
    }

    /// Some faces with those that they lead to.
    pub fn spread(&self, from: &BTreeSet<usize>, how: Spread) -> BTreeSet<usize> {
        let is_flat = |f: usize| {
            let face = self.faces.get(f);
            face.is_some_and(|f| f.shape == FaceShape::Flat)
        };
        let is_seam = |link: &Link| link.angle < SEAM_DEG && link.faces.iter().all(|f| is_flat(*f));
        let mut beside: HashMap<usize, Vec<usize>> = HashMap::new();
        for link in &self.links {
            let goes_on = match how {
                Spread::Smooth(degrees) => link.angle <= degrees,
                Spread::ToInsideCorners => !link.is_inside && !is_seam(link),
            };
            if goes_on {
                let [a, b] = link.faces;
                beside.entry(a).or_default().push(b);
                beside.entry(b).or_default().push(a);
            }
        }
        let mut out = from.clone();
        let mut open: Vec<usize> = from.iter().copied().collect();
        while let Some(f) = open.pop() {
            for &next in beside.get(&f).into_iter().flatten() {
                if out.insert(next) {
                    open.push(next);
                }
            }
        }
        out
    }

    /// Some faces with all those of the same form and size, also turned by quarters: from one pin to
    /// every pin like it.
    pub fn alike(&self, to: &BTreeSet<usize>) -> BTreeSet<usize> {
        /// In millimetres.
        const NEAR_MM: f64 = 0.01;
        let size = |f: &ModelFace| {
            let mut size = [0, 1, 2].map(|k| f.bounds[1][k] - f.bounds[0][k]);
            size.sort_by(f64::total_cmp);
            size
        };
        let known: Vec<(&ModelFace, Vec3)> = (to.iter())
            .filter_map(|f| self.faces.get(*f))
            .map(|f| (f, size(f)))
            .collect();
        let fits = |face: &ModelFace| {
            let own = size(face);
            known.iter().any(|(f, size)| {
                f.shape == face.shape
                    && (f.area - face.area).abs() <= 0.02 * f.area
                    && (0..3).all(|k| (own[k] - size[k]).abs() <= NEAR_MM)
            })
        };
        let faces = self.faces.iter().enumerate().filter(|(_, f)| fits(f));
        let faces: BTreeSet<usize> = faces.map(|(i, _)| i).chain(to.iter().copied()).collect();
        // A single face that fits by chance is no pin.
        let least = self.groups(to).iter().map(BTreeSet::len).min().unwrap_or(0);
        let whole = self.groups(&faces).into_iter();
        let whole = whole.filter(|g| 2 * g.len() > least || !g.is_disjoint(to));
        whole.flatten().collect()
    }

    /// Splits some faces into those that hang together.
    fn groups(&self, faces: &BTreeSet<usize>) -> Vec<BTreeSet<usize>> {
        let mut group: Vec<usize> = (0..self.faces.len()).collect();
        for link in &self.links {
            let [a, b] = link.faces;
            if faces.contains(&a) && faces.contains(&b) {
                join(&mut group, a, b);
            }
        }
        let mut out: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for f in faces {
            out.entry(root(&mut group, *f)).or_default().insert(*f);
        }
        out.into_values().collect()
    }

    /// The corners of the box around some faces, millimetres.
    pub fn bounds(&self, faces: &BTreeSet<usize>) -> Option<[[f64; 3]; 2]> {
        let own = || faces.iter().filter_map(|f| self.faces.get(*f));
        own().next()?;
        let (lo, hi) = bounds(own().flat_map(|f| f.bounds));
        Some([lo, hi])
    }

    /// Moves everything into another frame, such as that of a footprint.
    pub fn place(&mut self, to: &Mat4) {
        let (turn, _) = normal_transform(to);
        for face in &mut self.faces {
            for corner in face.triangles.iter_mut().flatten() {
                *corner = apply(to, *corner);
            }
            let (lo, hi) = bounds(face.triangles.iter().flatten().copied());
            face.bounds = [lo, hi];
            face.normal = face.normal.map(|n| {
                let row = |k: usize| turn[k] * n[0] + turn[3 + k] * n[1] + turn[6 + k] * n[2];
                normalize([row(0), row(1), row(2)])
            });
        }
    }
}
