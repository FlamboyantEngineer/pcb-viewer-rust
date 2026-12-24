//! Repairing models from code: fetch a part, give back other geometry, check and accept it.
#![cfg(feature = "step")]

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ecad_model::board::ModelFormat;
use pcb_scene3d::edit::{
    CheckKind, Edit, EditError, Editor, Fate, Frame, Geometry, Model, Operation, State,
};
use pcb_scene3d::feature::{Feature, Revision};
use pcb_scene3d::loaders::{ModelError, read_bytes};
use pcb_scene3d::step::source::{BodyKind, FindingKind, Surface};

#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/solid.rs"]
mod solid;
use solid::{CM, Outline, Solid, block, housing, sealed, square, turned};

const UP: [f64; 3] = [0.0, 0.0, 1.0];

fn open(step: &str) -> Editor {
    Editor::open(step.as_bytes().to_vec(), ModelFormat::Step).expect("reads")
}

fn edit(editor: &Editor, operation: Operation) -> Edit {
    Edit {
        revision: editor.model().revision(),
        occurrence: None,
        operation,
    }
}

fn stage(editor: &Editor, operation: Operation) -> Result<pcb_scene3d::edit::Candidate, EditError> {
    editor.stage(&edit(editor, operation), &AtomicBool::new(false))
}

fn geometry(step: impl Into<Vec<u8>>, frame: Frame) -> Geometry {
    Geometry {
        step: Arc::new(step.into()),
        mm_per_unit: 1.0,
        frame,
    }
}

fn findings(model: &Model, kind: FindingKind) -> Vec<Vec<Feature>> {
    let all = model.inventory().expect("an inventory").findings;
    let found = all.into_iter().filter(|f| f.kind == kind);
    found.map(|f| f.features).collect()
}

/// The edges of the one hole in a model.
fn hole(model: &Model) -> Vec<u64> {
    let all = model.inventory().expect("an inventory").findings;
    let holes: Vec<_> = (all.iter())
        .filter(|f| f.kind == FindingKind::MissingFace)
        .collect();
    assert_eq!(holes.len(), 1, "{all:?}");
    holes[0].edges()
}

fn volume(model: &Model, body: u64) -> Option<f64> {
    let inventory = model.inventory().expect("an inventory");
    let entry = inventory.bodies.iter().find(|b| b.id == body);
    entry.expect("the body").totals.volume
}

/// The lines of a file that another one does not have.
fn gone<'a>(from: &'a str, to: &str) -> Vec<&'a str> {
    let to: std::collections::HashSet<&str> = to.lines().collect();
    from.lines().filter(|l| !to.contains(l)).collect()
}

/// PV-REPAIR-2.1, PV-REPAIR-2.2
#[test]
fn an_inventory_tells_a_hole_from_an_opening_and_from_a_face_that_cannot_be_drawn() {
    let broken = housing(false, &[]);
    let model = Model::read(broken.step.clone().into_bytes(), ModelFormat::Step).expect("reads");
    let inventory = model.inventory().expect("an inventory");
    assert!(inventory.capabilities.has_exact_geometry);
    assert_eq!(inventory.totals.bounds, ([0.0; 3], [32.0, 14.0, 6.0]));
    let names: Vec<_> = (inventory.bodies.iter())
        .map(|b| (b.id, b.name.as_str(), b.kind, b.is_closed))
        .collect();
    assert_eq!(
        names,
        [
            (broken.body, "housing", BodyKind::Solid, false),
            (broken.peg, "peg", BodyKind::Solid, true)
        ]
    );
    assert_eq!(inventory.bodies[0].totals.volume, None);
    assert_eq!(inventory.bodies[0].totals.faces, 6);
    let peg = inventory.bodies[1].totals.volume.expect("a volume");
    assert!((peg - 20.0).abs() < 1e-9, "{peg}");
    assert_eq!(hole(&model).len(), 4);
    // The round hole is there on both faces that it goes through.
    assert_eq!(findings(&model, FindingKind::Opening).len(), 2);
    assert_eq!(
        findings(&model, FindingKind::NotDrawn),
        Vec::<Vec<Feature>>::new()
    );

    // The same side, there but on a surface that cannot be cut.
    let whole = housing(true, &[]);
    let step = undrawable(&whole.step, whole.side);
    let model = Model::read(step.into_bytes(), ModelFormat::Step).expect("reads");
    assert_eq!(
        findings(&model, FindingKind::MissingFace),
        Vec::<Vec<Feature>>::new()
    );
    assert_eq!(
        findings(&model, FindingKind::NotDrawn),
        [[Feature::Face(whole.side)]]
    );
    assert!(model.inventory().expect("an inventory").bodies[0].is_closed);
}

