//! Frames, comparison and saved views: what is shown under which name, and what is read.

mod fixture;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ecad_egui::assembly::Pose;
use ecad_egui::field::vectors::{VectorLayer, VectorPaint};
use ecad_egui::field::{FieldLayer, Pin, ResultSurface, SurfaceSamples};
use ecad_egui::review::{
    CameraLink, Difference, DifferenceError, FrameRequest, FrameSequence, FrameState, NotRestored,
    Prefetch, ReviewState, SavedClip, SavedLayer, SavedPin, SavedPlane, SavedVectors, Seeds,
    frame_controls, same_place,
};
use ecad_egui::scene3d::{Scene3dData, Scene3dView, SceneLayer, ViewPreset};
use ecad_egui::{Clip, FieldPlane, InstanceLook, Projection, SectionPlane, Surroundings};
use ecad_field::arrows::at_points;
use ecad_field::{
    ArrowLength, ArrowStyle, Basis, ColorScale, CompareError, Cycle, FieldError, FieldInfo,
    FrameId, FrameMatch, Grid2, Interpolation, LoopMode, Mapping, Palette, Plane, Playback,
    Reading, Samples, SnapshotKey, Stated, Stats, TimeSign, Transform, V3, Validity,
};
use fixture::Harness;
use pcb_scene3d::mesh::Mesh;

const V: fn(f32) -> Reading = Reading::Value;
const GAP: Reading = Reading::None(Validity::Masked);

/// Two flat pieces of copper, 10 by 10 mm, side by side at a height of 0.8 mm.
fn scene() -> Arc<Scene3dData> {
    let meshes = [-10.0, 0.0].map(|x| {
        let mut mesh = Mesh::new("copper_top", 0).on(SceneLayer::TopCopper);
        let [a, b, c, d] = [[x, -5.0], [x + 10.0, -5.0], [x + 10.0, 5.0], [x, 5.0]];
        mesh.triangle([a[0], a[1], 0.8], [b[0], b[1], 0.8], [c[0], c[1], 0.8]);
        mesh.triangle([a[0], a[1], 0.8], [c[0], c[1], 0.8], [d[0], d[1], 0.8]);
        mesh
    });
    let built = pcb_scene3d::Scene {
        meshes: meshes.into(),
        ..pcb_scene3d::Scene::default()
    };
    Arc::new(Scene3dData::board_only(&built).with_revision(7))
}

fn phase(index: usize) -> FrameId {
    FrameId {
        index,
        phase: Some(index as f64 * 15.0),
        ..FrameId::default()
    }
}

fn info(id: &str, frame: FrameId) -> FieldInfo {
    FieldInfo {
        id: id.into(),
        name: id.to_uppercase(),
        unit: "V".into(),
        frame,
    }
}

/// `f` at the vertices of both pieces.
fn layer(scene: &Scene3dData, info: FieldInfo, f: impl Fn(V3) -> Reading) -> FieldLayer {
    let scale = ColorScale::linear(-100.0, 100.0).unwrap();
    let mut layer = FieldLayer::new(scene, info, scale);
    for mesh in &scene.meshes {
        let values = mesh.positions().map(|p| f(p.map(f64::from)));
        let samples = Samples::from_readings(values);
        layer.on_vertices(scene, mesh.id, samples).unwrap();
    }
    layer
}

/// The value of a frame is its index at every point, so that a value tells its frame.
fn frame_layer(scene: &Scene3dData, frame: FrameId) -> Arc<FieldLayer> {
    let value = frame.index as f32;
    Arc::new(layer(scene, info("wave", frame), |_| V(value)))
}

fn sequence<T>(frames: usize, prefetch: Prefetch) -> FrameSequence<T> {
    let frames: Vec<_> = (0..frames).map(phase).collect();
    FrameSequence::new(frames, 10.0, prefetch).unwrap()
}

/// A window with a clock, which tells when it wants its next frame.
#[derive(Default)]
struct Window {
    ctx: egui::Context,
    now: f64,
    events: Vec<egui::Event>,
    shapes: Vec<egui::epaint::ClippedShape>,
}

impl Window {
    fn frame(&mut self, after: f64, mut show: impl FnMut(&mut egui::Ui)) -> Duration {
        self.now += after;
        let input = egui::RawInput {
            time: Some(self.now),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 100.0),
            )),
            events: std::mem::take(&mut self.events),
            ..egui::RawInput::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| show(ui));
        out.textures_delta.clear();
        self.shapes = std::mem::take(&mut out.shapes);
        out.viewport_output.values().next().unwrap().repaint_delay
    }

    /// The texts of the last frame.
    fn texts(&self) -> Vec<String> {
        let texts = self.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        });
        texts.collect()
    }

    fn update<T>(
        &mut self,
        after: f64,
        frames: &mut FrameSequence<T>,
    ) -> (Vec<FrameRequest>, Duration) {
        let mut wanted = Vec::new();
        let delay = self.frame(after, |ui| wanted = frames.update(ui.ctx()));
        (wanted, delay)
    }

    fn press(&mut self, at: egui::Pos2) {
        self.events.push(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            self.events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }
}

fn indices(wanted: &[FrameRequest]) -> Vec<usize> {
    wanted.iter().map(|w| w.frame.index).collect()
}

#[test]
fn a_frame_on_its_way_is_never_shown_with_the_values_of_another() {
    let scene = scene();
    let mut view = Scene3dView::new(Arc::clone(&scene));
    let few = Prefetch {
        frames: 12,
        ..Prefetch::default()
    };
    let mut frames = sequence(24, few);
    let mut window = Window::default();
    let mut waiting: Vec<FrameRequest> = Vec::new();
    let (mut dropped, mut shown, mut loading) = (0, 0, 0);
    let mut random = 7_usize;
    for round in 0..600_usize {
        random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
        // Faster than anything is loaded, and answers come out of order.
        if round % 2 == 0 {
            frames.select(&phase(random / 64 % 24)).unwrap();
        }
        waiting.extend(window.update(0.01, &mut frames).0);
        if !waiting.is_empty() && round % 3 != 0 {
            let answer = waiting.swap_remove(random / 512 % waiting.len());
            let open = frames.is_open(answer.ticket);
            let made = frame_layer(&scene, answer.frame);
            assert_eq!(frames.accept(answer.ticket, made, 1000), open);
            dropped += usize::from(!open);
        }
        let current = frames.current();
        match frames.state() {
            FrameState::Ready(layer) => {
                assert_eq!(layer.info().frame, current);
                view.set_fields(vec![Arc::clone(layer)]);
                shown += 1;
            }
            FrameState::Loading => {
                view.set_fields(Vec::new());
                loading += 1;
            }
            FrameState::Unavailable => panic!("nothing failed"),
        }
        let (kept, bytes) = frames.kept();
        assert!(kept <= 12 && bytes == kept * 1000);
    }
    assert!(
        dropped > 50 && shown > 50 && loading > 50,
        "{dropped} {shown} {loading}"
    );
}

#[test]
fn requests_left_behind_are_void_and_what_failed_is_not_asked_for_again() {
    let prefetch = Prefetch {
        ahead: 2,
        frames: 4,
        bytes: 100,
    };
    let mut frames = sequence::<usize>(24, prefetch);
    let mut window = Window::default();
    let (first, _) = window.update(0.0, &mut frames);
    assert_eq!(indices(&first), [0, 1, 2]);
    assert_eq!(first[1].frame, phase(1));
    assert_eq!(window.update(0.1, &mut frames).0, [], "all on their way");
    frames.select(&phase(2)).unwrap();
    let (second, _) = window.update(0.1, &mut frames);
    assert_eq!(indices(&second), [3, 4]);
    let open: Vec<_> = first.iter().map(|w| frames.is_open(w.ticket)).collect();
    assert_eq!(open, [false, false, true]);
    assert!(!frames.accept(first[0].ticket, 0, 10));

    frames.fail(first[2].ticket);
    assert_eq!(frames.state(), FrameState::Unavailable);
    // Larger than everything that may be kept.
    assert!(!frames.accept(second[0].ticket, 3, 101));
    assert_eq!(window.update(0.1, &mut frames).0, []);
    frames.retry();
    assert_eq!(indices(&window.update(0.1, &mut frames).0), [2, 3]);

    // Another field: what comes for the old one is dropped.
    frames.invalidate();
    assert!(!frames.accept(second[1].ticket, 4, 10));
    assert_eq!(frames.kept(), (0, 0));
    assert_eq!(indices(&window.update(0.1, &mut frames).0), [2, 3, 4]);

    let near = FrameId {
        phase: Some(30.0_f64.next_up()),
        ..phase(2)
    };
    let refused = Err(FieldError::Index { index: 2, len: 24 });
    assert_eq!(frames.select(&near), refused, "only close");
    assert!(FrameSequence::<()>::new(vec![phase(1)], 1.0, prefetch).is_err());
}

