//! Material quantities, mass, inertia and heat capacity.

use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Moments, Region};
use super::back_drills::Part;
use super::holes::{Bore, full_sum};
use super::inside::Inside;
use super::measure::{SIDES, counted, note};
use super::plating::{Plated, Section};
use super::protection::{Cover, Openings};
use super::solids::{self, Slab, Solid, is_row_of};
use super::{DetailOptions, Measurements, Provenance, percent};
use crate::board::{HoleFill, PlatedEdge};
use crate::fabrication::HoleFunction;
use crate::geometry::{Coord, Shape};
use crate::layer::{Layer, Side, StackEntry, StackMaterial};
use crate::stackup::{DielectricKind, FinishKind, MaterialProperties, SurfaceFinish, ViaKind};
use crate::{Diagnostic, Owner};

/// The density of copper, grams per cubic centimetre.
pub const COPPER_DENSITY_G_CM3: f64 = 8.96;
/// The specific heat of copper at room temperature, joules per gram kelvin.
pub const COPPER_SPECIFIC_HEAT_J_GK: f64 = 0.385;

/// Square millimetres. A coating of a smaller area is what rounding leaves of none.
const NO_AREA: f64 = 1e-9;

/// What a part of a finished board is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum MassPart {
    /// Copper: of the layers, and plated on walls, ends of holes and edges.
    Copper,
    /// Core, prepreg or another dielectric between its two faces.
    #[default]
    Dielectric,
    /// What fills the space beside the copper of an inner layer.
    GapFill,
    /// Bonding film.
    Adhesive,
    /// Reinforcement of a flexible circuit.
    Stiffener,
    /// Solder mask.
    SolderMask,
    /// Cover film of a flexible circuit.
    Coverlay,
    /// What closes filled holes.
    HoleFill,
    /// The ink of the silkscreen. Of the totals only [`MassStatistics::finished`] has it.
    Silkscreen,
    /// The surface finish on exposed copper. Of the totals only [`MassStatistics::finished`] has it.
    SurfaceFinish,
}

impl MassPart {
    /// Whether it is in the structural subtotal: all but silkscreen and surface finish.
    pub fn is_counted(self) -> bool {
        !matches!(self, Self::Silkscreen | Self::SurfaceFinish)
    }
}

/// Where a density comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DensitySource {
    /// The source states it.
    Stated,
    /// The physical constant of copper.
    Copper,
    /// A figure for a material of this name: for a surface finish that of
    /// [`known_finishes`](crate::stackup::known_finishes), and for the other layers a published one on request, see
    /// [`DetailOptions::typical_materials`](super::DetailOptions::typical_materials).
    Typical,
}

/// One layer of the stack, or what lies beside its copper.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct LayerMass {
    /// The area with a stack of its own, by index in [`Board::stack_regions`](crate::Board::stack_regions). `None` for
    /// the stack of the board.
    pub stack_region: Option<usize>,
    /// Its place in that stack. `None` where the source has no stack-up, and for a surface finish.
    pub entry: Option<usize>,
    /// The logical layer.
    pub layer: Option<Layer>,
    /// Its name in the source.
    pub name: String,
    /// What it is.
    pub part: MassPart,
    /// The material in the words of the source.
    pub substance: String,
    /// Its thickness. `None` when the source has none.
    pub thickness_um: Option<f64>,
    /// Whether that thickness is the usual one for a finish of this kind, on request: see
    /// [`DetailOptions::nominal_finish_thickness`](super::DetailOptions::nominal_finish_thickness).
    pub has_nominal_thickness: bool,
    /// The finished area, without holes.
    pub area_mm2: Option<f64>,
    /// The area times the thickness.
    pub volume_mm3: Option<f64>,
    /// Grams per cubic centimetre.
    pub density_g_cm3: Option<f64>,
    /// Where the density comes from.
    pub density_source: Option<DensitySource>,
    /// Joules per gram kelvin.
    pub specific_heat_j_gk: Option<f64>,
    /// Its mass.
    pub mass_g: Option<f64>,
    /// Its centre: X, Y, and the height over the middle of the board.
    pub center_mm: Option<[f64; 3]>,
}

/// All layers and other parts of one material.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MaterialMass {
    /// What it is.
    pub part: MassPart,
    /// The material in the words of the source, empty when it has none.
    pub substance: String,
    /// The areas of its layers together. Copper in holes and on edges adds none. `None` when that of one layer is unknown,
    /// and for a material that is in no layer.
    pub area_mm2: Option<f64>,
    /// Its volume. `None` when a part of it is unknown.
    pub volume_mm3: Option<f64>,
    /// The part of the volume that is known.
    pub known_volume_mm3: f64,
    /// Its mass. `None` when a part of it is unknown.
    pub mass_g: Option<f64>,
}

/// What copper outside the layers is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum InterconnectKind {
    /// The walls of vias from the top to the bottom.
    ThroughVia,
    /// The walls of vias from one side to an inner layer.
    BlindVia,
    /// The walls of vias between inner layers.
    BuriedVia,
    /// The walls of microvias.
    Microvia,
    /// The walls of plated holes of component pads.
    ComponentHole,
    /// The walls of holes of which the source does not say what they are for. Those that it does not call plated or
    /// unplated are among them.
    #[default]
    OtherHole,
    /// The copper that closes the two ends of capped holes.
    Cap,
    /// Plated edges of the board.
    Edge,
}

/// The copper of one kind of interconnect.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct InterconnectCopper {
    /// The kind.
    pub kind: InterconnectKind,
    /// How many holes, or edges, there are.
    pub count: usize,
    /// The copper, less what is in a copper layer already. `None` when the plating of one or its thickness is unknown.
    pub volume_mm3: Option<f64>,
    /// Its mass.
    pub mass_g: Option<f64>,
}

/// The copper of the board.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct CopperMass {
    /// The copper of all layers.
    pub layers_mm3: Option<f64>,
    /// The copper of all interconnects.
    pub interconnects_mm3: Option<f64>,
    /// Both.
    pub volume_mm3: Option<f64>,
    /// Its mass.
    pub mass_g: Option<f64>,
}

/// The inertia of a body about its centre of mass.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct Inertia {
    /// The moments about axes through the centre along X, Y and Z.
    pub moments_g_mm2: [f64; 3],
    /// The elements xy, xz and yz of the inertia tensor: minus the integrals of the products.
    pub products_g_mm2: [f64; 3],
    /// The principal moments, the smallest first.
    pub principal_g_mm2: [f64; 3],
    /// The direction cosines of the principal axes to X, Y and Z, one row for each moment. Axes of equal moments are
    /// any two at right angles.
    pub axes: [[f64; 3]; 3],
}

/// Mass and how it lies.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MassProperties {
    /// The mass.
    pub mass_g: f64,
    /// The mass over the area inside the outlines. `None` without an outline.
    pub mass_per_area_g_cm2: Option<f64>,
    /// The centre of mass: X, Y, and the height over the middle of the board. `None` when the heights are unknown.
    pub center_mm: Option<[f64; 3]>,
    /// The inertia. `None` when the heights are unknown.
    pub inertia: Option<Inertia>,
}

/// A volume and its share.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct VolumeShare {
    /// The volume.
    pub volume_mm3: f64,
    /// Its share of [`MassStatistics::known_volume_mm3`]. `None` when that is nothing.
    pub percent: Option<f64>,
}

/// The quantities of a coating by itself or of the finished board. What is known is there also when a part is unknown.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MassTotals {
    /// The volume. `None` when that of one part is unknown.
    pub volume_mm3: Option<f64>,
    /// The volume of the parts that have a known one.
    pub known_volume_mm3: f64,
    /// The mass and how it lies. `None` when the volume or the density of one part is unknown.
    pub whole: Option<MassProperties>,
    /// The same of all parts with a known mass. `None` when there is none.
    pub known: Option<MassProperties>,
    /// Whether the known mass includes a typical density or a nominal finish thickness.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
    pub known_is_estimated: bool,
    /// The heat that warms it by one kelvin, joules. `None` when the mass or the specific heat of one part is unknown.
    pub heat_capacity_j_k: Option<f64>,
    /// The same of the parts of which it is known, joules per kelvin.
    pub known_heat_capacity_j_k: f64,
    /// How [`whole`](Self::whole) is known. It is assumed with a typical density, inferred with holes whose plating or
    /// span the reader concluded, and assumed with those where it took the usual one. The constants of copper are no
    /// assumption.
    pub provenance: Provenance,
}

