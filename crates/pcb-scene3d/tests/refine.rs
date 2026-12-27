//! Finishes for the colours of supplied models, and writing taken off them (specs/REFINE.md).
#![cfg(feature = "step")]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use ecad_model::board::ModelFormat::{self, Step, Wrl};
use pcb_scene3d::loaders::read_bytes;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::refine::{
    Choices, FinishKind, Form, MarkKind, RefineError, Survey, finish, refine, survey,
};

type Ring = Vec<[f64; 2]>;

/// The outline of a letter one unit high, and that of its counter.
fn letter(c: char) -> (Ring, Option<Ring>) {
    let of = |points: &[(i32, i32)]| -> Ring {
        let scaled = |(x, y): &(i32, i32)| [f64::from(*x) / 5.0, f64::from(*y) / 5.0];
        points.iter().map(scaled).collect()
    };
    match c {
        'L' => (of(&[(0, 0), (3, 0), (3, 1), (1, 1), (1, 5), (0, 5)]), None),
        'T' => (
            of(&[
                (1, 0),
                (2, 0),
                (2, 4),
                (3, 4),
                (3, 5),
                (0, 5),
                (0, 4),
                (1, 4),
            ]),
            None,
        ),
        'U' => (
            of(&[
                (0, 0),
                (3, 0),
                (3, 5),
                (2, 5),
                (2, 1),
                (1, 1),
                (1, 5),
                (0, 5),
            ]),
            None,
        ),
        'O' => (
            of(&[(0, 0), (4, 0), (4, 5), (0, 5)]),
            Some(of(&[(1, 1), (3, 1), (3, 4), (1, 4)])),
        ),
        '+' => (
            of(&[
                (2, 0),
                (3, 0),
                (3, 2),
                (5, 2),
                (5, 3),
                (3, 3),
                (3, 5),
                (2, 5),
                (2, 3),
                (0, 3),
                (0, 2),
                (2, 2),
            ]),
            None,
        ),
        '%' => (
            of(&[
                (0, 0),
                (2, 1),
                (5, 0),
                (4, 3),
                (5, 5),
                (3, 4),
                (0, 5),
                (1, 3),
            ]),
            None,
        ),
        _ => (of(&[(0, 0), (2, 0), (2, 5), (0, 5)]), None),
    }
}

/// Letters on the top of a block.
struct Text<'a> {
    letters: &'a str,
    at: [f64; 2],
    height: f64,
    /// Millimetres above the top; below 0 for engraved ones.
    up: f64,
    degrees: f64,
    is_loose: bool,
}

impl Default for Text<'_> {
    fn default() -> Self {
        Self {
            letters: "LOTUL",
            at: [2.0, 2.0],
            height: 1.0,
            up: 0.1,
            degrees: 0.0,
            is_loose: false,
        }
    }
}

/// A flat face: its outline counter-clockwise from outside, then those of its holes.
struct Face {
    rings: Vec<Vec<[f64; 3]>>,
    solid: usize,
}

const TOP: f64 = 2.0;
const SIZE: [f64; 2] = [20.0, 10.0];

fn lifted(ring: &Ring, z: f64) -> Vec<[f64; 3]> {
    ring.iter().map(|p| [p[0], p[1], z]).collect()
}

fn turned<T: Clone>(ring: &[T]) -> Vec<T> {
    ring.iter().rev().cloned().collect()
}

/// The sides between two heights, seen from outside `ring`, or from inside when it goes down.
fn walls(ring: &Ring, z0: f64, z1: f64, solid: usize, out: &mut Vec<Face>) {
    for (i, a) in ring.iter().enumerate() {
        let b = ring[(i + 1) % ring.len()];
        let wall = [
            [a[0], a[1], z0],
            [b[0], b[1], z0],
            [b[0], b[1], z1],
            [a[0], a[1], z1],
        ];
        out.push(Face {
            rings: vec![wall.to_vec()],
            solid,
        });
    }
}

