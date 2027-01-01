//! Align mode: how it begins and ends, and what becomes of an alignment when something else changes.

use super::*;

impl Shown {
    /// Align mode with the underside of the left board picked and, if asked, the floor of the tray.
    fn aligning(picks: usize) -> (Self, [FeatureId; 2]) {
        let mut shown = Self::editing(Projection::Perspective);
        let ids = [
            shown.level(LEFT, -0.8, -1.0).id,
            shown.level(TRAY, 0.0, 1.0).id,
        ];
        shown.view.set_aligning(true).unwrap();
        for id in ids.into_iter().take(picks) {
            shown.view.align_pick(id).unwrap();
        }
        (shown, ids)
    }

    fn picks(&mut self) -> [Option<FeatureId>; 2] {
        picked(&self.view.align_state().unwrap())
    }
}

fn cancelled(instance: u32, pose: Pose) -> AssemblyEvent {
    AssemblyEvent::Cancelled { instance, pose }
}

/// PV-ASM-7.1, PV-ASM-7.4
#[test]
fn align_mode_goes_on_after_apply_and_cancel_and_its_end_is_told_once() {
    let (mut shown, ids) = Shown::aligning(2);
    let start = Pose::at([-30.0, 30.0, 0.0]);
    let how = Alignment::default().with_offset(2.0);
    shown.view.set_alignment(how).unwrap();
    shown.view.cancel_gesture();
    let events = shown.frame().assembly;
    assert_eq!(events.last(), Some(&cancelled(LEFT, start)));
    let state = shown.view.align_state().unwrap();
    assert_eq!((state.picks, state.how), (AlignPicks::None, how));
    // As a host does before an undo, whether there is something to cancel or not.
    shown.view.cancel_gesture();
    assert_eq!(shown.frame().assembly, []);
    assert!(shown.view.is_aligning());

    for id in ids {
        shown.view.align_pick(id).unwrap();
    }
    let there = shown.view.apply_align().unwrap();
    let events = shown.frame().assembly;
    assert_eq!(commits(&events), [(LEFT, start, there)]);
    assert!(!events.contains(&AssemblyEvent::AlignEnded));
    let state = shown.view.align_state().unwrap();
    assert_eq!((state.picks, state.how), (AlignPicks::None, how));

    // In the middle of the next one, by the host.
    shown.view.align_pick(ids[0]).unwrap();
    shown.view.set_aligning(false).unwrap();
    shown.view.set_aligning(false).unwrap();
    let events = shown.frame().assembly;
    let last = [cancelled(LEFT, there), AssemblyEvent::AlignEnded];
    assert_eq!(events[1..], last, "after the beginning");
    assert_eq!(shown.view.align_state(), None);
    shown.view.cancel_gesture();
    assert_eq!(shown.frame().assembly, []);

    shown.view.set_aligning(true).unwrap();
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.how, Alignment::default(), "each time anew");
}

/// PV-ASM-7.1
#[test]
fn align_mode_ends_a_drag() {
    let mut shown = Shown::editing(Projection::Perspective);
    shown.select(LEFT);
    let start = shown.pose(LEFT);
    let at = shown.handle(Handle::Move(Axis::Z));
    shown.press(at);
    shown.move_to(at + shown.way(Axis::Z) * 5.0);
    assert_ne!(shown.pose(LEFT), start);
    shown.view.set_aligning(true).unwrap();
    assert_eq!(shown.pose(LEFT), start);
    let events = shown.release(at).assembly;
    assert_eq!(events, [cancelled(LEFT, start)]);
    assert!(shown.view.is_aligning());
}

/// PV-ASM-7.2
#[test]
fn a_double_click_on_the_target_keeps_the_source() {
    for projection in BOTH {
        let mut shown = Shown::editing(projection);
        shown.view.assembly.filter = FeatureFilter::Faces;
        // Over the floor, so that the board comes to lie where the pointer is.
        let start = Pose::at([0.0, -30.0, 40.0]);
        shown.view.set_instance_pose(LEFT, start).unwrap();
        shown.view.set_aligning(true).unwrap();
        shown.frame();
        let source = shown.level(LEFT, 39.2, -1.0).id;
        let floor = shown.level(TRAY, 0.0, 1.0).id;
        shown.view.align_pick(source).unwrap();
        let at = shown.seen([8.0, -34.0, 0.0]);
        shown.click(at);
        assert_eq!(shown.picks(), [Some(source), Some(floor)]);
        let there = shown.pose(LEFT);
        let under = shown.view.feature_at(at).unwrap().unwrap();
        assert_eq!(under.id.mesh.instance, LEFT, "it is under the pointer now");
        shown.click(at);
        assert_eq!(shown.picks(), [Some(source), Some(floor)]);
        assert_eq!(shown.pose(LEFT), there);
    }
}

