//! Where the instances of an assembly are, and moving them without touching their geometry.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use ecad_field::Transform;
use ecad_field::geometry::{V3, add, sub};
use ecad_model::layer::Side;
use pcb_scene3d::math::{apply, mul};

use super::coats::Coats;
use super::{CpuMesh, EMPTY_BOX, MeshId, Scene3dData, grow, m32, next_generation};
use crate::assembly::{AssemblyError, Pose};
use crate::scene3d::picking::padded;

type Box3 = ([f32; 3], [f32; 3]);

/// How many vertices of a mesh share a box in [`Part::blocks`].
const BLOCK: usize = 64;

/// Reading fewer vertices than this takes less time than finding those that count.
const LARGE: usize = 64 * BLOCK;

/// A mesh as the appended scene had it.
#[derive(Debug, Clone)]
pub(super) struct Part {
    pub transform: [f32; 16],
    pub bounds: Box3,
    pub coats: Coats,
    /// The boxes around each [`BLOCK`] vertices of a [`LARGE`] mesh in its own frame, made when it is first moved.
    /// They tell which vertices can be the outermost ones of the turned mesh.
    blocks: OnceLock<Arc<[Box3]>>,
}

impl Part {
    pub fn new(transform: [f32; 16], bounds: Box3, coats: Coats) -> Self {
        Self {
            transform,
            bounds,
            coats,
            blocks: OnceLock::new(),
        }
    }

    /// [`exact`] for the mesh of this part, without reading every vertex of a large one each time.
    fn exact(&self, mesh: &CpuMesh, by: &[f32; 16]) -> Box3 {
        let vertices = mesh.vertices.as_chunks::<6>().0;
        if vertices.len() < LARGE {
            return exact(mesh, by);
        }
        let own = |chunk: &[[f32; 6]], out: &mut Box3, by: Option<&[f32; 16]>| {
            #[cfg(test)]
            READ.set(READ.get() + chunk.len());
            for &[x, y, z, ..] in chunk {
                let p = [x, y, z];
                grow(out, by.map_or(p, |by| apply(by, p)));
            }
        };
        let blocks = self.blocks.get_or_init(|| {
            let boxes = vertices.chunks(BLOCK).map(|chunk| {
                let mut out = EMPTY_BOX;
                own(chunk, &mut out, None);
                out
            });
            boxes.collect()
        });
        let reach: Vec<Box3> = blocks.iter().map(|b| padded(&around(b, by))).collect();
        let mut out = EMPTY_BOX;
        let read = |i: usize, out: &mut Box3| {
            if let Some(chunk) = vertices.chunks(BLOCK).nth(i) {
                own(chunk, out, Some(by));
            }
        };
        // The blocks that reach farthest leave little to be looked for in the others.
        for k in 0..3 {
            let far = |sign: f32, of: fn(&Box3) -> [f32; 3]| {
                let ends = reach.iter().map(|b| sign * of(b)[k]).enumerate();
                ends.max_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
            };
            for i in [far(-1.0, |b| b.0), far(1.0, |b| b.1)]
                .into_iter()
                .flatten()
            {
                read(i, &mut out);
            }
        }
        for (i, b) in reach.iter().enumerate() {
            let is_within = (0..3).all(|k| out.0[k] <= b.0[k] && b.1[k] <= out.1[k]);
            if !is_within {
                read(i, &mut out);
            }
        }
        out
    }
}

