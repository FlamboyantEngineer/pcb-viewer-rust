//! The designs that a reader finds among many files.

use std::collections::{HashMap, HashSet};

use crate::SourceFormat;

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
        let mut list = Self::default();
        for path in paths.iter().map(AsRef::as_ref) {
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