/// A block with text on it, as faces.
fn block(texts: &[Text]) -> Vec<Face> {
    let base: Ring = vec![[0.0, 0.0], [SIZE[0], 0.0], SIZE, [0.0, SIZE[1]]];
    let mut top = vec![lifted(&base, TOP)];
    let mut out = Vec::new();
    walls(&base, 0.0, TOP, 0, &mut out);
    out.push(Face {
        rings: vec![turned(&lifted(&base, 0.0))],
        solid: 0,
    });
    let mut solids = 1;
    for t in texts {
        let mut x = 0.0;
        let (s, c) = t.degrees.to_radians().sin_cos();
        for ch in t.letters.chars() {
            let (outer, counter) = letter(ch);
            let width = outer.iter().map(|p| p[0]).fold(0.0, f64::max);
            let place = |ring: &Ring| -> Ring {
                let placed = ring.iter().map(|p| {
                    let (px, py) = ((p[0] + x) * t.height, p[1] * t.height);
                    [t.at[0] + c * px - s * py, t.at[1] + s * px + c * py]
                });
                placed.collect()
            };
            let outer = place(&outer);
            let counter = counter.map(|r| place(&r));
            x += width + 0.2;
            let solid = if t.is_loose { solids } else { 0 };
            let (low, high) = if t.is_loose {
                (TOP + 0.01, TOP + 0.01 + t.up)
            } else {
                (TOP, TOP + t.up)
            };
            let mut cap = vec![lifted(&outer, high)];
            walls(&outer, low, high, solid, &mut out);
            if let Some(counter) = &counter {
                cap.push(turned(&lifted(counter, high)));
                walls(&turned(counter), low, high, solid, &mut out);
            }
            out.push(Face { rings: cap, solid });
            if t.is_loose {
                let mut floor = vec![turned(&lifted(&outer, low))];
                floor.extend(counter.iter().map(|c| lifted(c, low)));
                out.push(Face {
                    rings: floor,
                    solid,
                });
                solids += 1;
            } else {
                top.push(turned(&lifted(&outer, low)));
                // What shows through the letter is a piece of the top.
                out.extend(counter.iter().map(|c| Face {
                    rings: vec![lifted(c, low)],
                    solid,
                }));
            }
        }
    }
    out.insert(
        0,
        Face {
            rings: top,
            solid: 0,
        },
    );
    out
}

