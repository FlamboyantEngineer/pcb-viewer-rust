//! Keeping a scene for later, where the files that it was made from are not at hand.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use ecad_field::{Transform, V3};
use ecad_model::layer::Side;
use pcb_scene3d::SnapshotError;
use pcb_scene3d::loaders::ModelError;
use pcb_scene3d::math::mul;

use super::coats::Coats;
use super::data::seen_revision;
use super::instance::{Instance, Part, Whole, exact, join, joined, seen_side};
use super::{
    BufferKey, CpuMesh, EMPTY_BOX, MeshId, Scene3dData, SceneLayer, Surface, m32, next_generation,
};
use crate::assembly::Pose;

type Box3 = ([f32; 3], [f32; 3]);

/// How far the matrix of a placement may be from that of its pose.
const SAME_PLACE: f64 = 1e-5;

/// A [`Scene3dData`] as plain data, to be saved in a file that the host chooses. It needs neither the boards nor
/// the models that the scene was made from, and holds nothing of a window or a graphics card.
///
/// [`Scene3dData::snapshot`] makes it and [`Self::restore`] gives the scene again: the same names, places,
/// colors and revisions. The feature `serde` writes and reads all of it. A format has to keep every bit
/// of an `f64`, as `serde_json` does with its feature `float_roundtrip`, and has no need of infinity.
///
/// What a view shows of the scene is a [`SceneState`](super::SceneState) beside it. Fields, materials, net
/// names and features that a host gave stay with the host.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SceneSnapshot {
    /// The form of the snapshot, [`Self::SCHEMA`] when it is made.
    pub schema: u32,
    /// The vertices and triangles, each once however many meshes have them.
    pub geometry: Vec<SavedGeometry>,
    /// The meshes, in the order of [`Scene3dData::meshes`].
    pub meshes: Vec<SavedMesh>,
    /// [`Scene3dData::origin`].
    pub origin: [f32; 2],
    /// [`Scene3dData::thickness`].
    pub thickness: f32,
    /// [`Scene3dData::bounds`], `None` when there is nothing in the scene.
    pub bounds: Option<Box3>,
    /// [`Scene3dData::revision`].
    pub revision: u64,
    /// The revision of what is instance 0, when others were added to it.
    pub own_revision: Option<u64>,
    /// The side of each component of instance 0.
    pub sides: Vec<(usize, Side)>,
    /// [`Scene3dData::missing_models`].
    pub missing_models: Vec<SavedMissing>,
    /// What was added with [`Scene3dData::append`].
    pub instances: Vec<SavedInstance>,
    /// What is known of the meshes that were left out ([`Scene3dData::filtered`]). `None` for a whole scene.
    pub left_out: Option<SavedRest>,
}

/// Vertices and triangles in a frame of their own.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SavedGeometry {
    /// [`CpuMesh::vertices`]: a place and a normal for each vertex.
    #[cfg_attr(feature = "serde", serde(with = "shared"))]
    pub vertices: Arc<[f32]>,
    /// [`CpuMesh::indices`]: three for each triangle.
    #[cfg_attr(feature = "serde", serde(with = "shared"))]
    pub indices: Arc<[u32]>,
}

/// A [`CpuMesh`] with the number of its geometry.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SavedMesh {
    /// [`CpuMesh::id`]. No two meshes have the same.
    pub id: MeshId,
    /// [`CpuMesh::name`].
    pub name: String,
    /// [`CpuMesh::pin`]. A snapshot from before there were any has none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub pin: Option<String>,
    /// Its place in [`SceneSnapshot::geometry`].
    pub geometry: usize,
    /// [`CpuMesh::color`].
    pub color: [f32; 4],
    /// [`CpuMesh::surface`].
    pub surface: Surface,
    /// [`CpuMesh::metallic`].
    pub metallic: f32,
    /// [`CpuMesh::roughness`].
    pub roughness: f32,
    /// [`CpuMesh::transform`]. That of a [`SavedPart`] is made again from the place of its instance.
    pub transform: [f32; 16],
    /// [`CpuMesh::component`].
    pub component: Option<usize>,
    /// [`CpuMesh::layer`].
    pub layer: SceneLayer,
    /// [`CpuMesh::requires`].
    pub requires: Option<SceneLayer>,
}

