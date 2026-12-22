//! STEP corner cases: legal but rare text and geometry, and hostile input.
#![cfg(feature = "step")]

use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use pcb_scene3d::loaders::LoadedModel;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::step::{StepPart, parse, parse_with_tolerance, parts, recolor};

type P = [f64; 3];
const ORIGIN: P = [0.0; 3];
const X: P = [1.0, 0.0, 0.0];
const Y: P = [0.0, 1.0, 0.0];
const Z: P = [0.0, 0.0, 1.0];

/// Writes solids as STEP records.
#[derive(Default)]
struct Writer {
    text: String,
    next: u64,
    vertices: HashMap<[i64; 3], u64>,
    /// `EDGE_CURVE`s by their vertices.
    edges: HashMap<(u64, u64), u64>,
    lines: Vec<u64>,
    planes: Vec<u64>,
    /// Faces of the shell under construction.
    faces: Vec<u64>,
}

impl Writer {
    fn new() -> Self {
        Self {
            next: 1000,
            ..Self::default()
        }
    }

    fn add(&mut self, record: &str) -> u64 {
        self.next += 1;
        writeln!(self.text, "#{}={record};", self.next).unwrap();
        self.next
    }

    fn triple(&mut self, kind: &str, [x, y, z]: P) -> u64 {
        self.add(&format!("{kind}('',({x:?},{y:?},{z:?}))"))
    }

    fn vertex(&mut self, p: P) -> u64 {
        let key = p.map(|v| (v * 1e4).round() as i64);
        if let Some(&v) = self.vertices.get(&key) {
            return v;
        }
        let point = self.triple("CARTESIAN_POINT", p);
        let v = self.add(&format!("VERTEX_POINT('',#{point})"));
        self.vertices.insert(key, v);
        v
    }

    /// An oriented edge along a straight line.
    fn edge(&mut self, a: P, b: P) -> u64 {
        let (va, vb) = (self.vertex(a), self.vertex(b));
        if let Some(&e) = self.edges.get(&(vb, va)) {
            return self.add(&format!("ORIENTED_EDGE('',*,*,#{e},.F.)"));
        }
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let length = d.iter().map(|v| v * v).sum::<f64>().sqrt();
        let from = self.triple("CARTESIAN_POINT", a);
        let along = self.triple("DIRECTION", d.map(|v| v / length));
        let vector = self.add(&format!("VECTOR('',#{along},1.)"));
        let line = self.add(&format!("LINE('',#{from},#{vector})"));
        self.lines.push(line);
        let e = self.add(&format!("EDGE_CURVE('',#{va},#{vb},#{line},.T.)"));
        self.edges.insert((va, vb), e);
        self.add(&format!("ORIENTED_EDGE('',*,*,#{e},.T.)"))
    }

    fn frame(&mut self, origin: P, z: P, x: Option<P>) -> u64 {
        let origin = self.triple("CARTESIAN_POINT", origin);
        let z = self.triple("DIRECTION", z);
        let x = x.map_or("$".to_owned(), |x| {
            format!("#{}", self.triple("DIRECTION", x))
        });
        self.add(&format!("AXIS2_PLACEMENT_3D('',#{origin},#{z},{x})"))
    }

    fn face(&mut self, oriented: &[u64], surface: u64) -> u64 {
        let edges = list(oriented);
        let edges = self.add(&format!("EDGE_LOOP('',({edges}))"));
        let bound = self.add(&format!("FACE_OUTER_BOUND('',#{edges},.T.)"));
        let face = self.add(&format!("ADVANCED_FACE('',(#{bound}),#{surface},.T.)"));
        self.faces.push(face);
        face
    }

    fn quad(&mut self, normal: P, corners: [P; 4]) {
        let edges: Vec<u64> = (0..4)
            .map(|k| self.edge(corners[k], corners[(k + 1) % 4]))
            .collect();
        let frame = self.frame(corners[0], normal, Some([normal[1], normal[2], normal[0]]));
        let plane = self.add(&format!("PLANE('',#{frame})"));
        self.planes.push(plane);
        self.face(&edges, plane);
    }

