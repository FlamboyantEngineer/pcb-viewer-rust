//! Which layers and parts of a scene are shown, and what a view keeps when its scene is replaced.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use pcb_scene3d::SceneLayer;

use super::{MeshId, OrbitCamera};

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

/// How a view shows one instance of its scene (`Scene3dView::set_instance_look`).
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
    /// `MeshHighlight` keep theirs.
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
    /// Whether it leaves anything to be seen of a component of its own board, or with `None` of what
    /// belongs to no component.
    pub fn shows(&self, component: Option<usize>) -> bool {
        self.seen(component) > 0.0
    }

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
pub struct Looks(Arc<BTreeMap<u32, InstanceLook>>);

#[doc(hidden)]
impl Looks {
    pub fn new(looks: BTreeMap<u32, InstanceLook>) -> Self {
        Self(Arc::new(looks))
    }

    pub fn all(&self) -> &BTreeMap<u32, InstanceLook> {
        &self.0
    }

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

/// What a view keeps when its board is loaded again, see `Scene3dView::state`.
///
/// What belongs to the parts and not to the view is saved beside it: a section as its
/// [`SectionPlane`](crate::section::SectionPlane) or with the `ReviewState` of `ecad-egui`, which has this state and the cut,
/// and the dimensions as their queries ([`Annotation::query`](crate::measure::Annotation::query)), which
/// [`Annotations::restore`](crate::measure::Annotations::restore) puts back.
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
#[non_exhaustive]
pub struct SceneState {
    /// The camera. `None` while the view has not framed a scene yet.
    pub camera: Option<OrbitCamera>,
    /// The layers shown and hidden.
    pub layers: LayerVisibility,
    /// `Scene3dView::show_components`.
    pub show_components: bool,
    /// `Scene3dView::show_board`.
    pub show_board: bool,
    /// `Scene3dView::show_copper`.
    pub show_copper: bool,
    /// `Scene3dView::wireframe`.
    pub wireframe: bool,
    /// `Scene3dView::instance_looks`.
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
