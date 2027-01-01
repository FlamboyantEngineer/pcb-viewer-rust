//! Bodies of triangles in AP242 files (PV-MOD-3.15 and 3.16).
#![cfg(feature = "step")]

use std::fmt::Write as _;

use ecad_model::board::ModelFormat;
use pcb_scene3d::edit::{Edit, EditError, Editor, Model, Obstacle, Operation};
use pcb_scene3d::export::StepAssembly;
use pcb_scene3d::loaders::{LoadedModel, ModelError};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::refine;
use pcb_scene3d::step::source::BodyKind;
use pcb_scene3d::step::{TOLERANCE_MM, parts, read, recolor};

/// The corners of a box of 4 × 2 × 1: x changes first, then y, then z.
const CORNERS: &str =
    "(0.,0.,0.),(4.,0.,0.),(0.,2.,0.),(4.,2.,0.),(0.,0.,1.),(4.,0.,1.),(0.,2.,1.),(4.,2.,1.)";

/// A file with these entities, a shape that holds `items`, and a red style for `styled`.
fn file(items: &str, styled: &str, data: &str) -> String {
    format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\n\
         FILE_NAME('box','',(''),(''),'','','');\n\
         FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF {{ 1 0 10303 442 1 1 4 }}'));\n\
         ENDSEC;\nDATA;\n\
         #1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n\
         #2=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#1))REPRESENTATION_CONTEXT('',''));\n\
         #3=TESSELLATED_SHAPE_REPRESENTATION('',({items}),#2);\n\
         #4=COLOUR_RGB('',1.,0.,0.);\n#5=FILL_AREA_STYLE_COLOUR('',#4);\n#6=FILL_AREA_STYLE('',(#5));\n\
         #7=SURFACE_STYLE_FILL_AREA(#6);\n#8=SURFACE_SIDE_STYLE('',(#7));\n#9=SURFACE_STYLE_USAGE(.BOTH.,#8);\n\
         #10=PRESENTATION_STYLE_ASSIGNMENT((#9));\n#11=STYLED_ITEM('',(#10),{styled});\n\
         #20=COORDINATES_LIST('',8,({CORNERS}));\n{data}ENDSEC;\nEND-ISO-10303-21;\n"
    )
}

/// The box: top and bottom as a strip and a fan over all points, the sides with points of their own.
const BOX: &str = "\
    #30=TESSELLATED_SOLID('block',(#31,#32,#33,#34),$);\n\
    #31=COMPLEX_TRIANGULATED_FACE('',#20,8,((0.,0.,1.)),$,(),((5,6,7,8)),());\n\
    #32=COMPLEX_TRIANGULATED_FACE('',#20,8,((0.,0.,-1.)),$,(),(),((1,3,4,2)));\n\
    #33=TRIANGULATED_FACE('',#20,4,((0.,-1.,0.),(0.,-1.,0.),(0.,-1.,0.),(0.,-1.,0.)),$,(1,2,6,5),((1,2,3),(1,3,4)));\n\
    #34=COMPLEX_TRIANGULATED_FACE('',#20,8,(),$,(1,2,3,4,5,6,7,8),((2,4,6,8),(8,4,7,3),(3,1,7,5)),());\n";

fn volume(model: &LoadedModel) -> f64 {
    let triangles = model.meshes.iter().flat_map(|m| {
        let corner = |i: u32| m.positions[i as usize].map(f64::from);
        let all = m.indices.as_chunks::<3>().0.iter();
        all.map(move |t| t.map(corner))
    });
    let tetrahedra = triangles.map(|[a, b, c]| {
        let n = [
            b[1] * c[2] - b[2] * c[1],
            b[2] * c[0] - b[0] * c[2],
            b[0] * c[1] - b[1] * c[0],
        ];
        (a[0] * n[0] + a[1] * n[1] + a[2] * n[2]) / 6.0
    });
    tetrahedra.sum()
}

fn triangles(model: &LoadedModel) -> usize {
    model.meshes.iter().map(Mesh::triangle_count).sum()
}

/// PV-MOD-3.15: strips, fans and lists of numbers, all with the outside out.
#[test]
fn a_solid_of_triangles_is_closed_and_the_right_way_around() {
    let solid = file("#30", "#30", BOX);
    let model = read(solid.as_bytes(), TOLERANCE_MM).unwrap();
    assert_eq!(triangles(&model), 12);
    assert!((volume(&model) - 8.0).abs() < 1e-6, "{}", volume(&model));
    let list = parts(solid.as_bytes()).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].id.as_str(), list[0].name.as_str()), ("1", "block"));
    assert_eq!(list[0].color, Some([1.0, 0.0, 0.0, 1.0]));
    // The style of a face goes over that of its body, and painting gives each face one.
    let styled = file("#30", "#32", BOX);
    let one = read(styled.as_bytes(), TOLERANCE_MM).unwrap();
    assert_eq!(one.materials.len(), 2);
    let blue = [0.0, 0.0, 1.0, 1.0];
    let painted = recolor(styled.as_bytes(), &[(&list[0], blue)]).unwrap();
    assert_eq!(parts(&painted).unwrap()[0].color, Some(blue));
}

