//! Plated holes that a back drill widens: what is left of the barrel, and the opening that the drill makes.
//!
//! A back drill and the hole under it are two records of one opening. Drilling, protection, plating and mass take the
//! opening from here, so that the volume that both share counts once.

use std::collections::{BTreeMap, BTreeSet, HashMap};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, point};
use super::boxes::Boxes;
use super::drilling::{TOUCH, along, share_depth};
use super::edges::{Edges, Gap, between};
use super::figures::least;
use super::holes::{Bore, Opening, told_sum};
use super::measure::millimetres;
use super::solids::Slab;
use super::{Completeness, DetailOptions, Located, Measurements, Provenance};
use crate::fabrication::{DiameterBasis, HoleFunction};
use crate::geometry::Point;
use crate::layer::{Layer, LayerSpan, StackMaterial};
use crate::{Diagnostic, Owner};

/// A plated hole with the back drills that widen it.
///
/// Sides are the upper and the lower end of the hole. The source states the copper layers that a drill removes and not how
/// far the tool goes. The drill counts up to the near face of the next copper layer, where the barrel ends.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct BackDrilledHole {
    /// The pad, via or hole with the plated wall. `None` only in a value that no board gave.
    pub hole: Option<Owner>,
    /// The holes of the board that are the back drills, by the side they enter from. One that removes the whole barrel is
    /// in both. Both are empty where the layers of a drill are unknown or lie inside the barrel.
    pub drills: [Vec<Owner>; 2],
    /// Their centre.
    pub position: Point,
    /// The copper layers of the hole before back drilling. `None` when the source does not say.
    pub span: Option<LayerSpan>,
    /// The copper layers that the barrel still reaches. `None` when nothing is left of it and when it is unknown.
    pub barrel: Option<LayerSpan>,
    /// The length of the barrel that is left, millimetres. 0 when nothing is left, `None` when it is unknown.
    pub barrel_mm: Option<f64>,
    /// The finished plated wall that is left, square millimetres. `None` when its size or plating is unknown.
    pub plated_wall_mm2: Option<f64>,
    /// How deep the wider opening goes from each side, millimetres. 0 on a side without a drill, `None` when it is
    /// unknown.
    pub enlarged_depth_mm: [Option<f64>; 2],
    /// How deep the drill has to go at least to remove its layers, millimetres. `None` when it is unknown.
    pub least_depth_mm: [Option<f64>; 2],
    /// How the depths are known. At best they are inferred, from the layers and the stack-up.
    pub depth_basis: Provenance,
    /// The unplated wall of the wider openings, without the steps between two widths, square millimetres. `None` when it
    /// is unknown.
    pub enlarged_wall_mm2: Option<f64>,
    /// The final diameter at each end, or the width of a slot, millimetres. Caps do not count. `None` when it is unknown.
    pub opening_width_mm: [Option<f64>; 2],
    /// The final length of a slot at each end, millimetres. `None` for a round opening and when it is unknown.
    pub opening_length_mm: [Option<f64>; 2],
    /// The room in the barrel and in the wider openings, before anything fills them, cubic millimetres. `None` when it is
    /// unknown. Of several plated holes under one drill only the first counts the wider opening. A wider hole that takes the
    /// whole barrel is no back drill unless the source calls it so. It counts by itself, and what it has in common with a
    /// drill is in its own room and wall alone.
    pub void_mm3: Option<f64>,
    /// The smallest distance from a wider opening to finished copper on the layers that it passes, micrometres. 0 where it
    /// touches copper, `None` when there is none within [`DetailOptions::reach_mm`] and when it is unknown.
    pub copper_clearance_um: Option<Located>,
    /// The smallest distance from a wider opening to the finished opening of a hole at another place in the same depth of
    /// the board, micrometres. 0 where they meet, `None` without one within [`DetailOptions::reach_mm`]. A hole of
    /// unknown finished size is left out and counted in [`Self::hole_completeness`].
    pub hole_clearance_um: Option<Located>,
    /// What the diameter of that other hole is in the source. Its finished opening is worked out from it where it is
    /// [`Drilled`](DiameterBasis::Drilled). `None` without a distance.
    pub hole_clearance_basis: Option<DiameterBasis>,
    /// The smallest distance from a wider opening to the edge of the board or of a cut-out, micrometres. 0 where it
    /// crosses the edge, `None` without an outline, beside the board and beyond [`DetailOptions::reach_mm`].
    pub edge_clearance_um: Option<Located>,
    /// What [`Self::copper_clearance_um`] is worth. It counts the back drills of this hole, and as unknown those of
    /// unknown layers or size and the layers of unknown copper that a drill passes.
    pub copper_completeness: Completeness,
    /// What [`Self::hole_clearance_um`] is worth. It counts the back drills of this hole, and as unknown those of unknown
    /// layers or size and the holes of unknown finished size within the reach.
    pub hole_completeness: Completeness,
    /// What [`Self::edge_clearance_um`] is worth. It counts the back drills of this hole, and as unknown those of unknown
    /// layers or size and all of them on a board without an outline.
    pub edge_completeness: Completeness,
}

