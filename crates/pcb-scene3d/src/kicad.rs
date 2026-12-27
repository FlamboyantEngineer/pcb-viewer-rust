//! Finding the model files that a KiCad board names: among the files of a project, which can be
//! in memory, and in the libraries of an installed KiCad.
//!
//! A board writes `${KICAD8_3DMODEL_DIR}/Package_SO.3dshapes/SOIC-8.step`. [`ModelResolver`]
//! turns this into files that exist, by KiCad's rules: the variables of the project, the
//! variables that a person set in KiCad, and a library variable of any version standing for the
//! newest library there is. [`ModelLibrary`] knows the folders outside the project and never
//! gives a file outside them.
//!
//! ```
//! use pcb_scene3d::kicad::{ModelIndex, ModelPlace, ModelResolver};
//!
//! let files = ["board/board.kicad_pcb", "board/parts/plug.wrl"].map(String::from);
//! let index = ModelIndex::new(files, "board", None);
//! let resolver = ModelResolver::new(&index);
//! let found = resolver.resolve("${KIPRJMOD}/parts/plug.step");
//! assert_eq!(found[0].name, "${KIPRJMOD}/parts/plug.wrl");
//! assert_eq!(found[0].place, ModelPlace::Project("board/parts/plug.wrl".into()));
//! ```

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ecad_model::Board;
use ecad_model::board::{Component, ModelSource};

use crate::loaders::{MODEL_EXTENSIONS, library_version, spellings};

/// Most bytes of KiCad's settings that are read.
const MAX_SETTINGS: u64 = 4 << 20;
/// How often a variable may stand for a path that starts with a variable again.
const MAX_EXPANSIONS: usize = 8;

/// The operating systems whose usual folders are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    /// Windows.
    Windows,
    /// macOS.
    Mac,
    /// Linux and other Unix systems.
    Unix,
}

impl System {
    /// The one this program runs on.
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Unix
        }
    }
}

/// Where a computer may have KiCad and its settings. [`Self::system`] gives the usual places;
/// a host with others, or a test, fills in its own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    /// Folders with one folder per installed version, such as `C:/Program Files/KiCad`. The
    /// models are in `10.0/share/kicad/3dmodels` below them.
    pub installs: Vec<PathBuf>,
    /// Folders of models that belong to whichever version is installed.
    pub models: Vec<PathBuf>,
    /// Folders with one folder per version that holds that version's `kicad_common.json`.
    pub settings: Vec<PathBuf>,
    /// Environment variables.
    pub variables: Vec<(String, String)>,
}

impl Places {
    /// The usual places on this computer.
    pub fn system() -> Self {
        Self::of(
            System::current(),
            crate::loaders::unicode_pairs(std::env::vars_os()),
        )
    }

    /// The usual places on a `system` with these environment variables.
    pub fn of(system: System, variables: Vec<(String, String)>) -> Self {
        let folder = |name: &str| {
            let same = |k: &str| match system {
                System::Windows => k.eq_ignore_ascii_case(name),
                System::Mac | System::Unix => k == name,
            };
            let (_, value) = variables.iter().find(|(k, v)| same(k) && !v.is_empty())?;
            Some(PathBuf::from(value))
        };
        let mut places = Self::default();
        match system {
            System::Windows => {
                // KiCad can also be installed for one user only.
                let programs = [
                    folder("ProgramFiles"),
                    folder("ProgramW6432"),
                    folder("LOCALAPPDATA").map(|d| d.join("Programs")),
                ];
                for dir in programs.into_iter().flatten().map(|d| d.join("KiCad")) {
                    if !places.installs.contains(&dir) {
                        places.installs.push(dir);
                    }
                }
                places.settings.extend(folder("APPDATA"));
            }
            System::Mac => {
                let bundle = "/Applications/KiCad/KiCad.app/Contents/SharedSupport/3dmodels";
                places.models.push(bundle.into());
                let home = folder("HOME");
                places
                    .settings
                    .extend(home.map(|h| h.join("Library/Preferences")));
            }
            System::Unix => {
                places.models.extend(
                    [
                        "/usr/share/kicad/3dmodels",
                        "/usr/local/share/kicad/3dmodels",
                    ]
                    .map(PathBuf::from),
                );
                let config = folder("XDG_CONFIG_HOME");
                let config = config.or_else(|| folder("HOME").map(|h| h.join(".config")));
                places.settings.extend(config);
            }
        }
        for dir in &mut places.settings {
            dir.push("kicad");
        }
        places.variables = variables;
        places
    }
}

