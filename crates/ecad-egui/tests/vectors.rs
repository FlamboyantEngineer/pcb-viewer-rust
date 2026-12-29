//! Arrows and lines in the views: what a probe of them says against formulas, what hides them and
//! when they are out of date.

mod fixture;
#[path = "fixture/shown.rs"]
mod shown;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::field::vectors::{
    LineStyle, Quantity, TraceWork, VectorItem, VectorKind, VectorLayer, VectorPaint, VectorProbe,
};
use ecad_egui::scene3d::{Scene3dData, Scene3dView, ViewPreset};
use ecad_egui::{Clip, DrawingView, Highlight, Projection, Surroundings};
use ecad_field::arrows::{ArrowLength, ArrowStyle, at_points};
use ecad_field::geometry::{length, sub};
use ecad_field::phasor::{Phasor, TimeSign, instant};
use ecad_field::trace::{TraceJob, from_fn, trace};
use ecad_field::{
    Basis, ColorScale, FieldInfo, FrameId, Plane, Reading, Samples, SnapshotKey, StreamLines,
    Tracing, V3, Validity,
};
use ecad_model::Board;
use ecad_model::board::{Component, Pad, Track};
use ecad_model::geometry::{Contour, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use fixture::{Harness, p};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::{SceneOptions, build_scene};
use shown::Shown;

/// 30 x 20 mm with the scene's origin in its middle, copper along X on both sides and a part on top
/// in the middle.
fn board() -> Board {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(p(100.0, -40.0), p(130.0, -20.0))],
        ..Board::default()
    };
    for layer in [Layer::TOP_COPPER, Layer::BOTTOM_COPPER] {
        b.tracks.push(Track::new(
            layer,
            mm(8.0),
            Shape::Line {
                start: p(104.0, -30.0),
                end: p(126.0, -30.0),
            },
        ));
    }
    b.components.push(Component {
        designator: "U1".into(),
        position: p(115.0, -30.0),
        ..Component::default()
    });
    b.pads.push(Pad {
        component: Some(0),
        position: p(115.0, -30.0),
        size: Size::new(mm(2.0), mm(2.0)),
        copper: Some(LayerSpan::on(Layer::TOP_COPPER)),
        ..Pad::default()
    });
    b
}

fn scene() -> Arc<Scene3dData> {
    let b = board();
    let built = build_scene(&b, &SceneOptions::default());
    Arc::new(Scene3dData::from_scene(&built, &b, &mut NoModels))
}

fn info() -> FieldInfo {
    FieldInfo {
        id: "h".into(),
        name: "H".into(),
        unit: "A/m".into(),
        ..FieldInfo::default()
    }
}

fn colours() -> VectorPaint {
    VectorPaint::Magnitude(ColorScale::linear(0.0, 10.0).unwrap())
}

const NOW: SnapshotKey = SnapshotKey {
    field: 7,
    frame: FrameId {
        index: 0,
        time: None,
        frequency: None,
        phase: None,
    },
};

/// Arrows 2 mm long at most, one for each point.
fn arrows(
    scene: &Scene3dData,
    key: SnapshotKey,
    points: &[V3],
    vectors: &[[f32; 3]],
) -> VectorLayer {
    let style = ArrowStyle::new(ArrowLength::Direction, 2.0, 0.0);
    let vectors = Samples::new(vectors.to_vec());
    let made = at_points(points, &vectors, &Basis::World, &style, None).unwrap();
    VectorLayer::arrows(scene, info(), key, made, colours())
}

fn traced(f: impl Fn(V3) -> Reading<[f32; 3]> + Send + Sync, seeds: &[V3]) -> StreamLines {
    let source = from_fn(([-14.0, -9.0, -4.0], [14.0, 9.0, 4.0]), 0.5, f);
    trace(&source, seeds, &Tracing::default(), NOW, &|| true).unwrap()
}

