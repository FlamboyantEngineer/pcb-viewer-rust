//! STEP corner cases: legal but rare text and geometry, and hostile input.
#![cfg(feature = "step")]

use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use ecad_model::board::ModelFormat;
use pcb_scene3d::loaders::{ModelError, read_bytes};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::step::{parse, parse_with_tolerance, parts, recolor};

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
        // A real has a decimal point and an upper case exponent.
        let real = |v: f64| match format!("{v:?}").split_once('e') {
            Some((n, e)) if n.contains('.') => format!("{n}E{e}"),
            Some((n, e)) => format!("{n}.E{e}"),
            None => format!("{v:?}"),
        };
        self.add(&format!("{kind}('',({},{},{}))", real(x), real(y), real(z)))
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
        "#90=FOO(\"0FF\",'it''s \"');",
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
            &format!("HEADER;{}?", "FOO('');".repeat(20_000)),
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
        format!("TRIMMED_CURVE('',#{line},(#1001),(#1001),.T.,.PARAMETER.)"),
        "BEZIER_CURVE('',900000000000,(#1001,#1001),.UNSPECIFIED.,.F.,.F.)".to_owned(),
        "BEZIER_CURVE('',-1,(#1001,#1001),.UNSPECIFIED.,.F.,.F.)".to_owned(),
        "UNIFORM_CURVE('',3000000000,(#1001,#1001),.UNSPECIFIED.,.F.,.F.)".to_owned(),
    ] {
        let hostile = with_record(&text, line, &curve);
        let read = within(20, &curve, move || parse(&hostile).map(|m| seen(&m.meshes)));
        // A trim of itself has no curve, which costs the two faces at the edge.
        let faces = if curve.starts_with("TRIMMED") {
            4.0
        } else {
            0.0
        };
        let area = read.map_or(0.0, |s| s.area);
        assert!((area - faces).abs() < 1e-3, "{curve}: {area}");
    }
}

/// Records around `#90`, a plane with an offset surface and a p-curve on each.
const P_CURVES: &str = ";\n#91=CARTESIAN_POINT('',(0.,0.,0.));\n#92=PCURVE('',#93,#94);\n\
    #93=OFFSET_SURFACE('',#95,0.1,.F.);\n#94=DEFINITIONAL_REPRESENTATION('',(#97),#2);\n\
    #95=PLANE('',#96);\n#96=AXIS2_PLACEMENT_3D('',#91,$,$);\n#97=LINE('',#98,#99);\n\
    #98=CARTESIAN_POINT('',(0.,0.));\n#99=VECTOR('',#100,1.);\n#100=DIRECTION('',(1.,0.));\n\
    #101=PCURVE('',#95,#94)";

/// SM8-1: the curve kinds that stand for a line along an edge, each on several edges.
#[test]
fn every_kind_of_edge_curve_keeps_the_cube_whole() {
    let writer = cube();
    let lines = writer.lines.clone();
    let text = writer.single("");
    for line in [lines[0], lines[5], lines[11]] {
        for curve in [
            "TRIMMED_CURVE('',#90,(#91),(#91),.T.,.PARAMETER.)",
            "INTERSECTION_CURVE('',#90,(#101),.CURVE_3D.)",
            "SURFACE_CURVE('',#90,(#92),.CURVE_3D.)",
            "SURFACE_CURVE('',#90,(#92),.PCURVE_S1.)",
            "SURFACE_CURVE('',#90,(#101),.CURVE_3D.)",
            "SURFACE_CURVE('',#102,(#92),.CURVE_3D.);\n\
             #102=TRIMMED_CURVE('',#90,(#91),(#91),.T.,.PARAMETER.)",
        ] {
            let text = with_record(&text, line, &format!("{curve};\n#90={{old}}{P_CURVES}"));
            assert_seen(curve, &look(curve, &text), 6.0, ORIGIN, [1.0; 3], 1e-4);
        }
    }
}

