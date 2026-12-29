//! The designs that a reader finds among many files.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io;

use super::{Loaded, SourceFiles, Tracked};
use crate::{Design, SourceFormat};

/// A design among many files: what to show in a list, and what its reader opens.
///
/// The readers find them, such as `kicad_tools::find_designs` and `altium_tools::find_designs`, and open them with
/// their `open_design`. A program with several readers puts their lists together and goes by [`FoundDesign::format`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundDesign {
    /// Whose reader opens it.
    pub format: SourceFormat,
    /// What it is.
    pub kind: FoundKind,
    /// The file that it is known by, or the folder of a library that is one. No other design that the same reader
    /// found has this path.
    pub path: String,
    /// The name of that file or folder. A project goes without the ending.
    pub name: String,
    /// The files that hold it, each once and in the reader's order. Those that only add settings are not here.
    pub files: Vec<String>,
}

impl FoundDesign {
    /// The folder that [`Self::path`] is in, without a `/` at the end. Empty for one that is in none.
    pub fn folder(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(folder, _)| folder)
    }

    /// Reads a project using the spelling of its files both for lookup and in the returned design.
    /// Files outside the list, such as settings, are still requested and tracked as given.
    ///
    /// # Errors
    /// Returns the error from the project reader.
    pub fn load_project<E>(
        &self,
        source: &mut dyn SourceFiles,
        read: impl FnOnce(&mut dyn SourceFiles) -> Result<Design, E>,
    ) -> Result<Loaded, E> {
        let paths = std::iter::once(&self.path).chain(&self.files);
        let list = PathList::from_paths(paths.map(String::as_str));
        let mut tracked = Tracked::new(source);
        let mut files = Respelled::new(list, &mut tracked);
        let mut design = read(&mut files)?;
        files.list.respell(&mut design);
        Ok(tracked.loaded(design))
    }
}

/// What a [`FoundDesign`] is. Projects come first in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum FoundKind {
    /// A project file, with the board and the sheets that belong to it.
    Project,
    /// A board or a root sheet that no project file claims, with the files that belong to it.
    WithoutProject,
    /// One board or sheet that is read alone.
    Document,
    /// Symbols or footprints: a file, or a folder with a file for each.
    Library,
}

/// Paths to look up as a design writes them: `\` for `/`, `.` and `..` in them, and in another case where no path
/// has the exact spelling, because projects made on Windows are not strict about it.
///
/// ```
/// use ecad_model::files::PathList;
///
/// let paths = ["amp/Sheets/Power.SchDoc", "amp/amp.PrjPcb"];
/// let list = PathList::new(&paths);
/// assert_eq!(list.find(r"amp\lib\..\sheets\POWER.SchDoc"), Some("amp/Sheets/Power.SchDoc"));
/// assert_eq!(list.find("Power.SchDoc"), None);
/// ```
#[derive(Debug, Clone, Default)]
pub struct PathList<'a> {
    exact: HashSet<&'a str>,
    folded: HashMap<String, &'a str>,
}

impl<'a> PathList<'a> {
    /// The list of `paths`. Of those that differ in case only, the first one stands for the spellings that no path has.
    pub fn new<P: AsRef<str>>(paths: &'a [P]) -> Self {
        Self::from_paths(paths.iter().map(AsRef::as_ref))
    }

    fn from_paths(paths: impl Iterator<Item = &'a str>) -> Self {
        let mut list = Self::default();
        for path in paths {
            list.exact.insert(path);
            let folded = plain(path).to_lowercase();
            list.folded.entry(folded).or_insert(path);
        }
        list
    }

    /// The path in the list that `path` names, as the list spells it.
    pub fn find(&self, path: &str) -> Option<&'a str> {
        let exact = |path: &str| self.exact.get(path).copied();
        exact(path).or_else(|| {
            let path = plain(path);
            exact(&path).or_else(|| self.folded.get(&path.to_lowercase()).copied())
        })
    }
}

impl PathList<'_> {
    /// Gives the files that `design` names the paths of the list, in place of the spelling in the design.
    pub fn respell(&self, design: &mut Design) {
        let names = design.source.board_file.iter_mut();
        let sheets = design.schematic.iter_mut().flat_map(|s| &mut s.sheets);
        let sheets = sheets.flat_map(|sheet| {
            let below = sheet.sheet_symbols.iter_mut().map(|s| &mut s.file_name);
            below.chain([&mut sheet.file_name])
        });
        let notes = design.diagnostics.iter_mut();
        let notes = notes.filter_map(|note| note.file.as_mut());
        for name in names.chain(sheets).chain(notes) {
            if let Some(path) = self.find(name).filter(|path| path != name) {
                path.clone_into(name);
            }
        }
    }
}

/// A source whose files are asked for in another spelling than they have: it finds them by a [`PathList`].
/// What the list does not have is asked for as it is.
///
/// ```
/// use std::collections::BTreeMap;
/// use ecad_model::files::{PathList, Respelled, SourceFiles};
///
/// let mut files = BTreeMap::from([("Sub/Power.kicad_sch".to_owned(), b"(kicad_sch)".to_vec())]);
/// let mut files = Respelled::new(PathList::new(&["Sub/Power.kicad_sch"]), &mut files);
/// assert!(files.read("sub/power.kicad_sch")?.is_some());
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct Respelled<'a> {
    list: PathList<'a>,
    source: &'a mut dyn SourceFiles,
}