fn lines(scene: &Scene3dData, made: StreamLines) -> VectorLayer {
    VectorLayer::lines(scene, info(), made, LineStyle::default(), colours()).unwrap()
}

impl Shown {
    fn new(scene: &Arc<Scene3dData>, layers: Vec<VectorLayer>) -> Self {
        let mut view = Scene3dView::new(Arc::clone(scene));
        view.camera.preset(ViewPreset::Top);
        view.set_vectors(layers.into_iter().map(|l| (Arc::new(l), NOW)).collect());
        let mut shown = Self::showing(view);
        shown.frame();
        shown
    }

    /// The probe where a scene point is on the screen.
    fn at(&mut self, p: V3) -> Option<VectorProbe> {
        self.frame();
        self.view.vector_at(self.seen(p))
    }
}

fn near(a: V3, b: V3, within: f64) -> bool {
    length(sub(a, b)) < within
}

#[test]
fn an_arrow_gives_the_vector_of_its_sample_from_every_side() {
    let data = scene();
    let (from, vector) = ([-8.0, 1.0, 2.0], [3.0, 0.0, 4.0_f32]);
    let layer = arrows(
        &data,
        NOW,
        &[[9.0, 9.0, 3.0], from],
        &[[0.0, 1.0, 0.0], vector],
    );
    let mut shown = Shown::new(&data, vec![layer.with_quantity(Quantity::PowerFlow)]);
    for projection in [Projection::Perspective, Projection::Parallel] {
        for (yaw, pitch) in [(-90.0, 89.9), (30.0, 40.0), (200.0, 10.0)] {
            shown.view.camera.projection = projection;
            (shown.view.camera.yaw, shown.view.camera.pitch) = (yaw, pitch);
            // Halfway along: 2 mm in the direction of (3, 0, 4).
            let probe = shown.at([-7.4, 1.0, 2.8]).unwrap();
            assert_eq!(probe.item, VectorItem::Arrow { sample: 1 });
            assert_eq!(probe.world, from, "the place the vector is for");
            assert!(near(probe.vector.unwrap(), [3.0, 0.0, 4.0], 1e-6));
            assert_eq!(probe.magnitude, Reading::Value(5.0));
            assert_eq!((probe.layer, probe.snapshot), (0, NOW));
            assert_eq!(probe.kind, VectorKind::Arrows(Quantity::PowerFlow));
            assert_eq!(probe.field.unit, "A/m");
        }
    }
    assert_eq!(shown.at([-3.0, 5.0, 2.0]), None, "beside every arrow");
}

#[test]
fn a_zero_vector_is_a_dot_that_reads_zero() {
    let data = scene();
    let layer = arrows(&data, NOW, &[[-8.0, 1.0, 2.0]], &[[0.0; 3]]);
    let mut shown = Shown::new(&data, vec![layer]);
    let probe = shown.at([-8.0, 1.0, 2.0]).unwrap();
    assert_eq!(probe.magnitude, Reading::Value(0.0));
    assert_eq!(probe.vector, Some([0.0; 3]));
}

#[test]
fn a_constant_field_is_a_straight_line_and_each_place_on_it_reads_the_field() {
    let data = scene();
    let made = traced(|_| Reading::Value([3.0, 4.0, 0.0]), &[[0.0, 0.0, 3.0]]);
    let mut shown = Shown::new(&data, vec![lines(&data, made)]);
    for t in [-6.0, -1.3, 0.0, 2.2, 7.9] {
        let on = [0.6 * t, 0.8 * t, 3.0];
        let probe = shown.at(on).unwrap();
        assert!(near(probe.world, on, 0.02), "{probe:?}");
        assert!(near(probe.vector.unwrap(), [3.0, 4.0, 0.0], 1e-4));
        assert_eq!(probe.kind, VectorKind::Lines(Quantity::Field));
        assert!(matches!(probe.item, VectorItem::Line { line: 0, .. }));
    }
    assert_eq!(shown.at([2.0, -2.0, 3.0]), None);
}

