//! The board of the example and its scene, with the lid among the meshes.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::scene3d::Scene3dData;
use ecad_model::{Board, Design};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, Scene, SceneOptions, build_pad_overlay, build_scene};

use crate::lid::{Lid, lid};
use crate::state::State;

/// An `ecad-model` design as JSON. `examples/boards/README.md` tells where it comes from.
const SNAPSHOT: &str = include_str!("../../boards/sensor-module.json");

/// A layer with a switch. The 3D scene and the 2D drawing have their own names for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerInfo {
    /// The name in a [`State`], which is that of the [`SceneLayer`](pcb_scene3d::SceneLayer) of its meshes.
    pub id: &'static str,
    /// The name in the window.
    pub label: &'static str,
    /// The key of the layer in the drawing. The laminate has none.
    pub drawing: Option<&'static str>,
}

const fn layer(id: &'static str, label: &'static str, drawing: Option<&'static str>) -> LayerInfo {
    LayerInfo { id, label, drawing }
}

/// The layers of a board with two copper layers, from the top down.
pub const LAYERS: [LayerInfo; 10] = [
    layer("top_silkscreen", "Top silkscreen", Some("top_silkscreen")),
    layer("top_paste", "Top paste", Some("top_solder_paste")),
    layer("top_soldermask", "Top mask", Some("top_solder_mask")),
    layer("top_copper", "Top copper", Some("top_copper")),
    layer("board", "Laminate", None),
    layer("vias", "Hole plating", None),
    layer("bottom_copper", "Bottom copper", Some("bottom_copper")),
    layer(
        "bottom_soldermask",
        "Bottom mask",
        Some("bottom_solder_mask"),
    ),
    layer("bottom_paste", "Bottom paste", Some("bottom_solder_paste")),
    layer(
        "bottom_silkscreen",
        "Bottom silkscreen",
        Some("bottom_silkscreen"),
    ),
];

/// Why the snapshot cannot be shown.
#[derive(Debug)]
pub enum BoardError {
    /// It is not a design as JSON.
    Json(serde_json::Error),
    /// The design has no board.
    NoBoard,
    /// A side of it has no copper to show a current on.
    Copper(ecad_field::FieldError),
}

impl std::fmt::Display for BoardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(error) => write!(f, "the board snapshot cannot be read: {error}"),
            Self::NoBoard => write!(f, "the snapshot has no board"),
            Self::Copper(error) => write!(f, "a side of the board has no copper: {error}"),
        }
    }
}

impl std::error::Error for BoardError {}

/// The imported board and everything built from it once.
#[derive(Debug, Clone)]
pub struct BoardScene {
    /// The board.
    pub board: Board,
    /// Its meshes, then the lid as the last one, named `lid`.
    pub scene: Scene,
    /// `scene` ready for the view. The first meshes are those of `scene`, in the same order; the
    /// boxes that stand for components follow.
    pub data: Arc<Scene3dData>,
}

impl BoardScene {
    /// Reads the snapshot and builds its scene.
    ///
    /// # Errors
    /// [`BoardError`] when the snapshot holds no board.
    pub fn load() -> Result<Self, BoardError> {
        let design: Design = serde_json::from_str(SNAPSHOT).map_err(BoardError::Json)?;
        let board = design.board.ok_or(BoardError::NoBoard)?;
        let mut scene = build_scene(&board, &SceneOptions::default());
        let mut cover = lid(&Lid::default());
        cover.material = scene.materials.len();
        scene.materials.push(Material::from_srgb_f32(
            "lid",
            [0.72, 0.74, 0.77, 1.0],
            0.9,
            0.35,
        ));
        scene.meshes.push(cover);
        let data = Arc::new(Scene3dData::from_scene(&scene, &board, &mut NoModels));
        Ok(Self { board, scene, data })
    }

    /// What the 3D view shows of the scene. The buffers are shared, only the list is new.
    pub fn visible(&self, state: &State) -> Arc<Scene3dData> {
        let mut meshes = self.scene.meshes.iter();
        Arc::new(self.data.filtered(|part| match meshes.next() {
            Some(mesh) => shows(state, mesh),
            None => state.components && part.component.is_some_and(|c| self.has_body(c)),
        }))
    }

    /// Whether a component is more than a hole or a test point. The scene has a box for those
    /// too, which would cover the hole.
    fn has_body(&self, component: usize) -> bool {
        let pads = self.board.pads.iter();
        pads.filter(|p| p.component == Some(component)).count() > 1
    }

