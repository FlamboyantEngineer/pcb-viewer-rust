//! What a view says about the data of a field: its samples, its gaps, what stands out and the
//! values along a line, each against the formula the samples were made from.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use ecad_egui::assembly::LengthUnit;
use ecad_egui::field::{
    Inspect, LayerGaps, LayerPlaces, MarkChoice, MarkProbe, Profile, ProfileMark, ResultSurface,
    SampleId, SampleMarks, SurfaceSamples, gap_list, profile_plot,
};
use ecad_egui::scene3d::{Scene3dData, Scene3dView, ViewPreset};
use ecad_egui::{Clip, FieldLayer, FieldPlane, MeshId, Pin, Projection};
use ecad_field::geometry::{length, sub};
use ecad_field::{
    ColorScale, Extreme, FieldError, FieldInfo, FrameId, Grid2, Grid3, Plane, Reading, Samples,
    Spacing, Transform, V3, Validity,
};
use ecad_model::Board;
use ecad_model::board::{Drill, Pad, PadKind, PadShape, Track};
use ecad_model::geometry::{Contour, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan};
use fixture::{Harness, p};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::{SceneOptions, build_scene};

/// Half a millimetre between two samples, over the whole board.
const STEP: f64 = 0.5;
const SIZE: [usize; 2] = [61, 41];
/// The middle of the hole in the copper, whose radius is 1 mm.
const HOLE: [f64; 2] = [-5.0, 0.0];

/// The copper is 8 mm wide, from -15 to 15 mm along X and round at its ends.
fn scene() -> Arc<Scene3dData> {
    let hole = Pad {
        position: p(10.0, 10.0),
        shape: PadShape::Circle,
        size: Size::new(mm(2.0), mm(2.0)),
        drill: Some(Drill {
            diameter: mm(2.0),
            ..Drill::default()
        }),
        copper: Some(LayerSpan::THROUGH),
        kind: PadKind::NonPlated,
        ..Pad::default()
    };
    let plane = Track {
        layer: Layer::TOP_COPPER,
        width: mm(8.0),
        shape: Shape::Line {
            start: p(4.0, 10.0),
            end: p(26.0, 10.0),
        },
        net: None,
        component: None,
        id: None,
    };
    let board = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(p(0.0, 0.0), p(30.0, 20.0))],
        pads: vec![hole],
        tracks: vec![plane],
        ..Board::default()
    };
    let built = build_scene(&board, &SceneOptions::default());
    Arc::new(Scene3dData::from_scene(&built, &board, &mut NoModels))
}

fn linear([x, y, z]: V3) -> f64 {
    x + 2.0 * y - 3.0 * z
}

fn copper(scene: &Scene3dData) -> (MeshId, f64) {
    let is_copper = |m: &&ecad_egui::scene3d::CpuMesh| m.layer_id() == Some("top_copper");
    let mesh = scene.meshes.iter().find(is_copper).unwrap();
    (mesh.id, f64::from(mesh.bounds.1[2]))
}

/// The samples of `f`: masked in a square around (6, 0), not a number in a smaller one around
/// (0, 2).
fn grid(z: f64, f: impl Fn(V3) -> f64) -> Arc<Grid2> {
    let place = |k: usize| {
        let (i, j) = (k % SIZE[0], k / SIZE[0]);
        [i as f64 * STEP - 15.0, j as f64 * STEP - 10.0, z]
    };
    let within =
        |[x, y, _]: V3, [a, b]: [f64; 2], half: f64| (x - a).abs() <= half && (y - b).abs() <= half;
    let read = |k: usize| match place(k) {
        at if within(at, [6.0, 0.0], 1.0) => Reading::None(Validity::Masked),
        at if within(at, [0.0, 2.0], 0.5) => Reading::None(Validity::NotFinite),
        at => Reading::Value(f(at) as f32),
    };
    let samples = Samples::from_readings((0..SIZE[0] * SIZE[1]).map(read));
    let step = [[STEP, 0.0, 0.0], [0.0, STEP, 0.0]];
    Arc::new(Grid2::new(SIZE, place(0), step, samples).unwrap())
}

