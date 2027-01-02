//! Lists beside a view, made of the `rusty-components` widgets: its layers with their switches
//! and colours, and what the mouse does in it.

use ecad_draw::LayerKind;
use ecad_model::Board;
use egui::{Color32, Response, ScrollArea, Sense, Ui, Vec2, vec2};
use rusty_components::theme::Weight;
use rusty_components::{
    Button, Glyph, List, ListRow, Menu, MenuItem, Size, Theme, Variant, context_menu, tooltip,
};

use crate::canvas::DrawingView;
use crate::navigation::{Motion, NavigationScheme, ViewKind, ZOOM_STEP};
use crate::words::{ViewWord, say};

/// One row of a [`LayerList`].
#[derive(Debug, Clone, PartialEq)]
pub struct ListedLayer {
    /// Identifies the layer between frames, unique in the list.
    pub key: String,
    /// Name shown and read out.
    pub name: String,
    /// Colour of its artwork. `None` for a layer that has no colour of its own, such as the models of parts: its
    /// row has no square, and its name is still in line with the others.
    pub color: Option<Color32>,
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

/// A list of layers of any view, 2D or 3D: an eye button, the colour if the layer has one, and a name for each,
/// from left to right. The context menu of a row has `Show only this layer`, which Alt-click does
/// too, `Show all` and `Hide all`. The list is one tab stop, the arrow keys move between its rows,
/// and the eyes and menus are reached from the keyboard too. It changes nothing by itself.
#[derive(Debug)]
#[must_use = "show it with `list.show(ui)`"]
pub struct LayerList<'a> {
    rows: &'a [ListedLayer],
    order: Option<&'a [usize]>,
    max_height: Option<f32>,
    start: &'a str,
}

impl<'a> LayerList<'a> {
    /// A list of `rows`.
    pub fn new(rows: &'a [ListedLayer]) -> Self {
        Self {
            rows,
            order: None,
            max_height: None,
            start: "",
        }
    }

    /// Lists the rows in this order, by index. The actions keep the indices of `rows`.
    pub fn order(mut self, order: &'a [usize]) -> Self {
        self.order = Some(order);
        self
    }

    /// Leaves this start of the names out of the rows, such as that of [`shared_start`]. The tooltip of a row has the
    /// whole name.
    pub fn without_start(mut self, start: &'a str) -> Self {
        self.start = start;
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
            let name = say(ui.ctx(), ViewWord::Layers);
            List::new("layers").label(name).show(ui, |list| {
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
        let count = self.order.map_or(self.rows.len(), <[usize]>::len);
        // egui panics at a press on the bar of an area that has lost all its rows.
        match self.max_height.filter(|_| count > 0) {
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
        let short = without_start(&row.name, self.start);
        let item = ListRow::new(&row.key, short)
            .action()
            .current(row.active)
            .size(Size::Xs);
        let lead = |ui: &mut Ui| {
            let glyph = if row.shown {
                Glyph::Eye
            } else {
                Glyph::EyeSlash
            };
            let name = say(ui.ctx(), ViewWord::ShowLayer(short));
            let eye = Button::icon(glyph, name)
                .selected(row.shown)
                .variant(Variant::Ghost)
                .size(Size::Xs);
            let eye = ui.add(eye);
            // Takes clicks for the context menu, without being a stop of the Tab key.
            let (rect, swatch) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::CLICK);
            if let Some(color) = row.color {
                let color = color.gamma_multiply(if row.shown { 1.0 } else { 0.35 });
                ui.painter().rect_filled(rect, 2.0, color);
            }
            (eye, swatch)
        };
        let ((eye, swatch), name, ()) = list.row_between(item, lead, |_| ());
        // The button has 6 points on both sides of the name.
        let width = name.rect.width() - 12.0;
        let name = tooltip_of_cut(name, width, short, &row.name);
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
            let word = |word| say(&part.ctx, word);
            context_menu(part, |menu| {
                let only = MenuItem::new(word(ViewWord::OnlyThisLayer)).enabled(!alone);
                if menu.add(only).clicked() {
                    asked = Some(LayerAction::Only(i));
                }
                menu.separator();
                for (label, on, action) in [
                    (ViewWord::ShowAll, true, LayerAction::ShowAll),
                    (ViewWord::HideAll, false, LayerAction::HideAll),
                ] {
                    let of_use = self.rows.iter().any(|r| r.shown != on);
                    if menu
                        .add(MenuItem::new(word(label)).enabled(of_use))
                        .clicked()
                    {
                        asked = Some(action);
                    }
                }
                more(menu);
            });
        }
        asked
    }
}

/// The start that all names have in common, up to a separator. It is empty unless it is long enough to push the rest of
/// the name out of a narrow list, as in a set of Gerber files that are all called after the project.
pub fn shared_start<'a>(names: impl IntoIterator<Item = &'a str>) -> &'a str {
    /// The fewest letters that are worth leaving out. `Inner Layer ` and `Mechanical ` say something.
    const SHORTEST: usize = 13;
    let mut names = names.into_iter().filter(|name| !name.is_empty());
    let Some(first) = names.next() else {
        return "";
    };
    let mut count = 1;
    let mut shared = first;
    for name in names {
        count += 1;
        let same = shared.chars().zip(name.chars());
        let same = same.take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8());
        shared = first.get(..same.sum()).unwrap_or_default();
        // Something of each name has to stay.
        if shared.len() == name.len() || shared.len() == first.len() {
            shared = before_last(shared);
        }
    }
    let end = shared.rfind(['-', '_', '.', ' ']).map_or(0, |at| at + 1);
    let start = shared.get(..end).unwrap_or_default();
    if count > 1 && start.chars().count() >= SHORTEST {
        start
    } else {
        ""
    }
}