/// A model that the scene does without.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SavedMissing {
    /// Its path or name.
    pub name: String,
    /// [`ModelError::code`] of [`Scene3dData::missing_reason`].
    pub reason: Option<String>,
}

/// An instance, where it rests: a gesture that has not ended is left out.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct SavedInstance {
    /// Its number, which is not 0.
    pub instance: u32,
    /// [`Scene3dData::instance_transform`], column by column.
    pub placement: [f64; 16],
    /// [`Scene3dData::instance_pose`], with the angles that it was given.
    pub pose: Option<Pose>,
    /// [`Scene3dData::instance_pivot`].
    pub pivot: V3,
    /// [`Scene3dData::instance_revision`].
    pub revision: u64,
    /// [`Scene3dData::instance_own_bounds`].
    pub bounds: Option<Box3>,
    /// The board point at its origin, of [`Scene3dData::instance_board`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub origin: [f32; 2],
    /// The thickness of its board, of [`Scene3dData::instance_board`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub thickness: f32,
    /// The side of each component before the instance is turned, by its number in the scene.
    pub sides: Vec<(usize, Side)>,
    /// Its meshes, also those that were left out of the scene.
    pub parts: Vec<SavedPart>,
}

/// A mesh in the frame of its instance.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SavedPart {
    /// The mesh.
    pub id: MeshId,
    /// From the frame of the mesh into that of the instance.
    pub transform: [f32; 16],
    /// Its box in the frame of the instance.
    pub bounds: Option<Box3>,
    /// How thick copper and mask lie on its bottom and its top when it is a laminate, in millimetres.
    pub coats: [f64; 2],
}

/// What is known of the meshes of instance 0 that were left out.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SavedRest {
    /// The box of instance 0 with them.
    pub bounds: Option<Box3>,
    /// How thick copper and mask lie on the bottom and the top of each laminate, in millimetres.
    pub coats: Vec<(MeshId, [f64; 2])>,
}

/// Numbers that several meshes have, as a list.
#[cfg(feature = "serde")]
mod shared {
    use std::sync::Arc;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, T: Serialize>(
        numbers: &Arc<[T]>,
        to: S,
    ) -> Result<S::Ok, S::Error> {
        numbers.as_ref().serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        from: D,
    ) -> Result<Arc<[T]>, D::Error> {
        Vec::deserialize(from).map(Arc::from)
    }
}

/// An empty box is infinite, which many formats cannot say.
fn filled(bounds: Box3) -> Option<Box3> {
    (bounds.0[0] <= bounds.1[0]).then_some(bounds)
}

/// In the order of the names, so that the same scene is always saved in the same way.
fn sorted<K: Ord + Copy, V>(all: impl Iterator<Item = (K, V)>) -> Vec<(K, V)> {
    let mut all: Vec<_> = all.collect();
    all.sort_by_key(|(key, _)| *key);
    all
}