/// PV-ASM-7.2
#[test]
fn a_quick_second_click_picks_after_one_beside_everything() {
    let (mut shown, _) = Shown::aligning(0);
    let middle = shown.seen([-30.0, 30.0, 0.0]);
    let row: Vec<_> = (0..400)
        .map(|x| middle - vec2(x as f32, 0.0))
        .map(|at| (at, shown.view.feature_at(at).is_ok_and(|f| f.is_some())))
        .collect();
    let (inside, outside) = row
        .array_windows()
        .rev()
        .find_map(|[a, b]| (a.1 && !b.1).then_some((a.0, b.0)))
        .expect("the side of the board on the screen");
    shown.click(outside);
    assert_eq!(shown.picks(), [None, None]);
    shown.click(inside);
    assert_ne!(shown.picks()[0], None);
}

/// PV-ASM-3.8, PV-ASM-7.3
#[test]
fn an_instance_that_was_locked_meanwhile_is_not_moved_by_apply() {
    let (mut shown, _) = Shown::aligning(2);
    let start = Pose::at([-30.0, 30.0, 0.0]);
    shown.view.assembly.locked.insert(LEFT);
    assert_eq!(shown.view.apply_align(), Err(AssemblyError::Locked));
    assert_eq!(shown.pose(LEFT), start);
    let events = shown.frame().assembly;
    assert_eq!(events.last(), Some(&cancelled(LEFT, start)));
    assert_eq!(commits(&events), []);
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.picks, AlignPicks::None);
    assert_eq!(state.problem, Some(AssemblyError::Locked));
}

/// PV-ASM-3.9, PV-ASM-7.4
#[test]
fn a_scene_made_of_an_earlier_preview_does_not_make_it_the_start() {
    let (mut shown, _) = Shown::aligning(2);
    let start = Pose::at([-30.0, 30.0, 0.0]);
    let there = shown.pose(LEFT);
    let made = shown.view.data().filtered(|_| true);
    assert_eq!(made.instance_pose(LEFT), Some(there));
    assert_eq!(made.settled_pose(LEFT), Some(start));
    assert_eq!(made.settled_pose(TRAY), made.instance_pose(TRAY));
    let how = Alignment::default().with_offset(1.0);
    shown.view.set_alignment(how).unwrap();
    let there = shown.pose(LEFT);
    shown.view.set_data(Arc::new(made.clone()));
    assert_eq!(shown.pose(LEFT), there);
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.moving().unwrap().from, start);
    shown.view.cancel_gesture();
    assert_eq!(shown.pose(LEFT), start);
    assert_eq!(shown.frame().assembly.last(), Some(&cancelled(LEFT, start)));

    // It arrives when the gesture is long over: the instance is not left where nothing holds it.
    shown.view.set_data(Arc::new(made.clone()));
    assert_eq!(shown.pose(LEFT), start);
    assert_eq!(shown.frame().assembly, []);
    let mut plain = Shown::new(made);
    let again = plain.view.data().filtered(|_| true);
    plain.view.set_data(Arc::new(again));
    assert_eq!(plain.pose(LEFT), start, "also without assembly editing");

    // A drag goes on in it, from where it began.
    shown.view.set_aligning(false).unwrap();
    shown.select(LEFT);
    shown.frame();
    let at = shown.handle(Handle::Move(Axis::Z));
    let up = shown.way(Axis::Z);
    shown.press(at);
    shown.move_to(at + up * 5.0);
    let mut made = shown.view.data().filtered(|_| true);
    shown.move_to(at + up * 9.0);
    let there = shown.pose(LEFT);
    shown.view.set_data(Arc::new(made.clone()));
    assert_eq!(shown.pose(LEFT), there);
    assert_eq!(shown.view.data().settled_pose(LEFT), Some(start));
    assert_eq!(shown.frame().assembly, []);
    shown.view.cancel_gesture();
    assert_eq!(shown.pose(LEFT), start);
    assert_eq!(shown.frame().assembly, [cancelled(LEFT, start)]);

    // One that a host moved to the preview, in a scene of its own, keeps the start too.
    let at = shown.handle(Handle::Move(Axis::Z));
    shown.release(at);
    shown.press(at);
    shown.move_to(at + up * 9.0);
    let there = shown.pose(LEFT);
    assert_ne!(there, start);
    made.set_instance_pose(LEFT, there).unwrap();
    assert_eq!(made.settled_pose(LEFT), Some(there));
    shown.frame();
    shown.view.set_data(Arc::new(made));
    assert_eq!(shown.view.data().settled_pose(LEFT), Some(start));
    assert_eq!(shown.frame().assembly, []);
}

