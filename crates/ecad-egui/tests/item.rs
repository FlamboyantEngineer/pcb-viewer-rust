//! The view of a library part, driven by the names of its titles and buttons and by the pointer.

mod fixture;

use std::collections::BTreeSet;

use ecad_draw::Owner;
use ecad_egui::{
    DrawingView, ItemEvents, ItemModel, ItemPanes, ItemView, MemoryModels, Scene3dData,
};
use ecad_model::board::{Component, Model3d, ModelSource};
use ecad_model::geometry::{Contour, mm};
use ecad_model::schematic::{Pin, SchGraphic, SchSymbol, UnitBody};
use ecad_model::{Board, SourceFormat};
use egui::accesskit::Role;
use egui::{Modifiers, PointerButton, Pos2, Rect, Ui, pos2, vec2};
use fixture::host::Host;
use fixture::p;

const PREVIOUS: &str = "Previous unit";
const NEXT: &str = "Next unit";

fn pin(number: &str, y: f64) -> Pin {
    Pin {
        number: number.into(),
        name: format!("P{number}"),
        position: p(0.0, y),
        length: mm(2.54),
        show_number: true,
        number_size: mm(1.27),
        ..Pin::default()
    }
}

/// Two units. Both have the supply pin 8.
fn dual() -> SchSymbol {
    SchSymbol {
        unit: 1,
        pins: vec![pin("1", 0.0), pin("2", 10.0), pin("8", 20.0)],
        other_units: vec![UnitBody {
            unit: 2,
            graphics: Vec::<SchGraphic>::new(),
            pins: vec![pin("8", 0.0), pin("5", 10.0), pin("6", 20.0)],
        }],
        ..SchSymbol::default()
    }
}

/// One part of the test board, with a model from `source`.
fn footprint(source: ModelSource) -> Board {
    let mut board = fixture::board(1, 1);
    let part: &mut Component = &mut board.components[0];
    part.footprint = "R_0603".into();
    part.models = vec![Model3d {
        source,
        ..Model3d::from_path("")
    }];
    board
}

fn block() -> ModelSource {
    ModelSource::Extruded {
        outline: Contour::rect(p(3.0, 2.0), p(5.0, 4.0)),
        standoff: 0,
        height: mm(1.0),
        color: None,
    }
}

fn scene(board: &Board) -> std::sync::Arc<Scene3dData> {
    let options = pcb_scene3d::SceneOptions::default();
    let data = Scene3dData::build(board, &options, &mut MemoryModels::default());
    std::sync::Arc::new(data)
}

struct Shown {
    host: Host,
    item: ItemView,
    selected: BTreeSet<String>,
}

impl Shown {
    fn new(item: ItemView) -> Self {
        let mut shown = Self {
            host: Host::new(),
            item,
            selected: BTreeSet::new(),
        };
        shown.settle();
        shown
    }

    /// Shows the view until input has had its effect, and does what a host does with a click.
    fn settle(&mut self) -> ItemEvents {
        let mut all = ItemEvents::default();
        for _ in 0..3 {
            self.host.frame(|ui| {
                let events = self.item.show(ui, &self.selected);
                if let Some(pin) = events.pin {
                    self.selected = pin.clone().into_iter().collect();
                    all.pin = Some(pin);
                }
            });
        }
        all
    }

    fn select(&mut self, number: &str) {
        self.selected = BTreeSet::from([number.to_owned()]);
        self.settle();
    }

    fn click(&mut self, at: Pos2) -> ItemEvents {
        self.host.press(at, PointerButton::Primary, Modifiers::NONE);
        self.settle()
    }

    fn press(&mut self, name: &str) {
        self.click(self.host.centre(Role::Button, name));
    }

    fn has_title(&self, name: &str) -> bool {
        let mut nodes = self.host.nodes.iter();
        nodes.any(|(_, n)| n.role() == Role::Label && n.value() == Some(name))
    }

    /// Where the unit on screen has its pin with this index, with the symbol in `pane`.
    fn pin(&mut self, pane: Rect, pin: usize) -> Rect {
        let unit = self.item.unit();
        let view = self.item.symbol_views().nth(unit).expect("a unit");
        let bounds = view.owner_bounds()[&Owner::Pin { symbol: 0, pin }];
        view.screen_rect(pane, &bounds)
    }
}

