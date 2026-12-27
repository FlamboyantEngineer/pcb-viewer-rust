//! What a file format can store of a stack-up. The crate that writes a format gives the [`StackupSupport`] of it.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::{BuildOptions, MaterialProperties, Plating, StackIssue, Stackup, SurfaceFinish};
use crate::layer::{StackEntry, StackMaterial};

/// One thing that a file can say about a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum LayerField {
    /// [`StackEntry::name`], as the user chose it.
    Name,
    /// [`StackEntry::thickness`].
    Thickness,
    /// [`StackEntry::thickness_locked`].
    ThicknessLocked,
    /// [`StackEntry::color`].
    Color,
    /// [`StackEntry::kind`].
    Kind,
    /// [`StackEntry::substance`].
    Substance,
    /// [`StackEntry::dielectric_constant`].
    DielectricConstant,
    /// [`StackEntry::loss_tangent`].
    LossTangent,
    /// [`MaterialProperties::manufacturer`].
    Manufacturer,
    /// [`MaterialProperties::description`].
    Description,
    /// [`MaterialProperties::construction`].
    Construction,
    /// [`MaterialProperties::process`].
    Process,
    /// [`MaterialProperties::flammability`].
    Flammability,
    /// [`MaterialProperties::resin_percent`].
    ResinPercent,
    /// [`MaterialProperties::frequency_hz`].
    FrequencyHz,
    /// [`MaterialProperties::dielectric_model`].
    DielectricModel,
    /// [`MaterialProperties::resistivity_ohm_m`].
    ResistivityOhmM,
    /// [`MaterialProperties::strength_kv_mm`].
    StrengthKvMm,
    /// [`MaterialProperties::glass_transition_c`].
    GlassTransitionC,
    /// [`MaterialProperties::decomposition_c`].
    DecompositionC,
    /// [`MaterialProperties::conductivity_w_mk`].
    ConductivityWMk,
    /// [`MaterialProperties::expansion_xy_ppm`].
    ExpansionXyPpm,
    /// [`MaterialProperties::expansion_z_ppm`].
    ExpansionZPpm,
    /// [`MaterialProperties::density_g_cm3`].
    DensityGCm3,
    /// [`MaterialProperties::modulus_gpa`].
    ModulusGpa,
    /// [`MaterialProperties::poisson`].
    Poisson,
    /// [`MaterialProperties::tensile_mpa`].
    TensileMpa,
    /// [`MaterialProperties::moisture_percent`].
    MoisturePercent,
    /// [`MaterialProperties::other`].
    Other,
}

/// What a file can say about the finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum FinishSupport {
    /// Nothing.
    Nothing,
    /// One name for both sides.
    Name,
    /// Each side with its name, material, thickness and color.
    Sides,
}

/// What a file format can store of a stack-up, so that an editor offers only that and tells what will be lost.
/// The spans of vias are not part of it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct StackupSupport {
    /// The most copper layers.
    pub most_copper: usize,
    /// The materials of which layers can be added and removed. Those of others are as the file has them.
    pub movable: &'static [StackMaterial],
    /// What it has for a copper layer.
    pub copper: &'static [LayerField],
    /// What it has for a core, a prepreg, an adhesive or a stiffener.
    pub dielectric: &'static [LayerField],
    /// What it has for solder mask and coverlay.
    pub mask: &'static [LayerField],
    /// What it has for silkscreen and solder paste.
    pub print: &'static [LayerField],
    /// What it has for the finish.
    pub finish: FinishSupport,
    /// The plating of hole walls.
    pub hole_plating: bool,
    /// The plating of caps and edges, and what fills the holes.
    pub other_plating: bool,
    /// The [`BuildOptions`].
    pub build: bool,
}

/// Why a layer has to stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum KeptLayer {
    /// The stack-up has no layer there.
    Missing,
    /// It is the top or the bottom copper layer, which pads belong to.
    OuterCopper,
    /// The file format has a layer of this material on every board.
    Coating,
}

impl std::fmt::Display for KeptLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "There is no such layer",
            Self::OuterCopper => "The outer copper layers stay",
            Self::Coating => "Coatings stay",
        })
    }
}

impl std::error::Error for KeptLayer {}

impl StackupSupport {
    /// A format that stores nothing, to name the rest from.
    pub const NOTHING: Self = Self {
        most_copper: 0,
        movable: &[],
        copper: &[],
        dielectric: &[],
        mask: &[],
        print: &[],
        finish: FinishSupport::Nothing,
        hole_plating: false,
        other_plating: false,
        build: false,
    };

