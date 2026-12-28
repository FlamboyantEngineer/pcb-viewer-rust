//! What a board house asks about a board: areas of copper, solder mask and silkscreen, the drill list, the holes to
//! plug, the finished thickness and the build layer by layer. Needs the feature `statistics`.
//!
//! ```
//! use ecad_model::board::{Board, Track, Via};
//! use ecad_model::geometry::{Contour, Point, Shape, mm};
//! use ecad_model::statistics::BoardStatistics;
//! use ecad_model::Layer;
//!
//! let mut board = Board::new(2);
//! board.outlines = vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))];
//! let line = Shape::Line { start: Point::from_mm(5.0, 5.0), end: Point::from_mm(15.0, 5.0) };
//! board.tracks.push(Track::new(Layer::TOP_COPPER, mm(1.0), line));
//! board.vias.push(Via::new(Point::from_mm(5.0, 5.0), mm(0.8), mm(0.4)));
//!
//! let statistics = BoardStatistics::of(&board);
//! let top = statistics.copper[0].surface.unwrap();
//! // The track with its round ends, less the hole.
//! assert!((top.covered_mm2 - 10.66).abs() < 0.01);
//! assert!((top.uncovered_mm2.unwrap() - 189.21).abs() < 0.01);
//! assert_eq!((statistics.drills[0].diameter, statistics.drills[0].count), (mm(0.4), 1));
//! // Nothing says whether the via is to be plugged.
//! assert!(statistics.to_plug.is_none());
//! ```
//!
//! The text of a board has no area here, because this crate has no font: turn it into graphics first, with
//! `ecad_draw::lettering::with_drawn_text`. What is left out is in [`BoardStatistics::notes`].

mod area;
mod holes;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::board::{Board, Graphic, ViaProtection};
use crate::geometry::{Coord, Dash, Point};
use crate::layer::{DEFAULT_BOARD_THICKNESS, Layer, LayerSpan, Side, StackEntry, StackMaterial};
use crate::stackup::DielectricKind;
use crate::{Diagnostic, Owner, outline, plane};
use area::Region;
use holes::Bore;

/// How [`BoardStatistics::with`] counts.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct StatisticsOptions {
    /// Whether drilled holes are taken out of every area, as on the finished board. Without it the areas are those of
    /// the artwork. The default is `true`.
    pub subtract_holes: bool,
    /// Solder mask and silkscreen layers whose artwork is drawn the other way round: the mask itself in place of the
    /// openings in it, or the places without ink.
    pub inverted: Vec<Layer>,
    /// How far a chord may be from its curve, nanometres. The default is 1000.
    pub tolerance: f64,
}

impl Default for StatisticsOptions {
    fn default() -> Self {
        Self {
            subtract_holes: true,
            inverted: Vec::new(),
            tolerance: 1_000.0,
        }
    }
}

/// A part of the surface of a layer and the rest of it, square millimetres.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Surface {
    /// The area with the material on it.
    pub covered_mm2: f64,
    /// The inverse: the rest of the board on this layer. `None` for a board without an outline.
    pub uncovered_mm2: Option<f64>,
}

impl Surface {
    fn new(covered_mm2: f64, whole: Option<f64>) -> Self {
        Self {
            covered_mm2,
            // Rounding can take a full layer a hair past the board.
            uncovered_mm2: whole.map(|w| (w - covered_mm2).max(0.0)),
        }
    }
}

/// The sum of the two sides. `None` when one of them is unknown.
pub fn both_sides(sides: [Option<Surface>; 2]) -> Option<Surface> {
    let [top, bottom] = [sides[0]?, sides[1]?];
    let uncovered = top.uncovered_mm2.zip(bottom.uncovered_mm2);
    Some(Surface {
        covered_mm2: top.covered_mm2 + bottom.covered_mm2,
        uncovered_mm2: uncovered.map(|(a, b)| a + b),
    })
}

