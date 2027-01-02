//! PV-EDIT: bursts of changes on a small board.

use std::sync::Arc;

use ecad_edit::{
    Access, Applied, ApplyError, Area, BoardIds, Change, ChangeError, Conflict, Content, Detached,
    NetRule, Obstacle, Options, PairRule, Plan, PlanError, Reason, Rules, RunError, Snapshot,
    Target, ToolCheck, ViaFinish, ViolationKind, copper, merge, preview, run, run_with,
};
use ecad_model::Owner;
use ecad_model::board::{
    Board, BoardText, Component, DiffPair, Drill, EdgeContour, Graphic, Hole, KeepOut, Model3d,
    ModelFormat, ModelSource, Net, Pad, PadCopper, PadShape, PlatedEdge, Track, ValueSource, Via,
    ViaMask, ViaProtection, Zone,
};
use ecad_model::geometry::{BBox, Contour, Point, Polygon, Shape, Size, Stroke, Text, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_model::stackup::SurfaceFinish;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn line(a: Point, b: Point) -> Shape {
    Shape::Line { start: a, end: b }
}

/// R1 at (5, 10) and R2 at (15, 10), both with net A on pad 1 and net B on pad 2, 2 mm apart, on a
/// board of 20 by 20 mm.
fn board() -> Snapshot {
    let net = |name: &str| Net::new(name);
    let part = |name: &str, x: f64| Component {
        designator: name.into(),
        position: at(x, 10.0),
        ..Component::default()
    };
    let pad = |part, number: &str, x: f64, y: f64, net| Pad {
        component: Some(part),
        number: number.into(),
        position: at(x, y),
        size: Size::new(mm(1.0), mm(1.0)),
        shape: PadShape::Rect,
        copper: Some(LayerSpan::on(Layer::TOP_COPPER)),
        net: Some(net),
        ..Pad::default()
    };
    let board = Board {
        copper_layer_count: 2,
        outlines: vec![Contour::rect(at(0.0, 0.0), at(20.0, 20.0))],
        nets: vec![net("A"), net("B")],
        components: vec![part("R1", 5.0), part("R2", 15.0)],
        pads: vec![
            pad(0, "1", 5.0, 11.0, 0),
            pad(0, "2", 5.0, 9.0, 1),
            pad(1, "1", 15.0, 11.0, 0),
            pad(1, "2", 15.0, 9.0, 1),
        ],
        ..Board::default()
    };
    let ids = BoardIds {
        components: vec![Some("r1".into()), Some("r2".into())],
        stable: true,
        ..BoardIds::default()
    };
    Snapshot::new(board, ids, Rules::default())
}

/// PV-EDIT-2.1, PV-EDIT-2.2. A reread may renumber both nets and pads.
#[test]
fn constraints_and_jumpers_follow_their_endpoints() {
    use ecad_model::board::{Jumper, LengthRule};

    let mut a = board();
    a.board.diff_pairs.push(DiffPair {
        name: "AB".into(),
        positive: 0,
        negative: 1,
        classes: vec![],
        source: ValueSource::File,
    });
    a.board.length_rules.push(LengthRule {
        nets: vec![0],
        enabled: true,
        max: Some(mm(5.0)),
        ..LengthRule::default()
    });
    a.board.jumpers.push(Jumper {
        pads: vec![0, 2],
        drawn: true,
    });
    let mut b = a.clone();
    b.board.nets.reverse();
    for pad in &mut b.board.pads {
        pad.net = pad.net.map(|id| 1 - id);
    }
    b.board.diff_pairs[0].positive = 1;
    b.board.diff_pairs[0].negative = 0;
    b.board.length_rules[0].nets = vec![1];
    b.board.pads.reverse();
    b.board.jumpers[0].pads = vec![1, 3];
    assert!(a.same_design(&b));

    b.board.diff_pairs[0].classes.push("fast".into());
    assert_eq!(areas(&b.content(), &a.content()), [Area::Rules]);
    b.board.diff_pairs[0].classes.clear();
    b.board.length_rules[0].nets = vec![0];
    assert_eq!(areas(&b.content(), &a.content()), [Area::Rules]);
    b.board.length_rules[0].nets = vec![1];
    for pads in [vec![0, 2], vec![1, usize::MAX]] {
        b.board.jumpers[0].pads = pads;
        assert_eq!(areas(&b.content(), &a.content()), [Area::Board]);
    }
}

#[test]
fn signal_paths_keep_their_pin_order_across_a_reread() {
    // PV-EDIT-2.1, PV-EDIT-2.2
    use ecad_model::board::{LengthRule, PinRef, XSignal};
    let mut a = board();
    for name in ["1", "2"] {
        let pins = ["R1", "R2"].map(|designator| PinRef {
            designator: designator.into(),
            pad: name.into(),
        });
        a.board.xsignals.push(XSignal {
            name: name.into(),
            pins: pins.into(),
            classes: vec![],
        });
    }
    a.board.length_rules.push(LengthRule {
        xsignals: vec!["1".into(), "2".into()],
        ..LengthRule::default()
    });
    let mut b = a.clone();
    b.board.xsignals.reverse();
    b.board.length_rules[0].xsignals.reverse();
    assert!(a.same_design(&b));
    b.board.xsignals[0].pins.reverse();
    assert_eq!(areas(&b.content(), &a.content()), [Area::Rules]);
    b.board.xsignals[0].pins.reverse();
    b.board.xsignals[0].pins[1].pad = "1".into();
    assert!(!a.same_design(&b));
}

fn add(net: &str, a: Point, b: Point) -> Change {
    Change::AddTrack {
        layer: Layer::TOP_COPPER,
        width: mm(0.2),
        shape: line(a, b),
        net: Some(net.into()),
    }
}

fn route_a() -> Change {
    add("A", at(5.0, 11.0), at(15.0, 11.0))
}

fn detour_a() -> [Change; 3] {
    [
        add("A", at(5.0, 11.0), at(8.0, 15.0)),
        add("A", at(8.0, 15.0), at(12.0, 15.0)),
        add("A", at(12.0, 15.0), at(15.0, 11.0)),
    ]
}

fn route_b() -> Change {
    add("B", at(5.0, 9.0), at(15.0, 9.0))
}

fn track(s: &mut Snapshot, id: &str, net: Option<usize>, a: Point, b: Point) {
    s.ids.tracks.resize(s.board.tracks.len(), None);
    s.ids.tracks.push(Some(id.into()));
    s.board.tracks.push(Track {
        net,
        ..Track::new(Layer::TOP_COPPER, mm(0.2), line(a, b))
    });
}

fn areas(now: &Content, before: &Content) -> Vec<Area> {
    now.differences(before).iter().map(|d| d.area).collect()
}

#[test]
fn what_does_not_matter_is_no_change() {
    // PV-EDIT-2.1
    let mut a = board();
    track(&mut a, "t1", Some(0), at(5.0, 11.0), at(8.0, 11.0));
    track(&mut a, "t2", Some(1), at(5.0, 9.0), at(8.0, 9.0));
    let mut b = a.clone();
    b.board.tracks.reverse();
    b.board.nets.reverse();
    for net in b.board.tracks.iter_mut().map(|t| &mut t.net) {
        *net = net.map(|n| 1 - n);
    }
    for net in b.board.pads.iter_mut().map(|p| &mut p.net) {
        *net = net.map(|n| 1 - n);
    }
    b.ids = BoardIds::default();
    b.board.update_lengths();
    assert_eq!(a.content(), b.content());

    b.board.tracks[0].width += 1;
    b.board.components[0].value = "10k".into();
    let changed = areas(&b.content(), &a.content());
    assert_eq!(changed, [Area::Components, Area::Tracks]);

    let mut tied = a.clone();
    tied.board.components[0].net_ties = vec![vec!["1".into(), "2".into()]];
    assert_eq!(areas(&tied.content(), &a.content()), [Area::Components]);

    // PV-EDIT-2.2: one track is another one, and two are new.
    let track = b.board.tracks[0].clone();
    b.board.tracks.extend([track.clone(), track]);
    let differences = b.content().differences(&a.content());
    let tracks = differences.last().unwrap();
    assert_eq!(
        (tracks.area.as_str(), tracks.gone, tracks.new),
        ("tracks", 1, 3)
    );
}

fn reverse_components(s: &mut Snapshot) {
    s.board.components.reverse();
    s.ids.components.reverse();
    let last = s.board.components.len() - 1;
    let owners = s
        .board
        .pads
        .iter_mut()
        .map(|p| &mut p.component)
        .chain(s.board.tracks.iter_mut().map(|t| &mut t.component))
        .chain(s.board.vias.iter_mut().map(|v| &mut v.component));
    for owner in owners.flatten() {
        *owner = last - *owner;
    }
}

#[test]
fn copper_follows_its_part_across_component_renumbering() {
    // PV-EDIT-2.2 and 3.3
    let mut base = board();
    track(&mut base, "t", Some(0), at(5.0, 11.0), at(6.0, 11.0));
    base.board.tracks[0].component = Some(0);
    base.board.vias.push(Via {
        component: Some(1),
        ..free_via(Some(1))
    });
    let mut now = base.clone();
    reverse_components(&mut now);
    assert!(base.same_design(&now));

    now.board.tracks[0].component = None;
    now.board.vias[0].component = None;
    assert_eq!(
        areas(&now.content(), &base.content()),
        [Area::Tracks, Area::Vias]
    );
    let merged = merge(&base, &now, &[route_a(), route_b()]);
    assert_eq!(merged.conflicts.len(), 2);
    assert!(
        merged
            .conflicts
            .iter()
            .all(|c| c.reason == Reason::NetChanged)
    );

    now.board.pads[0].function = Some("VREF".into());
    assert_eq!(
        areas(&now.content(), &base.content()),
        [Area::Pads, Area::Tracks, Area::Vias]
    );
}

#[test]
fn parts_with_one_embedded_model_count_by_its_bytes() {
    // PV-EDIT-2.1
    let of = |first: &Arc<[u8]>, second: &Arc<[u8]>| {
        let mut s = board();
        for (part, data) in s.board.components.iter_mut().zip([first, second]) {
            part.models = vec![Model3d::embedded("m", ModelFormat::Step, data.clone())];
        }
        s
    };
    let bytes = |text: &[u8]| Arc::<[u8]>::from(text);
    let (a, same, b) = (bytes(b"one"), bytes(b"one"), bytes(b"two"));
    let shared = of(&a, &a);
    assert!(shared.same_design(&of(&a, &same)));
    assert_eq!(shared.content(), of(&a, &same).content());
    let other = of(&a, &b);
    assert!(!shared.same_design(&other));
    assert_eq!(
        areas(&other.content(), &shared.content()),
        [Area::Components]
    );

    // Another order is another board, and the same design.
    let mut turned = shared.clone();
    reverse_components(&mut turned);
    assert_ne!(turned, shared);
    assert!(turned.same_design(&shared));
}

#[test]
fn plating_and_finish_are_parts_of_the_board() {
    // PV-EDIT-2.1
    let plain = board();
    let edge = |net| PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: None,
        net: Some(net),
        span: LayerSpan::THROUGH,
        thickness: None,
    };
    let mut thick = plain.clone();
    thick.board.plating.edge = Some(mm(0.03));
    let mut plated = plain.clone();
    plated.board.plated_edges = vec![edge(0), edge(1)];
    let mut finished = plain.clone();
    finished.board.finish_layers[0] = Some(SurfaceFinish::default());
    for changed in [&thick, &plated, &finished] {
        assert_eq!(areas(&changed.content(), &plain.content()), [Area::Board]);
    }
    // The order of the edges says nothing.
    let content = plated.content();
    plated.board.plated_edges.reverse();
    assert_eq!(plated.content(), content);
}

