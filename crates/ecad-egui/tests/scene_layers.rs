//! Layers of the 3D view: switches, the net overlay, assembly variants and the saved state.
#![allow(missing_docs, reason = "a test file has no public items to document")]

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::scene3d::Surface;
use ecad_egui::{
    NetHighlighter, NetOverlay, Scene3dData, Scene3dView, SceneLayer, SceneState, ViewPreset,
};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelFormat, ModelSource, Pad, PadShape, Track};
use ecad_model::geometry::{Contour, Point, Shape, Size, mm};
use ecad_model::layer::{Layer, Side};
use fixture::Harness;
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, SceneOptions, build_scene};

fn part(x: f64, side: Side, do_not_populate: bool) -> Component {
    let at = |d: f64| Point::from_mm(x + d, d);
    Component {
        position: at(0.0),
        side,
        do_not_populate,
        models: vec![Model3d {
            source: ModelSource::Extruded {
                outline: Contour::rect(at(-1.0), at(1.0)),
                standoff: 0,
                height: mm(1.0),
                color: None,
            },
            format: ModelFormat::Extruded,
            ..Model3d::from_path("")
        }],
        ..Component::default()
    }
}

/// A board with a fitted part on the left, one that is not on the right, a pad with paste, and
/// net 0 on both sides.
fn board() -> Board {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(-10.0, -10.0),
            Point::from_mm(10.0, 10.0),
        )],
        components: vec![part(-5.0, Side::Top, false), part(5.0, Side::Top, true)],
        ..Board::default()
    };
    let net = b.intern_net("N");
    for layer in [Layer::TOP_COPPER, Layer::BOTTOM_COPPER] {
        b.tracks.push(Track {
            net: Some(net),
            ..Track::new(
                layer,
                mm(1.0),
                Shape::Line {
                    start: Point::from_mm(-8.0, 6.0),
                    end: Point::from_mm(8.0, 6.0),
                },
            )
        });
    }
    b.pads.push(Pad {
        position: Point::from_mm(0.0, -6.0),
        shape: PadShape::Rect,
        size: Size::new(mm(2.0), mm(2.0)),
        mask: [true, false],
        paste: [true, false],
        ..Pad::default()
    });
    b
}

fn options() -> SceneOptions {
    SceneOptions {
        show_dnp: true,
        ..SceneOptions::default()
    }
}

fn view(b: &Board) -> Scene3dView {
    let data = Scene3dData::build(b, &options(), &mut NoModels);
    let mut view = Scene3dView::new(Arc::new(data));
    view.camera.preset(ViewPreset::Top);
    view
}

/// The parts that are hovered over the places of the two parts.
fn hovered(h: &mut Harness, v: &mut Scene3dView) -> [Option<usize>; 2] {
    [-5.0, 5.0].map(|x| {
        h.frame_only(|ui| {
            v.show(ui, &BTreeSet::new());
        });
        let at = v.project([x, 0.3, 1.5]).unwrap();
        h.hover(at.x, at.y);
        let mut part = None;
        h.frame_only(|ui| part = v.show(ui, &BTreeSet::new()).hovered);
        part.and_then(|hit| hit.component)
    })
}

fn listed(v: &Scene3dView) -> Vec<SceneLayer> {
    v.layer_rows().iter().map(|row| row.layer).collect()
}

fn block(name: &str, color: [f32; 4]) -> (Mesh, Material) {
    let material = Material::from_srgb_f32(name, color, 0.0, 0.5);
    (Mesh::block(name, [0.0; 3], [1.0, 2.0, 3.0]), material)
}

/// PV-V3D-2.14
#[test]
fn bodies_that_are_no_board_make_a_scene_each_in_its_colour() {
    let colors = [[1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.5]];
    let data = Scene3dData::from_meshes([block("a", colors[0]), block("b", colors[1])]);
    assert_eq!(data.bounds, ([0.0; 3], [1.0, 2.0, 3.0]));
    for (mesh, (name, color)) in data.meshes.iter().zip([("a", colors[0]), ("b", colors[1])]) {
        assert_eq!((&*mesh.name, mesh.component), (name, None));
        let off = (0..4).map(|k| (mesh.color[k] - color[k]).abs());
        assert!(off.fold(0.0, f32::max) < 1e-3, "{:?}", mesh.color);
    }
    assert_eq!(data.meshes.len(), 2);
}