/// PV-ASM-3.9, PV-ASM-7.3, PV-ASM-7.6
#[test]
fn each_part_of_an_alignment_can_leave_the_scene_or_be_moved_in_it() {
    let (mut shown, [source, floor]) = Shown::aligning(1);
    let start = Pose::at([-30.0, 30.0, 0.0]);
    let other = shown.view.select_instance(Some(TRAY));
    assert_eq!(other, Err(AssemblyError::Busy));
    shown.view.align_pick(floor).unwrap();
    shown.frame();

    // The host has it elsewhere now: that is where it goes back to.
    let mut moved = shown.view.data().filtered(|_| true);
    let elsewhere = Pose::at([-31.0, 28.0, 44.0]);
    moved.set_instance_pose(LEFT, elsewhere).unwrap();
    shown.view.set_data(Arc::new(moved));
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.moving().unwrap().from, elsewhere);
    close(shown.pose(LEFT).position, [-31.0, 28.0, 0.8], NEAR);

    // Without its target it waits for another one.
    let all = Arc::clone(shown.view.data());
    let without = |instance: u32| {
        let mut out = Scene3dData::default();
        for (part, at, number) in [
            (board(), elsewhere, LEFT),
            (tray(), Pose::at([0.0, -30.0, 0.0]), TRAY),
        ] {
            if number == instance {
                continue;
            }
            let revision = all.instance_revision(number).unwrap();
            let place = at.transform().unwrap();
            (out.append(&part.with_revision(revision), &place, number, 0)).unwrap();
        }
        Arc::new(out)
    };
    shown.frame();
    shown.view.set_data(without(TRAY));
    let state = shown.view.align_state().unwrap();
    assert_eq!(picked(&state), [Some(source), None]);
    assert_eq!(state.problem, Some(AssemblyError::Stale));
    assert_eq!(shown.pose(LEFT), elsewhere);
    let events = shown.frame().assembly;
    let over = cancelled(LEFT, elsewhere);
    assert!(!events.contains(&over), "{events:?}");

    // Without the part that moves nothing is left of it, and the mode stays.
    shown.view.set_data(without(LEFT));
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.picks, AlignPicks::None);
    let events = shown.frame().assembly;
    assert_eq!(events, [over, AssemblyEvent::SelectionGone(LEFT)]);
    assert_ne!(start, elsewhere);
}

/// PV-ASM-7.3
#[test]
fn a_locked_instance_offers_no_source_and_a_new_step_forgets_the_reason() {
    let (mut shown, [source, floor]) = Shown::aligning(0);
    shown.view.assembly.locked.insert(TRAY);
    let all = shown.view.eligible_features().unwrap();
    assert!(all.iter().any(|f| f.id == source));
    assert!(all.iter().all(|f| f.id.mesh.instance != TRAY));
    shown.view.align_pick(source).unwrap();
    let all = shown.view.eligible_features().unwrap();
    assert!(all.iter().any(|f| f.id == floor), "as a target it is good");
    let side = shown.feature(
        POST,
        |f| matches!(f.shape, Shape::Cylinder { radius, .. } if (radius - 3.0).abs() < 0.02),
    );
    shown.view.align_pick(side.id).unwrap_err();
    let state = shown.view.align_state().unwrap();
    assert_eq!(state.problem, Some(AssemblyError::Incompatible));
    shown.view.align_again(AlignStep::Target).unwrap();
    assert_eq!(shown.view.align_state().unwrap().problem, None);
}

