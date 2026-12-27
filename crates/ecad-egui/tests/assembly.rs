//! Assembly editing (`specs/ASSEMBLY.md`): selecting, dragging, typing and aligning the instances of a
//! scene, with the pointer and by calls.

mod fixture;

#[path = "assembly/aligning.rs"]
mod aligning;
#[path = "assembly/finding.rs"]
mod finding;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::assembly::{
    AlignPicks, AlignState, AlignStep, Alignment, AssemblyError, AssemblyEvent, Axis, Certainty,
    Feature, FeatureFilter, FeatureId, FeatureKind, Handle, LengthStep, LengthUnit, Pose, Relation,
    Shape, Snap, SuppliedFeature,
};
use ecad_egui::scene3d::{Scene3dData, Scene3dEvents, Scene3dView, Surface, ViewPreset};
use ecad_egui::{MeshId, Projection};
use ecad_field::Transform;
use ecad_field::geometry::{V3, length, sub};
use ecad_model::Board;
use ecad_model::board::{Component, Drill, Hole, Pad, Track};
use ecad_model::geometry::{Contour, Point, Size, mm};
use ecad_model::layer::{Layer, LayerSpan};
use egui::{Event, Key, Modifiers, Pos2, Vec2, vec2};
use fixture::{Harness, p};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::{Mesh, circle};
use pcb_scene3d::{Material, Scene, SceneOptions, build_scene};

/// The four instances of [`assembly`].
const LEFT: u32 = 1;
const RIGHT: u32 = 2;
const TRAY: u32 = 3;
const POST: u32 = 4;
/// Where the holes of a board are from its middle.
const HOLE: [f64; 2] = [15.0, 10.0];
/// How well positions are kept: in single precision, less than 100 mm away.
const NEAR: f64 = 2e-5;

/// A board of 40 by 30 by 1.6 mm with four mounting holes and a part in the middle.
fn board() -> Scene3dData {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(p(100.0, 50.0), p(140.0, 80.0))],
        ..Board::default()
    };
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        b.holes.push(Hole {
            position: p(120.0 + x * HOLE[0], 65.0 + y * HOLE[1]),
            drill: Drill {
                diameter: mm(3.2),
                slot_length: None,
                slot_rotation: 0.0,
                offset: Point::default(),
                plated: false,
            },
            span: None,
            protection: ecad_model::board::ViaProtection::default(),
            component: None,
            id: None,
        });
    }
    b.components.push(Component {
        designator: "U1".into(),
        position: p(120.0, 65.0),
        ..Component::default()
    });
    // Under the solder mask, which is as high as the board is thick over copper only.
    for layer in [Layer::TOP_COPPER, Layer::BOTTOM_COPPER] {
        b.tracks.push(Track {
            layer,
            width: mm(1.0),
            shape: ecad_model::geometry::Shape::Line {
                start: p(105.0, 60.0),
                end: p(135.0, 60.0),
            },
            net: None,
            component: None,
            id: None,
        });
    }
    for x in [-3.0, 3.0] {
        b.pads.push(Pad {
            component: Some(0),
            position: p(120.0 + x, 65.0),
            size: Size::new(mm(2.0), mm(5.0)),
            copper: Some(LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::TOP_COPPER,
            }),
            ..Pad::default()
        });
    }
    let built = build_scene(&b, &SceneOptions::default());
    Scene3dData::from_scene(&built, &b, &mut NoModels)
}

/// Bodies that are no board.
fn solid(meshes: Vec<Mesh>) -> Scene3dData {
    let scene = Scene {
        materials: vec![Material::from_srgb_f32(
            "metal",
            [0.7, 0.7, 0.75, 1.0],
            0.9,
            0.3,
        )],
        meshes,
        ..Scene::default()
    };
    Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels)
}

fn rectangle(x: f64, y: f64) -> Vec<[f64; 2]> {
    vec![[-x, -y], [x, -y], [x, y], [-x, y]]
}

/// An open box, 60 by 50 by 12 mm outside, with a floor of 2 mm. Its frame lies on the floor.
fn tray() -> Scene3dData {
    let mut mesh = Mesh::new("tray", 0);
    let (outer, inner) = (rectangle(30.0, 25.0), rectangle(28.0, 23.0));
    mesh.wall(&outer, -2.0, 10.0, true);
    mesh.wall(&inner, 0.0, 10.0, false);
    mesh.flat(&[outer.clone(), inner.clone()], 10.0, true);
    mesh.flat(&[inner], 0.0, true);
    mesh.flat(&[outer], -2.0, false);
    solid(vec![mesh])
}

/// A post of 6 mm across and 8 mm high, with a hole of 3.2 mm through it.
fn post() -> Scene3dData {
    let mut mesh = Mesh::new("post", 0);
    let ring = |r| circle([0.0, 0.0], r, 48);
    mesh.prism(&[ring(3.0), ring(1.6)], 0.0, 8.0);
    solid(vec![mesh])
}

fn place(position: V3) -> Transform {
    Pose::at(position).transform().unwrap()
}

/// Two copies of one board, a tray and a post, all in the coordinates of an empty scene.
fn assembly() -> Scene3dData {
    let mut scene = Scene3dData::default();
    let one = board();
    let parts = [
        (&one, [-30.0, 30.0, 0.0], LEFT, 0),
        (&one, [30.0, 30.0, 0.0], RIGHT, 1),
        (&tray(), [0.0, -30.0, 0.0], TRAY, 2),
        (&post(), [50.0, -30.0, 0.0], POST, 2),
    ];
    for (part, at, instance, first) in parts {
        scene.append(part, &place(at), instance, first).unwrap();
    }
    scene
}

struct Shown {
    harness: Harness,
    view: Scene3dView,
}

impl Shown {
    fn new(scene: Scene3dData) -> Self {
        let mut shown = Self {
            harness: Harness::new(),
            view: Scene3dView::new(Arc::new(scene)),
        };
        ecad_egui::run_unpainted(&shown.harness.ctx);
        shown.frame();
        shown
    }

    /// With assembly editing on.
    fn editing(projection: Projection) -> Self {
        let mut shown = Self::new(assembly());
        shown.view.set_assembly_editing(true);
        shown.view.camera.projection = projection;
        shown.frame();
        shown
    }

    fn frame(&mut self) -> Scene3dEvents {
        let mut events = Scene3dEvents::default();
        let view = &mut self.view;
        self.harness
            .frame_only(|ui| events = view.show(ui, &BTreeSet::new()));
        events
    }

    fn seen(&self, p: V3) -> Pos2 {
        self.view.project(p.map(|v| v as f32)).unwrap()
    }

    fn move_to(&mut self, at: Pos2) -> Scene3dEvents {
        self.harness.hover(at.x, at.y);
        self.frame()
    }

    fn press(&mut self, at: Pos2) -> Scene3dEvents {
        self.move_to(at);
        self.harness.primary(at.x, at.y, true);
        self.frame()
    }

    fn release(&mut self, at: Pos2) -> Scene3dEvents {
        self.harness.primary(at.x, at.y, false);
        self.frame()
    }

    fn click(&mut self, at: Pos2) -> Scene3dEvents {
        self.press(at);
        let events = self.release(at);
        self.frame();
        events
    }

