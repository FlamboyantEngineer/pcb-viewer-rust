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
mod artwork;
pub mod back_drills;
mod boxes;
mod coincident;
pub mod conductors;
pub mod construction;
pub mod copper;
pub mod density;
mod details;
pub mod drilling;
mod edges;
mod fabric;
mod figures;
mod holes;
mod inside;
pub mod legend;
pub mod mask;
pub mod mass;
mod measure;
pub mod networks;
pub mod pads;
pub mod paste;
mod pieces;
mod plating;
pub mod profile;
pub mod protection;
pub mod rings;
mod solids;
pub mod spans;
mod strokes;
mod windows;

pub use artwork::{WidthSpread, WindowCoverage};
pub use details::{DetailOptions, DetailedStatistics};
pub use figures::{
    Completeness, Distribution, Interval, LocalPeak, Located, MinimumState, Provenance, Share,
    intervals, percent,
};
pub use measure::Measurements;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::board::{Board, ViaProtection};
use crate::geometry::{Coord, Point};
use crate::layer::{DEFAULT_BOARD_THICKNESS, Layer, LayerSpan, StackEntry, StackMaterial};
use crate::stackup::{DielectricKind, total_thickness};
use crate::{Diagnostic, Owner};
use area::Region;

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
    /// The pads, vias and holes of the board that they belong to, one for each hole.
    pub holes: Vec<Owner>,
    /// The other pads, vias and holes of the board that describe these same holes. Empty without any.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub others: Vec<Owner>,
}

/// A hole to fill or plug.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PlugHole {
    /// The via or hole of the board.
    pub owner: Owner,
    /// Every pad, via and hole of the board that describes it. Empty only in statistics that were saved without it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub owners: Vec<Owner>,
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
    /// The room in it over its whole depth, cubic millimetres: what the hole can hold before caps and back drills take their
    /// part. What fills it is in [`protection::ProtectionStatistics::fill_mm3`].
    pub volume_mm3: Option<f64>,
    /// How the depth is known, and with it the volume: `Assumed` where a thickness or the span of the hole is the usual
    /// one. `Unavailable` without a depth, and in a file from before this was told.
    #[cfg_attr(feature = "serde", serde(default))]
    pub provenance: Provenance,
}

/// The holes to plug and the room in them.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct HolesToPlug {
    /// The holes, in the order of the board.
    pub holes: Vec<PlugHole>,
    /// The room in all of them together, cubic millimetres, as in [`PlugHole::volume_mm3`], estimates included. `None`
    /// when the depth of one is unknown.
    pub volume_mm3: Option<f64>,
    /// How [`Self::volume_mm3`] is known. `Unavailable` without one, and in a file from before this was told.
    #[cfg_attr(feature = "serde", serde(default))]
    pub provenance: Provenance,
    /// The holes whose depth is stated or inferred, together, cubic millimetres. A part of the whole when others are
    /// estimated or unknown. `None` when there are holes and none has such a depth.
    #[cfg_attr(feature = "serde", serde(default))]
    pub known_volume_mm3: Option<f64>,
    /// The holes whose depth is an estimate, together, cubic millimetres. `None` when there are none.
    #[cfg_attr(feature = "serde", serde(default))]
    pub estimated_volume_mm3: Option<f64>,
    /// Holes without a depth, which are in no sum. A file from before this was told has 0 here, also when the depth of a
    /// hole in [`Self::holes`] is `None`.
    #[cfg_attr(feature = "serde", serde(default))]
    pub unknown_depth: usize,
}

