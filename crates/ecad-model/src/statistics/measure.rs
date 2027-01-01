//! The layers of one board as areas, each worked out once and kept.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use super::area::{Region, Xy, millimetres};
use super::artwork::Pieces;
use super::back_drills::BackDrilled;
use super::boxes::Boxes;
use super::fabric::{Fabric, PieceNets};
use super::holes::{self, BackDrills, Bore};
use super::pads::{LandUse, land_uses};
use super::pieces::{LayerPieces, Split};
use super::plating::Plated;
use super::protection::Openings;
use super::strokes::Conductors;
use super::{Provenance, StackSums, StatisticsOptions, Surface, solids};
use crate::board::{Board, BoardText, FlatRegion, Graphic, NetId, StackRegion, Zone};
use crate::fabrication::{Flash, HoleRecord, LandDefinition, LandFunction, LandRecord};
use crate::geometry::{Coord, Dash, Point};
use crate::layer::{DEFAULT_BOARD_THICKNESS, Layer, Side, StackEntry, StackMaterial};
use crate::plane2d::{length, less, nearest_on};
use crate::{Diagnostic, Owner, jobs, outline, plane};

/// Copper of one object on one layer, as drawn: with its holes, and as far as it leaves the board.
pub(super) struct Feature {
    pub owner: Owner,
    pub net: Option<NetId>,
    pub region: Region,
}

/// A land on one layer.
pub(super) struct Land {
    /// The pad, via or graphic.
    pub owner: Owner,
    pub layer: Layer,
    pub net: Option<NetId>,
    pub position: Point,
    /// Its copper as drawn, without overlaps and with the holes drilled in it not taken out, also where it is drawn as a
    /// ring around one.
    pub region: Region,
    pub function: Option<LandFunction>,
    pub definition: Option<LandDefinition>,
    /// How a graphic was flashed. `None` for a pad or via, which has its own shape.
    pub flash: Option<Flash>,
}

impl Land {
    /// Its centre of area, millimetres.
    pub fn center(&self) -> Xy {
        self.region.centroid().unwrap_or(millimetres(self.position))
    }
}

/// The clear graphics of a layer, filed by place. What is drawn is asked for those after it, so that artwork which turns
/// from dark to clear at every object takes no longer than other artwork.
struct Clears {
    /// In the order of the board, with the number of each there.
    areas: Vec<(usize, Region)>,
    filed: Boxes,
}

impl Clears {
    fn new(areas: impl IntoIterator<Item = (usize, Region)>) -> Self {
        let areas: Vec<(usize, Region)> = areas.into_iter().collect();
        let filed = Boxes::new(areas.iter().map(|(_, a)| a.bounds()).enumerate());
        Self { areas, filed }
    }

    /// The places in `areas` of those that come near a shape of `region` and have the number `from` or a higher one.
    fn over(&self, region: &Region, from: usize) -> Vec<usize> {
        let first = self.areas.partition_point(|(number, _)| *number < from);
        if first == self.areas.len() {
            return Vec::new();
        }
        let mut near = Vec::new();
        for box_ in region.boxes() {
            self.filed
                .visit(box_, 0.0, |i| near.extend((i >= first).then_some(i)));
        }
        near.sort_unstable();
        near.dedup();
        near
    }

    /// Takes the graphics with the number `from` or a higher one away from what was drawn before them.
    fn erase(&self, drawn: &mut Region, from: usize) {
        // What is often drawn and wiped at one place is mostly gone after the first ones.
        let mut count = 8;
        let over = self.over(drawn, from);
        let mut rest = over.as_slice();
        while !rest.is_empty() && !drawn.is_empty() {
            let (now, later) = rest.split_at(count.min(rest.len()));
            let mut shapes = Region::default();
            for (_, area) in now.iter().filter_map(|&i| self.areas.get(i)) {
                shapes.add(area.clone());
            }
            drawn.erase(&shapes);
            (rest, count) = (later, count * 4);
        }
    }
}

/// How many times nearer to its curve a chord of a [`Land`] is than one of other copper.
const LAND_DETAIL: f64 = 20.0;

/// What is measured of a layer, kept after the first time.
#[derive(Default)]
struct Kept {
    copper: OnceLock<Option<Region>>,
    split: OnceLock<Option<Arc<Split>>>,
    features: OnceLock<Vec<Feature>>,
    nets: OnceLock<BTreeMap<Option<NetId>, Region>>,
    lands: OnceLock<Vec<Land>>,
    land_uses: OnceLock<Vec<LandUse>>,
}

/// The surfaces of one side.
#[derive(Default)]
pub(super) struct SideSurfaces {
    pub exposed: Option<Surface>,
    pub mask: Option<Surface>,
    pub silkscreen: Option<Surface>,
}

/// A board being measured. Every kind of statistics takes its areas from here, so none is worked out twice.
pub struct Measurements<'a> {
    pub(super) source: &'a Board,
    pub(super) options: StatisticsOptions,
    pub(super) bores: Vec<Bore>,
    pub(super) back_drills: BackDrills,
    /// The areas with a stack of their own that replaces that of the board.
    pub(super) regions: Vec<(&'a StackRegion, FlatRegion)>,
    /// The board before drilling. `None` without an outline.
    pub(super) board: Option<Region>,
    /// The drilled board of the first of the layers that share it. Through holes make it the same on all of them.
    drilled: BTreeMap<Layer, OnceLock<Option<Region>>>,
    layers: BTreeMap<Layer, Kept>,
    openings: [OnceLock<Option<Region>>; 2],
    filed_openings: [OnceLock<Option<Openings>>; 2],
    masks: [OnceLock<Option<Region>>; 2],
    exposed: [OnceLock<Option<Region>>; 2],
    legends: [OnceLock<Option<Region>>; 2],
    stencils: [OnceLock<Option<Region>>; 2],
    /// The records of the holes. Objects that describe one hole share what they say together.
    records: BTreeMap<Owner, HoleRecord>,
    pieces: OnceLock<BTreeMap<Layer, LayerPieces>>,
    fabric: OnceLock<Fabric>,
    piece_nets: OnceLock<PieceNets>,
    strokes: OnceLock<Conductors>,
    /// The boxes of the holes as round ones, by their number in `bores`.
    filed_bores: OnceLock<Boxes>,
    plated: OnceLock<Plated>,
    back_drilled: OnceLock<BackDrilled>,
}

