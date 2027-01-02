//! The lists beside a view, driven by name and role, by the pointer and by the keyboard.

mod fixture;

use ecad_draw::LayerKind;
use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::legend::{
    LegendOptions, OverlayLayer, layer_legend_with, layer_legend_with_overlays, shared_start,
};
use ecad_egui::{
    DrawingView, Highlight, NavigationLegend, NavigationScheme, Projection, Scene3dView, ViewKind,
    ViewWord, drawing_controls, navigation_legend, scene_controls, scene_legend_with_overlays,
    translate,
};
use ecad_model::Board;
use ecad_model::layer::{Layer, LayerInfo, Side};
use egui::accesskit::Role;
use egui::{Key, Modifiers, PointerButton};
use fixture::host::Host;
use fixture::{arc, board};

fn view(side: Side) -> DrawingView {
    let options = BoardOptions {
        side,
        ..BoardOptions::default()
    };
    DrawingView::new(arc(board_drawing(&board(4, 3), &options)))
}

fn shown(v: &DrawingView) -> Vec<&str> {
    let layers = v.drawing().layers.iter();
    let shown = layers.filter(|l| v.is_visible(&l.key));
    shown.map(|l| l.key.as_str()).collect()
}

/// Shows the legend until a click or key has had its effect; whether it reported a change.
fn settle(host: &mut Host, v: &mut DrawingView, options: LegendOptions<'_>) -> bool {
    let mut changed = false;
    for _ in 0..3 {
        host.frame(|ui| changed |= layer_legend_with(ui, v, options));
    }
    changed
}

/// PV-V2D-4.4: the rows are a list of named controls; pointer and names do what they say.
#[test]
fn layers_are_toggled_isolated_and_made_active_by_name() {
    let mut host = Host::new();
    let mut v = view(Side::Top);
    let options = LegendOptions::default();
    settle(&mut host, &mut v, options);
    assert_eq!(host.named(Role::List, "Layers").role(), Role::List);
    let all = v.drawing().layers.len();

    let top = Layer::TOP_COPPER.key();
    let name = v.drawing().layer(&top).expect("top copper").name.clone();
    let row = host.centre(Role::Button, &name);
    let choose = |host: &mut Host, v: &mut DrawingView, at, item: &str| {
        host.press(at, PointerButton::Secondary, Modifiers::NONE);
        settle(host, v, options);
        let item = host.centre(Role::MenuItem, item);
        host.press(item, PointerButton::Primary, Modifiers::NONE);
        assert!(settle(host, v, options));
    };
    let opened: Vec<String> = shown(&v).into_iter().map(str::to_owned).collect();
    for item in ["Show all", "Hide all", "Copper", "Defaults"] {
        assert!(!host.has(Role::Button, item), "{item} is in the menu");
    }
    choose(&mut host, &mut v, row, "Hide all");
    assert_eq!(shown(&v), [""; 0]);
    let eye = host.centre(Role::Button, &format!("Show {name}"));
    choose(&mut host, &mut v, eye, "Copper");
    assert!(v.is_visible(&top) && v.is_visible(&Layer::BOTTOM_COPPER.key()));
    let kinds = v.drawing().layers.iter().filter(|l| v.is_visible(&l.key));
    let other = kinds.map(|l| l.kind).find(|kind| {
        !matches!(
            kind,
            LayerKind::Copper | LayerKind::Outline | LayerKind::Drill
        )
    });
    assert_eq!(other, None);
    // Between the eye and the name is the colour.
    let eye_end = host.named(Role::Button, &format!("Show {name}")).bounds();
    let name_start = host.named(Role::Button, &name).bounds();
    let middle = f64::midpoint(eye_end.expect("eye").x1, name_start.expect("name").x0);
    let swatch = egui::pos2(middle as f32, row.y);
    choose(&mut host, &mut v, swatch, "Defaults");
    assert_eq!(shown(&v), opened);
    choose(&mut host, &mut v, row, "Show all");
    assert_eq!(shown(&v).len(), all);

    let eye = host.centre(Role::Button, &format!("Show {name}"));
    host.press(eye, PointerButton::Primary, Modifiers::NONE);
    assert!(settle(&mut host, &mut v, options));
    assert_eq!(shown(&v).len(), all - 1);
    assert!(!v.is_visible(&top));

    let row = host.centre(Role::Button, &name);
    host.press(row, PointerButton::Primary, Modifiers::NONE);
    settle(&mut host, &mut v, options);
    assert_eq!(v.active_layer.as_ref(), Some(&top));
    assert!(v.is_visible(&top), "an active layer is shown");

    host.press(row, PointerButton::Primary, Modifiers::ALT);
    settle(&mut host, &mut v, options);
    assert_eq!(shown(&v), [top.as_str()]);
}

