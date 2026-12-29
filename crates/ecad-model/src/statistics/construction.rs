//! Thickness, symmetry and data of the stack-up.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::Region;
use super::measure::note;
use super::solids::missing_dielectrics;
use super::{DetailOptions, Measurements, Provenance, percent};
use crate::Diagnostic;
use crate::geometry::Coord;
use crate::layer::{Side, StackEntry, StackMaterial};
use crate::stackup::{DielectricKind, same_material};

/// The thicknesses of the layers of one kind.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LayerThickness {
    /// All of them together. `None` when the thickness of one is unknown, when there is none, and for dielectrics when
    /// the stack-up leaves one out.
    pub total_um: Option<f64>,
    /// The thinnest one with a known thickness.
    pub minimum_um: Option<f64>,
    /// The thickest one with a known thickness.
    pub maximum_um: Option<f64>,
    /// Layers without a known thickness.
    pub unknown: usize,
    /// Those with a known thickness together. A partial sum when [`Self::unknown`] is not 0. `None` when none is known.
    #[cfg_attr(feature = "serde", serde(default))]
    pub known_um: Option<f64>,
}

/// How many layers have a figure, and how it is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DataCount {
    /// The source gives it.
    pub explicit: usize,
    /// The reader put the usual value, or the layer belongs to the usual build that a program shows for a board without a
    /// stack-up. No figure here is worked out from it.
    pub assumed: usize,
    /// The source has the layer and leaves the figure out.
    pub missing: usize,
}

/// What is known of the layers of a stack-up: copper, dielectrics, adhesives, stiffeners, coverlays and solder masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LayerData {
    /// What they are made of. A copper layer needs no name for that.
    pub material: DataCount,
    /// How thick they are.
    pub thickness: DataCount,
}

/// Two layers that lie equally far from the top and from the bottom copper layer, counted in layers.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct OpposingStackLayers {
    /// The upper one, as its place in the list of layers of the source.
    pub upper: usize,
    /// The lower one.
    pub lower: usize,
    /// Thickness of the upper one less that of the lower one. `None` when one is unknown.
    pub difference_um: Option<f64>,
    /// Whether both are of one kind and one material. `None` when the source does not say enough to tell.
    pub is_same_material: Option<bool>,
}

/// The figures of one stack-up.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct StackStatistics {
    /// Copper layers in the stack-up.
    pub copper_layers: usize,
    /// Dielectric layers: cores, prepregs, and those that the source calls neither. Adhesives, stiffeners and coverlays
    /// are not among them.
    pub dielectric_layers: usize,
    /// Dielectric layers that the source calls a core.
    pub cores: usize,
    /// Places filled with prepreg: prepregs that follow each other are one.
    pub prepreg_regions: usize,
    /// Dielectric layers that the source calls neither core nor prepreg.
    pub unspecified_dielectrics: usize,
    /// Plies of glass in the dielectric layers whose construction states them. `None` when none does.
    pub specified_plies: Option<usize>,
    /// Dielectric layers whose construction does not state the plies.
    pub dielectrics_without_plies: usize,
    /// Different materials that the dielectric layers name. `None` when none is named.
    pub dielectric_materials: Option<usize>,
    /// Dielectric layers without a named material.
    pub dielectrics_without_material: usize,
    /// Different thicknesses of finished copper, which differ by more than 1 µm. `None` when none is known.
    pub copper_thicknesses: Option<usize>,
    /// The finished copper layers.
    pub copper: LayerThickness,
    /// The dielectric layers.
    pub dielectric: LayerThickness,
    /// Copper, dielectrics, adhesives and stiffeners together. `None` when the thickness of one is unknown, or a
    /// dielectric is [missing](Self::missing_dielectrics).
    pub structural_mm: Option<f64>,
    /// The same layers as far as the source gives their thickness. A partial sum when
    /// [`Self::structural_without_thickness`] or [`Self::missing_dielectrics`] is not 0. `None` when it gives none.
    pub known_structural_mm: Option<f64>,
    /// Copper, dielectrics, adhesives and stiffeners whose thickness the source does not give.
    pub structural_without_thickness: usize,
    /// Places where two copper layers follow each other without a dielectric between them. The source leaves one out
    /// there, so every sum over the stack-up is partial.
    pub missing_dielectrics: usize,
    /// An estimate of [`Self::structural_mm`] with the usual thicknesses that the reader put. `None` when it put none, or
    /// when a layer has no thickness even so.
    pub estimated_structural_mm: Option<f64>,
    /// [`Self::structural_mm`] with every solder mask, coverlay and silkscreen that has a thickness.
    pub coated_mm: Option<f64>,
    /// The coatings with a thickness on top and at the bottom. `None` where no coating of that side has one.
    pub coating_um: [Option<f64>; 2],
    /// Coatings without a thickness on top and at the bottom, which [`Self::coated_mm`] leaves out.
    pub coatings_without_thickness: [usize; 2],
    /// The layers from the top copper to the bottom copper in pairs, from the outside in. The middle one has none.
    pub opposing: Vec<OpposingStackLayers>,
    /// The largest difference of a pair, without its sign. `None` when no pair has both thicknesses.
    pub maximum_opposing_difference_um: Option<f64>,
    /// Pairs of different materials.
    pub material_mismatches: usize,
    /// Pairs whose materials cannot be compared.
    pub unknown_material_pairs: usize,
}

