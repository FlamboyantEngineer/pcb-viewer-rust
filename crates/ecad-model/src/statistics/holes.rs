//! The holes of a board: how many of each kind, and those to plug.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

use super::area::{Region, Xy, millimetres, point};
use super::boxes::bounds_of;
use super::coincident::{HoleConflicts, basis_of};
use super::edges::{Edges, Grid};
use super::figures::LocalPeak;
use super::solids::{Slab, is_row_of, missing_dielectrics, thickness_in};
use super::windows::{has_enough_board, sizes};
use super::{DetailOptions, DrillCount, HolesToPlug, Measurements, PlugHole, Provenance};
use crate::Owner;
use crate::board::{Board, Drill, NetId, StackRegion, ViaProtection};
use crate::fabrication::{DiameterBasis, Evidence, HoleFunction, HoleRecord};
use crate::geometry::{Contour, Coord, PathSegment, Point};
use crate::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use crate::stackup::{ViaKind, total_thickness};

/// One hole of a pad, a via or the board itself.
pub(super) struct Bore {
    /// The pad, else the via, else the hole of the board that describes it.
    pub owner: Owner,
    /// Every object that describes it, with `owner` first.
    pub owners: Vec<Owner>,
    /// What these contradict each other in.
    pub conflicts: HoleConflicts,
    /// Its size as the source gives it. Where the plating is in doubt it counts as plated here.
    pub drill: Drill,
    /// Its centre.
    pub center: Point,
    /// One centre for all holes at its place, whatever their shape. Files round their centres apart.
    pub place: Point,
    /// The layers that it joins, the upper one first.
    pub span: LayerSpan,
    /// The outermost of these layers that the board has at its place, where its caps are.
    pub ends: [Layer; 2],
    pub protection: ViaProtection,
    pub contour: Contour,
    /// Its opening, which [`Measurements::hole`] makes when it is first asked for.
    pub area: OnceLock<Region>,
}

impl Bore {
    fn new(
        owner: Owner,
        drill: Drill,
        (position, rotation): (Point, f64),
        span: LayerSpan,
        protection: ViaProtection,
    ) -> Self {
        // A slot no longer than it is wide is a round hole.
        let slot_length = drill.slot_length.filter(|&l| l > drill.diameter);
        let center = drill.center(position, rotation);
        Self {
            owner,
            owners: vec![owner],
            conflicts: HoleConflicts::default(),
            center,
            place: center,
            contour: drill.contour(position, rotation),
            area: OnceLock::new(),
            drill: Drill {
                slot_length,
                ..drill
            },
            span: ordered(span),
            ends: [ordered(span).from, ordered(span).to],
            protection,
        }
    }

    /// The object that says how the hole is closed: the via, also where a pad has the same hole.
    pub fn via(&self) -> Owner {
        let mut vias = self.owners.iter().filter(|o| matches!(o, Owner::Via(_)));
        vias.next().copied().unwrap_or(self.owner)
    }

    /// The objects that describe it beside its owner.
    pub fn others(&self) -> &[Owner] {
        self.owners.get(1..).unwrap_or_default()
    }

    /// Whether it leaves an opening in the copper of `layer`. A cap closes the ends.
    pub fn opens(&self, layer: Layer) -> bool {
        self.span.contains(layer) && !(self.protection.capped && self.ends.contains(&layer))
    }

    /// The centres of its two round ends, millimetres. A round hole has both in one place.
    pub fn axis(&self) -> [Xy; 2] {
        let mut ends = self.contour.segments.iter().filter_map(|s| match s {
            PathSegment::Arc { center, .. } => Some(millimetres(*center)),
            PathSegment::Line { .. } => None,
        });
        let first = ends.next().unwrap_or(millimetres(self.center));
        [first, ends.next_back().unwrap_or(first)]
    }

    /// Half its diameter, or half the width of a slot, at the size that the source gives. Millimetres.
    pub fn radius(&self) -> f64 {
        self.drill.diameter as f64 / 2e6
    }

    /// Its opening at the size that the source gives.
    pub fn opening(&self) -> Opening {
        Opening {
            width: self.drill.diameter as f64 / 1e6,
            length: self.drill.slot_length.map(|l| l as f64 / 1e6),
        }
    }
}

