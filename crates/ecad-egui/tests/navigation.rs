//! The mouse schemes, driven with real pointer events in the 2D and the 3D view.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::navigation::Motion;
use ecad_egui::{
    Camera2d, DrawingView, Highlight, MemoryModels, NavigationScheme, OrbitCamera, Scene3dData,
    Scene3dView, ViewKind,
};
use egui::{
    Event, Key, Modifiers, PointerButton, Pos2, Rect, TouchDeviceId, TouchId, TouchPhase, Vec2,
    pos2, vec2,
};
use fixture::{Harness, arc, board};

const PRESS: Pos2 = pos2(400.0, 300.0);
const KEYS: [(&str, Modifiers); 3] = [
    ("", Modifiers::NONE),
    ("Shift+", Modifiers::SHIFT),
    ("Ctrl+", Modifiers::CTRL),
];
const BUTTONS: [(&str, PointerButton); 3] = [
    ("Left", PointerButton::Primary),
    ("Middle", PointerButton::Middle),
    ("Right", PointerButton::Secondary),
];

/// One of the two views, each fresh.
struct Subject {
    host: Harness,
    view: Either,
}

enum Either {
    Drawing(Box<DrawingView>),
    Scene(Box<Scene3dView>),
}

impl Subject {
    fn new(kind: ViewKind, scheme: NavigationScheme) -> Self {
        let board = board(4, 3);
        let view = match kind {
            ViewKind::Drawing => {
                let mut v = DrawingView::new(arc(board_drawing(&board, &BoardOptions::default())));
                v.navigation = scheme;
                Either::Drawing(Box::new(v))
            }
            ViewKind::Scene => {
                let options = pcb_scene3d::SceneOptions::default();
                let data = Scene3dData::build(&board, &options, &mut MemoryModels::default());
                let mut v = Scene3dView::new(Arc::new(data));
                v.navigation = scheme;
                Either::Scene(Box::new(v))
            }
        };
        let mut subject = Self {
            host: Harness::new(),
            view,
        };
        subject.host.event(Event::PointerMoved(PRESS));
        for _ in 0..4 {
            subject.frame();
        }
        subject
    }

    /// Shows a frame; whether a selection box ended in it.
    fn frame(&mut self) -> bool {
        let mut boxed = false;
        let Self { host, view } = self;
        host.frame_only(|ui| match view {
            Either::Drawing(v) => boxed = v.show(ui, &Highlight::default(), &[]).boxed.is_some(),
            Either::Scene(v) => {
                v.show(ui, &BTreeSet::new());
            }
        });
        boxed
    }

    fn cameras(&self) -> (Camera2d, OrbitCamera) {
        match &self.view {
            Either::Drawing(v) => (v.camera, OrbitCamera::default()),
            Either::Scene(v) => (Camera2d::default(), v.camera),
        }
    }

    /// What `act` did to the camera, or that it drew a box.
    fn motion(&mut self, act: impl FnOnce(&mut Self) -> bool) -> Option<Motion> {
        let (flat, orbit) = self.cameras();
        if act(self) {
            assert_eq!(
                (flat, orbit),
                self.cameras(),
                "a box leaves the camera alone"
            );
            return Some(Motion::Select);
        }
        let (flat_after, orbit_after) = self.cameras();
        let zoomed = flat.scale.to_bits() != flat_after.scale.to_bits()
            || orbit.distance.to_bits() != orbit_after.distance.to_bits();
        let turned = orbit.yaw.to_bits() != orbit_after.yaw.to_bits();
        let bits = |c: &Camera2d, o: &OrbitCamera| {
            (c.center.map(f32::to_bits), o.target.map(f32::to_bits))
        };
        let moved = bits(&flat, &orbit) != bits(&flat_after, &orbit_after);
        match (zoomed, turned, moved) {
            (true, false, _) => Some(Motion::Zoom),
            (false, true, false) => Some(Motion::Orbit),
            (false, false, true) => Some(Motion::Pan),
            (false, false, false) => None,
            both => panic!("one gesture moved the camera in two ways: {both:?}"),
        }
    }

