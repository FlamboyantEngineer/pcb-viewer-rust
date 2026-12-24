//! The layers of a 3D view with switches.

use ecad_model::Board;
use egui::Ui;

use super::Scene3dView;
use crate::legend::{LayerAction, LayerList, ListedLayer};

/// Lists the layers that the scene of `view` has, as [`LayerList`] does: the eye and the name
/// show or hide a layer, an Alt-click or the context menu shows only that one. `board` gives the
/// names of the inner layers. Returns whether anything was asked for.
pub fn scene_legend(ui: &mut Ui, view: &mut Scene3dView, board: &Board) -> bool {
    let rows = view.layer_rows();
    let listed: Vec<ListedLayer> = rows
        .iter()
        .map(|row| ListedLayer {
            key: row.layer.id().into_owned(),
            name: row.layer.label(board),
            color: row.color,
            shown: row.visible,
            active: false,
        })
        .collect();
    let Some(asked) = LayerList::new(&listed).show(ui) else {
        return false;
    };
    let layers = &mut view.layers;
    match asked {
        LayerAction::ShowAll => layers.set_all(true),
        LayerAction::HideAll => layers.set_all(false),
        LayerAction::Toggle(i) | LayerAction::Activate(i) => {
            layers.set(rows[i].layer, !rows[i].visible);
        }
        LayerAction::Only(i) => layers.isolate(rows[i].layer),
    }
    true
}
