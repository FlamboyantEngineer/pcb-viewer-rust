//! The layers a board is built from, as a list that can be edited and written back.
//!
//! [`Board::stackup`] is what a reader found. [`Board::stack`] gives the same as a [`Stackup`]: with the finish,
//! the plating and the via spans, and with the origin of each layer, so that a writer can tell a layer
//! that was changed from a new one.

use std::borrow::Cow;
use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::board::{Board, Plating, Via, ViaProtection};
use crate::geometry::{Color, Coord};
use crate::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};

/// How a dielectric layer comes to the press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DielectricKind {
    /// Cured laminate.
    Core,
    /// Sheets that cure in the press and bond their neighbours.
    Prepreg,
}

/// How the permittivity follows the frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DielectricModel {
    /// The same at every frequency.
    Constant,
    /// The wideband Debye model of Djordjevic and Sarkar.
    DjordjevicSarkar,
}

/// Figures of a material beside its permittivity and loss tangent. `None` is unknown.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct MaterialProperties {
    /// Who makes it.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub manufacturer: Option<String>,
    /// A remark of the source.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub description: Option<String>,
    /// Glass styles and plies, such as `2-7628/2116`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub construction: Option<String>,
    /// How a foil is made, such as `ED` or `RA`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub process: Option<String>,
    /// Flammability rating, such as `V-0`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub flammability: Option<String>,
    /// Resin content, percent by weight.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub resin_percent: Option<f64>,
    /// The frequency that the permittivity and the loss tangent hold for, hertz.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub frequency_hz: Option<f64>,
    /// How the permittivity follows the frequency.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub dielectric_model: Option<DielectricModel>,
    /// Volume resistivity, ohm metres.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub resistivity_ohm_m: Option<f64>,
    /// Dielectric strength through the layer, kilovolts per millimetre.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub strength_kv_mm: Option<f64>,
    /// Glass transition temperature, degrees Celsius.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub glass_transition_c: Option<f64>,
    /// Decomposition temperature, degrees Celsius.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub decomposition_c: Option<f64>,
    /// Thermal conductivity through the layer, watts per metre kelvin.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub conductivity_w_mk: Option<f64>,
    /// Thermal expansion in the plane, parts per million per kelvin.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub expansion_xy_ppm: Option<f64>,
    /// Thermal expansion through the layer below the glass transition, parts per million per kelvin.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub expansion_z_ppm: Option<f64>,
    /// Density, grams per cubic centimetre.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub density_g_cm3: Option<f64>,
    /// Young's modulus in the plane, gigapascals.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub modulus_gpa: Option<f64>,
    /// Poisson's ratio in the plane.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub poisson: Option<f64>,
    /// Tensile strength in the plane, megapascals.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub tensile_mpa: Option<f64>,
    /// Water absorption, percent by weight.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub moisture_percent: Option<f64>,
    /// What else the source says, by its own names.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "BTreeMap::is_empty"))]
    pub other: BTreeMap<String, String>,
}