fn info(frame: usize) -> FieldInfo {
    FieldInfo {
        name: "linear".into(),
        unit: "V".into(),
        frame: FrameId {
            index: frame,
            ..FrameId::default()
        },
        ..FieldInfo::default()
    }
}

fn scale() -> ColorScale {
    ColorScale::linear(-60.0, 60.0).unwrap()
}

/// `f` on the copper.
fn on_copper(scene: &Scene3dData, f: impl Fn(V3) -> f64) -> FieldLayer {
    let (id, top) = copper(scene);
    let mut layer = FieldLayer::new(scene, info(0), scale());
    layer.on_grid(scene, id, &grid(top, f), 0.1).unwrap();
    layer
}

struct Shown {
    harness: Harness,
    view: Scene3dView,
}

impl Shown {
    /// Seen from above, where a point of the scene is drawn at the same place whatever its height.
    fn new(scene: &Arc<Scene3dData>, layer: &FieldLayer) -> Self {
        let mut view = Scene3dView::new(Arc::clone(scene));
        view.camera.preset(ViewPreset::Top);
        view.camera.projection = Projection::Parallel;
        view.set_fields(vec![Arc::new(layer.clone())]);
        let mut shown = Self {
            harness: Harness::new(),
            view,
        };
        shown.frame();
        shown
    }

    /// The number of shapes drawn.
    fn frame(&mut self) -> usize {
        let view = &mut self.view;
        self.harness.frame_only(|ui| {
            view.show(ui, &BTreeSet::new());
        })
    }

    fn mark(&mut self, at: V3) -> Option<MarkProbe> {
        self.frame();
        let on = self.view.project(at.map(|v| v as f32)).unwrap();
        self.view.mark_at(on)
    }
}

fn index([x, y]: [f64; 2]) -> usize {
    let along = |v: f64| (v / STEP).round() as usize;
    along(y + 10.0) * SIZE[0] + along(x + 15.0)
}

/// PV-FIELD-46.1, 46.3, 46.4 and 46.6.
#[test]
fn a_mark_names_its_sample_and_gives_the_value_or_the_reason() {
    let scene = scene();
    let layer = on_copper(&scene, linear);
    let mut shown = Shown::new(&scene, &layer);
    let (id, top) = copper(&scene);
    assert_eq!(shown.mark([3.0, 1.0, top]), None, "without marks");
    let marks = SampleMarks::of_layer(&scene, &layer, &MarkChoice::default());
    assert_eq!(marks.left_out(), 0);
    shown.view.set_sample_marks(vec![Arc::new(marks)]);

    let at = [3.0, 1.0];
    let mark = shown.mark([at[0], at[1], top]).unwrap();
    assert_eq!(mark.sample, SampleId::Grid(index(at)));
    assert_eq!(mark.reading, Reading::Value(linear([3.0, 1.0, top]) as f32));
    assert_eq!(mark.mesh, Some(id));
    assert!(length(sub(mark.world, [3.0, 1.0, top])) < 1e-6, "{mark:?}");
    let masked = shown.mark([6.0, 0.5, top]).unwrap();
    assert_eq!(masked.reading, Reading::None(Validity::Masked));
    let not_finite = shown.mark([0.0, 2.0, top]).unwrap();
    assert_eq!(not_finite.reading, Reading::None(Validity::NotFinite));
    // In the hole and beside the copper the grid has samples and the surface has not.
    assert_eq!(shown.mark([HOLE[0], HOLE[1], top]), None);
    assert_eq!(shown.mark([3.0, 7.0, top]), None);
}

