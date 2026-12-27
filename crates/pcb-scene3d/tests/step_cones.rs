//! Conical faces that end at their tip, compared with volumes and bounds that are known.
#![cfg(feature = "step")]

use std::f64::consts::PI;

use pcb_scene3d::mesh::Mesh;

#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/text.rs"]
mod text;
use text::{parse, parts};

/// A tab from x = 4 to 4.27 with three conical dimples and a conical spike, each of radius 0.1 and
/// half angle 45°. Written by Open CASCADE; then one dimple was given a `VERTEX_LOOP` in place of
/// its seam, and another the circle alone.
const TAB: &str = include_str!("step-models/dimpled-tab.step");

/// What Open CASCADE 8 measures on that file.
const TAB_BOUNDS: [[f64; 3]; 2] = [[3.9, -1.0, -4.0], [4.27, 0.0, -2.0]];
const TAB_VOLUME: f64 = 0.537_906;
const TAB_AREA: f64 = 5.672_05;

#[derive(Debug)]
struct Seen {
    lo: [f64; 3],
    hi: [f64; 3],
    volume: f64,
    area: f64,
}

fn seen<'a>(meshes: impl IntoIterator<Item = &'a Mesh>) -> Seen {
    let mut out = Seen {
        lo: [f64::INFINITY; 3],
        hi: [f64::NEG_INFINITY; 3],
        volume: 0.0,
        area: 0.0,
    };
    for mesh in meshes {
        for corners in mesh.indices.as_chunks::<3>().0 {
            let p = [0, 1, 2].map(|k| mesh.positions[corners[k] as usize].map(f64::from));
            for k in 0..3 {
                out.lo[k] = p.iter().fold(out.lo[k], |m, q| m.min(q[k]));
                out.hi[k] = p.iter().fold(out.hi[k], |m, q| m.max(q[k]));
            }
            let side = |i: usize| [0, 1, 2].map(|k| p[i][k] - p[0][k]);
            let (u, v) = (side(1), side(2));
            let across = [0, 1, 2].map(|k| {
                let (a, b) = ((k + 1) % 3, (k + 2) % 3);
                u[a] * v[b] - u[b] * v[a]
            });
            out.area += across.iter().map(|c| c * c).sum::<f64>().sqrt() / 2.0;
            out.volume += (0..3).map(|k| across[k] * p[0][k]).sum::<f64>() / 6.0;
        }
    }
    out
}

fn assert_near(what: &str, got: f64, want: f64, tolerance: f64) {
    assert!(
        (got - want).abs() <= tolerance,
        "{what}: {got}, not {want} ± {tolerance}"
    );
}

#[test]
fn dimples_and_spikes_of_a_tab_stay_in_its_bounds() {
    let model = parse(TAB).expect("a model");
    let parts = parts(TAB).expect("parts");
    for (what, got) in [
        ("the model", seen(&model.meshes)),
        ("its parts", seen(parts.iter().map(|part| &part.mesh))),
    ] {
        for k in 0..3 {
            assert_near(what, got.lo[k], TAB_BOUNDS[0][k], 1e-5);
            assert_near(what, got.hi[k], TAB_BOUNDS[1][k], 1e-5);
        }
        // Chords of a circle with a radius of 0.1 leave out a tenth of its area.
        assert_near(what, got.volume, TAB_VOLUME, 5e-4);
        assert_near(what, got.area, TAB_AREA, 5e-3);
    }
}

#[test]
fn the_walls_of_a_dimple_are_there() {
    let model = parse(TAB).expect("a model");
    // The middles of the dimples and of the spike, and where each has its tip.
    for (z, tip) in [(-3.5, 4.17), (-3.0, 4.1), (-2.5, 4.17), (-2.3, 3.9)] {
        let at_tip = |p: &[f32; 3]| {
            let [x, y, z] = [p[0] - tip, p[1] + 0.5, p[2] - z];
            x.hypot(y).hypot(z) < 1e-5
        };
        let corners = |mesh: &Mesh| {
            let used = mesh.indices.iter();
            used.filter(|i| at_tip(&mesh.positions[**i as usize]))
                .count()
        };
        let count: usize = model.meshes.iter().map(corners).sum();
        assert!(count >= 6, "{count} triangles meet in the tip at z = {z}");
    }
}

/// How the cone of [`cone`] is written.
#[derive(Debug, Clone, Copy)]
struct Form {
    /// Direction from the base to the tip along Z.
    up: f64,
    /// Where the surface is given, from the tip in heights of the cone: below 0 on the side of the
    /// face, above 0 on the other one, whose radius there is that of the given circle.
    given: f64,
    /// Whether the axis of the surface leads away from the tip on the side of the face.
    is_widening: bool,
    bound: Bound,
}

