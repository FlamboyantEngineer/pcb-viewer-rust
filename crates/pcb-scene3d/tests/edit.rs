//! Repairing models from code: fetch a part, give back other geometry, check and accept it.
#![cfg(feature = "step")]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ecad_model::board::ModelFormat;
use pcb_scene3d::edit::{
    Candidate, CheckKind, Edit, EditError, Editor, Fate, Frame, Geometry, Inferred, Mismatch,
    Missing, Model, Obstacle, Operation, State,
};
use pcb_scene3d::feature::{Feature, Revision};
use pcb_scene3d::loaders::{ModelError, ReadOptions, read_bytes};
use pcb_scene3d::step::source::{BodyKind, FindingKind, Surface};

#[path = "support/gzip.rs"]
mod gzip;
#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/solid.rs"]
mod solid;
use gzip::packed;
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

/// Stages an operation. Whatever comes out names only what is in the file.
fn stage(editor: &Editor, operation: Operation) -> Result<Candidate, EditError> {
    let candidate = editor.stage(&edit(editor, operation), &AtomicBool::new(false))?;
    assert_eq!(unknown(candidate.model().bytes()), [""; 0]);
    Ok(candidate)
}

/// The names in a file that no entity of it has. The fixtures write one entity on a line.
fn unknown(step: &[u8]) -> Vec<String> {
    let text: String = step.iter().map(|b| char::from(*b)).collect();
    // A file of triangles has none.
    let data = text.split_once("DATA;").map_or("", |(_, data)| data);
    let name = |s: &str| -> String { s.chars().take_while(char::is_ascii_digit).collect() };
    let lines = || data.lines().filter_map(|l| l.strip_prefix('#'));
    let there: BTreeSet<String> = lines().map(name).collect();
    let named = lines().flat_map(|l| l.split('#').skip(1)).map(name);
    named
        .filter(|n| !n.is_empty() && !there.contains(n))
        .collect()
}

/// The red parts of the colours of a body's faces, in order.
fn reds(model: &Model, body: u64) -> Vec<Option<f32>> {
    let source = model.source().expect("exact geometry");
    let faces = source.faces_of(Feature::Body(body));
    let reds = faces.iter().map(|f| source.faces()[f].color.map(|c| c[0]));
    let mut reds: Vec<_> = reds.collect();
    reds.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
    reds
}

/// The one body of a model.
fn only_body(model: &Model) -> u64 {
    let bodies = model.source().expect("exact geometry").bodies();
    assert_eq!(bodies.len(), 1);
    *bodies.keys().next().expect("a body")
}

