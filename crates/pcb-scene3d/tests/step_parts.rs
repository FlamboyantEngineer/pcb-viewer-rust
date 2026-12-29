//! Telling the parts of a one-piece STEP model apart, and colouring them.
#![cfg(feature = "step")]

use ecad_model::board::ModelFormat;
use pcb_scene3d::loaders::ModelError;
use pcb_scene3d::refine::pieces;
use pcb_scene3d::step::{self, RecolorError, StepPart, TOLERANCE_MM};

#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/solid.rs"]
mod solid;
#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/text.rs"]
mod text;
use solid::{Solid, square, turned};
use text::{parse, parts, recolor};

/// A block with a post on its top, a pocket in its top, and below a pin that straddles a step.
fn part() -> String {
    let mut s = Solid::new();
    let up = [0.0, 0.0, 1.0];
    let down = [0.0, 0.0, -1.0];
    let (post, pocket) = (([0.5, 0.5], [1.0, 1.0]), ([2.0, 2.0], [3.5, 3.5]));
    s.face(
        up,
        &[
            square([0.0, 0.0], [4.0, 4.0], 2.0),
            turned(square(post.0, post.1, 2.0)),
            turned(square(pocket.0, pocket.1, 2.0)),
        ],
    );
    s.sides(post.0, post.1, [2.0, 3.0], false);
    s.face(up, &[square(post.0, post.1, 3.0)]);
    s.sides(pocket.0, pocket.1, [1.0, 2.0], true);
    s.face(up, &[square(pocket.0, pocket.1, 1.0)]);
    // Below, the block is at 0 left of x = 2 and at 0.5 right of it.
    let at =
        |points: &[[f64; 2]], z: f64| points.iter().map(|p| [p[0], p[1], z]).collect::<Vec<_>>();
    let left = [
        [0.0, 0.0],
        [2.0, 0.0],
        [2.0, 1.7],
        [1.7, 1.7],
        [1.7, 2.3],
        [2.0, 2.3],
        [2.0, 4.0],
        [0.0, 4.0],
    ];
    let right = [
        [2.0, 0.0],
        [4.0, 0.0],
        [4.0, 4.0],
        [2.0, 4.0],
        [2.0, 2.3],
        [2.3, 2.3],
        [2.3, 1.7],
        [2.0, 1.7],
    ];
    s.face(down, &[turned(at(&left, 0.0))]);
    s.face(down, &[turned(at(&right, 0.5))]);
    for (y0, y1) in [(0.0, 1.7), (2.3, 4.0)] {
        s.face(
            [1.0, 0.0, 0.0],
            &[vec![
                [2.0, y0, 0.0],
                [2.0, y1, 0.0],
                [2.0, y1, 0.5],
                [2.0, y0, 0.5],
            ]],
        );
    }
    // Front and back of the block follow the step.
    let front = |y: f64| {
        [
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 0.5],
            [4.0, 0.5],
            [4.0, 2.0],
            [0.0, 2.0],
        ]
        .map(|[x, z]| [x, y, z])
        .to_vec()
    };
    s.face([0.0, -1.0, 0.0], &[front(0.0)]);
    s.face([0.0, 1.0, 0.0], &[turned(front(4.0))]);
    s.face(
        [-1.0, 0.0, 0.0],
        &[vec![
            [0.0, 4.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 2.0],
            [0.0, 4.0, 2.0],
        ]],
    );
    s.face(
        [1.0, 0.0, 0.0],
        &[vec![
            [4.0, 0.0, 0.5],
            [4.0, 4.0, 0.5],
            [4.0, 4.0, 2.0],
            [4.0, 0.0, 2.0],
        ]],
    );
    // The pin.
    let side = |y: f64| {
        [
            [1.7, -3.0],
            [2.3, -3.0],
            [2.3, 0.5],
            [2.0, 0.5],
            [2.0, 0.0],
            [1.7, 0.0],
        ]
        .map(|[x, z]| [x, y, z])
        .to_vec()
    };
    s.face([0.0, -1.0, 0.0], &[side(1.7)]);
    s.face([0.0, 1.0, 0.0], &[turned(side(2.3))]);
    s.face(
        [-1.0, 0.0, 0.0],
        &[vec![
            [1.7, 2.3, -3.0],
            [1.7, 1.7, -3.0],
            [1.7, 1.7, 0.0],
            [1.7, 2.3, 0.0],
        ]],
    );
    s.face(
        [1.0, 0.0, 0.0],
        &[vec![
            [2.3, 1.7, -3.0],
            [2.3, 2.3, -3.0],
            [2.3, 2.3, 0.5],
            [2.3, 1.7, 0.5],
        ]],
    );
    s.face(down, &[turned(square([1.7, 1.7], [2.3, 2.3], -3.0))]);
    s.step()
}

