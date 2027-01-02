//! The controls of a 3D view: its layers with switches, and how it is looked at.

use ecad_model::Board;
use egui::Ui;
use rusty_components::{Button, Glyph, Size};

use super::{Projection, Scene3dView};
use crate::legend::{
    LayerAction, LayerList, ListedLayer, OverlayLayer, overlay_rows, shared_start, switch_overlays,
};
use crate::words::{ViewWord, say};

/// Lists the layers that the scene of `view` has, as [`LayerList`] does: the eye and the name
/// show or hide a layer, an Alt-click shows only that one, and the context menu has that,
/// `Show all` and `Hide all`. `board` gives the names of the inner layers. Returns whether anything
/// was asked for.
pub fn scene_legend(ui: &mut Ui, view: &mut Scene3dView, board: &Board) -> bool {
    scene_legend_within(ui, view, board, f32::INFINITY)
}

/// [`scene_legend`] whose rows scroll when they are higher than `max_height` points.
pub fn scene_legend_within(
    ui: &mut Ui,
    view: &mut Scene3dView,
    board: &Board,
    max_height: f32,
) -> bool {
    scene_legend_with_overlays(ui, view, board, max_height, &mut [])
}

/// [`scene_legend_within`] with a row above the layers for each of `overlays`, which the menu treats
/// as layers.
pub fn scene_legend_with_overlays(
    ui: &mut Ui,
    view: &mut Scene3dView,
    board: &Board,
    max_height: f32,
    overlays: &mut [OverlayLayer],
) -> bool {
    let rows = view.layer_rows();
    let layers = rows.iter().map(|row| ListedLayer {
        key: row.layer.id().to_owned(),
        name: row.layer.label(board),
        color: row.color,
        shown: row.visible,
        active: false,
    });
    let listed: Vec<ListedLayer> = overlay_rows(overlays).chain(layers).collect();
    let start = shared_start(board.layers.iter().map(|l| l.name.as_str()));
    let mut list = LayerList::new(&listed).without_start(start);
    if max_height.is_finite() {
        list = list.max_height(max_height);
    }
    let Some(asked) = list.show(ui) else {
        return false;
    };
    let Some(asked) = switch_overlays(overlays, asked) else {
        return true;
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

/// A cube without perspective.
const CUBE: Glyph = Glyph::outline(
    "cube",
    "m21 7.5-9-5.25L3 7.5m18 0-9 5.25m9-5.25v9l-9 5.25M3 7.5l9 5.25M3 7.5v9l9 5.25m0-9v9",
);

/// The buttons of every 3D view, as icons with their names in tooltips: `Fit to view`, `Orthographic`
/// for [`OrbitCamera::projection`](super::OrbitCamera::projection) and `Wireframe` for
/// [`Scene3dView::wireframe`]. The host lays them out in the row it wants and can add its own. Returns
/// whether a switch changed, for a host that keeps them.
pub fn scene_controls(ui: &mut Ui, view: &mut Scene3dView) -> bool {
    let name = say(ui.ctx(), ViewWord::FitToView);
    let fit = Button::icon(Glyph::ZoomFit, name).size(Size::Sm);
    if ui.add(fit).clicked() {
        view.fit();
    }
    let is_parallel = view.camera.projection == Projection::Parallel;
    let glyph = if is_parallel {
        CUBE
    } else {
        Glyph::CubePerspective
    };
    let words = [ViewWord::Orthographic, ViewWord::AboutOrthographic];
    let turn = switch(ui, glyph, words, is_parallel);
    if turn {
        view.camera.projection = if is_parallel {
            Projection::Perspective
        } else {
            Projection::Parallel
        };
    }
    let glyph = if view.wireframe {
        Glyph::SphereWireframe
    } else {
        Glyph::SphereFaceted
    };
    let words = [ViewWord::Wireframe, ViewWord::AboutWireframe];
    let lines = switch(ui, glyph, words, view.wireframe);
    if lines {
        view.wireframe = !view.wireframe;
    }
    turn || lines
}

/// A button with its name and, in the tooltip, what it is about.
fn switch(ui: &mut Ui, glyph: Glyph, words: [ViewWord<'_>; 2], is_on: bool) -> bool {
    let [name, about] = words.map(|word| say(ui.ctx(), word));
    let tooltip = format!("{name}: {about}");
    let button = Button::icon(glyph, name)
        .size(Size::Sm)
        .selected(is_on)
        .tooltip(tooltip);
    ui.add(button).clicked()
}