/// All plated holes that back drills widen. A sum holds the known values. It is `None` when none of them is known, and when
/// they are 0 beside an unknown one.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct BackDrillStatistics {
    /// The holes, in the order of the board.
    pub holes: Vec<BackDrilledHole>,
    /// The barrels that are left, end to end, millimetres.
    pub barrel_mm: Option<f64>,
    /// The finished plated walls that are left, square millimetres.
    pub plated_wall_mm2: Option<f64>,
    /// The unplated walls of the wider openings, square millimetres.
    pub enlarged_wall_mm2: Option<f64>,
    /// The room in the barrels and the wider openings, cubic millimetres.
    pub void_mm3: Option<f64>,
    /// The smallest [`BackDrilledHole::copper_clearance_um`].
    pub copper_clearance_um: Option<Located>,
    /// The smallest [`BackDrilledHole::hole_clearance_um`].
    pub hole_clearance_um: Option<Located>,
    /// The [`BackDrilledHole::hole_clearance_basis`] of that.
    pub hole_clearance_basis: Option<DiameterBasis>,
    /// The smallest [`BackDrilledHole::edge_clearance_um`].
    pub edge_clearance_um: Option<Located>,
    /// What [`Self::copper_clearance_um`] is worth. It counts each back drill once, as in
    /// [`BackDrilledHole::copper_completeness`].
    pub copper_completeness: Completeness,
    /// What [`Self::hole_clearance_um`] is worth, as in [`BackDrilledHole::hole_completeness`].
    pub hole_completeness: Completeness,
    /// What [`Self::edge_clearance_um`] is worth, as in [`BackDrilledHole::edge_completeness`].
    pub edge_completeness: Completeness,
    /// Holes whose volume after back drilling is unknown.
    pub unknown: usize,
    /// Back drills without a narrower plated hole at their centre. What they widen is unknown, and they are in no total.
    pub unmatched: Vec<Owner>,
}

/// The part of the board that a hole takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Part {
    /// The copper layers that it goes through.
    pub layers: LayerSpan,
    /// The same, and at the end of a back drill the next copper layer, at whose face it stops.
    pub until: LayerSpan,
}

impl From<LayerSpan> for Part {
    fn from(layers: LayerSpan) -> Self {
        Self {
            layers,
            until: layers,
        }
    }
}

impl Part {
    /// Whether it goes through a layer of a stack.
    pub fn passes(self, slab: &Slab<'_>) -> bool {
        let is_copper = slab.entry.material == StackMaterial::Copper;
        slab.is_passed(if is_copper { self.layers } else { self.until })
    }