#[test]
fn models_for_analysis_count_and_move_with_the_part() {
    // PV-BOARD-4.8, PV-EDIT-1.4 and 2.1
    let body = Model3d {
        source: ModelSource::Extruded {
            outline: Contour::rect(at(4.0, 9.0), at(6.0, 11.0)),
            standoff: 0,
            height: mm(1.0),
            color: None,
        },
        ..Model3d::from_path("")
    };
    let (mut shown, mut detailed) = (board(), board());
    shown.board.components[0].models = vec![body.clone()];
    detailed.board.components[0].analysis_models = vec![body];
    let changed = areas(&shown.content(), &detailed.content());
    assert_eq!(changed, [Area::Components]);
    assert_ne!(detailed.content(), board().content());

    let to = Change::MoveComponent {
        id: "r1".into(),
        position: at(6.0, 5.0),
        rotation: 0.0,
    };
    let [shown, detailed] = [shown, detailed].map(|s| s.with(std::slice::from_ref(&to)).unwrap());
    let moved = &detailed.board.components[0].analysis_models;
    assert_eq!(*moved, shown.board.components[0].models);
    let ModelSource::Extruded { outline, .. } = &moved[0].source else {
        panic!("{moved:?}");
    };
    assert_eq!(outline.bbox().center(), at(6.0, 5.0));
}

#[test]
fn a_move_takes_the_pads_along() {
    // PV-EDIT-1.4
    let s = board();
    let change = Change::MoveComponent {
        id: "r1".into(),
        position: at(6.0, 5.0),
        rotation: 90.0,
    };
    let after = s.with(&[change]).unwrap();
    assert_eq!(after.board.pads[0].position, at(5.0, 5.0));
    assert_eq!(after.board.pads[1].position, at(7.0, 5.0));
    assert!((after.board.pads[0].rotation - 90.0).abs() < 1e-9);
    assert_eq!(after.board.pads[2], s.board.pads[2]);

    // A via of the part goes along, and is no obstacle for it.
    let mut s = s;
    let via = Via {
        net: Some(1),
        component: Some(0),
        ..Via::new(at(5.0, 11.0), mm(0.6), mm(0.3))
    };
    let free = Via {
        position: at(2.0, 2.0),
        component: None,
        ..via.clone()
    };
    s.board.vias = vec![free, via];
    s.ids.vias = vec![Some("free".into()), None];
    let slot = |component| Hole {
        position: at(5.0, 11.0),
        drill: Drill {
            diameter: mm(0.3),
            slot_length: Some(mm(0.5)),
            offset: at(1.0, 0.0),
            ..Drill::default()
        },
        component,
        ..Hole::default()
    };
    s.board.holes = vec![slot(Some(0)), slot(None)];
    let changes = [
        Change::RemoveVia { id: "free".into() },
        Change::MoveComponent {
            id: "r1".into(),
            position: at(6.0, 5.0),
            rotation: 0.0,
        },
    ];
    let after = s.with(&changes).unwrap();
    assert_eq!(after.board.vias.len(), 1);
    assert_eq!(after.board.vias[0].position, at(6.0, 6.0));
    assert_eq!(after.board.vias[0].component, Some(0));
    let was = &s.board.components[0];
    let (was, turn) = (was.position, -was.rotation);
    let [hole, other] = &after.board.holes[..] else {
        panic!("two holes")
    };
    let expected = s.board.holes[0]
        .drill
        .contour(s.board.holes[0].position, 0.0);
    let place = |p: Point| at(6.0, 5.0) + (p - was).rotated(Point::ZERO, turn);
    let expected = expected.mapped(place, false);
    assert!(
        hole.drill
            .contour(hole.position, 0.0)
            .start
            .distance(expected.start)
            < 3.0
    );
    assert_eq!(other, &s.board.holes[1]);
    assert_eq!(merge(&s, &s, &changes).conflicts, []);
}

#[test]
fn unrelated_changes_go_together() {
    // PV-EDIT-3.1
    let base = board();
    let mut now = base.clone();
    now.board.components[1].value = "1k".into();
    track(&mut now, "x", None, at(2.0, 2.0), at(4.0, 2.0));
    let merged = merge(&base, &now, &[route_a(), route_b()]);
    assert_eq!(merged.changes, [route_a(), route_b()]);
    assert_eq!(merged.conflicts, []);
    assert_eq!(merged.warnings, []);
}

#[test]
fn a_new_track_in_the_way_blocks_one_net() {
    // PV-EDIT-4.1
    let base = board();
    let mut now = base.clone();
    track(&mut now, "x", None, at(10.0, 10.0), at(10.0, 14.0));
    let merged = merge(&base, &now, &[route_a(), route_b()]);
    assert_eq!(merged.changes, [route_b()]);
    let [conflict] = &merged.conflicts[..] else {
        panic!("{:?}", merged.conflicts);
    };
    assert_eq!(
        (conflict.net.as_deref(), &conflict.changes),
        (Some("A"), &vec![0])
    );
    let Reason::Blocked { violations } = &conflict.reason else {
        panic!("{:?}", conflict.reason);
    };
    let violation = &violations[0];
    assert_eq!(violation.kind, ViolationKind::Short);
    assert_eq!(violation.kind.to_string(), "touches another net");
    assert_eq!(conflict.reason.to_string(), "something is in the way");
}

#[test]
fn a_part_that_moved_takes_its_nets_out() {
    // PV-EDIT-3.3
    let base = board();
    let mut now = base.with(&[Change::MoveComponent {
        id: "r2".into(),
        position: at(15.0, 5.0),
        rotation: 0.0,
    }]);
    let now = now.as_mut().unwrap();
    let merged = merge(&base, now, &[route_a()]);
    assert_eq!(merged.changes, []);
    assert_eq!(merged.conflicts[0].reason, Reason::NetChanged);

    // The burst moved it as well: theirs stays, and the copper for the new place goes too.
    let plan = [
        Change::MoveComponent {
            id: "r2".into(),
            position: at(15.0, 12.0),
            rotation: 0.0,
        },
        add("A", at(5.0, 11.0), at(15.0, 13.0)),
    ];
    let merged = merge(&base, now, &plan);
    assert_eq!(merged.changes, []);
    let reasons: Vec<_> = merged.conflicts.iter().map(|c| &c.reason).collect();
    assert!(reasons.contains(&&Reason::PartMoved), "{reasons:?}");
    assert_eq!(merged.conflicts.len(), 2);

    // Both sides moved it to the same place.
    let merged = merge(&base, &base.with(&plan[..1]).unwrap(), &plan[..1]);
    assert_eq!((merged.already, merged.conflicts.len()), (vec![0], 0));
}

#[test]
fn removed_items_are_found_by_what_they_are() {
    // PV-EDIT-3.2
    let mut base = board();
    track(&mut base, "0", Some(0), at(5.0, 11.0), at(8.0, 11.0));
    track(&mut base, "1", Some(0), at(8.0, 11.0), at(12.0, 11.0));
    let mut now = base.clone();
    for s in [&mut base, &mut now] {
        s.ids.stable = false;
    }
    now.board.tracks.reverse();
    let plan = [Change::RemoveTrack { id: "1".into() }];
    let merged = merge(&base, &now, &plan);
    assert_eq!(merged.changes, [Change::RemoveTrack { id: "0".into() }]);

    // With ids that stay, a track that was changed is not removed.
    for s in [&mut base, &mut now] {
        s.ids.stable = true;
    }
    now = base.clone();
    now.board.tracks[1].width = mm(1.0);
    let merged = merge(&base, &now, &plan);
    assert_eq!(merged.conflicts[0].reason, Reason::NetChanged);
}

#[test]
fn a_removed_item_that_came_back_has_another_id() {
    // PV-EDIT-3.2
    let mut base = board();
    track(&mut base, "t1", Some(0), at(5.0, 11.0), at(8.0, 11.0));
    track(&mut base, "t2", Some(0), at(8.0, 11.0), at(12.0, 11.0));
    let remove = |id: &str| Change::RemoveTrack { id: id.into() };

    // Deleted and drawn again: the same track, under a new id.
    let mut now = base.clone();
    now.ids.tracks[0] = Some("t9".into());
    let merged = merge(&base, &now, &[remove("t1"), remove("t2")]);
    assert_eq!(merged.changes, [remove("t9"), remove("t2")]);
    assert_eq!((merged.already, merged.conflicts), (vec![], vec![]));

    // Locked meanwhile: it is still there and cannot be removed.
    now.ids.tracks[0] = None;
    let merged = merge(&base, &now, &[remove("t1")]);
    assert_eq!(merged.changes, []);
    assert_eq!(merged.conflicts[0].reason, Reason::NetChanged);

    // An equal track that has its own id is not taken for the one that is gone.
    track(&mut base, "t3", Some(0), at(5.0, 11.0), at(8.0, 11.0));
    let now = base.with(&[remove("t1")]).unwrap();
    let merged = merge(&base, &now, &[remove("t1")]);
    assert_eq!(merged.changes, []);
}

#[test]
fn an_edit_works_again_after_it_was_taken_back() {
    // PV-EDIT-3.2, PV-EDIT-5.3
    let mut base = board();
    track(&mut base, "t1", Some(0), at(5.0, 11.0), at(8.0, 11.0));
    let mut target = Memory {
        now: base.clone(),
        edits: Vec::new(),
        errors: |s| {
            let open = s.board.tracks.is_empty();
            open.then(|| "A is open".to_owned()).into_iter().collect()
        },
    };
    let plan = vec![Change::RemoveTrack { id: "t1".into() }];
    let options = Options::default();
    let report = run(&mut target, &base, plan.clone(), &options, |_, _| vec![]).unwrap();
    assert!(report.taken_back);
    assert_eq!(report.board.as_ref(), Some(&target.now));
    assert_ne!(target.now.ids.tracks, base.ids.tracks);

    target.errors = |_| Vec::new();
    let report = run(&mut target, &base, plan, &options, |_, _| vec![]).unwrap();
    assert_eq!(report.applied.len(), 1);
    assert_eq!(target.now.board.tracks, []);
}

#[test]
fn rules_that_the_plan_did_not_keep_are_warnings() {
    // PV-EDIT-4.3
    let base = board();
    let close = add("A", at(5.0, 11.0), at(5.7, 9.6));
    let merged = merge(&base, &base, &[close]);
    assert_eq!(merged.changes.len(), 1);
    assert_eq!(merged.warnings[0].kind, ViolationKind::Clearance);
    // A short never passes.
    let short = add("A", at(5.0, 11.0), at(5.0, 9.0));
    assert_eq!(merge(&base, &base, &[short]).changes, []);
}