#[cfg(test)]
thread_local! {
    /// How many vertices [`Part::exact`] has read.
    static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many places [`Instance::place_number`] has looked at.
    static PLACES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A scene that was added to another one with [`Scene3dData::append`].
///
/// What replaces the meshes of an instance calls [`Scene3dData::instance_replaced`].
#[derive(Debug, Clone)]
pub(super) struct Instance {
    /// Where it is, in double precision: the transforms of the meshes are made from it each time, so
    /// that moving it about adds up no rounding.
    pub placement: Transform,
    /// The same as a pose. `None` when it is scaled or mirrored.
    pub pose: Option<Pose>,
    /// Where its handles are, in its own frame.
    pub pivot: V3,
    /// Where it was before a gesture that has not ended, while it is shown elsewhere. A scene that is
    /// made from this one has it too, and so tells a preview from a place.
    pub settled: Option<(Transform, Pose)>,
    /// Which geometry it has. Moving it keeps this.
    pub revision: u64,
    pub parts: Arc<HashMap<MeshId, Part>>,
    /// The side each component is mounted on before the instance is turned.
    pub sides: Arc<HashMap<usize, Side>>,
    /// The box of the appended scene.
    pub bounds: Box3,
    /// [`Scene3dData::origin`] and [`Scene3dData::thickness`] of the appended scene.
    pub origin: [f32; 2],
    pub thickness: f32,
}

/// A scene from which meshes were left out ([`Scene3dData::filtered`]), as it was with them. It keeps
/// its bounds.
#[derive(Debug, Clone)]
pub(super) struct Whole {
    pub arrangement: u64,
    pub bounds: Box3,
    /// The box of instance 0, which stays where it is.
    pub own: Box3,
    /// What lies on the laminates of instance 0.
    pub coats: Arc<HashMap<MeshId, Coats>>,
}

/// The eight corners of a box. The bits of the place of a corner tell the axes on which it is high.
pub fn corners<T: Copy>(low: [T; 3], high: [T; 3]) -> [[T; 3]; 8] {
    std::array::from_fn(|i| [0, 1, 2].map(|k| if i >> k & 1 == 0 { low[k] } else { high[k] }))
}

/// The box around boxes, of which some may be empty.
pub fn joined<'a>(boxes: impl IntoIterator<Item = &'a Box3>) -> Box3 {
    boxes.into_iter().fold(EMPTY_BOX, |mut all, b| {
        join(&mut all, b);
        all
    })
}

/// The box around a box that a transform turned.
fn turned(b: &Box3, by: &[f32; 16]) -> Box3 {
    let mut out = EMPTY_BOX;
    if b.0[0] > b.1[0] {
        return out;
    }
    for p in corners(b.0, b.1) {
        grow(&mut out, apply(by, p));
    }
    out
}

/// As [`turned`] for a box that is not empty, by its middle and its half sides in place of its corners.
fn around((low, high): &Box3, by: &[f32; 16]) -> Box3 {
    let middle = apply(by, [0, 1, 2].map(|k| f32::midpoint(low[k], high[k])));
    let half = [0, 1, 2].map(|k| (high[k] - low[k]) / 2.0);
    let reach = [0, 1, 2]
        .map(|i| by[i].abs() * half[0] + by[4 + i].abs() * half[1] + by[8 + i].abs() * half[2]);
    let end = |sign: f32| [0, 1, 2].map(|i| middle[i] + sign * reach[i]);
    (end(-1.0), end(1.0))
}

/// Makes a box hold another one, which may be empty.
pub fn join(b: &mut Box3, other: &Box3) {
    if other.0[0] <= other.1[0] {
        grow(b, other.0);
        grow(b, other.1);
    }
}

/// From where to where a box reaches along a direction, from the origin.
pub fn extent((low, high): &Box3, along: V3) -> [f64; 2] {
    [false, true].map(|far| {
        (0..3).fold(0.0, |sum, k| {
            let v = if (along[k] > 0.0) == far { high } else { low };
            sum + along[k] * f64::from(v[k])
        })
    })
}

/// The box around the vertices.
pub(super) fn exact(mesh: &CpuMesh, by: &[f32; 16]) -> Box3 {
    let mut out = EMPTY_BOX;
    for p in mesh.positions() {
        grow(&mut out, apply(by, p));
    }
    out
}

/// The side a part is seen on after its board was turned by a placement.
pub(super) fn seen_side(side: Side, placement: &Transform) -> Side {
    let is_over = placement.matrix()[10] < 0.0;
    match (side, is_over) {
        (Side::Top, true) => Side::Bottom,
        (Side::Bottom, true) => Side::Top,
        (side, false) => side,
    }
}

impl Scene3dData {
    /// The instances: 0 when the scene has a board or bodies of its own, then those added with
    /// [`Self::append`].
    pub fn instances(&self) -> Vec<u32> {
        let own = self.meshes.iter().any(|m| m.id.instance == 0);
        let own = own.then_some(0).into_iter();
        own.chain(self.instances.keys().copied()).collect()
    }

    /// Names where all instances are. What was made in coordinates of the scene is right only while this
    /// is the same.
    pub fn arrangement(&self) -> u64 {
        self.arrangement
    }

