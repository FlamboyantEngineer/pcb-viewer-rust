//! The triangles of what is measured, and how far they may be from what was meant.

use std::collections::HashMap;
use std::sync::Arc;

use ecad_field::Transform;
use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};
use pcb_scene3d::nearest::Soup;

use super::{BodyId, MeasureError};
use crate::assembly::{Feature, FeatureId, FeatureKind, FeaturePart, Features, Shape, Topology};
use crate::scene3d::{BufferKey, CpuMesh, Scene3dData, Surface, picking};

/// What `f64` leaves of a coordinate, millimetres.
pub(super) const DIGITS: f64 = 1e-9;
/// How far the outlines on a board are from its curves, as scenes are built by default.
const BOARD_CURVES: f64 = 0.01;

/// The geometry of a face, an edge or a body in the frame of its instance.
#[derive(Debug, Default)]
pub(super) struct Solid {
    pub soup: Soup,
    /// How far the corners may be from the shape that was meant, millimetres.
    pub grain: f64,
    /// How far a curved surface or edge reaches past its triangles or chords, millimetres.
    pub chord: f64,
    /// Square millimetres.
    pub area: f64,
    /// How far the area may be off.
    pub area_slack: f64,
    /// How far a radius and its middle may be off, millimetres. The shorter an arc, the less it tells of
    /// its circle, and the more this is than the grain.
    pub fit: f64,
    /// The least size across: a direction found from it may be off by the grain over this.
    pub across: f64,
    /// A point of it.
    pub middle: V3,
}

/// How far a chord is from its circle, for a turn of `angle` radians between chords of this length.
fn rise(chord: f64, angle: f64) -> f64 {
    chord / 2.0 * (angle / 4.0).tan()
}

fn turn(a: V3, b: V3) -> f64 {
    length(cross(a, b)).atan2(dot(a, b))
}

/// What single precision leaves of coordinates this large, after the two steps in which a mesh gets
/// into the frame of its instance.
pub(super) fn rounding<'a>(points: impl IntoIterator<Item = &'a V3>) -> f64 {
    let all = points.into_iter().flatten();
    all.fold(0.0_f64, |m, v| m.max(v.abs())) * 4.0 * f64::from(f32::EPSILON)
}

/// How much of a turn about an axis the points take, in radians: the whole of it but the widest gap.
fn span(points: &[V3], center: V3, axis: V3) -> f64 {
    use std::f64::consts::TAU;
    let from = |p: &V3| {
        let way = sub(*p, center);
        unit(sub(way, scaled(axis, dot(way, axis))))
    };
    let Some(u) = points.first().and_then(from) else {
        return 0.0;
    };
    let v = cross(axis, u);
    let mut angles: Vec<f64> = (points.iter().filter_map(from))
        .map(|w| dot(w, v).atan2(dot(w, u)))
        .collect();
    angles.sort_by(f64::total_cmp);
    let (Some(first), Some(last)) = (angles.first(), angles.last()) else {
        return 0.0;
    };
    let gaps = angles.windows(2).map(|a| a[1] - a[0]);
    TAU - gaps.fold(first + TAU - last, f64::max)
}

/// How far the circle through points of an arc may be off, when each of them may be by `grain`: by as
/// much more as the radius is longer than the arc is high.
fn fit(grain: f64, span: f64) -> f64 {
    let high = 1.0 - (span / 2.0).cos();
    grain * (1.0 / high.max(f64::EPSILON)).max(1.0)
}

/// How far corners are beside a shape, and how far the middles of the lines between them are.
fn beside<'a>(shape: &Shape, runs: impl Iterator<Item = &'a [V3]>) -> (f64, f64) {
    let off = |p: V3| match *shape {
        Shape::Plane { point, normal } => dot(sub(p, point), normal).abs(),
        Shape::Cylinder {
            point,
            axis,
            radius,
        } => {
            let d = sub(p, point);
            (length(sub(d, scaled(axis, dot(d, axis)))) - radius).abs()
        }
        Shape::Circle {
            center,
            axis,
            radius,
        } => {
            let d = sub(p, center);
            let height = dot(d, axis);
            (length(sub(d, scaled(axis, height))) - radius).hypot(height)
        }
        Shape::Line { from, to } => {
            let along = unit(sub(to, from)).unwrap_or_default();
            length(cross(sub(p, from), along))
        }
        Shape::Freeform | Shape::Ambiguous => 0.0,
    };
    let (mut corners, mut middles) = (0.0_f64, 0.0_f64);
    for run in runs {
        for p in run {
            corners = corners.max(off(*p));
        }
        for pair in run.windows(2) {
            middles = middles.max(off(scaled(add(pair[0], pair[1]), 0.5)));
        }
    }
    (corners, middles)
}