/// Every hole with a size, each once with all objects that describe it, and what the records say of each object.
pub(super) fn bores(board: &Board) -> (Vec<Bore>, BTreeMap<Owner, HoleRecord>) {
    let open = ViaProtection::default();
    let pads = board.pads.iter().enumerate().filter_map(|(i, p)| {
        let drill = Drill {
            plated: p.has_plated_hole(),
            ..p.drill?
        };
        let at = (p.position, p.rotation);
        Some(Bore::new(
            Owner::Pad(i),
            drill,
            at,
            LayerSpan::THROUGH,
            open,
        ))
    });
    let vias = board.vias.iter().enumerate().map(|(i, v)| {
        let drill = Drill {
            diameter: v.drill,
            plated: true,
            ..Drill::default()
        };
        let at = (v.position, 0.0);
        Bore::new(Owner::Via(i), drill, at, v.span, v.protection)
    });
    let holes = board.holes.iter().enumerate().map(|(i, h)| {
        let span = h.span.unwrap_or(LayerSpan::THROUGH);
        let at = (h.position, 0.0);
        Bore::new(Owner::Hole(i), h.drill, at, span, h.protection)
    });
    let sized = pads.chain(vias).chain(holes);
    let sized = sized.filter(|b| b.drill.diameter > 0);
    let (mut bores, records) = super::coincident::openings(
        sized,
        &board.fabrication.holes,
        board.copper_layers().len() <= 2,
    );
    for bore in &mut bores {
        bore.conflicts.net = nets_of(bore, board).nth(1).is_some();
    }
    (bores, records)
}

/// The different nets that the objects of a hole have.
fn nets_of(bore: &Bore, board: &Board) -> impl Iterator<Item = NetId> + use<> {
    let nets: BTreeSet<NetId> = bore.owners.iter().filter_map(|o| o.net(board)).collect();
    nets.into_iter()
}

/// An unplated hole over a plated one of a smaller diameter.
struct Wider {
    /// The layers that it goes through. `None` when the source does not say.
    span: Option<LayerSpan>,
    /// Whether these are known, and that nothing plates it.
    is_sure: bool,
}

impl Wider {
    fn may_reach(&self, layer: Layer) -> bool {
        self.span.is_none_or(|s| s.contains(layer))
    }
}

/// The unplated holes over a plated one of a smaller diameter. They take its wall and its lands away on their layers.
///
/// Everything that asks what is left of a hole asks here. A drill of unknown layers leaves an unknown part of it, and one of
/// unknown plating may be no drill of this kind.
#[derive(Default)]
pub(super) struct BackDrills {
    /// By the owner of the plated hole.
    wider: HashMap<Owner, Vec<Wider>>,
    /// The owners of the wider holes.
    drills: BTreeSet<Owner>,
    /// Those that leave a part of the plated hole.
    partial: BTreeSet<Owner>,
}

impl BackDrills {
    pub fn of(measured: &Measurements<'_>) -> Self {
        let mut places: HashMap<Point, Vec<&Bore>> = HashMap::new();
        for bore in &measured.bores {
            places.entry(bore.place).or_default().push(bore);
        }
        let mut out = Self::default();
        for bores in places.values().filter(|b| b.len() > 1) {
            for drill in bores {
                let span = measured.hole_span(drill);
                for hole in bores.iter().filter(|b| measured.is_widened(b, drill)) {
                    out.wider.entry(hole.owner).or_default().push(Wider {
                        span,
                        is_sure: span.is_some() && measured.hole_plating(drill) == Some(false),
                    });
                    out.drills.insert(drill.owner);
                    let is_partial =
                        hole.span.from < drill.span.from || hole.span.to > drill.span.to;
                    if is_partial && meet(hole.span, drill.span) {
                        out.partial.insert(drill.owner);
                    }
                }
            }
        }
        out
    }

    fn wider(&self, bore: &Bore) -> impl Iterator<Item = &Wider> {
        self.wider.get(&bore.owner).into_iter().flatten()
    }

    /// Whether one of them took the wall of a plated hole away on a layer. `None` when nobody knows how far one goes, or
    /// whether it is plated.
    pub fn remove(&self, bore: &Bore, layer: Layer) -> Option<bool> {
        let mut near = self.wider(bore).filter(|w| w.may_reach(layer)).peekable();
        if near.peek().is_none() {
            return Some(false);
        }
        near.any(|w| w.is_sure).then_some(true)
    }

    /// Whether one that is no matter of doubt took the wall away on a layer.
    pub fn surely_remove(&self, bore: &Bore, layer: Layer) -> bool {
        self.remove(bore, layer) == Some(true)
    }

    /// Whether the source leaves open how far one of them goes, or whether it is unplated.
    pub fn are_doubtful(&self, bore: &Bore) -> bool {
        self.wider(bore).any(|w| !w.is_sure)
    }

    /// Whether a hole is wider than a plated one at its place.
    pub fn is_wider(&self, bore: &Bore) -> bool {
        self.drills.contains(&bore.owner)
    }

