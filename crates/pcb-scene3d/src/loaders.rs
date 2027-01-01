//! Loading component model files into meshes.
//!
//! [`FileLoader`] reads STEP (with the `step` feature), VRML and STL, and the compressed `.stpz`,
//! `.stpa` and `.wrz` forms of STEP and VRML ([`crate::archive`]). When the named file is missing or unreadable it
//! tries the same name with the other extensions, since ECAD libraries often ship a model as
//! both `.step` and `.wrl`. [`MemoryModels`] does the same with files that are in memory. Other
//! sources plug in by implementing [`ModelLoader`]. [`missing_models`] tells which files a board
//! lacks.

mod memory;
pub(crate) mod packed;

pub use memory::MemoryModels;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ecad_model::Board;
use ecad_model::board::{Model3d, ModelFormat, ModelSource};

use crate::mesh::Mesh;
use crate::{Material, SceneOptions};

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

/// The name of the material of surfaces to which a STEP file gives no colour.
pub const UNCOLORED: &str = "uncolored";

/// Why a model was not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModelError {
    /// No file was found where the model points to.
    NotFound,
    /// A format, or a version of one, that is not read.
    Unsupported,
    /// The file does not follow its format, or has a coordinate that is not finite.
    Damaged,
    /// The file breaks the grammar of its format in this line, from 1. That is [`Self::Damaged`] with a
    /// place, which readers of text give where they know it: see [`Self::is_damaged`].
    DamagedAt {
        /// The line, of the file unpacked.
        line: u32,
    },
    /// The file has no surface to draw.
    Empty,
    /// The file needs more than a limit allows; names what there is too much of.
    TooLarge(&'static str),
    /// The loader gives no reason.
    Unknown,
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("the model file was not found"),
            Self::Unsupported => f.write_str("the model format is not supported"),
            Self::Damaged => f.write_str("the model file is damaged"),
            Self::DamagedAt { line } => write!(f, "the model file is damaged at line {line}"),
            Self::Empty => f.write_str("the model has no surface"),
            Self::TooLarge(what) => write!(f, "the model is too large: {what}"),
            Self::Unknown => f.write_str("the model was not loaded"),
        }
    }
}

impl std::error::Error for ModelError {}

/// What [`ModelError::TooLarge`] names in this crate.
const LIMITED: [&str; 13] = [
    "assembly placements",
    "bytes",
    "decoded size",
    "faces",
    "ids",
    "names",
    "nesting",
    "numbers",
    "references",
    "repeated shapes",
    "tessellated items",
    "triangles",
    "uncompressed size",
];

impl ModelError {
    /// Whether the file is damaged, at a known place or not.
    pub fn is_damaged(self) -> bool {
        matches!(self, Self::Damaged | Self::DamagedAt { .. })
    }

    /// A name to save it by, such as `damaged`, `damaged at line 7` or `too large: triangles`.
    pub fn code(self) -> String {
        let name = match self {
            Self::NotFound => "not found",
            Self::Unsupported => "unsupported",
            Self::Damaged => "damaged",
            Self::DamagedAt { line } => return format!("{DAMAGED_AT}{line}"),
            Self::Empty => "empty",
            Self::TooLarge(what) => return format!("too large: {what}"),
            Self::Unknown => "unknown",
        };
        name.to_owned()
    }

    /// The error with a [`Self::code`]. A text that is none gives [`Self::Unknown`]. Of a limit that a
    /// loader outside this crate has named, only that there was one is left.
    pub fn from_code(code: &str) -> Self {
        let line = code.strip_prefix(DAMAGED_AT).and_then(|l| l.parse().ok());
        if let Some(line) = line {
            return Self::DamagedAt { line };
        }
        match code {
            "not found" => Self::NotFound,
            "unsupported" => Self::Unsupported,
            "damaged" => Self::Damaged,
            "empty" => Self::Empty,
            _ => code
                .strip_prefix("too large: ")
                .map_or(Self::Unknown, |what| {
                    let known = LIMITED.into_iter().find(|name| *name == what);
                    Self::TooLarge(known.unwrap_or("over a limit of its loader"))
                }),
        }
    }
}