impl MaterialProperties {
    /// These figures, and those of `other` where one is missing.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        let mut rest = other.other;
        rest.extend(self.other);
        Self {
            manufacturer: self.manufacturer.or(other.manufacturer),
            description: self.description.or(other.description),
            construction: self.construction.or(other.construction),
            process: self.process.or(other.process),
            flammability: self.flammability.or(other.flammability),
            resin_percent: self.resin_percent.or(other.resin_percent),
            frequency_hz: self.frequency_hz.or(other.frequency_hz),
            dielectric_model: self.dielectric_model.or(other.dielectric_model),
            resistivity_ohm_m: self.resistivity_ohm_m.or(other.resistivity_ohm_m),
            strength_kv_mm: self.strength_kv_mm.or(other.strength_kv_mm),
            glass_transition_c: self.glass_transition_c.or(other.glass_transition_c),
            decomposition_c: self.decomposition_c.or(other.decomposition_c),
            conductivity_w_mk: self.conductivity_w_mk.or(other.conductivity_w_mk),
            expansion_xy_ppm: self.expansion_xy_ppm.or(other.expansion_xy_ppm),
            expansion_z_ppm: self.expansion_z_ppm.or(other.expansion_z_ppm),
            density_g_cm3: self.density_g_cm3.or(other.density_g_cm3),
            modulus_gpa: self.modulus_gpa.or(other.modulus_gpa),
            poisson: self.poisson.or(other.poisson),
            tensile_mpa: self.tensile_mpa.or(other.tensile_mpa),
            moisture_percent: self.moisture_percent.or(other.moisture_percent),
            other: rest,
        }
    }

    /// Whether nothing is known.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The numeric figures that are known: name, value and unit, for a table.
    pub fn figures(&self) -> Vec<(&'static str, f64, &'static str)> {
        [
            ("Resin content", self.resin_percent, "%"),
            ("Frequency", self.frequency_hz.map(|f| f / 1e9), "GHz"),
            ("Resistivity", self.resistivity_ohm_m, "Ω·m"),
            ("Dielectric strength", self.strength_kv_mm, "kV/mm"),
            ("Glass transition", self.glass_transition_c, "°C"),
            ("Decomposition", self.decomposition_c, "°C"),
            ("Thermal conductivity", self.conductivity_w_mk, "W/m·K"),
            ("Expansion in plane", self.expansion_xy_ppm, "ppm/K"),
            ("Expansion in Z", self.expansion_z_ppm, "ppm/K"),
            ("Density", self.density_g_cm3, "g/cm³"),
            ("Young's modulus", self.modulus_gpa, "GPa"),
            ("Poisson's ratio", self.poisson, ""),
            ("Tensile strength", self.tensile_mpa, "MPa"),
            ("Water absorption", self.moisture_percent, "%"),
        ]
        .into_iter()
        .filter_map(|(name, value, unit)| Some((name, value?, unit)))
        .collect()
    }
}

/// A material with its figures, for what a design file leaves out. [`known_materials`] has published ones, and a program
/// can keep others.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct KnownMaterial {
    /// Its name.
    pub name: Cow<'static, str>,
    /// Where the figures come from.
    pub source: Cow<'static, str>,
    /// Relative permittivity.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub dielectric_constant: Option<f64>,
    /// Loss tangent.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub loss_tangent: Option<f64>,
    /// The other figures.
    pub properties: MaterialProperties,
}