/// PV-V2D-4.4: layers that are all called after one project show what differs, and a tooltip has the rest.
#[test]
fn layers_of_one_project_are_told_apart() {
    const PROJECT: &str = "RoyalBlue54L-NFC-Antenna-";
    let mut b = board(4, 3);
    let names = [
        (Layer::TOP_COPPER, "CuTop.gbr"),
        (Layer::BOTTOM_COPPER, "CuBottom.gbr"),
        (Layer::SolderMask(Side::Top), "MaskTop.gbr"),
        (Layer::SolderMask(Side::Bottom), "MaskBottom.gbr"),
        (Layer::Silkscreen(Side::Top), "SilkTop.gbr"),
        (Layer::Silkscreen(Side::Bottom), "SilkBottom.gbr"),
    ];
    b.layers = names
        .map(|(layer, name)| LayerInfo::new(layer, format!("{PROJECT}{name}")))
        .into();
    let drawing = board_drawing(&b, &BoardOptions::default());
    let drawing = ecad_draw::Drawing {
        layers: drawing
            .layers
            .iter()
            .filter(|l| l.kind == LayerKind::Drill || l.name.starts_with(PROJECT))
            .cloned()
            .collect(),
        ..drawing
    };
    let mut v = DrawingView::new(arc(drawing));
    let mut host = Host::new();
    let options = LegendOptions::default();
    settle(&mut host, &mut v, options);
    for (_, name) in &names[..3] {
        assert!(host.has(Role::Button, name), "{name}");
    }
    let whole = "RoyalBlue54L-NFC-Antenna-CuTop.gbr";
    let at = host.centre(Role::Button, "CuTop.gbr");
    host.h.event(egui::Event::PointerMoved(at));
    let told = |host: &Host| host.nodes.iter().any(|(_, n)| n.value() == Some(whole));
    assert!(!told(&host));
    for _ in 0..60 {
        settle(&mut host, &mut v, options);
    }
    assert!(told(&host), "the tooltip has the whole name");
}

/// PV-V2D-4.4: names that only look alike keep their words.
#[test]
fn a_short_or_partly_shared_start_stays() {
    assert_eq!(shared_start(["Mechanical 1", "Mechanical 2"]), "");
    assert_eq!(shared_start(["F.Cu", "B.Cu"]), "");
    let project = ["My long project-F_Cu.gbr", "My long project-B_Cu.gbr"];
    assert_eq!(shared_start(project), "My long project-");
    assert_eq!(shared_start(["My long project-F_Cu.gbr", "Board edge"]), "");
    let whole = ["My long project-", "My long project-F_Cu.gbr"];
    assert_eq!(shared_start(whole), "");
}