fn bounds(p: &StepPart) -> [[f32; 3]; 2] {
    let start = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    p.mesh.positions.iter().fold(start, |[lo, hi], q| {
        [
            [0, 1, 2].map(|k| lo[k].min(q[k])),
            [0, 1, 2].map(|k| hi[k].max(q[k])),
        ]
    })
}

#[test]
fn pins_come_apart_from_the_body_and_pockets_do_not() {
    let list = parts(&part()).expect("reads");
    let ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["1", "1.1", "1.2"]);
    assert_eq!(list[0].name, "it\u{2019}s; a part");
    assert_eq!(bounds(&list[0]), [[0.0; 3], [4.0, 4.0, 2.0]]);
    assert_eq!(bounds(&list[1]), [[0.5, 0.5, 2.0], [1.0, 1.0, 3.0]]);
    assert_eq!(bounds(&list[2]), [[1.7, 1.7, -3.0], [2.3, 2.3, 0.5]]);
    assert!(list.iter().all(|p| p.color.is_none()));
}

#[test]
fn colours_go_into_the_file() {
    let text = part();
    let list = parts(&text).expect("reads");
    let (black, gray, clear) = (
        [0.1, 0.1, 0.1, 1.0],
        [0.6, 0.6, 0.6, 1.0],
        [0.2, 0.4, 0.8, 0.5],
    );
    let colored = recolor(&text, &[(&list[0], black), (&list[2], gray)]).expect("colours");
    assert_eq!(colored.matches("STYLED_ITEM").count(), list_faces(&colored));
    let now = parts(&colored).expect("reads");
    let colors: Vec<_> = now.iter().map(|p| p.color).collect();
    assert_eq!(colors, [Some(black), None, Some(gray)]);
    assert_eq!(parse(&colored).expect("reads").meshes.len(), 3);
    // Everything of the original is still there, in its order.
    let mut rest = colored.as_str();
    for line in text.lines() {
        let at = rest.find(line).unwrap_or_else(|| panic!("{line} is gone"));
        rest = &rest[at + line.len()..];
    }
    // A second colour replaces the first instead of adding a second style to a face.
    let again = recolor(&colored, &[(&now[2], clear)]).expect("colours");
    assert_eq!(
        again.matches("=STYLED_ITEM").count(),
        colored.matches("=STYLED_ITEM").count()
    );
    let color = parts(&again).expect("reads")[2].color;
    assert_eq!(color, Some(clear));
    assert!(recolor("nonsense", &[]).is_none());
}

/// How many faces the added styles are for.
fn list_faces(text: &str) -> usize {
    let faces: std::collections::HashSet<&str> = text
        .lines()
        .filter(|l| l.contains("=STYLED_ITEM"))
        .filter_map(|l| l.rsplit(',').next())
        .collect();
    faces.len()
}

/// PV-MOD-3.12
#[test]
fn a_file_in_an_old_alphabet_keeps_its_bytes_when_it_is_coloured() {
    // 0xE4 is ä in ISO 8859-1, and not UTF-8.
    let latin = |text: &str| -> Vec<u8> {
        let text = text.replace("it''s; a part", "Geh~use");
        let byte = |b: u8| if b == b'~' { 0xe4 } else { b };
        text.bytes().map(byte).collect()
    };
    let file = latin(&part());
    let list = step::parts(&file).expect("reads");
    assert_eq!(list[0].name, "Geh\u{e4}use");
    let red = [1.0, 0.0, 0.0, 1.0];
    let colored = step::recolor(&file, &[(&list[0], red)]).expect("colours");
    let count = |bytes: &[u8]| bytes.split(|b| *b == 0xe4).count() - 1;
    assert!(count(&file) > 0);
    assert_eq!(count(&colored), count(&file));
    assert!(!colored.windows(3).any(|w| w == "\u{fffd}".as_bytes()));
    let now = step::parts(&colored).expect("reads");
    assert_eq!(
        (now[0].name.as_str(), now[0].color),
        ("Geh\u{e4}use", Some(red))
    );
}