/// The copper of one layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct CopperSurface {
    /// The layer.
    pub layer: Layer,
    /// Its name in the source.
    pub name: String,
    /// The copper on it. `None` for a negative plane on a board without an outline, which has no edge.
    pub surface: Option<Surface>,
}

/// Holes of one size, plating and pair of layers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DrillCount {
    /// Diameter, or the width of a slot.
    pub diameter: Coord,
    /// Length of a slot from end to end; `None` for round holes. Slots within 2 µm of each other are one row.
    pub slot_length: Option<Coord>,
    /// Whether the walls are plated.
    pub plated: bool,
    /// The copper layers between which they are drilled.
    pub span: LayerSpan,
    /// How many there are.
    pub count: usize,
    /// The pads, vias and holes of the board that they belong to.
    pub holes: Vec<Owner>,
}

/// A hole to fill or plug.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PlugHole {
    /// The via or hole of the board.
    pub owner: Owner,
    /// Its centre.
    pub position: Point,
    /// Diameter, or the width of a slot.
    pub diameter: Coord,
    /// Length of a slot from end to end; `None` for a round hole.
    pub slot_length: Option<Coord>,
    /// The copper layers between which it is drilled.
    pub span: LayerSpan,
    /// How the source says it is closed.
    pub protection: ViaProtection,
    /// From the outer face of its first copper layer to that of its last. `None` for a blind or buried hole on a board
    /// without a stack-up.
    pub depth: Option<Coord>,
    /// The room in it over its whole depth, cubic millimetres.
    pub volume_mm3: Option<f64>,
}

/// The holes to plug and the room in them.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct HolesToPlug {
    /// The holes, in the order of the board.
    pub holes: Vec<PlugHole>,
    /// All of them together, cubic millimetres. `None` when the depth of one is unknown.
    pub volume_mm3: Option<f64>,
}

/// Where the thickness of a board comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ThicknessSource {
    /// The sum of the layers of the stack-up.
    Stackup,
    /// [`Board::thickness`], without a stack-up to check it. A reader puts the usual 1.6 mm there when its source has none.
    Board,
    /// Nothing says it: this is the usual 1.6 mm.
    Assumed,
}

/// The finished thickness of a board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct FinishedThickness {
    /// Over copper and solder mask. Silkscreen, paste, plating and surface finish do not count.
    pub value: Coord,
    /// Where it comes from.
    pub source: ThicknessSource,
}

/// What a layer of the build is to the one who makes the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum BuildPart {
    /// Copper that no core carries: a foil pressed onto prepreg, or copper beside a dielectric of an unknown kind.
    Foil,
    /// Copper on a core, which comes with it as clad laminate.
    CladCopper,
    /// Cured laminate.
    Core,
    /// Sheets that cure in the press.
    Prepreg,
    /// A dielectric that the source calls neither core nor prepreg.
    Dielectric,
    /// Bonding film.
    Adhesive,
    /// Cover film of a flexible circuit.
    Coverlay,
    /// Reinforcement of a flexible circuit.
    Stiffener,
    /// Solder mask.
    SolderMask,
    /// Silkscreen.
    Silkscreen,
    /// Solder paste.
    SolderPaste,
}

/// One layer of the build.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct BuildLayer {
    /// What it is.
    pub part: BuildPart,
    /// Weight of copper, ounces per square foot.
    pub copper_ounces: Option<f64>,
    /// Its thickness, material and figures as the source has them.
    pub entry: StackEntry,
}

/// The build of a board from top to bottom.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Build {
    /// The layers. Those of areas with a stack of their own are in [`Board::stack_regions`].
    pub layers: Vec<BuildLayer>,
    /// The source has no stack-up, and these are the usual layers for the thickness and the number of copper layers.
    pub assumed: bool,
}

