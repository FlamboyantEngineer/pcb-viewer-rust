//! Loading component model files into meshes.
//!
//! [`FileLoader`] reads STEP (with the default `step` feature), VRML and STL. When the named
//! file is missing or unreadable it tries the same name with the other extensions, since ECAD
//! libraries often ship a model as both `.step` and `.wrl`. Other sources plug in by
//! implementing [`ModelLoader`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ecad_model::board::{Model3d, ModelFormat, ModelSource};

use crate::Material;
use crate::mesh::Mesh;

/// A model's meshes in its own frame, in millimetres. Each mesh's `material` indexes
/// `materials`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadedModel {
    /// Materials.
    pub materials: Vec<Material>,
    /// Meshes.
    pub meshes: Vec<Mesh>,
}

impl LoadedModel {
    /// Whether there is nothing to draw.
    pub fn is_empty(&self) -> bool {
        self.meshes.iter().all(Mesh::is_empty)
    }
}

/// Cache identity of a loadable asset. Placements belong to individual components,
/// while embedded files with matching names and sizes can still have different meshes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModelKey<'a> {
    name: &'a str,
    format: ModelFormat,
    embedded: Option<&'a [u8]>,
}

impl<'a> ModelKey<'a> {
    /// Identify a referenced or embedded model. Generated bodies have no file.
    pub fn new(model: &'a Model3d) -> Option<Self> {
        let (name, embedded) = match &model.source {
            ModelSource::Path { path } => (path.as_str(), None),
            ModelSource::Embedded { name, data } => (name.as_str(), Some(data.as_slice())),
            ModelSource::Extruded { .. } => return None,
        };
        Some(Self {
            name,
            format: model.format,
            embedded,
        })
    }

    /// The source path or embedded file name, for display.
    pub fn name(self) -> &'a str {
        self.name
    }
}

/// Turns a component model into meshes.
pub trait ModelLoader {
    /// Loads a model, or `None` when it cannot be found or read.
    fn load(&mut self, model: &Model3d) -> Option<LoadedModel>;
}

/// A loader that loads nothing, so every component gets its placeholder.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoModels;

impl ModelLoader for NoModels {
    fn load(&mut self, _model: &Model3d) -> Option<LoadedModel> {
        None
    }
}

/// Loads models from disk and from embedded data: STEP, VRML (`.wrl`) and STL.
#[derive(Debug, Clone, Default)]
pub struct FileLoader {
    /// Directories to try relative paths against, in order.
    pub roots: Vec<PathBuf>,
    /// Values for `${NAME}` and `$(NAME)` in model paths, such as `KICAD9_3DMODEL_DIR`.
    /// Environment variables are used for names not listed here.
    pub vars: HashMap<String, String>,
}

impl FileLoader {
    /// A loader that resolves relative paths against `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            roots: vec![root.into()],
            vars: HashMap::new(),
        }
    }

    /// Expands variables and lists the existing files that could hold the model: the named
    /// file first, then the same name with the other model extensions.
    pub fn candidates(&self, path: &str) -> Vec<PathBuf> {
        let expanded = expand(path, &self.vars);
        let p = Path::new(&expanded);
        let mut names = vec![p.to_path_buf()];
        for ext in ["step", "stp", "STEP", "wrl", "stl"] {
            let alt = p.with_extension(ext);
            if !names.contains(&alt) {
                names.push(alt);
            }
        }
        let mut out = Vec::new();
        for c in names {
            if c.is_absolute() {
                if c.is_file() {
                    out.push(c);
                }
                continue;
            }
            for root in &self.roots {
                let full = root.join(&c);
                if full.is_file() {
                    out.push(full);
                    break;
                }
            }
        }
        out
    }

    /// The first existing candidate file, see [`FileLoader::candidates`].
    pub fn resolve(&self, path: &str) -> Option<PathBuf> {
        self.candidates(path).into_iter().next()
    }
}