/// How the code of [`ModelError::DamagedAt`] begins.
const DAMAGED_AT: &str = "damaged at line ";

/// Saved as its [`ModelError::code`].
#[cfg(feature = "serde")]
impl serde::Serialize for ModelError {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&self.code())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ModelError {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        <String as serde::Deserialize>::deserialize(from).map(|code| Self::from_code(&code))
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
    /// Loads a model.
    ///
    /// # Errors
    ///
    /// Why the model cannot be found or read. A loader that does not know gives
    /// [`ModelError::Unknown`].
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError>;

    /// [`Self::try_load`] for a caller that has no use for the reason.
    fn load(&mut self, model: &Model3d) -> Option<LoadedModel> {
        self.try_load(model).ok()
    }
}

/// A loader of embedded files only, for a board that must not name files on this computer: one
/// from an unknown source, or one whose files a host has put into it.
#[derive(Debug, Clone, Copy, Default)]
pub struct EmbeddedModels;

impl ModelLoader for EmbeddedModels {
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError> {
        match &model.source {
            ModelSource::Path { .. } => Err(ModelError::NotFound),
            ModelSource::Embedded { .. } | ModelSource::Extruded { .. } => {
                FileLoader::default().try_load(model)
            }
        }
    }
}

/// A loader that loads nothing, so every component gets its placeholder.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoModels;

impl ModelLoader for NoModels {
    fn try_load(&mut self, _model: &Model3d) -> Result<LoadedModel, ModelError> {
        Err(ModelError::Unknown)
    }
}

/// File extensions of the model formats, best first: the same part is often shipped in several
/// of them, so a loader that misses the named file tries its siblings in this order.
pub const MODEL_EXTENSIONS: [&str; 12] = [
    "step", "stp", "wrl", "vrml", "stl", "stpz", "wrz", "igs", "iges", "stepz", "p21", "stpa",
];

/// Loads models from disk and from embedded data: STEP, IGES, VRML (`.wrl`) and STL.
///
/// By default a board can name any file that this program can read, as a person's own boards do. For the
/// boards of others use [`Self::confined`].
#[derive(Debug, Clone)]
pub struct FileLoader {
    /// Directories to try relative paths against, in order.
    pub roots: Vec<PathBuf>,
    /// Values for `${NAME}` and `$(NAME)` in model paths, such as `KICAD9_3DMODEL_DIR`.
    pub vars: HashMap<String, String>,
    /// Whether the environment variables of this process are used for names that `vars` does not have.
    pub environment: bool,
    /// Whether only files that really lie in one of `roots` are read, links followed. A library that `vars`
    /// names has to be a root too.
    pub only_roots: bool,
    /// Units and tolerance.
    pub options: ReadOptions,
}

impl Default for FileLoader {
    /// No roots and no variables of its own, with those of the environment and every file.
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            vars: HashMap::new(),
            environment: true,
            only_roots: false,
            options: ReadOptions::default(),
        }
    }
}