/// A figure that the mass or the heat capacity of a part needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum MassFigure {
    /// The area of a layer, or of some of what is on it.
    Area,
    /// The thickness of a layer.
    Thickness,
    /// The volume of what is in holes or on edges.
    Volume,
    /// The density.
    Density,
    /// The specific heat.
    SpecificHeat,
}

/// A part that is on the board and lacks figures.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MissingFigures {
    /// What it is.
    pub part: MassPart,
    /// The area with a stack of its own, as in [`LayerMass::stack_region`].
    pub stack_region: Option<usize>,
    /// Its place in the stack. `None` for what the stack-up does not list.
    pub stack_entry: Option<usize>,
    /// The logical layer. `None` for what is in holes and on edges, and where the source names none.
    pub layer: Option<Layer>,
    /// Its name in the source.
    pub name: String,
    /// The material in the words of the source.
    pub substance: String,
    /// Its area. `None` when it is unknown or the part is no layer.
    pub area_mm2: Option<f64>,
    /// What is unknown of it.
    pub figures: Vec<MassFigure>,
}

/// Material quantities, mass, inertia and heat capacity.
///
/// The totals beside [`finished`](Self::finished) are the structural subtotal: copper, dielectrics, films, stiffeners,
/// solder mask and coverlay, with what closes holes. Silkscreen and surface finish do not count in it, as they do not in
/// the finished thickness. They are in [`finished`](Self::finished), and by themselves in [`legend`](Self::legend),
/// [`surface_finish`](Self::surface_finish) and [`plated_finish`](Self::plated_finish).
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MassStatistics {
    /// The layers from top to bottom, those of the board first and then those of areas with a stack of their own.
    pub layers: Vec<LayerMass>,
    /// The same by material, with what is in holes and on edges.
    pub materials: Vec<MaterialMass>,
    /// Plated copper by kind.
    pub interconnects: Vec<InterconnectCopper>,
    /// All copper.
    pub copper: CopperMass,
    /// The volume of the structural subtotal. `None` when that of one part is unknown.
    pub volume_mm3: Option<f64>,
    /// The volume of all its parts that have a known one.
    pub known_volume_mm3: f64,
    /// The mass of the structural subtotal and how it lies. `None` when the volume or the density of one part is
    /// unknown.
    pub whole: Option<MassProperties>,
    /// The same of all parts with a known mass. `None` when there is none.
    pub known: Option<MassProperties>,
    /// The share of copper in the mass of [`whole`](Self::whole). `None` when that is unknown.
    pub copper_mass_percent: Option<f64>,
    /// The share of dielectrics, bonding films and what fills the space beside inner copper.
    pub dielectric_mass_percent: Option<f64>,
    /// The heat that warms the structural subtotal by one kelvin, joules. `None` when the mass or the specific heat of
    /// one part is unknown.
    pub heat_capacity_j_k: Option<f64>,
    /// The same of the parts of which it is known.
    pub known_heat_capacity_j_k: f64,
    /// The volume of parts without a known density.
    pub without_density: VolumeShare,
    /// The volume of parts without a known specific heat.
    pub without_specific_heat: VolumeShare,
    /// Whether a density is a published one for a material of that name and not one of the source.
    pub is_estimated: bool,
    /// The ink of the silkscreen. `None` when the board has none.
    pub legend: Option<MassTotals>,
    /// The surface finish on the exposed copper of the two sides. `None` when the source names none. What lies on the
    /// walls of holes and on plated edges is in [`plated_finish`](Self::plated_finish).
    pub surface_finish: Option<MassTotals>,
    /// The surface finish on the plated walls of open holes and on plated edges, cubic millimetres and grams. `None` when
    /// there is none. Its totals are `None` when nothing says whether a hole is open, or how much is on its wall.
    pub plated_finish: Option<MassTotals>,
    /// The finished board: the structural subtotal with silkscreen and surface finish, and with solder mask that the
    /// stack-up does not list.
    pub finished: MassTotals,
    /// The parts that leave [`finished`](Self::finished) incomplete, and what each lacks.
    pub missing: Vec<MissingFigures>,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

impl MassStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let board = measured.source;
        let mut work = Work::new(measured, options);
        if solids::has_stack(&board.stackup) {
            work.sections();
        } else {
            work.missing("stack-up", 1);
            work.bare_layers();
            let board = Section::whole(measured);
            work.unlisted_coatings(&board, &[]);
            work.surface_finish(&[]);
            work.plated_finish(&[]);
        }
        work.unmeasured_ink();
        work.finish()
    }
}

/// The figures of a material.
#[derive(Clone, Copy, Default)]
struct Figures {
    density: Option<(f64, DensitySource)>,
    specific_heat: Option<f64>,
}

impl Figures {
    fn missing(&self) -> impl Iterator<Item = MassFigure> {
        let density = self.density.is_none().then_some(MassFigure::Density);
        let heat = self.specific_heat.is_none();
        density
            .into_iter()
            .chain(heat.then_some(MassFigure::SpecificHeat))
    }
}

const COPPER: Figures = Figures {
    density: Some((COPPER_DENSITY_G_CM3, DensitySource::Copper)),
    specific_heat: Some(COPPER_SPECIFIC_HEAT_J_GK),
};

/// What the source states of a material.
fn properties_of(properties: &MaterialProperties) -> Figures {
    let is_usable = |v: &f64| v.is_finite() && *v > 0.0;
    let density = properties.density_g_cm3.filter(is_usable);
    let mut names = properties.other.iter();
    let heat = names.find_map(|(name, value)| specific_heat(name, value));
    Figures {
        density: density.map(|v| (v, DensitySource::Stated)),
        specific_heat: heat.filter(is_usable),
    }
}

/// The figures of the finish on a side: those of the source, and the density of its kind where that states none.
fn finish_figures(finish: &SurfaceFinish, stated: &MaterialProperties) -> Figures {
    let stated = properties_of(stated);
    let known = || finish.known_material()?.properties.density_g_cm3;
    Figures {
        density: (stated.density).or_else(|| known().map(|v| (v, DensitySource::Typical))),
        ..stated
    }
}

fn figures(entry: &StackEntry, options: &DetailOptions) -> Figures {
    let stated = properties_of(&entry.properties);
    let typical = || {
        let known = entry.known_material().filter(|_| options.typical_materials);
        known.and_then(|m| m.properties.density_g_cm3)
    };
    let own = Figures {
        density: (stated.density).or_else(|| typical().map(|v| (v, DensitySource::Typical))),
        ..stated
    };
    if entry.material != StackMaterial::Copper {
        return own;
    }
    Figures {
        density: own
            .density
            .filter(|(_, from)| *from == DensitySource::Stated)
            .or(COPPER.density),
        specific_heat: own.specific_heat.or(COPPER.specific_heat),
    }
}

/// Reads a specific heat that a source gives by its own name, such as `SpecificHeat` with `950 J/kg·K`. A number without
/// a unit says nothing.
fn specific_heat(name: &str, value: &str) -> Option<f64> {
    let plain = |s: &str| -> String {
        let letters = s.chars().filter(|c| c.is_alphabetic());
        letters.flat_map(char::to_lowercase).collect()
    };
    let name = plain(name);
    if !name.contains("specificheat") {
        return None;
    }
    let value = value.trim();
    let is_number = |c: char| c.is_ascii_digit() || c == '.';
    let end = value.find(|c| !is_number(c)).unwrap_or(value.len());
    let (number, unit) = value.split_at(end);
    // A digit before the unit is a part of the number, after a separator that can mean thousands or a decimal point.
    let mut between = unit.chars().take_while(|c| !c.is_alphabetic());
    if between.any(|c| c.is_ascii_digit()) {
        return None;
    }
    let factor = match plain(unit).as_str() {
        "jgk" | "jgc" | "kjkgk" | "kjkgc" => 1.0,
        "jkgk" | "jkgc" => 1e-3,
        _ => return None,
    };
    number.parse::<f64>().ok().map(|v| v * factor)
}

