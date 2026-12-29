//! How vias are closed, and vias in pads.

use std::collections::BTreeSet;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::Region;
use super::boxes::Boxes;
use super::holes::{Bore, LocalPeaks, Opening, known_sum, row_of};
use super::measure::{Land, millimetres, outer_layer};
use super::rings::LandIndex;
use super::{DetailOptions, LocalPeak, Measurements, Share};
use crate::board::HoleFill;
use crate::fabrication::LandFunction;
use crate::layer::{LayerSpan, Side};
use crate::{Diagnostic, Owner};

const SIDES: [Side; 2] = [Side::Top, Side::Bottom];

/// Vias with something at their top, at their bottom, and at both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SideCount {
    /// Those that have it on top and those that have it at the bottom. A via with both is in both.
    pub sides: [usize; 2],
    /// Those that have it at both ends.
    pub both: usize,
}

impl SideCount {
    fn add(&mut self, has: [bool; 2]) {
        for (count, has) in self.sides.iter_mut().zip(has) {
            *count += usize::from(has);
        }
        self.both += usize::from(has == [true; 2]);
    }
}

/// What the source says closes some vias. One via can be in several counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ProtectionCounts {
    /// All of them.
    pub vias: usize,
    /// The solder mask is stated to be open over them and nothing is stated to close that end.
    pub open: SideCount,
    /// The solder mask is stated to run over them.
    pub tented: SideCount,
    /// A second layer of mask lies over them. For a via that ends inside the board the sides are the ends of its span.
    pub covered: SideCount,
    /// They are plugged from that side, or at that end of the span.
    pub plugged: SideCount,
    /// They are filled over their whole depth, so on both sides.
    pub filled: usize,
    /// Copper closes both ends.
    pub capped: usize,
    /// They are filled and capped.
    pub filled_and_capped: usize,
    /// The source says nothing of how they are closed.
    pub unspecified: usize,
    /// What the source says does not fit together, see [`ProtectionConflicts`].
    pub conflicting: usize,
}

/// The protection of the vias of one span.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct SpanProtection {
    /// The copper layers they join, the upper one first. `None` when the source does not say.
    pub span: Option<LayerSpan>,
    /// How they are closed.
    pub protection: ProtectionCounts,
}

/// Statements on a via that cannot all be true. One via can have several.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ProtectionConflicts {
    /// Tented or covered on a side where the mask artwork opens the hole or a part of it.
    pub closed_but_opened: usize,
    /// Stated to be open, and not to be covered, on a side where the mask artwork covers the whole hole.
    pub open_but_closed: usize,
    /// Capped, and neither filled nor plugged: the copper of a cap has nothing to grow on.
    pub cap_without_fill: usize,
    /// The vias and holes with at least one of them.
    pub vias: Vec<Owner>,
}

/// How the mask artwork of one side treats some circles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ArtworkCounts {
    /// Mask over all of it.
    pub covered: usize,
    /// Mask over a part of it.
    pub partial: usize,
    /// No mask over it.
    pub exposed: usize,
}

/// Vias in pads of one side and span.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct InPadRow {
    /// The side of the pad.
    pub side: Side,
    /// The copper layers they join, the upper one first. `None` when the source does not say.
    pub span: Option<LayerSpan>,
    /// How they are closed. Both sides of the via count, not only that of the pad.
    pub protection: ProtectionCounts,
}

/// Vias whose hole meets a land that is not one of a via.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ViaInPad {
    /// How many there are. `None` when the lands of a side are unknown.
    pub count: Option<usize>,
    /// Those in a pad on top and those in one at the bottom. `None` for a side whose lands are unknown.
    pub sides: [Option<usize>; 2],
    /// Those in pads on both sides. `None` when the lands of a side are unknown.
    pub both: Option<usize>,
    /// Those that were found, by side and span.
    pub rows: Vec<InPadRow>,
    /// How those that were found are closed.
    pub protection: ProtectionCounts,
    /// Those whose hole the mask artwork opens in full or in part on the side of the pad. `None` without a solder mask.
    pub exposed: Option<usize>,
    /// Vias whose hole meets no pad, but a land that the source gives no use and that may be their own or a pad.
    pub undetermined: usize,
}

