//! Lists beside a view, made of the `rusty-components` widgets: its layers with their switches
//! and colours, and what the mouse does in it.

use ecad_draw::LayerKind;
use ecad_draw::board::RatsnestLines;
use ecad_model::Board;
use egui::{Align, Color32, Layout, Response, ScrollArea, Sense, Ui, UiBuilder, Vec2, vec2};
use rusty_components::{
    Button, Glyph, List, ListRow, MenuItem, Size, Theme, Variant, context_menu, tooltip,
};

use crate::canvas::DrawingView;
use crate::navigation::{Motion, NavigationScheme, ViewKind};

/// One row of a [`LayerList`].
#[derive(Debug, Clone, PartialEq)]
pub struct ListedLayer {
    /// Identifies the layer between frames, unique in the list.
    pub key: String,
    /// Name shown and read out.
    pub name: String,
    /// Colour of its artwork.
    pub color: Color32,
    /// Whether it is shown in the view.
    pub shown: bool,
    /// Whether it is the active layer.
    pub active: bool,
}

/// What a person asked of a [`LayerList`]. The numbers are row indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerAction {
    /// Shows a hidden layer or hides a shown one.
    Toggle(usize),
    /// Shows this layer and hides all others.
    Only(usize),
    /// The name was pressed.
    Activate(usize),
    /// Shows every layer.
    ShowAll,
    /// Hides every layer.
    HideAll,
}

/// Side of the square in a layer's colour.
const SWATCH: f32 = 12.0;
/// Space between the eye and the colour.
const GAP: f32 = 4.0;

/// Room at the left of the names for the eye and the colour. The names bring their own padding.
fn lead_width(ui: &Ui) -> f32 {
    Size::Xs.control_height(Theme::of(ui).tokens) + GAP + SWATCH
}

/// A list of layers of any view, 2D or 3D: an eye button, a colour and a name for each,
/// from left to right, `Show all` and `Hide all` above, and `Show only this layer` in the context
/// menu of a row and on Alt-click. The list is one tab stop, the arrow keys move between its rows,
/// and the eyes and menus are reached from the keyboard too. It changes nothing by itself.
#[derive(Debug)]
#[must_use = "show it with `list.show(ui)`"]
pub struct LayerList<'a> {
    rows: &'a [ListedLayer],
    order: Option<&'a [usize]>,
    max_height: Option<f32>,
}

impl<'a> LayerList<'a> {
    /// A list of `rows`.
    pub fn new(rows: &'a [ListedLayer]) -> Self {
        Self {
            rows,
            order: None,
            max_height: None,
        }
    }

    /// Lists the rows in this order, by index. The actions keep the indices of `rows`.
    pub fn order(mut self, order: &'a [usize]) -> Self {
        self.order = Some(order);
        self
    }