/// Where the thickness of a board comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ThicknessSource {
    /// The sum of the layers of the stack-up.
    Stackup,
    /// The thickness that the source declares, without a complete stack-up to check it.
    Board,
    /// Nothing says it. This is the usual 1.6 mm, or a sum of layers that lacks one or has a usual thickness in it.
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
    /// How it is known. `Unavailable` only in a file from before this was told.
    #[cfg_attr(feature = "serde", serde(default))]
    pub provenance: Provenance,
    /// The thickness that the source declares for the finished board, nanometres. `None` when it declares none, or one
    /// that cannot be told from what a reader puts in its place.
    #[cfg_attr(feature = "serde", serde(default))]
    pub declared: Option<Coord>,
    /// How [`Self::declared`] is known: `Stated` in the records of the reader, or `Inferred` from [`Board::thickness`],
    /// which can also be the sum of the layers. `Unavailable` without one.
    #[cfg_attr(feature = "serde", serde(default))]
    pub declared_provenance: Provenance,
    /// The sum of a stack-up whose source gives every copper, dielectric, adhesive and stiffener, with the solder masks
    /// that have a thickness, nanometres. `None` without such a stack-up.
    #[cfg_attr(feature = "serde", serde(default))]
    pub stackup: Option<Coord>,
    /// The sum of the layers that the source does give when the stack-up is not complete, nanometres. It is less than the
    /// thickness of the board. `None` with a complete stack-up, or without a known layer.
    #[cfg_attr(feature = "serde", serde(default))]
    pub partial: Option<Coord>,
    /// Layers of the stack-up, solder masks included, whose thickness the source does not give. A file from before this
    /// was told has 0 here, also with such layers.
    #[cfg_attr(feature = "serde", serde(default))]
    pub layers_without_thickness: usize,
    /// Places where two copper layers of the stack-up follow each other without a dielectric between them. The source
    /// leaves one out there, so the stack-up is not complete. 0 also in a file from before this was told.
    #[cfg_attr(feature = "serde", serde(default))]
    pub missing_dielectrics: usize,
    /// An estimate where the source gives no complete stack-up, nanometres: the sum with the usual thicknesses that the
    /// reader put, or else the usual thickness of a board that declares none. `None` when there is no need for one, or
    /// when [`Self::value`] is a sum that lacks a layer.
    #[cfg_attr(feature = "serde", serde(default))]
    pub estimate: Option<Coord>,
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
    /// How the thickness in [`Self::entry`] is known, and with it the weight. `Unavailable` where it is 0, and in a file
    /// from before this was told.
    #[cfg_attr(feature = "serde", serde(default))]
    pub thickness_provenance: Provenance,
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
    /// What the areas leave out, what is unknown of the holes to plug, and holes whose records contradict each other.
    pub notes: Vec<Diagnostic>,
}

impl BoardStatistics {
    /// The statistics of a finished board.
    pub fn of(board: &Board) -> Self {
        Self::with(board, &StatisticsOptions::default())
    }

    /// The statistics of a board as `options` say.
    pub fn with(board: &Board, options: &StatisticsOptions) -> Self {
        Measurements::new(board, options).summary()
    }
}

impl Measurements<'_> {
    /// The areas, holes and layers of the board.
    pub fn summary(&self) -> BoardStatistics {
        let board = self.source;
        let copper = self.on_layers(|layer| {
            let face = self.drilled_board(layer).map(Region::area);
            CopperSurface {
                layer,
                name: board.layer_name(layer).into_owned(),
                surface: self
                    .copper_area(layer)
                    .map(|m| Surface::new(m.area(), face)),
            }
        });
        let [top, bottom] =
            measure::on_sides(|s| Some(self.side(s))).map(Option::unwrap_or_default);
        let to_plug = holes::to_plug(self);
        let without_depth = to_plug.as_ref().map_or(0, |p| p.unknown_depth);
        let mut notes = self.notes();
        notes.extend(measure::notes([(
            without_depth,
            "plug-depth",
            "The depth of a hole to plug is unknown, so its volume and that of all of them are too.",
        )]));
        notes.extend(coincident::notes(&self.bores));
        BoardStatistics {
            board_mm2: self.board.as_ref().map(Region::area),
            copper,
            exposed_copper: [top.exposed, bottom.exposed],
            solder_mask: [top.mask, bottom.mask],
            silkscreen: [top.silkscreen, bottom.silkscreen],
            drills: holes::drill_list(&self.bores),
            to_plug,
            thickness: self.finished_thickness(),
            build: build(self),
            notes,
        }
    }

    /// The finished thickness of the board, and what the source and the reader give for it.
    fn finished_thickness(&self) -> FinishedThickness {
        let of_board = self.source.thickness;
        let declared = self.declared_thickness();
        let stack = StackSums::of(self);
        let stackup = stack.is_complete().then_some(stack.known);
        let usual = || match of_board {
            t if stack.is_partial(t) => None,
            t if t > 0 => Some(t),
            _ => Some(DEFAULT_BOARD_THICKNESS),
        };
        let estimate = match stackup {
            Some(_) => None,
            None if stack.is_filled() => Some(stack.filled),
            None if declared.is_some() => None,
            None => usual(),
        };
        let (value, source, provenance) = match (stackup, declared) {
            (Some(sum), _) => (sum, ThicknessSource::Stackup, Provenance::Stated),
            (None, Some((declared, how))) => (declared, ThicknessSource::Board, how),
            (None, None) => (
                estimate.unwrap_or(of_board),
                ThicknessSource::Assumed,
                Provenance::Assumed,
            ),
        };
        FinishedThickness {
            value,
            source,
            provenance,
            declared: declared.map(|d| d.0),
            declared_provenance: declared.map_or(Provenance::Unavailable, |d| d.1),
            stackup,
            partial: Some(stack.known).filter(|&t| t > 0 && stackup.is_none()),
            layers_without_thickness: stack.unknown,
            missing_dielectrics: stack.gaps,
            estimate,
        }
    }
}

