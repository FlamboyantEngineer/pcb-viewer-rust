//! The bodies of a scene for [`pcb_scene3d::contact`], and the clearances between them.
//!
//! Specification: [contacts](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/CONTACTS.md).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use pcb_scene3d::SceneLayer;
use pcb_scene3d::contact::{
    Assembly, AssemblyError, Geometry, GeometryError, Progress, Report, Settings,
};
use pcb_scene3d::math::{IDENTITY, Mat4};

use crate::MeshId;
use crate::measure::{BodyId, BodyPart};
use crate::scene3d::{BufferKey, CpuMesh, Scene3dData};

/// The geometry of the body that some meshes of a scene are together, in the frame of the scene.
///
/// For a body that will be moved, take it from the scene that is added to the assembly, before
/// [`Scene3dData::append`], and give the placement to
/// [`Assembly::insert`](pcb_scene3d::contact::Assembly::insert). Layers that the view hides are part
/// of it as long as their meshes are named. The laminate of a board is a closed body; its copper and
/// solder mask are sheets, which are not.
///
/// # Errors
/// [`GeometryError::Empty`] also when the scene has none of the meshes.
pub fn geometry_of(
    scene: &Scene3dData,
    mut is_part: impl FnMut(MeshId) -> bool,
) -> Result<Geometry, GeometryError> {
    join(scene.meshes.iter().filter(|m| is_part(m.id)))
}

fn join<'a>(meshes: impl Iterator<Item = &'a CpuMesh>) -> Result<Geometry, GeometryError> {
    made(meshes.map(|mesh| (mesh, mesh.transform.map(f64::from))))
}

fn made<'a>(meshes: impl Iterator<Item = (&'a CpuMesh, Mat4)>) -> Result<Geometry, GeometryError> {
    #[cfg(test)]
    MADE.set(MADE.get() + 1);
    Geometry::from_parts(meshes.map(|(mesh, place)| (mesh.positions(), &mesh.indices[..], place)))
}

#[cfg(test)]
thread_local! {
    /// How many geometries were made.
    static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A body of a scene that can touch others.
#[derive(Debug)]
#[non_exhaustive]
pub struct SceneBody {
    /// The placement it belongs to, as [`MeshId::instance`].
    pub instance: u32,
    /// The component of the board, as [`MeshId::component`]. `None` for the bare board, or for all
    /// meshes together of a model that is no board.
    pub component: Option<usize>,
    /// Its geometry in the frame of the scene, or why there is none.
    pub geometry: Result<Geometry, GeometryError>,
}

/// The bodies of a scene: each component, and for each instance what belongs to no component. In the
/// order of the instances, first the board and then its components.
///
/// Of a board the laminate is taken. Copper, mask, silkscreen, paste and what is in the holes lie on
/// it as sheets, known by the [`layer`](CpuMesh::layer) of their meshes, and are no bodies.
///
/// The instance of a body makes a good group for
/// [`Assembly::set_group`](pcb_scene3d::contact::Assembly::set_group), so that components are not
/// checked with their own board. As with [`geometry_of`], take the bodies that will be moved from
/// the scene that is added, and share their geometry between its copies.
///
/// ```
/// use std::sync::Arc;
///
/// use ecad_scene::contact::bodies_of;
/// use ecad_scene::Scene3dData;
/// use pcb_scene3d::contact::{Assembly, AssemblyError, Settings};
/// use pcb_scene3d::math::{IDENTITY, translate};
///
/// fn two_of(part: &Scene3dData) -> Result<Assembly, AssemblyError> {
///     let mut assembly = Assembly::new(Settings::default())?;
///     let mut id = 0;
///     for body in bodies_of(part) {
///         let geometry = body.geometry.map(Arc::new);
///         for (copy, pose) in [(1, IDENTITY), (2, translate(0.0, 0.0, 8.0))] {
///             match &geometry {
///                 Ok(own) => assembly.insert(id, 1, Arc::clone(own), pose)?,
///                 Err(why) => assembly.insert_unavailable(id, 1, why.to_string())?,
///             }
///             assembly.set_group(id, Some(copy))?;
///             id += 1;
///         }
///     }
///     Ok(assembly)
/// }
/// # assert!(two_of(&Scene3dData::default())?.check(&|_| true).bodies.is_empty());
/// # Ok::<(), AssemblyError>(())
/// ```
pub fn bodies_of(scene: &Scene3dData) -> Vec<SceneBody> {
    let bodies = meshes_of(scene).into_iter();
    let bodies = bodies.map(|((instance, component), own)| SceneBody {
        instance,
        component,
        geometry: join(own.into_iter()),
    });
    bodies.collect()
}

/// The meshes of each body, by its instance and its component.
fn meshes_of(scene: &Scene3dData) -> BTreeMap<(u32, Option<usize>), Vec<&CpuMesh>> {
    let mut meshes: BTreeMap<(u32, Option<usize>), Vec<&CpuMesh>> = BTreeMap::new();
    for mesh in &scene.meshes {
        let own = meshes.entry((mesh.id.instance, mesh.id.component));
        let own = own.or_default();
        let is_body = mesh.id.component.is_some() || mesh.is_model();
        if is_body || mesh.layer == SceneLayer::Board {
            own.push(mesh);
        }
    }
    meshes
}

/// The meshes of a body by their buffers and the bits of their places in its instance.
type BodyKey = Vec<(BufferKey, [u64; 16])>;

/// Geometry in the frame of its instance, which copies of a part share.
#[derive(Default)]
struct Shared(HashMap<BodyKey, Result<Arc<Geometry>, GeometryError>>);

impl Shared {
    fn of(
        &mut self,
        scene: &Scene3dData,
        meshes: &[&CpuMesh],
    ) -> Result<Arc<Geometry>, GeometryError> {
        let placed = |mesh: &CpuMesh| *scene.place_in_instance(mesh).matrix();
        let key = meshes
            .iter()
            .map(|m| (BufferKey::of(m), placed(m).map(f64::to_bits)));
        let geometry = self.0.entry(key.collect());
        let new = || made(meshes.iter().map(|m| (*m, placed(m)))).map(Arc::new);
        geometry.or_insert_with(new).clone()
    }
}

/// What [`clearances`] found.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Clearances {
    /// The bodies. The numbers in [`Self::report`] are places in this list, from 0.
    pub bodies: Vec<BodyId>,
    /// The pairs that come as near as was asked, those without an answer and what was left out.
    pub report: Report,
}