/// SM8-1: a curve kind that stays unknown costs the faces at its edge, and no other face
/// changes. Neither does a vertex that is missing.
#[test]
fn an_edge_that_does_not_convert_costs_only_its_faces() {
    let writer = cube();
    let lines = writer.lines.clone();
    let text = writer.single("");
    for line in lines {
        let text = with_record(&text, line, "OFFSET_CURVE_3D('',#90,0.,.F.,$)");
        let got = look("offset curve", &text);
        assert!((got.area - 4.0).abs() < 1e-4, "#{line}: {got:?}");
        assert_eq!(got.triangles, 8);
        let inside = (0..3).all(|k| got.lo[k] > -1e-6 && got.hi[k] < 1.0 + 1e-6);
        assert!(inside, "#{line}: {got:?}");
    }
    let vertex = text.find("=VERTEX_POINT(").unwrap();
    let start = text[..vertex].rfind('#').unwrap();
    let text = format!("{}#90=FOO{}", &text[..start], &text[vertex + 13..]);
    let got = look("no vertex", &text);
    assert!((got.area - 3.0).abs() < 1e-4, "{got:?}");
    assert!(got.lo.iter().all(|v| *v > -1e-6), "{got:?}");
}

/// SM8-1: a trimmed curve, and a surface curve, that run against their edge. The arc bulges
/// out of one side of a square, so that its direction shows in the area.
#[test]
fn trimmed_curves_keep_their_direction() {
    let quarter = std::f64::consts::FRAC_PI_4;
    // A quarter disc: two straight sides and an arc from X to Y.
    let area = quarter;
    for (what, curve, sense) in [
        ("circle", "#90", ".T."),
        (
            "trimmed",
            "TRIMMED_CURVE('',#90,(#91),(#92),.T.,.PARAMETER.)",
            ".T.",
        ),
        (
            "trimmed, turned",
            "TRIMMED_CURVE('',#90,(#92),(#91),.F.,.PARAMETER.)",
            ".F.",
        ),
        (
            "surface curve",
            "SURFACE_CURVE('',#90,(#93),.CURVE_3D.)",
            ".T.",
        ),
        (
            "trimmed spline",
            "TRIMMED_CURVE('',#94,(#91),(#92),.T.,.PARAMETER.)",
            ".T.",
        ),
        (
            "trimmed spline, turned",
            "TRIMMED_CURVE('',#94,(#92),(#91),.F.,.PARAMETER.)",
            ".F.",
        ),
    ] {
        let mut w = Writer::new();
        let (x, y) = (w.vertex(X), w.vertex(Y));
        let geometry = if curve.starts_with('#') {
            90
        } else {
            w.add(curve)
        };
        let arc = w.add(&format!("EDGE_CURVE('',#{x},#{y},#{geometry},{sense})"));
        let arc = w.add(&format!("ORIENTED_EDGE('',*,*,#{arc},.T.)"));
        let sides = [arc, w.edge(Y, ORIGIN), w.edge(ORIGIN, X)];
        let frame = w.frame(ORIGIN, Z, Some(X));
        let plane = w.add(&format!("PLANE('',#{frame})"));
        w.face(&sides, plane);
        writeln!(w.text, "#90=CIRCLE('',#{frame},1.);").unwrap();
        // Half the circle as a rational spline of two quarters, from X to -X.
        let h = 0.5_f64.sqrt();
        writeln!(
            w.text,
            "#94=(BOUNDED_CURVE() B_SPLINE_CURVE(2,(#80,#81,#82,#83,#84),.UNSPECIFIED.,.F.,.F.) \
             B_SPLINE_CURVE_WITH_KNOTS((3,2,3),(0.,1.,2.),.UNSPECIFIED.) CURVE() \
             GEOMETRIC_REPRESENTATION_ITEM() RATIONAL_B_SPLINE_CURVE((1.,{h},1.,{h},1.)) \
             REPRESENTATION_ITEM(''));\n\
             #80=CARTESIAN_POINT('',(1.,0.,0.));\n#81=CARTESIAN_POINT('',(1.,1.,0.));\n\
             #82=CARTESIAN_POINT('',(0.,1.,0.));\n#83=CARTESIAN_POINT('',(-1.,1.,0.));\n\
             #84=CARTESIAN_POINT('',(-1.,0.,0.));"
        )
        .unwrap();
        let got = look(what, &w.single(""));
        assert_seen(what, &got, area, ORIGIN, [1.0, 1.0, 0.0], 0.02);
    }
}

