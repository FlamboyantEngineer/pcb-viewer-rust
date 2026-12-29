//! Records of one physical opening: a pad, a via and a hole of the board can all describe it.

use std::collections::{BTreeMap, HashMap};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::holes::{Bore, plating_of};
use super::measure;
use crate::board::{Drill, ViaProtection};
use crate::fabrication::{DiameterBasis, Evidence, HoleFunction, HoleRecord};
use crate::geometry::{Coord, PathSegment, Point};
use crate::layer::LayerSpan;
use crate::sets::Sets;
use crate::{Diagnostic, Owner};

/// What the records of one opening contradict each other in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct HoleConflicts {
    /// The diameter: two finished ones, two of the tool, or one that is neither. The finished size is then unknown.
    pub diameter: bool,
    /// The plating. It is then unknown.
    pub plating: bool,
    /// How it is closed. Every closure that a record states then counts, and the tenting is unknown.
    pub protection: bool,
    /// The use that the records state. It is then unknown.
    pub function: bool,
    /// The net. It is then unknown.
    pub net: bool,
}

impl HoleConflicts {
    /// Whether there is any.
    pub fn any(self) -> bool {
        self.diameter || self.plating || self.protection || self.function || self.net
    }
}

/// Ends no further apart along X and Y are at one place, nanometres. Files round their coordinates apart.
const SAME_PLACE: Coord = 3_000;
/// Diameters that differ by no more are one, nanometres.
const SAME_DIAMETER: Coord = 4_000;
/// The side of a cell of the index of places.
const CELL: Coord = 10_000;

/// A hole as one object describes it.
struct Claim<'a> {
    bore: Bore,
    record: Option<&'a HoleRecord>,
    /// The centres of its two round ends, in an order that does not depend on the direction of the slot.
    ends: [Point; 2],
}

impl Claim<'_> {
    fn is_near(&self, other: &Self) -> bool {
        let ([a, b], [c, d]) = (self.ends, other.ends);
        self.is_slot() == other.is_slot()
            && ((is_near(a, c) && is_near(b, d)) || (is_near(a, d) && is_near(b, c)))
    }

    fn is_slot(&self) -> bool {
        self.bore.drill.slot_length.is_some()
    }

    /// Pads and vias say themselves what the record of a hole of the board can put in doubt.
    fn evidence(&self, of: fn(&HoleRecord) -> Evidence) -> Evidence {
        match self.record {
            Some(record) if matches!(self.bore.owner, Owner::Hole(_)) => of(record),
            _ => Evidence::Stated,
        }
    }

    fn plating(&self) -> Option<bool> {
        plating_of(self.bore.owner, &self.bore.drill, self.record)
    }

    fn function(&self) -> Option<HoleFunction> {
        self.record.and_then(|r| r.function)
    }
}

/// The openings that `bores` describe, in the order of their first object, and what the records say of each owner.
/// `are_spans_known` is set where the board has no other layers than the usual ones.
pub(super) fn openings<'a>(
    bores: impl Iterator<Item = Bore>,
    records: &'a [HoleRecord],
    are_spans_known: bool,
) -> (Vec<Bore>, BTreeMap<Owner, HoleRecord>) {
    let records: BTreeMap<Owner, &'a HoleRecord> = records.iter().map(|r| (r.owner, r)).collect();
    let claims = bores.map(|bore| {
        let mut claim = Claim {
            record: records.get(&bore.owner).copied(),
            ends: ends(&bore),
            bore,
        };
        // A reader puts the usual plating also where the record shows another one.
        claim.bore.drill.plated = claim.plating().unwrap_or(claim.bore.drill.plated);
        claim
    });
    let mut out = Vec::new();
    let mut known = BTreeMap::new();
    for place in places(claims.collect()) {
        for claims in split(place, are_spans_known) {
            let Some((bore, record)) = merged(claims) else {
                continue;
            };
            if let Some(record) = record {
                let of_owner = |&owner| {
                    (
                        owner,
                        HoleRecord {
                            owner,
                            ..record.clone()
                        },
                    )
                };
                known.extend(bore.owners.iter().map(of_owner));
            }
            out.push(bore);
        }
    }
    out.sort_by_key(|b| b.owner);
    let centers = one_place(out.iter().map(|b| b.center).collect());
    for bore in &mut out {
        bore.place = centers.get(&bore.center).copied().unwrap_or(bore.center);
    }
    let rest = records.into_iter().map(|(owner, r)| (owner, r.clone()));
    for (owner, record) in rest {
        known.entry(owner).or_insert(record);
    }
    (out, known)
}