impl ModelLoader for FileLoader {
    fn load(&mut self, model: &Model3d) -> Option<LoadedModel> {
        match &model.source {
            ModelSource::Path { path } => self.candidates(path).into_iter().find_map(|file| {
                let bytes = std::fs::read(&file).ok()?;
                load_bytes(&bytes, ModelFormat::from_path(&file.to_string_lossy()))
            }),
            ModelSource::Embedded { name, data } => {
                let format = match model.format {
                    ModelFormat::Unknown => ModelFormat::from_path(name),
                    f => f,
                };
                load_bytes(data, format)
            }
            ModelSource::Extruded { .. } => None,
        }
    }
}

/// Reads model bytes of a known format.
pub fn load_bytes(bytes: &[u8], format: ModelFormat) -> Option<LoadedModel> {
    let model = match format {
        ModelFormat::Wrl => crate::vrml::parse(&String::from_utf8_lossy(bytes)),
        ModelFormat::Stl => parse_stl(bytes),
        #[cfg(feature = "step")]
        ModelFormat::Step => crate::step::parse(&String::from_utf8_lossy(bytes)),
        _ => return None,
    }?;
    (!model.is_empty()).then_some(model)
}

fn expand(path: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let close = match after.chars().next() {
            Some('{') => '}',
            Some('(') => ')',
            _ => {
                out.push('$');
                rest = after;
                continue;
            }
        };
        let Some(end) = after.find(close) else {
            out.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let name = &after[1..end];
        match vars.get(name).cloned().or_else(|| std::env::var(name).ok()) {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[i..=i + end + 1]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out.replace('\\', "/")
}

/// Reads binary or ASCII STL, assumed to be in millimetres.
pub fn parse_stl(bytes: &[u8]) -> Option<LoadedModel> {
    let mut mesh = Mesh::new("stl", 0);
    let is_ascii = bytes.starts_with(b"solid") && bytes.len() >= 84 && {
        let n = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        84 + n * 50 != bytes.len()
    };
    if is_ascii {
        let text = String::from_utf8_lossy(bytes);
        let mut verts: Vec<[f64; 3]> = Vec::new();
        for line in text.lines() {
            let mut it = line.split_whitespace();
            if it.next() == Some("vertex") {
                let v: Vec<f64> = it.filter_map(|t| t.parse().ok()).collect();
                if v.len() == 3 {
                    verts.push([v[0], v[1], v[2]]);
                }
            }
        }
        for t in verts.as_chunks::<3>().0 {
            mesh.triangle(t[0], t[1], t[2]);
        }
    } else {
        if bytes.len() < 84 {
            return None;
        }
        let n = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        let f = |o: usize| {
            f64::from(f32::from_le_bytes([
                bytes[o],
                bytes[o + 1],
                bytes[o + 2],
                bytes[o + 3],
            ]))
        };
        for i in 0..n {
            let o = 84 + i * 50;
            if o + 50 > bytes.len() {
                break;
            }
            let v = |k: usize| [f(o + 12 + k * 12), f(o + 16 + k * 12), f(o + 20 + k * 12)];
            mesh.triangle(v(0), v(1), v(2));
        }
    }
    Some(LoadedModel {
        materials: vec![Material {
            name: "stl".into(),
            color: [0.3, 0.3, 0.32, 1.0],
            metallic: 0.0,
            roughness: 0.6,
        }],
        meshes: vec![mesh],
    })
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;

    #[test]
    fn expands_variables() {
        let vars: HashMap<String, String> =
            [("KICAD9_3DMODEL_DIR".to_owned(), "/lib/3d".to_owned())].into();
        assert_eq!(
            expand("${KICAD9_3DMODEL_DIR}/R.3dshapes/R.step", &vars),
            "/lib/3d/R.3dshapes/R.step"
        );
        assert_eq!(expand("$(NOPE_X)/a.wrl", &vars), "$(NOPE_X)/a.wrl");
    }

    #[test]
    fn ascii_stl() {
        let stl = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n";
        let mut padded = stl.to_vec();
        padded.extend([b' '; 40]);
        let m = parse_stl(&padded).unwrap();
        assert_eq!(m.meshes[0].triangle_count(), 1);
        assert_eq!(m.meshes[0].normals[0], [0.0, 0.0, 1.0]);
    }
}