/// SM8-1: a surface curve on an edge that runs against it.
#[test]
fn a_surface_curve_against_its_edge_reads_like_its_curve() {
    let writer = cube();
    let line = writer.lines[3];
    let text = writer.single("");
    let from = format!(",#{line},.T.)");
    let (start, end) = {
        let at = text.find(&from).unwrap();
        let start = text[..at].rfind("EDGE_CURVE('',").unwrap() + "EDGE_CURVE('',".len();
        (start, at)
    };
    let (a, b) = text[start..end].split_once(',').unwrap();
    // The same edge from its other end, along a curve that runs against it.
    let turned = format!(
        "{}{b},{a},#90,.F.){}",
        &text[..start],
        &text[end + from.len()..]
    );
    // Its users turn with it.
    let edge = text[..start].rfind('#').map(|i| &text[i..start]).unwrap();
    let edge = edge.split('=').next().unwrap();
    let turned = turned
        .replace(&format!("*,{edge},.T.)"), "*,@,.F.)")
        .replace(&format!("*,{edge},.F.)"), &format!("*,{edge},.T.)"))
        .replace("*,@,", &format!("*,{edge},"));
    let turned = with_line(
        &turned,
        &format!("#90=SURFACE_CURVE('',#{line},(#93),.CURVE_3D.);"),
    );
    let got = look("turned", &turned);
    assert_seen("turned", &got, 6.0, ORIGIN, [1.0; 3], 1e-4);
}

/// The colours of a model with the area each has.
fn colours(text: &str) -> Vec<([f32; 3], f64)> {
    let model = parse(text).expect("reads");
    let mut out: Vec<([f32; 3], f64)> = model
        .meshes
        .iter()
        .map(|m| {
            let [r, g, b, _] = model.materials[m.material].color;
            ([r, g, b], (seen([m]).area * 1000.0).round() / 1000.0)
        })
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

/// SM8-2: a face the kernel cannot make leaves the other faces their colours.
#[test]
fn a_face_with_an_unknown_surface_takes_no_colours_with_it() {
    let mut w = cube();
    let faces = w.faces.clone();
    let plane = w.planes[3];
    for (k, face) in faces.iter().enumerate() {
        w.style(*face, if k < 3 { X } else { Z });
    }
    let text = w.single("");
    let (red, blue) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    assert_eq!(colours(&text), [(blue, 3.0), (red, 3.0)]);
    let text = with_record(&text, plane, "OFFSET_SURFACE('',#90,0.,.F.);\n#90={old}");
    assert_eq!(colours(&text), [(blue, 2.0), (red, 3.0)]);
    let list = parts(&text).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].color, Some([1.0, 0.0, 0.0, 1.0]));
    let green = recolor(&text, &[(&list[0], [0.0, 1.0, 0.0, 1.0])]).unwrap();
    assert_eq!(colours(&green), [([0.0, 1.0, 0.0], 5.0)]);
}

/// SM8-7: the length of a direction means nothing, and an axis along X has Y as its default
/// reference.
#[test]
fn directions_of_any_length_and_default_references_read() {
    let disc = |z: P, x: Option<P>, start: P| {
        let mut w = Writer::new();
        let (edge, frame) = w.ring(ORIGIN, z, x, start, 1.0);
        let plane = w.add(&format!("PLANE('',#{frame})"));
        w.face(&[edge], plane);
        w.single("")
    };
    let h = 0.5_f64.sqrt();
    let flat = ([-1.0, -1.0, 0.0], [1.0, 1.0, 0.0]);
    let leaning = ([-1.0, -h, -h], [1.0, h, h]);
    let upright = ([0.0, -1.0, -1.0], [0.0, 1.0, 1.0]);
    for (what, z, x, start, (lo, hi)) in [
        ("unit", Z, Some(X), X, flat),
        ("axis of 2", [0.0, 0.0, 2.0], Some(X), X, flat),
        (
            "huge axis",
            [0.0, 0.0, 1e200],
            Some([1e-3, 0.0, 0.0]),
            X,
            flat,
        ),
        ("leaning", [0.0, 1.0, 1.0], Some(Z), X, leaning),
        ("no axis reference", Z, None, X, flat),
        ("X without reference", X, None, Y, upright),
        ("-X without reference", [-3.0, 0.0, 0.0], None, Y, upright),
        (
            "X, parallel reference",
            X,
            Some([-1.0, 0.0, 0.0]),
            Y,
            upright,
        ),
        ("X, Y reference", X, Some([0.0, 3.0, 0.0]), Y, upright),
    ] {
        let got = look(what, &disc(z, x, start));
        assert_seen(what, &got, std::f64::consts::PI, lo, hi, 0.05);
    }
}

