//! One tool at a time in the 3D view, why there are no handles, and the same tools without a window
//! (`specs/ASSEMBLY.md` 3 and 7, `specs/MEASURE.md` 7).

mod fixture;
#[path = "fixture/shown.rs"]
mod shown;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::assembly::{
    AlignPicks, AlignSession, AlignStage, AlignStep, Alignment, AssemblyError, AssemblyEvent,
    Feature, FeatureId, Features, Handle, Pose, Shape,
};
use ecad_egui::measure::{
    Annotations, BodyId, MeasureError, MeasureEvent, MeasureSession, MeasureSettings, MeasureStage,
    Quantity, Query, Subject,
};
use ecad_egui::scene3d::{Scene3dData, Scene3dEvents, Scene3dView};
use ecad_egui::{HandlesOf, InstanceLook, NoHandles, PlaneEvent, PlaneGrip, PlaneHandle};
use ecad_field::Plane;
use egui::{Event, Key, Modifiers, Pos2, vec2};
use pcb_scene3d::Material;
use pcb_scene3d::mesh::Mesh;
use shown::Shown;

const LEFT: u32 = 1;
const RIGHT: u32 = 2;

/// Two blocks of 20 x 20 x 4 mm, the right one 6 mm higher.
fn pair() -> Scene3dData {
    let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
    let block = Mesh::block("block", [-10.0, -10.0, 0.0], [10.0, 10.0, 4.0]);
    let block = Scene3dData::from_meshes([(block, metal)]);
    let mut scene = Scene3dData::default();
    for (instance, at) in [(LEFT, [-15.0, 0.0, 0.0]), (RIGHT, [15.0, 0.0, 6.0])] {
        let place = Pose::at(at).transform().unwrap();
        scene.append(&block, &place, instance, 0).unwrap();
    }
    scene
}

/// The face of an instance that looks up or down.
fn level(features: &[Feature], up: f64) -> FeatureId {
    let is_level =
        |f: &&Feature| matches!(f.shape, Shape::Plane { normal, .. } if normal[2] * up > 0.9);
    features.iter().find(is_level).unwrap().id
}

impl Shown {
    /// The left block is selected.
    fn new() -> Self {
        Self::of(pair())
    }

    fn of(scene: Scene3dData) -> Self {
        let mut view = Scene3dView::new(Arc::new(scene));
        view.set_assembly_editing(true);
        view.select_instance(Some(LEFT)).unwrap();
        let mut shown = Self::showing(view);
        shown.frame();
        shown
    }

    fn escape(&mut self) -> Scene3dEvents {
        self.key(Key::Escape)
    }

    fn body(&self, instance: u32) -> Subject {
        Subject::Body(BodyId::instance(self.view.data(), instance).unwrap())
    }

    fn picks_a_source(&mut self) {
        let features = self.view.features(LEFT).unwrap();
        self.view.align_pick(level(&features, 1.0)).unwrap();
    }

    fn drag(&mut self, at: Pos2) {
        self.press(at);
        self.move_to(at + vec2(15.0, 15.0));
    }

    fn tools(&self) -> [bool; 2] {
        [self.view.is_aligning(), self.view.is_measuring()]
    }
}

/// PV-ASM-7.1, PV-MEAS-7.7
#[test]
fn aligning_and_measuring_are_never_on_together() {
    let mut shown = Shown::new();
    let start = shown.view.data().instance_pose(LEFT).unwrap();
    shown.view.set_aligning(true).unwrap();
    shown.picks_a_source();
    shown.frame();

    shown.view.set_measuring(true);
    assert_eq!(shown.tools(), [false, true]);
    assert_eq!(shown.view.align_state(), None);
    let cancelled = AssemblyEvent::Cancelled {
        instance: LEFT,
        pose: start,
    };
    let events = shown.frame();
    assert_eq!(events.assembly, [cancelled, AssemblyEvent::AlignEnded]);
    assert_eq!(events.measure, []);

    let query = Query::new(
        Quantity::Clearance,
        [LEFT, RIGHT].map(|part| shown.body(part)),
    );
    shown.view.annotate(&query).unwrap();
    shown.view.measure.quantity = Quantity::Clearance;
    shown.view.measure_pick(shown.body(LEFT)).unwrap();
    shown.view.set_aligning(true).unwrap();
    assert_eq!(shown.tools(), [true, false]);
    let events = shown.frame();
    let ended = [MeasureEvent::Cancelled, MeasureEvent::Ended];
    assert_eq!((events.measure, events.assembly), (ended.into(), vec![]));
    assert_eq!(shown.view.measure_state(), None);
    assert_eq!(shown.view.annotations().len(), 1, "the dimensions stay");

    // A tool that cannot be turned on ends nothing.
    shown.view.set_aligning(false).unwrap();
    shown.view.set_assembly_editing(false);
    shown.view.set_measuring(true);
    assert_eq!(shown.view.set_aligning(true), Err(AssemblyError::Off));
    assert_eq!(shown.tools(), [false, true]);
    // Each is on once, and told once.
    shown.frame();
    shown.view.set_measuring(true);
    assert_eq!(shown.frame().measure, []);
    shown.view.set_measuring(false);
    shown.view.set_measuring(false);
    assert_eq!(shown.frame().measure, [MeasureEvent::Ended]);
}