/// PV-V2D-4.4: the eye and the colour are at the left of the name, on its line.
#[test]
fn the_eye_and_the_colour_are_left_of_the_name() {
    let mut host = Host::new();
    let mut v = view(Side::Top);
    let options = LegendOptions::default();
    settle(&mut host, &mut v, options);
    let layer = v.drawing().layers[0].clone();
    let eye = host.named(Role::Button, &format!("Show {}", layer.name));
    let eye = eye.bounds().expect("bounds of the eye");
    let name = host.named(Role::Button, &layer.name).bounds();
    let name = name.expect("bounds of the name");
    assert!(eye.x0 >= 0.0, "the eye is in the panel: {eye:?}");
    assert!((eye.y0 + eye.y1 - name.y0 - name.y1).abs() < 2.0);

    let [r, g, b, _] = layer.color.0;
    let color = egui::Color32::from_rgb(r, g, b);
    let out = host.h.output(|ui| {
        layer_legend_with(ui, &mut v, options);
    });
    let swatch = out.shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Rect(r) if r.fill == color => Some(r.rect),
        _ => None,
    });
    let swatch = swatch.expect("a square in the colour of the layer");
    assert!(eye.x1 <= f64::from(swatch.left()), "{eye:?} {swatch:?}");
    assert!(f64::from(swatch.right()) <= name.x0, "{swatch:?} {name:?}");
}

/// PV-V2D-4.4: the list is one tab stop; arrows move in it and the menu opens from the keyboard.
#[test]
fn a_layer_is_isolated_from_the_keyboard() {
    let mut host = Host::new();
    let mut v = view(Side::Top);
    let options = LegendOptions {
        plain: true,
        ..LegendOptions::default()
    };
    settle(&mut host, &mut v, options);
    let first = v.drawing().layers[0].name.clone();
    let second = v.drawing().layers[1].clone();
    for _ in 0..4 {
        if host.focused() == Some(first.as_str()) {
            break;
        }
        host.key(Key::Tab, Modifiers::NONE);
        settle(&mut host, &mut v, options);
    }
    assert_eq!(host.focused(), Some(first.as_str()));
    host.key(Key::ArrowDown, Modifiers::NONE);
    settle(&mut host, &mut v, options);
    assert_eq!(host.focused(), Some(second.name.as_str()));
    host.key(Key::F10, Modifiers::SHIFT);
    settle(&mut host, &mut v, options);
    host.named(Role::MenuItem, "Show only this layer");
    host.key(Key::Enter, Modifiers::NONE);
    settle(&mut host, &mut v, options);
    assert_eq!(shown(&v), [second.key.as_str()]);
}

/// PV-V2D-4.4: with the board, the layers are listed from the top face down on either side.
#[test]
fn the_physical_order_does_not_turn_with_the_board() {
    let mut b = board(4, 3);
    b.copper_layer_count = 4;
    b.stackup = [
        Layer::TOP_COPPER,
        Layer::Copper(1),
        Layer::Copper(2),
        Layer::BOTTOM_COPPER,
    ]
    .map(|layer| ecad_model::layer::StackEntry {
        layer: Some(layer),
        ..Default::default()
    })
    .into();
    for side in [Side::Top, Side::Bottom] {
        let options = BoardOptions {
            side,
            ..BoardOptions::default()
        };
        let mut v = DrawingView::new(arc(board_drawing(&b, &options)));
        let mut host = Host::new();
        let legend = LegendOptions {
            stack: Some(&b),
            ..LegendOptions::default()
        };
        settle(&mut host, &mut v, legend);
        let heights: Vec<f32> = b
            .copper_layers()
            .iter()
            .map(|l| {
                let name = &v.drawing().layer(&l.key()).expect("a layer").name;
                host.centre(Role::Button, name).y
            })
            .collect();
        assert!(heights.is_sorted(), "{side:?}: {heights:?}");
    }
}

