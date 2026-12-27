//! Decoded models that outlive the scene they were decoded for.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ecad_model::board::ModelFormat;
use pcb_scene3d::loaders::{LoadedModel, ModelError};

use super::CpuMesh;

/// A decoded model ready to be placed in a scene. Clones, and every placement in every scene,
/// share its vertices.
#[derive(Debug, Clone, Default)]
pub struct PreparedModel(pub(super) Arc<[CpuMesh]>);

impl From<LoadedModel> for PreparedModel {
    fn from(model: LoadedModel) -> Self {
        let meshes = model.meshes.iter().filter(|m| !m.is_empty());
        Self(
            meshes
                .map(|m| CpuMesh::prepare(m, &model.materials, true))
                .collect(),
        )
    }
}

impl PreparedModel {
    /// Bytes of the vertices and triangles.
    fn size(&self) -> usize {
        let meshes = self.0.iter();
        meshes
            .map(|m| size_of_val(&*m.vertices) + size_of_val(&*m.indices))
            .sum()
    }
}

/// The contents of a file: two hashes with keys of this process, so that no file can be made to
/// have those of another, and the length.
type Key = (u64, u64, usize, ModelFormat);

struct Entry {
    model: Result<PreparedModel, ModelError>,
    size: usize,
    used: u64,
}

struct Held {
    entries: HashMap<Key, Entry>,
    size: usize,
    limit: usize,
    clock: u64,
}

/// Decoded models by the bytes of their file. Keep one for the whole application: a board that is
/// loaded again, or another board with the same parts, then decodes only the files that are new.
/// Clones are the same cache, for use on several threads.
#[derive(Clone)]
pub struct ModelCache {
    held: Arc<Mutex<Held>>,
    keys: Arc<[RandomState; 2]>,
}

impl std::fmt::Debug for ModelCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let held = self.held();
        f.debug_struct("ModelCache")
            .field("models", &held.entries.len())
            .field("size", &held.size)
            .field("limit", &held.limit)
            .finish_non_exhaustive()
    }
}

/// Counted for an entry besides its meshes, so that files that are refused fill the cache too.
const ENTRY: usize = 256;

