//! What a caller chooses when a model is read, and which files a loader may read.
#![allow(missing_docs, reason = "a test file has no public items to document")]

use ecad_model::board::{Model3d, ModelFormat};
use pcb_scene3d::loaders::{
    FileLoader, LoadedModel, ModelError, ReadOptions, read_bytes, read_bytes_with, sniff_format,
};

const STL: &str = "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\n\
    endloop\nendfacet\nendsolid t\n";
const VRML: &str = "#VRML V2.0 utf8\nShape { geometry IndexedFaceSet { coord Coordinate { point [0 0 0, 1 0 0, 0 1 0] } \
    coordIndex [0 1 2 -1] } }";

fn width(model: &LoadedModel) -> f32 {
    let points = model.meshes.iter().flat_map(|m| &m.positions);
    points.map(|p| p[0]).fold(0.0, f32::max)
}

/// PV-MOD-1.7
#[test]
fn the_unit_of_a_file_that_states_none_can_be_told() {
    let read = |text: &str, format, options: ReadOptions| {
        width(&read_bytes_with(text.as_bytes(), format, &options).unwrap())
    };
    let usual = ReadOptions::default();
    assert_eq!(
        read(VRML, ModelFormat::Wrl, usual).to_bits(),
        2.54_f32.to_bits()
    );
    assert_eq!(
        read(STL, ModelFormat::Stl, usual).to_bits(),
        1.0_f32.to_bits()
    );
    let other = ReadOptions {
        vrml_unit_mm: 1.0,
        stl_unit_mm: 25.4,
        ..usual
    };
    assert_eq!(
        read(VRML, ModelFormat::Wrl, other).to_bits(),
        1.0_f32.to_bits()
    );
    assert_eq!(
        read(STL, ModelFormat::Stl, other).to_bits(),
        25.4_f32.to_bits()
    );
    let none = ReadOptions {
        stl_unit_mm: f64::NAN,
        ..usual
    };
    let refused = read_bytes_with(STL.as_bytes(), ModelFormat::Stl, &none);
    assert_eq!(refused, Err(ModelError::Damaged));
}

#[cfg(feature = "step")]
fn sample(name: &str) -> Vec<u8> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/step-models");
    std::fs::read(dir.join(name)).unwrap()
}

/// PV-MOD-1.7
#[cfg(feature = "step")]
#[test]
fn a_coarse_tolerance_gives_a_lighter_mesh() {
    let step = sample("dimpled-tab.step");
    let count = |step_tolerance_mm| {
        let options = ReadOptions {
            step_tolerance_mm,
            ..ReadOptions::default()
        };
        let model = read_bytes_with(&step, ModelFormat::Step, &options).unwrap();
        model
            .meshes
            .iter()
            .map(pcb_scene3d::mesh::Mesh::triangle_count)
            .sum::<usize>()
    };
    assert!(count(0.2) < count(0.01), "{} {}", count(0.2), count(0.01));
}

/// PV-MOD-1.8
#[test]
fn contents_without_a_name_tell_their_format() {
    assert_eq!(
        sniff_format(b"/* made by */ /* us */\nISO-10303-21;"),
        ModelFormat::Step
    );
    assert_eq!(
        sniff_format(b"\xef\xbb\xbf#VRML V2.0 utf8"),
        ModelFormat::Wrl
    );
    assert_eq!(sniff_format(b"  SOLID x"), ModelFormat::Stl);
    let mut binary = b"solid is what some of these say".to_vec();
    binary.resize(80, 0);
    binary.extend(1_u32.to_le_bytes());
    binary.extend([0; 50]);
    binary[84 + 12 + 12] = 1;
    assert_eq!(sniff_format(&binary), ModelFormat::Stl);
    for other in [&b""[..], b"/* open", b"a letter", b"\x1f\x8b"] {
        assert_eq!(sniff_format(other), ModelFormat::Unknown);
    }
    for text in [STL, VRML] {
        assert!(
            read_bytes(text.as_bytes(), ModelFormat::Unknown).is_ok(),
            "{text}"
        );
    }
    assert_eq!(
        read_bytes(b"a letter", ModelFormat::Unknown),
        Err(ModelError::Unsupported)
    );
}

/// PV-MOD-2.6
#[test]
fn a_confined_loader_does_not_look_at_the_environment() {
    // A variable that cargo sets for each test, and a file that is there.
    let model = Model3d::from_path("${CARGO_MANIFEST_DIR}/Cargo.toml");
    assert!(FileLoader::default().has(&model));
    let all = FileLoader {
        only_roots: false,
        ..FileLoader::confined("/")
    };
    assert!(!all.has(&model));
}
