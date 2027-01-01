//! The symbol, the footprint and the 3D model of a library part beside each other.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Owner, pt};
use ecad_model::schematic::{SchSymbol, Sheet};
use ecad_model::{Board, SourceFormat};
use egui::{Align, Color32, Label, Layout, Rect, RichText, Stroke, Ui, UiBuilder, vec2};
use rusty_components::{Button, Size, Theme};

use crate::canvas::{DrawingView, FitArea, Highlight, SelectionLook, ViewEvents, ViewPadLabels};
use crate::scene3d::{Scene3dData, Scene3dEvents, Scene3dView, ViewPreset};
use crate::words::{ViewWord, say};

/// Shows the symbol, the footprint and the 3D model of a library part in panes beside each
/// other. A symbol of several units shows one at a time, with buttons to the others.
///
/// ```
/// use ecad_egui::ItemView;
/// use ecad_model::SourceFormat;
/// use ecad_model::schematic::SchSymbol;
///
/// let mut item = ItemView::new(SourceFormat::KiCad).with_symbol(&SchSymbol::default());
/// let mut selected = std::collections::BTreeSet::new();
/// # let ctx = egui::Context::default();
/// # let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
/// if let Some(pin) = item.show(ui, &selected).pin {
///     selected = pin.into_iter().collect();
/// }
/// # });
/// # output.textures_delta.clear();
/// ```
#[derive(Debug)]
pub struct ItemView {
    format: SourceFormat,
    units: Vec<Unit>,
    unit: usize,
    footprint: Option<(Option<String>, DrawingView)>,
    scene: Option<Scene3dView>,
    /// The pins selected in the last frame: only a new choice moves the view.
    selected: BTreeSet<String>,
}

#[derive(Debug)]
struct Unit {
    view: DrawingView,
    /// Each pin's place in the drawing and its number.
    pins: Vec<(Owner, String)>,
}

/// What happened in the panes of an [`ItemView`] in one frame.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct ItemEvents {
    /// A click in the symbol: on the pin with this number, or on no pin.
    pub pin: Option<Option<String>>,
    /// What the pane of the symbol reports.
    pub symbol: ViewEvents,
    /// What the pane of the footprint reports.
    pub footprint: ViewEvents,
    /// What the pane of the 3D model reports.
    pub model: Scene3dEvents,
}

/// Draws the controls of a host in the pane of a footprint, see [`ItemPanes::footprint`].
pub type FootprintControls<'a> = dyn FnMut(&mut Ui, &mut DrawingView) + 'a;

/// What a host adds to the panes of an [`ItemView`] in one frame, for [`ItemView::show_with`]. End a literal
/// with `..ItemPanes::default()`, for more can be added.
#[derive(Default)]
pub struct ItemPanes<'a> {
    /// The pads that the selected pins connect to, as indices into the pads of the footprint's board. They are
    /// highlighted in the footprint, and come into view with a new selection.
    pub pads: BTreeSet<usize>,
    /// Called in the pane of the footprint before the footprint is drawn, for controls such as a list of its layers.
    pub footprint: Option<&'a mut FootprintControls<'a>>,
    /// The same for the pane of the symbol, with the view of the unit that is on screen.
    pub symbol: Option<&'a mut FootprintControls<'a>>,
    /// A 3D model that the host keeps and draws itself, in place of that of [`ItemView::with_model`].
    pub model: Option<ItemModel<'a>>,
}

/// The pane of a 3D model that a host draws itself. Its title and the count of triangles are still the item view's, in
/// the quiet text colour of the theme.
pub struct ItemModel<'a> {
    /// The whole model, also when the host shows only some of its layers.
    pub data: &'a Scene3dData,
    /// Draws the pane, and returns the part of it that is free for the count of triangles; `None` leaves it out.
    pub show: &'a mut dyn FnMut(&mut Ui) -> Option<Rect>,
}