impl FileLoader {
    /// A loader that resolves relative paths against `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            roots: vec![root.into()],
            ..Self::default()
        }
    }

    /// A loader that reads files in `root` alone, whatever a board names, and gives the same models on
    /// every computer: it does not look at the environment.
    pub fn confined(root: impl Into<PathBuf>) -> Self {
        Self {
            environment: false,
            only_roots: true,
            ..Self::new(root)
        }
    }

    /// Expands variables and lists the existing files that could hold the model: the named
    /// file first, then the same name with the other [`MODEL_EXTENSIONS`], in lower and in
    /// upper case.
    pub fn candidates(&self, path: &str) -> Vec<PathBuf> {
        // `vars_os`: `std::env::vars` panics on a name or value that is not Unicode, which
        // cannot name a model directory anyway and is left out.
        let env =
            (self.environment && path.contains('$')).then(|| unicode_pairs(std::env::vars_os()));
        let env = env.unwrap_or_default();
        let expanded = expand(path, |name| self.variable(name, &env));
        let real = |root: &PathBuf| root.canonicalize().ok();
        let roots: Vec<PathBuf> = if self.only_roots {
            self.roots.iter().filter_map(real).collect()
        } else {
            Vec::new()
        };
        let is_there = |file: &Path| {
            let inside = |file: PathBuf| roots.iter().any(|root| file.starts_with(root));
            file.is_file() && (!self.only_roots || file.canonicalize().is_ok_and(inside))
        };
        let mut out: Vec<PathBuf> = Vec::new();
        // Where the file system ignores case, both spellings are the same file.
        let mut add = |file: PathBuf| {
            let name = file.as_os_str();
            if !out.iter().any(|o| o.as_os_str().eq_ignore_ascii_case(name)) {
                out.push(file);
            }
        };
        for c in spellings(&expanded).into_iter().map(PathBuf::from) {
            if c.is_absolute() {
                if is_there(&c) {
                    add(c);
                }
                continue;
            }
            for root in &self.roots {
                let full = root.join(&c);
                if is_there(&full) {
                    add(full);
                    break;
                }
            }
        }
        out
    }

    /// Whether nothing is missing to load the model: there is a file for it, or it needs none
    /// because it is embedded or built from its outline. No file is read.
    pub fn has(&self, model: &Model3d) -> bool {
        match &model.source {
            ModelSource::Path { path } => !self.candidates(path).is_empty(),
            ModelSource::Embedded { .. } | ModelSource::Extruded { .. } => true,
        }
    }

    /// The value of a path variable: `vars`, then `env`. Like KiCad, a missing
    /// `KIPRJMOD` is the project directory (the first root), and `KISYS3DMOD` or any
    /// `KICAD<N>_3DMODEL_DIR` that is not set falls back to the newest
    /// `KICAD<N>_3DMODEL_DIR` that is.
    fn variable(&self, name: &str, env: &[(String, String)]) -> Option<String> {
        let known = self
            .vars
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .chain(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        // A relative project directory would be joined to itself by candidates().
        // Resolve only the default here. Explicit variables still take precedence.
        let root = self.roots.first().filter(|_| name == "KIPRJMOD");
        let absolute = root
            .filter(|r| !r.has_root())
            .and_then(|r| std::path::absolute(r).ok());
        let root = absolute.as_ref().or(root).map(|r| r.to_string_lossy());
        variable(name, known, root.as_deref())
    }
}

impl ModelLoader for FileLoader {
    /// Of several files that could hold the model, the reason is the first one's.
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError> {
        match &model.source {
            ModelSource::Path { path } => {
                let mut reason = None;
                for file in self.candidates(path) {
                    let read = std::fs::read(&file)
                        .map_err(|_| ModelError::NotFound)
                        .and_then(|b| {
                            let format = model_format(&file.to_string_lossy());
                            read_bytes_with(&b, format, &self.options)
                        });
                    match read {
                        Ok(model) => return Ok(model),
                        Err(e) => reason = reason.or(Some(e)),
                    }
                }
                Err(reason.unwrap_or(ModelError::NotFound))
            }
            ModelSource::Embedded { name, data } => {
                let format = match model.format {
                    ModelFormat::Unknown => model_format(name),
                    f => f,
                };
                read_bytes_with(data, format, &self.options)
            }
            ModelSource::Extruded { .. } => Err(ModelError::Unsupported),
        }
    }
}

/// A model file that a component names and that is not there.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MissingModel {
    /// The component, by its place in [`Board::components`].
    pub component: usize,
    /// The path as the board gives it.
    pub path: String,
}

/// A model that a component shows and that was not loaded, from what draws or writes a board.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct FailedModel {
    /// The component, by its place in [`Board::components`].
    pub component: usize,
    /// The path as the board gives it, or the name of the embedded file.
    pub path: String,
    /// Why it was not loaded.
    pub error: ModelError,
}