    fn key(&mut self, key: Key) -> Scene3dEvents {
        for pressed in [true, false] {
            self.harness.event(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        self.frame()
    }

    fn pose(&self, instance: u32) -> Pose {
        self.view.data().instance_pose(instance).unwrap()
    }

    fn select(&mut self, instance: u32) {
        self.view.select_instance(Some(instance)).unwrap();
        self.frame();
    }

    fn handle(&self, handle: Handle) -> Pos2 {
        let at = self.view.handle_position(handle);
        at.unwrap_or_else(|| panic!("no {} handle", handle.label()))
    }

    /// The direction on the screen of the axis of an arrow, and points for each millimetre.
    fn way(&self, axis: Axis) -> Vec2 {
        let instance = self.view.selected_instance().unwrap();
        let pivot = self.view.pivot(instance).unwrap();
        let mut to = pivot;
        to[axis.index()] += 1.0;
        self.seen(to) - self.seen(pivot)
    }

    /// The only feature of an instance that fits.
    fn feature(&mut self, instance: u32, fits: impl Fn(&Feature) -> bool) -> Feature {
        let all = self.view.features(instance).unwrap();
        let found: Vec<_> = all.into_iter().filter(fits).collect();
        assert_eq!(found.len(), 1, "{found:?}");
        found[0]
    }

    /// The flat face of an instance that faces along Z at a height.
    fn level(&mut self, instance: u32, z: f64, up: f64) -> Feature {
        self.feature(instance, |f| {
            matches!(f.shape, Shape::Plane { point, normal }
                if (point[2] - z).abs() < 1e-4 && (normal[2] - up).abs() < 1e-6)
        })
    }

    /// The rim around a place of an instance.
    fn rim(&mut self, instance: u32, at: V3, r: f64) -> Feature {
        self.feature(instance, |f| {
            matches!(f.shape, Shape::Circle { center, radius, .. }
                if length(sub(center, at)) < 1e-3 && (radius - r).abs() < 0.02)
        })
    }
}

fn center(feature: &Feature) -> V3 {
    match feature.shape {
        Shape::Circle { center, .. } => center,
        Shape::Plane { point, .. } | Shape::Cylinder { point, .. } => point,
        Shape::Line { from, .. } => from,
        Shape::Freeform | Shape::Ambiguous | _ => panic!("{feature:?} has no place"),
    }
}

fn close(a: V3, b: V3, within: f64) {
    assert!(length(sub(a, b)) <= within, "{a:?} is not {b:?}");
}

/// What was picked, by name.
fn picked(state: &AlignState) -> [Option<FeatureId>; 2] {
    [state.moving().map(|m| m.source), state.target()].map(|f| f.map(|f| f.id))
}

/// Where the moving instance goes, once that is known.
fn goes(state: &AlignState) -> Option<Pose> {
    match state.picks {
        AlignPicks::Both { result, .. } => result.ok(),
        AlignPicks::None | AlignPicks::Source(_) | _ => None,
    }
}

fn began(events: &[AssemblyEvent]) -> usize {
    let is = |e: &&AssemblyEvent| matches!(e, AssemblyEvent::Began { .. });
    events.iter().filter(is).count()
}

fn commits(events: &[AssemblyEvent]) -> Vec<(u32, Pose, Pose)> {
    let of = |e: &AssemblyEvent| match *e {
        AssemblyEvent::Committed { instance, from, to } => Some((instance, from, to)),
        _ => None,
    };
    events.iter().filter_map(of).collect()
}

const BOTH: [Projection; 2] = [Projection::Perspective, Projection::Parallel];

/// PV-ASM-3.1
#[test]
fn a_click_on_a_part_a_face_or_a_rim_selects_the_instance() {
    for projection in BOTH {
        let mut shown = Shown::editing(projection);
        let [x, y] = HOLE;
        let rim = [30.0 - x + 1.6, 30.0 + y, 0.8];
        let places = [
            ([-30.0, 30.0, 0.8], LEFT),
            ([30.0, 30.0, 0.8], RIGHT),
            ([18.0, 28.0, 0.8], RIGHT),
            (rim, RIGHT),
            ([5.0, -30.0, 0.0], TRAY),
            ([52.3, -30.0, 8.0], POST),
            // Down the bore of the post there is nothing to hit, but its rim is near.
            ([51.5, -30.0, 8.0], POST),
        ];
        for (at, instance) in places {
            shown.view.select_instance(None).unwrap();
            let events = shown.click(shown.seen(at));
            let selected = AssemblyEvent::Selected(Some(instance));
            assert_eq!(events.assembly, [selected], "{at:?} {projection:?}");
            assert_eq!(shown.view.selected_instance(), Some(instance));
        }
        let beside = shown.click(Pos2::new(6.0, 6.0));
        assert_eq!(beside.assembly, [AssemblyEvent::Selected(None)]);
    }
}

/// PV-ASM-3.2
#[test]
fn the_host_selects_without_being_told_so() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.view.select_instance(Some(RIGHT)).unwrap();
    assert_eq!(shown.frame().assembly, []);
    assert_eq!(shown.view.selected_instance(), Some(RIGHT));
    let unknown = shown.view.select_instance(Some(9));
    assert_eq!(unknown, Err(AssemblyError::UnknownInstance));
    assert_eq!(shown.view.selected_instance(), Some(RIGHT));
}

/// PV-ASM-3.3, PV-ASM-3.5, PV-ASM-3.7
#[test]
fn each_arrow_moves_along_its_axis_and_commits_once() {
    for projection in BOTH {
        for axis in Axis::ALL {
            let mut shown = Shown::editing(projection);
            shown.view.assembly.snap = Snap {
                length: LengthStep::Off,
                angle: None,
            };
            shown.select(LEFT);
            let camera = shown.view.camera;
            let before = shown.pose(LEFT);
            let others = [RIGHT, TRAY, POST].map(|i| shown.pose(i));
            let from = shown.handle(Handle::Move(axis));
            let way = shown.way(axis).normalized();
            let mut events = shown.press(from).assembly;
            let mut last = from;
            for step in 1..=5_u8 {
                last = from + way * f32::from(step) * 8.0;
                events.extend(shown.move_to(last).assembly);
                let state = shown.view.drag_state().unwrap();
                assert_eq!(state.handle, Handle::Move(axis));
                assert!(state.travel > 0.0, "{axis:?} {projection:?}");
            }
            events.extend(shown.release(last).assembly);
            let to = shown.pose(LEFT);
            assert_eq!(began(&events), 1);
            assert_eq!(commits(&events), [(LEFT, before, to)]);
            for k in 0..3 {
                let by = to.position[k] - before.position[k];
                assert_eq!(by > 0.5, k == axis.index(), "{by} {axis:?} {projection:?}");
                assert_eq!(by == 0.0, k != axis.index());
            }
            assert_eq!(to.rotation, before.rotation);
            // The arrow is still under the pointer.
            let tip = shown.handle(Handle::Move(axis));
            assert!(tip.distance(last) < 3.0, "{tip:?} {last:?} {projection:?}");
            assert_eq!([RIGHT, TRAY, POST].map(|i| shown.pose(i)), others);
            assert_eq!(shown.view.camera, camera, "the camera moved");
            assert_eq!(shown.view.selected_instance(), Some(LEFT));
        }
    }
}

/// PV-ASM-3.3, PV-ASM-3.4, PV-ASM-3.5
#[test]
fn each_arc_turns_about_its_axis_through_the_pivot() {
    for projection in BOTH {
        for axis in Axis::ALL {
            let mut shown = Shown::editing(projection);
            shown.view.set_pivot(RIGHT, [15.0, 10.0, 0.8]).unwrap();
            shown.select(RIGHT);
            let pivot = shown.view.pivot(RIGHT).unwrap();
            assert_eq!(pivot, [45.0, 40.0, 0.8]);
            let camera = shown.view.camera;
            let from = shown.handle(Handle::Turn(axis));
            let mut events = shown.press(from).assembly;
            // Around the pivot on the screen, whichever way that turns.
            let middle = shown.seen(pivot);
            let mut last = from;
            for step in 1..=6_u8 {
                let turn = egui::emath::Rot2::from_angle(f32::from(step) * 0.08);
                last = middle + turn * (from - middle);
                events.extend(shown.move_to(last).assembly);
            }
            let travel = shown.view.drag_state().unwrap().travel;
            assert!(travel.abs() >= 5.0, "{travel} {axis:?} {projection:?}");
            assert_eq!(travel % 5.0, 0.0);
            events.extend(shown.release(last).assembly);
            let to = shown.pose(RIGHT);
            assert_eq!(commits(&events).len(), 1);
            let mut turned = [0.0; 3];
            turned[axis.index()] = travel;
            close(to.rotation, turned, 1e-9);
            close(shown.view.pivot(RIGHT).unwrap(), pivot, 1e-9);
            assert_eq!(shown.view.camera, camera);
        }
    }
}

/// PV-ASM-2.2, PV-ASM-2.3, PV-ASM-2.5
#[test]
fn units_show_the_same_place_and_a_step_counts_from_the_start() {
    for (unit, shown_as, after, mm) in [
        (LengthUnit::Mm, "12.7 mm", "13.7 mm", 13.7),
        (LengthUnit::Inch, "0.5 in", "0.6 in", 15.24),
        (LengthUnit::Mil, "500 mil", "600 mil", 15.24),
    ] {
        let mut shown = Shown::editing(Projection::Parallel);
        let typed = Pose::at([12.7, 31.234_567, 0.0]);
        shown.view.set_instance_pose(LEFT, typed).unwrap();
        shown.select(LEFT);
        shown.view.unit = unit;
        assert_eq!(shown.frame().assembly, []);
        assert_eq!(shown.pose(LEFT), typed, "a unit moves nothing");
        assert_eq!(unit.text(shown.pose(LEFT).position[0]), shown_as);

        let from = shown.handle(Handle::Move(Axis::X));
        let one = shown.way(Axis::X) * unit.drag_step() as f32;
        shown.press(from);
        // There and back several times, so that rounding could add up.
        for part in [0.4, 1.2, 0.1, 3.1, -2.2, 0.9] {
            shown.move_to(from + one * part);
        }
        assert_eq!(shown.view.drag_state().unwrap().travel, unit.drag_step());
        shown.release(from + one * 0.9);
        let pose = shown.pose(LEFT);
        assert!((pose.position[0] - mm).abs() < 1e-12, "{pose:?}");
        assert_eq!(unit.text(pose.position[0]), after);
        assert_eq!(pose.position[1], typed.position[1]);
    }
}

/// PV-ASM-3.6
#[test]
fn escape_puts_everything_back_and_the_rest_of_the_drag_does_nothing() {
    for handle in Handle::ALL {
        let mut shown = Shown::editing(Projection::Perspective);
        let odd = Pose {
            position: [-31.017, 30.33, 1.0 / 3.0],
            rotation: [11.0, 7.0, 201.0],
        };
        shown.view.set_instance_pose(LEFT, odd).unwrap();
        shown.select(LEFT);
        let camera = shown.view.camera;
        let state = |view: &Scene3dView| {
            let data = view.data();
            let meshes: Vec<_> = (data.meshes.iter())
                .map(|m| (m.id, m.transform, m.bounds))
                .collect();
            (meshes, data.bounds, data.instance_pose(LEFT))
        };
        let before = state(&shown.view);
        let from = shown.handle(handle);
        shown.press(from);
        let far = from + vec2(47.0, 38.0);
        shown.move_to(far);
        assert_ne!(state(&shown.view), before, "{handle:?}");
        let events = shown.key(Key::Escape).assembly;
        let cancelled = AssemblyEvent::Cancelled {
            instance: LEFT,
            pose: odd,
        };
        assert_eq!(events, [cancelled]);
        assert_eq!(state(&shown.view), before, "{handle:?}");
        // The button is still down. Nothing follows it any more, the camera neither.
        let mut rest = shown.move_to(far + vec2(60.0, 0.0)).assembly;
        rest.extend(shown.release(far + vec2(60.0, 0.0)).assembly);
        rest.extend(shown.frame().assembly);
        assert_eq!(rest, []);
        assert_eq!(state(&shown.view), before);
        assert_eq!(shown.view.camera, camera);
        assert_eq!(shown.view.selected_instance(), Some(LEFT));
    }
}

/// PV-ASM-3.5
#[test]
fn a_press_on_a_handle_that_moves_nothing_is_no_step_of_an_undo_history() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(TRAY);
    let before = shown.pose(TRAY);
    let at = shown.handle(Handle::Move(Axis::Y));
    let mut events = shown.press(at).assembly;
    events.extend(shown.release(at).assembly);
    assert_eq!(commits(&events), []);
    assert_eq!(
        events,
        [
            AssemblyEvent::Began {
                instance: TRAY,
                pose: before
            },
            AssemblyEvent::Cancelled {
                instance: TRAY,
                pose: before
            },
        ]
    );
    // A press and a release within one frame neither pick what is behind the handle.
    shown.harness.click(at.x, at.y);
    let events = shown.frame();
    assert_eq!(events.clicked, None);
    assert_eq!(commits(&events.assembly), []);
    assert_eq!(shown.view.selected_instance(), Some(TRAY));
}