/// Writes the solids as STEP; `colors` has the text of a colour entity for each, when it has one.
fn step(faces: &[Face], colors: &[&str]) -> String {
    let mut out = String::from(
        "ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n\
         #1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n\
         #2=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#1))\
         REPRESENTATION_CONTEXT('',''));\n",
    );
    let mut next = 2;
    let mut add = |out: &mut String, text: String| -> u64 {
        next += 1;
        let _ = writeln!(out, "#{next}={text};");
        next
    };
    let key = |p: [f64; 3]| p.map(|v| (v * 1e6).round() as i64);
    let triple = |p: [f64; 3]| format!("({:.6},{:.6},{:.6})", p[0], p[1], p[2]);
    let mut vertices: HashMap<[i64; 3], u64> = HashMap::new();
    let mut edges: HashMap<([i64; 3], [i64; 3]), u64> = HashMap::new();
    let mut shells: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for face in faces {
        let mut bounds = Vec::new();
        for (r, ring) in face.rings.iter().enumerate() {
            let mut named = Vec::new();
            for (i, &a) in ring.iter().enumerate() {
                let b = ring[(i + 1) % ring.len()];
                let [va, vb] = [a, b].map(|p| {
                    *vertices.entry(key(p)).or_insert_with(|| {
                        let point = format!("CARTESIAN_POINT('',{})", triple(p));
                        let point = add(&mut out, point);
                        add(&mut out, format!("VERTEX_POINT('',#{point})"))
                    })
                });
                let known = edges.get(&(key(b), key(a))).copied();
                let (edge, sense) = known.map_or_else(
                    || {
                        let d = [0, 1, 2].map(|k| b[k] - a[k]);
                        let from = add(&mut out, format!("CARTESIAN_POINT('',{})", triple(a)));
                        let way = add(&mut out, format!("DIRECTION('',{})", triple(d)));
                        let way = add(&mut out, format!("VECTOR('',#{way},1.)"));
                        let line = add(&mut out, format!("LINE('',#{from},#{way})"));
                        let edge = format!("EDGE_CURVE('',#{va},#{vb},#{line},.T.)");
                        let edge = add(&mut out, edge);
                        edges.insert((key(a), key(b)), edge);
                        (edge, 'T')
                    },
                    |edge| (edge, 'F'),
                );
                let oriented = format!("ORIENTED_EDGE('',*,*,#{edge},.{sense}.)");
                named.push(format!("#{}", add(&mut out, oriented)));
            }
            let around = add(&mut out, format!("EDGE_LOOP('',({}))", named.join(",")));
            let kind = if r == 0 {
                "FACE_OUTER_BOUND"
            } else {
                "FACE_BOUND"
            };
            let bound = add(&mut out, format!("{kind}('',#{around},.T.)"));
            bounds.push(format!("#{bound}"));
        }
        let ring = &face.rings[0];
        let twice = (1..ring.len() - 1).fold([0.0; 3], |sum: [f64; 3], i| {
            let [u, v] = [ring[i], ring[i + 1]].map(|p| [0, 1, 2].map(|k| p[k] - ring[0][k]));
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            [0, 1, 2].map(|k| sum[k] + n[k])
        });
        let length = twice.iter().map(|v| v * v).sum::<f64>().sqrt();
        let across = [0, 1, 2].map(|k| ring[1][k] - ring[0][k]);
        let from = add(&mut out, format!("CARTESIAN_POINT('',{})", triple(ring[0])));
        let axis = triple(twice.map(|v| v / length));
        let axis = add(&mut out, format!("DIRECTION('',{axis})"));
        let across = add(&mut out, format!("DIRECTION('',{})", triple(across)));
        let frame = format!("AXIS2_PLACEMENT_3D('',#{from},#{axis},#{across})");
        let frame = add(&mut out, frame);
        let plane = add(&mut out, format!("PLANE('',#{frame})"));
        let face_text = format!("ADVANCED_FACE('',({}),#{plane},.T.)", bounds.join(","));
        let id = add(&mut out, face_text);
        shells.entry(face.solid).or_default().push(format!("#{id}"));
    }
    let mut solids = Vec::new();
    for (i, faces) in &shells {
        let shell = add(&mut out, format!("CLOSED_SHELL('',({}))", faces.join(",")));
        let solid = add(&mut out, format!("MANIFOLD_SOLID_BREP('b{i}',#{shell})"));
        solids.push(format!("#{solid}"));
        if let Some(color) = colors.get((*i).min(colors.len().max(1) - 1)) {
            let color = add(&mut out, (*color).to_owned());
            let fill = add(&mut out, format!("FILL_AREA_STYLE_COLOUR('',#{color})"));
            let fill = add(&mut out, format!("FILL_AREA_STYLE('',(#{fill}))"));
            let fill = add(&mut out, format!("SURFACE_STYLE_FILL_AREA(#{fill})"));
            let side = add(&mut out, format!("SURFACE_SIDE_STYLE('',(#{fill}))"));
            let usage = add(&mut out, format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
            let style = format!("PRESENTATION_STYLE_ASSIGNMENT((#{usage}))");
            let style = add(&mut out, style);
            let item = add(&mut out, format!("STYLED_ITEM('',(#{style}),#{solid})"));
            let list = "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION";
            add(&mut out, format!("{list}('',(#{item}),#2)"));
        }
    }
    let list = solids.join(",");
    add(
        &mut out,
        format!("ADVANCED_BREP_SHAPE_REPRESENTATION('',({list}),#2)"),
    );
    out + "ENDSEC;\nEND-ISO-10303-21;\n"
}

/// The same as VRML, each solid a shape. A unit is 2.54 mm.
fn wrl(faces: &[Face], colors: &[&str]) -> String {
    let mut out = String::from("#VRML V2.0 utf8\n");
    let solids: BTreeSet<usize> = faces.iter().map(|f| f.solid).collect();
    for solid in solids {
        let mut mesh = Mesh::new("", 0);
        for face in faces.iter().filter(|f| f.solid == solid) {
            let ring = &face.rings[0];
            let z = ring[0][2];
            if ring.iter().all(|p| (p[2] - z).abs() < 1e-9) {
                let rings: Vec<Ring> = (face.rings.iter())
                    .map(|r| r.iter().map(|p| [p[0], p[1]]).collect())
                    .collect();
                let twice: f64 = (0..ring.len())
                    .map(|i| {
                        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                        a[0] * b[1] - b[0] * a[1]
                    })
                    .sum();
                mesh.flat(&rings, z, twice > 0.0);
            } else {
                mesh.triangle(ring[0], ring[1], ring[2]);
                mesh.triangle(ring[0], ring[2], ring[3]);
            }
        }
        let color = colors[solid.min(colors.len() - 1)];
        let _ = write!(
            out,
            "Shape {{ appearance Appearance {{ material Material {{ diffuseColor {color} }} }}\n\
             geometry IndexedFaceSet {{ coord Coordinate {{ point ["
        );
        for p in &mesh.positions {
            let [x, y, z] = p.map(|v| v / 2.54);
            let _ = writeln!(out, "{x} {y} {z},");
        }
        out.push_str("] } coordIndex [");
        for t in mesh.indices.as_chunks::<3>().0 {
            let _ = writeln!(out, "{},{},{},-1,", t[0], t[1], t[2]);
        }
        out.push_str("] } }\n");
    }
    out
}

const GRAY: &str = "COLOUR_RGB('',0.75,0.75,0.75)";
const BLACK: &str = "COLOUR_RGB('',0.05,0.05,0.05)";

/// The block in both formats.
fn both(texts: &[Text]) -> [(Vec<u8>, ModelFormat); 2] {
    let faces = block(texts);
    [
        (step(&faces, &[GRAY, BLACK]).into_bytes(), Step),
        (
            wrl(&faces, &["0.75 0.75 0.75", "0.05 0.05 0.05"]).into_bytes(),
            Wrl,
        ),
    ]
}

/// What the triangles of a model enclose, and their area.
fn measure(bytes: &[u8], format: ModelFormat) -> [f64; 2] {
    let model = read_bytes(bytes, format).expect("the model reads");
    let mut out = [0.0; 2];
    for mesh in &model.meshes {
        for t in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize].map(f64::from));
            let [u, v] = [b, c].map(|p| [0, 1, 2].map(|k| p[k] - a[k]));
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            out[0] += (0..3).map(|k| a[k] * n[k]).sum::<f64>() / 6.0;
            out[1] += n.iter().map(|v| v * v).sum::<f64>().sqrt() / 2.0;
        }
    }
    out
}