/// A part of the board, for the totals.
struct Piece {
    part: MassPart,
    substance: String,
    /// Whether it is a layer. What is in holes and on edges has no area that counts.
    has_area: bool,
    area: Option<f64>,
    /// `None` when its volume is unknown.
    solid: Option<Solid>,
    /// Whether the heights of the solid are known.
    is_placed: bool,
    /// Whether the usual thickness of a finish stands in for its own.
    has_nominal_thickness: bool,
    figures: Figures,
}

/// What the parts of a total have together.
#[derive(Default)]
struct Sums {
    volume: f64,
    /// The volume without a density, and that without a specific heat.
    open: f64,
    cold: f64,
    /// Volumes times densities, so that its volume is the mass in grams.
    mass: Solid,
    heat: f64,
    /// Whether all volumes are known.
    is_complete: bool,
    is_placed: bool,
    is_estimated: bool,
}

impl Sums {
    fn is_open(&self) -> bool {
        self.open > self.volume * 1e-12
    }

    fn is_cold(&self) -> bool {
        self.cold > self.volume * 1e-12
    }

    fn is_dense(&self) -> bool {
        self.is_complete && !self.is_open() && self.mass.volume > 0.0
    }

    fn is_warm(&self) -> bool {
        self.is_dense() && !self.is_cold()
    }
}

/// Filled holes of one part and depth of the board that are closed in one way.
struct Filling {
    part: Part,
    /// What is in the first of them. The depths and caps of the others are the same.
    inside: Inside,
    inner: Region,
}

/// Holes of one part and depth of the board whose walls have the finish of one side.
struct Film {
    side: Side,
    part: Part,
    depth: Option<f64>,
    /// How the depth is known.
    provenance: Provenance,
    /// Their finished openings, and what the finish leaves of these.
    openings: [Region; 2],
}

/// The surface finish on a wall.
#[derive(Clone, Copy)]
enum WallFinish {
    None,
    /// That of this side.
    Of(Side),
    Unknown,
}

/// Copper of one kind outside the layers.
#[derive(Default)]
struct Interconnect {
    count: usize,
    /// How many have copper of an unknown volume.
    unknown: usize,
    solid: Solid,
}

struct Work<'a, 'b> {
    measured: &'b Measurements<'a>,
    options: &'b DetailOptions,
    /// What plating adds. All moments are about its origin.
    plated: &'b Plated,
    fillings: Vec<Filling>,
    /// Filled holes whose fill has an unknown volume.
    unknown_fills: usize,
    interconnects: BTreeMap<InterconnectKind, Interconnect>,
    /// What holes and plated edges cut from the laminate, by the part of the board that they go through.
    cuts: Vec<(Part, Region)>,
    pieces: Vec<Piece>,
    missing: BTreeMap<&'static str, u32>,
    /// What is on the board and in no row.
    gaps: Vec<MissingFigures>,
    /// How the depths are known that stand in for unknown heights.
    depths: Provenance,
    out: MassStatistics,
}

impl<'a, 'b> Work<'a, 'b> {
    fn new(measured: &'b Measurements<'a>, options: &'b DetailOptions) -> Self {
        Self {
            measured,
            options,
            plated: measured.plated(),
            fillings: Vec::new(),
            unknown_fills: 0,
            interconnects: BTreeMap::new(),
            cuts: Vec::new(),
            pieces: Vec::new(),
            missing: BTreeMap::new(),
            gaps: Vec::new(),
            depths: Provenance::Stated,
            out: MassStatistics::default(),
        }
    }

    fn missing(&mut self, what: &'static str, count: usize) {
        if count > 0 {
            *self.missing.entry(what).or_default() += u32::try_from(count).unwrap_or(u32::MAX);
        }
    }

    fn center(&self, solid: &Solid) -> Option<[f64; 3]> {
        let [x, y, z] = solid.center()?;
        let origin = self.plated.origin;
        Some([x + origin[0], y + origin[1], z])
    }

    /// The areas of the copper layers of a board without a stack-up.
    fn bare_layers(&mut self) {
        for layer in self.measured.copper_layers() {
            let area = self.measured.copper_area(layer);
            self.out.layers.push(LayerMass {
                layer: Some(layer),
                name: self.measured.source.layer_name(layer).into_owned(),
                part: MassPart::Copper,
                area_mm2: area.map(|a| a.moments(self.plated.origin).area),
                ..LayerMass::default()
            });
        }
    }

    fn sections(&mut self) {
        self.holes();
        self.edges();
        let sections = &self.plated.sections;
        let slabs: Vec<Vec<Slab<'_>>> = sections
            .iter()
            .map(|s| self.measured.slabs(s.region))
            .collect();
        let listed: Vec<Layer> = slabs
            .iter()
            .flatten()
            .filter_map(|s| s.entry.layer)
            .collect();
        let copper = self.measured.copper_layers().into_iter();
        for layer in copper.filter(|l| !listed.contains(l)) {
            self.missing("copper-layer", 1);
            let area = self.measured.copper_area(layer);
            self.gaps.push(MissingFigures {
                part: MassPart::Copper,
                layer: Some(layer),
                name: self.measured.source.layer_name(layer).into_owned(),
                area_mm2: area.map(Region::area),
                figures: vec![MassFigure::Thickness],
                ..MissingFigures::default()
            });
        }
        let is_uniform = sections.len() == 1;
        for (number, (section, slabs)) in sections.iter().zip(&slabs).enumerate() {
            self.missing_dielectric(section, slabs);
            self.section((number, section), slabs, is_uniform);
            self.unlisted_coatings(section, slabs);
        }
        if self.unknown_fills > 0 {
            self.pieces.push(self.fill(None, true));
            self.missing("fill", self.unknown_fills);
        }
        self.surface_finish(&slabs);
        self.plated_finish(&slabs);
        if self.measured.board.is_none() {
            self.missing("outline", 1);
        }
    }