    /// Where an instance is. Instance 0 is always at the origin. `None` for one that is not there, or
    /// that was added with a transform that scales or mirrors.
    pub fn instance_pose(&self, instance: u32) -> Option<Pose> {
        match self.instances.get(&instance) {
            Some(i) => i.pose,
            None => self.instance_revision(instance).map(|_| Pose::default()),
        }
    }

    /// Where an instance rests: its pose, or the one it had before the gesture that shows it elsewhere
    /// now. A host that saves the scene of a view in the middle of a gesture saves these.
    pub fn settled_pose(&self, instance: u32) -> Option<Pose> {
        let before = self.before_gesture(instance).map(|(_, pose)| pose);
        before.or_else(|| self.instance_pose(instance))
    }

    /// The place before the gesture that shows an instance elsewhere.
    #[doc(hidden)]
    pub fn before_gesture(&self, instance: u32) -> Option<(Transform, Pose)> {
        self.instances.get(&instance)?.settled
    }

    /// Which geometry an instance has: the revision of the scene that was added. Moving any instance
    /// keeps it. `None` for one that is not there.
    pub fn instance_revision(&self, instance: u32) -> Option<u64> {
        if let Some(i) = self.instances.get(&instance) {
            return Some(i.revision);
        }
        let own = instance == 0 && self.meshes.iter().any(|m| m.id.instance == 0);
        own.then(|| self.own_revision.unwrap_or(self.revision))
    }

    /// The transform of an instance into the scene.
    pub fn instance_transform(&self, instance: u32) -> Transform {
        let found = self.instances.get(&instance);
        found.map_or(Transform::IDENTITY, |i| i.placement)
    }

    /// The board point at the origin of an instance's own frame and the thickness of the board, in
    /// millimetres. Both are 0 for a body that is no board. `None` for an instance that is not there.
    pub fn instance_board(&self, instance: u32) -> Option<([f32; 2], f32)> {
        if let Some(i) = self.instances.get(&instance) {
            return Some((i.origin, i.thickness));
        }
        // A board without a mesh is there as long as nothing else is.
        let is_own = instance == 0
            && (self.instances.is_empty() || self.instance_revision(instance).is_some());
        is_own.then_some((self.origin, self.thickness))
    }

    /// Converts a scene point to millimetres of the board of an instance (X, Y) and the height above the
    /// middle of that board (Z), where the instance is now. `None` for one that is not there.
    pub fn to_board_of(&self, instance: u32, p: V3) -> Option<V3> {
        let ([x, y], _) = self.instance_board(instance)?;
        let own = self.instance_transform(instance).inverse().point(p);
        Some(add(own, [x.into(), y.into(), 0.0]))
    }

    /// Converts millimetres of the board of an instance and the height above its middle to a scene point.
    /// `None` for an instance that is not there.
    pub fn from_board_of(&self, instance: u32, p: V3) -> Option<V3> {
        let ([x, y], _) = self.instance_board(instance)?;
        let own = sub(p, [x.into(), y.into(), 0.0]);
        Some(self.instance_transform(instance).point(own))
    }

    /// The transform of a mesh into the frame of its instance.
    pub(crate) fn place_in_instance(&self, mesh: &CpuMesh) -> Transform {
        let own = || {
            let instance = self.instances.get(&mesh.id.instance)?;
            instance.parts.get(&mesh.id).map(|p| p.transform)
        };
        let matrix = if mesh.id.instance == 0 {
            // The meshes of the scene's own board are in the scene as they are.
            (mesh.component.is_some()).then_some(mesh.transform)
        } else {
            own()
        };
        matrix
            .and_then(|m| Transform::new(m.map(f64::from)).ok())
            .unwrap_or_default()
    }

    /// The least and the greatest corner in the scene of the meshes that it has of an instance. `None` when it
    /// has none with a corner. In the middle of a drag the box can be a little larger than the meshes.
    pub fn instance_bounds(&self, instance: u32) -> Option<([f32; 3], [f32; 3])> {
        let own = self.meshes.iter().filter(|m| m.id.instance == instance);
        Some(joined(own.map(|m| &m.bounds))).filter(|b| b.0[0] <= b.1[0])
    }