fn assert_plain_block(bytes: &[u8], format: ModelFormat) {
    let [volume, area] = measure(bytes, format);
    assert!((volume - 400.0).abs() < 0.01, "{format:?}: {volume} {area}");
    assert!((area - 520.0).abs() < 0.01, "{format:?}: {area}");
}

fn marks(found: &Survey) -> Vec<(&str, MarkKind, Form, usize, bool)> {
    let marks = found.marks.iter();
    marks
        .map(|m| (&*m.id, m.kind, m.form, m.pieces, m.is_recommended))
        .collect()
}

fn choose(finishes: &[(&str, &str)], remove: &[&str]) -> Choices {
    Choices {
        finishes: (finishes.iter())
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        remove: remove.iter().map(|id| (*id).to_owned()).collect(),
    }
}

/// PV-REFINE-2.1, PV-REFINE-2.3
#[test]
fn a_survey_lists_colours_with_what_they_likely_are() {
    let loose = Text {
        is_loose: true,
        ..Text::default()
    };
    for (bytes, format) in both(&[loose]) {
        let found = survey(&bytes, format).unwrap();
        let colors: Vec<_> = (found.colors.iter())
            .map(|c| (c.key(), c.suggested.id, c.finish.is_none()))
            .collect();
        assert_eq!(
            colors,
            [
                ("#bfbfbf".to_owned(), "metal", true),
                ("#0d0d0d".to_owned(), "plastic-jet-black", true),
            ]
        );
        assert!(found.colors[0].share > 0.95);
        let total: f64 = found.colors.iter().map(|c| c.share).sum();
        assert!((total - 1.0).abs() < 1e-9);
    }
}