    fn cube(&mut self, [x, y, z]: P, side: f64) {
        self.vertices.clear();
        self.edges.clear();
        let bit = |i: usize, k: usize| if i >> k & 1 == 1 { side } else { 0.0 };
        let corner = |i: usize| [x + bit(i, 0), y + bit(i, 1), z + bit(i, 2)];
        for (normal, corners) in [
            ([0.0, 0.0, -1.0], [0, 2, 3, 1]),
            (Z, [4, 5, 7, 6]),
            ([0.0, -1.0, 0.0], [0, 1, 5, 4]),
            (Y, [2, 6, 7, 3]),
            ([-1.0, 0.0, 0.0], [0, 4, 6, 2]),
            (X, [1, 3, 7, 5]),
        ] {
            self.quad(normal, corners.map(corner));
        }
    }

    /// An oriented edge around a whole circle, and the frame of its plane.
    fn ring(&mut self, origin: P, z: P, x: Option<P>, start: P, radius: f64) -> (u64, u64) {
        let v = self.vertex(start);
        let frame = self.frame(origin, z, x);
        let circle = self.add(&format!("CIRCLE('',#{frame},{radius:?})"));
        let e = self.add(&format!("EDGE_CURVE('',#{v},#{v},#{circle},.T.)"));
        (self.add(&format!("ORIENTED_EDGE('',*,*,#{e},.T.)")), frame)
    }

    fn shell(&mut self) -> u64 {
        let faces = list(&std::mem::take(&mut self.faces));
        self.add(&format!("CLOSED_SHELL('',({faces}))"))
    }

    fn solid(&mut self, name: &str) -> u64 {
        let shell = self.shell();
        self.add(&format!("MANIFOLD_SOLID_BREP('{name}',#{shell})"))
    }

    fn shape(&mut self, items: &[u64]) -> u64 {
        let items = list(items);
        self.add(&format!(
            "ADVANCED_BREP_SHAPE_REPRESENTATION('',({items}),#2)"
        ))
    }

    fn style(&mut self, item: u64, [r, g, b]: P) {
        let id = self.add(&format!("COLOUR_RGB('',{r:?},{g:?},{b:?})"));
        let id = self.add(&format!("FILL_AREA_STYLE_COLOUR('',#{id})"));
        let id = self.add(&format!("FILL_AREA_STYLE('',(#{id}))"));
        let id = self.add(&format!("SURFACE_STYLE_FILL_AREA(#{id})"));
        let id = self.add(&format!("SURFACE_SIDE_STYLE('',(#{id}))"));
        let id = self.add(&format!("SURFACE_STYLE_USAGE(.BOTH.,#{id})"));
        let id = self.add(&format!("PRESENTATION_STYLE_ASSIGNMENT((#{id}))"));
        self.add(&format!("STYLED_ITEM('',(#{id}),#{item})"));
    }

    /// Places representation `part` in `whole`, moved from frame `from` to frame `to`.
    fn place(&mut self, part: u64, whole: u64, from: u64, to: u64) {
        let t = self.add(&format!("ITEM_DEFINED_TRANSFORMATION('','',#{from},#{to})"));
        self.add(&format!(
            "(REPRESENTATION_RELATIONSHIP('','',#{part},#{whole}) \
             REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{t}) \
             SHAPE_REPRESENTATION_RELATIONSHIP())"
        ));
    }

    fn file(&self) -> String {
        file(MILLIMETRES, &self.text)
    }

    /// The faces so far as the only solid of a file.
    fn single(mut self, name: &str) -> String {
        let solid = self.solid(name);
        self.shape(&[solid]);
        self.file()
    }
}

fn list(ids: &[u64]) -> String {
    let ids: Vec<String> = ids.iter().map(|i| format!("#{i}")).collect();
    ids.join(",")
}

const MILLIMETRES: &str = "#1=(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));\n\
    #2=(GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#1)) \
    REPRESENTATION_CONTEXT('',''));\n";

fn file(units: &str, records: &str) -> String {
    format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\n\
         FILE_NAME('a','',(''),(''),'','','');\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\n\
         DATA;\n{units}{records}ENDSEC;\nEND-ISO-10303-21;\n"
    )
}

/// A unit cube.
fn cube() -> Writer {
    let mut w = Writer::new();
    w.cube(ORIGIN, 1.0);
    w
}