/// PV-ASM-3.3
#[test]
fn an_arrow_that_points_at_the_eye_stays_on_its_axis() {
    for projection in [Projection::Perspective, Projection::Parallel] {
        for (yaw, pitch, axis) in [
            (-90.0, 89.9, Axis::Z),
            (-90.0, -89.9, Axis::Z),
            (-90.0, 0.0, Axis::Y),
            (90.0, 4.0, Axis::Y),
            (0.0, 0.0, Axis::X),
            (4.0, 3.0, Axis::X),
        ] {
            let mut shown = Shown::editing(projection);
            shown.view.camera.yaw = yaw;
            shown.view.camera.pitch = pitch;
            shown.select(TRAY);
            shown.frame();
            let at = shown.handle(Handle::Move(axis));
            let pivot = shown.view.pivot(TRAY).unwrap();
            // Where the axis is on the screen, at any length.
            let mut on = pivot;
            on[axis.index()] += 1.0;
            let way = shown.seen(on) - shown.seen(pivot);
            let out = at - shown.seen(pivot);
            assert!(out.length() < 25.0, "{axis:?} from {yaw}, {pitch}: {out:?}");
            let aside = (way.x * out.y - way.y * out.x) / way.length().max(1.0);
            assert!(
                aside.abs() < 0.5,
                "{axis:?} from {yaw}, {pitch}: {aside} beside its axis"
            );
            // It is still dragged, and only along its axis.
            shown.press(at);
            shown.move_to(at - vec2(0.0, 30.0));
            let pose = shown.pose(TRAY);
            shown.release(at - vec2(0.0, 30.0));
            for (i, (now, before)) in pose.position.iter().zip(pivot).enumerate() {
                assert_eq!(
                    i == axis.index(),
                    (now - before).abs() > 0.1,
                    "{axis:?} from {yaw}, {pitch}"
                );
            }
        }
    }
}

/// PV-ASM-3.4
#[test]
fn a_handle_comes_before_the_part_behind_it_and_before_the_camera() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.view.camera.preset(ViewPreset::Top);
    shown.frame();
    shown.select(TRAY);
    // The arrow along Y lies over the board behind it after the tray is moved there.
    let over = Pose::at([-30.0, 8.0, -20.0]);
    shown.view.set_instance_pose(TRAY, over).unwrap();
    shown.frame();
    let at = shown.handle(Handle::Move(Axis::Y));
    shown.view.select_instance(None).unwrap();
    shown.click(at);
    assert_eq!(
        shown.view.selected_instance(),
        Some(LEFT),
        "a board is there"
    );
    shown.select(TRAY);
    let hovered = shown.move_to(at);
    assert!(hovered.hovered.is_some() || hovered.assembly.is_empty());
    let camera = shown.view.camera;
    shown.press(at);
    let during = shown.move_to(at - vec2(0.0, 40.0));
    assert_eq!((during.hovered, during.clicked), (None, None));
    assert_eq!(shown.view.drag_state().map(|d| d.instance), Some(TRAY));
    shown.release(at - vec2(0.0, 40.0));
    assert_eq!(shown.view.selected_instance(), Some(TRAY));
    assert_eq!(shown.view.camera, camera);
    // Beside the handles a drag turns the view as always.
    let free = Pos2::new(20.0, 580.0);
    shown.press(free);
    shown.move_to(free + vec2(50.0, -20.0));
    shown.release(free + vec2(50.0, -20.0));
    assert_ne!(shown.view.camera, camera);
}

/// PV-ASM-3.8
#[test]
fn a_locked_instance_is_selected_and_aimed_at_but_not_moved() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.view.assembly.locked.insert(TRAY);
    shown.click(shown.seen([5.0, -30.0, 0.0]));
    assert_eq!(shown.view.selected_instance(), Some(TRAY));
    for handle in Handle::ALL {
        assert_eq!(shown.view.handle_position(handle), None);
    }
    let away = shown.view.set_instance_pose(TRAY, Pose::default());
    assert_eq!(away, Err(AssemblyError::Locked));
    assert_eq!(shown.pose(TRAY), Pose::at([0.0, -30.0, 0.0]));

    // It cannot be the one that moves, but another one is seated on it.
    shown.view.set_aligning(true).unwrap();
    let bottom = shown.level(LEFT, -0.8, -1.0);
    let floor = shown.level(TRAY, 0.0, 1.0);
    let refused = shown.view.align_pick(floor.id);
    assert_eq!(refused, Err(AssemblyError::Locked));
    assert_eq!(shown.view.align_state().unwrap().step(), AlignStep::Source);
    assert_eq!(shown.view.align_pick(bottom.id), Ok(AlignStep::Target));
    assert_eq!(shown.view.align_pick(floor.id), Ok(AlignStep::Ready));

    // Locked meanwhile, the gesture is over.
    shown.view.assembly.locked.insert(LEFT);
    let events = shown.frame().assembly;
    let back = AssemblyEvent::Cancelled {
        instance: LEFT,
        pose: Pose::at([-30.0, 30.0, 0.0]),
    };
    assert_eq!(events.last(), Some(&back));
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.picks, AlignPicks::None);
    assert_eq!(state.problem, Some(AssemblyError::Locked));
}

/// PV-ASM-3.8
#[test]
fn the_handles_of_a_plane_take_the_place_of_those_of_an_instance() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.click(shown.seen([5.0, -30.0, 0.0]));
    let arrow = Handle::Move(Axis::Z);
    assert!(shown.view.handle_position(arrow).is_some());
    let plane = ecad_field::Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
    shown.view.plane_handle = Some(ecad_egui::PlaneHandle::new(plane));
    assert!(shown.view.handle_position(arrow).is_some());
    shown.view.plane_handle = Some(ecad_egui::PlaneHandle::turning(plane));
    assert_eq!(shown.view.handle_position(arrow), None);
    assert_eq!(shown.view.selected_instance(), Some(TRAY));
}