/// PV-V2D-4.4: the order is worked out once for a drawing, and anew for another one.
#[test]
fn the_physical_order_stays_until_the_drawing_changes() {
    let mut b = board(4, 3);
    let faces = |layers: [Layer; 2]| {
        layers.map(|layer| ecad_model::layer::StackEntry {
            layer: Some(layer),
            ..Default::default()
        })
    };
    b.stackup = faces([Layer::TOP_COPPER, Layer::BOTTOM_COPPER]).into();
    let drawing = |b: &Board, side| {
        let options = BoardOptions {
            side,
            ..BoardOptions::default()
        };
        arc(board_drawing(b, &options))
    };
    let mut v = DrawingView::new(drawing(&b, Side::Top));
    let mut host = Host::new();
    let mut top_is_first = |v: &mut DrawingView, b: &Board| {
        let legend = LegendOptions {
            stack: Some(b),
            ..LegendOptions::default()
        };
        settle(&mut host, v, legend);
        let [top, bottom] = [Layer::TOP_COPPER, Layer::BOTTOM_COPPER].map(|l| {
            let name = &v.drawing().layer(&l.key()).expect("a layer").name;
            host.centre(Role::Button, name).y
        });
        top < bottom
    };
    assert!(top_is_first(&mut v, &b));
    b.stackup = faces([Layer::BOTTOM_COPPER, Layer::TOP_COPPER]).into();
    assert!(top_is_first(&mut v, &b), "the drawing is the same");
    v.set_drawing(drawing(&b, Side::Top));
    assert!(!top_is_first(&mut v, &b));
    b.stackup = faces([Layer::TOP_COPPER, Layer::BOTTOM_COPPER]).into();
    let options = BoardOptions {
        side: Side::Bottom,
        ..BoardOptions::default()
    };
    v.set_side(&b, &options);
    assert!(top_is_first(&mut v, &b), "turned over is another drawing");
}

/// Presses a control of a list that starts with the host's rows, and says which of these are shown.
fn press_with_overlays(
    host: &mut Host,
    list: &mut dyn FnMut(&mut egui::Ui, &mut [OverlayLayer]) -> bool,
    overlays: &mut [OverlayLayer; 2],
    (row, item): (&str, Option<&str>),
) -> [bool; 2] {
    let mut changed = false;
    let mut settle = |host: &mut Host| {
        for _ in 0..3 {
            host.frame(|ui| changed |= list(ui, overlays));
        }
    };
    settle(host);
    let at = host.centre(Role::Button, row);
    if let Some(item) = item {
        host.press(at, PointerButton::Secondary, Modifiers::NONE);
        settle(host);
        let item = host.centre(Role::MenuItem, item);
        host.press(item, PointerButton::Primary, Modifiers::NONE);
    } else {
        host.press(at, PointerButton::Primary, Modifiers::NONE);
    }
    settle(host);
    assert!(changed, "{row} {item:?}");
    [overlays[0].shown, overlays[1].shown]
}

fn notes() -> [OverlayLayer; 2] {
    [
        OverlayLayer::new("notes", "Notes", true),
        OverlayLayer::new("old-notes", "Old notes", false),
    ]
}

/// PV-V2D-4.4: the markers of the host are switched as layers are, above them.
#[test]
fn overlays_of_the_host_are_rows_of_the_layer_list() {
    let mut b = board(4, 3);
    b.copper_layer_count = 2;
    for stack in [None, Some(&b)] {
        let mut host = Host::new();
        let mut v = view(Side::Top);
        let mut overlays = notes();
        let opened: Vec<String> = shown(&v).into_iter().map(str::to_owned).collect();
        let top = Layer::TOP_COPPER.key();
        let name = v.drawing().layer(&top).expect("top copper").name.clone();
        let options = LegendOptions {
            stack,
            ..LegendOptions::default()
        };
        let mut press = |v: &mut DrawingView, row: &str, item| {
            let mut list = |ui: &mut egui::Ui, overlays: &mut [OverlayLayer]| {
                layer_legend_with_overlays(ui, v, options, overlays)
            };
            press_with_overlays(&mut host, &mut list, &mut overlays, (row, item))
        };
        assert_eq!(press(&mut v, "Show Old notes", None), [true, true]);
        assert_eq!(press(&mut v, "Notes", None), [false, true]);
        assert_eq!(shown(&v), opened, "the layers stay");

        press(&mut v, &format!("Show {name}"), None);
        assert!(!v.is_visible(&top), "the eye is that of its own row");
        assert_eq!(press(&mut v, &name, None), [false, true]);
        assert_eq!(v.active_layer.as_ref(), Some(&top));

        assert_eq!(press(&mut v, &name, Some("Copper")), [false, true]);
        assert_eq!(press(&mut v, &name, Some("Defaults")), [true, false]);
        assert_eq!(shown(&v), opened);
        let only = Some("Show only this layer");
        assert_eq!(press(&mut v, &name, only), [false, false]);
        assert_eq!(shown(&v), [top.as_str()]);
        assert_eq!(press(&mut v, "Old notes", only), [false, true]);
        assert_eq!(shown(&v), [""; 0]);
        assert_eq!(press(&mut v, "Notes", Some("Show all")), [true, true]);
        assert_eq!(shown(&v).len(), v.drawing().layers.len());
        assert_eq!(press(&mut v, "Notes", Some("Hide all")), [false, false]);
        assert_eq!(shown(&v), [""; 0]);
    }
}