/// The build of a part of the board with a stack-up of its own.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct RegionConstruction {
    /// Its name in the source.
    pub name: String,
    /// The name of its stack-up.
    pub stack_name: String,
    /// Whether it bends.
    pub is_flex: bool,
    /// Its area on the board, with drilled holes. `None` without an outline.
    pub area_mm2: Option<f64>,
    /// Its layers.
    pub stack: StackStatistics,
    /// What is known of them.
    pub data: LayerData,
}

/// How much a stated thickness is above a calculated one.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct ThicknessDifference {
    /// The stated thickness less the calculated one.
    pub difference_um: f64,
    /// The same as a share of the calculated one.
    pub difference_percent: f64,
}

/// Thickness, symmetry and data of the stack-up.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ConstructionStatistics {
    /// Copper layers of the board, also without a stack-up.
    pub copper_layers: usize,
    /// The thickness that the source states for the whole board. `None` when it cannot be told from the usual 1.6 mm
    /// that a reader assumes, or can be a sum that lacks a layer or has an assumed one.
    pub declared_mm: Option<f64>,
    /// How [`Self::declared_mm`] is known: `Stated` in the records of the reader, or `Inferred` from
    /// [`Board::thickness`](crate::Board::thickness), which can also be the sum of the layers. `Unavailable` without one,
    /// and in a file from before this was told.
    pub declared_provenance: Provenance,
    /// [`Self::declared_mm`] against [`StackStatistics::structural_mm`] of the main stack-up.
    pub declared_to_structural: Option<ThicknessDifference>,
    /// [`Self::declared_mm`] against [`StackStatistics::coated_mm`] of the main stack-up.
    pub declared_to_coated: Option<ThicknessDifference>,
    /// The main stack-up. `None` when the source has none.
    pub stack: Option<StackStatistics>,
    /// What is known of the layers of the main stack-up, or of the one assumed for a board without.
    pub data: LayerData,
    /// Parts of the board with a stack-up of their own.
    pub regions: Vec<RegionConstruction>,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// Thicknesses that differ by no more are the same: files in mil and in millimetres round differently.
const ROUNDING: Coord = 1_000;

/// A layer of a stack-up with the name of its material.
struct Row<'a> {
    entry: &'a StackEntry,
    substance: &'a str,
    /// `None` when the source does not give it.
    thickness: Option<Coord>,
    /// Whether the reader put the usual thickness.
    is_assumed: bool,
}

/// Some layers, each with the material it names itself or else the one that is listed for it.
fn rows<'a>(layers: &'a [StackEntry], materials: &'a [String]) -> Vec<Row<'a>> {
    let listed = materials.iter().map(String::as_str);
    let listed = listed.chain(std::iter::repeat(""));
    let row = |(entry, listed): (&'a StackEntry, &'a str)| {
        let own = entry.substance.trim();
        let substance = if own.is_empty() { listed.trim() } else { own };
        Row {
            entry,
            substance,
            thickness: Some(entry.thickness).filter(|&t| t > 0),
            is_assumed: false,
        }
    };
    layers.iter().zip(listed).map(row).collect()
}

fn micrometres(thickness: Coord) -> f64 {
    thickness as f64 / 1e3
}

fn is_coating(material: StackMaterial) -> bool {
    matches!(
        material,
        StackMaterial::SolderMask | StackMaterial::Coverlay | StackMaterial::Silkscreen
    )
}

/// The sum of some thicknesses. `None` when one is unknown, or when there is none.
fn total(thicknesses: impl IntoIterator<Item = Option<Coord>>) -> Option<Coord> {
    let sum = |sum: Option<Coord>, t: Option<Coord>| Some(sum?.saturating_add(t?));
    let mut all = thicknesses.into_iter();
    let first = all.next()?;
    all.fold(first, sum)
}