    /// The same in the frame of the instance, as the scene that was added had it: moving changes nothing.
    /// Meshes that were left out since count too.
    pub fn instance_own_bounds(&self, instance: u32) -> Option<([f32; 3], [f32; 3])> {
        Some(self.instance_box(instance)).filter(|b| b.0[0] <= b.1[0])
    }

    /// The box of an instance in its own frame.
    pub(super) fn instance_box(&self, instance: u32) -> Box3 {
        if let Some(i) = self.instances.get(&instance) {
            return i.bounds;
        }
        let own = self.meshes.iter().filter(|m| m.id.instance == instance);
        joined(own.map(|m| &m.bounds))
    }

    /// What to remember of this scene when meshes are left out.
    pub(super) fn whole(&self) -> Whole {
        self.whole.clone().unwrap_or_else(|| Whole {
            arrangement: self.arrangement,
            bounds: self.bounds,
            own: self.instance_box(0),
            coats: Arc::new(self.own_coats()),
        })
    }

    /// The bounds that the scene has now are those with the meshes that were left out.
    pub(super) fn bounds_changed(&mut self) {
        if let Some(whole) = &mut self.whole {
            (whole.arrangement, whole.bounds) = (self.arrangement, self.bounds);
        }
    }

    /// The box around all meshes, those that were left out too.
    fn all_bounds(&self) -> Box3 {
        let mut all = joined(self.meshes.iter().map(|m| &m.bounds));
        let Some(whole) = &self.whole else {
            return all;
        };
        if whole.arrangement == self.arrangement {
            return whole.bounds;
        }
        join(&mut all, &whole.own);
        let shown: HashSet<MeshId> = self.meshes.iter().map(|m| m.id).collect();
        for instance in self.instances.values() {
            let place = m32(instance.placement.matrix());
            for (_, part) in instance.parts.iter().filter(|(id, _)| !shown.contains(id)) {
                join(&mut all, &turned(&part.bounds, &place));
            }
        }
        all
    }

    /// Moves an instance. Its geometry, its [`Self::instance_revision`] and the revision of the scene
    /// stay, so features keep their names and values on surfaces go along.
    ///
    /// # Errors
    /// [`AssemblyError::UnknownInstance`], [`AssemblyError::Fixed`] for instance 0,
    /// [`AssemblyError::NotRigid`] for one that was added with a scale, and
    /// [`AssemblyError::Range`] when a number is not finite or too large to be drawn.
    pub fn set_instance_pose(&mut self, instance: u32, pose: Pose) -> Result<(), AssemblyError> {
        if !pose.is_usable() {
            return Err(AssemblyError::Range);
        }
        let placement = pose.transform().map_err(|_| AssemblyError::Range)?;
        self.place_instance(instance, placement, pose, true)
    }

    /// Sets what an instance is turned about by hand and where its handles are, in its own frame. It is the
    /// origin at first, in the middle of a board. The pose stays that of the origin. It belongs to the
    /// instance: it goes along with moves, other models and `filtered`, and another scene has its own.
    ///
    /// # Errors
    /// [`AssemblyError::UnknownInstance`], [`AssemblyError::Fixed`] for instance 0, and
    /// [`AssemblyError::Range`] when a number is not finite.
    pub fn set_instance_pivot(&mut self, instance: u32, pivot: V3) -> Result<(), AssemblyError> {
        self.instance_revision(instance)
            .ok_or(AssemblyError::UnknownInstance)?;
        let found = self.instances.get_mut(&instance);
        let found = found.ok_or(AssemblyError::Fixed)?;
        if !pivot.iter().all(|v| v.is_finite()) {
            return Err(AssemblyError::Range);
        }
        found.pivot = pivot;
        Ok(())
    }

    /// The pivot of an instance in its own frame ([`Self::set_instance_pivot`]). `None` for one that is
    /// not there.
    pub fn instance_pivot(&self, instance: u32) -> Option<V3> {
        self.instance_revision(instance)?;
        let found = self.instances.get(&instance);
        Some(found.map_or([0.0; 3], |i| i.pivot))
    }

