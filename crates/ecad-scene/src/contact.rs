//! The bodies of a scene for [`pcb_scene3d::contact`], and the clearances between them.
//!
//! Specification: [contacts](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/CONTACTS.md).

use std::collections::BTreeMap;
use std::sync::Arc;

use pcb_scene3d::SceneLayer;
use pcb_scene3d::contact::{
    Assembly, AssemblyError, Geometry, GeometryError, Progress, Report, Settings,
};
use pcb_scene3d::math::IDENTITY;

use crate::MeshId;
use crate::measure::{BodyId, BodyPart};
use crate::scene3d::{CpuMesh, Scene3dData};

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
    Geometry::from_parts(meshes.map(|mesh| {
        let placed = mesh.transform.map(f64::from);
        (mesh.positions(), &mesh.indices[..], placed)
    }))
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
    let mut meshes: BTreeMap<(u32, Option<usize>), Vec<&CpuMesh>> = BTreeMap::new();
    for mesh in &scene.meshes {
        let own = meshes.entry((mesh.id.instance, mesh.id.component));
        let own = own.or_default();
        let is_body = mesh.id.component.is_some() || mesh.is_model();
        if is_body || mesh.layer == SceneLayer::Board {
            own.push(mesh);
        }
    }
    let bodies = meshes.into_iter();
    let bodies = bodies.map(|((instance, component), own)| SceneBody {
        instance,
        component,
        geometry: join(own.into_iter()),
    });
    bodies.collect()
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
/// [`filtered`](Scene3dData::filtered). A host that checks again after each move keeps an
/// [`Assembly`] of [`bodies_of`], which looks only at what moved.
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
    for body in bodies_of(scene) {
        let part = body.component.map_or(BodyPart::Board, BodyPart::Component);
        let Some(name) = BodyId::part(scene, body.instance, part) else {
            continue;
        };
        let number = bodies.len() as u64;
        match body.geometry {
            Ok(own) => assembly.insert(number, name.revision, Arc::new(own), IDENTITY)?,
            Err(why) => assembly.insert_unavailable(number, name.revision, why.to_string())?,
        }
        assembly.set_group(number, Some(u64::from(body.instance)))?;
        bodies.push(name);
    }
    let report = assembly.check(go_on);
    Ok(Clearances { bodies, report })
}