    /// The known layers that each of them took from the wall of a plated hole.
    pub fn over(&self, bore: &Bore) -> impl Iterator<Item = LayerSpan> {
        self.wider(bore).filter_map(|w| w.span)
    }
}

/// Whether two spans have a layer in common.
fn meet(a: LayerSpan, b: LayerSpan) -> bool {
    a.from <= b.to && b.from <= a.to
}

/// Slots of one tool whose lengths differ by no more are the same: drill files round the two ends of a turned slot.
const SLOT_ROUNDING: u64 = 2_000;

/// The holes by plating, layers and size: plated ones first, through holes before others, then by size.
pub(super) fn drill_list(bores: &[Bore]) -> Vec<DrillCount> {
    let order = |b: &Bore| {
        let through = b.span == LayerSpan::THROUGH;
        let ends = (b.span.from, b.span.to);
        let is_slot = b.drill.slot_length.is_some();
        (!b.drill.plated, !through, ends, b.drill.diameter, is_slot)
    };
    let row = |(bore, bores): (&Bore, Vec<&Bore>)| DrillCount {
        diameter: bore.drill.diameter,
        slot_length: bore.drill.slot_length,
        plated: bore.drill.plated,
        span: bore.span,
        count: bores.len(),
        holes: bores.iter().map(|b| b.owner).collect(),
        others: bores.iter().flat_map(|b| b.others()).copied().collect(),
    };
    let rows = rows_by(bores, |b| b, order);
    rows.into_iter().map(row).collect()
}

/// Some holes in rows with one key each, in the order of the keys and then of the length of a slot. Slots whose lengths
/// differ by rounding are in one row. Each row has its middle hole before it, which stands for all of them whatever the
/// order of the board.
pub(super) fn rows_by<T, K: Ord>(
    holes: &[T],
    bore: impl Fn(&T) -> &Bore,
    key: impl Fn(&T) -> K,
) -> Vec<(&T, Vec<&T>)> {
    let keyed = holes
        .iter()
        .map(|h| ((key(h), bore(h).drill.slot_length), h));
    let mut keyed: Vec<((K, Option<Coord>), &T)> = keyed.collect();
    keyed.sort_by(|(a, _), (b, _)| a.cmp(b));
    let rows = keyed.chunk_by(|((a, one), _), ((b, other), _)| {
        let lengths = one.zip(*other);
        a == b && lengths.is_none_or(|(a, b)| a.abs_diff(b) <= SLOT_ROUNDING)
    });
    let rows = rows.filter_map(|row| {
        let middle = row.get(row.len() / 2)?.1;
        Some((middle, row.iter().map(|(_, hole)| *hole).collect()))
    });
    rows.collect()
}

/// The depth from the outer face of the first copper layer of a span to that of the last, over the layers of a stack.
/// `thickness` gives that of a layer by its place in the list, and `None` where it is unknown. A layer can have several
/// rows, such as a foil and its plating, and all of them count.
fn depth_in_stack(
    stack: &[StackEntry],
    span: LayerSpan,
    thickness: impl Fn(usize) -> Option<Coord>,
) -> Option<Coord> {
    let first = |layer| stack.iter().position(|e| is_row_of(e, layer));
    let last = |layer| stack.iter().rposition(|e| is_row_of(e, layer));
    let top = first(span.from)?.min(first(span.to)?);
    let bottom = last(span.from)?.max(last(span.to)?);
    if missing_dielectrics(stack.get(top..=bottom)?) > 0 {
        return None;
    }
    let between = stack.iter().enumerate().take(bottom + 1).skip(top);
    let body = between.filter(|(_, e)| e.material.structural());
    let body: Option<Vec<Coord>> = body.map(|(i, _)| thickness(i)).collect();
    body.map(total_thickness)
}

/// The depth of a hole in an area with a stack of its own. It goes through the copper layers of its span that the area
/// has. One of them is the depth only of a hole in that layer alone: a longer one also passes what is beside it.
fn depth_in_region(region: &StackRegion, span: LayerSpan) -> Option<Coord> {
    let copper = region
        .layers
        .iter()
        .filter(|e| e.material == StackMaterial::Copper);
    let passed = || {
        let layers = copper.clone().filter_map(|e| e.layer);
        layers.filter(|&l| span.contains(l))
    };
    let (from, to) = (passed().min()?, passed().max()?);
    let thickness = |i: usize| thickness_in(region, i);
    let depth = || depth_in_stack(&region.layers, LayerSpan { from, to }, thickness);
    (from != to || span.from == span.to).then(depth).flatten()
}

/// The ends of a span, the upper one first.
pub(super) fn ordered(span: LayerSpan) -> LayerSpan {
    LayerSpan {
        from: span.from.min(span.to),
        to: span.from.max(span.to),
    }
}