/// PV-FIELD-46.2 and 46.5.
#[test]
fn marks_are_bounded_and_say_how_many_are_left_out() {
    let scene = scene();
    let layer = on_copper(&scene, linear);
    let marks = |choice: MarkChoice| SampleMarks::of_layer(&scene, &layer, &choice);
    let all = marks(MarkChoice::default());
    // The copper has 8 x 22 mm and a circle of 4 mm, less the hole, at 4 samples each square
    // millimetre. The cells its edge runs through count as well.
    let inside = (8.0 * 22.0 + std::f64::consts::PI * 15.0) * 4.0;
    let edge = (44.0 + std::f64::consts::PI * 10.0) * 2.0;
    let count = all.shown() as f64;
    assert!(count >= inside - edge && count <= inside + edge, "{count}");
    assert_eq!(all.note(), format!("{} samples", all.shown()));
    for most in [0, 50, 333] {
        let some = marks(MarkChoice {
            most,
            ..MarkChoice::default()
        });
        assert!(some.shown() <= most, "{} of {most}", some.shown());
        assert!(some.shown() * 5 >= most, "{} of {most}", some.shown());
        assert_eq!(some.shown() + some.left_out(), all.shown());
        let note = format!("{} of {} samples", some.shown(), all.shown());
        assert_eq!(some.note(), note);
    }
    // The square of 5 x 5 masked samples and the one of 3 x 3.
    let gaps = marks(MarkChoice {
        only_gaps: true,
        ..MarkChoice::default()
    });
    assert_eq!((gaps.shown(), gaps.left_out()), (25 + 9, 0));
    let (_, top) = copper(&scene);
    let near = marks(MarkChoice {
        near: Some(([3.0, 0.0, top], 0.6)),
        ..MarkChoice::default()
    });
    assert_eq!(near.shown(), 5, "a sample and its four neighbours");
}

/// PV-FIELD-46.4.
#[test]
fn marks_go_with_their_layer_their_frame_and_the_clip() {
    let scene = scene();
    let layer = on_copper(&scene, linear);
    let (id, top) = copper(&scene);
    let mut shown = Shown::new(&scene, &layer);
    let marks = Arc::new(SampleMarks::of_layer(
        &scene,
        &layer,
        &MarkChoice::default(),
    ));
    shown.view.set_sample_marks(vec![Arc::clone(&marks)]);
    let (left, right) = ([-10.0, 1.0, top], [3.0, 1.0, top]);
    assert!(shown.mark(right).is_some());

    let clip = Clip::new(Plane::across([0.0; 3], [1.0, 0.0, 0.0]).unwrap());
    shown.view.clip = Some(clip.clone());
    assert_eq!(shown.mark(right), None, "in front of the clip");
    assert!(shown.mark(left).is_some());
    shown.view.clip = Some(clip.only([]));
    assert!(shown.mark(right).is_some(), "the clip leaves the copper");
    shown.view.clip = None;

    let next = FieldLayer::new(&scene, info(1), scale());
    shown.view.set_fields(vec![Arc::new(next)]);
    assert_eq!(shown.mark(right), None, "marks of another frame");
    shown.view.set_fields(vec![Arc::new(layer)]);
    assert!(shown.mark(right).is_some());

    let without = Arc::new(scene.filtered(|m| m.id != id));
    shown.view.set_data(without);
    assert_eq!(shown.mark(right), None, "the layer is hidden");
}

/// PV-FIELD-46.1 on a plane with values.
#[test]
fn a_plane_with_values_has_marks_at_the_samples_given() {
    let scene = scene();
    let layer = FieldLayer::new(&scene, info(0), scale());
    let plane = FieldPlane::grid(&scene, info(0), scale(), &grid(3.0, linear)).unwrap();
    let plane = Arc::new(plane);
    let mut shown = Shown::new(&scene, &layer);
    shown.view.set_field_planes(vec![Arc::clone(&plane)]);
    let marks = SampleMarks::of_plane(&scene, &plane, &MarkChoice::default());
    assert_eq!(marks.shown(), SIZE[0] * SIZE[1]);
    shown.view.set_sample_marks(vec![Arc::new(marks)]);
    let mark = shown.mark([3.0, 7.0, 3.0]).unwrap();
    assert_eq!(mark.sample, SampleId::Grid(index([3.0, 7.0])));
    assert_eq!(mark.reading, Reading::Value(8.0));
    assert_eq!(mark.mesh, None);
    assert!(!plane.is_resampled());
}

