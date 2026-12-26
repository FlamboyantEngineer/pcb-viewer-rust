//! The handles of a plane and of an instance in the 3D view, and who has a press of the pointer
//! (`specs/FIELDS-SECTIONS.md` 26, `specs/ASSEMBLY.md` 3).

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::assembly::{AssemblyError, AssemblyEvent, Axis, Handle, LengthStep, Pose, Snap};
use ecad_egui::scene3d::{Scene3dData, Scene3dEvents, Scene3dView, ViewPreset};
use ecad_egui::section::{Facing, SectionPlane};
use ecad_egui::{
    CubePlace, NavigationScheme, OrbitCamera, PlaneEvent, PlaneGrip, PlaneHandle, Projection,
    ViewCube,
};
use ecad_field::geometry::{V3, add, cross, dot, scaled, sub};
use ecad_field::{Plane, Transform};
use ecad_model::Board;
use egui::{CursorIcon, Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use fixture::Harness;
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, Scene};

const TURNS: [PlaneGrip; 2] = [PlaneGrip::TurnU, PlaneGrip::TurnV];
const FREE: Snap = Snap {
    length: LengthStep::Off,
    angle: None,
};

/// A block around the Z axis, from one height to another.
fn block(w: f64, d: f64, z0: f64, z1: f64) -> Scene3dData {
    let mut mesh = Mesh::new("block", 0);
    mesh.prism(&[vec![[-w, -d], [w, -d], [w, d], [-w, d]]], z0, z1);
    let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
    let scene = Scene {
        materials: vec![metal],
        meshes: vec![mesh],
        ..Scene::default()
    };
    Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels)
}

fn place(at: V3) -> Transform {
    Pose::at(at).transform().unwrap()
}

/// Two blocks, 1 on the left and 2 on the right.
fn pair() -> Scene3dData {
    let mut data = Scene3dData::default();
    for (instance, x) in [(1, -30.0), (2, 30.0)] {
        let at = place([x, 0.0, 0.0]);
        data.append(&block(20.0, 20.0, 0.0, 4.0), &at, instance, 0)
            .unwrap();
    }
    data
}

struct Shown {
    harness: Harness,
    view: Scene3dView,
    cursor: CursorIcon,
    /// All that was told of the plane.
    told: Vec<PlaneEvent>,
}

impl Shown {
    fn new(data: Scene3dData) -> Self {
        let mut shown = Self {
            harness: Harness::new(),
            view: Scene3dView::new(Arc::new(data)),
            cursor: CursorIcon::Default,
            told: Vec::new(),
        };
        shown.frame();
        shown
    }

    fn with_plane(data: Scene3dData, handle: PlaneHandle) -> Self {
        let mut shown = Self::new(data);
        shown.view.plane_handle = Some(handle);
        shown.frame();
        shown
    }

    /// Two blocks, of which the left one is selected.
    fn editing() -> Self {
        let mut shown = Self::new(pair());
        shown.view.set_assembly_editing(true);
        shown.view.select_instance(Some(1)).unwrap();
        shown.frame();
        shown
    }

    /// A frame of a host that does with the plane what it is told.
    fn frame(&mut self) -> Scene3dEvents {
        let mut events = Scene3dEvents::default();
        let (view, cursor) = (&mut self.view, &mut self.cursor);
        self.harness.frame_only(|ui| {
            events = view.show(ui, &BTreeSet::new());
            *cursor = ui.ctx().output(|o| o.cursor_icon);
        });
        for event in &events.plane {
            if let PlaneEvent::Previewed { plane, .. } | PlaneEvent::Cancelled { plane } = event
                && let Some(handle) = &mut self.view.plane_handle
            {
                handle.plane = *plane;
            }
        }
        self.told.extend(&events.plane);
        events
    }

    /// A frame of a host that shows something else.
    fn frame_without(&mut self) {
        self.harness.frame_only(|ui| {
            ui.label("something else");
        });
    }

    fn to(&mut self, at: Pos2) -> Scene3dEvents {
        self.harness.hover(at.x, at.y);
        self.frame()
    }