    /// The heights of its two ends, the lower one first.
    pub fn faces(self, slabs: &[Slab<'_>]) -> Option<[f64; 2]> {
        let copper = slabs
            .iter()
            .filter(|s| s.entry.material == StackMaterial::Copper && s.is_passed(self.until));
        let mut heights = copper.filter_map(|s| s.heights);
        let first = heights.next()?;
        let last = heights.next_back().unwrap_or(first);
        let is_short = [
            self.until.from != self.layers.from,
            self.until.to != self.layers.to,
        ];
        Some([
            last[usize::from(is_short[1])],
            first[usize::from(!is_short[0])],
        ])
    }
}

/// What a back drill takes from the board. Both are unknown where nothing shows its layers.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Reach {
    pub part: Option<Part>,
    /// How deep it goes, millimetres.
    pub depth: Option<f64>,
}

/// What the back drills of a board do to its plated holes.
#[derive(Default)]
pub(super) struct BackDrilled {
    holes: Vec<Widened>,
    /// The places in `holes` by [`Bore::owner`].
    by_hole: BTreeMap<Owner, usize>,
    /// The back drills over a plated hole.
    drills: BTreeMap<Owner, Reach>,
    unmatched: Vec<Owner>,
}

/// A plated hole after back drilling.
pub(super) struct Widened {
    pub figures: BackDrilledHole,
    /// Which ends the drills cut away. `None` when it is unknown.
    pub cut: Option<[bool; 2]>,
    /// All drills over it, also where their layers are unknown.
    drills: Vec<Owner>,
}

/// A back drill over one hole.
struct Over<'a> {
    bore: &'a Bore,
    /// Whether it removes the upper and the lower end of the hole.
    cuts: [bool; 2],
    part: Part,
    depth: Option<f64>,
    /// `None` when its size is unknown.
    opening: Option<Opening>,
    count: Count,
}

/// Where the volume of a hole over a plated one counts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Count {
    /// With this plated hole.
    Here,
    /// With another plated hole at the same place.
    Beside,
    /// By itself. It is no back drill.
    Alone,
}

impl BackDrilled {
    pub fn of(measured: &Measurements<'_>) -> Self {
        let mut out = Self::default();
        let mut places: HashMap<Point, Vec<&Bore>> = HashMap::new();
        for bore in &measured.bores {
            places.entry(bore.place).or_default().push(bore);
        }
        // The hole that counts each drill, and all that it widens.
        let mut over: HashMap<Owner, Vec<(&Bore, Count)>> = HashMap::new();
        for drill in &measured.bores {
            // One that goes through the whole board is a hole of its own, and leaves nothing of a hole under it.
            let is_back_drill = measured.is_back_drill(drill);
            if !is_back_drill && !measured.back_drills.is_wider(drill) {
                continue;
            }
            let here = places.get(&drill.place).into_iter().flatten();
            let under = || here.clone().filter(|p| measured.is_widened(p, drill));
            let is_whole = |p: &Bore| drill.span.from <= p.span.from && p.span.to <= drill.span.to;
            let first = under().min_by_key(|p| {
                let ends = (p.span.from, p.span.to);
                (is_whole(p), ends, p.drill.diameter, p.owner)
            });
            let Some(first) = first else {
                out.unmatched.extend(is_back_drill.then_some(drill.owner));
                continue;
            };
            if is_back_drill {
                out.drills.insert(drill.owner, Reach::default());
            }
            for hole in under() {
                let count = if !is_back_drill {
                    Count::Alone
                } else if hole.owner == first.owner {
                    Count::Here
                } else {
                    Count::Beside
                };
                over.entry(hole.owner).or_default().push((drill, count));
            }
        }
        for bore in &measured.bores {
            if let Some(drills) = over.get(&bore.owner) {
                out.by_hole.insert(bore.owner, out.holes.len());
                let hole = out.widen(measured, bore, drills);
                out.holes.push(hole);
            }
        }
        out
    }