impl ItemView {
    /// A view of nothing yet, with the colours and the selection of the tool the item is from.
    pub fn new(format: SourceFormat) -> Self {
        Self {
            format,
            units: Vec::new(),
            unit: 0,
            footprint: None,
            scene: None,
            selected: BTreeSet::new(),
        }
    }

    /// Shows all units of a library symbol ([`SchSymbol::units`]).
    #[must_use]
    pub fn with_symbol(self, symbol: &SchSymbol) -> Self {
        let sheets = symbol.units().map(|unit| Sheet {
            symbols: vec![unit],
            ..Sheet::default()
        });
        self.with_sheets(sheets)
    }

    /// Shows a symbol that is drawn already, one sheet for each unit. The position of the first
    /// symbol on a sheet is marked as its origin.
    #[must_use]
    pub fn with_sheets(mut self, sheets: impl IntoIterator<Item = Sheet>) -> Self {
        let theme = SheetTheme::for_format(self.format);
        self.units = sheets
            .into_iter()
            .map(|sheet| {
                let mut view = DrawingView::new(Arc::new(sheet_drawing(&sheet, &theme)));
                view.selection_look = SelectionLook::for_format(self.format);
                view.keep_fit = true;
                view.origin = sheet.symbols.first().map(|s| pt(s.position));
                let symbols = sheet.symbols.iter().enumerate();
                let pins = symbols.flat_map(|(symbol, s)| {
                    let pins = s.pins.iter().enumerate();
                    pins.map(move |(pin, p)| (Owner::Pin { symbol, pin }, p.number.clone()))
                });
                Unit {
                    pins: pins.collect(),
                    view,
                }
            })
            .collect();
        self.unit = 0;
        self
    }

    /// Shows the footprint that is the first component of `board`, with its pad numbers.
    #[must_use]
    pub fn with_footprint(mut self, board: &Board) -> Self {
        let mut view = DrawingView::new(Arc::new(board_drawing(board, &BoardOptions::default())));
        view.pad_labels = Some(Arc::new(ViewPadLabels::of(board)));
        // The value on the hidden fabrication layer is often much wider than the footprint.
        view.fit_area = FitArea::Visible;
        view.keep_fit = true;
        let part = board.components.first();
        view.origin = part.map(|c| pt(c.position));
        let name = part.map(|c| c.footprint.trim()).filter(|n| !n.is_empty());
        self.footprint = Some((name.map(str::to_owned), view));
        self
    }

    /// Shows the model on its footprint. A model that is among
    /// [`missing_models`](Scene3dData::missing_models) is named an outline.
    #[must_use]
    pub fn with_model(mut self, data: Arc<Scene3dData>) -> Self {
        let mut view = Scene3dView::new(data);
        view.camera.preset(ViewPreset::Iso);
        view.fit();
        self.scene = Some(view);
        self
    }

    /// How many units the symbol has.
    pub fn unit_count(&self) -> usize {
        self.units.len()
    }

    /// The unit on screen, from 0.
    pub fn unit(&self) -> usize {
        self.unit
    }

    /// Shows another unit, or the last one when there are not so many.
    pub fn set_unit(&mut self, unit: usize) {
        self.unit = unit.min(self.units.len().saturating_sub(1));
    }

    /// The view of each unit of the symbol.
    pub fn symbol_views(&mut self) -> impl Iterator<Item = &mut DrawingView> {
        self.units.iter_mut().map(|u| &mut u.view)
    }

    /// The view of the footprint.
    pub fn footprint_view(&mut self) -> Option<&mut DrawingView> {
        self.footprint.as_mut().map(|(_, view)| view)
    }

    /// The view of the 3D model, for its projection, colours and models that arrive later.
    pub fn model_view(&mut self) -> Option<&mut Scene3dView> {
        self.scene.as_mut()
    }