    fn button(&mut self, at: Pos2, button: PointerButton, pressed: bool) -> Scene3dEvents {
        self.harness.event(Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
        self.frame()
    }

    fn press(&mut self, at: Pos2) -> Scene3dEvents {
        self.to(at);
        self.button(at, PointerButton::Primary, true)
    }

    fn release(&mut self, at: Pos2) -> Scene3dEvents {
        self.button(at, PointerButton::Primary, false)
    }

    fn escape(&mut self) -> Scene3dEvents {
        self.harness.event(Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        self.frame()
    }

    fn seen(&self, p: V3) -> Pos2 {
        self.view.project(p.map(|v| v as f32)).unwrap()
    }

    fn plane(&self) -> Plane {
        self.view.plane_handle.unwrap().plane
    }

    fn grip(&self, grip: PlaneGrip) -> Pos2 {
        let at = self.view.plane_handle_position(grip);
        at.unwrap_or_else(|| panic!("no {grip:?} handle"))
    }

    /// Where the ray of a point of the screen meets a plane, and the cosine between the two.
    fn under(&self, at: Pos2, through: V3, normal: V3) -> (V3, f64) {
        let place = [(at.x - 400.0) / 400.0, (300.0 - at.y) / 300.0];
        let (from, way) = self.view.camera.ray(place, 800.0 / 600.0);
        let (from, way) = (from.map(f64::from), way.map(f64::from));
        let slant = dot(way, normal);
        let far = dot(sub(through, from), normal) / slant;
        (add(from, scaled(way, far)), slant)
    }

    /// Millimetres for a point of the screen at a place, by the camera alone.
    fn grain(&self, p: V3) -> f64 {
        let camera = &self.view.camera;
        let depth = if camera.projection == Projection::Parallel {
            f64::from(camera.distance)
        } else {
            let (eye, ahead) = camera.ray([0.0; 2], 1.0);
            dot(sub(p, eye.map(f64::from)), ahead.map(f64::from))
        };
        depth * (f64::from(camera.fov).to_radians() / 2.0).tan() * 2.0 / 600.0
    }
}

fn across(origin: V3, normal: V3) -> Plane {
    Plane::across(origin, normal).unwrap()
}

fn turned(v: V3, axis: V3, degrees: f64) -> V3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let along = scaled(axis, dot(v, axis) * (1.0 - cos));
    add(along, add(scaled(v, cos), scaled(cross(axis, v), sin)))
}

/// The angle in degrees between what two planes face.
fn between(a: &Plane, b: &Plane) -> f64 {
    let sine = cross(a.normal(), b.normal());
    let sine = dot(sine, sine).sqrt();
    sine.atan2(dot(a.normal(), b.normal())).to_degrees()
}

/// Numbers between two others that are the same in every run.
struct Dice(u64);

impl Dice {
    fn between(&mut self, low: f64, high: f64) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        low + (high - low) * (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn way(&mut self) -> V3 {
        loop {
            let v = [0; 3].map(|_| self.between(-1.0, 1.0));
            if (0.1..1.0).contains(&dot(v, v)) {
                return v;
            }
        }
    }

    /// A camera anywhere around the origin, often straight at a side of the cube, rolled in every third.
    fn camera(&mut self, k: u32) -> OrbitCamera {
        let mut camera = OrbitCamera::default();
        camera.distance = self.between(60.0, 600.0) as f32;
        camera.yaw = self.between(-180.0, 180.0) as f32;
        camera.pitch = self.between(-89.0, 89.0) as f32;
        if k.is_multiple_of(4) {
            let side = self.between(0.0, 6.0) as usize % 6;
            let sides = [
                CubePlace::RIGHT,
                CubePlace::LEFT,
                CubePlace::BACK,
                CubePlace::FRONT,
                CubePlace::TOP,
                CubePlace::BOTTOM,
            ];
            camera.look_from(sides[side]);
        }
        if k.is_multiple_of(3) {
            camera.roll = self.between(-180.0, 180.0) as f32;
        }
        if k.is_multiple_of(2) {
            camera.projection = Projection::Parallel;
        }
        // The middle is somewhere in the view and at another depth than the target.
        let depth = f64::from(camera.distance) * self.between(-0.5, 0.5);
        let (_, ahead) = camera.ray([0.0; 2], 1.0);
        let aside = self.way().map(|v| v * f64::from(camera.distance) * 0.12);
        camera.target = add(scaled(ahead.map(f64::from), depth), aside).map(|v| v as f32);
        camera
    }
}

/// PV-FIELD-26.5
#[test]
fn a_handle_that_turns_a_plane_stays_under_the_pointer_from_every_side() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut shown = Shown::new(block(30.0, 30.0, -30.0, 30.0));
    let mut seen = 0;
    for k in 0..300 {
        shown.view.restore_camera(dice.camera(k));
        let sides = [
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
            [1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
        ];
        let normal = if k % 5 < 2 {
            sides[k as usize / 5 % 4]
        } else {
            dice.way()
        };
        let start = across([0.0; 3], normal);
        for grip in TURNS {
            let handle = PlaneHandle {
                snap: FREE,
                ..PlaneHandle::turning(start)
            };
            shown.view.plane_handle = Some(handle);
            shown.frame();
            let Some(at) = shown.view.plane_handle_position(grip) else {
                continue;
            };
            seen += 1;
            let radius = 62.0 * shown.grain([0.0; 3]);
            let on = |shown: &Shown, plane: &Plane, degrees: f64| {
                let arm = if grip == PlaneGrip::TurnU {
                    plane.u()
                } else {
                    plane.v()
                };
                let (sin, cos) = degrees.to_radians().sin_cos();
                let way = add(scaled(arm, cos), scaled(plane.normal(), sin));
                shown.seen(scaled(way, radius))
            };
            let swings = [0, 45, -45, 30, -30, 60, -60, 180, 135, -135].map(f64::from);
            let mut swings = swings.into_iter();
            let swing = swings
                .find(|s| on(&shown, &start, *s).distance(at) < 0.5)
                .expect("the handle is on its circle");
            for by in [25.0, -25.0] {
                let to = on(&shown, &start, swing + by);
                shown.view.plane_handle = Some(handle);
                shown.press(at);
                shown.to(at + (to - at) * 0.5);
                shown.to(to);
                let off = shown.grip(grip).distance(to);
                let turned = between(&start, &shown.plane());
                assert!(
                    off < 12.0 && (5.0..45.0).contains(&turned),
                    "{k} {grip:?} by {by}: turned {turned}, {off} points off, {:?}",
                    shown.view.camera
                );
                assert!(shown.plane().distance([0.0; 3]).abs() < 1e-9);
                shown.release(to);
            }
        }
    }
    assert!(seen > 500, "{seen}");
}

/// PV-FIELD-26.4
#[test]
fn the_handle_that_moves_a_plane_stays_under_the_pointer_from_every_side() {
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    let mut shown = Shown::new(block(30.0, 30.0, -30.0, 30.0));
    let mut seen = 0;
    for k in 0..300 {
        shown.view.restore_camera(dice.camera(k));
        let start = across([0.0; 3], dice.way());
        let handle = PlaneHandle {
            turns: k % 7 < 4,
            ..PlaneHandle::new(start)
        };
        shown.view.plane_handle = Some(handle);
        shown.frame();
        let Some(at) = shown.view.plane_handle_position(PlaneGrip::Move) else {
            continue;
        };
        // Where the handle is not in the middle its line has nearly the same way.
        let step = scaled(start.normal(), shown.grain([0.0; 3]));
        let way = shown.seen(step) - shown.seen([0.0; 3]);
        if way.length() < 0.5 {
            continue;
        }
        seen += 1;
        let to = at + way.normalized() * dice.between(-60.0, 60.0) as f32;
        shown.press(at);
        shown.to(at + (to - at) * 0.5);
        shown.to(to);
        let now = shown.grip(PlaneGrip::Move);
        let off = (now - to).dot(way.normalized()).abs();
        assert!(off < 6.0, "{k}: {now:?} is not {to:?}");
        shown.release(to);
    }
    assert!(seen > 150, "{seen}");
}

/// PV-ASM-3.3
#[test]
fn a_handle_of_an_instance_stays_under_the_pointer_from_every_side() {
    let mut dice = Dice(0x1234_5678_9abc_def1);
    let mut seen = 0;
    for k in 0..60 {
        let camera = dice.camera(k);
        for handle in Handle::ALL {
            let mut shown = Shown::editing();
            shown.view.restore_camera(camera);
            shown.view.assembly.snap = FREE;
            shown.view.set_pivot(1, [30.0, 0.0, 0.0]).unwrap();
            shown.frame();
            let Some(at) = shown.view.handle_position(handle) else {
                continue;
            };
            let pivot = shown.view.pivot(1).unwrap();
            let grain = shown.grain(pivot);
            let to = match handle {
                Handle::Move(axis) => {
                    let step = scaled(axis.direction(), grain);
                    let way = shown.seen(add(pivot, step)) - shown.seen(pivot);
                    if way.length() < 0.3 {
                        continue;
                    }
                    at + way.normalized() * 40.0
                }
                // 25 degrees on, round the pivot.
                Handle::Turn(axis) => {
                    let (place, slant) = shown.under(at, pivot, axis.direction());
                    if slant.abs() < 0.2 {
                        continue;
                    }
                    let to = turned(sub(place, pivot), axis.direction(), 25.0);
                    shown.seen(add(pivot, to))
                }
                _ => panic!("no way is known for {handle:?}"),
            };
            shown.press(at);
            shown.to(at + (to - at) * 0.5);
            shown.to(to);
            let travel = shown.view.drag_state().unwrap().travel;
            seen += 1;
            match handle {
                Handle::Move(_) => {
                    let now = shown.view.handle_position(handle);
                    let off = now.map_or(0.0, |now| now.distance(to));
                    assert!(off < 8.0, "{k} {handle:?}: {off} points off");
                }
                _ => {
                    assert!((travel - 25.0).abs() < 0.2, "{k} {handle:?}: {travel}");
                }
            }
            shown.release(to);
        }
    }
    assert!(seen > 200, "{seen}");
}

/// PV-FIELD-26.4, PV-FIELD-26.5
#[test]
fn a_long_drag_has_even_steps_wherever_the_plane_is_seen_from() {
    for projection in [Projection::Perspective, Projection::Parallel] {
        // A level plane from above, by the handle in its middle and by the one at a side.
        for turns in [true, false] {
            let start = across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
            let mut shown = Shown::new(block(50.0, 40.0, -1.0, 3.0));
            shown.view.camera.preset(ViewPreset::Top);
            shown.view.camera.projection = projection;
            shown.view.plane_handle = Some(PlaneHandle {
                turns,
                ..PlaneHandle::new(start)
            });
            shown.frame();
            let at = shown.grip(PlaneGrip::Move);
            shown.press(at);
            let mut before = shown.plane().origin()[2];
            for k in 1..=26_u8 {
                shown.to(at - vec2(0.0, 10.0 * f32::from(k)));
                let now = shown.plane().origin()[2];
                let step = now - before;
                assert!((1.0..20.0).contains(&step.abs()), "{k}: {before} to {now}");
                before = now;
            }
        }
        // An upright plane from above: along the arc, which is seen from its edge.
        let start = across([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let mut shown = Shown::new(block(50.0, 40.0, -1.0, 3.0));
        shown.view.camera.preset(ViewPreset::Top);
        shown.view.camera.projection = projection;
        shown.view.plane_handle = Some(PlaneHandle {
            snap: FREE,
            ..PlaneHandle::turning(start)
        });
        shown.frame();
        let level = TURNS.map(|grip| (grip, shown.grip(grip)));
        let middle = shown.grip(PlaneGrip::Move);
        let (_, at) = level
            .into_iter()
            .find(|(_, at)| (at.y - middle.y).abs() < 1.0)
            .expect("the arc is a level line");
        shown.press(at);
        let mut before = shown.plane();
        for k in 1..=20_u8 {
            shown.to(at + vec2(10.0 * f32::from(k), 0.0));
            let step = between(&before, &shown.plane());
            assert!((8.0..20.0).contains(&step), "{k}: {step}");
            before = shown.plane();
        }
        // Across the arc nothing is meant.
        shown.to(at + vec2(200.0, 150.0));
        assert!(between(&before, &shown.plane()) < 1e-3);
    }
}

/// PV-FIELD-26.5
#[test]
fn the_handles_of_a_plane_have_one_size_at_every_depth() {
    let mut shown = Shown::with_plane(
        block(200.0, 40.0, -1.0, 3.0),
        PlaneHandle::turning(across([0.0, 0.0, 1.0], [1.0, 0.0, 0.0])),
    );
    // Close to the near end of a long scene, with the plane far behind it.
    let mut camera = OrbitCamera::default();
    camera.target = [180.0, 0.0, 2.0];
    camera.yaw = 10.0;
    camera.pitch = 12.0;
    camera.distance = 25.0;
    shown.view.restore_camera(camera);
    shown.frame();
    let middle = shown.grip(PlaneGrip::Move);
    for grip in TURNS {
        let away = shown.grip(grip).distance(middle);
        assert!((38.0..70.0).contains(&away), "{grip:?}: {away}");
    }
    // Without the turning there is only the one that moves.
    shown.view.plane_handle = Some(PlaneHandle::new(shown.plane()));
    shown.frame();
    assert_eq!(
        TURNS.map(|g| shown.view.plane_handle_position(g)),
        [None; 2]
    );
    shown.view.plane_handle = Some(PlaneHandle::turning(shown.plane()));
    shown.frame();
    // The middle one moves it.
    let way = shown.seen([10.0, 0.0, 1.0]) - shown.seen([0.0, 0.0, 1.0]);
    shown.press(middle);
    shown.to(middle + way.normalized() * 20.0);
    // It may snap within 7 points of where it is, far behind what the camera looks at.
    let (told, grain) = (shown.told.last().copied(), shown.grain([0.0, 0.0, 1.0]));
    let Some(PlaneEvent::Previewed { reach, .. }) = told else {
        panic!("{told:?}");
    };
    assert!((reach / grain - 7.0).abs() < 0.1, "{}", reach / grain);
    let moved = shown.plane();
    assert!(moved.origin()[0].abs() > 1.0);
    assert!(between(&moved, &across([0.0; 3], [1.0, 0.0, 0.0])) < 1e-9);
}

/// PV-FIELD-26.5
#[test]
fn a_plane_with_its_middle_out_of_view_has_its_handles_at_a_side() {
    let mut shown = Shown::with_plane(
        block(200.0, 40.0, -1.0, 3.0),
        PlaneHandle::turning(across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0])),
    );
    let mut camera = OrbitCamera::default();
    camera.target = [200.0, 0.0, 1.0];
    camera.yaw = 0.0;
    camera.pitch = 60.0;
    camera.distance = 60.0;
    shown.view.restore_camera(camera);
    shown.frame();
    let view = Rect::from_min_max(Pos2::ZERO, pos2(800.0, 600.0));
    let middle = shown.view.project([0.0, 0.0, 1.0]);
    assert!(!middle.is_some_and(|at| view.contains(at)));
    let at = shown.grip(PlaneGrip::Move);
    assert!(view.shrink(20.0).contains(at), "{at}");
    // It moves the plane from there too.
    shown.press(at);
    shown.to(at - vec2(0.0, 30.0));
    assert!(shown.plane().origin()[2] > 1.5);
}

/// PV-FIELD-26.6
#[test]
fn a_turn_there_and_back_ends_exactly_where_it_began() {
    let start = across([12.0, 7.0, 8.0], [0.0, 0.0, 1.0]);
    let mut shown = Shown::with_plane(block(50.0, 40.0, -1.0, 9.0), PlaneHandle::turning(start));
    let mut section = SectionPlane::of(&start);
    for keeps_section in [false, true] {
        for grip in TURNS {
            shown.view.plane_handle = Some(PlaneHandle::turning(start));
            shown.frame();
            let (at, to) = (shown.grip(grip), shown.grip(grip) - vec2(0.0, 45.0));
            let mut turn = |shown: &mut Shown, from: Pos2, to: Pos2, is_back: bool| {
                shown.told.clear();
                shown.press(from);
                // On from there until the plane is level again, or all the way.
                let mut to = to;
                for k in 1..=60_u8 {
                    if is_back {
                        to = from + (at - from) * (f32::from(k) / 40.0);
                    }
                    shown.to(to);
                    if !is_back || between(&start, &shown.plane()) < 1e-3 {
                        break;
                    }
                }
                let held = shown.grip(PlaneGrip::Move);
                shown.release(to);
                for event in &shown.told {
                    section.follow(event, &[]);
                }
                if keeps_section {
                    let plane = section.plane().unwrap();
                    shown.view.plane_handle = Some(PlaneHandle::turning(plane));
                }
                shown.frame();
                // The handles stay where they are when it is let go.
                assert!(shown.grip(PlaneGrip::Move).distance(held) < 0.5);
            };
            turn(&mut shown, at, to, false);
            let half = shown.plane();
            assert!(between(&start, &half) > 10.0, "{grip:?}");
            let near = TURNS.map(|g| shown.grip(g).distance(to));
            let taken = if near[0] < near[1] {
                TURNS[0]
            } else {
                TURNS[1]
            };
            assert!(near[0].min(near[1]) < 30.0, "{near:?}");
            let from = shown.grip(taken);
            turn(&mut shown, from, at, true);
            if keeps_section {
                assert_eq!(section, SectionPlane::of(&start));
            } else {
                assert_eq!(shown.plane(), start, "{grip:?}");
            }
        }
    }
}

/// PV-FIELD-26.6
#[test]
fn a_drag_of_a_plane_begins_and_ends_once() {
    let start = across([12.0, 7.0, 1.0], [0.3, -0.5, 0.8]);
    let mut shown = Shown::with_plane(block(50.0, 40.0, -1.0, 3.0), PlaneHandle::turning(start));
    for grip in [PlaneGrip::Move, PlaneGrip::TurnU, PlaneGrip::TurnV] {
        for ends_with_escape in [false, true] {
            shown.view.plane_handle = Some(PlaneHandle::turning(start));
            shown.frame();
            shown.told.clear();
            let (at, camera) = (shown.grip(grip), shown.view.camera);
            shown.press(at);
            shown.to(at + vec2(9.0, -30.0));
            // While the hand rests there is nothing new.
            assert_eq!(shown.frame().plane, []);
            if ends_with_escape {
                assert_eq!(
                    shown.escape().plane,
                    [PlaneEvent::Cancelled { plane: start }]
                );
                assert_eq!(shown.plane(), start);
                // The rest of the way is nobody's.
                assert_eq!(shown.to(at + vec2(90.0, 40.0)).plane, []);
                assert_eq!(shown.release(at + vec2(90.0, 40.0)).plane, []);
            } else {
                // What is moved in the frame in which it is let go counts too.
                shown.harness.hover(at.x + 20.0, at.y - 70.0);
                shown.release(at + vec2(20.0, -70.0));
                let to = shown.plane();
                let end = shown.told.last();
                assert_eq!(end, Some(&PlaneEvent::Committed { from: start, to }));
                assert_ne!(to, start);
                if grip != PlaneGrip::Move {
                    let turned = between(&start, &to);
                    let steps = turned / 5.0;
                    assert!((steps - steps.round()).abs() < 1e-6, "{turned}");
                }
            }
            assert_eq!(shown.told[0], PlaneEvent::Began);
            let is_preview = |e: &&PlaneEvent| matches!(e, PlaneEvent::Previewed { .. });
            let previews = shown.told.iter().filter(is_preview).count();
            assert_eq!(previews, shown.told.len() - 2, "{:?}", shown.told);
            assert_eq!(shown.view.camera, camera);
        }
        // Taken and let go, it is the very same plane.
        shown.view.plane_handle = Some(PlaneHandle::turning(start));
        shown.frame();
        let at = shown.grip(grip);
        shown.told.clear();
        shown.press(at);
        shown.to(at + vec2(30.0, 40.0));
        shown.to(at);
        shown.release(at);
        assert_eq!(shown.plane(), start);
        let end = shown.told.last();
        assert_eq!(end, Some(&PlaneEvent::Cancelled { plane: start }));
    }
    // The host ends one, by a call or by taking the plane away.
    for is_call in [true, false] {
        shown.view.plane_handle = Some(PlaneHandle::turning(start));
        shown.frame();
        let at = shown.grip(PlaneGrip::Move);
        shown.press(at);
        shown.to(at - vec2(0.0, 40.0));
        if is_call {
            shown.view.cancel_gesture();
        } else {
            shown.view.plane_handle = None;
        }
        let told = shown.frame().plane;
        assert_eq!(told, [PlaneEvent::Cancelled { plane: start }]);
        shown.release(at);
    }
}

/// PV-FIELD-26.7
#[test]
fn the_wheel_and_the_other_buttons_over_a_plane_handle_are_the_cameras() {
    let start = across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
    let mut shown = Shown::with_plane(block(50.0, 40.0, -1.0, 3.0), PlaneHandle::turning(start));
    shown.view.navigation = NavigationScheme::SolidWorks;
    for grip in [PlaneGrip::Move, PlaneGrip::TurnU, PlaneGrip::TurnV] {
        let (at, camera) = (shown.grip(grip), shown.view.camera);
        shown.to(at);
        assert_eq!(shown.cursor, CursorIcon::Grab);
        shown.button(at, PointerButton::Middle, true);
        shown.to(at + vec2(0.0, -10.0));
        shown.to(at + vec2(30.0, -40.0));
        assert_ne!(shown.view.camera, camera);
        // Not even a press of the primary button takes a handle out of the camera's drag.
        let on = shown.grip(grip);
        shown.to(on);
        shown.button(on, PointerButton::Primary, true);
        shown.button(on, PointerButton::Primary, false);
        shown.button(on, PointerButton::Middle, false);
        assert_eq!(shown.told, []);
        let (at, distance) = (shown.grip(grip), shown.view.camera.distance);
        shown.to(at);
        shown.harness.zoom(1.25);
        shown.frame();
        assert!(shown.view.camera.distance < distance);
    }
}

/// PV-ASM-3.6, PV-FIELD-26.7
#[test]
fn a_drag_goes_on_when_the_pointer_comes_back_to_the_window() {
    let start = across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
    let mut shown = Shown::with_plane(block(50.0, 40.0, -1.0, 3.0), PlaneHandle::turning(start));
    let at = shown.grip(PlaneGrip::Move);
    shown.press(at);
    shown.to(at - vec2(0.0, 20.0));
    let before = shown.plane();
    shown.harness.event(Event::PointerGone);
    shown.frame();
    shown.frame();
    shown.to(at - vec2(0.0, 60.0));
    assert!(shown.plane().origin()[2] > before.origin()[2] + 1.0);
    assert!(matches!(
        shown.release(at - vec2(0.0, 60.0)).plane[..],
        [PlaneEvent::Committed { .. }]
    ));
}

/// PV-ASM-3.6, PV-FIELD-26.7
#[test]
fn a_drag_is_cancelled_when_the_view_is_away_or_the_window_loses_the_focus() {
    for loses_focus in [true, false] {
        for is_down_after in [true, false] {
            // An instance.
            let mut shown = Shown::editing();
            let pose = shown.view.data().instance_pose(1).unwrap();
            let at = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
            shown.press(at);
            shown.to(at + vec2(30.0, 0.0));
            assert_ne!(shown.view.data().instance_pose(1), Some(pose));
            let interrupt = |shown: &mut Shown| {
                if loses_focus {
                    shown.harness.event(Event::WindowFocused(false));
                } else {
                    shown.frame_without();
                }
                shown.harness.hover(700.0, 500.0);
                if !is_down_after {
                    shown.harness.primary(700.0, 500.0, false);
                }
                if !loses_focus {
                    shown.frame_without();
                }
            };
            interrupt(&mut shown);
            let camera = shown.view.camera;
            let events = shown.frame().assembly;
            assert_eq!(events, [AssemblyEvent::Cancelled { instance: 1, pose }]);
            assert_eq!(shown.view.data().instance_pose(1), Some(pose));
            shown.to(pos2(600.0, 400.0));
            shown.release(pos2(600.0, 400.0));
            assert_eq!(shown.view.camera, camera, "the rest is nobody's");
            // The next press is a new one.
            let at = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
            assert_eq!(shown.press(at).assembly.len(), 1);

            // A plane.
            let start = across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
            let mut shown =
                Shown::with_plane(block(50.0, 40.0, -1.0, 3.0), PlaneHandle::turning(start));
            let at = shown.grip(PlaneGrip::Move);
            shown.press(at);
            shown.to(at - vec2(0.0, 30.0));
            interrupt(&mut shown);
            let told = shown.frame().plane;
            assert_eq!(told, [PlaneEvent::Cancelled { plane: start }]);
        }
    }
}

/// PV-ASM-3.6
#[test]
fn a_drag_ends_where_the_button_was_let_go() {
    let hurry = |shown: &mut Shown, at: Pos2, then: Pos2, presses: bool| {
        shown.harness.primary(at.x, at.y, false);
        shown.harness.hover(then.x, then.y);
        if presses {
            shown.harness.primary(then.x, then.y, true);
        }
        shown.frame()
    };
    for presses in [false, true] {
        let mut shown = Shown::editing();
        let at = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
        shown.press(at);
        let to = at + vec2(40.0, 0.0);
        shown.to(to);
        let there = shown.view.data().instance_pose(1).unwrap();
        let from = Pose::at([-30.0, 0.0, 0.0]);
        let committed = AssemblyEvent::Committed {
            instance: 1,
            from,
            to: there,
        };
        // The hand is on its way to something else before the frame is over.
        let then = shown.view.handle_position(Handle::Move(Axis::Y)).unwrap();
        let events = hurry(&mut shown, to, then, presses).assembly;
        assert_eq!(events, [committed]);
        shown.to(then + vec2(0.0, 50.0));
        assert_eq!(shown.view.data().instance_pose(1), Some(there));

        // The whole way in the frame of its end counts too.
        let mut quick = Shown::editing();
        quick.press(at);
        let events = hurry(&mut quick, to, then, presses).assembly;
        assert!(events.contains(&committed), "{events:?}");

        let start = across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
        let mut shown = Shown::with_plane(block(50.0, 40.0, -1.0, 3.0), PlaneHandle::new(start));
        let at = shown.grip(PlaneGrip::Move);
        shown.press(at);
        let to = at - vec2(0.0, 30.0);
        shown.to(to);
        let there = shown.plane();
        assert_ne!(there, start);
        let told = hurry(&mut shown, to, pos2(20.0, 20.0), presses).plane;
        let (from, to) = (start, there);
        assert_eq!(told, [PlaneEvent::Committed { from, to }]);
    }
}

/// What the host does to the camera while something is in the hand.
fn camera_changes() -> [fn(&mut Scene3dView); 4] {
    [
        |view| {
            let mut camera = view.camera;
            camera.yaw += 50.0;
            camera.pitch = 30.0;
            camera.distance *= 1.7;
            camera.target[0] += 15.0;
            view.restore_camera(camera);
        },
        |view| {
            view.camera.projection = match view.camera.projection {
                Projection::Parallel => Projection::Perspective,
                Projection::Perspective => Projection::Parallel,
            };
        },
        |view| {
            let mut goal = view.camera;
            goal.projection = Projection::Parallel;
            goal.preset(ViewPreset::Top);
            view.glide_to(goal);
        },
        // The line of X points at the eye.
        |view| {
            view.camera.look_from(CubePlace::RIGHT);
        },
    ]
}

/// PV-ASM-3.6
#[test]
fn a_part_in_the_hand_stays_where_it_is_when_the_host_moves_the_camera() {
    for (k, change) in camera_changes().into_iter().enumerate() {
        for handle in Handle::ALL {
            let mut shown = Shown::editing();
            shown.view.assembly.snap = FREE;
            shown.frame();
            let at = shown.view.handle_position(handle).unwrap();
            shown.press(at);
            let to = at + vec2(30.0, -12.0);
            shown.to(to);
            let pose = |shown: &Shown| shown.view.data().instance_pose(1).unwrap();
            let travel = |shown: &Shown| shown.view.drag_state().unwrap().travel;
            let (there, before) = (pose(&shown), travel(&shown));
            assert!(before.abs() > 1.0, "{k} {handle:?}: {before}");
            change(&mut shown.view);
            for _ in 0..2 {
                assert_eq!(shown.frame().assembly, [], "{k} {handle:?}");
                assert_eq!(pose(&shown), there);
            }
            // From there on it follows the hand, a little for a little.
            let (mut last, mut most) = (before, 0.0_f64);
            for step in 1..=10_u8 {
                shown.to(to - vec2(1.0, 1.0) * f32::from(step));
                let now = travel(&shown);
                assert!((now - last).abs() < 15.0, "{k} {handle:?}: {last} {now}");
                most = most.max((now - before).abs());
                last = now;
            }
            assert!(most > 0.1, "{k} {handle:?} stands still");
            shown.escape();
            assert_eq!(pose(&shown), Pose::at([-30.0, 0.0, 0.0]));
        }
    }
}

/// PV-ASM-3.6, PV-FIELD-26.4
#[test]
fn a_plane_in_the_hand_stays_where_it_is_when_the_host_moves_the_camera() {
    let start = across([0.0, 0.0, 1.0], [0.3, 0.2, 1.0]);
    for (k, change) in camera_changes().into_iter().enumerate() {
        for grip in [PlaneGrip::Move, PlaneGrip::TurnU, PlaneGrip::TurnV] {
            let handle = PlaneHandle {
                snap: FREE,
                ..PlaneHandle::turning(start)
            };
            let mut shown = Shown::with_plane(block(50.0, 40.0, -1.0, 3.0), handle);
            let at = shown.grip(grip);
            shown.press(at);
            let to = at + vec2(20.0, 20.0);
            shown.to(to);
            let there = shown.plane();
            assert_ne!(there, start);
            change(&mut shown.view);
            for _ in 0..2 {
                assert_eq!(shown.frame().plane, [], "{k} {grip:?}");
            }
            let mut last = there;
            for step in 1..=10_u8 {
                shown.to(to - vec2(1.0, 1.0) * f32::from(step));
                let now = shown.plane();
                let moved = (now.distance(last.origin()))
                    .abs()
                    .max(between(&now, &last));
                assert!(moved < 10.0, "{k} {grip:?}: {moved}");
                last = now;
            }
            assert_ne!(last, there, "{k} {grip:?} stands still");
        }
    }
}

/// PV-ASM-3.6, PV-ASM-3.8
#[test]
fn a_part_in_the_hand_goes_back_when_a_plane_takes_the_place_of_its_handles() {
    let mut shown = Shown::editing();
    let pose = shown.view.data().instance_pose(1).unwrap();
    let at = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
    shown.press(at);
    shown.to(at + vec2(40.0, 0.0));
    // A plane with one handle leaves it in the hand.
    let plane = across([0.0; 3], [1.0, 0.0, 0.0]);
    shown.view.plane_handle = Some(PlaneHandle::new(plane));
    assert_eq!(shown.frame().assembly, []);
    assert!(shown.view.drag_state().is_some());
    shown.view.plane_handle = Some(PlaneHandle::turning(plane));
    let events = shown.to(at + vec2(60.0, 0.0)).assembly;
    assert_eq!(events, [AssemblyEvent::Cancelled { instance: 1, pose }]);
    assert_eq!(shown.view.data().instance_pose(1), Some(pose));
    assert_eq!(shown.release(at).assembly, []);
}

/// PV-ASM-3.8
#[test]
fn a_part_that_is_locked_in_the_hand_goes_back() {
    let mut shown = Shown::editing();
    let pose = shown.view.data().instance_pose(1).unwrap();
    let at = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
    shown.press(at);
    shown.to(at + vec2(40.0, 0.0));
    // Another one that is locked is no matter.
    shown.view.assembly.locked.insert(2);
    assert_eq!(shown.frame().assembly, []);
    shown.view.assembly.locked.insert(1);
    let events = shown.to(at + vec2(60.0, 0.0)).assembly;
    assert_eq!(events, [AssemblyEvent::Cancelled { instance: 1, pose }]);
    assert_eq!(shown.view.data().instance_pose(1), Some(pose));
    assert_eq!(shown.release(at).assembly, []);
}

/// PV-ASM-3.6
#[test]
fn the_rest_of_a_drag_is_nobodys_when_editing_is_turned_off() {
    let mut shown = Shown::editing();
    let at = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
    shown.press(at);
    shown.to(at + vec2(10.0, 0.0));
    let camera = shown.view.camera;
    shown.view.set_assembly_editing(false);
    shown.to(at + vec2(40.0, 0.0));
    let last = shown.release(at + vec2(80.0, 0.0));
    assert_eq!((shown.view.camera, last.clicked), (camera, None));
    // The next press turns the view.
    shown.press(at);
    shown.to(at + vec2(40.0, 20.0));
    assert_ne!(shown.view.camera, camera);
}

/// PV-ASM-3.4
#[test]
fn what_lies_over_a_handle_has_the_press() {
    let mut shown = Shown::editing();
    shown.view.view_cube = Some(ViewCube::default());
    shown.frame();
    let cube = shown
        .view
        .view_cube_position(CubePlace::new(1, -1, 1).unwrap())
        .unwrap();
    let mut under = None;
    'search: for x in -40..60 {
        for y in -20..60 {
            let pivot = [f64::from(x) * 2.0 + 30.0, f64::from(y) * 2.0, 0.0];
            shown.view.set_pivot(1, pivot).unwrap();
            for handle in Handle::ALL {
                let at = shown.view.handle_position(handle);
                if let Some(at) = at.filter(|at| at.distance(cube) < 8.0) {
                    under = Some(at);
                    break 'search;
                }
            }
        }
    }
    let at = under.expect("a handle under the cube");
    let pose = shown.view.data().instance_pose(1);
    let camera = shown.view.camera;
    let mut told = shown.press(at).assembly;
    told.extend(shown.to(at + vec2(3.0, 3.0)).assembly);
    told.extend(shown.release(at + vec2(3.0, 3.0)).assembly);
    shown.frame();
    assert_eq!(told, []);
    assert_eq!(shown.view.data().instance_pose(1), pose);
    for _ in 0..60 {
        shown.frame();
    }
    assert_ne!(shown.view.camera, camera, "the cube was clicked");