/// PV-V3D-4.9: the list of a 3D view has them too.
#[test]
fn overlays_of_the_host_are_rows_of_the_3d_layer_list() {
    let b = board(4, 3);
    let data = ecad_egui::Scene3dData::build(
        &b,
        &pcb_scene3d::SceneOptions::default(),
        &mut pcb_scene3d::loaders::NoModels,
    );
    let mut v = Scene3dView::new(std::sync::Arc::new(data));
    let mut host = Host::new();
    let mut overlays = notes();
    let name = v.layer_rows()[0].layer.label(&b);
    let visible = |v: &Scene3dView| v.layer_rows().iter().filter(|r| r.visible).count();
    let all = visible(&v);
    let mut press = |v: &mut Scene3dView, row: &str, item| {
        let mut list = |ui: &mut egui::Ui, overlays: &mut [OverlayLayer]| {
            scene_legend_with_overlays(ui, v, &b, f32::INFINITY, overlays)
        };
        press_with_overlays(&mut host, &mut list, &mut overlays, (row, item))
    };
    assert_eq!(press(&mut v, "Show Notes", None), [false, false]);
    assert_eq!(press(&mut v, "Old notes", None), [false, true]);
    assert_eq!(visible(&v), all);
    assert_eq!(press(&mut v, &name, None), [false, true]);
    assert!(!v.layer_rows()[0].visible, "a name is that of its own row");
    let only = Some("Show only this layer");
    assert_eq!(press(&mut v, &name, only), [false, false]);
    assert!(v.layer_rows()[0].visible && visible(&v) == 1);
    assert_eq!(press(&mut v, "Notes", only), [true, false]);
    assert_eq!(visible(&v), 0);
    assert_eq!(press(&mut v, "Notes", Some("Show all")), [true, true]);
    assert_eq!(visible(&v), all);
}

/// PV-V2D-4.4, PV-V3D-4.9: the markers of the host and the models have no one colour, so no square; the names stay
/// in line.
#[test]
fn rows_without_a_colour_have_no_square() {
    let mut b = board(4, 3);
    b.components[0].do_not_populate = true;
    let options = pcb_scene3d::SceneOptions {
        show_dnp: true,
        ..pcb_scene3d::SceneOptions::default()
    };
    let mut no_models = pcb_scene3d::loaders::NoModels;
    let data = ecad_egui::Scene3dData::build(&b, &options, &mut no_models);
    let mut scene = Scene3dView::new(std::sync::Arc::new(data));
    let mut drawing = view(Side::Top);
    let rows = scene.layer_rows();
    let in_scene = rows.iter().map(|row| {
        let is_models = matches!(row.layer.id(), "models" | "not_fitted");
        (row.layer.label(&b), !is_models)
    });
    let in_scene: Vec<_> = in_scene.collect();
    assert_eq!(in_scene.iter().filter(|(_, colored)| !colored).count(), 2);
    let layers = drawing.drawing().layers.iter();
    let in_drawing: Vec<_> = layers.map(|l| (l.name.clone(), true)).collect();

    check_squares(&in_drawing, |ui, overlays| {
        layer_legend_with_overlays(ui, &mut drawing, LegendOptions::default(), overlays)
    });
    check_squares(&in_scene, |ui, overlays| {
        scene_legend_with_overlays(ui, &mut scene, &b, f32::INFINITY, overlays)
    });
}