/// The settings or the program folder of one KiCad version.
#[derive(Debug, Clone)]
struct Version<T> {
    major: u32,
    minor: u32,
    held: T,
}

/// The folders below `base` that are named by a version, newest major version first. The
/// releases of a major version come before its last minor numbers, which are test builds.
fn versions(base: &Path) -> Vec<Version<PathBuf>> {
    let entries = std::fs::read_dir(base).into_iter().flatten().flatten();
    let mut found: Vec<Version<PathBuf>> = entries
        .filter_map(|entry| {
            let name = entry.file_name();
            let (major, minor) = name.to_str()?.split_once('.')?;
            Some(Version {
                major: major.parse().ok()?,
                minor: minor.parse().ok()?,
                held: entry.path(),
            })
        })
        .collect();
    found.sort_by_key(|v| (Reverse(v.major), v.minor));
    found
}

/// The folders outside a project that KiCad takes models from.
#[derive(Debug, Clone, Default)]
pub struct ModelLibrary {
    /// The major version of the KiCad that wrote the board ([`board_version`]). The settings of
    /// this version are asked first, then those of the newest one.
    pub version: Option<u32>,
    /// The path variables a person set in each version.
    settings: Vec<Version<HashMap<String, PathBuf>>>,
    /// The model folder of each installed version.
    installs: Vec<Version<PathBuf>>,
    models: Vec<PathBuf>,
    /// The library variables of the environment.
    variables: Vec<(String, PathBuf)>,
}

impl ModelLibrary {
    /// Looks for KiCad in `places`. Reads the names of the installed versions and their settings,
    /// not the libraries, so keep the result while a board is open.
    pub fn find(places: &Places) -> Self {
        let mut installs = Vec::new();
        for base in &places.installs {
            for v in versions(base) {
                let models = v.held.join("share/kicad/3dmodels");
                if models.is_dir() {
                    installs.push(Version { held: models, ..v });
                }
            }
        }
        // Stable: of one version, the place listed first stays first.
        installs.sort_by_key(|v| (Reverse(v.major), v.minor));
        let mut settings = Vec::new();
        for base in &places.settings {
            for v in versions(base) {
                if let Some(held) = path_variables(&v.held.join("kicad_common.json")) {
                    settings.push(Version {
                        major: v.major,
                        minor: v.minor,
                        held,
                    });
                }
            }
        }
        // Only the names KiCad gives a meaning: a board must not reach into the environment.
        let library = |k: &str| library_version(k).is_some();
        let mut variables: Vec<(String, PathBuf)> = places
            .variables
            .iter()
            .filter(|(k, v)| library(k) && Path::new(v).is_absolute())
            .map(|(k, v)| (k.clone(), v.into()))
            .collect();
        variables.sort_by_key(|(k, _)| Reverse(library_version(k)));
        Self {
            version: None,
            settings,
            installs,
            models: places.models.clone(),
            variables,
        }
    }

    /// The folders that the path variable `name` can stand for, best first. A variable that a
    /// person set in KiCad is that folder. `KISYS3DMOD` and every `KICAD<n>_3DMODEL_DIR` also
    /// stand for the library of their own version and then for that of every other version,
    /// newest first, as KiCad keeps the old name when it saves an old board.
    pub fn folders(&self, name: &str) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        let mut add = |dir: &PathBuf| {
            if !out.contains(dir) {
                out.push(dir.clone());
            }
        };
        let own = library_version(name);
        let asked = self.version.or(own.filter(|v| *v > 0));
        let first = |v: &&Version<_>| Some(v.major) == asked;
        let settings = self.settings.iter();
        let in_order = settings.clone().filter(first).chain(settings);
        if let Some(dir) = in_order.clone().find_map(|v| v.held.get(name)) {
            add(dir);
        }
        let Some(own) = own else { return out };
        let exact = self.variables.iter().filter(|(k, _)| k == name);
        exact.for_each(|(_, dir)| add(dir));
        let installed = self.installs.iter().filter(|v| v.major == own);
        installed.for_each(|v| add(&v.held));
        self.variables.iter().for_each(|(_, dir)| add(dir));
        // What a person set under the name of another version.
        for v in in_order {
            let mut set: Vec<_> = v
                .held
                .iter()
                .filter_map(|(k, dir)| Some((library_version(k)?, dir)))
                .collect();
            set.sort_by_key(|(version, _)| Reverse(*version));
            for (_, dir) in set {
                add(dir);
            }
        }
        self.installs.iter().for_each(|v| add(&v.held));
        self.models.iter().for_each(add);
        out
    }

    /// The file `relative` in the folders of the variable `name`, in the first folder that has
    /// it. `None` for a path that leaves the folder, also through a link, and for one that is not
    /// a model file by its name.
    pub fn find_file(&self, name: &str, relative: &str) -> Option<PathBuf> {
        inside(&self.folders(name), relative)
    }
}