/// One centre for all that are near each other, by each of them. A slot over a round hole is at its place too.
fn one_place(mut centers: Vec<Point>) -> HashMap<Point, Point> {
    centers.sort_unstable();
    centers.dedup();
    let cell = |p: Point| [p.x.div_euclid(CELL), p.y.div_euclid(CELL)];
    let mut cells: HashMap<[Coord; 2], Vec<usize>> = HashMap::new();
    let mut sets = Sets::new(centers.len());
    for (i, &center) in centers.iter().enumerate() {
        let [x, y] = cell(center);
        let around = (x - 1..=x + 1).flat_map(|x| (y - 1..=y + 1).map(move |y| [x, y]));
        for &other in around.filter_map(|c| cells.get(&c)).flatten() {
            if centers.get(other).is_some_and(|&o| is_near(center, o)) {
                sets.join(i, other);
            }
        }
        cells.entry([x, y]).or_default().push(i);
    }
    // The first of a set is its smallest.
    let first = |(i, &center): (usize, &Point)| Some((center, *centers.get(sets.find(i))?));
    centers.iter().enumerate().filter_map(first).collect()
}

fn is_near(a: Point, b: Point) -> bool {
    a.x.abs_diff(b.x).max(a.y.abs_diff(b.y)) <= SAME_PLACE.unsigned_abs()
}

fn ends(bore: &Bore) -> [Point; 2] {
    let mut ends = [bore.center; 2];
    let arcs = bore.contour.segments.iter().filter_map(|s| match s {
        PathSegment::Arc { center, .. } => Some(*center),
        PathSegment::Line { .. } => None,
    });
    if bore.drill.slot_length.is_some() {
        for (end, center) in ends.iter_mut().zip(arcs) {
            *end = center;
        }
    }
    ends.sort_unstable();
    ends
}

/// The claims by place. Each is with every one near it, so the order does not matter.
fn places(claims: Vec<Claim>) -> Vec<Vec<Claim>> {
    // Equal ones first, so that many at one place are not compared with each other.
    let mut exact: HashMap<([Point; 2], bool), Vec<Claim>> = HashMap::new();
    for claim in claims {
        let same = exact.entry((claim.ends, claim.is_slot())).or_default();
        same.push(claim);
    }
    let mut places: Vec<Option<Vec<Claim>>> = Vec::new();
    let mut cells: HashMap<[Coord; 2], Vec<usize>> = HashMap::new();
    for mut place in exact.into_values() {
        let Some(center) = place.first().map(|c| c.bore.center) else {
            continue;
        };
        let cell = |x: Coord, y: Coord| [x.div_euclid(CELL), y.div_euclid(CELL)];
        let far = SAME_PLACE * 2;
        let low = cell(center.x.saturating_sub(far), center.y.saturating_sub(far));
        let high = cell(center.x.saturating_add(far), center.y.saturating_add(far));
        let around = (low[0]..=high[0]).flat_map(|x| (low[1]..=high[1]).map(move |y| [x, y]));
        let at = places.len();
        for near in around.filter_map(|c| cells.get(&c)).flatten() {
            let Some(other) = places.get_mut(*near) else {
                continue;
            };
            let is_near = |a: &Claim| place.iter().any(|b| a.is_near(b));
            if other.as_ref().is_some_and(|o| o.iter().any(is_near)) {
                place.extend(other.take().into_iter().flatten());
            }
        }
        for claim in &place {
            let known = cells.entry(cell(claim.bore.center.x, claim.bore.center.y));
            let known = known.or_default();
            if known.last() != Some(&at) {
                known.push(at);
            }
        }
        places.push(Some(place));
    }
    places.into_iter().flatten().collect()
}