/// Puts a face on a surface that the geometry library does not read.
fn undrawable(step: &str, face: u64) -> String {
    let line = |id: u64| {
        let start = format!("#{id}=");
        step.lines()
            .find(|l| l.starts_with(&start))
            .expect("a line")
    };
    let name = |l: &str, nth: usize| -> u64 {
        let mut names = l.rsplit('#');
        let text = names.nth(nth).expect("a name");
        let end = text
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len());
        text[..end].parse().expect("a number")
    };
    let plane = name(line(face), 0);
    let old = line(plane).split_once('=').expect("an entity").1;
    step.replace(
        line(plane),
        &format!("#{plane}=OFFSET_SURFACE('',#90,0.,.F.);\n#90={old}"),
    )
}

/// PV-REPAIR-2.4, PV-REPAIR-3.4, PV-REPAIR-4.1, PV-REPAIR-4.2
#[test]
fn a_missing_side_is_closed_and_all_else_stays_as_it_was() {
    let broken = housing(false, &[]);
    let mut editor = open(&broken.step);
    let edges = hole(editor.model());
    // Only what borders the hole is fetched.
    let around: Vec<Feature> = edges.iter().map(|e| Feature::Edge(*e)).collect();
    let part = editor.model().fetch(&around, 0, 100).expect("edges");
    assert!(part.faces.is_empty());
    assert_eq!(part.context.len(), 4);
    assert_eq!(part.open_loops.len(), 1);
    assert!(part.open_loops[0].is_closed);
    assert!(!part.context.contains_key(&broken.hole));

    let close = |edges: Vec<u64>| Operation::Close {
        faces: Vec::new(),
        edges,
    };
    let candidate = stage(&editor, close(edges.clone())).expect("a candidate");
    let report = candidate.report();
    assert!(report.is_acceptable(), "{:#?}", report.checks);
    for kind in [
        CheckKind::Reimport,
        CheckKind::Unrelated,
        CheckKind::Closed,
        CheckKind::Orientation,
        CheckKind::Drawn,
        CheckKind::Watertight,
        CheckKind::Crossing,
        CheckKind::Overlap,
        CheckKind::Size,
    ] {
        assert_eq!(
            report.state(kind),
            Some(State::Passed),
            "{kind:?}: {:#?}",
            report.checks
        );
    }
    assert_eq!(report.inferred.len(), 1);
    let [Feature::Face(new)] = *candidate.changed() else {
        panic!("{:?}", candidate.changed());
    };
    let source = candidate.model().source().expect("exact geometry");
    let face = &source.faces()[&new];
    let Surface::Plane(plane) = &face.surface else {
        panic!("{face:?}");
    };
    assert_eq!(plane.axis, [1.0, 0.0, 0.0]);
    assert!((plane.origin[0] - 20.0).abs() < 1e-12);
    assert_eq!(face.color.map(|c| c[0]), Some(0.2));
    // The round hole is an opening still, and its wall the cylinder it was.
    assert_eq!(findings(candidate.model(), FindingKind::Opening).len(), 2);
    assert!(
        matches!(source.faces()[&broken.hole].surface, Surface::Cylinder { radius, .. } if (radius - 2.0).abs() < 1e-12)
    );
    assert!(candidate.mapping().changed().next().is_none());
    // Every line of the file is there but the one of the shell.
    let text = String::from_utf8(candidate.model().bytes().to_vec()).expect("text");
    let changed = gone(&broken.step, &text);
    assert!(
        matches!(changed[..], [line] if line.contains("CLOSED_SHELL")),
        "{changed:?}"
    );
    // 20 x 14 x 6 without the round hole, whose wall is cut into chords.
    let is = volume(candidate.model(), broken.body).expect("a volume");
    let exact = 1680.0 - std::f64::consts::PI * 4.0 * 6.0;
    assert!((is - exact).abs() < 1.0, "{is} {exact}");

    // Nothing is active before it is accepted.
    let before = editor.model().revision();
    assert_eq!(before, Revision::of(broken.step.as_bytes()));
    let again = stage(&editor, close(edges.clone())).expect("a candidate");
    assert_eq!(again.model().revision(), candidate.model().revision());
    let accepted = editor.accept(candidate).expect("accepted");
    assert_eq!(accepted.revision, editor.model().revision());
    assert_ne!(accepted.revision, before);
    assert_eq!(accepted.bytes, *editor.model().bytes());
    // What was staged for the old contents is refused now.
    assert_eq!(
        editor.accept(again).err(),
        Some(EditError::Stale {
            given: before,
            active: accepted.revision
        })
    );
    let late = Edit {
        revision: before,
        occurrence: None,
        operation: close(edges),
    };
    let late = editor.stage(&late, &AtomicBool::new(false));
    assert!(matches!(late, Err(EditError::Stale { .. })));
}