/// What fills vias of one material and span.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct FillRow {
    /// The material. `None` when the source does not say.
    pub material: Option<HoleFill>,
    /// The copper layers they join, the upper one first. `None` when the source does not say.
    pub span: Option<LayerSpan>,
    /// How many vias are filled.
    pub vias: usize,
    /// How many of them have an unknown finished size or depth.
    pub unknown: usize,
    /// The fill of the others, cubic millimetres. `None` when all are unknown.
    pub volume_mm3: Option<f64>,
}

/// How vias are closed, and vias in pads.
///
/// Vias are the via objects of a design, and the holes of a fabrication data set that it calls vias or says to be closed.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ProtectionStatistics {
    /// What the source says closes all vias.
    pub protection: ProtectionCounts,
    /// The same for the vias of each span.
    pub by_span: Vec<SpanProtection>,
    /// Vias of which the source does not say how they are closed.
    pub unspecified: Share,
    /// Vias of which it says things that do not fit together.
    pub conflicting: Share,
    /// What does not fit together.
    pub conflicts: ProtectionConflicts,
    /// Holes that may be vias: the source does not say what they are for. They are in no other count.
    pub unidentified_holes: usize,
    /// How the mask artwork on top and at the bottom treats the holes of vias that reach the side. `None` without a solder
    /// mask there.
    pub hole_artwork: [Option<ArtworkCounts>; 2],
    /// The same for the lands of vias, with their hole, where the source gives the land. `None` without a solder mask
    /// there.
    pub land_artwork: [Option<ArtworkCounts>; 2],
    /// Vias in pads.
    pub in_pad: ViaInPad,
    /// What fills vias.
    pub fills: Vec<FillRow>,
    /// All known fill, cubic millimetres. `None` when none of it is known, and when the source names no fill, cap, plug or
    /// cover on any via.
    pub fill_mm3: Option<f64>,
    /// The finished openings that caps close, both ends together, square millimetres. `None` as for `fill_mm3`.
    pub cap_mm2: Option<f64>,
    /// The copper of the caps over those openings, cubic millimetres. `None` when their thickness is unknown too.
    pub cap_mm3: Option<f64>,
    /// Capped vias whose finished size is unknown.
    pub unknown_caps: usize,
    /// The known fill on the board for each square centimetre of it, cubic millimetres. `None` without an outline too.
    pub fill_mm3_per_cm2: Option<f64>,
    /// The most known fill in a window, cubic millimetres for each square centimetre of the board in it, by the size of
    /// the window. Windows that hold less board than [`DetailOptions::window_board_percent`] do not count.
    pub local_fill_mm3: Vec<LocalPeak>,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// How much of a circle the mask leaves open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cover {
    Covered,
    Partial,
    Exposed,
}

/// What is open or bare by less than this share of its area is a matter of rounding.
const ROUNDING: f64 = 1e-3;

/// Centres no further apart than this are one place, nanometres.
const SAME_PLACE: f64 = 2_000.0;

/// The openings of one side, filed by place.
struct Openings {
    pieces: Vec<Region>,
    filed: Boxes,
}

impl Openings {
    fn new(openings: &Region) -> Self {
        let pieces: Vec<Region> = openings.pieces().collect();
        let filed = Boxes::new(pieces.iter().map(Region::bounds).enumerate());
        Self { pieces, filed }
    }

    fn cover(&self, of: &Region) -> Cover {
        let whole = of.area();
        let near = self.filed.near(of.bounds(), 0.0);
        let open: f64 = near.map(|i| of.within(&self.pieces[i]).area()).sum();
        if open <= whole * ROUNDING {
            Cover::Covered
        } else if open < whole * (1.0 - ROUNDING) {
            Cover::Partial
        } else {
            Cover::Exposed
        }
    }
}