impl Scene3dData {
    /// The scene as plain data. Vertices and triangles are shared with it and not copied.
    ///
    /// # Errors
    ///
    /// What [`SceneSnapshot::restore`] would find: numbers that are not finite, triangles without their
    /// corners, or two meshes with one name. Only a scene whose meshes a host has made or changed
    /// itself can have these.
    pub fn snapshot(&self) -> Result<SceneSnapshot, SnapshotError> {
        let mut scene = self.clone();
        let moving = self.instances.iter();
        for (instance, (placement, pose)) in moving.filter_map(|(n, i)| Some((*n, i.settled?))) {
            // It was there before, so it can be there again.
            let _ = scene.place_instance(instance, placement, pose, true);
        }
        let mut geometry = Vec::new();
        let mut known = HashMap::new();
        let mut saved = |mesh: &CpuMesh| {
            *known.entry(BufferKey::of(mesh)).or_insert_with(|| {
                geometry.push(SavedGeometry {
                    vertices: Arc::clone(&mesh.vertices),
                    indices: Arc::clone(&mesh.indices),
                });
                geometry.len() - 1
            })
        };
        let meshes = scene.meshes.iter().map(|mesh| SavedMesh {
            id: mesh.id,
            name: mesh.name.to_string(),
            pin: mesh.pin.as_deref().map(str::to_owned),
            geometry: saved(mesh),
            color: mesh.color,
            surface: mesh.surface,
            metallic: mesh.metallic,
            roughness: mesh.roughness,
            transform: mesh.transform,
            component: mesh.component,
            layer: mesh.layer,
            requires: mesh.requires,
        });
        let meshes = meshes.collect();
        let placed: HashSet<usize> = (scene.instances.values())
            .flat_map(|i| i.sides.keys().copied())
            .collect();
        let own = scene.sides.iter().filter(|(c, _)| !placed.contains(c));
        let missing = scene.missing_models.iter().map(|name| SavedMissing {
            name: name.clone(),
            reason: scene.missing_reason(name).map(ModelError::code),
        });
        let snapshot = SceneSnapshot {
            schema: SceneSnapshot::SCHEMA,
            geometry,
            meshes,
            origin: scene.origin,
            thickness: scene.thickness,
            bounds: filled(scene.bounds),
            revision: scene.revision,
            own_revision: scene.own_revision,
            sides: sorted(own.map(|(c, side)| (*c, *side))),
            missing_models: missing.collect(),
            instances: (scene.instances.iter())
                .map(|(number, instance)| SavedInstance::of(*number, instance))
                .collect(),
            left_out: scene.whole.as_ref().map(|whole| SavedRest {
                bounds: filled(whole.own),
                coats: sorted(whole.coats.iter().map(|(id, coats)| (*id, *coats))),
            }),
        };
        snapshot.check()?;
        Ok(snapshot)
    }
}

impl SavedInstance {
    fn of(number: u32, instance: &Instance) -> Self {
        let parts = sorted(instance.parts.iter().map(|(id, part)| (*id, part)));
        let parts = parts.into_iter().map(|(id, part)| SavedPart {
            id,
            transform: part.transform,
            bounds: filled(part.bounds),
            coats: part.coats,
        });
        Self {
            instance: number,
            placement: *instance.placement.matrix(),
            pose: instance.pose,
            pivot: instance.pivot,
            revision: instance.revision,
            bounds: filled(instance.bounds),
            origin: instance.origin,
            thickness: instance.thickness,
            sides: sorted(instance.sides.iter().map(|(c, side)| (*c, *side))),
            parts: parts.collect(),
        }
    }

    fn check(&self) -> Result<(), SnapshotError> {
        if self.instance == 0 {
            return Err(SnapshotError::Contradiction("instance 0 is not placed"));
        }
        self.place()?;
        finite(self.pivot, "the pivot of an instance")?;
        let size = [self.origin[0], self.origin[1], self.thickness];
        finite(size, "the origin or the thickness of a board")?;
        boxed(self.bounds)?;
        let mut names = HashSet::new();
        for part in &self.parts {
            finite(part.transform, "the place of a part")?;
            finite(part.coats, "the thickness of a coating")?;
            boxed(part.bounds)?;
            if part.id.instance != self.instance || !names.insert(part.id) {
                return Err(SnapshotError::Contradiction(
                    "the parts of an instance do not have names of their own",
                ));
            }
        }
        Ok(())
    }

    /// The placement and the pose, which have to be the same place.
    fn place(&self) -> Result<(Transform, Option<Pose>), SnapshotError> {
        finite(self.placement, "the place of an instance")?;
        let wrong = SnapshotError::Contradiction("an instance is at no possible place");
        let placement = Transform::new(self.placement).map_err(|_| wrong)?;
        let Some(pose) = self.pose else {
            return Ok((placement, Pose::from_transform(&placement)));
        };
        if !pose.is_usable() {
            return Err(wrong);
        }
        let same = pose.transform().map_err(|_| wrong)?;
        let pairs = placement.matrix().iter().zip(same.matrix());
        let is_there = pairs
            .into_iter()
            .all(|(a, b)| (a - b).abs() <= SAME_PLACE * a.abs().max(1.0));
        is_there
            .then_some((placement, Some(pose)))
            .ok_or(SnapshotError::Contradiction(
                "the matrix and the pose of an instance are two places",
            ))
    }

