//! Compressed STEP files and assemblies of several files (PV-MOD-9).
#![cfg(feature = "step")]

use std::fmt::Write as _;

use ecad_model::board::ModelFormat;
use ecad_model::crc::crc32;
use pcb_scene3d::archive::{pack_step, unpack};
use pcb_scene3d::export::{Protocol, StepAssembly};
use pcb_scene3d::loaders::{ModelError, read_bytes};
use pcb_scene3d::math::{IDENTITY, translate};
use pcb_scene3d::step::{StepPart, parts};

/// A ZIP archive of files that are not packed.
fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let mut about = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
        for field in [crc32(data), data.len() as u32, data.len() as u32] {
            about.extend(field.to_le_bytes());
        }
        about.extend((name.len() as u32).to_le_bytes());
        directory.extend(b"PK\x01\x02\x14\0");
        directory.extend(&about);
        directory.extend([0; 10]);
        directory.extend((out.len() as u32).to_le_bytes());
        directory.extend(name.as_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&about);
        out.extend(name.as_bytes());
        out.extend(*data);
    }
    let start = out.len() as u32;
    out.extend(&directory);
    out.extend(b"PK\x05\x06\0\0\0\0");
    for _ in 0..2 {
        out.extend((files.len() as u16).to_le_bytes());
    }
    out.extend((directory.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0; 2]);
    out
}

/// One triangle of an STL file, `size` long, as a STEP file with that name.
fn shape(name: &str, size: f64) -> Vec<u8> {
    let stl = format!(
        "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex {size} 0 0\nvertex 0 {size} 0\nendloop\nendfacet\nendsolid a\n"
    );
    let mut out = StepAssembly::new(name);
    let part = out
        .model_file(name, stl.as_bytes(), ModelFormat::Stl)
        .unwrap();
    out.place(None, name, part, &IDENTITY);
    out.finish()
}

/// How the file of an assembly names that of a part.
#[derive(Clone, Copy)]
enum Way {
    /// A reference from the product to the file.
    Direct,
    /// By a document that is a product of its own.
    Managed,
    /// From the shape, as an external definition.
    Shape,
}

/// An assembly with a part twice, at x = 10 and x = 20, whose shape is in the file `path`.
fn master(way: Way, folder: &str, path: &str) -> Vec<u8> {
    let mut data = String::from(
        "#1=APPLICATION_CONTEXT('');\n#2=PRODUCT_CONTEXT('',#1,'mechanical');\n\
         #3=PRODUCT_DEFINITION_CONTEXT('part definition',#1,'design');\n\
         #4=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n\
         #5=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#4))REPRESENTATION_CONTEXT('',''));\n\
         #6=CARTESIAN_POINT('',(0.,0.,0.));\n#7=AXIS2_PLACEMENT_3D('',#6,$,$);\n",
    );
    for (at, name, items) in [(10, "whole", "#7,#31,#41"), (20, "pin", "#7")] {
        let [product, version, own, of, shape] = [at, at + 1, at + 2, at + 3, at + 4];
        writeln!(
            data,
            "#{product}=PRODUCT('{name}','{name}','',(#2));\n\
             #{version}=PRODUCT_DEFINITION_FORMATION('','',#{product});\n\
             #{own}=PRODUCT_DEFINITION('design','',#{version},#3);\n\
             #{of}=PRODUCT_DEFINITION_SHAPE('','',#{own});\n\
             #{shape}=SHAPE_REPRESENTATION('',({items}),#5);\n\
             #{}=SHAPE_DEFINITION_REPRESENTATION(#{of},#{shape});",
            at + 5
        )
        .unwrap();
    }
    for (at, x) in [(30, 10.0), (40, 20.0)] {
        writeln!(
            data,
            "#{at}=CARTESIAN_POINT('',({x:?},0.,0.));\n#{}=AXIS2_PLACEMENT_3D('',#{at},$,$);\n\
             #{}=ITEM_DEFINED_TRANSFORMATION('','',#7,#{});\n\
             #{}=(REPRESENTATION_RELATIONSHIP('','',#24,#14)\
             REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{})\
             SHAPE_REPRESENTATION_RELATIONSHIP());\n\
             #{}=NEXT_ASSEMBLY_USAGE_OCCURRENCE('{at}','','',#12,#22,$);",
            at + 1,
            at + 2,
            at + 1,
            at + 3,
            at + 2,
            at + 4
        )
        .unwrap();
    }
    data += "#50=DOCUMENT_TYPE('');\n";
    writeln!(data, "#51=DOCUMENT_FILE('{path}','',$,#50,'',$);").unwrap();
    if !folder.is_empty() {
        writeln!(
            data,
            "#52=EXTERNAL_SOURCE(IDENTIFIER('{folder}'));\n#53=IDENTIFICATION_ROLE('',$);\n\
             #54=APPLIED_EXTERNAL_IDENTIFICATION_ASSIGNMENT('{path}',#53,#52,(#51));"
        )
        .unwrap();
    }
    data += match way {
        Way::Direct => "#60=APPLIED_DOCUMENT_REFERENCE(#51,'',(#22));\n",
        Way::Managed => {
            "#60=DOCUMENT('','',$,#50);\n#61=PRODUCT('d','d','',(#2));\n\
             #62=PRODUCT_DEFINITION_FORMATION('1','',#61);\n\
             #63=DOCUMENT_PRODUCT_EQUIVALENCE('equivalence',$,#60,#62);\n\
             #64=PRODUCT_DEFINITION_WITH_ASSOCIATED_DOCUMENTS('1','',#62,#3,(#51));\n\
             #65=APPLIED_DOCUMENT_REFERENCE(#60,'',(#22));\n"
        }
        Way::Shape => {
            "#60=PROPERTY_DEFINITION('external definition','',#51);\n\
             #61=PROPERTY_DEFINITION_REPRESENTATION(#60,#24);\n"
        }
    };
    format!(
        "ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF'));\nENDSEC;\nDATA;\n\
         {data}ENDSEC;\nEND-ISO-10303-21;\n"
    )
    .into_bytes()
}

