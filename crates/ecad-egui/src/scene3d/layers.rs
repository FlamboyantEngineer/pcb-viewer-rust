//! Which layers of the scene are shown, and what a view keeps when its scene is replaced.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use egui::Color32;
use pcb_scene3d::SceneLayer;

use super::highlight::share;
use super::{
    CpuMesh, EMPTY_BOX, InstanceLook, LayerVisibility, Looks, Scene3dView, SceneState, Shown,
    instance,
};
use crate::measure::Subject;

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
#[non_exhaustive]
pub struct LayerRow {
    /// The layer. [`SceneLayer::label`] is its name.
    pub layer: SceneLayer,
    /// Colour of its first mesh.
    pub color: Color32,
    /// Whether it is shown.
    pub visible: bool,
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
        let mut state = SceneState::default();
        state.camera = self.picture.fitted.then(|| self.settled_camera());
        state.layers = self.layers.clone();
        state.show_components = self.show_components;
        state.show_board = self.show_board;
        state.show_copper = self.show_copper;
        state.wireframe = self.wireframe;
        state.instances = self.instance_looks().clone();
        state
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
            ..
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
        if *self.given.looks.all() != looks {
            self.given.looks = Looks::new(looks);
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
        self.given.looks.all()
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
            _ => false,
        }
    }

    /// The box around what is shown and can be pointed at. Without any of that it is around what is shown,
    /// and around all when nothing is.
    pub(super) fn shown_bounds(&self) -> ([f32; 3], [f32; 3]) {
        if self.given.looks.all().is_empty() {
            return self.data.bounds;
        }
        let looks = &self.given.looks;
        let around = |is_in: &dyn Fn(&CpuMesh) -> bool| {
            let shown = (self.data.meshes.iter()).filter(|m| looks.seen(m.id) > 0.0 && is_in(m));
            let bounds = instance::joined(shown.map(|m| &m.bounds));
            (bounds != EMPTY_BOX).then_some(bounds)
        };
        let found = around(&|m| looks.is_pickable(m.id.instance)).or_else(|| around(&|_| true));
        found.unwrap_or(self.data.bounds)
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