/// How far a bent surface may be past its triangles, guessed from how they turn into each other.
fn bent(triangles: &[[V3; 3]]) -> f64 {
    /// A normal and the height over the line that is shared.
    type Side = (V3, f64);
    let mut lines: HashMap<[[u64; 3]; 2], Side> = HashMap::new();
    let mut most = 0.0_f64;
    for t in triangles {
        let normal = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        let Some(facing) = unit(normal) else { continue };
        for i in 0..3 {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            let mut line = [a, b].map(|p| p.map(f64::to_bits));
            line.sort_unstable();
            let height = length(normal) / length(sub(b, a));
            if let Some((other, over)) = lines.insert(line, (facing, height)) {
                most = most.max(rise(over.min(height), turn(facing, other)));
            }
        }
    }
    most
}

/// How far a bent line may be past its chords.
fn bent_line(points: &[V3]) -> f64 {
    let rises = points.windows(3).map(|p| {
        let (a, b) = (sub(p[1], p[0]), sub(p[2], p[1]));
        rise(length(a).min(length(b)), turn(a, b))
    });
    rises.fold(0.0, f64::max)
}

/// How far a line is from the curve it stands for.
fn line_chord(shape: &Shape, points: &[V3]) -> f64 {
    match shape {
        Shape::Circle { .. } => beside(shape, std::iter::once(points)).1,
        Shape::Freeform | Shape::Ambiguous => bent_line(points),
        Shape::Plane { .. } | Shape::Cylinder { .. } | Shape::Line { .. } => 0.0,
    }
}

fn face_chord(shape: &Shape, triangles: &[[V3; 3]]) -> f64 {
    match shape {
        Shape::Cylinder { .. } => beside(shape, triangles.iter().map(<[V3; 3]>::as_slice)).1,
        Shape::Freeform | Shape::Ambiguous => bent(triangles),
        Shape::Plane { .. } | Shape::Line { .. } | Shape::Circle { .. } => 0.0,
    }
}

/// A line as triangles without an area.
fn thin(points: &[V3]) -> impl Iterator<Item = [V3; 3]> {
    points.windows(2).map(|p| [p[0], p[1], p[1]])
}

fn area(t: &[V3; 3]) -> f64 {
    length(cross(sub(t[1], t[0]), sub(t[2], t[0]))) / 2.0
}

/// The point of the triangles or lines that is nearest to `p`.
fn on(soup: &Soup, p: V3) -> V3 {
    soup.nearest_to(p, f64::INFINITY).map_or(p, |n| n.b)
}

fn average(points: impl Iterator<Item = V3>) -> V3 {
    let (sum, n) = points.fold(([0.0; 3], 0.0), |(sum, n), p| (add(sum, p), n + 1.0));
    scaled(sum, 1.0 / f64::max(n, 1.0))
}

/// The size of a flat set of points across its longest side.
fn narrow(points: &[V3], normal: V3) -> f64 {
    let far = |from: V3| {
        let farther = |a: V3, b: V3| {
            if length(sub(b, from)) > length(sub(a, from)) {
                b
            } else {
                a
            }
        };
        points.iter().copied().fold(from, farther)
    };
    let Some(first) = points.first() else {
        return 0.0;
    };
    let one = far(*first);
    let side = unit(cross(normal, sub(far(one), one))).unwrap_or_default();
    let places = points.iter().map(|p| dot(*p, side));
    let (low, high) = places.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
        (l.min(v), h.max(v))
    });
    high - low
}

