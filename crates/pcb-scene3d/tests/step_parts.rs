//! Telling the parts of a one-piece STEP model apart, and colouring them.
#![cfg(feature = "step")]

use pcb_scene3d::step::{StepPart, parse, parts, recolor};

#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/solid.rs"]
mod solid;
use solid::{Solid, square, turned};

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