/// The whole window of the host, without the line around a pane.
fn window() -> Rect {
    Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)).shrink(1.0)
}

/// PV-V2D-5.1 and 5.2: each pane has a title for a screen reader, and only what there is has one.
#[test]
fn the_panes_are_named_for_a_screen_reader() {
    let board = footprint(block());
    let whole = ItemView::new(SourceFormat::KiCad)
        .with_symbol(&dual())
        .with_footprint(&board)
        .with_model(scene(&board));
    let mut shown = Shown::new(whole);
    assert!(
        shown.has_title("Symbol, unit 1 of 2"),
        "{:?}",
        shown.host.nodes
    );
    assert!(shown.has_title("R_0603"));
    assert!(shown.has_title("3D model"));
    assert!(shown.has_title("12 triangles"));
    let footprint = shown.item.footprint_view().expect("a footprint");
    assert_eq!(footprint.origin, Some([4.0, 3.0]));
    assert!(footprint.pad_labels.is_some());

    let absent = footprint_without_file();
    let shown = Shown::new(ItemView::new(SourceFormat::Altium).with_model(scene(&absent)));
    assert!(shown.has_title("3D model (file not loaded)"));
    let mut nodes = shown.host.nodes.iter();
    assert!(!nodes.any(|(_, n)| n.value().is_some_and(|v| v.contains("triangle"))));
    assert!(!shown.has_title("Symbol"));
}

fn footprint_without_file() -> Board {
    footprint(Model3d::from_path("absent.step").source)
}

/// PV-V2D-5.2: the buttons go through the units and stop at both ends.
#[test]
fn buttons_show_the_other_units() {
    let mut shown = Shown::new(ItemView::new(SourceFormat::KiCad).with_symbol(&dual()));
    assert_eq!(shown.item.unit_count(), 2);
    assert!(shown.host.named(Role::Button, PREVIOUS).is_disabled());
    shown.press(NEXT);
    assert_eq!(shown.item.unit(), 1);
    assert!(shown.has_title("Symbol, unit 2 of 2"));
    assert!(shown.host.named(Role::Button, NEXT).is_disabled());
    shown.press(PREVIOUS);
    assert_eq!(shown.item.unit(), 0);
    shown.item.set_unit(9);
    assert_eq!(shown.item.unit(), 1, "the last one");

    let single = SchSymbol {
        pins: vec![pin("1", 0.0)],
        ..SchSymbol::default()
    };
    let shown = Shown::new(ItemView::new(SourceFormat::KiCad).with_symbol(&single));
    assert!(shown.has_title("Symbol"));
    let mut nodes = shown.host.nodes.iter();
    assert!(!nodes.any(|(_, n)| n.label() == Some(NEXT)));
}

/// PV-V2D-4.9: the titles and the buttons are in the words of the host.
#[test]
fn the_panes_speak_the_words_of_the_host() {
    let absent = footprint_without_file();
    let mut unnamed = footprint(block());
    unnamed.components[0].footprint.clear();
    let item = ItemView::new(SourceFormat::KiCad)
        .with_symbol(&dual())
        .with_footprint(&unnamed)
        .with_model(scene(&absent));
    let mut shown = Shown::new(item);
    assert!(shown.has_title("Footprint"));
    let words = |word: ecad_egui::ViewWord<'_>| format!("<{word}>").into();
    ecad_egui::translate(&shown.host.h.ctx, words);
    shown.settle();
    for title in [
        "Symbol, unit 1 of 2",
        "Footprint",
        "3D model (file not loaded)",
    ] {
        assert!(shown.has_title(&format!("<{title}>")), "{title}");
        assert!(!shown.has_title(title), "{title}");
    }
    shown.press(&format!("<{NEXT}>"));
    assert_eq!(shown.item.unit(), 1);
}

/// PV-V2D-5.3: a click names the pin of the unit on screen, or none beside the pins.
#[test]
fn a_click_names_the_pin() {
    let mut shown = Shown::new(ItemView::new(SourceFormat::KiCad).with_symbol(&dual()));
    let second = shown.pin(window(), 1).center();
    assert_eq!(shown.click(second).pin, Some(Some("2".into())));
    shown.press(NEXT);
    assert_eq!(shown.click(second).pin, Some(Some("5".into())));
    let beside = pos2(780.0, 300.0);
    assert_eq!(shown.click(beside).pin, Some(None));
    assert!(shown.selected.is_empty());
}

