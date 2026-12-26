//! Long random sequences of what a person and a host do with a 3D view, with all of its tools in play.
//! Whatever comes after what, every gesture has one beginning and one end, what is shown is what was told,
//! all numbers are finite and the view comes to rest.
//!
//! `ECAD_SEEDS=1000..1200` runs other seeds than the usual few.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use ecad_egui::assembly::{
    AlignPicks, AlignStep, Alignment, AssemblyEvent, Handle, LengthStep, Pose, Relation, Snap,
};
use ecad_egui::measure::{
    BodyId, MeasureError, MeasureEvent, PickFilter, Quantity, Query, Subject,
};
use ecad_egui::scene3d::{CubeArrow, Scene3dData, Scene3dEvents, Scene3dView, ViewPreset};
use ecad_egui::{
    Clip, CubePlace, InstanceLook, PlaneEvent, PlaneGrip, PlaneHandle, Projection, ViewCube,
};
use ecad_field::{Plane, Transform};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2, pos2, vec2};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::{Mesh, circle};
use pcb_scene3d::{Material, SceneOptions};

const INSTANCES: [u32; 4] = [1, 2, 3, 4];
const STEPS: usize = 300;
const SIZE: Vec2 = vec2(800.0, 600.0);

/// Numbers that are the same for the same seed.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 11
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    /// From `low` to `high`.
    fn from(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.next() as f64 / (1_u64 << 53) as f64
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len() as u64) as usize]
    }

    fn place(&mut self) -> Pose {
        Pose::at([
            self.from(-30.0, 30.0),
            self.from(-20.0, 20.0),
            self.from(0.0, 6.0),
        ])
    }
}

/// Two copies of a board, a block and a sleeve.
struct Parts([Scene3dData; 3]);

impl Parts {
    fn new() -> Self {
        let board = fixture::board(2, 1);
        let board = Scene3dData::build(&board, &SceneOptions::default(), &mut NoModels);
        let body = |mesh: Mesh| {
            let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
            // The same geometry each time it is put into a scene.
            Scene3dData::from_meshes([(mesh, metal)]).with_revision(7)
        };
        let block = body(Mesh::block("block", [-6.0, -5.0, 0.0], [6.0, 5.0, 4.0]));
        let mut sleeve = Mesh::new("sleeve", 0);
        let ring = |r| circle([0.0, 0.0], r, 48);
        sleeve.prism(&[ring(3.0), ring(1.6)], 0.0, 8.0);
        Self([board, block, body(sleeve)])
    }

    fn scene(&self, gone: Option<u32>, dice: &mut Dice) -> Scene3dData {
        let [board, block, sleeve] = &self.0;
        let at = [[-30.0, 8.0], [12.0, 8.0], [0.0, -14.0], [22.0, -14.0]];
        let all = INSTANCES
            .into_iter()
            .zip([board, board, block, sleeve])
            .zip(at);
        let mut scene = Scene3dData::default();
        for ((instance, part), [x, y]) in all.filter(|((i, _), _)| Some(*i) != gone) {
            let place: Transform = Pose::at([x, y, dice.from(-1.0, 1.0)]).transform().unwrap();
            (scene.append(part, &place, instance, instance as usize * 100)).unwrap();
        }
        scene
    }
}

/// One gesture after the other, each with one end.
#[derive(Default)]
struct Books {
    open: Option<(u32, Pose)>,
    /// The host brought another scene since the last events were told: that decides where a part is.
    is_replaced: bool,
    is_plane_held: bool,
    /// How often align mode was turned on, less how often its end was told.
    aligning: usize,
    /// The same of Measure mode.
    measuring: usize,
    counts: [usize; 6],
}

