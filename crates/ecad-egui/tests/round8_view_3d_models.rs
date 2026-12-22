//! Model files held in memory for the 3D view.
#![allow(missing_docs, reason = "a test file has no public items to document")]

use std::collections::HashMap;
use std::sync::Arc;

use ecad_egui::MemoryModels;
use ecad_model::board::Model3d;
use pcb_scene3d::loaders::{ModelError, ModelLoader};

#[test]
fn models_in_memory_are_found_like_files_on_disk() {
    let stl = |width: u8| {
        Arc::new(
            format!(
                "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex {width} 0 0\n\
                 vertex 0 1 0\nendloop\nendfacet\nendsolid t\n"
            )
            .into_bytes(),
        )
    };
    for (key, asked) in [
        ("lib/Part.STL", "lib/Part.STL"),
        ("lib/Part.STL", "lib/Part.stl"),
        ("lib/Part.STL", "lib/Part.step"),
        ("Part.STL", "${KICAD9_3DMODEL_DIR}/lib/Part.stl"),
        ("part.stl", "C:\\x\\Part.STL"),
        ("lib/Part.stl", "./lib/Part.stl"),
        ("lib/Part.stl", "lib/./old/../Part.stl"),
        ("lib/Part.stl", "../lib/Part.step"),
        ("lib/Part.stl", "${KIPRJMOD}/../lib/Part.stl"),
        ("./lib/Part.stl", "./lib/Part.stl"),
    ] {
        // Another file in reach must not be taken for it.
        let mut models = MemoryModels {
            files: HashMap::from([(key.to_owned(), stl(3)), ("other/Part.stl".into(), stl(5))]),
        };
        let loaded = models.load(&Model3d::from_path(asked));
        let loaded = loaded.unwrap_or_else(|| panic!("{key} asked for as {asked}"));
        assert!(
            loaded.meshes[0].positions.contains(&[3.0, 0.0, 0.0]),
            "{key} asked for as {asked}"
        );
    }
    // The exact name comes before the same name in the other case.
    let mut both = MemoryModels {
        files: HashMap::from([
            ("lib/Part.STL".into(), stl(1)),
            ("lib/Part.stl".into(), stl(2)),
        ]),
    };
    for (asked, width) in [("lib/Part.STL", 1.0), ("lib/Part.stl", 2.0)] {
        let loaded = both.load(&Model3d::from_path(asked)).unwrap();
        assert!(
            loaded.meshes[0].positions.contains(&[width, 0.0, 0.0]),
            "{asked}"
        );
    }
}

/// PV-MOD-1.4: a file that is there but refused is told from one that is not there.
#[test]
fn a_model_in_memory_that_is_refused_has_a_reason() {
    let old = Arc::new(b"#VRML V1.0 ascii".to_vec());
    let mut models = MemoryModels {
        files: HashMap::from([("lib/Part.wrl".to_owned(), old)]),
    };
    for (asked, reason) in [
        ("lib/Part.wrl", ModelError::Unsupported),
        ("lib/Part.step", ModelError::Unsupported),
        ("lib/Other.wrl", ModelError::NotFound),
    ] {
        let model = Model3d::from_path(asked);
        assert_eq!(models.try_load(&model), Err(reason), "{asked}");
        assert!(models.load(&model).is_none(), "{asked}");
    }
}