/// PV-REPAIR-2.5, PV-REPAIR-3.5: the round trip of a face through another program.
#[test]
fn a_face_from_outside_is_sewn_in_where_the_model_puts_it() {
    // The assembly turns and moves the body, so its own coordinates are not those of the model.
    let whole = housing(true, &[[50.0, 0.0, 10.0]]);
    let broken = housing(false, &[[50.0, 0.0, 10.0]]);
    let donor = Model::read(whole.step.clone().into_bytes(), ModelFormat::Step).expect("reads");
    let side = donor.step_of(&[Feature::Face(whole.side)]).expect("a file");
    let read = Model::read(side.clone(), ModelFormat::Step).expect("reads");
    let inventory = read.inventory().expect("an inventory");
    assert_eq!(inventory.totals.faces, 1);
    // At x = 20 of the body, which is turned a quarter to y = 20.
    assert_eq!(
        inventory.totals.bounds,
        ([36.0, 20.0, 10.0], [50.0, 20.0, 16.0])
    );
    assert_eq!(findings(&read, FindingKind::OpenBoundary).len(), 1);

    let mut editor = open(&broken.step);
    let edges = hole(editor.model());
    let patch = |with: Geometry| Operation::Patch {
        faces: Vec::new(),
        edges: edges.clone(),
        with,
    };
    let candidate = stage(&editor, patch(geometry(side.clone(), Frame::Model))).expect("sewn");
    assert!(
        candidate.report().is_acceptable(),
        "{:#?}",
        candidate.report().checks
    );
    assert_eq!(
        candidate.report().state(CheckKind::Closed),
        Some(State::Passed)
    );
    let faces = candidate.model().source().expect("exact").faces();
    let Feature::Face(new) = candidate.changed()[0] else {
        panic!("a face")
    };
    assert_eq!(faces[&new].loops[0].edges.len(), 4);
    let sewn: std::collections::BTreeSet<u64> = faces[&new].edges().map(|e| e.edge).collect();
    assert_eq!(
        sewn,
        edges.iter().copied().collect(),
        "the edges of the hole"
    );
    // Both files have the same solid.
    let (is, was) = (
        volume(candidate.model(), broken.body),
        volume(&donor, whole.body),
    );
    assert!(
        is.zip(was).is_some_and(|(a, b)| (a - b).abs() < 1e-9),
        "{is:?} {was:?}"
    );

    // The same coordinates taken for those of the body are somewhere else.
    let wrong = stage(&editor, patch(geometry(side, Frame::Body)));
    let Err(EditError::Boundary { gap_mm, edges, .. }) = wrong else {
        panic!("{wrong:?}");
    };
    assert!(gap_mm.is_some_and(|g| g > 10.0) && edges.len() == 1);
    editor.accept(candidate).expect("accepted");
    assert_eq!(
        findings(editor.model(), FindingKind::MissingFace),
        Vec::<Vec<Feature>>::new()
    );
}

/// A patch of its own coordinates: a flat face at x = 20.
fn flat_side(height: f64, outward: bool, unit: &'static str) -> String {
    let mut s = Solid::new();
    s.unit = unit;
    let corners = vec![
        [20.0, 0.0, 0.0],
        [20.0, 14.0, 0.0],
        [20.0, 14.0, height],
        [20.0, 0.0, height],
    ];
    if outward {
        s.face([1.0, 0.0, 0.0], &[corners]);
    } else {
        s.face([-1.0, 0.0, 0.0], &[turned(corners)]);
    }
    s.surface("patch", None);
    s.file(&[])
}