    /// Copper layers that lie on each other in the stack-up: the source leaves out what is between them.
    fn missing_dielectric(&mut self, section: &Section, slabs: &[Slab<'_>]) {
        let count = solids::missing_dielectrics(slabs.iter().map(|s| s.entry));
        if count > 0 {
            self.missing("missing-dielectric", count);
            self.gaps.push(MissingFigures {
                part: MassPart::Dielectric,
                stack_region: section.region,
                figures: vec![
                    MassFigure::Thickness,
                    MassFigure::Density,
                    MassFigure::SpecificHeat,
                ],
                ..MissingFigures::default()
            });
        }
    }

    /// Files the holes by what is plated, cut and closed.
    fn holes(&mut self) {
        let measured = self.measured;
        for (bore, copper) in measured.bores.iter().zip(&self.plated.holes) {
            let wall = measured.wall(bore);
            let drill = measured.back_drilled().drill(bore).and_then(|d| d.part);
            let part = drill.unwrap_or(bore.span.into());
            self.cut(part, wall.outer);
            if measured.hole_plating(bore) != Some(false) {
                self.interconnect(kind(measured, bore), copper.wall);
            }
            let protection = bore.protection;
            let inside = measured.inside(bore);
            // A back drill can take the caps away.
            if protection.capped && inside.caps != Some([false; 2]) {
                self.interconnect(InterconnectKind::Cap, copper.cap);
            }
            if !protection.filled {
                self.missing("plug", usize::from(protection.plugged.contains(&true)));
                continue;
            }
            // Nothing is left of a barrel that back drills took away whole.
            if inside.depth == Some(0.0) {
                continue;
            }
            let known = inside.fill().and(inside.part).zip(wall.inner);
            let Some((part, inner)) = known else {
                self.unknown_fills += 1;
                continue;
            };
            let is_same = |f: &Filling| {
                (f.part, f.inside.caps, f.inside.depth) == (part, inside.caps, inside.depth)
            };
            let at = self.fillings.iter().position(is_same);
            if let Some(filling) = at.and_then(|i| self.fillings.get_mut(i)) {
                filling.inner.add(inner);
                let known = &mut filling.inside.depth_provenance;
                *known = known.and(inside.depth_provenance);
            } else {
                self.fillings.push(Filling {
                    part,
                    inside,
                    inner,
                });
            }
        }
    }

    fn interconnect(&mut self, kind: InterconnectKind, copper: Option<Solid>) {
        let row = self.interconnects.entry(kind).or_default();
        row.count += 1;
        match copper {
            Some(solid) => row.solid.add(&solid, 1.0),
            None => row.unknown += 1,
        }
    }

    fn cut(&mut self, part: Part, area: Region) {
        if let Some((_, cut)) = self.cuts.iter_mut().find(|(p, _)| *p == part) {
            cut.add(area);
        } else {
            self.cuts.push((part, area));
        }
    }

    /// The copper on plated edges. It lies inside the outline and takes the place of what is there.
    fn edges(&mut self) {
        let edges = self.measured.source.plated_edges.iter();
        for ((edge, band), copper) in edges.zip(&self.plated.bands).zip(&self.plated.edges) {
            self.cut(edge.span.into(), band.clone());
            self.interconnect(InterconnectKind::Edge, *copper);
        }
    }

    fn moments(&self, region: &Region) -> Moments {
        region.as_merged().moments(self.plated.origin)
    }

    /// The board of a section without the holes of these spans.
    fn drilled(&self, section: &Section, spans: &[bool]) -> Option<Moments> {
        let mut cut = Region::default();
        for ((_, area), _) in self.cuts.iter().zip(spans).filter(|(_, passes)| **passes) {
            cut.add(area.clone());
        }
        let area = section.board()?.clone();
        Some(self.moments(&area.less(&cut)))
    }

    fn section(
        &mut self,
        (number, section): (usize, &Section),
        slabs: &[Slab<'_>],
        is_uniform: bool,
    ) {
        let mut boards: Vec<(Vec<bool>, Option<Moments>)> = Vec::new();
        for (at, slab) in slabs.iter().enumerate() {
            let material = slab.entry.material;
            if material == StackMaterial::SolderPaste {
                continue;
            }
            if !material.structural() {
                let area = self.coating(slab, (section, slabs), is_uniform);
                self.layer(section, slab, part_of(material), area, None);
                continue;
            }
            let passes: Vec<bool> = self.cuts.iter().map(|(p, _)| p.passes(slab)).collect();
            let known = boards.iter().find(|(key, _)| *key == passes);
            let board = if let Some((_, board)) = known {
                *board
            } else {
                let board = self.drilled(section, &passes);
                boards.push((passes, board));
                board
            };
            if material != StackMaterial::Copper {
                self.layer(section, slab, part_of(material), board, None);
                continue;
            }
            let Some(foil) = self.plated.foils.get(&(number, at)) else {
                self.layer(section, slab, MassPart::Copper, None, None);
                continue;
            };
            self.layer(section, slab, MassPart::Copper, Some(foil.own), None);
            if slab.is_enclosed {
                // The rest of the drilled board at this height. The part of the walls that is in the foil is outside
                // of the drilled board already.
                let gap = board.map(|b| b.plus(foil.own, -1.0).plus(foil.shared, 1.0));
                let filler = filler(slabs, at, self.options);
                self.layer(section, slab, MassPart::GapFill, gap, Some(filler));
            }
        }
        self.fill_holes(section, slabs);
    }

    /// The ink on the board.
    fn ink(&self, side: Side) -> Option<Region> {
        let measured = self.measured;
        let layer = Layer::Silkscreen(side);
        let ink = measured.turned(layer, measured.artwork(layer))?;
        Some(ink.within(&measured.face(side)?))
    }

    /// Solder mask, coverlay and silkscreen. They have an area only where a layer of the artwork stands for them.
    fn coating(
        &self,
        slab: &Slab<'_>,
        (section, slabs): (&Section, &[Slab<'_>]),
        is_uniform: bool,
    ) -> Option<Moments> {
        let measured = self.measured;
        let area = section.board()?;
        let region = match slab.entry.layer? {
            Layer::SolderMask(side) => {
                let is_outer = slabs
                    .iter()
                    .any(|s| s.entry.layer == Some(Layer::outer_copper(side)));
                if is_outer {
                    let mask = measured.mask_area(side)?;
                    if is_uniform {
                        return Some(mask.moments(self.plated.origin));
                    }
                    mask.within(area)
                } else {
                    // A cover over inner copper, where the outer layer is absent.
                    let bare = measured.all_holes(|b| slab.is_passed(b.span) && !b.drill.plated);
                    area.clone().less(measured.openings(side)?).less(&bare)
                }
            }
            Layer::Silkscreen(side) => self.ink(side)?.within(area),
            _ => return None,
        };
        Some(self.moments(&region))
    }

    /// Adds the row of a layer, and what it is to the totals. `filler` has the material of what lies beside copper.
    fn layer(
        &mut self,
        section: &Section,
        slab: &Slab<'_>,
        part: MassPart,
        area: Option<Moments>,
        filler: Option<(String, Figures)>,
    ) {
        let entry = slab.entry;
        let (substance, figures) =
            filler.unwrap_or_else(|| (entry.substance.clone(), figures(entry, self.options)));
        let heights = slab.heights.or(slab.thickness.map(|t| [0.0, t]));
        let solid = area
            .zip(heights.filter(|_| slab.thickness.is_some()))
            .map(|(m, z)| Solid::prism(m, z));
        // An area can end a hair below 0 where one is taken from another.
        let volume = solid.map(|s| s.volume.max(0.0));
        let is_placed = slab.heights.is_some();
        if part.is_counted() && part != MassPart::GapFill {
            self.missing("thickness", usize::from(slab.thickness.is_none()));
            let is_unknown = area.is_none() && self.measured.board.is_some();
            self.missing("layer-area", usize::from(is_unknown));
        }
        self.out.layers.push(LayerMass {
            stack_region: section.region,
            entry: Some(slab.index),
            layer: entry.layer,
            name: entry.name.clone(),
            part,
            substance: substance.clone(),
            thickness_um: slab.thickness.map(|t| t * 1e3),
            has_nominal_thickness: false,
            area_mm2: area.map(|m| m.area.max(0.0)),
            volume_mm3: volume,
            density_g_cm3: figures.density.map(|(v, _)| v),
            density_source: figures.density.map(|(_, from)| from),
            specific_heat_j_gk: figures.specific_heat,
            mass_g: volume.zip(figures.density).map(|(v, (d, _))| v * d * 1e-3),
            center_mm: solid.filter(|_| is_placed).and_then(|s| self.center(&s)),
        });
        // Copper is one material, whatever the source calls its foils.
        let is_copper = part == MassPart::Copper;
        self.pieces.push(Piece {
            part,
            substance: if is_copper { String::new() } else { substance },
            has_area: true,
            area: area.map(|m| m.area.max(0.0)),
            solid,
            is_placed,
            has_nominal_thickness: false,
            figures,
        });
    }

    /// What fills the holes of a section, between their caps.
    fn fill_holes(&mut self, section: &Section, slabs: &[Slab<'_>]) {
        let mut depths = self.depths;
        for filling in &self.fillings {
            let area = section.clip(&filling.inner);
            if area.is_rounding() {
                continue;
            }
            let faces = filling.part.faces(slabs);
            // Without heights the volume is known all the same.
            let ends = faces.or(filling.inside.depth.map(|d| [0.0, d]));
            if faces.is_none() && ends.is_some() {
                depths = depths.and(filling.inside.depth_provenance);
            }
            let filled = ends.and_then(|ends| filling.inside.filled_between(ends));
            let flat = area.merged().moments(self.plated.origin);
            let solid = filled.map(|z| Solid::prism(flat, z));
            self.pieces.push(self.fill(solid, faces.is_some()));
        }
        self.depths = depths;
    }

    fn fill(&self, solid: Option<Solid>, is_placed: bool) -> Piece {
        let substance = match self.measured.source.plating.fill {
            Some(HoleFill::Insulating) => "insulating",
            Some(HoleFill::Conductive) => "conductive",
            None => "",
        };
        Piece {
            part: MassPart::HoleFill,
            substance: substance.to_owned(),
            has_area: false,
            area: None,
            solid,
            is_placed,
            has_nominal_thickness: false,
            figures: Figures::default(),
        }
    }

    /// The finish that the source names for each side, with its usual thickness where that is asked for.
    fn finishes(&self) -> [Option<SurfaceFinish>; 2] {
        self.measured.source.stack().finish.map(|finish| {
            let finish = finish.filter(|f| !is_bare(&f.name))?;
            let thickness = finish.thickness.filter(|&t| t > 0);
            let nominal = || {
                finish
                    .nominal_thickness()
                    .filter(|_| self.options.nominal_finish_thickness)
            };
            Some(SurfaceFinish {
                thickness: thickness.or_else(nominal),
                ..finish
            })
        })
    }

    /// Whether the thickness that [`Self::finishes`] has for a side is not from the source.
    fn has_nominal_thickness(&self, side: Side) -> bool {
        let finish = &self.measured.source.stack().finish[side as usize];
        self.options.nominal_finish_thickness
            && finish.as_ref().is_some_and(|f| {
                f.thickness.is_none_or(|t| t <= 0) && f.nominal_thickness().is_some()
            })
    }

    /// The finish on the exposed copper of each side, where the source names one.
    fn surface_finish(&mut self, slabs: &[Vec<Slab<'_>>]) {
        let board = self.measured.source;
        for (side, finish) in SIDES.into_iter().zip(self.finishes()) {
            let Some(finish) = finish else {
                continue;
            };
            let layer = Layer::outer_copper(side);
            let copper = self.measured.copper_area(layer);
            // Without copper there is nothing to finish, also where nothing is known of the mask.
            let bare = copper.filter(|c| c.is_empty());
            let open = bare.or_else(|| copper.and(self.measured.exposed(side)));
            // With the holes left in the areas there is no copper in them all the same.
            let drilled = open.filter(|_| !self.measured.options.subtract_holes);
            let drilled = drilled.map(|open| {
                let holes = self.measured.all_holes(|b| b.opens(layer));
                open.clone().less(&holes)
            });
            let open = drilled.as_ref().or(open);
            let area = open.map(|open| self.moments(open).area);
            let thickness = finish.thickness.map(|t| t as f64 / 1e6);
            // It lies on the outer face of the copper, at the height that has in each area.
            let mut is_placed = !slabs.is_empty();
            let solid = open.zip(thickness).map(|(open, t)| {
                if slabs.is_empty() {
                    return Solid::prism(self.moments(open), [0.0, t]);
                }
                let mut solid = Solid::default();
                for (section, slabs) in self.plated.sections.iter().zip(slabs) {
                    let own = section.clip(open);
                    let mut foils = slabs.iter().filter(|s| is_row_of(s.entry, layer));
                    let outermost = match side {
                        Side::Top => foils.next(),
                        Side::Bottom => foils.next_back(),
                    };
                    let heights = outermost.and_then(|s| s.heights);
                    is_placed &= heights.is_some() || own.is_rounding();
                    let [low, high] = heights.unwrap_or_default();
                    let faces = match side {
                        Side::Top => [high, high + t],
                        Side::Bottom => [low - t, low],
                    };
                    solid.add(&Solid::prism(self.moments(&own), faces), 1.0);
                }
                solid
            });
            let figures = finish_figures(&finish, &board.fabrication.finishes[side as usize]);
            let volume = solid.map(|s| s.volume);
            self.out.layers.push(LayerMass {
                layer: Some(layer),
                name: finish.name.clone(),
                part: MassPart::SurfaceFinish,
                substance: finish.material.clone(),
                thickness_um: thickness.map(|t| t * 1e3),
                has_nominal_thickness: self.has_nominal_thickness(side),
                area_mm2: area,
                volume_mm3: volume,
                density_g_cm3: figures.density.map(|(v, _)| v),
                density_source: figures.density.map(|(_, from)| from),
                specific_heat_j_gk: figures.specific_heat,
                mass_g: volume.zip(figures.density).map(|(v, (d, _))| v * d * 1e-3),
                center_mm: solid.filter(|_| is_placed).and_then(|s| self.center(&s)),
                ..LayerMass::default()
            });
            self.pieces.push(Piece {
                part: MassPart::SurfaceFinish,
                substance: finish.material,
                has_area: true,
                area,
                solid,
                is_placed,
                has_nominal_thickness: self.has_nominal_thickness(side),
                figures,
            });
        }
    }

    /// Whether each end of a plated hole is open when the finish comes. `None` where nothing shows it. An end inside the
    /// board is closed, and one that a back drill made is open.
    fn open_ends(&self, bore: &Bore, masks: &[Option<[&Openings; 2]>; 2]) -> [Option<bool>; 2] {
        let measured = self.measured;
        let protection = bore.protection;
        if bore.conflicts.protection {
            return [None; 2];
        }
        if protection.filled {
            return [Some(false); 2];
        }
        let inside = measured.inside(bore);
        let (Some(part), Some(caps)) = (inside.part, inside.caps) else {
            return [None; 2];
        };
        let drilled = measured.back_drilled().hole(bore);
        let Some(cut) = drilled.map_or(Some([false; 2]), |hole| hole.cut) else {
            return [None; 2];
        };
        let record = measured.hole_record(bore.owner);
        SIDES.map(|side| {
            let s = side as usize;
            if caps[s] || protection.covered[s] || protection.plugged[s] {
                Some(false)
            } else if cut[s] {
                Some(true)
            } else if !part.layers.contains(Layer::outer_copper(side)) {
                Some(false)
            } else if let Some(mask) = &masks[s] {
                let hole = measured.hole(bore);
                Some(mask.iter().any(|m| m.cover(hole) != Cover::Covered))
            } else {
                record.and_then(|r| r.tented).map(|tented| !tented[s])
            }
        })
    }

    /// The finish on a wall between ends that are open or not. It comes in at each open end, so that both have to have the
    /// same one.
    fn finish_between(
        &self,
        ends: [Option<bool>; 2],
        finishes: &[Option<SurfaceFinish>; 2],
    ) -> WallFinish {
        let properties = &self.measured.source.fabrication.finishes;
        let sides = SIDES.into_iter();
        let mut sides = sides.filter(|&s| ends[s as usize] != Some(false));
        let of = |side: Side| (&finishes[side as usize], &properties[side as usize]);
        let Some(first) = sides.next() else {
            return WallFinish::None;
        };
        let second = sides.next();
        let is_named = |side: Side| finishes[side as usize].is_some();
        if !is_named(first) && !second.is_some_and(is_named) {
            return WallFinish::None;
        }
        let is_same = second.is_none_or(|second| of(first) == of(second));
        let thickness = finishes[first as usize].as_ref().and_then(|f| f.thickness);
        if is_same && thickness.is_some() && ends.contains(&Some(true)) {
            WallFinish::Of(first)
        } else {
            WallFinish::Unknown
        }
    }

    /// The finish on the plated walls of open holes and on plated edges.
    fn plated_finish(&mut self, slabs: &[Vec<Slab<'_>>]) {
        let measured = self.measured;
        let finishes = self.finishes();
        if finishes.iter().all(Option::is_none) {
            return;
        }
        let mut unknown = 0;
        // One sum for each side, and whether its heights are known.
        let mut sums = [(Solid::default(), true); 2];
        for film in self.films(&finishes, &mut unknown) {
            let (sum, is_placed) = &mut sums[film.side as usize];
            for (section, slabs) in self.plated.sections.iter().zip(slabs) {
                let [open, left] = film.openings.each_ref().map(|region| {
                    let own = section.clip(region);
                    own.merged().moments(self.plated.origin)
                });
                if open.area <= 0.0 {
                    continue;
                }
                let faces = film.part.faces(slabs);
                *is_placed &= faces.is_some();
                if faces.is_none() && film.depth.is_some() {
                    self.depths = self.depths.and(film.provenance);
                }
                // Without heights the volume is known all the same.
                match faces.or(film.depth.map(|d| [0.0, d])) {
                    Some(faces) => sum.add(&Solid::prism(open.plus(left, -1.0), faces), 1.0),
                    None => unknown += 1,
                }
            }
        }
        for edge in &measured.source.plated_edges {
            let ends = SIDES.map(|s| edge.span.contains(Layer::outer_copper(s)));
            // Inner copper on an edge has the finish of both sides.
            let ends = if ends == [false; 2] { [true; 2] } else { ends };
            match self.finish_between(ends.map(Some), &finishes) {
                WallFinish::None => {}
                WallFinish::Unknown => unknown += 1,
                WallFinish::Of(side) => {
                    let finish = finishes[side as usize].as_ref();
                    let thickness = finish.and_then(|f| f.thickness).unwrap_or_default();
                    match self.edge_finish(edge, thickness, slabs) {
                        Some(solid) => sums[side as usize].0.add(&solid, 1.0),
                        None => unknown += 1,
                    }
                }
            }
        }
        let fabrication = &measured.source.fabrication;
        for ((side, finish), (solid, is_placed)) in SIDES.into_iter().zip(&finishes).zip(sums) {
            if let Some(finish) = finish.as_ref().filter(|_| solid.volume > 0.0) {
                self.pieces.push(Piece {
                    part: MassPart::SurfaceFinish,
                    substance: finish.material.clone(),
                    has_area: false,
                    area: None,
                    solid: Some(solid),
                    is_placed,
                    has_nominal_thickness: self.has_nominal_thickness(side),
                    figures: finish_figures(finish, &fabrication.finishes[side as usize]),
                });
            }
        }
        if unknown > 0 {
            self.missing("wall-finish", unknown);
            let named = finishes.iter().position(Option::is_some).unwrap_or(0);
            let finish = finishes[named].as_ref();
            self.pieces.push(Piece {
                part: MassPart::SurfaceFinish,
                substance: finish.map(|f| f.material.clone()).unwrap_or_default(),
                has_area: false,
                area: None,
                solid: None,
                is_placed: false,
                has_nominal_thickness: false,
                figures: finish.map_or_else(Figures::default, |f| {
                    finish_figures(f, &fabrication.finishes[named])
                }),
            });
        }
    }

    /// The holes with finish on their walls. `unknown` counts those that may have some, and of which too little is known.
    fn films(&self, finishes: &[Option<SurfaceFinish>; 2], unknown: &mut usize) -> Vec<Film> {
        let measured = self.measured;
        let sides = SIDES;
        let unmasked = sides.map(|s| Openings::new(&measured.unmasked(s)));
        let masks = sides.map(|s| Some([measured.filed_openings(s)?, &unmasked[s as usize]]));
        let mut films: Vec<Film> = Vec::new();
        for bore in &measured.bores {
            let is_plated = measured.hole_plating(bore);
            let inside = measured.inside(bore);
            if is_plated == Some(false) || inside.depth == Some(0.0) || measured.is_back_drill(bore)
            {
                continue;
            }
            let side = match self.finish_between(self.open_ends(bore, &masks), finishes) {
                WallFinish::None => continue,
                WallFinish::Of(side) => Some(side),
                WallFinish::Unknown => None,
            };
            // How deep a plug goes is unknown, and what it covers too. Without a stack-up no wall has a place.
            let is_known = is_plated.is_some()
                && !bore.protection.plugged.contains(&true)
                && !self.plated.sections.is_empty();
            let finish = side.and_then(|s| finishes[s as usize].as_ref());
            let openings = finish
                .and_then(|f| f.thickness)
                .and_then(|t| measured.film(bore, t))
                .filter(|_| is_known);
            let (Some(side), Some(part), Some(openings)) = (side, inside.part, openings) else {
                *unknown += 1;
                continue;
            };
            let key = (side, part, inside.depth);
            let same = films.iter_mut().find(|f| (f.side, f.part, f.depth) == key);
            if let Some(film) = same {
                film.provenance = film.provenance.and(inside.depth_provenance);
                for (all, own) in film.openings.iter_mut().zip(openings) {
                    all.add(own);
                }
            } else {
                films.push(Film {
                    side,
                    part,
                    depth: inside.depth,
                    provenance: inside.depth_provenance,
                    openings,
                });
            }
        }
        films
    }

    /// The finish on a plated edge. It lies outside the outline, on the copper that ends there.
    fn edge_finish(
        &self,
        edge: &PlatedEdge,
        thickness: Coord,
        slabs: &[Vec<Slab<'_>>],
    ) -> Option<Solid> {
        let measured = self.measured;
        let tolerance = measured.options.tolerance;
        let width = thickness.saturating_mul(2);
        let path = solids::edge_path(measured, edge)?;
        let holes = measured.all_holes(|b| b.drill.plated);
        let band = Region::stroke(&path, width, tolerance);
        let mut rest = band.less(measured.board.as_ref()?).less(&holes).merged();
        let mut sum = Solid::default();
        // The areas with a stack of their own come first, with the finish beside them, and the board has the rest.
        for (section, slabs) in self.plated.sections.iter().zip(slabs).rev() {
            let region = section
                .region
                .and_then(|i| measured.source.stack_regions.get(i));
            let own = region.map_or_else(
                || rest.clone(),
                |r| {
                    let mut near = Region::polygon(&r.polygon, tolerance);
                    let border = Shape::Polygon(r.polygon.clone());
                    near.add(Region::stroke(&border, width, tolerance));
                    rest.within(&near)
                },
            );
            if own.is_rounding() {
                continue;
            }
            let faces = Part::from(edge.span).faces(slabs)?;
            sum.add(&Solid::prism(self.moments(&own), faces), 1.0);
            rest = rest.less(&own);
        }
        (!slabs.is_empty()).then_some(sum)
    }

    /// Solder mask and silkscreen that the board has and the stack-up of a section does not list.
    fn unlisted_coatings(&mut self, section: &Section, slabs: &[Slab<'_>]) {
        let measured = self.measured;
        for side in SIDES {
            for (layer, part) in [
                (Layer::SolderMask(side), MassPart::SolderMask),
                (Layer::Silkscreen(side), MassPart::Silkscreen),
            ] {
                // An entry without a layer can be the coating of either side.
                let is_it = |s: &Slab<'_>| match s.entry.layer {
                    Some(own) => own == layer,
                    None => match s.entry.material {
                        StackMaterial::Coverlay => part == MassPart::SolderMask,
                        material => !material.structural() && part_of(material) == part,
                    },
                };
                if !measured.has(layer) || slabs.iter().any(is_it) {
                    continue;
                }
                let region = match part {
                    MassPart::SolderMask => measured.mask_area(side).cloned(),
                    _ => self.ink(side),
                };
                let area = region.map(|r| section.clip(&r).area());
                if area.is_none_or(|a| a > NO_AREA) {
                    self.gaps.push(MissingFigures {
                        part,
                        stack_region: section.region,
                        layer: Some(layer),
                        name: measured.source.layer_name(layer).into_owned(),
                        area_mm2: area,
                        figures: vec![
                            MassFigure::Thickness,
                            MassFigure::Density,
                            MassFigure::SpecificHeat,
                        ],
                        ..MissingFigures::default()
                    });
                }
            }
        }
    }

    /// Texts of the silkscreen that have no area.
    fn unmeasured_ink(&mut self) {
        let board = self.measured.source;
        for layer in SIDES.map(Layer::Silkscreen) {
            let notes = self.measured.artwork_notes(layer);
            if notes.iter().any(|n| n.code == "model.statistics.text") {
                self.gaps.push(MissingFigures {
                    part: MassPart::Silkscreen,
                    layer: Some(layer),
                    name: board.layer_name(layer).into_owned(),
                    figures: vec![MassFigure::Area],
                    ..MissingFigures::default()
                });
            }
        }
    }

    fn interconnects(&mut self) {
        for (kind, row) in std::mem::take(&mut self.interconnects) {
            let Interconnect {
                count,
                unknown,
                solid,
            } = row;
            let volume = (unknown == 0).then_some(solid.volume);
            self.out.interconnects.push(InterconnectCopper {
                kind,
                count,
                volume_mm3: volume,
                mass_g: volume.map(|v| v * COPPER_DENSITY_G_CM3 * 1e-3),
            });
            match kind {
                InterconnectKind::Cap => self.missing("cap", unknown),
                InterconnectKind::Edge => self.missing("edge-plating", unknown),
                _ => self.missing("hole-wall", unknown),
            }
            self.pieces.push(Piece {
                part: MassPart::Copper,
                substance: String::new(),
                has_area: false,
                area: None,
                solid: volume.map(|_| solid),
                is_placed: true,
                has_nominal_thickness: false,
                figures: COPPER,
            });
        }
    }

    fn properties(&self, mass: &Solid, is_placed: bool) -> MassProperties {
        let area = self.measured.board.as_ref();
        let area = area.map(|b| b.moments(self.plated.origin).area);
        let inertia = mass.inertia().filter(|_| is_placed).map(|tensor| {
            let [xx, yy, zz, xy, xz, yz] = tensor;
            let (principal_g_mm2, axes) = solids::principal(tensor);
            Inertia {
                moments_g_mm2: [xx, yy, zz],
                products_g_mm2: [xy, xz, yz],
                principal_g_mm2,
                axes,
            }
        });
        MassProperties {
            mass_g: mass.volume,
            mass_per_area_g_cm2: area.filter(|a| *a > 0.0).map(|a| mass.volume / a * 100.0),
            center_mm: self.center(mass).filter(|_| is_placed),
            inertia,
        }
    }

    fn materials(&mut self) {
        let mut rows: BTreeMap<(MassPart, &str), MaterialMass> = BTreeMap::new();
        for piece in &self.pieces {
            let row = rows
                .entry((piece.part, piece.substance.as_str()))
                .or_insert_with(|| MaterialMass {
                    part: piece.part,
                    substance: piece.substance.clone(),
                    volume_mm3: Some(0.0),
                    mass_g: Some(0.0),
                    ..MaterialMass::default()
                });
            let volume = piece.solid.map(|s| s.volume.max(0.0));
            let mass = volume.zip(piece.figures.density);
            row.known_volume_mm3 += volume.unwrap_or(0.0);
            row.volume_mm3 = row.volume_mm3.zip(volume).map(|(a, b)| a + b);
            let mass = mass.map(|(v, (density, _))| v * density * 1e-3);
            row.mass_g = row.mass_g.zip(mass).map(|(a, b)| a + b);
        }
        for ((part, substance), row) in &mut rows {
            let own = self
                .pieces
                .iter()
                .filter(|p| p.has_area && p.part == *part && p.substance == *substance);
            let mut areas = own.map(|p| p.area).peekable();
            let has_layers = areas.peek().is_some();
            row.area_mm2 = full_sum(areas).filter(|_| has_layers);
        }
        self.out.materials = rows.into_values().collect();
    }

    /// The sums over the parts that `is_in` picks.
    fn sums(&self, is_in: impl Fn(&Piece) -> bool) -> Sums {
        let mut out = Sums {
            is_complete: true,
            is_placed: true,
            ..Sums::default()
        };
        for piece in self.pieces.iter().filter(|p| is_in(p)) {
            let Some(solid) = &piece.solid else {
                // A coating that covers nothing is not there.
                let is_there = piece.part.is_counted() || piece.area.is_none_or(|a| a > NO_AREA);
                out.is_complete &= !is_there;
                continue;
            };
            out.volume += solid.volume;
            if let Some((density, from)) = piece.figures.density {
                out.mass.add(solid, density * 1e-3);
                let grams = solid.volume * density * 1e-3;
                out.heat += grams * piece.figures.specific_heat.unwrap_or(0.0);
                out.is_placed &= piece.is_placed;
                out.is_estimated |= piece.has_nominal_thickness || from == DensitySource::Typical;
            } else {
                out.open += solid.volume;
            }
            if piece.figures.specific_heat.is_none() {
                out.cold += solid.volume;
            }
        }
        out
    }

    fn totals(&self, sums: &Sums, known: Provenance) -> MassTotals {
        let whole = sums
            .is_dense()
            .then(|| self.properties(&sums.mass, sums.is_placed));
        let estimate = if sums.is_estimated {
            Provenance::Assumed
        } else {
            Provenance::Stated
        };
        MassTotals {
            volume_mm3: sums.is_complete.then_some(sums.volume),
            known_volume_mm3: sums.volume,
            provenance: match whole {
                Some(_) => known.and(estimate),
                None => Provenance::Unavailable,
            },
            whole,
            known: (sums.mass.volume > 0.0).then(|| self.properties(&sums.mass, sums.is_placed)),
            known_is_estimated: sums.is_estimated && sums.mass.volume > 0.0,
            heat_capacity_j_k: sums.is_warm().then_some(sums.heat),
            known_heat_capacity_j_k: sums.heat,
        }
    }

    /// A coating by itself. `None` when the board has none.
    fn coating_totals(&self, part: MassPart) -> Option<MassTotals> {
        let is_open = self.gaps.iter().any(|g| g.part == part);
        let is_it = |p: &Piece| p.part == part && p.has_area;
        let mut pieces = self.pieces.iter().filter(|p| is_it(p));
        let is_there = is_open || pieces.any(|p| p.area.is_none_or(|a| a > NO_AREA));
        let mut sums = self.sums(is_it);
        sums.is_complete &= !is_open;
        is_there.then(|| self.totals(&sums, Provenance::Stated))
    }

    /// How the plating and the spans of the holes are known, with the depths that the heights of the layers do not give.
    fn hole_provenance(&self) -> Provenance {
        let measured = self.measured;
        measured.bores.iter().fold(self.depths, |known, b| {
            let plating = measured.plating_provenance(b);
            known.and(plating).and(measured.span_provenance(b))
        })
    }

    /// What the parts of the board lack, layers first.
    fn missing_figures(&mut self) -> Vec<MissingFigures> {
        let mut out: Vec<MissingFigures> = self.out.layers.iter().filter_map(lacking).collect();
        for piece in self.pieces.iter().filter(|p| !p.has_area) {
            let mut figures = Vec::new();
            let volume = piece.solid.map(|s| s.volume);
            if volume.is_none() {
                figures.push(MassFigure::Volume);
            }
            if volume.is_none_or(|v| v > 0.0) {
                figures.extend(piece.figures.missing());
            }
            if !figures.is_empty() {
                out.push(MissingFigures {
                    part: piece.part,
                    substance: piece.substance.clone(),
                    figures,
                    ..MissingFigures::default()
                });
            }
        }
        out.append(&mut self.gaps);
        if self.missing.contains_key("plug") {
            out.push(MissingFigures {
                part: MassPart::HoleFill,
                figures: vec![
                    MassFigure::Volume,
                    MassFigure::Density,
                    MassFigure::SpecificHeat,
                ],
                ..MissingFigures::default()
            });
        }
        out
    }

    fn finish(mut self) -> MassStatistics {
        let layers = self.pieces.iter().filter(|p| p.part == MassPart::Copper);
        let layers = full_sum(layers.map(|p| p.solid.map(|s| s.volume)));
        let has_stack = !self.missing.contains_key("stack-up");
        let is_listed = has_stack && !self.missing.contains_key("copper-layer");
        self.interconnects();
        self.materials();
        let mut body = self.sums(|p| p.part.is_counted());
        // A plug of unknown depth is a part of unknown volume.
        body.is_complete &=
            is_listed && !self.missing.contains_key("plug") && self.measured.board.is_some();
        body.is_complete &= !self.missing.contains_key("missing-dielectric");
        let mut all = self.sums(|_| true);
        all.is_complete &= body.is_complete && self.gaps.is_empty();
        let known = self.hole_provenance();
        let structure = self.totals(&body, known);
        let finished = self.totals(&all, known);
        let legend = self.coating_totals(MassPart::Silkscreen);
        let surface_finish = self.coating_totals(MassPart::SurfaceFinish);
        let on_walls = |p: &Piece| p.part == MassPart::SurfaceFinish && !p.has_area;
        let plated_finish = self.pieces.iter().any(on_walls);
        let plated_finish = plated_finish.then(|| self.totals(&self.sums(on_walls), known));
        let missing = self.missing_figures();
        let share = |part: f64| VolumeShare {
            volume_mm3: part,
            percent: percent(part, body.volume),
        };
        let plated = self.out.interconnects.iter().map(|i| i.volume_mm3);
        let plated = full_sum(plated).filter(|_| is_listed);
        let layers = layers.filter(|_| is_listed);
        let copper = self.out.materials.iter();
        let copper = copper.filter(|m| m.part == MassPart::Copper);
        let copper_g = full_sum(copper.map(|m| m.mass_g));
        let copper = CopperMass {
            layers_mm3: layers,
            interconnects_mm3: plated,
            volume_mm3: layers.zip(plated).map(|(a, b)| a + b),
            mass_g: copper_g.filter(|_| is_listed),
        };
        let mass_share = |is_in: fn(MassPart) -> bool| {
            let whole = structure.whole.as_ref()?;
            percent(self.sums(|p| is_in(p.part)).mass.volume, whole.mass_g)
        };
        let is_dielectric = |part| {
            matches!(
                part,
                MassPart::Dielectric | MassPart::Adhesive | MassPart::GapFill
            )
        };
        let is_coating = |m: &&MissingFigures| {
            let is_unlisted = m.part == MassPart::SolderMask && m.stack_entry.is_none();
            !m.part.is_counted() || is_unlisted
        };
        let mut notes = self.notes(body.is_open(), body.is_cold());
        let open_coatings = missing.iter().filter(is_coating).count();
        if open_coatings > 0 {
            notes.push(counted(open_coatings, "coating", sentence("coating")));
        }
        MassStatistics {
            copper,
            copper_mass_percent: mass_share(|part| part == MassPart::Copper),
            dielectric_mass_percent: mass_share(is_dielectric),
            volume_mm3: structure.volume_mm3,
            known_volume_mm3: structure.known_volume_mm3,
            whole: structure.whole,
            known: structure.known,
            heat_capacity_j_k: structure.heat_capacity_j_k,
            known_heat_capacity_j_k: structure.known_heat_capacity_j_k,
            without_density: share(body.open),
            without_specific_heat: share(body.cold),
            is_estimated: body.is_estimated,
            legend,
            surface_finish,
            plated_finish,
            finished,
            missing,
            notes,
            ..self.out
        }
    }

    fn notes(&self, has_open: bool, has_cold: bool) -> Vec<Diagnostic> {
        let flag = |code, is_there: bool| (code, u32::from(is_there));
        let has = |part| self.pieces.iter().any(|p| p.part == part);
        let is_thin = has(MassPart::Silkscreen) || has(MassPart::SurfaceFinish);
        let has_gap = self.pieces.iter().any(|p| {
            let volume = p.solid.map_or(0.0, |s| s.volume);
            p.part == MassPart::GapFill && p.figures.density.is_none() && volume > 1e-9
        });
        let more = [
            flag("density", has_open),
            flag("specific-heat", has_cold),
            flag("gap-fill", has_gap),
            flag("thin-films", is_thin),
        ];
        let found = self.missing.iter().map(|(code, count)| (*code, *count));
        let found = found.chain(more).filter(|(_, count)| *count > 0);
        found
            .map(|(code, count)| note(code, sentence(code)).times(count))
            .collect()
    }
}

fn sentence(code: &str) -> &'static str {
    match code {
        "stack-up" => "The source has no stack-up, so no layer has a known volume.",
        "copper-layer" => "A copper layer of the board is not in the stack-up.",
        "outline" => "The board has no outline, so its dielectrics have no known area.",
        "thickness" => "The source gives no thickness for a layer of the stack-up.",
        "layer-area" => "A layer of the stack-up has no artwork that gives its area.",
        "hole-wall" => {
            "The copper in holes is unknown: the source does not say whether they are plated, how thick, or how thick a \
             layer is that they pass."
        }
        "edge-plating" => "The thickness or the place of the copper on a plated edge is unknown.",
        "cap" => {
            "The thickness of the copper over a capped hole is unknown, or more than the hole has room for."
        }
        "fill" => {
            "The size or the depth of a filled hole, or the thickness of its caps, is unknown, and so is its fill."
        }
        "plug" => "The depth of a plug in a hole is unknown.",
        "density" => "Materials without a density have no mass.",
        "specific-heat" => "Materials without a specific heat have no heat capacity.",
        "gap-fill" => {
            "What fills the space beside inner copper is counted by itself: its share of glass and resin is unknown."
        }
        "coating" => {
            "A coating that is on the board lacks its area, thickness, density or specific heat, so the totals of the \
             finished board are not complete."
        }
        "missing-dielectric" => {
            "Copper layers follow each other in the stack-up with nothing between them, so a dielectric is missing."
        }
        "wall-finish" => {
            "The surface finish in a plated hole or on a plated edge is unknown: whether the hole is open to it, how \
             thick it is, or how large the wall."
        }
        _ => "Silkscreen and surface finish count in the totals of the finished board only.",
    }
}

/// What a layer lacks. `None` when nothing is missing or the layer is empty.
fn lacking(row: &LayerMass) -> Option<MissingFigures> {
    let is_empty = match row.volume_mm3 {
        Some(volume) => volume <= 0.0,
        None => !row.part.is_counted() && row.area_mm2.is_some_and(|a| a <= NO_AREA),
    };
    let is_open = |figure: Option<f64>| figure.is_none();
    // Copper has its constants also where a board without a stack-up gives no row with them.
    let is_other = row.part != MassPart::Copper;
    let figures = [
        (MassFigure::Area, is_open(row.area_mm2)),
        (MassFigure::Thickness, is_open(row.thickness_um)),
        (MassFigure::Density, is_other && is_open(row.density_g_cm3)),
        (
            MassFigure::SpecificHeat,
            is_other && is_open(row.specific_heat_j_gk),
        ),
    ];
    let missing = figures.into_iter().filter(|(_, is_missing)| *is_missing);
    let figures: Vec<MassFigure> = missing.map(|(figure, _)| figure).collect();
    (!is_empty && !figures.is_empty()).then(|| MissingFigures {
        part: row.part,
        stack_region: row.stack_region,
        stack_entry: row.entry,
        layer: row.layer,
        name: row.name.clone(),
        substance: row.substance.clone(),
        area_mm2: row.area_mm2,
        figures,
    })
}

/// Whether the name of a finish says that there is none.
fn is_bare(name: &str) -> bool {
    let is_copper = FinishKind::of(name) == FinishKind::Copper;
    let name = name.trim().to_ascii_lowercase();
    // OSP looks like bare copper and is a film on it.
    name == "none" || is_copper && !name.contains("osp")
}

fn part_of(material: StackMaterial) -> MassPart {
    match material {
        StackMaterial::Copper => MassPart::Copper,
        StackMaterial::Dielectric => MassPart::Dielectric,
        StackMaterial::Adhesive => MassPart::Adhesive,
        StackMaterial::Stiffener => MassPart::Stiffener,
        StackMaterial::SolderMask => MassPart::SolderMask,
        StackMaterial::Coverlay => MassPart::Coverlay,
        StackMaterial::Silkscreen | StackMaterial::SolderPaste => MassPart::Silkscreen,
    }
}

/// The material that fills the space beside the copper at `at`, and its figures. A bonding film is one material and
/// flows as such. Of a prepreg only the resin flows, whose figures no source has: on request it counts as the prepreg.
fn filler(slabs: &[Slab<'_>], at: usize, options: &DetailOptions) -> (String, Figures) {
    // Of copper only the other row of the same layer lies here, such as its plating.
    let is_body =
        |s: &&Slab<'_>| s.entry.material.structural() && s.entry.material != StackMaterial::Copper;
    let above = slabs.iter().take(at).rev().find(is_body);
    let below = slabs.iter().skip(at + 1).find(is_body);
    let beside = || [above, below].into_iter().flatten().map(|s| s.entry);
    if let Some(film) = beside().find(|e| e.material == StackMaterial::Adhesive) {
        return (film.substance.clone(), figures(film, options));
    }
    let is_soft = |e: &&StackEntry| e.kind != Some(DielectricKind::Core);
    let sheet = beside().find(is_soft).or_else(|| beside().next());
    let Some(sheet) = sheet.filter(|_| options.typical_materials) else {
        return (String::new(), Figures::default());
    };
    let own = figures(sheet, options);
    let estimated = Figures {
        density: own.density.map(|(v, _)| (v, DensitySource::Typical)),
        ..own
    };
    (sheet.substance.clone(), estimated)
}

/// What a plated hole is for.
fn kind(measured: &Measurements<'_>, bore: &Bore) -> InterconnectKind {
    match measured.hole_function(bore) {
        _ if matches!(bore.owner, Owner::Pad(_)) => InterconnectKind::ComponentHole,
        _ if measured.is_microvia(bore) => InterconnectKind::Microvia,
        _ if measured.is_via(bore) => match ViaKind::of_span(bore.span) {
            ViaKind::Through => InterconnectKind::ThroughVia,
            ViaKind::Blind => InterconnectKind::BlindVia,
            ViaKind::Buried => InterconnectKind::BuriedVia,
            ViaKind::Micro => InterconnectKind::Microvia,
        },
        Some(HoleFunction::Component | HoleFunction::PressFit) => InterconnectKind::ComponentHole,
        _ => InterconnectKind::OtherHole,
    }
}