/// PV-FIELD-47.2, 47.3 and 47.4.
#[test]
fn regions_without_a_value_are_listed_with_their_number_and_place() {
    let scene = scene();
    let layer = on_copper(&scene, linear);
    let (id, top) = copper(&scene);
    let gaps = layer.gaps(&scene, 10);
    assert_eq!((gaps.regions.len(), gaps.left_out), (2, 0));
    let [masked, not_finite] = &gaps.regions[..] else {
        panic!("{gaps:?}");
    };
    assert_eq!(masked.region.why, Validity::Masked);
    assert_eq!(masked.region.samples, 25);
    assert_eq!(masked.sample, SampleId::Grid(index([6.0, 0.0])));
    assert_eq!((masked.mesh, &*masked.on), (Some(id), "top_copper"));
    let far = |a: V3, b: V3| length(sub(a, b));
    assert!(
        far(masked.region.at, [6.0, 0.0, top]) < 1e-6,
        "{:?}",
        masked.region
    );
    assert!(far(masked.region.low, [5.0, -1.0, top]) < 1e-6);
    assert!(far(masked.region.high, [7.0, 1.0, top]) < 1e-6);
    assert_eq!(not_finite.region.why, Validity::NotFinite);
    assert_eq!(not_finite.region.samples, 9);

    let first = layer.gaps(&scene, 1);
    assert_eq!((first.regions.len(), first.left_out), (1, 1));
    assert_eq!(first.regions[0], *masked);
    let hidden = scene.filtered(|m| m.id != id);
    assert_eq!(layer.gaps(&hidden, 10), LayerGaps::default());

    let mut harness = Harness::new();
    let mut clicked = None;
    for press in [false, true, false] {
        if press {
            harness.click(60.0, 8.0);
        }
        harness.frame_only(|ui| {
            clicked = clicked.or(gap_list(ui, &gaps, LengthUnit::Mm));
        });
    }
    assert_eq!(clicked, Some(0), "the first line was clicked");
}

/// PV-FIELD-48.1, 48.2 and 48.3.
#[test]
fn hotspots_are_exact_samples_of_the_surface_shown() {
    let scene = scene();
    let (id, _) = copper(&scene);
    // The highest of all are where there is no copper.
    let peak = [-10.0, 1.0];
    let field = |[x, y, _]: V3| {
        let d = |[a, b]: [f64; 2]| (x - a).hypot(y - b);
        if d(HOLE) < 0.3 || y > 6.0 {
            999.0
        } else {
            50.0 / (1.0 + d(peak)) - 3.0
        }
    };
    let layer = on_copper(&scene, field);
    let spots = layer.hotspots(&scene, Extreme::Highest, 3, 2.0).unwrap();
    assert_eq!(spots.len(), 3);
    let first = &spots[0];
    assert_eq!(first.sample, Some(SampleId::Grid(index(peak))));
    assert_eq!(first.reading, Reading::Value(47.0));
    assert_eq!((first.mesh, first.interpolated), (Some(id), false));
    assert_eq!(first.field.as_ref().map(|f| &*f.unit), Some("V"));
    for (i, a) in spots.iter().enumerate() {
        let want = field(a.world) as f32;
        assert_eq!(a.reading, Reading::Value(want), "{a:?}");
        for b in &spots[..i] {
            assert!(length(sub(a.world, b.world)) >= 2.0);
        }
    }
    let hidden = scene.filtered(|m| m.id != id);
    let none = layer.hotspots(&hidden, Extreme::Highest, 3, 2.0).unwrap();
    assert!(none.is_empty(), "{none:?}");
    assert_eq!(
        layer.hotspots(&scene, Extreme::Highest, 3, f64::NAN),
        Err(FieldError::Range)
    );

    // Drawn, and gone with the layer and before the clip.
    let mut shown = Shown::new(&scene, &layer);
    let plain = shown.frame();
    shown.view.hotspots = vec![Pin {
        probe: first.clone(),
        label: "47 V".into(),
    }];
    assert!(shown.frame() > plain);
    let plane = Plane::across([0.0; 3], [-1.0, 0.0, 0.0]).unwrap();
    shown.view.clip = Some(Clip::new(plane));
    let cut = shown.frame();
    shown.view.hotspots.clear();
    assert_eq!(cut, shown.frame(), "in front of the clip");
}