/// PV-REPAIR-3.2, PV-REPAIR-3.5
#[test]
fn a_patch_that_does_not_fit_is_refused_and_says_why() {
    let broken = housing(false, &[]);
    let editor = open(&broken.step);
    let before = Arc::clone(editor.model());
    let edges = hole(editor.model());
    let try_with = |step: String, mm_per_unit: f64| {
        let with = Geometry {
            mm_per_unit,
            ..geometry(step, Frame::Model)
        };
        stage(
            &editor,
            Operation::Patch {
                faces: Vec::new(),
                edges: edges.clone(),
                with,
            },
        )
    };
    let mm = solid::MM;
    let fits = try_with(flat_side(6.0, true, mm), 1.0).expect("fits");
    assert!(fits.report().is_acceptable());
    let small = try_with(flat_side(5.5, true, mm), 1.0);
    assert!(
        matches!(small, Err(EditError::Boundary { gap_mm: Some(g), .. }) if (g - 0.5).abs() < 1e-9),
        "{small:?}"
    );
    let turned = try_with(flat_side(6.0, false, mm), 1.0);
    assert!(
        matches!(&turned, Err(EditError::Boundary { message, .. }) if message.contains("turn")),
        "{turned:?}"
    );
    // A file in centimetres, declared rightly and wrongly.
    for declared in [1.0, 10.0] {
        let other = try_with(flat_side(6.0, true, CM), declared);
        assert!(matches!(other, Err(EditError::Units { .. })), "{other:?}");
    }
    let damaged = try_with("ISO-10303-21; nonsense".to_owned(), 1.0);
    assert_eq!(damaged.err(), Some(EditError::Damaged(ModelError::Damaged)));
    assert!(Arc::ptr_eq(&before, editor.model()));
}

/// PV-REPAIR-3.2: ids that are not there, too few edges, none at all.
#[test]
fn an_edit_that_says_too_little_is_answered_with_what_could_be_meant() {
    let broken = housing(false, &[]);
    let editor = open(&broken.step);
    let edges = hole(editor.model());
    let close =
        |faces: Vec<u64>, edges: Vec<u64>| stage(&editor, Operation::Close { faces, edges });
    let nothing = close(Vec::new(), Vec::new());
    let Err(EditError::Ambiguous { candidates, .. }) = nothing else {
        panic!("{nothing:?}");
    };
    let mut found = candidates[0].clone();
    found.sort_unstable();
    assert_eq!((candidates.len(), found), (1, edges.clone()));
    assert_eq!(
        close(vec![7], Vec::new()).err(),
        Some(EditError::NotFound(vec![Feature::Face(7)]))
    );
    let some = close(Vec::new(), edges[..3].to_vec());
    assert!(
        matches!(&some, Err(EditError::Boundary { edges: e, .. }) if e[..] == edges[3..]),
        "{some:?}"
    );
    // An edge that has faces on both sides is no hole.
    let source = editor.model().source().expect("exact geometry");
    let inner = source.faces()[&broken.hole].loops[0].edges[0].edge;
    let closed = close(Vec::new(), vec![inner]);
    assert!(
        matches!(closed, Err(EditError::Boundary { .. })),
        "{closed:?}"
    );
}

/// PV-REPAIR-3.4: a face with a hole in it, and one that is replaced.
#[test]
fn a_replaced_face_gets_the_holes_that_the_shell_needs() {
    let whole = housing(true, &[]);
    let editor = open(&whole.step);
    let source = editor.model().source().expect("exact geometry");
    let (top, _) = (source.faces().iter())
        .find(|(_, f)| f.loops.len() == 2)
        .expect("the top");
    let operation = Operation::Close {
        faces: vec![*top],
        edges: Vec::new(),
    };
    let candidate = stage(&editor, operation).expect("a candidate");
    assert!(
        candidate.report().is_acceptable(),
        "{:#?}",
        candidate.report().checks
    );
    let Feature::Face(new) = candidate.changed()[0] else {
        panic!("a face")
    };
    let face = &candidate.model().source().expect("exact").faces()[&new];
    assert_eq!(face.loops.len(), 2);
    assert_eq!(
        candidate.mapping().get(Feature::Face(*top)),
        Some(&Fate::Replaced(vec![Feature::Face(new)]))
    );
    let (is, was) = (
        volume(candidate.model(), whole.body),
        volume(editor.model(), whole.body),
    );
    assert!(is.zip(was).is_some_and(|(a, b)| (a - b).abs() < 1e-9));
}

/// PV-REPAIR-3.4: faces that were never a solid become one.
#[test]
fn a_surface_model_that_becomes_closed_is_a_solid() {
    let mut s = Solid::new();
    block(&mut s, [0.0; 3], [4.0, 3.0, 2.0]);
    let body = s.surface("it''s a tray", None);
    let editor = open(&s.file(&[]));
    let open_edges = findings(editor.model(), FindingKind::OpenBoundary);
    assert_eq!(open_edges.len(), 1);
    let edges = open_edges[0].iter().map(|f| match f {
        Feature::Edge(id) => *id,
        other => panic!("{other}"),
    });
    let operation = Operation::Close {
        faces: Vec::new(),
        edges: edges.collect(),
    };
    let candidate = stage(&editor, operation).expect("a candidate");
    assert!(
        candidate.report().is_acceptable(),
        "{:#?}",
        candidate.report().checks
    );
    assert_eq!(candidate.report().inferred.len(), 2);
    let made = &candidate.model().inventory().expect("an inventory").bodies[0];
    assert_eq!(
        (made.id, made.kind, made.is_closed),
        (body, BodyKind::Solid, true)
    );
    assert_eq!(made.totals.volume, Some(24.0));
    let text = String::from_utf8(candidate.model().bytes().to_vec()).expect("text");
    assert!(text.contains("MANIFOLD_SOLID_BREP('it''s a tray',"));
}