    // A button of the host over the view.
    let start = across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
    let mut shown = Shown::with_plane(block(50.0, 40.0, -1.0, 3.0), PlaneHandle::turning(start));
    let at = shown.grip(PlaneGrip::Move);
    let (mut clicks, mut told) = (0, Vec::new());
    for step in 0..5_u8 {
        match step {
            1 => shown.harness.hover(at.x, at.y),
            2 => shown.harness.primary(at.x, at.y, true),
            3 => shown.harness.hover(at.x + 2.0, at.y - 3.0),
            4 => shown.harness.primary(at.x + 2.0, at.y - 3.0, false),
            _ => {}
        }
        let view = &mut shown.view;
        shown.harness.frame_only(|ui| {
            told.extend(view.show(ui, &BTreeSet::new()).plane);
            let area = Rect::from_center_size(at, vec2(40.0, 40.0));
            if ui.put(area, egui::Button::new("Host")).clicked() {
                clicks += 1;
            }
        });
    }
    assert_eq!((clicks, told), (1, vec![]));
}

/// PV-FIELD-26.7
#[test]
fn a_plane_has_no_handles_while_faces_are_chosen() {
    let mut shown = Shown::new(pair());
    shown.view.camera.preset(ViewPreset::Top);
    shown.view.set_assembly_editing(true);
    // Its middle is over a face of the left block.
    let plane = across([-30.0, 0.0, 2.0], [1.0, 0.0, 0.0]);
    shown.view.plane_handle = Some(PlaneHandle::turning(plane));
    shown.frame();
    let at = shown.grip(PlaneGrip::Move);
    shown.view.set_aligning(true).unwrap();
    shown.frame();
    assert_eq!(shown.view.plane_handle_position(PlaneGrip::Move), None);
    shown.press(at);
    shown.release(at);
    let moving = shown.view.align_state().unwrap().moving().unwrap();
    assert_eq!(moving.instance, 1);
    assert_eq!(shown.told, []);
    shown.view.set_aligning(false).unwrap();
    shown.view.set_measuring(true);
    shown.frame();
    assert_eq!(shown.view.plane_handle_position(PlaneGrip::Move), None);
    shown.view.set_measuring(false);
    shown.frame();
    assert!(shown.view.plane_handle_position(PlaneGrip::Move).is_some());
}

/// PV-FIELD-26.3, PV-FIELD-26.5
#[test]
fn a_section_goes_along_with_the_handles_that_turn_it() {
    for facing in [Facing::Xy, Facing::Xz, Facing::Yz] {
        let scene = block(30.0, 30.0, -30.0, 30.0);
        let start = SectionPlane {
            facing,
            offset: 2.0,
            reversed: false,
        };
        let handle = PlaneHandle::turning(start.plane().unwrap());
        let mut shown = Shown::with_plane(scene, handle);
        for grip in TURNS {
            let mut section = start;
            shown.view.plane_handle = Some(handle);
            shown.frame();
            let at = shown.grip(grip);
            shown.told.clear();
            shown.press(at);
            for k in 1..=4_u8 {
                shown.to(at + vec2(15.0, -15.0) * f32::from(k));
                for event in std::mem::take(&mut shown.told) {
                    section.follow(&event, &[]);
                }
                // The host shows its section, whose axes may be others.
                let mine = section.plane().unwrap();
                assert!(between(&mine, &shown.plane()) < 1e-6);
                assert!(mine.distance(shown.plane().origin()).abs() < 1e-6);
                shown.view.plane_handle = Some(PlaneHandle::turning(mine));
            }
            assert_ne!(section, start);
            shown.escape();
            for event in std::mem::take(&mut shown.told) {
                section.follow(&event, &[]);
            }
            assert_eq!(section, start);
            shown.release(at);
        }
    }
}

/// PV-FIELD-26.1
#[test]
fn a_section_through_the_middle_opens_the_scene_for_the_eye() {
    let scene = block(30.0, 20.0, 0.0, 8.0);
    let mut camera = OrbitCamera::default();
    for (yaw, pitch) in [(-60.0, 30.0), (120.0, 30.0), (20.0, -50.0)] {
        (camera.yaw, camera.pitch) = (yaw, pitch);
        let ahead = camera.ray([0.0; 2], 1.0).1.map(f64::from);
        for facing in [Facing::Xy, Facing::Xz, Facing::Yz] {
            let section = SectionPlane::through_middle(facing, &scene, &camera);
            let plane = section.plane().unwrap();
            assert!(plane.distance([0.0, 0.0, 4.0]).abs() < 1e-6);
            assert!(dot(plane.normal(), ahead) < 0.0, "{facing:?} {yaw}");
        }
    }
}

/// PV-FIELD-26.7
#[test]
fn two_views_side_by_side_have_handles_of_their_own() {
    let start = across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
    let mut views = [0; 2].map(|_| {
        let mut view = Scene3dView::new(Arc::new(block(50.0, 40.0, -1.0, 3.0)));
        view.plane_handle = Some(PlaneHandle::turning(start));
        view
    });
    let mut harness = Harness::new();
    let show = |views: &mut [Scene3dView; 2], harness: &mut Harness| {
        let mut told = [0; 2];
        harness.frame_only(|ui| {
            ui.columns(2, |columns| {
                for ((view, ui), told) in views.iter_mut().zip(columns).zip(&mut told) {
                    *told = view.show(ui, &BTreeSet::new()).plane.len();
                }
            });
        });
        told
    };
    show(&mut views, &mut harness);
    show(&mut views, &mut harness);
    for k in [0, 1] {
        let at = views[k].plane_handle_position(PlaneGrip::Move).unwrap();
        harness.hover(at.x, at.y);
        show(&mut views, &mut harness);
        harness.primary(at.x, at.y, true);
        show(&mut views, &mut harness);
        harness.hover(at.x, at.y - 30.0);
        let told = show(&mut views, &mut harness);
        assert!(told[k] == 1 && told[1 - k] == 0, "{told:?}");
        harness.primary(at.x, at.y - 30.0, false);
        show(&mut views, &mut harness);
    }
}

/// PV-ASM-3.3
#[test]
fn a_pivot_belongs_to_its_part_and_goes_with_it() {
    let mut scene = pair();
    scene.set_instance_pivot(1, [6.0, 6.0, 8.0]).unwrap();
    let mut view = Scene3dView::new(Arc::new(scene.clone()));
    assert_eq!(view.pivot(1), Some([-24.0, 6.0, 8.0]));
    view.set_data(Arc::new(scene.filtered(|_| true)));
    assert_eq!(view.pivot(1), Some([-24.0, 6.0, 8.0]));
    view.set_assembly_editing(true);
    view.set_assembly_editing(false);
    assert_eq!(view.pivot(1), Some([-24.0, 6.0, 8.0]));
    // Another part with the same number has one of its own.
    view.set_data(Arc::new(pair()));
    assert_eq!(view.pivot(1), Some([-30.0, 0.0, 0.0]));
    let refused = [
        (7, [0.0; 3], AssemblyError::UnknownInstance),
        (1, [f64::NAN; 3], AssemblyError::Range),
    ];
    for (instance, pivot, why) in refused {
        assert_eq!(scene.set_instance_pivot(instance, pivot), Err(why));
        assert_eq!(view.set_pivot(instance, pivot), Err(why));
    }
    let mut own = block(1.0, 1.0, 0.0, 1.0);
    assert_eq!(
        own.set_instance_pivot(0, [0.0; 3]),
        Err(AssemblyError::Fixed)
    );
}

/// PV-ASM-3.8
#[test]
fn the_document_moves_what_is_locked_and_the_user_does_not() {
    let mut shown = Shown::editing();
    let to = Pose::at([-10.0, 5.0, 0.0]);
    shown.view.assembly.locked.insert(1);
    let typed = shown.view.set_instance_pose(1, to);
    assert_eq!(typed, Err(AssemblyError::Locked));
    shown.view.restore_instance_pose(1, to).unwrap();
    assert_eq!(shown.view.data().instance_pose(1), Some(to));
    // Not out of the hand.
    shown.view.assembly.locked.clear();
    shown.frame();
    let at = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
    shown.press(at);
    let busy = shown.view.restore_instance_pose(1, Pose::default());
    assert_eq!(busy, Err(AssemblyError::Busy));
    let other = shown.view.restore_instance_pose(2, Pose::default());
    assert_eq!(other, Ok(()));
}