/// PV-ASM-1.4, PV-ASM-3.7
#[test]
fn a_move_keeps_the_buffers_and_takes_boxes_and_picking_along() {
    let mut shown = Shown::editing(Projection::Parallel);
    let buffers = |view: &Scene3dView| -> Vec<_> {
        let all = view.data().meshes.iter();
        all.map(|m| (Arc::as_ptr(&m.vertices), Arc::as_ptr(&m.indices)))
            .collect()
    };
    let before = buffers(&shown.view);
    let revision = shown.view.data().revision();
    // Copies of a board share theirs.
    let shared: BTreeSet<_> = before.iter().map(|b| b.0.cast::<f32>()).collect();
    assert!(shared.len() < before.len());

    shown.select(POST);
    let from = shown.handle(Handle::Move(Axis::X));
    let to = from + shown.way(Axis::X) * -30.0;
    shown.press(from);
    shown.move_to(to);
    assert_eq!(shown.view.drag_state().unwrap().travel, -30.0);
    let boxes = |view: &Scene3dView| {
        let data = view.data();
        let post = data.meshes.iter().find(|m| m.id.instance == POST);
        post.unwrap().bounds
    };
    let during = boxes(&shown.view);
    assert!((during.0[0] - 17.0).abs() < 1e-4, "{during:?}");
    shown.release(to);
    assert_eq!(boxes(&shown.view), during);
    assert_eq!(buffers(&shown.view), before);
    assert_eq!(shown.view.data().revision(), revision);

    // It is found where it is now and no longer where it was.
    let picked = |shown: &mut Shown, at: V3| {
        shown.view.select_instance(None).unwrap();
        shown.click(shown.seen(at));
        shown.view.selected_instance()
    };
    assert_eq!(picked(&mut shown, [22.3, -30.0, 8.0]), Some(POST));
    assert_eq!(picked(&mut shown, [52.3, -30.0, 8.0]), None);
}

/// PV-ASM-2.4
#[test]
fn a_typed_pose_is_kept_exactly_and_tells_nothing_back() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(RIGHT);
    let typed = Pose {
        position: [12.345_678_9, -7.1, 3.3],
        rotation: [30.0, -20.0, 170.0],
    };
    shown.view.set_instance_pose(RIGHT, typed).unwrap();
    assert_eq!(shown.pose(RIGHT), typed);
    assert_eq!(shown.frame().assembly, []);
    // Writing back what is shown is nothing new, also during a drag.
    let at = shown.handle(Handle::Move(Axis::Z));
    shown.press(at);
    shown.move_to(at + shown.way(Axis::Z) * 4.0);
    let now = shown.pose(RIGHT);
    assert_ne!(now, typed);
    assert_eq!(shown.view.set_instance_pose(RIGHT, now), Ok(()));
    let other = shown.view.set_instance_pose(RIGHT, typed);
    assert_eq!(other, Err(AssemblyError::Busy));
    shown.view.cancel_gesture();
    assert_eq!(shown.pose(RIGHT), typed);
    // Also where only double precision has a number for it.
    for x in [f64::NAN, f64::INFINITY, 1e39, 1e30] {
        let nowhere = Pose::at([x, 0.0, 0.0]);
        let refused = shown.view.set_instance_pose(RIGHT, nowhere);
        assert_eq!(refused, Err(AssemblyError::Range), "{x}");
    }
    assert_eq!(shown.pose(RIGHT), typed);
}

/// PV-ASM-6.1, PV-ASM-6.3, PV-ASM-7.1, PV-ASM-7.4
#[test]
fn a_board_is_seated_and_its_hole_put_over_the_post() {
    let mut shown = Shown::editing(Projection::Perspective);
    let tilted = Pose {
        position: [-30.0, 30.0, 14.0],
        rotation: [8.0, -5.0, 30.0],
    };
    shown.view.set_instance_pose(LEFT, tilted).unwrap();
    shown.select(LEFT);
    let bottom = {
        let mut flat = shown.view.features(LEFT).unwrap();
        flat.retain(|f| {
            f.id.mesh.component.is_none()
                && matches!(f.shape, Shape::Plane { normal, .. } if normal[2] < -0.9)
        });
        assert_eq!(flat.len(), 1);
        flat[0]
    };
    assert_eq!(bottom.certainty, Certainty::Inferred);
    let top_of_post = shown.level(POST, 8.0, 1.0);

    shown.view.set_aligning(true).unwrap();
    assert_eq!(shown.view.handle_position(Handle::Move(Axis::X)), None);
    shown.view.align_pick(bottom.id).unwrap();
    shown.view.align_pick(top_of_post.id).unwrap();
    let seated = shown.view.apply_align().unwrap();
    let events = shown.frame().assembly;
    assert_eq!(began(&events), 1);
    assert_eq!(commits(&events), [(LEFT, tilted, seated)]);
    let low = shown.view.feature(bottom.id).unwrap();
    assert!((center(&low)[2] - 8.0).abs() < NEAR, "{low:?}");

    // Then along the plane: the hole over the post, and the face stays on it.
    let hole = shown.view.features(LEFT).unwrap().into_iter().find(|f| {
        matches!(f.shape, Shape::Circle { radius, center, .. }
            if (radius - 1.6).abs() < 0.02 && (center[2] - 8.0).abs() < 1e-3)
    });
    let hole = hole.unwrap();
    let bore = shown.rim(POST, [50.0, -30.0, 8.0], 1.6);
    shown.view.align_pick(hole.id).unwrap();
    shown.view.align_pick(bore.id).unwrap();
    shown.view.apply_align().unwrap();
    let hole = shown.view.feature(hole.id).unwrap();
    close(center(&hole), [50.0, -30.0, 8.0], NEAR);
    let low = shown.view.feature(bottom.id).unwrap();
    assert!((center(&low)[2] - 8.0).abs() < NEAR);

    // The post goes away. The board stays, without any link to it.
    let kept = shown.pose(LEFT);
    let away = Pose::at([80.0, 0.0, 0.0]);
    shown.view.set_instance_pose(POST, away).unwrap();
    shown.frame();
    assert_eq!(shown.pose(LEFT), kept);
}

/// PV-ASM-7.2, PV-ASM-7.5
#[test]
fn the_pointer_and_the_calls_give_the_same_pose() {
    for projection in BOTH {
        let start = Pose {
            position: [-30.0, 30.0, 25.0],
            rotation: [0.0, 0.0, 20.0],
        };
        let source = |shown: &mut Shown| shown.level(LEFT, 25.8, 1.0);
        let how = Alignment::default().with_offset(0.5).with_reversed(true);
        let mut by_hand = Shown::editing(projection);
        by_hand.view.set_instance_pose(LEFT, start).unwrap();
        by_hand.select(LEFT);
        by_hand.view.set_aligning(true).unwrap();
        by_hand.view.assembly.filter = FeatureFilter::Faces;
        let (at, to) = (by_hand.seen([-33.0, 24.0, 25.8]), [8.0, -34.0, 0.0]);
        by_hand.move_to(at);
        let hovered = by_hand.view.align_state().unwrap().hovered.unwrap();
        assert_eq!(hovered.id, source(&mut by_hand).id);
        by_hand.click(at);
        assert_eq!(
            by_hand.view.align_state().unwrap().step(),
            AlignStep::Target
        );
        by_hand.view.set_alignment(how).unwrap();
        by_hand.click(by_hand.seen(to));
        let state = by_hand.view.align_state().unwrap();
        assert_eq!(state.step(), AlignStep::Ready, "{:?}", state.problem);
        assert_eq!(state.moving().unwrap().from, start);
        let hand = by_hand.view.apply_align().unwrap();

        let mut by_call = Shown::editing(projection);
        by_call.view.set_instance_pose(LEFT, start).unwrap();
        by_call.select(LEFT);
        by_call.view.set_aligning(true).unwrap();
        let (source, target) = (source(&mut by_call), by_call.level(TRAY, 0.0, 1.0));
        by_call.view.set_alignment(how).unwrap();
        by_call.view.align_pick(source.id).unwrap();
        by_call.view.align_pick(target.id).unwrap();
        let call = by_call.view.apply_align().unwrap();
        assert_eq!(hand, call);
        // Reversed, the top looks the same way as the floor, half a millimetre above it.
        let top = by_call.view.feature(source.id).unwrap();
        assert!((center(&top)[2] - 0.5).abs() < NEAR, "{top:?}");
        assert_eq!(call.rotation, start.rotation);

        // And without a view, from the features alone.
        let alone =
            ecad_egui::assembly::align(&start, start.position, &source.shape, &target.shape, how);
        close(alone.unwrap().position, call.position, 1e-9);
    }
}