/// The openings of one place. Holes of different known layers are different ones, and so is a back drill that the source
/// names. One of unknown layers is the only other hole at its place, if there is one. An unplated one that is wider than a
/// plated one is another hole when the layers of either are unknown: it may be a back drill.
fn split(place: Vec<Claim>, are_spans_known: bool) -> Vec<Vec<Claim>> {
    if place.len() < 2 {
        return vec![place];
    }
    let is_called = |c: &Claim| c.function() == Some(HoleFunction::BackDrill);
    let called = place.iter().filter(|c| is_called(c));
    let called: Vec<(LayerSpan, Coord)> = called
        .map(|c| (c.bore.span, c.bore.drill.diameter))
        .collect();
    // Another object can describe the same back drill without the word.
    let is_named = |c: &Claim| {
        let is_same = |&(span, diameter): &(LayerSpan, Coord)| {
            span == c.bore.span
                && diameter.abs_diff(c.bore.drill.diameter) <= SAME_DIAMETER.unsigned_abs()
        };
        is_called(c) || c.plating() != Some(true) && called.iter().any(is_same)
    };
    let is_known = |c: &Claim| are_spans_known || c.evidence(|r| r.span) != Evidence::Unknown;
    let ends = |s: LayerSpan| (s.from, s.to);
    let mut spans: Vec<LayerSpan> = place
        .iter()
        .filter(|c| is_known(c) && !is_named(c))
        .map(|c| c.bore.span)
        .collect();
    spans.sort_unstable_by_key(|&s| ends(s));
    spans.dedup();
    let only = match spans[..] {
        [only] => Some(only),
        _ => None,
    };
    let mut groups: BTreeMap<_, Vec<Claim>> = BTreeMap::new();
    for claim in place {
        let named = is_named(&claim);
        let own = claim.bore.span;
        let span = if named || is_known(&claim) {
            own
        } else {
            only.unwrap_or(own)
        };
        // Of several known spans none is that of a hole of unknown layers.
        let is_apart = !named && !is_known(&claim) && spans.len() > 1;
        let key = (named, is_apart, ends(span));
        groups.entry(key).or_default().push(claim);
    }
    let parts = groups.into_values().flat_map(|group| {
        let plated = group.iter().filter(|c| c.plating() == Some(true));
        let is_span_known = plated.clone().any(is_known);
        let widest = plated.map(|c| c.bore.drill.diameter).max();
        let is_wider = |c: &Claim| {
            let diameter = c.bore.drill.diameter;
            let is_drill = !(is_known(c) && is_span_known) && c.plating() == Some(false);
            is_drill && widest.is_some_and(|w| diameter - w > SAME_DIAMETER)
        };
        let (wider, others): (Vec<Claim>, Vec<Claim>) = group.into_iter().partition(is_wider);
        [others, wider]
    });
    parts.filter(|group| !group.is_empty()).collect()
}

/// One hole of all that describe it, with a record of what they say together. A single one keeps its own.
fn merged(mut claims: Vec<Claim>) -> Option<(Bore, Option<HoleRecord>)> {
    claims.sort_by_key(|c| c.bore.owner);
    let mut conflicts = HoleConflicts::default();
    let plating = agreed(claims.iter().map(Claim::plating), &mut conflicts.plating);
    let mut functions: Vec<HoleFunction> = claims.iter().filter_map(Claim::function).collect();
    // The narrower word says the same and more.
    for (wide, narrow) in [
        (HoleFunction::Via, HoleFunction::Microvia),
        (HoleFunction::Component, HoleFunction::PressFit),
    ] {
        if functions.contains(&narrow) {
            functions.retain(|&f| f != wide);
        }
    }
    let functions = functions.into_iter().map(Some);
    let function = agreed(functions, &mut conflicts.function);
    let tented = claims.iter().map(|c| c.record.and_then(|r| r.tented));
    let tented = agreed(tented, &mut conflicts.protection);
    let closed = claims.iter().map(|c| c.bore.protection);
    let closed: Vec<ViaProtection> = closed.filter(|p| !p.is_none()).collect();
    conflicts.protection |= closed.windows(2).any(|pair| pair[0] != pair[1]);
    let (basis, finished) = sizes(&claims, &mut conflicts.diameter);
    let evidence = |of: fn(&HoleRecord) -> Evidence| {
        let all = || claims.iter().map(|c| c.evidence(of));
        let best = [Evidence::Stated, Evidence::Inferred].into_iter();
        let mut best = best.filter(|&e| all().any(|found| found == e));
        best.next().unwrap_or(Evidence::Unknown)
    };
    let record = HoleRecord {
        function,
        plating: match (evidence(|r| r.plating), plating) {
            _ if conflicts.plating => Evidence::Unknown,
            // A size or a use showed it, which the others can contradict.
            (Evidence::Unknown, Some(_)) => Evidence::Inferred,
            (evidence, _) => evidence,
        },
        span: evidence(|r| r.span),
        basis,
        finished,
        tented,
        source: claims.iter().find_map(|c| c.record?.source),
        ..HoleRecord::new(Owner::Hole(0))
    };
    let owners: Vec<Owner> = claims.iter().map(|c| c.bore.owner).collect();
    let is_recorded = claims.iter().any(|c| c.record.is_some());
    let span = claims
        .iter()
        .find(|c| c.evidence(|r| r.span) != Evidence::Unknown)
        .map(|c| c.bore.span);
    let is_plated =
        conflicts.plating || plating.unwrap_or_else(|| claims.iter().any(|c| c.bore.drill.plated));
    let is_one = claims.len() == 1;
    // Of equal ones the first kind of object gives the place, and then the place itself decides.
    let shape = |c: &Claim| (c.bore.drill.diameter, c.bore.drill.slot_length);
    claims.sort_by_key(|c| (std::cmp::Reverse(shape(c)), c.bore.owner.kind(), c.ends));
    let mut claims = claims.into_iter().map(|c| c.bore);
    let widest = claims.next()?;
    if is_one {
        return Some((widest, None));
    }
    let bore = Bore {
        owner: owners.first().copied().unwrap_or(widest.owner),
        owners,
        drill: Drill {
            plated: is_plated,
            ..widest.drill
        },
        span: span.unwrap_or(widest.span),
        protection: closed.into_iter().fold(ViaProtection::default(), both),
        conflicts,
        ..widest
    };
    Some((bore, (is_recorded || conflicts.any()).then_some(record)))
}