/// The materials this crate has figures for.
pub fn known_materials() -> Vec<KnownMaterial> {
    let ppm = |xy, z| (Some(xy), Some(z));
    let laminate = |name, source, er, df, properties| KnownMaterial {
        name: Cow::Borrowed(name),
        source: Cow::Borrowed(source),
        dielectric_constant: Some(er),
        loss_tangent: Some(df),
        properties,
    };
    let copper_expansion = ppm(17.0, 17.0);
    let fr4 = ppm(14.0, 70.0);
    let isola = ppm(13.5, 45.0);
    let ro4003 = ppm(12.5, 46.0);
    let ro4350 = ppm(11.0, 32.0);
    vec![
        KnownMaterial {
            name: Cow::Borrowed("Copper"),
            source: Cow::Borrowed("Annealed copper at 20 °C"),
            dielectric_constant: None,
            loss_tangent: None,
            properties: MaterialProperties {
                resistivity_ohm_m: Some(1.724e-8),
                conductivity_w_mk: Some(390.0),
                expansion_xy_ppm: copper_expansion.0,
                expansion_z_ppm: copper_expansion.1,
                density_g_cm3: Some(8.93),
                modulus_gpa: Some(117.0),
                poisson: Some(0.34),
                ..MaterialProperties::default()
            },
        },
        laminate(
            "FR-4",
            "Typical glass and epoxy laminate; grades differ",
            4.5,
            0.02,
            MaterialProperties {
                flammability: Some("V-0".to_owned()),
                glass_transition_c: Some(135.0),
                conductivity_w_mk: Some(0.29),
                expansion_xy_ppm: fr4.0,
                expansion_z_ppm: fr4.1,
                density_g_cm3: Some(1.85),
                modulus_gpa: Some(22.0),
                poisson: Some(0.13),
                ..MaterialProperties::default()
            },
        ),
        laminate(
            "370HR",
            "Isola data sheet, revision C, 1 GHz",
            4.17,
            0.0161,
            MaterialProperties {
                manufacturer: Some("Isola".to_owned()),
                flammability: Some("V-0".to_owned()),
                frequency_hz: Some(1e9),
                strength_kv_mm: Some(54.0),
                glass_transition_c: Some(180.0),
                decomposition_c: Some(340.0),
                conductivity_w_mk: Some(0.4),
                expansion_xy_ppm: isola.0,
                expansion_z_ppm: isola.1,
                // 3744 and 3178 ksi along and across the glass.
                modulus_gpa: Some(23.9),
                poisson: Some(0.174),
                moisture_percent: Some(0.15),
                ..MaterialProperties::default()
            },
        ),
        laminate(
            "RO4003C",
            "Rogers RO4000 data sheet, 10 GHz",
            3.38,
            0.0027,
            MaterialProperties {
                manufacturer: Some("Rogers".to_owned()),
                frequency_hz: Some(1e10),
                resistivity_ohm_m: Some(1.7e14),
                strength_kv_mm: Some(31.2),
                // The data sheet says "more than".
                glass_transition_c: Some(280.0),
                decomposition_c: Some(425.0),
                conductivity_w_mk: Some(0.71),
                expansion_xy_ppm: ro4003.0,
                expansion_z_ppm: ro4003.1,
                density_g_cm3: Some(1.79),
                modulus_gpa: Some(19.6),
                moisture_percent: Some(0.06),
                ..MaterialProperties::default()
            },
        ),
        laminate(
            "RO4350B",
            "Rogers RO4000 data sheet, 10 GHz",
            3.48,
            0.0037,
            MaterialProperties {
                manufacturer: Some("Rogers".to_owned()),
                flammability: Some("V-0".to_owned()),
                frequency_hz: Some(1e10),
                resistivity_ohm_m: Some(1.2e14),
                strength_kv_mm: Some(31.2),
                glass_transition_c: Some(280.0),
                decomposition_c: Some(390.0),
                conductivity_w_mk: Some(0.69),
                expansion_xy_ppm: ro4350.0,
                expansion_z_ppm: ro4350.1,
                density_g_cm3: Some(1.86),
                modulus_gpa: Some(15.5),
                moisture_percent: Some(0.06),
                ..MaterialProperties::default()
            },
        ),
        laminate(
            "Kapton HN",
            "DuPont data sheet, 25 µm film, 1 kHz",
            3.4,
            0.0018,
            MaterialProperties {
                manufacturer: Some("DuPont".to_owned()),
                frequency_hz: Some(1e3),
                resistivity_ohm_m: Some(1.5e15),
                strength_kv_mm: Some(303.0),
                glass_transition_c: Some(360.0),
                conductivity_w_mk: Some(0.12),
                expansion_xy_ppm: Some(20.0),
                density_g_cm3: Some(1.42),
                modulus_gpa: Some(2.5),
                poisson: Some(0.34),
                tensile_mpa: Some(231.0),
                ..MaterialProperties::default()
            },
        ),
    ]
}

/// The letters and digits of a name, by which materials are told apart.
fn plain(name: &str) -> String {
    let kept = name.chars().filter(|c| c.is_alphanumeric());
    kept.collect::<String>().to_lowercase()
}

impl StackEntry {
    /// Published figures for the material of this layer, found by its name; copper needs none. These are figures of
    /// the material and not of the design: show them as such.
    pub fn known_material(&self) -> Option<KnownMaterial> {
        let text = plain(&self.substance);
        known_materials().into_iter().find(|m| {
            if self.material == StackMaterial::Copper || m.name == "Copper" {
                return self.material == StackMaterial::Copper && m.name == "Copper";
            }
            let name = plain(&m.name);
            // `FR4` is a family, and `FR408` or `FR4 high Tg` are other members of it.
            if name == "fr4" {
                text == name
            } else {
                text.contains(&name)
            }
        })
    }

    /// The figures of the material this layer names: those of `own`, which are found by their whole name, and where they
    /// leave a gap the published ones of [`Self::known_material`].
    pub fn material_among(&self, own: &[KnownMaterial]) -> Option<KnownMaterial> {
        let published = self.known_material();
        let text = plain(&self.substance);
        let named = |m: &&KnownMaterial| !text.is_empty() && plain(&m.name) == text;
        let copper = self.material == StackMaterial::Copper;
        let Some(own) = own.iter().find(named).filter(|_| !copper).cloned() else {
            return published;
        };
        let gaps = published.unwrap_or_default();
        Some(KnownMaterial {
            dielectric_constant: own.dielectric_constant.or(gaps.dielectric_constant),
            loss_tangent: own.loss_tangent.or(gaps.loss_tangent),
            properties: own.properties.or(gaps.properties),
            ..own
        })
    }

