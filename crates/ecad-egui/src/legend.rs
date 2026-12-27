//! Lists beside a view, made of the `rusty-components` widgets: its layers with their switches
//! and colours, and what the mouse does in it.

use ecad_draw::LayerKind;
use ecad_model::Board;
use egui::{Color32, Response, ScrollArea, Sense, Ui, Vec2, vec2};
use rusty_components::{
    Button, Glyph, List, ListRow, Menu, MenuItem, Size, Theme, Variant, context_menu, tooltip,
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
#[non_exhaustive]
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

/// A list of layers of any view, 2D or 3D: an eye button, a colour and a name for each,
/// from left to right. The context menu of a row has `Show only this layer`, which Alt-click does
/// too, `Show all` and `Hide all`. The list is one tab stop, the arrow keys move between its rows,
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

    /// [`Self::show`] with more items after `Hide all` in the context menu.
    pub fn show_with(
        self,
        ui: &mut Ui,
        mut more: impl FnMut(&mut Menu<'_>),
    ) -> Option<LayerAction> {
        let mut asked = None;
        let mut rows = |ui: &mut Ui| {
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
                    asked = asked.or(self.row(list, i, row, &mut more));
                }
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
        more: &mut impl FnMut(&mut Menu<'_>),
    ) -> Option<LayerAction> {
        let mut asked = None;
        let item = ListRow::new(&row.key, &row.name)
            .action()
            .current(row.active)
            .size(Size::Xs);
        let lead = |ui: &mut Ui| {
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
            // Takes clicks for the context menu, without being a stop of the Tab key.
            let (rect, swatch) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::CLICK);
            let color = row.color.gamma_multiply(if row.shown { 1.0 } else { 0.35 });
            ui.painter().rect_filled(rect, 2.0, color);
            (eye, swatch)
        };
        let ((eye, swatch), name, ()) = list.row_between(item, lead, |_| ());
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
        for part in [&name, &eye, &swatch] {
            context_menu(part, |menu| {
                let only = MenuItem::new("Show only this layer").enabled(!alone);
                if menu.add(only).clicked() {
                    asked = Some(LayerAction::Only(i));
                }
                menu.separator();
                for (label, on, action) in [
                    ("Show all", true, LayerAction::ShowAll),
                    ("Hide all", false, LayerAction::HideAll),
                ] {
                    let of_use = self.rows.iter().any(|r| r.shown != on);
                    if menu.add(MenuItem::new(label).enabled(of_use)).clicked() {
                        asked = Some(action);
                    }
                }
                more(menu);
            });
        }
        asked
    }
}

/// A row for what the host draws over a view, such as one kind of marker. The view does not know
/// it: the host reads [`shown`](Self::shown) after the list and passes only the overlays to show.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct OverlayLayer {
    /// Identifies the row between frames. No layer of the view may have the same key.
    pub key: String,
    /// Name shown and read out.
    pub name: String,
    /// Colour beside the name.
    pub color: Color32,
    /// Whether it is shown.
    pub shown: bool,
    /// Whether `Defaults` shows it.
    pub shown_by_default: bool,
}

impl OverlayLayer {
    /// A row that is as `Defaults` makes it.
    pub fn new(
        key: impl Into<String>,
        name: impl Into<String>,
        color: Color32,
        shown_by_default: bool,
    ) -> Self {
        Self {
            key: key.into(),
            name: name.into(),
            color,
            shown: shown_by_default,
            shown_by_default,
        }
    }

    /// Whether it is shown now.
    #[must_use]
    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }
}

/// The rows of `overlays`, which are listed before those of the view: they are drawn over them.
pub(crate) fn overlay_rows(overlays: &[OverlayLayer]) -> impl Iterator<Item = ListedLayer> {
    overlays.iter().map(|overlay| ListedLayer {
        key: overlay.key.clone(),
        name: overlay.name.clone(),
        color: overlay.color,
        shown: overlay.shown,
        active: false,
    })
}

