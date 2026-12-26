//! Which layers of the scene are shown, and what a view keeps when its scene is replaced.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use egui::Color32;
use pcb_scene3d::SceneLayer;

use super::{CpuMesh, OrbitCamera, Scene3dView, Shown};

/// The layers that are shown and hidden. It does not depend on what a scene has, so a choice also
/// holds for a layer that comes later, such as models that are still loading.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, rename_all = "camelCase")
)]
pub struct LayerVisibility {
    chosen: BTreeMap<SceneLayer, bool>,
    /// Whether the layers that are not in `chosen` are shown.
    others: bool,
}

impl Default for LayerVisibility {
    /// Everything is shown.
    fn default() -> Self {
        Self {
            chosen: BTreeMap::new(),
            others: true,
        }
    }
}

impl LayerVisibility {
    /// Whether a layer is shown.
    pub fn is_visible(&self, layer: SceneLayer) -> bool {
        self.chosen.get(&layer).copied().unwrap_or(self.others)
    }

    /// Whether the layers that were not set one by one are shown.
    pub fn others(&self) -> bool {
        self.others
    }

    /// The layers that were set one by one, and whether each is shown.
    pub fn chosen(&self) -> impl Iterator<Item = (SceneLayer, bool)> {
        self.chosen.iter().map(|(layer, shown)| (*layer, *shown))
    }

    /// Shows or hides a layer.
    pub fn set(&mut self, layer: SceneLayer, visible: bool) {
        self.chosen.insert(layer, visible);
    }

    /// Shows or hides every layer.
    pub fn set_all(&mut self, visible: bool) {
        self.chosen.clear();
        self.others = visible;
    }

    /// Shows one layer and hides every other one.
    pub fn isolate(&mut self, layer: SceneLayer) {
        self.set_all(false);
        self.set(layer, true);
    }
}

/// All that decides whether a mesh is drawn and picked.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Filter {
    pub shown: Shown,
    pub layers: LayerVisibility,
    pub not_fitted: Option<Arc<BTreeSet<usize>>>,
}

impl Filter {
    pub fn layer(&self, m: &CpuMesh) -> SceneLayer {
        match (m.component, &self.not_fitted) {
            (Some(part), Some(not_fitted)) if not_fitted.contains(&part) => SceneLayer::NotFitted,
            (Some(_), Some(_)) => SceneLayer::Models,
            _ => m.layer,
        }
    }

    pub fn has(&self, m: &CpuMesh) -> bool {
        self.shown.has(m)
            && self.layers.is_visible(self.layer(m))
            && m.requires.is_none_or(|l| self.layers.is_visible(l))
    }
}

/// A layer of the scene in a view, for a legend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerRow {
    /// The layer. [`SceneLayer::label`] is its name.
    pub layer: SceneLayer,
    /// Colour of its first mesh.
    pub color: Color32,
    /// Whether it is shown.
    pub visible: bool,
}

/// What a view keeps when its board is loaded again, see [`Scene3dView::state`].
#[expect(
    clippy::struct_excessive_bools,
    reason = "the independent switches of the view"
)]
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, rename_all = "camelCase")
)]
pub struct SceneState {
    /// The camera. `None` while the view has not framed a scene yet.
    pub camera: Option<OrbitCamera>,
    /// The layers shown and hidden.
    pub layers: LayerVisibility,
    /// [`Scene3dView::show_components`].
    pub show_components: bool,
    /// [`Scene3dView::show_board`].
    pub show_board: bool,
    /// [`Scene3dView::show_copper`].
    pub show_copper: bool,
    /// [`Scene3dView::wireframe`].
    pub wireframe: bool,
}

impl Default for SceneState {
    fn default() -> Self {
        Self {
            camera: None,
            layers: LayerVisibility::default(),
            show_components: true,
            show_board: true,
            show_copper: true,
            wireframe: false,
        }
    }
}

impl Scene3dView {
    /// The layers the scene has, in the order of a legend.
    pub fn layer_rows(&self) -> Vec<LayerRow> {
        let filter = self.filter();
        let mut rows = BTreeMap::new();
        for m in &self.data.meshes {
            let layer = filter.layer(m);
            rows.entry(layer).or_insert_with(|| {
                let [r, g, b, _] = m.color.map(|v| (v * 255.0).round() as u8);
                LayerRow {
                    layer,
                    color: Color32::from_rgb(r, g, b),
                    visible: filter.layers.is_visible(layer),
                }
            });
        }
        rows.into_values().collect()
    }

    /// Says which components are not fitted, as an assembly variant decides it: their models are
    /// on the layer [`SceneLayer::NotFitted`] and all others on [`SceneLayer::Models`]. `None`, the
    /// initial value, follows the board as it is drawn. Loads and uploads nothing.
    pub fn set_not_fitted(&mut self, parts: Option<BTreeSet<usize>>) {
        self.not_fitted = parts.map(Arc::new);
    }

    /// The camera and the switches, to keep a view over a reload of its board. During a turn the camera is
    /// the one that it ends with ([`Self::settled_camera`]).
    pub fn state(&self) -> SceneState {
        SceneState {
            camera: self.fitted.then(|| self.settled_camera()),
            layers: self.layers.clone(),
            show_components: self.show_components,
            show_board: self.show_board,
            show_copper: self.show_copper,
            wireframe: self.wireframe,
        }
    }

    /// Takes over a [`Self::state`]. Without a camera in it the next scene is framed.
    pub fn restore(&mut self, state: SceneState) {
        let SceneState {
            camera,
            layers,
            show_components,
            show_board,
            show_copper,
            wireframe,
        } = state;
        match camera {
            Some(camera) => self.restore_camera(camera),
            None => self.fit(),
        }
        self.layers = layers;
        self.show_components = show_components;
        self.show_board = show_board;
        self.show_copper = show_copper;
        self.wireframe = wireframe;
    }

    pub(super) fn filter(&self) -> Filter {
        Filter {
            shown: Shown {
                components: self.show_components,
                board: self.show_board,
                copper: self.show_copper,
            },
            layers: self.layers.clone(),
            not_fitted: self.not_fitted.clone(),
        }
    }
}