/// A cube and a hemisphere of radius `r` at 5, 5, 5.
fn cube_and_dome(r: f64) -> String {
    let mut w = cube();
    w.vertices.clear();
    let (edge, frame) = w.ring([5.0; 3], Z, Some(X), [5.0 + r, 5.0, 5.0], r);
    let sphere = w.add(&format!("SPHERICAL_SURFACE('',#{frame},{r:?})"));
    w.face(&[edge], sphere);
    w.single("")
}

/// SM8-8: a sphere or torus smaller than the tolerance is drawn coarsely, not with the loss of
/// the shell.
#[test]
fn features_smaller_than_the_tolerance_keep_the_part() {
    for r in [0.05, 0.011, 0.01, 0.005, 0.001] {
        let got = look("dome", &cube_and_dome(r));
        assert!(got.triangles >= 16, "{r}: {got:?}");
        assert!((got.area - 6.0).abs() < 0.02, "{r}: {got:?}");
        assert!((got.hi[2] - 5.0 - r).abs() < 0.6 * r, "{r}: {got:?}");
    }
    let coarse = parse_with_tolerance(&cube_and_dome(0.05), 0.1).unwrap();
    assert!(seen(&coarse.meshes).triangles >= 16);
    // Without a size there is nothing to draw.
    let none = cube_and_dome(0.05).replace(",0.05);", ",0.);");
    assert_seen(
        "no radius",
        &look("no radius", &none),
        6.0,
        ORIGIN,
        [1.0; 3],
        1e-4,
    );
}

/// SM8-8: a barely curved edge.
#[test]
fn an_arc_of_a_very_large_radius_keeps_the_part() {
    for r in [9e3, 1.1e4, 1e5, 5e5] {
        let mut w = cube();
        let line = w.lines[1];
        // From (0, 1, 0) to (1, 1, 0) with the centre far away, on +Y.
        let h: f64 = f64::sqrt(r * r - 0.25);
        let frame = w.frame([0.5, 1.0 + h, 0.0], Z, Some(X));
        let text = with_record(&w.single(""), line, &format!("CIRCLE('',#{frame},{r:?})"));
        let got = look("arc", &text);
        assert_seen("arc", &got, 6.0, ORIGIN, [1.0; 3], 1e-3);
    }
}

/// An extruded wall over a wavy spline, with one coordinate of a control point given. The
/// edges keep the good curve.
fn wall(far: &str) -> String {
    let mut w = Writer::new();
    let curve = |w: &mut Writer, z: f64, y: &str| {
        let mut points = Vec::new();
        for (k, x) in [0.0, 0.3, 0.7, 1.0].into_iter().enumerate() {
            let y = if k == 1 { y } else { "0.2" };
            points.push(w.add(&format!("CARTESIAN_POINT('',({x:?},{y},{z:?}))")));
        }
        w.add(&format!(
            "B_SPLINE_CURVE_WITH_KNOTS('',3,({}),.UNSPECIFIED.,.F.,.F.,(4,4),(0.,1.),.UNSPECIFIED.)",
            list(&points)
        ))
    };
    let ends = |z: f64| ([0.0, 0.2, z], [1.0, 0.2, z]);
    let rail = |w: &mut Writer, z: f64| {
        let (a, b) = ends(z);
        let (a, b) = (w.vertex(a), w.vertex(b));
        let curve = curve(w, z, "0.4");
        w.add(&format!("EDGE_CURVE('',#{a},#{b},#{curve},.T.)"))
    };
    let (low, high) = (rail(&mut w, 0.0), rail(&mut w, 1.0));
    let ((a0, b0), (a1, b1)) = (ends(0.0), ends(1.0));
    let low = w.add(&format!("ORIENTED_EDGE('',*,*,#{low},.T.)"));
    let up = w.edge(b0, b1);
    let high = w.add(&format!("ORIENTED_EDGE('',*,*,#{high},.F.)"));
    let down = w.edge(a1, a0);
    let profile = curve(&mut w, 0.0, far);
    let z = w.triple("DIRECTION", Z);
    let vector = w.add(&format!("VECTOR('',#{z},1.)"));
    let surface = w.add(&format!(
        "SURFACE_OF_LINEAR_EXTRUSION('',#{profile},#{vector})"
    ));
    w.face(&[low, up, high, down], surface);
    w.vertices.clear();
    w.edges.clear();
    w.cube([5.0, 5.0, 5.0], 1.0);
    w.single("")
}