fn count_cover(counts: &mut Option<ArtworkCounts>, cover: Option<Cover>) {
    let Some(counts) = counts else {
        return;
    };
    match cover {
        Some(Cover::Covered) => counts.covered += 1,
        Some(Cover::Partial) => counts.partial += 1,
        Some(Cover::Exposed) => counts.exposed += 1,
        None => {}
    }
}

/// The lands of one side, filed by place.
struct Lands<'a> {
    all: &'a [Land],
    filed: Boxes,
    /// To find the land of a hole. `None` where every land has a use, which tells as much.
    index: Option<LandIndex<'a>>,
    /// The lands that belong to the hole of a via.
    of_vias: BTreeSet<usize>,
}

/// What a hole lies in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Meets {
    Nothing,
    /// Only a land that the source gives no use.
    Unknown,
    Pad,
}

impl<'a> Lands<'a> {
    fn new(measured: &'a Measurements<'a>, side: Side) -> Self {
        let layer = outer_layer(side);
        let lands = measured.lands(layer);
        let is_unclear = |l: &Land| l.function.is_none() && matches!(l.owner, Owner::Graphic(_));
        let index = lands.iter().any(is_unclear);
        let index = index.then(|| LandIndex::of(measured, layer));
        let vias = measured.bores.iter();
        let vias = vias.filter(|b| measured.is_via(b) && measured.passes(b, layer));
        Self {
            all: lands,
            filed: Boxes::new(lands.iter().map(|l| l.region.bounds()).enumerate()),
            of_vias: vias.filter_map(|b| index.as_ref()?.of_hole(b)).collect(),
            index,
        }
    }

    fn meets(&self, bore: &Bore, hole: &Region) -> Meets {
        let whole = hole.area();
        let own = self.index.as_ref().and_then(|index| index.of_hole(bore));
        let own = own.and_then(|i| self.all.get(i));
        let own = own.filter(|l| matches!(l.function, None | Some(LandFunction::Via)));
        // A file can flash one land twice.
        let is_own = |land: &Land| {
            own.is_some_and(|own| {
                let sizes = [own, land].map(|l| l.region.area());
                own.position.distance(land.position) <= SAME_PLACE
                    && (sizes[0] - sizes[1]).abs() <= sizes[0] * 0.01
            })
        };
        let found = self.filed.near(hole.bounds(), 0.0).filter_map(|i| {
            let land = self.all.get(i)?;
            let what = match (land.function, land.owner) {
                (Some(LandFunction::Via), _) => return None,
                _ if [bore.owner, bore.via()].contains(&land.owner) => return None,
                (None, Owner::Graphic(_)) if own.is_none() || is_own(land) => Meets::Unknown,
                (None, Owner::Graphic(_)) if self.of_vias.contains(&i) => return None,
                _ => Meets::Pad,
            };
            let shared = hole.within(&land.region).area();
            (shared > whole * ROUNDING).then_some(what)
        });
        found.max().unwrap_or(Meets::Nothing)
    }
}

/// A via with what the source says of it.
struct Closed<'a> {
    bore: &'a Bore,
    span: Option<LayerSpan>,
    /// Whether the mask is stated to be open on each side that the via reaches.
    open: [Option<bool>; 2],
    /// How the artwork of each side treats the hole.
    cover: [Option<Cover>; 2],
    meets: [Meets; 2],
}