impl Books {
    fn take(&mut self, events: &Scene3dEvents) {
        for event in &events.assembly {
            match (*event, self.open) {
                (AssemblyEvent::Began { instance, pose }, None) => {
                    self.open = Some((instance, pose));
                    self.counts[0] += 1;
                }
                (AssemblyEvent::Previewed { instance, .. }, Some((held, _))) => {
                    assert_eq!(instance, held);
                }
                (AssemblyEvent::Committed { instance, from, .. }, Some((held, start))) => {
                    assert_eq!(instance, held);
                    assert!(
                        from == start || self.is_replaced,
                        "{event:?} from {start:?}"
                    );
                    self.open = None;
                    self.counts[1] += 1;
                }
                (AssemblyEvent::Cancelled { instance, pose }, Some((held, start))) => {
                    assert_eq!(instance, held);
                    assert!(
                        pose == start || self.is_replaced,
                        "{event:?} from {start:?}"
                    );
                    self.open = None;
                    self.counts[2] += 1;
                }
                (AssemblyEvent::AlignEnded, None) => {
                    let left = self.aligning.checked_sub(1);
                    self.aligning = left.expect("align mode was on");
                }
                (
                    AssemblyEvent::Selected(_)
                    | AssemblyEvent::SelectionGone(_)
                    | AssemblyEvent::Refused(_),
                    _,
                ) => {}
                (event, open) => panic!("{event:?} during {open:?}"),
            }
        }
        for event in &events.plane {
            match (event, self.is_plane_held) {
                (PlaneEvent::Began, false) => {
                    self.is_plane_held = true;
                    self.counts[3] += 1;
                }
                (PlaneEvent::Previewed { .. }, true) => {}
                (PlaneEvent::Committed { .. } | PlaneEvent::Cancelled { .. }, true) => {
                    self.is_plane_held = false;
                    self.counts[4] += 1;
                }
                (event, held) => panic!("{event:?} while held: {held}"),
            }
        }
        let ends = events.measure.iter().filter(|e| **e == MeasureEvent::Ended);
        let left = self.measuring.checked_sub(ends.count());
        self.measuring = left.expect("Measure mode was on");
        let measured = |e: &&MeasureEvent| matches!(e, MeasureEvent::Measured { .. });
        self.counts[5] += events.measure.iter().filter(measured).count();
    }
}

struct Desk {
    ctx: egui::Context,
    events: Vec<Event>,
    size: Vec2,
    at: Pos2,
    down: [bool; 3],
    /// Frames until a press is let go.
    hold: u64,
    view: Scene3dView,
    parts: Parts,
    first: Arc<Scene3dData>,
    books: Books,
    dice: Dice,
}

const BUTTONS: [PointerButton; 3] = [
    PointerButton::Primary,
    PointerButton::Middle,
    PointerButton::Secondary,
];

impl Desk {
    fn new(seed: u64) -> Self {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let parts = Parts::new();
        let first = Arc::new(parts.scene(None, &mut dice));
        let mut view = Scene3dView::new(Arc::clone(&first));
        view.view_cube = Some(ViewCube::default());
        view.set_assembly_editing(true);
        let mut desk = Self {
            ctx: egui::Context::default(),
            events: Vec::new(),
            size: SIZE,
            at: pos2(400.0, 300.0),
            down: [false; 3],
            hold: 0,
            view,
            parts,
            first,
            books: Books::default(),
            dice,
        };
        desk.frame();
        desk
    }

    /// Whether the view is large enough to be drawn. It tells what happened when it is again.
    fn is_drawn(&self) -> bool {
        self.size.x > 2.0
    }