#[test]
fn vias_keep_away_from_holes_edges_and_keepouts() {
    // PV-EDIT-4.2
    let base = board();
    let via = |x, y| Change::AddVia {
        position: at(x, y),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: Some("A".into()),
        finish: None,
    };
    let kind = |now: &Snapshot, change: Change| {
        let merged = merge(&base, now, &[change]);
        merged.conflicts.first().map(|c| match &c.reason {
            Reason::Blocked { violations } => violations[0].kind,
            other => panic!("{other:?}"),
        })
    };
    let mut now = base.clone();
    now.board
        .vias
        .push(Via::new(at(10.0, 5.0), mm(0.6), mm(0.3)));
    assert_eq!(kind(&now, via(10.7, 5.0)), Some(ViolationKind::Clearance));
    assert_eq!(kind(&now, via(10.9, 5.0)), None);

    let mut now = base.clone();
    now.board.outlines = vec![Contour::rect(at(0.0, 0.0), at(18.0, 20.0))];
    assert_eq!(kind(&now, via(17.8, 5.0)), Some(ViolationKind::Edge));
    assert_eq!(kind(&now, via(19.0, 5.0)), Some(ViolationKind::Edge));

    let mut now = base.clone();
    now.board.zones.push(Zone {
        layer: Layer::KeepOut,
        net: None,
        outline: Contour::rect(at(9.0, 4.0), at(11.0, 6.0)),
        holes: Vec::new(),
        fill: Vec::new(),
        priority: 0,
        keepout: Some(KeepOut {
            vias: true,
            ..KeepOut::NONE
        }),
        component: None,
        name: None,
        id: None,
        settings: None,
    });
    assert_eq!(kind(&now, via(10.0, 5.0)), Some(ViolationKind::KeepOut));
    assert_eq!(kind(&now, add("A", at(9.5, 5.0), at(10.5, 5.0))), None);
}

#[test]
fn changes_that_make_no_sense_are_left_out() {
    // PV-EDIT-1.5
    let base = board();
    let plan = [
        add("C", at(1.0, 1.0), at(2.0, 1.0)),
        Change::RemoveVia { id: "?".into() },
        route_b(),
    ];
    let merged = merge(&base, &base, &plan);
    assert_eq!((merged.changes.len(), merged.conflicts.len()), (1, 2));
    assert!(base.with(&plan).is_err());
}

/// A board in memory. `edits` happen to it one by one, each right before it is written.
struct Memory {
    now: Snapshot,
    edits: Vec<fn(&mut Snapshot)>,
    errors: fn(&Snapshot) -> Vec<String>,
}

impl Memory {
    fn new(now: Snapshot) -> Self {
        Self {
            now,
            edits: Vec::new(),
            errors: |_| Vec::new(),
        }
    }
}

fn run_route_a(target: &mut impl Target<Error = String>, base: &Snapshot) -> ecad_edit::Report {
    run(
        target,
        base,
        vec![route_a()],
        &Options::default(),
        |_, _| Vec::new(),
    )
    .unwrap()
}

impl Target for Memory {
    type Error = String;

    fn access(&self) -> Access {
        Access::default()
    }

    fn read(&mut self) -> Result<Snapshot, String> {
        Ok(self.now.clone())
    }

    fn apply(
        &mut self,
        _: &str,
        expected: &Snapshot,
        changes: &[Change],
    ) -> Result<Applied, ApplyError<String>> {
        if let Some(edit) = self.edits.pop() {
            edit(&mut self.now);
        }
        if self.now.content() != expected.content() {
            return Err(ApplyError::Changed);
        }
        let mut now = self.now.with(changes).map_err(|e| e.to_string())?;
        let old = now.ids.tracks.len();
        let mut added = Vec::new();
        for i in old..now.board.tracks.len() {
            now.ids.tracks.push(Some(format!("new{i}")));
            added.push(format!("new{i}"));
        }
        self.now = now;
        Ok(Applied {
            added,
            diagnostics: Vec::new(),
        })
    }

    fn errors(&mut self) -> Result<Option<Vec<String>>, String> {
        Ok(Some((self.errors)(&self.now)))
    }
}

#[test]
fn a_round_plans_again_what_is_blocked() {
    // PV-EDIT-5.1, PV-EDIT-5.2
    let base = board();
    let mut target = Memory {
        now: base.clone(),
        edits: vec![|s| track(s, "x", None, at(10.0, 10.0), at(10.0, 14.0))],
        errors: |_| Vec::new(),
    };
    let plan = vec![route_a(), route_b()];
    let report = run(&mut target, &base, plan, &Options::default(), |now, bad| {
        assert_eq!(bad[0].net.as_deref(), Some("A"));
        assert_eq!(now.board.tracks.len(), 2);
        detour_a().into()
    });
    let report = report.unwrap();
    assert_eq!((report.applied.len(), report.rounds), (4, 1));
    assert_eq!(report.changed_meanwhile, [Area::Tracks]);
    assert_eq!(report.conflicts, []);
    assert_eq!(target.now.board.tracks.len(), 5);
}

#[test]
fn a_burst_that_the_tool_rejects_is_taken_back() {
    // PV-EDIT-5.3
    let base = board();
    let mut target = Memory {
        now: base.clone(),
        edits: Vec::new(),
        errors: |s| {
            let mut errors = vec!["old".to_owned()];
            errors.extend((!s.board.tracks.is_empty()).then(|| "new".to_owned()));
            errors
        },
    };
    let report = run_route_a(&mut target, &base);
    assert!(report.taken_back && report.applied.is_empty());
    assert_eq!(report.new_errors, ["new"]);
    assert_eq!(target.now.content(), base.content());
}

#[test]
fn a_burst_that_could_not_be_taken_back_is_reported_with_the_board() {
    // PV-EDIT-5.3, PV-EDIT-5.8
    let base = board();
    let mut target = Memory {
        now: base.clone(),
        // The last one goes first: the burst finds the board at rest.
        edits: vec![
            |s| track(s, "x", None, at(15.0, 15.0), at(16.0, 15.0)),
            |_| {},
        ],
        errors: |s| {
            let made = !s.board.tracks.is_empty();
            made.then(|| "new".to_owned()).into_iter().collect()
        },
    };
    let report = run_route_a(&mut target, &base);
    assert!(!report.taken_back);
    assert_eq!(report.applied.len(), 1);
    assert_eq!(report.diagnostics[0].code, "edit.not-taken-back");
    assert_eq!(report.changed_after, [Area::Tracks]);
    let board = report.board.unwrap();
    assert_eq!(board.board.tracks.len(), 2);
    assert_eq!(board, target.now);
}

#[test]
fn a_board_that_never_rests_is_left_alone() {
    // PV-EDIT-5.4
    let edit: fn(&mut Snapshot) = |s| s.board.components[0].value.push('1');
    let mut target = Memory {
        now: board(),
        edits: vec![edit; 20],
        errors: |_| Vec::new(),
    };
    let options = Options::default();
    let result = run(
        &mut target,
        &board(),
        vec![route_a()],
        &options,
        |_, _| vec![],
    );
    assert_eq!(result, Err(RunError::Busy));
    assert_eq!(target.now.board.tracks, []);
}

/// The board without its parts.
fn bare() -> Snapshot {
    let mut s = board();
    s.board.pads.clear();
    s.board.components.clear();
    s.ids.components.clear();
    s
}

fn shift(id: &str, to: Point, rotation: f64) -> Change {
    Change::MoveComponent {
        id: id.into(),
        position: to,
        rotation,
    }
}

fn drawing(shape: Shape, pen: f64, filled: bool, net: Option<usize>) -> Graphic {
    Graphic {
        layer: Layer::TOP_COPPER,
        shape,
        stroke: Stroke {
            width: mm(pen),
            ..Stroke::default()
        },
        filled,
        component: None,
        net,
        clear: false,
        keepout: None,
        id: None,
    }
}

fn free_via(net: Option<usize>) -> Via {
    Via {
        net,
        ..Via::new(at(5.0, 5.0), mm(0.6), mm(0.3))
    }
}

#[test]
fn the_last_move_of_a_part_counts() {
    // PV-EDIT-1.2
    let base = board();
    let plan = [
        shift("r1", at(6.0, 5.0), 90.0),
        shift("r1", at(5.0, 10.0), 0.0),
    ];
    let merged = merge(&base, &base, &plan);
    assert_eq!((merged.changes, merged.already), (vec![], vec![0, 1]));
    assert_eq!(
        base.with(&plan).unwrap().board.components[0].position,
        at(5.0, 10.0)
    );
}

#[test]
fn an_impossible_change_takes_its_net_along() {
    // PV-EDIT-3.3
    let base = board();
    let mut thin = route_a();
    if let Change::AddTrack { width, .. } = &mut thin {
        *width = 0;
    }
    let merged = merge(&base, &base, &[route_a(), route_b(), thin]);
    assert_eq!(merged.changes, [route_b()]);
    assert_eq!(merged.conflicts[0].changes, [0, 2]);
    assert_eq!(merged.conflicts[0].net.as_deref(), Some("A"));
}

#[test]
fn places_and_arcs_that_no_tool_can_hold_are_refused() {
    // PV-EDIT-1.5
    let base = board();
    let arc = |start_angle, sweep| Change::AddTrack {
        layer: Layer::TOP_COPPER,
        width: mm(0.2),
        shape: Shape::Arc {
            center: at(5.0, 5.0),
            radius: mm(1.0),
            start_angle,
            sweep,
        },
        net: None,
    };
    assert!(base.with(&[arc(10.0, -359.0)]).is_ok());
    let far = Point::new(i64::MAX, 0);
    let one_layer = Change::AddVia {
        position: at(5.0, 5.0),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::on(Layer::TOP_COPPER),
        net: None,
        finish: None,
    };
    for change in [
        arc(f64::NAN, 90.0),
        arc(0.0, 0.0),
        arc(0.0, 1e-13),
        arc(0.0, 360.0),
        arc(0.0, 1e9),
        one_layer,
        add("A", far, at(1.0, 1.0)),
        shift("r1", far, 45.0),
        shift("r1", at(1.0, 1.0), f64::NAN),
    ] {
        let result = base.with(std::slice::from_ref(&change));
        assert!(
            matches!(result, Err(ChangeError::Invalid { .. })),
            "{change:?}"
        );
    }
    // A router's ring becomes two halves.
    let circle = Shape::Circle {
        center: at(5.0, 5.0),
        radius: mm(1.0),
    };
    let ring = Track::new(Layer::TOP_COPPER, mm(0.2), circle);
    let halves = copper(&base.board, &[ring], &[]);
    assert_eq!(base.with(&halves).unwrap().board.tracks.len(), 2);
}

#[test]
fn an_id_that_is_there_twice_names_nothing() {
    // PV-EDIT-1.3
    let mut base = bare();
    track(&mut base, "t", Some(0), at(2.0, 3.0), at(4.0, 3.0));
    track(&mut base, "t", Some(1), at(2.0, 9.0), at(4.0, 9.0));
    let remove = Change::RemoveTrack { id: "t".into() };
    let result = base.with(std::slice::from_ref(&remove));
    let error = ChangeError::AmbiguousItem { id: "t".into() };
    assert_eq!(result, Err(error.clone()));

    // Only the board by now has it twice.
    for stable in [true, false] {
        let mut once = bare();
        track(&mut once, "t", Some(0), at(2.0, 3.0), at(4.0, 3.0));
        let mut now = base.clone();
        now.ids.stable = stable;
        now.board.tracks[1].net = None;
        once.ids.stable = stable;
        let merged = merge(&once, &now, std::slice::from_ref(&remove));
        assert_eq!(merged.changes, []);
        let error = error.clone();
        assert_eq!(merged.conflicts[0].reason, Reason::Unusable { error });
    }
}

