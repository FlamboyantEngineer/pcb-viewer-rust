//! How vias are closed, and vias in pads.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::Xy;
use super::area::{Region, millimetres};
use super::boxes::Boxes;
use super::holes::{Bore, LocalPeaks, known_sum, row_of, weakest};
use super::measure::{self, Land, SIDES};
use super::pads::LandUse;
use super::rings::{LandIndex, SAME_PLACE, is_same_land};
use super::{DetailOptions, LocalPeak, Measurements, Provenance, Share};
use crate::board::HoleFill;
use crate::fabrication::LandFunction;
use crate::layer::{Layer, LayerSpan, Side};
use crate::{Diagnostic, Owner};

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
    /// How many of them have a fill of an unknown volume: their finished size, their depth or the thickness of their caps is
    /// unknown.
    pub unknown: usize,
    /// The fill of the others, between their caps, cubic millimetres. `None` when all are unknown.
    pub volume_mm3: Option<f64>,
    /// The room in the finished bores before anything is in them, as far as it is known, cubic millimetres. The fill of a
    /// via with caps of an unknown thickness is less than that. `None` when no room is known.
    #[cfg_attr(feature = "serde", serde(default))]
    pub capacity_mm3: Option<f64>,
    /// The copper of the caps in these bores, as far as it is known, cubic millimetres. 0 without caps, `None` when none
    /// of it is known.
    #[cfg_attr(feature = "serde", serde(default))]
    pub cap_mm3: Option<f64>,
    /// How the depths behind [`Self::volume_mm3`] and [`Self::capacity_mm3`] are known: the weakest of those vias whose
    /// room is known. `Unavailable` when no room is known, and in a file from before this was told.
    #[cfg_attr(feature = "serde", serde(default))]
    pub depth_provenance: Provenance,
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
    /// All known fill, between the caps, cubic millimetres. `None` when none of it is known, and when the source names no
    /// fill, cap, plug or cover on any via.
    pub fill_mm3: Option<f64>,
    /// The finished openings that caps close, all ends together, square millimetres. `None` as for `fill_mm3`.
    pub cap_mm2: Option<f64>,
    /// The copper of the caps over those openings, cubic millimetres. `None` when their thickness is unknown too.
    pub cap_mm3: Option<f64>,
    /// Capped vias whose finished size is unknown.
    pub unknown_caps: usize,
    /// The known room in the finished bores of vias that are filled, capped or plugged, before anything is in them, cubic
    /// millimetres. `None` as for `fill_mm3`.
    pub capacity_mm3: Option<f64>,
    /// What is known to stay open in these bores, cubic millimetres: nothing in a filled one, and the room between the caps
    /// of one without a fill. `None` as for `fill_mm3`.
    pub residual_void_mm3: Option<f64>,
    /// How the depths behind [`Self::fill_mm3`], [`Self::capacity_mm3`] and [`Self::residual_void_mm3`] are known: the
    /// weakest of those vias whose room is known. `Unavailable` without a known room, and in a file from before this was
    /// told.
    pub depth_provenance: Provenance,
    /// Vias of these whose open room is unknown, such as all plugged ones.
    pub unknown_residual: usize,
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
pub(super) enum Cover {
    Covered,
    Partial,
    Exposed,
}

/// What is open or bare by less than this share of its area is a matter of rounding.
const ROUNDING: f64 = 1e-3;

/// Most edges of a tile in [`Openings`].
const TILE: usize = 128;

/// The openings of one side, in tiles that are filed by place. The openings of many vias can be one piece, and no via or
/// land should have to look at all of it.
pub(super) struct Openings {
    /// The number of its opening, and a part of it.
    tiles: Vec<(usize, Region)>,
    filed: Boxes,
    /// The area of each opening, square millimetres.
    areas: Vec<f64>,
}

impl Openings {
    /// The connected pieces of a [merged](Region::merged) region, numbered in their order.
    pub fn new(openings: &Region) -> Self {
        Self::of(openings.pieces())
    }

    /// Areas that do not overlap, numbered in their order.
    pub fn of(pieces: impl IntoIterator<Item = Region>) -> Self {
        let mut tiles = Vec::new();
        let mut areas = Vec::new();
        for (number, piece) in pieces.into_iter().enumerate() {
            areas.push(piece.area());
            tiles.extend(piece.tiles(TILE).into_iter().map(|t| (number, t)));
        }
        let filed = Boxes::new(tiles.iter().map(|(_, t)| t.bounds()).enumerate());
        Self {
            tiles,
            filed,
            areas,
        }
    }

    fn near(&self, box_: [f64; 4]) -> impl Iterator<Item = &(usize, Region)> {
        let near = self.filed.near(box_, 0.0);
        near.filter_map(|i| self.tiles.get(i))
    }

