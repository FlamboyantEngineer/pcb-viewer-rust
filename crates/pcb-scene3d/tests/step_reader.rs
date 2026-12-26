//! STEP files read by the host. A test program of its own, since the reader stays for the process.
#![cfg(feature = "step")]

use std::sync::atomic::{AtomicUsize, Ordering};

use ecad_model::board::{Model3d, ModelFormat, ModelSource};
use ecad_model::geometry::Color;
use pcb_scene3d::Material;
use pcb_scene3d::loaders::{EmbeddedModels, LoadedModel, ModelError, ModelLoader, read_bytes};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::step::{Reader, parse, parts, set_reader};

static ASKED: AtomicUsize = AtomicUsize::new(0);

/// One triangle for every file but `refused`.
fn model(bytes: &[u8]) -> Result<LoadedModel, ModelError> {
    ASKED.fetch_add(1, Ordering::Relaxed);
    if bytes == b"refused" {
        return Err(ModelError::TooLarge("triangles"));
    }
    let mut mesh = Mesh::new("host", 0);
    mesh.triangle([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    Ok(LoadedModel {
        materials: vec![Material::srgb("host", Color::rgb(255, 255, 255), 0.0, 0.5)],
        meshes: vec![mesh],
    })
}

/// PV-MOD-7.4
#[test]
fn the_host_reads_every_step_file() {
    let reader = Reader {
        model,
        parts: |text| {
            assert_eq!(text, "any");
            Some(Vec::new())
        },
    };
    set_reader(reader).unwrap();
    assert!(set_reader(reader).is_err(), "the first one stays");

    let read = read_bytes(b"any", ModelFormat::Step).unwrap();
    assert_eq!(read.meshes[0].name, "host");
    let refused = read_bytes(b"refused", ModelFormat::Step);
    assert_eq!(refused, Err(ModelError::TooLarge("triangles")));
    let embedded = Model3d {
        source: ModelSource::Embedded {
            name: "a.step".into(),
            data: b"any"[..].into(),
        },
        format: ModelFormat::Step,
        ..Model3d::from_path("a.step")
    };
    assert_eq!(EmbeddedModels.load(&embedded), Some(read));
    assert_eq!(parts("any"), Some(Vec::new()));
    assert_eq!(ASKED.load(Ordering::Relaxed), 3);

    // Another format, and the reader of the library itself, are not its business.
    assert!(read_bytes(b"solid x\nendsolid x\n", ModelFormat::Stl).is_err());
    assert!(parse("any").is_none());
    assert_eq!(ASKED.load(Ordering::Relaxed), 3);
}