#[test]
fn copper_without_a_net_stands_alone() {
    // PV-EDIT-3.1, PV-EDIT-3.2
    let base = bare();
    let mut now = base.clone();
    track(&mut now, "x", Some(1), at(3.0, 2.0), at(3.0, 4.0));
    let free = |a, b| match add("A", a, b) {
        Change::AddTrack {
            layer,
            width,
            shape,
            ..
        } => Change::AddTrack {
            layer,
            width,
            shape,
            net: None,
        },
        other => other,
    };
    let plan = [
        free(at(2.0, 3.0), at(4.0, 3.0)),
        free(at(15.0, 15.0), at(16.0, 15.0)),
    ];
    let merged = merge(&base, &now, &plan);
    assert_eq!(merged.changes, plan[1..]);

    // One that somebody made wider is not gone, also where ids are places in a file.
    let mut base = bare();
    base.ids.stable = false;
    track(&mut base, "track:0", None, at(2.0, 3.0), at(4.0, 3.0));
    let mut now = base.clone();
    now.board.tracks[0].width = mm(0.5);
    let plan = [Change::RemoveTrack {
        id: "track:0".into(),
    }];
    let merged = merge(&base, &now, &plan);
    assert_eq!(merged.already, [0_usize; 0]);
    assert_eq!(merged.conflicts[0].reason, Reason::NetChanged);
}

#[test]
fn touching_is_a_short_without_any_clearance() {
    // PV-EDIT-4.1
    let mut base = board();
    base.rules.default.clearance = 0;
    let short = add("A", at(5.0, 11.0), at(5.0, 9.0));
    assert_eq!(merge(&base, &base, &[short]).changes, []);
    let area = Polygon::simple(Contour::rect(at(9.0, 4.0), at(11.0, 6.0)));
    let shape = Shape::Polygon(area);
    base.board.graphics = vec![drawing(shape, 0.0, true, Some(1))];
    let short = add("A", at(8.0, 5.0), at(12.0, 5.0));
    assert_eq!(merge(&base, &base, &[short]).changes, []);
}

#[test]
fn new_copper_without_a_net_may_touch_its_like() {
    // PV-EDIT-4.1
    let base = board();
    let [a, b, c] = [at(5.0, 5.0), at(8.0, 5.0), at(8.0, 8.0)];
    let free = |on: &Snapshot, points: &[Point]| {
        let mut plan = Plan::new(on);
        plan.track(None, Layer::TOP_COPPER, points, None).unwrap();
        plan.finish().unwrap().changes
    };
    let hole = |on: &Snapshot, place| {
        let mut plan = Plan::new(on);
        plan.via(None, place, None, None, LayerSpan::THROUGH)
            .unwrap();
        plan.finish().unwrap().changes
    };
    let plan = [free(&base, &[a, b, c]), hole(&base, c)].concat();
    assert_eq!(plan.len(), 3);
    assert_eq!(base.violations(&plan).unwrap(), []);
    let mut target = Memory::new(base.clone());
    let report = run(&mut target, &base, plan, &Options::default(), |_, _| vec![]).unwrap();
    assert_eq!((report.applied.len(), report.conflicts.len()), (3, 0));

    // The next one goes on from there. Beside it, the distance counts, and that of holes always.
    let now = target.now;
    let kinds = |changes: &[Change]| {
        let found = now.violations(changes).unwrap().into_iter();
        found.map(|v| v.kind).collect::<Vec<_>>()
    };
    assert_eq!(kinds(&free(&now, &[a, at(3.0, 5.0)])), []);
    let beside = [at(5.0, 4.75), at(7.0, 4.75)];
    assert_eq!(kinds(&free(&now, &beside)), [ViolationKind::Clearance]);
    assert_eq!(
        kinds(&hole(&now, at(8.0, 8.1))),
        [ViolationKind::HoleToHole]
    );
    // A pad with a net is in the way.
    let over = [at(3.0, 9.0), at(5.0, 9.0)];
    assert_eq!(kinds(&free(&now, &over)), [ViolationKind::Short]);

    // Two parts do not get one pad, with or without a net.
    let mut loose = base;
    for pad in &mut loose.board.pads {
        pad.net = None;
    }
    let found = loose
        .violations(&[shift("r1", at(15.0, 10.0), 0.0)])
        .unwrap();
    assert!(found.iter().any(|v| v.kind == ViolationKind::Short));
}

#[test]
fn copper_drawings_of_every_shape_are_seen() {
    // PV-EDIT-4.1
    let center = at(10.0, 5.0);
    let shapes = [
        Shape::Circle {
            center,
            radius: mm(1.0),
        },
        Shape::Rect {
            min: at(11.0, 6.0),
            max: at(9.0, 4.0),
            corner_radius: 0,
        },
        Shape::Ellipse {
            center,
            radius_x: mm(1.0),
            radius_y: mm(1.0),
            rotation: 0.0,
        },
        Shape::Polyline {
            points: vec![at(9.0, 4.0), at(11.0, 4.0), at(11.0, 6.0), at(9.0, 6.0)],
        },
        Shape::Polygon(Polygon::simple(Contour::rect(at(9.0, 4.0), at(11.0, 6.0)))),
    ];
    let hits = |shape: &Shape, pen, filled, x: f64| {
        let mut base = bare();
        base.board.graphics = vec![drawing(shape.clone(), pen, filled, Some(1))];
        let short = add("A", at(x - 0.1, 5.0), at(x + 0.1, 5.0));
        merge(&base, &base, &[short]).changes.is_empty()
    };
    for shape in &shapes {
        assert!(hits(shape, 0.0, true, 10.0), "{shape:?}");
        // The pen carries it farther than its outline.
        assert!(hits(shape, 1.0, true, 11.55), "{shape:?}");
        // Only a line around.
        assert!(!hits(shape, 0.1, false, 10.0), "{shape:?}");
        let on_the_line = matches!(shape, Shape::Polyline { .. }) || hits(shape, 0.1, false, 11.0);
        assert!(on_the_line, "{shape:?}");
    }
    let curve = Shape::Bezier {
        points: [at(10.0, 4.0), at(10.0, 4.5), at(10.0, 5.5), at(10.0, 6.0)],
    };
    assert!(hits(&curve, 0.2, false, 10.0));
}

#[test]
fn curves_are_checked_as_they_are_drawn() {
    // PV-EDIT-4.10
    let ellipse = |rotation| Shape::Ellipse {
        center: at(10.0, 5.0),
        radius_x: mm(4.0),
        radius_y: mm(1.0),
        rotation,
    };
    let curve = Shape::Bezier {
        points: [at(6.0, 4.0), at(8.0, 7.0), at(12.0, 7.0), at(14.0, 4.0)],
    };
    // A track of 0.2 mm above the middle of the shape, 0.1 mm from its highest line and shorter than its chords.
    let found = |shape: &Shape| {
        let lines = shape.lines(500.0);
        let top = lines.iter().flatten().map(|p| p.y).max().unwrap();
        let place = |x| Point::new(mm(x), top + mm(0.2));
        let mut base = bare();
        base.board.graphics = vec![drawing(shape.clone(), 0.0, true, Some(1))];
        base.rules.default.clearance = mm(0.15);
        base.violations(&[add("A", place(6.0), place(14.0))])
            .unwrap()
            .iter()
            .map(|v| (v.kind, v.gap))
            .collect::<Vec<_>>()
    };
    let close = [(ViolationKind::Clearance, mm(0.1))];
    assert_eq!(found(&ellipse(17.0)), close);
    assert_eq!(found(&curve), close);
    // An angle that is no number counts as 0, as in the picture.
    assert_eq!(found(&ellipse(f64::NAN)), close);
    assert_eq!(found(&ellipse(f64::INFINITY)), close);
}

#[test]
fn copper_texts_are_in_the_way() {
    // PV-EDIT-4.6
    let base = board();
    let text = |layer, visible| {
        let mut text = Text::new("REV A", at(8.0, 10.5));
        text.style.height = mm(1.0);
        text.visible = visible;
        BoardText::new(layer, text)
    };
    // Planned over the text: it is applied, and says so.
    let mut with_text = base.clone();
    with_text.board.texts = vec![text(Layer::TOP_COPPER, true)];
    let merged = merge(&with_text, &with_text, &[route_a()]);
    assert_eq!(merged.changes, [route_a()]);
    let [warning] = &merged.warnings[..] else {
        panic!("{:?}", merged.warnings);
    };
    assert_eq!(warning.kind, ViolationKind::Clearance);
    assert_eq!(warning.other.describe(&with_text.board), "copper text");

    // The text came after the plan.
    let merged = merge(&base, &with_text, &[route_a()]);
    assert_eq!(merged.changes, []);
    assert!(matches!(
        &merged.conflicts[0].reason,
        Reason::Blocked { violations } if violations[0].kind == ViolationKind::Clearance
    ));

    for harmless in [
        text(Layer::Silkscreen(Side::Top), true),
        text(Layer::BOTTOM_COPPER, true),
        text(Layer::TOP_COPPER, false),
    ] {
        with_text.board.texts = vec![harmless];
        let merged = merge(&with_text, &with_text, &[route_a()]);
        assert_eq!((merged.warnings, merged.conflicts), (vec![], vec![]));
    }
}

#[test]
fn pads_are_as_large_as_their_copper() {
    // PV-EDIT-4.1
    let pad = |shape| Pad {
        position: at(10.0, 5.0),
        size: Size::new(mm(1.0), mm(2.0)),
        shape,
        copper: Some(LayerSpan::THROUGH),
        net: Some(1),
        ..Pad::default()
    };
    let mut base = bare();
    // Its long side is 3.8 mm.
    base.board.pads = vec![pad(PadShape::Trapezoid {
        delta: Size::new(mm(1.8), 0),
    })];
    let land = base.board.pads[0].copper_on(Layer::TOP_COPPER).unwrap();
    let copper = base.board.pads[0].placed_polygons(&land, 0)[0]
        .outline
        .bbox();
    let (low, high) = (copper.min, copper.max);
    let corners = [
        low,
        high,
        Point::new(low.x, high.y),
        Point::new(high.x, low.y),
    ];
    let seen = corners.iter().filter(|&&corner| {
        let track = add("A", corner, corner + (corner - at(10.0, 5.0)));
        !merge(&base, &base, &[track]).conflicts.is_empty()
    });
    assert_eq!(seen.count(), 2, "the two on the long side");

    // One layer has a shape of its own.
    let bar = Polygon::simple(Contour::rect(at(-3.0, -0.2), at(3.0, 0.2)));
    let own = PadCopper {
        shape: PadShape::Custom {
            polygons: vec![bar],
        },
        size: Size::new(mm(0.5), mm(0.5)),
        offset: Point::ZERO,
    };
    base.board.pads = vec![Pad {
        layer_overrides: vec![(Layer::TOP_COPPER, own)],
        ..pad(PadShape::Circle)
    }];
    let short = add("A", at(12.5, 4.5), at(12.5, 5.5));
    assert_eq!(merge(&base, &base, &[short]).changes, []);
}

