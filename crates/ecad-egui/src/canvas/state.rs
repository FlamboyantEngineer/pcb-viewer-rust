//! What a view keeps when its drawing is built again or the application restarts.

use std::collections::BTreeMap;

use super::{DrawingView, Pending};
use crate::camera::Camera2d;

/// The camera and the layer choices of a [`DrawingView`]: what a host keeps over a reload of
/// the file, a closed tab or, with the feature `serde`, a restart.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, rename_all = "camelCase"))]
#[non_exhaustive]
pub struct ViewState {
    /// Where the view looks. `None` for a view that has not been shown yet: it fits its drawing
    /// first.
    pub camera: Option<Camera2d>,
    /// Layer visibility by key.
    pub visible: BTreeMap<String, bool>,
    /// The layers that were switched, as they were left: on the other side of the board that can be the
    /// default.
    pub switched: BTreeMap<String, bool>,
    /// The active layer.
    pub active_layer: Option<String>,
}

impl DrawingView {
    /// The camera and the layer choices, for [`Self::restore`].
    pub fn state(&self) -> ViewState {
        ViewState {
            camera: (self.pending == Pending::Nothing).then_some(self.camera),
            visible: self.visible.clone(),
            switched: self.switched_layers(),
            active_layer: self.active_layer.clone(),
        }
    }

    /// Takes over the state of another view of the same document. Layers that this drawing does
    /// not have are left out, and layers that the state does not know keep their visibility. The
    /// side of the board is that of the drawing. A camera that cannot be used is not taken over.
    pub fn restore(&mut self, state: &ViewState) {
        if let Some(mut camera) = state.camera
            && camera.scale.is_finite()
            && camera.scale > 0.0
            && camera.center.iter().all(|v| v.is_finite())
        {
            camera.mirrored = self.drawing.mirrored;
            self.restore_camera(camera);
        }
        for layer in &self.drawing.layers {
            if let Some(&on) = state.visible.get(&layer.key) {
                self.visible.insert(layer.key.clone(), on);
            }
            match state.switched.get(&layer.key) {
                Some(&on) => self.switched.insert(layer.key.clone(), on),
                None => self.switched.remove(&layer.key),
            };
        }
        self.active_layer = state
            .active_layer
            .clone()
            .filter(|key| self.drawing.layer(key).is_some());
    }
}