/// PV-ASM-3.6, PV-FIELD-26.7
#[test]
fn turning_a_tool_on_ends_the_drag_of_a_handle_at_once() {
    for is_measuring in [true, false] {
        let mut shown = Shown::new();
        let start = shown.view.data().instance_pose(LEFT).unwrap();
        let mut handles = Handle::ALL.into_iter();
        let at = handles.find_map(|h| shown.view.handle_position(h));
        shown.drag(at.unwrap());
        assert!(shown.view.drag_state().is_some());
        assert_ne!(shown.view.data().instance_pose(LEFT), Some(start));
        if is_measuring {
            shown.view.set_measuring(true);
        } else {
            shown.view.set_aligning(true).unwrap();
        }
        assert_eq!(shown.view.drag_state(), None);
        assert_eq!(shown.view.data().instance_pose(LEFT), Some(start));
        let cancelled = AssemblyEvent::Cancelled {
            instance: LEFT,
            pose: start,
        };
        assert_eq!(shown.frame().assembly, [cancelled]);
    }

    let mut shown = Shown::new();
    let plane = Plane::across([0.0, 0.0, 2.0], [1.0, 0.0, 0.0]).unwrap();
    shown.view.plane_handle = Some(PlaneHandle::new(plane));
    shown.frame();
    let at = shown.view.plane_handle_position(PlaneGrip::Move).unwrap();
    shown.drag(at);
    shown.view.set_measuring(true);
    assert_eq!(shown.frame().plane, [PlaneEvent::Cancelled { plane }]);
}

/// PV-ASM-3.8, PV-FIELD-26.7
#[test]
fn a_host_can_ask_why_there_are_no_handles() {
    let mut shown = Shown::new();
    let why = |shown: &Shown| {
        [HandlesOf::Instance, HandlesOf::Plane].map(|of| shown.view.why_no_handles(of))
    };
    assert_eq!(why(&shown), [None, Some(NoHandles::Off)]);
    let plane = Plane::across([0.0, 0.0, 2.0], [1.0, 0.0, 0.0]).unwrap();
    shown.view.plane_handle = Some(PlaneHandle::new(plane));
    assert_eq!(why(&shown), [None, None]);
    shown.view.plane_handle = Some(PlaneHandle::turning(plane));
    assert_eq!(why(&shown), [Some(NoHandles::PlaneTurns), None]);
    shown.view.set_aligning(true).unwrap();
    assert_eq!(why(&shown), [Some(NoHandles::Aligning); 2]);
    shown.view.set_measuring(true);
    assert_eq!(why(&shown), [Some(NoHandles::Measuring); 2]);
    shown.view.set_measuring(false);
    shown.view.plane_handle = None;

    let of_instance = |shown: &mut Shown| {
        shown.frame();
        let why = shown.view.why_no_handles(HandlesOf::Instance);
        let mut handles = Handle::ALL.into_iter();
        let is_there = handles.any(|h| shown.view.handle_position(h).is_some());
        assert_eq!(why.is_none(), is_there, "{why:?}");
        why
    };
    assert_eq!(of_instance(&mut shown), None);
    shown.view.assembly.locked.insert(LEFT);
    let locked = NoHandles::Fixed(AssemblyError::Locked);
    assert_eq!(of_instance(&mut shown), Some(locked));
    shown.view.assembly.locked.clear();
    let hidden = InstanceLook {
        visible: false,
        ..InstanceLook::default()
    };
    shown.view.set_instance_look(LEFT, hidden);
    assert_eq!(of_instance(&mut shown), Some(NoHandles::Hidden));
    shown.view.select_instance(None).unwrap();
    assert_eq!(of_instance(&mut shown), Some(NoHandles::NothingSelected));
    shown.view.set_assembly_editing(false);
    assert_eq!(of_instance(&mut shown), Some(NoHandles::Off));
}