/// The places along x where a part is.
fn starts(part: &StepPart) -> Vec<f32> {
    let mut xs: Vec<f32> = (part.mesh.positions.as_chunks::<3>().0.iter())
        .map(|t| t.iter().map(|p| p[0]).fold(f32::MAX, f32::min))
        .collect();
    xs.sort_by(f32::total_cmp);
    xs.dedup();
    xs
}

/// PV-MOD-9.3
#[test]
fn the_files_of_an_assembly_are_one_model() {
    let pin = shape("pin", 2.0);
    let packed = pack_step("pin", &pin).unwrap();
    let ini: &[u8] = b"[root files]\nNames = \"top/whole.stp\"\n";
    for way in [Way::Direct, Way::Managed, Way::Shape] {
        let plain = master(way, "", "pin.stp");
        let sub = master(way, "./parts/", "pin.stp");
        for files in [
            &[("pin.stp", &pin[..]), ("whole.stp", &plain)][..],
            &[("ISO-10303.p21", &plain), ("pin.stp", &pin)],
            &[("pin.stpZ", &packed), ("whole.stp", &plain)],
            &[
                ("stpa.ini", ini),
                ("other.stp", &pin),
                ("top/whole.stp", &sub),
                ("top/parts/pin.stp", &pin),
            ],
        ] {
            let list = parts(&zip(files)).unwrap();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].name, "pin");
            assert_eq!(starts(&list[0]), [10.0, 20.0]);
        }
    }
}

/// PV-MOD-9.3: a nested assembly can share a folder of parts with its siblings.
#[test]
fn a_relative_reference_wins_over_another_part_with_the_same_name() {
    let ini = b"[root files]\nNames = \"./top/./whole.stp\"\n";
    let whole = master(Way::Direct, "../parts/./", "pin.stp");
    let pin = shape("pin", 2.0);
    let packed = pack_step("pin", &pin).unwrap();
    let other = shape("other", 9.0);
    for (path, bytes) in [("parts/pin.stp", &pin), ("parts/pin.stpZ", &packed)] {
        let archive = zip(&[
            ("stpa.ini", ini),
            ("top/whole.stp", &whole),
            ("other/pin.stp", &other),
            (path, bytes),
        ]);
        let list = parts(&archive).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "pin");
        assert_eq!(starts(&list[0]), [10.0, 20.0]);
    }
}