    /// Brings the table up to date after other meshes were put in place of some of an instance. `before`
    /// are the meshes of the scene as it was; each new one is at the place of one of them. Features found
    /// before are stale then.
    pub(super) fn instance_replaced(&mut self, instance: u32, before: &[CpuMesh]) {
        if instance == 0 {
            self.own_revision = Some(next_generation());
        }
        let Some(changed) = self.instances.get_mut(&instance) else {
            return;
        };
        let bits = |m: &CpuMesh| m.transform.map(f32::to_bits);
        let own = |m: &&CpuMesh| m.id.instance == instance;
        let places: HashMap<_, _> = (before.iter().filter(own))
            .filter_map(|m| Some((bits(m), changed.parts.get(&m.id)?.transform)))
            .collect();
        let known = Arc::clone(&changed.parts);
        let coats_before = |id: &MeshId| known.get(id).map_or([0.0; 2], |p| p.coats);
        // Those that were left out of the scene stay.
        let shown: HashSet<MeshId> = before.iter().map(|m| m.id).collect();
        let mut parts = HashMap::clone(&changed.parts);
        parts.retain(|id, _| !shown.contains(id));
        changed.bounds = joined(parts.values().map(|p| &p.bounds));
        for mesh in self.meshes.iter().filter(own) {
            let Some(transform) = places.get(&bits(mesh)).copied() else {
                continue;
            };
            let bounds = exact(mesh, &transform);
            join(&mut changed.bounds, &bounds);
            // Only the models of components are replaced, which have none.
            let coats = coats_before(&mesh.id);
            parts.insert(mesh.id, Part::new(transform, bounds, coats));
        }
        changed.parts = Arc::new(parts);
        changed.revision = next_generation();
    }

    /// Whether an instance can be moved.
    #[doc(hidden)]
    pub fn movable(&self, instance: u32) -> Result<Pose, AssemblyError> {
        self.instance_revision(instance)
            .ok_or(AssemblyError::UnknownInstance)?;
        let instance = self.instances.get(&instance).ok_or(AssemblyError::Fixed)?;
        instance.pose.ok_or(AssemblyError::NotRigid)
    }

    /// [`Self::set_instance_pose`] with the matrix of the pose. Without `is_settled` it is a step of a
    /// gesture: the scene keeps where the instance was, and the boxes of the meshes need not be the
    /// smallest ones, which depend on every vertex.
    #[doc(hidden)]
    pub fn place_instance(
        &mut self,
        instance: u32,
        placement: Transform,
        pose: Pose,
        is_settled: bool,
    ) -> Result<(), AssemblyError> {
        self.movable(instance)?;
        let Some(moved) = self.instances.get_mut(&instance) else {
            return Err(AssemblyError::UnknownInstance);
        };
        let number = moved.place_number(instance);
        let before = moved.pose.map(|pose| (moved.placement, pose));
        moved.settled = if is_settled {
            None
        } else {
            moved.settled.or(before)
        };
        moved.placement = placement;
        moved.pose = Some(pose);
        let after = moved.place_number(instance);
        self.arrangement = (self.arrangement).wrapping_sub(number).wrapping_add(after);
        let (parts, sides) = (Arc::clone(&moved.parts), Arc::clone(&moved.sides));
        let mut components = BTreeSet::new();
        for mesh in &mut self.meshes {
            let Some(part) = (mesh.id.instance == instance)
                .then(|| parts.get(&mesh.id))
                .flatten()
            else {
                continue;
            };
            mesh.transform = m32(&mul(placement.matrix(), &part.transform.map(f64::from)));
            mesh.bounds = if is_settled {
                part.exact(mesh, &mesh.transform)
            } else {
                turned(&part.bounds, &m32(placement.matrix()))
            };
            components.extend(mesh.component);
        }
        for component in &components {
            self.components.insert(*component, EMPTY_BOX);
        }
        for mesh in &self.meshes {
            let id = mesh.component.filter(|c| components.contains(c));
            if let Some(bounds) = id.and_then(|c| self.components.get_mut(&c)) {
                join(bounds, &mesh.bounds);
            }
        }
        for (component, side) in &*sides {
            self.sides.insert(*component, seen_side(*side, &placement));
        }
        self.bounds = self.all_bounds();
        self.generation = next_generation();
        Ok(())
    }
}