    fn restored(self) -> Result<Instance, SnapshotError> {
        let (placement, pose) = self.place()?;
        let parts = self.parts.into_iter().map(|part| {
            let bounds = part.bounds.unwrap_or(EMPTY_BOX);
            (part.id, Part::new(part.transform, bounds, part.coats))
        });
        Ok(Instance {
            placement,
            pose,
            pivot: self.pivot,
            settled: None,
            revision: self.revision,
            parts: Arc::new(parts.collect()),
            sides: Arc::new(self.sides.into_iter().collect()),
            bounds: self.bounds.unwrap_or(EMPTY_BOX),
            origin: self.origin,
            thickness: self.thickness,
        })
    }
}

fn finite<T: Into<f64>>(
    numbers: impl IntoIterator<Item = T>,
    what: &'static str,
) -> Result<(), SnapshotError> {
    let is_finite = numbers.into_iter().all(|v| v.into().is_finite());
    is_finite
        .then_some(())
        .ok_or(SnapshotError::NotFinite(what))
}

fn boxed(bounds: Option<Box3>) -> Result<(), SnapshotError> {
    let Some((low, high)) = bounds else {
        return Ok(());
    };
    finite(low.into_iter().chain(high), "a box")?;
    let is_box = low.iter().zip(high).all(|(low, high)| *low <= high);
    is_box
        .then_some(())
        .ok_or(SnapshotError::Contradiction("a box ends before it begins"))
}

impl SavedGeometry {
    fn check(&self) -> Result<(), SnapshotError> {
        let vertices = self.vertices.len() / 6;
        if !self.vertices.len().is_multiple_of(6) || !self.indices.len().is_multiple_of(3) {
            return Err(SnapshotError::Contradiction(
                "a vertex or a triangle is not whole",
            ));
        }
        if self.indices.iter().any(|i| *i as usize >= vertices) {
            return Err(SnapshotError::Index("a corner of a triangle"));
        }
        finite(self.vertices.iter().copied(), "a vertex")
    }
}

impl SceneSnapshot {
    /// The form that this version writes and reads. It goes up when the meaning of a part changes.
    pub const SCHEMA: u32 = 1;

    /// What [`Self::restore`] relies on.
    fn check(&self) -> Result<(), SnapshotError> {
        if self.schema != Self::SCHEMA {
            return Err(SnapshotError::Schema {
                found: self.schema,
                known: Self::SCHEMA,
            });
        }
        let size = [self.origin[0], self.origin[1], self.thickness];
        finite(size, "the origin or the thickness of the board")?;
        boxed(self.bounds)?;
        self.geometry.iter().try_for_each(SavedGeometry::check)?;
        let mut names = HashSet::new();
        for mesh in &self.meshes {
            if mesh.geometry >= self.geometry.len() {
                return Err(SnapshotError::Index("the geometry of a mesh"));
            }
            finite(mesh.transform, "the place of a mesh")?;
            let look = [mesh.metallic, mesh.roughness];
            finite(mesh.color.into_iter().chain(look), "the look of a mesh")?;
            if !names.insert(mesh.id) {
                return Err(SnapshotError::Contradiction("two meshes have one name"));
            }
        }
        let mut numbers = HashSet::new();
        for instance in &self.instances {
            instance.check()?;
            if !numbers.insert(instance.instance) {
                return Err(SnapshotError::Contradiction(
                    "two instances have one number",
                ));
            }
        }
        if let Some(rest) = &self.left_out {
            boxed(rest.bounds)?;
            let coats = rest.coats.iter().flat_map(|(_, coats)| *coats);
            finite(coats, "the thickness of a coating")?;
        }
        Ok(())
    }