/// Areas, holes and layers of a board.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct BoardStatistics {
    /// The area inside the outlines, less the cut-outs, with drilled holes counted as board. `None` without an outline.
    pub board_mm2: Option<f64>,
    /// The copper of each layer, from the top.
    pub copper: Vec<CopperSurface>,
    /// The copper in the openings of the solder mask, on top and at the bottom. `None` where the source has no solder
    /// mask layer.
    pub exposed_copper: [Option<Surface>; 2],
    /// The solder mask on top and at the bottom. `None` where the source has no such layer, or the board no outline.
    pub solder_mask: [Option<Surface>; 2],
    /// The ink of the silkscreen on top and at the bottom. `None` where the source has no such layer.
    pub silkscreen: [Option<Surface>; 2],
    /// The holes by size, plating and layers.
    pub drills: Vec<DrillCount>,
    /// The holes that the source says are filled or plugged. `None` when it says of no hole how it is closed, which is
    /// not the same as a board without holes to plug.
    pub to_plug: Option<HolesToPlug>,
    /// The finished thickness.
    pub thickness: FinishedThickness,
    /// The foils, cores, prepregs and coatings.
    pub build: Build,
    /// What the areas leave out.
    pub notes: Vec<Diagnostic>,
}

impl BoardStatistics {
    /// The statistics of a finished board.
    pub fn of(board: &Board) -> Self {
        Self::with(board, &StatisticsOptions::default())
    }

    /// The statistics of a board as `options` say.
    pub fn with(board: &Board, options: &StatisticsOptions) -> Self {
        let bores = holes::bores(board);
        let mut counter = Counter::new(board, options, &bores);
        let copper = board.copper_layers();
        let mut outer = [Region::default(), Region::default()];
        let surfaces = copper.into_iter().map(|layer| {
            let metal = counter.copper(layer);
            let face = counter.drilled_board(layer).map(|b| b.area());
            let surface = metal.as_ref().map(|m| Surface::new(m.area(), face));
            if let Some(side) = layer.side() {
                outer[side as usize] = metal.unwrap_or_default();
            }
            CopperSurface {
                layer,
                name: board.layer_name(layer).into_owned(),
                surface,
            }
        });
        let copper = surfaces.collect();
        let [top, bottom] = [Side::Top, Side::Bottom].map(|s| counter.side(s, &outer[s as usize]));
        Self {
            board_mm2: counter.board.as_ref().map(Region::area),
            copper,
            exposed_copper: [top.exposed, bottom.exposed],
            solder_mask: [top.mask, bottom.mask],
            silkscreen: [top.silkscreen, bottom.silkscreen],
            drills: holes::drill_list(&bores),
            to_plug: holes::to_plug(board, &bores),
            thickness: thickness(board),
            build: build(board),
            notes: counter.notes,
        }
    }
}

/// The finished thickness of a board and where it comes from.
fn thickness(board: &Board) -> FinishedThickness {
    let is_known = |e: &StackEntry| e.thickness > 0 || !e.material.structural();
    let is_foil = |e: &StackEntry| e.material == StackMaterial::Copper;
    if board.stackup.iter().any(is_foil) && board.stackup.iter().all(is_known) {
        return FinishedThickness {
            value: board.stack().thickness(),
            source: ThicknessSource::Stackup,
        };
    }
    if board.thickness > 0 {
        FinishedThickness {
            value: board.thickness,
            source: ThicknessSource::Board,
        }
    } else {
        FinishedThickness {
            value: DEFAULT_BOARD_THICKNESS,
            source: ThicknessSource::Assumed,
        }
    }
}