    /// Fills the space of `ui` with the panes and highlights the pins with the `selected`
    /// numbers. When the choice changes, the unit that has such a pin comes on screen and the
    /// pin comes into view.
    pub fn show(&mut self, ui: &mut Ui, selected: &BTreeSet<String>) -> ItemEvents {
        self.show_with(ui, selected, ItemPanes::default())
    }

    /// [`show`](Self::show) with what a host adds to the panes.
    pub fn show_with(
        &mut self,
        ui: &mut Ui,
        selected: &BTreeSet<String>,
        mut panes: ItemPanes<'_>,
    ) -> ItemEvents {
        let mut events = ItemEvents::default();
        let (area, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        let line = Stroke::new(1.0, Theme::of(ui).border());
        let halves = |ui: &Ui, area: Rect, both: bool, beside: bool| {
            if !both {
                (area, area)
            } else if beside {
                ui.painter().vline(area.center().x, area.y_range(), line);
                area.split_left_right_at_fraction(0.5)
            } else {
                ui.painter().hline(area.x_range(), area.center().y, line);
                area.split_top_bottom_at_fraction(0.5)
            }
        };
        let has_symbol = !self.units.is_empty();
        let has_model = self.scene.is_some() || panes.model.is_some();
        let has_board = self.footprint.is_some() || has_model;
        let (left, right) = halves(ui, area, has_symbol && has_board, true);
        let both = self.footprint.is_some() && has_model;
        let (first, second) = halves(ui, right, both, !has_symbol);
        let chosen = *selected != self.selected;
        self.show_symbol(ui, left, selected, panes.symbol, &mut events);
        if let Some((name, view)) = &mut self.footprint {
            let highlight = Highlight {
                selected: panes.pads.iter().copied().map(Owner::Pad).collect(),
                ..Highlight::default()
            };
            if chosen {
                view.reveal_owners(&highlight.selected);
            }
            let title = name
                .clone()
                .map_or_else(|| say(ui.ctx(), ViewWord::Footprint), Cow::Owned);
            let ground = Some(background_of(view));
            pane(ui, first, "footprint", &title, ground, |ui| {
                if let Some(add) = &mut panes.footprint {
                    add(ui, view);
                }
                events.footprint = view.show(ui, &highlight, &[]);
            });
        }
        if let Some(ItemModel { data, show }) = panes.model {
            show_model(ui, second, data, None, show);
        } else if let Some(scene) = &mut self.scene {
            let data = scene.data().clone();
            let ground = Some(scene.background);
            show_model(ui, second, &data, ground, &mut |ui| {
                events.model = scene.show(ui, &BTreeSet::new());
                Some(second)
            });
        }
        events
    }

    fn show_symbol(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        selected: &BTreeSet<String>,
        add: Option<&mut FootprintControls<'_>>,
        events: &mut ItemEvents,
    ) {
        let chosen = *selected != self.selected;
        if chosen {
            self.selected.clone_from(selected);
            let has = |u: &Unit| u.pins.iter().any(|(_, number)| selected.contains(number));
            if !self.units.get(self.unit).is_some_and(has) {
                self.unit = self.units.iter().position(has).unwrap_or(self.unit);
            }
        }
        let count = self.units.len();
        let Some(Unit { view, pins }) = self.units.get_mut(self.unit) else {
            return;
        };
        let lit = pins.iter().filter(|(_, number)| selected.contains(number));
        let highlight = Highlight {
            selected: lit.map(|(owner, _)| *owner).collect(),
            ..Highlight::default()
        };
        if chosen {
            view.reveal_owners(&highlight.selected);
        }
        let title = if count > 1 {
            let unit = self.unit + 1;
            say(ui.ctx(), ViewWord::SymbolUnit { unit, count })
        } else {
            say(ui.ctx(), ViewWord::Symbol)
        };
        let ground = Some(background_of(view));
        pane(ui, area, "symbol", &title, ground, |ui| {
            if let Some(add) = add {
                add(ui, view);
            }
            events.symbol = view.show(ui, &highlight, &[]);
        });
        if let Some(owners) = &events.symbol.clicked {
            let pin = |o: &Owner| pins.iter().find(|(owner, _)| owner == o);
            events.pin = Some(owners.iter().find_map(pin).map(|(_, n)| n.clone()));
        }
        if count > 1 {
            let corner = area.shrink(8.0);
            let bar = Rect::from_min_max(corner.left_bottom() - vec2(0.0, 28.0), corner.max);
            let bar = UiBuilder::new().id_salt("units").max_rect(bar);
            ui.scope_builder(bar, |ui| {
                ui.horizontal(|ui| {
                    let ctx = ui.ctx().clone();
                    let button = |word, on| {
                        let button = Button::new(say(&ctx, word));
                        button.size(Size::Xs).enabled(on)
                    };
                    let previous = button(ViewWord::PreviousUnit, self.unit > 0);
                    if ui.add(previous).clicked() {
                        self.unit -= 1;
                    }
                    let more = self.unit + 1 < count;
                    if ui.add(button(ViewWord::NextUnit, more)).clicked() {
                        self.unit += 1;
                    }
                });
            });
        }
    }
}

fn show_model(
    ui: &mut Ui,
    area: Rect,
    data: &Scene3dData,
    ground: Option<Color32>,
    show: &mut dyn FnMut(&mut Ui) -> Option<Rect>,
) {
    let missing = !data.missing_models.is_empty();
    // A scene can be built with or without boxes in the place of such models, so none is promised.
    let title = if missing {
        ViewWord::ModelNotLoaded
    } else {
        ViewWord::Model
    };
    let title = say(ui.ctx(), title);
    let count = data.model_triangle_count();
    pane(ui, area, "model", &title, ground, |ui| {
        let free = show(ui);
        // Without all of the models the count says nothing about the part.
        if let Some(free) = free.filter(|_| count > 0 && !missing) {
            let count = say(ui.ctx(), ViewWord::Triangles(count));
            note(ui, free, true, &count, ground);
        }
    });
}

fn background_of(view: &DrawingView) -> Color32 {
    let [r, g, b, a] = view.drawing().background.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// A view on `ground` with its title in the corner. The title is a label, so that a screen reader says it.
fn pane(
    ui: &mut Ui,
    area: Rect,
    id: &str,
    title: &str,
    ground: Option<Color32>,
    show: impl FnOnce(&mut Ui),
) {
    // Not over the line between two panes.
    let inside = area.shrink(1.0);
    let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(inside));
    child.set_clip_rect(inside.intersect(ui.clip_rect()));
    show(&mut child);
    note(&mut child, area, false, title, ground);
}

/// A quiet colour for text that lies on `ground`.
fn muted_on(ground: Color32) -> Color32 {
    let ink = if ground.intensity() > 0.5 {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    ink.lerp_to_gamma(ground, 0.35)
}

/// Text in the top or bottom left corner of a pane, which lets clicks through. Its colour goes by the `ground` of the
/// pane, which has not that of the theme, or by the theme where a host draws the pane.
fn note(ui: &mut Ui, pane: Rect, bottom: bool, text: &str, ground: Option<Color32>) {
    let layout = if bottom {
        Layout::bottom_up(Align::Min)
    } else {
        Layout::top_down(Align::Min)
    };
    let corner = pane.shrink2(vec2(10.0, 8.0));
    let place = UiBuilder::new().id_salt(("note", bottom));
    let mut child = ui.new_child(place.max_rect(corner).layout(layout));
    let theme = Theme::of(ui);
    let color = ground.map_or(theme.muted(), |ground| {
        muted_on(theme.canvas().blend(ground))
    });
    let text = RichText::new(text).size(12.0).color(color);
    child.add(Label::new(text).selectable(false).truncate());
}