    fn frame(&mut self) -> Duration {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events: std::mem::take(&mut self.events),
            ..egui::RawInput::default()
        };
        let mut told = Scene3dEvents::default();
        let mut out = self.ctx.run_ui(input, |ui| {
            told = self.view.show(ui, &BTreeSet::new());
        });
        out.textures_delta.clear();
        self.books.take(&told);
        for event in &told.plane {
            // A host may let the plane follow, or be slow about it.
            if let PlaneEvent::Previewed { plane, .. } = event
                && !self.dice.one_in(3)
                && let Some(handle) = &mut self.view.plane_handle
            {
                handle.plane = *plane;
            }
        }
        if self.is_drawn() {
            if std::mem::take(&mut self.books.is_replaced)
                && let Some((instance, start)) = &mut self.books.open
                && let Some(pose) = self.view.data().settled_pose(*instance)
            {
                *start = pose;
            }
            self.agrees();
        }
        self.is_finite();
        out.viewport_output.values().next().unwrap().repaint_delay
    }

    /// What the view says is what it told.
    fn agrees(&mut self) {
        let data = Arc::clone(self.view.data());
        let open = self.books.open.map(|(instance, _)| instance);
        let drag = self.view.drag_state().map(|d| d.instance);
        let aligned = self.view.align_state();
        let moving = aligned.and_then(|a| a.moving());
        assert_eq!(drag.or(moving.map(|m| m.instance)), open);
        assert_eq!(usize::from(self.view.is_aligning()), self.books.aligning);
        assert_eq!(usize::from(self.view.is_measuring()), self.books.measuring);
        let is_one = !self.view.is_aligning() || !self.view.is_measuring();
        assert!(is_one, "two tools are on");
        for instance in data.instances() {
            let shown = data.instance_pose(instance);
            if Some(instance) != open {
                assert_eq!(data.settled_pose(instance), shown, "of {instance} at rest");
            }
        }
        if let (Some(state), Some(moving)) = (aligned, moving) {
            assert_eq!(data.settled_pose(moving.instance), Some(moving.from));
            let goes = match state.picks {
                AlignPicks::Both { result, .. } => result.ok(),
                _ => None,
            };
            let shown = data.instance_pose(moving.instance);
            assert_eq!(shown, Some(goes.unwrap_or(moving.from)));
        }
    }

    fn is_finite(&self) {
        let view = &self.view;
        let poses = (view.data().instances().into_iter()).map(|i| view.data().instance_pose(i));
        let all = format!(
            "{:?} {:?} {:?} {:?}",
            view.camera,
            view.plane_handle,
            poses.collect::<Vec<_>>(),
            view.annotations(),
        );
        assert!(!all.contains("NaN") && !all.contains("inf"), "{all}");
    }

    fn button(&mut self, which: usize, pressed: bool) {
        self.down[which] = pressed;
        self.events.push(Event::PointerButton {
            pos: self.at,
            button: BUTTONS[which],
            pressed,
            modifiers: Modifiers::NONE,
        });
    }

    /// Moves the pointer, often to something that can be taken hold of, and then presses most often.
    fn point(&mut self) {
        let dice = &mut self.dice;
        let is_picking = self.view.is_aligning() || self.view.is_measuring();
        let kind = if is_picking && !dice.one_in(4) {
            6
        } else {
            dice.below(8)
        };
        let found = match kind {
            0 => {
                let [x, y, z] = [(); 3].map(|()| dice.below(3) as i8 - 1);
                CubePlace::new(x, y, z).and_then(|p| self.view.view_cube_position(p))
            }
            1 => self.view.view_cube_arrow_position(dice.of(&CubeArrow::ALL)),
            2 | 3 => self.view.handle_position(dice.of(&Handle::ALL)),
            4 | 5 => {
                let grips = [PlaneGrip::Move, PlaneGrip::TurnU, PlaneGrip::TurnV];
                self.view.plane_handle_position(dice.of(&grips))
            }
            6 => {
                let place = self.view.data().instance_pose(dice.of(&INSTANCES));
                let aside = [(); 2].map(|()| dice.from(-40.0, 40.0) as f32);
                let at = place.and_then(|p| self.view.project(p.position.map(|v| v as f32)));
                at.map(|at| at + aside.into())
            }
            _ => None,
        };
        let anywhere = pos2(
            dice.from(0.0, f64::from(self.size.x) * 1.1) as f32,
            dice.from(0.0, f64::from(self.size.y) * 1.1) as f32,
        );
        self.at = found.unwrap_or(anywhere);
        self.events.push(Event::PointerMoved(self.at));
        if self.down[0] {
            return;
        }
        if kind == 6 {
            self.button(0, true);
            self.button(0, false);
        } else if !self.dice.one_in(3) {
            self.hold = 5;
        }
    }

    /// A press and what it drags, with something else in between now and then.
    fn go_on(&mut self) -> String {
        self.hold -= 1;
        if self.hold == 4 || self.hold == 0 {
            if self.down[0] == (self.hold == 0) {
                self.button(0, self.hold != 0);
            }
            return format!("button at {:?}", self.at);
        }
        if self.dice.one_in(4) {
            return self.host();
        }
        self.at += [(); 2].map(|()| self.dice.from(-25.0, 25.0) as f32).into();
        self.events.push(Event::PointerMoved(self.at));
        format!("drag to {:?}", self.at)
    }

    fn step(&mut self) -> String {
        if self.hold > 0 {
            return self.go_on();
        }
        match self.dice.below(10) {
            0..=3 => {
                self.point();
                format!("point at {:?}", self.at)
            }
            4 => {
                let which = self.dice.below(3) as usize;
                self.button(which, !self.down[which]);
                format!("button {which} is down: {}", self.down[which])
            }
            5 if !self.down[0] => {
                self.button(0, true);
                self.button(0, false);
                "tap".to_owned()
            }
            _ => self.host(),
        }
    }

    /// A key, or what a host does.
    fn host(&mut self) -> String {
        match self.dice.below(36) {
            0..=2 => {
                let keys = [
                    Key::Escape,
                    Key::Escape,
                    Key::Enter,
                    Key::Home,
                    Key::ArrowLeft,
                    Key::Plus,
                ];
                let key = self.dice.of(&keys);
                for pressed in [true, false] {
                    self.events.push(Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    });
                }
                format!("{key:?}")
            }
            3 => {
                let event = match self.dice.below(4) {
                    0 => Event::PointerGone,
                    1 => Event::WindowFocused(false),
                    2 => Event::WindowFocused(true),
                    _ => Event::Zoom(self.dice.of(&[0.5, 2.0])),
                };
                self.events.push(event.clone());
                format!("{event:?}")
            }
            4..=11 => self.align(),
            12..=15 => self.measure(),
            16..=19 => self.plane(),
            20..=23 => self.bring_scene(),
            24 | 25 => {
                let instance = self.dice.of(&INSTANCES);
                let look = InstanceLook {
                    visible: !self.dice.one_in(4),
                    pickable: !self.dice.one_in(4),
                    opacity: self.dice.of(&[1.0, 1.0, 0.3, 0.0]),
                    ..InstanceLook::default()
                };
                let told = format!("{instance} looks {look:?}");
                self.view.set_instance_look(instance, look);
                told
            }
            26 => {
                let instance = self.dice.of(&INSTANCES);
                if !self.view.assembly.locked.remove(&instance) {
                    self.view.assembly.locked.insert(instance);
                }
                format!("locked are {:?}", self.view.assembly.locked)
            }
            27 => {
                let (instance, pose) = (self.dice.of(&INSTANCES), self.dice.place());
                let done = if self.dice.one_in(2) {
                    self.view.set_instance_pose(instance, pose)
                } else {
                    self.view.restore_instance_pose(instance, pose)
                };
                format!("pose of {instance}: {done:?}")
            }
            28 => {
                let instance = self.dice.of(&INSTANCES);
                let done = self.view.set_pivot(instance, self.dice.place().position);
                format!("pivot of {instance}: {done:?}")
            }
            29 => {
                self.view.cancel_gesture();
                "cancel".to_owned()
            }
            30..=32 => {
                let on = !self.dice.one_in(6);
                self.view.set_assembly_editing(on);
                let instance = self.dice.of(&INSTANCES);
                format!(
                    "editing {on}: {:?}",
                    self.view.select_instance(Some(instance))
                )
            }
            33 => {
                let small = [vec2(120.0, 90.0), vec2(300.0, 900.0), vec2(1.0, 1.0)];
                self.size = if self.dice.one_in(3) {
                    self.dice.of(&small)
                } else {
                    SIZE
                };
                format!("size {:?}", self.size)
            }
            34 => {
                self.view.view_cube = (self.view.view_cube.is_none()).then(ViewCube::default);
                "cube on or off".to_owned()
            }
            _ => {
                let camera = &mut self.view.camera;
                match self.dice.below(3) {
                    0 => camera.turn_quarter(self.dice.of(&CubeArrow::ALL)),
                    1 => {
                        let presets = [ViewPreset::Top, ViewPreset::Front, ViewPreset::Iso];
                        camera.preset(self.dice.of(&presets));
                    }
                    _ => {
                        let both = [Projection::Parallel, Projection::Perspective];
                        camera.projection = self.dice.of(&both);
                    }
                }
                "camera".to_owned()
            }
        }
    }

    fn align(&mut self) -> String {
        match self.dice.below(8) {
            0 | 1 => {
                let on = !self.dice.one_in(4);
                let was_on = self.view.is_aligning();
                let done = self.view.set_aligning(on);
                self.books.aligning += usize::from(!was_on && self.view.is_aligning());
                format!("aligning {on}: {done:?}")
            }
            2..=4 => match self.view.eligible_features() {
                Ok(all) if !all.is_empty() => {
                    let id = all[self.dice.below(all.len() as u64) as usize].id;
                    format!("pick {id:?}: {:?}", self.view.align_pick(id))
                }
                none => format!("eligible {:?}", none.map(|all| all.len())),
            },
            5 => {
                let relations = [
                    Relation::Auto,
                    Relation::Mate,
                    Relation::Coaxial,
                    Relation::Touch,
                    Relation::Tangent,
                    Relation::Centers,
                ];
                let mut how =
                    Alignment::new(self.dice.of(&relations)).with_offset(self.dice.from(-2.0, 2.0));
                how.reversed = self.dice.one_in(2);
                format!("{how:?}: {:?}", self.view.set_alignment(how))
            }
            6 => {
                let steps = [AlignStep::Source, AlignStep::Target, AlignStep::Ready];
                let step = self.dice.of(&steps);
                format!("again {step:?}: {:?}", self.view.align_again(step))
            }
            _ => format!("apply: {:?}", self.view.apply_align()),
        }
    }

    fn measure(&mut self) -> String {
        match self.dice.below(6) {
            0 => {
                let on = !self.dice.one_in(3);
                let was_on = self.view.is_measuring();
                self.view.set_measuring(on);
                self.books.measuring += usize::from(!was_on && on);
                format!("measuring {on}")
            }
            1 | 2 => {
                self.view.measure.quantity = self.dice.of(&[
                    Quantity::Distance,
                    Quantity::Clearance,
                    Quantity::Angle,
                    Quantity::Radius,
                    Quantity::Area,
                ]);
                let filters = [
                    PickFilter::Auto,
                    PickFilter::Points,
                    PickFilter::Axes,
                    PickFilter::Bodies,
                ];
                self.view.measure.filter = self.dice.of(&filters);
                format!(
                    "{:?} of {:?}",
                    self.view.measure.quantity, self.view.measure.filter
                )
            }
            3 | 4 => {
                let pair = [(); 2].map(|()| self.dice.of(&INSTANCES));
                let bodies = pair.map(|i| BodyId::instance(self.view.data(), i));
                if let [Some(a), Some(b)] = bodies {
                    let ends = [a, b].map(Subject::Body);
                    let query = Query::new(Quantity::Clearance, ends);
                    let done = self.view.annotate(&query);
                    return format!("dimension of {pair:?}: {done:?}");
                }
                "no dimension".to_owned()
            }
            _ => {
                self.view.clear_annotations();
                "no dimensions".to_owned()
            }
        }
    }

    fn plane(&mut self) -> String {
        if self.dice.one_in(3) {
            let plane = self.view.plane_handle.map(|h| h.plane);
            self.view.clip = plane.filter(|_| !self.dice.one_in(2)).map(Clip::new);
            return format!("cut {}", self.view.clip.is_some());
        }
        let normal = [(); 3].map(|()| self.dice.from(-1.0, 1.0));
        let plane = Plane::across([0.0, 0.0, self.dice.from(0.0, 4.0)], normal);
        let handle = plane.ok().filter(|_| !self.dice.one_in(4)).map(|plane| {
            let mut handle = PlaneHandle::new(plane);
            handle.turns = !self.dice.one_in(3);
            if self.dice.one_in(2) {
                handle.snap = Snap {
                    length: LengthStep::Mm(0.5),
                    angle: Some(15.0),
                };
            }
            handle
        });
        self.view.plane_handle = handle;
        format!("plane {}", handle.is_some())
    }

    /// Another scene: the first one, one made from the one shown, or one without a part.
    fn bring_scene(&mut self) -> String {
        let now = Arc::clone(self.view.data());
        let kind = self.dice.below(12);
        let next = match kind {
            0..=2 => Arc::clone(&self.first),
            3..=6 => now,
            7 => Arc::new(now.filtered(|m| m.id.component.is_none())),
            8 | 9 => {
                let mut next = Scene3dData::clone(&now);
                let instance = self.dice.of(&INSTANCES);
                if next.instance_pose(instance).is_some() {
                    next.set_instance_pose(instance, self.dice.place()).unwrap();
                }
                Arc::new(next)
            }
            10 => {
                let gone = self.dice.of(&INSTANCES);
                Arc::new(self.parts.scene(Some(gone), &mut self.dice))
            }
            _ => Arc::new(Scene3dData::default()),
        };
        self.books.is_replaced = true;
        self.view.set_data(next);
        format!("scene {kind}")
    }

    /// Everything is let go: nothing is drawn any more after a while.
    fn rest(&mut self) {
        for which in 0..3 {
            if self.down[which] {
                self.button(which, false);
            }
        }
        self.events.push(Event::PointerGone);
        self.size = SIZE;
        self.view.set_assembly_editing(false);
        let is_pending = |v: &Scene3dView| {
            let mut all = v.annotations().iter();
            all.any(|a| a.result == Err(MeasureError::Pending))
        };
        let mut quiet = 0;
        for _ in 0..240 {
            let is_quiet = self.frame() == Duration::MAX && !is_pending(&self.view);
            quiet = if is_quiet { quiet + 1 } else { 0 };
            if quiet == 5 {
                break;
            }
        }
        assert_eq!(quiet, 5, "the view comes to rest");
        assert!(self.books.open.is_none() && !self.books.is_plane_held);
        assert_eq!(self.books.aligning, 0);
    }
}