/// The edges whose ends both pass.
fn edges_at(model: &Model, meets: impl Fn(&[f64; 3]) -> bool) -> Vec<u64> {
    let edges = model.source().expect("exact geometry").edges();
    let found = edges.iter().filter(|(_, e)| e.ends.iter().all(&meets));
    found.map(|(id, _)| *id).collect()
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
    assert!(inventory.has_exact_geometry);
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

/// PV-REPAIR-2.2: what the outline of a face does not say in full is not made up.
#[test]
fn a_face_with_a_broken_outline_is_named_and_left_out() {
    let whole = housing(true, &[]);
    let line = |id: u64| {
        let start = format!("#{id}=");
        let found = whole.step.lines().find(|l| l.starts_with(&start));
        found.expect("a line").to_owned()
    };
    // The first entity that a line names.
    let named = |line: &str| -> u64 {
        let id = line.split('#').nth(2).expect("a name");
        let end = id.find(|c: char| !c.is_ascii_digit());
        id[..end.expect("an end")].parse().expect("an id")
    };
    let bound = line(named(&line(whole.side)));
    let around = line(named(&bound));
    let edge = line(named(&around));
    let without_sense = |line: &str| line.replace(".T.)", "$)").replace(".F.)", "$)");
    for (from, to) in [
        (&bound, without_sense(&bound)),
        (&edge, without_sense(&edge)),
        (&around, around.replace("(#", "($,#")),
    ] {
        assert_ne!(from, &to);
        let step = whole.step.replace(from, &to);
        let model = Model::read(step.into_bytes(), ModelFormat::Step).expect("reads");
        assert_eq!(
            findings(&model, FindingKind::Unresolved),
            [[Feature::Face(whole.side)]],
            "{to}"
        );
        let faces = model.source().expect("exact geometry").faces();
        assert!(!faces.contains_key(&whole.side));
    }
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
    let [Feature::Face(new)] = *candidate.changed() else {
        panic!("{:?}", candidate.changed());
    };
    let [
        inferred @ Inferred::Plane {
            face,
            origin,
            normal,
            off_mm,
        },
    ] = &report.inferred[..]
    else {
        panic!("{:?}", report.inferred);
    };
    assert_eq!((*face, *normal), (new, [1.0, 0.0, 0.0]));
    assert!((origin[0] - 20.0).abs() < 1e-12 && (0.0..1e-9).contains(off_mm));
    let text = inferred.to_string();
    assert!(text.starts_with("flat face through (20.0000, "), "{text}");
    assert!(
        text.ends_with(" mm facing (1.0000, 0.0000, 0.0000), fitted to the edges around it"),
        "{text}"
    );
    let source = candidate.model().source().expect("exact geometry");
    let face = &source.faces()[&new];
    let Surface::Plane { frame: plane } = &face.surface else {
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
    let sewn: BTreeSet<u64> = faces[&new].edges().map(|e| e.edge).collect();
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
    let compressed = Geometry {
        step: Arc::new(packed(flat_side(6.0, true, mm).as_bytes())),
        ..geometry("", Frame::Model)
    };
    let compressed = Operation::Patch {
        faces: Vec::new(),
        edges: edges.clone(),
        with: compressed,
    };
    let compressed = stage(&editor, compressed).expect("fits");
    assert_eq!(compressed.model().bytes(), fits.model().bytes());
    let small = try_with(flat_side(5.5, true, mm), 1.0);
    assert!(
        matches!(small, Err(EditError::Boundary { gap_mm: Some(g), .. }) if (g - 0.5).abs() < 1e-9),
        "{small:?}"
    );
    let turned = try_with(flat_side(6.0, false, mm), 1.0);
    assert!(
        matches!(
            &turned,
            Err(EditError::Boundary {
                reason: Mismatch::PatchTurned,
                ..
            })
        ),
        "{turned:?}"
    );
    // A file in centimetres, declared rightly and wrongly.
    for declared in [1.0, 10.0] {
        let other = try_with(flat_side(6.0, true, CM), declared);
        assert!(matches!(other, Err(EditError::Units { .. })), "{other:?}");
    }
    let damaged = try_with("ISO-10303-21; nonsense".to_owned(), 1.0);
    assert_eq!(
        damaged.err(),
        Some(EditError::Damaged(ModelError::DamagedAt { line: 1 }))
    );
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
    let [Inferred::Plane { .. }, Inferred::MadeSolid { body: solid }] =
        candidate.report().inferred[..]
    else {
        panic!("{:?}", candidate.report().inferred);
    };
    assert_eq!((solid, &candidate.report().bodies[..]), (body, &[body][..]));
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
    let edges_of = |body: u64| -> BTreeSet<u64> {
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
    assert!(!inventory.has_exact_geometry);
    assert_eq!(inventory.bodies[0].kind, BodyKind::Triangles);
    let edit = stage(
        &editor,
        Operation::Close {
            faces: vec![1],
            edges: Vec::new(),
        },
    );
    assert!(
        matches!(edit, Err(EditError::Unsupported(Obstacle::TrianglesAlone))),
        "{edit:?}"
    );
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

/// A plate of 20 x 10 x 2 mm with posts of 2 x 2 x 5 mm on it, all one solid.
fn posts(at: &[[f64; 2]]) -> String {
    let mut s = Solid::new();
    block(&mut s, [0.0; 3], [20.0, 10.0, 2.0]);
    let mut top = vec![square([0.0; 2], [20.0, 10.0], 2.0)];
    for &[x, y] in at {
        let (from, to) = ([x, y], [x + 2.0, y + 2.0]);
        top.push(turned(square(from, to, 2.0)));
        s.sides(from, to, [2.0, 7.0], false);
        s.face(UP, &[square(from, to, 7.0)]);
    }
    s.face(UP, &top);
    s.solid("comb", Some([0.1, 0.2, 0.3]));
    s.file(&[])
}

/// PV-REPAIR-3.6: what hangs together only by the plate is not one thing without it.
#[test]
fn a_cut_around_two_posts_gives_a_solid_for_each() {
    let editor = open(&posts(&[[2.0, 4.0], [10.0, 4.0]]));
    let body = only_body(editor.model());
    let is_foot = |p: &[f64; 3]| (p[2] - 2.0).abs() < 1e-9 && p[0] > 1.0 && p[0] < 13.0;
    let split = Operation::Split {
        body,
        edges: edges_at(editor.model(), is_foot),
        names: Vec::new(),
    };
    let candidate = stage(&editor, split).expect("a candidate");
    let report = candidate.report();
    assert!(report.is_acceptable(), "{:#?}", report.checks);
    for kind in [CheckKind::Closed, CheckKind::Volume, CheckKind::Overlap] {
        assert_eq!(report.state(kind), Some(State::Passed), "{kind:?}");
    }
    let bodies = candidate.model().inventory().expect("an inventory").bodies;
    let volumes: Vec<f64> = (bodies.iter())
        .map(|b| b.totals.volume.expect("a volume").round())
        .collect();
    assert_eq!(volumes, [400.0, 20.0, 20.0]);
    assert_eq!(bodies[0].id, body, "the plate, on which the others stood");
    assert!(bodies.iter().all(|b| b.color.map(|c| c[2]) == Some(0.3)));
    let fate = candidate.mapping().get(Feature::Body(body));
    assert!(matches!(fate, Some(Fate::Split(parts)) if parts.len() == 3));
    // No two of them share an edge.
    let source = candidate.model().source().expect("exact geometry");
    let of = |b: u64| source.faces_of(Feature::Body(b)).into_iter();
    let edges = |b: u64| of(b).flat_map(|f| source.faces()[&f].edges().map(|e| e.edge));
    let each: Vec<BTreeSet<u64>> = bodies.iter().map(|b| edges(b.id).collect()).collect();
    let all: BTreeSet<u64> = each.iter().flatten().copied().collect();
    assert_eq!(all.len(), each.iter().map(BTreeSet::len).sum::<usize>());
}

/// PV-REPAIR-4.4: a file whose faces do not quite meet keeps its volume when it is split elsewhere.
#[test]
fn a_small_gap_between_drawn_faces_does_not_change_the_volume_of_a_split() {
    let whole = posts(&[[2.0, 4.0]]);
    // The plane of the front of the post leans away from its upper edge, by 0.005 mm there.
    let mut faces = whole.lines().filter(|l| l.contains("ADVANCED_FACE"));
    let front = faces.nth(5).expect("a face");
    let entity = |id: &str| {
        let start = format!("#{id}=");
        let found = whole.lines().find(|l| l.starts_with(&start));
        found.expect("an entity")
    };
    let last = |line: &str, nth: usize| {
        let names: Vec<&str> = line.split('#').collect();
        let name = names[names.len() - 1 - nth];
        name.split(|c: char| !c.is_ascii_digit())
            .next()
            .map(str::to_owned)
            .expect("a name")
    };
    let frame = entity(&last(entity(&last(front, 0)), 0));
    let axis = entity(&last(frame, 1));
    let leaning = axis.replace("(0.0,-1.0,0.0)", "(0.0,-1.0,0.001)");
    assert_ne!(axis, leaning);
    let editor = open(&whole.replace(axis, &leaning));
    let is_foot = |p: &[f64; 3]| (p[2] - 2.0).abs() < 1e-9 && p[0] > 1.0 && p[0] < 5.0;
    let split = Operation::Split {
        body: only_body(editor.model()),
        edges: edges_at(editor.model(), is_foot),
        names: Vec::new(),
    };
    let candidate = stage(&editor, split).expect("a candidate");
    let report = candidate.report();
    let gap = report.state(CheckKind::Watertight);
    assert_eq!(gap, Some(State::Warning), "{:#?}", report.checks);
    let volume = report.state(CheckKind::Volume);
    assert_eq!(volume, Some(State::Passed), "{:#?}", report.checks);
}

/// A green cube of 2 mm, one side of it with a red over the green.
fn marked() -> (String, u64) {
    let mut s = Solid::new();
    block(&mut s, [0.0; 3], [2.0; 3]);
    let top = s.face(UP, &[square([0.0; 2], [2.0; 2], 2.0)]);
    s.solid("marked", Some([0.0, 0.5, 0.0]));
    s.color_over(top, [0.9, 0.0, 0.0]);
    (s.file(&[]), top)
}

/// PV-REPAIR-3.3, PV-REPAIR-3.4
#[test]
fn a_face_with_a_colour_over_that_of_its_body_leaves_the_other_faces_theirs() {
    let (step, top) = marked();
    let editor = open(&step);
    let body = only_body(editor.model());
    let before = reds(editor.model(), body);
    assert_eq!(
        (before.len(), before[4], before[5]),
        (6, Some(0.0), Some(0.9))
    );
    let close = Operation::Close {
        faces: vec![top],
        edges: Vec::new(),
    };
    let candidate = stage(&editor, close).expect("a candidate");
    let report = candidate.report();
    assert!(report.is_acceptable(), "{:#?}", report.checks);
    assert_eq!(reds(candidate.model(), body), before);
}

/// PV-REPAIR-3.5, PV-REPAIR-3.7: geometry from outside comes with its colours, however they are
/// given.
#[test]
fn given_geometry_keeps_its_colours() {
    let (step, top) = marked();
    // The colour of the body as one that goes over nothing in this file.
    let over_only = step.replace("STYLED_ITEM('',(", "OVER_RIDING_STYLED_ITEM('',(");
    let over_only = over_only.replace("OVER_RIDING_OVER_RIDING_", "OVER_RIDING_");
    for step in [&step, &over_only] {
        let editor = open(step);
        let body = only_body(editor.model());
        let before = reds(editor.model(), body);
        let taken = editor.model().step_of(&[Feature::Body(body)]);
        let back = Operation::ReplaceBodies {
            bodies: vec![body],
            with: geometry(taken.expect("a file"), Frame::Model),
        };
        let candidate = stage(&editor, back).expect("a candidate");
        assert_eq!(
            reds(candidate.model(), only_body(candidate.model())),
            before
        );
        // A face alone has its own colour too, and goes back with it.
        let face = editor
            .model()
            .step_of(&[Feature::Face(top)])
            .expect("a file");
        assert_eq!(unknown(&face), [""; 0]);
        let alone = Model::read(face.clone(), ModelFormat::Step).expect("reads");
        assert_eq!(reds(&alone, only_body(&alone)), [Some(0.9)]);
        let back = Operation::Patch {
            faces: vec![top],
            edges: Vec::new(),
            with: geometry(face, Frame::Model),
        };
        let candidate = stage(&editor, back).expect("a candidate");
        assert!(candidate.report().is_acceptable());
        assert_eq!(reds(candidate.model(), body), before);
    }

    // A patch that is coloured as a whole.
    let broken = housing(false, &[]);
    let editor = open(&broken.step);
    let mut s = Solid::new();
    let side = [
        [20.0, 0.0, 0.0],
        [20.0, 14.0, 0.0],
        [20.0, 14.0, 6.0],
        [20.0, 0.0, 6.0],
    ];
    s.face([1.0, 0.0, 0.0], &[side.to_vec()]);
    s.surface("patch", Some([0.9, 0.0, 0.0]));
    let patch = Operation::Patch {
        faces: Vec::new(),
        edges: hole(editor.model()),
        with: geometry(s.file(&[]), Frame::Body),
    };
    let candidate = stage(&editor, patch).expect("a candidate");
    let Feature::Face(new) = candidate.changed()[0] else {
        panic!("a face")
    };
    let faces = candidate.model().source().expect("exact geometry").faces();
    assert_eq!(faces[&new].color.map(|c| c[0]), Some(0.9));
}

/// PV-REPAIR-1.3, PV-REPAIR-3.7
#[test]
fn names_of_other_alphabets_go_into_a_file_in_an_old_one() {
    let mut s = Solid::new();
    block(&mut s, [0.0; 3], [2.0; 3]);
    s.face(UP, &[square([0.0; 2], [2.0; 2], 2.0)]);
    s.solid("Geh\u{e4}use", None);
    let old: Vec<u8> = s.file(&[]).chars().map(|c| c as u8).collect();
    assert!(std::str::from_utf8(&old).is_err());
    let editor = Editor::open(old, ModelFormat::Step).expect("reads");
    let body = only_body(editor.model());
    // The low byte of the second is a quote.
    for name in ["\u{4e2d}\u{5fc3}", "\u{5427}", "\u{e4}"] {
        let mut s = Solid::new();
        block(&mut s, [0.0; 3], [2.0; 3]);
        s.face(UP, &[square([0.0; 2], [2.0; 2], 2.0)]);
        s.solid(name, None);
        let replace = Operation::ReplaceBodies {
            bodies: vec![body],
            with: geometry(s.file(&[]), Frame::Body),
        };
        let candidate = stage(&editor, replace).expect("a candidate");
        assert!(candidate.report().is_acceptable());
        let bodies = candidate.model().inventory().expect("an inventory").bodies;
        assert_eq!(bodies[0].name, name);
    }
}

/// PV-REPAIR-4.4: what a file from outside has always had is told, and does not keep it out.
#[test]
fn a_defect_of_a_given_file_is_a_warning() {
    let fused = sealed();
    let editor = open(&fused.step);
    // Cut around its outside alone, the seal becomes a tub with a floor of no thickness.
    let split = Operation::Split {
        body: fused.body,
        edges: edges_at(editor.model(), |p| {
            let on_outline = |v: f64, from: f64, to: f64| ((v - from) * (v - to)).abs() < 1e-9;
            (p[2] - 4.0).abs() < 1e-9 && on_outline(p[0], 2.0, 28.0) && on_outline(p[1], 2.0, 18.0)
        }),
        names: Vec::new(),
    };
    let tub = stage(&editor, split).expect("a candidate");
    let crossing = |c: &Candidate| c.report().state(CheckKind::Crossing);
    assert_eq!(crossing(&tub), Some(State::Failed), "the edit made it");
    let bytes = Arc::clone(tub.model().bytes());

    let mut editor = Editor::open(Arc::clone(&bytes), ModelFormat::Step).expect("reads");
    let same = Operation::ReplaceModel {
        bytes: Arc::clone(&bytes),
        format: ModelFormat::Step,
    };
    let candidate = stage(&editor, same).expect("a candidate");
    assert_eq!(crossing(&candidate), Some(State::Warning));
    assert!(candidate.report().is_acceptable());
    let bodies: Vec<u64> = candidate.report().bodies.clone();
    let taken = bodies.iter().map(|b| {
        let step = editor.model().step_of(&[Feature::Body(*b)]);
        (*b, step.expect("a file"))
    });
    let states: Vec<_> = taken
        .map(|(body, step)| {
            let back = Operation::ReplaceBodies {
                bodies: vec![body],
                with: geometry(step, Frame::Model),
            };
            let candidate = stage(&editor, back).expect("a candidate");
            assert!(candidate.report().is_acceptable());
            crossing(&candidate)
        })
        .collect();
    assert!(states.contains(&Some(State::Warning)), "{states:?}");
    editor.accept(candidate).expect("accepted");

    // A side that faces the wrong way, and one that cannot be drawn.
    let whole = housing(true, &[]);
    let line = |id: u64| {
        let start = format!("#{id}=");
        let found = whole.step.lines().find(|l| l.starts_with(&start));
        found.expect("a line")
    };
    let side = line(whole.side);
    let bound = side.split(['#', ')']).nth(2).expect("a bound");
    let bound = line(bound.parse().expect("a number"));
    let turned = whole.step.replace(bound, &bound.replace(".T.", ".F."));
    for (step, kind) in [
        (turned, CheckKind::Orientation),
        (undrawable(&whole.step, whole.side), CheckKind::Drawn),
    ] {
        let given = Operation::ReplaceModel {
            bytes: Arc::new(step.into_bytes()),
            format: ModelFormat::Step,
        };
        let candidate = stage(&open(&whole.step), given).expect("a candidate");
        let report = candidate.report();
        assert_eq!(report.state(kind), Some(State::Warning), "{report:#?}");
        assert!(report.is_acceptable());
    }
}

/// PV-REPAIR-3.4: which loop is a hole of which does not depend on where a loop starts.
#[test]
fn loops_in_one_plane_are_nested_by_what_they_enclose() {
    // A tube with thin walls whose outline starts in the middle of a side.
    let mut s = Solid::new();
    let (inner, height) = (([-4.8, -4.8], [4.8, 4.8]), [0.0, 5.0]);
    let outline = |z: f64| {
        let corners = [
            [0.0, 5.0],
            [-5.0, 5.0],
            [-5.0, -5.0],
            [5.0, -5.0],
            [5.0, 5.0],
        ];
        corners.map(|[x, y]| [x, y, z]).to_vec()
    };
    let hole = |z: f64| turned(square(inner.0, inner.1, z));
    let end = s.face(UP, &[outline(5.0), hole(5.0)]);
    s.face(
        [0.0, 0.0, -1.0],
        &[0.0]
            .map(outline)
            .map(turned)
            .into_iter()
            .chain([turned(hole(0.0))])
            .collect::<Vec<_>>(),
    );
    let (low, high) = (outline(0.0), outline(5.0));
    let normals = [[0.0, 1.0], [-1.0, 0.0], [0.0, -1.0], [1.0, 0.0], [0.0, 1.0]];
    for (k, [x, y]) in normals.into_iter().enumerate() {
        let next = (k + 1) % 5;
        s.face([x, y, 0.0], &[vec![low[k], low[next], high[next], high[k]]]);
    }
    s.sides(inner.0, inner.1, height, true);
    let tube = s.solid("tube", None);
    let editor = open(&s.file(&[]));
    let close = |faces: Vec<u64>| Operation::Close {
        faces,
        edges: Vec::new(),
    };
    let candidate = stage(&editor, close(vec![end])).expect("a candidate");
    assert!(
        candidate.report().is_acceptable(),
        "{:#?}",
        candidate.report().checks
    );
    assert_eq!(candidate.changed().len(), 1);
    let is = volume(candidate.model(), tube).expect("a volume");
    assert!((is - 5.0 * (100.0 - 9.6 * 9.6)).abs() < 1e-9, "{is}");

    // A post in the middle of a ring, both on one plate and of one height.
    let mut s = Solid::new();
    block(&mut s, [0.0; 3], [20.0, 20.0, 2.0]);
    let (ring, room, post) = (
        ([2.0; 2], [18.0; 2]),
        ([4.0; 2], [16.0; 2]),
        ([8.0; 2], [12.0; 2]),
    );
    let around = |(a, b): ([f64; 2], [f64; 2]), z: f64| square(a, b, z);
    s.face(
        UP,
        &[square([0.0; 2], [20.0; 2], 2.0), turned(around(ring, 2.0))],
    );
    s.face(UP, &[around(room, 2.0), turned(around(post, 2.0))]);
    s.sides(ring.0, ring.1, [2.0, 5.0], false);
    s.sides(room.0, room.1, [2.0, 5.0], true);
    s.sides(post.0, post.1, [2.0, 5.0], false);
    let tops = vec![
        s.face(UP, &[around(ring, 5.0), turned(around(room, 5.0))]),
        s.face(UP, &[around(post, 5.0)]),
    ];
    let body = s.solid("ring and post", None);
    let editor = open(&s.file(&[]));
    let candidate = stage(&editor, close(tops)).expect("a candidate");
    assert!(
        candidate.report().is_acceptable(),
        "{:#?}",
        candidate.report().checks
    );
    assert_eq!(candidate.changed().len(), 2);
    let is = volume(candidate.model(), body);
    let was = volume(editor.model(), body);
    assert!(
        is.zip(was).is_some_and(|(a, b)| (a - b).abs() < 1e-9),
        "{is:?} {was:?}"
    );
}

/// PV-REPAIR-3.3
#[test]
fn a_hidden_part_goes_with_the_note_that_hides_it() {
    let broken = housing(false, &[]);
    let styled: Vec<&str> = (broken.step.lines())
        .filter(|l| l.contains("=STYLED_ITEM("))
        .collect();
    let name = |l: &str| l.split_once('=').expect("an entity").0.to_owned();
    let hidden: Vec<String> = styled.iter().map(|l| name(l)).collect();
    let notes = format!(
        "#9001=INVISIBILITY(({}));\n#9002=INVISIBILITY(({}));\n\
         #9003=CONTEXT_DEPENDENT_OVER_RIDING_STYLED_ITEM('',(#9004),#{},{},(#2));\n\
         #9004=PRESENTATION_STYLE_ASSIGNMENT((NULL_STYLE(.NULL.)));\nENDSEC;\nEND-ISO",
        hidden[0],
        hidden.join(","),
        broken.body,
        hidden[0],
    );
    let editor = open(&broken.step.replace("ENDSEC;\nEND-ISO", &notes));
    let mut s = Solid::new();
    block(&mut s, [0.0; 3], [2.0; 3]);
    s.face(UP, &[square([0.0; 2], [2.0; 2], 2.0)]);
    s.solid("other", None);
    let replace = Operation::ReplaceBodies {
        bodies: vec![broken.body],
        with: geometry(s.file(&[]), Frame::Body),
    };
    let candidate = stage(&editor, replace).expect("a candidate");
    assert!(candidate.report().is_acceptable());
    let text = String::from_utf8(candidate.model().bytes().to_vec()).expect("text");
    assert!(text.contains(&format!("#9002=INVISIBILITY(({}));", hidden[1])));
    assert!(!text.contains("#9001=") && !text.contains("#9003=") && !text.contains("#9004="));
    let peg = editor.model().step_of(&[Feature::Body(broken.peg)]);
    assert_eq!(unknown(&peg.expect("a file")), [""; 0]);
}

/// PV-REPAIR-3.5
#[test]
fn a_wall_of_a_void_takes_a_patch() {
    let mut s = Solid::new();
    block(&mut s, [0.0; 3], [10.0; 3]);
    s.face(UP, &[square([0.0; 2], [10.0; 2], 10.0)]);
    block(&mut s, [3.0; 3], [7.0; 3]);
    let wall = s.face(UP, &[square([3.0; 2], [7.0; 2], 7.0)]);
    let body = s.hollow("cheese", 6);
    let editor = open(&s.file(&[]));
    assert_eq!(volume(editor.model(), body).map(f64::round), Some(936.0));
    let taken = editor
        .model()
        .step_of(&[Feature::Face(wall)])
        .expect("a file");
    let patch = Operation::Patch {
        faces: vec![wall],
        edges: Vec::new(),
        with: geometry(taken, Frame::Model),
    };
    let candidate = stage(&editor, patch).expect("a candidate");
    let report = candidate.report();
    assert!(report.is_acceptable(), "{:#?}", report.checks);
    assert_eq!(volume(candidate.model(), body).map(f64::round), Some(936.0));
}

/// PV-REPAIR-3.7
#[test]
fn bodies_of_an_assembly_come_in_where_it_puts_them() {
    let two = |places: &[[f64; 3]]| {
        let mut s = Solid::new();
        for name in ["one", "other"] {
            block(&mut s, [0.0; 3], [2.0, 1.0, 1.0]);
            s.face(UP, &[square([0.0; 2], [2.0, 1.0], 1.0)]);
            s.solid(name, None);
        }
        s.apart(places)
    };
    let given = two(&[[0.0; 3], [10.0, 0.0, 3.0]]);
    let shown = Model::read(given.clone().into_bytes(), ModelFormat::Step).expect("reads");
    let shown = shown.inventory().expect("an inventory").totals.bounds;
    assert_eq!(shown, ([-1.0, 0.0, 0.0], [10.0, 2.0, 4.0]));
    // Into a file that is not placed, and into one that is.
    for places in [&[][..], &[[5.0, 5.0, 5.0]]] {
        let broken = housing(true, places);
        let editor = open(&broken.step);
        for frame in [Frame::Model, Frame::Body] {
            let replace = Operation::ReplaceBodies {
                bodies: vec![broken.body, broken.peg],
                with: geometry(given.clone(), frame),
            };
            let candidate = stage(&editor, replace).expect("a candidate");
            assert!(candidate.report().is_acceptable());
            let is = candidate.model().inventory().expect("an inventory");
            assert_eq!(is.bodies.len(), 2);
            if frame == Frame::Model || places.is_empty() {
                let off =
                    |a: [f64; 3], b: [f64; 3]| (0..3).map(|k| (a[k] - b[k]).abs()).sum::<f64>();
                let bounds = is.totals.bounds;
                assert!(
                    off(bounds.0, shown.0) + off(bounds.1, shown.1) < 1e-9,
                    "{bounds:?}"
                );
            }
        }
    }
    // Two that stand apart and have a direction in common cannot both be moved.
    let up = "=DIRECTION('',(0.0,0.0,1.0));";
    let (one, other) = given.split_once("'one'").expect("the first body");
    let last = |text: &str| {
        let line = text
            .lines()
            .rfind(|l| l.ends_with(up))
            .expect("a direction");
        line.trim_end_matches(up).to_owned()
    };
    let body = other.split_once("'other'").expect("the second body").0;
    let (kept, shared) = (last(one), last(body));
    let given = given.replace(&format!("{shared},"), &format!("{kept},"));
    let editor = open(&housing(true, &[]).step);
    let replace = Operation::ReplaceBodies {
        bodies: vec![editor.model().inventory().expect("an inventory").bodies[0].id],
        with: geometry(given, Frame::Model),
    };
    let refused = stage(&editor, replace);
    assert!(
        matches!(&refused, Err(EditError::Unsupported(why)) if why.to_string().contains(&kept)),
        "{refused:?}"
    );
    // One body in two places is not one body of the target.
    let mut s = Solid::new();
    block(&mut s, [0.0; 3], [1.0; 3]);
    s.face(UP, &[square([0.0; 2], [1.0; 2], 1.0)]);
    let twice = s.solid("twice", None);
    let editor = open(&housing(true, &[]).step);
    let replace = Operation::ReplaceBodies {
        bodies: vec![editor.model().inventory().expect("an inventory").bodies[0].id],
        with: geometry(s.file(&[[0.0; 3], [5.0, 0.0, 0.0]]), Frame::Model),
    };
    let refused = stage(&editor, replace);
    assert!(
        matches!(&refused, Err(EditError::Unsupported(Obstacle::SeveralPlaces { body })) if *body == twice),
        "{refused:?}"
    );
}

/// PV-REPAIR-2.4, PV-REPAIR-3.4
#[test]
fn holes_that_touch_in_a_corner_are_two() {
    let mut s = Solid::new();
    // A cube whose top is four faces that meet in the middle.
    let c = square([0.0; 2], [2.0; 2], 0.0);
    let normals = [[0.0, -1.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]];
    for (k, [x, y]) in normals.into_iter().enumerate() {
        let (a, b) = (c[k], c[(k + 1) % 4]);
        let up = |[x, y, _]: [f64; 3]| [x, y, 2.0];
        let middle = [f64::midpoint(a[0], b[0]), f64::midpoint(a[1], b[1]), 2.0];
        s.face([x, y, 0.0], &[vec![a, b, up(b), middle, up(a)]]);
    }
    s.face([0.0, 0.0, -1.0], &[turned(c)]);
    let mut top = Vec::new();
    // The far one first, so that its edges in the middle have lower numbers.
    for [x, y] in [[1.0, 1.0], [0.0, 1.0], [0.0, 0.0], [1.0, 0.0]] {
        top.push(s.face(UP, &[square([x, y], [x + 1.0, y + 1.0], 2.0)]));
    }
    let body = s.solid("cube", None);
    let editor = open(&s.file(&[]));
    let source = editor.model().source().expect("exact geometry");
    let shell = source.bodies()[&body].shells[0];
    for pair in [[top[0], top[2]], [top[1], top[3]]] {
        let loops = source.open_loops_without(shell, &pair.into());
        let sizes: Vec<_> = loops.iter().map(|l| (l.is_closed, l.edges.len())).collect();
        assert_eq!(sizes, [(true, 4), (true, 4)]);
        for open in loops {
            let own: BTreeSet<u64> = open.edges.iter().map(|e| e.edge).collect();
            let is_one = |f: &u64| {
                let face = source.faces()[f].edges().map(|e| e.edge);
                face.collect::<BTreeSet<u64>>() == own
            };
            assert!(pair.iter().any(is_one));
        }
        let close = Operation::Close {
            faces: pair.to_vec(),
            edges: Vec::new(),
        };
        let candidate = stage(&editor, close).expect("a candidate");
        assert!(candidate.report().is_acceptable());
        assert_eq!(candidate.changed().len(), 2);
        let is = volume(candidate.model(), body).expect("a volume");
        assert!((is - 8.0).abs() < 1e-9, "{is}");
    }
}

/// PV-REPAIR-2.2: a face without a width is not a hole, not a plate and nothing to repair.
#[test]
fn a_sliver_is_drawn_as_nothing() {
    let mut s = Solid::new();
    s.face(UP, &[square([0.0; 2], [5.0, 3.0], 1.0)]);
    let edge = [[5.0, 0.0, 1.0], [0.0, 0.0, 1.0]];
    let sliver = s.sliver([0.0, -1.0, 0.0], edge, [2.5, 0.0, 0.996]);
    block(&mut s, [0.0; 3], [5.0, 3.0, 1.0]);
    let body = s.solid("block", None);
    let step = s.file(&[]);
    let model = Model::read(step.clone().into_bytes(), ModelFormat::Step).expect("reads");
    let inventory = model.inventory().expect("an inventory");
    assert_eq!(inventory.totals.bounds, ([0.0; 3], [5.0, 3.0, 1.0]));
    let is = volume(&model, body).expect("a volume");
    assert!((is - 15.0).abs() < 1e-2, "{is}");
    assert_eq!(inventory.findings, []);
    let source = model.source().expect("exact geometry");
    assert_eq!(source.triangles(sliver).expect("triangles").len(), 0);
    let shown = model.meshes().expect("triangles");
    let points = shown.meshes.iter().flat_map(|m| &m.positions);
    let highest = points.map(|p| p[2]).fold(0.0, f32::max);
    assert!(highest <= 1.0, "{highest}");
    let same = Operation::ReplaceModel {
        bytes: Arc::new(step.into_bytes()),
        format: ModelFormat::Step,
    };
    let editor = open(&housing(true, &[]).step);
    let candidate = stage(&editor, same).expect("a candidate");
    for kind in [CheckKind::Drawn, CheckKind::Crossing, CheckKind::Watertight] {
        assert_eq!(
            candidate.report().state(kind),
            Some(State::Passed),
            "{kind:?}"
        );
    }
}

/// PV-REPAIR-2.7
#[test]
fn a_file_of_triangles_in_another_unit_is_edited_in_it() {
    let stl = |size: f64| {
        format!(
            "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex {size} 0 0\nvertex 0 1 0\nendloop\n\
             endfacet\nendsolid t\n"
        )
    };
    let options = ReadOptions {
        stl_unit_mm: 25.4,
        ..ReadOptions::default()
    };
    let model =
        Model::read_with(stl(1.0).into_bytes(), ModelFormat::Unknown, options).expect("reads");
    let width = |model: &Model| model.inventory().expect("an inventory").totals.bounds.1[0];
    assert_eq!(model.format(), ModelFormat::Stl);
    assert!((width(&model) - 25.4).abs() < 1e-5);
    let editor = Editor::from(model);
    let bytes = Arc::new(stl(2.0).into_bytes());
    let replace = Operation::ReplaceModel {
        bytes,
        format: ModelFormat::Stl,
    };
    let other = stage(&editor, replace).expect("a candidate");
    assert!((width(other.model()) - 50.8).abs() < 1e-5);
}

/// PV-REPAIR-3.9: the reasons that a person reads are those of before.
#[test]
fn a_reason_reads_as_a_sentence() {
    let twice = Obstacle::StillUsed {
        by: 7,
        entity: "PRODUCT".into(),
    };
    for (reason, text) in [
        (
            EditError::Unsupported(twice),
            "#7 PRODUCT still needs what would be removed",
        ),
        (
            EditError::Boundary {
                reason: Mismatch::PatchEdge { edge: 4 },
                edges: vec![9],
                gap_mm: Some(0.5),
            },
            "edge #4 of the patch meets no edge of the hole; the nearest one is named: #9 (0.5000 mm apart)",
        ),
        (
            EditError::Ambiguous {
                reason: Missing::Target,
                candidates: vec![vec![1, 2]],
            },
            "name what to change; possible: #1, #2",
        ),
    ] {
        assert_eq!(reason.to_string(), text);
    }
}

#[cfg(feature = "serde")]
mod saved {
    use pcb_scene3d::edit::{Fetched, Inventory, Mapping, Report};
    use pcb_scene3d::step::source::{Curve, Edge, Face};
    use serde::Serialize;
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    use super::*;

    /// The JSON of a value, after it was read back from it.
    fn json_of<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) -> Value {
        let text = serde_json::to_string(value).expect("writes");
        assert_eq!(&serde_json::from_str::<T>(&text).expect("reads"), value);
        serde_json::from_str(&text).expect("JSON")
    }

    /// PV-REPAIR-2.8
    #[test]
    fn what_a_model_holds_has_stable_names() {
        let step = include_bytes!("step-models/dimpled-tab.step");
        let model = Model::read(step.to_vec(), ModelFormat::Step).expect("reads");
        let inventory: Inventory = model.inventory().expect("an inventory");
        let json = json_of(&inventory);
        assert_eq!(json["bodies"][0]["kind"], "solid");
        assert_eq!(json["revision"], model.revision().to_string());
        let body = Feature::Body(inventory.bodies[0].id);
        let fetched: Fetched = model.fetch(&[body], 0, usize::MAX).expect("fetches");
        json_of(&fetched);

        let broken = open(&housing(false, &[]).step);
        let json = json_of(&broken.model().inventory().expect("an inventory"));
        let finding = &json["findings"][0];
        assert_eq!(finding["kind"], "missing_face");
        assert_eq!(FindingKind::MissingFace.name(), "missing_face");
        assert!(
            finding["features"][0]
                .as_str()
                .expect("text")
                .starts_with("edge #")
        );

        let frame = pcb_scene3d::step::source::Frame {
            origin: [1.0, 2.0, 3.0],
            axis: [0.0, 0.0, 1.0],
            reference: [1.0, 0.0, 0.0],
        };
        let at = json!({"origin": [1.0, 2.0, 3.0], "axis": [0.0, 0.0, 1.0], "reference": [1.0, 0.0, 0.0]});
        assert_eq!(
            json_of(&Surface::Plane { frame }),
            json!({"kind": "plane", "frame": at})
        );
        let round = Surface::Cylinder { frame, radius: 1.5 };
        assert_eq!(
            json_of(&round),
            json!({"kind": "cylinder", "frame": at, "radius": 1.5})
        );
        let other = json!({"kind": "other", "name": "B_SPLINE_SURFACE"});
        assert_eq!(
            json_of(&Surface::Other {
                name: "B_SPLINE_SURFACE".into()
            }),
            other
        );
        assert_eq!(json_of(&Curve::Line), json!({"kind": "line"}));
    }

    /// PV-REPAIR-2.8: texts from the version whose `Plane` and `Other` had no field names.
    #[test]
    fn what_was_saved_before_still_reads_and_is_written_the_same() {
        fn same<T: Serialize + DeserializeOwned>(text: &str) -> T {
            let value = serde_json::from_str(text).expect("reads");
            assert_eq!(serde_json::to_string(&value).expect("writes"), text);
            value
        }
        let face: Face = same(
            r#"{"shell":16,"surface":{"kind":"plane","frame":{"origin":[-1.65,1.45,0.0],"axis":[1.0,-2.22044604925e-16,0.0],"reference":[-2.22044604925e-16,-1.0,0.0]}},"is_along_normal":false,"loops":[{"is_outer":false,"edges":[{"edge":47,"forward":true},{"edge":39,"forward":true},{"edge":31,"forward":false},{"edge":21,"forward":true}]}],"color":[0.824,0.82,0.781,1.0]}"#,
        );
        let Surface::Plane { frame } = face.surface else {
            panic!("{:?}", face.surface);
        };
        assert_eq!(frame.origin, [-1.65, 1.45, 0.0]);
        let edge: Edge = same(
            r#"{"ends":[[3.981110350076,3.025,2.56],[3.903416661932,3.125,2.66]],"vertices":[2116,2144],"curve":{"kind":"other","name":"ELLIPSE"}}"#,
        );
        assert!(matches!(edge.curve, Curve::Other { name } if name == "ELLIPSE"));
        let other: Surface = same(r#"{"kind":"other","name":"B_SPLINE_SURFACE_WITH_KNOTS"}"#);
        assert!(matches!(other, Surface::Other { name } if name == "B_SPLINE_SURFACE_WITH_KNOTS"));
    }

    /// PV-REPAIR-2.8
    #[test]
    fn the_name_of_a_kind_is_the_one_it_is_saved_by() {
        fn same<T: Serialize>(kind: T, name: &str) {
            assert_eq!(serde_json::to_value(kind).expect("writes"), name);
        }
        for kind in [BodyKind::Solid, BodyKind::Surface, BodyKind::Triangles] {
            same(kind, kind.name());
        }
        for kind in [
            FindingKind::MissingFace,
            FindingKind::OpenBoundary,
            FindingKind::Unsewn,
            FindingKind::Opening,
            FindingKind::NotDrawn,
            FindingKind::Unresolved,
            FindingKind::Turned,
            FindingKind::Branching,
        ] {
            same(kind, kind.name());
        }
        for kind in [
            CheckKind::Reimport,
            CheckKind::Unrelated,
            CheckKind::Closed,
            CheckKind::Orientation,
            CheckKind::Drawn,
            CheckKind::Watertight,
            CheckKind::Crossing,
            CheckKind::Overlap,
            CheckKind::Volume,
            CheckKind::Size,
            CheckKind::Remarks,
        ] {
            same(kind, kind.name());
        }
        for state in [
            State::Passed,
            State::Warning,
            State::Failed,
            State::NotChecked,
        ] {
            same(state, state.name());
        }
    }

    /// PV-REPAIR-4.6
    #[test]
    fn what_an_edit_did_has_stable_names() {
        let broken = housing(false, &[]);
        let editor = open(&broken.step);
        let close = Operation::Close {
            faces: Vec::new(),
            edges: hole(editor.model()),
        };
        let candidate = stage(&editor, close).expect("a candidate");
        let json = json_of::<Report>(candidate.report());
        assert_eq!(
            (&json["checks"][0]["kind"], &json["checks"][0]["state"]),
            (&json!("reimport"), &json!("passed"))
        );
        assert_eq!(json["inferred"][0]["kind"], "plane");
        let mapping = candidate.mapping();
        let json = json_of::<Mapping>(mapping);
        let kept = mapping
            .iter()
            .find(|(_, fate)| **fate == Fate::Kept)
            .expect("some are kept")
            .0;
        assert_eq!(json[kept.to_string()], json!({"kind": "kept"}));
        let face = Feature::Face(3);
        for (fate, features) in [
            (Fate::Matched(face), json!(["face #3"])),
            (
                Fate::Replaced(vec![face, Feature::Edge(4)]),
                json!(["face #3", "edge #4"]),
            ),
        ] {
            assert_eq!(
                json_of(&fate),
                json!({"kind": fate.name(), "features": features})
            );
        }
        let wrong = serde_json::from_value::<Fate>(json!({"kind": "matched"}));
        assert!(wrong.is_err(), "{wrong:?}");
    }

    /// PV-REPAIR-3.9
    #[test]
    fn a_refused_edit_has_a_stable_reason() {
        let nearest = EditError::Boundary {
            reason: Mismatch::PatchEdge { edge: 4 },
            edges: vec![9],
            gap_mm: Some(0.5),
        };
        let json = json!({"kind": "boundary", "details":
            {"reason": {"kind": "patch_edge", "edge": 4}, "edges": [9], "gap_mm": 0.5}});
        assert_eq!(json_of(&nearest), json);
        let json = json_of(&EditError::Unsupported(Obstacle::Voids));
        assert_eq!(
            json,
            json!({"kind": "unsupported", "details": {"kind": "voids"}})
        );
        assert_eq!(json_of(&EditError::Cancelled), json!({"kind": "cancelled"}));
        let damaged = EditError::Damaged(ModelError::DamagedAt { line: 7 });
        assert_eq!(
            json_of(&damaged),
            json!({"kind": "damaged", "details": "damaged at line 7"})
        );
        json_of(&EditError::NotFound(vec![Feature::Body(1)]));
    }
}
