//! The triangles of what is measured, and how far they may be from what was meant.

use std::collections::HashMap;
use std::sync::Arc;

use ecad_field::Transform;
use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};
use pcb_scene3d::nearest::Soup;

use super::desk::Work;
use super::{BodyId, MeasureError, Subject};
use crate::assembly::{
    Feature, FeatureId, FeatureKind, FeaturePart, Features, Shape, SuppliedFeature, Topology,
};
use crate::scene3d::{BufferKey, CpuMesh, MeshId, Scene3dData, Surface};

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
    /// How far a round wall goes along its axis, from the point of its shape on: the low end and the
    /// high one, millimetres.
    pub reach: (f64, f64),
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

/// The least and the most of some numbers.
pub(super) fn range(all: impl Iterator<Item = f64>) -> (f64, f64) {
    all.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| {
        (low.min(v), high.max(v))
    })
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
    let (low, high) = range(points.iter().map(|p| dot(*p, side)));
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
        let shape = if let Some(found) = &found {
            found.shape(feature.id.part)
        } else {
            // Back from the scene, for a feature is asked for where it is. The digits this costs
            // depend on the place, so what copies share is not made this way.
            let place = scene.instance_transform(feature.id.mesh.instance);
            Some(feature.shape.placed(&place.inverse()))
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
        } else if let (FeaturePart::Face(i), Some(found)) = (feature.id.part, &found) {
            // How far a line is from its curve is the same in every frame.
            for edge in found.topology.edges.iter().filter(|e| e.faces.contains(&i)) {
                rim(&edge.shape, &edge.points);
            }
        }
        let whole: f64 = triangles.iter().map(area).sum();
        let longest = points
            .iter()
            .map(|p| length(sub(*p, points[0])))
            .fold(0.0, f64::max);
        let mut reach = (0.0, 0.0);
        let (across, bend, fit) = match shape {
            Shape::Plane { normal, .. } => (narrow(&points, normal), 0.0, grain),
            Shape::Cylinder {
                point,
                axis,
                radius,
            } => {
                let span = span(&points, point, axis);
                reach = range(points.iter().map(|p| dot(sub(*p, point), axis)));
                // The normals of a short arc are nearly one, which leaves its axis the more open.
                let across = (reach.1 - reach.0) * (span / 2.0).min(1.0);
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
            reach,
            soup,
        })
    }

    /// Meshes together, also those that have no features of their own. The slack is that of
    /// the worst of them.
    fn body(scene: &Scene3dData, meshes: &[&CpuMesh], (grain, chord): (f64, f64)) -> Self {
        let mut triangles = Vec::new();
        for mesh in meshes {
            let place = scene.place_in_instance(mesh);
            let faces = mesh.indices.as_chunks::<3>().0.iter();
            let faces = faces.filter_map(|t| mesh.corners(*t));
            triangles.extend(faces.map(|t| t.map(|p| place.point(p))));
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
    let topology = features.topology(scene, mesh).topology;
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
    /// A part of the faces and edges that were found, by the address of those and where they are in
    /// their instance.
    Feature(usize, FeaturePart, [u64; 16]),
    /// One of those that the host gave of an instance, by their address, its revision and its number.
    Supplied(usize, u32, u64, u32),
    Body(Vec<MeshKey>),
}

#[derive(Clone)]
struct Known {
    meshes: Vec<BufferKey>,
    /// Kept so that the addresses in the keys name nothing else.
    _source: Source,
    solid: Arc<Solid>,
    /// [`Solids::now`] when it was last asked for.
    used: u64,
}

/// The vertices and the indices of a mesh.
type Buffers = (Arc<[f32]>, Arc<[u32]>);

/// What an address in a [`Key`] belongs to.
#[derive(Clone)]
enum Source {
    Feature(#[expect(dead_code, reason = "kept alive, never read")] Arc<Topology>),
    Supplied(#[expect(dead_code, reason = "kept alive, never read")] Arc<[SuppliedFeature]>),
    Body(#[expect(dead_code, reason = "kept alive, never read")] Vec<Buffers>),
}

/// How many solids are kept beside those of picks and dimensions: some for each part that a pointer
/// passes on its way.
const MOST: usize = 256;

/// What a triangle costs in steps of a search ([`Work`]): to find the faces and edges of its mesh, and
/// to put it in order.
const TO_FIND: u64 = 10;
const TO_ORDER: u64 = 4;

/// How far a mesh may be from what was meant.
#[derive(Clone)]
struct Slack {
    grain: f64,
    chord: f64,
    /// Kept so that the address in the key names nothing else.
    _source: Buffers,
}

/// The geometry that was asked for before.
#[derive(Default, Clone)]
pub(super) struct Solids {
    known: HashMap<Key, Known>,
    /// Counts the questions, to tell which solid was not asked for the longest.
    now: u64,
    /// How many subjects picks and dimensions had when [`Self::trim`] last looked.
    held: usize,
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
        (self.known).retain(|key, known| match key {
            Key::Supplied(_, instance, revision, _) => {
                scene.instance_revision(*instance) == Some(*revision)
            }
            Key::Feature(..) | Key::Body(_) => known.meshes.iter().all(|b| used.contains(b)),
        });
        self.slacks.retain(|(buffer, _), _| used.contains(buffer));
    }

    /// Drops those that were not asked for the longest, down to `most`.
    fn drop_oldest(&mut self, most: usize) {
        let mut times: Vec<u64> = self.known.values().map(|k| k.used).collect();
        let Some(spare) = times.len().checked_sub(most).filter(|n| *n > 0) else {
            return;
        };
        times.sort_unstable();
        if let Some(last) = times.get(spare - 1) {
            self.known.retain(|_, known| known.used > *last);
        }
    }

    /// Keeps the number of solids within bounds for a caller that never calls [`Self::trim`].
    pub fn bound(&mut self) {
        if self.known.len() > 2 * MOST + self.held {
            self.drop_oldest(MOST + self.held);
        }
    }

    /// Once there are many, drops half of those that do not belong to the subjects `held`.
    pub fn trim<'a>(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        held: impl Iterator<Item = &'a Subject> + Clone,
    ) {
        if self.known.len() <= MOST {
            return;
        }
        self.held = held.clone().count();
        if self.known.len() <= MOST + self.held {
            return;
        }
        let before = self.now;
        for subject in held {
            let key = match subject {
                Subject::Point(_) => continue,
                Subject::Spot(id, _) | Subject::Feature(id) | Subject::Axis(id) => {
                    Self::feature_key(scene, features, *id).map(|(key, _)| key)
                }
                Subject::Body(id) => Self::meshes(scene, *id)
                    .ok()
                    .map(|meshes| Self::body_key(scene, &meshes)),
            };
            if let Some(key) = key {
                self.get(&key);
            }
        }
        let needed = self.known.values().filter(|k| k.used > before).count();
        self.drop_oldest(MOST / 2 + needed);
    }

    /// Works out what a value of a subject needs, as far as `work` allows. Says whether there is all of
    /// it. What cannot be worked out is left for the value to tell.
    pub fn prepare(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        subject: &Subject,
        work: &mut Work,
    ) -> bool {
        let count = |n: usize| 1 + n as u64;
        let find = |features: &mut Features, mesh: &CpuMesh, work: &mut Work| {
            let is_there = !crate::assembly::is_body(mesh) || features.is_known(scene, mesh);
            let may = is_there || work.takes(TO_FIND * count(mesh.indices.len() / 3));
            if may && !is_there {
                features.topology(scene, mesh);
            }
            may
        };
        match subject {
            Subject::Point(_) => true,
            Subject::Spot(id, _) | Subject::Feature(id) | Subject::Axis(id) => {
                let is_given = matches!(id.part, FeaturePart::Supplied(_));
                let mesh = scene.mesh(id.mesh).filter(|_| !is_given);
                if !mesh.is_none_or(|mesh| find(features, mesh, work)) {
                    return false;
                }
                let Some((key, _)) = Self::feature_key(scene, features, *id) else {
                    return true;
                };
                let size = features.size(scene, *id);
                if !self.known.contains_key(&key) {
                    if !work.takes(TO_ORDER * count(size)) {
                        return false;
                    }
                    // It is kept, or the value says what is wrong.
                    drop(self.feature(scene, features, *id));
                }
                true
            }
            Subject::Body(id) => {
                let Ok(meshes) = Self::meshes(scene, *id) else {
                    return true;
                };
                if self.known.contains_key(&Self::body_key(scene, &meshes)) {
                    return true;
                }
                let mut all = 0;
                for mesh in &meshes {
                    let size = count(mesh.indices.len() / 3);
                    all += size;
                    if self.slacks.contains_key(&mesh_key(scene, mesh)) {
                        continue;
                    }
                    if !find(features, mesh, work) || !work.takes(TO_ORDER * size) {
                        return false;
                    }
                    self.slack(scene, features, mesh);
                }
                if !work.takes(TO_ORDER * all) {
                    return false;
                }
                drop(self.body(scene, features, *id));
                true
            }
        }
    }

    /// Takes over what others have and these do not.
    pub fn absorb(&mut self, other: Self) {
        for (key, mut known) in other.known {
            // The times of the other are not those of this one.
            known.used = self.now;
            self.known.entry(key).or_insert(known);
        }
        for (key, slack) in other.slacks {
            self.slacks.entry(key).or_insert(slack);
        }
    }

    fn get(&mut self, key: &Key) -> Option<Arc<Solid>> {
        let known = self.known.get_mut(key)?;
        self.now += 1;
        known.used = self.now;
        Some(Arc::clone(&known.solid))
    }

    fn keep(&mut self, key: Key, meshes: &[&CpuMesh], source: Source, solid: Solid) -> Arc<Solid> {
        let solid = Arc::new(solid);
        self.now += 1;
        let known = Known {
            meshes: meshes.iter().map(|m| BufferKey::of(m)).collect(),
            _source: source,
            solid: Arc::clone(&solid),
            used: self.now,
        };
        self.known.insert(key, known);
        solid
    }

    /// What a feature is kept under, and what its address belongs to.
    fn feature_key(
        scene: &Scene3dData,
        features: &mut Features,
        id: FeatureId,
    ) -> Option<(Key, Source)> {
        let instance = id.mesh.instance;
        if let FeaturePart::Supplied(number) = id.part {
            let all = features.supply_of(scene, instance)?;
            let key = Key::Supplied(Arc::as_ptr(&all).addr(), instance, id.revision, number);
            return Some((key, Source::Supplied(all)));
        }
        let found = features.topology(scene, scene.mesh(id.mesh)?);
        let place = found.place.matrix().map(f64::to_bits);
        let key = Key::Feature(Arc::as_ptr(&found.topology).addr(), id.part, place);
        Some((key, Source::Feature(found.topology)))
    }

    fn body_key(scene: &Scene3dData, meshes: &[&CpuMesh]) -> Key {
        Key::Body(meshes.iter().map(|m| mesh_key(scene, m)).collect())
    }

    /// Whether a feature that is there has triangles or lines, without looking at them all.
    pub fn has_geometry(scene: &Scene3dData, features: &Features, feature: &Feature) -> bool {
        let instance = feature.id.mesh.instance;
        let FeaturePart::Supplied(number) = feature.id.part else {
            return true;
        };
        if matches!(feature.shape, Shape::Line { .. }) {
            return true;
        }
        let all = features.supply_of(scene, instance);
        let given = (all.iter().flat_map(|all| all.iter())).find(|f| f.number == number);
        given.is_some_and(|given| match given.kind {
            FeatureKind::Edge => given.outline.iter().any(|line| !line.is_empty()),
            FeatureKind::Face => given.triangles.iter().any(|(mesh, triangle)| {
                let mesh = scene.mesh(MeshId { instance, ..*mesh });
                mesh.is_some_and(|m| m.indices.as_chunks::<3>().0.len() > *triangle as usize)
            }),
        })
    }

    pub fn feature(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        id: FeatureId,
    ) -> Result<(Feature, Arc<Solid>), MeasureError> {
        let feature = features.get(scene, id)?;
        let (key, source) =
            Self::feature_key(scene, features, id).ok_or(MeasureError::UnknownFeature)?;
        if let Some(solid) = self.get(&key) {
            return Ok((feature, solid));
        }
        let solid = Solid::feature(scene, features, &feature)?;
        let mesh = scene.mesh(id.mesh);
        Ok((feature, self.keep(key, mesh.as_slice(), source, solid)))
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
        let key = Self::body_key(scene, &meshes);
        if let Some(solid) = self.get(&key) {
            return Ok(solid);
        }
        let slacks = meshes.iter().map(|m| self.slack(scene, features, m));
        let slack = slacks.fold((0.0, 0.0), |a: (f64, f64), b| (a.0.max(b.0), a.1.max(b.1)));
        let solid = Solid::body(scene, &meshes, slack);
        if solid.soup.is_empty() {
            return Err(MeasureError::NoGeometry);
        }
        let source = |m: &&CpuMesh| (Arc::clone(&m.vertices), Arc::clone(&m.indices));
        let source = Source::Body(meshes.iter().map(source).collect());
        Ok(self.keep(key, &meshes, source, solid))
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

#[cfg(test)]
mod tests {
    use super::*;
    use pcb_scene3d::mesh::Mesh;

    /// PV-MEAS-2.6
    #[test]
    fn what_picks_and_dimensions_need_is_never_dropped() {
        let mut mesh = Mesh::new("block", 0);
        mesh.prism(
            &[vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]],
            0.0,
            1.0,
        );
        let built = pcb_scene3d::Scene {
            materials: vec![pcb_scene3d::Material::from_srgb_f32(
                "metal", [1.0; 4], 0.0, 0.5,
            )],
            meshes: vec![mesh],
            ..Default::default()
        };
        let part = Scene3dData::from_scene(
            &built,
            &ecad_model::Board::default(),
            &mut pcb_scene3d::loaders::NoModels,
        );
        let mut scene = Scene3dData::default();
        let count = 3 * MOST as u32;
        let (mut features, mut solids) = (Features::default(), Solids::default());
        scene.append(&part, &Transform::IDENTITY, 1, 0).unwrap();
        let mesh = scene.meshes[0].id;
        let given = |number| SuppliedFeature {
            number,
            kind: FeatureKind::Face,
            shape: Shape::Freeform,
            triangles: vec![(mesh, number % 12)],
            outline: Vec::new(),
        };
        (features.supply(&scene, 1, (0..count).map(given).collect())).unwrap();
        let ids: Vec<FeatureId> = (features.all(&scene, 1).unwrap().iter())
            .map(|f| f.id)
            .take(count as usize)
            .collect();
        // More than the number that is kept of the others, and the oldest of all.
        let held: Vec<Subject> = ids[..MOST + 44]
            .iter()
            .map(|id| Subject::Feature(*id))
            .collect();
        let mut first = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let (_, solid) = solids.feature(&scene, &mut features, *id).unwrap();
            if i < held.len() {
                first.push(solid);
            }
            solids.trim(&scene, &mut features, held.iter().take(i + 1));
            assert!(solids.len() <= MOST + held.len().min(i + 1) + 1);
        }
        for (id, solid) in ids.iter().zip(&first) {
            let (_, now) = solids.feature(&scene, &mut features, *id).unwrap();
            assert!(Arc::ptr_eq(&now, solid));
        }
        // Without them the oldest go.
        solids.trim(&scene, &mut features, std::iter::empty());
        assert_eq!(solids.len(), MOST / 2);
    }
}