impl LayerThickness {
    fn of(thicknesses: &[Option<Coord>]) -> Self {
        let known = || thicknesses.iter().copied().flatten();
        Self {
            total_um: total(thicknesses.iter().copied()).map(micrometres),
            minimum_um: known().min().map(micrometres),
            maximum_um: known().max().map(micrometres),
            unknown: thicknesses.len() - known().count(),
            known_um: total(known().map(Some)).map(micrometres),
        }
    }
}

/// The plies that a construction states, such as 3 for `2-7628/2116`: glass styles joined by `/`, `+` or `,`, each once
/// or with its number before `-`, `x` or `*`. One style alone without a number does not say how many plies there are.
fn plies(construction: &str) -> Option<usize> {
    let is_style = |s: &str| (3..=5).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let ply = |part: &str| {
        let part = part.trim();
        if is_style(part) {
            return Some((1, false));
        }
        let (count, style) = part.split_once(['-', 'x', 'X', '*'])?;
        let count: usize = count.trim().parse().ok()?;
        let is_plausible = (1..=99).contains(&count) && is_style(style.trim());
        is_plausible.then_some((count, true))
    };
    let parts: Option<Vec<(usize, bool)>> = construction.split(['/', '+', ',']).map(ply).collect();
    let parts = parts?;
    let is_stated = parts.len() > 1 || parts.iter().any(|(_, stated)| *stated);
    is_stated.then(|| parts.iter().map(|(count, _)| count).sum())
}

/// Whether two layers are of one material. `None` when the source does not say enough.
fn is_same_material(a: &Row<'_>, b: &Row<'_>) -> Option<bool> {
    if a.entry.material != b.entry.material {
        return Some(false);
    }
    if a.entry.material == StackMaterial::Copper {
        return Some(true);
    }
    let differ = |same: bool| (!same).then_some(false);
    let kinds = a.entry.kind.zip(b.entry.kind);
    let is_named = !a.substance.is_empty() && !b.substance.is_empty();
    let names = is_named.then(|| same_material(a.substance, b.substance));
    // One known difference is enough, but only all figures together make them the same.
    if let Some(different) = kinds.and_then(|(a, b)| differ(a == b)) {
        return Some(different);
    }
    let is_kind_known = kinds.is_some() || (a.entry.kind.is_none() && b.entry.kind.is_none());
    match names {
        Some(true) if !is_kind_known => None,
        names => names,
    }
}