fn build(board: &Board) -> Build {
    let stack = board.stack();
    let entries: Vec<StackEntry> = stack.layers.into_iter().map(|l| l.entry).collect();
    let is_core = |at: Option<usize>| {
        at.and_then(|i| entries.get(i))
            .is_some_and(|e| e.kind == Some(DielectricKind::Core))
    };
    let part = |(i, entry): (usize, &StackEntry)| match entry.material {
        StackMaterial::Copper if is_core(i.checked_sub(1)) || is_core(Some(i + 1)) => {
            BuildPart::CladCopper
        }
        StackMaterial::Copper => BuildPart::Foil,
        StackMaterial::Dielectric => match entry.kind {
            Some(DielectricKind::Core) => BuildPart::Core,
            Some(DielectricKind::Prepreg) => BuildPart::Prepreg,
            None => BuildPart::Dielectric,
        },
        StackMaterial::Adhesive => BuildPart::Adhesive,
        StackMaterial::Coverlay => BuildPart::Coverlay,
        StackMaterial::Stiffener => BuildPart::Stiffener,
        StackMaterial::SolderMask => BuildPart::SolderMask,
        StackMaterial::Silkscreen => BuildPart::Silkscreen,
        StackMaterial::SolderPaste => BuildPart::SolderPaste,
    };
    let parts: Vec<BuildPart> = entries.iter().enumerate().map(part).collect();
    let layers = parts.into_iter().zip(entries);
    Build {
        layers: layers
            .map(|(part, entry)| BuildLayer {
                part,
                copper_ounces: entry.copper_ounces(),
                entry,
            })
            .collect(),
        assumed: stack.assumed,
    }
}

/// The surfaces of one side.
struct SideSurfaces {
    exposed: Option<Surface>,
    mask: Option<Surface>,
    silkscreen: Option<Surface>,
}

/// Measures the layers of one board.
struct Counter<'a> {
    source: &'a Board,
    options: &'a StatisticsOptions,
    bores: &'a [Bore],
    /// The board before drilling. `None` without an outline.
    board: Option<Region>,
    notes: Vec<Diagnostic>,
}

impl<'a> Counter<'a> {
    fn new(source: &'a Board, options: &'a StatisticsOptions, bores: &'a [Bore]) -> Self {
        let mut board = Region::default();
        for piece in outline::board_polygons(&source.outlines, &source.cutouts) {
            board.add(Region::polygon(&piece, options.tolerance));
        }
        Self {
            source,
            options,
            bores,
            board: (!board.is_empty()).then_some(board),
            notes: Vec::new(),
        }
    }

    /// Notes `count` objects of `layer` that are not measured as they are drawn.
    fn note(&mut self, layer: Layer, count: usize, code: &str, message: &str) {
        if count > 0 {
            let note = Diagnostic::warning(format!("model.statistics.{code}"), message)
                .on_layer(self.source.layer_name(layer))
                .times(u32::try_from(count).unwrap_or(u32::MAX));
            self.notes.push(note);
        }
    }

    /// The board where `layer` exists: areas with a stack of their own may lack it.
    fn board_on(&self, layer: Layer) -> Option<Region> {
        let regions = &self.source.stack_regions;
        let is_listed = layer.is_copper() || regions.iter().any(|r| r.contains_layer(layer));
        let mut absent = Region::default();
        for region in regions.iter().filter(|r| {
            let has_copper = |e: &StackEntry| e.layer.is_some_and(Layer::is_copper);
            is_listed && !r.contains_layer(layer) && r.layers.iter().any(has_copper)
        }) {
            absent.add(Region::polygon(&region.polygon, self.options.tolerance));
        }
        self.board.clone().map(|b| b.less(&absent))
    }

    /// The holes that satisfy `which`, or none when they are not to be taken out.
    fn holes(&self, which: impl Fn(&Bore) -> bool) -> Region {
        let mut holes = Region::default();
        if self.options.subtract_holes {
            for bore in self.bores.iter().filter(|b| which(b)) {
                holes.add(Region::contour(&bore.contour, self.options.tolerance));
            }
        }
        holes
    }

    fn drilled_board(&self, layer: Layer) -> Option<Region> {
        let holes = self.holes(|b| b.opens(layer));
        self.board_on(layer).map(|b| b.less(&holes))
    }

    fn graphic(&self, g: &Graphic) -> Region {
        let tolerance = self.options.tolerance;
        let mut out = Region::stroke(&g.shape, g.stroke.width, tolerance);
        if g.filled {
            out.add(Region::inside(&g.shape, tolerance));
        }
        out
    }