    /// What it has for a layer of `material`.
    pub fn fields(&self, material: StackMaterial) -> &'static [LayerField] {
        match material {
            StackMaterial::Copper => self.copper,
            StackMaterial::Dielectric | StackMaterial::Adhesive | StackMaterial::Stiffener => {
                self.dielectric
            }
            StackMaterial::SolderMask | StackMaterial::Coverlay => self.mask,
            StackMaterial::Silkscreen | StackMaterial::SolderPaste => self.print,
        }
    }

    /// Whether the layer of `stack` at `at` can be taken out. What is on the copper is for the caller to look at, with
    /// [`crate::Board::items_on_copper`].
    ///
    /// # Errors
    /// Why it cannot.
    pub fn can_remove(&self, stack: &Stackup, at: usize) -> Result<(), KeptLayer> {
        let layer = stack.layers.get(at).ok_or(KeptLayer::Missing)?;
        if stack.outer().is_some_and(|(a, b)| at == a || at == b) {
            return Err(KeptLayer::OuterCopper);
        }
        // What was added can go again.
        if layer.was.is_some() && !self.movable.contains(&layer.entry.material) {
            return Err(KeptLayer::Coating);
        }
        Ok(())
    }

    /// The errors of `stack` that come from the format, beside those of [`Stackup::issues`].
    pub fn issues(&self, stack: &Stackup) -> Vec<StackIssue> {
        let copper = stack.copper().len();
        let many = copper > self.most_copper;
        many.then(|| StackIssue::too_many_copper(copper, self.most_copper))
            .into_iter()
            .collect()
    }

    /// The layer with only what the format can store of it. A layer without a name gets one of the format in the file.
    #[must_use]
    pub fn trimmed_layer(&self, entry: &StackEntry) -> StackEntry {
        let has = |field| self.fields(entry.material).contains(&field);
        let p = &entry.properties;
        let number = |field, value: Option<f64>| value.filter(|_| has(field));
        let word = |field, value: &Option<String>| value.clone().filter(|_| has(field));
        let text = |field, value: &str| if has(field) { value } else { "" }.to_owned();
        StackEntry {
            layer: entry.layer,
            material: entry.material,
            name: text(LayerField::Name, &entry.name),
            thickness: if has(LayerField::Thickness) {
                entry.thickness
            } else {
                0
            },
            thickness_locked: entry.thickness_locked && has(LayerField::ThicknessLocked),
            color: entry.color.filter(|_| has(LayerField::Color)),
            kind: entry.kind.filter(|_| has(LayerField::Kind)),
            substance: text(LayerField::Substance, &entry.substance),
            dielectric_constant: number(LayerField::DielectricConstant, entry.dielectric_constant),
            loss_tangent: number(LayerField::LossTangent, entry.loss_tangent),
            properties: MaterialProperties {
                manufacturer: word(LayerField::Manufacturer, &p.manufacturer),
                description: word(LayerField::Description, &p.description),
                construction: word(LayerField::Construction, &p.construction),
                process: word(LayerField::Process, &p.process),
                flammability: word(LayerField::Flammability, &p.flammability),
                resin_percent: number(LayerField::ResinPercent, p.resin_percent),
                frequency_hz: number(LayerField::FrequencyHz, p.frequency_hz),
                dielectric_model: p
                    .dielectric_model
                    .filter(|_| has(LayerField::DielectricModel)),
                resistivity_ohm_m: number(LayerField::ResistivityOhmM, p.resistivity_ohm_m),
                strength_kv_mm: number(LayerField::StrengthKvMm, p.strength_kv_mm),
                glass_transition_c: number(LayerField::GlassTransitionC, p.glass_transition_c),
                decomposition_c: number(LayerField::DecompositionC, p.decomposition_c),
                conductivity_w_mk: number(LayerField::ConductivityWMk, p.conductivity_w_mk),
                expansion_xy_ppm: number(LayerField::ExpansionXyPpm, p.expansion_xy_ppm),
                expansion_z_ppm: number(LayerField::ExpansionZPpm, p.expansion_z_ppm),
                density_g_cm3: number(LayerField::DensityGCm3, p.density_g_cm3),
                modulus_gpa: number(LayerField::ModulusGpa, p.modulus_gpa),
                poisson: number(LayerField::Poisson, p.poisson),
                tensile_mpa: number(LayerField::TensileMpa, p.tensile_mpa),
                moisture_percent: number(LayerField::MoisturePercent, p.moisture_percent),
                other: p
                    .other
                    .iter()
                    .filter(|_| has(LayerField::Other))
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect(),
            },
        }
    }

    /// The stack-up with only what the format can store of it: what a file reads as once `stack` is written to it.
    #[must_use]
    pub fn trimmed(&self, stack: &Stackup) -> Stackup {
        let mut out = stack.clone();
        for layer in &mut out.layers {
            layer.entry = self.trimmed_layer(&layer.entry);
        }
        match self.finish {
            FinishSupport::Nothing => out.finish = [None, None],
            FinishSupport::Name => {
                let named = out.finish.iter().flatten().map(|f| f.name.clone());
                let both = named.into_iter().next().map(|name| SurfaceFinish {
                    name,
                    ..SurfaceFinish::default()
                });
                out.finish = [both.clone(), both];
            }
            FinishSupport::Sides => {}
        }
        let p = &mut out.plating;
        *p = Plating {
            hole_wall: p.hole_wall.filter(|_| self.hole_plating),
            cap: p.cap.filter(|_| self.other_plating),
            edge: p.edge.filter(|_| self.other_plating),
            fill: p.fill.filter(|_| self.other_plating),
        };
        if !self.build {
            out.build = BuildOptions::default();
        }
        out
    }
}

/// What a file did not keep of one layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Lost {
    /// The layer, by index.
    pub layer: usize,
    /// The figures of its material that are not in the file.
    pub properties: MaterialProperties,
}

impl Stackup {
    /// The figures of materials in `self` that `written` leaves out: the same stack-up as it reads from the file it was
    /// written to. Layers that lost none are not listed.
    pub fn lost_in(&self, written: &Self) -> Vec<Lost> {
        let layers = self.layers.iter().zip(&written.layers).enumerate();
        layers
            .map(|(layer, (new, got))| Lost {
                layer,
                properties: new.entry.properties.clone().without(&got.entry.properties),
            })
            .filter(|lost| !lost.properties.is_empty())
            .collect()
    }
}