impl Closed<'_> {
    fn is_unspecified(&self) -> bool {
        self.bore.protection.is_none() && self.open == [None; 2]
    }

    /// Whether it is closed and opened, open and closed, or capped over nothing.
    fn conflicts(&self) -> [bool; 3] {
        let p = self.bore.protection;
        let any = |test: fn(Cover) -> bool, stated: [bool; 2]| {
            let sides = stated.into_iter().zip(self.cover);
            sides
                .into_iter()
                .any(|(stated, cover)| stated && cover.is_some_and(test))
        };
        // A cover is a mask of its own, so the open one below it leaves no opening.
        let is_open = [0, 1].map(|s| self.open[s] == Some(true) && !p.covered[s]);
        let is_closed = [0, 1].map(|s| self.open[s] == Some(false) || p.covered[s]);
        [
            any(|c| c != Cover::Covered, is_closed),
            any(|c| c == Cover::Covered, is_open),
            p.capped && !p.filled && p.plugged == [false; 2],
        ]
    }

    fn count_in(&self, counts: &mut ProtectionCounts) {
        let p = self.bore.protection;
        let is_shut = |s: usize| p.filled || p.capped || p.covered[s] || p.plugged[s];
        counts.vias += 1;
        counts
            .open
            .add([0, 1].map(|s| self.open[s] == Some(true) && !is_shut(s)));
        counts.tented.add(self.open.map(|open| open == Some(false)));
        counts.covered.add(p.covered);
        counts.plugged.add(p.plugged);
        counts.filled += usize::from(p.filled);
        counts.capped += usize::from(p.capped);
        counts.filled_and_capped += usize::from(p.filled && p.capped);
        counts.unspecified += usize::from(self.is_unspecified());
        counts.conflicting += usize::from(self.conflicts().contains(&true));
    }
}

impl Measurements<'_> {
    /// Whether the source says that the solder mask is open over a via on each side. `None` where it says nothing or the
    /// via does not reach.
    fn stated_mask(&self, bore: &Bore) -> [Option<bool>; 2] {
        SIDES.map(|side| {
            if !self.passes(bore, outer_layer(side)) {
                return None;
            }
            if let Owner::Via(i) = bore.via() {
                // The model has a mask state for every via. It means something only on a board with a mask.
                let via = self.source.vias.get(i)?;
                return self.openings(side).map(|_| !via.tented(side));
            }
            let tented = self.hole_record(bore.owner)?.tented?;
            Some(!tented[side as usize])
        })
    }
}