/// PV-ASM-7.3, PV-ASM-7.6
#[test]
fn a_pick_that_does_not_fit_keeps_the_ones_before() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(LEFT);
    assert_eq!(
        shown.view.eligible_features(),
        Err(AssemblyError::Incomplete)
    );
    shown.view.set_aligning(true).unwrap();
    let start = shown.pose(LEFT);
    let bottom = shown.level(LEFT, -0.8, -1.0);
    let floor = shown.level(TRAY, 0.0, 1.0);
    let rim = shown.rim(POST, [50.0, -30.0, 8.0], 3.0);
    let side = shown.feature(
        POST,
        |f| matches!(f.shape, Shape::Cylinder { radius, .. } if (radius - 3.0).abs() < 0.02),
    );
    // The source can be on any instance.
    let all = shown.view.eligible_features().unwrap();
    assert!(all.contains(&bottom) && all.contains(&floor) && all.contains(&rim));
    shown.view.align_pick(bottom.id).unwrap();
    let all = shown.view.eligible_features().unwrap();
    assert!(all.iter().all(|f| f.id.mesh.instance != LEFT));
    assert!(all.contains(&floor) && all.contains(&rim) && !all.contains(&side));
    // A flat face and a round one do not go together.
    let refused = shown.view.align_pick(side.id);
    assert_eq!(refused, Err(AssemblyError::Incompatible));
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.problem, Some(AssemblyError::Incompatible));
    assert_eq!(picked(&state), [Some(bottom.id), None]);
    assert_eq!(shown.view.apply_align(), Err(AssemblyError::Incomplete));

    // The same by the pointer.
    shown.view.assembly.filter = FeatureFilter::Faces;
    let clicked = shown.click(shown.seen([50.0, -33.0, 4.0])).assembly;
    let told = AssemblyEvent::Refused(AssemblyError::Incompatible);
    assert_eq!(clicked, [told]);
    assert_eq!(shown.pose(LEFT), start);

    // With a target, a wrong one after it changes nothing either.
    shown.view.align_pick(floor.id).unwrap();
    let there = goes(&shown.view.align_state().unwrap());
    assert_eq!(there, Some(shown.pose(LEFT)));
    shown.view.align_pick(side.id).unwrap_err();
    let state = shown.view.align_state().unwrap();
    assert_eq!((state.step(), goes(&state)), (AlignStep::Ready, there));

    // Choosing again starts from where it was.
    shown.view.align_again(AlignStep::Target).unwrap();
    assert_eq!(shown.pose(LEFT), start);
    assert_eq!(shown.view.align_state().unwrap().step(), AlignStep::Target);
    shown.view.align_again(AlignStep::Source).unwrap();
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.picks, AlignPicks::None);
}

/// PV-ASM-7.1, PV-ASM-7.3
#[test]
fn what_is_clicked_first_moves_whatever_was_selected() {
    for before in [None, Some(LEFT), Some(TRAY)] {
        let mut shown = Shown::editing(Projection::Perspective);
        shown.view.select_instance(before).unwrap();
        shown.view.assembly.filter = FeatureFilter::Faces;
        shown.view.set_aligning(true).unwrap();
        let state = shown.view.align_state().unwrap();
        assert_eq!(state.picks, AlignPicks::None);
        // Nothing moves yet, so the selection is still free.
        shown.view.select_instance(before).unwrap();

        let start = shown.pose(RIGHT);
        let events = shown.click(shown.seen([24.0, 24.0, 0.8])).assembly;
        let first = [
            AssemblyEvent::Selected(Some(RIGHT)),
            AssemblyEvent::Began {
                instance: RIGHT,
                pose: start,
            },
        ];
        assert_eq!(events, first);
        assert_eq!(shown.view.selected_instance(), Some(RIGHT));
        let state = shown.view.align_state().unwrap();
        assert_eq!(state.moving().unwrap().instance, RIGHT);
        shown.click(shown.seen([8.0, -34.0, 0.0]));
        assert_eq!(
            shown.view.align_state().unwrap().step(),
            AlignStep::Ready,
            "{before:?}"
        );
        assert_ne!(shown.pose(RIGHT), start);

        // Another part can be chosen to move instead, and the first one goes back.
        shown.view.align_again(AlignStep::Source).unwrap();
        assert_eq!(shown.pose(RIGHT), start);
        let top = shown.level(POST, 8.0, 1.0);
        shown.view.align_pick(top.id).unwrap();
        let events = shown.frame().assembly;
        let back = AssemblyEvent::Cancelled {
            instance: RIGHT,
            pose: start,
        };
        assert!(events.contains(&back), "{events:?}");
        assert_eq!(began(&events), 1);
        assert_eq!(shown.view.selected_instance(), Some(POST));
    }
}

/// PV-ASM-6.6
#[test]
fn an_edge_and_a_rim_go_to_a_face_without_a_turn() {
    let turned = Pose {
        position: [50.0, -30.0, 20.0],
        rotation: [0.0, 0.0, 17.0],
    };
    let foot = [50.0, -30.0, 20.0];
    let mut shown = Shown::editing(Projection::Perspective);
    shown.view.set_instance_pose(POST, turned).unwrap();
    let floor = shown.level(TRAY, 0.0, 1.0);
    // The rim of the post does what its end face does.
    let rim = shown.rim(POST, foot, 3.0);
    let end = shown.level(POST, 20.0, -1.0);
    let mut poses = Vec::new();
    for source in [rim, end] {
        shown.view.set_aligning(true).unwrap();
        shown.view.align_pick(source.id).unwrap();
        shown.view.align_pick(floor.id).unwrap();
        poses.push(goes(&shown.view.align_state().unwrap()).unwrap());
        shown.view.cancel_gesture();
    }
    close(poses[0].position, [50.0, -30.0, 0.0], NEAR);
    close(poses[0].position, poses[1].position, NEAR);
    assert_eq!(poses[0].rotation, turned.rotation);

    // A board that stands at a slant goes straight down until its lower edge is on the floor.
    let slanted = Pose {
        position: [-30.0, 30.0, 40.0],
        rotation: [0.0, 30.0, 0.0],
    };
    shown.view.set_instance_pose(LEFT, slanted).unwrap();
    let lowest = |shown: &mut Shown| {
        let mut all = shown.view.features(LEFT).unwrap();
        all.retain(
            |f| matches!(f.shape, Shape::Line { from, to } if (from[2] - to[2]).abs() < 1e-3),
        );
        all.sort_by(|a, b| center(a)[2].total_cmp(&center(b)[2]));
        all[0]
    };
    let edge = lowest(&mut shown);
    shown.view.set_aligning(true).unwrap();
    shown.view.align_pick(edge.id).unwrap();
    shown.view.align_pick(floor.id).unwrap();
    let placed = shown.view.apply_align().unwrap();
    assert_eq!(placed.rotation, slanted.rotation);
    assert_eq!(placed.position[..2], slanted.position[..2]);
    assert!(center(&shown.view.feature(edge.id).unwrap())[2].abs() < NEAR);
}

/// PV-ASM-7.4
#[test]
fn escape_drops_the_picks_and_then_leaves_align_mode() {
    for picks in 0..=2 {
        let mut shown = Shown::editing(Projection::Parallel);
        shown.select(LEFT);
        let start = shown.pose(LEFT);
        shown.view.set_aligning(true).unwrap();
        let ids = [
            shown.level(LEFT, -0.8, -1.0).id,
            shown.level(TRAY, 0.0, 1.0).id,
        ];
        for id in ids.into_iter().take(picks) {
            shown.view.align_pick(id).unwrap();
        }
        assert_eq!(shown.pose(LEFT) == start, picks < 2);
        let events = shown.key(Key::Escape).assembly;
        let back = AssemblyEvent::Cancelled {
            instance: LEFT,
            pose: start,
        };
        // Before the first pick nothing moves, so no gesture ends.
        assert_eq!(events.contains(&back), picks > 0);
        assert_eq!(events.contains(&AssemblyEvent::AlignEnded), picks == 0);
        assert_eq!(shown.pose(LEFT), start);
        assert_eq!(shown.view.is_aligning(), picks > 0);
        if picks > 0 {
            assert_eq!(shown.view.align_state().unwrap().picks, AlignPicks::None);
            let events = shown.key(Key::Escape).assembly;
            assert_eq!(events, [AssemblyEvent::AlignEnded]);
        }
        assert_eq!(shown.view.align_state(), None);
        assert_eq!(shown.view.selected_instance(), Some(LEFT));
        shown.frame();
        assert!(shown.view.handle_position(Handle::Move(Axis::Z)).is_some());
        // Clicks select again.
        shown.click(shown.seen([5.0, -30.0, 0.0]));
        assert_eq!(shown.view.selected_instance(), Some(TRAY));
    }
}

/// PV-ASM-7.4
#[test]
fn escape_in_a_text_field_belongs_to_the_field() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(LEFT);
    shown.view.set_aligning(true).unwrap();
    let mut text = String::from("12");
    let mut frame = |shown: &mut Shown, focus: bool| {
        let view = &mut shown.view;
        shown.harness.frame_only(|ui| {
            let field = ui.text_edit_singleline(&mut text);
            if focus {
                field.request_focus();
            }
            view.show(ui, &BTreeSet::new());
        });
    };
    frame(&mut shown, true);
    frame(&mut shown, false);
    for is_open in [true, false] {
        shown.harness.event(Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        frame(&mut shown, false);
        assert_eq!(shown.view.align_state().is_some(), is_open);
    }
}

/// PV-ASM-7.3
#[test]
fn the_camera_moves_while_faces_are_chosen() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(LEFT);
    shown.view.set_aligning(true).unwrap();
    let bottom = shown.level(LEFT, -0.8, -1.0);
    shown.view.align_pick(bottom.id).unwrap();
    let camera = shown.view.camera;
    let at = shown.seen([5.0, -30.0, 0.0]);
    shown.press(at);
    shown.move_to(at + vec2(60.0, 20.0));
    let events = shown.release(at + vec2(60.0, 20.0)).assembly;
    assert_eq!(events, []);
    assert_ne!(shown.view.camera, camera);
    let state = shown.view.align_state().unwrap();
    assert_eq!(picked(&state), [Some(bottom.id), None]);
    assert_eq!(state.step(), AlignStep::Target);
}