#[test]
fn playing_waits_for_a_frame_and_wakes_up_only_when_one_is_due() {
    let mut frames = sequence::<usize>(24, Prefetch::default());
    let mut window = Window::default();
    let load = |frames: &mut FrameSequence<usize>, wanted: Vec<FrameRequest>| {
        for w in wanted {
            assert!(frames.accept(w.ticket, w.frame.index, 1));
        }
    };
    let (wanted, _) = window.update(0.0, &mut frames);
    load(&mut frames, wanted);
    // egui itself asks for the first few.
    window.update(0.1, &mut frames);
    window.update(0.1, &mut frames);
    let (_, idle) = window.update(0.1, &mut frames);
    assert_eq!(idle, Duration::MAX, "paused");

    frames.control(Playback::play);
    let (wanted, delay) = window.update(5.0, &mut frames);
    assert_eq!(frames.current(), phase(0), "its time begins now");
    assert!(delay <= Duration::from_millis(100) && delay > Duration::from_millis(50));
    load(&mut frames, wanted);
    let (wanted, _) = window.update(0.15, &mut frames);
    assert_eq!((frames.current(), indices(&wanted)), (phase(1), vec![5]));
    // Frame 5 never comes: playing stands at 4 with the values of 4.
    let mut ahead = Vec::new();
    let seen: Vec<_> = (0..10)
        .map(|_| {
            ahead.extend(window.update(0.1, &mut frames).0);
            let current = frames.current().index;
            assert_eq!(frames.state(), FrameState::Ready(&current));
            current
        })
        .collect();
    assert_eq!(seen[..4], [2, 3, 4, 4]);
    assert_eq!(seen[9], 4);
    assert!(frames.is_waiting());
    let (_, delay) = window.update(0.1, &mut frames);
    assert_eq!(delay, Duration::MAX, "waiting costs nothing");
    let frame_5 = wanted[0].ticket;
    assert!(frames.accept(frame_5, 5, 1));
    ahead.extend(window.update(3.0, &mut frames).0);
    assert_eq!(frames.current(), phase(5), "the wait is not made up for");
    assert!(!frames.is_waiting());
    frames.control(Playback::pause);
    let (_, delay) = window.update(1.0, &mut frames);
    assert_eq!((frames.current(), delay), (phase(5), Duration::MAX));

    // A frame that cannot be had is passed over.
    frames.control(Playback::play);
    window.update(0.0, &mut frames);
    for w in ahead {
        if w.frame.index == 6 {
            frames.fail(w.ticket);
        } else {
            frames.accept(w.ticket, w.frame.index, 1);
        }
    }
    window.update(0.1, &mut frames);
    assert_eq!(frames.state(), FrameState::Unavailable);
    window.update(0.1, &mut frames);
    assert_eq!(frames.state(), FrameState::Ready(&7));
}

#[test]
fn the_controls_play_step_and_land_on_frames_only() {
    let frames: Vec<_> = (0..5).map(phase).collect();
    let mut playback = Playback::new(5, 10.0).unwrap();
    playback.mode = LoopMode::Once;
    let mut window = Window::default();
    let mut found = BTreeSet::new();
    let mut played = false;
    // Pressing along the row meets every control.
    for x in 0..120_u8 {
        window.press(egui::pos2(f32::from(x) * 5.0, 12.0));
        let before = playback.clone();
        let mut changed = false;
        for _ in 0..2 {
            window.frame(0.5, |ui| {
                changed |= frame_controls(ui, &mut playback, &frames);
            });
        }
        assert_eq!(changed, playback != before);
        assert!(playback.current() < 5);
        found.insert(playback.current());
        played |= playback.is_playing();
        playback.pause();
        // Close the list of loop modes again.
        window.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        window.frame(0.5, |ui| {
            frame_controls(ui, &mut playback, &frames);
        });
    }
    assert!(played, "a press on Play");
    assert_eq!(found, BTreeSet::from([0, 1, 2, 3, 4]), "the slider");
    let idle = [(); 5].map(|()| {
        window.frame(5.0, |ui| {
            frame_controls(ui, &mut playback, &frames);
        })
    });
    assert_eq!(idle[4], Duration::MAX);
}

/// PV-FIELD-40.5 and 40.11
#[test]
fn nothing_below_the_controls_moves_while_frames_load_and_play() {
    // Names of several lengths, from "#0, 0°" to "#11, 165°".
    let mut words = Vec::new();
    for width in (120..700).step_by(20) {
        let mut frames = sequence::<u8>(12, Prefetch::default());
        frames.control(Playback::play);
        let mut window = Window::default();
        let mut below = BTreeSet::new();
        let mut waiting = Vec::new();
        let mut shown = BTreeSet::new();
        for step in 0..80 {
            window.frame(0.1, |ui| {
                ui.set_max_width(width as f32);
                waiting.extend(frames.update(ui.ctx()));
                frames.controls(ui);
                let view =
                    egui::Rect::from_min_size(egui::pos2(0.0, 50.0), egui::vec2(400.0, 40.0));
                let corner = egui::Align2::RIGHT_TOP;
                let said = frames.paint_loading(ui, view, corner, egui::Color32::WHITE);
                assert!(said.is_none_or(|at| view.contains_rect(at)));
                below.insert(ui.next_widget_position().y.to_bits());
            });
            shown.insert(frames.current().index);
            words.extend(window.texts());
            // Every third frame comes late, and one never does.
            if step % 7 == 6 {
                for asked in waiting.drain(..) {
                    if asked.frame.index == 5 {
                        frames.fail(asked.ticket);
                    } else {
                        frames.accept(asked.ticket, 1, 1);
                    }
                }
            }
        }
        assert!(shown.len() > 9, "{shown:?}");
        assert_eq!(below.len(), 1, "at a width of {width}");
    }
    for said in ["Loading", "Not available"] {
        assert!(words.iter().any(|w| w == said), "{said}");
    }
}