    /// The pads a name such as `U1.9` stands for. A pad made of several pieces has them all.
    pub fn pads(&self, name: &str) -> BTreeSet<usize> {
        (0..self.board.pads.len())
            .filter(|&i| self.pad_name(i).as_deref() == Some(name))
            .collect()
    }

    /// The name of a pad: its component and its number.
    pub fn pad_name(&self, index: usize) -> Option<String> {
        let pad = self.board.pads.get(index)?;
        let component = self.board.components.get(pad.component?)?;
        (!pad.number.is_empty()).then(|| format!("{}.{}", component.designator, pad.number))
    }

    /// The copper of the selected pad on the layers shown, for [`Scene3dView::set_net_overlay`].
    ///
    /// [`Scene3dView::set_net_overlay`]: ecad_egui::scene3d::Scene3dView::set_net_overlay
    pub fn pad_overlay(&self, state: &State) -> Option<Arc<Scene3dData>> {
        let pads = self.pads(state.pad.as_deref()?);
        let mut copper = build_pad_overlay(&self.board, &SceneOptions::default(), &pads);
        copper.meshes.retain(|mesh| shows(state, mesh));
        Some(Arc::new(Scene3dData::board_only(&copper)))
    }
}

fn shows(state: &State, mesh: &Mesh) -> bool {
    if mesh.name == "lid" {
        return state.lid;
    }
    !state.hidden.contains(mesh.layer.id())
        && mesh
            .requires
            .is_none_or(|layer| !state.hidden.contains(layer.id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields;
    use ecad_model::board::PadKind;
    use ecad_model::layer::Layer;

    #[test]
    fn the_snapshot_has_what_the_example_needs() {
        let b = BoardScene::load().unwrap().board;
        assert_eq!(b.copper_layer_count, 2);
        for side in [Layer::Copper(0), Layer::BOTTOM_COPPER] {
            assert!(b.tracks.iter().any(|t| t.layer == side));
        }
        assert_eq!(b.vias.len(), 15);
        assert_eq!(b.zones.len(), 1);
        let bare = b.pads.iter().filter(|p| p.kind == PadKind::NonPlated);
        assert_eq!(bare.count(), 2);
    }

    #[test]
    fn the_fields_are_centred_on_the_pads_they_name() {
        let b = BoardScene::load().unwrap();
        for (name, at) in [("U1.9", fields::PAD), ("C3.1", fields::OTHER_PAD)] {
            let pads = b.pads(name);
            let pad = &b.board.pads[*pads.first().unwrap()];
            let x = (pad.position.x - b.scene.origin.x) as f64 / 1e6;
            let y = (pad.position.y - b.scene.origin.y) as f64 / 1e6;
            assert!((x - at[0]).abs() < 1e-9 && (y - at[1]).abs() < 1e-9);
            assert!((b.scene.thickness / 2.0 - at[2]).abs() < 0.05);
        }
        assert_eq!(b.pads("U1.17").len(), 9);
        assert!(b.pads("U9.1").is_empty());
    }

    #[test]
    fn a_hidden_layer_and_the_lid_leave_the_scene_and_nothing_else_does() {
        let b = BoardScene::load().unwrap();
        let mut state = State {
            lid: true,
            ..State::default()
        };
        let all = b.visible(&state).meshes.len();
        // The test point and the two mounting holes get no box.
        assert_eq!(all, b.data.meshes.len() - 3);
        state.lid = false;
        assert_eq!(b.visible(&state).meshes.len(), all - 1);
        state.hidden.insert("top_copper");
        let top = pcb_scene3d::SceneLayer::TopCopper;
        let gone = (b.scene.meshes.iter())
            .filter(|m| m.layer == top || m.requires == Some(top))
            .count();
        assert!(gone > 0);
        assert_eq!(b.visible(&state).meshes.len(), all - 1 - gone);
    }

    #[test]
    fn a_pad_is_highlighted_only_on_the_layers_shown() {
        let b = BoardScene::load().unwrap();
        let mut state = State::default();
        assert!(b.pad_overlay(&state).is_none());
        state.pad = Some("U1.9".to_owned());
        assert!(b.pad_overlay(&state).unwrap().triangle_count() > 0);
        state.hidden.insert("top_copper");
        assert_eq!(b.pad_overlay(&state).unwrap().triangle_count(), 0);
    }
}
