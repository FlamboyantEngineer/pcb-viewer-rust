//! Loading component model files into meshes.
//!
//! [`FileLoader`] reads STEP (with the `step` feature), VRML and STL, and the gzip-compressed
//! `.stpz` and `.wrz` forms of STEP and VRML. When the named file is missing or unreadable it
//! tries the same name with the other extensions, since ECAD libraries often ship a model as
//! both `.step` and `.wrl`. Other sources plug in by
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
///
/// Embedded files are compared by the identity of their shared bytes first
/// (`ModelSource::Embedded.data` is one `Arc` per file, cloned into every placement), so
/// building, hashing and comparing keys costs nothing per placement; contents are compared
/// only for two different buffers of the same name and size.
#[derive(Clone, Copy)]
pub struct ModelKey<'a> {
    name: &'a str,
    format: ModelFormat,
    embedded: Option<&'a [u8]>,
}

impl PartialEq for ModelKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.format == other.format
            && match (self.embedded, other.embedded) {
                (None, None) => true,
                (Some(a), Some(b)) => std::ptr::eq(a, b) || a == b,
                _ => false,
            }
    }
}

impl Eq for ModelKey<'_> {}

impl std::hash::Hash for ModelKey<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name.hash(state);
        self.format.hash(state);
        // The length only: equal keys must hash alike whether or not they share a buffer.
        self.embedded.map(<[u8]>::len).hash(state);
    }
}