#[test]
fn a_rotational_field_is_a_circle_and_reads_its_tangent() {
    let data = scene();
    let turning = |p: V3| Reading::Value([-p[1] as f32, p[0] as f32, 0.0]);
    let made = traced(turning, &[[3.0, 0.0, 2.0], [6.0, 0.0, 2.0]]);
    let mut shown = Shown::new(&data, vec![lines(&data, made)]);
    shown.view.camera.pitch = 50.0;
    for (line, radius) in [3.0, 6.0].into_iter().enumerate() {
        for i in 0..24 {
            let (s, c) = (f64::from(i) * 15.0).to_radians().sin_cos();
            let on = [radius * c, radius * s, 2.0];
            let probe = shown.at(on).unwrap();
            let [x, y, z] = probe.world;
            assert!((x.hypot(y) - radius).abs() < 3e-3 && (z - 2.0).abs() < 1e-9);
            // A chord turns with the line by less than the step it spans.
            assert!(near(probe.vector.unwrap(), [-y, x, 0.0], radius * 0.03));
            let VectorItem::Line { line: found, .. } = probe.item else {
                panic!("a line");
            };
            assert_eq!(found, line);
        }
    }
}

#[test]
fn a_mask_interrupts_a_line() {
    let data = scene();
    let masked = |p: V3| {
        if (2.0..3.0).contains(&p[0]) {
            Reading::None(Validity::Masked)
        } else {
            Reading::Value([1.0, 0.0, 0.0])
        }
    };
    let made = traced(masked, &[[-5.0, 0.0, 3.0]]);
    let mut shown = Shown::new(&data, vec![lines(&data, made)]);
    assert!(shown.at([1.5, 0.0, 3.0]).is_some());
    for x in [2.6, 3.5, 8.0] {
        assert_eq!(shown.at([x, 0.0, 3.0]), None, "at {x}");
    }
}

#[test]
fn a_phasor_points_the_right_way_at_each_quarter_and_old_arrows_are_left_out() {
    let data = scene();
    // Turns from X to Y under exp(+jωt).
    let phasor: Phasor = [[2.0, 0.0], [0.0, -2.0], [0.0, 0.0]];
    let from = [-8.0, 3.0, 2.0];
    let at = |phase: f64| SnapshotKey {
        frame: FrameId {
            phase: Some(phase),
            ..FrameId::default()
        },
        ..NOW
    };
    let mut shown = Shown::new(&data, Vec::new());
    let mut last = None;
    for (quarter, want) in [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]]
        .into_iter()
        .enumerate()
    {
        let phase = quarter as f64 * 90.0;
        let now = instant(&Samples::new(vec![phasor]), TimeSign::Plus, phase);
        let vector = now.get(0).value().unwrap();
        let layer = Arc::new(arrows(&data, at(phase), &[from], &[vector]));
        if let Some(old) = last.replace(Arc::clone(&layer)) {
            shown.view.set_vectors(vec![(old, at(phase))]);
            assert_eq!(shown.at(from), None, "the arrow of the phase before");
            assert_eq!(shown.view.outdated_vectors().collect::<Vec<_>>(), [0]);
        }
        shown.view.set_vectors(vec![(layer, at(phase))]);
        assert_eq!(shown.view.outdated_vectors().count(), 0);
        let on = [from[0] + want[0], from[1] + want[1], from[2]];
        let probe = shown.at(on).unwrap();
        let v = probe.vector.unwrap();
        assert!(near(v, [2.0 * want[0], 2.0 * want[1], 0.0], 1e-6), "{v:?}");
        assert_eq!(probe.field.frame.phase, Some(phase));
        let behind = [from[0] - want[0], from[1] - want[1], from[2]];
        assert_eq!(shown.at(behind), None);
    }
}

