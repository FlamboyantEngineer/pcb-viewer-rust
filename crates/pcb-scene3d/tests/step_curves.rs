//! The area of STEP faces at each kind of conic and spline, where a wrong curve shows as a wrong
//! area.
#![cfg(feature = "step")]

#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/text.rs"]
mod text;
use text::parse;

/// A file with one open shell of the face `#10`, in millimetres.
fn file(records: &str) -> String {
    format!(
        "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('a','',(''),(''),'','','');\
         FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));ENDSEC;DATA;\n\
         #1=(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));\n\
         #2=CARTESIAN_POINT('',(0.,0.,0.));\n#3=AXIS2_PLACEMENT_3D('',#2,$,$);\n\
         #4=OPEN_SHELL('',(#10));\n{records}\nENDSEC;END-ISO-10303-21;"
    )
}

/// A flat face at Z = 0 between the curve `#30`, run from `a` to `b`, and the straight line back.
fn bow(curve: &str, sense: &str, a: [f64; 2], b: [f64; 2]) -> String {
    let point = |[x, y]: [f64; 2]| format!("CARTESIAN_POINT('',({x:?},{y:?},0.))");
    file(&format!(
        "#10=ADVANCED_FACE('',(#11),#12,.T.);\n#11=FACE_OUTER_BOUND('',#13,.T.);\n\
         #12=PLANE('',#3);\n#13=EDGE_LOOP('',(#14,#15));\n\
         #14=ORIENTED_EDGE('',*,*,#16,.T.);\n#15=ORIENTED_EDGE('',*,*,#17,.T.);\n\
         #16=EDGE_CURVE('',#18,#19,#30,{sense});\n#17=EDGE_CURVE('',#19,#18,#20,.T.);\n\
         #18=VERTEX_POINT('',#21);\n#19=VERTEX_POINT('',#22);\n#20=LINE('',#22,#23);\n\
         #21={};\n#22={};\n#23=VECTOR('',#24,1.);\n#24=DIRECTION('',(0.,1.,0.));\n#30={curve};",
        point(a),
        point(b),
    ))
}

/// The area of all triangles. 0 for a file without one.
fn area(text: &str) -> f64 {
    let model = parse(text).unwrap_or_default();
    let mut sum = 0.0;
    for mesh in &model.meshes {
        for t in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize].map(f64::from));
            let side = |p: [f64; 3]| [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
            let ([ux, uy, uz], [vx, vy, vz]) = (side(b), side(c));
            let cross = [uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx];
            sum += cross.iter().map(|v| v * v).sum::<f64>().sqrt() / 2.0;
        }
    }
    sum
}

fn assert_area(text: &str, want: f64, what: &str) {
    let got = area(text);
    assert!((got - want).abs() < 0.02, "{what}: {got}, not {want}");
}

/// PV-MOD-3.8: each conic between two points, along its edge and against it.
#[test]
fn conics_keep_their_form() {
    let (c, s) = (1.0_f64.cosh(), 1.0_f64.sinh());
    let half_turn = std::f64::consts::FRAC_PI_2;
    for (curve, [a, b], want) in [
        ("CIRCLE('',#3,1.)", [[0.0, -1.0], [0.0, 1.0]], half_turn),
        (
            "ELLIPSE('',#3,3.,1.)",
            [[0.0, -1.0], [0.0, 1.0]],
            3.0 * half_turn,
        ),
        // x = u², y = 2u for u from -1 to 1, closed by the line x = 1.
        ("PARABOLA('',#3,1.)", [[1.0, -2.0], [1.0, 2.0]], 8.0 / 3.0),
        ("PARABOLA('',#3,0.5)", [[0.5, -1.0], [0.5, 1.0]], 2.0 / 3.0),
        // x = cosh u, y = sinh u for u from -1 to 1.
        ("HYPERBOLA('',#3,1.,1.)", [[c, -s], [c, s]], c * s - 1.0),
        (
            "HYPERBOLA('',#3,2.,1.)",
            [[2.0 * c, -s], [2.0 * c, s]],
            2.0 * (c * s - 1.0),
        ),
    ] {
        let along = bow(curve, ".T.", a, b);
        if curve.starts_with("CIRCLE") || curve.starts_with("ELLIPSE") {
            assert_area(&along, want, curve);
        } else {
            // An open conic runs clockwise around its inside, so that its bound is turned.
            assert_area(&along.replace("#13,.T.", "#13,.F."), want, curve);
            assert_area(&bow(curve, ".F.", b, a), want, curve);
        }
    }
}

const ARC: [&str; 6] = [
    "BOUNDED_CURVE()",
    "B_SPLINE_CURVE(2,(#31,#32,#33),.UNSPECIFIED.,.F.,.F.)",
    "B_SPLINE_CURVE_WITH_KNOTS((3,3),(0.,1.),.UNSPECIFIED.)",
    "CURVE()",
    "RATIONAL_B_SPLINE_CURVE((1.,0.7071067811865476,1.))",
    "REPRESENTATION_ITEM('')",
];