/// PV-REPAIR-3.6, PV-REPAIR-4.4, PV-REPAIR-5.2
#[test]
fn a_fused_seal_and_plate_become_two_solids_along_the_given_edges() {
    let fused = sealed();
    let mut editor = open(&fused.step);
    let split = |edges: Vec<u64>| Operation::Split {
        body: fused.body,
        edges,
        names: vec![
            (fused.seal, "seal".to_owned()),
            (fused.floor, "plate \u{b5}".to_owned()),
        ],
    };
    // Without edges nothing is cut, and what the form suggests is only told.
    let guess = stage(&editor, split(Vec::new()));
    let Err(EditError::Ambiguous { candidates, .. }) = guess else {
        panic!("{guess:?}");
    };
    // The seal meets the plate in the four edges around it and the four inside.
    let source = editor.model().source().expect("exact geometry");
    let on_top = |e: &pcb_scene3d::step::source::Edge| {
        e.ends
            .iter()
            .all(|p| (p[2] - 4.0).abs() < 1e-9 && p[0] > 1.0 && p[0] < 29.0)
    };
    let edges: Vec<u64> = (source.edges().iter())
        .filter(|(_, e)| on_top(e))
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(edges.len(), 8);
    assert!(
        candidates
            .iter()
            .all(|c| c.iter().all(|e| source.edges().contains_key(e)))
    );
    // A part of a loop leaves the body in one piece.
    let part = stage(&editor, split(edges[..3].to_vec()));
    assert!(matches!(part, Err(EditError::Boundary { .. })), "{part:?}");
    // The loop around the seal alone makes a tub of it, with a floor of no thickness.
    let tub = stage(&editor, split(edges[..4].to_vec())).expect("a candidate");
    let crossing = tub.report().state(CheckKind::Crossing);
    assert_eq!(crossing, Some(State::Failed), "{:#?}", tub.report().checks);

    let candidate = stage(&editor, split(edges.clone())).expect("a candidate");
    let report = candidate.report();
    assert!(report.is_acceptable(), "{:#?}", report.checks);
    for kind in [
        CheckKind::Volume,
        CheckKind::Overlap,
        CheckKind::Closed,
        CheckKind::Unrelated,
    ] {
        assert_eq!(report.state(kind), Some(State::Passed), "{kind:?}");
    }
    assert_eq!(report.inferred.len(), 1, "one plane between the two");
    let bodies = candidate.model().inventory().expect("an inventory").bodies;
    let of = |name: &str| bodies.iter().find(|b| b.name == name).expect("a body");
    let (plate, seal) = (of("plate \u{b5}"), of("seal"));
    assert_eq!(bodies.len(), 2);
    for (body, want) in [(plate, 2400.0), (seal, 324.0)] {
        let volume = body.totals.volume.expect("a volume");
        assert!((volume - want).abs() < 1e-9, "{} {volume}", body.name);
        assert_eq!(body.color.map(|c| c[2]), Some(0.65), "the material stays");
    }
    assert_eq!(seal.totals.bounds, ([2.0, 2.0, 4.0], [28.0, 18.0, 5.5]));
    // The two share no edge, so that each can be moved or removed alone.
    let source = candidate.model().source().expect("exact geometry");
    let edges_of = |body: u64| -> std::collections::BTreeSet<u64> {
        let faces = source.faces_of(Feature::Body(body));
        faces
            .iter()
            .flat_map(|f| source.faces()[f].edges().map(|e| e.edge))
            .collect()
    };
    assert!(edges_of(plate.id).is_disjoint(&edges_of(seal.id)));
    let mapping = candidate.mapping();
    assert!(
        matches!(mapping.get(Feature::Body(fused.body)), Some(Fate::Split(parts)) if parts.len() == 2)
    );
    assert_eq!(mapping.get(Feature::Face(fused.seal)), Some(&Fate::Kept));
    assert!(matches!(
        mapping.get(Feature::Edge(edges[0])),
        Some(Fate::Split(_))
    ));

    // Each is a body of its own: take one out as a file, and put it back in place of itself.
    let (plate, seal) = (plate.id, seal.id);
    editor.accept(candidate).expect("accepted");
    let alone = editor
        .model()
        .step_of(&[Feature::Body(seal)])
        .expect("a file");
    let read = Model::read(alone.clone(), ModelFormat::Step).expect("reads");
    assert_eq!(read.inventory().expect("an inventory").bodies.len(), 1);
    let back = Operation::ReplaceBodies {
        bodies: vec![seal],
        with: geometry(alone, Frame::Model),
    };
    let candidate = stage(&editor, back).expect("a candidate");
    assert!(
        candidate.report().is_acceptable(),
        "{:#?}",
        candidate.report().checks
    );
    assert_eq!(
        candidate.mapping().get(Feature::Body(plate)),
        Some(&Fate::Kept)
    );
    let Some(Fate::Matched(Feature::Body(new))) = candidate.mapping().get(Feature::Body(seal))
    else {
        panic!("{:?}", candidate.mapping().get(Feature::Body(seal)));
    };
    assert_ne!(*new, seal);
    assert_eq!(volume(candidate.model(), *new).map(f64::round), Some(324.0));
}

