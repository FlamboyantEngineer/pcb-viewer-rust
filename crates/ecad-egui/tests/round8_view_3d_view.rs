//! Corner cases of the 3D view: cameras, the first fit and picking.
#![allow(missing_docs, reason = "a test file has no public items to document")]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ecad_egui::{OrbitCamera, Scene3dData, Scene3dEvents, Scene3dView, ViewPreset};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelFormat, ModelSource, Track};
use ecad_model::geometry::{Contour, Point, Shape, mm};
use ecad_model::layer::{Layer, Side};
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelKey, ModelLoader, NoModels};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{SceneOptions, build_scene};

/// Runs frames of 800 by 600 points without a window.
#[derive(Default)]
struct Harness {
    ctx: egui::Context,
    events: Vec<egui::Event>,
}

impl Harness {
    fn hover(&mut self, x: f32, y: f32) {
        let at = egui::pos2(x, y);
        self.events.push(egui::Event::PointerMoved(at));
    }

    fn frame_only(&mut self, mut ui_fn: impl FnMut(&mut egui::Ui)) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| ui_fn(ui));
        out.textures_delta.clear();
    }
}

/// A box-shaped part of the given width, depth and height.
fn body(w: f64, d: f64, h: f64) -> Model3d {
    Model3d {
        source: ModelSource::Extruded {
            outline: Contour::rect(
                Point::from_mm(-w / 2.0, -d / 2.0),
                Point::from_mm(w / 2.0, d / 2.0),
            ),
            height: mm(h),
            standoff: 0,
            color: None,
        },
        format: ModelFormat::Extruded,
        ..Model3d::from_path("")
    }
}

fn part(side: Side, model: Model3d) -> Component {
    Component {
        side,
        models: vec![model],
        ..Default::default()
    }
}

/// A square board about the origin.
fn board(half: f64, parts: Vec<Component>) -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(-half, -half),
            Point::from_mm(half, half),
        )],
        components: parts,
        ..Default::default()
    }
}

fn build(b: &Board) -> Arc<Scene3dData> {
    Arc::new(Scene3dData::build(
        b,
        &SceneOptions::default(),
        &mut NoModels,
    ))
}

fn frame(h: &mut Harness, v: &mut Scene3dView) -> Scene3dEvents {
    let mut events = Scene3dEvents::default();
    h.frame_only(|ui| events = v.show(ui, &BTreeSet::new()));
    events
}

/// The part hovered with the pointer where a scene point is seen.
fn hover(h: &mut Harness, v: &mut Scene3dView, p: [f32; 3]) -> Option<usize> {
    frame(h, v);
    let at = v.project(p).unwrap();
    h.hover(at.x, at.y);
    frame(h, v).hovered?.component
}

/// Loads one triangle for every model whose name does not start with `missing`.
struct OneTriangle;

impl ModelLoader for OneTriangle {
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError> {
        if ModelKey::new(model)
            .ok_or(ModelError::Unsupported)?
            .name()
            .starts_with("missing")
        {
            return Err(ModelError::NotFound);
        }
        let mut m = Mesh::new("t", 0);
        m.triangle([-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]);
        Ok(LoadedModel {
            meshes: vec![m],
            ..Default::default()
        })
    }
}