/// The one value of those that are known. `None` when they differ, which `differ` then says.
fn agreed<T: PartialEq + Copy>(
    values: impl Iterator<Item = Option<T>>,
    differ: &mut bool,
) -> Option<T> {
    let mut known = values.flatten();
    let first = known.next()?;
    if known.any(|other| other != first) {
        *differ = true;
        return None;
    }
    Some(first)
}

fn both(a: ViaProtection, b: ViaProtection) -> ViaProtection {
    let sides = |a: [bool; 2], b: [bool; 2]| [a[0] || b[0], a[1] || b[1]];
    ViaProtection {
        filled: a.filled || b.filled,
        capped: a.capped || b.capped,
        plugged: sides(a.plugged, b.plugged),
        covered: sides(a.covered, b.covered),
    }
}

/// What the largest diameter of some records is, and the finished one beside it.
fn sizes(claims: &[Claim], differ: &mut bool) -> (DiameterBasis, Option<Coord>) {
    let [mut finished, mut drilled, mut usual, mut others] = [const { Vec::new() }; 4];
    for claim in claims {
        let diameter = claim.bore.drill.diameter;
        let stated = claim.record.and_then(|r| r.finished).filter(|&f| f > 0);
        finished.extend(stated);
        match claim.record.map(|r| basis_of(r, diameter)) {
            None => usual.push(diameter),
            Some(DiameterBasis::Finished) => finished.push(diameter),
            Some(DiameterBasis::Drilled) => drilled.push(diameter),
            Some(DiameterBasis::Unspecified) => others.push(diameter),
        }
    }
    let is_far = |a: &Coord, b: &Coord| a.saturating_sub(*b).saturating_abs() > SAME_DIAMETER;
    if finished.is_empty() {
        // The diameters of the model are finished ones, unless the source states that size as another one.
        let usual = usual.iter().copied();
        finished.extend(usual.filter(|v| drilled.iter().all(|d| is_far(v, d))));
    }
    let spread = |values: &[Coord]| {
        let ends = values.iter().min().zip(values.iter().max());
        ends.is_some_and(|(a, b)| is_far(a, b))
    };
    let stated = [&finished[..], &drilled[..]].concat();
    let loose = [&usual[..], &others[..]].concat();
    let most = |values: &[Coord]| values.iter().copied().max();
    let is_too_wide = most(&finished)
        .zip(most(&drilled))
        .is_some_and(|(f, d)| f - d > SAME_DIAMETER);
    let is_neither = |v: &Coord| stated.iter().all(|s| is_far(v, s));
    *differ = spread(&finished)
        || spread(&drilled)
        || is_too_wide
        || if stated.is_empty() {
            spread(&loose)
        } else {
            loose.iter().any(is_neither)
        };
    if *differ {
        return (DiameterBasis::Unspecified, None);
    }
    match (most(&finished), drilled.is_empty()) {
        (_, false) => (DiameterBasis::Drilled, most(&finished)),
        (Some(_), true) => (DiameterBasis::Finished, None),
        (None, true) => (DiameterBasis::Unspecified, None),
    }
}

/// What the diameter of a record is. One beside a smaller finished diameter is that of the tool.
pub(super) fn basis_of(record: &HoleRecord, diameter: Coord) -> DiameterBasis {
    let is_narrower = record.finished.is_some_and(|f| f > 0 && f < diameter);
    if record.basis == DiameterBasis::Unspecified && is_narrower {
        DiameterBasis::Drilled
    } else {
        record.basis
    }
}

/// The notes on the holes whose records contradict each other.
pub(super) fn notes(bores: &[Bore]) -> Vec<Diagnostic> {
    let count = |of: fn(&HoleConflicts) -> bool| bores.iter().filter(|b| of(&b.conflicts)).count();
    measure::notes([
        (
            count(|c| c.diameter),
            "conflicting-diameter",
            "The objects that describe one hole give it different diameters. Its finished size is unknown.",
        ),
        (
            count(|c| c.plating),
            "conflicting-plating",
            "One object describes a hole as plated and another as unplated. Its plating is unknown.",
        ),
        (
            count(|c| c.protection),
            "conflicting-protection",
            "The objects that describe one hole close it in different ways. Every closure that one states counts.",
        ),
        (
            count(|c| c.function),
            "conflicting-function",
            "The objects that describe one hole state different uses. Its use is unknown.",
        ),
        (
            count(|c| c.net),
            "conflicting-net",
            "The objects that describe one hole have different nets. Its net is unknown.",
        ),
    ])
}