/// PV-FIELD-49.1 to 49.4.
#[test]
fn a_profile_on_a_surface_has_the_values_and_the_gaps_of_the_surface() {
    let scene = scene();
    let layer = on_copper(&scene, linear);
    let (id, top) = copper(&scene);
    let path = [[-14.0, 0.0, top + 0.02], [20.0, 0.0, top + 0.02]];
    let up = [0.0, 0.0, 1.0];
    let along = |clip: Option<&Clip>, reach| {
        layer.profile(&scene, clip, &path, Spacing::Step(0.1), up, reach)
    };
    let line = along(None, 0.5).unwrap();
    assert!((line.length() - 34.0).abs() < 1e-9);
    assert_eq!(line.points.len(), line.on.len());
    let mut values = 0;
    for (p, on) in line.points.iter().zip(&line.on) {
        let x = p.point[0];
        let away = |a: f64, half: f64| (x - a).abs() - half;
        match p.reading() {
            Reading::Value(v) => {
                assert!((f64::from(v) - linear([x, 0.0, top])).abs() < 1e-4, "{p:?}");
                assert_eq!(*on, Some(id));
                assert!(away(HOLE[0], 1.0) > -0.05 && x < 15.05, "{p:?}");
                values += 1;
            }
            // The masked square reaches to the middle of the cells around it at most.
            Reading::None(Validity::Masked) => {
                assert!(away(6.0, 1.0 + STEP) < 0.05, "{p:?}");
            }
            Reading::None(_) => {
                assert_eq!(*on, None);
                assert!(away(HOLE[0], 1.0) < 0.05 || x > 14.95, "{p:?}");
            }
        }
    }
    assert!(values > 200, "{values}");

    let clip = Clip::new(Plane::across([0.0; 3], [1.0, 0.0, 0.0]).unwrap());
    let cut = along(Some(&clip), 0.5).unwrap();
    for p in &cut.points {
        let gone = p.point[0] > 0.01 && p.reading().value().is_some();
        assert!(!gone, "{p:?} is in front of the clip");
    }
    assert!(cut.stats().bounds.is_some());
    // 0.02 mm above the copper.
    let short = along(None, 0.01).unwrap();
    assert_eq!(short.stats().bounds, None, "out of reach");
    assert!(along(None, f64::NAN).is_err());
}