/// PV-REFINE-2.2, PV-REFINE-4.4
#[test]
fn surfaces_without_a_colour_change_only_when_asked() {
    let bytes = step(&block(&[]), &[]).into_bytes();
    let found = survey(&bytes, Step).unwrap();
    assert_eq!(found.colors.len(), 1);
    assert_eq!(
        (found.colors[0].color, &*found.colors[0].key()),
        (None, "none")
    );
    assert!(found.recommended().is_empty());
    let gold = refine(&bytes, Step, &choose(&[("none", "gold")], &[])).unwrap();
    let found = survey(&gold, Step).unwrap();
    assert_eq!(found.colors.len(), 1);
    assert_eq!(found.colors[0].finish, finish("gold"));
    assert_plain_block(&gold, Step);
}

/// PV-REFINE-3.1
#[test]
fn writing_is_found_raised_engraved_and_loose() {
    let engraved = Text {
        up: -0.1,
        ..Text::default()
    };
    let loose = Text {
        is_loose: true,
        ..Text::default()
    };
    for (text, form) in [
        (Text::default(), Form::Raised),
        (engraved, Form::Engraved),
        (loose, Form::Loose),
    ] {
        for (bytes, format) in both(&[text]) {
            let found = survey(&bytes, format).unwrap();
            assert_eq!(
                marks(&found),
                [("W1", MarkKind::Writing, form, 5, true)],
                "{format:?}"
            );
            let m = &found.marks[0];
            assert!(
                (m.size[0] - 4.0).abs() < 0.01,
                "{form:?} {format:?} {:?}",
                m.size
            );
            assert!((m.size[1] - 1.0).abs() < 0.01, "{:?}", m.size);
            assert!((m.size[2] - 0.1).abs() < 0.01, "{:?}", m.size);
            assert!(m.triangles.len() >= 5 * 10, "{}", m.triangles.len());
        }
    }
}

/// PV-REFINE-3.2
#[test]
fn writing_is_found_at_an_angle() {
    for degrees in [90.0, 30.0, 45.0, 180.0] {
        let turned = Text {
            at: [9.0, 4.0],
            degrees,
            ..Text::default()
        };
        for (bytes, format) in both(&[turned]) {
            let found = survey(&bytes, format).unwrap();
            assert_eq!(
                marks(&found),
                [("W1", MarkKind::Writing, Form::Raised, 5, true)],
                "{format:?} at {degrees}"
            );
        }
    }
}

/// PV-REFINE-3.1: an L and a T can have the same size, outline length and area.
#[test]
fn letters_of_one_size_are_told_apart() {
    let text = Text {
        letters: "LTUL",
        ..Text::default()
    };
    for (bytes, format) in both(&[text]) {
        let found = survey(&bytes, format).unwrap();
        assert_eq!(
            marks(&found),
            [("W1", MarkKind::Writing, Form::Raised, 4, true)],
            "{format:?}"
        );
    }
}