    fn widen(
        &mut self,
        measured: &Measurements<'_>,
        bore: &Bore,
        drills: &[(&Bore, Count)],
    ) -> Widened {
        let span = measured.hole_span(bore);
        let mut figures = BackDrilledHole {
            hole: Some(bore.owner),
            position: bore.center,
            span,
            ..BackDrilledHole::default()
        };
        let layers = measured.copper_layers().into_iter();
        let layers: Vec<Layer> = layers.filter(|&l| measured.passes(bore, l)).collect();
        let is_left = |l: &Layer| !drills.iter().any(|(d, _)| d.span.contains(*l));
        let left: Vec<Layer> = layers.iter().copied().filter(is_left).collect();
        let over: Option<Vec<Over>> = drills
            .iter()
            .map(|&drill| over_hole(measured, &layers, drill))
            .collect();
        // The barrel is in one piece, and two drills that leave nothing of it meet at an unknown height.
        let over = over.filter(|over| {
            let ends = left.first().zip(left.last());
            let between = ends.map_or(0, |(a, b)| {
                layers.iter().filter(|l| *a <= **l && **l <= *b).count()
            });
            let is_through = |o: &Over| o.cuts == [true; 2];
            span.is_some()
                && between == left.len()
                && over.iter().any(is_through) == left.is_empty()
        });
        let drills = drills.iter().map(|(d, _)| d.owner).collect();
        let Some(over) = over else {
            return Widened {
                figures,
                cut: None,
                drills,
            };
        };
        for o in over.iter().filter(|o| o.count == Count::Here) {
            let reach = Reach {
                part: Some(o.part),
                depth: o.depth,
            };
            self.drills.insert(o.bore.owner, reach);
        }
        let barrel = left.first().zip(left.last());
        figures.barrel = barrel.map(|(&from, &to)| LayerSpan { from, to });
        figures.barrel_mm = match figures.barrel {
            Some(barrel) => measured.known_depth(bore.center, Some(barrel)),
            None => Some(0.0),
        };
        let own = measured.finished(bore);
        let wall = own.zip(figures.barrel_mm).map(|(o, l)| o.perimeter() * l);
        let is_plated = measured.hole_plating(bore) == Some(true);
        figures.plated_wall_mm2 = wall.filter(|_| is_plated);
        for side in [0, 1] {
            let here = || over.iter().filter(|o| o.cuts[side]);
            figures.drills[side] = here().map(|o| o.bore.owner).collect();
            let depths = |of: &dyn Fn(&Over) -> Option<f64>| {
                here().try_fold(0.0_f64, |most, o| of(o).map(|d| most.max(d)))
            };
            figures.enlarged_depth_mm[side] = depths(&|o| o.depth);
            figures.least_depth_mm[side] =
                depths(&|o| measured.known_depth(bore.center, Some(o.bore.span)));
            let wide = if here().next().is_none() {
                own
            } else {
                widest(here().map(|o| o.opening))
            };
            figures.opening_width_mm[side] = wide.map(|o| o.width);
            figures.opening_length_mm[side] = wide.and_then(|o| o.length);
        }
        // A drill through the whole hole cuts both ends and counts once, before what those from one side add to it.
        let mut taken: Vec<&Over> = over.iter().filter(|o| o.count == Count::Alone).collect();
        let (through, partial): (Vec<&Over>, Vec<&Over>) = over
            .iter()
            .filter(|o| o.count == Count::Here)
            .partition(|o| o.cuts == [true; 2]);
        let whole = steps(through.iter().copied(), &taken);
        taken.extend(through);
        let sides = [0, 1].map(|side| {
            let here = partial.iter().copied().filter(|o| o.cuts[side]);
            steps(here, &taken)
        });
        let mut wider = [whole, sides[0], sides[1]].into_iter();
        let wider = wider.try_fold([0.0; 2], |sum, step| {
            step.map(|s| [sum[0] + s[0], sum[1] + s[1]])
        });
        let is_bare = |o: &Over| measured.hole_plating(o.bore) == Some(false);
        let enlarged = wider.map(|w| w[1]);
        figures.enlarged_wall_mm2 = enlarged.filter(|_| over.iter().all(is_bare));
        let inner = own.zip(figures.barrel_mm).map(|(o, l)| o.area() * l);
        // Without a barrel its size does not matter.
        let inner = inner.or(figures.barrel_mm.filter(|l| *l == 0.0));
        figures.void_mm3 = inner.zip(wider).map(|(own, w)| own + w[0]);
        let are_deep = figures.enlarged_depth_mm.iter().all(Option::is_some);
        if are_deep || figures.barrel_mm.is_some() {
            let holes = over.iter().map(|o| o.bore).chain([bore]);
            figures.depth_basis = holes.fold(Provenance::Inferred, |basis, b| {
                let is_named = measured.hole_function(b) == Some(HoleFunction::BackDrill);
                let is_unsure = measured.hole_plating(b).is_none() && !is_named;
                let plating = if is_unsure {
                    Provenance::Assumed
                } else {
                    basis
                };
                basis.and(measured.span_provenance(b)).and(plating)
            });
        }
        let cut = [0, 1].map(|side| over.iter().any(|o| o.cuts[side]));
        Widened {
            figures,
            cut: Some(cut),
            drills,
        }
    }