/// PV-FIELD-49.1 and 49.5.
#[test]
fn a_profile_runs_through_a_plane_and_a_volume() {
    let scene = scene();
    let plane = FieldPlane::grid(&scene, info(0), scale(), &grid(3.0, linear)).unwrap();
    // One end lies above the plane and is moved into it.
    let path = [[-14.0, -5.0, 3.0], [14.0, -5.0, 4.0]];
    let count = Spacing::Count(57);
    let line = Arc::new(plane).profile(&scene, &path, count).unwrap();
    assert_eq!(line.points.len(), 57);
    for p in &line.points {
        let v = f64::from(p.reading().value().unwrap());
        assert!((p.point[2] - 3.0).abs() < 1e-9);
        assert!((v - linear(p.point)).abs() < 1e-4, "{p:?}");
    }

    let place = |k: usize| [(k % 2) as f64, (k / 2 % 2) as f64, (k / 4) as f64];
    let corners = Samples::from_readings((0..8).map(|k| Reading::Value(linear(place(k)) as f32)));
    let step = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let volume = Grid3::new([2; 3], [0.0; 3], step, corners).unwrap();
    let path = [[0.0; 3], [2.0; 3]];
    let line = Profile::of_volume(info(0), &volume, &path, Spacing::Count(5)).unwrap();
    let read: Vec<Option<f32>> = line.points.iter().map(|p| p.reading().value()).collect();
    // The volume ends halfway.
    assert_eq!(read, [Some(0.0), Some(0.0), Some(0.0), None, None]);
}

/// PV-FIELD-49.6 and 49.7.
#[test]
fn the_plot_names_the_place_under_the_pointer_and_the_view_marks_it() {
    let scene = scene();
    let layer = on_copper(&scene, linear);
    let (_, top) = copper(&scene);
    let path = [[-14.0, 0.0, top], [14.0, 0.0, top]];
    let up = [0.0, 0.0, 1.0];
    let line = layer.profile(&scene, None, &path, Spacing::Step(0.5), up, 0.5);
    let line = Arc::new(line.unwrap());
    let mut harness = Harness::new();
    let mut hovered = |x: f32| {
        let mut found = None;
        harness.hover(x, 80.0);
        for _ in 0..2 {
            harness.frame_only(|ui| {
                found =
                    profile_plot(ui, &line, None, LengthUnit::Mm, egui::vec2(700.0, 160.0)).hovered;
            });
        }
        found
    };
    // From left to right the places follow each other, those without a value too.
    let found: Vec<usize> = (100..690)
        .step_by(10)
        .filter_map(|x| hovered(x as f32))
        .collect();
    assert_eq!(found.len(), 59);
    assert!(found.is_sorted());
    assert!(found[0] < 6 && found[58] > 50, "{found:?}");
    assert!(
        found
            .iter()
            .any(|i| line.points[*i].reading().value().is_none())
    );
    assert_eq!(hovered(790.0), None, "beside the plot");

    let mut shown = Shown::new(&scene, &layer);
    let plain = shown.frame();
    let mut mark = ProfileMark {
        profile: Arc::clone(&line),
        at: None,
    };
    shown.view.profile = Some(mark.clone());
    let drawn = shown.frame();
    assert!(drawn > plain);
    mark.at = Some(found[20]);
    shown.view.profile = Some(mark);
    assert!(shown.frame() > drawn, "the place under the pointer");
}

/// PV-FIELD-45.4, 46.7 and 47.1.
#[test]
fn looking_at_the_data_changes_no_probe_and_asks_for_no_frame() {
    let scene = scene();
    let mut layer = on_copper(&scene, linear);
    let mut shown = Shown::new(&scene, &layer);
    let (_, top) = copper(&scene);
    let at = shown.view.project([3.2, 1.1, top as f32]).unwrap();
    let before = shown.view.probe_at(at).unwrap();
    layer.inspect = Inspect {
        edges: true,
        only_gaps: true,
    };
    let marks = SampleMarks::of_layer(&scene, &layer, &MarkChoice::default());
    shown.view.set_fields(vec![Arc::new(layer)]);
    shown.view.set_sample_marks(vec![Arc::new(marks)]);
    shown.view.scale_bar = true;
    shown.frame();
    assert_eq!(shown.view.probe_at(at), Some(before));

    let mut delay = Duration::ZERO;
    for _ in 0..4 {
        let view = &mut shown.view;
        let input = egui::RawInput::default();
        let mut out = shown.harness.ctx.run_ui(input, |ui| {
            view.show(ui, &BTreeSet::new());
        });
        out.textures_delta.clear();
        delay = (out.viewport_output.values())
            .map(|v| v.repaint_delay)
            .min()
            .unwrap();
    }
    assert_eq!(delay, Duration::MAX);
}