impl Solid {
    /// A face or an edge.
    fn feature(
        scene: &Scene3dData,
        features: &mut Features,
        feature: &Feature,
    ) -> Result<Self, MeasureError> {
        let own = features.drawn(scene, feature.id);
        let found = (scene.mesh(feature.id.mesh))
            .filter(|_| !matches!(feature.id.part, FeaturePart::Supplied(_)))
            .map(|mesh| features.topology(scene, mesh));
        let shape = match (feature.id.part, &found) {
            (FeaturePart::Face(i), Some(t)) => t.faces.get(i as usize).map(|f| f.shape),
            (FeaturePart::Edge(i), Some(t)) => t.edges.get(i as usize).map(|e| e.shape),
            // Back from the scene, for a feature is asked for where it is. The digits this costs
            // depend on the place, so what copies share is not made this way.
            _ => {
                let place = scene.instance_transform(feature.id.mesh.instance);
                Some(feature.shape.placed(&place.inverse()))
            }
        };
        let shape = shape.ok_or(MeasureError::UnknownFeature)?;
        let triangles: Vec<[V3; 3]> = own.triangles().collect();
        let points: Vec<V3> = match feature.kind {
            FeatureKind::Face => triangles.as_flattened().to_vec(),
            FeatureKind::Edge => own.lines.concat(),
        };
        let is_given = matches!(feature.id.part, FeaturePart::Supplied(_));
        if let (true, Shape::Line { from, to }) = (is_given, shape) {
            return Ok(Self {
                soup: Soup::new(thin(&[from, to])),
                grain: DIGITS,
                fit: DIGITS,
                across: length(sub(to, from)),
                middle: scaled(add(from, to), 0.5),
                ..Self::default()
            });
        }
        if points.is_empty() {
            return Err(MeasureError::NoGeometry);
        }
        let fine = rounding(&points) + DIGITS;
        if feature.kind == FeatureKind::Edge {
            let runs = || own.lines.iter().map(Vec::as_slice);
            let soup = Soup::new(runs().flat_map(thin));
            let across = match shape {
                Shape::Line { from, to } => length(sub(to, from)),
                Shape::Circle { axis, .. } => narrow(&points, axis),
                _ => 0.0,
            };
            let grain = fine + beside(&shape, runs()).0;
            return Ok(Self {
                grain,
                fit: match shape {
                    Shape::Circle { center, axis, .. } => fit(grain, span(&points, center, axis)),
                    _ => grain,
                },
                chord: runs().map(|r| line_chord(&shape, r)).fold(0.0, f64::max),
                across,
                middle: on(&soup, average(points.iter().copied())),
                soup,
                ..Self::default()
            });
        }
        let runs = || triangles.iter().map(<[V3; 3]>::as_slice);
        let grain = fine + beside(&shape, runs()).0;
        let inside = face_chord(&shape, &triangles);
        // The rounded borders of a face are made of chords too.
        let (mut border, mut missing) = (0.0_f64, 0.0);
        let mut around = 0.0;
        let mut rim = |shape: &Shape, line: &[V3]| {
            let rise = line_chord(shape, line);
            let long: f64 = line.windows(2).map(|p| length(sub(p[1], p[0]))).sum();
            border = border.max(rise);
            missing += rise * long;
            around += long;
        };
        if is_given {
            for line in &own.lines {
                rim(&Shape::Freeform, line);
            }
        } else if let (FeaturePart::Face(i), Some(topology)) = (feature.id.part, &found) {
            for edge in topology.edges.iter().filter(|e| e.faces.contains(&i)) {
                rim(&edge.shape, &edge.points);
            }
        }
        let whole: f64 = triangles.iter().map(area).sum();
        let longest = points
            .iter()
            .map(|p| length(sub(*p, points[0])))
            .fold(0.0, f64::max);
        let (across, bend, fit) = match shape {
            Shape::Plane { normal, .. } => (narrow(&points, normal), 0.0, grain),
            Shape::Cylinder {
                point,
                axis,
                radius,
            } => {
                let span = span(&points, point, axis);
                let heights = points.iter().map(|p| dot(*p, axis));
                let (low, high) = heights.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
                    (l.min(v), h.max(v))
                });
                // The normals of a short arc are nearly one, which leaves its axis the more open.
                let across = (high - low) * (span / 2.0).min(1.0);
                (across, whole * inside / radius, fit(grain, span))
            }
            // A bent surface is larger than its triangles by the square of the angle.
            _ => (
                longest,
                whole * (inside * 8.0 / longest.max(DIGITS)).min(1.0),
                grain,
            ),
        };
        let soup = Soup::new(triangles);
        Ok(Self {
            grain,
            fit,
            chord: inside.max(border),
            area: whole,
            area_slack: missing + bend + fine * around,
            across,
            middle: on(&soup, average(points.iter().copied())),
            soup,
        })
    }

    /// Meshes together, also those that have no features of their own. The slack is that of
    /// the worst of them.
    fn body(scene: &Scene3dData, meshes: &[&CpuMesh], (grain, chord): (f64, f64)) -> Self {
        let mut triangles = Vec::new();
        for mesh in meshes {
            let place = scene.place_in_instance(mesh);
            let corners = |t: &[u32; 3]| picking::face(mesh, *t);
            let faces = mesh.indices.as_chunks::<3>().0.iter().filter_map(corners);
            triangles.extend(faces.map(|t| t.map(|p| place.point(p.map(f64::from)))));
        }
        let soup = Soup::new(triangles);
        let middle = soup
            .bounds()
            .map_or([0.0; 3], |(low, high)| scaled(add(low, high), 0.5));
        Self {
            grain,
            fit: grain,
            chord,
            middle,
            soup,
            ..Self::default()
        }
    }
}