    /// The graphics of a layer in their order, over `drawn`. A clear one erases what came before it.
    fn graphics(&self, layer: Layer, mut drawn: Region) -> Region {
        let on_layer = |g: &&Graphic| g.layer == layer && g.keepout.is_none();
        let graphics: Vec<&Graphic> = self.source.graphics.iter().filter(on_layer).collect();
        for run in graphics.chunk_by(|a, b| a.clear == b.clear) {
            let mut shapes = Region::default();
            for graphic in run {
                shapes.add(self.graphic(graphic));
            }
            if run.first().is_some_and(|g| g.clear) {
                drawn.erase(&shapes);
            } else {
                drawn.add(shapes);
            }
        }
        drawn
    }

    fn tracks(&self, layer: Layer) -> Region {
        let mut out = Region::default();
        for track in self.source.tracks.iter().filter(|t| t.layer == layer) {
            out.add(Region::stroke(
                &track.shape,
                track.width,
                self.options.tolerance,
            ));
        }
        out
    }

    /// Zone fills, tracks and graphics of a layer.
    fn artwork(&mut self, layer: Layer) -> Region {
        self.note_artwork(layer);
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

    fn note_artwork(&mut self, layer: Layer) {
        let board = self.source;
        let is_written = |t: &&crate::board::BoardText| {
            t.layer == layer && t.text.visible && !t.text.text.trim().is_empty()
        };
        let texts = board.texts.iter().filter(is_written).count();
        self.note(
            layer,
            texts,
            "text",
            "Text is not in the areas. Turn it into graphics first.",
        );
        let is_unfilled =
            |z: &&crate::board::Zone| z.layer == layer && z.keepout.is_none() && z.fill.is_empty();
        if !plane::is_negative_plane(board, layer) {
            let zones = board.zones.iter().filter(is_unfilled).count();
            self.note(
                layer,
                zones,
                "unfilled-zone",
                "A zone without a stored fill has no copper in the areas.",
            );
        }
        let on_layer = |g: &&Graphic| g.layer == layer && g.keepout.is_none();
        let is_hairline = |g: &&Graphic| g.stroke.width == 0 && !g.filled;
        let drawn = || board.graphics.iter().filter(on_layer);
        let hairlines = drawn().filter(is_hairline).count();
        self.note(
            layer,
            hairlines,
            "no-width",
            "A line without a width has no area.",
        );
        let is_styled = |g: &&Graphic| {
            g.stroke.width > 0 && (g.stroke.dash != Dash::Solid || g.stroke.has_endings())
        };
        let styled = drawn().filter(is_styled).count();
        self.note(
            layer,
            styled,
            "line-style",
            "A dashed line counts as a continuous one, without the figures at its ends.",
        );
    }

    /// The copper of a layer on the board. `None` for a plane without an edge.
    fn copper(&mut self, layer: Layer) -> Option<Region> {
        let tolerance = self.options.tolerance;
        let board = self.board_on(layer);
        let metal = if let Some(plane) = plane::negative_plane(self.source, layer) {
            self.note_artwork(layer);
            let mut metal = Region::default();
            for &zone in &plane.zones {
                let rings = plane::zone_area(&self.source.zones[zone]);
                metal.add(Region::area_of(rings, tolerance));
            }
            if plane.zones.is_empty() {
                metal = board.clone()?;
            }
            let mut removed = self.graphics(layer, Region::default());
            removed.add(self.tracks(layer));
            for antipad in &plane.antipads {
                removed.add(Region::contour(antipad, tolerance));
            }
            metal.less(&removed)
        } else {
            let mut metal = self.artwork(layer);
            for pad in &self.source.pads {
                if let Some(copper) = pad.copper_on(layer) {
                    for land in pad.placed_polygons(&copper, 0) {
                        metal.add(Region::polygon(&land, tolerance));
                    }
                }
            }
            for via in &self.source.vias {
                if let Some(land) = via.land_on(layer) {
                    metal.add(Region::circle(via.position, land, tolerance));
                }
            }
            metal
        };
        let metal = board.map_or(metal.clone(), |b| metal.within(&b));
        Some(metal.less(&self.holes(|b| b.opens(layer))))
    }

    /// Whether the source has a layer, even an empty one.
    fn has(&self, layer: Layer) -> bool {
        let board = self.source;
        board.layers.iter().any(|l| l.layer == layer)
            || board.stackup.iter().any(|e| e.layer == Some(layer))
            || board.graphics.iter().any(|g| g.layer == layer)
            || board.zones.iter().any(|z| z.layer == layer)
            || board.tracks.iter().any(|t| t.layer == layer)
            || board.texts.iter().any(|t| t.layer == layer)
    }

    /// Everything drawn on the solder mask layer of a side, with the openings of pads and vias.
    fn mask_artwork(&mut self, side: Side, copper: Layer) -> Region {
        let tolerance = self.options.tolerance;
        let mut drawn = self.artwork(Layer::SolderMask(side));
        for pad in self.source.pads.iter().filter(|p| p.mask_open(side)) {
            let margin = pad.mask_margin.unwrap_or(0);
            for opening in pad.placed_polygons(&pad.mask_geometry(side), margin) {
                drawn.add(Region::polygon(&opening, tolerance));
            }
        }
        for via in &self.source.vias {
            let is_open = via.span.contains(copper) && !via.protection.covered[side as usize];
            if let Some(opening) = via.mask_opening(side).filter(|_| is_open) {
                drawn.add(Region::circle(via.position, opening, tolerance));
            }
        }
        drawn
    }

    /// What was drawn on a layer, or the rest of the board for a layer drawn the other way round.
    fn turned(&self, layer: Layer, drawn: Region) -> Region {
        if self.options.inverted.contains(&layer) {
            self.board_on(layer).unwrap_or_default().less(&drawn)
        } else {
            drawn
        }
    }

    /// The mask, the exposed copper and the silkscreen of a side with `metal` as its copper.
    fn side(&mut self, side: Side, metal: &Region) -> SideSurfaces {
        let copper = match side {
            Side::Top => Layer::TOP_COPPER,
            Side::Bottom => Layer::BOTTOM_COPPER,
        };
        let mask_layer = Layer::SolderMask(side);
        let board = self.board_on(copper);
        let opens_mask = self.source.pads.iter().any(|p| p.mask_open(side))
            || (self.source.vias.iter()).any(|v| v.mask_opening(side).is_some());
        let openings = (self.has(mask_layer) || opens_mask).then(|| {
            let drawn = self.mask_artwork(side, copper);
            self.turned(mask_layer, drawn)
        });
        // Mask runs over a plated hole that its artwork does not open, and over any hole closed before it. It cannot
        // span an unplated one.
        let mask = openings.as_ref().zip(board.as_ref()).map(|(open, board)| {
            let bare = |b: &Bore| b.span.contains(copper) && !b.drill.plated;
            let holes = self.holes(|b| bare(b) && b.protection.is_none());
            board.clone().less(open).less(&holes)
        });
        // The face that is left: the drilled board, and the mask over holes.
        let face = board.map(|board| {
            let mut face = board.less(&self.holes(|b| b.opens(copper)));
            face.add(mask.clone().unwrap_or_default());
            face
        });
        let whole = face.as_ref().map(Region::area);
        let silkscreen = Layer::Silkscreen(side);
        let silkscreen = self.has(silkscreen).then(|| {
            let drawn = self.artwork(silkscreen);
            let ink = self.turned(silkscreen, drawn);
            let ink = match &face {
                Some(face) => ink.within(face),
                None => ink.less(&self.holes(|b| b.opens(copper))),
            };
            Surface::new(ink.area(), whole)
        });
        SideSurfaces {
            exposed: openings.map(|open| Surface::new(metal.within(&open).area(), whole)),
            mask: mask.map(|m| Surface::new(m.area(), whole)),
            silkscreen,
        }
    }
}