/// Pads and vias say these things themselves, so only the record of a hole of the board can put them in doubt.
fn is_assumed(
    owner: Owner,
    record: Option<&HoleRecord>,
    fact: impl Fn(&HoleRecord) -> Evidence,
) -> bool {
    matches!(owner, Owner::Hole(_)) && record.is_some_and(|r| fact(r) == Evidence::Unknown)
}

/// Whether an object describes a plated hole, see [`Measurements::hole_plating`]. Nothing plates a back drill.
pub(super) fn plating_of(owner: Owner, drill: &Drill, record: Option<&HoleRecord>) -> Option<bool> {
    let is_plated = record.filter(|_| drill.plated).is_some_and(|r| {
        let is_narrower = r.finished.is_some_and(|f| f > 0 && f < drill.diameter);
        let needs_it = matches!(
            r.function,
            Some(HoleFunction::Via | HoleFunction::Microvia | HoleFunction::Castellated)
        );
        is_narrower || needs_it
    });
    if is_plated {
        return Some(true);
    }
    if !is_assumed(owner, record, |r| r.plating) {
        return Some(drill.plated);
    }
    let function = record.and_then(|r| r.function);
    (function == Some(HoleFunction::BackDrill)).then_some(false)
}

/// The size of an opening, millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Opening {
    /// The diameter, or the width of a slot.
    pub width: f64,
    /// The length of a slot from end to end.
    pub length: Option<f64>,
}

impl Opening {
    /// A hole at another width, nanometres. Plating takes as much from the length of a slot as from its width.
    fn of(bore: &Bore, width: Coord) -> Option<Self> {
        let length = bore.drill.slot_length;
        let length = length.map(|l| l.saturating_add(width.saturating_sub(bore.drill.diameter)));
        (width > 0).then(|| Self {
            width: width as f64 / 1e6,
            length: length.map(|l| l as f64 / 1e6),
        })
    }

    /// Half the width, millimetres.
    pub fn radius(self) -> f64 {
        self.width / 2.0
    }

    fn straight(self) -> f64 {
        self.length.map_or(0.0, |l| (l - self.width).max(0.0))
    }

    /// Square millimetres.
    pub fn area(self) -> f64 {
        self.width * self.width * std::f64::consts::FRAC_PI_4 + self.straight() * self.width
    }

    /// The way around it, millimetres.
    pub fn perimeter(self) -> f64 {
        self.width * std::f64::consts::PI + 2.0 * self.straight()
    }
}

