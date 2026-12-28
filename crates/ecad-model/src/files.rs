//! How a program hands a reader the files of a project that it holds in memory, in an archive or on disk.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::ops::Deref;
use std::path::{Path, PathBuf};

use crate::Design;

mod found;

pub use found::{FoundDesign, FoundKind, PathList, Respelled};

/// Files by path, for the readers. Paths are as the reader builds them from the name of the project and the links in
/// its documents, with `/` between folders.
///
/// Closures and maps of bytes are sources too:
///
/// ```
/// use std::collections::BTreeMap;
/// use ecad_model::files::SourceFiles;
///
/// let mut files = BTreeMap::from([("main.kicad_sch".to_owned(), b"(kicad_sch)".to_vec())]);
/// assert_eq!(files.read("main.kicad_sch")?.as_deref(), Some(&b"(kicad_sch)"[..]));
/// assert_eq!(files.read("other.kicad_sch")?, None);
/// # Ok::<(), std::io::Error>(())
/// ```
pub trait SourceFiles {
    /// The bytes of a file, or `None` when there is none at this path.
    ///
    /// # Errors
    /// When the file is there and cannot be read, such as one that another program has locked.
    fn read(&mut self, path: &str) -> io::Result<Option<Cow<'_, [u8]>>>;
}

impl<F: FnMut(&str) -> io::Result<Option<Vec<u8>>>> SourceFiles for F {
    fn read(&mut self, path: &str) -> io::Result<Option<Cow<'_, [u8]>>> {
        Ok(self(path)?.map(Cow::Owned))
    }
}

impl<B: Deref<Target: AsRef<[u8]>>> SourceFiles for BTreeMap<String, B> {
    fn read(&mut self, path: &str) -> io::Result<Option<Cow<'_, [u8]>>> {
        Ok(self
            .get(path)
            .map(|bytes| Cow::Borrowed(bytes.deref().as_ref())))
    }
}

impl<B: Deref<Target: AsRef<[u8]>>, S: std::hash::BuildHasher> SourceFiles
    for HashMap<String, B, S>
{
    fn read(&mut self, path: &str) -> io::Result<Option<Cow<'_, [u8]>>> {
        Ok(self
            .get(path)
            .map(|bytes| Cow::Borrowed(bytes.deref().as_ref())))
    }
}

/// A borrowed source is one too, so that a reader can put it into a [`Tracked`].
impl SourceFiles for &mut (dyn SourceFiles + '_) {
    fn read(&mut self, path: &str) -> io::Result<Option<Cow<'_, [u8]>>> {
        (**self).read(path)
    }
}

/// The files of a folder on disk.
///
/// A path leads from the folder on, also out of it with `..`, and an absolute path is taken as it is. A program that
/// opens projects of people it does not trust gives its readers a source that allows less.
///
/// ```
/// use ecad_model::files::{Folder, SourceFiles};
///
/// let mut files = Folder::new(env!("CARGO_MANIFEST_DIR"));
/// assert!(files.read("src/lib.rs")?.is_some());
/// assert_eq!(files.read("src/none.rs")?, None);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    root: PathBuf,
    any_case: bool,
}

impl Folder {
    /// The files below `root`. An empty path is the current folder.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let here = root.as_os_str().is_empty();
        Self {
            root: if here { PathBuf::from(".") } else { root },
            any_case: false,
        }
    }

    /// Also finds files and folders whose names differ in case only, for projects from Windows. The exact name comes
    /// first, then the others in the order of their names.
    #[must_use]
    pub fn ignoring_case(mut self) -> Self {
        self.any_case = true;
        self
    }

    /// The paths of all files in the folder and in those below it, in alphabetical order and with `/` between folders:
    /// what the readers look for designs in.
    ///
    /// Files and folders whose names begin with a dot, such as `.git`, are left out. So is what cannot be listed below the
    /// folder, and links to folders are not followed.
    ///
    /// ```
    /// use ecad_model::files::Folder;
    ///
    /// let paths = Folder::new(env!("CARGO_MANIFEST_DIR")).paths()?;
    /// assert!(paths.iter().any(|path| path == "src/lib.rs"));
    /// # Ok::<(), std::io::Error>(())
    /// ```
    ///
    /// # Errors
    /// When the folder itself cannot be listed.
    pub fn paths(&self) -> io::Result<Vec<String>> {
        let mut paths = Vec::new();
        let mut folders = Vec::new();
        list_folder(std::fs::read_dir(&self.root)?, "", &mut folders, &mut paths);
        while let Some((folder, name)) = folders.pop() {
            if let Ok(entries) = std::fs::read_dir(folder) {
                list_folder(entries, &format!("{name}/"), &mut folders, &mut paths);
            }
        }
        paths.sort_unstable();
        Ok(paths)
    }
}

