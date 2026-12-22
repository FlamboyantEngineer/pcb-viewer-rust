//! PV-EDIT: bursts of changes on a small board.

use ecad_edit::{
    Access, Applied, ApplyError, BoardIds, Change, Options, Reason, Rules, RunError, Snapshot,
    Target, ViolationKind, merge, run,
};
use ecad_model::board::{Board, Component, KeepOut, Net, Pad, PadShape, Track, Via, ViaMask, Zone};
use ecad_model::geometry::{Contour, Point, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan};

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn line(a: Point, b: Point) -> Shape {
    Shape::Line { start: a, end: b }
}

/// R1 at (5, 10) and R2 at (15, 10), both with net A on pad 1 and net B on pad 2, 2 mm apart, on a
/// board of 20 by 20 mm.
fn board() -> Snapshot {
    let net = |name: &str| Net {
        name: name.into(),
        class: None,
    };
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
        copper: Some(LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        }),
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

fn route_b() -> Change {
    add("B", at(5.0, 9.0), at(15.0, 9.0))
}

fn track(s: &mut Snapshot, id: &str, net: Option<usize>, a: Point, b: Point) {
    s.ids.tracks.resize(s.board.tracks.len(), None);
    s.ids.tracks.push(Some(id.into()));
    s.board.tracks.push(Track {
        layer: Layer::TOP_COPPER,
        width: mm(0.2),
        shape: line(a, b),
        net,
        component: None,
    });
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
    let differences = b.content().differences(&a.content());
    assert_eq!(differences, ["components", "tracks"]);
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
        position: at(5.0, 11.0),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: Some(1),
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
    };
    let free = Via {
        position: at(2.0, 2.0),
        ..via.clone()
    };
    s.board.vias = vec![free.clone(), via];
    s.ids.vias = vec![Some("free".into()), None];
    s.ids.via_parts = vec![None, Some(0)];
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
    assert_eq!(after.ids.via_parts, [Some(0)]);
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
    let Reason::Blocked { violation, .. } = &conflict.reason else {
        panic!("{:?}", conflict.reason);
    };
    assert_eq!(violation.kind, ViolationKind::Short);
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
fn rules_that_the_plan_did_not_keep_are_warnings() {
    // PV-EDIT-4.2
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
    // PV-EDIT-4.3
    let base = board();
    let via = |x, y| Change::AddVia {
        position: at(x, y),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: Some("A".into()),
    };
    let kind = |now: &Snapshot, change: Change| {
        let merged = merge(&base, now, &[change]);
        merged.conflicts.first().map(|c| match &c.reason {
            Reason::Blocked { violation, .. } => violation.kind,
            other => panic!("{other:?}"),
        })
    };
    let mut now = base.clone();
    now.board.vias.push(Via {
        position: at(10.0, 5.0),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
    });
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
            notes: Vec::new(),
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
        vec![
            add("A", at(5.0, 11.0), at(8.0, 15.0)),
            add("A", at(8.0, 15.0), at(12.0, 15.0)),
            add("A", at(12.0, 15.0), at(15.0, 11.0)),
        ]
    });
    let report = report.unwrap();
    assert_eq!((report.applied.len(), report.rounds), (4, 1));
    assert_eq!(report.changed_meanwhile, ["tracks"]);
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
    let options = Options::default();
    let report = run(&mut target, &base, vec![route_a()], &options, |_, _| vec![]).unwrap();
    assert!(report.taken_back && report.applied.is_empty());
    assert_eq!(report.new_errors, ["new"]);
    assert_eq!(target.now.content(), base.content());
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