/// PV-ASM-6.4, PV-ASM-6.8, PV-ASM-7.5
#[test]
fn the_relation_decides_what_can_be_picked_and_how_it_lies() {
    let mut shown = Shown::editing(Projection::Perspective);
    let wall = shown.feature(
        POST,
        |f| matches!(f.shape, Shape::Cylinder { radius, .. } if (radius - 3.0).abs() < 0.02),
    );
    let floor = shown.level(TRAY, 0.0, 1.0);
    let start = shown.pose(POST);
    shown.view.set_aligning(true).unwrap();
    shown.view.align_pick(wall.id).unwrap();
    assert!(!shown.view.eligible_features().unwrap().contains(&floor));
    let refused = shown.view.align_pick(floor.id);
    assert_eq!(refused, Err(AssemblyError::Incompatible));

    assert_eq!(wall.shape.relations(&floor.shape), [Relation::Tangent]);
    let tangent = Alignment::new(Relation::Tangent).with_offset(0.5);
    shown.view.set_alignment(tangent).unwrap();
    assert!(shown.view.eligible_features().unwrap().contains(&floor));
    shown.view.align_pick(floor.id).unwrap();
    let there = shown.view.feature(wall.id).unwrap();
    let Shape::Cylinder { axis, radius, .. } = there.shape else {
        panic!("a wall stays one: {there:?}");
    };
    assert!(axis[2].abs() < 1e-6, "it lies: {axis:?}");
    assert!((center(&there)[2] - radius - 0.5).abs() < NEAR);

    // Another relation that the two cannot have: both stay, and nothing can be applied.
    let mate = Alignment::new(Relation::Mate);
    shown.view.set_alignment(mate).unwrap();
    let state = shown.view.align_state().unwrap();
    assert_eq!(picked(&state), [Some(wall.id), Some(floor.id)]);
    assert_eq!((state.step(), shown.pose(POST)), (AlignStep::Target, start));
    assert_eq!(shown.view.apply_align(), Err(AssemblyError::Incompatible));
    shown.view.set_alignment(tangent).unwrap();
    assert_eq!(shown.view.align_state().unwrap().step(), AlignStep::Ready);

    // Farther away than a scene can show.
    let far = tangent.with_offset(1e39);
    shown.view.set_alignment(far).unwrap();
    assert_eq!(shown.view.apply_align(), Err(AssemblyError::Range));
    assert_eq!(shown.pose(POST), start);
    let endless = tangent.with_offset(f64::NAN);
    let refused = shown.view.set_alignment(endless);
    assert_eq!(refused, Err(AssemblyError::Range));
    assert_eq!(shown.view.align_state().unwrap().how, far);
}

/// PV-ASM-3.5, PV-ASM-6.5
#[test]
fn aligning_what_is_aligned_is_no_step_of_an_undo_history() {
    let mut shown = Shown::editing(Projection::Perspective);
    let tilted = |position, rotation| Pose { position, rotation };
    let (left, tray) = (
        tilted([1.3, 2.7, 19.1], [11.0, -7.0, 33.0]),
        tilted([0.0; 3], [3.0, 17.0, 0.0]),
    );
    shown.view.set_instance_pose(LEFT, left).unwrap();
    shown.view.set_instance_pose(TRAY, tray).unwrap();
    let flat = |shown: &mut Shown, instance: u32, up: f64| {
        let all = shown.view.features(instance).unwrap().into_iter();
        let mut all = all.filter(|f| {
            f.id.mesh.component.is_none()
                && matches!(f.shape, Shape::Plane { normal, .. } if normal[2] * up > 0.9)
        });
        all.next().unwrap().id
    };
    let ids = [flat(&mut shown, LEFT, -1.0), flat(&mut shown, TRAY, 1.0)];
    shown.view.set_aligning(true).unwrap();
    let mut told = Vec::new();
    for _ in 0..4 {
        for id in ids {
            shown.view.align_pick(id).unwrap();
        }
        shown.view.apply_align().unwrap();
        told.push(commits(&shown.frame().assembly).len());
    }
    assert_eq!(told, [1, 0, 0, 0]);
}