#[test]
fn a_moved_part_is_checked_with_all_its_copper() {
    // PV-EDIT-4.1
    let coil = |net| {
        let mut s = bare();
        s.board.components = vec![Component {
            designator: "L1".into(),
            position: at(5.0, 5.0),
            ..Component::default()
        }];
        s.ids.components = vec![Some("l1".into())];
        s.board.pads = vec![Pad {
            component: Some(0),
            position: at(4.0, 5.0),
            size: Size::new(mm(0.5), mm(0.5)),
            copper: Some(LayerSpan::THROUGH),
            net: Some(0),
            ..Pad::default()
        }];
        let shape = Shape::Rect {
            min: at(4.0, 4.5),
            max: at(6.0, 5.5),
            corner_radius: 0,
        };
        s.board.graphics = vec![Graphic {
            component: Some(0),
            ..drawing(shape, 0.0, true, net)
        }];
        s
    };
    for net in [Some(0), None] {
        let mut base = coil(net);
        track(&mut base, "b", Some(1), at(11.0, 1.0), at(11.0, 15.0));
        let plan = [shift("l1", at(10.0, 5.0), 0.0)];
        assert_eq!(merge(&base, &base, &plan).changes, [], "{net:?}");

        // A drawing without a net has that of the pad it lies on.
        let mut base = coil(net);
        track(&mut base, "a", Some(0), at(11.0, 1.0), at(11.0, 15.0));
        assert_eq!(merge(&base, &base, &plan).changes, plan, "{net:?}");
    }
}

#[test]
fn holes_of_areas_are_free() {
    // PV-EDIT-4.1, PV-EDIT-4.2
    let base = bare();
    let outline = Contour::rect(at(2.0, 2.0), at(18.0, 18.0));
    let holes = vec![Contour::rect(at(4.0, 4.0), at(16.0, 16.0))];
    let frame = Zone {
        layer: Layer::TOP_COPPER,
        net: Some(1),
        outline: outline.clone(),
        holes: holes.clone(),
        fill: vec![Polygon { outline, holes }],
        priority: 0,
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    };
    let keepout = Zone {
        net: None,
        fill: Vec::new(),
        keepout: Some(KeepOut::ALL),
        ..frame.clone()
    };
    for zone in [frame, keepout] {
        let mut now = base.clone();
        now.board.zones = vec![zone];
        let inside = [add("A", at(8.0, 10.0), at(12.0, 10.0))];
        assert_eq!(merge(&base, &now, &inside).changes, inside);
        let across = [add("A", at(8.0, 10.0), at(17.0, 10.0))];
        assert_eq!(merge(&base, &now, &across).changes, []);
    }
}

#[test]
fn a_known_violation_covers_no_other_one() {
    // PV-EDIT-4.3
    let mut base = bare();
    track(&mut base, "g1", Some(1), at(2.0, 5.35), at(4.0, 5.35));
    let plan = [add("A", at(2.0, 5.0), at(12.0, 5.0))];
    let merged = merge(&base, &base, &plan);
    assert_eq!((merged.changes.len(), merged.warnings.len()), (1, 1));
    let mut now = base.clone();
    track(&mut now, "g2", Some(1), at(8.0, 5.201), at(10.0, 5.201));
    assert_eq!(merge(&base, &now, &plan).changes, []);

    // The edge comes nearer than it was in the plan.
    let edge = |x| {
        let mut s = bare();
        s.board.outlines = vec![Contour::rect(at(0.0, 0.0), at(x, 20.0))];
        s
    };
    let plan = [add("A", at(18.6, 5.0), at(18.6, 8.0))];
    assert_eq!(merge(&edge(18.9), &edge(18.95), &plan).changes, plan);
    assert_eq!(merge(&edge(18.9), &edge(18.65), &plan).changes, []);
}

#[test]
fn a_part_that_leaves_its_copper_is_named() {
    // PV-EDIT-3.5
    let mut base = board();
    track(&mut base, "t", Some(0), at(5.0, 11.0), at(15.0, 11.0));
    let mut now = base.clone();
    now.board.tracks[0].width = mm(0.3);
    let plan = [
        shift("r1", at(5.0, 5.0), 0.0),
        Change::RemoveTrack { id: "t".into() },
        add("A", at(5.0, 6.0), at(15.0, 11.0)),
    ];
    let merged = merge(&base, &now, &plan);
    assert_eq!(merged.changes, plan[..1]);
    let detached = Detached {
        component: "R1".into(),
        component_id: "r1".into(),
        net: "A".into(),
    };
    assert_eq!(merged.detached, [detached]);
}

#[test]
fn parts_that_share_a_designator_are_told_apart() {
    // PV-EDIT-5.6
    let mut base = board();
    for part in &mut base.board.components {
        part.designator = "REF**".into();
    }
    let plan = vec![
        shift("r1", at(5.0, 5.0), 0.0),
        shift("r2", at(15.0, 5.0), 0.0),
        add("A", at(5.0, 6.0), at(15.0, 6.0)),
    ];
    // Someone moved both meanwhile, and the planner has a new place for one of them.
    let now = base
        .with(&[
            shift("r1", at(4.0, 14.0), 0.0),
            shift("r2", at(16.0, 14.0), 0.0),
        ])
        .unwrap();
    let mut target = Memory::new(now);
    let mut asked = 0;
    let report = run(&mut target, &base, plan, &Options::default(), |_, _| {
        asked += 1;
        if asked == 1 {
            vec![shift("r1", at(5.0, 5.0), 0.0)]
        } else {
            vec![]
        }
    });
    let report = report.unwrap();
    assert_eq!(report.applied, [shift("r1", at(5.0, 5.0), 0.0)]);
    let left: Vec<_> = report.conflicts.iter().collect();
    let part = left.iter().find(|c| c.component.is_some()).unwrap();
    assert_eq!(part.component_id.as_deref(), Some("r2"));
    assert_eq!(report.detached[0].component_id, "r1");

    // Copper that needs one of them says which.
    let mut locked = base.clone();
    locked.ids.components[1] = None;
    let plan = [
        shift("r2", at(15.0, 5.0), 0.0),
        add("A", at(5.0, 11.0), at(15.0, 6.0)),
    ];
    let merged = merge(&base, &locked, &plan);
    let needed = Reason::NeedsPart {
        component: "REF**".into(),
        component_id: "r2".into(),
    };
    assert_eq!(merged.conflicts[0].reason, needed);
}

/// A target that can do less than the board, and whose user works on while its check runs.
struct Tool {
    board: Memory,
    /// What happens during the check after a burst.
    meanwhile: Option<fn(&mut Snapshot)>,
    checks: bool,
    wrote: bool,
    keeps_written: bool,
    reads: usize,
}

impl Tool {
    fn new(now: Snapshot) -> Self {
        Self {
            board: Memory::new(now),
            meanwhile: None,
            checks: true,
            wrote: false,
            keeps_written: false,
            reads: 0,
        }
    }
}

impl Target for Tool {
    type Error = String;

    fn access(&self) -> Access {
        Access::default()
    }

    fn read(&mut self) -> Result<Snapshot, String> {
        self.reads += 1;
        self.board.read()
    }

    fn unsupported(&mut self, _: &Snapshot, changes: &[Change]) -> Vec<(usize, String)> {
        let turned = |change: &Change| matches!(change, Change::MoveComponent { rotation, .. } if rotation % 90.0 != 0.0);
        let places = changes.iter().enumerate().filter(|(_, c)| turned(c));
        let why = "it only makes quarter turns";
        places.map(|(i, _)| (i, why.to_owned())).collect()
    }

    fn apply(
        &mut self,
        title: &str,
        expected: &Snapshot,
        changes: &[Change],
    ) -> Result<Applied, ApplyError<String>> {
        assert_eq!(self.unsupported(expected, changes), []);
        self.wrote = true;
        self.board.apply(title, expected, changes)
    }

    fn written(&mut self) -> Option<Snapshot> {
        self.keeps_written.then(|| self.board.now.clone())
    }

    fn errors(&mut self) -> Result<Option<Vec<String>>, String> {
        if !self.wrote {
            return Ok(self.checks.then(Vec::new));
        }
        if let Some(meanwhile) = self.meanwhile.take() {
            meanwhile(&mut self.board.now);
        }
        Ok(self.checks.then(Vec::new))
    }
}

#[test]
fn what_a_target_cannot_make_is_left_out_alone() {
    // PV-EDIT-5.7, PV-EDIT-5.9
    let base = board();
    let plan = vec![
        shift("r1", at(5.0, 5.0), 45.0),
        // Planned for the new place of R1.
        add("A", at(5.7, 5.7), at(15.0, 11.0)),
        shift("r2", at(15.0, 12.0), 90.0),
    ];
    let options = Options::default();
    let mut target = Tool::new(base.clone());
    let shown = preview(&mut target, &base, plan.clone(), &options, |_, _| vec![]).unwrap();
    assert_eq!(target.board.now, base);
    let done = run(&mut target, &base, plan, &options, |_, _| vec![]).unwrap();
    for report in [&shown, &done] {
        assert_eq!(report.applied, [shift("r2", at(15.0, 12.0), 90.0)]);
        let part = &report.conflicts[1];
        assert_eq!(part.component.as_deref(), Some("R1"));
        assert!(matches!(part.reason, Reason::Unsupported { .. }));
        assert_eq!(part.reason.to_string(), "it only makes quarter turns");
        let net = &report.conflicts[0].reason;
        assert_eq!(
            net.to_string(),
            "it was planned for the new place of R1, which was left out"
        );
    }
    assert_eq!(done.board.unwrap(), target.board.now);
}

#[test]
fn a_preview_says_what_the_run_does() {
    // PV-EDIT-5.9
    let base = board();
    let mut now = base.clone();
    track(&mut now, "x", None, at(10.0, 10.0), at(10.0, 14.0));
    let options = Options {
        bonded: vec![vec!["A".into(), "B".into()]],
        ..Options::default()
    };
    let plan = vec![route_a(), route_b()];
    let mut target = Tool::new(now);
    let again = |_: &Snapshot, bad: &[Conflict]| {
        // B alone is asked for again: it fits when A is not in the plan.
        let b = bad.iter().any(|c| c.net.as_deref() == Some("B"));
        if b { vec![route_b()] } else { vec![] }
    };
    let shown = preview(&mut target, &base, plan.clone(), &options, again).unwrap();
    assert_eq!(shown.added, Vec::<String>::new());
    let done = run(&mut target, &base, plan, &options, again).unwrap();
    assert_eq!(shown.applied, [route_b()]);
    assert_eq!(shown.applied, done.applied);
    assert_eq!(shown.conflicts, done.conflicts);
    assert_eq!(shown.left_out, done.left_out);
    assert_eq!(shown.changed_meanwhile, [Area::Tracks]);
}

#[test]
fn rounding_a_moved_jumper_keeps_its_connections() {
    // PV-EDIT-5.8
    let mut base = board();
    base.board.jumpers.push(ecad_model::board::Jumper {
        pads: vec![0, 2],
        drawn: true,
    });
    let plan = vec![shift("r1", at(5.001, 10.0), 0.0)];
    let mut tool = Tool::new(base.clone());
    tool.meanwhile = Some(|s| {
        s.board.components[0].position.x += 3;
        s.board.pads[0].position.x += 3;
    });
    let options = Options::default();
    let report = run(&mut tool, &base, plan.clone(), &options, |_, _| vec![]).unwrap();
    assert_eq!(report.applied, plan);
    assert_eq!(report.changed_after, []);

    let mut tool = Tool::new(base.clone());
    tool.meanwhile = Some(|s| s.board.jumpers[0].pads[0] = 1);
    let report = run(&mut tool, &base, plan, &options, |_, _| vec![]).unwrap();
    assert_eq!(report.changed_after, [Area::Board]);
}

/// Makes the outline of a board from its drawings on the edge, as a tool does that has no other outline.
fn draw_outline(s: &mut Snapshot) {
    use ecad_model::outline::{DEFAULT_TOLERANCE, assemble};
    let edges = s.board.graphics.iter();
    let edges = edges.filter(|g| g.layer == Layer::BoardOutline);
    let shapes: Vec<Shape> = edges.map(|g| g.shape.clone()).collect();
    let found = assemble(&shapes, DEFAULT_TOLERANCE);
    (s.board.outlines, s.board.cutouts) = (found.outlines, found.cutouts);
}