/// How far the curved surfaces and edges of a mesh reach past its triangles.
fn mesh_chord(scene: &Scene3dData, features: &mut Features, mesh: &CpuMesh) -> f64 {
    let is_board = mesh.component.is_none() && mesh.surface != Surface::Model;
    let is_body = crate::assembly::is_body(mesh);
    let outline = if is_board || !is_body {
        BOARD_CURVES
    } else {
        0.0
    };
    if !is_body {
        return outline;
    }
    let topology = features.topology(scene, mesh);
    let round = topology
        .faces
        .iter()
        .filter(|f| !matches!(f.shape, Shape::Plane { .. }));
    let faces = round.map(|face| {
        let own: Vec<_> = (face.triangles.iter())
            .map(|t| t.map(|i| topology.corners[i as usize]))
            .collect();
        face_chord(&face.shape, &own)
    });
    let edges = topology
        .edges
        .iter()
        .map(|e| line_chord(&e.shape, &e.points));
    faces.chain(edges).fold(outline, f64::max)
}

/// A mesh by its buffers and its place in its instance, so that copies of a part share the work.
type MeshKey = (BufferKey, [u32; 16]);

/// What a [`Solid`] was made of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    /// A part of the faces and edges that were found, by the address of those.
    Feature(usize, FeaturePart),
    Body(Vec<MeshKey>),
}

struct Known {
    meshes: Vec<BufferKey>,
    /// Kept so that the addresses in the keys name nothing else.
    _source: Source,
    solid: Arc<Solid>,
}

type Source = (Vec<(Arc<[f32]>, Arc<[u32]>)>, Option<Arc<Topology>>);

/// How far a mesh may be from what was meant.
struct Slack {
    grain: f64,
    chord: f64,
    /// Kept so that the address in the key names nothing else.
    _source: (Arc<[f32]>, Arc<[u32]>),
}

/// The geometry that was asked for before.
#[derive(Default)]
pub(super) struct Solids {
    known: HashMap<Key, Known>,
    /// A board, its parts and the whole of an instance share what is known of a mesh.
    slacks: HashMap<MeshKey, Slack>,
}

fn mesh_key(scene: &Scene3dData, mesh: &CpuMesh) -> MeshKey {
    let place = scene.place_in_instance(mesh);
    let bits = place.matrix().map(|v| (v as f32).to_bits());
    (BufferKey::of(mesh), bits)
}

impl Solids {
    /// How many are kept.
    pub fn len(&self) -> usize {
        self.known.len()
    }

    /// Forgets the geometry that `scene` no longer has.
    pub fn retain(&mut self, scene: &Scene3dData) {
        let used: std::collections::HashSet<_> = scene.meshes.iter().map(BufferKey::of).collect();
        (self.known).retain(|_, known| known.meshes.iter().all(|b| used.contains(b)));
        self.slacks.retain(|(buffer, _), _| used.contains(buffer));
    }