    /// The area that a region has in common with each opening near it, by the numbers of these in their order.
    pub fn shared(&self, region: &Region) -> Vec<(usize, f64)> {
        let mut out: Vec<(usize, f64)> = Vec::new();
        // The tiles of one opening follow each other.
        for (number, tile) in self.near(region.bounds()) {
            let area = region.within(tile).area();
            match out.last_mut() {
                Some((last, sum)) if last == number => *sum += area,
                _ => out.push((*number, area)),
            }
        }
        out
    }

    /// The area of an opening, square millimetres.
    pub fn area(&self, number: usize) -> f64 {
        self.areas.get(number).copied().unwrap_or(0.0)
    }

    /// The parts of openings near a box, for a boolean. They are not joined.
    pub fn gathered(&self, box_: [f64; 4]) -> Region {
        let mut out = Region::default();
        for (_, tile) in self.near(box_) {
            out.add(tile.clone());
        }
        out
    }

    /// The opening that a place lies in.
    pub fn at(&self, [x, y]: Xy) -> Option<usize> {
        let mut near = self.near([x, y, x, y]);
        near.find(|(_, tile)| tile.contains([x, y]))
            .map(|(number, _)| *number)
    }

    pub fn cover(&self, of: &Region) -> Cover {
        let whole = of.area();
        let open: f64 = self.shared(of).iter().map(|(_, area)| area).sum();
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
    uses: &'a [LandUse],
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
        let layer = Layer::outer_copper(side);
        let lands = measured.lands(layer);
        let is_unclear = |l: &Land| l.function.is_none() && matches!(l.owner, Owner::Graphic(_));
        let index = lands.iter().any(is_unclear);
        let index = index.then(|| LandIndex::of(measured, layer));
        Self {
            all: lands,
            filed: Boxes::new(lands.iter().map(|l| l.region.bounds()).enumerate()),
            index,
            uses: measured.land_uses(layer),
        }
    }