#[test]
fn another_frame_leaves_the_geometry_alone_and_takes_its_arrows_with_it() {
    let scene = scene();
    let allocations = |v: &Scene3dView| -> Vec<_> {
        let meshes = v.data().meshes.iter();
        meshes
            .map(|m| (m.vertices.as_ptr(), m.indices.as_ptr()))
            .collect()
    };
    let mut view = Scene3dView::new(Arc::clone(&scene));
    let mut harness = Harness::new();
    let before = allocations(&view);
    let layers: Vec<_> = (0..4).map(|i| frame_layer(&scene, phase(i))).collect();
    let all = layers.iter().map(|l| l.stats()).reduce(Stats::union);
    let scale = ColorScale::automatic(Mapping::Linear, &all.unwrap());
    let scale = scale.unwrap().unwrap();
    assert_eq!(scale.range(), (0.0, 3.0), "one scale over all frames");
    let arrows = |i: usize| {
        let key = SnapshotKey {
            field: 1,
            frame: phase(i),
        };
        let vectors = Samples::new(vec![[1.0, 0.0, 0.0]]);
        let style = ArrowStyle::new(ArrowLength::Direction, 2.0, 0.0);
        let made = at_points(&[[-5.0, 0.0, 2.0]], &vectors, &Basis::World, &style, None);
        let paint = VectorPaint::Flat([255; 3]);
        let info = info("wave", phase(i));
        Arc::new(VectorLayer::arrows(&scene, info, key, made.unwrap(), paint))
    };
    let old = arrows(0);
    for (i, layer) in layers.iter().enumerate() {
        let layer = (**layer).clone().with_scale(scale.clone());
        view.set_fields(vec![Arc::new(layer)]);
        let now = SnapshotKey {
            field: 1,
            frame: phase(i),
        };
        view.set_vectors(vec![(Arc::clone(&old), now), (arrows(i), now)]);
        let outdated: Vec<_> = view.outdated_vectors().collect();
        assert_eq!(outdated, if i == 0 { vec![] } else { vec![0] });
        harness.frame_only(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        let at = view.project([-5.0, 1.0, 0.8]).unwrap();
        let probe = view.probe_at(at).unwrap();
        assert_eq!(probe.reading, V(i as f32));
        assert_eq!(probe.field.unwrap().frame, phase(i));
        assert!(Arc::ptr_eq(view.data(), &scene));
        assert_eq!(allocations(&view), before);
    }
}

#[test]
fn either_view_leads_and_the_other_follows_without_an_echo() {
    let scene = scene();
    let mut a = Scene3dView::new(Arc::clone(&scene));
    let mut b = Scene3dView::new(Arc::clone(&scene));
    let mut link = CameraLink::default();
    assert!(!link.follow(&mut a, &mut b), "both are still to be fitted");
    let (mut left, mut right) = (Harness::new(), Harness::new());
    let mut show = |a: &mut Scene3dView, b: &mut Scene3dView, link: &mut CameraLink| {
        left.frame_only(|ui| {
            a.show(ui, &BTreeSet::new());
        });
        right.frame_only(|ui| {
            b.show(ui, &BTreeSet::new());
        });
        let moved = link.follow(a, b);
        assert_eq!(a.camera, b.camera);
        moved
    };
    assert!(!show(&mut a, &mut b, &mut link), "both fitted the same way");
    b.camera.preset(ViewPreset::Top);
    b.camera.projection = Projection::Parallel;
    assert!(show(&mut a, &mut b, &mut link));
    assert_eq!(a.camera.projection, Projection::Parallel);
    for _ in 0..3 {
        assert!(!show(&mut a, &mut b, &mut link), "an echo");
    }
    let before = a.camera;
    a.camera.distance = 5.0;
    a.camera.yaw += 30.0;
    assert!(show(&mut a, &mut b, &mut link));
    assert_eq!(b.camera.distance, 5.0);
    a.fit();
    show(&mut a, &mut b, &mut link);
    assert_eq!(b.camera.distance, before.distance, "a fit is followed");
    assert_eq!(b.camera.yaw, before.yaw + 30.0);
}

#[test]
fn one_place_is_read_in_both_views() {
    let scene = scene();
    let fields = [1.0, 4.0].map(|k| {
        let made = layer(&scene, info("f", phase(0)), |p| V((k * p[0]) as f32));
        Arc::new(made)
    });
    let [mut a, mut b] = fields.map(|f| {
        let mut view = Scene3dView::new(Arc::clone(&scene));
        view.set_fields(vec![f]);
        view
    });
    Harness::new().frame_only(|ui| {
        a.show(ui, &BTreeSet::new());
    });
    let at = a.project([2.0, 1.0, 0.8]).unwrap();
    let here = a.probe_at(at).unwrap();
    // The other view was never shown, and could look anywhere.
    let there = same_place(&here, &a, &mut b).unwrap();
    let (x, y) = (
        here.reading.value().unwrap(),
        there.reading.value().unwrap(),
    );
    assert!((x - 2.0).abs() < 1e-3 && (y - 4.0 * x).abs() < 1e-5);
    assert_eq!((here.world, here.mesh), (there.world, there.mesh));
    let mut other = Scene3dView::new(Arc::new((*scene).clone().with_revision(8)));
    assert_eq!(same_place(&here, &a, &mut other), None);
}

const STATED: Stated = Stated {
    same_quantity: true,
    registered: true,
    frames: FrameMatch::ANY,
};

#[test]
fn a_difference_is_signed_keeps_gaps_and_is_what_a_probe_reads() {
    let scene = scene();
    // The second field has a gap at one corner of the right piece.
    let a = layer(&scene, info("a", phase(1)), |p| V(p[0] as f32));
    let b = layer(&scene, info("b", phase(2)), |p| {
        if p[0] > 9.0 && p[1] < 0.0 {
            GAP
        } else {
            V((3.0 * p[0] + p[1]) as f32)
        }
    });
    let (a, b) = (Arc::new(a), Arc::new(b));
    let made = Difference::new(&scene, &a, &b, STATED, 0.0).unwrap();
    let n = made.coverage();
    assert_eq!((n.both, n.only_a, n.only_b, n.neither), (11, 1, 0, 0));
    assert_eq!(made.apart(), 0);
    let layer = made.layer();
    assert_eq!(layer.info().unit, "V");
    assert_eq!(layer.info().name, "A (#1, 15°) − B (#2, 30°)");
    // a − b = −2x − y, from −25 to 25 where both have a value.
    assert_eq!(layer.scale().range(), (-25.0, 25.0));
    assert_eq!(layer.scale().mapping(), Mapping::Symmetric);

    let mut view = Scene3dView::new(Arc::clone(&scene));
    view.camera.preset(ViewPreset::Top);
    view.set_fields(vec![Arc::clone(layer)]);
    Harness::new().frame_only(|ui| {
        view.show(ui, &BTreeSet::new());
    });
    for (x, y) in [(-7.0, 2.0), (-2.0, -4.0), (3.0, 4.0)] {
        let at = view.project([x, y, 0.8]).unwrap();
        let probe = view.probe_at(at).unwrap();
        let got = made.read(&scene, &probe).unwrap();
        let [px, py, _] = probe.world.map(|v| v as f32);
        let near = |r: Reading, want: f32| (r.value().unwrap() - want).abs() < 1e-4;
        assert!(near(got.a, px) && near(got.b, 3.0 * px + py), "{got:?}");
        assert!(near(got.difference, -2.0 * px - py), "{got:?}");
        assert_eq!(got.difference, probe.reading, "as drawn");
    }
    let at = view.project([8.0, -3.0, 0.8]).unwrap();
    let probe = view.probe_at(at).unwrap();
    let got = made.read(&scene, &probe).unwrap();
    assert!(got.a.value().is_some());
    assert_eq!((got.b, got.difference), (GAP, GAP));
    let wide = made.with_limit(40.0).unwrap();
    assert_eq!(wide.layer().scale().range(), (-40.0, 40.0));
    assert_eq!(wide.layer().scale().unit(), "V");
}

#[test]
fn fields_that_do_not_fit_have_no_difference_and_the_reason_is_told() {
    let scene = scene();
    let of = |unit: &str, frame| {
        let info = FieldInfo {
            unit: unit.into(),
            ..info("f", frame)
        };
        Arc::new(layer(&scene, info, |p| V(p[0] as f32)))
    };
    let (a, b) = (of("V", phase(1)), of("V", phase(1)));
    let refused = |a: &Arc<FieldLayer>, b: &Arc<FieldLayer>, stated| {
        Difference::new(&scene, a, b, stated, 0.0).unwrap_err()
    };
    let nothing = Stated::default();
    assert_eq!(refused(&a, &b, nothing), CompareError::Quantity.into());
    let quantity = Stated {
        same_quantity: true,
        ..nothing
    };
    assert_eq!(refused(&a, &b, quantity), CompareError::Registration.into());
    let same_frame = Stated {
        registered: true,
        ..quantity
    };
    assert!(Difference::new(&scene, &a, &b, same_frame, 0.0).is_ok());
    let e = refused(&a, &of("mV", phase(1)), same_frame);
    assert_eq!(e.to_string(), "the units differ: 'V' and 'mV'");
    let e = refused(&a, &of("V", phase(2)), same_frame);
    assert_eq!(e.to_string(), "the frames differ in phase");

    let turn = ColorScale::cyclic(-180.0, 360.0).unwrap();
    let phases = Arc::new((*a).clone().with_scale(turn));
    assert_eq!(refused(&a, &phases, STATED), DifferenceError::Phase);
    let empty = Arc::new(layer(&scene, info("f", phase(1)), |_| GAP));
    assert_eq!(refused(&a, &empty, STATED), CompareError::NoOverlap.into());
    let other = Arc::new((*scene).clone().with_revision(8));
    let moved = Arc::new(layer(&other, info("f", phase(1)), |_| V(1.0)));
    assert_eq!(refused(&a, &moved, STATED), DifferenceError::Revision);

    let mesh = scene.meshes[0].id;
    let mut flat = FieldLayer::new(&scene, info("f", phase(1)), a.scale().clone());
    flat.on_triangles(&scene, mesh, Samples::new(vec![1.0; 2]))
        .unwrap();
    let e = refused(&a, &Arc::new(flat.clone()), STATED);
    assert_eq!(e, DifferenceError::Association("copper_top".into()));
    flat.on_triangles(&scene, mesh, Samples::new(vec![2.0; 2]))
        .unwrap();
    let e = refused(&Arc::new(flat), &a, STATED);
    assert_eq!(e, DifferenceError::Several("copper_top".into()));
}

#[test]
fn grids_cells_and_own_surfaces_are_compared_where_both_are() {
    let scene = scene();
    let [left, right] = [scene.meshes[0].id, scene.meshes[1].id];
    let level = Plane::across([0.0, 0.0, 0.8], [0.0, 0.0, 1.0]).unwrap();
    let grid = |k: f64, by: f64| {
        let made = Grid2::over(
            &level,
            [-10.0 + by, -5.0],
            [10.0 + by, 5.0],
            [41, 21],
            |p| V((k * p[0]) as f32),
        );
        Arc::new(made.unwrap())
    };
    let own = ResultSurface {
        name: "own",
        positions: &[[0.0, 0.0, 3.0], [1.0, 0.0, 3.0], [0.0, 1.0, 3.0]],
        indices: &[0, 1, 2],
        transform: Transform::IDENTITY,
        on: None,
    };
    let of = |k: f64, by: f64, both: bool| {
        let scale = ColorScale::linear(0.0, 1.0).unwrap();
        let mut made = FieldLayer::new(&scene, info("f", phase(0)), scale);
        let grid = grid(k, by);
        made.on_grid(&scene, left, &grid, 0.1).unwrap();
        if both {
            made.on_grid(&scene, right, &grid, 0.2).unwrap();
        }
        let samples = SurfaceSamples::Cells {
            values: Samples::new(vec![k as f32]),
            of_triangle: Arc::from([0]),
        };
        made.on_surface(&scene, &own, samples).unwrap();
        Arc::new(made)
    };
    let (a, b) = (of(1.0, 0.0, true), of(3.0, 0.0, false));
    let made = Difference::new(&scene, &a, &b, STATED, 0.0).unwrap();
    assert_eq!(made.apart(), 1);
    assert_eq!(made.coverage().both, 41 * 21 + 1);
    let mut view = Scene3dView::new(Arc::clone(&scene));
    view.set_fields(vec![Arc::clone(made.layer())]);
    view.camera.preset(ViewPreset::Top);
    Harness::new().frame_only(|ui| {
        view.show(ui, &BTreeSet::new());
    });
    let mut read = |p: [f32; 3]| {
        let at = view.project(p).unwrap();
        let probe = view.surface_at(at).unwrap();
        made.read(&scene, &probe)
    };
    let got = read([-4.25, 1.0, 0.8]).unwrap();
    assert!((got.difference.value().unwrap() - 8.5).abs() < 1e-2);
    assert_eq!(read([6.0, 1.0, 0.8]), None, "only one field is there");
    let got = read([0.2, 0.2, 3.0]).unwrap();
    assert_eq!((got.a, got.b, got.difference), (V(1.0), V(3.0), V(-2.0)));

    let shifted = of(3.0, 0.01, true);
    let e = Difference::new(&scene, &a, &shifted, STATED, 0.001).unwrap_err();
    assert!(e.to_string().ends_with("mm apart"), "{e}");
    assert!(Difference::new(&scene, &a, &shifted, STATED, 0.02).is_ok());
}

/// A view with something of everything that is saved.
fn full(scene: &Arc<Scene3dData>, scaled: bool) -> Scene3dView {
    let mut view = Scene3dView::new(Arc::clone(scene));
    let plain = ColorScale::linear(-1.0, 1.0).unwrap();
    let field = layer(scene, info("E field; |x| 100%", phase(3)), |p| {
        V(p[0] as f32)
    });
    let mut other = layer(scene, info("other", phase(3)), |p| V(p[1] as f32));
    let level = Plane::across([0.0, 0.0, 2.0], [0.0, 0.0, 1.0]).unwrap();
    let grid = Grid2::over(&level, [-10.0, -5.0], [10.0, 5.0], [21, 11], |p| {
        V((p[0] * p[1]) as f32)
    });
    let grid = Arc::new(grid.unwrap());
    let plane = FieldPlane::grid(scene, info("slice", phase(3)), plain.clone(), &grid).unwrap();
    let key = SnapshotKey {
        field: 1,
        frame: phase(3),
    };
    let style = ArrowStyle::new(ArrowLength::Direction, 2.0, 0.0);
    let vectors = Samples::new(vec![[1.0, 2.0, 0.0]]);
    let made = at_points(&[[0.0; 3]], &vectors, &Basis::World, &style, None).unwrap();
    let paint = VectorPaint::Magnitude(plain);
    let mut arrows = VectorLayer::arrows(scene, info("J", phase(3)), key, made, paint);
    if scaled {
        other.visible = false;
        let log = ColorScale::log(0.1, 1e3)
            .and_then(|s| s.with_isolines(Some(0.5)))
            .and_then(|s| s.with_opacity(0.7));
        let symmetric = ColorScale::symmetric(12.5).unwrap().with_unit("A/m²");
        view.set_fields(vec![
            Arc::new(field.with_scale(log.unwrap().with_unit("V / m"))),
            Arc::new(other),
        ]);
        view.set_field_planes(vec![Arc::new(plane.with_scale(symmetric.clone()))]);
        arrows = arrows.with_paint(VectorPaint::Magnitude(symmetric));
        arrows.on_top = true;
        view.camera.yaw = 12.345_679;
        view.camera.roll = -90.0;
        view.camera.distance = 33.3;
        view.camera.target = [1.0, -2.5, 0.1];
        view.camera.projection = Projection::Parallel;
        view.surroundings = Surroundings::Ghost(0.15);
        let tilted = Plane::across([0.0, 1.0, 0.3], [0.3, -0.5, 0.8]).unwrap();
        let clip = Clip::slab(tilted, 4.0).unwrap();
        view.clip = Some(clip.only([scene.meshes[1].id]));
    } else {
        view.set_fields(vec![Arc::new(field), Arc::new(other)]);
        view.set_field_planes(vec![Arc::new(plane)]);
    }
    view.set_vectors(vec![(Arc::new(arrows), key)]);
    view
}

#[test]
fn a_saved_view_comes_back_from_its_text() {
    let scene = scene();
    let mut view = full(&scene, true);
    Harness::new().frame_only(|ui| {
        view.show(ui, &BTreeSet::new());
    });
    let grid_pin = {
        let mut top = full(&scene, false);
        top.camera.preset(ViewPreset::Top);
        Harness::new().frame_only(|ui| {
            top.show(ui, &BTreeSet::new());
        });
        let on_plane = top.project([3.0, 2.0, 2.0]).unwrap();
        let on_plane = top.probe_at(on_plane).unwrap();
        top.set_field_planes(Vec::new());
        let on_mesh = top.project([-3.0, 2.0, 0.8]).unwrap();
        [on_plane, top.probe_at(on_mesh).unwrap()]
    };
    view.pins = (grid_pin.into_iter().zip(["on plane", "Ω;%20"]))
        .map(|(probe, label)| Pin {
            probe,
            label: label.into(),
        })
        .collect();
    view.layers.set(SceneLayer::BottomCopper, false);
    view.layers.set(SceneLayer::InnerCopper(2), true);
    view.show_components = false;
    view.wireframe = true;
    let ghost = InstanceLook {
        opacity: 0.1,
        pickable: false,
        ..InstanceLook::default()
    };
    let bare = InstanceLook {
        visible: false,
        board_visible: false,
        hidden_components: BTreeSet::from([4, 17]),
        ..InstanceLook::default()
    };
    view.set_instance_looks(BTreeMap::from([(2, ghost), (7, bare)]));
    let mut state = ReviewState::of(&view);
    state.frame = Some(FrameId {
        index: 3,
        time: Some(0.1 + 0.2),
        frequency: Some(2.4e9),
        phase: Some(-0.0),
    });
    let tilted = SectionPlane::default().plane().unwrap();
    state.seeds = vec![
        Seeds::Points(vec![[0.1, 0.2, 0.3], [1e-9, -5.0, 7e12]]),
        Seeds::Line {
            from: [0.0; 3],
            to: [1.0, 2.0, 3.0],
            count: 8,
        },
        Seeds::Plane {
            plane: tilted,
            from: [-1.0, -2.0],
            to: [3.0, 4.0],
            count: [5, 6],
        },
        Seeds::Grid {
            id: "top grid".into(),
            every: [4, 8],
        },
    ];
    let text = state.to_string();
    let (read, unknown) = ReviewState::parse(&text);
    assert_eq!(unknown, [""; 0], "{text}");
    // Directions are made unit length again, which moves their last digit.
    let near = |a: V3, b: V3| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-12);
    let planes = |s: &ReviewState| s.clip.clone().unwrap().planes;
    for (a, b) in planes(&read).iter().zip(planes(&state)) {
        assert!(near(a.normal(), b.normal()) && near(a.u(), b.u()));
        assert_eq!(a.origin(), b.origin());
    }
    let mut same = read.clone();
    same.clip = state.clip.clone();
    assert_eq!(same, state);
    assert_eq!(
        read.frame.unwrap().time.map(f64::to_bits),
        Some((0.1 + 0.2_f64).to_bits())
    );
    assert_eq!(
        ReviewState::parse(&text.replace('\n', "; ")).0,
        read,
        "in one line"
    );
    // No samples, whatever the size of the fields.
    assert!(text.len() < 3000, "{}", text.len());

    let mut again = full(&scene, false);
    assert_eq!(read.apply(&mut again), []);
    assert_eq!(again.state(), view.state());
    assert_eq!(again.surroundings, view.surroundings);
    assert_eq!(again.pins.len(), 2);
    for (pin, saved) in again.pins.iter().zip(view.pins.clone()) {
        // Read from the fields that are shown now.
        let value = view.read_again(&saved.probe).unwrap().reading;
        assert_eq!((&pin.label, pin.probe.reading), (&saved.label, value));
        assert!(value.value().is_some());
        let apart = ecad_field::geometry::sub(pin.probe.world, saved.probe.world);
        assert!(ecad_field::geometry::length(apart) < 1e-9);
    }
    let clip = again.clip.as_ref().unwrap();
    assert_eq!(clip.planes().count(), 2);
    assert!(clip.cuts(scene.meshes[1].id) && !clip.cuts(scene.meshes[0].id));
    for (a, b) in again.fields().iter().zip(view.fields()) {
        assert_eq!((a.scale(), a.visible), (b.scale(), b.visible));
    }
    assert_eq!(
        again.field_planes()[0].scale(),
        view.field_planes()[0].scale()
    );
    let (arrows, saved) = (&again.vectors()[0].0, &view.vectors()[0].0);
    assert_eq!((arrows.paint(), arrows.on_top), (saved.paint(), true));
    // A second time nothing changes, so no layer is made again.
    let layers = again.fields().to_vec();
    assert_eq!(read.apply(&mut again), []);
    let now = again.fields().iter().zip(&layers);
    assert!(now.into_iter().all(|(a, b)| Arc::ptr_eq(a, b)));
    // The camera is not fitted over.
    Harness::new().frame_only(|ui| {
        again.show(ui, &BTreeSet::new());
    });
    assert_eq!(again.camera, view.camera);
}

