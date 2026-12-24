//! Two 3D views side by side.

use crate::field::Probe;
use crate::scene3d::{OrbitCamera, Scene3dView};

/// Keeps two 3D views at the same camera and projection. Either one leads: the one that was turned,
/// moved, zoomed, fitted or set to a preset. In views of the same height a millimetre is as large in
/// both.
///
/// ```
/// # use std::sync::Arc;
/// # use ecad_egui::{Scene3dData, Scene3dView, ViewPreset};
/// use ecad_egui::review::CameraLink;
///
/// # let scene = Arc::new(Scene3dData::default());
/// let (mut a, mut b) = (Scene3dView::new(Arc::clone(&scene)), Scene3dView::new(scene));
/// # a.restore_camera(a.camera);
/// let mut link = CameraLink::default();
/// link.follow(&mut a, &mut b);
/// b.camera.preset(ViewPreset::Top);
/// // After each of the two is shown:
/// assert!(link.follow(&mut a, &mut b));
/// assert_eq!(a.camera, b.camera);
/// ```
#[derive(Debug, Clone, Default)]
pub struct CameraLink {
    /// What both had last.
    agreed: Option<OrbitCamera>,
}

impl CameraLink {
    /// Gives the camera of the view that changed since the last call to the other. When both did,
    /// `a` leads. A view that is still to be fitted waits for that and does not lead. Returns whether
    /// a camera was set: ask for a repaint then, unless that view is shown after this in the same
    /// frame.
    pub fn follow(&mut self, a: &mut Scene3dView, b: &mut Scene3dView) -> bool {
        let agreed = self.agreed;
        let leads = |v: &Scene3dView| v.is_fitted() && Some(v.camera) != agreed;
        let (leader, other) = if leads(a) {
            (a, b)
        } else if leads(b) {
            (b, a)
        } else {
            return false;
        };
        let camera = leader.camera;
        self.agreed = Some(camera);
        let moves = other.camera != camera;
        other.restore_camera(camera);
        moves
    }
}

/// Reads the place of `probe`, which another view gave, in `view`: the same triangle of the same
/// mesh, whatever hides it. `None` when the views show different geometry, by its
/// [revision](crate::Scene3dData::revision), or the mesh is not shown there. For a shared pin, give
/// each view its own.
pub fn same_place(probe: &Probe, from: &Scene3dView, view: &mut Scene3dView) -> Option<Probe> {
    (from.data().revision() == view.data().revision())
        .then(|| view.read_again(probe))
        .flatten()
}
