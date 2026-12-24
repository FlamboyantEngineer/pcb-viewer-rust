//! The symbol, the footprint and the 3D model of a library part beside each other.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Owner, pt};
use ecad_model::schematic::{SchSymbol, Sheet};
use ecad_model::{Board, SourceFormat};
use egui::{Align, Label, Layout, Rect, RichText, Stroke, Ui, UiBuilder, vec2};
use rusty_components::{Button, Size, Theme};

use crate::canvas::{DrawingView, Highlight, SelectionLook, ViewEvents, ViewPadLabels};
use crate::scene3d::{Scene3dData, Scene3dEvents, Scene3dView, ViewPreset, triangles_text};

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
    footprint: Option<(String, DrawingView)>,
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
        let part = board.components.first();
        view.origin = part.map(|c| pt(c.position));
        let name = part.map(|c| c.footprint.trim()).filter(|n| !n.is_empty());
        self.footprint = Some((name.unwrap_or("Footprint").to_owned(), view));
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
        let has_board = self.footprint.is_some() || self.scene.is_some();
        let (left, right) = halves(ui, area, has_symbol && has_board, true);
        let both = self.footprint.is_some() && self.scene.is_some();
        let (first, second) = halves(ui, right, both, !has_symbol);
        self.show_symbol(ui, left, selected, &mut events);
        if let Some((name, view)) = &mut self.footprint {
            pane(ui, first, "footprint", name, |ui| {
                events.footprint = view.show(ui, &Highlight::default(), &[]);
            });
        }
        if let Some(scene) = &mut self.scene {
            let outline = !scene.data().missing_models.is_empty();
            let title = if outline {
                "3D outline (model file not loaded)"
            } else {
                "3D model"
            };
            let count = scene.data().model_triangle_count();
            pane(ui, second, "model", title, |ui| {
                events.model = scene.show(ui, &BTreeSet::new());
                // An outline stands in for a model, so its triangles say nothing about it.
                if count > 0 && !outline {
                    note(ui, second, true, &triangles_text(count));
                }
            });
        }
        events
    }

    fn show_symbol(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        selected: &BTreeSet<String>,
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
            format!("Symbol, unit {} of {count}", self.unit + 1)
        } else {
            "Symbol".to_owned()
        };
        pane(ui, area, "symbol", &title, |ui| {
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
                    let button = |name, on| Button::new(name).size(Size::Xs).enabled(on);
                    if ui.add(button("Previous unit", self.unit > 0)).clicked() {
                        self.unit -= 1;
                    }
                    let more = self.unit + 1 < count;
                    if ui.add(button("Next unit", more)).clicked() {
                        self.unit += 1;
                    }
                });
            });
        }
    }
}

/// A view with its title in the corner. The title is a label, so that a screen reader says it.
fn pane(ui: &mut Ui, area: Rect, id: &str, title: &str, show: impl FnOnce(&mut Ui)) {
    // Not over the line between two panes.
    let inside = area.shrink(1.0);
    let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(inside));
    child.set_clip_rect(inside.intersect(ui.clip_rect()));
    show(&mut child);
    note(&mut child, area, false, title);
}

/// Text in the top or bottom left corner of a pane, which lets clicks through.
fn note(ui: &mut Ui, pane: Rect, bottom: bool, text: &str) {
    let layout = if bottom {
        Layout::bottom_up(Align::Min)
    } else {
        Layout::top_down(Align::Min)
    };
    let corner = pane.shrink2(vec2(10.0, 8.0));
    let place = UiBuilder::new().id_salt(("note", bottom));
    let mut child = ui.new_child(place.max_rect(corner).layout(layout));
    let text = RichText::new(text).size(12.0).color(Theme::of(ui).muted());
    child.add(Label::new(text).selectable(false).truncate());
}