    fn drag(&mut self, button: PointerButton, modifiers: Modifiers) -> Option<Motion> {
        self.motion(|s| {
            s.host.event(Event::ModifiersChanged(modifiers));
            let mut boxed = false;
            let mut end = PRESS;
            for (pressed, to) in [
                (Some(true), PRESS),
                (None, PRESS + vec2(30.0, 20.0)),
                (None, PRESS + vec2(60.0, 50.0)),
                (Some(false), PRESS + vec2(60.0, 50.0)),
            ] {
                if to != end {
                    s.host.event(Event::PointerMoved(to));
                    end = to;
                }
                if let Some(pressed) = pressed {
                    s.host.event(Event::PointerButton {
                        pos: to,
                        button,
                        pressed,
                        modifiers,
                    });
                }
                boxed |= s.frame();
            }
            s.host.event(Event::ModifiersChanged(Modifiers::NONE));
            boxed
        })
    }

    fn wheel(&mut self, modifiers: Modifiers, points: f32) -> Option<Motion> {
        self.motion(|s| {
            s.host.event(Event::ModifiersChanged(modifiers));
            s.host.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, points),
                phase: TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers,
            });
            s.frame()
        })
    }
}

fn kinds() -> [ViewKind; 2] {
    [ViewKind::Drawing, ViewKind::Scene]
}

/// PV-V2D-2.6: each button and modifier does in either view what the table says, and the legend
/// names a gesture that does what it says.
#[test]
fn every_gesture_does_what_the_table_and_the_legend_say() {
    for kind in kinds() {
        for scheme in NavigationScheme::ALL {
            let mut done = Vec::new();
            for (key, modifiers) in KEYS {
                for (name, button) in BUTTONS {
                    let got = Subject::new(kind, scheme).drag(button, modifiers);
                    let want = scheme.drag(kind, button, modifiers);
                    assert_eq!(got, want, "{scheme:?} {kind:?} {key}{name}");
                    done.push((format!("{key}{name} drag"), got));
                }
                let mut m = modifiers;
                m.command = m.ctrl;
                let got = Subject::new(kind, scheme).wheel(m, 5.0);
                done.push((format!("{key}Wheel"), got));
            }
            let legend = scheme.bindings(kind);
            assert!(legend.len() >= 3, "{legend:?}");
            for binding in legend {
                let found = done
                    .iter()
                    .find(|(gesture, _)| *gesture == binding.gesture.to_string());
                assert_eq!(
                    found.and_then(|(_, motion)| *motion),
                    Some(binding.motion),
                    "{scheme:?} {kind:?} {binding:?}"
                );
            }
        }
    }
}

/// PV-V2D-2.6: the texts of the legend, for the buttons people know from each tool.
#[test]
fn the_legend_names_the_buttons_of_the_tool() {
    let text = |scheme: NavigationScheme, kind| {
        let bindings = scheme.bindings(kind).into_iter();
        let lines = bindings.map(|b| format!("{} {}", b.motion.label(), b.gesture));
        lines.collect::<Vec<_>>().join(", ")
    };
    for (scheme, drawing, scene) in [
        (
            NavigationScheme::Default,
            "Pan Left drag, Zoom Wheel, Select Shift+Left drag",
            "Pan Middle drag, Zoom Wheel, Orbit Left drag",
        ),
        (
            NavigationScheme::Altium,
            "Pan Right drag, Zoom Ctrl+Wheel, Select Left drag",
            "Pan Right drag, Zoom Ctrl+Wheel, Orbit Shift+Right drag",
        ),
        (
            NavigationScheme::KiCad,
            "Pan Middle drag, Zoom Wheel, Select Left drag",
            "Pan Middle drag, Zoom Wheel, Orbit Left drag",
        ),
        (
            NavigationScheme::SolidWorks,
            "Pan Middle drag, Zoom Wheel, Select Left drag",
            "Pan Ctrl+Middle drag, Zoom Wheel, Orbit Middle drag",
        ),
        (
            NavigationScheme::Fusion,
            "Pan Middle drag, Zoom Wheel, Select Left drag",
            "Pan Middle drag, Zoom Wheel, Orbit Shift+Middle drag",
        ),
    ] {
        assert_eq!(text(scheme, ViewKind::Drawing), drawing, "{scheme:?}");
        assert_eq!(text(scheme, ViewKind::Scene), scene, "{scheme:?}");
    }
}