impl std::fmt::Debug for Measurements<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Measurements")
            .field("options", &self.options)
            .field("holes", &self.bores.len())
            .finish_non_exhaustive()
    }
}

/// Both sides, in the order in which the figures of each are kept.
pub(super) const SIDES: [Side; 2] = [Side::Top, Side::Bottom];

/// What `make` finds on each side. The sides are shared between threads.
pub(super) fn on_sides<T: Send>(make: impl Fn(Side) -> Option<T> + Sync) -> [Option<T>; 2] {
    let mut found = jobs::run(SIDES.len(), |i| make(SIDES[i])).into_iter();
    SIDES.map(|_| found.next().flatten())
}

impl<'a> Measurements<'a> {
    /// Prepares the measuring of a board. Each layer is worked out when it is first asked for.
    pub fn new(source: &'a Board, options: &StatisticsOptions) -> Self {
        let mut board = Region::default();
        for piece in outline::board_polygons(&source.outlines, &source.cutouts) {
            board.add(Region::polygon(&piece, options.tolerance));
        }
        let layers = source.copper_layers();
        let outer = SIDES.map(Layer::outer_copper);
        let drilled = layers.iter().copied().chain(outer);
        let (mut bores, records) = holes::bores(source);
        let regions = solids::regional_stacks(source);
        let regions: Vec<_> = regions.map(|(_, r)| (r, r.flattened())).collect();
        for bore in bores.iter_mut().filter(|b| b.protection.capped) {
            let stacks = regions
                .iter()
                .filter(|(_, a)| a.contains_point(bore.center));
            // An area with a stack of its own can lack the outer layers.
            let is_there = |l: &Layer| {
                bore.span.contains(*l) && stacks.clone().all(|(r, _)| r.contains_layer(*l))
            };
            let passed = || layers.iter().copied().filter(is_there);
            if let Some(ends) = passed().next().zip(passed().next_back()) {
                bore.ends = ends.into();
            }
        }
        let mut out = Self {
            source,
            options: options.clone(),
            back_drills: BackDrills::default(),
            bores,
            regions,
            board: (!board.is_empty()).then(|| board.merged()),
            drilled: drilled.map(|l| (l, OnceLock::new())).collect(),
            layers: layers.into_iter().map(|l| (l, Kept::default())).collect(),
            openings: Default::default(),
            filed_openings: Default::default(),
            masks: Default::default(),
            exposed: Default::default(),
            legends: Default::default(),
            stencils: Default::default(),
            records,
            pieces: OnceLock::new(),
            fabric: OnceLock::new(),
            piece_nets: OnceLock::new(),
            strokes: OnceLock::new(),
            filed_bores: OnceLock::new(),
            plated: OnceLock::new(),
            back_drilled: OnceLock::new(),
        };
        out.back_drills = BackDrills::of(&out);
        out
    }