/// PV-ASM-7.7
#[test]
fn a_hidden_part_and_a_part_behind_another_are_not_chosen() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(TRAY);
    shown.view.set_aligning(true).unwrap();
    let floor = shown.level(TRAY, 0.0, 1.0);
    shown.view.align_pick(floor.id).unwrap();
    let under = shown.level(LEFT, -0.8, -1.0);
    shown.view.show_board = false;
    assert_eq!(shown.view.align_pick(under.id), Err(AssemblyError::Hidden));
    let all = shown.view.eligible_features().unwrap();
    let is_laminate = |f: &Feature| {
        let mesh = shown.view.data().mesh(f.id.mesh);
        mesh.is_some_and(|m| m.surface == Surface::Laminate)
    };
    assert!(!all.iter().any(is_laminate));
    shown.view.show_board = true;
    shown.view.align_pick(under.id).unwrap();
    shown.view.cancel_gesture();

    // A rim on the lower side is behind the board and not found from above, the upper one is.
    shown.view.assembly.filter = FeatureFilter::Edges;
    shown.view.camera.preset(ViewPreset::Top);
    shown.view.camera.projection = Projection::Parallel;
    shown.frame();
    let [x, y] = HOLE;
    let at = shown.seen([30.0 + x + 1.6, 30.0 + y, 0.8]);
    let found = shown.view.feature_at(at).unwrap().unwrap();
    close(center(&found), [30.0 + x, 30.0 + y, 0.8], NEAR);
    // The outer rim at the foot of the post is under its top.
    let foot = shown.seen([50.0, -27.0, 0.0]);
    let found = shown.view.feature_at(foot).unwrap().unwrap();
    assert!((center(&found)[2] - 8.0).abs() < NEAR, "{found:?}");
}

/// PV-ASM-4.5
#[test]
fn a_feature_of_replaced_geometry_is_refused() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(LEFT);
    shown.view.set_aligning(true).unwrap();
    let bottom = shown.level(LEFT, -0.8, -1.0);
    let floor = shown.level(TRAY, 0.0, 1.0);
    shown.view.align_pick(bottom.id).unwrap();
    shown.view.align_pick(floor.id).unwrap();
    // Moving keeps a name, another build does not.
    let moved = Pose::at([0.0, -30.0, -3.0]);
    shown.view.set_instance_pose(TRAY, moved).unwrap();
    assert!((center(&shown.view.feature(floor.id).unwrap())[2] + 3.0).abs() < NEAR);
    assert!(
        (shown.pose(LEFT).position[2] + 2.2).abs() < NEAR,
        "it follows"
    );

    shown.view.set_data(Arc::new(assembly()));
    assert_eq!(shown.view.feature(floor.id), Err(AssemblyError::Stale));
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.problem, Some(AssemblyError::Stale));
    assert_eq!(state.picks, AlignPicks::None);
    assert_eq!(shown.view.align_pick(bottom.id), Err(AssemblyError::Stale));
    assert_eq!(shown.pose(LEFT), Pose::at([-30.0, 30.0, 0.0]));

    let gone = FeatureId {
        mesh: MeshId {
            instance: 9,
            ..floor.id.mesh
        },
        ..floor.id
    };
    let unknown = shown.view.feature(gone);
    assert_eq!(unknown, Err(AssemblyError::UnknownInstance));
}

/// PV-ASM-3.9
#[test]
fn another_scene_ends_a_drag_and_drops_a_selection_that_is_gone() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(POST);
    let at = shown.handle(Handle::Move(Axis::Z));
    shown.press(at);
    shown.move_to(at + shown.way(Axis::Z) * 5.0);
    let mut less = Scene3dData::default();
    less.append(&board(), &place([0.0; 3]), LEFT, 0).unwrap();
    shown.view.set_data(Arc::new(less));
    let events = shown.move_to(at).assembly;
    let is_over = |e: &AssemblyEvent| matches!(e, AssemblyEvent::Cancelled { instance: POST, .. });
    assert!(events.iter().any(is_over), "{events:?}");
    assert_eq!(events.last(), Some(&AssemblyEvent::SelectionGone(POST)));
    assert_eq!(shown.view.selected_instance(), None);
    assert_eq!(shown.release(at).assembly, []);
}

/// PV-ASM-4.4, PV-ASM-5.1, PV-ASM-5.2, PV-ASM-5.3
#[test]
fn the_host_names_what_the_triangles_leave_open() {
    // Eight sides are a prism or a coarse cylinder.
    let mut mesh = Mesh::new("nut", 0);
    mesh.prism(&[circle([0.0, 0.0], 5.0, 8)], 0.0, 4.0);
    let mut scene = assembly();
    let nut = 5;
    (scene.append(&solid(vec![mesh]), &place([0.0, 0.0, 30.0]), nut, 9)).unwrap();
    let mut shown = Shown::new(scene);
    shown.view.set_assembly_editing(true);
    shown.view.camera.preset(ViewPreset::Top);
    shown.frame();
    shown.select(nut);
    let open = shown.view.features(nut).unwrap().into_iter();
    let mut open = open.filter(|f| f.shape == Shape::Ambiguous && f.kind == FeatureKind::Edge);
    let rim = open.next().unwrap();
    shown.view.set_aligning(true).unwrap();
    let refused = shown.view.align_pick(rim.id);
    assert_eq!(refused, Err(AssemblyError::Ambiguous));

    let ring: Vec<V3> = (0..=8)
        .map(|i| f64::from(i) * std::f64::consts::FRAC_PI_4)
        .map(|a| [5.0 * a.cos(), 5.0 * a.sin(), 4.0])
        .collect();
    let given = SuppliedFeature {
        number: 7,
        kind: FeatureKind::Edge,
        shape: Shape::Circle {
            center: [0.0, 0.0, 4.0],
            axis: [0.0, 0.0, 2.0],
            radius: 5.0,
        },
        triangles: Vec::new(),
        outline: vec![ring],
    };
    shown
        .view
        .supply_features(nut, vec![given.clone()])
        .unwrap();
    // It is found by the pointer in place of the one in the mesh, and named exact.
    shown.view.assembly.filter = FeatureFilter::Edges;
    let at = shown.seen([5.0, 0.0, 34.0]);
    let found = shown.view.feature_at(at).unwrap().unwrap();
    assert_eq!(found.certainty, Certainty::Exact);
    assert_eq!(
        found.shape,
        Shape::Circle {
            center: [0.0, 0.0, 34.0],
            axis: [0.0, 0.0, 1.0],
            radius: 5.0,
        }
    );
    shown.view.align_pick(found.id).unwrap();
    let bore = shown.rim(POST, [50.0, -30.0, 8.0], 1.6);
    shown.view.align_pick(bore.id).unwrap();
    shown.view.apply_align().unwrap();
    // On the rim of the post.
    let there = shown.view.feature(found.id).unwrap();
    close(center(&there), [50.0, -30.0, 8.0], NEAR);

    // Two with one number, and one without a size, are refused and change nothing.
    let twice = vec![given.clone(), given.clone()];
    let refused = shown.view.supply_features(nut, twice);
    assert_eq!(refused, Err(AssemblyError::Range));
    let flat = SuppliedFeature {
        shape: Shape::Plane {
            point: [0.0; 3],
            normal: [0.0; 3],
        },
        ..given
    };
    let refused = shown.view.supply_features(nut, vec![flat]);
    assert_eq!(refused, Err(AssemblyError::Range));
    assert_eq!(shown.view.feature(found.id), Ok(there));
}

/// PV-ASM-6.2
#[test]
fn straight_edges_are_put_on_one_line() {
    let mut shown = Shown::editing(Projection::Perspective);
    let turned = Pose {
        position: [-30.0, 30.0, 0.0],
        rotation: [0.0, 0.0, 17.0],
    };
    shown.view.set_instance_pose(LEFT, turned).unwrap();
    shown.select(LEFT);
    shown.view.set_aligning(true).unwrap();
    let long = |shown: &mut Shown, instance: u32, z: f64, size: f64| {
        let all = shown.view.features(instance).unwrap();
        let mut fits = all.into_iter().filter(|f| {
            matches!(f.shape, Shape::Line { from, to }
                if (from[2] - z).abs() < 1e-3 && (to[2] - z).abs() < 1e-3
                    && (length(sub(from, to)) - size).abs() < 1e-3)
        });
        fits.next().unwrap()
    };
    let own = long(&mut shown, LEFT, -0.8, 40.0);
    let edge = long(&mut shown, TRAY, 10.0, 60.0);
    shown.view.align_pick(own.id).unwrap();
    shown.view.align_pick(edge.id).unwrap();
    shown.view.apply_align().unwrap();
    let Shape::Line { from, to } = shown.view.feature(own.id).unwrap().shape else {
        panic!("an edge stays one");
    };
    let Shape::Line { from: a, to: b } = edge.shape else {
        panic!("an edge stays one");
    };
    let way = ecad_field::geometry::unit(sub(b, a)).unwrap();
    for end in [from, to] {
        let off = ecad_field::geometry::cross(sub(end, a), way);
        assert!(length(off) < NEAR, "{off:?}");
    }
}