/// PV-REPAIR-3.7, PV-REPAIR-4.5
#[test]
fn a_solid_can_be_replaced_with_several_but_not_with_ones_that_overlap() {
    let broken = housing(false, &[]);
    let editor = open(&broken.step);
    let two = |from: f64| {
        let mut s = Solid::new();
        for (x0, x1, name) in [(0.0, 10.0, "left"), (from, 20.0, "right")] {
            block(&mut s, [x0, 0.0, 0.0], [x1, 14.0, 6.0]);
            s.face(UP, &[square([x0, 0.0], [x1, 14.0], 6.0)]);
            let color = (name == "left").then_some([0.9, 0.0, 0.0]);
            s.solid(name, color);
        }
        s.file(&[])
    };
    let replace = |step: String| Operation::ReplaceBodies {
        bodies: vec![broken.body],
        with: geometry(step, Frame::Body),
    };
    let candidate = stage(&editor, replace(two(10.0))).expect("a candidate");
    assert!(
        candidate.report().is_acceptable(),
        "{:#?}",
        candidate.report().checks
    );
    let bodies = candidate.model().inventory().expect("an inventory").bodies;
    let seen: Vec<_> = bodies
        .iter()
        .map(|b| (b.name.as_str(), b.color.map(|c| c[0]), b.totals.volume))
        .collect();
    // One without a colour of its own takes that of the body it stands for.
    assert_eq!(
        seen,
        [
            ("peg", Some(0.8), Some(20.0)),
            ("left", Some(0.9), Some(840.0)),
            ("right", Some(0.2), Some(840.0))
        ]
    );
    assert!(matches!(
        candidate.mapping().get(Feature::Body(broken.body)),
        Some(Fate::Unresolved(_))
    ));
    let text = String::from_utf8(candidate.model().bytes().to_vec()).expect("text");
    assert!(!text.contains("'housing'") && !text.contains("CYLINDRICAL_SURFACE"));

    let mut editor = editor;
    let revision = editor.model().revision();
    let candidate = stage(&editor, replace(two(9.0))).expect("a candidate");
    assert_eq!(
        candidate.report().state(CheckKind::Overlap),
        Some(State::Failed)
    );
    let refused = editor.accept(candidate);
    assert!(
        matches!(&refused, Err(EditError::Rejected(checks)) if checks.len() == 1),
        "{refused:?}"
    );
    assert_eq!(editor.model().revision(), revision);
}

/// PV-REPAIR-3.2: a body that the file places twice changes in both places or not at all.
#[test]
fn a_shared_body_is_changed_only_when_all_its_places_are_meant() {
    let broken = housing(false, &[[0.0; 3], [0.0, 0.0, 20.0]]);
    let editor = open(&broken.step);
    let inventory = editor.model().inventory().expect("an inventory");
    assert_eq!(inventory.bodies[0].placements.len(), 2);
    let whole = inventory.products.values().find(|p| p.name == "whole");
    let children = &whole.expect("the assembly").children;
    assert_eq!(children.len(), 2);
    let up = children[1].placement.expect("a place");
    assert!((up[14] - 20.0).abs() < 1e-12, "{up:?}");
    let mut one = edit(
        &editor,
        Operation::Close {
            faces: Vec::new(),
            edges: hole(editor.model()),
        },
    );
    one.occurrence = Some(1);
    let stop = AtomicBool::new(false);
    assert_eq!(
        editor.stage(&one, &stop).err(),
        Some(EditError::Shared {
            body: broken.body,
            placements: 2
        })
    );
    one.occurrence = None;
    let candidate = editor.stage(&one, &stop).expect("a candidate");
    assert!(candidate.report().is_acceptable());
    // The peg and the block beside it, each twice.
    let reaches = candidate.report().after.bounds;
    assert!((reaches.1[2] - 26.0).abs() < 1e-9, "{reaches:?}");
}