/// PV-FIELD-46.8: seen from far, where a point of the screen is wide.
#[test]
fn marks_stay_hidden_under_a_surface_close_above_them() {
    let scene = scene();
    let corners = [[-9.0, -9.0], [9.0, -9.0], [9.0, 9.0], [-9.0, 9.0]];
    let level = |z: f32| corners.map(|[x, y]| [x, y, z]);
    let made = |heights: &[f32]| {
        let mut layer = FieldLayer::new(&scene, info(0), scale());
        for z in heights {
            let surface = ResultSurface {
                name: "level",
                positions: &level(*z),
                indices: &[0, 1, 2, 0, 2, 3],
                transform: Transform::IDENTITY,
                on: None,
            };
            let values = SurfaceSamples::Vertices(Samples::new(vec![1.0; 4]));
            layer.on_surface(&scene, &surface, values).unwrap();
        }
        layer
    };
    let mut shown = Shown::new(&scene, &made(&[4.8, 5.0]));
    let wide = shown.view.points_per_mm().unwrap();
    shown.view.camera.distance *= wide * 0.17;
    let choice = MarkChoice::default();
    let marks = |heights: &[f32]| {
        vec![Arc::new(SampleMarks::of_layer(
            &scene,
            &made(heights),
            &choice,
        ))]
    };
    let corner = [9.0, 9.0, 5.0];
    shown.view.set_sample_marks(marks(&[4.8]));
    assert_eq!(shown.mark(corner), None);
    shown.view.set_sample_marks(marks(&[4.8, 5.0]));
    assert_eq!(shown.mark(corner).unwrap().world, corner);
}

/// PV-FIELD-46.9 and 49.10.
#[test]
fn places_found_in_one_frame_hold_for_the_next() {
    let scene = scene();
    let first = on_copper(&scene, linear);
    let other = |[x, y, _]: V3| x * y;
    let (id, top) = copper(&scene);
    let mut next = FieldLayer::new(&scene, info(1), scale());
    next.on_grid(&scene, id, &grid(top, other), 0.1).unwrap();
    let places = LayerPlaces::of(&scene, &first);

    let choice = MarkChoice::default();
    let marks = [
        places.marks(&scene, &next, &choice).unwrap(),
        SampleMarks::of_layer(&scene, &next, &choice),
    ];
    assert_eq!(marks[0].info().frame.index, 1);
    assert_eq!(marks[0].note(), marks[1].note());
    let mut shown = Shown::new(&scene, &next);
    let read = marks.map(|m| {
        shown.view.set_sample_marks(vec![Arc::new(m)]);
        shown.mark([3.0, 1.0, top]).unwrap()
    });
    assert_eq!(read[0].reading, Reading::Value(3.0));
    assert_eq!(read[0], read[1]);
    assert_eq!(places.gaps(&scene, &next, 9), Ok(next.gaps(&scene, 9)));
    assert_eq!(
        places.hotspots(&scene, &next, Extreme::Highest, 4, 1.0),
        next.hotspots(&scene, Extreme::Highest, 4, 1.0)
    );

    let path = [[-14.0, 0.5, top], [14.0, 0.5, top]];
    let (step, up) = (Spacing::Step(0.3), [0.0, 0.0, 1.0]);
    let line = first.profile_places(&scene, None, &path, step, up, 0.5);
    let line = line.unwrap();
    let again = next.profile(&scene, None, &path, step, up, 0.5).unwrap();
    assert_eq!(line.read(&scene, &next), Ok(again));

    // Another grid, and a scene without the mesh.
    let mut finer = FieldLayer::new(&scene, info(1), scale());
    finer
        .on_grid(&scene, id, &grid(top + 0.01, other), 0.1)
        .unwrap();
    let hidden = scene.filtered(|m| m.id != id);
    for (scene, layer) in [(&*scene, &finer), (&hidden, &next)] {
        let made = places.marks(scene, layer, &choice).map(|m| m.shown());
        assert_eq!(made, Err(FieldError::Revision));
    }
    assert_eq!(line.read(&hidden, &next), Err(FieldError::Revision));
}

