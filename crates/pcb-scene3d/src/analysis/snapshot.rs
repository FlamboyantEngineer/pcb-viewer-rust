//! Keeping the solids for later, where the board is not at hand.

use std::collections::BTreeSet;

use super::contacts::conductors;
use super::{Analysis, Solid, solids};
use crate::SnapshotError;

/// An [`Analysis`] to be saved. Its ids, contacts, conductors and findings come back as they are.
///
/// The host chooses the file. The feature `serde` writes and reads all of it; the format has to keep
/// every bit of an `f64`, as `serde_json` does with its feature `float_roundtrip`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AnalysisSnapshot {
    /// The form of the snapshot, [`Self::SCHEMA`] when it is made.
    pub schema: u32,
    /// The analysis, which is not checked before [`Self::restore`].
    pub analysis: Analysis,
}

impl AnalysisSnapshot {
    /// The form that this version writes and reads. It goes up when the meaning of a part changes.
    pub const SCHEMA: u32 = 1;

    /// The analysis, after a check of all that code relies on: the solids are closed prisms sorted by id, contacts and
    /// conductors name solids that are there, the conductors are those that the contacts give, and the
    /// revision is that of the solids.
    ///
    /// # Errors
    ///
    /// The first of these that does not hold, another [`Self::SCHEMA`], or a number that is not finite.
    pub fn restore(self) -> Result<Analysis, SnapshotError> {
        self.check()?;
        Ok(self.analysis)
    }

    fn check(&self) -> Result<(), SnapshotError> {
        if self.schema != Self::SCHEMA {
            return Err(SnapshotError::Schema {
                found: self.schema,
                known: Self::SCHEMA,
            });
        }
        let all = &self.analysis;
        if !all.thickness.is_finite() {
            return Err(SnapshotError::NotFinite("the thickness of the board"));
        }
        all.solids.iter().try_for_each(is_solid)?;
        if !all.solids.is_sorted_by(|a, b| a.id < b.id) {
            return Err(SnapshotError::Contradiction(
                "the solids are not sorted by ids of their own",
            ));
        }
        let mut pairs = BTreeSet::new();
        for contact in &all.contacts {
            let [a, b] = contact.solids;
            if b >= all.solids.len() {
                return Err(SnapshotError::Index("a solid of a contact"));
            }
            if !contact.area.is_finite() {
                return Err(SnapshotError::NotFinite("the area of a contact"));
            }
            if a >= b || contact.area < 0.0 || !pairs.insert([a, b]) {
                return Err(SnapshotError::Contradiction(
                    "a contact is not one of two solids",
                ));
            }
        }
        if all.conductors != conductors(&all.solids, &all.contacts) {
            return Err(SnapshotError::Contradiction(
                "the conductors are not those that the contacts give",
            ));
        }
        if all.revision != solids::revision(&all.solids) {
            return Err(SnapshotError::Contradiction(
                "the solids are not those of the revision",
            ));
        }
        Ok(())
    }
}

fn is_solid(solid: &Solid) -> Result<(), SnapshotError> {
    let own = [solid.bottom, solid.top, solid.thickness];
    let points = solid.rings.iter().flatten().flatten();
    if !own.iter().chain(points).all(|v| v.is_finite()) {
        return Err(SnapshotError::NotFinite("a size of a solid"));
    }
    let is_closed = !solid.rings.is_empty() && solid.rings.iter().all(|ring| ring.len() >= 3);
    if !is_closed || solid.bottom >= solid.top {
        return Err(SnapshotError::Contradiction("a solid encloses nothing"));
    }
    Ok(())
}

impl Analysis {
    /// A copy to be saved. [`AnalysisSnapshot::restore`] gives the same analysis again without the board.
    ///
    /// # Errors
    ///
    /// What [`AnalysisSnapshot::restore`] would find. That of [`build`](super::build) has none of it, unless it
    /// was changed since.
    pub fn snapshot(&self) -> Result<AnalysisSnapshot, SnapshotError> {
        let snapshot = AnalysisSnapshot {
            schema: AnalysisSnapshot::SCHEMA,
            analysis: self.clone(),
        };
        snapshot.check()?;
        Ok(snapshot)
    }
}
