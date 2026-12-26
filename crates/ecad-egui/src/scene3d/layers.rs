//! Which layers of the scene are shown, and what a view keeps when its scene is replaced.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use egui::Color32;
use pcb_scene3d::SceneLayer;

use super::highlight::share;
use super::{CpuMesh, EMPTY_BOX, MeshId, OrbitCamera, Scene3dView, Shown, instance};
use crate::measure::Subject;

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

/// How a view shows one instance of its scene ([`Scene3dView::set_instance_look`]).
///
/// To isolate a part, hide the others. To keep them as ghosts give them a low opacity and make them
/// not pickable.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, rename_all = "camelCase")
)]
pub struct InstanceLook {
    /// Whether it is shown.
    pub visible: bool,
    /// How much of it is seen, from 0 to 1, its cut faces too. It comes on top of the alpha of its own
    /// colours. At 0 it is hidden. Fields on it and the meshes named in a
    /// [`MeshHighlight`](super::MeshHighlight) keep theirs.
    pub opacity: f32,
    /// Whether the pointer finds it, however little of it is seen. Otherwise clicks, hovering, probes
    /// and measuring go through it, and it hides nothing from them.
    pub pickable: bool,
    /// Whether what belongs to no component is shown, such as the bare board.
    pub board_visible: bool,
    /// The components left out, by their number in their own board ([`MeshId::component`]).
    pub hidden_components: BTreeSet<usize>,
}

impl Default for InstanceLook {
    /// All of it is shown as it was made.
    fn default() -> Self {
        Self {
            visible: true,
            opacity: 1.0,
            pickable: true,
            board_visible: true,
            hidden_components: BTreeSet::new(),
        }
    }
}

impl InstanceLook {
    /// How much is seen of one of its meshes, 0 when it is hidden.
    fn seen(&self, component: Option<usize>) -> f32 {
        let is_part_shown =
            component.map_or(self.board_visible, |c| !self.hidden_components.contains(&c));
        if self.visible && is_part_shown {
            self.opacity
        } else {
            0.0
        }
    }
}

/// The looks of the instances that have one of their own.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Looks(Arc<BTreeMap<u32, InstanceLook>>);

impl Looks {
    /// How much is seen of a mesh, 0 when it is hidden.
    pub fn seen(&self, id: MeshId) -> f32 {
        let look = self.0.get(&id.instance);
        look.map_or(1.0, |look| look.seen(id.component))
    }

    /// Whether anything of an instance can be shown.
    pub fn shows(&self, instance: u32) -> bool {
        let look = self.0.get(&instance);
        look.is_none_or(|look| look.visible && look.opacity > 0.0)
    }

    /// Whether the pointer finds what is shown of an instance.
    pub fn is_pickable(&self, instance: u32) -> bool {
        self.0.get(&instance).is_none_or(|look| look.pickable)
    }
}

/// All that decides whether a mesh is drawn and picked.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Filter {
    pub shown: Shown,
    pub layers: LayerVisibility,
    pub not_fitted: Option<Arc<BTreeSet<usize>>>,
    pub looks: Looks,
}

impl Filter {
    pub fn layer(&self, m: &CpuMesh) -> SceneLayer {
        match (m.component, &self.not_fitted) {
            (Some(part), Some(not_fitted)) if not_fitted.contains(&part) => SceneLayer::NotFitted,
            (Some(_), Some(_)) => SceneLayer::Models,
            _ => m.layer,
        }
    }

    /// How much is seen of a mesh by the switches, the layers and the look of its instance: 0 when it is
    /// hidden. What fields, materials and highlights leave of it is in [`super::fields::FieldFrame`].
    pub fn seen(&self, m: &CpuMesh) -> f32 {
        let is_shown = self.shown.has(m)
            && self.layers.is_visible(self.layer(m))
            && m.requires.is_none_or(|l| self.layers.is_visible(l));
        if is_shown { self.looks.seen(m.id) } else { 0.0 }
    }

    /// Whether a mesh is shown.
    pub fn has(&self, m: &CpuMesh) -> bool {
        self.seen(m) > 0.0
    }