/// `relative` in the first of `folders` that has it, when the file really lies in that folder.
fn inside(folders: &[PathBuf], relative: &str) -> Option<PathBuf> {
    if relative.starts_with(['/', '\\'])
        || relative.contains(':')
        || relative.split(['/', '\\']).any(|part| part == "..")
        || !is_model(relative)
    {
        return None;
    }
    folders.iter().find_map(|folder| {
        let base = folder.canonicalize().ok()?;
        let file = base.join(relative).canonicalize().ok()?;
        (file.starts_with(&base) && file.is_file()).then_some(file)
    })
}

/// The absolute path variables in a `kicad_common.json`. A network path is left out: only asking
/// for it would sign in to the server it names.
fn path_variables(file: &Path) -> Option<HashMap<String, PathBuf>> {
    let settings = read_file(file, MAX_SETTINGS).ok()?;
    let settings: serde_json::Value = serde_json::from_slice(&settings).ok()?;
    let vars = settings.get("environment")?.get("vars")?.as_object()?;
    let vars = vars.iter().filter_map(|(name, value)| {
        let value = value.as_str()?;
        let network = value.starts_with(r"\\") || value.starts_with("//");
        let path = Path::new(value);
        (!network && path.is_absolute()).then(|| (name.clone(), path.to_owned()))
    });
    Some(vars.collect())
}

/// Reads a file of at most `limit` bytes.
///
/// # Errors
///
/// When it cannot be read or is larger.
pub fn read_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    let file = std::fs::File::open(path)?;
    // One more than allowed: the size a file states can change while it is read.
    file.take(limit.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the file is larger than the limit",
        ));
    }
    Ok(data)
}

/// The text variables of a project, from the contents of its `.kicad_pro`. Values that are not
/// text are left out.
pub fn text_variables(project: &[u8]) -> HashMap<String, String> {
    let project: serde_json::Value = serde_json::from_slice(project).unwrap_or_default();
    let vars = project.get("text_variables").and_then(|v| v.as_object());
    vars.into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
        .collect()
}

/// The paths of the visible models of `board` that are files of their own, with forward slashes.
/// Embedded files are left out.
pub fn model_paths(board: &Board) -> BTreeSet<String> {
    let models = board.components.iter().flat_map(Component::all_models);
    models
        .filter(|model| model.visible)
        .filter_map(|model| match &model.source {
            ModelSource::Path { path } if !path.starts_with(EMBEDDED) => {
                Some(path.replace('\\', "/"))
            }
            ModelSource::Path { .. }
            | ModelSource::Embedded { .. }
            | ModelSource::Extruded { .. } => None,
        })
        .collect()
}

/// How KiCad starts the path of a file inside the board.
const EMBEDDED: &str = "kicad-embed://";

/// The newest KiCad version that a library variable of the board's models names, the version
/// that last saved a part of it.
pub fn board_version(board: &Board) -> Option<u32> {
    let paths = model_paths(board);
    let versions = paths
        .iter()
        .filter_map(|p| library_version(split_variable(p).0?));
    versions.filter(|v| *v > 0).max()
}