/// Moves the last drawing on the edge to the side, and puts the box around all of them for an outline that does not close.
fn move_last_side(s: &mut Snapshot, by: i64) {
    let Some(Graphic {
        shape: Shape::Line { start, end },
        ..
    }) = s.board.graphics.last_mut()
    else {
        panic!("a side");
    };
    (start.x, end.x) = (start.x + by, end.x + by);
    let mut around = BBox::EMPTY;
    for g in &s.board.graphics {
        around.union(&g.shape.bbox());
    }
    s.board.outlines = vec![Contour::rect(around.min, around.max)];
}

/// PV-EDIT-5.8: the slot of a part moves with it, which nobody else did. Another change of the edge is still named.
#[test]
fn a_part_takes_its_edge_along_and_another_edge_is_a_change() {
    fn rotated(s: &mut Snapshot) {
        s.board.graphics[..4].rotate_left(1);
        draw_outline(s);
    }

    fn reordered(s: &mut Snapshot) {
        s.board.graphics.swap(4, 5);
        draw_outline(s);
        s.board.plated_edges[0].contour = EdgeContour::Cutout(0);
    }

    let edge = |shape, component| Graphic {
        component,
        ..Graphic::new(Layer::BoardOutline, shape, Stroke::default())
    };
    let mut base = board();
    let corners = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)].map(|(x, y)| at(x, y));
    let sides = (0..4).map(|i| line(corners[i], corners[(i + 1) % 4]));
    base.board.graphics = sides.map(|side| edge(side, None)).collect();
    let slot = Shape::Circle {
        center: at(3.0, 10.0),
        radius: mm(0.5),
    };
    base.board.graphics.push(edge(slot, Some(0)));
    let drawing = base.board.graphics.len() - 1;
    draw_outline(&mut base);
    assert_eq!(
        (base.board.outlines.len(), base.board.cutouts.len()),
        (1, 1)
    );

    let plan = vec![shift("r1", at(6.0, 10.0), 90.0)];
    let after = |base: &Snapshot, meanwhile: fn(&mut Snapshot)| {
        let mut tool = Tool::new(base.clone());
        tool.meanwhile = Some(meanwhile);
        let options = Options::default();
        let report = run(&mut tool, base, plan.clone(), &options, |_, _| vec![]).unwrap();
        assert_eq!(report.applied, plan);
        let now = report.board.unwrap();
        (
            report.changed_after,
            now.board.cutouts != base.board.cutouts,
        )
    };
    let moved = |s: &mut Snapshot| {
        // The tool rounds what it is given.
        let Some(Graphic {
            shape: Shape::Circle { center, .. },
            ..
        }) = s.board.graphics.last_mut()
        else {
            panic!("the slot");
        };
        center.x += 3;
        draw_outline(s);
    };
    assert_eq!(after(&base, moved), (vec![], true));

    // Someone else makes the board longer, or the slot of the part wider, or takes it away.
    let longer = |s: &mut Snapshot| {
        for g in &mut s.board.graphics[..4] {
            g.shape = match g.shape {
                Shape::Line { start, end } => {
                    let far = |p: Point| Point::new(p.x, p.y.min(mm(19.0)));
                    line(far(start), far(end))
                }
                _ => panic!("a side"),
            };
        }
        draw_outline(s);
    };
    assert_eq!(after(&base, longer).0, [Area::Board, Area::Graphics]);
    let wider = |s: &mut Snapshot| {
        if let Some(Graphic {
            shape: Shape::Circle { radius, .. },
            ..
        }) = s.board.graphics.last_mut()
        {
            *radius += mm(0.1);
        }
        draw_outline(s);
    };
    assert_eq!(after(&base, wider).0, [Area::Board]);
    let gone = |s: &mut Snapshot| {
        s.board.graphics.pop();
        draw_outline(s);
    };
    assert_eq!(after(&base, gone).0, [Area::Board]);
    // The thickness is no part of the outline.
    let thicker = |s: &mut Snapshot| {
        draw_outline(s);
        s.board.thickness += 1;
    };
    assert_eq!(after(&base, thicker).0, [Area::Board]);

    // A side that went along with its part before left a gap, and the tool closes that with a box.
    let mut open = base.clone();
    open.board.graphics.truncate(4);
    open.board.graphics[3].component = Some(0);
    move_last_side(&mut open, mm(-1.0));
    let (report, now) = after(&open, |s| move_last_side(s, 3));
    assert_eq!((report, now), (vec![], false));
    let other_side = |s: &mut Snapshot| {
        s.board.graphics.swap(0, 3);
        move_last_side(s, mm(-1.0));
        s.board.graphics.swap(0, 3);
        move_last_side(s, 0);
    };
    assert!(after(&open, other_side).0.contains(&Area::Board));

    // A part without an edge, and an outline that the source has as an item of its own.
    let cut = |s: &mut Snapshot| s.board.cutouts.clear();
    // The slot's drawing is still there. Losing the cut-out itself is a separate edit.
    assert_eq!(after(&base, cut).0, [Area::Board]);
    let mut plain = base.clone();
    plain.board.graphics[drawing].component = None;
    assert_eq!(after(&plain, cut).0, [Area::Board]);
    let mut own = base.clone();
    own.board.outlines = vec![Contour::rect(at(-1.0, 0.0), at(20.0, 20.0))];
    assert_eq!(after(&own, cut).0, [Area::Board]);

    // Moving the slot leaves the outer edge and its plating in place.
    base.board.plated_edges.push(PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: Some([at(1.0, 0.0), at(3.0, 0.0)]),
        net: None,
        span: LayerSpan::THROUGH,
        thickness: None,
    });
    assert_eq!(after(&base, moved), (vec![], true));
    let replated = |s: &mut Snapshot| {
        draw_outline(s);
        s.board.plated_edges[0].part = Some([at(1.0, 0.0), at(4.0, 0.0)]);
    };
    assert_eq!(after(&base, replated).0, [Area::Board]);

    // A different starting side still describes the same plated outline.
    assert_eq!(after(&base, rotated), (vec![], true));
    assert_eq!(
        after(&base, |s| {
            rotated(s);
            s.board.plated_edges[0].part = Some([at(1.0, 0.0), at(4.0, 0.0)]);
        })
        .0,
        [Area::Board]
    );

    // The stationary slot changes index when the tool writes it before the moving one.
    let fixed = Shape::Circle {
        center: at(12.0, 10.0),
        radius: mm(1.0),
    };
    base.board.graphics.push(edge(fixed, None));
    draw_outline(&mut base);
    base.board.plated_edges[0].contour = EdgeContour::Cutout(1);
    base.board.plated_edges[0].part = Some([at(11.0, 10.0), at(13.0, 10.0)]);
    assert_eq!(after(&base, reordered), (vec![], true));
    let replated = |s: &mut Snapshot| {
        reordered(s);
        s.board.plated_edges[0].part = Some([at(11.0, 10.0), at(12.0, 11.0)]);
    };
    assert_eq!(after(&base, replated).0, [Area::Board]);
}

#[test]
fn what_the_user_does_during_the_check_is_named() {
    // PV-EDIT-5.8
    let base = board();
    let plan = vec![route_a(), shift("r1", at(5.001, 10.0), 0.0)];
    let options = Options::default();
    let mut quiet = Tool::new(base.clone());
    // The tool rounds what it is given.
    quiet.meanwhile = Some(|s| {
        s.board.components[0].position.x += 3;
        s.board.pads[0].position.x += 3;
        s.board.tracks[0].width += 2;
    });
    let report = run(&mut quiet, &base, plan.clone(), &options, |_, _| vec![]).unwrap();
    assert_eq!(report.changed_after, []);

    let mut busy = Tool::new(base.clone());
    busy.meanwhile = Some(|s| {
        *s = s.with(&[shift("r2", at(16.0, 10.0), 0.0)]).unwrap();
    });
    let report = run(&mut busy, &base, plan.clone(), &options, |_, _| vec![]).unwrap();
    assert_eq!(report.changed_after, [Area::Components, Area::Pads]);
    // PV-EDIT-5.10: what the burst itself made.
    let written = report.written.unwrap();
    assert_eq!(written.content(), base.with(&plan).unwrap().content());
    assert_eq!(report.board.unwrap(), busy.board.now);

    // The burst's own copper and part.
    let mut busy = Tool::new(base.clone());
    busy.meanwhile = Some(|s| {
        s.board.tracks.clear();
        s.ids.tracks.clear();
        *s = s.with(&[shift("r1", at(4.0, 10.0), 0.0)]).unwrap();
    });
    let report = run(&mut busy, &base, plan, &options, |_, _| vec![]).unwrap();
    assert_eq!(
        report.changed_after,
        [Area::Components, Area::Pads, Area::Tracks]
    );
}

#[test]
fn a_net_that_goes_with_its_last_track_is_no_change_of_someone_else() {
    // PV-EDIT-5.8
    let mut base = board();
    let net = |name: &str| Net::new(name);
    base.board.nets.extend([net("SPARE"), net("LATER")]);
    let (spare, later) = (Some(2), Some(3));
    track(&mut base, "t1", spare, at(5.0, 2.0), at(8.0, 2.0));
    track(&mut base, "t2", later, at(5.0, 3.0), at(8.0, 3.0));
    let plan = vec![Change::RemoveTrack { id: "t1".into() }];
    let options = Options::default();
    let mut tool = Tool::new(base.clone());
    tool.meanwhile = Some(|s| {
        s.board.nets.remove(2);
        s.board.tracks[0].net = Some(2);
    });
    let report = run(&mut tool, &base, plan.clone(), &options, |_, _| vec![]).unwrap();
    assert_eq!(report.applied, plan);
    assert_eq!(report.board.unwrap().board.nets.len(), 3);
    assert_eq!(report.changed_after, []);
}

#[test]
fn a_target_that_knows_what_it_wrote_is_read_once() {
    // PV-EDIT-6.3
    let base = board();
    let mut target = Tool::new(base.clone());
    (target.checks, target.keeps_written) = (false, true);
    let report = run_route_a(&mut target, &base);
    assert_eq!(target.reads, 1);
    assert_eq!(report.board.unwrap(), target.board.now);

    // After a check of its own the board can be another one.
    let mut target = Tool::new(base.clone());
    target.keeps_written = true;
    run_route_a(&mut target, &base);
    assert_eq!(target.reads, 2);
}

#[test]
fn what_is_not_planned_again_stays_a_conflict() {
    // PV-EDIT-5.1, PV-EDIT-5.2
    let base = board();
    let mut now = base.clone();
    track(&mut now, "x", None, at(10.0, 2.0), at(10.0, 14.0));
    let mut target = Memory::new(now);
    let around = detour_a();
    let mut asked = Vec::new();
    let plan = vec![route_a(), route_b()];
    let report = run(&mut target, &base, plan, &Options::default(), |_, bad| {
        asked.push(bad.len());
        let a = bad.iter().any(|c| c.net.as_deref() == Some("A"));
        if a { around.to_vec() } else { Vec::new() }
    });
    let report = report.unwrap();
    assert_eq!(asked, [2, 1]);
    assert_eq!(report.applied, around);
    assert_eq!(report.conflicts[0].net.as_deref(), Some("B"));
    assert_eq!(report.conflicts[0].changes, [0]);
    assert_eq!(report.left_out, [route_b()]);
}