    /// The weight of a copper foil, ounces per square foot. One ounce is 34.8 µm.
    pub fn copper_ounces(&self) -> Option<f64> {
        let foil = self.material == StackMaterial::Copper && self.thickness > 0;
        foil.then(|| self.thickness as f64 / 34_800.0)
    }
}

/// The finish on the bare copper of one side.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct SurfaceFinish {
    /// The process, such as `ENIG` or `HASL`.
    pub name: String,
    /// What it is made of, such as `PbSn`.
    pub material: String,
    /// Thickness, when the source has it.
    pub thickness: Option<Coord>,
    /// Display color.
    pub color: Option<Color>,
}

/// What a surface finish looks like, by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FinishKind {
    /// Gold over nickel, such as ENIG.
    Gold,
    /// Solder, tin or silver: a bright grey.
    Tin,
    /// Bare copper, or copper under a clear coat as OSP.
    Copper,
    /// Nothing in the name says it.
    Unknown,
}

impl FinishKind {
    /// The kind that a name such as `ENIG`, `Lead-free HASL` or `Immersion tin` stands for, whatever the case.
    /// Short names count as whole words only: `phosphorus` is not OSP.
    pub fn of(name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        let words: Vec<&str> = name
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let has = |known: &[&str]| words.iter().any(|w| known.contains(w));
        let is_bare = matches!(words[..], ["copper" | "cu"])
            || (words.array_windows::<2>()).any(|w| matches!(w, ["bare", "copper" | "cu"]));
        let is_part = |known: &[&str]| known.iter().any(|k| name.contains(k));
        if is_part(&["hasl", "hot air", "silver"]) || has(&["tin", "sn", "hal", "snpb"]) {
            Self::Tin
        } else if is_bare || has(&["osp"]) {
            Self::Copper
        } else if is_part(&["gold", "enig", "enepig"]) {
            Self::Gold
        } else {
            Self::Unknown
        }
    }
}

impl SurfaceFinish {
    /// What it looks like, by its name. [`Self::color`] says more where the source has it.
    pub fn kind(&self) -> FinishKind {
        FinishKind::of(&self.name)
    }
}

#[cfg(feature = "serde")]
pub(crate) fn no_finish(finish: &[Option<SurfaceFinish>; 2]) -> bool {
    finish.iter().all(Option::is_none)
}

/// Contacts on the edge of the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum EdgeConnector {
    /// None.
    #[default]
    None,
    /// With a square edge.
    Plain,
    /// With a bevelled edge.
    Bevelled,
}

/// What else the source says about how a board is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct BuildOptions {
    /// The dielectrics have to be kept for controlled impedance (KiCad `dielectric_constraints`).
    pub impedance_controlled: bool,
    /// Contacts on the edge.
    pub edge_connector: EdgeConnector,
    /// The edge is plated somewhere.
    pub edge_plating: bool,
}

impl BuildOptions {
    /// Whether the source sets none of it.
    pub fn is_unset(&self) -> bool {
        *self == Self::default()
    }
}

/// How far a via goes, and how it is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ViaKind {
    /// From the top to the bottom.
    Through,
    /// From one side to an inner layer.
    Blind,
    /// Between inner layers.
    Buried,
    /// A small and shallow hole, as a laser drills it.
    Micro,
}

impl ViaKind {
    /// The word for it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Through => "Through",
            Self::Blind => "Blind",
            Self::Buried => "Buried",
            Self::Micro => "Micro",
        }
    }

    /// The kind that follows from the ends alone.
    pub fn of_span(span: LayerSpan) -> Self {
        let outer = |l: Layer| l == Layer::TOP_COPPER || l == Layer::BOTTOM_COPPER;
        match (outer(span.from), outer(span.to)) {
            (true, true) if span.from != span.to => Self::Through,
            (false, false) => Self::Buried,
            _ => Self::Blind,
        }
    }
}

/// A span that the source allows vias to have.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ViaSpan {
    /// Name in the source, such as `Thru 1:4`.
    pub name: String,
    /// The copper layers it joins.
    pub span: LayerSpan,
    /// How it is made.
    pub kind: ViaKind,
}

/// Vias of one make on a board.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct ViaType {
    /// How far it goes and how it is made.
    pub kind: ViaKind,
    /// The copper layers it joins.
    pub span: LayerSpan,
    /// Hole diameter; 0 for a span that is allowed and not used.
    pub drill: Coord,
    /// Copper diameter.
    pub diameter: Coord,
    /// What closes the hole.
    pub protection: ViaProtection,
    /// Whether solder mask covers it, on top and at the bottom.
    pub tented: [bool; 2],
    /// How many of them the board has.
    pub count: usize,
    /// One of them, by index in [`Board::vias`].
    pub example: Option<usize>,
}

