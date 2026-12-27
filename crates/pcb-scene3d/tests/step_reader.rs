//! STEP files read by the host. A test program of its own, since the reader stays for the process.
#![cfg(feature = "step")]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ecad_model::board::{Model3d, ModelFormat, ModelSource};
use ecad_model::geometry::Color;
use pcb_scene3d::Material;
use pcb_scene3d::loaders::{EmbeddedModels, LoadedModel, ModelError, ModelLoader, read_bytes};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::step::{Reader, parts, read, set_reader};

/// One triangle for every file but `refused`.
fn model(bytes: &[u8]) -> Result<LoadedModel, ModelError> {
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
    let asked = Arc::new(AtomicUsize::new(0));
    let reader = || {
        // What a host keeps for its reader, such as a pool of processes.
        let own = Arc::clone(&asked);
        Reader {
            model: Box::new(move |bytes, tolerance_mm| {
                assert!((tolerance_mm - 0.01).abs() < 1e-12);
                own.fetch_add(1, Ordering::Relaxed);
                model(bytes)
            }),
            parts: Box::new(|bytes| {
                assert_eq!(bytes, b"any");
                Err(ModelError::Empty)
            }),
        }
    };
    set_reader(reader()).unwrap();
    assert!(set_reader(reader()).is_err(), "the first one stays");

    let model = read_bytes(b"any", ModelFormat::Step).unwrap();
    assert_eq!(model.meshes[0].name, "host");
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
    assert_eq!(EmbeddedModels.load(&embedded), Some(model));
    assert_eq!(parts(b"any"), Err(ModelError::Empty));
    assert_eq!(asked.load(Ordering::Relaxed), 3);

    // Another format, and the reader of the library itself, are not its business.
    assert!(read_bytes(b"solid x\nendsolid x\n", ModelFormat::Stl).is_err());
    assert_eq!(read(b"any", 0.01), Err(ModelError::Damaged));
    assert_eq!(asked.load(Ordering::Relaxed), 3);
}