/// PV-MEAS-7.3
#[test]
fn escape_in_a_text_field_keeps_the_picks_of_a_measurement() {
    let mut shown = Shown::new();
    shown.view.set_measuring(true);
    shown.view.measure.quantity = Quantity::Clearance;
    shown.view.measure_pick(shown.body(LEFT)).unwrap();
    let mut text = String::new();
    for frame in 0..3 {
        if frame == 2 {
            shown.harness.event(Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        shown.harness.frame_only(|ui| {
            let field = ui.text_edit_singleline(&mut text);
            if frame == 0 {
                field.request_focus();
            }
            shown.view.show(ui, &BTreeSet::new());
        });
    }
    assert_eq!(shown.view.measure_state().unwrap().picks.len(), 1);
    assert_eq!(shown.escape().measure, [MeasureEvent::Cancelled]);
    assert!(shown.view.is_measuring(), "the mode stays on");
}

/// PV-ASM-7.9
#[test]
fn a_program_aligns_in_steps_without_a_view() {
    let scene = pair();
    let mut features = Features::default();
    let [below, above] = [(LEFT, 1.0), (RIGHT, -1.0)]
        .map(|(part, up)| level(&features.all(&scene, part).unwrap(), up));
    let mut stage = AlignStage::new(&scene, &mut features);
    let mut session = AlignSession::default();
    assert_eq!(session.solve(), Err(AssemblyError::Incomplete));
    assert_eq!(session.pick(&mut stage, below), Ok(AlignStep::Target));
    let eligible = session.eligible(&mut stage).unwrap();
    assert!(eligible.iter().any(|f| f.id == above));
    assert!(eligible.iter().all(|f| f.id.mesh.instance == RIGHT));
    assert_eq!(session.pick(&mut stage, above), Ok(AlignStep::Ready));
    let how = Alignment::default().with_offset(1.0);
    session.set(&mut stage, how).unwrap();
    let (instance, pose) = session.solve().unwrap();
    // The top at 4 mm goes to the underside at 6 mm, and 1 mm away from it.
    assert_eq!(instance, LEFT);
    assert!((pose.position[2] - 1.0).abs() < 1e-6, "{pose:?}");

    // A pointer in a view gets the same.
    let mut shown = Shown::of(scene.clone());
    shown.view.set_aligning(true).unwrap();
    shown.view.align_pick(below).unwrap();
    shown.view.align_pick(above).unwrap();
    shown.view.set_alignment(how).unwrap();
    let of_view = shown.view.align_state().unwrap();
    assert_eq!(of_view.step(), session.state(&scene, &features).step());
    let AlignPicks::Both { result, .. } = of_view.picks else {
        panic!("both are picked: {of_view:?}");
    };
    assert_eq!(result, Ok(pose));

    session.again(AlignStep::Source);
    let locked = BTreeSet::from([LEFT]);
    let mut stage = AlignStage::new(&scene, &mut features).with_locked(&locked);
    assert_eq!(session.pick(&mut stage, below), Err(AssemblyError::Locked));
    let is_shown = |instance: u32, _: Option<&_>| instance != RIGHT;
    let mut stage = AlignStage::new(&scene, &mut features).with_shown(&is_shown);
    assert_eq!(session.pick(&mut stage, above), Err(AssemblyError::Hidden));
    assert_eq!(
        session.state(&scene, &features).problem,
        Some(AssemblyError::Hidden)
    );
}

/// PV-MEAS-7.12
#[test]
fn a_program_measures_in_steps_without_a_view() {
    let mut scene = Arc::new(pair());
    let (mut features, mut dimensions) = (Features::default(), Annotations::default());
    let mut settings = MeasureSettings::default();
    settings.quantity = Quantity::Clearance;
    let bodies = [LEFT, RIGHT].map(|i| Subject::Body(BodyId::instance(&scene, i).unwrap()));
    let faces = [LEFT, RIGHT].map(|i| level(&features.all(&scene, i).unwrap(), 1.0));

    let mut session = MeasureSession::default();
    let mut stage = MeasureStage::new(&scene, &mut features, &settings, &mut dimensions);
    assert_eq!(session.pick(&mut stage, bodies[0]), Ok(None));
    assert_eq!(session.state(&settings).picks, [bodies[0]]);
    let gap = session.pick(&mut stage, bodies[1]).unwrap().unwrap();
    assert_eq!(session.state(&settings).picks, []);
    dimensions.settle(&scene, &mut features);
    // 10 mm beside and 2 mm above.
    let value = |dimensions: &Annotations, id| {
        let found = dimensions.all().iter().find(|a| a.id == id).unwrap();
        found.result.as_ref().unwrap().value
    };
    assert!((value(&dimensions, gap) - 104.0_f64.sqrt()).abs() < 1e-5);

    // Other settings, and faces until the choice ends.
    settings.quantity = Quantity::Area;
    let mut stage = MeasureStage::new(&scene, &mut features, &settings, &mut dimensions);
    assert_eq!(session.finish(&mut stage), Err(MeasureError::Count));
    for face in faces {
        let picked = session.pick(&mut stage, Subject::Feature(face));
        assert_eq!(picked, Ok(None));
    }
    let area = session.finish(&mut stage).unwrap();
    dimensions.settle(&scene, &mut features);
    assert!((value(&dimensions, area) - 800.0).abs() < 1e-3);

    // The dimensions follow the scene.
    let level = Pose::at([15.0, 0.0, 0.0]);
    let moved = Arc::make_mut(&mut scene);
    moved.set_instance_pose(RIGHT, level).unwrap();
    dimensions.settle(&scene, &mut features);
    assert!((value(&dimensions, gap) - 10.0).abs() < 1e-5);
    assert!(dimensions.remove(gap) && !dimensions.remove(gap));
    assert_eq!(dimensions.take_events(), []);
}

/// The lines of one colour in a picture.
fn lines(shown: &mut Shown, color: egui::Color32) -> Vec<[Pos2; 2]> {
    let shapes = shown::shapes(&shown.output().1);
    let lines = shapes.into_iter().filter_map(|shape| match shape {
        egui::Shape::LineSegment { points, stroke } if stroke.color == color => Some(points),
        _ => None,
    });
    lines.collect()
}

/// PV-ASM-3.11, PV-FIELD-26.12
#[test]
fn an_edge_that_goes_past_the_eye_is_drawn_up_to_it() {
    let mut shown = Shown::new();
    let accent = shown.view.look.accent;
    let box_color = accent.gamma_multiply(0.8);
    assert_eq!(lines(&mut shown, box_color).len(), 12, "all is in front");
    // Low over the block, with its near corners behind the eye.
    let mut camera = shown.view.camera;
    camera.target = [-7.0, 4.0, 2.0];
    (camera.yaw, camera.pitch, camera.distance) = (-90.0, 30.0, 10.0);
    shown.view.restore_camera(camera);
    shown.frame();
    let behind = [-5.0, -10.0, 4.0];
    let (far, near) = ([-5.0, 10.0, 4.0], [-5.0, 2.0, 4.0]);
    assert_eq!(shown.view.project(behind), None);
    let on_edge = |shown: &Shown, all: &[[Pos2; 2]], [p, q]: [[f64; 3]; 2]| {
        let [p, q] = [p, q].map(|p| shown.seen(p));
        let off = |[a, b]: &[Pos2; 2], p: Pos2| {
            let (along, to) = ((*b - *a).normalized(), p - *a);
            (along.x * to.y - along.y * to.x).abs()
        };
        all.iter().any(|l| off(l, p) < 0.1 && off(l, q) < 0.1)
    };
    let all = lines(&mut shown, box_color);
    assert!(on_edge(&shown, &all, [far, near]), "{all:?}");

    shown.view.select_instance(None).unwrap();
    let plane = Plane::across([0.0, 0.0, 4.0], [0.0, 0.0, 1.0]).unwrap();
    shown.view.plane_handle = Some(PlaneHandle::new(plane));
    // Its left side, 1.5 mm beside the scene.
    let mut camera = shown.view.camera;
    camera.target[0] = -25.0;
    shown.view.restore_camera(camera);
    shown.frame();
    let more = 0.03 * 50.0;
    let left = [-25.0 - more, 9.0, 4.0];
    let all = lines(&mut shown, accent);
    let next = [left[0], 3.0, 4.0];
    assert!(on_edge(&shown, &all, [left, next]), "{all:?}");
}