/// The model files that a scene of `board` with these options needs and that are not there, for
/// every component that names one. `has` tells whether there is a file for a model, such as
/// [`FileLoader::has`] and [`MemoryModels::has`], and is asked once for each path. Nothing is
/// decoded, so a file that is there can still be damaged.
///
/// ```
/// use pcb_scene3d::loaders::{MemoryModels, missing_models};
///
/// let files = MemoryModels::default();
/// let board = ecad_model::Board::default();
/// let missing = missing_models(&board, &Default::default(), |model| files.has(model));
/// assert!(missing.is_empty());
/// ```
pub fn missing_models(
    board: &Board,
    options: &SceneOptions,
    mut has: impl FnMut(&Model3d) -> bool,
) -> Vec<MissingModel> {
    let mut known: HashMap<&str, bool> = HashMap::new();
    let mut missing = Vec::new();
    for (component, part) in board.components.iter().enumerate() {
        if part.do_not_populate && !options.show_dnp {
            continue;
        }
        for model in part.models_of(options.models).iter().filter(|m| m.visible) {
            if let ModelSource::Path { path } = &model.source
                && !*known.entry(path).or_insert_with(|| has(model))
            {
                missing.push(MissingModel {
                    component,
                    path: path.clone(),
                });
            }
        }
    }
    missing
}

/// `path` and the same name with the other [`MODEL_EXTENSIONS`], in lower and in upper case.
/// `path` has forward slashes.
pub fn spellings(path: &str) -> Vec<String> {
    // A name that starts with its only dot has no extension.
    let stem = ModelFormat::split_name(path)
        .filter(|(stem, _)| !stem.is_empty() && !stem.ends_with('/'))
        .map_or(path, |(stem, _)| stem);
    let mut out = vec![path.to_owned()];
    for extension in MODEL_EXTENSIONS {
        for extension in [extension.to_owned(), extension.to_ascii_uppercase()] {
            let other = format!("{stem}.{extension}");
            if !out.contains(&other) {
                out.push(other);
            }
        }
    }
    out
}

/// The pairs of `vars` whose name and value are both Unicode.
fn unicode_pairs(
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(String, String)> {
    vars.into_iter()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// The format of a model file by its name: [`ModelFormat::from_path`], which also names the
/// compressed `.stpz` (STEP) and `.wrz` (VRML) that [`read_bytes`] unpacks.
pub fn model_format(name: &str) -> ModelFormat {
    ModelFormat::from_path(name)
}

/// What the bytes of a model file do not say, and how finely its curves are cut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReadOptions {
    /// How far a chord may be off its curve in a STEP or IGES file, millimetres. 0.01 by default. A coarse value makes
    /// light meshes, for a web page.
    pub step_tolerance_mm: f64,
    /// The length of a VRML unit, millimetres. 2.54 by default, as in the libraries of KiCad; files of
    /// mechanical programs often have 1.
    pub vrml_unit_mm: f64,
    /// The length of an STL unit, millimetres. 1 by default.
    pub stl_unit_mm: f64,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            step_tolerance_mm: 0.01,
            vrml_unit_mm: crate::vrml::UNIT_MM,
            stl_unit_mm: 1.0,
        }
    }
}

/// Reads the bytes of a model file. A gzip or ZIP container (`.stpz`, `.wrz`) is taken off first, to at most
/// [`crate::gzip::MAX_INFLATED`] bytes. An unknown format is told from the contents ([`sniff_format`]).
///
/// # Errors
///
/// Why the bytes give no model.
pub fn read_bytes(bytes: &[u8], format: ModelFormat) -> Result<LoadedModel, ModelError> {
    read_bytes_with(bytes, format, &ReadOptions::default())
}

/// [`read_bytes`] with other units or another tolerance.
///
/// # Errors
///
/// As there.
pub fn read_bytes_with(
    bytes: &[u8],
    format: ModelFormat,
    options: &ReadOptions,
) -> Result<LoadedModel, ModelError> {
    let bytes = crate::archive::unpacked(bytes)?;
    let format = match format {
        ModelFormat::Unknown => sniff_format(&bytes),
        f => f,
    };
    let model = match format {
        ModelFormat::Wrl => crate::vrml::read(&bytes, options.vrml_unit_mm),
        ModelFormat::Stl => parse_stl(&bytes, options.stl_unit_mm),
        #[cfg(feature = "step")]
        ModelFormat::Step => crate::step::read_model(&bytes, options.step_tolerance_mm),
        #[cfg(feature = "step")]
        ModelFormat::Iges => crate::iges::to_step(&bytes)
            .and_then(|m| crate::step::read_model(m.step.as_bytes(), options.step_tolerance_mm)),
        _ => Err(ModelError::Unsupported),
    }?;
    usable(model)
}