fn before_last(text: &str) -> &str {
    let mut letters = text.chars();
    letters.next_back();
    letters.as_str()
}

/// The rest of a name after the start that is left out. A name that is no longer than that stays.
pub fn without_start<'a>(name: &'a str, start: &str) -> &'a str {
    let rest = name.strip_prefix(start).filter(|rest| !rest.is_empty());
    rest.unwrap_or(name)
}

/// Shows the whole name of a small row in a tooltip when `shown` is not all of it, or does not fit in `width`.
pub fn tooltip_of_cut(row: Response, width: f32, shown: &str, name: &str) -> Response {
    let is_cut = || {
        let theme = Theme::of_ctx(&row.ctx);
        let font = theme.font(theme.tokens.font_size_xs, Weight::Strong);
        let galley = (row.ctx)
            .fonts_mut(|fonts| fonts.layout_no_wrap(shown.to_owned(), font, Color32::WHITE));
        galley.size().x > width
    };
    if (row.hovered() || row.has_focus()) && (shown != name || is_cut()) {
        tooltip(row, name)
    } else {
        row
    }
}

/// A row for what the host draws over a view, such as one kind of marker. The view does not know
/// it: the host reads [`shown`](Self::shown) after the list and passes only the overlays to show. The row
/// has no colour.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct OverlayLayer {
    /// Identifies the row between frames. No layer of the view may have the same key.
    pub key: String,
    /// Name shown and read out.
    pub name: String,
    /// Whether it is shown.
    pub shown: bool,
    /// Whether `Defaults` shows it.
    pub shown_by_default: bool,
}