/// What the source says of a hole, and what follows from it.
impl Measurements<'_> {
    /// What the hole is for. A via object is a via and the plated hole of a pad takes a lead, unless a record says more.
    pub(super) fn hole_function(&self, bore: &Bore) -> Option<HoleFunction> {
        if bore.conflicts.function {
            return None;
        }
        let stated = self.hole_record(bore.owner).and_then(|r| r.function);
        stated.or(match bore.owner {
            Owner::Via(_) => Some(HoleFunction::Via),
            Owner::Pad(_) if bore.drill.plated => Some(HoleFunction::Component),
            _ => None,
        })
    }

    /// The net that the objects of a hole give it. `None` when none has one, and when they contradict each other.
    pub(super) fn hole_net(&self, bore: &Bore) -> Option<NetId> {
        let mut nets = nets_of(bore, self.source);
        nets.next().filter(|_| !bore.conflicts.net)
    }

    /// Whether the hole is a via: by an object, by its function, by saying how it is closed, or because it ends inside the
    /// board. `None` when nothing tells.
    pub(super) fn is_known_via(&self, bore: &Bore) -> Option<bool> {
        if bore.via() != bore.owner {
            return Some(true);
        }
        if let Some(function) = self.hole_function(bore) {
            return Some(matches!(
                function,
                HoleFunction::Via | HoleFunction::Microvia
            ));
        }
        let tented = self.hole_record(bore.owner).and_then(|r| r.tented);
        let is_closed = tented.is_some() || !bore.protection.is_none() || bore.conflicts.protection;
        // An unplated one joins nothing, and a back drill only widens another hole.
        let ends_inside = || {
            self.hole_span(bore)
                .is_some_and(|s| s != LayerSpan::THROUGH)
                && self.hole_plating(bore) != Some(false)
                && !self.is_back_drill(bore)
        };
        (is_closed || ends_inside()).then_some(true)
    }

    /// Whether the hole is known to be a via.
    pub(super) fn is_via(&self, bore: &Bore) -> bool {
        self.is_known_via(bore) == Some(true)
    }

    /// How many holes of a fabrication data set may be vias. An unplated one joins nothing and is none.
    pub(super) fn unidentified_holes(&self) -> usize {
        let holes = self.bores.iter().filter(|b| {
            matches!(b.owner, Owner::Hole(_))
                && self.is_known_via(b).is_none()
                && self.hole_plating(b) != Some(false)
        });
        holes.count()
    }

    /// Whether the source calls the hole a microvia, itself or by a span for microvias. The size alone does not.
    pub(super) fn is_microvia(&self, bore: &Bore) -> bool {
        let is_listed = || {
            let spans = self.source.via_spans.iter();
            self.is_via(bore)
                && spans
                    .filter(|s| s.kind == ViaKind::Micro)
                    .any(|s| ordered(s.span) == ordered(bore.span))
        };
        self.hole_function(bore) == Some(HoleFunction::Microvia) || is_listed()
    }

    /// The layers that the hole joins, the upper one first. `None` when the reader only took the usual ones. A board of
    /// two copper layers has no others.
    pub(super) fn hole_span(&self, bore: &Bore) -> Option<LayerSpan> {
        let is_assumed = is_assumed(bore.owner, self.hole_record(bore.owner), |r| r.span);
        (!is_assumed || self.copper_layers().len() <= 2).then(|| ordered(bore.span))
    }

    /// Whether the wall is plated. Where the reader only took the usual value, a finished diameter below that of the tool
    /// or a use that needs plating or excludes it shows it. `None` when nothing does.
    pub(super) fn hole_plating(&self, bore: &Bore) -> Option<bool> {
        if bore.conflicts.plating {
            return None;
        }
        plating_of(bore.owner, &bore.drill, self.hole_record(bore.owner))
    }

    /// Whether `drill` is an unplated hole over the plated `hole`, wider and on some layers of it. One of the two may be of
    /// unknown plating, whatever the reader took for it.
    pub(super) fn is_widened(&self, hole: &Bore, drill: &Bore) -> bool {
        let is_wall_there = match (self.hole_plating(hole), self.hole_plating(drill)) {
            (Some(true), None) | (Some(true) | None, Some(false)) => true,
            (_, Some(true)) | (Some(false) | None, None) | (Some(false), Some(false)) => false,
        };
        let is_known = self.hole_span(hole).is_some() && self.hole_span(drill).is_some();
        is_wall_there
            && hole.place == drill.place
            && hole.drill.diameter < drill.drill.diameter
            && (!is_known || meet(hole.span, drill.span))
    }

    /// Whether a hole widens a plated one at its place on a part of its layers. The source can call it so, and a wider
    /// unplated hole there is one too.
    pub(super) fn is_back_drill(&self, bore: &Bore) -> bool {
        self.hole_function(bore) == Some(HoleFunction::BackDrill)
            || self.back_drills.partial.contains(&bore.owner)
    }

    /// The finished opening: as stated, or the drilled one less the copper on its wall. The diameter of a hole without a
    /// record is that of the finished hole, as everywhere in the model. `None` when the record of a plated hole does not
    /// say which it is.
    pub(super) fn finished(&self, bore: &Bore) -> Option<Opening> {
        if bore.conflicts.diameter {
            return None;
        }
        let drilled = bore.drill.diameter;
        let record = self.hole_record(bore.owner);
        let stated = record.and_then(|r| r.finished).filter(|&f| f > 0);
        let basis = record.map_or(DiameterBasis::Finished, |r| r.basis);
        let width = match (stated, basis, self.hole_plating(bore)) {
            (Some(width), _, _) => width,
            (None, DiameterBasis::Finished, _) | (None, _, Some(false)) => drilled,
            (None, DiameterBasis::Drilled, Some(true)) => {
                let wall = self.source.plating.hole_wall.filter(|&w| w > 0)?;
                drilled.saturating_sub(wall.saturating_mul(2))
            }
            (None, DiameterBasis::Unspecified, Some(true)) | (None, _, None) => return None,
        };
        Opening::of(bore, width)
    }

    /// What the diameter that the source gives is. A hole without a record has a finished one, as everywhere in the model.
    pub(super) fn basis(&self, bore: &Bore) -> DiameterBasis {
        let record = self.hole_record(bore.owner);
        record.map_or(DiameterBasis::Finished, |r| {
            basis_of(r, bore.drill.diameter)
        })
    }

    /// The hole before plating, which is the outer boundary of its barrel: the size of the tool as stated, or the finished
    /// one with the copper on its wall. That of an unplated hole is its finished size. `None` when it is unknown.
    pub(super) fn drilled(&self, bore: &Bore) -> Option<Opening> {
        if bore.conflicts.diameter {
            return None;
        }
        let finished = || {
            let width = self.finished(bore)?.width;
            Some((width * 1e6).round() as Coord)
        };
        let width = match (self.basis(bore), self.hole_plating(bore)) {
            (DiameterBasis::Drilled, _) => bore.drill.diameter,
            (_, Some(false)) => finished()?,
            (_, Some(true)) => {
                let wall = self.source.plating.hole_wall.filter(|&w| w > 0)?;
                finished()?.saturating_add(wall.saturating_mul(2))
            }
            (_, None) => return None,
        };
        Opening::of(bore, width)
    }

    /// The areas with a stack of their own that a place is in.
    fn stacks_at(&self, place: Point) -> impl Iterator<Item = &StackRegion> {
        let regions = self.regions.iter();
        let around = regions.filter(move |(_, area)| area.contains_point(place));
        around.map(|(region, _)| *region)
    }

    /// The layers of the stack at a place, which is that of the first area with a stack of its own there.
    pub(super) fn slabs_at(&self, place: Point) -> Vec<Slab<'_>> {
        let own = self.stacks_at(place).next();
        let same = |r: &StackRegion| own.is_some_and(|own| std::ptr::eq(own, r));
        self.slabs(self.source.stack_regions.iter().position(same))
    }

    /// Whether the board has a copper layer at a place. An area with a stack of its own may lack it.
    pub(super) fn has_copper_at(&self, layer: Layer, place: Point) -> bool {
        self.stacks_at(place).all(|r| r.contains_layer(layer))
    }

    /// Whether a hole goes through a copper layer that the board has there.
    pub(super) fn passes(&self, bore: &Bore, layer: Layer) -> bool {
        bore.span.contains(layer) && self.has_copper_at(layer, bore.center)
    }

    /// The depth of a hole in the stack at its place. Areas that overlap give none where they do not agree. `main` gives it
    /// where the stack-up of the board holds.
    fn depth_at(
        &self,
        place: Point,
        span: LayerSpan,
        main: impl Fn() -> Option<(Coord, Provenance)>,
    ) -> Option<(Coord, Provenance)> {
        let of = |r| Some((depth_in_region(r, span)?, Provenance::Stated));
        let mut depths = self.stacks_at(place).map(of);
        let Some(first) = depths.next() else {
            return main();
        };
        first.filter(|_| depths.all(|d| d == first))
    }

    /// The depth of a hole at a place between the outer faces of its end layers, millimetres, from the stack-up there or
    /// the thickness of the board. Readers fill in the usual thickness where their source has none, so that value alone
    /// proves nothing.
    pub(super) fn known_depth(&self, place: Point, span: Option<LayerSpan>) -> Option<f64> {
        let (depth, _) = self.sourced_depth(place, span?)?;
        Some(depth as f64 / 1e6)
    }

    /// The depth of [`Self::known_depth`] for a hole that no drill widens, and how it is known with the span of the hole.
    pub(super) fn hole_depth(&self, bore: &Bore) -> Option<(f64, Provenance)> {
        let (depth, how) = self.sourced_depth(bore.center, self.hole_span(bore)?)?;
        Some((depth as f64 / 1e6, how.and(self.span_provenance(bore))))
    }

    /// The depth of [`Self::known_depth`] and how it is known, in nanometres.
    pub(super) fn sourced_depth(
        &self,
        place: Point,
        span: LayerSpan,
    ) -> Option<(Coord, Provenance)> {
        let main = || {
            let depth = depth_in_stack(&self.source.stackup, span, |i| self.thickness_of(i));
            let whole = || {
                let declared = self.declared_thickness();
                declared.filter(|_| span == LayerSpan::THROUGH)
            };
            depth.map(|d| (d, Provenance::Stated)).or_else(whole)
        };
        self.depth_at(place, span, main)
    }

    /// How the layers that a hole joins are known. Pads and vias say them themselves, so only the record of a hole of the
    /// board can put them in doubt, and a board of two copper layers has no others.
    pub(super) fn span_provenance(&self, bore: &Bore) -> Provenance {
        let record = self.hole_record(bore.owner);
        let record = record.filter(|_| self.copper_layers().len() > 2);
        record.map_or(Provenance::Stated, |r| match (r.span, bore.owner) {
            (Evidence::Unknown, Owner::Hole(_)) => Provenance::Assumed,
            (Evidence::Inferred, _) => Provenance::Inferred,
            _ => Provenance::Stated,
        })
    }

    /// How the plating of [`Self::hole_plating`] is known. Pads and vias say it themselves. What a finished size or a use
    /// shows of a hole of the board is inferred.
    pub(super) fn plating_provenance(&self, bore: &Bore) -> Provenance {
        let is_shown = self.hole_plating(bore).is_some()
            || self.hole_function(bore) == Some(HoleFunction::BackDrill);
        if !is_shown {
            return Provenance::Assumed;
        }
        let record = self.hole_record(bore.owner);
        record.map_or(Provenance::Stated, |r| match (r.plating, bore.owner) {
            (Evidence::Unknown, Owner::Hole(_)) | (Evidence::Inferred, _) => Provenance::Inferred,
            _ => Provenance::Stated,
        })
    }

    /// The depth of a hole to plug, and how it is known. Where the source gives none it is that of the build as the model
    /// has it, with the usual thicknesses that a reader put, and for a through hole the finished thickness. A sum that
    /// lacks a layer is no depth.
    fn usual_depth(&self, bore: &Bore) -> Option<(Coord, Provenance)> {
        let stack = &self.source.stackup;
        let put = |i: usize| Some(stack.get(i)?.thickness).filter(|&t| t > 0);
        let main = || {
            let whole = || {
                let thickness = self.finished_thickness();
                let whole = thickness.stackup.or(thickness.estimate);
                whole.filter(|_| bore.span == LayerSpan::THROUGH)
            };
            let depth = depth_in_stack(stack, bore.span, put).or_else(whole)?;
            Some((depth, Provenance::Assumed))
        };
        let sourced = self.sourced_depth(bore.center, bore.span);
        let found = sourced.or_else(|| self.depth_at(bore.center, bore.span, main));
        found.map(|(depth, how)| (depth, how.and(self.span_provenance(bore))))
    }

    /// The `places` that are on the board or at its edge, where castellated holes lie. All of them without an outline.
    pub(super) fn on_board<T: Copy>(&self, places: &[(Xy, T)]) -> Vec<(Xy, T)> {
        let Some(board) = self.board.as_ref().filter(|_| !places.is_empty()) else {
            return places.to_vec();
        };
        let edges = Edges::new([(0, board)]);
        let is_on = |at: Xy| {
            !edges.containing(at).is_empty() || edges.from_place(at, AT_EDGE, |_| true).is_some()
        };
        let on = places.iter().filter(|(at, _)| is_on(*at));
        on.copied().collect()
    }

    /// The largest sum of `places`, which are [on the board](Self::on_board), in a square window, for each window size,
    /// per square centimetre of the board in the window. Windows start at the lower left corner of the board and move by
    /// half their side. One with too little board in it does not count, and a size without any that counts has no peak.
    pub(super) fn local_peaks(&self, places: &[(Xy, f64)], options: &DetailOptions) -> LocalPeaks {
        let bounds = match &self.board {
            Some(board) => board.bounds(),
            None => bounds_of(places.iter().map(|(at, _)| *at)),
        };
        let mut out = LocalPeaks::default();
        if places.is_empty() {
            return out;
        }
        for window in sizes(options) {
            let grid = Grid::over(bounds, window / 2.0, MAX_CELLS);
            let mut sums = vec![0.0; grid.columns * grid.rows];
            for (at, weight) in places {
                let cell = |k: usize| ((at[k] - grid.origin[k]) / grid.cell).max(0.0) as usize;
                let (column, row) = (cell(0).min(grid.columns - 1), cell(1).min(grid.rows - 1));
                sums[row * grid.columns + column] += weight;
            }
            let board = self.board.as_ref().map(|b| grid.areas(b));
            let sum = |cells: &[f64], row: usize, column: usize| {
                let rows = row..(row + 2).min(grid.rows);
                let across = column..(column + 2).min(grid.columns);
                rows.flat_map(|r| across.clone().map(move |c| r * grid.columns + c))
                    .map(|cell| cells[cell])
                    .sum::<f64>()
            };
            let side = grid.cell * 2.0;
            let rows = 0..(grid.rows - 1).max(1);
            let starts = rows.flat_map(|r| (0..(grid.columns - 1).max(1)).map(move |c| (r, c)));
            let shares = starts.filter_map(|(row, column)| {
                let area = match &board {
                    Some(board) => Some(sum(board, row, column))
                        .filter(|&a| has_enough_board(a, side, options.window_board_percent))?,
                    None => side * side,
                };
                Some((row, column, sum(&sums, row, column) / area))
            });
            let Some((row, column, most)) = shares.reduce(|a, b| if b.2 > a.2 { b } else { a })
            else {
                out.without_board += 1;
                continue;
            };
            let from = [(0, column), (1, row)].map(|(k, i)| grid.origin[k] + i as f64 * grid.cell);
            out.found.push(LocalPeak {
                window_mm: side,
                peak_per_cm2: most * 100.0,
                from: point(from),
                to: point(from.map(|v| v + side)),
            });
        }
        out
    }
}