#[test]
fn a_camera_at_a_pole_shows_what_one_next_to_it_shows() {
    let seen = |yaw: f32, pitch: f32| {
        let mut c = OrbitCamera::default();
        c.yaw = yaw;
        c.pitch = pitch;
        c.distance = 50.0;
        let m = c.view_proj(1.0, 0.5, 500.0);
        let at = |r: usize| m[r] * 10.0 + m[4 + r] * 5.0 + m[12 + r];
        [at(0) / at(3), at(1) / at(3)]
    };
    for yaw in [-90.0, 0.0, 37.0] {
        for (near, pole) in [(89.9, 90.0), (-89.9, -90.0)] {
            let (a, b) = (seen(yaw, near), seen(yaw, pole));
            assert!(
                (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01,
                "yaw {yaw}, pitch {pole}: {a:?} {b:?}"
            );
        }
    }
}

#[test]
fn a_scene_that_follows_an_empty_one_is_framed() {
    let framed = |d: &Arc<Scene3dData>| {
        let mut v = Scene3dView::new(d.clone());
        frame(&mut Harness::default(), &mut v);
        v.camera
    };
    let real = build(&board(100.0, vec![]));
    let options = SceneOptions {
        placeholders: false,
        ..Default::default()
    };
    // A board without outline or copper: nothing shows until its part is loaded.
    let bare = Board {
        components: vec![part(Side::Top, Model3d::from_path("a.step"))],
        ..Default::default()
    };
    let scene = Arc::new(build_scene(&bare, &options));
    let start = Arc::new(Scene3dData::board_only(&scene));
    assert!(start.meshes.is_empty(), "{}", start.meshes.len());
    let (loaded, ..) = start
        .clone()
        .component_batches(scene, Arc::new(bare))
        .next_batch(&mut OneTriangle, 1)
        .unwrap();
    for (name, first, next) in [
        ("default", Arc::default(), &real),
        ("board only", start.clone(), &real),
        ("part only", start.clone(), &loaded),
    ] {
        let mut h = Harness::default();
        let mut v = Scene3dView::new(first);
        // Home has nothing to fit either.
        h.hover(400.0, 300.0);
        frame(&mut h, &mut v);
        h.events.push(home());
        frame(&mut h, &mut v);
        v.set_data(next.clone());
        frame(&mut h, &mut v);
        assert_eq!(v.camera, framed(next), "{name}");
    }
    // A camera the host restored before the first scene stays.
    let mut camera = OrbitCamera::default();
    camera.distance = 33.0;
    let mut h = Harness::default();
    let mut v = Scene3dView::new(start);
    v.restore_camera(camera);
    frame(&mut h, &mut v);
    v.set_data(real);
    frame(&mut h, &mut v);
    assert_eq!(v.camera, camera);
}

#[test]
fn shown_copper_hides_the_parts_behind_it() {
    let mut b = board(20.0, vec![part(Side::Bottom, body(3.0, 3.0, 1.0))]);
    b.tracks.push(Track {
        layer: Layer::TOP_COPPER,
        width: mm(10.0),
        shape: Shape::Line {
            start: Point::from_mm(-5.0, 0.0),
            end: Point::from_mm(5.0, 0.0),
        },
        net: None,
        component: None,
        id: None,
    });
    let mut v = Scene3dView::new(build(&b));
    v.camera.preset(ViewPreset::Top);
    let mut h = Harness::default();
    for (show_board, show_copper, want) in [
        (true, true, None),
        (true, false, None),
        (false, true, None),
        (false, false, Some(0)),
    ] {
        v.show_board = show_board;
        v.show_copper = show_copper;
        assert_eq!(
            hover(&mut h, &mut v, [0.3, 0.2, -1.5]),
            want,
            "board {show_board}, copper {show_copper}"
        );
    }
    // From below the part is in front of the copper.
    v.show_copper = true;
    v.camera.preset(ViewPreset::Bottom);
    assert_eq!(hover(&mut h, &mut v, [0.3, 0.2, -1.5]), Some(0));
}

#[test]
fn of_two_parts_at_one_place_the_one_drawn_last_is_picked() {
    let parts = vec![part(Side::Top, body(3.0, 3.0, 1.0)); 2];
    let mut v = Scene3dView::new(build(&board(20.0, parts)));
    for preset in [ViewPreset::Top, ViewPreset::Iso] {
        v.camera.preset(preset);
        for x in [-1.2, -0.7, 0.0, 0.3, 1.1] {
            let got = hover(&mut Harness::default(), &mut v, [x, 0.2, 1.8]);
            assert_eq!(got, Some(1), "{preset:?} at {x}");
        }
    }
}

#[test]
fn parts_loaded_on_threads_keep_the_order_of_the_scene() {
    let paths = ["slow.step", "missing_a.step", "fast.step", "missing_b.step"];
    let parts = paths.map(|p| part(Side::Top, Model3d::from_path(p)));
    let b = board(20.0, parts.to_vec());
    let options = SceneOptions {
        placeholders: false,
        ..Default::default()
    };
    let scene = build_scene(&b, &options);
    let want = Scene3dData::from_scene(&scene, &b, &mut OneTriangle);
    // The first two models wait until the other two are published.
    let release = AtomicBool::new(false);
    let mut last = None;
    Arc::new(Scene3dData::board_only(&scene)).load_components_parallel(
        &scene,
        &b,
        4,
        |m| {
            let name = ModelKey::new(m).unwrap().name();
            let start = Instant::now();
            while matches!(name, "slow.step" | "missing_a.step")
                && !release.load(Ordering::Acquire)
                && start.elapsed() < Duration::from_secs(60)
            {
                // anti-slop: allow(sleep-in-test) -- a slow model, until it is released
                std::thread::sleep(Duration::from_millis(1));
            }
            OneTriangle.try_load(m)
        },
        |d, done, _| {
            release.fetch_or(done >= 2, Ordering::AcqRel);
            last = Some(d);
            true
        },
    );
    let got = last.unwrap();
    let order = |d: &Scene3dData| d.meshes.iter().map(|m| m.component).collect::<Vec<_>>();
    assert_eq!(order(&got), order(&want));
    assert_eq!(got.missing_models, want.missing_models);
    assert_eq!(got.missing_models, ["missing_a.step", "missing_b.step"]);
}

#[test]
fn a_focused_tall_part_is_in_view() {
    for start in [5.0, 250.0] {
        for (w, d, tall) in [(8.0, 8.0, 20.0), (2.54, 2.54, 11.5), (5.0, 5.0, 40.0)] {
            let data = build(&board(50.0, vec![part(Side::Top, body(w, d, tall))]));
            let bounds = data.components[&0];
            let mut v = Scene3dView::new(data);
            let mut camera = OrbitCamera::default();
            camera.distance = start;
            v.restore_camera(camera);
            v.camera.preset(ViewPreset::Front);
            v.focus_component(0);
            frame(&mut Harness::default(), &mut v);
            for z in [bounds.0[2], bounds.1[2]] {
                let y = v.project([0.0, 0.0, z]).unwrap().y;
                assert!((0.0..=600.0).contains(&y), "{tall} mm from {start}: {y}");
            }
        }
    }
}

fn home() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Home,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// PV-V3D-3.2: Home acts on the view under the pointer and on the one that was clicked.
#[test]
fn home_goes_to_the_view_under_the_pointer_or_with_the_focus() {
    let mut h = Harness::default();
    let mut v = Scene3dView::new(build(&board(50.0, vec![])));
    let mut run = |h: &mut Harness, home_key: bool| {
        v.camera.distance = 7.0;
        if home_key {
            h.events.push(home());
        }
        h.frame_only(|ui| {
            egui::Panel::left("side").exact_size(200.0).show(ui, |_| {});
            v.show(ui, &BTreeSet::new());
        });
        v.camera.distance > 50.0
    };
    h.hover(100.0, 300.0);
    for _ in 0..3 {
        run(&mut h, false);
    }
    assert!(!run(&mut h, true), "beside the view");
    h.hover(500.0, 300.0);
    run(&mut h, false);
    assert!(run(&mut h, true), "under the pointer");
    for pressed in [true, false] {
        h.events.push(egui::Event::PointerButton {
            pos: egui::pos2(500.0, 300.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        run(&mut h, false);
    }
    h.hover(100.0, 300.0);
    run(&mut h, false);
    assert!(run(&mut h, true), "with the focus");
}

#[test]
fn home_in_a_text_field_leaves_the_view_alone() {
    let mut v = Scene3dView::new(build(&board(50.0, vec![])));
    let mut text = String::from("hello");
    let mut h = Harness::default();
    let mut run = |h: &mut Harness, v: &mut Scene3dView, focus: bool| {
        h.frame_only(|ui| {
            let field = ui.text_edit_singleline(&mut text);
            if focus {
                field.request_focus();
            } else {
                field.surrender_focus();
            }
            v.show(ui, &BTreeSet::new());
        });
    };
    h.hover(400.0, 300.0);
    for _ in 0..2 {
        run(&mut h, &mut v, true);
    }
    v.camera.distance = 7.0;
    h.events.push(home());
    run(&mut h, &mut v, true);
    assert!((v.camera.distance - 7.0).abs() < 1e-3);
    run(&mut h, &mut v, false);
    h.events.push(home());
    run(&mut h, &mut v, false);
    assert!(v.camera.distance > 50.0, "{}", v.camera.distance);
}
