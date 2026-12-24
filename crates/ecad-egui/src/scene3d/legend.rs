//! The layers of a 3D view with switches.

use ecad_model::Board;
use egui::Ui;

use super::Scene3dView;
use crate::legend::{LayerAction, LayerList, ListedLayer};

/// Lists the layers that the scene of `view` has, as [`LayerList`] does: the eye and the name
/// show or hide a layer, an Alt-click or the context menu shows only that one. `board` gives the
/// names of the inner layers. Returns whether anything was asked for.
pub fn scene_legend(ui: &mut Ui, view: &mut Scene3dView, board: &Board) -> bool {
    scene_legend_within(ui, view, board, f32::INFINITY)
}

/// [`scene_legend`] whose rows scroll when they are higher than `max_height` points. `Show all` and
/// `Hide all` stay above them.
pub fn scene_legend_within(
    ui: &mut Ui,
    view: &mut Scene3dView,
    board: &Board,
    max_height: f32,
) -> bool {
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
    let mut list = LayerList::new(&listed);
    if max_height.is_finite() {
        list = list.max_height(max_height);
    }
    let Some(asked) = list.show(ui) else {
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