/// One layer of a [`Stackup`].
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct StackLayer {
    /// Which layer of the board's own [`Board::stack`] this is, or was before a change. `None` for a new one.
    pub was: Option<usize>,
    /// The layer.
    pub entry: StackEntry,
}

/// The build of a board, from top to bottom.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Stackup {
    /// The layers, from top to bottom.
    pub layers: Vec<StackLayer>,
    /// The finish on top and at the bottom.
    pub finish: [Option<SurfaceFinish>; 2],
    /// Thickness of plated copper.
    pub plating: Plating,
    /// Other facts.
    pub build: BuildOptions,
    /// The spans that vias can have, where the source lists them.
    pub via_spans: Vec<ViaSpan>,
    /// The file has no stack-up, and this is the usual one for its thickness and number of layers.
    pub assumed: bool,
}

/// The largest thickness that makes sense for one layer. What is thicker comes from a mix-up of units.
const THICKEST: Coord = 10_000_000;

/// The most copper layers that KiCad and Altium have.
const MOST_COPPER: usize = 32;

/// Something about a stack-up that is wrong or worth a look.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct StackIssue {
    /// It cannot be built or written like this. Otherwise it only deserves a look.
    pub error: bool,
    /// The layer, by index.
    pub layer: Option<usize>,
    /// What it is.
    pub text: String,
}

fn coating(material: StackMaterial) -> bool {
    matches!(
        material,
        StackMaterial::SolderMask
            | StackMaterial::Coverlay
            | StackMaterial::Silkscreen
            | StackMaterial::SolderPaste
    )
}

impl Stackup {
    /// The usual build of a rigid FR-4 board: 35 µm copper, 10 µm solder mask, and cores and prepregs of one
    /// thickness in turn that make up the rest.
    pub fn standard(copper_layers: usize, thickness: Coord) -> Self {
        const FOIL: Coord = 35_000;
        const MASK: Coord = 10_000;
        let count = copper_layers.clamp(1, MOST_COPPER);
        let gaps = (count - 1).max(1) as Coord;
        let rest = thickness - FOIL * count as Coord - 2 * MASK;
        // A board that is thinner than its copper keeps a film between the foils.
        let rest = rest.max(gaps * 50_000);
        let row = |material, layer, thickness, name: &str| StackEntry {
            layer,
            material,
            thickness,
            name: name.to_owned(),
            ..StackEntry::default()
        };
        let mut entries = vec![
            row(
                StackMaterial::Silkscreen,
                Some(Layer::Silkscreen(Side::Top)),
                0,
                "Top silkscreen",
            ),
            row(
                StackMaterial::SolderMask,
                Some(Layer::SolderMask(Side::Top)),
                MASK,
                "Top solder mask",
            ),
        ];
        let dielectric = |i: Coord| {
            // The outer gaps of a multilayer board are prepreg, and a two-layer board is one core.
            let core = gaps == 1 || i % 2 == 1;
            // The last one takes what the division leaves over.
            let left = if i == gaps - 1 { rest % gaps } else { 0 };
            StackEntry {
                kind: Some(if core {
                    DielectricKind::Core
                } else {
                    DielectricKind::Prepreg
                }),
                substance: "FR4".to_owned(),
                dielectric_constant: Some(4.5),
                loss_tangent: Some(0.02),
                ..row(
                    StackMaterial::Dielectric,
                    None,
                    rest / gaps + left,
                    &format!("Dielectric {}", i + 1),
                )
            }
        };
        for i in 0..count {
            let layer = copper_at(i, count);
            entries.push(row(StackMaterial::Copper, Some(layer), FOIL, &layer.key()));
            if (i as Coord) < gaps {
                entries.push(dielectric(i as Coord));
            }
        }
        entries.push(row(
            StackMaterial::SolderMask,
            Some(Layer::SolderMask(Side::Bottom)),
            MASK,
            "Bottom solder mask",
        ));
        entries.push(row(
            StackMaterial::Silkscreen,
            Some(Layer::Silkscreen(Side::Bottom)),
            0,
            "Bottom silkscreen",
        ));
        let layers = entries.into_iter().enumerate();
        Self {
            layers: layers
                .map(|(i, entry)| StackLayer {
                    was: Some(i),
                    entry,
                })
                .collect(),
            assumed: true,
            ..Self::default()
        }
    }