/// PV-FIELD-44.4: the text cannot hold the colours of a host, so the field keeps its scale.
#[test]
fn a_scale_in_the_colours_of_the_host_is_reported_and_kept() {
    let mut saved = ReviewState::of(&full(&scene(), false));
    let own = Palette::Custom(&[[0; 3], [255; 3]]);
    let scale = ColorScale::linear(0.0, 1.0).unwrap().with_palette(own);
    saved.layers[0].scale = Some(scale);
    let (state, unknown) = ReviewState::parse(&saved.to_string());
    assert_eq!(unknown, ["layer scale=linear,0.0,1.0,custom,1.0,off"]);
    assert_eq!(state.layers[0].scale, None);
}

#[test]
fn what_is_unknown_or_gone_is_reported_and_the_rest_is_restored() {
    let text = "field-view version=3\n\
                scene revision=7\n\
                camera target=0.0,0.0,0.0 yaw=10.0 pitch=20.0 distance=30.0 fov=35.0 \
                projection=parallel glow=on\n\
                holograms on=yes\n\
                layer id=other visible=off scale=rainbow,0,1\n\
                layer id=gone visible=on\n\
                plane id=slice at=0,0,3,0,0,1,1,0,0\n\
                pin label=far on=0.-.0 name=copper_top primitive=0 weights=1,0,0 world=9,9,9\n\
                pin label=none on=0.-.99 name=copper_top primitive=0 weights=1,0,0 world=0,0,0\n\
                clip plane=0,0,1,0,0,1,1,0,0 only=zero\n\
                frame index=2 phase=ten\n\
                seeds line=1,2,3\n\
                part instance=3 visible=off opacity=much without=1,x\n\
                around ghost=7";
    let (state, unknown) = ReviewState::parse(text);
    assert_eq!(
        unknown,
        [
            "camera glow=on",
            "holograms on=yes",
            "layer scale=rainbow,0,1",
            "clip plane=0,0,1,0,0,1,1,0,0 only=zero",
            "frame index=2 phase=ten",
            "seeds line=1,2,3",
            "part opacity=much",
            "part without=1,x",
            "around ghost=7",
        ]
    );
    assert_eq!((&state.clip, state.frame), (&None, None));
    let scene = scene();
    let mut view = full(&scene, false);
    let lost = state.apply(&mut view);
    assert_eq!(
        lost,
        [
            NotRestored::Layer("gone".into()),
            NotRestored::Plane("slice".into()),
            NotRestored::Pin("far".into(), "copper_top".into()),
            NotRestored::Pin("none".into(), "copper_top".into()),
        ]
    );
    assert_eq!(view.camera.yaw, 10.0);
    assert!(view.fields()[0].visible && !view.fields()[1].visible);

    // Pins and chosen bodies do not go over to other geometry.
    let mut saved = ReviewState::of(&full(&scene, true));
    saved.scene = Some(6);
    let lost = saved.apply(&mut view);
    let other = NotRestored::Scene { saved: 6, shown: 7 };
    assert_eq!(lost, [other, NotRestored::Clip]);
    assert!(view.clip.is_none());
    for text in [
        "",
        ";;;\n \n",
        "%",
        "layer id=%zz",
        "pin",
        "clip only=",
        "=",
        "scene =",
    ] {
        let (state, _) = ReviewState::parse(text);
        assert_eq!(state, ReviewState::default(), "{text}");
    }
}