#[derive(Debug, Clone, Copy)]
enum Bound {
    Circle,
    CircleAndTip,
    Seam,
}

const RADIUS: f64 = 0.5;
const HEIGHT: f64 = 1.5;

/// A cone on a disc at z = 0.
fn cone(form: Form) -> String {
    let Form { up, .. } = form;
    let tip = up * HEIGHT;
    let slope = RADIUS / HEIGHT;
    let given = tip + up * form.given * HEIGHT;
    let radius = form.given.abs() * RADIUS;
    let axis = if form.is_widening { -up } else { up };
    let (tip_loop, bounds, edges) = match form.bound {
        Bound::Circle => ("", "#40", "#31"),
        Bound::CircleAndTip => (
            "#42=VERTEX_LOOP('',#21);\n#43=FACE_BOUND('',#42,.T.);\n",
            "#40,#43",
            "#31",
        ),
        Bound::Seam => ("", "#40", "#31,#34,#35"),
    };
    format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('a','',(''),(''),'','','');\n\
         FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n\
         #1=(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));\n\
         #2=(GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#1)) \
         REPRESENTATION_CONTEXT('',''));\n\
         #10=DIRECTION('',(0.,0.,{up:?}));\n#11=DIRECTION('',(1.,0.,0.));\n\
         #12=DIRECTION('',(0.,0.,{axis:?}));\n#13=CARTESIAN_POINT('',(0.,0.,0.));\n\
         #14=CARTESIAN_POINT('',({RADIUS:?},0.,0.));\n#15=CARTESIAN_POINT('',(0.,0.,{tip:?}));\n\
         #16=CARTESIAN_POINT('',(0.,0.,{given:?}));\n\
         #17=AXIS2_PLACEMENT_3D('',#13,#10,#11);\n#18=AXIS2_PLACEMENT_3D('',#16,#12,#11);\n\
         #20=VERTEX_POINT('',#14);\n#21=VERTEX_POINT('',#15);\n\
         #22=CIRCLE('',#17,{RADIUS:?});\n#23=EDGE_CURVE('',#20,#20,#22,.T.);\n\
         #24=DIRECTION('',({:?},0.,{tip:?}));\n#25=VECTOR('',#24,1.);\n#26=LINE('',#14,#25);\n\
         #27=EDGE_CURVE('',#20,#21,#26,.T.);\n\
         #31=ORIENTED_EDGE('',*,*,#23,.T.);\n#32=ORIENTED_EDGE('',*,*,#23,.F.);\n\
         #34=ORIENTED_EDGE('',*,*,#27,.T.);\n#35=ORIENTED_EDGE('',*,*,#27,.F.);\n\
         #39=EDGE_LOOP('',({edges}));\n#40=FACE_OUTER_BOUND('',#39,.T.);\n{tip_loop}\
         #44=CONICAL_SURFACE('',#18,{radius:?},{:?});\n#45=ADVANCED_FACE('',({bounds}),#44,.T.);\n\
         #50=EDGE_LOOP('',(#32));\n#51=FACE_OUTER_BOUND('',#50,.T.);\n#52=PLANE('',#17);\n\
         #53=ADVANCED_FACE('',(#51),#52,.F.);\n\
         #60=CLOSED_SHELL('',(#45,#53));\n#61=MANIFOLD_SOLID_BREP('',#60);\n\
         #62=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#61),#2);\nENDSEC;\nEND-ISO-10303-21;\n",
        -RADIUS,
        slope.atan(),
    )
}

#[test]
fn a_cone_ends_at_its_tip_however_it_is_written() {
    for up in [1.0, -1.0] {
        for (given, is_widening) in [
            (-1.0, true),
            (-0.25, true),
            (-3.0, true),
            (0.0, true),
            (1.0, false),
            (0.5, false),
        ] {
            for bound in [Bound::Circle, Bound::CircleAndTip, Bound::Seam] {
                let form = Form {
                    up,
                    given,
                    is_widening,
                    bound,
                };
                let what = format!("{form:?}");
                let model = parse(&cone(form)).expect("a model");
                let got = seen(&model.meshes);
                let (low, high) = (up.min(0.0) * HEIGHT, up.max(0.0) * HEIGHT);
                assert_near(&what, got.lo[2], low, 1e-5);
                assert_near(&what, got.hi[2], high, 1e-5);
                for k in 0..2 {
                    assert_near(&what, got.lo[k], -RADIUS, 0.02);
                    assert_near(&what, got.hi[k], RADIUS, 0.02);
                }
                let volume = PI * RADIUS * RADIUS * HEIGHT / 3.0;
                // 16 chords leave out 3 %, and twice that where they do not start at the seam.
                assert_near(&what, got.volume, volume, 0.06 * volume);
            }
        }
    }
}