/// The name of the variable that `path` starts with, as `${NAME}/` or `$(NAME)/`, and the rest.
pub fn split_variable(path: &str) -> (Option<&str>, &str) {
    let split = path
        .strip_prefix("${")
        .and_then(|s| s.split_once("}/"))
        .or_else(|| path.strip_prefix("$(").and_then(|s| s.split_once(")/")));
    split.map_or((None, path), |(name, rest)| (Some(name), rest))
}

fn is_model(path: &str) -> bool {
    let extension = path.rsplit_once('.').map_or("", |(_, e)| e);
    MODEL_EXTENSIONS
        .iter()
        .any(|e| e.eq_ignore_ascii_case(extension))
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// `path` without `.`, `..` and empty segments. `None` when it leaves the top folder.
fn normalized(path: &str) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop()?;
            }
            part => out.push(part),
        }
    }
    Some(out.join("/"))
}

/// The model files among the files of a project, by name.
#[derive(Debug, Clone, Default)]
pub struct ModelIndex {
    folder: String,
    root: Option<String>,
    by_name: HashMap<String, Vec<String>>,
}

impl ModelIndex {
    /// Lists the model files in `files`, paths with forward slashes from a common top folder.
    /// `folder` is where the board is (`KIPRJMOD`), from the same top. `root` is the top folder's
    /// own place on the disk, for boards that name their models by an absolute path.
    pub fn new(files: impl IntoIterator<Item = String>, folder: &str, root: Option<&Path>) -> Self {
        let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
        for path in files {
            if is_model(&path) {
                let name = file_name(&path).to_ascii_lowercase();
                by_name.entry(name).or_default().push(path);
            }
        }
        Self {
            folder: folder.to_owned(),
            root: root.map(|r| r.to_string_lossy().replace('\\', "/")),
            by_name,
        }
    }

    /// The file that `path` names: from the board's folder, from the top folder, or, when only
    /// one file fits, the one whose path ends with it. An absolute path names only the very file.
    pub fn find(&self, path: &str) -> Option<&str> {
        let same_name = self.by_name.get(&file_name(path).to_ascii_lowercase())?;
        if path.starts_with('/') || path.contains(':') {
            let root = self.root.as_ref()?.trim_end_matches('/');
            let wanted = |file: &&String| {
                let Some((top, rest)) = path.split_at_checked(root.len()) else {
                    return false;
                };
                let Some(rest) = rest.strip_prefix('/') else {
                    return false;
                };
                if cfg!(windows) {
                    top.eq_ignore_ascii_case(root) && rest.eq_ignore_ascii_case(file)
                } else {
                    top == root && rest == file.as_str()
                }
            };
            return same_name.iter().find(wanted).map(String::as_str);
        }
        let local = normalized(&format!("{}/{path}", self.folder))?;
        let from_top = normalized(path);
        for exact in std::iter::once(&local).chain(&from_top) {
            if let Some(file) = same_name.iter().find(|file| *file == exact) {
                return Some(file);
            }
        }
        let end = format!("/{}", from_top.as_ref().unwrap_or(&local)).to_ascii_lowercase();
        let mut fitting = same_name.iter().filter(|file| {
            file.eq_ignore_ascii_case(&local)
                || file.eq_ignore_ascii_case(&end[1..])
                || file.to_ascii_lowercase().ends_with(&end)
        });
        let file = fitting.next()?;
        fitting.next().is_none().then_some(file)
    }
}

/// Where a model file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPlace {
    /// A file of the project, as [`ModelIndex::new`] was given it.
    Project(String),
    /// A file of a library on the disk, for [`read_file`].
    Library(PathBuf),
}

/// A file that can stand for a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFile {
    /// The path the board gives, with the extension of the file found, so that a loader reads
    /// the file in its own format: [`MemoryModels`](crate::loaders::MemoryModels) finds it under
    /// this key.
    pub name: String,
    /// Where it is.
    pub place: ModelPlace,
}

/// Finds the files of the models of one board. Reads no model file itself.
#[derive(Debug, Clone)]
pub struct ModelResolver<'a> {
    index: &'a ModelIndex,
    variables: HashMap<String, String>,
    library: Option<&'a ModelLibrary>,
}

impl<'a> ModelResolver<'a> {
    /// A resolver that knows only the files of the project.
    pub fn new(index: &'a ModelIndex) -> Self {
        Self {
            index,
            variables: HashMap::new(),
            library: None,
        }
    }

