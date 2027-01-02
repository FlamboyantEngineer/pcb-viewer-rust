//! The entities of a STEP file by their ids.

use super::exchange::{EntityInstance, Parameter, Record};
use super::{args, as_f64, as_ref};

/// The records of each entity: one, or those of a complex entity. Where two entities have the same id, the later one
/// counts.
pub(super) struct Table<'a> {
    /// In the order of the ids.
    rows: Vec<(u64, &'a [Record<'a>])>,
    /// Where the row of each id from that of the first row on is, and [`NOWHERE`] for an id that is not there. Empty when
    /// the ids lie too far apart.
    places: Vec<u32>,
}

const NOWHERE: u32 = u32::MAX;

/// How many ids there can be for each entity, to find them by a list of places.
const SPREAD: usize = 8;

impl<'a> Table<'a> {
    pub(super) fn new(entities: &'a [EntityInstance]) -> Self {
        let mut rows: Vec<(u64, &[Record])> = entities
            .iter()
            .map(|entity| match entity {
                EntityInstance::Simple { id, record } => (*id, std::slice::from_ref(record)),
                EntityInstance::Complex { id, records } => (*id, records.as_slice()),
            })
            .collect();
        // Most files have them in order.
        if !rows.is_sorted_by(|(a, _), (b, _)| a < b) {
            rows.sort_by_key(|(id, _)| *id);
            rows.dedup_by(|later, kept| {
                let is_same = later.0 == kept.0;
                if is_same {
                    *kept = *later;
                }
                is_same
            });
        }
        let places = places(&rows).unwrap_or_default();
        Self { rows, places }
    }

    pub(super) fn get(&self, id: u64) -> Option<&'a [Record<'a>]> {
        let row = if self.places.is_empty() {
            self.rows.binary_search_by_key(&id, |(id, _)| *id).ok()?
        } else {
            let (first, _) = self.rows.first()?;
            let at = usize::try_from(id.checked_sub(*first)?).ok()?;
            usize::try_from(*self.places.get(at)?).ok()?
        };
        self.rows.get(row).map(|(_, records)| *records)
    }

    /// The records of an entity; none for an id that is not there.
    pub(super) fn of(&self, id: u64) -> &'a [Record<'a>] {
        self.get(id).unwrap_or_default()
    }

    pub(super) fn record(&self, id: u64, name: &str) -> Option<&'a Record<'a>> {
        self.of(id).iter().find(|r| r.name == name)
    }

    /// The coordinates of the `CARTESIAN_POINT` or `DIRECTION` that is named, in space.
    pub(super) fn direction(&self, named: Option<&Parameter>) -> Option<[f64; 3]> {
        let id = named.and_then(as_ref)?;
        let record = self
            .record(id, "CARTESIAN_POINT")
            .or_else(|| self.record(id, "DIRECTION"))?;
        let Parameter::List(list) = args(record).get(1)? else {
            return None;
        };
        let mut numbers = list.iter().filter_map(as_f64);
        Some([numbers.next()?, numbers.next()?, numbers.next()?])
    }

    /// In the order of the ids.
    pub(super) fn iter(&self) -> impl Iterator<Item = (u64, &'a [Record<'a>])> {
        self.rows.iter().copied()
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = u64> {
        self.rows.iter().map(|(id, _)| *id)
    }
}

/// [`Table::places`]; `None` when the list would be too long.
fn places(rows: &[(u64, &[Record])]) -> Option<Vec<u32>> {
    let (first, last) = (rows.first()?.0, rows.last()?.0);
    let span = usize::try_from(last - first).ok()?.checked_add(1)?;
    if span > rows.len().saturating_mul(SPREAD) {
        return None;
    }
    let mut places = vec![NOWHERE; span];
    for (row, (id, _)) in rows.iter().enumerate() {
        *places.get_mut(usize::try_from(id - first).ok()?)? = u32::try_from(row).ok()?;
    }
    Some(places)
}

#[cfg(test)]
mod tests {
    use super::super::exchange;
    use super::*;

    fn names(data: &str, ids: &[u64]) -> Vec<Option<String>> {
        let text = format!("ISO-10303-21;HEADER;ENDSEC;DATA;{data}ENDSEC;");
        let entities = exchange::read(&text).unwrap();
        let table = Table::new(&entities);
        assert!(table.ids().is_sorted_by(|a, b| a < b));
        ids.iter()
            .map(|id| Some(table.get(*id)?.first()?.name.to_string()))
            .collect()
    }

    /// PV-MOD-3.14: entities in any order, ids that lie far apart, and ids that are there twice.
    #[test]
    fn entities_are_found_by_their_ids() {
        let some = |name: &str| Some(name.to_owned());
        let close = "#7=C();#3=A();#4=B();#3=D();";
        assert_eq!(
            names(close, &[2, 3, 4, 5, 7, 8, 0, u64::MAX]),
            [
                None,
                some("D"),
                some("B"),
                None,
                some("C"),
                None,
                None,
                None
            ]
        );
        let apart = "#18446744073709551615=B();#1=A();#900=C();#1=D();";
        assert_eq!(
            names(apart, &[1, 900, u64::MAX, 2, 0]),
            [some("D"), some("C"), some("B"), None, None]
        );
        assert_eq!(names("", &[1]), [None]);
    }
}