    /// What the back drills leave of a hole. `None` for a hole that none of them widens.
    pub fn hole(&self, bore: &Bore) -> Option<&Widened> {
        self.by_hole
            .get(&bore.owner)
            .and_then(|&i| self.holes.get(i))
    }

    /// What a back drill takes. `None` for a hole that is no back drill over a plated one.
    pub fn drill(&self, bore: &Bore) -> Option<Reach> {
        self.drills.get(&bore.owner).copied()
    }
}

/// A drill over a hole with these layers. `None` when its layers are unknown or it enters from neither end.
fn over_hole<'a>(
    measured: &Measurements<'_>,
    layers: &[Layer],
    (drill, count): (&'a Bore, Count),
) -> Option<Over<'a>> {
    let span = measured.hole_span(drill)?;
    let (&top, &bottom) = (layers.first()?, layers.last()?);
    let cuts = [top, bottom].map(|l| span.contains(l));
    let depth = |from, to| measured.known_depth(drill.center, Some(LayerSpan { from, to }));
    let (part, depth) = match cuts {
        [true, true] => (span.into(), depth(span.from, span.to)),
        [true, false] => {
            let next = *layers.iter().find(|&&l| l > span.to)?;
            let whole = depth(span.from, bottom).zip(depth(next, bottom));
            let until = LayerSpan { to: next, ..span };
            let part = Part {
                layers: span,
                until,
            };
            (part, whole.map(|(a, b)| a - b))
        }
        [false, true] => {
            let next = *layers.iter().rev().find(|&&l| l < span.from)?;
            let whole = depth(top, span.to).zip(depth(top, next));
            let until = LayerSpan { from: next, ..span };
            let part = Part {
                layers: span,
                until,
            };
            (part, whole.map(|(a, b)| a - b))
        }
        [false, false] => return None,
    };
    Some(Over {
        bore: drill,
        cuts,
        part,
        depth,
        opening: measured.finished(drill),
        count,
    })
}

/// The widest of some openings. `None` when one of them is unknown.
fn widest(openings: impl Iterator<Item = Option<Opening>>) -> Option<Opening> {
    let openings: Option<Vec<Opening>> = openings.collect();
    let openings = openings?.into_iter();
    openings.max_by(|a, b| a.area().total_cmp(&b.area()))
}

