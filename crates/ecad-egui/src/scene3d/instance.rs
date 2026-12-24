//! Where the instances of an assembly are, and moving them without touching their geometry.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ecad_field::Transform;
use ecad_model::layer::Side;
use pcb_scene3d::math::{apply, mul};

use super::{CpuMesh, EMPTY_BOX, MeshId, Scene3dData, grow, m32, next_generation};
use crate::assembly::{AssemblyError, Pose};

type Box3 = ([f32; 3], [f32; 3]);

/// A mesh as the appended scene had it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Part {
    pub transform: [f32; 16],
    pub bounds: Box3,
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
    /// Which geometry it has. Moving it keeps this.
    pub revision: u64,
    pub parts: Arc<HashMap<MeshId, Part>>,
    /// The side each component is mounted on before the instance is turned.
    pub sides: Arc<HashMap<usize, Side>>,
    /// The box of the appended scene.
    pub bounds: Box3,
}

/// The box around a box that a transform turned.
fn turned(b: &Box3, by: &[f32; 16]) -> Box3 {
    let mut out = EMPTY_BOX;
    if b.0[0] > b.1[0] {
        return out;
    }
    for corner in 0..8 {
        let p = std::array::from_fn(|k| if corner >> k & 1 == 0 { b.0[k] } else { b.1[k] });
        grow(&mut out, apply(by, p));
    }
    out
}

/// Makes a box hold another one, which may be empty.
pub(super) fn join(b: &mut Box3, other: &Box3) {
    if other.0[0] <= other.1[0] {
        grow(b, other.0);
        grow(b, other.1);
    }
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
    pub(crate) fn arrangement(&self) -> u64 {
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
    pub(crate) fn instance_transform(&self, instance: u32) -> Transform {
        let found = self.instances.get(&instance);
        found.map_or(Transform::IDENTITY, |i| i.placement)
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

    /// The box of a mesh in the frame of its instance.
    pub(crate) fn box_in_instance(&self, mesh: &CpuMesh) -> Box3 {
        let instance = self.instances.get(&mesh.id.instance);
        let part = instance.and_then(|i| i.parts.get(&mesh.id));
        part.map_or(mesh.bounds, |p| p.bounds)
    }

    /// The box of an instance in its own frame.
    pub(super) fn instance_box(&self, instance: u32) -> Box3 {
        if let Some(i) = self.instances.get(&instance) {
            return i.bounds;
        }
        let own = self.meshes.iter().filter(|m| m.id.instance == instance);
        own.fold(EMPTY_BOX, |mut b, m| {
            join(&mut b, &m.bounds);
            b
        })
    }

    /// Moves an instance. Its geometry, its [`Self::instance_revision`] and the revision of the scene
    /// stay, so features keep their names and values on surfaces go along.
    ///
    /// # Errors
    /// [`AssemblyError::UnknownInstance`], [`AssemblyError::Fixed`] for instance 0,
    /// [`AssemblyError::NotRigid`] for one that was added with a scale, and
    /// [`AssemblyError::Range`] when a number is not finite.
    pub fn set_instance_pose(&mut self, instance: u32, pose: Pose) -> Result<(), AssemblyError> {
        let placement = pose.transform().map_err(|_| AssemblyError::Range)?;
        self.place_instance(instance, placement, pose, true)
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
        let mut parts = HashMap::new();
        changed.bounds = EMPTY_BOX;
        for mesh in self.meshes.iter().filter(own) {
            let Some(transform) = places.get(&bits(mesh)).copied() else {
                continue;
            };
            let bounds = exact(mesh, &transform);
            join(&mut changed.bounds, &bounds);
            parts.insert(mesh.id, Part { transform, bounds });
        }
        changed.parts = Arc::new(parts);
        changed.revision = next_generation();
    }

    /// Whether an instance can be moved.
    pub(super) fn movable(&self, instance: u32) -> Result<Pose, AssemblyError> {
        self.instance_revision(instance)
            .ok_or(AssemblyError::UnknownInstance)?;
        let instance = self.instances.get(&instance).ok_or(AssemblyError::Fixed)?;
        instance.pose.ok_or(AssemblyError::NotRigid)
    }

    /// [`Self::set_instance_pose`] with the matrix of the pose. Without `tight` the boxes of the meshes
    /// need not be the smallest ones: those depend on every vertex, too much for each step of a drag.
    pub(super) fn place_instance(
        &mut self,
        instance: u32,
        placement: Transform,
        pose: Pose,
        tight: bool,
    ) -> Result<(), AssemblyError> {
        self.movable(instance)?;
        let Some(moved) = self.instances.get_mut(&instance) else {
            return Err(AssemblyError::UnknownInstance);
        };
        moved.placement = placement;
        moved.pose = Some(pose);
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
            mesh.bounds = if tight {
                exact(mesh, &mesh.transform)
            } else {
                turned(&part.bounds, &m32(placement.matrix()))
            };
            components.extend(mesh.component);
        }
        for component in &components {
            self.components.insert(*component, EMPTY_BOX);
        }
        self.bounds = EMPTY_BOX;
        for mesh in &self.meshes {
            join(&mut self.bounds, &mesh.bounds);
            let id = mesh.component.filter(|c| components.contains(c));
            if let Some(bounds) = id.and_then(|c| self.components.get_mut(&c)) {
                join(bounds, &mesh.bounds);
            }
        }
        for (component, side) in &*sides {
            self.sides.insert(*component, seen_side(*side, &placement));
        }
        self.arrangement = arrangement(&self.instances);
        self.generation = next_generation();
        Ok(())
    }
}

/// A number for where all instances are. The same places give the same number, so what was made for
/// an arrangement is right again when a drag is cancelled.
pub(super) fn arrangement(instances: &BTreeMap<u32, Instance>) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::hash::DefaultHasher::new();
    for (number, instance) in instances {
        number.hash(&mut hasher);
        instance
            .placement
            .matrix()
            .map(f64::to_bits)
            .hash(&mut hasher);
    }
    hasher.finish()
}