/// The weakest of what is known. `Unavailable` when nothing is.
pub(super) fn weakest(known: impl IntoIterator<Item = Provenance>) -> Provenance {
    let known = known.into_iter().filter(|p| *p != Provenance::Unavailable);
    known.reduce(Provenance::and).unwrap_or_default()
}

/// The peaks of some places in windows.
#[derive(Default)]
pub(super) struct LocalPeaks {
    pub found: Vec<LocalPeak>,
    /// How many sizes have no peak, because the board fills too little of every window.
    pub without_board: usize,
}

impl LocalPeaks {
    /// The note on the sizes without a peak, for [`notes`].
    pub fn note(without_board: usize) -> (usize, &'static str, &'static str) {
        (
            without_board,
            "window-board",
            "The board fills too little of every window of one size, so that size has no values.",
        )
    }
}

/// The centre of a castellated hole is on the edge of the board. Files round it, millimetres.
const AT_EDGE: f64 = 2e-3;

/// Most cells of the grid for local values.
const MAX_CELLS: usize = 4_000_000;

/// The row that is for something, made when it is not there yet.
pub(super) fn row_of<T>(
    rows: &mut Vec<T>,
    is_it: impl Fn(&T) -> bool,
    new: impl FnOnce() -> T,
) -> Option<&mut T> {
    let at = rows.iter().position(is_it).unwrap_or(rows.len());
    if at == rows.len() {
        rows.push(new());
    }
    rows.get_mut(at)
}

