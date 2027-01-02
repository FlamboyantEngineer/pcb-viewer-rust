//! New texts for the fields of parts in a schematic file, as a reader for the file's format takes them and answers.
//!
//! The types are the same for each format, so that a host shows one list of what was changed and what was not. What a
//! field is called, and what is added or refused, is up to the reader.

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;

use ecad_model::Diagnostic;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// A new text for one field of one part.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[expect(clippy::exhaustive_structs, reason = "a host builds it field by field")]
pub struct FieldChange {
    /// The designator, such as `R1`, or the part's unique id.
    pub part: String,
    /// The name of the field, as the format has it.
    pub field: String,
    /// The text it had when the change was planned. With another one the field was changed meanwhile and stays.
    /// `None` changes it in any case.
    #[cfg_attr(feature = "serde", serde(default))]
    pub was: Option<String>,
    /// The new text.
    pub text: String,
}

/// Why a field stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(tag = "kind", content = "detail", rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum FieldConflict {
    /// The file has no such part.
    NoPart,
    /// Several parts match this reference. The recorded IDs may be missing or repeated.
    SeveralParts(Vec<String>),
    /// The field has another text by now, or none.
    Changed {
        /// The text, as the file has it.
        now: Option<String>,
    },
    /// The field cannot be changed, such as a designator or a field that is locked.
    Fixed,
}

impl fmt::Display for FieldConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPart => f.write_str("the sheet has no such part"),
            Self::SeveralParts(ids) => {
                let mut seen = BTreeSet::new();
                if !ids.is_empty() && ids.iter().all(|id| !id.is_empty() && seen.insert(id)) {
                    write!(f, "several parts match. Use ID {}", ids.join(" or "))
                } else {
                    f.write_str("several parts match. Use a unique designator or ID")
                }
            }
            Self::Changed { now: Some(text) } => write!(f, "the field now contains {text:?}"),
            Self::Changed { now: None } => f.write_str("the field is missing"),
            Self::Fixed => f.write_str("the field is locked or a designator"),
        }
    }
}

/// A file with changed fields. A reader starts with the default one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct FieldsChanged {
    /// The bytes of the file. Not in the JSON form.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub bytes: Vec<u8>,
    /// The changes that were made, by their places in the list.
    pub changed: Vec<usize>,
    /// Those of them that gave the part a new field.
    pub added: Vec<usize>,
    /// The changes with nothing to do: the field has this text already.
    pub already: Vec<usize>,
    /// The changes that were left out, and why.
    pub conflicts: Vec<(usize, FieldConflict)>,
    /// What to know about the changes that were made.
    #[cfg_attr(feature = "serde", serde(default))]
    pub diagnostics: Vec<Diagnostic>,
    /// Where the file was kept as the user left it. `None` when nothing was written.
    pub backup: Option<PathBuf>,
}