impl Clearances {
    /// The body that a number of [`Self::report`] stands for.
    pub fn body(&self, number: pcb_scene3d::contact::BodyId) -> Option<BodyId> {
        self.bodies.get(usize::try_from(number).ok()?).copied()
    }
}

/// Checks all bodies of a scene with those of other instances, where they are now. Bodies of one instance are
/// not checked with each other, as components stand on their own board.
///
/// `settings` has the gap up to which a pair is told. `go_on` is asked between pairs and ends the check with
/// `false`; the report says then what was not looked at. To check some instances only, give the scene
/// [`filtered`](Scene3dData::filtered).
///
/// Copies of a part share their geometry within a call, and each call makes it again. A host that checks again
/// after each move keeps an [`Assembly`] as in the example of [`bodies_of`] and calls
/// [`Assembly::set_pose`], which looks only at what moved.
///
/// # Errors
/// [`AssemblyError`] when the settings mean nothing.
pub fn clearances(
    scene: &Scene3dData,
    settings: Settings,
    go_on: &(dyn Fn(Progress) -> bool + Sync),
) -> Result<Clearances, AssemblyError> {
    let mut assembly = Assembly::new(settings)?;
    let mut bodies = Vec::new();
    let mut shared = Shared::default();
    for ((instance, component), meshes) in meshes_of(scene) {
        let part = component.map_or(BodyPart::Board, BodyPart::Component);
        let Some(name) = BodyId::part(scene, instance, part) else {
            continue;
        };
        let (number, revision) = (bodies.len() as u64, name.revision);
        let place = *scene.instance_transform(instance).matrix();
        let added = match shared.of(scene, &meshes) {
            Ok(own) => assembly.insert(number, revision, own, place),
            Err(why) => assembly.insert_unavailable(number, revision, why.to_string()),
        };
        if added == Err(AssemblyError::Pose) {
            // A scaled or mirrored body has a geometry of its own.
            match join(meshes.into_iter()) {
                Ok(own) => assembly.insert(number, revision, Arc::new(own), IDENTITY)?,
                Err(why) => assembly.insert_unavailable(number, revision, why.to_string())?,
            }
        } else {
            added?;
        }
        assembly.set_group(number, Some(u64::from(instance)))?;
        bodies.push(name);
    }
    let report = assembly.check(go_on);
    Ok(Clearances { bodies, report })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::Pose;
    use ecad_field::Transform;
    use pcb_scene3d::Material;
    use pcb_scene3d::contact::PairResult;
    use pcb_scene3d::math::{mul, rotate_z, scale, translate};
    use pcb_scene3d::mesh::Mesh;

    fn block(half: f64) -> Scene3dData {
        let mut mesh = Mesh::new("block", 0);
        let ring = [[-half, -half], [half, -half], [half, half], [-half, half]];
        mesh.prism(&[ring.to_vec()], -half, half);
        let metal = Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3);
        Scene3dData::from_meshes([(mesh, metal)])
    }

    /// PV-CONTACT-6.8
    #[test]
    fn copies_share_their_geometry_and_are_checked_as_before() {
        let mut scene = Scene3dData::default();
        let (large, small) = (block(5.0), block(2.0));
        let at = |x: f64| Pose::at([x, 0.0, 0.0]).transform().unwrap();
        let turned = Transform::new(mul(&translate(20.05, 0.0, 0.0), &rotate_z(90.0))).unwrap();
        let wide = Transform::new(mul(&translate(-15.05, 0.0, 0.0), &scale(2.0, 1.0, 1.0)));
        for (instance, part, place) in [
            (1, &large, at(0.0)),
            (2, &large, at(10.05)),
            (3, &large, turned),
            (4, &small, at(27.1)),
            (5, &large, wide.unwrap()),
        ] {
            scene.append(part, &place, instance, 0).unwrap();
        }
        MADE.set(0);
        let found = clearances(&scene, Settings::default(), &|_| true).unwrap();
        // One of each size, and that of the scaled copy.
        assert_eq!(MADE.get(), 3);

        let mut apart = Assembly::new(Settings::default()).unwrap();
        for (number, body) in (0..).zip(bodies_of(&scene)) {
            let own = Arc::new(body.geometry.unwrap());
            apart.insert(number, 0, own, IDENTITY).unwrap();
        }
        let pairs = |report: &Report| {
            let pair = |p: &Arc<PairResult>| (p.bodies, p.class, (p.separation * 1e4).round());
            report.pairs.iter().map(pair).collect::<Vec<_>>()
        };
        let there = pairs(&apart.check(&|_| true));
        assert_eq!(there.len(), 4);
        assert_eq!(pairs(&found.report), there);
    }
}