/// PV-V3D-2.10
#[test]
fn the_components_of_an_assembly_have_numbers_of_their_own() {
    let one = Scene3dData::build(&board(), &options(), &mut NoModels);
    let post = Scene3dData::from_meshes([block("post", [1.0; 4])]);
    let at = |x: f64| ecad_egui::assembly::Pose::at([x, 0.0, 0.0]).transform();
    let place = |x: f64| at(x).unwrap();
    let none = Scene3dData::default();
    let parts = [
        (7, &none, place(0.0)),
        (1, &one, place(100.0)),
        (3, &post, place(150.0)),
        (2, &one, place(200.0)),
    ];
    let all = Scene3dData::assembled(parts).unwrap();
    let numbers: BTreeSet<_> = (all.meshes.iter())
        .filter_map(|m| Some((m.component?, m.id.instance, m.id.component?)))
        .collect();
    let expected = [(0, 1, 0), (1, 1, 1), (2, 2, 0), (3, 2, 1)];
    assert_eq!(numbers, BTreeSet::from(expected));
    // Nothing of the empty scene, whose box is at the origin.
    let (low, high) = all.bounds;
    assert!((low[0] - (100.0 + one.bounds.0[0])).abs() < 1e-3);
    assert!((high[0] - (200.0 + one.bounds.1[0])).abs() < 1e-3);
    let twice = Scene3dData::assembled([(1, &one, place(0.0)), (1, &post, place(0.0))]);
    assert!(twice.is_err());
}

/// PV-V3D-2.5
#[test]
fn every_mesh_knows_its_layer_without_the_scene() {
    let b = board();
    let scene = build_scene(&b, &options());
    let data = Scene3dData::from_scene(&scene, &b, &mut NoModels);
    let named = scene.meshes.iter().map(|m| (m.layer, m.requires));
    let of_board = data.meshes.iter().filter(|m| m.component.is_none());
    assert!(of_board.map(|m| (m.layer, m.requires)).eq(named));
    let layer = |part| data.meshes.iter().find(|m| m.component == Some(part));
    assert_eq!(layer(0).unwrap().layer, SceneLayer::Models);
    assert_eq!(layer(1).unwrap().layer, SceneLayer::NotFitted);
}

/// PV-V3D-4.7
#[test]
fn a_hidden_layer_is_not_picked_and_uploads_nothing() {
    let mut h = Harness::new();
    let mut v = view(&board());
    let data = Arc::clone(v.data());
    assert_eq!(
        listed(&v),
        [
            SceneLayer::Models,
            SceneLayer::NotFitted,
            SceneLayer::Board,
            SceneLayer::TopPaste,
            SceneLayer::TopMask,
            SceneLayer::TopCopper,
            SceneLayer::BottomCopper,
            SceneLayer::BottomMask,
        ]
    );
    assert!(v.layer_rows().iter().all(|row| row.visible));
    assert_eq!(hovered(&mut h, &mut v), [Some(0), Some(1)]);
    v.layers.set(SceneLayer::NotFitted, false);
    assert_eq!(hovered(&mut h, &mut v), [Some(0), None]);
    v.layers.isolate(SceneLayer::NotFitted);
    assert_eq!(hovered(&mut h, &mut v), [None, Some(1)]);
    let shown: Vec<_> = v.layer_rows().into_iter().filter(|r| r.visible).collect();
    assert_eq!(shown.len(), 1);
    v.layers.set_all(true);
    assert_eq!(hovered(&mut h, &mut v), [Some(0), Some(1)]);
    assert!(Arc::ptr_eq(&data, v.data()), "the scene is not made again");
}

/// PV-V3D-2.7
#[test]
fn an_assembly_variant_decides_which_models_are_not_fitted() {
    let mut h = Harness::new();
    let mut v = view(&board());
    v.layers.set(SceneLayer::NotFitted, false);
    assert_eq!(hovered(&mut h, &mut v), [Some(0), None], "as drawn");
    v.set_not_fitted(Some(BTreeSet::from([0])));
    assert_eq!(hovered(&mut h, &mut v), [None, Some(1)]);
    v.set_not_fitted(Some(BTreeSet::new()));
    assert_eq!(hovered(&mut h, &mut v), [Some(0), Some(1)]);
    assert!(!listed(&v).contains(&SceneLayer::NotFitted));
    v.set_not_fitted(None);
    assert_eq!(hovered(&mut h, &mut v), [Some(0), None]);
}