/// PV-REPAIR-3.8, PV-REPAIR-5.3
#[test]
fn a_whole_model_is_replaced_in_any_format_that_reads() {
    let broken = housing(false, &[]);
    let whole = housing(true, &[]);
    let mut editor = open(&broken.step);
    let replace = |bytes: Vec<u8>, format| Operation::ReplaceModel {
        bytes: Arc::new(bytes),
        format,
    };
    for bytes in [b"nonsense".to_vec(), Vec::new()] {
        let failed = stage(&editor, replace(bytes, ModelFormat::Step));
        assert!(matches!(failed, Err(EditError::Damaged(_))), "{failed:?}");
    }
    let step = replace(whole.step.clone().into_bytes(), ModelFormat::Step);
    let candidate = stage(&editor, step).expect("a candidate");
    assert!(
        candidate.report().is_acceptable(),
        "{:#?}",
        candidate.report().checks
    );
    // The peg is found again; the four corners of the hole have new neighbours.
    assert!(matches!(
        candidate.mapping().get(Feature::Body(broken.peg)),
        Some(Fate::Matched(Feature::Body(_)))
    ));
    let accepted = editor.accept(candidate).expect("accepted");
    assert_eq!(
        *accepted.bytes,
        whole.step.into_bytes(),
        "the bytes that were given"
    );

    // A tetrahedron in metres, as a file of triangles.
    let mut stl = String::from("solid t\n");
    let p = [
        [0.0; 3],
        [0.02, 0.0, 0.0],
        [0.0, 0.02, 0.0],
        [0.0, 0.0, 0.02],
    ];
    for t in [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]] {
        stl += "facet normal 0 0 0\nouter loop\n";
        for [x, y, z] in t.map(|i: usize| p[i]) {
            let _ = writeln!(stl, "vertex {x} {y} {z}");
        }
        stl += "endloop\nendfacet\n";
    }
    stl += "endsolid t\n";
    let candidate = stage(&editor, replace(stl.into_bytes(), ModelFormat::Stl)).expect("reads");
    assert_eq!(
        candidate.report().state(CheckKind::Size),
        Some(State::Warning)
    );
    assert_eq!(
        candidate.report().state(CheckKind::Closed),
        Some(State::NotChecked)
    );
    editor.accept(candidate).expect("accepted");
    let inventory = editor.model().inventory().expect("an inventory");
    assert!(!inventory.capabilities.has_exact_geometry);
    assert_eq!(inventory.bodies[0].kind, BodyKind::Triangles);
    let edit = stage(
        &editor,
        Operation::Close {
            faces: vec![1],
            edges: Vec::new(),
        },
    );
    assert!(matches!(edit, Err(EditError::Unsupported(_))), "{edit:?}");
}

/// PV-REPAIR-4.1, PV-REPAIR-4.3: geometry that is sound on paper and cannot be drawn does not pass, and
/// a stopped edit leaves nothing.
#[test]
fn a_candidate_that_fails_after_reading_it_back_leaves_the_model_alone() {
    let broken = housing(false, &[]);
    let mut editor = open(&broken.step);
    let before = Arc::clone(editor.model());
    let edges = hole(editor.model());
    let mut s = Solid::new();
    let corners = vec![
        [20.0, 0.0, 0.0],
        [20.0, 14.0, 0.0],
        [20.0, 14.0, 6.0],
        [20.0, 0.0, 6.0],
    ];
    let face = s.face([1.0, 0.0, 0.0], &[corners]);
    s.surface("patch", None);
    let patch = undrawable(&s.file(&[]), face);
    let operation = Operation::Patch {
        faces: Vec::new(),
        edges,
        with: geometry(patch, Frame::Body),
    };
    let candidate = stage(&editor, operation.clone()).expect("reads back");
    assert_eq!(
        candidate.report().state(CheckKind::Closed),
        Some(State::Passed)
    );
    assert_eq!(
        candidate.report().state(CheckKind::Drawn),
        Some(State::Failed)
    );
    assert!(matches!(
        editor.accept(candidate),
        Err(EditError::Rejected(_))
    ));
    assert!(Arc::ptr_eq(&before, editor.model()));
    let stopped = editor.stage(&edit(&editor, operation), &AtomicBool::new(true));
    assert_eq!(stopped.err(), Some(EditError::Cancelled));
}