#[test]
fn views_opened_and_closed_many_times_leave_nothing_behind() {
    let scene = scene();
    let holders = Arc::strong_count(&scene);
    let prefetch = Prefetch {
        ahead: 3,
        frames: 5,
        bytes: 4000,
    };
    let mut frames = sequence(24, prefetch);
    let mut window = Window::default();
    let mut made = Vec::new();
    for round in 0..200_usize {
        let mut view = Scene3dView::new(Arc::clone(&scene));
        frames.select(&phase(round * 7 % 24)).unwrap();
        for w in window.update(0.01, &mut frames).0 {
            let layer = frame_layer(&scene, w.frame);
            made.push(Arc::downgrade(&layer));
            frames.accept(w.ticket, layer, 1000);
        }
        let FrameState::Ready(layer) = frames.state() else {
            panic!("loaded at once");
        };
        view.set_fields(vec![Arc::clone(layer)]);
        // The window keeps the shapes of its last frame, and with them the scene, so each has its own.
        Harness::new().frame_only(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        assert!(frames.kept().0 <= 4 && frames.kept().1 <= 4000);
    }
    let alive = made.iter().filter(|w| w.strong_count() > 0).count();
    assert_eq!(alive, frames.kept().0, "of {} layers", made.len());
    assert!(made.len() > 100);
    assert_eq!(Arc::strong_count(&scene), holders);
}

/// Two boards with the same two fields on them, the second one turned by a quarter and moved.
struct Repeated {
    scene: Arc<Scene3dData>,
    place: Transform,
    /// The first and the second field in the frame of the board.
    grids: [Grid2; 2],
}

/// What the first field is less the second one.
fn less([x, y, _]: V3) -> f64 {
    let first = x + 3.0 * y;
    first - 10.0 * x
}

impl Repeated {
    fn new() -> Self {
        let one = scene();
        // A quarter turn about Z.
        let place = Transform::new([
            0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 30.0, 2.0, 1.0, 1.0,
        ])
        .unwrap();
        let mut both = (*one).clone();
        both.append(&one, &place, 1, 0).unwrap();
        let level = Plane::across([0.0, 0.0, 0.8], [0.0, 0.0, 1.0]).unwrap();
        let grid = |f: &dyn Fn(V3) -> Reading| {
            Grid2::over(&level, [-10.0, -5.0], [10.0, 5.0], [41, 21], f).unwrap()
        };
        let a = grid(&|p| {
            if p[0] > 7.4 {
                GAP
            } else {
                V((p[0] + 3.0 * p[1]) as f32)
            }
        });
        let b = grid(&|p| {
            if p[0] < -7.4 {
                GAP
            } else {
                V((10.0 * p[0]) as f32)
            }
        });
        Self {
            scene: Arc::new(both),
            place,
            grids: [a, b],
        }
    }

    /// A field on the boards named, its grid moved along X on each by so many millimetres.
    fn layer(&self, field: usize, on: &[(u32, f64)]) -> Arc<FieldLayer> {
        let info = info(["a", "b"][field], phase(0));
        let scale = ColorScale::linear(-1.0, 1.0).unwrap();
        let mut made = FieldLayer::new(&self.scene, info, scale);
        for (instance, by) in on {
            let mut to = Transform::IDENTITY.matrix().to_owned();
            to[12] = *by;
            let mut grid = self.grids[field].placed(&Transform::new(to).unwrap());
            if *instance == 1 {
                grid = grid.unwrap().placed(&self.place);
            }
            let grid = Arc::new(grid.unwrap());
            let meshes = self.scene.meshes.iter();
            for mesh in meshes.filter(|m| m.id.instance == *instance) {
                made.on_grid(&self.scene, mesh.id, &grid, 0.1).unwrap();
            }
        }
        Arc::new(made)
    }
}

#[test]
fn the_same_fields_on_two_boards_differ_at_the_place_of_each() {
    let boards = Repeated::new();
    let scene = &boards.scene;
    let both = [(0, 0.0), (1, 0.0)];
    let mut reversed = both;
    reversed.reverse();
    for order in [both, reversed] {
        let (a, b) = (boards.layer(0, &order), boards.layer(1, &order));
        let made = Difference::new(scene, &a, &b, STATED, 1e-9).unwrap();
        assert_eq!(made.apart(), 0);
        // Each board has the grid once, though it lies on two pieces of copper.
        let n = made.coverage();
        let gap = 6 * 21;
        let all = 41 * 21;
        assert_eq!(
            (n.both, n.only_a, n.only_b, n.neither),
            (2 * (all - 2 * gap), 2 * gap, 2 * gap, 0)
        );
        let mut view = Scene3dView::new(Arc::clone(scene));
        view.set_fields(vec![Arc::clone(made.layer())]);
        view.camera.preset(ViewPreset::Top);
        Harness::new().frame_only(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        for local in [
            [-6.0, 3.0, 0.8],
            [-1.0, -4.0, 0.8],
            [5.0, 2.0, 0.8],
            [9.0, 0.0, 0.8],
        ] {
            for (instance, world) in [(0, local), (1, boards.place.point(local))] {
                let at = view.project(world.map(|v| v as f32)).unwrap();
                let probe = view.probe_at(at).unwrap();
                assert_eq!(probe.mesh.unwrap().instance, instance);
                let got = made.read(scene, &probe).unwrap();
                assert_eq!(got.difference, probe.reading, "as drawn");
                if local[0] > 7.4 {
                    assert_eq!((got.a, got.difference), (GAP, GAP), "{instance} {local:?}");
                    assert!(got.b.value().is_some());
                    continue;
                }
                let there = got.difference.value();
                let near = there.is_some_and(|v| (f64::from(v) - less(local)).abs() < 1e-2);
                assert!(
                    near,
                    "board {instance} at {local:?}: {got:?}, not {}",
                    less(local)
                );
            }
        }
    }
}

#[test]
fn every_pair_of_grids_has_to_lie_in_the_same_place() {
    let boards = Repeated::new();
    let a = boards.layer(0, &[(0, 0.0), (1, 0.0)]);
    let differ = |first: f64, second: f64, tolerance: f64| {
        let b = boards.layer(1, &[(0, first), (1, second)]);
        Difference::new(&boards.scene, &a, &b, STATED, tolerance)
    };
    for (first, second) in [(0.0, 0.5), (0.5, 0.0)] {
        let refused = differ(first, second, 0.01).unwrap_err();
        let DifferenceError::Fields(CompareError::Placement { distance }) = refused else {
            panic!("{refused}");
        };
        assert!((distance - 0.5).abs() < 1e-9, "{distance}");
        assert!(differ(first, second, 0.6).is_ok(), "within the tolerance");
    }
}

#[test]
fn a_pair_reads_between_samples_as_its_own_grids_do() {
    let boards = Repeated::new();
    let a = boards.layer(0, &[(0, 0.0), (1, 0.0)]);
    let mut b = FieldLayer::new(
        &boards.scene,
        info("b", phase(0)),
        ColorScale::linear(-1.0, 1.0).unwrap(),
    );
    for mesh in &boards.scene.meshes {
        let grid = if mesh.id.instance == 0 {
            boards.grids[1].clone()
        } else {
            let cells = boards.grids[1].clone();
            let cells = cells.with_interpolation(Interpolation::Nearest);
            cells.placed(&boards.place).unwrap()
        };
        let reach = if mesh.id.instance == 0 { 0.1 } else { 0.05 };
        b.on_grid(&boards.scene, mesh.id, &Arc::new(grid), reach)
            .unwrap();
    }
    let made = Difference::new(&boards.scene, &a, &Arc::new(b), STATED, 1e-9).unwrap();
    let mut view = Scene3dView::new(Arc::clone(&boards.scene));
    view.set_fields(vec![Arc::clone(made.layer())]);
    view.camera.preset(ViewPreset::Top);
    Harness::new().frame_only(|ui| {
        view.show(ui, &BTreeSet::new());
    });
    let local = [2.1, 1.0, 0.8];
    let mut read = |world: V3| {
        let at = view.project(world.map(|v| v as f32)).unwrap();
        view.probe_at(at).unwrap().reading.value().unwrap()
    };
    let (mixed, nearest) = (read(local), read(boards.place.point(local)));
    assert!((f64::from(mixed) - less(local)).abs() < 1e-2, "{mixed}");
    // The sample at x = 2.
    let sample = less([2.0, 1.0, 0.8]);
    assert!((f64::from(nearest) - sample).abs() < 1e-4, "{nearest}");
}

#[test]
fn boards_whose_fields_nowhere_meet_have_no_difference() {
    let boards = Repeated::new();
    let grid = |right: bool| {
        let f = |p: V3| if (p[0] > 0.0) == right { V(1.0) } else { GAP };
        let level = Plane::across([0.0, 0.0, 0.8], [0.0, 0.0, 1.0]).unwrap();
        Grid2::over(&level, [-10.0, -5.0], [10.0, 5.0], [41, 21], f).unwrap()
    };
    let apart = Repeated {
        grids: [grid(false), grid(true)],
        ..boards
    };
    let on = [(0, 0.0), (1, 0.0)];
    let (a, b) = (apart.layer(0, &on), apart.layer(1, &on));
    let e = Difference::new(&apart.scene, &a, &b, STATED, 1e-9).unwrap_err();
    assert_eq!(e, DifferenceError::Fields(CompareError::NoOverlap));
    // What lies elsewhere is told first, on whichever board it is.
    let moved = apart.layer(1, &[(0, 0.0), (1, 0.5)]);
    let e = Difference::new(&apart.scene, &a, &moved, STATED, 1e-9).unwrap_err();
    let placement = matches!(e, DifferenceError::Fields(CompareError::Placement { .. }));
    assert!(placement, "{e}");
}

#[test]
fn a_sequence_that_fits_is_loaded_once_however_often_it_plays() {
    let mut frames = sequence::<usize>(24, Prefetch::default());
    frames.control(Playback::play);
    let mut window = Window::default();
    let mut asked = Vec::new();
    for _ in 0..200 {
        for wanted in window.update(0.05, &mut frames).0 {
            asked.push(wanted.frame.index);
            assert!(frames.accept(wanted.ticket, wanted.frame.index, 1000));
        }
    }
    asked.sort_unstable();
    assert_eq!(asked, (0..24).collect::<Vec<_>>());
}

/// `a cos + b sin` at every vertex, with a gap at one corner of the second piece, which so has no value.
fn swinging(scene: &Scene3dData, a: f64, b: f64) -> FieldLayer {
    let scale = ColorScale::linear(-100.0, 100.0).unwrap();
    let mut layer = FieldLayer::new(scene, info("swing", phase(0)), scale);
    for mesh in &scene.meshes {
        let values = mesh.positions().map(|[x, y, _]| {
            if x > 9.0 && y > 4.0 {
                Reading::None(Validity::Masked)
            } else {
                Reading::Value([(a * f64::from(x)) as f32, b as f32])
            }
        });
        let cycle = Cycle::number(&Samples::from_readings(values), TimeSign::Minus);
        layer.on_vertices(scene, mesh.id, cycle.at(0.0)).unwrap();
    }
    layer
}

/// What a probe reads at a place of the pieces.
fn read_at(scene: &Arc<Scene3dData>, layer: &Arc<FieldLayer>, [x, y]: [f32; 2]) -> Reading {
    let mut view = Scene3dView::new(Arc::clone(scene));
    view.set_fields(vec![Arc::clone(layer)]);
    view.camera.preset(ViewPreset::Top);
    Harness::new().frame_only(|ui| {
        view.show(ui, &BTreeSet::new());
    });
    let at = view.project([x, y, 0.8]).unwrap();
    view.surface_at(at).unwrap().reading
}

#[test]
fn a_layer_turned_to_a_phase_reads_as_one_made_for_it() {
    let scene = scene();
    let first = swinging(&scene, 2.0, 30.0);
    let scale = first.stats();
    for index in [0, 1, 6, 17] {
        let frame = phase(index);
        let (sin, cos) = frame.phase.unwrap().to_radians().sin_cos();
        let turned = Arc::new(first.turned(&frame).unwrap());
        assert_eq!(turned.info().frame, frame);
        assert_eq!(turned.stats(), scale, "one scale for the whole cycle");
        let want = 2.0 * -4.0 * cos + 30.0 * sin;
        let got = read_at(&scene, &turned, [-4.0, 1.0]).value().unwrap();
        assert!(
            (f64::from(got) - want).abs() < 1e-3,
            "{index}: {got} {want}"
        );
        assert_eq!(read_at(&scene, &turned, [4.0, 1.0]), GAP, "the gap stays");
    }
}

#[test]
fn only_what_swings_can_be_turned() {
    let scene = scene();
    let still = layer(&scene, info("still", phase(0)), |_| V(1.0));
    assert_eq!(still.turned(&phase(3)).err(), Some(FieldError::Phase));
    let timed = FrameId {
        time: Some(1.0),
        ..FrameId::default()
    };
    let swings = swinging(&scene, 1.0, 1.0);
    assert_eq!(swings.turned(&timed).err(), Some(FieldError::Phase));
}

#[test]
fn the_difference_of_two_waves_turns_with_them() {
    let scene = scene();
    let (a, b) = (swinging(&scene, 2.0, 30.0), swinging(&scene, -1.0, 10.0));
    let first = Difference::new(
        &scene,
        &Arc::new(a.clone()),
        &Arc::new(b.clone()),
        STATED,
        1e-9,
    );
    let first = first.unwrap();
    for index in [0, 5, 13] {
        let frame = phase(index);
        let turned = first.turned(&frame).unwrap();
        let [now_a, now_b] = [&a, &b].map(|l| Arc::new(l.turned(&frame).unwrap()));
        let made = Difference::new(&scene, &now_a, &now_b, STATED, 1e-9).unwrap();
        assert_eq!(turned.coverage(), made.coverage());
        assert_eq!(turned.layer().info().frame, frame);
        assert_eq!(turned.fields()[1].info().frame, frame);
        let read = |d: &Difference, x| read_at(&scene, d.layer(), [x, -1.0]).value().unwrap();
        for x in [-6.0, -2.5] {
            let (got, want) = (read(&turned, x), read(&made, x));
            assert!((got - want).abs() < 1e-4, "{index} at {x}: {got} {want}");
        }
    }
}

/// PV-FIELD-43.9: two frequencies at one phase, turned together.
#[test]
fn a_turned_difference_names_the_frame_of_each_field() {
    let scene = scene();
    let of = |index: usize, frequency: f64, phase: f64| FrameId {
        index,
        frequency: Some(frequency),
        phase: Some(phase),
        ..FrameId::default()
    };
    let [a, b] = [of(0, 1e9, 0.0), of(1, 2e9, 0.0)].map(|frame| {
        let layer = swinging(&scene, 1.0, 2.0);
        Arc::new(layer.turned(&frame).unwrap())
    });
    let stated = Stated {
        frames: FrameMatch::ANY,
        ..STATED
    };
    let first = Difference::new(&scene, &a, &b, stated, 0.0).unwrap();
    let before = "SWING (#0, 1 GHz, 0°) − SWING (#1, 2 GHz, 0°)";
    assert_eq!(first.layer().info().name, before);
    let turned = first.turned(&of(0, 1e9, 90.0)).unwrap();
    let after = "SWING (#0, 1 GHz, 90°) − SWING (#1, 2 GHz, 90°)";
    assert_eq!(turned.layer().info().name, after);
    let frames = turned.fields().each_ref().map(|l| l.info().frame);
    assert_eq!(frames, [of(0, 1e9, 90.0), of(1, 2e9, 90.0)]);
    assert_eq!(turned.layer().info().frame, frames[0]);
}

/// PV-FIELD-43.10: results on a surface of their own, on a board that is moved and put back.
#[test]
fn a_difference_hides_and_comes_back_with_its_fields() {
    let one = scene();
    let mut both = (*one).clone();
    let at = |x: f64| Pose::at([x, 0.0, 0.0]);
    both.append(&one, &at(30.0).transform().unwrap(), 1, 0)
        .unwrap();
    let there = both.instance_pose(1).unwrap();
    let on = both.meshes.iter().find(|m| m.id.instance == 1).unwrap().id;
    let own = |scene: &Scene3dData, value: f32| {
        let scale = ColorScale::linear(0.0, 1.0).unwrap();
        let mut layer = FieldLayer::new(scene, info("f", phase(0)), scale);
        let surface = ResultSurface {
            name: "own",
            positions: &[[24.0, -4.0, 3.0], [32.0, -4.0, 3.0], [24.0, 4.0, 3.0]],
            indices: &[0, 1, 2],
            transform: Transform::IDENTITY,
            on: Some(on),
        };
        let samples = SurfaceSamples::Triangles(Samples::new(vec![value]));
        layer.on_surface(scene, &surface, samples).unwrap();
        Arc::new(layer)
    };
    let (a, b) = (own(&both, 5.0), own(&both, 2.0));
    let mut away = both.clone();
    away.set_instance_pose(1, at(80.0)).unwrap();
    let made = Difference::new(&away, &a, &b, STATED, 0.0).unwrap();
    let read = |scene: &Scene3dData, layer: &Arc<FieldLayer>| {
        let mut view = Scene3dView::new(Arc::new(scene.clone()));
        view.set_fields(vec![Arc::clone(layer)]);
        view.camera.preset(ViewPreset::Top);
        Harness::new().frame_only(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        let at = view.project([25.0, -2.0, 3.0]).unwrap();
        view.surface_at(at).and_then(|p| p.reading.value())
    };
    assert_eq!((read(&away, &a), read(&away, made.layer())), (None, None));
    let mut back = away.clone();
    back.set_instance_pose(1, there).unwrap();
    assert_eq!(read(&back, made.layer()), Some(3.0));

    // Results for two places of the board are never shown together.
    let late = own(&away, 2.0);
    let e = Difference::new(&away, &a, &late, STATED, 0.0).unwrap_err();
    assert_eq!(e, DifferenceError::Revision);
    // Values on the meshes go along with them.
    let [x, y] = [(&both, 9.0), (&away, 4.0)]
        .map(|(scene, v)| Arc::new(layer(scene, info("f", phase(0)), |_| V(v))));
    assert!(Difference::new(&away, &x, &y, STATED, 0.0).is_ok());
}

/// PV-FIELD-40.11
#[test]
fn loading_is_said_after_a_wait_of_its_own() {
    let mut frames = sequence::<u8>(8, Prefetch::default());
    let mut window = Window::default();
    let mut said = |after: f64, frames: &mut FrameSequence<u8>| {
        let mut asked = Vec::new();
        window.frame(after, |ui| {
            asked.extend(frames.update(ui.ctx()));
            let corner = egui::Align2::RIGHT_TOP;
            frames.paint_loading(ui, ui.max_rect(), corner, egui::Color32::WHITE);
        });
        (window.texts().pop(), asked)
    };
    let (text, asked) = said(0.0, &mut frames);
    assert_eq!(text, None);
    frames.fail(asked[0].ticket);
    assert_eq!(said(1.0, &mut frames).0.as_deref(), Some("Not available"));
    frames.select(&phase(1)).unwrap();
    assert_eq!(said(0.0, &mut frames).0, None, "it has only begun");
    assert_eq!(said(0.5, &mut frames).0.as_deref(), Some("Loading"));
}

/// PV-FIELD-44.10
#[test]
fn a_host_makes_a_saved_view_from_a_form_of_its_own() {
    let scene = scene();
    let of = ReviewState::of(&full(&scene, true));
    // As a host does that writes the parts one by one and reads them again. A new part of an entry shows here.
    let mut made = ReviewState::default();
    (made.scene, made.view, made.around) = (of.scene, of.view.clone(), of.around);
    let SavedClip { planes, only } = of.clip.clone().unwrap();
    made.clip = Some(SavedClip { planes, only });
    for SavedLayer { id, visible, scale } in of.layers.clone() {
        made.layers.push(SavedLayer { id, visible, scale });
    }
    for SavedPlane { id, plane, scale } in of.planes.clone() {
        made.planes.push(SavedPlane { id, plane, scale });
    }
    for saved in of.vectors.clone() {
        let SavedVectors {
            id,
            visible,
            on_top,
            scale,
        } = saved;
        made.vectors.push(SavedVectors {
            id,
            visible,
            on_top,
            scale,
        });
    }
    for saved in of.pins.clone() {
        let SavedPin {
            label,
            mesh,
            name,
            primitive,
            weights,
            world,
        } = saved;
        made.pins.push(SavedPin {
            label,
            mesh,
            name,
            primitive,
            weights,
            world,
        });
    }
    assert_eq!(made, of);
    let mut view = full(&scene, false);
    assert_eq!(made.apply(&mut view), []);
    assert_eq!(ReviewState::of(&view).clip, of.clip);
}

/// PV-FIELD-44.1: before its first picture a view has no camera to keep.
#[test]
fn a_view_saved_before_it_was_shown_is_fitted_when_it_comes_back() {
    let scene = scene();
    let shown = |view: &mut Scene3dView| {
        Harness::new().frame_only(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        view.camera
    };
    let fitted = shown(&mut Scene3dView::new(Arc::clone(&scene)));
    let state = ReviewState::of(&Scene3dView::new(Arc::clone(&scene)));
    assert!(!state.to_string().contains("camera"), "{state}");
    let mut again = Scene3dView::new(Arc::clone(&scene));
    assert_eq!(state.apply(&mut again), []);
    assert_eq!(shown(&mut again), fitted);
    // A view that has a camera keeps it.
    again.camera.yaw = 77.0;
    state.apply(&mut again);
    assert_eq!(shown(&mut again).yaw, 77.0);
}

/// PV-FIELD-41.8
#[test]
fn a_field_that_swings_is_loaded_once_and_made_once_for_each_moment() {
    let mut frames = sequence::<FrameId>(24, Prefetch::default());
    let made = Arc::new(AtomicUsize::new(0));
    let make = |made: &Arc<AtomicUsize>| {
        let made = Arc::clone(made);
        move |frame: &FrameId| {
            made.fetch_add(1, Ordering::Relaxed);
            Some(*frame)
        }
    };
    let mut window = Window::default();
    let (asked, _) = window.update(0.0, &mut frames);
    assert!(!frames.accept_cycle(asked[0].ticket, |_| None), "it stands");
    assert!(frames.is_open(asked[0].ticket));
    assert!(frames.accept_cycle(asked[0].ticket, make(&made)));
    assert!(asked.iter().all(|w| !frames.is_open(w.ticket)));
    assert!(!frames.accept(asked[1].ticket, phase(9), 1), "it is void");
    assert_eq!(made.load(Ordering::Relaxed), 1);

    frames.control(Playback::play);
    let mut seen = BTreeSet::new();
    for _ in 0..200 {
        let (more, delay) = window.update(0.017, &mut frames);
        assert_eq!((more, delay), (Vec::new(), Duration::ZERO));
        let moment = frames.moment();
        for _ in 0..3 {
            assert_eq!(frames.state(), FrameState::Ready(&moment));
        }
        seen.insert(moment.exact());
    }
    // The first picture is that of the frame that was loaded.
    assert_eq!((made.load(Ordering::Relaxed), seen.len()), (200, 200));
    frames.control(Playback::pause);
    let moment = frames.moment();
    for _ in 0..50 {
        window.update(0.1, &mut frames);
        assert_eq!(frames.state(), FrameState::Ready(&moment));
    }
    assert_eq!(made.load(Ordering::Relaxed), 200, "none while it is paused");
    frames.select(&phase(5)).unwrap();
    assert_eq!(frames.state(), FrameState::Ready(&phase(5)));
    assert!(!frames.is_waiting());

    // Another field may not swing.
    frames.invalidate();
    assert_eq!(frames.state(), FrameState::Loading);
    assert!(!frames.playback().smooth);
    assert_eq!(indices(&window.update(0.1, &mut frames).0), [5, 6, 7, 8, 9]);

    // A cycle has one frequency.
    let of = |index: usize| FrameId {
        frequency: Some(1e9 * (index + 1) as f64),
        ..phase(index)
    };
    let several = [of(0), of(1)];
    let mut frames = FrameSequence::new(several, 10.0, Prefetch::default()).unwrap();
    let (asked, _) = window.update(0.1, &mut frames);
    assert!(!frames.accept_cycle(asked[0].ticket, make(&made)));

    let mut alone = FrameSequence::of_cycle([phase(0), phase(1)], 10.0, make(&made)).unwrap();
    assert_eq!(window.update(0.1, &mut alone).0, []);
    assert_eq!(alone.state(), FrameState::Ready(&phase(0)));
}

/// PV-FIELD-40.5: the room for the name is that of the longest one, wherever that is in the list.
#[test]
fn the_name_of_a_frame_has_room_for_the_longest_of_many() {
    let mut frames: Vec<_> = (0..5000).map(phase).collect();
    frames[2501].time = Some(1.234_56e-9);
    let longest = frames[2501].label().chars().count();
    let mut playback = Playback::new(frames.len(), 10.0).unwrap();
    let mut window = Window::default();
    let mut width = |playback: &mut Playback, frames: &[FrameId]| {
        window.frame(0.1, |ui| {
            frame_controls(ui, playback, frames);
        });
        let texts = window.texts();
        let name = texts.iter().find(|t| t.starts_with('#')).unwrap();
        name.chars().count()
    };
    for frame in [0, 2501, 4999, 4999] {
        playback.select(frame).unwrap();
        assert_eq!(width(&mut playback, &frames), longest);
    }
    // Another list in the same place.
    frames[2501].time = None;
    let shorter = width(&mut playback, &frames);
    assert_eq!(shorter, frames[4999].label().chars().count());
}

/// Presses in the middle of a text of the last picture.
fn press_text(h: &mut Harness, text: &str, nth: usize, mut show: impl FnMut(&mut egui::Ui)) {
    let shapes = h.shapes(&mut show);
    let found = shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect().center()),
        _ => None,
    });
    let at = found.collect::<Vec<_>>()[nth];
    h.click(at.x, at.y);
    for _ in 0..3 {
        h.frame_only(&mut show);
    }
}

/// PV-FIELD-40.14
#[test]
fn two_rows_of_controls_have_lists_of_their_own() {
    let frames: Vec<_> = (0..5).map(phase).collect();
    let mut rows = [
        Playback::new(5, 10.0).unwrap(),
        Playback::new(5, 10.0).unwrap(),
    ];
    let mut h = Harness::new();
    let mut show = |ui: &mut egui::Ui| {
        for row in &mut rows {
            frame_controls(ui, row, &frames);
        }
    };
    h.frame_only(&mut show);
    press_text(&mut h, "Repeat", 1, &mut show);
    let open = fixture::written(&h.shapes(&mut show));
    let entries = open.iter().filter(|t| *t == "Back and forth").count();
    assert_eq!(entries, 1, "one list is open: {open:?}");
    press_text(&mut h, "Back and forth", 0, &mut show);
    assert_eq!(rows.map(|r| r.mode), [LoopMode::Repeat, LoopMode::Bounce]);
}

/// PV-FIELD-40.15
#[test]
fn the_controls_speak_the_language_of_the_host() {
    let mut h = Harness::new();
    ecad_egui::translate(&h.ctx, |word| fixture::bracketed(word));
    let mut frames = sequence::<u8>(3, Prefetch::default());
    let asked = frames.update(&h.ctx);
    let mut show = |ui: &mut egui::Ui| {
        frames.controls(ui);
        let corner = egui::Align2::RIGHT_BOTTOM;
        frames.paint_loading(ui, ui.max_rect(), corner, egui::Color32::WHITE);
    };
    h.frame_only(&mut show);
    press_text(&mut h, "<Repeat>", 0, &mut show);
    let texts = fixture::written(&h.shapes(&mut show));
    assert!(texts.iter().any(|t| t == "<Once>"), "{texts:?}");
    assert_eq!(fixture::untranslated(&texts, &[]), [""; 0]);
    for request in asked {
        frames.fail(request.ticket);
    }
    let texts = h.shapes(|ui| {
        let corner = egui::Align2::RIGHT_BOTTOM;
        frames.paint_loading(ui, ui.max_rect(), corner, egui::Color32::WHITE);
    });
    assert_eq!(fixture::written(&texts), ["<Not available>"]);
}

/// PV-FIELD-41.9
#[test]
fn a_sequence_plays_on_a_clock_without_a_window() {
    let mut frames = sequence::<usize>(4, Prefetch::default());
    let (wanted, due) = frames.advance(100.0);
    assert_eq!((indices(&wanted), due), (vec![0, 1, 2, 3], None), "paused");
    for w in wanted {
        assert!(frames.accept(w.ticket, w.frame.index, 1));
    }
    frames.control(Playback::play);
    let (_, due) = frames.advance(100.0);
    let step = due.unwrap();
    let mut seen = Vec::new();
    let mut now = 100.0;
    for _ in 0..5 {
        seen.push(frames.current().index);
        now += step.as_secs_f64() * 1.001;
        let (more, due) = frames.advance(now);
        assert!(more.is_empty() && due.is_some_and(|due| due <= step));
    }
    assert_eq!(seen, [0, 1, 2, 3, 0]);
}

/// PV-FIELD-44.11
#[cfg(feature = "serde")]
#[test]
fn a_saved_view_comes_back_from_json() {
    let mut state = ReviewState::default();
    state.scene = Some(7);
    state.frame = Some(phase(3));
    state.around = Surroundings::Ghost(0.15);
    let plane = Plane::across([0.0, 0.0, 1.4], [0.0, 0.0, 1.0]).unwrap();
    let scale = ColorScale::log(0.1, 100.0).unwrap().with_unit("V/m");
    let mesh = scene().meshes[1].id;
    state.clip = Some(SavedClip {
        planes: vec![plane],
        only: Some(vec![mesh]),
    });
    state.layers = vec![SavedLayer {
        id: "e field".into(),
        visible: true,
        scale: Some(scale.clone()),
    }];
    state.planes = vec![SavedPlane {
        id: "e field".into(),
        plane,
        scale: None,
    }];
    state.vectors = vec![SavedVectors {
        id: "current".into(),
        visible: false,
        on_top: true,
        scale: Some(scale),
    }];
    state.pins = vec![SavedPin {
        label: "U1.9".into(),
        mesh: Some(mesh),
        name: "copper_top".into(),
        primitive: 12,
        weights: [0.2, 0.3, 0.5],
        world: [7.8, -0.75, 0.8],
    }];
    state.seeds = vec![
        Seeds::Points(vec![[0.1, 0.2, 0.3]]),
        Seeds::Plane {
            plane,
            from: [-1.0, -2.0],
            to: [3.0, 4.0],
            count: [5, 6],
        },
    ];
    let text = serde_json::to_string(&state).unwrap();
    let back: ReviewState = serde_json::from_str(&text).unwrap();
    assert_eq!(back, state);
    let empty: ReviewState = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, ReviewState::default());

    let mut json: serde_json::Value = serde_json::from_str(&text).unwrap();
    let range = &mut json["layers"][0]["scale"]["range"];
    assert!(range.is_array(), "{text}");
    *range = serde_json::json!([100.0, 0.1]);
    let refused = serde_json::from_value::<ReviewState>(json);
    assert!(refused.is_err(), "a scale that runs backwards");
}
