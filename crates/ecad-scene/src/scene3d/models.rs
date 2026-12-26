//! Models from files in memory.

use std::collections::HashMap;
use std::sync::Arc;

use ecad_model::board::ModelSource;
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelLoader};

/// A path with its `.` and `..` segments resolved, as a file system does. A `..` with nothing
/// before it is dropped.
fn without_dots(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "." => {}
            ".." => {
                if out.last().is_some_and(|s| !s.is_empty()) {
                    out.pop();
                }
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

/// Loads models from files held in memory, such as files dropped into a web page.
#[derive(Debug, Default, Clone)]
pub struct MemoryModels {
    /// Contents keyed by the original model path with forward slashes. Legacy
    /// lower-case file names from flat file drops are also supported.
    pub files: HashMap<String, Arc<Vec<u8>>>,
}

impl ModelLoader for MemoryModels {
    fn load(&mut self, model: &ecad_model::board::Model3d) -> Option<LoadedModel> {
        self.load_with(model, pcb_scene3d::loaders::load_bytes)
    }

    /// Of several files that could hold the model, the reason is the first one's.
    fn try_load(&mut self, model: &ecad_model::board::Model3d) -> Result<LoadedModel, ModelError> {
        self.try_load_with(model, pcb_scene3d::loaders::read_bytes)
    }
}

impl MemoryModels {
    /// Resolve an embedded model or a qualified path (including alternatives)
    /// using the host's decoder, for example a sandboxed STEP process.
    pub fn load_with(
        &self,
        model: &ecad_model::board::Model3d,
        decode: impl Fn(&[u8], ecad_model::board::ModelFormat) -> Option<LoadedModel>,
    ) -> Option<LoadedModel> {
        self.find(model, decode)
    }

    /// [`Self::load_with`] for a decoder that says why there is no model and that can give another
    /// form of it, such as a [`PreparedModel`](super::PreparedModel) from
    /// [`ModelCache::get_or_decode`](super::ModelCache::get_or_decode).
    ///
    /// # Errors
    ///
    /// [`ModelError::NotFound`] without a file for the model. Of several files that could hold it,
    /// the first one's error.
    pub fn try_load_with<T>(
        &self,
        model: &ecad_model::board::Model3d,
        mut decode: impl FnMut(&[u8], ecad_model::board::ModelFormat) -> Result<T, ModelError>,
    ) -> Result<T, ModelError> {
        let mut reason = None;
        let found = self.find(model, |bytes, format| match decode(bytes, format) {
            Ok(model) => Some(model),
            Err(e) => {
                reason = reason.or(Some(e));
                None
            }
        });
        found.ok_or(reason.unwrap_or(ModelError::NotFound))
    }

    fn find<T>(
        &self,
        model: &ecad_model::board::Model3d,
        mut decode: impl FnMut(&[u8], ecad_model::board::ModelFormat) -> Option<T>,
    ) -> Option<T> {
        use ecad_model::board::ModelFormat;
        match &model.source {
            ModelSource::Path { path } => {
                let path = path.replace('\\', "/");
                let mut candidates: Vec<String> = Vec::new();
                let mut add = |c: String| {
                    if !candidates.contains(&c) {
                        candidates.push(c);
                    }
                };
                // A path that starts with a variable (`${KICAD9_3DMODEL_DIR}/R.3dshapes/…`,
                // `${KIPRJMOD}/…`, any KiCad version) is also looked up by the part after
                // it, as files dropped from a library or project folder are keyed.
                let tail = ["${", "$("]
                    .iter()
                    .any(|p| path.starts_with(p))
                    .then(|| path.split_once('/').map(|(_, t)| t.to_owned()))
                    .flatten();
                for given in std::iter::once(path.clone()).chain(tail) {
                    let plain = without_dots(&given);
                    for base in [given, plain] {
                        // The other formats, and the asked one in the other case.
                        if base.rsplit('/').next()?.contains('.') {
                            pcb_scene3d::loaders::spellings(&base)
                                .into_iter()
                                .for_each(&mut add);
                        } else {
                            add(base);
                        }
                    }
                }
                let mut read = |candidate: &str| {
                    let bytes = self
                        .files
                        .get(candidate)
                        .or_else(|| self.files.get(&candidate.to_ascii_lowercase()))?;
                    decode(bytes, pcb_scene3d::loaders::model_format(candidate))
                };
                candidates.iter().find_map(|c| read(c)).or_else(|| {
                    // Try flat drops only after all directory-qualified alternatives.
                    if !path.contains('/') || path.starts_with("kicad-embed://") {
                        return None;
                    }
                    candidates.iter().find_map(|c| read(c.rsplit('/').next()?))
                })
            }
            ModelSource::Embedded { name, data } => {
                let format = match model.format {
                    ModelFormat::Unknown => pcb_scene3d::loaders::model_format(name),
                    f => f,
                };
                decode(data, format)
            }
            ModelSource::Extruded { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::ModelCache;

    #[test]
    fn memory_models_prefer_qualified_paths_even_for_sibling_formats() {
        use ecad_model::board::Model3d;
        let stl = |width: u8| {
            Arc::new(format!(
            "solid test\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex {width} 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid test\n"
        ).into_bytes())
        };
        let mut loader = MemoryModels {
            files: HashMap::from([
                ("a/Part.stl".into(), stl(1)),
                ("b/Part.stl".into(), stl(2)),
                ("part.stl".into(), stl(3)),
            ]),
        };
        for (name, width) in [
            (r"a\Part.stl", 1.0),
            ("b/Part.step", 2.0),
            ("drop/Part.wrl", 3.0),
        ] {
            let loaded = loader.load(&Model3d::from_path(name)).unwrap();
            assert!(loaded.meshes[0].positions.contains(&[width, 0.0, 0.0]));
        }
        assert!(
            loader
                .load(&Model3d::from_path("kicad-embed://part.stl"))
                .is_none()
        );
        // S3-9: a library or project variable of any KiCad version resolves by the tail.
        for name in [
            "${KICAD6_3DMODEL_DIR}/a/Part.stl",
            "${KISYS3DMOD}/a/Part.step",
            "$(KIPRJMOD)/a/Part.wrl",
        ] {
            let loaded = loader.load(&Model3d::from_path(name)).unwrap();
            assert!(
                loaded.meshes[0].positions.contains(&[1.0, 0.0, 0.0]),
                "{name}"
            );
        }
    }

    /// PV-V3D-2.4
    #[test]
    fn a_host_decodes_the_models_it_finds_in_memory_through_a_cache() {
        use ecad_model::board::Model3d;
        let loader = MemoryModels {
            files: HashMap::from([
                ("a/part.step".into(), Arc::new(b"bad".to_vec())),
                ("a/part.stl".into(), Arc::new(b"good".to_vec())),
                ("a/other.step".into(), Arc::new(b"worse".to_vec())),
            ]),
        };
        let cache = ModelCache::new(1 << 20);
        let calls = std::cell::RefCell::new(Vec::new());
        let load = |path: &str| {
            loader.try_load_with(&Model3d::from_path(path), |bytes, format| {
                cache.get_or_decode(bytes, format, |bytes, _| {
                    calls.borrow_mut().push(bytes.to_vec());
                    match bytes {
                        b"good" => Ok(LoadedModel::default()),
                        b"bad" => Err(ModelError::Damaged),
                        _ => Err(ModelError::Unsupported),
                    }
                })
            })
        };
        for _ in 0..2 {
            assert!(load("a/part.step").is_ok(), "its other format");
            assert_eq!(load("a/other.step").err(), Some(ModelError::Unsupported));
            assert_eq!(load("a/none.step").err(), Some(ModelError::NotFound));
        }
        let decoded: [&[u8]; 3] = [b"bad", b"good", b"worse"];
        assert_eq!(*calls.borrow(), decoded, "each file once");
    }

    /// S3-15: a dropped `.wrz` (gzip VRML) answers for a model named `.wrl` and for itself.
    #[test]
    fn memory_models_read_compressed_vrml() {
        use ecad_model::board::Model3d;
        // `gzip` of a one-triangle VRML with a point at x = 7 (VRML units of 2.54 mm).
        let wrz: Vec<u8> = vec![
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0xff, 0x53, 0x0e, 0x0b, 0xf2,
            0xf5, 0x51, 0x08, 0x33, 0xd2, 0x33, 0x50, 0x28, 0x2d, 0x49, 0xb3, 0xe0, 0x0a, 0xce,
            0x48, 0x2c, 0x48, 0x55, 0xa8, 0x56, 0x48, 0x4f, 0xcd, 0xcf, 0x4d, 0x2d, 0x29, 0xaa,
            0x54, 0xf0, 0xcc, 0x4b, 0x49, 0xad, 0x48, 0x4d, 0x71, 0x4b, 0x4c, 0x4e, 0x0d, 0x4e,
            0x2d, 0x01, 0xca, 0x24, 0xe7, 0xe7, 0x17, 0xa5, 0x28, 0x38, 0x83, 0xc8, 0xcc, 0xbc,
            0xc4, 0x12, 0x90, 0xe2, 0x82, 0xfc, 0xcc, 0xbc, 0x12, 0x85, 0x68, 0x03, 0x05, 0x20,
            0xd4, 0x51, 0x30, 0x87, 0x50, 0x06, 0x0a, 0x86, 0x0a, 0x06, 0xb1, 0x0a, 0xb5, 0x10,
            0x0d, 0x60, 0x63, 0x40, 0x4a, 0x0c, 0x15, 0x8c, 0x14, 0x74, 0x0d, 0x41, 0xe2, 0xb5,
            0x5c, 0x00, 0xb1, 0x77, 0xd2, 0x97, 0x7d, 0x00, 0x00, 0x00,
        ];
        let mut loader = MemoryModels {
            files: HashMap::from([("lib/Box.wrz".into(), Arc::new(wrz))]),
        };
        for name in ["lib/Box.wrl", "lib/Box.wrz", "lib/Box.step"] {
            let loaded = loader.load(&Model3d::from_path(name)).expect(name);
            let mesh = &loaded.meshes[0];
            assert_eq!(mesh.triangle_count(), 1, "{name}");
            let x = mesh.positions.iter().map(|p| p[0]).fold(0.0, f32::max);
            assert!((x - 7.0 * 2.54).abs() < 1e-4, "{name}: {x}");
        }
    }
}