#[test]
fn bonded_nets_go_together() {
    // PV-EDIT-3.6
    let base = board();
    let mut now = base.clone();
    track(&mut now, "x", None, at(10.0, 10.0), at(10.0, 14.0));
    let mut target = Memory::new(now);
    let options = Options {
        bonded: vec![vec!["A".into(), "B".into()]],
        ..Options::default()
    };
    let plan = vec![route_a(), route_b()];
    let report = run(&mut target, &base, plan, &options, |_, _| vec![]).unwrap();
    assert_eq!((report.applied.len(), report.conflicts.len()), (0, 2));
    let needs = Reason::NeedsNet { net: "A".into() };
    assert_eq!(report.conflicts[1].reason, needs);
}

#[test]
fn the_same_change_again_does_not_fit_either() {
    // PV-EDIT-5.1
    let base = board();
    let mut now = base.clone();
    track(&mut now, "x", Some(1), at(8.0, 11.201), at(12.0, 11.201));
    let mut target = Memory::new(now);
    let options = Options::default();
    let report = run(&mut target, &base, vec![route_a()], &options, |_, _| {
        vec![route_a()]
    });
    let report = report.unwrap();
    assert_eq!((report.applied, report.rounds), (vec![], 3));
    assert_eq!(report.conflicts.len(), 1);
}

#[test]
fn errors_of_someone_else_do_not_count() {
    // PV-EDIT-5.3
    let base = board();
    let mut target = Memory {
        now: base.clone(),
        edits: vec![|s| track(s, "x", None, at(1.0, 1.0), at(2.0, 1.0))],
        errors: |s| {
            let theirs = s.board.tracks.iter().any(|t| t.net.is_none());
            theirs.then(|| "theirs".to_owned()).into_iter().collect()
        },
    };
    let report = run_route_a(&mut target, &base);
    assert!(!report.taken_back);
    assert_eq!(
        (report.applied, report.new_errors),
        (vec![route_a()], vec![])
    );
}

#[test]
fn what_was_removed_comes_back_as_it_was() {
    // PV-EDIT-1.7, PV-EDIT-5.3
    let open = Via {
        mask: [ViaMask::Open { diameter: mm(0.7) }; 2],
        ..free_via(Some(0))
    };
    let filled = Via {
        protection: ViaProtection {
            filled: true,
            ..ViaProtection::default()
        },
        layer_diameters: vec![(Layer::BOTTOM_COPPER, mm(0.8))],
        ..free_via(Some(0))
    };
    let plain = copper(&bare().board, &[], &[free_via(Some(0))]);
    // A target can have other defaults, so a plain via says that it is one.
    assert!(
        matches!(&plain[..], [Change::AddVia { finish: Some(f), .. }] if *f == ViaFinish::default())
    );
    for via in [open, filled, free_via(Some(0))] {
        let mut base = bare();
        base.board.vias = vec![via];
        base.ids.vias = vec![Some("v".into())];
        let mut target = Memory {
            errors: |s| {
                let gone = s.board.vias.is_empty();
                gone.then(|| "open".to_owned()).into_iter().collect()
            },
            ..Memory::new(base.clone())
        };
        let plan = vec![Change::RemoveVia { id: "v".into() }; 2];
        let report = run(&mut target, &base, plan, &Options::default(), |_, _| vec![]).unwrap();
        assert!(report.taken_back);
        assert_eq!(target.now.board.vias, base.board.vias);
        assert_eq!(report.diagnostics, []);
    }

    // What is removed twice comes back once.
    let mut base = bare();
    track(&mut base, "t", Some(0), at(2.0, 3.0), at(4.0, 3.0));
    let plan = vec![Change::RemoveTrack { id: "t".into() }; 2];
    assert_eq!(base.inverse(&plan, &[]).unwrap().len(), 1);
}