/// Looks for a square in the rows of the host, which have none, and in those of `layers`, which say whether they
/// have one.
fn check_squares(
    layers: &[(String, bool)],
    mut list: impl FnMut(&mut egui::Ui, &mut [OverlayLayer]) -> bool,
) {
    let mut host = Host::new();
    let mut overlays = notes();
    for _ in 0..3 {
        host.frame(|ui| {
            list(ui, &mut overlays);
        });
    }
    let out = host.h.output(|ui| {
        list(ui, &mut overlays);
    });
    let squares = out.shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Rect(r) if r.rect.size() == egui::Vec2::splat(12.0) => Some(r.rect),
        _ => None,
    });
    let squares: Vec<_> = squares.collect();
    let left = |name: &str| {
        let bounds = host.named(Role::Button, name).bounds();
        bounds.expect("bounds of the name").x0
    };
    let markers = ["Notes", "Old notes"].map(|name| (name.to_owned(), false));
    for (name, colored) in markers.iter().chain(layers) {
        let y = host.centre(Role::Button, name).y;
        let square = squares.iter().any(|square| square.y_range().contains(y));
        assert_eq!(square, *colored, "{name}");
        assert!((left(name) - left("Notes")).abs() < 0.5, "{name}");
    }
}

/// PV-V2D-2.6: the legend reads out its gestures, and a click offers the other schemes.
#[test]
fn the_navigation_legend_names_the_gestures_and_changes_the_scheme() {
    let mut host = Host::new();
    let mut scheme = NavigationScheme::Fusion;
    let mut settle = |host: &mut Host| {
        for _ in 0..3 {
            host.frame(|ui| {
                navigation_legend(ui, &mut scheme, ViewKind::Scene);
            });
        }
        scheme
    };
    settle(&mut host);
    let name = "Mouse navigation, Fusion: \
        Pan · Middle drag, Zoom · Wheel, Orbit · Shift+Middle drag";
    let at = host.centre(Role::Button, name);
    host.press(at, PointerButton::Primary, Modifiers::NONE);
    settle(&mut host);
    let kicad = host.centre(Role::MenuItemCheckBox, "KiCad");
    host.press(kicad, PointerButton::Primary, Modifiers::NONE);
    assert_eq!(settle(&mut host), NavigationScheme::KiCad);
}

/// PV-V3D-4.12: the shared buttons of a 3D view switch it back and forth and say so.
#[test]
fn the_controls_of_a_3d_view_switch_it() {
    let mut host = Host::new();
    let mut v = Scene3dView::new(std::sync::Arc::default());
    let press = |host: &mut Host, v: &mut Scene3dView, name: &str| {
        host.frame(|ui| {
            ui.horizontal(|ui| scene_controls(ui, v));
        });
        let at = host.centre(Role::Button, name);
        host.press(at, PointerButton::Primary, Modifiers::NONE);
        let mut changed = false;
        for _ in 0..3 {
            host.frame(|ui| {
                changed |= ui.horizontal(|ui| scene_controls(ui, v)).inner;
            });
        }
        changed
    };
    assert_eq!(v.camera.projection, Projection::Perspective);
    assert!(press(&mut host, &mut v, "Orthographic"));
    assert_eq!(v.camera.projection, Projection::Parallel);
    assert!(press(&mut host, &mut v, "Orthographic"));
    assert_eq!(v.camera.projection, Projection::Perspective);
    assert!(press(&mut host, &mut v, "Wireframe") && v.wireframe);
    assert!(press(&mut host, &mut v, "Wireframe") && !v.wireframe);
    assert!(!press(&mut host, &mut v, "Fit to view"), "no switch");
}

