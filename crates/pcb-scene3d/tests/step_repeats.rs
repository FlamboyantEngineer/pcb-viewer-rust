//! Faces, curves and surfaces that a STEP file names again and again, see specs/LIMITS.md.

use ecad_model::board::ModelFormat;
use pcb_scene3d::loaders::{ModelError, read_bytes};
use pcb_scene3d::mesh::Mesh;

const REFUSED: Result<usize, ModelError> = Err(ModelError::TooLarge("repeated shapes"));

/// The triangles of a file that has a triangle as face `#50` and `more`, all in the shells `shells`.
fn read(more: &str, shells: &[&str]) -> Result<usize, ModelError> {
    let shells = (900_000..).zip(shells);
    let shells = shells.map(|(id, faces)| format!("#{id}=OPEN_SHELL('',({faces}));\n"));
    let shells: String = shells.collect();
    let text = format!(
        "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;
#1=CARTESIAN_POINT('',(0.,0.,0.));
#2=CARTESIAN_POINT('',(1.,0.,0.));
#3=CARTESIAN_POINT('',(0.,1.,0.));
#4=VERTEX_POINT('',#1);
#5=VERTEX_POINT('',#2);
#6=VERTEX_POINT('',#3);
#7=DIRECTION('',(1.,0.,0.));
#8=VECTOR('',#7,1.);
#9=LINE('',#1,#8);
#10=AXIS2_PLACEMENT_3D('',#1,$,$);
#11=PLANE('',#10);
#12=EDGE_CURVE('',#4,#5,#9,.T.);
#13=EDGE_CURVE('',#5,#6,#9,.T.);
#14=EDGE_CURVE('',#6,#4,#9,.T.);
#15=EDGE_LOOP('',(#12,#13,#14));
#16=FACE_BOUND('',#15,.T.);
#50=ADVANCED_FACE('',(#16),#11,.T.);
{more}{shells}ENDSEC;\nEND-ISO-10303-21;\n"
    );
    let model = read_bytes(text.as_bytes(), ModelFormat::Step)?;
    Ok(model.meshes.iter().map(Mesh::triangle_count).sum())
}

fn many(what: &str, count: usize) -> String {
    vec![what; count].join(",")
}

/// `count` entities from `#1000` on, and the list of them.
fn each(count: usize, entity: &str) -> (String, String) {
    let ids = (1000..1000 + count).map(|id| format!("#{id}"));
    let ids: Vec<String> = ids.collect();
    let entities = ids.iter().map(|id| format!("{id}={entity};\n"));
    (entities.collect(), ids.join(","))
}

/// Knots for a spline of degree 1 with `points` points.
fn knots(points: usize) -> (String, String) {
    let counts = format!("2,{},2", many("1", points - 2));
    let knots: Vec<String> = (0..points).map(|i| format!("{i}.")).collect();
    (counts, knots.join(","))
}

/// PV-MOD-6.1
#[test]
fn a_face_that_a_shell_names_twice_is_there_once() {
    assert_eq!(read("", &["#50"]), Ok(1));
    assert_eq!(read("", &[&many("#50", 1000)]), Ok(1));
    // Every shell has its own.
    assert_eq!(read("", &["#50", "#50"]), Ok(2));
}

/// PV-MOD-6.1: bodies that touch can have a face in common, and the largest files have many edges.
#[test]
fn a_few_uses_do_not_count() {
    // A face on no surface, which costs nothing more.
    let face = format!(
        "#21=EDGE_LOOP('',({}));\n#22=FACE_BOUND('',#21,.T.);\n#23=ADVANCED_FACE('',(#22),#1,.T.);\n",
        many("#12", 4_000_000)
    );
    assert_eq!(read(&face, &["#50,#23"; 4]), Ok(4));
    assert_eq!(read(&face, &["#50,#23"; 7]), REFUSED);
}

/// PV-MOD-6.1: an outline of many edges, in many faces.
#[test]
fn an_outline_that_is_used_too_often_is_refused() {
    let outline = format!(
        "#20=EDGE_LOOP('',({}));\n#21=FACE_BOUND('',#20,.T.);\n",
        many("#12", 10_000)
    );
    let faces = |count| {
        let (faces, ids) = each(count, "ADVANCED_FACE('',(#21),#11,.T.)");
        read(&format!("{outline}{faces}"), &[&format!("#50,{ids}")])
    };
    assert_eq!(faces(10), Ok(1));
    assert_eq!(faces(1100), REFUSED);
}

/// PV-MOD-6.1: faces on one spline surface, and edges on one spline curve.
#[test]
fn a_spline_that_is_used_too_often_is_refused() {
    let (counts, knots) = knots(2000);
    let row = many("#1", 2000);
    let surface = format!(
        "#20=B_SPLINE_SURFACE_WITH_KNOTS('',1,1,(({row}),({row})),.UNSPECIFIED.,.F.,.F.,.F.,(2,2),({counts}),\
         (0.,1.),({knots}),.UNSPECIFIED.);\n"
    );
    let faces = |count| {
        let (faces, ids) = each(count, "ADVANCED_FACE('',(#16),#20,.T.)");
        read(&format!("{surface}{faces}"), &[&format!("#50,{ids}")])
    };
    assert_eq!(faces(3), Ok(1));
    assert_eq!(faces(1500), REFUSED);

    let curve = format!(
        "#20=B_SPLINE_CURVE_WITH_KNOTS('',1,(#1,{}),.UNSPECIFIED.,.F.,.F.,({counts}),({knots}),.UNSPECIFIED.);\n",
        many("#2", 1999)
    );
    let edges = |count| {
        let (edges, ids) = each(count, "EDGE_CURVE('',#4,#5,#20,.T.)");
        let face = format!(
            "#21=EDGE_LOOP('',({ids}));\n#22=FACE_BOUND('',#21,.T.);\n#23=ADVANCED_FACE('',(#22),#11,.T.);\n"
        );
        read(&format!("{curve}{edges}{face}"), &["#50,#23"])
    };
    assert_eq!(edges(2), Ok(1));
    assert_eq!(edges(2000), REFUSED);
}

/// PV-MOD-6.1: the chords of a circle of 100 m, in one outline again and again and for many edges.
#[test]
fn chords_that_are_used_too_often_are_refused() {
    let circle = "#20=CARTESIAN_POINT('',(100000.,0.,0.));\n#21=VERTEX_POINT('',#20);\n#22=CIRCLE('',#10,100000.);\n";
    let outline = |edges: &str| {
        format!(
            "#23=EDGE_LOOP('',({edges}));\n#24=FACE_BOUND('',#23,.T.);\n#25=ADVANCED_FACE('',(#24),#11,.T.);\n"
        )
    };
    let (edges, ids) = each(3000, "EDGE_CURVE('',#21,#21,#22,.T.)");
    let again = outline(&many("#1000", 3000));
    assert_eq!(
        read(&format!("{circle}{edges}{again}"), &["#50,#25"]),
        REFUSED
    );
    let own = outline(&ids);
    assert_eq!(
        read(&format!("{circle}{edges}{own}"), &["#50,#25"]),
        REFUSED
    );
}
