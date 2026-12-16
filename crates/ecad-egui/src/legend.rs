//! A layer legend: visibility toggles, colour swatches and the active layer.

use ecad_draw::LayerKind;
use egui::{Color32, RichText, Ui};
use rusty_components::{Button, Glyph, Size, Theme, Variant};

use crate::canvas::DrawingView;

fn c32(c: ecad_draw::Rgba) -> Color32 {
    let [r, g, b, _] = c.0;
    Color32::from_rgb(r, g, b)
}

/// Lists the view's layers. Clicking a name makes the layer active, the eye toggles it,
/// Alt-click (or the context menu) shows only that layer. Returns whether anything changed.
pub fn layer_legend(ui: &mut Ui, view: &mut DrawingView) -> bool {
    let theme = Theme::of(ui);
    let mut changed = false;
    let layers: Vec<(String, String, LayerKind, ecad_draw::Rgba)> = view
        .drawing()
        .layers
        .iter()
        .map(|l| (l.key.clone(), l.name.clone(), l.kind, l.color))
        .collect();
    ui.horizontal(|ui| {
        if ui
            .add(Button::new("All").size(Size::Sm).variant(Variant::Ghost))
            .clicked()
        {
            for (k, ..) in &layers {
                view.visible.insert(k.clone(), true);
            }
            changed = true;
        }
        if ui
            .add(Button::new("Copper").size(Size::Sm).variant(Variant::Ghost))
            .clicked()
        {
            for (k, _, kind, _) in &layers {
                view.visible.insert(
                    k.clone(),
                    matches!(
                        kind,
                        LayerKind::Copper | LayerKind::Outline | LayerKind::Drill
                    ),
                );
            }
            changed = true;
        }
        if ui
            .add(
                Button::new("Defaults")
                    .size(Size::Sm)
                    .variant(Variant::Ghost),
            )
            .clicked()
        {
            let defaults: Vec<(String, bool)> = view
                .drawing()
                .layers
                .iter()
                .map(|l| (l.key.clone(), l.visible))
                .collect();
            for (k, v) in defaults {
                view.visible.insert(k, v);
            }
            view.active_layer = None;
            changed = true;
        }
    });
    for (key, name, _kind, color) in &layers {
        let vis = view.is_visible(key);
        let active = view.active_layer.as_deref() == Some(key.as_str());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let eye = if vis { Glyph::Eye } else { Glyph::EyeSlash };
            if ui
                .add(
                    Button::icon(eye, if vis { "Hide layer" } else { "Show layer" })
                        .size(Size::Xs)
                        .variant(Variant::Ghost),
                )
                .clicked()
            {
                view.visible.insert(key.clone(), !vis);
                changed = true;
            }
            let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter().rect_filled(
                rect,
                3.0,
                c32(*color).gamma_multiply(if vis { 1.0 } else { 0.35 }),
            );
            let text = RichText::new(name)
                .size(theme.tokens.font_size_sm)
                .color(if vis { theme.text() } else { theme.muted() });
            let r = ui.selectable_label(active, if active { text.strong() } else { text });
            if r.clicked() {
                if ui.input(|i| i.modifiers.alt) {
                    for (k, ..) in &layers {
                        view.visible.insert(k.clone(), k == key || k == "holes");
                    }
                } else {
                    view.active_layer = if active { None } else { Some(key.clone()) };
                    view.visible.insert(key.clone(), true);
                }
                changed = true;
            }
            r.context_menu(|ui| {
                if ui.button("Show this layer only").clicked() {
                    for (k, ..) in &layers {
                        view.visible.insert(k.clone(), k == key || k == "holes");
                    }
                    changed = true;
                    ui.close();
                }
                if ui.button("Make active layer").clicked() {
                    view.active_layer = Some(key.clone());
                    changed = true;
                    ui.close();
                }
            });
        });
    }
    changed
}