/// PV-V2D-5.4: a new selection brings its unit and its pin into view, and only a new one does.
#[test]
fn a_selected_pin_comes_into_view() {
    let mut shown = Shown::new(ItemView::new(SourceFormat::KiCad).with_symbol(&dual()));
    shown.select("6");
    assert_eq!(shown.item.unit(), 1);
    shown.select("8");
    assert_eq!(shown.item.unit(), 1, "this unit has the pin too");
    shown.select("1");
    assert_eq!(shown.item.unit(), 0);

    let zoom = |shown: &mut Shown, factor| {
        let view = shown.item.symbol_views().next().expect("a unit");
        view.set_zoom_factor(factor);
        shown.settle();
    };
    zoom(&mut shown, 0.9);
    shown.select("2");
    let factor = shown.item.symbol_views().next().map(|v| v.zoom_factor());
    let factor = factor.expect("a unit");
    assert!((factor - 0.9).abs() < 0.01, "the pin was in view: {factor}");
    zoom(&mut shown, 20.0);
    assert!(!window().contains_rect(shown.pin(window(), 0)));
    shown.select("1");
    assert!(window().contains_rect(shown.pin(window(), 0)));
    zoom(&mut shown, 20.0);
    assert!(!window().contains_rect(shown.pin(window(), 0)), "stays put");
    shown.press(NEXT);
    assert_eq!(shown.item.unit(), 1, "the choice of a person holds");
}

/// PV-V2D-5.5: a host puts its own controls in the pane of a symbol, for the unit on screen.
#[test]
fn a_host_adds_controls_to_the_symbol() {
    let mut item = ItemView::new(SourceFormat::KiCad).with_symbol(&dual());
    let mut host = Host::new();
    host.frame(|ui| {
        let mut unit = |ui: &mut Ui, view: &mut DrawingView| {
            ui.label(format!("{} layers", view.drawing().layers.len()));
        };
        let panes = ItemPanes {
            symbol: Some(&mut unit),
            ..ItemPanes::default()
        };
        item.show_with(ui, &BTreeSet::new(), panes);
    });
    let layers = item.symbol_views().next().map(|v| v.drawing().layers.len());
    let expected = format!("{} layers", layers.expect("a symbol"));
    let mut labels = host.nodes.iter().filter_map(|(_, n)| n.value());
    assert!(labels.any(|l| l == expected));
}

/// PV-V2D-5.5: the pads of a selected pin come into view, and a host puts its own controls and model in the panes.
#[test]
fn a_host_adds_pads_controls_and_its_own_model() {
    let board = footprint(block());
    let data = scene(&board);
    let mut item = ItemView::new(SourceFormat::KiCad).with_footprint(&board);
    let mut host = Host::new();
    let mut selected = BTreeSet::new();
    let mut frame = |item: &mut ItemView, selected: &BTreeSet<String>, tell: bool| {
        let mut shown = None;
        host.frame(|ui| {
            let mut controls = |ui: &mut Ui, view: &mut DrawingView| {
                shown = Some(ui.max_rect());
                ui.label(format!("{} layers", view.drawing().layers.len()));
            };
            let mut model = |ui: &mut Ui| {
                ui.label("Drawn by the host");
                tell.then(|| ui.max_rect())
            };
            let panes = ItemPanes {
                pads: selected.iter().map(|_| 0).collect(),
                footprint: Some(&mut controls),
                model: Some(ItemModel {
                    data: &data,
                    show: &mut model,
                }),
                ..ItemPanes::default()
            };
            item.show_with(ui, selected, panes);
        });
        let labels = host.nodes.iter().filter(|(_, n)| n.role() == Role::Label);
        let labels = labels.filter_map(|(_, n)| n.value().map(str::to_owned));
        (labels.collect::<Vec<_>>(), shown.expect("a pane"))
    };
    let (labels, pane) = frame(&mut item, &selected, true);
    let layers = item.footprint_view().map(|v| v.drawing().layers.len());
    let layers = format!("{} layers", layers.expect("a footprint"));
    for text in [
        "R_0603",
        &layers,
        "Drawn by the host",
        "3D model",
        "12 triangles",
    ] {
        assert!(labels.iter().any(|l| l == text), "{text} in {labels:?}");
    }
    let (labels, _) = frame(&mut item, &selected, false);
    assert!(!labels.contains(&"12 triangles".into()), "{labels:?}");

    let pad = |item: &mut ItemView| {
        let view = item.footprint_view().expect("a footprint");
        let bounds = view.owner_bounds()[&Owner::Pad(0)];
        view.screen_rect(pane, &bounds)
    };
    let view = item.footprint_view().expect("a footprint");
    view.set_zoom_factor(40.0);
    frame(&mut item, &selected, true);
    assert!(!pane.contains_rect(pad(&mut item)));
    selected.insert("1".to_owned());
    frame(&mut item, &selected, true);
    frame(&mut item, &selected, true);
    assert!(pane.contains_rect(pad(&mut item)));
}

