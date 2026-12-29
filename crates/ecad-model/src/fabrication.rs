//! What a source says about lands and holes beside their geometry, for the statistics of a board.
//!
//! Fabrication files draw a pad as artwork: the board has a [`Graphic`](crate::board::Graphic) and no
//! [`Pad`](crate::board::Pad). A [`LandRecord`] says which graphics are one land, and what the file tells of it. A
//! [`HoleRecord`] says how much of a hole the source states and how much its reader worked out.
//!
//! The records name objects by index. A program that removes objects from a board has to remove or renumber them too.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::Owner;
use crate::board::{PadShape, PinRef};
use crate::geometry::{Coord, Point, Size};
use crate::layer::Layer;
use crate::stackup::MaterialProperties;

/// The records of a board, [`Board::fabrication`](crate::Board::fabrication). Empty where the reader has none.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct FabricationData {
    /// Lands, one record for each at most.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub lands: Vec<LandRecord>,
    /// Functions of lands that the reader cannot tell, because its format has no word for them. Such a land has another
    /// function in its record, or none, so the board can have some even where no record says so.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub unstated: Vec<LandFunction>,
    /// Holes, one record for each at most.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub holes: Vec<HoleRecord>,
    /// The names of the files or layers that the holes were read from, for [`HoleRecord::source`].
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub hole_sources: Vec<String>,
    /// The thickness that the source states for the finished board. [`Board::thickness`](crate::Board::thickness) can
    /// also be the sum of the layers, or the usual thickness where nothing states one.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub thickness: Option<Coord>,
    /// The entries of [`Board::stackup`](crate::Board::stackup) whose thickness the source does not give, so that the
    /// reader put the usual one, by index. The detailed statistics take them as unknown, and
    /// [`Board::thickness`](crate::Board::thickness) with them, which can be their sum.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub assumed_layers: Vec<usize>,
    /// Texts that became graphics, such as by `ecad_draw::lettering::with_drawn_text`. The board has no longer a
    /// [`BoardText`](crate::board::BoardText) for them.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub drawn_texts: Vec<DrawnText>,
    /// Figures of the surface finish on top and at the bottom, such as its density, for
    /// [`Board::finish_layers`](crate::Board::finish_layers). Empty where the source has none; the mass
    /// then takes the density of [`SurfaceFinish::known_material`](crate::stackup::SurfaceFinish::known_material).
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "no_figures"))]
    pub finishes: [MaterialProperties; 2],
}

fn no_figures(finishes: &[MaterialProperties; 2]) -> bool {
    finishes.iter().all(MaterialProperties::is_empty)
}

/// What is known of a text that became graphics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DrawnText {
    /// Its layer.
    pub layer: Layer,
    /// Its place.
    pub position: Point,
    /// The height of its characters, as in [`TextStyle::height`](crate::geometry::TextStyle::height).
    pub height: Coord,
}

impl FabricationData {
    /// Whether the source gives none of it.
    pub fn is_empty(&self) -> bool {
        self.lands.is_empty()
            && self.unstated.is_empty()
            && self.holes.is_empty()
            && self.hole_sources.is_empty()
            && self.thickness.is_none()
            && self.assumed_layers.is_empty()
            && self.drawn_texts.is_empty()
            && no_figures(&self.finishes)
    }
}

/// What a land is for, as the source states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum LandFunction {
    /// The land of a component lead in a hole.
    ThroughHole,
    /// The land of a surface mounted lead.
    SurfaceMount,
    /// The land of a ball of a grid array.
    Bga,
    /// An edge connector contact.
    Connector,
    /// A heat sink or thermal land.
    Thermal,
    /// The land of a via.
    Via,
    /// A test point.
    Test,
    /// A plated half hole at the edge of the board.
    Castellated,
    /// A fiducial mark.
    Fiducial,
    /// The land around a mounting or tooling hole.
    Mechanical,
}

/// Whether the copper or the solder mask gives a land its size, as the source states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LandDefinition {
    /// The copper: the mask opening is larger.
    Copper,
    /// The solder mask, which covers the edge of the copper.
    SolderMask,
}

/// A land.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LandRecord {
    /// The pad, via or graphic that is the land.
    pub owner: Owner,
    /// The other graphics of a land that is drawn in several pieces, as indices into
    /// [`Board::graphics`](crate::Board::graphics).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub more: Vec<usize>,
    /// What it is for. `None` when the source does not say.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub function: Option<LandFunction>,
    /// What gives it its size. `None` when the source does not say.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub definition: Option<LandDefinition>,
    /// The pin of a graphic that is a pad. A pad has its own.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub pin: Option<PinRef>,
    /// Where a graphic was flashed. A pad or via has its own place.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub flash: Option<Flash>,
}

impl LandRecord {
    /// A land of which nothing more is known.
    pub fn new(owner: Owner) -> Self {
        Self {
            owner,
            more: Vec::new(),
            function: None,
            definition: None,
            pin: None,
            flash: None,
        }
    }
}

/// The aperture of a land that was flashed.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Flash {
    /// Its origin on the board.
    pub position: Point,
    /// Its shape. `None` for one that the source describes piece by piece.
    pub shape: Option<PadShape>,
    /// Its size before it was turned.
    pub size: Size,
    /// How far it was turned, degrees counter-clockwise.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
    pub rotation: f64,
}

/// How a reader knows something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Evidence {
    /// The source states it.
    Stated,
    /// The reader concluded it from something else, such as a file name.
    Inferred,
    /// Nothing says it. The model holds the usual value.
    #[default]
    Unknown,
}

/// What a hole is for, as the source states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum HoleFunction {
    /// A via.
    Via,
    /// A microvia.
    Microvia,
    /// A component lead.
    Component,
    /// A press-fit contact.
    PressFit,
    /// Mounting, tooling or another mechanical use.
    Mechanical,
    /// A plated half hole at the edge of the board.
    Castellated,
    /// Back drilling.
    BackDrill,
}

/// Whether a diameter is that of the finished hole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DiameterBasis {
    /// The source states the finished diameter.
    Finished,
    /// The source states the diameter of the tool, before plating.
    Drilled,
    /// The source gives a diameter and does not say which.
    #[default]
    Unspecified,
}

/// What is known of a hole.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct HoleRecord {
    /// The pad, via or hole of the board.
    pub owner: Owner,
    /// What it is for. `None` when the source does not say.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub function: Option<HoleFunction>,
    /// How its plating is known.
    #[cfg_attr(feature = "serde", serde(default))]
    pub plating: Evidence,
    /// How the layers that it joins are known.
    #[cfg_attr(feature = "serde", serde(default))]
    pub span: Evidence,
    /// What [`Drill::diameter`](crate::board::Drill::diameter) is.
    #[cfg_attr(feature = "serde", serde(default))]
    pub basis: DiameterBasis,
    /// The finished diameter, or the width of the finished slot, where the source states it beside another one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub finished: Option<Coord>,
    /// Whether solder mask tents the hole, on top and at the bottom, for a hole that is not a
    /// [`Via`](crate::board::Via) with a mask of its own. `None` when the source does not say.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub tented: Option<[bool; 2]>,
    /// The file or layer that it was read from, as an index into [`FabricationData::hole_sources`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub source: Option<usize>,
}

impl HoleRecord {
    /// A hole of which nothing more is known.
    pub fn new(owner: Owner) -> Self {
        Self {
            owner,
            function: None,
            plating: Evidence::Unknown,
            span: Evidence::Unknown,
            basis: DiameterBasis::Unspecified,
            finished: None,
            tented: None,
            source: None,
        }
    }
}
