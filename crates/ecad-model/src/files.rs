//! How a program hands a reader the files of a project that it holds in memory, in an archive or on disk.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::ops::Deref;

use crate::Design;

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

/// A source that remembers what a reader asked for.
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