    /// Scrolls the rows when they are higher than this, in points.
    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = Some(height);
        self
    }

    /// Shows the list and returns what was asked.
    pub fn show(self, ui: &mut Ui) -> Option<LayerAction> {
        self.show_with(ui, |_| ())
    }

    /// [`Self::show`] with more buttons after `Hide all`.
    pub fn show_with(self, ui: &mut Ui, more: impl FnOnce(&mut Ui)) -> Option<LayerAction> {
        let mut asked = None;
        ui.horizontal_wrapped(|ui| {
            for (label, on, action) in [
                ("Show all", true, LayerAction::ShowAll),
                ("Hide all", false, LayerAction::HideAll),
            ] {
                let of_use = self.rows.iter().any(|r| r.shown != on);
                if ui.add(small(label).enabled(of_use)).clicked() {
                    asked = Some(action);
                }
            }
            more(ui);
        });
        let mut rows = |ui: &mut Ui| {
            let mut names = ui.available_rect_before_wrap();
            names.min.x += lead_width(ui);
            let names = UiBuilder::new().max_rect(names);
            ui.scope_builder(names, |ui| {
                List::new("layers").label("Layers").show(ui, |list| {
                    let every: Vec<usize>;
                    let order = if let Some(order) = self.order {
                        order
                    } else {
                        every = (0..self.rows.len()).collect();
                        &every
                    };
                    for &i in order {
                        let Some(row) = self.rows.get(i) else {
                            continue;
                        };
                        asked = asked.or(self.row(list, i, row));
                    }
                })
            });
        };
        match self.max_height {
            Some(height) => {
                ScrollArea::vertical().max_height(height).show(ui, rows);
            }
            None => rows(ui),
        }
        asked
    }

    fn row(
        &self,
        list: &mut rusty_components::ListUi<'_>,
        i: usize,
        row: &ListedLayer,
    ) -> Option<LayerAction> {
        let mut asked = None;
        let item = ListRow::new(&row.key, &row.name)
            .action()
            .current(row.active)
            .size(Size::Xs);
        let name = list.row(item);
        // A list row has room for controls only after its name, so these go beside the list.
        let mut lead = name.rect;
        lead.max.x = name.rect.min.x;
        lead.min.x = lead.max.x - lead_width(list.ui());
        let mut ui = list.ui().new_child(
            UiBuilder::new()
                .id_salt(&row.key)
                .max_rect(lead)
                .layout(Layout::left_to_right(Align::Center)),
        );
        ui.spacing_mut().item_spacing.x = GAP;
        let glyph = if row.shown {
            Glyph::Eye
        } else {
            Glyph::EyeSlash
        };
        let eye = Button::icon(glyph, format!("Show {}", row.name))
            .selected(row.shown)
            .variant(Variant::Ghost)
            .size(Size::Xs);
        let eye = ui.add(eye);
        let (swatch, _) = ui.allocate_exact_size(Vec2::splat(SWATCH), Sense::hover());
        let color = row.color.gamma_multiply(if row.shown { 1.0 } else { 0.35 });
        ui.painter().rect_filled(swatch, 2.0, color);
        if name.clicked() {
            asked = Some(if name.ctx.input(|i| i.modifiers.alt) {
                LayerAction::Only(i)
            } else {
                LayerAction::Activate(i)
            });
        }
        if eye.clicked() {
            asked = Some(LayerAction::Toggle(i));
        }
        let alone = row.shown && self.rows.iter().filter(|r| r.shown).count() == 1;
        for part in [&name, &eye] {
            context_menu(part, |menu| {
                let only = MenuItem::new("Show only this layer").enabled(!alone);
                if menu.add(only).clicked() {
                    asked = Some(LayerAction::Only(i));
                }
            });
        }
        asked
    }
}

fn small(label: &str) -> Button {
    Button::new(label).size(Size::Xs).variant(Variant::Ghost)
}

/// How [`layer_legend_with`] lists the layers of a view.
#[derive(Debug, Clone, Copy, Default)]
pub struct LegendOptions<'a> {
    /// Lists the layers of this board from the top face down, whichever side is viewed
    /// ([`Drawing::physical_order`](ecad_draw::Drawing::physical_order)). Without it the layers are in the order in which they are drawn.
    pub stack: Option<&'a Board>,
    /// Scrolls the rows when they are higher than this, in points.
    pub max_height: Option<f32>,
    /// Leaves out the buttons `Copper`, `Defaults` and `Curved ratsnest`.
    pub plain: bool,
}

/// Lists the view's layers. Clicking a name makes the layer active, the eye toggles it,
/// Alt-click (or the context menu) shows only that layer. A board with missing connections has a
/// button that bends their lines. Returns whether anything changed.
pub fn layer_legend(ui: &mut Ui, view: &mut DrawingView) -> bool {
    layer_legend_with(ui, view, LegendOptions::default())
}