    /// The scene, after a check of all that code relies on. Meshes that had the same vertices share them
    /// again. Boxes, places in the scene and sides are worked out again; what speeds up picking
    /// is made when it is first needed, as for any scene.
    ///
    /// The scene and its instances keep their revisions, so a saved
    /// [`FeatureId`](crate::assembly::FeatureId) or field still belongs to them. The numbers of a process
    /// start at random and do not meet those of another one. A web page has no such start: restore the
    /// scenes of a page before others are built there, or give them numbers with
    /// [`Scene3dData::with_revision`].
    ///
    /// # Errors
    ///
    /// Another [`Self::SCHEMA`], an index of something that is not there, a number that is not finite, or
    /// two things that do not go together.
    pub fn restore(self) -> Result<Scene3dData, SnapshotError> {
        self.check()?;
        let mut scene = Scene3dData {
            origin: self.origin,
            thickness: self.thickness,
            bounds: self.bounds.unwrap_or(EMPTY_BOX),
            generation: next_generation(),
            revision: self.revision,
            own_revision: self.own_revision,
            sides: self.sides.into_iter().collect(),
            ..Scene3dData::default()
        };
        for saved in self.instances {
            let number = saved.instance;
            let instance = saved.restored()?;
            seen_revision(instance.revision);
            for (component, side) in &*instance.sides {
                let side = seen_side(*side, &instance.placement);
                scene.sides.insert(*component, side);
            }
            scene.arrangement = (scene.arrangement).wrapping_add(instance.place_number(number));
            scene.instances.insert(number, instance);
        }
        for revision in [Some(self.revision), self.own_revision] {
            revision.into_iter().for_each(seen_revision);
        }
        for saved in self.meshes {
            let geometry = self.geometry.get(saved.geometry);
            let geometry = geometry.ok_or(SnapshotError::Index("the geometry of a mesh"))?;
            let mesh = scene.restored(saved, geometry)?;
            if let Some(component) = mesh.component {
                let bounds = scene.components.entry(component).or_insert(EMPTY_BOX);
                join(bounds, &mesh.bounds);
            }
            scene.meshes.push(mesh);
        }
        // Whatever the file says, nothing is outside of the scene.
        let shown = joined(scene.meshes.iter().map(|m| &m.bounds));
        join(&mut scene.bounds, &shown);
        scene.whole = self.left_out.map(|rest| Whole {
            arrangement: scene.arrangement,
            bounds: scene.bounds,
            own: rest.bounds.unwrap_or(EMPTY_BOX),
            coats: Arc::new(rest.coats.into_iter().collect::<HashMap<_, Coats>>()),
        });
        for missing in self.missing_models {
            if let Some(reason) = missing.reason {
                let reason = ModelError::from_code(&reason);
                scene.reasons.insert(missing.name.clone(), reason);
            }
            scene.missing_models.push(missing.name);
        }
        scene.index = OnceLock::new();
        Ok(scene)
    }
}

impl Scene3dData {
    /// A mesh at its place in this scene, whose instances are there already.
    fn restored(
        &self,
        saved: SavedMesh,
        geometry: &SavedGeometry,
    ) -> Result<CpuMesh, SnapshotError> {
        let instance = self.instances.get(&saved.id.instance);
        let part = instance.and_then(|i| Some((i, i.parts.get(&saved.id)?)));
        let transform = part.map_or(saved.transform, |(instance, part)| {
            let own = part.transform.map(f64::from);
            m32(&mul(instance.placement.matrix(), &own))
        });
        let mut mesh = CpuMesh {
            id: saved.id,
            name: saved.name.into(),
            pin: saved.pin.map(Into::into),
            vertices: Arc::clone(&geometry.vertices),
            indices: Arc::clone(&geometry.indices),
            color: saved.color,
            surface: saved.surface,
            metallic: saved.metallic,
            roughness: saved.roughness,
            transform,
            component: saved.component,
            layer: saved.layer,
            requires: saved.requires,
            bounds: EMPTY_BOX,
        };
        mesh.bounds = exact(&mesh, &transform);
        // Two numbers that are finite can be too large together.
        let corners = mesh.bounds.0.into_iter().chain(mesh.bounds.1);
        finite(transform, "the place of a mesh")?;
        if !mesh.vertices.is_empty() {
            finite(corners, "the place of a mesh")?;
        }
        Ok(mesh)
    }
}