#[test]
fn what_is_behind_a_surface_is_not_picked_unless_it_is_drawn_over_everything() {
    let data = scene();
    // On the bottom copper, on the top copper, and on the top copper under the part.
    let places = [[-9.0, 2.0, -0.8], [6.0, 2.0, 0.8], [-0.5, 0.0, 0.8]];
    let layer = arrows(&data, NOW, &places, &[[1.0, 0.0, 0.0]; 3]);
    let mut shown = Shown::new(&data, vec![layer.clone()]);
    let seen = |shown: &mut Shown| {
        places.map(|[x, y, z]| {
            let probe = shown.at([x + 0.5, y, z]);
            probe.is_some_and(|p| near(p.world, [x, y, z], 1e-9))
        })
    };
    assert_eq!(seen(&mut shown), [false, true, false]);
    shown.view.show_components = false;
    assert_eq!(seen(&mut shown), [false, true, true]);
    shown.view.camera.preset(ViewPreset::Bottom);
    assert_eq!(seen(&mut shown), [true, false, false]);
    shown.view.show_components = true;
    shown.view.surroundings = Surroundings::Ghost(0.2);
    assert_eq!(seen(&mut shown), [true; 3], "through what is see-through");
    shown.view.surroundings = Surroundings::Solid;
    let mut above = layer;
    above.on_top = true;
    shown.view.set_vectors(vec![(Arc::new(above), NOW)]);
    assert_eq!(seen(&mut shown), [true; 3]);
}

#[test]
fn of_two_lines_under_the_pointer_the_nearer_one_is_picked() {
    let data = scene();
    let along = |_| Reading::Value([1.0, 0.0, 0.0]);
    let made = traced(along, &[[0.0, 5.0, 2.0], [0.0, 5.0, 3.0]]);
    let mut shown = Shown::new(&data, vec![lines(&data, made)]);
    shown.view.camera.projection = Projection::Parallel;
    shown.view.camera.preset(ViewPreset::Top);
    for (preset, line) in [(ViewPreset::Top, 1), (ViewPreset::Bottom, 0)] {
        shown.view.camera.preset(preset);
        shown.view.surroundings = Surroundings::Hidden;
        let probe = shown.at([4.0, 5.0, 2.5]).unwrap();
        assert!(
            matches!(probe.item, VectorItem::Line { line: l, .. } if l == line),
            "{preset:?}: {probe:?}"
        );
    }
}

#[test]
fn a_layer_goes_with_its_meshes_and_its_scene() {
    let data = scene();
    let copper = data
        .meshes
        .iter()
        .filter(|m| m.layer_id() == Some("top_copper"));
    let ids: Vec<_> = copper.map(|m| m.id).collect();
    let place = [6.0, 2.0, 0.8];
    let layer = arrows(&data, NOW, &[place], &[[1.0, 0.0, 0.0]]).on_meshes(ids);
    let mut shown = Shown::new(&data, vec![layer]);
    assert!(shown.at(place).is_some());
    let without = data.filtered(|m| m.layer_id() != Some("top_copper"));
    shown.view.set_data(Arc::new(without));
    assert_eq!(shown.at(place), None, "its layer is hidden");
    assert_eq!(shown.view.outdated_vectors().count(), 0, "and not old");
    shown.view.set_data(Arc::clone(&data));
    shown.view.show_copper = false;
    assert_eq!(shown.at(place), None);
    shown.view.show_copper = true;
    assert!(shown.at(place).is_some());
    shown.view.set_data(scene());
    assert_eq!(shown.at(place), None, "another revision of the board");
    assert_eq!(shown.view.outdated_vectors().collect::<Vec<_>>(), [0]);
}