#[test]
fn a_large_burst_takes_seconds() {
    // PV-EDIT-4.5: this took minutes when everything was compared with everything.
    let count = 5000;
    let mut base = bare();
    base.board.outlines = vec![Contour::rect(at(-10.0, -10.0), at(500.0, 500.0))];
    base.board.nets.clear();
    for i in 0..count {
        let place = at((i % 70) as f64 * 5.0, (i / 70) as f64 * 5.0);
        base.board.components.push(Component {
            designator: format!("R{i}"),
            position: place,
            ..Component::default()
        });
        base.ids.components.push(Some(format!("r{i}")));
        for k in 0..4 {
            base.board.nets.push(Net::new(format!("N{i}_{k}")));
            base.board.pads.push(Pad {
                component: Some(i),
                position: place + at(f64::from(k) * 0.8, 0.0),
                size: Size::new(mm(0.4), mm(0.4)),
                copper: Some(LayerSpan::THROUGH),
                net: Some(base.board.nets.len() - 1),
                ..Pad::default()
            });
        }
    }
    let plan: Vec<_> = base
        .board
        .components
        .iter()
        .zip(&base.ids.components)
        .map(|(c, id)| shift(id.as_deref().unwrap(), c.position + at(0.1, 0.1), 0.0))
        .collect();
    let start = std::time::Instant::now();
    assert_eq!(merge(&base, &base, &plan).changes.len(), count);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

#[cfg(feature = "serde")]
#[test]
fn a_snapshot_kept_as_json_is_the_same_board() {
    // PV-EDIT-2.3
    let mut base = board();
    let mut angle = 0.123_456_7_f64;
    for _ in 0..500 {
        angle = (angle * 1.734_567_891_2 + 13.77) % 360.0;
        base.board.components.push(Component {
            rotation: angle,
            ..Component::default()
        });
    }
    let text = serde_json::to_string(&base).unwrap();
    let again: Snapshot = serde_json::from_str(&text).unwrap();
    assert_eq!(base.content(), again.content());
}

#[cfg(feature = "serde")]
#[test]
fn changes_are_json() {
    // PV-EDIT-1.6
    let plan = vec![
        route_a(),
        Change::MoveComponent {
            id: "r1".into(),
            position: at(1.0, 2.0),
            rotation: 90.0,
        },
    ];
    let text = serde_json::to_string(&plan).unwrap();
    assert!(text.contains(r#""do":"move_component""#), "{text}");
    assert_eq!(serde_json::from_str::<Vec<Change>>(&text).unwrap(), plan);
}

#[test]
fn a_group_turns_about_its_middle_and_can_move_again() {
    // PV-EDIT-1.10
    let s = board();
    let mut plan = Plan::new(&s);
    // R1 at (5, 10) and R2 at (15, 10): a quarter turn about (10, 10), then a millimetre to the right.
    plan.move_parts(&["R1", "R2", "R1"], at(1.0, 0.0), 90.0, None)
        .unwrap();
    plan.place("R2", None, Some(-90.0)).unwrap();
    plan.move_parts(&["R2"], at(0.0, 1.0), 0.0, None).unwrap();
    let planned = plan.finish().unwrap();
    assert_eq!(
        planned.changes,
        [
            shift("r1", at(11.0, 5.0), 90.0),
            shift("r2", at(11.0, 16.0), 270.0),
        ]
    );

    let mut plan = Plan::new(&s);
    let none: [&str; 0] = [];
    let nobody = plan.move_parts(&none, Point::ZERO, 0.0, None);
    assert_eq!(nobody, Err(PlanError::NoParts));
    assert_eq!(plan.finish(), Err(PlanError::Nothing));
}

#[test]
fn locked_copper_of_an_unrouted_net_stays_and_is_counted() {
    // PV-EDIT-1.10
    let mut s = board();
    track(&mut s, "free", Some(0), at(5.0, 11.0), at(8.0, 11.0));
    track(&mut s, "locked", Some(0), at(8.0, 11.0), at(9.0, 11.0));
    track(&mut s, "b", Some(1), at(5.0, 9.0), at(8.0, 9.0));
    s.ids.tracks[1] = None;
    s.board.vias = vec![free_via(Some(0))];
    s.ids.vias = vec![Some("via".into())];
    let mut plan = Plan::new(&s);
    plan.unroute("A").unwrap();
    plan.remove("b").unwrap();
    plan.remove("free").unwrap();
    let planned = plan.finish().unwrap();
    let track = |id: &str| Change::RemoveTrack { id: id.into() };
    let via = Change::RemoveVia { id: "via".into() };
    assert_eq!(planned.changes, [track("free"), track("b"), via]);
    assert_eq!(planned.fixed, 1);

    let mut plan = Plan::new(&s);
    let error = plan.unroute("GND").unwrap_err();
    assert_eq!(error.to_string(), "the board has no net GND");
    let error = plan.remove("x").unwrap_err();
    assert_eq!(error.to_string(), "nothing on the board has the id x");
}

#[test]
fn new_copper_takes_its_sizes_from_the_rule_of_the_net() {
    // PV-EDIT-1.10
    let mut s = board();
    s.board.nets[0].class = Some("Power".into());
    let rule = NetRule {
        track_width: mm(0.5),
        via_diameter: mm(1.0),
        via_drill: mm(0.6),
        ..NetRule::default()
    };
    s.rules.classes.insert("Power".into(), rule);
    let top = Layer::TOP_COPPER;
    let corner = [at(1.0, 1.0), at(2.0, 1.0), at(2.0, 1.0), at(2.0, 3.0)];
    let mut plan = Plan::new(&s);
    plan.track(Some("A"), top, &corner, None).unwrap();
    let ends = [at(1.0, 0.0), at(0.0, 1.0), at(-1.0, 0.0)];
    plan.arc(Some("B"), top, ends, Some(mm(0.3))).unwrap();
    let upside_down = LayerSpan {
        from: Layer::BOTTOM_COPPER,
        to: top,
    };
    plan.via(Some("A"), at(4.0, 4.0), None, None, upside_down)
        .unwrap();
    let changes = plan.finish().unwrap().changes;
    let after = s.with(&changes).unwrap().board;
    let widths: Vec<_> = after.tracks.iter().map(|t| t.width).collect();
    assert_eq!(widths, [mm(0.5), mm(0.5), mm(0.3)]);
    assert!(
        matches!(after.tracks[2].shape, Shape::Arc { sweep, .. } if (sweep - 180.0).abs() < 1e-6)
    );
    let via = &after.vias[0];
    assert_eq!((via.diameter, via.drill), (mm(1.0), mm(0.6)));
    assert_eq!(via.span, LayerSpan::THROUGH);

    let mut plan = Plan::new(&s);
    for points in [
        [at(0.0, 0.0), at(1.0, 0.0), at(2.0, 0.0)],
        [at(0.0, 0.0), at(1.0, 0.0), at(0.0, 0.0)],
        // A radius of 50 m.
        [at(0.0, 0.0), at(10.0, 0.001), at(20.0, 0.0)],
    ] {
        let error = plan.arc(None, top, points, None);
        assert_eq!(error, Err(PlanError::StraightArc));
    }
    let point = plan.track(None, top, &corner[..1], None);
    assert_eq!(point, Err(PlanError::ShortTrack));
}

#[test]
fn a_shared_designator_needs_an_id() {
    // PV-EDIT-1.9
    let mut s = board();
    assert_eq!(s.part("R2"), Ok(1));
    assert_eq!(s.part("r2"), Ok(1));
    for part in &mut s.board.components {
        part.designator = "REF**".into();
    }
    let ids = vec!["r1".to_owned(), "r2".to_owned()];
    let name = "REF**".to_owned();
    assert_eq!(s.part("REF**"), Err(PlanError::SeveralParts { name, ids }));
    assert_eq!(s.part("r2"), Ok(1));
    assert!(matches!(s.part(""), Err(PlanError::UnknownPart { .. })));
    s.ids.components[0] = None;
    s.board.components[0].designator = "R1".into();
    let fixed = Plan::new(&s).place("R1", Some(Point::ZERO), None);
    assert_eq!(fixed.unwrap_err().to_string(), "R1 is fixed on the board");
}

#[test]
fn a_check_says_what_making_the_changes_would() {
    // PV-EDIT-1.8
    let s = board();
    let good = [route_a(), shift("r1", at(1.0, 1.0), 0.0)];
    let bad = [
        add("GND", at(0.0, 0.0), at(1.0, 0.0)),
        shift("nobody", at(1.0, 1.0), 0.0),
        shift("r1", at(1.0, 1.0), f64::NAN),
        Change::RemoveVia { id: "x".into() },
    ];
    assert_eq!(s.check(&good), Ok(()));
    for change in bad {
        let list = [good[0].clone(), change];
        let error = s.with(&list).unwrap_err();
        assert_eq!(s.check(&list), Err(error));
    }
}

#[test]
fn the_two_nets_of_a_pair_may_come_as_near_as_their_gap() {
    // PV-EDIT-4.9
    let mut s = board();
    s.rules.default.pair = Some(PairRule {
        width: mm(0.2),
        gap: mm(0.12),
    });
    let mut plan = Plan::new(&s);
    let top = Layer::TOP_COPPER;
    for (net, y) in [("A", 15.0), ("B", 15.32)] {
        plan.track(Some(net), top, &[at(2.0, y), at(8.0, y)], Some(mm(0.2)))
            .unwrap();
    }
    let changes = plan.finish().unwrap().changes;
    assert_ne!(merge(&s, &s, &changes).warnings, []);
    s.board.diff_pairs = vec![DiffPair {
        name: "D".into(),
        positive: 0,
        negative: 1,
        classes: Vec::new(),
        source: ValueSource::Inferred,
    }];
    assert_eq!(merge(&s, &s, &changes).warnings, []);
    s.rules.default.pair = Some(PairRule {
        width: mm(0.2),
        gap: mm(0.15),
    });
    assert_ne!(merge(&s, &s, &changes).warnings, []);
}

#[test]
fn a_violation_says_where_and_what_is_in_the_way() {
    // PV-EDIT-4.7 and 4.8
    let mut s = board();
    track(&mut s, "gone", None, at(1.0, 1.0), at(2.0, 1.0));
    track(&mut s, "x", None, at(10.0, 10.0), at(10.0, 14.0));
    let remove = Change::RemoveTrack { id: "gone".into() };
    let found = s.violations(&[remove, route_a()]).unwrap();
    let [cross] = &found[..] else {
        panic!("{found:?}");
    };
    // Its place is the one before the removal.
    let owner = Owner::Track(1);
    let id = Some("x".into());
    assert_eq!(cross.other, Obstacle::Item { owner, id });
    assert_eq!(cross.other.describe(&s.board), "track");
    assert_eq!((cross.change, cross.at), (1, at(10.0, 11.0)));

    // Next to pad 2 of R1, whose edge is at y = 9.5.
    let close = add("A", at(2.0, 9.65), at(5.0, 9.65));
    let found = s.violations(&[close]).unwrap();
    assert_eq!(found[0].other.describe(&s.board), "pad R1.2");
    assert_eq!(found[0].kind, ViolationKind::Clearance);
    assert_eq!(found[0].at.y, mm(9.65));
    assert!(found[0].at.x >= mm(4.5), "{:?}", found[0].at);

    // Two new tracks, the board edge and the outside.
    let new = [
        add("A", at(2.0, 3.0), at(4.0, 3.0)),
        add("B", at(3.0, 2.0), at(3.0, 4.0)),
        add("A", at(5.0, 0.15), at(8.0, 2.0)),
        add("B", at(30.0, 5.0), at(31.0, 5.0)),
    ];
    let found = s.violations(&new).unwrap();
    let others: Vec<_> = found.iter().map(|v| (v.change, v.other.clone())).collect();
    let contour = EdgeContour::Outline(0);
    assert!(others.contains(&(0, Obstacle::NewTrack)), "{others:?}");
    assert!(others.contains(&(2, Obstacle::Edge { contour })));
    assert!(others.contains(&(3, Obstacle::Outside)));
    let edge = found.iter().find(|v| v.change == 2).unwrap();
    assert_eq!(edge.at, at(5.0, 0.15));

    let unknown = Change::RemoveTrack { id: "no".into() };
    let error = ChangeError::UnknownItem { id: "no".into() };
    assert_eq!(s.violations(&[unknown]), Err(error));

    let json = serde_json::to_string(&cross.other).unwrap();
    assert_eq!(json, r#"{"kind":"item","owner":"track-1","id":"x"}"#);
}

#[test]
fn a_hole_tells_copper_from_another_hole() {
    // PV-EDIT-4.2 and 4.8
    let mut s = bare();
    s.rules.hole_to_hole = mm(0.5);
    s.board.vias = vec![Via {
        diameter: mm(0.4),
        ..free_via(Some(0))
    }];
    s.ids.vias = vec![Some("v".into())];
    let small = Change::AddVia {
        position: at(5.7, 5.0),
        diameter: mm(0.4),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: Some("A".into()),
        finish: None,
    };
    let found = s.violations(&[small]).unwrap();
    assert_eq!(found[0].kind, ViolationKind::HoleToHole);
    let owner = Owner::Via(0);
    let id = Some("v".into());
    assert_eq!(found[0].other, Obstacle::Item { owner, id });

    // The land on the other layer is far smaller than the hole there.
    s.board.vias[0].diameter = mm(0.1);
    s.board.vias[0].drill = mm(1.0);
    let found = s.violations(&[add("B", at(2.0, 5.45), at(8.0, 5.45))]);
    let found = found.unwrap();
    assert_eq!(found[0].kind, ViolationKind::HoleToCopper);
    assert_eq!(found[0].kind.to_string(), "too close to a hole");
    assert_eq!(found[0].at, at(5.0, 5.45));
}

#[test]
fn a_conflict_has_all_its_violations() {
    // PV-EDIT-4.7
    let base = board();
    let mut now = base.clone();
    track(&mut now, "x", None, at(8.0, 10.0), at(8.0, 14.0));
    track(&mut now, "y", None, at(12.0, 10.0), at(12.0, 14.0));
    track(&mut now, "z", None, at(10.0, 8.0), at(10.0, 9.5));
    let mut target = Tool::new(now);
    let plan = vec![
        route_b(),
        add("A", at(5.0, 11.0), at(9.0, 11.0)),
        add("A", at(9.0, 11.0), at(15.0, 11.0)),
    ];
    let options = Options::default();
    let report = run(&mut target, &base, plan, &options, |_, _| vec![]).unwrap();
    let [a, b] = &report.conflicts[..] else {
        panic!("{:?}", report.conflicts);
    };
    let changes = |conflict: &Conflict| match &conflict.reason {
        Reason::Blocked { violations } => violations.iter().map(|v| v.change).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    // By their places in `left_out`.
    assert_eq!((changes(a), &a.changes), (vec![0, 1], &vec![0, 1]));
    assert_eq!((changes(b), &b.changes), (vec![2], &vec![2]));
    assert_eq!(report.left_out[2], route_b());
}

#[test]
fn the_check_of_the_tool_can_be_left_out() {
    // PV-EDIT-5.3 and 5.10
    let base = board();
    let mut target = Memory {
        errors: |s| vec!["new".to_owned(); s.board.tracks.len()],
        ..Memory::new(base.clone())
    };
    let mut options = Options {
        tool_check: ToolCheck::Report,
        ..Options::default()
    };
    let plan = vec![route_a()];
    let report = run(&mut target, &base, plan.clone(), &options, |_, _| vec![]).unwrap();
    assert_eq!((report.new_errors.len(), report.taken_back), (1, false));
    assert!(report.written.is_some());

    target.now = base.clone();
    target.errors = |_| panic!("the check ran");
    options.tool_check = ToolCheck::Skip;
    let report = run(&mut target, &base, plan.clone(), &options, |_, _| vec![]).unwrap();
    assert_eq!((report.applied, report.written), (plan, None));
}

#[test]
fn a_run_stops_before_the_burst() {
    // PV-EDIT-5.11
    let base = board();
    let asked = std::cell::Cell::new(0);
    for (yes, checks) in [(0, true), (1, true), (0, false)] {
        let mut target = Tool::new(base.clone());
        let mut options = Options::default();
        if !checks {
            options.tool_check = ToolCheck::Skip;
        }
        asked.set(0);
        let go_on = || {
            asked.set(asked.get() + 1);
            asked.get() <= yes
        };
        let plan = vec![route_a()];
        let result = run_with(&mut target, &base, plan, &options, |_, _| vec![], &go_on);
        assert_eq!(result, Err(RunError::Stopped));
        assert_eq!((target.wrote, asked.get()), (false, yes + 1));
    }
}

#[test]
fn a_via_keeps_its_finish_in_json() {
    // PV-EDIT-1.6 and 1.7
    let via = Via {
        mask: [ViaMask::Open { diameter: mm(0.7) }, ViaMask::Covered],
        ..free_via(Some(0))
    };
    let finish = ViaFinish::of(&via);
    let change = &copper(&board().board, &[], &[via])[0];
    let json = serde_json::to_string(change).unwrap();
    assert_eq!(serde_json::from_str::<Change>(&json).unwrap(), *change);
    assert!(matches!(change, Change::AddVia { finish: Some(f), .. } if *f == finish));
    // One that was kept before vias had a finish.
    let old = r#"{"do":"add_via","position":{"x":0,"y":0},"diameter":600000,"drill":300000,"span":"0-31","net":null}"#;
    let span = serde_json::to_string(&LayerSpan::THROUGH).unwrap();
    let old = old.replace("\"0-31\"", &span);
    let old: Change = serde_json::from_str(&old).unwrap();
    assert!(matches!(old, Change::AddVia { finish: None, .. }));
}

#[test]
fn fields_of_parts_have_the_same_form_for_each_format() {
    // PV-EDIT-7.1 and 7.2
    use ecad_edit::fields::{FieldChange, FieldConflict, FieldsChanged};
    let change: FieldChange =
        serde_json::from_str(r#"{"part":"R1","field":"Value","text":"1k"}"#).unwrap();
    assert_eq!((change.was, change.text.as_str()), (None, "1k"));

    let mut done = FieldsChanged::default();
    done.bytes = vec![1];
    done.changed = vec![0];
    done.conflicts = vec![
        (1, FieldConflict::SeveralParts(vec!["a".into(), "b".into()])),
        (2, FieldConflict::Changed { now: None }),
        (3, FieldConflict::Fixed),
    ];
    let json = serde_json::to_value(&done).unwrap();
    assert!(json.get("bytes").is_none());
    let several = serde_json::json!([1, {"kind": "several_parts", "detail": ["a", "b"]}]);
    assert_eq!(json["conflicts"][0], several);
    let back: FieldsChanged = serde_json::from_value(json).unwrap();
    assert_eq!(back.conflicts, done.conflicts);
    assert!(back.conflicts[0].1.to_string().contains("a or b"));
    for id in ["", "a"] {
        let conflict = FieldConflict::SeveralParts(vec!["a".into(), id.into()]);
        assert!(conflict.to_string().contains("unique designator"));
    }
}