    /// The board that is measured.
    pub fn source(&self) -> &'a Board {
        self.source
    }

    /// The thickness of a layer of the stack-up of the board, by its place in the list. `None` when the source has none,
    /// also where the reader put the usual one.
    pub(super) fn thickness_of(&self, entry: usize) -> Option<Coord> {
        let is_assumed = self.source.fabrication.assumed_layers.contains(&entry);
        let entry = self.source.stackup.get(entry)?;
        Some(entry.thickness).filter(|&t| t > 0 && !is_assumed)
    }

    /// The thickness that the source declares for the board, and how that is known. Only
    /// [`FabricationData::thickness`](crate::fabrication::FabricationData::thickness) states one. Readers put the usual
    /// one in [`Board::thickness`] where their source has none, or the sum of the layers, so a sum that lacks a layer or
    /// has an assumed one proves nothing, nor does the usual thickness unless a complete stack-up is about as thick.
    pub(super) fn declared_thickness(&self) -> Option<(Coord, Provenance)> {
        let source = self.source;
        if let Some(stated) = source.fabrication.thickness.filter(|&t| t > 0) {
            return Some((stated, Provenance::Stated));
        }
        let stack = StackSums::of(self);
        let is_proof = if source.thickness == DEFAULT_BOARD_THICKNESS {
            stack.is_about(source.thickness)
        } else {
            !stack.is_partial(source.thickness)
        };
        let has_assumed = !source.fabrication.assumed_layers.is_empty();
        (source.thickness > 0 && is_proof && !has_assumed)
            .then_some((source.thickness, Provenance::Inferred))
    }

    /// The copper layers from top to bottom.
    pub(super) fn copper_layers(&self) -> Vec<Layer> {
        self.source.copper_layers()
    }

    /// What `make` finds on each copper layer, from top to bottom. The layers are shared between threads.
    pub(super) fn on_layers<T: Send>(&self, make: impl Fn(Layer) -> T + Sync) -> Vec<T> {
        let layers = self.copper_layers();
        jobs::run(layers.len(), |i| make(layers[i]))
    }

    fn circle(&self, center: Point, diameter: i64) -> Region {
        Region::circle(center, diameter, self.options.tolerance)
    }

    /// The board where `layer` exists: areas with a stack of their own may lack it.
    pub(super) fn board_on(&self, layer: Layer) -> Option<Region> {
        let board = self.board.clone()?;
        Some(board.less(&self.absent(layer)))
    }

    /// Where an area with a stack of its own lacks `layer`.
    fn absent(&self, layer: Layer) -> Region {
        let mut absent = Region::default();
        for region in self.without(layer) {
            absent.add(Region::polygon(&region.polygon, self.options.tolerance));
        }
        absent
    }

    /// The areas with a stack of their own that lack `layer`.
    fn without(&self, layer: Layer) -> impl Iterator<Item = &'a StackRegion> {
        let regions = &self.source.stack_regions;
        let is_listed = layer.is_copper() || regions.iter().any(|r| r.contains_layer(layer));
        regions.iter().filter(move |r| {
            let has_copper = |e: &StackEntry| e.layer.is_some_and(Layer::is_copper);
            is_listed && !r.contains_layer(layer) && r.layers.iter().any(has_copper)
        })
    }

    /// The holes that satisfy `which`, whatever the options say.
    pub(super) fn all_holes(&self, which: impl Fn(&Bore) -> bool) -> Region {
        let mut holes = Region::default();
        for bore in self.bores.iter().filter(|b| which(b)) {
            holes.add(self.hole(bore).clone());
        }
        holes
    }

    /// The opening of one of the holes. It is made once: each takes a boolean of polygons, and all parts ask for it on
    /// every layer.
    pub(super) fn hole<'b>(&self, bore: &'b Bore) -> &'b Region {
        let make = || Region::contour(&bore.contour, self.options.tolerance);
        bore.area.get_or_init(make)
    }

    /// The holes that satisfy `which`, or none when they are not to be taken out.
    pub(super) fn holes(&self, which: impl Fn(&Bore) -> bool) -> Region {
        if self.options.subtract_holes {
            self.all_holes(which)
        } else {
            Region::default()
        }
    }

    /// The board on a copper layer without the holes that open it.
    pub(super) fn drilled_board(&self, layer: Layer) -> Option<&Region> {
        let is_same = |other: Layer| {
            let mut bores = self.bores.iter();
            bores.all(|b| b.opens(other) == b.opens(layer))
                && self
                    .without(other)
                    .map(std::ptr::from_ref)
                    .eq(self.without(layer).map(std::ptr::from_ref))
        };
        let (&first, kept) = self.drilled.iter().find(|(l, _)| is_same(**l))?;
        let measure = || {
            let holes = self.holes(|b| b.opens(first));
            self.board_on(first).map(|b| b.less(&holes).merged())
        };
        kept.get_or_init(measure).as_ref()
    }

    /// What a graphic covers.
    pub(super) fn graphic(&self, g: &Graphic) -> Region {
        Self::graphic_within(g, self.options.tolerance)
    }

    fn graphic_within(g: &Graphic, tolerance: f64) -> Region {
        let mut out = Region::stroke(&g.shape, g.stroke.width, tolerance);
        if g.filled {
            out.add(Region::inside(&g.shape, tolerance));
        }
        out
    }

    /// The graphics of a layer in their order, with their numbers.
    fn graphics_on(&self, layer: Layer) -> impl Iterator<Item = (usize, &'a Graphic)> {
        let graphics = self.source.graphics.iter().enumerate();
        graphics.filter(move |(_, g)| g.layer == layer && g.keepout.is_none())
    }

    fn clears(&self, layer: Layer) -> Clears {
        let clear = self.graphics_on(layer).filter(|(_, g)| g.clear);
        Clears::new(clear.map(|(i, g)| (i, self.graphic(g))))
    }

    /// The graphics of a layer in their order, over `drawn`. A clear one erases what came before it.
    fn graphics(&self, layer: Layer, mut drawn: Region) -> Region {
        let clears = self.clears(layer);
        clears.erase(&mut drawn, 0);
        let graphics: Vec<(usize, &Graphic)> = self.graphics_on(layer).collect();
        for run in graphics.chunk_by(|(_, a), (_, b)| a.clear == b.clear) {
            let Some(&(last, _)) = run.last().filter(|(_, g)| !g.clear) else {
                continue;
            };
            let mut shapes = Region::default();
            for (_, graphic) in run {
                shapes.add(self.graphic(graphic));
            }
            clears.erase(&mut shapes, last + 1);
            drawn.add(shapes);
        }
        drawn
    }

    fn tracks(&self, layer: Layer) -> Region {
        let mut out = Region::default();
        for track in self.source.tracks.iter().filter(|t| t.layer == layer) {
            let tolerance = self.options.tolerance;
            out.add(Region::stroke(&track.shape, track.width, tolerance));
        }
        out
    }

    /// Zone fills, tracks and graphics of a layer.
    pub(super) fn artwork(&self, layer: Layer) -> Region {
        let mut drawn = Region::default();
        let zones = self.source.zones.iter();
        for zone in zones.filter(|z| z.layer == layer && z.keepout.is_none()) {
            for piece in &zone.fill {
                drawn.add(Region::polygon(piece, self.options.tolerance));
            }
        }
        drawn.add(self.tracks(layer));
        self.graphics(layer, drawn)
    }

    /// The notes on what the areas of the board leave out: copper first, then mask and silkscreen of each side.
    pub(super) fn notes(&self) -> Vec<Diagnostic> {
        let sides = SIDES.into_iter();
        let coatings = sides.flat_map(|s| [Layer::SolderMask(s), Layer::Silkscreen(s)]);
        self.copper_layers()
            .into_iter()
            .chain(coatings)
            .flat_map(|layer| self.artwork_notes(layer))
            .collect()
    }

    /// The notes on the objects of a layer that are not measured as they are drawn.
    pub(super) fn artwork_notes(&self, layer: Layer) -> Vec<Diagnostic> {
        let board = self.source;
        let is_written =
            |t: &&BoardText| t.layer == layer && t.text.visible && !t.text.text.trim().is_empty();
        let is_boundless = self.options.inverted.contains(&layer) && self.board.is_none();
        let drawn = || {
            let graphics = board.graphics.iter();
            graphics.filter(|g| g.layer == layer && g.keepout.is_none())
        };
        let hairlines = drawn().filter(|g| g.stroke.width == 0 && !g.filled);
        let styled = drawn().filter(|g| {
            g.stroke.width > 0 && (g.stroke.dash != Dash::Solid || g.stroke.has_endings())
        });
        let found = [
            (
                board.texts.iter().filter(is_written).count(),
                "text",
                "Text is not in the areas. Turn it into graphics first.",
            ),
            (
                self.unfilled_zones(layer),
                "unfilled-zone",
                "A zone without a stored fill has no copper in the areas.",
            ),
            (
                hairlines.count(),
                "no-width",
                "A line without a width has no area.",
            ),
            (
                styled.count(),
                "line-style",
                "A dashed line counts as a continuous one, without the figures at its ends.",
            ),
            (
                usize::from(is_boundless),
                "inverted-layer",
                "A layer that is drawn the other way round covers the rest of the board, which has no outline.",
            ),
        ];
        notes(found)
            .into_iter()
            .map(|note| note.on_layer(board.layer_name(layer)))
            .collect()
    }

    /// How many zones of a layer have no stored fill, so that their copper is unknown. The zones of a negative plane need
    /// none.
    pub(super) fn unfilled_zones(&self, layer: Layer) -> usize {
        if plane::is_negative_plane(self.source, layer) {
            return 0;
        }
        let is_unfilled = |z: &&Zone| z.layer == layer && z.keepout.is_none() && z.fill.is_empty();
        self.source.zones.iter().filter(is_unfilled).count()
    }

    /// The plane of a negative layer before anything is taken from it, and what is.
    fn plane(&self, layer: Layer) -> Option<(plane::NegativePlane, Region)> {
        let plane = plane::negative_plane(self.source, layer)?;
        let mut removed = self.graphics(layer, Region::default());
        removed.add(self.tracks(layer));
        for antipad in &plane.antipads {
            removed.add(Region::contour(antipad, self.options.tolerance));
        }
        Some((plane, removed))
    }

    /// The copper of a layer on the board, without overlaps. `None` for a plane without an edge, and for a layer that
    /// the board does not have.
    pub(super) fn copper_area(&self, layer: Layer) -> Option<&Region> {
        let kept = &self.layers.get(&layer)?.copper;
        kept.get_or_init(|| self.measure_copper(layer)).as_ref()
    }

    /// The same copper in connected pieces, filed by place.
    pub(super) fn split(&self, layer: Layer) -> Option<&Arc<Split>> {
        let kept = &self.layers.get(&layer)?.split;
        let split = || Some(Arc::new(Split::of(self.copper_area(layer)?)));
        kept.get_or_init(split).as_ref()
    }

    fn measure_copper(&self, layer: Layer) -> Option<Region> {
        let tolerance = self.options.tolerance;
        let board = self.board_on(layer);
        let metal = if let Some((plane, removed)) = self.plane(layer) {
            let mut metal = Region::default();
            for &zone in &plane.zones {
                let rings = plane::zone_area(&self.source.zones[zone]);
                metal.add(Region::area_of(rings, tolerance));
            }
            if plane.zones.is_empty() {
                metal = board.clone()?;
            }
            metal.less(&removed)
        } else {
            let mut metal = self.artwork(layer);
            for i in 0..self.source.pads.len() {
                metal.add(self.pad_land(i, layer));
            }
            for via in &self.source.vias {
                if let Some(land) = via.land_on(layer) {
                    metal.add(self.circle(via.position, land));
                }
            }
            metal
        };
        let holes = self.holes(|b| b.opens(layer));
        let metal = match board {
            Some(board) => metal.within(&board),
            None => metal.less(&self.absent(layer)),
        };
        Some(metal.less(&holes).merged())
    }

    fn pad_land(&self, pad: usize, layer: Layer) -> Region {
        self.pad_land_within(pad, layer, self.options.tolerance)
    }

    fn pad_land_within(&self, pad: usize, layer: Layer, tolerance: f64) -> Region {
        let mut land = Region::default();
        if let Some(pad) = self.source.pads.get(pad)
            && let Some(copper) = pad.copper_on(layer)
        {
            for polygon in pad.placed_polygons(&copper, 0) {
                land.add(Region::polygon(&polygon, tolerance));
            }
        }
        land
    }

    /// The copper of each object of a layer. Clear artwork is taken from the objects it erases. A negative plane is one
    /// object for each of its zones; one that is the whole board has none, because no object of the board stands for it.
    pub(super) fn features(&self, layer: Layer) -> &[Feature] {
        self.layers.get(&layer).map_or(&[], |kept| {
            kept.features.get_or_init(|| self.measure_features(layer))
        })
    }

    fn measure_features(&self, layer: Layer) -> Vec<Feature> {
        let tolerance = self.options.tolerance;
        let mut out: Vec<Feature> = Vec::new();
        let push = |out: &mut Vec<Feature>, owner, net, region: Region| {
            if !region.is_empty() {
                out.push(Feature { owner, net, region });
            }
        };
        let source = self.source;
        if let Some((plane, removed)) = self.plane(layer) {
            for &i in &plane.zones {
                let zone = &source.zones[i];
                let area = Region::area_of(plane::zone_area(zone), tolerance).less(&removed);
                push(&mut out, Owner::Zone(i), zone.net, area);
            }
            return out;
        }
        for (i, zone) in source.zones.iter().enumerate() {
            if zone.layer == layer && zone.keepout.is_none() {
                let mut fill = Region::default();
                for piece in &zone.fill {
                    fill.add(Region::polygon(piece, tolerance));
                }
                push(&mut out, Owner::Zone(i), zone.net, fill);
            }
        }
        for (i, track) in source.tracks.iter().enumerate() {
            if track.layer == layer {
                let region = Region::stroke(&track.shape, track.width, tolerance);
                push(&mut out, Owner::Track(i), track.net, region);
            }
        }
        let clears = self.clears(layer);
        for feature in &mut out {
            clears.erase(&mut feature.region, 0);
        }
        out.retain(|f| !f.region.is_empty());
        for (i, graphic) in self.graphics_on(layer).filter(|(_, g)| !g.clear) {
            let mut region = self.graphic(graphic);
            clears.erase(&mut region, i + 1);
            push(&mut out, Owner::Graphic(i), graphic.net, region);
        }
        for (i, pad) in source.pads.iter().enumerate() {
            push(&mut out, Owner::Pad(i), pad.net, self.pad_land(i, layer));
        }
        for (i, via) in source.vias.iter().enumerate() {
            if let Some(land) = via.land_on(layer) {
                let region = self.circle(via.position, land);
                push(&mut out, Owner::Via(i), via.net, region);
            }
        }
        out
    }

    /// The finished copper of each net on a layer, without overlaps: on the board and drilled. Copper of no known net is
    /// under `None`.
    pub(super) fn net_copper(&self, layer: Layer) -> &BTreeMap<Option<NetId>, Region> {
        static NONE: BTreeMap<Option<NetId>, Region> = BTreeMap::new();
        self.layers.get(&layer).map_or(&NONE, |kept| {
            kept.nets.get_or_init(|| self.measure_nets(layer))
        })
    }

    fn measure_nets(&self, layer: Layer) -> BTreeMap<Option<NetId>, Region> {
        let mut nets: BTreeMap<Option<NetId>, Region> = BTreeMap::new();
        for feature in self.features(layer) {
            nets.entry(feature.net)
                .or_default()
                .add(feature.region.clone());
        }
        let board = self.board_on(layer);
        let absent = self.absent(layer);
        let holes = Pieces::of(&self.holes(|b| b.opens(layer)));
        for region in nets.values_mut() {
            let near = holes.gathered(region.bounds());
            let whole = std::mem::take(region);
            let inside = match &board {
                Some(board) => whole.within(board),
                None => whole.less(&absent),
            };
            *region = inside.less(&near).merged();
        }
        nets.retain(|_, region| !region.is_empty());
        nets
    }

    /// The connected pieces of the finished copper of every layer that has a measured one, and what joins them.
    pub(super) fn pieces(&self) -> &BTreeMap<Layer, LayerPieces> {
        self.pieces.get_or_init(|| LayerPieces::all(self))
    }

    /// The copper of all layers as pieces, and which of them holes and plated edges join.
    pub(super) fn fabric(&self) -> &Fabric {
        self.fabric.get_or_init(|| Fabric::new(self))
    }

    /// The known nets of each piece of the [`fabric`](Self::fabric).
    pub(super) fn piece_nets(&self) -> &PieceNets {
        self.piece_nets
            .get_or_init(|| self.fabric().piece_nets(self))
    }

    /// The tracks and strokes that are conductors, and the strokes that are none.
    pub(super) fn drawn_conductors(&self) -> &Conductors {
        self.strokes.get_or_init(|| Conductors::of(self))
    }

    /// The lands of a layer that the board or the records of its reader identify: pads, vias and flashes.
    pub(super) fn lands(&self, layer: Layer) -> &[Land] {
        self.layers.get(&layer).map_or(&[], |kept| {
            kept.lands.get_or_init(|| self.measure_lands(layer))
        })
    }

    /// Whether each of [`lands`](Self::lands) is a pad, the land of a via or neither for sure.
    pub(super) fn land_uses(&self, layer: Layer) -> &[LandUse] {
        self.layers.get(&layer).map_or(&[], |kept| {
            kept.land_uses.get_or_init(|| land_uses(self, layer))
        })
    }

    fn measure_lands(&self, layer: Layer) -> Vec<Land> {
        let source = self.source;
        // Rings and pitches are often a round number of micrometres, the start of an interval. The chords of a layer of
        // copper would take them a hair below it.
        let tolerance = self.options.tolerance / LAND_DETAIL;
        let records = source.fabrication.lands.iter();
        let mut records: BTreeMap<Owner, &LandRecord> = records.map(|r| (r.owner, r)).collect();
        let mut out = Vec::new();
        for (i, pad) in source.pads.iter().enumerate() {
            let owner = Owner::Pad(i);
            let record = records.remove(&owner);
            let region = self.pad_land_within(i, layer, tolerance);
            if !region.is_empty() && self.has_copper_at(layer, pad.position) {
                out.push(land(owner, layer, (pad.net, pad.position), region, record));
            }
        }
        for (i, via) in source.vias.iter().enumerate() {
            let owner = Owner::Via(i);
            let record = records.remove(&owner);
            let is_there = || self.has_copper_at(layer, via.position);
            if let Some(diameter) = via.land_on(layer).filter(|_| is_there()) {
                let region = Region::circle(via.position, diameter, tolerance);
                let mut land = land(owner, layer, (via.net, via.position), region, record);
                land.function = land.function.or(Some(LandFunction::Via));
                out.push(land);
            }
        }
        for (owner, record) in records {
            let Owner::Graphic(first) = owner else {
                continue;
            };
            let Some(graphic) = source.graphics.get(first).filter(|g| g.layer == layer) else {
                continue;
            };
            let mut region = Self::graphic_within(graphic, tolerance);
            for piece in record.more.iter().filter_map(|&i| source.graphics.get(i)) {
                let piece_area = Self::graphic_within(piece, tolerance);
                if piece.clear {
                    region.erase(&piece_area);
                } else {
                    region.add(piece_area);
                }
            }
            let place = record.flash.as_ref().map(|f| f.position);
            let place = place.unwrap_or_else(|| graphic.shape.bbox().center());
            if !self.has_copper_at(layer, place) {
                continue;
            }
            out.push(land(
                owner,
                layer,
                (graphic.net, place),
                region,
                Some(record),
            ));
        }
        for land in out.iter_mut().filter(|l| l.region.has_cavities()) {
            self.fill_drilled(&mut land.region, layer);
        }
        out
    }

    /// Fills the cavities of a land that a hole takes away as a whole. Artwork often draws the land of a hole as a ring
    /// whose inside is smaller than the drill, and what is left of that is the same as of a full land.
    fn fill_drilled(&self, land: &mut Region, layer: Layer) {
        let near = self.holes_near(land.bounds(), |b| b.span.contains(layer));
        let holes: Vec<([Xy; 2], f64)> = near
            .map(|(_, b)| {
                let drilled = self.drilled(b).map_or(0.0, holes::Opening::radius);
                (b.axis(), b.radius().max(drilled))
            })
            .collect();
        // The edge of a cavity and that of the hole can be the same curve.
        let hair = self.options.tolerance.max(1.0) / 1e6;
        // A round hole or a slot has no dents, so a cavity whose corners are in it is in it.
        let is_within = |ring: &[Xy], (axis, radius): &([Xy; 2], f64)| {
            ring.iter()
                .all(|&p| length(less(nearest_on(*axis, p), p)) <= radius + hair)
        };
        let is_drilled = |ring: &[Xy]| holes.iter().any(|hole| is_within(ring, hole));
        *land = land.filled(is_drilled).merged();
    }

    /// Whether the source has a layer, even an empty one.
    pub(super) fn has(&self, layer: Layer) -> bool {
        let board = self.source;
        board.layers.iter().any(|l| l.layer == layer)
            || board.stackup.iter().any(|e| e.layer == Some(layer))
            || board.graphics.iter().any(|g| g.layer == layer)
            || board.zones.iter().any(|z| z.layer == layer)
            || board.tracks.iter().any(|t| t.layer == layer)
            || board.texts.iter().any(|t| t.layer == layer)
    }

    /// Everything drawn on the solder mask layer of a side, with the openings of pads and vias.
    fn mask_artwork(&self, side: Side) -> Region {
        let tolerance = self.options.tolerance;
        let copper = Layer::outer_copper(side);
        let mut drawn = self.artwork(Layer::SolderMask(side));
        for opening in self.source.pads.iter().flat_map(|p| p.mask_polygons(side)) {
            drawn.add(Region::polygon(&opening, tolerance));
        }
        for via in &self.source.vias {
            let is_open = via.span.contains(copper) && !via.protection.covered[side as usize];
            if let Some(opening) = via.mask_opening(side).filter(|_| is_open) {
                drawn.add(self.circle(via.position, opening));
            }
        }
        drawn
    }

    /// What was drawn on a layer, or the rest of the board for a layer drawn the other way round. `None` for that when the
    /// board has no outline.
    pub(super) fn turned(&self, layer: Layer, drawn: Region) -> Option<Region> {
        if self.options.inverted.contains(&layer) {
            self.board_on(layer).map(|board| board.less(&drawn))
        } else {
            Some(drawn)
        }
    }

    /// The openings of a solder mask as drawn, without overlaps: they may leave the board. `None` when the source has no
    /// mask there, and for one that is drawn the other way round on a board without an outline.
    pub(super) fn openings(&self, side: Side) -> Option<&Region> {
        let measure = || {
            let layer = Layer::SolderMask(side);
            let opens_mask = self.source.pads.iter().any(|p| p.mask_open(side))
                || (self.source.vias.iter()).any(|v| v.mask_opening(side).is_some());
            let is_known = self.has(layer) || opens_mask;
            let drawn = is_known.then(|| self.mask_artwork(side))?;
            Some(self.turned(layer, drawn)?.merged())
        };
        self.openings[side as usize].get_or_init(measure).as_ref()
    }

    /// The same openings filed by place, to ask what they leave of a hole or land.
    pub(super) fn filed_openings(&self, side: Side) -> Option<&Openings> {
        let measure = || self.openings(side).map(Openings::new);
        self.filed_openings[side as usize]
            .get_or_init(measure)
            .as_ref()
    }

    /// The areas whose own stack has no solder mask on this side, while that of the board has one.
    pub(super) fn unmasked(&self, side: Side) -> Region {
        let mask = Layer::SolderMask(side);
        let mut out = Region::default();
        if !self.source.stackup.iter().any(|e| e.layer == Some(mask)) {
            return out;
        }
        // A cover without a layer can be on either side.
        let is_cover = |e: &StackEntry| {
            let is_film = matches!(
                e.material,
                StackMaterial::SolderMask | StackMaterial::Coverlay
            );
            e.layer == Some(mask) || (e.layer.is_none() && is_film)
        };
        for (_, region) in solids::regional_stacks(self.source) {
            if !region.layers.iter().any(is_cover) {
                out.add(Region::polygon(&region.polygon, self.options.tolerance));
            }
        }
        out
    }

    /// Where no solder mask is: its openings as drawn, and the areas without a mask in their stack. `None` as
    /// [`openings`](Self::openings).
    pub(super) fn unmasked_face(&self, side: Side) -> Option<Cow<'_, Region>> {
        let openings = self.openings(side)?;
        let unmasked = self.unmasked(side);
        if unmasked.is_empty() {
            return Some(Cow::Borrowed(openings));
        }
        let mut whole = openings.clone();
        whole.add(unmasked);
        Some(Cow::Owned(whole.merged()))
    }

    /// The board that a solder mask can lie on.
    pub(super) fn masked_board(&self, side: Side) -> Option<Region> {
        let board = self.board_on(Layer::outer_copper(side))?;
        Some(board.less(&self.unmasked(side)))
    }

    /// The holes that the solder mask of a side cannot span, whatever its artwork shows.
    pub(super) fn unspanned_holes(&self, side: Side) -> Region {
        let copper = Layer::outer_copper(side);
        let bare = |b: &Bore| b.span.contains(copper) && !b.drill.plated;
        self.holes(|b| bare(b) && b.protection.is_none())
    }

    /// The finished copper that no solder mask covers, without overlaps. `None` when the source has no mask there, and when
    /// the copper is unknown. A side without a copper layer shows none.
    pub(super) fn exposed(&self, side: Side) -> Option<&Region> {
        let measure = || {
            let layer = Layer::outer_copper(side);
            let none = (!self.layers.contains_key(&layer)).then(Region::default);
            let metal = self.copper_area(layer).or(none.as_ref())?;
            self.unmasked_face(side).map(|open| metal.within(&open))
        };
        self.exposed[side as usize].get_or_init(measure).as_ref()
    }

    /// The ink of the silkscreen as drawn, without overlaps: it may leave the board and lie over openings and holes.
    /// `None` when the source has no silkscreen there, and for one that is drawn the other way round on a board without an
    /// outline.
    pub(super) fn legend_ink(&self, side: Side) -> Option<&Region> {
        let measure = || {
            let layer = Layer::Silkscreen(side);
            let drawn = self.has(layer).then(|| self.artwork(layer))?;
            Some(self.turned(layer, drawn)?.merged())
        };
        self.legends[side as usize].get_or_init(measure).as_ref()
    }

    /// The openings of the paste stencil as drawn, without overlaps: what is on the paste layer and the paste of the
    /// pads. `None` when the source has no paste there.
    pub(super) fn stencil(&self, side: Side) -> Option<&Region> {
        let measure = || {
            let layer = Layer::SolderPaste(side);
            let mut pads = self.source.pads.iter();
            if !self.has(layer) && !pads.any(|p| p.has_paste(side)) {
                return None;
            }
            let mut drawn = self.artwork(layer);
            for opening in self.source.pads.iter().flat_map(|p| p.paste_polygons(side)) {
                drawn.add(Region::polygon(&opening, self.options.tolerance));
            }
            Some(drawn.merged())
        };
        self.stencils[side as usize].get_or_init(measure).as_ref()
    }

    /// The solder mask of a side. It runs over a plated hole that its artwork does not open, and over any hole closed
    /// before it. It cannot span an unplated one. `None` when the source has no mask there, or the board no outline.
    pub(super) fn mask_area(&self, side: Side) -> Option<&Region> {
        let measure = || {
            let board = self.masked_board(side)?;
            let holes = self.unspanned_holes(side);
            Some(board.less(self.openings(side)?).less(&holes).merged())
        };
        self.masks[side as usize].get_or_init(measure).as_ref()
    }

    /// The face of a side that artwork can lie on: the drilled board, and the mask over holes.
    pub(super) fn face(&self, side: Side) -> Option<Region> {
        let mut face = self.drilled_board(Layer::outer_copper(side))?.clone();
        face.add(self.mask_area(side).cloned().unwrap_or_default());
        Some(face)
    }

    /// The mask, the exposed copper and the silkscreen of a side.
    pub(super) fn side(&self, side: Side) -> SideSurfaces {
        let copper = Layer::outer_copper(side);
        let face = self.face(side);
        let whole = face.as_ref().map(Region::area);
        let silkscreen = self.legend_ink(side).map(|ink| {
            let ink = match &face {
                Some(face) => ink.within(face),
                None => ink.clone().less(&self.holes(|b| b.opens(copper))),
            };
            Surface::new(ink.area(), whole)
        });
        SideSurfaces {
            exposed: self
                .exposed(side)
                .map(|metal| Surface::new(metal.area(), whole)),
            mask: self.mask_area(side).map(|m| Surface::new(m.area(), whole)),
            silkscreen,
        }
    }

    /// The copper that plating adds outside the copper layers.
    pub(super) fn plated(&self) -> &Plated {
        self.plated.get_or_init(|| Plated::of(self))
    }

    /// What back drills leave of the plated holes under them.
    pub(super) fn back_drilled(&self) -> &BackDrilled {
        self.back_drilled.get_or_init(|| BackDrilled::of(self))
    }

    /// The numbers of the holes that satisfy `which` and come near a box in millimetres.
    fn holes_near<'s>(
        &'s self,
        box_: [f64; 4],
        which: impl Fn(&Bore) -> bool + 's,
    ) -> impl Iterator<Item = (usize, &'s Bore)> {
        let filed = self.filed_bores.get_or_init(|| {
            let boxes = self.bores.iter().map(|b| {
                let ([x, y], r) = (millimetres(b.center), b.radius());
                [x - r, y - r, x + r, y + r]
            });
            Boxes::new(boxes.enumerate())
        });
        let near = filed.near(box_, 1e-6);
        let near = near.filter_map(|i| Some((i, self.bores.get(i)?)));
        near.filter(move |(_, b)| which(b))
    }

    /// The first hole that satisfies `which` around a place.
    pub(super) fn hole_at(&self, place: Point, which: impl Fn(&Bore) -> bool) -> Option<usize> {
        let [x, y] = millimetres(place);
        let is_around = |b: &Bore| b.center.distance(place) <= b.drill.diameter as f64 / 2.0;
        let near = self.holes_near([x, y, x, y], |b| which(b) && is_around(b));
        near.map(|(i, _)| i).min()
    }

    /// The hole of a land among those that satisfy `which`: the one that its centre lies in, else one with its own centre in
    /// the land.
    pub(super) fn hole_of(&self, land: &Land, which: impl Fn(&Bore) -> bool) -> Option<usize> {
        let which = |b: &Bore| b.span.contains(land.layer) && which(b);
        self.hole_at(land.position, which).or_else(|| {
            let is_inside = |b: &Bore| which(b) && land.region.contains(millimetres(b.center));
            let near = self.holes_near(land.region.bounds(), is_inside);
            near.map(|(i, _)| i).min()
        })
    }

    /// Whether more than one hole has its centre in a land.
    pub(super) fn has_several_holes(&self, land: &Land) -> bool {
        let is_inside =
            |b: &Bore| b.span.contains(land.layer) && land.region.contains(millimetres(b.center));
        self.holes_near(land.region.bounds(), is_inside)
            .nth(1)
            .is_some()
    }

    /// What the reader noted of a hole.
    pub(super) fn hole_record(&self, owner: Owner) -> Option<&HoleRecord> {
        self.records.get(&owner)
    }
}