/// The sum of what is known of some values: 0 without values, `None` when none of them is known.
pub(super) fn known_sum(values: impl IntoIterator<Item = Option<f64>>) -> Option<f64> {
    let mut values = values.into_iter().peekable();
    if values.peek().is_none() {
        return Some(0.0);
    }
    // In the order of their size, so that rounding does not depend on that of the board.
    let mut values: Vec<f64> = values.flatten().collect();
    values.sort_by(f64::total_cmp);
    values.into_iter().reduce(|a, b| a + b)
}

/// The sum of some values: 0 without values, `None` when one of them is unknown.
pub(super) fn full_sum(values: impl IntoIterator<Item = Option<f64>>) -> Option<f64> {
    // An empty sum of floats is -0.
    let mut values = values.into_iter();
    values.try_fold(0.0, |sum, v| Some(sum + v?))
}

/// The sum of what is known, or `None` when it is 0 and something is unknown: no part of it is then known.
pub(super) fn told_sum(values: impl IntoIterator<Item = Option<f64>>) -> Option<f64> {
    let values: Vec<Option<f64>> = values.into_iter().collect();
    let is_complete = values.iter().all(Option::is_some);
    known_sum(values).filter(|&sum| sum > 0.0 || is_complete)
}

/// The holes that the source says are filled or plugged. `None` when it says of no hole how it is closed.
pub(super) fn to_plug(measured: &Measurements<'_>) -> Option<HolesToPlug> {
    let bores = &measured.bores;
    if bores.iter().all(|b| b.protection.is_none()) {
        return None;
    }
    let is_plugged = |b: &&Bore| b.protection.filled || b.protection.plugged.contains(&true);
    let holes: Vec<PlugHole> = bores
        .iter()
        .filter(is_plugged)
        .map(|b| {
            let found = measured.usual_depth(b);
            let depth = found.map(|f| f.0);
            PlugHole {
                owner: b.via(),
                owners: b.owners.clone(),
                position: b.center,
                diameter: b.drill.diameter,
                slot_length: b.drill.slot_length,
                span: b.span,
                protection: b.protection,
                depth,
                volume_mm3: depth.map(|d| b.opening().area() * d as f64 / 1e6),
                provenance: found.map_or(Provenance::Unavailable, |f| f.1),
            }
        })
        .collect();
    let weakest = holes.iter().map(|h| h.provenance);
    let is_estimate = |h: &&PlugHole| h.provenance == Provenance::Assumed;
    let is_unknown = |h: &&PlugHole| h.depth.is_none();
    let sourced = holes
        .iter()
        .map(|h| h.volume_mm3.filter(|_| !is_estimate(&h)));
    let estimates = holes.iter().filter(is_estimate);
    Some(HolesToPlug {
        volume_mm3: full_sum(holes.iter().map(|h| h.volume_mm3)),
        provenance: weakest.fold(Provenance::Stated, Provenance::and),
        known_volume_mm3: known_sum(sourced),
        estimated_volume_mm3: estimates.filter_map(|h| h.volume_mm3).reduce(|a, b| a + b),
        unknown_depth: holes.iter().filter(is_unknown).count(),
        holes,
    })
}