fn stack_statistics(rows: &[Row<'_>]) -> StackStatistics {
    let of = |material: StackMaterial| rows.iter().filter(move |r| r.entry.material == material);
    let dielectrics = || of(StackMaterial::Dielectric);
    let kind = |wanted: Option<DielectricKind>| {
        let same = dielectrics().filter(|r| r.entry.kind == wanted);
        same.count()
    };
    let is_prepreg = |r: &Row<'_>| {
        r.entry.material == StackMaterial::Dielectric
            && r.entry.kind == Some(DielectricKind::Prepreg)
    };
    let stated: Vec<usize> = dielectrics()
        .filter_map(|r| plies(r.entry.properties.construction.as_deref()?))
        .collect();

    let mut materials: Vec<&str> = Vec::new();
    let mut unnamed = 0;
    for row in dielectrics() {
        if row.substance.is_empty() {
            unnamed += 1;
        } else if !materials.iter().any(|m| same_material(m, row.substance)) {
            materials.push(row.substance);
        }
    }

    let thicknesses = |material| of(material).map(|r| r.thickness).collect();
    let copper: Vec<Option<Coord>> = thicknesses(StackMaterial::Copper);
    let dielectric: Vec<Option<Coord>> = thicknesses(StackMaterial::Dielectric);
    let dielectrics_um = LayerThickness::of(&dielectric);
    let mut different: Vec<Coord> = copper.iter().copied().flatten().collect();
    different.sort_unstable();
    // Each value is compared with the thinnest of its group, so that a row of small steps does not become one.
    different.dedup_by(|next, first| *next - *first <= ROUNDING);

    let solid = || rows.iter().filter(|r| r.entry.material.structural());
    let gaps = missing_dielectrics(rows.iter().map(|r| r.entry));
    let structural = total(solid().map(|r| r.thickness)).filter(|_| gaps == 0);
    let known = solid().filter_map(|r| r.thickness);
    let put = solid().map(|r| Some(r.entry.thickness).filter(|&t| t > 0));
    let estimated = total(put).filter(|_| gaps == 0 && solid().any(|r| r.is_assumed));
    let millimetres = |t: Coord| t as f64 / 1e6;
    let coatings = || rows.iter().filter(|r| is_coating(r.entry.material));
    let coated: Coord = coatings().filter_map(|r| r.thickness).sum();

    let is_foil = |r: &Row<'_>| r.entry.material == StackMaterial::Copper;
    let first = rows.iter().position(is_foil);
    let last = rows.iter().rposition(is_foil);
    let side_of = |at: usize, row: &Row<'_>| {
        let by_place = || {
            let is_above = first.is_some_and(|f| at < f);
            let is_below = last.is_some_and(|l| at > l);
            match (is_above, is_below) {
                (true, _) => Some(Side::Top),
                (_, true) => Some(Side::Bottom),
                _ => None,
            }
        };
        row.entry
            .layer
            .and_then(crate::Layer::side)
            .or_else(by_place)
    };
    let mut coating = [None; 2];
    let mut without = [0; 2];
    for (at, row) in rows.iter().enumerate() {
        let Some(side) = side_of(at, row).filter(|_| is_coating(row.entry.material)) else {
            continue;
        };
        match row.thickness {
            Some(t) => *coating[side as usize].get_or_insert(0) += t,
            None => without[side as usize] += 1,
        }
    }

    let body = first.zip(last).map_or(0..0, |(f, l)| f..l + 1);
    let half = body.len() / 2;
    let pairs = body.clone().zip(body.rev()).take(half);
    let opposing: Vec<OpposingStackLayers> = pairs
        .filter_map(|(upper, lower)| {
            let (a, b) = (rows.get(upper)?, rows.get(lower)?);
            let both = a.thickness.zip(b.thickness);
            Some(OpposingStackLayers {
                upper,
                lower,
                difference_um: both.map(|(a, b)| micrometres(a - b)),
                is_same_material: is_same_material(a, b),
            })
        })
        .collect();
    let differences = opposing.iter().filter_map(|p| p.difference_um);
    let same = |wanted| {
        let pairs = opposing.iter().filter(|p| p.is_same_material == wanted);
        pairs.count()
    };
    StackStatistics {
        copper_layers: copper.len(),
        dielectric_layers: dielectric.len(),
        cores: kind(Some(DielectricKind::Core)),
        prepreg_regions: rows
            .chunk_by(|a, b| is_prepreg(a) == is_prepreg(b))
            .filter(|run| run.first().is_some_and(is_prepreg))
            .count(),
        unspecified_dielectrics: kind(None),
        specified_plies: (!stated.is_empty()).then(|| stated.iter().sum()),
        dielectrics_without_plies: dielectric.len() - stated.len(),
        dielectric_materials: (!materials.is_empty()).then_some(materials.len()),
        dielectrics_without_material: unnamed,
        copper_thicknesses: (!different.is_empty()).then_some(different.len()),
        copper: LayerThickness::of(&copper),
        dielectric: LayerThickness {
            total_um: dielectrics_um.total_um.filter(|_| gaps == 0),
            ..dielectrics_um
        },
        structural_mm: structural.map(millimetres),
        known_structural_mm: total(known.map(Some)).map(millimetres),
        structural_without_thickness: solid().filter(|r| r.thickness.is_none()).count(),
        missing_dielectrics: gaps,
        estimated_structural_mm: estimated.map(millimetres),
        coated_mm: structural.map(|t| millimetres(t.saturating_add(coated))),
        coating_um: coating.map(|t| t.map(micrometres)),
        coatings_without_thickness: without,
        maximum_opposing_difference_um: differences.map(f64::abs).reduce(f64::max),
        material_mismatches: same(Some(false)),
        unknown_material_pairs: same(None),
        opposing,
    }
}

