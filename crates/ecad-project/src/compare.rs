//! What differs between the parts of two designs.

use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::Serialize;

use crate::{ComponentRow, Project, footprint_name, natural_cmp};

/// A property of a part that [`compare`] looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum ChangedField {
    /// [`ComponentRow::value`].
    Value,
    /// [`ComponentRow::footprint`], without the library.
    Footprint,
    /// [`ComponentRow::part_number`].
    PartNumber,
    /// Whether the part is fitted ([`ComponentRow::dnp`]).
    Fitted,
}

impl ChangedField {
    /// The name in the JSON form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::Footprint => "footprint",
            Self::PartNumber => "part-number",
            Self::Fitted => "fitted",
        }
    }
}

/// A part of one design beside the same part of the other.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct PartChange {
    /// Designator, the same on both sides.
    pub designator: String,
    /// Index into the first project's components, or `None` when only the second has the part.
    pub left: Option<usize>,
    /// Index into the second project's components, or `None` when only the first has the part.
    pub right: Option<usize>,
    /// What differs. Empty for equal parts and for a part of one side.
    pub fields: Vec<ChangedField>,
}

/// What is compared, in the order of [`ChangedField`].
type Fields<'a> = (&'a str, &'a str, Option<&'a str>, bool);

fn fields(c: &ComponentRow) -> Fields<'_> {
    (
        &c.value,
        footprint_name(&c.footprint),
        c.part_number(),
        c.dnp,
    )
}

fn changed(left: &ComponentRow, right: &ComponentRow) -> Vec<ChangedField> {
    let (a, b) = (fields(left), fields(right));
    [
        (ChangedField::Value, a.0 != b.0),
        (ChangedField::Footprint, a.1 != b.1),
        (ChangedField::PartNumber, a.2 != b.2),
        (ChangedField::Fitted, a.3 != b.3),
    ]
    .into_iter()
    .filter_map(|(field, differs)| differs.then_some(field))
    .collect()
}

/// Puts the parts of two designs side by side by designator, in natural order. Equal parts are listed too.
///
/// When several parts share a designator, equal ones go together first, so that another order or a missing part does
/// not look like changes. The rest go together in order.
pub fn compare(left: &Project, right: &Project) -> Vec<PartChange> {
    type Side<'a> = Vec<(usize, &'a ComponentRow)>;
    let mut by_designator: BTreeMap<&str, (Side<'_>, Side<'_>)> = BTreeMap::new();
    for part in left.components.iter().enumerate() {
        let sides = by_designator.entry(&part.1.designator).or_default();
        sides.0.push(part);
    }
    for part in right.components.iter().enumerate() {
        let sides = by_designator.entry(&part.1.designator).or_default();
        sides.1.push(part);
    }
    let mut out = Vec::new();
    for (designator, (lefts, rights)) in by_designator {
        // The places in `rights` of each kind of part, the first one last.
        let mut equal: BTreeMap<Fields<'_>, Vec<usize>> = BTreeMap::new();
        for (i, (_, row)) in rights.iter().enumerate().rev() {
            equal.entry(fields(row)).or_default().push(i);
        }
        let mut free: Vec<_> = rights.into_iter().map(Some).collect();
        let found: Vec<_> = lefts
            .iter()
            .map(|(_, row)| {
                let i = equal.get_mut(&fields(row)).and_then(Vec::pop)?;
                free.get_mut(i).and_then(Option::take)
            })
            .collect();
        let mut rest = free.into_iter().flatten();
        let mut pairs: Vec<_> = lefts
            .into_iter()
            .zip(found)
            .map(|(l, r)| (Some(l), r.or_else(|| rest.next())))
            .collect();
        pairs.extend(rest.map(|r| (None, Some(r))));
        out.extend(pairs.into_iter().map(|(l, r)| PartChange {
            designator: designator.to_owned(),
            left: l.map(|(i, _)| i),
            right: r.map(|(i, _)| i),
            fields: match (l, r) {
                (Some((_, l)), Some((_, r))) => changed(l, r),
                _ => Vec::new(),
            },
        }));
    }
    out.sort_by(|a, b| natural_cmp(&a.designator, &b.designator));
    out
}