/// PV-FIELD-48.2 for one set of samples at two places.
#[test]
fn samples_shared_by_two_grids_stand_out_on_both() {
    let scene = scene();
    let (id, top) = copper(&scene);
    let peak = |[x, y, _]: V3| 10.0 - (x - 3.0).hypot(y - 1.0);
    let upper = grid(top, peak);
    let samples = upper.samples().clone();
    let step = [[STEP, 0.0, 0.0], [0.0, STEP, 0.0]];
    let aside = Grid2::new(SIZE, [-15.0 + 0.25, -10.0, top], step, samples);
    let mut layer = FieldLayer::new(&scene, info(0), scale());
    layer.on_grid(&scene, id, &upper, 0.1).unwrap();
    layer
        .on_grid(&scene, id, &Arc::new(aside.unwrap()), 0.1)
        .unwrap();
    let spots = layer.hotspots(&scene, Extreme::Highest, 2, 0.1).unwrap();
    let away = sub(spots[0].world, spots[1].world);
    assert!(
        (away[0].abs() - 0.25).abs() < 1e-9 && spots[0].reading == spots[1].reading,
        "{away:?}"
    );
}

/// PV-FIELD-2.8
#[test]
fn lists_plots_and_legends_speak_the_language_and_the_unit_of_the_host() {
    let scene = scene();
    let layer = on_copper(&scene, linear);
    let (_, top) = copper(&scene);
    let line = |to: f64| {
        let path = [[-to, 0.0, top], [to, 0.0, top]];
        let up = [0.0, 0.0, 1.0];
        layer
            .profile(&scene, None, &path, Spacing::Step(0.5), up, 0.5)
            .unwrap()
    };
    let (long, gaps) = (line(12.7), layer.gaps(&scene, 1));
    let volume = Samples::from_readings([Reading::None(Validity::Missing); 8]);
    let step = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let empty = Grid3::new([2; 3], [0.0; 3], step, volume).unwrap();
    let empty = Profile::of_volume(info(0), &empty, &[[0.0; 3], [1.0; 3]], Spacing::Count(3));
    let empty = empty.unwrap();
    let mut harness = Harness::new();
    ecad_egui::translate(&harness.ctx, |word| fixture::bracketed(word));
    harness.hover(200.0, 80.0);
    let narrow = ColorScale::linear(-1.0, 1.0).unwrap();
    let mut texts = Vec::new();
    for _ in 0..2 {
        let shapes = harness.shapes(|ui| {
            for profile in [&long, &empty] {
                profile_plot(ui, profile, None, LengthUnit::Mil, egui::vec2(700.0, 160.0));
            }
            gap_list(ui, &gaps, LengthUnit::Mil);
            gap_list(ui, &LayerGaps::default(), LengthUnit::Mil);
            ecad_egui::color_legend(ui, "linear", &narrow, Some(&layer.stats()), 120.0);
        });
        texts = fixture::written(&shapes);
    }
    assert_eq!(fixture::untranslated(&texts, &["linear", "V"]), [""; 0]);
    let has = |text: &str| texts.iter().any(|t| t.contains(text));
    assert!(has("<mil along the line>") && has("<above>"), "{texts:?}");
    // 25.4 mm are 1000 mil, and the last round number on the axis is that.
    assert!(texts.iter().any(|t| t == "1000"), "{texts:?}");
    let on = gaps.regions[0].region.at[0] / 0.0254;
    assert!(has(&format!("{on:.1}")) && !has("mm"), "{on} {texts:?}");
}