fn cube_file() -> String {
    cube().single("")
}

/// `text` with the record of entity `id` replaced; `{old}` stands for the old one.
fn with_record(text: &str, id: u64, record: &str) -> String {
    let from = format!("\n#{id}=");
    let start = text.find(&from).expect("the entity") + from.len();
    let end = start + text[start..].find(";\n").unwrap();
    let record = record.replace("{old}", &text[start..end]);
    format!("{}{record}{}", &text[..start], &text[end..])
}

fn with_line(text: &str, line: &str) -> String {
    text.replacen("DATA;\n", &format!("DATA;\n{line}\n"), 1)
}

/// What a model looks like: triangles, area, bounds.
#[derive(Debug)]
struct Seen {
    triangles: usize,
    area: f64,
    lo: P,
    hi: P,
}

fn seen<'a>(meshes: impl IntoIterator<Item = &'a Mesh>) -> Seen {
    let mut out = Seen {
        triangles: 0,
        area: 0.0,
        lo: [f64::INFINITY; 3],
        hi: [f64::NEG_INFINITY; 3],
    };
    for mesh in meshes {
        out.triangles += mesh.triangle_count();
        for t in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize].map(f64::from));
            let [u, v] = [b, c].map(|p| [p[0] - a[0], p[1] - a[1], p[2] - a[2]]);
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            out.area += n.iter().map(|x| x * x).sum::<f64>().sqrt() / 2.0;
            for p in [a, b, c] {
                for k in 0..3 {
                    out.lo[k] = out.lo[k].min(p[k]);
                    out.hi[k] = out.hi[k].max(p[k]);
                }
            }
        }
    }
    out
}

fn look(what: &str, text: &str) -> Seen {
    let model = parse(text).unwrap_or_else(|| panic!("{what} does not read"));
    seen(&model.meshes)
}

#[track_caller]
fn assert_seen(what: &str, got: &Seen, area: f64, lo: P, hi: P, tolerance: f64) {
    let near = |a: P, b: P| (0..3).all(|k| (a[k] - b[k]).abs() < tolerance);
    let ok = (got.area - area).abs() < tolerance && near(got.lo, lo) && near(got.hi, hi);
    assert!(ok, "{what}: {got:?}, expected {area} {lo:?} {hi:?}");
}

/// Runs `read` on another thread with a small stack, and fails when it takes too long.
fn within<T: Send + 'static>(
    seconds: u64,
    what: &str,
    read: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (send, receive) = std::sync::mpsc::channel();
    let start = Instant::now();
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || send.send(read()).ok())
        .unwrap();
    let out = receive
        .recv_timeout(Duration::from_secs(seconds))
        .unwrap_or_else(|e| panic!("{what}: {e} after {:?}", start.elapsed()));
    println!("{what}: {:?}", start.elapsed());
    out
}

/// SM8-6: a comment with an apostrophe, and what may stand before the first keyword.
#[test]
fn comments_and_a_byte_order_mark_do_not_hide_the_model() {
    let text = cube().single("it");
    let names = parts(&text).unwrap();
    for (what, text) in [
        ("comment", with_line(&text, "/* the maker's part */")),
        ("byte order mark", format!("\u{feff}{text}")),
        ("blank line", format!("\r\n{text}")),
        ("leading comment", format!("/* the maker's */\n{text}")),
    ] {
        assert_eq!(look(what, &text).triangles, 12, "{what}");
        let colored = recolor(&text, &[(&names[0], [0.0, 1.0, 0.0, 1.0])]).expect(what);
        let model = parse(&colored).expect(what);
        assert_eq!(model.materials.len(), 1);
        assert!(model.materials[0].color[1] > 0.99, "{what}");
        assert!(colored.starts_with(&text[..40]), "{what}");
    }
}

/// SM8-5: an empty list and a binary literal are legal, and here nothing needs them.
#[test]
fn empty_lists_and_binary_literals_read() {
    let text = cube_file();
    for line in [
        "#90=PRESENTATION_LAYER_ASSIGNMENT('','',());",
        "#90=SHAPE_REPRESENTATION('',( /* none */ ),#2);",
        "#90=FOO(\"0FF\");",
        "#90=FOO(\"0'\",'it''s \"');",
        "#90=FOO();",
    ] {
        let text = with_line(&text, line);
        assert_eq!(look(line, &text).triangles, 12);
        // The file itself keeps them.
        assert!(recolor(&text, &[]).unwrap().contains(line));
    }
}

