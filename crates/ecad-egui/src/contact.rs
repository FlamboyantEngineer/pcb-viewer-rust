//! Contacts, gaps and overlaps of the bodies in a 3D scene: a list to go through, and the pair picked
//! in it shown in the scene.
//!
//! The checks are in [`pcb_scene3d::contact`] and need no view. Here [`bodies_of`] and
//! [`geometry_of`] take the geometry of bodies from a scene, [`ContactPanel`] lists a [`Report`](pcb_scene3d::contact::Report),
//! and [`PairLook`] colours the two bodies of a pair and draws what lies between them.
//!
//! ```
//! use ecad_egui::contact::{ContactFilter, ContactPanel};
//! use pcb_scene3d::contact::{Assembly, Settings};
//!
//! let report = Assembly::new(Settings::default())?.check(&|_| true);
//! let mut panel = ContactPanel::default();
//! let ctx = egui::Context::default();
//! let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
//!     let events = panel.show(ui, &report, |body| format!("Body {body}"));
//!     assert!(events.focus.is_none());
//! });
//! # output.textures_delta.clear();
//! assert!(ContactFilter::default().list(&report).is_empty());
//! # Ok::<(), pcb_scene3d::contact::AssemblyError>(())
//! ```
//!
//! Specification: [contacts](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/CONTACTS.md).

mod look;
mod panel;

pub use look::PairLook;
pub use panel::{ContactEvents, ContactFilter, ContactPanel, class_name, describe};

use std::collections::BTreeMap;

use pcb_scene3d::SceneLayer;
use pcb_scene3d::contact::{Geometry, GeometryError};

use crate::MeshId;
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
/// use ecad_egui::contact::bodies_of;
/// use ecad_egui::scene3d::Scene3dData;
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