/// PV-V3D-4.4
#[test]
fn a_part_is_seen_as_selected_while_its_model_is_shown() {
    let mut h = Harness::new();
    let mut b = board();
    b.components.push(Component::default());
    let mut v = view(&b);
    let mut seen = |v: &mut Scene3dView, selected: &[usize]| {
        let selected = selected.iter().copied().collect();
        h.frame_only(|ui| {
            v.show(ui, &selected);
        });
        v.shown_selection().into_iter().collect::<Vec<_>>()
    };
    assert_eq!(seen(&mut v, &[1]), [1]);
    assert_eq!(seen(&mut v, &[0, 1, 2]), [0, 1], "2 has no model");
    v.layers.set(SceneLayer::NotFitted, false);
    assert_eq!(seen(&mut v, &[0, 1]), [0]);
    let hidden = v.data().meshes.iter().filter(|m| m.component == Some(1));
    let shown = v.shown_meshes().count();
    assert_eq!(shown + hidden.count(), v.data().meshes.len());
    v.show_components = false;
    assert_eq!(seen(&mut v, &[0, 1]), [0; 0]);
    v.show_components = true;
    assert_eq!(seen(&mut v, &[]), [0; 0]);
    v.layers.set_all(true);
    let mut data = v.data().filtered(|_| true);
    for mesh in &mut data.meshes {
        if let Some(part) = mesh.component {
            mesh.color[3] = if part == 0 { 0.0 } else { 0.5 };
        }
    }
    v.set_data(Arc::new(data));
    assert_eq!(seen(&mut v, &[0, 1]), [1], "the tint keeps the model alpha");
}

/// PV-V3D-4.8
#[test]
fn the_copper_of_a_net_has_the_layers_of_the_board() {
    let mut nets = NetHighlighter::new(options());
    let net = match nets.update(&board(), &BTreeSet::from([0])) {
        NetOverlay::Ready(net) => net,
        NetOverlay::Building { done, total } => panic!("{done} of {total} for a small net"),
        NetOverlay::None => panic!("a net was asked for"),
    };
    let on = |layer| net.meshes.iter().filter(move |m| m.layer == layer);
    let mut top = on(SceneLayer::TopMask);
    let relief = top.next().unwrap();
    assert_eq!(relief.surface, Surface::CoveredCopper);
    assert_eq!(relief.requires, Some(SceneLayer::TopCopper));
    assert!(on(SceneLayer::BottomMask).next().is_some());
    assert!(net.meshes.iter().all(|m| m.component.is_none()));
}

/// PV-V3D-2.8
#[test]
fn a_view_keeps_its_state_when_its_board_is_loaded_again() {
    let mut h = Harness::new();
    let mut old = view(&board());
    assert_eq!(old.state().camera, None, "nothing was framed yet");
    hovered(&mut h, &mut old);
    old.camera.yaw = 12.0;
    old.wireframe = true;
    old.show_board = false;
    old.layers.set(SceneLayer::TopPaste, false);
    // A layer that the next scene does not have yet.
    old.layers.set(SceneLayer::InnerCopper(1), false);
    let state = old.state();
    let mut new = view(&board());
    new.restore(state.clone());
    hovered(&mut h, &mut new);
    assert_eq!(
        new.state(),
        state,
        "and the first frame does not move the camera"
    );
    assert_eq!(new.camera, old.camera);
    assert!(!new.layers.is_visible(SceneLayer::TopPaste));

    let first = Scene3dView::new(Arc::default()).state();
    assert_eq!(first, SceneState::default());
    let mut fresh = view(&board());
    fresh.restore(first);
    fresh.camera.preset(ViewPreset::Top);
    hovered(&mut h, &mut fresh);
    assert!(
        fresh.state().camera.is_some(),
        "without a camera it is framed"
    );
}