/// PV-MOD-3.4
#[test]
fn a_file_or_a_colour_that_is_refused_has_a_reason() {
    let text = part();
    let empty = "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1=CARTESIAN_POINT('',(0.,0.,0.));\n\
                 ENDSEC;\nEND-ISO-10303-21;\n";
    let of = |text: &str| step::parts(text.as_bytes());
    assert_eq!(of(empty), Err(ModelError::Empty));
    assert_eq!(of("a letter"), Err(ModelError::Damaged));
    assert_eq!(
        step::read(empty.as_bytes(), TOLERANCE_MM),
        Err(ModelError::Empty)
    );
    let list = of(&text).expect("reads");
    let recolor = |text: &str, color| step::recolor(text.as_bytes(), &[(&list[1], color)]);
    assert_eq!(
        recolor("", [1.0; 4]),
        Err(RecolorError::Model(ModelError::Damaged))
    );
    assert_eq!(recolor(empty, [1.0; 4]), Err(RecolorError::NoShape));
    let infinite = recolor(&text, [f32::INFINITY; 4]).expect_err("no number");
    assert_eq!(infinite, RecolorError::NotFinite("1.1".into()));
}

/// PV-MOD-3.13
#[test]
fn a_face_by_its_general_name_belongs_to_the_same_part() {
    let text = part();
    let general = text.replace("ADVANCED_FACE", "FACE_SURFACE");
    assert_ne!(general, text);
    assert_eq!(
        parts(&general).expect("reads"),
        parts(&text).expect("reads")
    );
}

/// PV-MOD-3.11
#[test]
fn a_second_data_section_is_read_and_coloured() {
    let text = part();
    let list = parts(&text).expect("reads");
    // Between two statements halfway.
    let at = text.len() / 2;
    let at = at + text[at..].find(";\n").expect("a statement") + 2;
    let two = format!("{}ENDSEC;\nDATA;\n{}", &text[..at], &text[at..]);
    assert_eq!(parts(&two).expect("reads"), list);
    let black = [0.0, 0.0, 0.0, 1.0];
    let colored = recolor(&two, &[(&list[0], black)]).expect("colours");
    assert_eq!(colored.matches("ENDSEC;").count(), 3);
    assert_eq!(parts(&colored).expect("reads")[0].color, Some(black));
}

/// PV-MOD-3.14
#[test]
fn an_exponent_may_be_a_small_letter() {
    let text = part();
    let small = text.replace("(1.0,0.0,0.0)", "(10.e-1,0.0E0,0.e0)");
    assert!(small.contains("10.e-1"));
    assert_eq!(parts(&small).expect("reads"), parts(&text).expect("reads"));
}

/// PV-REFINE-5.1: the pieces are named and numbered as the parts are, also around a void.
#[test]
fn pieces_of_a_step_file_are_its_parts() {
    let up = [0.0, 0.0, 1.0];
    let block = |s: &mut Solid, lo: f64, hi: f64| {
        s.face([0.0, 0.0, -1.0], &[turned(square([lo; 2], [hi; 2], lo))]);
        s.sides([lo; 2], [hi; 2], [lo, hi], false);
    };
    let mut s = Solid::new();
    block(&mut s, 0.0, 10.0);
    let post = square([1.0; 2], [2.0; 2], 10.0);
    s.face(up, &[square([0.0; 2], [10.0; 2], 10.0), turned(post)]);
    s.sides([1.0; 2], [2.0; 2], [10.0, 12.0], false);
    s.face(up, &[square([1.0; 2], [2.0; 2], 12.0)]);
    block(&mut s, 3.0, 7.0);
    s.face(up, &[square([3.0; 2], [7.0; 2], 7.0)]);
    s.hollow("cheese", 6);
    block(&mut s, 0.0, 1.0);
    s.face(up, &[square([0.0; 2], [1.0; 2], 1.0)]);
    s.solid("crumb", None);
    let file = s.file(&[]);
    let found = pieces(file.as_bytes(), ModelFormat::Step).unwrap();
    let faces = |p: std::ops::Range<usize>| found.faces[p].iter().map(|f| f.triangles.len()).sum();
    let named = found
        .parts
        .iter()
        .map(|p| (&*p.id, &*p.name, faces(p.faces.clone())));
    let named: Vec<(&str, &str, usize)> = named.collect();
    let parts = parts(&file).unwrap();
    let known = parts
        .iter()
        .map(|p| (&*p.id, &*p.name, p.mesh.triangle_count()));
    assert_eq!(named, known.collect::<Vec<_>>());
    let ids: Vec<&str> = named.iter().map(|n| n.0).collect();
    assert_eq!(ids, ["1", "1.1", "2"]);
    assert_eq!(found.parts[0].faces.len(), 12);
}