/// FZ8-18: one far control point of an extruded profile kept the kernel halving it.
#[test]
fn a_far_control_point_does_not_hold_the_reader() {
    let got = look("wall", &wall("0.4"));
    assert!((got.area - 7.05).abs() < 0.05, "{got:?}");
    for far in ["1.E5", "4294967295.", "1.E15", "1.E200", "1.E400"] {
        let text = wall(far);
        let got = within(30, far, move || parse(&text).map(|m| seen(&m.meshes)));
        let got = got.expect("the cube stays");
        assert!(got.lo.iter().all(|v| *v > -1e6) && got.hi.iter().all(|v| *v < 1e6));
        assert!(got.triangles >= 12, "{far}: {got:?}");
    }
}

impl Writer {
    /// Places representation `part` in `whole`, moved from frame `from` to frame `to`.
    fn place(&mut self, part: u64, whole: u64, from: u64, to: u64) {
        let t = self.add(&format!("ITEM_DEFINED_TRANSFORMATION('','',#{from},#{to})"));
        self.add(&format!(
            "(REPRESENTATION_RELATIONSHIP('','',#{part},#{whole}) \
             REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{t}) \
             SHAPE_REPRESENTATION_RELATIONSHIP())"
        ));
    }
}

/// A red block with a hole inside, placed at x = 100. `outer` and `hole` name the shells.
fn block_with_void(solid: impl Fn(u64, u64) -> String) -> String {
    let mut w = Writer::new();
    w.cube([4.0; 3], 2.0);
    let hole = w.shell();
    w.cube(ORIGIN, 10.0);
    let outer = w.shell();
    let hole = w.add(&format!("ORIENTED_CLOSED_SHELL('',*,#{hole},.F.)"));
    let solid = w.add(&solid(outer, hole));
    w.style(solid, X);
    let from = w.frame(ORIGIN, Z, Some(X));
    let to = w.frame([100.0, 0.0, 0.0], Z, Some(X));
    let part = w.shape(&[from, solid]);
    let whole = w.shape(&[from, to]);
    w.place(part, whole, from, to);
    w.file()
}

/// SM8-3: the wall of a void moves, is coloured and is listed with its solid.
#[test]
fn a_void_belongs_to_its_solid() {
    let text = block_with_void(|outer, hole| format!("BREP_WITH_VOIDS('body',#{outer},(#{hole}))"));
    let (lo, hi) = ([100.0, 0.0, 0.0], [110.0, 10.0, 10.0]);
    assert_seen("model", &look("void", &text), 624.0, lo, hi, 1e-3);
    assert_eq!(parse(&text).unwrap().materials.len(), 1);
    let list = parts(&text).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].id.as_str(), list[0].name.as_str()), ("1", "body"));
    assert_seen("part", &seen([&list[0].mesh]), 624.0, lo, hi, 1e-3);
    // Its faces look into the void, away from the material.
    let mesh = &parse(&text).unwrap().meshes[0];
    let middle = [105.0, 5.0, 5.0];
    let mut checked = 0;
    for (p, n) in mesh.positions.iter().zip(&mesh.normals) {
        let d: Vec<f32> = (0..3).map(|k| p[k] - middle[k]).collect();
        if d.iter().all(|v| v.abs() < 1.5) {
            checked += 1;
            assert!(
                (0..3).map(|k| d[k] * n[k]).sum::<f32>() < 0.0,
                "{p:?} {n:?}"
            );
        }
    }
    assert_eq!(checked, 36);
    // A new colour reaches the void too.
    let green = recolor(&text, &[(&list[0], [0.0, 1.0, 0.0, 1.0])]).unwrap();
    assert_eq!(parse(&green).unwrap().materials.len(), 1);
    // A solid can name an oriented shell as its only one.
    let text = block_with_void(|_, hole| format!("MANIFOLD_SOLID_BREP('hole',#{hole})"));
    let list = parts(&text).unwrap();
    let hole = list.iter().find(|p| p.name == "hole").unwrap();
    let (lo, hi) = ([104.0, 4.0, 4.0], [106.0, 6.0, 6.0]);
    assert_seen("hole", &seen([&hole.mesh]), 24.0, lo, hi, 1e-3);
}