/// What the layers of the stack-up add up to that count for the finished thickness: the structural ones and solder masks.
struct StackSums {
    has_copper: bool,
    /// The sum of those that the source gives.
    known: Coord,
    /// The sum with the usual thicknesses that the reader put.
    filled: Coord,
    /// Layers whose thickness the source does not give.
    unknown: usize,
    /// The part of `known` that is not solder mask.
    structural: Coord,
    /// Structural layers for which the reader put the usual thickness.
    assumed: usize,
    /// Structural layers without any thickness.
    missing: usize,
    /// Dielectrics that the stack-up does not list.
    gaps: usize,
}

impl StackSums {
    fn of(measured: &Measurements<'_>) -> Self {
        let stack = &measured.source.stackup;
        let [mut filled, mut known, mut structural] = [const { Vec::new() }; 3];
        let [mut unknown, mut assumed, mut missing] = [0; 3];
        let is_counted =
            |e: &StackEntry| e.material.structural() || e.material == StackMaterial::SolderMask;
        for (i, entry) in stack.iter().enumerate().filter(|(_, e)| is_counted(e)) {
            let put = entry.thickness.max(0);
            let is_structural = entry.material.structural();
            filled.push(put);
            if let Some(thickness) = measured.thickness_of(i) {
                known.push(thickness);
                structural.extend(is_structural.then_some(thickness));
                continue;
            }
            unknown += 1;
            assumed += usize::from(put > 0 && is_structural);
            missing += usize::from(put == 0 && is_structural);
        }
        Self {
            has_copper: solids::has_stack(stack),
            known: total_thickness(known),
            filled: total_thickness(filled),
            unknown,
            structural: total_thickness(structural),
            assumed,
            missing,
            gaps: solids::missing_dielectrics(stack),
        }
    }

    /// Whether every structural layer is there and has a thickness.
    fn is_filled(&self) -> bool {
        self.has_copper && self.missing == 0 && self.gaps == 0
    }

    /// Whether the source gives every structural layer.
    fn is_complete(&self) -> bool {
        self.is_filled() && self.assumed == 0
    }

    /// Whether a board of this nominal thickness can have this complete stack-up, with or without its solder masks: they
    /// differ by at most the 10 % that board houses take as the tolerance of the finished thickness.
    fn is_about(&self, nominal: Coord) -> bool {
        let is_near = |sum: Coord| nominal.abs_diff(sum) <= nominal.unsigned_abs() / 10;
        self.is_complete() && (is_near(self.structural) || is_near(self.known))
    }

    /// Whether a thickness of the board is the sum of a stack-up that lacks that of a layer. Files in mil and in
    /// millimetres round differently.
    fn is_partial(&self, thickness: Coord) -> bool {
        self.missing + self.gaps > 0 && thickness > 0 && thickness.abs_diff(self.filled) <= 1_000
    }
}

fn build(measured: &Measurements<'_>) -> Build {
    let stack = measured.source.stack();
    let assumed = stack.assumed;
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
    let provenance = |i: usize, entry: &StackEntry| match measured.thickness_of(i) {
        Some(_) if !assumed => Provenance::Stated,
        _ if entry.thickness > 0 => Provenance::Assumed,
        _ => Provenance::Unavailable,
    };
    let layers = parts.into_iter().zip(entries).enumerate();
    Build {
        layers: layers
            .map(|(i, (part, entry))| BuildLayer {
                part,
                copper_ounces: entry.copper_ounces(),
                thickness_provenance: provenance(i, &entry),
                entry,
            })
            .collect(),
        assumed,
    }
}