/// The room and the wall of the drills from one side: at each depth those of the widest one that goes so deep, less those
/// of the widest hole that has `taken` its part there. `None` where a drill goes past the end of such a hole.
fn steps<'a>(drills: impl Iterator<Item = &'a Over<'a>>, holes: &[&Over<'_>]) -> Option<[f64; 2]> {
    let mut drills = drills.peekable();
    if drills.peek().is_none() {
        return Some([0.0; 2]);
    }
    let mut taken = [0.0; 2];
    if !holes.is_empty() {
        let hole = widest(holes.iter().map(|o| o.opening))?;
        taken = [hole.area(), hole.perimeter()];
    }
    let is_within = |o: &Over| {
        let own = o.part.layers;
        let mut spans = holes.iter().map(|a| a.part.layers);
        spans.all(|s| s.from <= own.from && own.to <= s.to)
    };
    let found = drills.map(|o| is_within(o).then_some((o.depth?, o.opening?)));
    let mut drills = found.collect::<Option<Vec<(f64, Opening)>>>()?;
    drills.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut sum = [0.0; 2];
    let mut reached = 0.0;
    for (i, (depth, _)) in drills.iter().enumerate() {
        let deeper = drills.iter().skip(i).map(|(_, opening)| *opening);
        let wide = widest(deeper.map(Some))?;
        sum[0] += (wide.area() - taken[0]).max(0.0) * (depth - reached);
        sum[1] += (wide.perimeter() - taken[1]).max(0.0) * (depth - reached);
        reached = *depth;
    }
    Some(sum)
}

/// The nearest thing of one kind to a back drill, or to several.
#[derive(Clone)]
struct Near {
    found: Option<Located>,
    worth: Completeness,
}

impl Near {
    fn all<'a>(near: impl Iterator<Item = &'a Self> + Clone, reach_mm: f64) -> Self {
        let none = Completeness::of(Some(reach_mm), false, 0, 0);
        Self {
            found: least(near.clone().filter_map(|n| n.found.clone())),
            worth: near.fold(none, |sum, n| sum.and(n.worth)),
        }
    }
}

/// What the wider openings come near to.
struct Survey<'m> {
    measured: &'m Measurements<'m>,
    /// The finished copper of the layers that back drills pass.
    copper: BTreeMap<Layer, Edges>,
    holes: Boxes,
    board: Option<Edges>,
    reach: f64,
    /// The reach that is asked for, which `reach` is a hair above.
    stated_reach: f64,
}

impl<'m> Survey<'m> {
    fn new(measured: &'m Measurements<'m>, drills: &[&Bore], options: &DetailOptions) -> Self {
        let layers = measured.copper_layers().into_iter();
        let passed = layers.filter(|&l| drills.iter().any(|d| measured.passes(d, l)));
        let edges = |l| Some((l, Edges::new([(0, measured.copper_area(l)?)])));
        let bores = measured.bores.iter();
        let boxes = bores.map(|b| Region::contour(&b.contour, measured.options.tolerance).bounds());
        Self {
            measured,
            copper: passed.filter_map(edges).collect(),
            holes: Boxes::new(boxes.enumerate()),
            board: measured.board.as_ref().map(|b| Edges::new([(0, b)])),
            reach: options.reach(),
            stated_reach: options.stated_reach(),
        }
    }

    /// Of one drill. `has_pair` tells whether there is something at any distance, and `unknown` counts what is left out.
    fn near(&self, found: Option<Located>, has_pair: bool, unknown: usize) -> Near {
        let is_beyond = found.is_none() && has_pair;
        let counts = [usize::from(found.is_some()), usize::from(is_beyond)];
        let reach = Some(self.stated_reach);
        let worth = Completeness::of(reach, found.is_some(), counts[0], counts[1]);
        Near {
            found,
            worth: worth.leaving_out(unknown),
        }
    }

    fn located(gap: &Gap, layer: Option<Layer>, owners: Vec<Owner>) -> Located {
        Located {
            value: gap.width * 1e3,
            layer,
            from: point(gap.from),
            to: point(gap.to),
            owners,
        }
    }