/// A model that can be drawn, or why it cannot.
pub(crate) fn usable(model: LoadedModel) -> Result<LoadedModel, ModelError> {
    if model.is_empty() {
        return Err(ModelError::Empty);
    }
    // A coordinate beyond `f32` (a crafted `1.0E300`) becomes infinite and would break
    // camera fitting and the GLB bounds (S4-6); such a model is not drawn.
    let finite = model
        .meshes
        .iter()
        .all(|m| m.positions.iter().flatten().all(|v| v.is_finite()));
    finite.then_some(model).ok_or(ModelError::Damaged)
}

/// The format that the contents of a model file show, for a file without a name: the first words of STEP,
/// VRML and ASCII STL, the first lines of IGES, and a binary STL by its length. [`ModelFormat::Unknown`] for all else, also for
/// a compressed file.
pub fn sniff_format(bytes: &[u8]) -> ModelFormat {
    // The header of a binary STL can say anything.
    if binary_stl_parts(bytes).is_some_and(|(n, data)| n > 0 && is_exact(n, data)) {
        return ModelFormat::Stl;
    }
    let mut start = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    // A STEP file may begin with comments.
    loop {
        start = start.trim_ascii_start();
        let end = start
            .strip_prefix(b"/*")
            .and_then(|c| Some(&c[c.windows(2).position(|w| w == b"*/")? + 2..]));
        let Some(rest) = end else { break };
        start = rest;
    }
    if start.starts_with(b"#VRML") {
        ModelFormat::Wrl
    } else if start.starts_with(b"ISO-10303-21") {
        ModelFormat::Step
    } else if is_iges(bytes) {
        ModelFormat::Iges
    } else if is_solid(start) {
        ModelFormat::Stl
    } else {
        ModelFormat::Unknown
    }
}

/// Whether a file looks like an IGES file in the fixed form: the 80 columns of its first line end in `S` and
/// the number 1.
pub(crate) fn is_iges(bytes: &[u8]) -> bool {
    let mut lines = bytes.split(|b| matches!(b, b'\n' | b'\r'));
    let end = lines
        .find(|l| !l.trim_ascii().is_empty())
        .and_then(|l| l.get(72..))
        .and_then(|l| l.trim_ascii_end().strip_prefix(b"S"));
    end.and_then(|n| str::from_utf8(n).ok()?.trim_start().parse().ok()) == Some(1_u32)
}

/// Whether a text begins as an ASCII STL does.
fn is_solid(start: &[u8]) -> bool {
    let word = start.get(..5);
    word.is_some_and(|word| word.eq_ignore_ascii_case(b"solid"))
}

/// The number of triangles that a binary STL states, and its records.
fn binary_stl_parts(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let (header, data) = bytes.split_at_checked(84)?;
    let n = header.last_chunk::<4>()?;
    Some((u32::from_le_bytes(*n) as usize, data))
}