/// Adds the files among `entries` to `paths` and the folders to `folders`, each with `before` in front of its name.
fn list_folder(
    entries: std::fs::ReadDir,
    before: &str,
    folders: &mut Vec<(PathBuf, String)>,
    paths: &mut Vec<String>,
) {
    for entry in entries.flatten() {
        // A name that is not Unicode cannot be asked for by a path of text.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let name = format!("{before}{name}");
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            folders.push((entry.path(), name));
        } else if entry.path().is_file() {
            paths.push(name);
        }
    }
}

/// A file where a directory was expected also makes the requested path absent.
fn if_present<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    use io::ErrorKind::{NotADirectory, NotFound};
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Ok(None),
        Err(e) => Err(e),
    }
}

impl SourceFiles for Folder {
    fn read(&mut self, path: &str) -> io::Result<Option<Cow<'_, [u8]>>> {
        let mut found = if_present(std::fs::read(self.root.join(path)))?;
        if found.is_none()
            && self.any_case
            && !Path::new(path).is_absolute()
            && let Some(file) = find_ignoring_case(&self.root, path)?
        {
            found = if_present(std::fs::read(file))?;
        }
        Ok(found.map(Cow::Owned))
    }
}

/// Search depth first so a folder without the file gives way to the next spelling.
/// A long run of separators in a project link must not exhaust the call stack.
fn find_ignoring_case(folder: &Path, path: &str) -> io::Result<Option<PathBuf>> {
    let mut pending = vec![(folder.to_path_buf(), path)];
    while let Some((mut candidate, tail)) = pending.pop() {
        let (part, rest) = tail.split_once('/').unwrap_or((tail, ""));
        if part.is_empty() && rest.is_empty() {
            if if_present(candidate.metadata())?.is_some_and(|m| m.is_file()) {
                return Ok(Some(candidate));
            }
            continue;
        }
        if matches!(part, "" | "." | "..") {
            candidate.push(part);
            pending.push((candidate, rest));
            continue;
        }
        let Some(entries) = if_present(std::fs::read_dir(&candidate))? else {
            continue;
        };
        let name = part.to_lowercase();
        let mut names = Vec::new();
        for entry in entries {
            let spelling = entry?.file_name();
            if spelling.to_str().is_some_and(|n| n.to_lowercase() == name) {
                names.push(spelling);
            }
        }
        names.sort_unstable_by(|a, b| (a != part, a).cmp(&(b != part, b)));
        pending.extend(names.into_iter().rev().map(|n| (candidate.join(n), rest)));
    }
    Ok(None)
}

/// A design with the files it was read from.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Loaded {
    /// The design.
    pub design: Design,
    /// The files that were read, in alphabetical order. When one of them changes, the design is out of date.
    pub read: Vec<String>,
    /// The files that were asked for and are not there, or cannot be read, in alphabetical order. A new file at such
    /// a path can change the design.
    pub missing: Vec<String>,
}

/// A source that remembers what a reader asked for. It takes a source or borrows one:
///
/// ```
/// use ecad_model::Design;
/// use ecad_model::files::{Loaded, SourceFiles, Tracked};
///
/// fn read(files: &mut dyn SourceFiles) -> std::io::Result<Loaded> {
///     let mut files = Tracked::new(files);
///     files.read("main.kicad_pcb")?;
///     Ok(files.loaded(Design::default()))
/// }
/// let loaded = read(&mut |_: &str| Ok(None))?;
/// assert_eq!(loaded.missing, ["main.kicad_pcb"]);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug)]
pub struct Tracked<S> {
    source: S,
    read: BTreeSet<String>,
    missing: BTreeSet<String>,
}

impl<S: SourceFiles> Tracked<S> {
    /// Remembers what is read from `source`.
    pub fn new(source: S) -> Self {
        Self {
            source,
            read: BTreeSet::new(),
            missing: BTreeSet::new(),
        }
    }

    /// The design together with the files that were asked for.
    pub fn loaded(self, design: Design) -> Loaded {
        Loaded {
            design,
            read: self.read.into_iter().collect(),
            missing: self.missing.into_iter().collect(),
        }
    }
}

