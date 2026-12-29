//! Material quantities, mass, inertia and heat capacity.

use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Moments, Region};
use super::holes::{Bore, row_of};
use super::measure::{note, outer_layer};
use super::plating::{Plated, Section, hole_faces};
use super::solids::{self, Slab, Solid};
use super::{DetailOptions, Measurements, percent};
use crate::board::HoleFill;
use crate::fabrication::HoleFunction;
use crate::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use crate::stackup::{DielectricKind, ViaKind};
use crate::{Diagnostic, Owner};

/// The density of copper, grams per cubic centimetre.
pub const COPPER_DENSITY_G_CM3: f64 = 8.96;
/// The specific heat of copper at room temperature, joules per gram kelvin.
pub const COPPER_SPECIFIC_HEAT_J_GK: f64 = 0.385;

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
    /// The ink of the silkscreen. It is in no total.
    Silkscreen,
    /// The surface finish on exposed copper. It is in no total.
    SurfaceFinish,
}

impl MassPart {
    /// Whether it is in the totals.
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
    /// Published figures for a material of this name, on request: see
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

/// Material quantities, mass, inertia and heat capacity.
///
/// The totals are those of copper, dielectrics, films, stiffeners, solder mask and coverlay, with what closes holes.
/// Silkscreen and surface finish have rows of their own and are in no total, as they do not count in the finished
/// thickness.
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
    /// The volume of the finished board. `None` when that of one part is unknown.
    pub volume_mm3: Option<f64>,
    /// The volume of all parts that have a known one.
    pub known_volume_mm3: f64,
    /// The mass of the finished board and how it lies. `None` when the volume or the density of one part is unknown.
    pub whole: Option<MassProperties>,
    /// The same of all parts with a known mass. `None` when there is none.
    pub known: Option<MassProperties>,
    /// The share of copper in the mass. `None` when the mass of the board is unknown.
    pub copper_mass_percent: Option<f64>,
    /// The share of dielectrics, bonding films and what fills the space beside inner copper.
    pub dielectric_mass_percent: Option<f64>,
    /// The heat that warms the whole board by one kelvin, joules. `None` when the mass or the specific heat of one part
    /// is unknown.
    pub heat_capacity_j_k: Option<f64>,
    /// The same of the parts of which it is known.
    pub known_heat_capacity_j_k: f64,
    /// The volume of parts without a known density.
    pub without_density: VolumeShare,
    /// The volume of parts without a known specific heat.
    pub without_specific_heat: VolumeShare,
    /// Whether a density is a published one for a material of that name and not one of the source.
    pub is_estimated: bool,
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
        }
        work.finish()
    }
}

/// The figures of a material.
#[derive(Clone, Copy, Default)]
struct Figures {
    density: Option<(f64, DensitySource)>,
    specific_heat: Option<f64>,
}

const COPPER: Figures = Figures {
    density: Some((COPPER_DENSITY_G_CM3, DensitySource::Copper)),
    specific_heat: Some(COPPER_SPECIFIC_HEAT_J_GK),
};