/// PV-V3D-2.8
#[cfg(feature = "serde")]
#[test]
fn the_saved_state_is_readable_and_has_defaults() {
    use ecad_egui::{OrbitCamera, Projection};
    let mut state = SceneState::default();
    state.layers.set(SceneLayer::InnerCopper(2), false);
    state.camera = Some({
        let mut own = OrbitCamera::default();
        own.projection = Projection::Parallel;
        own
    });
    let text = serde_json::to_string(&state).unwrap();
    assert!(text.contains(r#""inner_copper_2":false"#), "{text}");
    assert!(text.contains(r#""projection":"parallel""#), "{text}");
    assert_eq!(serde_json::from_str::<SceneState>(&text).unwrap(), state);
    let empty: SceneState = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, SceneState::default());
    let some: SceneState = serde_json::from_str(r#"{"camera":{"yaw":5.0}}"#).unwrap();
    let camera = some.camera.unwrap();
    assert!((camera.yaw - 5.0).abs() < 1e-6 && camera.fov > 0.0);
}

/// PV-V3D-2.6
#[test]
fn only_the_triangles_of_the_models_are_counted() {
    let data = Scene3dData::build(&board(), &options(), &mut NoModels);
    // Two boxes of twelve triangles.
    assert_eq!(data.model_triangle_count(), 24);
    assert!(data.triangle_count() > 24);
    for (count, text) in [
        (0, "0 triangles"),
        (1, "1 triangle"),
        (999, "999 triangles"),
        (1_000, "1,000 triangles"),
        (1_234_567, "1,234,567 triangles"),
    ] {
        assert_eq!(ecad_egui::triangles_text(count), text);
    }
}

/// PV-V3D-4.9
#[cfg(feature = "legend")]
#[test]
fn a_click_in_the_legend_hides_a_layer_and_an_alt_click_shows_only_it() {
    /// Where a text is drawn.
    fn find(shape: &egui::Shape, wanted: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == wanted => {
                Some(t.visual_bounding_rect().center())
            }
            egui::Shape::Vec(all) => all.iter().find_map(|s| find(s, wanted)),
            _ => None,
        }
    }
    let b = board();
    let mut v = view(&b);
    let ctx = egui::Context::default();
    let mut frame = |mut events: Vec<egui::Event>, modifiers| {
        events.insert(0, egui::Event::ModifiersChanged(modifiers));
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut changed = false;
        let mut out = ctx.run_ui(input, |ui| {
            changed |= ecad_egui::scene_legend(ui, &mut v, &b);
        });
        out.textures_delta.clear();
        let shapes = out.shapes;
        let at = move |text: &str| shapes.iter().find_map(|s| find(&s.shape, text));
        let shown = v.layer_rows().into_iter().filter(|row| row.visible);
        (changed, at, shown.map(|row| row.layer).collect::<Vec<_>>())
    };
    let click = |pos: egui::Pos2, button, modifiers| {
        [true, false].map(|pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        })
    };
    let none = egui::Modifiers::NONE;
    assert!(!frame(Vec::new(), none).0);
    let (changed, mut at, all) = frame(Vec::new(), none);
    assert!(!changed);
    for (text, shown, modifiers) in [
        ("Top copper", all.len() - 1, none),
        ("Top copper", all.len(), none),
        ("DNP models", 1, egui::Modifiers::ALT),
        ("Show all", all.len(), none),
        ("Hide all", 0, none),
    ] {
        if text.ends_with("all") {
            let row = at("Top copper").expect("a row to open the menu on");
            let _ = frame(vec![egui::Event::PointerMoved(row)], none);
            let _ = frame(
                click(row, egui::PointerButton::Secondary, none).to_vec(),
                none,
            );
            for _ in 0..3 {
                (_, at, _) = frame(Vec::new(), none);
            }
        }
        let pos = at(text).unwrap_or_else(|| panic!("{text} is not listed"));
        let hover = vec![egui::Event::PointerMoved(pos)];
        assert!(!frame(hover, modifiers).0, "{text}");
        let (changed, _, visible) = {
            let press = click(pos, egui::PointerButton::Primary, modifiers);
            frame(press.to_vec(), modifiers)
        };
        assert!(changed, "{text}");
        assert_eq!(visible.len(), shown, "{text}: {visible:?}");
    }
}

/// PV-V3D-4.9: the rows scroll in the height they are given, below the two buttons.
#[cfg(feature = "legend")]
#[test]
fn a_legend_keeps_to_its_height() {
    let b = board();
    let mut v = view(&b);
    let mut h = Harness::new();
    let mut height = |max: f32| {
        let mut used = 0.0;
        for _ in 0..3 {
            h.frame_only(|ui| {
                let legend = |ui: &mut egui::Ui| {
                    ecad_egui::scene_legend_within(ui, &mut v, &b, max);
                };
                used = ui.scope(legend).response.rect.height();
            });
        }
        used
    };
    let whole = height(f32::INFINITY);
    let low = height(60.0);
    assert!(whole > 150.0, "{whole}");
    assert!(low > 60.0 && low < 110.0, "{low}");
}