    /// Whether a mesh is shown and the pointer does not go through its instance.
    pub fn takes_pointer(&self, m: &CpuMesh) -> bool {
        self.looks.is_pickable(m.id.instance) && self.has(m)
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
    /// [`Scene3dView::instance_looks`].
    pub instances: BTreeMap<u32, InstanceLook>,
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
            instances: BTreeMap::new(),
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
        self.given.not_fitted = parts.map(Arc::new);
    }

    /// The camera and the switches, to keep a view over a reload of its board. During a turn the camera is
    /// the one that it ends with ([`Self::settled_camera`]).
    pub fn state(&self) -> SceneState {
        SceneState {
            camera: self.picture.fitted.then(|| self.settled_camera()),
            layers: self.layers.clone(),
            show_components: self.show_components,
            show_board: self.show_board,
            show_copper: self.show_copper,
            wireframe: self.wireframe,
            instances: self.instance_looks().clone(),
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
            instances,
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
        self.set_instance_looks(instances);
    }

    /// Shows, hides or fades the instances of the scene. One without a look is shown as it is. Like
    /// [`Self::layers`] this is of the view and not of the scene: nothing is uploaded, the revision stays,
    /// and so do a gesture under way and the selection. A look holds by the number of its instance, also
    /// for one that comes later.
    ///
    /// An opacity out of range is taken as the nearest one in it, and one that is no number as 0.
    pub fn set_instance_looks(&mut self, mut looks: BTreeMap<u32, InstanceLook>) {
        for look in looks.values_mut() {
            look.opacity = share(look.opacity);
        }
        looks.retain(|_, look| *look != InstanceLook::default());
        if *self.given.looks.0 != looks {
            self.given.looks = Looks(Arc::new(looks));
            self.picture.cuts.set_looks(self.given.looks.clone());
        }
    }

    /// [`Self::set_instance_looks`] for one instance. The others keep theirs.
    pub fn set_instance_look(&mut self, instance: u32, look: InstanceLook) {
        let mut looks = self.instance_looks().clone();
        looks.insert(instance, look);
        self.set_instance_looks(looks);
    }

    /// The looks that were set and are not the default.
    pub fn instance_looks(&self) -> &BTreeMap<u32, InstanceLook> {
        &self.given.looks.0
    }

    /// Whether any of an instance is shown.
    pub(super) fn shows_instance(&self, instance: u32) -> bool {
        let filter = self.filter();
        let mut own = (self.data.meshes.iter()).filter(|m| m.id.instance == instance);
        filter.looks.shows(instance) && own.any(|m| filter.has(m))
    }

    /// Whether the part that something was picked on is shown.
    pub(super) fn shows_subject(&self, subject: &Subject) -> bool {
        let filter = self.filter();
        match subject {
            Subject::Point(anchor) => self.shows_instance(anchor.instance),
            Subject::Feature(id) | Subject::Axis(id) | Subject::Spot(id, _) => {
                self.is_shown(*id, &filter)
            }
            Subject::Body(body) => {
                let mut meshes = body.meshes(&self.data);
                meshes.any(|m| filter.has(m))
            }
        }
    }

    /// The box around the instances that are not hidden, or around all when all are.
    pub(super) fn shown_bounds(&self) -> ([f32; 3], [f32; 3]) {
        if self.given.looks.0.is_empty() {
            return self.data.bounds;
        }
        let shown = (self.data.meshes.iter()).filter(|m| self.given.looks.seen(m.id) > 0.0);
        let bounds = instance::joined(shown.map(|m| &m.bounds));
        if bounds == EMPTY_BOX {
            self.data.bounds
        } else {
            bounds
        }
    }

    pub(super) fn filter(&self) -> Filter {
        Filter {
            shown: Shown {
                components: self.show_components,
                board: self.show_board,
                copper: self.show_copper,
            },
            layers: self.layers.clone(),
            not_fitted: self.given.not_fitted.clone(),
            looks: self.given.looks.clone(),
        }
    }
}
