//! Where a computer has KiCad: one description for all that look for its libraries.
//!
//! Finding the places on a computer is the business of the KiCad reader, and so is its table of
//! libraries; what looks for 3D models takes the same value. A host with places of its own, a server or a test
//! fills it in by hand.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// The folders and variables of KiCad. What is empty is not known, and only what a project names from its
/// own folder is then found.
///
/// The reader of KiCad's files fills all that a computer has. By hand:
///
/// ```
/// use ecad_model::kicad::KicadPlaces;
///
/// let places = KicadPlaces {
///     models: vec!["/srv/kicad/3dmodels".into()],
///     variables: [("TEAM".to_owned(), "/srv/team".to_owned())].into(),
///     ..KicadPlaces::default()
/// };
/// assert!(places.installs.is_empty());
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct KicadPlaces {
    /// Folders with one folder for each installed version, such as `C:/Program Files/KiCad`. The models
    /// of a version are in `10.0/share/kicad/3dmodels` below them.
    pub installs: Vec<PathBuf>,
    /// Folders with one folder for each version that holds that version's `kicad_common.json`.
    pub settings: Vec<PathBuf>,
    /// The folder of the settings of the one version whose libraries count, which has the global library
    /// tables. Often a folder in one of [`Self::settings`].
    pub used_settings: Option<PathBuf>,
    /// The folders of KiCad's own symbols, footprints and templates. Nothing in them is to be changed.
    pub stock: Vec<PathBuf>,
    /// Folders of 3D models that belong to whichever version is installed.
    pub models: Vec<PathBuf>,
    /// The values of path variables, such as `KICAD9_SYMBOL_DIR` and `KICAD9_3DMODEL_DIR`, without
    /// `KIPRJMOD`.
    pub variables: BTreeMap<String, String>,
}
