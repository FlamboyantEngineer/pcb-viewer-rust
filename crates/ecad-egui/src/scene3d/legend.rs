//! The layers of a 3D view with switches.

use ecad_model::Board;
use egui::{RichText, Ui};
use rusty_components::{Button, Glyph, Size, Theme, Variant};

use super::Scene3dView;

/// Lists the layers that the scene of `view` has, with an eye that shows or hides each. A click on
/// a name does the same, an Alt-click or the context menu shows only that layer. `board` gives the
/// names of the inner layers. Returns whether anything changed.
pub fn scene_legend(ui: &mut Ui, view: &mut Scene3dView, board: &Board) -> bool {
    let rows = view.layer_rows();
    let mut layers = view.layers.clone();
    ui.horizontal(|ui| {
        for (label, on) in [("Show all", true), ("Hide all", false)] {
            let button = Button::new(label).variant(Variant::Ghost).size(Size::Xs);
            let useful = rows.iter().any(|row| row.visible != on);
            if ui.add_enabled(useful, button).clicked() {
                layers.set_all(on);
            }
        }
    });
    let shown = rows.iter().filter(|row| row.visible).count();
    for row in rows {
        let name = row.layer.label(board);
        let asked = ui.horizontal(|ui| legend_row(ui, &name, row, shown > 1));
        match asked.inner {
            Some(Asked::Turn) => layers.set(row.layer, !row.visible),
            Some(Asked::Only) => layers.isolate(row.layer),
            None => {}
        }
    }
    let changed = layers != view.layers;
    view.layers = layers;
    changed
}

enum Asked {
    Turn,
    Only,
}

fn legend_row(ui: &mut Ui, name: &str, row: super::LayerRow, others: bool) -> Option<Asked> {
    let theme = Theme::of(ui);
    let (glyph, ink) = if row.visible {
        (Glyph::Eye, theme.text())
    } else {
        (Glyph::EyeSlash, theme.muted())
    };
    let eye = Button::icon(glyph, format!("{name} visibility"));
    let eye = ui.add(eye.variant(Variant::Ghost).size(Size::Xs));
    let (swatch, color) = ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::click());
    ui.painter().rect_filled(swatch, 2.0, row.color);
    let text = RichText::new(name)
        .size(theme.tokens.font_size_sm)
        .color(ink);
    let label = ui.add(egui::Label::new(text).sense(egui::Sense::click()));
    let mut asked = None;
    if eye.clicked() || color.clicked() || label.clicked() {
        asked = Some(if ui.input(|i| i.modifiers.alt) {
            Asked::Only
        } else {
            Asked::Turn
        });
    }
    let whole = eye.union(color).union(label);
    whole.context_menu(|ui| {
        let only = egui::Button::new("Show only this layer");
        if ui.add_enabled(!row.visible || others, only).clicked() {
            asked = Some(Asked::Only);
            ui.close();
        }
    });
    asked
}