/// PV-REFINE-3.3: ribs, pads, polarity marks, `ON` of a switch and pin numbers.
#[test]
fn what_has_a_purpose_is_not_recommended() {
    for letters in ["IIIIII", "LLLLLL", "UU", "+", "I", "TO"] {
        for up in [0.1, -0.1] {
            let text = Text {
                letters,
                up,
                ..Text::default()
            };
            for (bytes, format) in both(&[text]) {
                let found = survey(&bytes, format).unwrap();
                assert!(found.recommended().remove.is_empty(), "{:?}", marks(&found));
            }
        }
    }
    // A plus and a bar are not even listed.
    let plus = Text {
        letters: "+",
        ..Text::default()
    };
    for (bytes, format) in both(&[plus]) {
        assert_eq!(survey(&bytes, format).unwrap().marks, []);
    }
}

/// PV-REFINE-3.3: high letters are no writing but posts, and loose ones off the surface are parts.
#[test]
fn posts_and_parts_are_no_writing() {
    let high = Text {
        up: 1.5,
        ..Text::default()
    };
    for (bytes, format) in both(&[high]) {
        assert_eq!(survey(&bytes, format).unwrap().marks, []);
    }
    let mut faces = block(&[Text {
        is_loose: true,
        ..Text::default()
    }]);
    for p in (faces.iter_mut().filter(|f| f.solid > 0)).flat_map(|f| f.rings.iter_mut().flatten()) {
        p[2] += 1.0;
    }
    let bytes = step(&faces, &[GRAY]).into_bytes();
    assert_eq!(survey(&bytes, Step).unwrap().marks, []);
}

fn with_logos() -> Vec<Text<'static>> {
    let logo = |at, height| Text {
        letters: "%",
        at,
        height,
        ..Text::default()
    };
    vec![
        Text::default(),
        logo([6.4, 1.5], 2.2),
        logo([15.0, 7.0], 1.5),
    ]
}

/// PV-REFINE-3.4
#[test]
fn a_sign_is_recommended_beside_writing_only() {
    for (bytes, format) in both(&with_logos()) {
        let found = survey(&bytes, format).unwrap();
        assert_eq!(
            marks(&found),
            [
                ("W1", MarkKind::Writing, Form::Raised, 5, true),
                ("S1", MarkKind::Sign, Form::Raised, 1, true),
                ("S2", MarkKind::Sign, Form::Raised, 1, false),
            ]
        );
        assert_eq!(found, survey(&bytes, format).unwrap());
    }
}

/// PV-REFINE-4.1
#[test]
fn without_a_choice_the_bytes_stay() {
    for (bytes, format) in both(&[Text::default()]) {
        assert_eq!(refine(&bytes, format, &Choices::default()).unwrap(), bytes);
    }
}

/// PV-REFINE-4.2
#[test]
fn finishes_change_nothing_but_the_colour_in_a_step_file() {
    let bytes = step(&block(&[Text::default()]), &[GRAY]).into_bytes();
    let gold = refine(&bytes, Step, &choose(&[("#bfbfbf", "gold")], &[])).unwrap();
    let [before, after] = [&bytes, &gold].map(|b| String::from_utf8(b.clone()).unwrap());
    let changed: Vec<_> = (before.lines().zip(after.lines()))
        .filter(|(a, b)| a != b)
        .map(|(_, b)| b.split_once('=').unwrap().1.split_once(',').unwrap().0)
        .collect();
    assert_eq!(changed, ["COLOUR_RGB('gold'"]);
    assert_eq!(before.lines().count(), after.lines().count());
}