fn figures(entry: &StackEntry, options: &DetailOptions) -> Figures {
    let is_usable = |v: &f64| v.is_finite() && *v > 0.0;
    let stated = entry.properties.density_g_cm3.filter(is_usable);
    let typical = || {
        let known = entry.known_material().filter(|_| options.typical_materials);
        known.and_then(|m| m.properties.density_g_cm3)
    };
    let mut names = entry.properties.other.iter();
    let own = Figures {
        density: stated
            .map(|v| (v, DensitySource::Stated))
            .or_else(|| typical().map(|v| (v, DensitySource::Typical))),
        specific_heat: names
            .find_map(|(name, value)| specific_heat(name, value))
            .filter(is_usable),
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
    figures: Figures,
}

/// Filled holes with one span that are closed in one way.
struct Filling {
    span: LayerSpan,
    is_capped: bool,
    count: usize,
    /// Whether the opening of one is unknown.
    is_unknown: bool,
    inner: Region,
    /// Whether they are counted already, in another section.
    is_counted: bool,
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
    interconnects: BTreeMap<InterconnectKind, Interconnect>,
    /// What holes and plated edges cut from the laminate, by span.
    cuts: Vec<(LayerSpan, Region)>,
    pieces: Vec<Piece>,
    missing: BTreeMap<&'static str, u32>,
    out: MassStatistics,
}

impl<'a, 'b> Work<'a, 'b> {
    fn new(measured: &'b Measurements<'a>, options: &'b DetailOptions) -> Self {
        Self {
            measured,
            options,
            plated: measured.plated(),
            fillings: Vec::new(),
            interconnects: BTreeMap::new(),
            cuts: Vec::new(),
            pieces: Vec::new(),
            missing: BTreeMap::new(),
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
        let absent = copper.filter(|l| !listed.contains(l)).count();
        self.missing("copper-layer", absent);
        let is_uniform = sections.len() == 1;
        for (number, (section, slabs)) in sections.iter().zip(&slabs).enumerate() {
            self.section((number, section), slabs, is_uniform);
        }
        self.surface_finish();
        if self.measured.board.is_none() {
            self.missing("outline", 1);
        }
    }

    /// Files the holes by what is plated, cut and closed.
    fn holes(&mut self) {
        let measured = self.measured;
        for (bore, copper) in measured.bores.iter().zip(&self.plated.holes) {
            let wall = measured.wall(bore);
            self.cut(bore.span, wall.outer);
            if measured.hole_plating(bore) != Some(false) {
                self.interconnect(kind(measured, bore), copper.wall);
            }
            let protection = bore.protection;
            if protection.capped {
                self.interconnect(InterconnectKind::Cap, copper.cap);
            }
            if !protection.filled {
                self.missing("plug", usize::from(protection.plugged.contains(&true)));
                continue;
            }
            let key = (bore.span, protection.capped);
            let is_same = |f: &Filling| (f.span, f.is_capped) == key;
            let new = || Filling {
                span: bore.span,
                is_capped: protection.capped,
                count: 0,
                is_unknown: false,
                inner: Region::default(),
                is_counted: false,
            };
            if let Some(filling) = row_of(&mut self.fillings, is_same, new) {
                filling.count += 1;
                filling.is_unknown |= wall.inner.is_none();
                filling.inner.add(wall.inner.unwrap_or_default());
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

    fn cut(&mut self, span: LayerSpan, area: Region) {
        if let Some((_, cut)) = self.cuts.iter_mut().find(|(s, _)| *s == span) {
            cut.add(area);
        } else {
            self.cuts.push((span, area));
        }
    }

    /// The copper on plated edges. It lies inside the outline and takes the place of what is there.
    fn edges(&mut self) {
        let edges = self.measured.source.plated_edges.iter();
        for ((edge, band), copper) in edges.zip(&self.plated.bands).zip(&self.plated.edges) {
            self.cut(edge.span, band.clone());
            self.interconnect(InterconnectKind::Edge, *copper);
        }
    }

    fn moments(&self, region: &Region) -> Moments {
        region.merged().moments(self.plated.origin)
    }

    /// The board of a section without the holes of these spans.
    fn drilled(&self, section: &Section, spans: &[bool]) -> Option<Moments> {
        let mut cut = Region::default();
        for ((_, area), _) in self.cuts.iter().zip(spans).filter(|(_, passes)| **passes) {
            cut.add(area.clone());
        }
        let area = section.area.clone()?;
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
            let passes: Vec<bool> = self.cuts.iter().map(|(s, _)| slab.is_passed(*s)).collect();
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

    /// Solder mask, coverlay and silkscreen. They have an area only where a layer of the artwork stands for them.
    fn coating(
        &self,
        slab: &Slab<'_>,
        (section, slabs): (&Section, &[Slab<'_>]),
        is_uniform: bool,
    ) -> Option<Moments> {
        let measured = self.measured;
        let area = section.area.as_ref()?;
        let region = match slab.entry.layer? {
            Layer::SolderMask(side) => {
                let is_outer = slabs
                    .iter()
                    .any(|s| s.entry.layer == Some(outer_layer(side)));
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
            layer @ Layer::Silkscreen(side) => {
                let ink = measured.turned(layer, measured.artwork(layer))?;
                ink.within(&measured.face(side)?).within(area)
            }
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
            figures,
        });
    }

    /// What fills the holes of a section, between their caps.
    fn fill_holes(&mut self, section: &Section, slabs: &[Slab<'_>]) {
        let plating = self.measured.source.plating;
        let cap = plating.cap.filter(|&t| t > 0).map(|t| t as f64 / 1e6);
        let mut unknown = 0;
        for filling in &mut self.fillings {
            let is_new = !filling.is_counted;
            let area = section.clip(&filling.inner);
            if area.is_empty() && !(filling.is_unknown && is_new) {
                continue;
            }
            filling.is_counted = true;
            let ends = hole_faces(slabs, filling.span).filter(|_| !filling.is_unknown);
            let inside = match (ends, filling.is_capped, cap) {
                (Some(ends), false, _) => Some(ends),
                (Some([low, high]), true, Some(t)) => Some([low + t, high - t]),
                _ => None,
            };
            let inside = inside.filter(|[low, high]| low < high);
            if inside.is_none() && is_new {
                unknown += filling.count;
            }
            let substance = match plating.fill {
                Some(HoleFill::Insulating) => "insulating",
                Some(HoleFill::Conductive) => "conductive",
                None => "",
            };
            let flat = area.merged().moments(self.plated.origin);
            self.pieces.push(Piece {
                part: MassPart::HoleFill,
                substance: substance.to_owned(),
                has_area: false,
                area: None,
                solid: inside.map(|z| Solid::prism(flat, z)),
                is_placed: true,
                figures: Figures::default(),
            });
        }
        self.missing("fill", unknown);
    }

    /// The finish on the exposed copper of each side, where the source names one.
    fn surface_finish(&mut self) {
        let board = self.measured.source;
        for side in [Side::Top, Side::Bottom] {
            let Some(finish) = &board.finish_layers[side as usize] else {
                continue;
            };
            let layer = outer_layer(side);
            let copper = self.measured.copper_area(layer);
            let open = copper.and(self.measured.exposed(side));
            let area = open.map(|open| open.moments(self.plated.origin).area);
            let thickness = finish.thickness.filter(|&t| t > 0).map(|t| t as f64 / 1e6);
            self.out.layers.push(LayerMass {
                layer: Some(layer),
                name: finish.name.clone(),
                part: MassPart::SurfaceFinish,
                substance: finish.material.clone(),
                thickness_um: thickness.map(|t| t * 1e3),
                area_mm2: area,
                volume_mm3: area.zip(thickness).map(|(a, t)| a * t),
                ..LayerMass::default()
            });
            self.pieces.push(Piece {
                part: MassPart::SurfaceFinish,
                substance: finish.material.clone(),
                has_area: true,
                area,
                solid: area.zip(thickness).map(|(area, t)| {
                    let flat = Moments {
                        area,
                        ..Moments::default()
                    };
                    Solid::prism(flat, [0.0, t])
                }),
                is_placed: false,
                figures: Figures::default(),
            });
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
            row.area_mm2 = areas.sum::<Option<f64>>().filter(|_| has_layers);
        }
        self.out.materials = rows.into_values().collect();
    }

    fn finish(mut self) -> MassStatistics {
        let layers = self.pieces.iter().filter(|p| p.part == MassPart::Copper);
        let layers = layers
            .map(|p| p.solid.map(|s| s.volume))
            .sum::<Option<f64>>();
        let has_stack = !self.missing.contains_key("stack-up");
        let is_listed = has_stack && !self.missing.contains_key("copper-layer");
        self.interconnects();
        self.materials();
        let counted = || self.pieces.iter().filter(|p| p.part.is_counted());
        let (mut volume, mut open, mut cold) = (0.0, 0.0, 0.0);
        let (mut mass, mut heat) = (Solid::default(), 0.0);
        let (mut by_copper, mut by_dielectric) = (0.0, 0.0);
        let (mut is_complete, mut is_placed) = (is_listed, true);
        let mut is_estimated = false;
        for piece in counted() {
            let Some(solid) = &piece.solid else {
                is_complete = false;
                continue;
            };
            volume += solid.volume;
            if let Some((density, from)) = piece.figures.density {
                let grams = solid.volume * density * 1e-3;
                mass.add(solid, density * 1e-3);
                heat += grams * piece.figures.specific_heat.unwrap_or(0.0);
                is_placed &= piece.is_placed;
                is_estimated |= from == DensitySource::Typical;
                match piece.part {
                    MassPart::Copper => by_copper += grams,
                    MassPart::Dielectric | MassPart::Adhesive | MassPart::GapFill => {
                        by_dielectric += grams;
                    }
                    _ => {}
                }
            } else {
                open += solid.volume;
            }
            if piece.figures.specific_heat.is_none() {
                cold += solid.volume;
            }
        }
        // A plug of unknown depth is a part of unknown volume.
        is_complete &= !self.missing.contains_key("plug") && self.measured.board.is_some();
        let is_dense = is_complete && open <= volume * 1e-12 && mass.volume > 0.0;
        let whole = is_dense.then(|| self.properties(&mass, is_placed));
        let known = (mass.volume > 0.0).then(|| self.properties(&mass, is_placed));
        let share = |part: f64| VolumeShare {
            volume_mm3: part,
            percent: percent(part, volume),
        };
        let plated = self.out.interconnects.iter().map(|i| i.volume_mm3);
        let plated = plated.sum::<Option<f64>>().filter(|_| is_listed);
        let layers = layers.filter(|_| is_listed);
        let copper = self.out.materials.iter();
        let copper = copper.filter(|m| m.part == MassPart::Copper);
        let copper_g = copper.map(|m| m.mass_g).sum::<Option<f64>>();
        let copper = CopperMass {
            layers_mm3: layers,
            interconnects_mm3: plated,
            volume_mm3: layers.zip(plated).map(|(a, b)| a + b),
            mass_g: copper_g.filter(|_| is_listed),
        };
        let mass_share = |part| whole.as_ref().and_then(|w| percent(part, w.mass_g));
        let notes = self.notes(open > volume * 1e-12, cold > volume * 1e-12);
        MassStatistics {
            copper,
            volume_mm3: is_complete.then_some(volume),
            known_volume_mm3: volume,
            copper_mass_percent: mass_share(by_copper),
            dielectric_mass_percent: mass_share(by_dielectric),
            heat_capacity_j_k: (is_dense && cold <= volume * 1e-12).then_some(heat),
            known_heat_capacity_j_k: heat,
            without_density: share(open),
            without_specific_heat: share(cold),
            is_estimated,
            whole,
            known,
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
        "cap" => "The thickness of the copper over a capped hole is unknown.",
        "fill" => "The room in a filled hole is unknown.",
        "plug" => "The depth of a plug in a hole is unknown.",
        "density" => "Materials without a density have no mass.",
        "specific-heat" => "Materials without a specific heat have no heat capacity.",
        "gap-fill" => {
            "What fills the space beside inner copper is counted by itself: its share of glass and resin is unknown."
        }
        _ => "Silkscreen and surface finish are in no total.",
    }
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
    let is_body = |s: &&Slab<'_>| s.entry.material.structural();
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
    let by_span = |kind| match kind {
        ViaKind::Through => InterconnectKind::ThroughVia,
        ViaKind::Blind => InterconnectKind::BlindVia,
        ViaKind::Buried => InterconnectKind::BuriedVia,
        ViaKind::Micro => InterconnectKind::Microvia,
    };
    let board = measured.source;
    match bore.owner {
        Owner::Pad(_) => return InterconnectKind::ComponentHole,
        Owner::Via(i) => {
            if let Some(via) = board.vias.get(i) {
                return by_span(board.via_kind(via));
            }
        }
        _ => {}
    }
    let function = measured.hole_record(bore.owner).and_then(|r| r.function);
    match function {
        Some(HoleFunction::Microvia) => InterconnectKind::Microvia,
        Some(HoleFunction::Via) => by_span(ViaKind::of_span(bore.span)),
        Some(HoleFunction::Component | HoleFunction::PressFit) => InterconnectKind::ComponentHole,
        // Only a via ends inside the board.
        None if bore.span != LayerSpan::THROUGH => by_span(ViaKind::of_span(bore.span)),
        _ => InterconnectKind::OtherHole,
    }
}