impl ModelCache {
    /// A cache that holds at most `limit` bytes of vertices and triangles. Past that it lets go of
    /// the models that were not asked for the longest time; scenes that show them keep them.
    pub fn new(limit: usize) -> Self {
        Self {
            held: Arc::new(Mutex::new(Held {
                entries: HashMap::new(),
                size: 0,
                limit,
                clock: 0,
            })),
            keys: Arc::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        // Nothing panics while the lock is held, and the entries are whole at any time.
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The model in `bytes`, from `decode` the first time. That these bytes are damaged, not
    /// supported, empty or too large is remembered too. Any other error is not of the file:
    /// return [`ModelError::Unknown`] when a decoder was stopped or timed out, and it is asked
    /// again.
    ///
    /// # Errors
    ///
    /// The error of `decode`, now or when these bytes were decoded before.
    pub fn get_or_decode(
        &self,
        bytes: &[u8],
        format: ModelFormat,
        decode: impl FnOnce(&[u8], ModelFormat) -> Result<LoadedModel, ModelError>,
    ) -> Result<PreparedModel, ModelError> {
        let [a, b] = &*self.keys;
        let key = (a.hash_one(bytes), b.hash_one(bytes), bytes.len(), format);
        {
            let mut held = self.held();
            held.clock += 1;
            let now = held.clock;
            if let Some(entry) = held.entries.get_mut(&key) {
                entry.used = now;
                return entry.model.clone();
            }
        }
        // Without the lock: a large file takes seconds, and other files are decoded meanwhile.
        let model = decode(bytes, format).map(PreparedModel::from);
        let of_the_file = match &model {
            Ok(_)
            | Err(
                ModelError::Unsupported
                | ModelError::Damaged
                | ModelError::Empty
                | ModelError::TooLarge(_),
            ) => true,
            Err(_) => false,
        };
        let size = ENTRY + model.as_ref().map_or(0, PreparedModel::size);
        let mut held = self.held();
        if of_the_file && size <= held.limit {
            let used = held.clock;
            let entry = Entry {
                model: model.clone(),
                size,
                used,
            };
            held.size += size;
            if let Some(same) = held.entries.insert(key, entry) {
                // Another thread decoded the same file.
                held.size -= same.size;
            }
            while held.size > held.limit {
                let oldest = held.entries.iter().min_by_key(|(_, e)| e.used);
                let Some(oldest) = oldest.map(|(key, _)| *key) else {
                    break;
                };
                if let Some(entry) = held.entries.remove(&oldest) {
                    held.size -= entry.size;
                }
            }
        }
        model
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcb_scene3d::mesh::Mesh;
    use std::cell::Cell;

    fn triangle() -> LoadedModel {
        let mut mesh = Mesh::new("t", 0);
        mesh.triangle([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        LoadedModel {
            meshes: vec![mesh, Mesh::new("empty", 0)],
            ..LoadedModel::default()
        }
    }

    /// PV-V3D-5.5
    #[test]
    fn a_file_is_decoded_once_as_long_as_its_bytes_and_format_are_the_same() {
        let cache = ModelCache::new(1 << 20);
        let calls = Cell::new(0);
        let get = |bytes: &[u8], format| {
            let decode = |_: &[u8], _| {
                calls.set(calls.get() + 1);
                Ok(triangle())
            };
            cache.clone().get_or_decode(bytes, format, decode).unwrap()
        };
        let first = get(b"one", ModelFormat::Step);
        let again = get(b"one", ModelFormat::Step);
        assert_eq!(first.0.len(), 1, "without the empty mesh");
        assert!(Arc::ptr_eq(&first.0, &again.0));
        assert_eq!(calls.get(), 1);
        get(b"two", ModelFormat::Step);
        get(b"one", ModelFormat::Stl);
        assert_eq!(calls.get(), 3);
    }

    /// PV-V3D-5.5
    #[test]
    fn a_damaged_file_is_remembered_and_a_stopped_decoder_is_not() {
        let cache = ModelCache::new(1 << 20);
        for (why, decoded) in [
            (ModelError::Damaged, 1),
            (ModelError::TooLarge("triangles"), 1),
            (ModelError::Unknown, 2),
            (ModelError::NotFound, 2),
        ] {
            let calls = Cell::new(0);
            for _ in 0..2 {
                let bytes = why.to_string();
                let got = cache.get_or_decode(bytes.as_bytes(), ModelFormat::Step, |_, _| {
                    calls.set(calls.get() + 1);
                    Err(why)
                });
                assert_eq!(got.err(), Some(why));
            }
            assert_eq!(calls.get(), decoded, "{why}");
        }
    }

    /// PV-V3D-5.5
    #[test]
    fn a_full_cache_lets_go_of_what_was_not_used_longest() {
        let one = ENTRY + PreparedModel::from(triangle()).size();
        let cache = ModelCache::new(2 * one);
        let decoded = |name: &str| {
            let mut asked = false;
            let model = cache.get_or_decode(name.as_bytes(), ModelFormat::Step, |_, _| {
                asked = true;
                Ok(triangle())
            });
            assert!(model.is_ok());
            asked
        };
        assert!(decoded("a") && decoded("b"));
        assert!(!decoded("a"));
        assert!(decoded("c"), "takes the place of b");
        assert!(!decoded("a") && !decoded("c"));
        assert!(decoded("b"));
        assert_eq!(cache.held().size, 2 * one);
        // One that does not fit pushes nothing out.
        let small = ModelCache::new(one - 1);
        assert!(
            small
                .get_or_decode(b"a", ModelFormat::Step, |_, _| Ok(triangle()))
                .is_ok()
        );
        assert_eq!(small.held().entries.len(), 0);
    }

    /// PV-V3D-2.4
    #[test]
    fn a_host_decodes_the_models_it_finds_in_memory_through_a_cache() {
        use ecad_model::board::Model3d;
        use pcb_scene3d::loaders::MemoryModels;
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
}