/// PV-ASM-3.5, PV-ASM-3.6, PV-ASM-3.9, PV-ASM-7.4, PV-FIELD-26.5, PV-V3D-1.7
#[test]
fn random_sequences_hold() {
    let seeds = std::env::var("ECAD_SEEDS").ok();
    let seeds = seeds.as_deref().unwrap_or("0..12").split_once("..");
    let [from, to] = seeds
        .map(|(a, b)| [a, b].map(|v| v.parse().unwrap()))
        .unwrap();
    let mut counts = [0; 6];
    let mut failed = Vec::new();
    for seed in from..to {
        let mut log = Vec::new();
        let run = std::panic::AssertUnwindSafe(|| {
            let mut desk = Desk::new(seed);
            for _ in 0..STEPS {
                log.push(desk.step());
                desk.frame();
            }
            desk.rest();
            desk.books.counts
        });
        if let Ok(more) = std::panic::catch_unwind(run) {
            for (all, more) in counts.iter_mut().zip(more) {
                *all += more;
            }
        } else {
            let last = log[log.len().saturating_sub(12)..].join("\n");
            println!("seed {seed}, step {}:\n{last}", log.len());
            failed.push(seed);
        }
    }
    println!("began, committed, cancelled, planes taken and let go, values: {counts:?}");
    assert_eq!(failed, [] as [u64; 0]);
    // Each kind of gesture came about.
    assert!(counts.iter().all(|n| *n > 0), "{counts:?}");
}
