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
mod boxes;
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

pub use artwork::{WidthSpread, WindowCoverage};
pub use details::{DetailOptions, DetailedStatistics};
pub use figures::{Distribution, Interval, LocalPeak, Located, Share, intervals, percent};
pub use measure::Measurements;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::board::{Board, ViaProtection};
use crate::geometry::{Coord, Point};
use crate::layer::{DEFAULT_BOARD_THICKNESS, Layer, LayerSpan, Side, StackEntry, StackMaterial};
use crate::stackup::DielectricKind;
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
        Measurements::new(board, options).summary()
    }
}

impl Measurements<'_> {
    /// The areas, holes and layers of the board.
    pub fn summary(&self) -> BoardStatistics {
        let board = self.source;
        let copper = self.copper_layers().into_iter().map(|layer| {
            let face = self.drilled_board(layer).map(Region::area);
            CopperSurface {
                layer,
                name: board.layer_name(layer).into_owned(),
                surface: self
                    .copper_area(layer)
                    .map(|m| Surface::new(m.area(), face)),
            }
        });
        let [top, bottom] = [Side::Top, Side::Bottom].map(|s| self.side(s));
        BoardStatistics {
            board_mm2: self.board.as_ref().map(Region::area),
            copper: copper.collect(),
            exposed_copper: [top.exposed, bottom.exposed],
            solder_mask: [top.mask, bottom.mask],
            silkscreen: [top.silkscreen, bottom.silkscreen],
            drills: holes::drill_list(&self.bores),
            to_plug: holes::to_plug(self),
            thickness: thickness(board),
            build: build(board),
            notes: self.notes(),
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