impl<'a> ModelKey<'a> {
    /// Identify a referenced or embedded model. Generated bodies have no file.
    pub fn new(model: &'a Model3d) -> Option<Self> {
        let (name, embedded) = match &model.source {
            ModelSource::Path { path } => (path.as_str(), None),
            ModelSource::Embedded { name, data } => (name.as_str(), Some(&data[..])),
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
        let expanded = expand(path, |name| self.variable(name));
        let p = Path::new(&expanded);
        let mut names = vec![p.to_path_buf()];
        for ext in ["step", "stp", "STEP", "wrl", "stl", "stpz", "wrz"] {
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

    /// The value of a path variable: `vars`, then the environment. Like KiCad, a missing
    /// `KIPRJMOD` is the project directory (the first root), and `KISYS3DMOD` or any
    /// `KICAD<N>_3DMODEL_DIR` that is not set falls back to the newest
    /// `KICAD<N>_3DMODEL_DIR` that is.
    fn variable(&self, name: &str) -> Option<String> {
        let env: Vec<(String, String)> = std::env::vars().collect();
        let known = self
            .vars
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .chain(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        let root = self.roots.first().map(|r| r.to_string_lossy().into_owned());
        variable(name, known, root.as_deref())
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
                load_bytes(&bytes, model_format(&file.to_string_lossy()))
            }),
            ModelSource::Embedded { name, data } => {
                let format = match model.format {
                    ModelFormat::Unknown => model_format(name),
                    f => f,
                };
                load_bytes(data, format)
            }
            ModelSource::Extruded { .. } => None,
        }
    }
}

/// The format of a model file by its name: [`ModelFormat::from_path`], plus the compressed
/// `.stpz` (STEP) and `.wrz` (VRML) that [`load_bytes`] inflates.
pub fn model_format(name: &str) -> ModelFormat {
    match name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
    {
        Some(ext) if ext == "stpz" => ModelFormat::Step,
        Some(ext) if ext == "wrz" => ModelFormat::Wrl,
        _ => ModelFormat::from_path(name),
    }
}

/// Reads model bytes of a known format. Gzip-compressed bytes (`.stpz`, `.wrz`) are inflated
/// first, to at most [`crate::gzip::MAX_INFLATED`] bytes; their format is then taken from
/// the contents when `format` is unknown.
pub fn load_bytes(bytes: &[u8], format: ModelFormat) -> Option<LoadedModel> {
    if crate::gzip::is_gzip(bytes) {
        let inflated = crate::gzip::gunzip(bytes, crate::gzip::MAX_INFLATED)?;
        let format = match format {
            ModelFormat::Unknown => sniff(&inflated),
            f => f,
        };
        // A gzip file inside a gzip file is not a model.
        return (!crate::gzip::is_gzip(&inflated))
            .then(|| load_bytes(&inflated, format))
            .flatten();
    }
    let model = match format {
        ModelFormat::Wrl => crate::vrml::parse(&String::from_utf8_lossy(bytes)),
        ModelFormat::Stl => parse_stl(bytes),
        #[cfg(feature = "step")]
        ModelFormat::Step => crate::step::parse(&String::from_utf8_lossy(bytes)),
        _ => return None,
    }?;
    (!model.is_empty()).then_some(model)
}

/// The format a model file's text announces: a VRML header or a STEP exchange header.
fn sniff(bytes: &[u8]) -> ModelFormat {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map_or(&[][..], |i| &bytes[i..]);
    if start.starts_with(b"#VRML") {
        ModelFormat::Wrl
    } else if start.starts_with(b"ISO-10303-21") {
        ModelFormat::Step
    } else {
        ModelFormat::Unknown
    }
}

/// The version number of a `KICAD<N>_3DMODEL_DIR` name (0 when there is none).
fn model_dir_version(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("KICAD")?.strip_suffix("_3DMODEL_DIR")?;
    if digits.is_empty() {
        return Some(0);
    }
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
}

/// Resolves a path variable from `known` (name, value pairs, earlier ones win) with KiCad's
/// fallbacks: `KIPRJMOD` is `project`, and the 3D library variables of every KiCad version
/// (`KISYS3DMOD`, `KICAD<N>_3DMODEL_DIR`) stand for the newest one that is set.
pub fn variable<'a>(
    name: &str,
    known: impl Iterator<Item = (&'a str, &'a str)> + Clone,
    project: Option<&str>,
) -> Option<String> {
    if let Some((_, v)) = known.clone().find(|(k, _)| *k == name) {
        return Some(v.to_owned());
    }
    if name == "KIPRJMOD" {
        return project.map(str::to_owned);
    }
    if name != "KISYS3DMOD" && model_dir_version(name).is_none() {
        return None;
    }
    let mut best: Option<(u32, &str)> = None;
    for (k, v) in known {
        if let Some(n) = model_dir_version(k)
            && best.is_none_or(|(b, _)| n > b)
        {
            best = Some((n, v));
        }
    }
    best.map(|(_, v)| v.to_owned())
}