/// PV-REFINE-4.3
#[test]
fn finishes_are_known_again_when_the_file_is_read() {
    let faces = block(&[Text {
        is_loose: true,
        ..Text::default()
    }]);
    let named = "DRAUGHTING_PRE_DEFINED_COLOUR('red')";
    let files = [
        (step(&faces, &[named, BLACK]), Step),
        (wrl(&faces, &["1 0 0", "0.05 0.05 0.05"]), Wrl),
    ];
    for (text, format) in files {
        let choices = choose(
            &[("#ff0000", "metal"), ("#0d0d0d", "plastic-jet-black")],
            &[],
        );
        let bytes = refine(text.as_bytes(), format, &choices).unwrap();
        let model = read_bytes(&bytes, format).unwrap();
        let looks: BTreeMap<&str, bool> = (model.materials.iter())
            .map(|m| (&*m.name, m.metallic > 0.5))
            .collect();
        assert_eq!(
            looks,
            BTreeMap::from([("metal", true), ("plastic-jet-black", false)])
        );
        let found = survey(&bytes, format).unwrap();
        assert!(found.colors.iter().all(|c| c.finish == Some(c.suggested)));
        assert_eq!(found.colors[0].suggested.kind, FinishKind::Metal);
        // Once more changes nothing.
        let again = refine(&bytes, format, &found.recommended().finishes_only()).unwrap();
        assert_eq!(again, bytes, "{format:?}");
    }
}

trait FinishesOnly {
    fn finishes_only(self) -> Self;
}

impl FinishesOnly for Choices {
    fn finishes_only(mut self) -> Self {
        self.remove.clear();
        self
    }
}

/// PV-REFINE-4.5
#[test]
fn a_mark_goes_and_the_face_below_is_closed() {
    for (up, is_loose) in [(0.1, false), (-0.1, false), (0.02, true)] {
        let text = Text {
            up,
            is_loose,
            ..Text::default()
        };
        for (bytes, format) in both(&[text]) {
            let plain = refine(&bytes, format, &choose(&[], &["W1"])).unwrap();
            assert_plain_block(&plain, format);
            assert_eq!(survey(&plain, format).unwrap().marks, []);
        }
    }
}

/// PV-REFINE-4.6
#[test]
fn only_the_marks_that_are_named_go() {
    for (bytes, format) in both(&with_logos()) {
        let whole = measure(&bytes, format)[0];
        let left = refine(&bytes, format, &choose(&[], &["S1"])).unwrap();
        let found = survey(&left, format).unwrap();
        assert_eq!(found.marks.len(), 2, "{:?}", marks(&found));
        assert_eq!(found.marks[0].kind, MarkKind::Writing);
        assert!(measure(&left, format)[0] < whole - 0.01);
        let none = refine(&bytes, format, &choose(&[], &["S1", "S2", "W1"])).unwrap();
        assert_plain_block(&none, format);
    }
}

/// PV-REFINE-4.7
#[test]
fn a_choice_that_fits_nothing_is_refused() {
    for (bytes, format) in both(&[Text::default()]) {
        let refused = |choices| refine(&bytes, format, &choices).unwrap_err();
        assert_eq!(
            refused(choose(&[("#123456", "gold")], &[])),
            RefineError::NoColor("#123456".to_owned())
        );
        assert_eq!(
            refused(choose(&[("#bfbfbf", "silver")], &[])),
            RefineError::NoFinish("silver".to_owned())
        );
        assert_eq!(
            refused(choose(&[], &["W7"])),
            RefineError::NoMark("W7".to_owned())
        );
    }
    let stl = refine(b"solid", ModelFormat::Stl, &choose(&[], &["W1"]));
    assert_eq!(stl.unwrap_err(), RefineError::Unsupported);
}

/// PV-REFINE-4.8
#[test]
fn other_characters_of_a_step_file_stay() {
    let text = step(&block(&[Text::default()]), &[GRAY]);
    let mut bytes = text.replace("'b0'", "'Geh?use'").into_bytes();
    let at = bytes.windows(5).position(|w| w == b"Geh?u").unwrap();
    bytes[at + 3] = 0xe4;
    let found = survey(&bytes, Step).unwrap();
    let out = refine(&bytes, Step, &found.recommended()).unwrap();
    assert!(out.windows(5).any(|w| w == b"Geh\xe4u"));
}