impl<S: SourceFiles> SourceFiles for Tracked<S> {
    fn read(&mut self, path: &str) -> io::Result<Option<Cow<'_, [u8]>>> {
        let found = self.source.read(path);
        let list = if matches!(found, Ok(Some(_))) {
            &mut self.read
        } else {
            &mut self.missing
        };
        list.insert(path.to_owned());
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_learns_what_was_read_and_what_is_missing() {
        // PV-JSON-5.1, PV-JSON-5.2
        let disk = |path: &str| match path {
            "a.kicad_pcb" => Ok(Some(b"board".to_vec())),
            "locked.kicad_sch" => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            _ => Ok(None),
        };
        let mut files = Tracked::new(disk);
        assert_eq!(
            files.read("a.kicad_pcb").unwrap().as_deref(),
            Some(&b"board"[..])
        );
        assert_eq!(files.read("b.kicad_sch").unwrap(), None);
        let error = files.read("locked.kicad_sch").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let loaded = files.loaded(Design::default());
        assert_eq!(loaded.read, ["a.kicad_pcb"]);
        assert_eq!(loaded.missing, ["b.kicad_sch", "locked.kicad_sch"]);
    }

    #[test]
    fn a_folder_is_a_source() {
        // PV-JSON-5.3
        let root = std::env::temp_dir().join(format!("ecad-model-folder-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        for (file, text) in [
            ("Sheets/Power.SchDoc", "power"),
            ("sheets/io.SchDoc", "io"),
            ("top.SchDoc", "top"),
        ] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let read = |files: &mut Folder, path: &str| {
            let bytes = files.read(path).unwrap();
            bytes.map(|b| String::from_utf8(b.into_owned()).unwrap())
        };
        let is = |text: &str| Some(text.to_owned());
        let mut exact = Folder::new(&root);
        assert_eq!(read(&mut exact, "top.SchDoc"), is("top"));
        assert_eq!(read(&mut exact, "none.SchDoc"), None);
        // A file where the path has a folder.
        assert_eq!(read(&mut exact, "top.SchDoc/x"), None);
        // A folder is there, and is no file.
        assert!(exact.read("Sheets").is_err());

        let mut any = Folder::new(&root).ignoring_case();
        assert_eq!(read(&mut any, "SHEETS/power.schdoc"), is("power"));
        assert_eq!(read(&mut any, "SHEETS/IO.schdoc"), is("io"));
        assert_eq!(read(&mut any, "./sheets/../TOP.SchDoc"), is("top"));
        assert_eq!(read(&mut any, "Sheets/none.SchDoc"), None);
        assert_eq!(read(&mut any, "TOP.SchDoc/x"), None);
        if !root.join("SHEETS").try_exists().unwrap() {
            // Only a case-sensitive volume can hold both spellings.
            std::fs::write(root.join("Sheets/io.SchDoc"), "other").unwrap();
            assert_eq!(read(&mut any, "sheets/IO.schdoc"), is("io"));
            assert_eq!(read(&mut any, "SHEETS/IO.schdoc"), is("other"));
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("Loop", root.join("Loop")).unwrap();
            assert!(any.read("LOOP").is_err());
            assert!(any.read("LOOP/part").is_err());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_lists_its_files() {
        // PV-JSON-5.6
        let root = std::env::temp_dir().join(format!("ecad-model-paths-{}", std::process::id()));
        for file in [
            "b/c/x.kicad_sch",
            "b/y.txt",
            "a.kicad_pcb",
            ".git/config",
            ".hidden",
        ] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, root.join("b/loop")).unwrap();
            std::os::unix::fs::symlink("nowhere", root.join("b/broken")).unwrap();
        }
        let paths = Folder::new(&root).paths().unwrap();
        assert_eq!(paths, ["a.kicad_pcb", "b/c/x.kicad_sch", "b/y.txt"]);
        let mut files = Folder::new(&root);
        assert!(paths.iter().all(|path| files.read(path).unwrap().is_some()));
        assert!(Folder::new(root.join("none")).paths().is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn case_search_reports_directory_and_metadata_errors() {
        // PV-JSON-5.3
        let invalid = Path::new("invalid\0folder");
        for path in ["sheet.schdoc", ""] {
            let error = find_ignoring_case(invalid, path).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn repeated_separators_do_not_limit_case_search_depth() {
        // PV-JSON-5.3
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = format!("src{}LIB.RS", "/".repeat(100_000));
        assert_eq!(
            find_ignoring_case(root, &path).unwrap(),
            Some(root.join("src/lib.rs"))
        );
    }

    #[test]
    fn bytes_held_in_memory_are_lent_and_not_copied() {
        // PV-JSON-5.1
        let bytes = std::sync::Arc::new(vec![1_u8, 2, 3]);
        let mut files = BTreeMap::from([("x.PcbDoc".to_owned(), std::sync::Arc::clone(&bytes))]);
        let Some(Cow::Borrowed(lent)) = SourceFiles::read(&mut files, "x.PcbDoc").unwrap() else {
            panic!("copied");
        };
        assert!(std::ptr::eq(lent, bytes.as_slice()));
    }
}