/// PV-V2D-2.1: a pinch zooms in every scheme and both views, also where Ctrl and the wheel do
/// something else.
#[test]
fn a_pinch_zooms_in_every_scheme() {
    for kind in kinds() {
        for scheme in NavigationScheme::ALL {
            let mut s = Subject::new(kind, scheme);
            let got = s.motion(|s| {
                s.host.zoom(1.5);
                s.frame()
            });
            assert_eq!(got, Some(Motion::Zoom), "{scheme:?} {kind:?}");
        }
    }
}

/// PV-V2D-2.1: a wheel that zooms comes closer when it turns forward and goes away when it turns back, in
/// every scheme and both views.
#[test]
fn the_wheel_comes_closer_when_it_turns_forward() {
    let ctrl = Modifiers {
        command: true,
        ..Modifiers::CTRL
    };
    for kind in kinds() {
        for scheme in NavigationScheme::ALL {
            let mut zooms = 0;
            for modifiers in [Modifiers::NONE, ctrl] {
                for points in [5.0, -5.0] {
                    let mut s = Subject::new(kind, scheme);
                    let (flat, orbit) = s.cameras();
                    if s.wheel(modifiers, points) != Some(Motion::Zoom) {
                        continue;
                    }
                    zooms += 1;
                    let (flat_after, orbit_after) = s.cameras();
                    let closer = match kind {
                        ViewKind::Drawing => flat_after.scale > flat.scale,
                        ViewKind::Scene => orbit_after.distance < orbit.distance,
                    };
                    assert_eq!(closer, points > 0.0, "{scheme:?} {kind:?} {modifiers:?}");
                }
            }
            assert!(zooms >= 2, "{scheme:?} {kind:?}");
        }
    }
}

/// PV-V2D-2: KiCad scrolls sideways with Ctrl and the wheel, as far as the wheel turned.
#[test]
fn ctrl_and_wheel_scroll_a_kicad_view_sideways() {
    let mut s = Subject::new(ViewKind::Drawing, NavigationScheme::KiCad);
    let (before, _) = s.cameras();
    let ctrl = Modifiers {
        command: true,
        ..Modifiers::CTRL
    };
    assert_eq!(s.wheel(ctrl, 5.0), Some(Motion::Pan));
    let (after, _) = s.cameras();
    let moved = (before.center[0] - after.center[0]) * before.scale;
    assert!((moved - 5.0).abs() < 0.01, "{moved} points");
    assert!((before.center[1] - after.center[1]).abs() < 1e-6);
}

/// PV-V3D-3.2: plus, minus and the arrows act on a 3D view as on a 2D one.
#[test]
fn the_keys_move_the_3d_camera() {
    let mut s = Subject::new(ViewKind::Scene, NavigationScheme::Default);
    let mut press = |key| {
        s.motion(|s| {
            for pressed in [true, false] {
                s.host.key(key, pressed);
            }
            s.frame()
        })
    };
    assert_eq!(press(Key::Plus), Some(Motion::Zoom));
    assert_eq!(press(Key::ArrowLeft), Some(Motion::Pan));
}