/// Whether the records of a binary STL are as many as it states. The number is not multiplied, which can
/// overflow on wasm32.
fn is_exact(n: usize, data: &[u8]) -> bool {
    data.len() / 50 == n && data.len().is_multiple_of(50)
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

/// The KiCad version whose library the variable `name` stands for: that of
/// `KICAD<n>_3DMODEL_DIR`, and 0 for `KICAD_3DMODEL_DIR` and the `KISYS3DMOD` of KiCad 5, which
/// name none. `None` for any other variable.
pub fn library_version(name: &str) -> Option<u32> {
    if name == "KISYS3DMOD" {
        return Some(0);
    }
    model_dir_version(name)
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
    library_version(name)?;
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

/// Reads binary or ASCII STL. `unit_mm` is the length of its unit in millimetres, which the file does not
/// say; 1 is usual. ASCII keywords read in any case and with any white space between them.
///
/// # Errors
///
/// [`ModelError::Damaged`] for a file that is neither.
pub fn parse_stl(bytes: &[u8], unit_mm: f64) -> Result<LoadedModel, ModelError> {
    // The header of a binary one can also start with "solid".
    let binary = binary_stl_parts(bytes);
    let exact_binary = binary.is_some_and(|(n, data)| is_exact(n, data));
    let start = bytes
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(bytes)
        .trim_ascii_start();
    let ascii = !exact_binary && is_solid(start);
    // The first word alone does not make a file ASCII: without a triangle in its text it can
    // still be a binary one with bytes after the last record.
    let mut mesh = ascii
        .then(|| ascii_stl(&String::from_utf8_lossy(start)))
        .flatten()
        .or_else(|| binary.and_then(|(n, data)| binary_stl(n, data)))
        .ok_or(ModelError::Damaged)?;
    for v in mesh.positions.iter_mut().flatten() {
        *v = (f64::from(*v) * unit_mm) as f32;
    }
    Ok(LoadedModel {
        materials: vec![Material::from_srgb_f32(
            "stl",
            [0.3, 0.3, 0.32, 1.0],
            0.0,
            0.6,
        )],
        meshes: vec![mesh],
    })
}

/// The triangles of an ASCII STL; `None` when it has none or a broken one.
fn ascii_stl(text: &str) -> Option<Mesh> {
    let mut mesh = Mesh::new("stl", 0);
    let mut tri = [[0.0; 3]; 3];
    let mut used = 0;
    let mut rest = text;
    while let Some(word) = next_word(&mut rest) {
        let is = |keyword: &str| word.eq_ignore_ascii_case(keyword);
        if is("vertex") {
            for axis in &mut tri[used] {
                *axis = next_word(&mut rest)?.parse().ok()?;
            }
            used += 1;
            if used == 3 {
                mesh.triangle(tri[0], tri[1], tri[2]);
                used = 0;
            }
        } else if used != 0 && (is("facet") || is("endfacet") || is("endloop")) {
            // A malformed facet must never borrow the next one's vertices.
            return None;
        } else if is("solid") || is("endsolid") {
            skip_name(&mut rest);
        }
    }
    (used == 0 && !mesh.is_empty()).then_some(mesh)
}

/// Takes the next word off `rest`.
fn next_word<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let text = rest.trim_start();
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let (word, after) = text.split_at(end);
    *rest = after;
    (!word.is_empty()).then_some(word)
}

/// Skips the name after `solid` or `endsolid`, which can hold any word: the rest of the line,
/// or in a file on one line what comes before the next `facet normal`. Reads no further than that, for a
/// line can have all solids of a file.
fn skip_name(rest: &mut &str) {
    loop {
        let here = *rest;
        let Some(word) = word_on_line(rest) else {
            return;
        };
        let mut next = *rest;
        if word.eq_ignore_ascii_case("facet")
            && word_on_line(&mut next).is_some_and(|w| w.eq_ignore_ascii_case("normal"))
        {
            *rest = here;
            return;
        }
    }
}

/// [`next_word`], if there is one before the end of the line.
fn word_on_line<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let is_end = |c: char| matches!(c, '\n' | '\r');
    *rest = rest.trim_start_matches(|c: char| c.is_whitespace() && !is_end(c));
    if rest.starts_with(is_end) {
        return None;
    }
    next_word(rest)
}