fn expand(path: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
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
        match lookup(name) {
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
        materials: vec![Material::from_srgb_f32(
            "stl",
            [0.3, 0.3, 0.32, 1.0],
            0.0,
            0.6,
        )],
        meshes: vec![mesh],
    })
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;

    #[test]
    fn embedded_keys_share_by_buffer_and_still_tell_contents_apart() {
        use std::collections::HashSet;
        use std::sync::Arc;
        let embedded = |data: &Arc<[u8]>| Model3d {
            source: ModelSource::Embedded {
                name: "m.stl".into(),
                data: Arc::clone(data),
            },
            ..Model3d::from_path("m.stl")
        };
        let one: Arc<[u8]> = Arc::from(&b"solid a"[..]);
        let copy: Arc<[u8]> = Arc::from(&b"solid a"[..]);
        let other: Arc<[u8]> = Arc::from(&b"solid b"[..]);
        let models: Vec<_> = [&one, &one, &one, &copy, &other]
            .into_iter()
            .map(embedded)
            .collect();
        let keys: HashSet<_> = models.iter().filter_map(ModelKey::new).collect();
        assert_eq!(keys.len(), 2);
    }

    /// S3-15: a gzip-compressed VRML box, named `.wrz` (a format `ecad-model` leaves unknown)
    /// or sniffed from its contents, loads like the plain file; the same for `.stpz` names.
    #[test]
    fn compressed_models_load_like_plain_ones() {
        use std::sync::Arc;
        let cube = "#VRML V2.0 utf8\nShape { geometry IndexedFaceSet {\n\
            coord Coordinate { point [0 0 0, 1 0 0, 1 1 0, 0 1 0, 0 0 1, 1 0 1, 1 1 1, 0 1 1] }\n\
            coordIndex [0 3 2 1 -1, 4 5 6 7 -1, 0 1 5 4 -1, 1 2 6 5 -1, 2 3 7 6 -1, 3 0 4 7 -1] } }\n";
        let plain = load_bytes(cube.as_bytes(), ModelFormat::Wrl).unwrap();
        let triangles = |m: &LoadedModel| m.meshes.iter().map(Mesh::triangle_count).sum::<usize>();
        assert_eq!(triangles(&plain), 12);
        let packed: Arc<[u8]> = crate::gzip::tests::gzip(cube.as_bytes(), Some("box.wrl")).into();
        for name in ["box.wrz", "BOX.WRZ", "box.bin"] {
            let model = Model3d {
                source: ModelSource::Embedded {
                    name: name.into(),
                    data: Arc::clone(&packed),
                },
                ..Model3d::from_path(name)
            };
            assert_eq!(model.format, ModelFormat::Unknown);
            let loaded = FileLoader::default().load(&model).unwrap();
            assert_eq!(loaded, plain, "{name}");
        }
        assert_eq!(model_format("box.wrz"), ModelFormat::Wrl);
        assert_eq!(model_format("part.STPZ"), ModelFormat::Step);
        assert_eq!(sniff(b"\n ISO-10303-21;"), ModelFormat::Step);
        // Damaged compressed data loads nothing.
        assert!(load_bytes(&packed[..packed.len() - 4], ModelFormat::Wrl).is_none());
    }

    #[test]
    fn expands_variables() {
        let vars: HashMap<String, String> =
            [("KICAD9_3DMODEL_DIR".to_owned(), "/lib/3d".to_owned())].into();
        let lookup = |name: &str| vars.get(name).cloned();
        assert_eq!(
            expand("${KICAD9_3DMODEL_DIR}/R.3dshapes/R.step", lookup),
            "/lib/3d/R.3dshapes/R.step"
        );
        assert_eq!(expand("$(NOPE_X)/a.wrl", lookup), "$(NOPE_X)/a.wrl");
    }

    #[test]
    fn kicad_path_variables_of_other_versions_and_the_project_resolve() {
        // S3-9: only KICAD9_3DMODEL_DIR is set; older names and KIPRJMOD still resolve.
        let loader = FileLoader {
            roots: vec![PathBuf::from("/board")],
            vars: [
                ("KICAD9_3DMODEL_DIR".to_owned(), "/lib/9".to_owned()),
                ("KICAD7_3DMODEL_DIR".to_owned(), "/lib/7".to_owned()),
            ]
            .into(),
        };
        let lookup = |name: &str| loader.variable(name);
        for (path, want) in [
            (
                "${KICAD6_3DMODEL_DIR}/R.3dshapes/R.wrl",
                "/lib/9/R.3dshapes/R.wrl",
            ),
            ("${KISYS3DMOD}/R.3dshapes/R.wrl", "/lib/9/R.3dshapes/R.wrl"),
            ("${KICAD7_3DMODEL_DIR}/R.wrl", "/lib/7/R.wrl"),
            ("${KICAD_3DMODEL_DIR}/R.wrl", "/lib/9/R.wrl"),
            ("${KIPRJMOD}/box.wrl", "/board/box.wrl"),
            (
                "${KICAD9_3DMODEL_DIRX}/a.wrl",
                "${KICAD9_3DMODEL_DIRX}/a.wrl",
            ),
        ] {
            assert_eq!(expand(path, lookup), want);
        }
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