#[test]
fn a_tessellated_shape_with_accuracy_parameters_survives_export() {
    let text = file("#30", "#30", BOX).replace(
        "TESSELLATED_SHAPE_REPRESENTATION('',(#30),#2)",
        "TESSELLATED_SHAPE_REPRESENTATION_WITH_ACCURACY_PARAMETERS('',(#30),#2,())",
    );
    let mut assembly = StepAssembly::new("scene");
    let part = assembly
        .model_file("box", text.as_bytes(), ModelFormat::Step)
        .unwrap();
    assembly.place(None, "box", part, &pcb_scene3d::math::IDENTITY);
    let model = read(&assembly.finish(), TOLERANCE_MM).unwrap();
    assert_eq!(triangles(&model), 12);
    assert!((volume(&model) - 8.0).abs() < 1e-6);
}

/// PV-MOD-3.15: sets in sets, moved as a whole and one in the other.
#[test]
fn sets_of_triangles_are_moved() {
    let moved = "\
        #40=CARTESIAN_POINT('',(10.,0.,0.));\n#41=DIRECTION('',(0.,0.,1.));\n#42=DIRECTION('',(0.,1.,0.));\n\
        #43=AXIS2_PLACEMENT_3D('',#40,#41,#42);\n\
        #44=TRIANGULATED_SURFACE_SET('',#20,8,((0.,0.,1.)),(),((5,6,7),(6,8,7),(6,8,9),(0,1,2),(1,1,2)));\n\
        #45=(GEOMETRIC_REPRESENTATION_ITEM()REPOSITIONED_TESSELLATED_ITEM(#43)REPRESENTATION_ITEM('')\
        TESSELLATED_GEOMETRIC_SET((#44))TESSELLATED_ITEM());\n\
        #46=TESSELLATED_GEOMETRIC_SET('',(#45));\n";
    let model = read(file("#46", "#46", moved).as_bytes(), TOLERANCE_MM).unwrap();
    // Those with a number that is not there, or twice the same one, are left out.
    assert_eq!(triangles(&model), 2);
    let mesh = &model.meshes[0];
    let bounds = |k: usize| {
        let all = mesh.positions.iter().map(|p| p[k]);
        (
            all.clone().fold(f32::MAX, f32::min),
            all.fold(f32::MIN, f32::max),
        )
    };
    assert_eq!(
        [bounds(0), bounds(1), bounds(2)],
        [(8.0, 10.0), (0.0, 4.0), (1.0, 1.0)]
    );
    let around = format!("{moved}#47=TESSELLATED_GEOMETRIC_SET('',(#47,#46));\n");
    let model = read(file("#47", "#47", &around).as_bytes(), TOLERANCE_MM).unwrap();
    assert_eq!(triangles(&model), 2);
}

/// PV-MOD-3.15: sets that multiply in each other.
#[test]
fn sets_without_an_end_are_refused() {
    let mut data = String::from("#100=TESSELLATED_GEOMETRIC_SET('',());\n");
    for at in 101..=114 {
        let inner = vec![format!("#{}", at - 1); 50].join(",");
        writeln!(data, "#{at}=TESSELLATED_GEOMETRIC_SET('',({inner}));").unwrap();
    }
    let refused = read(file("#114", "#114", &data).as_bytes(), TOLERANCE_MM).err();
    assert_eq!(refused, Some(ModelError::TooLarge("tessellated items")));
}

/// PV-MOD-6.1: triangles that are not there take time too, each time their face is used.
#[test]
fn triangles_that_are_used_too_often_are_refused() {
    let broken = vec!["(9,9,9)"; 10_000].join(",");
    let uses = |count: usize| {
        let data = format!(
            "#100=TRIANGULATED_FACE('',#20,8,((0.,0.,1.)),$,(),({broken}));\n\
             #101=TESSELLATED_GEOMETRIC_SET('',({},#31));\n{BOX}",
            vec!["#100"; count].join(",")
        );
        let model = read(file("#101", "#101", &data).as_bytes(), TOLERANCE_MM);
        model.map(|m| triangles(&m))
    };
    assert_eq!(uses(10), Ok(2));
    assert_eq!(uses(2000), Err(ModelError::TooLarge("triangles")));
}