    /// The finished thickness, counted as [`Board::thickness`].
    pub fn thickness(&self) -> Coord {
        let counted = self.layers.iter().filter(|l| {
            let m = l.entry.material;
            m.structural() || m == StackMaterial::SolderMask
        });
        counted.map(|l| l.entry.thickness).sum()
    }

    /// The indices of the copper layers, from the top.
    pub fn copper(&self) -> Vec<usize> {
        let copper = |i: &usize| self.layers[*i].entry.material == StackMaterial::Copper;
        (0..self.layers.len()).filter(copper).collect()
    }

    /// Gives the copper layers their numbers again, from the top, after one was added or removed.
    pub fn renumber(&mut self) {
        let copper = self.copper();
        for (n, &i) in copper.iter().enumerate() {
            self.layers[i].entry.layer = Some(copper_at(n, copper.len()));
        }
    }

    /// The first and last copper layer, by index.
    fn outer(&self) -> Option<(usize, usize)> {
        let copper = self.copper();
        Some((*copper.first()?, *copper.last()?))
    }

    /// Looks for what cannot be built and for what is unusual.
    pub fn issues(&self) -> Vec<StackIssue> {
        let mut out = Vec::new();
        let mut add = |error, layer, text: String| out.push(StackIssue { error, layer, text });
        let copper = self.copper();
        for (i, layer) in self.layers.iter().enumerate() {
            let e = &layer.entry;
            let name = if e.name.is_empty() {
                format!("Layer {}", i + 1)
            } else {
                e.name.clone()
            };
            if e.thickness < 0 || (e.material.structural() && e.thickness == 0) {
                add(true, Some(i), format!("{name} needs a thickness"));
            } else if e.thickness > THICKEST {
                add(true, Some(i), format!("{name} is thicker than 10 mm"));
            }
            let er = e.dielectric_constant;
            if er.is_some_and(|v| !(1.0..=1000.0).contains(&v)) {
                add(
                    true,
                    Some(i),
                    format!("{name}: a permittivity is at least 1"),
                );
            }
            if e.loss_tangent.is_some_and(|v| !(0.0..=1.0).contains(&v)) {
                add(
                    true,
                    Some(i),
                    format!("{name}: a loss tangent is between 0 and 1"),
                );
            }
            if e.properties
                .figures()
                .iter()
                .any(|(_, v, _)| !v.is_finite())
            {
                add(
                    true,
                    Some(i),
                    format!("{name} has a figure that is not a number"),
                );
            }
            if coating(e.material)
                && let Some((first, last)) = self.outer()
                && (first..=last).contains(&i)
            {
                add(
                    true,
                    Some(i),
                    format!("{name} is a coating between copper layers"),
                );
            }
        }
        for pair in copper.windows(2) {
            let between = &self.layers[pair[0] + 1..pair[1]];
            let insulated = between.iter().any(|l| {
                l.entry.material.structural() && l.entry.material != StackMaterial::Copper
            });
            if !insulated {
                let text = format!(
                    "Nothing insulates {} from {}",
                    self.layers[pair[0]].entry.name, self.layers[pair[1]].entry.name
                );
                add(true, Some(pair[1]), text);
            }
        }
        match copper.len() {
            0 => add(true, None, "There is no copper layer".to_owned()),
            1 => {}
            n if n > MOST_COPPER => {
                add(true, None, format!("{n} copper layers are more than 32"));
            }
            n if n % 2 == 1 => {
                add(false, None, format!("{n} copper layers are an odd number"));
            }
            _ => {}
        }
        if copper.len() > 2 && !self.symmetric() {
            let text = "The build is not symmetric about its middle, so the board can warp";
            add(false, None, text.to_owned());
        }
        out
    }

    /// Whether the layers from the top copper down are as thick, and of the same material, as those from the bottom up.
    pub fn symmetric(&self) -> bool {
        let Some((first, last)) = self.outer() else {
            return true;
        };
        let body = &self.layers[first..=last];
        let mut pairs = body.iter().zip(body.iter().rev());
        pairs.all(|(a, b)| {
            let (a, b) = (&a.entry, &b.entry);
            // Files in mil and in mm round differently.
            (a.thickness - b.thickness).abs() <= 1_000
                && a.material == b.material
                && a.kind == b.kind
        })
    }