const ARC_POINTS: &str = "#31=CARTESIAN_POINT('',(1.,0.,0.));\n\
    #32=CARTESIAN_POINT('',(1.,1.,0.));\n#33=CARTESIAN_POINT('',(0.,1.,0.))";

/// PV-MOD-3.8: the parts of a complex spline in any order, with and without weights.
#[test]
fn spline_curves_read_with_their_parts_in_any_order() {
    let ends = [[1.0, 0.0], [0.0, 1.0]];
    let circle = std::f64::consts::FRAC_PI_4 - 0.5;
    let parabola = 1.0 / 3.0;
    let mut turned = ARC;
    turned.reverse();
    let bezier = ARC.map(|p| {
        if p.contains("KNOTS") {
            "BEZIER_CURVE()"
        } else {
            p
        }
    });
    let even = ARC.map(|p| {
        if p.contains("KNOTS") {
            "QUASI_UNIFORM_CURVE()"
        } else {
            p
        }
    });
    for (what, parts) in [
        ("sorted", ARC),
        ("turned", turned),
        ("bezier", bezier),
        ("even", even),
    ] {
        let curve = |parts: &[&str]| format!("({});\n{ARC_POINTS}", parts.join(" "));
        assert_area(&bow(&curve(&parts), ".T.", ends[0], ends[1]), circle, what);
        let plain: Vec<_> = parts
            .into_iter()
            .filter(|p| !p.contains("RATIONAL"))
            .collect();
        assert_area(
            &bow(&curve(&plain), ".T.", ends[0], ends[1]),
            parabola,
            what,
        );
    }
    let alone = "B_SPLINE_CURVE_WITH_KNOTS('',2,(#31,#32,#33),.UNSPECIFIED.,.F.,.F.,(3,3),(0.,1.),\
                 .UNSPECIFIED.)";
    let alone = format!("{alone};\n{ARC_POINTS}");
    assert_area(&bow(&alone, ".T.", ends[0], ends[1]), parabola, "alone");
}

/// PV-MOD-3.9: a quarter of a cylinder as a rational surface, its parts in any order.
#[test]
fn spline_surfaces_read_with_their_parts_in_any_order() {
    let mut parts = [
        "BOUNDED_SURFACE()",
        "B_SPLINE_SURFACE(2,1,((#31,#41),(#32,#42),(#33,#43)),.UNSPECIFIED.,.F.,.F.,.F.)",
        "B_SPLINE_SURFACE_WITH_KNOTS((3,3),(2,2),(0.,1.),(0.,2.),.UNSPECIFIED.)",
        "GEOMETRIC_REPRESENTATION_ITEM()",
        "RATIONAL_B_SPLINE_SURFACE(((1.,1.),(0.7071067811865476,0.7071067811865476),(1.,1.)))",
        "REPRESENTATION_ITEM('')",
        "SURFACE()",
    ];
    for what in ["sorted", "turned"] {
        let text = file(&format!(
            "#10=ADVANCED_FACE('',(#11),#12,.T.);\n#11=FACE_OUTER_BOUND('',#13,.T.);\n\
             #12=({});\n#13=EDGE_LOOP('',(#14,#15,#16,#17));\n\
             #14=ORIENTED_EDGE('',*,*,#21,.T.);\n#15=ORIENTED_EDGE('',*,*,#22,.T.);\n\
             #16=ORIENTED_EDGE('',*,*,#23,.F.);\n#17=ORIENTED_EDGE('',*,*,#24,.F.);\n\
             #21=EDGE_CURVE('',#51,#53,#25,.T.);\n#22=EDGE_CURVE('',#53,#63,#27,.T.);\n\
             #23=EDGE_CURVE('',#61,#63,#26,.T.);\n#24=EDGE_CURVE('',#51,#61,#27,.T.);\n\
             #25=CIRCLE('',#3,1.);\n#26=CIRCLE('',#28,1.);\n#27=LINE('',#31,#29);\n\
             #28=AXIS2_PLACEMENT_3D('',#30,$,$);\n#29=VECTOR('',#34,1.);\n\
             #30=CARTESIAN_POINT('',(0.,0.,1.));\n#34=DIRECTION('',(0.,0.,1.));\n\
             #41=CARTESIAN_POINT('',(1.,0.,1.));\n#42=CARTESIAN_POINT('',(1.,1.,1.));\n\
             #43=CARTESIAN_POINT('',(0.,1.,1.));\n#51=VERTEX_POINT('',#31);\n\
             #53=VERTEX_POINT('',#33);\n#61=VERTEX_POINT('',#41);\n#63=VERTEX_POINT('',#43);\n\
             {ARC_POINTS};",
            parts.join(" ")
        ));
        assert_area(&text, std::f64::consts::FRAC_PI_2, what);
        parts.reverse();
    }
}