/// PV-MOD-6.1: each part has its name, and many can have that of one product.
#[test]
fn a_long_name_of_many_parts_is_refused() {
    let named = |count: usize| {
        let ids: Vec<String> = (0..count).map(|i| format!("#{}", 1000 + i)).collect();
        let mut data = BOX.to_owned();
        for id in &ids {
            writeln!(data, "{id}=TESSELLATED_SHELL('',(#31),$);").unwrap();
        }
        let product = "p".repeat(1 << 20);
        let data = format!(
            "{data}#900=PRODUCT('{product}','','',());\n#901=PRODUCT_DEFINITION_FORMATION('','',#900);\n\
             #902=PRODUCT_DEFINITION('','',#901,$);\n#903=PRODUCT_DEFINITION_SHAPE('','',#902);\n\
             #904=SHAPE_DEFINITION_REPRESENTATION(#903,#3);\n"
        );
        file(&ids.join(","), "#30", &data)
    };
    let few = parts(named(2).as_bytes()).unwrap();
    assert!(few.iter().all(|p| p.name.len() == 1 << 20));
    let many = named(100);
    assert_eq!(parts(many.as_bytes()), Err(ModelError::TooLarge("names")));
    let model = Model::read(many.clone().into_bytes(), ModelFormat::Step);
    assert_eq!(model.err(), Some(ModelError::TooLarge("names")));
    // The model as it is shown has no names.
    assert!(read(many.as_bytes(), TOLERANCE_MM).is_ok());
}

/// PV-MOD-3.16
#[test]
fn triangles_of_an_exact_body_or_a_note_are_not_shown() {
    let exact = include_str!("step-models/dimpled-tab.step");
    let solid = exact
        .split_once("=MANIFOLD_SOLID_BREP")
        .or_else(|| exact.split_once("= MANIFOLD_SOLID_BREP"));
    let solid = solid.unwrap().0.rsplit('#').next().unwrap().trim();
    let extra = |link: &str| {
        let body = BOX.replace("$);", &format!("{link});")).replace('#', "#90");
        let list = format!("#9020=COORDINATES_LIST('',8,({CORNERS}));\n");
        let link = link.replace('#', "#90");
        let body = body.replace(
            &format!("),{link});"),
            &format!("),{});", link.replace("#90", "#")),
        );
        let context = exact
            .split("GEOMETRIC_REPRESENTATION_CONTEXT")
            .next()
            .unwrap();
        let context = context.rsplit('#').next().unwrap();
        let context: String = context.chars().take_while(char::is_ascii_digit).collect();
        let shape = format!("#9003=TESSELLATED_SHAPE_REPRESENTATION('',(#9030),#{context});\n");
        let at = exact.rfind("ENDSEC;").unwrap();
        format!("{}{list}{body}{shape}{}", &exact[..at], &exact[at..])
    };
    let plain = read(exact.as_bytes(), TOLERANCE_MM).unwrap();
    let count = |text: &str| triangles(&read(text.as_bytes(), TOLERANCE_MM).unwrap());
    assert_eq!(count(&extra(&format!("#{solid}"))), triangles(&plain));
    assert_eq!(count(&extra("$")), triangles(&plain) + 12);
    // The letters of a dimension.
    let note = format!("{BOX}#50=TESSELLATED_ANNOTATION_OCCURRENCE('',(#10),#30);\n");
    assert!(read(file("#30", "#30", &note).as_bytes(), TOLERANCE_MM).is_err());
}

/// PV-REPAIR-2.9
#[test]
fn a_body_of_triangles_is_listed_and_not_edited() {
    let text = file("#30", "#30", BOX);
    let model = Model::read(text.clone().into_bytes(), ModelFormat::Step).unwrap();
    let inventory = model.inventory().unwrap();
    assert!(!inventory.has_exact_geometry);
    let body = &inventory.bodies[0];
    assert_eq!(
        (body.id, body.kind, body.is_closed),
        (30, BodyKind::Triangles, false)
    );
    assert_eq!((body.totals.faces, body.totals.triangles), (4, 12));
    assert_eq!(inventory.findings, []);
    let edit = Edit {
        revision: model.revision(),
        occurrence: None,
        operation: Operation::Close {
            faces: vec![31],
            edges: Vec::new(),
        },
    };
    let editor = Editor::from(model);
    let refused = editor.stage(&edit, &std::sync::atomic::AtomicBool::new(false));
    assert_eq!(
        refused.err(),
        Some(EditError::Unsupported(Obstacle::TrianglesAlone))
    );
    let pieces = refine::pieces(text.as_bytes(), ModelFormat::Step).unwrap();
    assert_eq!((pieces.parts.len(), pieces.faces.len()), (1, 4));
}