    fn meets(&self, bore: &Bore, hole: &Region) -> Meets {
        let whole = hole.area();
        let own = self.index.as_ref().and_then(|index| index.of_hole(bore));
        let own = own.and_then(|i| self.all.get(i));
        let own = own.filter(|l| matches!(l.function, None | Some(LandFunction::Via)));
        // A file can flash one land twice.
        let is_own = |land: &Land| own.is_some_and(|own| is_same_land(own, land));
        let found = self.filed.near(hole.bounds(), 0.0).filter_map(|i| {
            let land = self.all.get(i)?;
            let is_drawn = land.function.is_none() && matches!(land.owner, Owner::Graphic(_));
            let what = match self.uses.get(i)? {
                _ if bore.owners.contains(&land.owner) => return None,
                _ if is_drawn && (own.is_none() || is_own(land)) => Meets::Unknown,
                LandUse::Via => return None,
                LandUse::Unclear => Meets::Unknown,
                LandUse::Pad(_) => Meets::Pad,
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
            if !self.passes(bore, Layer::outer_copper(side)) {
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
        let openings = SIDES.map(|side| measured.filed_openings(side));
        out.hole_artwork = [0, 1].map(|s| openings[s].map(|_| ArtworkCounts::default()));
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
                if !measured.passes(bore, Layer::outer_copper(side)) {
                    continue;
                }
                via.meets[s] = lands[s].meets(bore, hole);
                if let Some(openings) = openings[s] {
                    via.cover[s] = Some(openings.cover(hole));
                    let land = own_land(&lands[s], bore, hole);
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
        let mut places = Vec::new();
        let mut fills = Vec::new();
        let mut caps = Vec::new();
        let mut closed = Vec::new();
        let mut depths = Vec::new();
        for via in vias {
            let protection = via.bore.protection;
            let is_plugged = protection.plugged.contains(&true);
            if !(protection.filled || protection.capped || is_plugged) {
                continue;
            }
            let inside = measured.inside(via.bore);
            let (capacity, cap) = (inside.capacity(), inside.cap_volume());
            closed.push((capacity, inside.residual()));
            let depth = capacity.map_or(Provenance::Unavailable, |_| inside.depth_provenance);
            depths.push(depth);
            if protection.capped {
                caps.push((inside.cap_area(), cap));
            }
            if !protection.filled {
                continue;
            }
            let volume = inside.fill();
            fills.push(volume);
            places.extend(volume.map(|v| (millimetres(via.bore.center), v)));
            let new = || FillRow {
                material: plating.fill,
                span: via.span,
                vias: 0,
                unknown: 0,
                volume_mm3: None,
                capacity_mm3: None,
                cap_mm3: None,
                depth_provenance: Provenance::Unavailable,
            };
            if let Some(row) = row_of(&mut self.fills, |r| r.span == via.span, new) {
                row.vias += 1;
                row.unknown += usize::from(volume.is_none());
                row.volume_mm3 = known_sum([row.volume_mm3, volume]);
                row.capacity_mm3 = known_sum([row.capacity_mm3, capacity]);
                row.cap_mm3 = known_sum([row.cap_mm3, cap]);
                row.depth_provenance = weakest([row.depth_provenance, depth]);
            }
        }
        self.fills.sort_by_key(|r| ends(r.span));
        self.unknown_caps = caps.iter().filter(|(area, _)| area.is_none()).count();
        self.unknown_residual = closed.iter().filter(|(_, open)| open.is_none()).count();
        let sum = |values: Vec<Option<f64>>| known_sum(values).filter(|_| !says_nothing);
        self.fill_mm3 = sum(fills);
        self.cap_mm2 = sum(caps.iter().map(|(area, _)| *area).collect());
        self.cap_mm3 = sum(caps.iter().map(|(_, volume)| *volume).collect());
        self.capacity_mm3 = sum(closed.iter().map(|(room, _)| *room).collect());
        self.residual_void_mm3 = sum(closed.iter().map(|(_, open)| *open).collect());
        if self.capacity_mm3.is_some() {
            self.depth_provenance = weakest(depths);
        }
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
        let is_too_thick = |v: &Closed| {
            let inside = measured.inside(v.bore);
            inside.cap_area().is_some() && inside.cap_volume().is_none()
        };
        let has_no_cap = measured.source.plating.cap.is_none_or(|t| t <= 0);
        let has_unknown_cap =
            self.protection.capped > 0 && (has_no_cap || vias.iter().any(is_too_thick));
        let has_unknown_fill = self.protection.filled > 0 && measured.source.plating.fill.is_none();
        self.notes = measure::notes([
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
                "The finished size, the depth or the thickness of the caps of a filled via is unknown, and so is the volume \
                 of its fill.",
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
                "The source does not say how thick the caps are, or they are thicker than a via has room for.",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Point;

    /// PV-STAT-16.12: the openings of many vias in one piece are in small tiles, so that no via looks at all of them, and
    /// a tile border over a hole changes nothing.
    #[test]
    fn one_large_opening_is_asked_in_small_tiles() {
        let disc = |i: i32, j: i32, diameter: i64| {
            let center = Point::from_mm(f64::from(i), f64::from(j));
            Region::circle(center, diameter, 1_000.0)
        };
        let places = || (0..12).flat_map(|i| (0..12).map(move |j| (i, j)));
        let mut open = Region::default();
        for (i, j) in places() {
            open.add(disc(i, j, 1_050_000));
        }
        let open = open.merged();
        assert_eq!(open.pieces().count(), 1);
        let filed = Openings::new(&open);
        assert!(filed.tiles.len() > 1);
        assert!(filed.tiles.iter().all(|(_, t)| t.edges().count() <= TILE));
        let area: f64 = filed.tiles.iter().map(|(_, t)| t.area()).sum();
        assert!((area - open.area()).abs() < 1e-5);
        for (i, j) in places() {
            assert_eq!(filed.cover(&disc(i, j, 400_000)), Cover::Exposed);
            assert_eq!(filed.cover(&disc(i, j, 1_200_000)), Cover::Partial);
        }
        assert_eq!(filed.cover(&disc(13, 0, 400_000)), Cover::Covered);
    }

    /// PV-STAT-16.12, 17.13: a land finds the numbers of its openings and what it has in common with each in the tiles near
    /// it, of which there are few however many vias share the opening.
    #[test]
    fn a_land_asks_only_the_tiles_near_it() {
        let disc = |i: i32, j: i32, diameter: i64| {
            let center = Point::from_mm(f64::from(i), f64::from(j));
            Region::circle(center, diameter, 1_000.0)
        };
        let mut open = disc(-3, 0, 1_050_000);
        for (i, j) in (0..12).flat_map(|i| (0..12).map(move |j| (i, j))) {
            open.add(disc(i, j, 1_050_000));
        }
        let open = open.merged();
        let pieces: Vec<Region> = open.pieces().collect();
        assert_eq!(pieces.len(), 2);
        let filed = Openings::new(&open);
        for (i, j) in [(0, 0), (5, 6), (11, 11), (-3, 0)] {
            let land = disc(i, j, 1_200_000);
            assert!(filed.near(land.bounds()).count() <= 16);
            let shared = filed.shared(&land);
            assert_eq!(shared.len(), 1);
            let (number, area) = shared[0];
            assert!((area - land.within(&pieces[number]).area()).abs() < 1e-6);
            assert!((filed.area(number) - pieces[number].area()).abs() < 1e-9);
            let center = [f64::from(i), f64::from(j)];
            assert_eq!(filed.at(center), Some(number));
            let near = filed.gathered(land.bounds());
            assert!((land.within(&near).area() - area).abs() < 1e-6);
        }
        assert_eq!(filed.at([-1.5, 0.0]), None);
        assert_eq!(filed.shared(&disc(-1, 20, 400_000)).len(), 0);
    }
}
