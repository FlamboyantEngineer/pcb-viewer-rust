//! What can be wrong with something that was saved to be restored later.

use std::fmt;

/// Why a snapshot is not restored. The texts name the first thing found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SnapshotError {
    /// It has a form that this version does not read.
    Schema {
        /// The number in the snapshot.
        found: u32,
        /// The one that is read.
        known: u32,
    },
    /// It names something that it does not have.
    Index(&'static str),
    /// A number that is not finite.
    NotFinite(&'static str),
    /// Two things in it do not go together, or one is not possible.
    Contradiction(&'static str),
    /// Its solids do not give the revision that it was saved with: they were changed, or their numbers came back with
    /// fewer digits than they were written with.
    Revision,
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Schema { found, known } => write!(
                f,
                "the snapshot has form {found}, and this version reads form {known}"
            ),
            Self::Index(what) => write!(f, "the snapshot does not have {what}"),
            Self::NotFinite(what) => write!(f, "{what} in the snapshot is not finite"),
            Self::Revision => f.write_str(
                "the solids in the snapshot differ from those saved: they were changed, or their numbers were read \
                 back with fewer digits (serde_json needs its feature `float_roundtrip`)",
            ),
            Self::Contradiction(what) => write!(f, "the snapshot is damaged: {what}"),
        }
    }
}

impl std::error::Error for SnapshotError {}