/// `n` balls, here cubes, in rows of 20, a millimetre apart.
fn grid(n: usize) -> String {
    let mut w = Writer::new();
    w.cube(ORIGIN, 0.5);
    let ball = w.solid("ball");
    let origin = w.frame(ORIGIN, Z, Some(X));
    let part = w.shape(&[origin, ball]);
    let whole = w.shape(&[origin]);
    for k in 0..n {
        let to = w.frame([(k % 20) as f64, (k / 20) as f64, 0.0], Z, Some(X));
        w.place(part, whole, origin, to);
    }
    w.file()
}

/// SM8-4: every ball of a large package is there.
#[test]
fn every_instance_of_a_part_is_placed() {
    for n in [256, 400, 2_000] {
        let text = grid(n);
        let got = within(60, "instances", move || {
            parse(&text).map(|m| seen(&m.meshes))
        });
        let got = got.expect("reads");
        assert_eq!(got.triangles, 12 * n);
        let hi = [19.5, (n - 1) as f64 / 20.0, 0.5];
        assert!(
            (got.hi[1] - hi[1].floor() - 0.5).abs() < 1e-4,
            "{n}: {got:?}"
        );
        assert!((got.hi[0] - hi[0]).abs() < 1e-4, "{n}: {got:?}");
    }
    let list = parts(&grid(400)).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].mesh.triangle_count(), 4_800);
}

/// SM8-4: an assembly that multiplies its parts beyond the limits is refused, not cut.
#[test]
fn an_assembly_beyond_the_limits_is_refused() {
    // Each level places the one below it ten times.
    let nested = |levels: usize| {
        let mut w = Writer::new();
        w.cube(ORIGIN, 0.5);
        let solid = w.solid("");
        let origin = w.frame(ORIGIN, Z, Some(X));
        let mut part = w.shape(&[origin, solid]);
        for level in 0..levels {
            let whole = w.shape(&[origin]);
            for k in 0..10 {
                let x = f64::from(k) * 10_f64.powi(level as i32);
                let to = w.frame([x, 0.0, 0.0], Z, Some(X));
                w.place(part, whole, origin, to);
            }
            part = whole;
        }
        w.file()
    };
    assert_eq!(look("3 levels", &nested(3)).triangles, 12_000);
    let text = nested(7);
    assert!(within(60, "7 levels", move || {
        let refused = read_bytes(text.as_bytes(), ModelFormat::Step).err();
        let named = matches!(refused, Some(ModelError::TooLarge(what)) if !what.is_empty());
        named && parse(&text).is_none()
    }));
}

/// SM8-9: a unit under any name is what its factor says.
#[test]
fn a_length_unit_is_read_by_its_factor() {
    let read = |name: &str, measure: &str, more: &str| {
        let units = format!(
            "#1=(CONVERSION_BASED_UNIT('{name}',#3) LENGTH_UNIT() NAMED_UNIT(#5));\n\
             #2=(GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#1)) \
             REPRESENTATION_CONTEXT('',''));\n#3={measure};\n\
             #4=(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));\n\
             #5=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);\n{more}"
        );
        let mut w = cube();
        let solid = w.solid("");
        w.shape(&[solid]);
        look(name, &file(&units, &w.text)).hi[0]
    };
    let measure = |factor: &str| format!("LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({factor}),#4)");
    let complex = "(LENGTH_MEASURE_WITH_UNIT() MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#4))";
    for (name, measure, want) in [
        ("INCH", measure("25.4"), 25.4),
        ("INCHES", measure("25.4"), 25.4),
        ("INCH_25.4", measure("25.4"), 25.4),
        ("METRE", measure("1000."), 1000.0),
        ("zoll", complex.to_owned(), 25.4),
        // A known name stands even beside a factor that is wrong.
        ("inch", measure("1."), 25.4),
        // A factor that is none leaves the millimetre of the file.
        ("odd", measure("-3."), 1.0),
        (
            "itself",
            "LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(2.),#1)".to_owned(),
            1.0,
        ),
    ] {
        let got = read(name, &measure, "");
        assert!((got - want).abs() < 1e-3, "{name}: {got}");
    }
    // A unit made of a unit.
    let more = "#6=(CONVERSION_BASED_UNIT('DOZEN',#7) LENGTH_UNIT() NAMED_UNIT(#5));\n\
                #7=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(12.),#4);\n";
    let gross = "LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(12.),#6)";
    assert!((read("GROSS", gross, more) - 144.0).abs() < 1e-3);
}