/// PV-REPAIR-2.3, PV-REPAIR-2.4
#[test]
fn a_region_names_the_faces_in_it_and_large_parts_come_in_pages() {
    let whole = housing(true, &[[50.0, 0.0, 10.0]]);
    let model = Model::read(whole.step.clone().into_bytes(), ModelFormat::Step).expect("reads");
    // A box within the block, around the round hole at (15, 7): turned, at (43, 15).
    let around = ([40.0, 12.0, 12.0], [46.0, 18.0, 14.0]);
    let found = model.faces_in(around).expect("faces");
    assert_eq!(found, [model.reference(Feature::Face(whole.hole), 0)]);
    let all = [Feature::Body(whole.body)];
    let mut seen = Vec::new();
    loop {
        let page = model.fetch(&all, seen.len(), 3).expect("a page");
        assert!(page.faces.len() <= 3);
        assert!(page.faces.keys().all(|f| !page.context.contains_key(f)));
        seen.extend(page.faces.into_keys());
        if page.remaining == 0 {
            break;
        }
    }
    assert_eq!(seen.len(), 7);
    let missing = model.fetch(&[Feature::Body(3)], 0, 1);
    assert_eq!(
        missing.err(),
        Some(EditError::NotFound(vec![Feature::Body(3)]))
    );
    let cut = model
        .meshes_of(&[Feature::Face(whole.side)])
        .expect("triangles");
    assert_eq!((cut.meshes.len(), cut.meshes[0].triangle_count()), (1, 2));
    assert!(
        cut.meshes[0]
            .normals
            .iter()
            .all(|n| (n[1] - 1.0).abs() < 1e-6)
    );
}

/// PV-REPAIR-1.3: text in the characters of an old writer comes back as it was.
#[test]
fn a_file_that_is_not_utf8_keeps_its_bytes() {
    let broken = housing(false, &[]);
    let mut bytes = broken.step.replace("'housing'", "'Geh#use'").into_bytes();
    let at = bytes
        .windows(4)
        .position(|w| w == b"Geh#")
        .expect("the name")
        + 3;
    bytes[at] = 0xe4;
    let editor = Editor::open(bytes.clone(), ModelFormat::Step).expect("reads");
    let edges = hole(editor.model());
    let operation = Operation::Close {
        faces: Vec::new(),
        edges,
    };
    let candidate = stage(&editor, operation).expect("a candidate");
    let out = candidate.model().bytes();
    assert!(out.windows(9).any(|w| w == b"'Geh\xe4use'"));
    let shown = read_bytes(out, ModelFormat::Step).expect("a loader reads it");
    assert_eq!(shown, candidate.model().meshes().expect("the same"));
}

/// PV-REPAIR-3.4: two flat holes at once, and one that is not flat.
#[test]
fn round_holes_close_and_crooked_ones_ask_for_geometry() {
    let whole = housing(true, &[]);
    let editor = open(&whole.step);
    // Without its wall the round hole is open at both ends.
    let operation = Operation::Close {
        faces: vec![whole.hole],
        edges: Vec::new(),
    };
    let candidate = stage(&editor, operation).expect("a candidate");
    assert!(
        candidate.report().is_acceptable(),
        "{:#?}",
        candidate.report().checks
    );
    assert_eq!(candidate.changed().len(), 2);
    let is = volume(candidate.model(), whole.body).expect("a volume");
    assert!((is - 1680.0).abs() < 1e-6, "{is}");
    // Two neighbouring sides leave a hole around a corner.
    let source = editor.model().source().expect("exact geometry");
    let beside = source.neighbours(&[whole.side].into());
    let next = beside.iter().find(|f| source.faces()[f].loops.len() == 1);
    let operation = Operation::Close {
        faces: vec![whole.side, *next.expect("a side")],
        edges: Vec::new(),
    };
    let crooked = stage(&editor, operation);
    assert!(
        matches!(
            &crooked,
            Err(EditError::Boundary {
                gap_mm: Some(_),
                ..
            })
        ),
        "{crooked:?}"
    );
}

#[test]
fn the_fixture_writes_round_outlines() {
    let mut s = Solid::new();
    s.wall([0.0, 0.0], 1.0, [0.0, 2.0], false);
    s.flat(UP, &[Outline::Circle([0.0, 0.0, 2.0], 1.0, true)]);
    s.flat([0.0, 0.0, -1.0], &[Outline::Circle([0.0; 3], 1.0, false)]);
    let pin = s.solid("pin", None);
    let model = Model::read(s.file(&[]).into_bytes(), ModelFormat::Step).expect("reads");
    let is = volume(&model, pin).expect("a volume");
    assert!((is - 2.0 * std::f64::consts::PI).abs() < 0.1, "{is}");
}