    /// Knows the project's own variables ([`text_variables`]) too. A project can come from anyone,
    /// so its variables never name a place on the disk: an absolute one finds only files of the
    /// project.
    #[must_use]
    pub fn variables(mut self, variables: HashMap<String, String>) -> Self {
        self.variables = variables;
        self
    }

    /// Looks in the libraries of KiCad too, after the project.
    #[must_use]
    pub fn library(mut self, library: &'a ModelLibrary) -> Self {
        self.library = Some(library);
        self
    }

    /// The files that can stand for the model at `path`, best first: the named file, then the
    /// same name in the other formats, each in the project before the library. A caller that
    /// cannot read the first goes on with the next. Empty for a name that is not a model.
    pub fn resolve(&self, path: &str) -> Vec<ModelFile> {
        let path = path.replace('\\', "/");
        if path.starts_with(EMBEDDED) || !is_model(&path) {
            return Vec::new();
        }
        let mut target = path.clone();
        for _ in 0..MAX_EXPANSIONS {
            let (Some(name), rest) = split_variable(&target) else {
                break;
            };
            let Some(value) = self.variables.get(name) else {
                break;
            };
            let value = value.replace('\\', "/");
            target = format!("{}/{rest}", value.trim_end_matches('/'));
        }
        let (variable, relative) = split_variable(&target);
        let folders = match (self.library, variable) {
            (Some(library), Some(name)) if name != "KIPRJMOD" => library.folders(name),
            _ => Vec::new(),
        };
        let stem = path.rsplit_once('.').map_or(&*path, |(stem, _)| stem);
        let mut out: Vec<ModelFile> = Vec::new();
        for file in spellings(relative) {
            let project = self
                .index
                .find(&file)
                .map(|f| ModelPlace::Project(f.into()));
            let library = inside(&folders, &file).map(ModelPlace::Library);
            for place in project.into_iter().chain(library) {
                if !out.iter().any(|known| known.place == place) {
                    let extension = file.rsplit_once('.').map_or("", |(_, e)| e);
                    let name = format!("{stem}.{extension}");
                    out.push(ModelFile { name, place });
                }
            }
        }
        out
    }
}

/// A model file that [`read_models`] has read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReadModel {
    /// The path the board gives, with forward slashes.
    pub path: String,
    /// The file that stands for it.
    pub file: ModelFile,
    /// Its contents.
    pub data: Arc<Vec<u8>>,
}

/// Reads the file of every model that `board` names ([`model_paths`]), each once. `read` gives the
/// contents of a place, or `None` for one that it cannot read; then the next place that
/// [`ModelResolver::resolve`] knows is asked for. A model without any file is left out:
/// [`missing_models`](crate::loaders::missing_models) lists these.
///
/// ```
/// use pcb_scene3d::kicad::{ModelIndex, ModelPlace, ModelResolver, read_models};
/// use pcb_scene3d::loaders::MemoryModels;
///
/// // A web page has the files of a project in memory, and no library on a disk.
/// let project = std::collections::HashMap::from([
///     ("a.kicad_pcb".to_owned(), std::sync::Arc::new(Vec::new())),
/// ]);
/// let index = ModelIndex::new(project.keys().cloned(), "", None);
/// let board = ecad_model::Board::default();
/// let read = read_models(&board, &ModelResolver::new(&index), |place| match place {
///     ModelPlace::Project(path) => project.get(path).cloned(),
///     ModelPlace::Library(_) => None,
/// });
/// let files = read.into_iter().map(|model| (model.file.name, model.data));
/// let loader = MemoryModels { files: files.collect() };
/// # assert!(loader.files.is_empty());
/// ```
pub fn read_models(
    board: &Board,
    resolver: &ModelResolver<'_>,
    mut read: impl FnMut(&ModelPlace) -> Option<Arc<Vec<u8>>>,
) -> Vec<ReadModel> {
    let models = model_paths(board).into_iter().filter_map(|path| {
        let mut files = resolver.resolve(&path).into_iter();
        let (file, data) = files.find_map(|file| {
            let data = read(&file.place)?;
            Some((file, data))
        })?;
        Some(ReadModel { path, file, data })
    });
    models.collect()
}