/// SM8-10: the other way to place a part in an assembly.
#[test]
fn mapped_items_are_placed() {
    let mut w = cube();
    let solid = w.solid("");
    let origin = w.frame([1.0, 0.0, 0.0], Z, Some(X));
    let part = w.shape(&[origin, solid]);
    let map = w.add(&format!("REPRESENTATION_MAP(#{origin},#{part})"));
    let mut items = Vec::new();
    let mut frames = Vec::new();
    // The second one is turned: its X axis is along Y.
    for (x, along) in [(11.0, X), (20.0, Y)] {
        let to = w.frame([x, 0.0, 0.0], Z, Some(along));
        frames.push(to);
        items.push(w.add(&format!("MAPPED_ITEM('',#{map},#{to})")));
    }
    let whole = w.shape(&items);
    let text = w.file();
    let (lo, hi) = ([10.0, -1.0, 0.0], [20.0, 1.0, 1.0]);
    assert_seen("mapped", &look("mapped", &text), 12.0, lo, hi, 1e-4);
    // A file that says the same in both ways has each part once.
    w.place(part, whole, origin, frames[0]);
    assert_seen("both", &look("both", &w.file()), 12.0, lo, hi, 1e-4);
}

/// SM8-15: solids without a name look up their product once, not once per solid and record.
#[test]
fn unnamed_solids_take_as_long_as_named_ones() {
    let solids = |n: usize, name: &str| {
        let mut w = Writer::new();
        let mut items = Vec::new();
        for k in 0..n {
            w.cube([k as f64 * 2.0, 0.0, 0.0], 1.0);
            items.push(w.solid(name));
        }
        let shape = w.shape(&items);
        w.text.push_str("#10=PRODUCT('P','strip','',(#19));\n#11=PRODUCT_DEFINITION_FORMATION('','',#10);\n#12=PRODUCT_DEFINITION('','',#11,#19);\n#13=PRODUCT_DEFINITION_SHAPE('','',#12);\n#14=SHAPE_DEFINITION_REPRESENTATION(#13,#15);\n#15=SHAPE_REPRESENTATION('',(#19),#2);\n");
        writeln!(
            w.text,
            "#16=SHAPE_REPRESENTATION_RELATIONSHIP('','',#15,#{shape});"
        )
        .unwrap();
        w.file()
    };
    let timed = |text: &str| {
        let start = Instant::now();
        let list = parts(text).unwrap();
        (list, start.elapsed())
    };
    let (named, named_time) = timed(&solids(200, "x"));
    let (unnamed, unnamed_time) = timed(&solids(200, ""));
    assert_eq!((named.len(), unnamed.len()), (200, 200));
    assert!(named.iter().all(|p| p.name == "x"));
    assert!(unnamed.iter().all(|p| p.name == "P"));
    let limit = named_time * 2 + Duration::from_secs(1);
    assert!(
        unnamed_time < limit,
        "{unnamed_time:?} against {named_time:?}"
    );
}

/// SM8-16: names are shown as they are meant.
#[test]
fn part_names_are_decoded() {
    let list = parts(&cube().single("Geh\\X2\\00E4\\X0\\use")).unwrap();
    assert_eq!(list[0].name, "Geh\u{e4}use");
}

/// SM8-17: every colour gives a file that reads.
#[test]
fn any_colour_can_be_written() {
    let text = cube_file();
    let list = parts(&text).unwrap();
    let color = |c: [f32; 4]| recolor(&text, &[(&list[0], c)]);
    for (given, want) in [
        ([1e-6, 0.5, 0.5, 1.0], [1e-6, 0.5, 0.5, 1.0]),
        ([0.5, 0.5, 0.5, 0.999_999], [0.5, 0.5, 0.5, 0.999_999]),
        ([-1.0, 2.0, 1e-30, 1.0], [0.0, 1.0, 0.0, 1.0]),
    ] {
        let written = color(given).expect("colours");
        let read = parts(&written).expect("still reads")[0].color.unwrap();
        let near = (0..4).all(|k: usize| (read[k] - want[k]).abs() < 1e-7);
        assert!(near, "{given:?}: {read:?}");
    }
    for bad in [f32::NAN, f32::INFINITY] {
        assert!(color([bad, 0.0, 0.0, 1.0]).is_none());
        assert!(color([0.0, 0.0, 0.0, bad]).is_none());
    }
}