/// PV-V3D-3.2: the target follows the pointer, and a zoom factor that is no number is ignored.
#[test]
fn the_orbit_camera_can_be_moved_by_a_host() {
    let mut camera = OrbitCamera::default();
    camera.yaw = -90.0;
    camera.pitch = 89.9;
    camera.pan(vec2(100.0, 0.0), 600.0);
    assert!(camera.target[0] < -1.0 && camera.target[1].abs() < 1e-3);
    let distance = camera.distance;
    camera.zoom_by(2.0);
    assert!((camera.distance - distance / 2.0).abs() < 1e-3);
    for factor in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        let before = camera;
        camera.zoom_by(factor);
        assert_eq!(camera, before, "{factor}");
    }
    camera.orbit(Vec2::splat(1e4));
    assert!(camera.pitch <= 89.9);
}

/// PV-V2D-2.1: two fingers zoom and pan in every scheme, and the first of them, which egui takes for the
/// left button, neither draws a box nor turns the board, also when it stays down for longer.
#[test]
fn two_fingers_zoom_and_pan_and_do_nothing_else() {
    let window = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    for scheme in NavigationScheme::ALL {
        for kind in [ViewKind::Drawing, ViewKind::Scene] {
            let mut s = Subject::new(kind, scheme);
            let (flat, orbit) = s.cameras();
            let mut boxed = false;
            // The two fingers in each frame, `None` for one that is up.
            let at = |x: f32| Some(PRESS + vec2(x, 0.0));
            let mut last = [None, None];
            let mut pinched = None;
            for fingers in [
                [at(-40.0), None],
                [at(-40.0), at(40.0)],
                [at(-30.0), at(60.0)],
                [at(-30.0), at(90.0)],
                [at(-30.0), None],
                [at(70.0), None],
                [at(120.0), None],
                [None, None],
            ] {
                for (i, (before, now)) in last.into_iter().zip(fingers).enumerate() {
                    let (phase, pos) = match (before, now) {
                        (None, None) => continue,
                        (None, Some(p)) => (TouchPhase::Start, p),
                        (Some(_), Some(p)) => (TouchPhase::Move, p),
                        (Some(p), None) => (TouchPhase::End, p),
                    };
                    s.host.event(Event::Touch {
                        device_id: TouchDeviceId(1),
                        id: TouchId(i as u64),
                        phase,
                        pos,
                        force: None,
                    });
                    if i == 0 {
                        s.host.event(Event::PointerMoved(pos));
                        if phase != TouchPhase::Move {
                            s.host.event(Event::PointerButton {
                                pos,
                                button: PointerButton::Primary,
                                pressed: phase == TouchPhase::Start,
                                modifiers: Modifiers::NONE,
                            });
                        }
                    }
                }
                boxed |= s.frame();
                if fingers[1] == at(90.0) {
                    pinched = Some(s.cameras());
                }
                last = fingers;
            }
            assert!(!boxed, "{scheme:?}");
            assert_eq!(Some(s.cameras()), pinched, "{scheme:?} {kind:?}: one is up");
            let (flat_after, orbit_after) = s.cameras();
            match kind {
                ViewKind::Drawing => {
                    let zoom = flat_after.scale / flat.scale;
                    assert!((zoom - 1.5).abs() < 1e-3, "{scheme:?}: {zoom}");
                    // What was between the fingers still is.
                    let between = flat.to_world(window, PRESS);
                    let now = flat_after.to_screen(window, between);
                    assert!((now - PRESS - vec2(30.0, 0.0)).length() < 1.0, "{now:?}");
                }
                ViewKind::Scene => {
                    assert_eq!(orbit_after.yaw.to_bits(), orbit.yaw.to_bits(), "{scheme:?}");
                    let zoom = orbit.distance / orbit_after.distance;
                    assert!((zoom - 1.5).abs() < 1e-3, "{scheme:?}: {zoom}");
                    assert_ne!(orbit_after.target, orbit.target, "{scheme:?}");
                }
            }
        }
    }
}