/// SM8-13: input the exchange parser or the entity table would panic on.
#[test]
fn records_the_parser_panics_on_are_refused() {
    let text = cube_file();
    for line in [
        "#90=FOO(99999999999999999999);",
        "#90=FOO(1.E99999999999999999999);",
        "#90=(BOUNDED_CURVE() B_SPLINE_CURVE(1,(#91,#91),.UNSPECIFIED.,.F.,.F.) \
         B_SPLINE_CURVE_WITH_KNOTS((2,2),(0.,1.),.UNSPECIFIED.) CURVE() \
         GEOMETRIC_REPRESENTATION_ITEM() RATIONAL_B_SPLINE_CURVE() REPRESENTATION_ITEM(''));",
    ] {
        assert!(parse(&with_line(&text, line)).is_none(), "{line}");
    }
    assert!(recolor(&with_line(&text, "#90=FOO(99999999999999999999);"), &[]).is_none());
    // The last id leaves none for new entities.
    let last = with_line(&text, "#18446744073709551615=FOO();");
    let part = &parts(&text).unwrap()[0];
    assert!(recolor(&last, &[(part, [1.0; 4])]).is_none());
    assert_eq!(look("last id", &last).triangles, 12);
}

/// SM8-13: the parser's message about a mistake far along a line would panic.
#[test]
fn a_mistake_far_along_a_line_is_refused() {
    let text = cube_file().replace('\n', "");
    let points = "#90=CARTESIAN_POINT('',(0.,0.,0.));".repeat(3_000);
    let long = with_line(&cube_file(), &points).replace('\n', "");
    assert_eq!(look("one long line", &long).triangles, 12);
    let bad = [
        long.replace("ENDSEC;END-", "#99999999999999999999=FOO(1);ENDSEC;END-"),
        long.replace("ENDSEC;END-", "#1=FOO(1;ENDSEC;END-"),
        text.replacen(
            "HEADER;",
            &format!("HEADER;{}F", "FOO('');".repeat(20_000)),
            1,
        ),
        text.replacen(
            "DATA;",
            &format!("DATA;#90=FOO('{}'x);", "a".repeat(70_000)),
            1,
        ),
        text.replacen(
            "DATA;",
            &format!("DATA;#90=FOO(1.{}x);", "0".repeat(70_000)),
            1,
        ),
        text.replacen("DATA;", &format!("DATA;#90={}(;", " ".repeat(70_000)), 1),
    ];
    for (k, bad) in bad.iter().enumerate() {
        let read = std::panic::catch_unwind(|| parse(bad).is_none());
        assert!(matches!(read, Ok(true)), "{k}: {read:?}");
    }
}

/// SM8-11 and SM8-12: definitions and degrees that would end the process.
#[test]
fn curves_that_would_abort_the_process_are_refused() {
    let writer = cube();
    let line = writer.lines[0];
    let text = writer.single("");
    for curve in [
        format!("SURFACE_CURVE('',#{line},(#90),.CURVE_3D.)"),
        format!(
            "SURFACE_CURVE('',$,(#90),.PCURVE_S1.);\n#90=PCURVE('',#91,#92);\n#91=SURFACE_OF_REVOLUTION('',#{line},#93)"
        ),
        "BEZIER_CURVE('',900000000000,(#1001,#1001),.UNSPECIFIED.,.F.,.F.)".to_owned(),
        "BEZIER_CURVE('',-1,(#1001,#1001),.UNSPECIFIED.,.F.,.F.)".to_owned(),
        "UNIFORM_CURVE('',3000000000,(#1001,#1001),.UNSPECIFIED.,.F.,.F.)".to_owned(),
    ] {
        let hostile = with_record(&text, line, &curve);
        let read = within(20, &curve, move || parse(&hostile).map(|m| seen(&m.meshes)));
        assert!(read.is_none(), "{curve}: {read:?}");
    }
}