fn land(
    owner: Owner,
    layer: Layer,
    (net, position): (Option<NetId>, Point),
    region: Region,
    record: Option<&LandRecord>,
) -> Land {
    Land {
        owner,
        layer,
        net,
        position,
        region: region.merged(),
        function: record.and_then(|r| r.function),
        definition: record.and_then(|r| r.definition),
        flash: record.and_then(|r| r.flash.clone()),
    }
}

/// A note on something that the statistics leave out or do not know.
pub(super) fn note(code: &str, message: &str) -> Diagnostic {
    Diagnostic::warning(format!("model.statistics.{code}"), message)
}

/// A note on something that was found `count` times.
pub(super) fn counted(count: usize, code: &str, message: &str) -> Diagnostic {
    note(code, message).times(u32::try_from(count).unwrap_or(u32::MAX))
}

/// The notes on what was found to be missing: how many times, the code and the sentence. None for what was not found.
pub(super) fn notes<'a>(
    found: impl IntoIterator<Item = (usize, &'a str, &'a str)>,
) -> Vec<Diagnostic> {
    let found = found.into_iter().filter(|(count, _, _)| *count > 0);
    found
        .map(|(count, code, message)| counted(count, code, message))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Via;
    use crate::geometry::{Contour, Shape, Stroke, mm};
    use crate::layer::LayerSpan;

    /// PV-STAT-1.4: the opening of a hole is made once, whatever asks for it.
    #[test]
    fn the_opening_of_a_hole_is_made_once() {
        let mut board = Board::new(2);
        board.vias.push(Via::new(Point::ZERO, mm(2.0), mm(1.0)));
        let measured = Measurements::new(&board, &StatisticsOptions::default());
        let bore = &measured.bores[0];
        assert!(std::ptr::eq(measured.hole(bore), measured.hole(bore)));
        assert!((measured.hole(bore).area() - std::f64::consts::FRAC_PI_4).abs() < 1e-3);
    }

    /// PV-STAT-1.4: layers that the same holes pass share one drilled board, and a blind hole tells them apart.
    #[test]
    fn layers_with_the_same_holes_share_their_board() {
        let corners = [Point::ZERO, Point::from_mm(10.0, 10.0)];
        let mut board = Board {
            outlines: vec![Contour::rect(corners[0], corners[1])],
            ..Board::new(4)
        };
        let at = |x: f64| Via::new(Point::from_mm(x, 5.0), mm(2.0), mm(1.0));
        board.vias.push(at(3.0));
        let [top, inner, bottom] = [Layer::TOP_COPPER, Layer::Copper(1), Layer::BOTTOM_COPPER];
        let area = |measured: &Measurements<'_>, layer| {
            let face = measured.drilled_board(layer).expect("an outline");
            (std::ptr::from_ref(face), (face.area() * 1e3).round() / 1e3)
        };
        let measured = Measurements::new(&board, &StatisticsOptions::default());
        assert_eq!(area(&measured, top), area(&measured, bottom));
        let mut blind = at(7.0);
        blind.span = LayerSpan {
            from: top,
            to: inner,
        };
        board.vias.push(blind);
        let measured = Measurements::new(&board, &StatisticsOptions::default());
        assert_eq!(area(&measured, top), area(&measured, inner));
        assert_eq!(area(&measured, top).1, 98.429);
        assert_eq!(area(&measured, bottom).1, 99.215);
    }

    /// PV-STAT-1.3: what is drawn is asked for the clear graphics near it and after it alone, and the copper is that of
    /// erasing one after the other.
    #[test]
    fn clear_graphics_erase_what_came_before_near_them() {
        let circle = |x: f64, y: f64, diameter: f64, clear| {
            let shape = Shape::Circle {
                center: Point::from_mm(x, y),
                radius: mm(diameter / 2.0),
            };
            Graphic {
                filled: true,
                clear,
                ..Graphic::new(Layer::TOP_COPPER, shape, Stroke::default())
            }
        };
        let mut board = Board::new(2);
        let mut state = 5_u64;
        let mut next = |most: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % most
        };
        // Discs of both kinds over each other at 30 places, and a row of pairs far from each other.
        for _ in 0..300 {
            let [x, y, size, kind] = [6, 5, 20, 3].map(|n| next(n) as f64);
            board
                .graphics
                .push(circle(x, y, 0.4 + size / 10.0, kind == 0.0));
        }
        let pairs = board.graphics.len();
        for i in 0..50 {
            let x = 20.0 + f64::from(i) * 2.0;
            board.graphics.push(circle(x, 0.0, 1.0, false));
            board.graphics.push(circle(x, 0.0, 0.5, true));
        }
        let measured = Measurements::new(&board, &StatisticsOptions::default());
        let mut drawn = Region::default();
        for graphic in &board.graphics {
            let area = measured.graphic(graphic);
            if graphic.clear {
                drawn = drawn.less(&area);
            } else {
                drawn.add(area);
            }
        }
        let layer = Layer::TOP_COPPER;
        let copper = measured.copper_area(layer).expect("copper");
        assert!((copper.area() - drawn.area()).abs() < 1e-5);
        let mut features = Region::default();
        for feature in measured.features(layer) {
            features.add(feature.region.clone());
        }
        assert!((features.area() - drawn.area()).abs() < 1e-5);

        let clears = measured.clears(layer);
        for i in (pairs..board.graphics.len()).step_by(2) {
            let disc = measured.graphic(&board.graphics[i]);
            assert_eq!(clears.over(&disc, i + 1).len(), 1);
            assert_eq!(clears.over(&disc, i + 2).len(), 0);
        }
    }
}