impl Instance {
    /// A number for where the instance is. The sum over all instances is that of the arrangement: the same
    /// places give the same number, so what was made for an arrangement is right again when a drag is
    /// cancelled or undone, and moving one instance does not look at the others.
    pub fn place_number(&self, number: u32) -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        #[cfg(test)]
        PLACES.set(PLACES.get() + 1);
        let mut hasher = std::hash::DefaultHasher::new();
        number.hash(&mut hasher);
        // A host appends with a matrix of its own, whose last bits those of the same pose need not be.
        let same = |p: Pose| p.transform().ok().and_then(|t| Pose::from_transform(&t));
        let bits = |v: &f64| (v + 0.0).to_bits();
        match self.pose.map(|p| same(p).unwrap_or(p)) {
            Some(pose) => [pose.position, pose.rotation]
                .as_flattened()
                .iter()
                .for_each(|v| bits(v).hash(&mut hasher)),
            None => self.placement.matrix().map(|v| bits(&v)).hash(&mut hasher),
        }
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcb_scene3d::Material;
    use pcb_scene3d::mesh::{Mesh, circle};

    #[test]
    fn a_box_reaches_along_a_slanted_direction_from_one_corner_to_the_opposite() {
        let along = [0.5, -2.0, 0.0];
        let of = |[x, y, _]: [f64; 3]| 0.5 * x - 2.0 * y;
        let (low, high) = ([1.0, 2.0, 3.0], [5.0, 3.0, 9.0]);
        assert_eq!(
            extent(&(low, high), along),
            [of([1.0, 3.0, 3.0]), of([5.0, 2.0, 9.0])]
        );
    }

    /// PV-ASM-1.4
    #[test]
    fn a_moved_part_has_its_smallest_box_without_reading_all_its_vertices() {
        let mut body = Mesh::new("post", 0);
        for i in 0..40 {
            let ring = circle([0.0, 0.0], 3.0 + f64::from(i % 7), 100);
            body.prism(&[ring], f64::from(i), f64::from(i) + 0.8);
        }
        let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.7, 1.0], 0.5, 0.5);
        let part = Scene3dData::from_meshes([(body, metal)]);
        let all = part.meshes[0].positions().len();
        let mut scene = Scene3dData::default();
        (scene.append(&part, &Transform::IDENTITY, 1, 0)).unwrap();
        let mut move_to = |position, rotation| {
            READ.set(0);
            let pose = Pose { position, rotation };
            scene.set_instance_pose(1, pose).unwrap();
            let mesh = &scene.meshes[0];
            assert_eq!(mesh.bounds, exact(mesh, &mesh.transform), "{pose:?}");
            READ.get()
        };
        assert!(move_to([0.0; 3], [5.0, 0.0, 0.0]) >= all, "once");
        for i in 0..50_i32 {
            let f = f64::from(i);
            let read = move_to([f, -2.0 * f, 0.3 * f], [f * 7.3, f * 11.9, f * -3.1]);
            assert!(read < all / 2, "{read} of {all} at {i}");
        }
    }

    /// PV-V3D-2.10
    #[test]
    fn putting_many_instances_together_looks_at_each_place_once() {
        let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.7, 1.0], 0.5, 0.5);
        let body = Mesh::block("a", [0.0; 3], [1.0, 1.0, 1.0]);
        let part = Scene3dData::from_meshes([(body, metal)]);
        let place = |i: u32| {
            let at = Pose::at([f64::from(i) * 2.0, 0.0, 0.0]);
            at.transform().unwrap()
        };
        PLACES.set(0);
        let all = (1..=300).map(|i| (i, &part, place(i)));
        let mut scene = Scene3dData::assembled(all).unwrap();
        assert_eq!(PLACES.get(), 300);
        // One after the other gives the same arrangement, in any order, and so does a move and back.
        let mut other = Scene3dData::default();
        for i in (1..=300).rev() {
            other.append(&part, &place(i), i, 0).unwrap();
        }
        assert_eq!(other.arrangement(), scene.arrangement());
        assert_eq!(other.bounds, scene.bounds);
        let (before, start) = (scene.arrangement(), scene.instance_pose(7).unwrap());
        PLACES.set(0);
        (scene.set_instance_pose(7, Pose::at([0.0, 5.0, 0.0]))).unwrap();
        assert_eq!(PLACES.get(), 2, "before and after");
        assert_ne!(scene.arrangement(), before);
        scene.set_instance_pose(7, start).unwrap();
        assert_eq!(scene.arrangement(), before);
    }
}