/// [`layer_legend`] with options.
pub fn layer_legend_with(ui: &mut Ui, view: &mut DrawingView, options: LegendOptions<'_>) -> bool {
    let rows: Vec<ListedLayer> = view
        .drawing()
        .layers
        .iter()
        .map(|l| {
            let [r, g, b, _] = l.color.0;
            ListedLayer {
                key: l.key.clone(),
                name: l.name.clone(),
                color: Color32::from_rgb(r, g, b),
                shown: view.is_visible(&l.key),
                active: view.active_layer.as_ref() == Some(&l.key),
            }
        })
        .collect();
    let order = options
        .stack
        .map(|board| view.drawing().physical_order(board));
    let mut list = LayerList::new(&rows);
    if let Some(order) = &order {
        list = list.order(order);
    }
    if let Some(height) = options.max_height {
        list = list.max_height(height);
    }
    let curved = view.shown_ratsnest_lines() == RatsnestLines::Curved;
    let (mut copper, mut defaults, mut bend) = (false, false, false);
    let asked = list.show_with(ui, |ui| {
        if options.plain {
            return;
        }
        let layers = &view.drawing().layers;
        if layers.iter().any(|l| l.kind == LayerKind::Copper) {
            copper = ui.add(small("Copper")).clicked();
        }
        defaults = ui.add(small("Defaults")).clicked();
        if view.has_ratsnest() {
            bend = ui.add(small("Curved ratsnest").selected(curved)).clicked();
        }
    });
    let drawing = view.drawing().clone();
    let show = |view: &mut DrawingView, shown: &dyn Fn(usize) -> bool| {
        for (i, row) in rows.iter().enumerate() {
            view.visible.insert(row.key.clone(), shown(i));
        }
    };
    if copper {
        show(view, &|i| {
            matches!(
                drawing.layers[i].kind,
                LayerKind::Copper | LayerKind::Outline | LayerKind::Drill
            )
        });
    }
    if bend {
        view.ratsnest_lines = Some(if curved {
            RatsnestLines::Straight
        } else {
            RatsnestLines::Curved
        });
    }
    if defaults {
        view.show_default_layers();
    }
    match asked {
        Some(LayerAction::ShowAll) => show(view, &|_| true),
        Some(LayerAction::HideAll) => show(view, &|_| false),
        Some(LayerAction::Toggle(i)) => {
            show(view, &|k| rows[k].shown != (k == i));
        }
        Some(LayerAction::Only(i)) => {
            show(view, &|k| k == i);
            view.active_layer = Some(rows[i].key.clone());
        }
        Some(LayerAction::Activate(i)) => {
            let row = &rows[i];
            view.active_layer = (!row.active).then(|| row.key.clone());
            view.visible.insert(row.key.clone(), true);
        }
        None => {}
    }
    copper || defaults || bend || asked.is_some()
}

/// Names the mouse gestures of a view, from the table the view acts on, and lets a person choose
/// another scheme in the menu that a click opens. The host puts it where it wants, for example
/// in an area over the corner of the view.
pub fn navigation_legend(ui: &mut Ui, scheme: &mut NavigationScheme, kind: ViewKind) -> Response {
    let color = Theme::of(ui).text();
    let bindings = scheme.bindings(kind);
    let texts: Vec<String> = bindings
        .iter()
        .map(|b| format!("{} · {}", b.motion.label(), b.gesture))
        .collect();
    let row = ui
        .horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(9.0, 2.0);
            for (binding, text) in bindings.iter().zip(&texts) {
                let font = egui::FontId::proportional(12.0);
                let galley = ui.painter().layout_no_wrap(text.clone(), font, color);
                let size = vec2(galley.size().x + 19.0, 18.0);
                let (at, _) = ui.allocate_exact_size(size, Sense::hover());
                let icon = egui::Rect::from_center_size(
                    at.left_center() + vec2(7.5, 0.0),
                    Vec2::splat(15.0),
                );
                glyph(binding.motion).paint(ui.painter(), icon, color);
                let left = at.left_center() + vec2(19.0, -galley.size().y / 2.0);
                ui.painter().galley(left, galley, color);
            }
        })
        .response
        .interact(Sense::click());
    let name = format!("Mouse navigation, {}: {}", scheme.label(), texts.join(", "));
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    if row.has_focus() {
        let stroke = ui.visuals().selection.stroke;
        let outside = egui::StrokeKind::Outside;
        ui.painter().rect_stroke(row.rect, 2.0, stroke, outside);
    }
    let popup = egui::Popup::menu(&row).id(row.id.with("schemes"));
    let popup = popup.open_memory(
        (row.clicked() || row.secondary_clicked()).then_some(egui::SetOpenCommand::Toggle),
    );
    popup.frame(egui::Frame::NONE).show(|ui| {
        rusty_components::Menu::show_inline(ui, Size::Md, |menu| {
            for other in NavigationScheme::ALL {
                menu.radio(scheme, other, other.label());
            }
        });
    });
    tooltip(row, "Choose how the mouse moves the view")
}

fn glyph(motion: Motion) -> Glyph {
    match motion {
        Motion::Pan => Glyph::Pan,
        Motion::Zoom => Glyph::ZoomPerspective,
        Motion::Orbit => Glyph::Orbit,
        Motion::Select => Glyph::BorderOutside,
    }
}