impl OverlayLayer {
    /// A row that is as `Defaults` makes it.
    pub fn new(key: impl Into<String>, name: impl Into<String>, shown_by_default: bool) -> Self {
        Self {
            key: key.into(),
            name: name.into(),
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
        color: None,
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
    /// The view keeps the order until its drawing changes, so give it the drawing of the board that this is.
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
            color: Some(Color32::from_rgb(r, g, b)),
            shown: view.is_visible(&l.key),
            active: view.active_layer.as_ref() == Some(&l.key),
        }
    });
    let listed: Vec<ListedLayer> = overlay_rows(overlays).chain(layers).collect();
    let order: Option<Vec<usize>> = options.stack.map(|board| {
        let layers = view.physical_order(board);
        (0..count).chain(layers.iter().map(|i| i + count)).collect()
    });
    let of_board = (view.drawing().layers.iter())
        .filter(|l| !matches!(l.kind, LayerKind::Drill | LayerKind::Ratsnest));
    let start = shared_start(of_board.map(|l| l.name.as_str())).to_owned();
    let mut list = LayerList::new(&listed).without_start(&start);
    if let Some(order) = &order {
        list = list.order(order);
    }
    if let Some(height) = options.max_height {
        list = list.max_height(height);
    }
    let (mut copper, mut defaults) = (false, false);
    let ctx = ui.ctx().clone();
    let asked = list.show_with(ui, |menu| {
        if options.plain {
            return;
        }
        let layers = &view.drawing().layers;
        if layers.iter().any(|l| l.kind == LayerKind::Copper) {
            copper |= menu.item(say(&ctx, ViewWord::Copper)).clicked();
        }
        defaults |= menu.item(say(&ctx, ViewWord::Defaults)).clicked();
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
/// in an area over the corner of the view. The gestures are on as many lines as they need;
/// [`NavigationLegend`] is for a host that wants it otherwise.
pub fn navigation_legend(ui: &mut Ui, scheme: &mut NavigationScheme, kind: ViewKind) -> Response {
    NavigationLegend::new(scheme, kind).show(ui)
}

/// [`navigation_legend`] with choices.
#[derive(Debug)]
#[must_use = "show it with `legend.show(ui)`"]
pub struct NavigationLegend<'a> {
    scheme: &'a mut NavigationScheme,
    kind: ViewKind,
    acting: Option<NavigationScheme>,
    width: Option<f32>,
}

impl<'a> NavigationLegend<'a> {
    /// The gestures of `scheme` in this kind of view.
    pub fn new(scheme: &'a mut NavigationScheme, kind: ViewKind) -> Self {
        Self {
            scheme,
            kind,
            acting: None,
            width: None,
        }
    }

    /// Names the gestures of `acting`, for a view that the host shows with that scheme in place of the one
    /// chosen. The menu still marks and changes the one chosen.
    pub fn acting(mut self, acting: NavigationScheme) -> Self {
        self.acting = Some(acting);
        self
    }

    /// Puts the gestures on one line when it is no wider than this, in points, and one under the other
    /// otherwise.
    pub fn within(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Shows it.
    pub fn show(self, ui: &mut Ui) -> Response {
        /// The icon with the space after it.
        const ICON: f32 = 19.0;
        const GAP: f32 = 9.0;
        let color = Theme::of(ui).text();
        let ctx = ui.ctx().clone();
        let bindings = self.acting.unwrap_or(*self.scheme).bindings(self.kind);
        let texts: Vec<String> = bindings
            .iter()
            .map(|b| {
                let motion = say(&ctx, ViewWord::Motion(b.motion));
                format!("{motion} · {}", say(&ctx, ViewWord::Gesture(b.gesture)))
            })
            .collect();
        let font = egui::FontId::proportional(12.0);
        let galleys = texts
            .iter()
            .map(|text| (ui.painter()).layout_no_wrap(text.clone(), font.clone(), color));
        let galleys: Vec<_> = galleys.collect();
        let line: f32 = galleys.iter().map(|g| g.size().x + ICON + GAP).sum();
        let draw = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = vec2(GAP, 2.0);
            for (binding, galley) in bindings.iter().zip(galleys) {
                let size = vec2(galley.size().x + ICON, 18.0);
                let (at, _) = ui.allocate_exact_size(size, Sense::hover());
                let icon = egui::Rect::from_center_size(
                    at.left_center() + vec2(7.5, 0.0),
                    Vec2::splat(15.0),
                );
                glyph(binding.motion).paint(ui.painter(), icon, color);
                let left = at.left_center() + vec2(ICON, -galley.size().y / 2.0);
                ui.painter().galley(left, galley, color);
            }
        };
        let drawn = match self.width {
            None => ui.horizontal_wrapped(draw),
            Some(width) if line - GAP <= width => ui.horizontal(draw),
            Some(_) => ui.vertical(draw),
        };
        let row = drawn.response.interact(Sense::click());
        let scheme = self.scheme;
        let name = say(&ctx, ViewWord::Navigation(*scheme));
        let name = format!("{name}: {}", texts.join(", "));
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
                    menu.radio(scheme, other, say(&ctx, ViewWord::Scheme(other)));
                }
            });
        });
        tooltip(row, say(&ctx, ViewWord::ChooseNavigation))
    }
}

/// A magnifying glass with a minus.
const ZOOM_OUT: Glyph = Glyph::outline(
    "zoom-out",
    "m21 21-5.197-5.197m0 0A7.5 7.5 0 1 0 5.196 5.196a7.5 7.5 0 0 0 10.607 10.607ZM13.5 10.5h-6",
);
/// A magnifying glass with a plus.
const ZOOM_IN: Glyph = Glyph::outline(
    "zoom-in",
    "m21 21-5.197-5.197m0 0A7.5 7.5 0 1 0 5.196 5.196a7.5 7.5 0 0 0 10.607 10.607ZM10.5 7.5v6m3-3h-6",
);

/// The buttons of every drawing, as icons with their names in tooltips: `Zoom out` and `Zoom in` by the step of
/// the plus and minus keys, and `Fit to view`. The host lays them out in the row it wants and can add its own, as
/// with [`scene_controls`](crate::scene_controls) for a 3D view.
pub fn drawing_controls(ui: &mut Ui, view: &mut DrawingView) {
    let ctx = ui.ctx().clone();
    let zoom = view.zoom_factor();
    let now = say(&ctx, ViewWord::ZoomNow((zoom * 100.0).round() as u32));
    for (glyph, word, to) in [
        (ZOOM_OUT, ViewWord::ZoomOut, zoom / ZOOM_STEP),
        (ZOOM_IN, ViewWord::ZoomIn, zoom * ZOOM_STEP),
    ] {
        let name = say(&ctx, word);
        let about = format!("{name}, {now}");
        let button = Button::icon(glyph, name).size(Size::Sm).tooltip(about);
        if ui.add(button).clicked() {
            view.set_zoom_factor(to);
        }
    }
    let fit = Button::icon(Glyph::ZoomFit, say(&ctx, ViewWord::FitToView)).size(Size::Sm);
    if ui.add(fit).clicked() {
        view.fit();
    }
}

fn glyph(motion: Motion) -> Glyph {
    match motion {
        Motion::Pan => Glyph::Pan,
        Motion::Zoom => Glyph::ZoomPerspective,
        Motion::Orbit => Glyph::Orbit,
        Motion::Select => Glyph::BorderOutside,
    }
}