/// PV-ASM-3.10
#[test]
fn with_editing_off_nothing_is_different() {
    let mut plain = Shown::new(assembly());
    let mut after = Shown::new(assembly());
    after.view.set_assembly_editing(true);
    after.select(LEFT);
    after.view.set_aligning(true).unwrap();
    let bottom = after.level(LEFT, -0.8, -1.0);
    after.view.align_pick(bottom.id).unwrap();
    after.view.set_assembly_editing(false);
    assert_eq!(
        after.frame().assembly.len(),
        3,
        "it began and was cancelled, and the mode ended"
    );
    assert_eq!(after.view.selected_instance(), None);
    let digest = |shown: &mut Shown| {
        let view = &mut shown.view;
        let shapes = shown.harness.frame(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        fixture::digest(&shapes)
    };
    let part = plain.seen([-33.0, 30.0, 0.8]);
    let free = Pos2::new(15.0, 15.0);
    for shown in [&mut plain, &mut after] {
        // The camera follows Escape and drags as ever, and clicks are for components.
        assert_eq!(shown.key(Key::Escape).assembly, []);
        let clicked = shown.click(part);
        assert_eq!(clicked.clicked.flatten().unwrap().component, Some(0));
        assert_eq!(clicked.assembly, []);
        let camera = shown.view.camera;
        shown.press(part);
        shown.move_to(part + vec2(30.0, 10.0));
        shown.release(part + vec2(30.0, 10.0));
        assert_ne!(shown.view.camera, camera);
        shown.move_to(free);
        assert_eq!(shown.view.handle_position(Handle::Move(Axis::X)), None);
        assert_eq!(
            shown.view.select_instance(Some(LEFT)),
            Err(AssemblyError::Off)
        );
        assert_eq!(shown.view.set_aligning(true), Err(AssemblyError::Off));
    }
    assert_eq!(plain.view.camera, after.view.camera);
    assert_eq!(digest(&mut plain), digest(&mut after));
}

/// PV-ASM-3.10
#[test]
fn components_are_still_reported_while_editing() {
    let mut shown = Shown::editing(Projection::Perspective);
    let part = shown.seen([27.0, 30.0, 0.8]);
    let events = shown.click(part);
    let hit = events.clicked.flatten().unwrap();
    assert_eq!((hit.mesh.instance, hit.component), (RIGHT, Some(1)));
    assert_eq!(events.assembly, [AssemblyEvent::Selected(Some(RIGHT))]);
}

/// PV-ASM-1.5
#[test]
fn the_board_of_the_scene_itself_stays_and_can_be_aimed_at() {
    let mut scene = board();
    (scene.append(&post(), &place([0.0, 0.0, 20.0]), POST, 1)).unwrap();
    let scaled = Transform::new([
        2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 60.0, 0.0, 0.0, 1.0,
    ]);
    scene.append(&post(), &scaled.unwrap(), 5, 1).unwrap();
    assert_eq!(scene.instances(), [0, POST, 5]);
    let mut shown = Shown::new(scene);
    shown.view.set_assembly_editing(true);
    let own = shown.view.set_instance_pose(0, Pose::at([1.0, 0.0, 0.0]));
    assert_eq!(own, Err(AssemblyError::Fixed));
    let big = shown.view.set_instance_pose(5, Pose::default());
    assert_eq!(big, Err(AssemblyError::NotRigid));
    assert_eq!(shown.view.features(5), Err(AssemblyError::NotRigid));
    shown.select(POST);
    shown.view.set_aligning(true).unwrap();
    let foot = shown.level(POST, 20.0, -1.0);
    let top = shown.level(0, 0.8, 1.0);
    shown.view.align_pick(foot.id).unwrap();
    shown.view.align_pick(top.id).unwrap();
    let there = shown.view.apply_align().unwrap();
    close(there.position, [0.0, 0.0, 0.8], NEAR);
}

/// PV-ASM-7.7
#[test]
fn a_field_with_triangles_of_its_own_changes_no_pick() {
    use ecad_egui::field::{FieldLayer, SurfaceMesh, SurfaceSamples};
    use ecad_field::{ColorScale, FieldInfo, Samples};
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(TRAY);
    shown.view.set_aligning(true).unwrap();
    shown.view.assembly.filter = FeatureFilter::Faces;
    let places = [[5.0, -30.0, 0.0], [29.0, -28.0, 10.0], [10.0, -55.0, 4.0]];
    let picked = |shown: &mut Shown| {
        shown.frame();
        places.map(|p| {
            let at = shown.seen(p);
            let found = shown.view.feature_at(at).unwrap();
            shown.view.measure.filter = ecad_egui::scene3d::PickFilter::Faces;
            let subject = shown.view.subject_at(at).unwrap();
            (found.unwrap().id, subject.unwrap())
        })
    };
    let before = picked(&mut shown);
    assert!(before[0] != before[1] && before[1] != before[2]);
    let data = Arc::clone(shown.view.data());
    let tray = data.meshes.iter().find(|m| m.id.instance == TRAY).unwrap();
    let surface = SurfaceMesh::divided(&data, tray.id, 2.0).unwrap();
    let scale = ColorScale::linear(-100.0, 100.0).unwrap();
    let mut layer = FieldLayer::new(&data, FieldInfo::default(), scale);
    let values: Vec<f32> = surface.points().map(|p| p[0] as f32).collect();
    layer
        .on(
            &data,
            &surface,
            SurfaceSamples::Vertices(Samples::new(values)),
        )
        .unwrap();
    shown.view.set_fields(vec![Arc::new(layer)]);
    assert_eq!(picked(&mut shown), before);
}

/// A plate of 100 by 100 by 1.6 mm with `rows` times `rows` round holes.
fn drilled(rows: u32) -> Scene3dData {
    let mut mesh = Mesh::new("drilled", 0);
    let mut rings = vec![rectangle(50.0, 50.0)];
    let step = 100.0 / f64::from(rows);
    for i in 0..rows * rows {
        let at = [i % rows, i / rows].map(|k| (f64::from(k) + 0.5) * step - 50.0);
        rings.push(circle(at, step / 4.0, 24));
    }
    mesh.prism(&rings, -0.8, 0.8);
    solid(vec![mesh])
}

/// The shapes that a frame adds to the picture.
fn painted(shown: &mut Shown) -> Vec<egui::Shape> {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        ..egui::RawInput::default()
    };
    let view = &mut shown.view;
    let out = shown.harness.ctx.run_ui(input, |ui| {
        view.show(ui, &BTreeSet::new());
    });
    out.shapes.into_iter().map(|s| s.shape).collect()
}

/// PV-ASM-7.2
#[test]
fn a_face_with_many_holes_is_painted_once_while_nothing_moves() {
    let mut scene = Scene3dData::default();
    (scene.append(&drilled(20), &place([0.0; 3]), 1, 0)).unwrap();
    let mut shown = Shown::new(scene);
    shown.view.set_assembly_editing(true);
    shown.select(1);
    shown.view.set_aligning(true).unwrap();
    let top = shown.level(1, 0.8, 1.0);
    let before = painted(&mut shown).len();
    shown.view.align_pick(top.id).unwrap();
    let fill = |shapes: &[egui::Shape]| {
        let largest = shapes.iter().filter_map(|s| match s {
            egui::Shape::Mesh(mesh) => Some(Arc::clone(mesh)),
            _ => None,
        });
        largest.max_by_key(|m| m.indices.len()).unwrap()
    };
    let one = painted(&mut shown);
    // One line around each hole and the four sides, and the box around what moves.
    assert_eq!(one.len() - before, 1 + 400 + 4 + 12);
    let face = fill(&one);
    // The corners of the plate and of its holes, each of them once.
    assert_eq!(face.vertices.len(), 4 + 400 * 24);
    assert!(face.indices.len() / 3 > 400 * 24);
    assert!(Arc::ptr_eq(&face, &fill(&painted(&mut shown))));
    shown.view.camera.distance *= 1.1;
    assert!(!Arc::ptr_eq(&face, &fill(&painted(&mut shown))));
}