/// PV-V2D-2.6: a host says how wide one line may be, and may show the view with another scheme than the one
/// chosen, which the menu still marks.
#[test]
fn the_navigation_legend_stacks_its_gestures_where_one_line_is_too_wide() {
    let mut host = Host::new();
    let mut scheme = NavigationScheme::Default;
    let mut size = |host: &mut Host, width: f32| {
        let mut size = egui::Vec2::ZERO;
        for _ in 0..3 {
            host.frame(|ui| {
                let legend = NavigationLegend::new(&mut scheme, ViewKind::Drawing);
                let legend = legend.acting(NavigationScheme::KiCad).within(width);
                size = legend.show(ui).rect.size();
            });
        }
        size
    };
    let line = size(&mut host, 700.0);
    let name = "Mouse navigation, Default: \
        Pan · Middle drag, Zoom · Wheel, Select · Left drag";
    let at = host.centre(Role::Button, name);
    assert_eq!(size(&mut host, line.x), line, "just wide enough");
    let stacked = size(&mut host, line.x - 1.0);
    assert!(stacked.x < line.x / 2.0, "{stacked:?} {line:?}");
    assert!(stacked.y > line.y * 2.8, "{stacked:?} {line:?}");
    size(&mut host, 700.0);
    host.press(at, PointerButton::Primary, Modifiers::NONE);
    size(&mut host, 700.0);
    let is_marked = |name| {
        let marked = host.named(Role::MenuItemCheckBox, name).toggled();
        marked == Some(egui::accesskit::Toggled::True)
    };
    assert!(is_marked("Default") && !is_marked("KiCad"));
}

/// PV-V2D-4.8: the buttons of a drawing zoom by the step of the keys and fit it again.
#[test]
fn the_controls_of_a_drawing_zoom_and_fit_it() {
    let mut host = Host::new();
    let mut v = view(Side::Top);
    let frame = |host: &mut Host, v: &mut DrawingView| {
        host.frame(|ui| {
            ui.horizontal(|ui| drawing_controls(ui, v));
            v.show(ui, &Highlight::default(), &[]);
        });
    };
    frame(&mut host, &mut v);
    for (name, zoom) in [
        ("Zoom in", 1.25),
        ("Zoom in", 1.5625),
        ("Zoom out", 1.25),
        ("Fit to view", 1.0),
        ("Zoom out", 0.8),
    ] {
        let at = host.centre(Role::Button, name);
        host.press(at, PointerButton::Primary, Modifiers::NONE);
        for _ in 0..3 {
            frame(&mut host, &mut v);
        }
        assert!(
            (v.zoom_factor() - zoom).abs() < 1e-3,
            "{name}: {}",
            v.zoom_factor()
        );
    }
}