#[test]
fn a_supplied_path_has_no_vector_and_says_so_where_it_has_no_magnitude() {
    let data = scene();
    let path = vec![[-9.0, 6.0, 2.0], [-3.0, 6.0, 2.0], [3.0, 6.0, 2.0]];
    let sizes = Samples::from_readings([
        Reading::Value(1.0),
        Reading::Value(3.0),
        Reading::None(Validity::Masked),
    ]);
    let made = StreamLines::supplied(vec![(path, Some(sizes))], NOW).unwrap();
    let mut shown = Shown::new(&data, vec![lines(&data, made)]);
    let probe = shown.at([-6.0, 6.0, 2.0]).unwrap();
    assert_eq!(
        (probe.kind, probe.vector),
        (VectorKind::SuppliedPaths, None)
    );
    assert!((probe.magnitude.value().unwrap() - 2.0).abs() < 0.02);
    assert!(probe.interpolated);
    let probe = shown.at([0.0, 6.0, 2.0]).unwrap();
    assert_eq!(probe.magnitude, Reading::None(Validity::Masked));
}

#[test]
fn a_line_that_passes_the_eye_is_picked_in_front_of_it_only() {
    let data = scene();
    let made = traced(|_| Reading::Value([1.0, 0.0, 0.0]), &[[0.0, 0.0, 3.0]]);
    let mut shown = Shown::new(&data, vec![lines(&data, made)]);
    // Close above the board, looking along the line.
    shown.view.camera.target = [6.0, 0.0, 2.6];
    shown.view.camera.distance = 5.0;
    (shown.view.camera.yaw, shown.view.camera.pitch) = (180.0, 6.0);
    let probe = shown.at([9.0, 0.0, 3.0]).unwrap();
    assert!(near(probe.world, [9.0, 0.0, 3.0], 0.2), "{probe:?}");
    for x in 0..40_u8 {
        for y in 0..30_u8 {
            let at = egui::pos2(f32::from(x) * 20.0, f32::from(y) * 20.0);
            if let Some(probe) = shown.view.vector_at(at) {
                assert!(probe.world[0] > 1.0, "behind the eye: {probe:?}");
            }
        }
    }
}

#[test]
fn hover_and_click_give_probes_and_a_view_with_arrows_is_idle() {
    let data = scene();
    let layer = arrows(&data, NOW, &[[6.0, 2.0, 0.8]], &[[1.0, 0.0, 0.0]]);
    let mut shown = Shown::new(&data, vec![layer]);
    let at = shown.view.project([6.5, 2.0, 0.8]).unwrap();
    shown.harness.hover(at.x, at.y);
    let hovered = shown.frame().vector.unwrap();
    shown.harness.click(at.x, at.y);
    assert_eq!(shown.frame().vector_clicked, Some(hovered));
    // A place to start a line from, also without a field.
    let surface = shown.view.surface_at(at).unwrap();
    assert!((surface.world[2] - 0.8).abs() < 0.1 && surface.field.is_none());
    assert_eq!(shown.frame().probe, None);
    for _ in 0..40 {
        shown.frame();
    }
    assert!(!shown.harness.ctx.has_requested_repaint());
}