    /// From the wall of a drill to copper. In artwork without holes the drill can lie in it.
    fn to_copper(&self, drill: &Bore, opening: &Region) -> Near {
        let center = millimetres(drill.center);
        // A chord may be the tolerance beside its curve on both sides of a distance.
        let hair = self.measured.options.tolerance.max(0.0) * 2.0 / 1e6;
        let copper = self.copper.iter();
        let passed = copper.filter(|(l, _)| self.measured.passes(drill, **l));
        let has_copper = passed.clone().any(|(_, copper)| !copper.is_empty());
        let layers = self.measured.copper_layers().into_iter();
        let layers = layers.filter(|&l| self.measured.passes(drill, l));
        let unknown = layers.count() - passed.clone().count();
        let found = least(passed.filter_map(|(layer, copper)| {
            let mut gap = copper.from_area(opening, self.reach, |_| true);
            if !copper.containing(center).is_empty() {
                gap = Some(touching(center, drill));
            }
            let mut gap = gap?;
            if gap.width <= hair {
                gap.width = 0.0;
            }
            Some(Self::located(&gap, Some(*layer), vec![drill.owner]))
        }));
        self.near(found, has_copper, unknown)
    }

    /// The layers between which a hole is open at its own width. `None` when nothing of a back drilled one is left.
    fn part(&self, bore: &Bore) -> Option<LayerSpan> {
        let drilled = self.measured.back_drilled();
        if let Some(hole) = drilled.hole(bore).filter(|h| h.cut.is_some()) {
            return hole.figures.barrel;
        }
        let own = drilled.drill(bore).and_then(|d| d.part);
        Some(own.map_or(bore.span, |part| part.until))
    }

    /// From the wall of a drill to the finished opening of a hole beside it.
    fn to_holes(&self, drill: &Bore, opening: &Region) -> Near {
        let is_beside = |b: &Bore| {
            let parts = self.part(b).zip(self.part(drill));
            b.place != drill.place && parts.is_some_and(|(a, b)| share_depth(a, b))
        };
        let way = |b: &Bore, radius: f64| {
            let [from, to] = between(drill.axis(), b.axis());
            let distance = (to[0] - from[0]).hypot(to[1] - from[1]);
            let width = distance - drill.radius() - radius;
            Gap {
                width: if width <= TOUCH { 0.0 } else { width },
                from: along(from, to, drill.radius()),
                to: along(to, from, radius),
                tag: 0,
            }
        };
        let mut unknown = 0;
        let mut found = Vec::new();
        let near = self.holes.near(opening.bounds(), self.reach);
        let bores = near.filter_map(|i| self.measured.bores.get(i));
        // One of unknown size counts at the size that the source gives, for whether it is within reach.
        let is_unknown = |b: &Bore| {
            self.measured.finished(b).is_none() && way(b, b.radius()).width <= self.reach
        };
        for bore in bores.filter(|b| is_beside(b)) {
            if is_unknown(bore) {
                unknown += 1;
            } else if let Some(finished) = self.measured.finished(bore) {
                let gap = way(bore, finished.radius());
                if gap.width <= self.reach {
                    let owners = vec![drill.owner, bore.owner];
                    found.push(Self::located(&gap, None, owners));
                }
            }
        }
        let mut others = self.measured.bores.iter();
        let has_pair = !found.is_empty() || others.any(|b| is_beside(b) && !is_unknown(b));
        // The holes of the boxes are in no order of places, and of equal distances one has to win.
        found.sort_by_key(|l| (l.to, l.owners.clone()));
        self.near(least(found), has_pair, unknown)
    }

    fn to_edge(&self, drill: &Bore, opening: &Region) -> Near {
        let Some(board) = &self.board else {
            return self.near(None, false, 1);
        };
        // A hole beside the board has no distance to its edge.
        let is_on_board = !board.containing(millimetres(drill.center)).is_empty();
        let gap = board.from_area(opening, self.reach, |_| true);
        let gap = gap.filter(|_| is_on_board);
        let found = gap.map(|gap| Self::located(&gap, None, vec![drill.owner]));
        self.near(found, is_on_board, 0)
    }
}

/// The gap of a drill in the middle of copper.
fn touching([x, y]: Xy, drill: &Bore) -> Gap {
    let wall = [x + drill.radius(), y];
    Gap {
        width: 0.0,
        from: wall,
        to: wall,
        tag: 0,
    }
}