impl<'a> Respelled<'a> {
    /// Finds the files of `source` by `list`.
    pub fn new(list: PathList<'a>, source: &'a mut dyn SourceFiles) -> Self {
        Self { list, source }
    }
}

impl std::fmt::Debug for Respelled<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Respelled")
            .field("list", &self.list)
            .finish_non_exhaustive()
    }
}

impl SourceFiles for Respelled<'_> {
    fn read(&mut self, path: &str) -> io::Result<Option<Cow<'_, [u8]>>> {
        self.source.read(self.list.find(path).unwrap_or(path))
    }
}

/// `path` with `/` only and without `.`, `name/..` and empty names. A `..` that leads out of all folders stays.
fn plain(path: &str) -> String {
    let rooted = path.starts_with(['/', '\\']);
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|&last| last != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let path = parts.join("/");
    if rooted { format!("/{path}") } else { path }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_found_in_the_spelling_of_the_list() {
        // PV-JSON-5.4
        let paths = [
            "a/B.SchDoc",
            "a/b.SchDoc",
            "/abs/x.PcbDoc",
            "../up.SchDoc",
            "a/./É.SchDoc",
        ];
        let list = PathList::new(&paths);
        for (asked, found) in [
            ("a/b.SchDoc", Some("a/b.SchDoc")),
            ("a/B.SchDoc", Some("a/B.SchDoc")),
            ("A/B.SCHDOC", Some("a/B.SchDoc")),
            (r"\ABS\x.PcbDoc", Some("/abs/x.PcbDoc")),
            ("abs/x.PcbDoc", None),
            ("a/../../up.SchDoc", Some("../up.SchDoc")),
            ("a//é.SchDoc", Some("a/./É.SchDoc")),
            ("a", None),
            ("", None),
        ] {
            assert_eq!(list.find(asked), found, "{asked}");
        }
    }

    #[test]
    fn a_design_gets_the_spelling_of_the_list() {
        // PV-JSON-5.4
        let sheet = |file: &str, below: &[&str]| crate::schematic::Sheet {
            file_name: file.to_owned(),
            sheet_symbols: (below.iter())
                .map(|file| crate::schematic::SheetSymbol {
                    file_name: (*file).to_owned(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut design = Design::new(SourceFormat::KiCad, "x");
        design.source.board_file = Some("a/x.pcb".to_owned());
        design.schematic = Some(crate::Schematic {
            sheets: vec![sheet("a/x.sch", &["a/Sub/y.sch", "a/gone.sch"])],
            ..Default::default()
        });
        let note = crate::Diagnostic::warning("x", "y").in_file("a/Sub/y.sch");
        design.diagnostics = vec![note];
        PathList::new(&["a/X.pcb", "a/sub/Y.sch", "a/x.sch"]).respell(&mut design);
        assert_eq!(design.source.board_file.as_deref(), Some("a/X.pcb"));
        let sheets = design.schematic.unwrap().sheets;
        assert_eq!(sheets, [sheet("a/x.sch", &["a/sub/Y.sch", "a/gone.sch"])]);
        assert_eq!(design.diagnostics[0].file.as_deref(), Some("a/sub/Y.sch"));
    }

    #[test]
    fn project_paths_agree_with_the_files_read() -> io::Result<()> {
        // PV-JSON-5.1, PV-JSON-5.4
        let found = FoundDesign {
            format: SourceFormat::KiCad,
            kind: FoundKind::Project,
            path: "Amp/Board.kicad_pro".to_owned(),
            name: "Board".to_owned(),
            files: vec!["Amp/Board.kicad_pcb".to_owned()],
        };
        let mut data = HashMap::from([
            (found.path.clone(), b"project".to_vec()),
            (found.files[0].clone(), b"pcb".to_vec()),
        ]);
        let result = found.load_project(&mut data, |files| -> io::Result<_> {
            assert_eq!(
                files.read("amp/board.kicad_pro")?.as_deref(),
                Some(&b"project"[..])
            );
            let board = r"Amp\board.kicad_pcb";
            assert_eq!(files.read(board)?.as_deref(), Some(&b"pcb"[..]));
            assert!(files.read("Amp/absent.kicad_dru")?.is_none());
            let mut design = Design::new(found.format, &found.name);
            design.source.board_file = Some(board.to_owned());
            Ok(design)
        })?;
        assert_eq!(result.read, ["Amp/Board.kicad_pcb", "Amp/Board.kicad_pro"]);
        assert_eq!(result.missing, ["Amp/absent.kicad_dru"]);
        assert_eq!(
            result.design.source.board_file.as_deref(),
            Some("Amp/Board.kicad_pcb")
        );
        Ok(())
    }

    #[test]
    fn a_design_knows_its_folder() {
        // PV-JSON-5.5
        let mut design = FoundDesign {
            format: SourceFormat::KiCad,
            kind: FoundKind::Project,
            path: "x/y/z.kicad_pro".to_owned(),
            name: "z".to_owned(),
            files: Vec::new(),
        };
        assert_eq!(design.folder(), "x/y");
        design.path = "z.kicad_pro".to_owned();
        assert_eq!(design.folder(), "");
        assert!(FoundKind::Project < FoundKind::WithoutProject);
    }
}