#[test]
fn the_2d_view_shows_what_is_near_the_board_and_follows_its_layers() {
    let data = scene();
    let meshes = data.meshes.iter();
    let top: Vec<_> = meshes
        .filter(|m| m.layer_id() == Some("top_copper"))
        .map(|m| m.id)
        .collect();
    let on_copper = arrows(&data, NOW, &[[6.0, 2.0, 0.8]], &[[0.0, 3.0, 0.0]]).on_meshes(top);
    // Rises from the board to the right.
    let rising = traced(|_| Reading::Value([2.0, 0.0, 1.0]), &[[0.0, -6.0, 1.0]]);
    let layers = vec![
        (Arc::new(on_copper), NOW),
        (Arc::new(lines(&data, rising)), NOW),
    ];
    for side in [Side::Top, Side::Bottom] {
        let options = BoardOptions {
            side,
            ..BoardOptions::default()
        };
        let mut flat = DrawingView::new(Arc::new(board_drawing(&board(), &options)));
        flat.set_vectors(&data, layers.clone(), 1.0);
        let mut harness = Harness::new();
        harness.frame_only(|ui| {
            flat.show(ui, &Highlight::default(), &[]);
        });
        let screen = |flat: &DrawingView, x: f32, y: f32| {
            let at = data.to_board([x, y, 0.0]);
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
            flat.camera.to_screen(rect, [at[0], at[1]])
        };
        let probe = flat.vector_at(screen(&flat, 6.0, 3.0)).unwrap();
        assert!(near(probe.vector.unwrap(), [0.0, 3.0, 0.0], 1e-6));
        assert_eq!(probe.world, [6.0, 2.0, 0.8]);
        // The line is within 1 mm of the face up to z = 1.8, at x = 1.6.
        let probe = flat.vector_at(screen(&flat, 1.0, -6.0)).unwrap();
        assert!((probe.world[2] - 1.5).abs() < 0.05, "{probe:?}");
        assert_eq!(flat.vector_at(screen(&flat, 3.0, -6.0)), None, "too high");
        flat.visible.insert("top_copper".into(), false);
        assert_eq!(flat.vector_at(screen(&flat, 6.0, 3.0)), None, "hidden");
        flat.visible.insert("top_copper".into(), true);
        let at = screen(&flat, 6.0, 3.0);
        harness.hover(at.x, at.y);
        let mut event = None;
        harness.frame_only(|ui| event = flat.show(ui, &Highlight::default(), &[]).vector);
        assert_eq!(event.unwrap().item, VectorItem::Arrow { sample: 0 });
        flat.set_vectors(&data, Vec::new(), 1.0);
        assert_eq!(flat.vector_at(at), None);
    }
}

/// Waits for the lines of a job, frame by frame.
fn wait(work: &mut TraceWork, ctx: &egui::Context) -> StreamLines {
    let begun = Instant::now();
    loop {
        if let Some(lines) = work.poll(ctx) {
            return lines;
        }
        assert!(begun.elapsed() < Duration::from_secs(60), "no lines");
        std::thread::yield_now();
    }
}

#[test]
fn lines_arrive_from_a_thread_and_in_slices_and_only_those_asked_for_last() {
    let ctx = egui::Context::default();
    let key = |field| SnapshotKey { field, ..NOW };
    let seeds: Vec<V3> = (0..40).map(|i| [0.0, f64::from(i) * 0.1, 0.0]).collect();
    let field = || {
        from_fn(([-9.0; 3], [9.0; 3]), 0.1, |_| {
            Reading::Value([1.0, 0.1, 0.0])
        })
    };
    let job = |n| TraceJob::new(field(), seeds.clone(), Tracing::default(), key(n)).unwrap();
    let mut work = TraceWork::default();
    work.start(&ctx, job(1));
    let made = wait(&mut work, &ctx);
    assert_eq!((made.lines.len(), made.snapshot), (40, key(1)));
    assert!(!work.is_running());
    assert!(work.poll(&ctx).is_none(), "once");

    work.start_slices(&ctx, job(2));
    let mut frames = 1;
    let sliced = loop {
        if let Some(lines) = work.poll(&ctx) {
            break lines;
        }
        frames += 1;
    };
    assert!(frames > 2, "{frames}: more than one slice");
    for (a, b) in sliced.lines.iter().zip(&made.lines) {
        assert_eq!(a.points, b.points);
    }

    // A field that is slow until it is told, then replaced by another job.
    let (asked, released) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (ask, release) = (Arc::clone(&asked), Arc::clone(&released));
    let slow = from_fn(([-9.0; 3], [9.0; 3]), 0.1, move |_| {
        ask.store(true, Ordering::SeqCst);
        while !release.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        Reading::Value([0.0, 0.0, 1.0])
    });
    let late = TraceJob::new(slow, seeds.clone(), Tracing::default(), key(3)).unwrap();
    work.start(&ctx, late);
    while !asked.load(Ordering::SeqCst) {
        std::thread::yield_now();
    }
    assert!(work.poll(&ctx).is_none() && work.is_running());
    work.start(&ctx, job(4));
    released.store(true, Ordering::SeqCst);
    assert_eq!(
        wait(&mut work, &ctx).snapshot,
        key(4),
        "the late lines are dropped"
    );
    work.start(&ctx, job(5));
    work.cancel();
    assert!(work.poll(&ctx).is_none() && !work.is_running());
}

