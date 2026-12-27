//! Names of the bodies, faces and edges of a component model, for hosts that pick, fetch or edit
//! them.

use std::fmt;

/// Which contents a model file has: a hash of its bytes, the same in every run and on every machine.
/// A reference to a feature carries it, so that one made for other contents is told apart. The solids
/// of [`crate::analysis`] have one of their geometry.
///
/// It finds stale references, not forged ones: the hash is not a cryptographic one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Revision(pub u128);

impl Revision {
    /// The revision of a file with these bytes.
    pub fn of(bytes: &[u8]) -> Self {
        Self::over(bytes.iter().copied())
    }

    /// The revision of bytes that are made one after the other.
    pub(crate) fn over(bytes: impl IntoIterator<Item = u8>) -> Self {
        // FNV-1a with 128 bits.
        const START: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
        const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
        let add = |h: u128, b: u8| (h ^ u128::from(b)).wrapping_mul(PRIME);
        Self(bytes.into_iter().fold(START, add))
    }
}

impl fmt::Display for Revision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

/// A piece of a model. For STEP the number is the entity in the file (`#120` is 120). For a format
/// that has only triangles there are bodies alone, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Feature {
    /// A solid or a surface model.
    Body(u64),
    /// A shell of a body.
    Shell(u64),
    /// A face of a shell.
    Face(u64),
    /// An edge, shared by the faces that meet in it.
    Edge(u64),
}

/// A text that is not one of a [`Feature`], such as `face #12`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct NoFeature;

impl fmt::Display for NoFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a body, shell, face or edge such as \"face #12\"")
    }
}

impl std::error::Error for NoFeature {}

/// Reads what [`Feature`] displays.
impl std::str::FromStr for Feature {
    type Err = NoFeature;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (kind, id) = text.split_once(" #").ok_or(NoFeature)?;
        let is_number = id.bytes().all(|b| b.is_ascii_digit());
        let id = id.parse().ok().filter(|_| is_number).ok_or(NoFeature)?;
        match kind {
            "body" => Ok(Self::Body(id)),
            "shell" => Ok(Self::Shell(id)),
            "face" => Ok(Self::Face(id)),
            "edge" => Ok(Self::Edge(id)),
            _ => Err(NoFeature),
        }
    }
}

/// Saved as its text, so that it can be a key too.
#[cfg(feature = "serde")]
impl serde::Serialize for Feature {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Feature {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(from)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// Saved as its text, for few formats have numbers of 128 bits.
#[cfg(feature = "serde")]
impl serde::Serialize for Revision {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Revision {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(from)?;
        u128::from_str_radix(&text, 16)
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for Feature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Body(id) => write!(f, "body #{id}"),
            Self::Shell(id) => write!(f, "shell #{id}"),
            Self::Face(id) => write!(f, "face #{id}"),
            Self::Edge(id) => write!(f, "edge #{id}"),
        }
    }
}

/// A feature of certain contents of a model, where the file itself places it. Which placed copy of
/// the model is meant, a component or an instance of a scene, is the host's to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FeatureRef {
    /// The contents it was read from.
    pub revision: Revision,
    /// Which placement of its body in the assembly of the file, from 0.
    pub occurrence: usize,
    /// The feature.
    pub feature: Feature,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-REPAIR-1.2
    #[test]
    fn the_text_of_a_feature_reads_back() {
        for feature in [
            Feature::Body(1),
            Feature::Shell(2),
            Feature::Face(u64::MAX),
            Feature::Edge(4),
        ] {
            assert_eq!(feature.to_string().parse(), Ok(feature));
        }
        for text in [
            "", "face", "face #", "face #+1", "face 1", "Face #1", "loop #1", "face #1 ",
        ] {
            assert_eq!(text.parse::<Feature>(), Err(NoFeature), "{text}");
        }
    }

    /// PV-REPAIR-1.2
    #[test]
    fn a_revision_is_of_the_bytes_alone() {
        // The published FNV-1a values of the empty input and of "a".
        assert_eq!(
            Revision::of(b"").to_string(),
            "6c62272e07bb014262b821756295c58d"
        );
        assert_eq!(
            Revision::of(b"a").to_string(),
            "d228cb696f1a8caf78912b704e4a8964"
        );
        assert_ne!(Revision::of(b"ab"), Revision::of(b"ba"));
    }
}