/// PV-ASM-3.9, PV-ASM-7.4
#[test]
fn a_scene_made_of_the_one_shown_does_not_make_a_preview_the_start() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(LEFT);
    let start = shown.pose(LEFT);
    shown.view.set_aligning(true).unwrap();
    let bottom = shown.level(LEFT, -0.8, -1.0);
    let floor = shown.level(TRAY, 0.0, 1.0);
    shown.view.align_pick(bottom.id).unwrap();
    shown.view.align_pick(floor.id).unwrap();
    let there = shown.pose(LEFT);
    assert_ne!(there, start);
    let same = shown.view.data().filtered(|_| true);
    shown.view.set_data(Arc::new(same));
    assert_eq!(shown.pose(LEFT), there);
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.moving().unwrap().from, start);
    shown.key(Key::Escape);
    shown.view.set_aligning(false).unwrap();
    assert_eq!(shown.pose(LEFT), start);

    // The same while an arrow is dragged.
    let at = shown.handle(Handle::Move(Axis::Z));
    shown.press(at);
    shown.move_to(at + shown.way(Axis::Z) * 5.0);
    let there = shown.pose(LEFT);
    assert_ne!(there, start);
    let same = shown.view.data().filtered(|_| true);
    shown.view.set_data(Arc::new(same));
    assert_eq!(shown.frame().assembly, []);
    assert_eq!(shown.pose(LEFT), there, "the drag goes on");
    let events = shown.key(Key::Escape).assembly;
    let back = AssemblyEvent::Cancelled {
        instance: LEFT,
        pose: start,
    };
    assert_eq!(events.last(), Some(&back));
    assert_eq!(shown.pose(LEFT), start);

    // A scene that has it elsewhere decides.
    shown.release(at);
    shown.press(at);
    shown.move_to(at + shown.way(Axis::Z) * 5.0);
    let mut other = shown.view.data().filtered(|_| true);
    let elsewhere = Pose::at([-30.0, 30.0, 50.0]);
    other.set_instance_pose(LEFT, elsewhere).unwrap();
    shown.view.set_data(Arc::new(other));
    assert_eq!(shown.pose(LEFT), elsewhere);
}

/// PV-ASM-1.6
#[test]
fn arrows_come_back_with_an_undo_at_any_angle() {
    use ecad_egui::field::vectors::{VectorLayer, VectorPaint};
    use ecad_field::arrows::{ArrowLength, ArrowStyle, at_points};
    use ecad_field::{Basis, ColorScale, FieldInfo, Samples, SnapshotKey};
    let part = post();
    let style = ArrowStyle::new(ArrowLength::Direction, 2.0, 0.0);
    let up = Samples::new(vec![[0.0, 0.0, 1.0_f32]]);
    for degrees in 0..360 {
        let (s, c) = f64::from(degrees).to_radians().sin_cos();
        #[rustfmt::skip]
        let matrix = [
            c, s, 0.0, 0.0,
            -s, c, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            5.0, 0.0, 0.0, 1.0,
        ];
        let mut scene = Scene3dData::default();
        (scene.append(&part, &Transform::new(matrix).unwrap(), 1, 0)).unwrap();
        let made = at_points(&[[0.0; 3]], &up, &Basis::World, &style, None).unwrap();
        let paint = VectorPaint::Magnitude(ColorScale::linear(0.0, 1.0).unwrap());
        let now = SnapshotKey::default();
        let layer = VectorLayer::arrows(&scene, FieldInfo::default(), now, made, paint);
        let from = scene.instance_pose(1).unwrap();
        let mut view = Scene3dView::new(Arc::new(scene));
        view.set_vectors(vec![(Arc::new(layer), now)]);
        assert_eq!(view.outdated_vectors().count(), 0);
        view.set_instance_pose(1, Pose::at([1.0; 3])).unwrap();
        assert_eq!(view.outdated_vectors().count(), 1);
        view.set_instance_pose(1, from).unwrap();
        assert_eq!(view.outdated_vectors().count(), 0, "at {degrees} degrees");
    }
}

/// PV-ASM-5.4
#[test]
fn an_alignment_follows_shapes_that_the_host_gives_later() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(POST);
    let start = shown.pose(POST);
    let rim = |x: f64| SuppliedFeature {
        number: 3,
        kind: FeatureKind::Edge,
        shape: Shape::Circle {
            center: [x, 0.0, 0.0],
            axis: [0.0, 0.0, 1.0],
            radius: 1.6,
        },
        triangles: Vec::new(),
        outline: Vec::new(),
    };
    shown.view.supply_features(POST, vec![rim(0.0)]).unwrap();
    shown.view.set_aligning(true).unwrap();
    let own = shown.feature(POST, |f| f.certainty == Certainty::Exact);
    // The laminate and the plating around it have the same rim.
    let rims = shown.view.features(RIGHT).unwrap().into_iter();
    let mut rims = rims.filter(|f| {
        matches!(f.shape, Shape::Circle { center, .. }
            if length(sub(center, [45.0, 40.0, 0.8])) < 1e-3)
    });
    let hole = rims.next().unwrap();
    shown.view.align_pick(own.id).unwrap();
    shown.view.align_pick(hole.id).unwrap();
    close(shown.pose(POST).position, [45.0, 40.0, 0.8], NEAR);
    shown.view.supply_features(POST, vec![rim(1.0)]).unwrap();
    close(shown.pose(POST).position, [44.0, 40.0, 0.8], NEAR);

    // One that does not go with the target any more, and then none at all.
    let straight = SuppliedFeature {
        shape: Shape::Line {
            from: [0.0; 3],
            to: [1.0, 0.0, 0.0],
        },
        ..rim(0.0)
    };
    shown.view.supply_features(POST, vec![straight]).unwrap();
    let state = shown.view.align_state().unwrap();
    let AlignPicks::Both { result, .. } = state.picks else {
        panic!("both stay: {state:?}");
    };
    assert_eq!(result, Err(AssemblyError::Incompatible));
    assert_eq!(state.step(), AlignStep::Target, "it cannot be applied");
    assert_eq!(shown.pose(POST), start);
    assert_eq!(shown.view.apply_align(), result);
    shown.view.supply_features(POST, Vec::new()).unwrap();
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.picks, AlignPicks::None);
    assert_eq!(state.problem, Some(AssemblyError::Stale));
    assert_eq!(shown.pose(POST), start);
}

/// PV-ASM-3.6
#[test]
fn a_scene_without_some_of_its_parts_keeps_its_bounds_when_one_is_put_back() {
    let mut whole = assembly();
    let turned = Pose {
        position: [-30.0, 30.0, 0.0],
        rotation: [0.0, 0.0, 31.0],
    };
    whole.set_instance_pose(LEFT, turned).unwrap();
    let mut few = whole.filtered(|m| m.id.instance == POST);
    assert_eq!(few.bounds, whole.bounds);
    let start = few.instance_pose(POST).unwrap();
    for scene in [&mut few, &mut whole] {
        let away = Pose::at([50.0, -30.0, 40.0]);
        scene.set_instance_pose(POST, away).unwrap();
    }
    // The boxes of what is left out are those of its turned boxes, which can be larger.
    for k in 0..3 {
        assert!(few.bounds.0[k] <= whole.bounds.0[k] && few.bounds.1[k] >= whole.bounds.1[k]);
        assert!(few.bounds.0[k] > whole.bounds.0[k] - 10.0);
    }
    assert!((few.bounds.1[2] - 48.0).abs() < 1e-4);
    for scene in [&mut few, &mut whole] {
        scene.set_instance_pose(POST, start).unwrap();
    }
    assert_eq!(few.bounds, whole.bounds);
}

/// PV-ASM-7.3
#[test]
fn the_eligible_features_are_those_on_what_is_shown() {
    let mut shown = Shown::editing(Projection::Perspective);
    let laminate = |m: &ecad_egui::scene3d::CpuMesh| m.surface == Surface::Laminate;
    let on = shown.view.data().meshes.iter().find(|m| laminate(m));
    let on = on.unwrap().id;
    let given = |number, triangles| SuppliedFeature {
        number,
        kind: FeatureKind::Face,
        shape: Shape::Plane {
            point: [0.0; 3],
            normal: [0.0, 0.0, 1.0],
        },
        triangles,
        outline: Vec::new(),
    };
    // One on the laminate and one that is on no part.
    let supplied = vec![given(1, vec![(on, 0)]), given(2, Vec::new())];
    (shown.view.supply_features(on.instance, supplied)).unwrap();
    shown.select(TRAY);
    shown.view.set_aligning(true).unwrap();
    let floor = shown.level(TRAY, 0.0, 1.0);
    shown.view.align_pick(floor.id).unwrap();
    for show_board in [true, false] {
        shown.view.show_board = show_board;
        let mut expected = Vec::new();
        for instance in [LEFT, RIGHT, POST] {
            expected.extend(shown.view.features(instance).unwrap());
        }
        expected.retain(|f| {
            let is_board = match f.id.part {
                ecad_egui::assembly::FeaturePart::Supplied(number) => number == 1,
                // The post is no component either and is hidden with the boards.
                _ => f.id.mesh.component.is_none(),
            };
            let relation = Relation::Auto.between(&floor.shape, &f.shape);
            relation.is_ok() && (show_board || !is_board)
        });
        assert_eq!(shown.view.eligible_features().unwrap(), expected);
        let numbers = expected.iter().filter(|f| f.certainty == Certainty::Exact);
        assert_eq!(numbers.count(), if show_board { 2 } else { 1 });
    }
}