/// PV-MOD-9.3: the remaining parts would make an incomplete assembly look usable.
#[test]
fn missing_or_ambiguous_assembly_files_are_reported() {
    let ini = b"[root files]\nNames = \"top/whole.stp\", \"visible.stp\"\n";
    let visible = shape("visible", 3.0);
    let pin = shape("pin", 2.0);
    for reference in ["missing.stp", "pin.stp", "../../visible.stp"] {
        let archive = zip(&[
            ("stpa.ini", ini),
            ("top/whole.stp", &master(Way::Direct, "", reference)),
            ("visible.stp", &visible),
            ("a/pin.stp", &pin),
            ("b/pin.stp", &pin),
        ]);
        assert_eq!(
            unpack(&archive, 1 << 20),
            Err(ModelError::Damaged),
            "{reference}"
        );
    }
    let no_root = zip(&[("stpa.ini", ini), ("visible.stp", &visible)]);
    assert_eq!(unpack(&no_root, 1 << 20), Err(ModelError::Damaged));
}

/// PV-MOD-9.3: such a file goes into an export with its product once.
#[test]
fn an_assembly_of_files_goes_into_another_one() {
    let (pin, whole) = (shape("pin", 2.0), master(Way::Direct, "", "pin.stp"));
    let archive = zip(&[("whole.stp", &whole), ("pin.stp", &pin)]);
    let mut out = StepAssembly::new("scene");
    let part = out
        .model_file("whole", &archive, ModelFormat::Step)
        .unwrap();
    out.place(None, "whole", part, &translate(100.0, 0.0, 0.0));
    let list = parts(&out.finish()).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(starts(&list[0]), [110.0, 120.0]);
}

/// PV-MOD-9.2
#[test]
fn an_archive_of_files_that_have_nothing_to_do_with_each_other_is_refused() {
    let (a, b) = (shape("a", 1.0), shape("b", 2.0));
    let archive = zip(&[("a.stp", &a), ("b.stp", &b)]);
    assert_eq!(
        read_bytes(&archive, ModelFormat::Step).err(),
        Some(ModelError::Unsupported)
    );
    // A part that is not in the archive is left out, and nothing is left here.
    let alone = zip(&[("whole.stp", &master(Way::Direct, "", "pin.stp"))]);
    assert_eq!(
        read_bytes(&alone, ModelFormat::Step).err(),
        Some(ModelError::Empty)
    );
}

/// PV-MOD-9.1: every reader takes a packed file, and gives what the plain one gives.
#[test]
fn a_packed_file_reads_like_the_plain_one() {
    let step = include_bytes!("step-models/dimpled-tab.step");
    let packed = pack_step("dimpled-tab", step).unwrap();
    assert!(packed.len() * 2 < step.len());
    let plain = read_bytes(step, ModelFormat::Step).unwrap();
    for format in [ModelFormat::Step, ModelFormat::Unknown] {
        assert_eq!(read_bytes(&packed, format).as_ref(), Ok(&plain));
    }
    assert_eq!(parts(&packed), parts(step));
}

/// PV-EXPORT-1.8
#[test]
fn an_export_is_written_for_the_protocol_that_is_asked_for() {
    let part = shape("tab", 3.0);
    let export = |protocol: Option<Protocol>, part: &[u8]| {
        let mut out = StepAssembly::new("scene");
        if let Some(protocol) = protocol {
            out = out.protocol(protocol);
        }
        let part = out.model_file("tab", part, ModelFormat::Step).unwrap();
        out.place(None, "tab", part, &IDENTITY);
        String::from_utf8(out.finish()).unwrap()
    };
    let old = export(None, &part);
    assert!(old.contains("FILE_SCHEMA(('AUTOMOTIVE_DESIGN {"));
    assert!(!old.to_ascii_lowercase().contains("ap242"));
    let new = export(Some(Protocol::Ap242), &part);
    assert!(new.contains("FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF {"));
    assert!(new.contains("'ap242_managed_model_based_3d_engineering',2014"));
    assert_eq!(parts(new.as_bytes()), parts(old.as_bytes()));
    // A part can have what only AP242 knows.
    assert!(export(None, new.as_bytes()).contains("FILE_SCHEMA(('AP242_"));
    assert_eq!(unpack(new.as_bytes(), usize::MAX).unwrap(), new.as_bytes());
}