/// What the source gives of the layers that make up the finished thickness.
fn layer_data(rows: &[Row<'_>], is_usual_build: bool) -> LayerData {
    let mut out = LayerData::default();
    let count =
        |count: &mut DataCount, is_assumed: bool, is_known: bool| match (is_assumed, is_known) {
            (true, _) => count.assumed += 1,
            (false, true) => count.explicit += 1,
            (false, false) => count.missing += 1,
        };
    let layers = rows.iter().filter(|r| {
        let material = r.entry.material;
        material.structural()
            || matches!(
                material,
                StackMaterial::SolderMask | StackMaterial::Coverlay
            )
    });
    for row in layers {
        let is_named = row.entry.material == StackMaterial::Copper || !row.substance.is_empty();
        count(&mut out.material, is_usual_build, is_named);
        let is_assumed = is_usual_build || row.is_assumed;
        count(&mut out.thickness, is_assumed, row.thickness.is_some());
    }
    out
}

fn difference(declared: f64, calculated: f64) -> Option<ThicknessDifference> {
    Some(ThicknessDifference {
        difference_um: (declared - calculated) * 1e3,
        difference_percent: percent(declared - calculated, calculated)?,
    })
}

impl ConstructionStatistics {
    pub(super) fn of(measured: &Measurements<'_>, _options: &DetailOptions) -> Self {
        let source = measured.source();
        let has_stack = !source.stackup.is_empty();
        let mut notes = Vec::new();
        let (stack, data) = if has_stack {
            let mut rows = rows(&source.stackup, &[]);
            for (i, row) in rows.iter_mut().enumerate() {
                row.is_assumed = source.fabrication.assumed_layers.contains(&i);
                row.thickness = measured.thickness_of(i);
            }
            (Some(stack_statistics(&rows)), layer_data(&rows, false))
        } else {
            notes.push(note(
                "no-stackup",
                "The source has no stack-up, so the layers of the board and their thicknesses are unknown.",
            ));
            let assumed: Vec<StackEntry> =
                source.stack().layers.into_iter().map(|l| l.entry).collect();
            (None, layer_data(&rows(&assumed, &[]), true))
        };
        let copper_layers = source.copper_layers().len();
        if stack
            .as_ref()
            .is_some_and(|s| s.copper_layers != copper_layers)
        {
            notes.push(note(
                "stackup-copper",
                "The stack-up has another number of copper layers than the board.",
            ));
        }

        let found = measured.declared_thickness();
        let declared = found.map(|(t, _)| t as f64 / 1e6);
        if declared.is_none() {
            notes.push(note(
                "declared-thickness",
                "The source states no thickness of the board, or one that cannot be told from the usual 1.6 mm that a \
                 reader assumes, or from a sum that lacks a layer or has an assumed one.",
            ));
        }
        let against = |calculated: fn(&StackStatistics) -> Option<f64>| {
            difference(declared?, calculated(stack.as_ref()?)?)
        };
        let to_structural = against(|s| s.structural_mm);
        let to_coated = against(|s| s.coated_mm);

        let regions = source.stack_regions.iter().map(|region| {
            let rows = rows(&region.layers, &region.materials);
            let area = Region::polygon(&region.polygon, measured.options.tolerance);
            RegionConstruction {
                name: region.name.clone(),
                stack_name: region.stack_name.clone(),
                is_flex: region.is_flex,
                area_mm2: measured.board.as_ref().map(|b| area.within(b).area()),
                stack: stack_statistics(&rows),
                data: layer_data(&rows, false),
            }
        });
        let regions: Vec<RegionConstruction> = regions.collect();

        let stacks = || stack.iter().chain(regions.iter().map(|r| &r.stack));
        let missing: [(usize, &str, &str); 4] = [
            (
                stacks().map(|s| s.missing_dielectrics).sum(),
                "missing-dielectric",
                "The stack-up lists no dielectric between two copper layers, so the sums over it are partial.",
            ),
            (
                stacks()
                    .filter(|s| {
                        let is_open = s.structural_mm.is_none() && s.missing_dielectrics == 0;
                        s.structural_without_thickness > 0 || is_open
                    })
                    .count(),
                "layer-thickness",
                "The source does not give the thickness of a layer of a stack-up, so the sums over it are unknown.",
            ),
            (
                stacks().map(|s| s.dielectrics_without_plies).sum(),
                "plies",
                "A dielectric layer does not state how many plies it has.",
            ),
            (
                stacks().map(|s| s.dielectrics_without_material).sum(),
                "dielectric-material",
                "A dielectric layer does not name its material.",
            ),
        ];
        for (count, code, message) in missing.into_iter().filter(|m| m.0 > 0) {
            notes.push(note(code, message).times(u32::try_from(count).unwrap_or(u32::MAX)));
        }
        Self {
            copper_layers,
            declared_mm: declared,
            declared_provenance: found.map_or(Provenance::Unavailable, |f| f.1),
            declared_to_structural: to_structural,
            declared_to_coated: to_coated,
            stack,
            data,
            regions,
            notes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-STAT-19.3: only what states a number of plies has one.
    #[test]
    fn plies_are_read_where_they_are_stated() {
        for (text, count) in [
            ("2-7628/2116", Some(3)),
            ("1-2116", Some(1)),
            ("2x1080 + 1 x 7628", Some(3)),
            ("106/1080", Some(2)),
            ("7628", None),
            ("0-7628", None),
            ("2-FR4", None),
            ("2116/glass", None),
            ("", None),
            ("-", None),
            ("é-7628", None),
        ] {
            assert_eq!(plies(text), count, "{text}");
        }
    }
}