#[test]
fn styles_that_cannot_be_drawn_are_refused() {
    let data = scene();
    let made = || StreamLines::supplied(vec![(vec![[0.0; 3], [1.0; 3]], None)], NOW).unwrap();
    for (width, heads_mm) in [(0.0, 0.0), (f32::NAN, 0.0), (2.0, -1.0), (2.0, f64::NAN)] {
        let style = LineStyle { width, heads_mm };
        assert!(VectorLayer::lines(&data, info(), made(), style, colours()).is_err());
    }
    let mut wrong = made();
    wrong.lines[0].magnitudes = Some(Samples::new(vec![1.0]));
    assert!(VectorLayer::lines(&data, info(), wrong, LineStyle::default(), colours()).is_err());
}

/// A line under the board that the clip opens the way to, and what it takes of a line itself.
#[test]
fn a_clip_takes_lines_away_and_shows_those_behind_what_it_opens() {
    let data = scene();
    let along_x = |_: V3| Reading::Value([5.0, 0.0, 0.0]);
    let above = traced(along_x, &[[-9.0, 2.0, 3.0]]);
    let below = traced(along_x, &[[-9.0, -2.0, -3.0]]);
    let mut shown = Shown::new(&data, vec![lines(&data, above), lines(&data, below)]);
    for projection in [Projection::Perspective, Projection::Parallel] {
        shown.view.camera.projection = projection;
        shown.view.clip = None;
        assert_eq!(shown.at([-6.0, 2.0, 3.0]).map(|p| p.layer), Some(0));
        assert_eq!(shown.at([-6.0, -2.0, -3.0]), None, "the board hides it");

        let half = Plane::across([-3.0, 0.0, 0.0], [-1.0, 0.0, 0.0]).unwrap();
        shown.view.clip = Some(Clip::new(half));
        assert_eq!(shown.at([-6.0, 2.0, 3.0]), None, "in front of the plane");
        assert_eq!(shown.at([4.0, 2.0, 3.0]).map(|p| p.layer), Some(0));

        let level = Plane::across([0.0, 0.0, -2.0], [0.0, 0.0, 1.0]).unwrap();
        shown.view.clip = Some(Clip::new(level));
        assert_eq!(shown.at([-6.0, 2.0, 3.0]), None);
        assert_eq!(shown.at([-6.0, -2.0, -3.0]).map(|p| p.layer), Some(1));

        // A clip of chosen meshes is not one of the lines.
        let lid = data.meshes.iter().map(|m| m.id);
        shown.view.clip = Some(Clip::new(level).only(lid));
        assert_eq!(shown.at([-6.0, 2.0, 3.0]).map(|p| p.layer), Some(0));
        assert_eq!(shown.at([-6.0, -2.0, -3.0]).map(|p| p.layer), Some(1));
    }
}