impl ProtectionStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let mut out = Self {
            unidentified_holes: measured.unidentified_holes(),
            ..Self::default()
        };
        let openings = SIDES.map(|side| measured.openings(side).map(Openings::new));
        out.hole_artwork = [0, 1].map(|s| openings[s].as_ref().map(|_| ArtworkCounts::default()));
        out.land_artwork = out.hole_artwork;
        let lands = SIDES.map(|side| Lands::new(measured, side));
        let mut vias = Vec::new();
        for bore in measured.bores.iter().filter(|b| measured.is_via(b)) {
            let hole = measured.hole(bore);
            let mut via = Closed {
                bore,
                span: measured.hole_span(bore),
                open: measured.stated_mask(bore),
                cover: [None; 2],
                meets: [Meets::Nothing; 2],
            };
            for side in SIDES {
                let s = side as usize;
                if !measured.passes(bore, outer_layer(side)) {
                    continue;
                }
                via.meets[s] = lands[s].meets(bore, &hole);
                if let Some(openings) = &openings[s] {
                    via.cover[s] = Some(openings.cover(&hole));
                    let land = own_land(&lands[s], bore, &hole);
                    let cover = land.map(|land| openings.cover(&land));
                    count_cover(&mut out.land_artwork[s], cover);
                }
                count_cover(&mut out.hole_artwork[s], via.cover[s]);
            }
            vias.push(via);
        }
        out.count(&vias);
        out.pads(measured, &vias);
        let without_board = out.quantities(measured, &vias, options);
        out.explain(measured, &vias, without_board);
        out
    }

    fn count(&mut self, vias: &[Closed]) {
        for via in vias {
            via.count_in(&mut self.protection);
            let new = || SpanProtection {
                span: via.span,
                protection: ProtectionCounts::default(),
            };
            if let Some(row) = row_of(&mut self.by_span, |r| r.span == via.span, new) {
                via.count_in(&mut row.protection);
            }
            let [opened, closed, cap] = via.conflicts();
            self.conflicts.closed_but_opened += usize::from(opened);
            self.conflicts.open_but_closed += usize::from(closed);
            self.conflicts.cap_without_fill += usize::from(cap);
            if opened || closed || cap {
                self.conflicts.vias.push(via.bore.via());
            }
        }
        self.by_span.sort_by_key(|r| ends(r.span));
        self.unspecified = Share::of(self.protection.unspecified, vias.len());
        self.conflicting = Share::of(self.protection.conflicting, vias.len());
    }

    fn pads(&mut self, measured: &Measurements<'_>, vias: &[Closed]) {
        let known = SIDES.map(|side| measured.knows_lands(side));
        let out = &mut self.in_pad;
        let mut counts = SideCount::default();
        let mut exposed = Some(0);
        for via in vias {
            if !via.meets.contains(&Meets::Pad) {
                out.undetermined += usize::from(via.meets.contains(&Meets::Unknown));
                continue;
            }
            let is_in = via.meets.map(|m| m == Meets::Pad);
            counts.add(is_in);
            via.count_in(&mut out.protection);
            let mut covers = SIDES.into_iter().filter(|&s| is_in[s as usize]);
            for side in covers.clone() {
                let is_row = |r: &InPadRow| (r.side, r.span) == (side, via.span);
                let new = || InPadRow {
                    side,
                    span: via.span,
                    protection: ProtectionCounts::default(),
                };
                if let Some(row) = row_of(&mut out.rows, is_row, new) {
                    via.count_in(&mut row.protection);
                }
            }
            // One open side is enough. Without one, a side without a mask layer leaves the answer open.
            let is_known = covers.clone().all(|s| via.cover[s as usize].is_some());
            let is_open = covers.any(|s| {
                let cover = via.cover[s as usize];
                cover.is_some_and(|c| c != Cover::Covered)
            });
            exposed = match exposed {
                Some(count) if is_open || is_known => Some(count + usize::from(is_open)),
                Some(_) | None => None,
            };
        }
        out.rows.sort_by_key(|r| (r.side as usize, ends(r.span)));
        out.sides = [0, 1].map(|s| known[s].then_some(counts.sides[s]));
        let all = known == [true; 2];
        out.count = all.then_some(counts.sides[0] + counts.sides[1] - counts.both);
        out.both = all.then_some(counts.both);
        out.exposed = exposed.filter(|_| all);
    }

    /// Measures fills and caps, and gives the number of window sizes without a value.
    fn quantities(
        &mut self,
        measured: &Measurements<'_>,
        vias: &[Closed],
        options: &DetailOptions,
    ) -> usize {
        let plating = measured.source.plating;
        // A tent says nothing of a fill, and holes that may be vias may be filled too.
        let says_nothing = vias.iter().all(|v| v.bore.protection.is_none())
            && !(vias.is_empty() && self.unidentified_holes == 0);
        let opening = |v: &Closed| measured.finished(v.bore).map(Opening::area);
        let mut places = Vec::new();
        let mut volumes = Vec::new();
        for via in vias.iter().filter(|v| v.bore.protection.filled) {
            let depth = measured.known_depth(via.bore.center, via.span);
            let volume = opening(via).zip(depth).map(|(area, depth)| area * depth);
            volumes.push(volume);
            places.extend(volume.map(|v| (millimetres(via.bore.center), v)));
            let new = || FillRow {
                material: plating.fill,
                span: via.span,
                vias: 0,
                unknown: 0,
                volume_mm3: None,
            };
            if let Some(row) = row_of(&mut self.fills, |r| r.span == via.span, new) {
                row.vias += 1;
                row.unknown += usize::from(volume.is_none());
                row.volume_mm3 = known_sum([row.volume_mm3, volume]);
            }
        }
        self.fills.sort_by_key(|r| ends(r.span));
        self.fill_mm3 = known_sum(volumes).filter(|_| !says_nothing);
        let caps = vias.iter().filter(|v| v.bore.protection.capped);
        // A cap lies over both ends.
        let caps: Vec<Option<f64>> = caps.map(|v| opening(v).map(|a| a * 2.0)).collect();
        self.unknown_caps = caps.iter().filter(|c| c.is_none()).count();
        let has_caps = !caps.is_empty();
        self.cap_mm2 = known_sum(caps).filter(|_| !says_nothing);
        let thickness = plating.cap.filter(|&t| t > 0).map(|t| t as f64 / 1e6);
        self.cap_mm3 = match (self.cap_mm2, thickness) {
            (Some(_), _) if !has_caps => Some(0.0),
            (Some(area), Some(thickness)) => Some(area * thickness),
            _ => None,
        };
        let board = measured.board.as_ref().map(|b| b.area() / 100.0);
        let places = measured.on_board(&places);
        let on_board = places.iter().fold(0.0, |sum, (_, volume)| sum + volume);
        self.fill_mm3_per_cm2 = board
            .filter(|&area| area > 0.0 && self.fill_mm3.is_some())
            .map(|area| on_board / area);
        let peaks = measured.local_peaks(&places, options);
        self.local_fill_mm3 = peaks.found;
        peaks.without_board
    }

    fn explain(&mut self, measured: &Measurements<'_>, vias: &[Closed], without_board: usize) {
        let masks = self.hole_artwork.iter().filter(|a| a.is_none()).count();
        let sides = self.in_pad.sides.iter().filter(|s| s.is_none()).count();
        let filled = vias.iter().filter(|v| v.bore.protection.filled);
        let plugged = vias
            .iter()
            .filter(|v| !v.bore.protection.filled && v.bore.protection.plugged.contains(&true));
        let has_unknown_cap = self.protection.capped > 0 && measured.source.plating.cap.is_none();
        let has_unknown_fill = self.protection.filled > 0 && measured.source.plating.fill.is_none();
        self.notes = super::holes::notes([
            (
                self.unidentified_holes,
                "unidentified-hole",
                "The source does not say whether a hole is a via. It is not counted as one.",
            ),
            (
                self.protection.unspecified,
                "via-protection",
                "The source does not say how a via is closed.",
            ),
            (
                masks,
                "no-mask",
                "A side has no solder mask layer, so nothing is known of its openings over vias.",
            ),
            (
                sides,
                "no-lands",
                "The source does not say which copper of a side is a land, so vias in pads cannot be told.",
            ),
            (
                self.in_pad.undetermined,
                "land-function",
                "A via lies in a land that the source gives no use. It may be its own land or a pad.",
            ),
            (
                filled.count() - known_fills(&self.fills),
                "fill-volume",
                "The finished size or the depth of a filled via is unknown, and so is the volume of its fill.",
            ),
            (
                plugged.count(),
                "plug-depth",
                "The source does not say how deep the plug of a via goes. It has no volume.",
            ),
            (
                usize::from(has_unknown_fill),
                "fill-material",
                "The source does not say what fills the vias.",
            ),
            (
                usize::from(has_unknown_cap),
                "cap-thickness",
                "The source does not say how thick the caps are.",
            ),
            LocalPeaks::note(without_board),
        ]);
    }
}

fn known_fills(rows: &[FillRow]) -> usize {
    rows.iter().map(|r| r.vias - r.unknown).sum()
}

/// What rows are sorted by.
fn ends(span: Option<LayerSpan>) -> impl Ord {
    let ends = span.map(|s| (s.from, s.to));
    (ends.is_none(), ends)
}

/// The land of a via with its hole: its own, or for a hole the one of a via around the same centre.
fn own_land(lands: &Lands, bore: &Bore, hole: &Region) -> Option<Region> {
    let found = lands.filed.near(hole.bounds(), 0.0).find(|&i| {
        let is_same_place = |l: &Land| l.position.distance(bore.center) <= SAME_PLACE;
        lands.all.get(i).is_some_and(|l| {
            l.owner == bore.via()
                || (matches!(bore.owner, Owner::Hole(_))
                    && l.function == Some(LandFunction::Via)
                    && is_same_place(l))
        })
    })?;
    let mut land = lands.all.get(found)?.region.clone();
    land.add(hole.clone());
    Some(land.merged())
}