/// PV-V2D-4.9: with the words of a host no English is left but the names of the layers.
#[test]
fn everything_is_said_in_the_words_of_the_host() {
    let mut host = Host::new();
    translate(&host.h.ctx, |word: ViewWord<'_>| format!("<{word}>").into());
    let mut v = view(Side::Top);
    let mut scene = Scene3dView::new(std::sync::Arc::default());
    let mut scheme = NavigationScheme::KiCad;
    let mut frame = |host: &mut Host| {
        for _ in 0..3 {
            host.frame(|ui| {
                navigation_legend(ui, &mut scheme, ViewKind::Drawing);
                ui.horizontal(|ui| drawing_controls(ui, &mut v));
                ui.horizontal(|ui| scene_controls(ui, &mut scene));
                layer_legend_with(ui, &mut v, LegendOptions::default());
            });
        }
    };
    frame(&mut host);
    let top = view(Side::Top);
    let layers: Vec<&str> = top
        .drawing()
        .layers
        .iter()
        .map(|l| l.name.as_str())
        .collect();
    let untranslated = |host: &Host| {
        let said = host.nodes.iter().filter_map(|(_, n)| {
            let roles = [
                Role::Button,
                Role::List,
                Role::MenuItem,
                Role::MenuItemCheckBox,
            ];
            let name = n.label().filter(|_| roles.contains(&n.role()))?;
            (!name.starts_with('<') && !layers.contains(&name)).then(|| name.to_owned())
        });
        said.collect::<Vec<_>>()
    };
    assert_eq!(untranslated(&host), [""; 0]);
    let legend = "<Mouse navigation, KiCad>: \
        <Pan> · <Middle drag>, <Zoom> · <Wheel>, <Select> · <Left drag>";
    assert!(host.has(Role::Button, legend));
    assert!(host.has(Role::Button, "<Zoom in>") && host.has(Role::Button, "<Wireframe>"));
    assert!(host.has(Role::List, "<Layers>"));
    let row = host.centre(Role::Button, &format!("<Show {}>", layers[0]));
    host.press(row, PointerButton::Secondary, Modifiers::NONE);
    frame(&mut host);
    for name in [
        "Show only this layer",
        "Show all",
        "Hide all",
        "Copper",
        "Defaults",
    ] {
        assert!(host.has(Role::MenuItem, &format!("<{name}>")), "{name}");
    }
    assert_eq!(untranslated(&host), [""; 0]);
}

/// PV-FIELD-2.9, PV-FIELD-2.10: Enter applies only a complete and valid range.
#[test]
fn scale_edits_keep_a_valid_preview_in_a_narrow_panel() {
    use ecad_egui::field::ScaleSettings;
    use ecad_field::{ColorScale, Reading, Stats};

    let mut host = Host::new();
    let stats = Stats::of([Reading::Value(4.0), Reading::Value(9.0)]);
    let mut settings = ScaleSettings::from_scale(&ColorScale::linear(1.0, 8.0).unwrap());
    let draw = |host: &mut Host, settings: &mut ScaleSettings| {
        for _ in 0..4 {
            host.frame(|ui| {
                ui.set_width(260.0);
                settings.show(ui, "Level", "V", &stats, "Current frame");
            });
        }
        assert!(host.has(Role::Image, "Level [V]"));
        settings.scale(&stats, "V").unwrap().unwrap().range()
    };
    assert_eq!(draw(&mut host, &mut settings), (1.0, 8.0));
    for (input, expected) in [("10", (1.0, 8.0)), ("2", (2.0, 8.0))] {
        let at = host.centre(Role::SpinButton, "Minimum");
        host.press(at, PointerButton::Primary, Modifiers::NONE);
        draw(&mut host, &mut settings);
        host.key(Key::A, Modifiers::COMMAND);
        host.h.event(egui::Event::Text(input.into()));
        draw(&mut host, &mut settings);
        host.key(Key::Enter, Modifiers::NONE);
        assert_eq!(draw(&mut host, &mut settings), expected);
    }
    let at = host.centre(Role::Button, "Reset to auto");
    host.press(at, PointerButton::Primary, Modifiers::NONE);
    assert_eq!(draw(&mut host, &mut settings), (4.0, 9.0));
    assert!(!host.has(Role::SpinButton, "Minimum"));
}

/// PV-V2D-4.4: the bar of a list whose rows are gone can be pressed.
#[test]
fn a_press_on_the_bar_of_a_list_without_rows_does_not_panic() {
    use ecad_egui::legend::{LayerList, ListedLayer};
    let v = view(Side::Top);
    let layers = v.drawing().layers.iter();
    let rows: Vec<ListedLayer> = layers
        .map(|l| ListedLayer {
            key: l.key.clone(),
            name: l.name.clone(),
            color: None,
            shown: true,
            active: false,
        })
        .collect();
    for y in (2..100).step_by(4) {
        let mut h = fixture::Harness::new();
        let mut asked = None;
        let mut show = |h: &mut fixture::Harness, rows: &[ListedLayer]| {
            h.frame_only(|ui| asked = asked.or(LayerList::new(rows).max_height(100.0).show(ui)));
        };
        show(&mut h, &rows);
        h.hover(796.0, y as f32);
        for _ in 0..20 {
            show(&mut h, &rows);
        }
        h.primary(796.0, y as f32, true);
        show(&mut h, &[]);
        show(&mut h, &[]);
        assert_eq!(asked, None);
    }
}