/// PV-V2D-5.6
#[test]
fn a_pane_that_changes_its_size_is_fitted_again_until_a_person_moves_it() {
    let board = footprint(block());
    let mut item = ItemView::new(SourceFormat::KiCad)
        .with_symbol(&dual())
        .with_footprint(&board);
    let mut host = Host::new();
    let mut show = |item: &mut ItemView, width: f32| {
        for _ in 0..2 {
            host.frame(|ui| {
                let area = Rect::from_min_size(Pos2::ZERO, vec2(width, 500.0));
                let place = egui::UiBuilder::new().id_salt("item").max_rect(area);
                ui.scope_builder(place, |ui| item.show(ui, &BTreeSet::new()));
            });
        }
        let footprint = item.footprint_view().expect("a footprint").camera;
        let symbol = item.symbol_views().next().expect("a unit").camera;
        [footprint, symbol].map(|c| c.scale)
    };
    let wide = show(&mut item, 780.0);
    let narrow = show(&mut item, 120.0);
    assert!(
        narrow[0] < wide[0] && narrow[1] < wide[1],
        "{wide:?} {narrow:?}"
    );
    assert_eq!(show(&mut item, 780.0), wide);
    let footprint = item.footprint_view().expect("a footprint");
    footprint.camera.scale *= 2.0;
    let moved = show(&mut item, 120.0);
    assert_eq!(moved, [wide[0] * 2.0, narrow[1]]);
}

/// PV-V2D-5.2: whatever the theme, a title can be read on the canvas of its pane.
#[test]
fn titles_contrast_with_the_drawing_they_lie_on() {
    fn light(c: egui::Color32) -> f32 {
        let [r, g, b, _] = egui::Rgba::from(c).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    let board = footprint(block());
    for dark in [false, true] {
        for format in [SourceFormat::KiCad, SourceFormat::Altium] {
            let mut item = ItemView::new(format)
                .with_symbol(&dual())
                .with_footprint(&board)
                .with_model(scene(&board));
            let drawn = |view: &DrawingView| {
                let [r, g, b, _] = view.drawing().background.0;
                egui::Color32::from_rgb(r, g, b)
            };
            let model = item.model_view().expect("a model").background;
            let symbol = drawn(item.symbol_views().next().expect("a unit"));
            let footprint = drawn(item.footprint_view().expect("a footprint"));
            let grounds = [
                ("Symbol, unit 1 of 2", symbol),
                ("R_0603", footprint),
                ("3D model", model),
                ("12 triangles", model),
            ];
            let mut harness = fixture::Harness::new();
            let theme = if dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            };
            harness.ctx.set_theme(theme);
            let mut shapes = Vec::new();
            for _ in 0..3 {
                shapes = harness.shapes(|ui| {
                    item.show(ui, &BTreeSet::new());
                });
            }
            for (title, ground) in grounds {
                let ink = shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == title => {
                        Some(t.galley.job.sections[0].format.color)
                    }
                    _ => None,
                });
                let ink = ink.unwrap_or_else(|| panic!("no {title}"));
                let (a, b) = (light(ink) + 0.05, light(ground) + 0.05);
                let contrast = (a / b).max(b / a);
                assert!(contrast > 4.5, "{title} on {ground:?}: {contrast}");
            }
        }
    }
}
