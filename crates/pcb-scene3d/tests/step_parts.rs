//! Telling the parts of a one-piece STEP model apart, and colouring them.
#![cfg(feature = "step")]

use std::collections::HashMap;
use std::fmt::Write as _;

use pcb_scene3d::step::{StepPart, parse, parts, recolor};

type P = [f64; 3];

/// Writes flat faces as one solid. A face is its loops, the outer one first and turning
/// counter-clockwise seen from outside, and its outward normal.
struct Solid {
    text: String,
    next: u64,
    vertices: HashMap<[i64; 3], u64>,
    edges: HashMap<(u64, u64), u64>,
    faces: Vec<u64>,
}

impl Solid {
    fn new() -> Self {
        Self {
            text: String::new(),
            next: 100,
            vertices: HashMap::new(),
            edges: HashMap::new(),
            faces: Vec::new(),
        }
    }

    fn add(&mut self, entity: &str) -> u64 {
        self.next += 1;
        let _ = writeln!(self.text, "#{}={entity};", self.next);
        self.next
    }

    fn triple(&mut self, kind: &str, [x, y, z]: P) -> u64 {
        self.add(&format!("{kind}('',({x:?},{y:?},{z:?}))"))
    }

    fn vertex(&mut self, p: P) -> u64 {
        let key = p.map(|v| (v * 1000.0).round() as i64);
        if let Some(&v) = self.vertices.get(&key) {
            return v;
        }
        let point = self.triple("CARTESIAN_POINT", p);
        let v = self.add(&format!("VERTEX_POINT('',#{point})"));
        self.vertices.insert(key, v);
        v
    }

    fn edge(&mut self, a: P, b: P) -> u64 {
        let (va, vb) = (self.vertex(a), self.vertex(b));
        if let Some(&e) = self.edges.get(&(va, vb)) {
            return self.add(&format!("ORIENTED_EDGE('',*,*,#{e},.T.)"));
        }
        if let Some(&e) = self.edges.get(&(vb, va)) {
            return self.add(&format!("ORIENTED_EDGE('',*,*,#{e},.F.)"));
        }
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let length = d.iter().map(|v| v * v).sum::<f64>().sqrt();
        let (from, along) = (
            self.triple("CARTESIAN_POINT", a),
            self.triple("DIRECTION", d.map(|v| v / length)),
        );
        let vector = self.add(&format!("VECTOR('',#{along},1.)"));
        let line = self.add(&format!("LINE('',#{from},#{vector})"));
        let e = self.add(&format!("EDGE_CURVE('',#{va},#{vb},#{line},.T.)"));
        self.edges.insert((va, vb), e);
        self.add(&format!("ORIENTED_EDGE('',*,*,#{e},.T.)"))
    }

    fn face(&mut self, normal: P, loops: &[Vec<P>]) {
        let mut bounds = Vec::new();
        for (i, points) in loops.iter().enumerate() {
            let edges: Vec<String> = (0..points.len())
                .map(|k| self.edge(points[k], points[(k + 1) % points.len()]))
                .map(|e| format!("#{e}"))
                .collect();
            let around = self.add(&format!("EDGE_LOOP('',({}))", edges.join(",")));
            let kind = if i == 0 {
                "FACE_OUTER_BOUND"
            } else {
                "FACE_BOUND"
            };
            bounds.push(format!(
                "#{}",
                self.add(&format!("{kind}('',#{around},.T.)"))
            ));
        }
        let origin = self.triple("CARTESIAN_POINT", loops[0][0]);
        let axis = self.triple("DIRECTION", normal);
        let across = self.triple("DIRECTION", [normal[1], normal[2], normal[0]]);
        let frame = self.add(&format!(
            "AXIS2_PLACEMENT_3D('',#{origin},#{axis},#{across})"
        ));
        let plane = self.add(&format!("PLANE('',#{frame})"));
        let face = format!("ADVANCED_FACE('',({}),#{plane},.T.)", bounds.join(","));
        let face = self.add(&face);
        self.faces.push(face);
    }

    /// The four sides of a box between two heights, outward or, for a pocket, inward.
    fn sides(&mut self, [x0, y0]: [f64; 2], [x1, y1]: [f64; 2], z: [f64; 2], pocket: bool) {
        let c = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        let normals = [[0.0, -1.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]];
        for k in 0..4 {
            let (a, b, n) = (c[k], c[(k + 1) % 4], normals[k]);
            let mut quad = vec![
                [a[0], a[1], z[0]],
                [b[0], b[1], z[0]],
                [b[0], b[1], z[1]],
                [a[0], a[1], z[1]],
            ];
            let mut normal = [n[0], n[1], 0.0];
            if pocket {
                quad.reverse();
                normal = normal.map(|v| -v);
            }
            self.face(normal, &[quad]);
        }
    }

    fn step(mut self) -> String {
        let faces: Vec<String> = self.faces.iter().map(|f| format!("#{f}")).collect();
        let shell = self.add(&format!("CLOSED_SHELL('',({}))", faces.join(",")));
        let _ = writeln!(
            self.text,
            "#11=MANIFOLD_SOLID_BREP('it''s; a part',#{shell});"
        );
        format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('a','',(''),(''),'','','');\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n\
             #1=(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));\n\
             #2=(GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#1)) REPRESENTATION_CONTEXT('',''));\n\
             /* a comment; with #3=THINGS(); in it */\n\
             #12=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#11),#2);\n{}ENDSEC;\nEND-ISO-10303-21;\n",
            self.text
        )
    }
}

fn square([x0, y0]: [f64; 2], [x1, y1]: [f64; 2], z: f64) -> Vec<P> {
    vec![[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]]
}

fn turned(mut points: Vec<P>) -> Vec<P> {
    points.reverse();
    points
}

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
