//! What a view keeps when its drawing is built again or the application restarts.

use std::collections::BTreeMap;

use ecad_draw::board::RatsnestLines;

use super::{DrawingView, Pending};
use crate::camera::Camera2d;

/// The camera and the layer choices of a [`DrawingView`]: what a host keeps over a reload of
/// the file, a closed tab or, with the feature `serde`, a restart.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, rename_all = "camelCase"))]
pub struct ViewState {
    /// Where the view looks. `None` for a view that has not been shown yet: it fits its drawing
    /// first.
    pub camera: Option<Camera2d>,
    /// Layer visibility by key.
    pub visible: BTreeMap<String, bool>,
    /// The active layer.
    pub active_layer: Option<String>,
    /// Whether the lines of missing connections are curved, when that was chosen for the view
    /// ([`DrawingView::ratsnest_lines`]).
    pub curved_ratsnest: Option<bool>,
}

impl DrawingView {
    /// The camera and the layer choices, for [`Self::restore`].
    pub fn state(&self) -> ViewState {
        ViewState {
            camera: (self.pending == Pending::Nothing).then_some(self.camera),
            visible: self.visible.clone(),
            active_layer: self.active_layer.clone(),
            curved_ratsnest: self
                .ratsnest_lines
                .map(|lines| lines == RatsnestLines::Curved),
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
        }
        self.active_layer = state
            .active_layer
            .clone()
            .filter(|key| self.drawing.layer(key).is_some());
        if let Some(curved) = state.curved_ratsnest {
            self.ratsnest_lines = Some(if curved {
                RatsnestLines::Curved
            } else {
                RatsnestLines::Straight
            });
        }
    }
}