/// PV-FIELD-35.5: without depth on the screen what is drawn last covers the rest.
#[test]
fn in_2d_what_is_drawn_last_is_picked_whatever_its_height() {
    let data = scene();
    // They cross at (6, 0) seen from above.
    let upper = |on_top| {
        let mut layer = arrows(&data, NOW, &[[5.0, 0.0, 0.8]], &[[1.0, 0.0, 0.0]]);
        layer.on_top = on_top;
        (Arc::new(layer), NOW)
    };
    let lower = || {
        let layer = arrows(&data, NOW, &[[6.0, -1.0, -0.8]], &[[0.0, 1.0, 0.0]]);
        (Arc::new(layer), NOW)
    };
    let both = arrows(
        &data,
        NOW,
        &[[5.0, 0.0, 0.8], [6.0, -1.0, -0.8]],
        &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
    );
    let drawing = board_drawing(&board(), &BoardOptions::default());
    let mut flat = DrawingView::new(Arc::new(drawing));
    let mut harness = Harness::new();
    let mut picked = |layers: Vec<_>| {
        flat.set_vectors(&data, layers, 1.0);
        harness.frame_only(|ui| {
            flat.show(ui, &Highlight::default(), &[]);
        });
        let at = data.to_board([6.0, 0.0, 0.0]);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let at = flat.camera.to_screen(rect, [at[0], at[1]]);
        let probe = flat.vector_at(at).unwrap();
        (probe.layer, probe.world[2])
    };
    assert_eq!(picked(vec![upper(false), lower()]), (1, -0.8));
    assert_eq!(picked(vec![upper(true), lower()]), (1, -0.8));
    assert_eq!(picked(vec![lower(), upper(false)]), (1, 0.8));
    assert_eq!(picked(vec![(Arc::new(both), NOW)]), (0, -0.8));
}

/// PV-FIELD-35.5
#[test]
fn of_layers_at_one_place_the_last_is_picked() {
    let data = scene();
    let still = || arrows(&data, NOW, &[[-8.0, 1.0, 2.0]], &[[0.0; 3]]);
    let mut shown = Shown::new(&data, vec![still(), still()]);
    assert_eq!(shown.at([-8.0, 1.0, 2.0]).unwrap().layer, 1);
}

/// PV-FIELD-35.1 for an arrow seen along its axis, as those across a board are from above.
#[test]
fn an_arrow_that_points_at_the_viewer_is_found_on_its_whole_head() {
    let data = scene();
    for along in [1.0, -1.0_f32] {
        let layer = arrows(&data, NOW, &[[-8.0, 1.0, 3.0]], &[[0.0, 0.0, along]]);
        let mut shown = Shown::new(&data, vec![layer]);
        shown.view.camera.projection = Projection::Parallel;
        shown.frame();
        shown.view.camera.distance *= shown.view.points_per_mm().unwrap() / 60.0;
        shown.frame();
        assert!((shown.view.points_per_mm().unwrap() - 60.0).abs() < 0.1);
        shown.view.camera.target = [-8.0, 1.0, 0.0];
        // The head is 0.22 mm in radius, and the shaft 0.07 mm.
        for beside in [0.0, 0.12, 0.18, 0.26] {
            let probe = shown.at([-8.0 + beside, 1.0, 3.0]);
            assert!(probe.is_some(), "{along}: {beside} mm beside the axis");
        }
        assert_eq!(shown.at([-8.0, 1.0 + 0.3, 3.0]), None);
    }
}

/// PV-FIELD-32.7
#[test]
fn a_job_that_fails_asks_for_a_frame_and_ends() {
    let ctx = egui::Context::default();
    let (say, heard) = std::sync::mpsc::channel();
    ctx.set_request_repaint_callback(move |_| say.send(()).unwrap_or_default());
    // Without a message in the output of the tests.
    let broken = from_fn(([-9.0; 3], [9.0; 3]), 0.1, |_| -> Reading<[f32; 3]> {
        std::panic::resume_unwind(Box::new(()))
    });
    let job = TraceJob::new(broken, vec![[0.0; 3]], Tracing::default(), NOW).unwrap();
    let mut work = TraceWork::default();
    work.start(&ctx, job);
    heard
        .recv_timeout(Duration::from_secs(20))
        .expect("a frame");
    assert!(work.poll(&ctx).is_none());
    assert!(!work.is_running());
}