/// The first `n` triangles of binary STL records.
fn binary_stl(n: usize, data: &[u8]) -> Option<Mesh> {
    if n > data.len() / 50 {
        return None;
    }
    let mut mesh = Mesh::new("stl", 0);
    for record in data.as_chunks::<50>().0.iter().take(n) {
        let words = record[12..48].as_chunks::<4>().0;
        let f = |i: usize| f64::from(f32::from_le_bytes(words[i]));
        let v = |k: usize| [f(k * 3), f(k * 3 + 1), f(k * 3 + 2)];
        mesh.triangle(v(0), v(1), v(2));
    }
    (!mesh.is_empty()).then_some(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S6-8: an environment entry whose name or value is not Unicode is skipped, not a panic,
    /// and the others still resolve.
    #[cfg(unix)]
    #[test]
    fn a_non_unicode_environment_value_is_ignored() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let bad = || OsString::from_vec(b"caf\xe9".to_vec());
        let env = unicode_pairs([
            (OsString::from("BAD_VALUE"), bad()),
            (bad(), OsString::from("/bad/name")),
            (
                OsString::from("KICAD9_3DMODEL_DIR"),
                OsString::from("/models"),
            ),
        ]);
        assert_eq!(
            env,
            [("KICAD9_3DMODEL_DIR".to_owned(), "/models".to_owned())]
        );
        let known = env.iter().map(|(k, v)| (k.as_str(), v.as_str()));
        assert_eq!(
            variable("KICAD9_3DMODEL_DIR", known, None).as_deref(),
            Some("/models")
        );
        // The process environment goes through the same filter.
        let _ = FileLoader::new("/tmp").candidates("${KICAD9_3DMODEL_DIR}/R.step");
    }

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

    /// S3-15: a gzip-compressed VRML box, named `.wrz`
    /// or sniffed from its contents, loads like the plain file; the same for `.stpz` names.
    #[test]
    fn compressed_models_load_like_plain_ones() {
        use std::sync::Arc;
        let cube = "#VRML V2.0 utf8\nShape { geometry IndexedFaceSet {\n\
            coord Coordinate { point [0 0 0, 1 0 0, 1 1 0, 0 1 0, 0 0 1, 1 0 1, 1 1 1, 0 1 1] }\n\
            coordIndex [0 3 2 1 -1, 4 5 6 7 -1, 0 1 5 4 -1, 1 2 6 5 -1, 2 3 7 6 -1, 3 0 4 7 -1] } }\n";
        let plain = read_bytes(cube.as_bytes(), ModelFormat::Wrl).unwrap();
        let triangles = |m: &LoadedModel| m.meshes.iter().map(Mesh::triangle_count).sum::<usize>();
        assert_eq!(triangles(&plain), 12);
        let packed: Arc<[u8]> = crate::gzip::tests::gzip(cube.as_bytes(), Some("box.wrl")).into();
        for (name, named) in [
            ("box.wrz", ModelFormat::Wrl),
            ("BOX.WRZ", ModelFormat::Wrl),
            ("box.bin", ModelFormat::Unknown),
        ] {
            let model = Model3d {
                source: ModelSource::Embedded {
                    name: name.into(),
                    data: Arc::clone(&packed),
                },
                ..Model3d::from_path(name)
            };
            assert_eq!(model.format, named, "{name}");
            let loaded = FileLoader::default().load(&model).unwrap();
            assert_eq!(loaded, plain, "{name}");
        }
        assert_eq!(model_format("box.wrz"), ModelFormat::Wrl);
        assert_eq!(model_format("part.STPZ"), ModelFormat::Step);
        assert_eq!(sniff_format(b"\n ISO-10303-21;"), ModelFormat::Step);
        let commented = b"\xef\xbb\xbf/* the maker's */ /**/\nISO-10303-21;";
        assert_eq!(sniff_format(commented), ModelFormat::Step);
        assert_eq!(sniff_format(b"/* ISO-10303-21;"), ModelFormat::Unknown);
        // Damaged compressed data loads nothing.
        assert!(read_bytes(&packed[..packed.len() - 4], ModelFormat::Wrl).is_err());
    }

    #[test]
    fn a_refused_file_has_a_reason() {
        let wrl = |text: &str| read_bytes(text.as_bytes(), ModelFormat::Wrl);
        assert_eq!(wrl("#VRML V1.0 ascii"), Err(ModelError::Unsupported));
        assert_eq!(wrl("#VRML V2.0 utf8"), Err(ModelError::Empty));
        let nested = "Group { children [ ".repeat(300);
        assert_eq!(wrl(&nested), Err(ModelError::TooLarge("nesting")));
        let obj = read_bytes(b"v 0 0 0", ModelFormat::Unknown);
        assert_eq!(obj, Err(ModelError::Unsupported));
        let packed = crate::gzip::tests::gzip(b"#VRML V2.0 utf8", None);
        let cut = read_bytes(&packed[..packed.len() - 4], ModelFormat::Wrl);
        assert_eq!(cut, Err(ModelError::Damaged));
        assert_eq!(
            crate::gzip::gunzip(&packed, 4),
            Err(ModelError::TooLarge("uncompressed size"))
        );
        let far = "solid\nfacet\nouter loop\nvertex 0 0 0\nvertex 1e300 0 0\nvertex 0 1 0\n\
            endloop\nendfacet\nendsolid";
        let far = read_bytes(far.as_bytes(), ModelFormat::Stl);
        assert_eq!(far, Err(ModelError::Damaged));
        let missing = Model3d::from_path("no/such/part.wrl");
        assert_eq!(
            FileLoader::default().try_load(&missing),
            Err(ModelError::NotFound)
        );
        assert_eq!(NoModels.try_load(&missing), Err(ModelError::Unknown));
        let shown = ModelError::TooLarge("triangles").to_string();
        assert_eq!(shown, "the model is too large: triangles");
    }

    /// A model that ships only as `.vrml`, or with an upper-case extension, is found from disk
    /// as it is among dropped files.
    #[test]
    fn every_sibling_format_is_a_candidate_in_either_case() {
        // Candidate lookup only needs filenames. Keep the inputs read-only.
        let dir = std::path::absolute("tests/sibling-formats").unwrap();
        let loader = FileLoader::new(&dir);
        for (named, present) in [
            ("a.step", "a.vrml"),
            ("b.step", "b.WRL"),
            ("c.wrl", "c.STEP"),
        ] {
            let found = loader.candidates(named);
            assert_eq!(found.len(), 1, "{named}: {found:?}");
            let same = found[0].as_os_str();
            assert!(same.eq_ignore_ascii_case(dir.join(present)), "{found:?}");
        }
    }

    /// PV-V3D-8.5
    #[test]
    fn an_error_is_known_by_its_code() {
        for error in [
            ModelError::NotFound,
            ModelError::Unsupported,
            ModelError::Damaged,
            ModelError::Empty,
            ModelError::TooLarge("triangles"),
            ModelError::Unknown,
        ] {
            assert_eq!(ModelError::from_code(&error.code()), error);
        }
        assert_eq!(ModelError::from_code("other"), ModelError::Unknown);
        let foreign = ModelError::from_code(&ModelError::TooLarge("pages").code());
        assert!(matches!(foreign, ModelError::TooLarge(_)), "{foreign:?}");
    }

    #[test]
    fn a_relative_project_root_is_applied_once() {
        // Use a file already in the crate. Candidate lookup does not decode it.
        let loader = FileLoader::new("src");
        let expected = std::path::absolute("src/loaders.rs").unwrap();
        for path in ["${KIPRJMOD}/loaders.rs", "$(KIPRJMOD)/loaders.rs"] {
            assert_eq!(loader.candidates(path), std::slice::from_ref(&expected));
        }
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
            vars: [
                ("KICAD9_3DMODEL_DIR".to_owned(), "/lib/9".to_owned()),
                ("KICAD7_3DMODEL_DIR".to_owned(), "/lib/7".to_owned()),
            ]
            .into(),
            ..FileLoader::confined("/board")
        };
        let lookup = |name: &str| loader.variable(name, &[]);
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
    fn stl_distinguishes_solid_binary_headers_and_keeps_facets_separate() {
        let mut bytes = vec![0; 134];
        bytes[..5].copy_from_slice(b"solid");
        bytes[80..84].copy_from_slice(&1u32.to_le_bytes());
        bytes[108..112].copy_from_slice(&1f32.to_le_bytes());
        bytes[124..128].copy_from_slice(&1f32.to_le_bytes());
        assert_eq!(
            parse_stl(&bytes, 1.0).unwrap().meshes[0].normals[0],
            [0.0, 0.0, 1.0]
        );
        bytes[80..84].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_stl(&bytes, 1.0).is_err());
        let short = b"\xef\xbb\xbf  solid t\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendsolid t";
        assert_eq!(parse_stl(short, 1.0).unwrap().meshes[0].triangle_count(), 1);
        let broken = b"solid t\nfacet\nvertex 0 0 0\nvertex 1 0 0\nendfacet\nfacet\nvertex 0 1 0\nendfacet\nendsolid t";
        assert!(parse_stl(broken, 1.0).is_err());
    }

    #[test]
    fn ascii_stl() {
        let stl = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n";
        let mut padded = stl.to_vec();
        padded.extend([b' '; 40]);
        let m = parse_stl(&padded, 1.0).unwrap();
        assert_eq!(m.meshes[0].triangle_count(), 1);
        assert_eq!(m.meshes[0].normals[0], [0.0, 0.0, 1.0]);
    }
}