    /// Whether `self` can take the place of `old`, the stack-up of the same board as it is now. Faults that `old` has
    /// already are none of the change.
    ///
    /// # Errors
    /// The faults, each as a sentence for the user.
    pub fn check_change(&self, old: &Stackup) -> Result<(), Vec<String>> {
        let known: Vec<String> = old.issues().into_iter().map(|i| i.text).collect();
        let issues = self.issues().into_iter();
        let mut out: Vec<String> = issues
            .filter(|i| i.error && !known.contains(&i.text))
            .map(|i| i.text)
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        for layer in &self.layers {
            let Some(was) = layer.was else { continue };
            let Some(before) = old.layers.get(was) else {
                out.push(format!("The board has no layer {was}"));
                continue;
            };
            if !seen.insert(was) {
                out.push(format!("{} is listed twice", before.entry.name));
            }
            let copper = |e: &StackEntry| e.material == StackMaterial::Copper;
            if copper(&before.entry) != copper(&layer.entry) {
                out.push(format!(
                    "{} cannot turn from copper into something else or back: add a new layer",
                    before.entry.name
                ));
            }
        }
        // The top and the bottom have fixed numbers in every tool, and pads belong to them.
        let ends = |s: &Stackup| {
            let ends = s.outer();
            ends.map(|(a, b)| (s.layers[a].was, s.layers[b].was))
        };
        if ends(self) != ends(old) {
            out.push("The top and the bottom copper layer have to stay the outer ones".to_owned());
        }
        if out.is_empty() { Ok(()) } else { Err(out) }
    }

    /// Where the copper layers of `old` go: pairs of the layer before and after. A layer that is gone has no second one.
    pub fn moved_copper(&self, old: &Stackup) -> Vec<(Layer, Option<Layer>)> {
        let now = self.copper();
        let before = old.copper();
        let place = |was: usize| {
            let at = now.iter().position(|&i| self.layers[i].was == Some(was));
            at.map(|n| copper_at(n, now.len()))
        };
        let pairs = before.iter().enumerate();
        pairs
            .map(|(n, &i)| (copper_at(n, before.len()), place(i)))
            .collect()
    }
}

/// Where a span goes when the copper layers move as [`Stackup::moved_copper`] says. `None` when an end of it is gone.
pub fn moved_span(moved: &[(Layer, Option<Layer>)], span: LayerSpan) -> Option<LayerSpan> {
    let place = |layer| {
        let found = moved.iter().find(|(from, _)| *from == layer);
        found.map_or(Some(layer), |(_, to)| *to)
    };
    Some(LayerSpan {
        from: place(span.from)?,
        to: place(span.to)?,
    })
}

/// The copper layer at a place from the top.
fn copper_at(place: usize, count: usize) -> Layer {
    if place == 0 {
        Layer::TOP_COPPER
    } else if place + 1 == count {
        Layer::BOTTOM_COPPER
    } else {
        Layer::Copper(place as u8)
    }
}

impl Board {
    /// The build of the board, to look at or to edit. Without a stack-up in the source it is
    /// [`Stackup::standard`] for its thickness.
    pub fn stack(&self) -> Stackup {
        let thickness = if self.thickness > 0 {
            self.thickness
        } else {
            crate::layer::DEFAULT_BOARD_THICKNESS
        };
        let foil = |e: &StackEntry| e.material == StackMaterial::Copper;
        let mut stack = if self.stackup.iter().any(foil) {
            let layers = self.stackup.iter().cloned().enumerate();
            Stackup {
                layers: layers
                    .map(|(i, entry)| StackLayer {
                        was: Some(i),
                        entry,
                    })
                    .collect(),
                ..Stackup::default()
            }
        } else {
            Stackup::standard(self.copper_layers().len(), thickness)
        };
        stack.finish = self.finish_layers.clone();
        // KiCad writes `None` for bare copper.
        let named = self.finish.as_ref();
        if let Some(name) = named.filter(|n| !n.eq_ignore_ascii_case("none")) {
            for side in &mut stack.finish {
                side.get_or_insert_with(|| SurfaceFinish {
                    name: name.clone(),
                    ..SurfaceFinish::default()
                });
            }
        }
        stack.plating = self.plating;
        stack.build = self.build;
        stack.via_spans.clone_from(&self.via_spans);
        stack
    }