/// Does what was asked of a list that starts with `overlays`, as far as it is about them. Returns
/// what is left to do for the layers of the view, with their own indices.
pub(crate) fn switch_overlays(
    overlays: &mut [OverlayLayer],
    asked: LayerAction,
) -> Option<LayerAction> {
    let count = overlays.len();
    let mut show = |shown: &dyn Fn(usize) -> bool| {
        for (i, overlay) in overlays.iter_mut().enumerate() {
            overlay.shown = shown(i);
        }
    };
    match asked {
        LayerAction::ShowAll => show(&|_| true),
        LayerAction::HideAll => show(&|_| false),
        LayerAction::Only(i) => {
            show(&|k| k == i);
            return Some(match i.checked_sub(count) {
                Some(layer) => LayerAction::Only(layer),
                None => LayerAction::HideAll,
            });
        }
        LayerAction::Toggle(i) | LayerAction::Activate(i) => {
            if let Some(overlay) = overlays.get_mut(i) {
                overlay.shown = !overlay.shown;
                return None;
            }
            let layer = i - count;
            return Some(if matches!(asked, LayerAction::Toggle(_)) {
                LayerAction::Toggle(layer)
            } else {
                LayerAction::Activate(layer)
            });
        }
    }
    Some(asked)
}

/// How [`layer_legend_with`] lists the layers of a view.
#[derive(Debug, Clone, Copy, Default)]
pub struct LegendOptions<'a> {
    /// Lists the layers of this board from the top face down, whichever side is viewed
    /// ([`Drawing::physical_order`](ecad_draw::Drawing::physical_order)). Without it the layers are in the order in which they are drawn.
    pub stack: Option<&'a Board>,
    /// Scrolls the rows when they are higher than this, in points.
    pub max_height: Option<f32>,
    /// Leaves `Copper` and `Defaults` out of the context menu.
    pub plain: bool,
}

/// Lists the view's layers. Clicking a name makes the layer active, the eye toggles it,
/// Alt-click shows only that layer. The context menu of a row does that too, and shows all layers,
/// none, the copper or the default ones. Returns whether anything changed.
pub fn layer_legend(ui: &mut Ui, view: &mut DrawingView) -> bool {
    layer_legend_with(ui, view, LegendOptions::default())
}

/// [`layer_legend`] with options.
pub fn layer_legend_with(ui: &mut Ui, view: &mut DrawingView, options: LegendOptions<'_>) -> bool {
    layer_legend_with_overlays(ui, view, options, &mut [])
}

/// [`layer_legend_with`] with a row above the layers for each of `overlays`. Their eye and their
/// name show or hide them, and the menu treats them as layers, except that `Copper` leaves them as
/// they are.
pub fn layer_legend_with_overlays(
    ui: &mut Ui,
    view: &mut DrawingView,
    options: LegendOptions<'_>,
    overlays: &mut [OverlayLayer],
) -> bool {
    let count = overlays.len();
    let layers = view.drawing().layers.iter().map(|l| {
        let [r, g, b, _] = l.color.0;
        ListedLayer {
            key: l.key.clone(),
            name: l.name.clone(),
            color: Color32::from_rgb(r, g, b),
            shown: view.is_visible(&l.key),
            active: view.active_layer.as_ref() == Some(&l.key),
        }
    });
    let listed: Vec<ListedLayer> = overlay_rows(overlays).chain(layers).collect();
    let order: Option<Vec<usize>> = options.stack.map(|board| {
        let layers = view.drawing().physical_order(board);
        (0..count)
            .chain(layers.into_iter().map(|i| i + count))
            .collect()
    });
    let mut list = LayerList::new(&listed);
    if let Some(order) = &order {
        list = list.order(order);
    }
    if let Some(height) = options.max_height {
        list = list.max_height(height);
    }
    let (mut copper, mut defaults) = (false, false);
    let asked = list.show_with(ui, |menu| {
        if options.plain {
            return;
        }
        let layers = &view.drawing().layers;
        if layers.iter().any(|l| l.kind == LayerKind::Copper) {
            copper |= menu.item("Copper").clicked();
        }
        defaults |= menu.item("Defaults").clicked();
    });
    let changed = copper || defaults || asked.is_some();
    let asked = asked.and_then(|asked| switch_overlays(overlays, asked));
    let rows = &listed[count..];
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
    if defaults {
        view.show_default_layers();
        for overlay in overlays {
            overlay.shown = overlay.shown_by_default;
        }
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
    changed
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
        Menu::show_inline(ui, Size::Md, |menu| {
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