    fn keep(
        &mut self,
        key: Key,
        meshes: &[&CpuMesh],
        topology: Option<Arc<Topology>>,
        solid: Solid,
    ) -> Arc<Solid> {
        let solid = Arc::new(solid);
        let source = |m: &&CpuMesh| (Arc::clone(&m.vertices), Arc::clone(&m.indices));
        let known = Known {
            meshes: meshes.iter().map(|m| BufferKey::of(m)).collect(),
            _source: (meshes.iter().map(source).collect(), topology),
            solid: Arc::clone(&solid),
        };
        self.known.insert(key, known);
        solid
    }

    pub fn feature(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        id: FeatureId,
    ) -> Result<(Feature, Arc<Solid>), MeasureError> {
        let feature = features.get(scene, id)?;
        let mesh = scene.mesh(id.mesh);
        // What the host gave can change while the meshes stay. It is small.
        let (Some(mesh), false) = (mesh, matches!(id.part, FeaturePart::Supplied(_))) else {
            return Ok((
                feature,
                Arc::new(Solid::feature(scene, features, &feature)?),
            ));
        };
        let topology = features.topology(scene, mesh);
        let key = Key::Feature(Arc::as_ptr(&topology).addr(), id.part);
        if let Some(known) = self.known.get(&key) {
            return Ok((feature, Arc::clone(&known.solid)));
        }
        let solid = Solid::feature(scene, features, &feature)?;
        Ok((feature, self.keep(key, &[mesh], Some(topology), solid)))
    }

    /// How far the corners of a mesh and the curves on it may be from the triangles, in the frame of its
    /// instance.
    pub fn slack(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        mesh: &CpuMesh,
    ) -> (f64, f64) {
        let known = self.slacks.entry(mesh_key(scene, mesh)).or_insert_with(|| {
            let place = scene.place_in_instance(mesh);
            let points = mesh.positions().map(|p| place.point(p.map(f64::from)));
            Slack {
                grain: DIGITS + points.map(|p| rounding([&p])).fold(0.0, f64::max),
                chord: mesh_chord(scene, features, mesh),
                _source: (Arc::clone(&mesh.vertices), Arc::clone(&mesh.indices)),
            }
        });
        (known.grain, known.chord)
    }

    /// The meshes of a body that is there and has triangles.
    pub fn meshes(scene: &Scene3dData, id: BodyId) -> Result<Vec<&CpuMesh>, MeasureError> {
        let revision =
            (scene.instance_revision(id.instance)).ok_or(MeasureError::UnknownInstance)?;
        if revision != id.revision {
            return Err(MeasureError::Stale);
        }
        let meshes: Vec<&CpuMesh> = id.meshes(scene).collect();
        if meshes.is_empty() {
            return Err(MeasureError::UnknownFeature);
        }
        if meshes.iter().all(|m| m.indices.len() < 3) {
            return Err(MeasureError::NoGeometry);
        }
        Ok(meshes)
    }

    pub fn body(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        id: BodyId,
    ) -> Result<Arc<Solid>, MeasureError> {
        let meshes = Self::meshes(scene, id)?;
        let key = Key::Body(meshes.iter().map(|m| mesh_key(scene, m)).collect());
        if let Some(known) = self.known.get(&key) {
            return Ok(Arc::clone(&known.solid));
        }
        let slacks = meshes.iter().map(|m| self.slack(scene, features, m));
        let slack = slacks.fold((0.0, 0.0), |a: (f64, f64), b| (a.0.max(b.0), a.1.max(b.1)));
        let solid = Solid::body(scene, &meshes, slack);
        if solid.soup.is_empty() {
            return Err(MeasureError::NoGeometry);
        }
        Ok(self.keep(key, &meshes, None, solid))
    }
}

/// How much longer a length can get by a transform, 1 for one that only moves and turns.
pub(crate) fn stretch(place: &Transform) -> f64 {
    let m = place.matrix();
    let long = [0, 4, 8].map(|i| length([m[i], m[i + 1], m[i + 2]]));
    // A longest column of 1 means a rigid move, whose rounding must not show.
    let most = long.into_iter().fold(0.0, f64::max);
    if (most - 1.0).abs() < 1e-6 {
        1.0
    } else {
        most * 3f64.sqrt()
    }
}