    /// How many tracks, pads, zones, texts and drawings are on the copper layer `layer`, and how many vias end there.
    /// A layer can only be removed without them.
    pub fn items_on_copper(&self, layer: Layer) -> usize {
        let ends = |s: LayerSpan| s != LayerSpan::THROUGH && (s.from == layer || s.to == layer);
        self.tracks.iter().filter(|t| t.layer == layer).count()
            + self.zones.iter().filter(|z| z.layer == layer).count()
            + self.graphics.iter().filter(|g| g.layer == layer).count()
            + self.texts.iter().filter(|t| t.layer == layer).count()
            + self.vias.iter().filter(|v| ends(v.span)).count()
            + self
                .pads
                .iter()
                .filter_map(|p| p.copper)
                .filter(|s| ends(*s))
                .count()
    }

    /// The kind of a via. The source names a micro via only in its list of spans, so a hole of at most 0.15 mm counts as
    /// one too when what lies between its end layers is at most 0.25 mm thick and no thicker than the hole is wide:
    /// the limits of depth and aspect ratio in IPC-T-50.
    pub fn via_kind(&self, via: &Via) -> ViaKind {
        let ends = |s: LayerSpan| (s.from.min(s.to), s.from.max(s.to));
        let listed = self
            .via_spans
            .iter()
            .any(|s| s.kind == ViaKind::Micro && ends(s.span) == ends(via.span));
        let row = |l: Layer| self.stackup.iter().position(|e| e.layer == Some(l));
        let depth = row(via.span.from).zip(row(via.span.to)).map(|(a, b)| {
            let between = self.stackup.iter().take(a.max(b)).skip(a.min(b) + 1);
            between.map(|e| e.thickness).sum::<Coord>()
        });
        let shallow = depth.is_some_and(|d| d <= 250_000.min(via.drill));
        let kind = ViaKind::of_span(via.span);
        if listed || (kind != ViaKind::Through && via.drill <= 150_000 && shallow) {
            ViaKind::Micro
        } else {
            kind
        }
    }

    /// The makes of vias on the board, the most common first, and then the spans that are allowed and not used.
    pub fn via_types(&self) -> Vec<ViaType> {
        let mut out: Vec<ViaType> = Vec::new();
        for (index, via) in self.vias.iter().enumerate() {
            let make = ViaType {
                kind: self.via_kind(via),
                span: via.span,
                drill: via.drill,
                diameter: via.diameter,
                protection: via.protection,
                tented: [via.tented(Side::Top), via.tented(Side::Bottom)],
                count: 1,
                example: Some(index),
            };
            let same = |t: &&mut ViaType| {
                let (count, example) = (t.count, t.example);
                **t == ViaType {
                    count,
                    example,
                    ..make.clone()
                }
            };
            match out.iter_mut().find(same) {
                Some(known) => known.count += 1,
                None => out.push(make),
            }
        }
        out.sort_by(|a, b| b.count.cmp(&a.count).then(a.kind.cmp(&b.kind)));
        for allowed in &self.via_spans {
            if !out.iter().any(|t| t.span == allowed.span) {
                out.push(ViaType {
                    kind: allowed.kind,
                    span: allowed.span,
                    drill: 0,
                    diameter: 0,
                    protection: ViaProtection::default(),
                    tented: [true; 2],
                    count: 0,
                    example: None,
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-BOARD-11.13
    #[test]
    fn a_finish_is_known_by_its_name() {
        for (name, kind) in [
            ("ENIG", FinishKind::Gold),
            ("Hard gold", FinishKind::Gold),
            ("ENEPIG", FinishKind::Gold),
            ("Lead-free HASL", FinishKind::Tin),
            ("Hot air levelled", FinishKind::Tin),
            ("Immersion Tin", FinishKind::Tin),
            ("Immersion silver", FinishKind::Tin),
            ("OSP", FinishKind::Copper),
            ("bare Cu", FinishKind::Copper),
            ("Copper", FinishKind::Copper),
            ("Nickel phosphorus", FinishKind::Unknown),
            ("Settings", FinishKind::Unknown),
            ("None", FinishKind::Unknown),
            ("", FinishKind::Unknown),
        ] {
            let finish = SurfaceFinish {
                name: name.to_owned(),
                ..SurfaceFinish::default()
            };
            assert_eq!(finish.kind(), kind, "{name}");
        }
    }
}