/// What the source gives of the other hole at the end of a distance.
fn basis_of_nearest(
    bases: &HashMap<Owner, DiameterBasis>,
    found: Option<&Located>,
) -> Option<DiameterBasis> {
    bases.get(found?.owners.last()?).copied()
}

impl BackDrillStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let found = measured.back_drilled();
        let mut holes: Vec<BackDrilledHole> =
            found.holes.iter().map(|h| h.figures.clone()).collect();
        let over: BTreeSet<Owner> = found
            .holes
            .iter()
            .flat_map(|h| &h.drills)
            .copied()
            .collect();
        // One of unknown layers has no place in the depth of the board, and one of unknown size no wall.
        let is_placed = |b: &Bore| {
            let has_part = match found.drill(b) {
                Some(reach) => reach.part.is_some(),
                None => measured.hole_span(b).is_some(),
            };
            has_part && measured.finished(b).is_some()
        };
        let bores = measured.bores.iter();
        let drills: Vec<&Bore> = bores
            .filter(|b| over.contains(&b.owner) && is_placed(b))
            .collect();
        let survey = Survey::new(measured, &drills, options);
        let mut near: BTreeMap<Owner, [Near; 3]> = BTreeMap::new();
        for drill in drills {
            let opening = measured.hole(drill);
            let gaps = [
                survey.to_copper(drill, &opening),
                survey.to_holes(drill, &opening),
                survey.to_edge(drill, &opening),
            ];
            near.insert(drill.owner, gaps);
        }
        let unknown = [const { None::<Located> }; 3].map(|none| survey.near(none, false, 1));
        for drill in over {
            near.entry(drill).or_insert_with(|| unknown.clone());
        }
        let reach = options.stated_reach();
        let bases = measured.bores.iter();
        let bases: HashMap<Owner, DiameterBasis> =
            bases.map(|b| (b.owner, measured.basis(b))).collect();
        for (hole, widened) in holes.iter_mut().zip(&found.holes) {
            let own = widened.drills.iter().filter_map(|d| near.get(d));
            let of = |k: usize| Near::all(own.clone().filter_map(move |n| n.get(k)), reach);
            let [copper, beside, edge] = [0, 1, 2].map(of);
            hole.hole_clearance_basis = basis_of_nearest(&bases, beside.found.as_ref());
            hole.copper_clearance_um = copper.found;
            hole.hole_clearance_um = beside.found;
            hole.edge_clearance_um = edge.found;
            hole.copper_completeness = copper.worth;
            hole.hole_completeness = beside.worth;
            hole.edge_completeness = edge.worth;
        }
        let of = |k: usize| Near::all(near.values().filter_map(move |n| n.get(k)), reach);
        let [copper, beside, edge] = [0, 1, 2].map(of);
        let sum = |of: fn(&BackDrilledHole) -> Option<f64>| told_sum(holes.iter().map(of));
        Self {
            barrel_mm: sum(|h| h.barrel_mm),
            plated_wall_mm2: sum(|h| h.plated_wall_mm2),
            enlarged_wall_mm2: sum(|h| h.enlarged_wall_mm2),
            void_mm3: sum(|h| h.void_mm3),
            copper_clearance_um: copper.found,
            hole_clearance_basis: basis_of_nearest(&bases, beside.found.as_ref()),
            hole_clearance_um: beside.found,
            edge_clearance_um: edge.found,
            copper_completeness: copper.worth,
            hole_completeness: beside.worth,
            edge_completeness: edge.worth,
            unknown: holes.iter().filter(|h| h.void_mm3.is_none()).count(),
            unmatched: found.unmatched.clone(),
            holes,
        }
    }

    /// What is unknown of them.
    pub(super) fn notes(&self) -> Vec<Diagnostic> {
        super::holes::notes([
            (
                self.unknown,
                "back-drill-depth",
                "The size, the layers or the stack-up do not give what a back drill leaves of a hole.",
            ),
            (
                self.unmatched.len(),
                "back-drill-hole",
                "A back drill has no narrower plated hole at its centre. It is in no total.",
            ),
        ])
    }
}
