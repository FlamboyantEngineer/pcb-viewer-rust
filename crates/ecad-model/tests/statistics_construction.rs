//! Stack-ups with known sums (`specs/STATISTICS-CONSTRUCTION.md`).
#![cfg(feature = "statistics")]

use ecad_model::Board;
use ecad_model::board::StackRegion;
use ecad_model::geometry::{Contour, Point, Polygon, mm};
use ecad_model::layer::{Layer, Side, StackEntry, StackMaterial};
use ecad_model::stackup::{DielectricKind, MaterialProperties};
use ecad_model::statistics::construction::{ConstructionStatistics, DataCount};
use ecad_model::statistics::{DetailOptions, Measurements, Provenance, StatisticsOptions};

const CORE: Option<DielectricKind> = Some(DielectricKind::Core);
const PREPREG: Option<DielectricKind> = Some(DielectricKind::Prepreg);

fn entry(material: StackMaterial, layer: Option<Layer>, um: f64) -> StackEntry {
    StackEntry {
        material,
        layer,
        thickness: mm(um / 1000.0),
        ..StackEntry::default()
    }
}

fn copper(layer: Layer, um: f64) -> StackEntry {
    entry(StackMaterial::Copper, Some(layer), um)
}

fn mask(side: Side, um: f64) -> StackEntry {
    entry(StackMaterial::SolderMask, Some(Layer::SolderMask(side)), um)
}

fn dielectric(kind: Option<DielectricKind>, um: f64, substance: &str, plies: &str) -> StackEntry {
    StackEntry {
        kind,
        substance: substance.to_owned(),
        properties: MaterialProperties {
            construction: (!plies.is_empty()).then(|| plies.to_owned()),
            ..MaterialProperties::default()
        },
        ..entry(StackMaterial::Dielectric, None, um)
    }
}

fn construction(board: &Board) -> ConstructionStatistics {
    let measured = Measurements::new(board, &StatisticsOptions::default());
    measured.construction(&DetailOptions::default())
}

fn codes(found: &ConstructionStatistics) -> Vec<&str> {
    found.notes.iter().map(|n| n.code.as_ref()).collect()
}

#[track_caller]
fn close(value: impl Into<Option<f64>>, expected: f64) {
    let value = value.into().expect("a value");
    assert!((value - expected).abs() < 1e-6, "{value} is not {expected}");
}

/// Four layers: prepregs of two sheets on top and one at the bottom around a core.
fn four_layers() -> Board {
    let silkscreen = Layer::Silkscreen(Side::Top);
    Board {
        thickness: mm(1.6),
        stackup: vec![
            entry(StackMaterial::Silkscreen, Some(silkscreen), 0.0),
            mask(Side::Top, 25.0),
            copper(Layer::TOP_COPPER, 50.0),
            dielectric(PREPREG, 100.0, "PP-006", "2-1080"),
            dielectric(PREPREG, 110.0, "PP-007", "7628"),
            copper(Layer::Copper(1), 35.0),
            dielectric(CORE, 1000.0, "FR-4", ""),
            copper(Layer::Copper(2), 35.4),
            dielectric(PREPREG, 200.0, "pp006", "1-7628/2116"),
            copper(Layer::BOTTOM_COPPER, 45.0),
            mask(Side::Bottom, 20.0),
        ],
        ..Board::new(4)
    }
}

/// PV-STAT-19.1, 19.2, 19.3, 19.4: layers are counted by kind, and materials and thicknesses by what tells them apart.
#[test]
fn layers_are_counted_by_kind() {
    let found = construction(&four_layers());
    assert_eq!(found.copper_layers, 4);
    let s = found.stack.unwrap();
    assert_eq!((s.copper_layers, s.dielectric_layers), (4, 4));
    let kinds = (s.cores, s.prepreg_regions, s.unspecified_dielectrics);
    assert_eq!(kinds, (1, 2, 0));
    // Two plies of 1080 and one each of 7628 and 2116. `7628` alone names a style and no number.
    let plies = (s.specified_plies, s.dielectrics_without_plies);
    assert_eq!(plies, (Some(4), 2));
    let materials = (s.dielectric_materials, s.dielectrics_without_material);
    assert_eq!(materials, (Some(3), 0));
    // 35.0 and 35.4 µm are one thickness.
    assert_eq!(s.copper_thicknesses, Some(3));
}

/// PV-STAT-19.5, 19.6, 19.7: sums, extremes, coatings of each side and the difference to the stated thickness.
#[test]
fn thicknesses_add_up() {
    let found = construction(&four_layers());
    let s = found.stack.as_ref().unwrap();
    close(s.copper.total_um, 165.4);
    close(s.copper.minimum_um, 35.0);
    close(s.copper.maximum_um, 50.0);
    close(s.dielectric.total_um, 1410.0);
    close(s.dielectric.minimum_um, 100.0);
    close(s.dielectric.maximum_um, 1000.0);
    close(s.structural_mm, 1.5754);
    close(s.coated_mm, 1.6204);
    assert_eq!(s.coating_um, [Some(25.0), Some(20.0)]);
    assert_eq!(s.coatings_without_thickness, [1, 0]);
    close(found.declared_mm, 1.6);
    let difference = found.declared_to_structural.unwrap();
    close(difference.difference_um, 24.6);
    close(difference.difference_percent, 2.46 / 1.5754);
    let difference = found.declared_to_coated.unwrap();
    close(difference.difference_um, -20.4);
    close(difference.difference_percent, -2.04 / 1.6204);
}

/// PV-STAT-19.8: layers face each other from the outside in, by thickness, kind and material.
#[test]
fn opposing_layers_are_compared() {
    let mut b = four_layers();
    let s = construction(&b).stack.unwrap();
    // Eight layers between the masks: copper to copper, prepreg to prepreg, and then the uneven rest.
    let pairs: Vec<_> = s.opposing.iter().map(|p| (p.upper, p.lower)).collect();
    assert_eq!(pairs, [(2, 9), (3, 8), (4, 7), (5, 6)]);
    close(s.opposing[0].difference_um, 5.0);
    close(s.opposing[1].difference_um, -100.0);
    let same: Vec<_> = s.opposing.iter().map(|p| p.is_same_material).collect();
    assert_eq!(same, [Some(true), Some(true), Some(false), Some(false)]);
    assert_eq!((s.material_mismatches, s.unknown_material_pairs), (2, 0));
    close(s.maximum_opposing_difference_um, 965.0);
    // One sheet on each side: symmetric but for the names.
    b.stackup.remove(4);
    let s = construction(&b).stack.unwrap();
    assert_eq!((s.opposing.len(), s.material_mismatches), (3, 0));
    b.stackup[3].substance.clear();
    b.stackup[7].thickness = 0;
    let s = construction(&b).stack.unwrap();
    assert_eq!((s.material_mismatches, s.unknown_material_pairs), (0, 1));
    assert_eq!(s.opposing[1].difference_um, None);
    b.stackup[3].kind = CORE;
    let s = construction(&b).stack.unwrap();
    assert_eq!((s.material_mismatches, s.unknown_material_pairs), (1, 0));
}

/// PV-STAT-19.9, 19.11: figures that the source leaves out are missing, and the sums over them unknown.
#[test]
fn missing_figures_are_counted() {
    let mut b = four_layers();
    b.stackup[6].thickness = 0;
    b.stackup[6].substance.clear();
    let found = construction(&b);
    let s = found.stack.as_ref().unwrap();
    assert_eq!((s.structural_mm, s.coated_mm), (None, None));
    assert_eq!((s.dielectric.total_um, s.dielectric.unknown), (None, 1));
    close(s.dielectric.maximum_um, 200.0);
    close(s.copper.total_um, 165.4);
    assert_eq!(found.declared_to_coated, None);
    let count = |explicit, assumed, missing| DataCount {
        explicit,
        assumed,
        missing,
    };
    // The masks and the core do not name their material.
    assert_eq!(found.data.material, count(7, 0, 3));
    assert_eq!(found.data.thickness, count(9, 0, 1));
    assert_eq!(
        codes(&found),
        [
            // Without the core nothing tells 1.6 mm from the usual thickness.
            "model.statistics.declared-thickness",
            "model.statistics.layer-thickness",
            "model.statistics.plies",
            "model.statistics.dielectric-material"
        ]
    );
}

/// PV-STAT-19.5, 19.6, 19.7, 19.9: the usual thickness that a reader put for one layer is assumed and in no sum.
#[test]
fn a_thickness_that_the_reader_put_is_assumed() {
    let mut b = four_layers();
    b.thickness = mm(1.62);
    b.fabrication.assumed_layers = vec![1, 6];
    let s = construction(&b);
    let expected = DataCount {
        explicit: 8,
        assumed: 2,
        missing: 0,
    };
    // The silkscreen is not among the layers that are counted.
    assert_eq!(s.data.thickness, expected);
    assert_eq!(s.data.material.assumed, 0);
    let stack = s.stack.as_ref().unwrap();
    assert_eq!((stack.structural_mm, stack.coated_mm), (None, None));
    assert_eq!(
        (stack.dielectric.total_um, stack.dielectric.unknown),
        (None, 1)
    );
    close(stack.dielectric.maximum_um, 200.0);
    assert_eq!(stack.coatings_without_thickness, [2, 0]);
    // The thickness of the board can be the sum of the layers.
    assert_eq!(s.declared_mm, None);
    let codes = codes(&s);
    assert!(codes.contains(&"model.statistics.layer-thickness"));
    assert!(codes.contains(&"model.statistics.declared-thickness"));
    b.fabrication.thickness = Some(mm(1.62));
    close(construction(&b).declared_mm, 1.62);
}

/// PV-STAT-19.12: a partial sum and an estimate are given beside the unknown total, each by its name.
#[test]
fn partial_sums_and_estimates_are_apart_from_the_total() {
    let mut b = four_layers();
    let s = construction(&b).stack.unwrap();
    assert_eq!(s.known_structural_mm, s.structural_mm);
    assert_eq!(s.structural_without_thickness, 0);
    assert_eq!(s.estimated_structural_mm, None);
    assert_eq!(s.dielectric.known_um, s.dielectric.total_um);
    // The reader put 1 mm for the core.
    b.fabrication.assumed_layers = vec![6];
    let s = construction(&b).stack.unwrap();
    assert_eq!((s.structural_mm, s.structural_without_thickness), (None, 1));
    close(s.known_structural_mm, 0.5754);
    close(s.estimated_structural_mm, 1.5754);
    assert_eq!((s.dielectric.total_um, s.dielectric.unknown), (None, 1));
    close(s.dielectric.known_um, 410.0);
    // One more layer has no thickness at all, so there is no estimate either.
    b.stackup[2].thickness = 0;
    let s = construction(&b).stack.unwrap();
    assert_eq!(s.structural_without_thickness, 2);
    close(s.known_structural_mm, 0.5254);
    assert_eq!(s.estimated_structural_mm, None);
}

/// PV-STAT-19.7: the declared thickness says how it is known, and a sum that lacks a layer is none.
#[test]
fn the_declared_thickness_says_how_it_is_known() {
    let mut b = four_layers();
    let declared = |b: &Board| {
        let found = construction(b);
        (found.declared_mm, found.declared_provenance)
    };
    assert_eq!(declared(&b), (Some(1.6), Provenance::Inferred));
    b.fabrication.thickness = Some(mm(1.6));
    assert_eq!(declared(&b), (Some(1.6), Provenance::Stated));
    b.fabrication.thickness = None;
    b.stackup[6].thickness = 0;
    let unknown = (None, Provenance::Unavailable);
    assert_eq!(declared(&b), unknown);
    // A reader that adds up the other layers, with the masks, gets 0.6204 mm.
    b.thickness = mm(0.6204);
    assert_eq!(declared(&b), unknown);
    b.thickness = mm(1.5);
    assert_eq!(declared(&b), (Some(1.5), Provenance::Inferred));
}

/// PV-STAT-6.2: a file from before partial sums, estimates and provenance is read.
#[cfg(feature = "serde")]
#[test]
fn an_older_file_is_read() {
    let found = construction(&four_layers());
    let mut old = serde_json::to_value(&found).unwrap();
    assert_eq!(old["declared_provenance"], "inferred");
    let mut drop = |at: &str, key: &str| {
        let part = old.pointer_mut(at).unwrap().as_object_mut().unwrap();
        assert!(part.remove(key).is_some(), "{at} {key}");
    };
    drop("", "declared_provenance");
    drop("/stack", "known_structural_mm");
    drop("/stack", "structural_without_thickness");
    drop("/stack", "estimated_structural_mm");
    drop("/stack/copper", "known_um");
    drop("/stack/dielectric", "known_um");
    let read: ConstructionStatistics = serde_json::from_value(old).unwrap();
    assert_eq!(read.declared_mm, found.declared_mm);
    assert_eq!(read.declared_provenance, Provenance::Unavailable);
    let stack = read.stack.unwrap();
    assert_eq!(stack.structural_mm, found.stack.unwrap().structural_mm);
    assert_eq!(
        (stack.known_structural_mm, stack.copper.known_um),
        (None, None)
    );
}

/// PV-STAT-19.2, 19.9: the usual build of a board without a stack-up is assumed and never given as a figure.
#[test]
fn an_assumed_build_is_not_reported_as_data() {
    let mut b = Board::new(4);
    let found = construction(&b);
    assert_eq!((found.copper_layers, &found.stack), (4, &None));
    // 1.6 mm may be what the reader assumes.
    assert_eq!(found.declared_mm, None);
    // Four foils, three dielectrics and two masks.
    let nine = DataCount {
        assumed: 9,
        ..DataCount::default()
    };
    assert_eq!((found.data.material, found.data.thickness), (nine, nine));
    assert_eq!(
        codes(&found),
        [
            "model.statistics.no-stackup",
            "model.statistics.declared-thickness"
        ]
    );
    b.thickness = mm(1.0);
    let found = construction(&b);
    assert_eq!(
        (found.declared_mm, found.declared_to_structural),
        (Some(1.0), None)
    );
    b.thickness = -5;
    assert_eq!(construction(&b).declared_mm, None);
}

/// PV-STAT-19.10: each part of the board with a stack-up of its own has its own figures and its area.
#[test]
fn parts_of_the_board_have_their_own_figures() {
    let mut b = four_layers();
    b.outlines = vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))];
    let tail = Contour::rect(Point::from_mm(15.0, 0.0), Point::from_mm(30.0, 10.0));
    b.stack_regions.push(StackRegion {
        name: "Tail".to_owned(),
        stack_name: "Flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(tail),
        layers: vec![
            entry(StackMaterial::Coverlay, None, 27.5),
            copper(Layer::TOP_COPPER, 18.0),
            dielectric(CORE, 50.0, "", ""),
            copper(Layer::BOTTOM_COPPER, 18.0),
            entry(StackMaterial::Coverlay, None, 0.0),
        ],
        materials: ["", "", "Polyimide"].map(str::to_owned).to_vec(),
        top: 0,
        bottom: 0,
    });
    let found = construction(&b);
    let [region] = &found.regions[..] else {
        panic!("one region: {:?}", found.regions);
    };
    assert_eq!((region.name.as_str(), region.is_flex), ("Tail", true));
    close(region.area_mm2, 50.0);
    close(region.stack.structural_mm, 0.086);
    close(region.stack.coated_mm, 0.1135);
    assert_eq!(region.stack.coating_um, [Some(27.5), None]);
    assert_eq!(region.stack.coatings_without_thickness, [0, 1]);
    assert_eq!(region.stack.dielectric_materials, Some(1));
    assert_eq!(region.data.thickness.missing, 1);
    assert_eq!(found.stack.unwrap().copper_layers, 4);
}

/// PV-STAT-19.1: a stack-up with other copper than the board is told, and one without copper does not panic.
#[test]
fn a_stackup_that_does_not_fit_is_noted_without_a_panic() {
    let mut b = four_layers();
    b.stackup.retain(|e| e.material != StackMaterial::Copper);
    let found = construction(&b);
    assert!(codes(&found).contains(&"model.statistics.stackup-copper"));
    let s = found.stack.unwrap();
    assert_eq!((s.copper_layers, s.copper_thicknesses), (0, None));
    assert_eq!((s.copper.total_um, s.opposing.len()), (None, 0));
    assert_eq!(construction(&Board::default()).stack, None);
}

/// PV-STAT-19.13: two copper layers with nothing between them are a stack-up that lacks a dielectric.
#[test]
fn a_missing_dielectric_leaves_the_sums_open() {
    let mut b = four_layers();
    b.stackup.remove(6);
    let found = construction(&b);
    let s = found.stack.as_ref().unwrap();
    assert_eq!(s.missing_dielectrics, 1);
    assert_eq!((s.structural_mm, s.coated_mm), (None, None));
    assert_eq!(s.dielectric.total_um, None);
    close(s.dielectric.maximum_um, 200.0);
    close(s.copper.total_um, 165.4);
    assert!(found.declared_to_structural.is_none());
    let codes = codes(&found);
    assert!(codes.contains(&"model.statistics.missing-dielectric"));
    assert!(!codes.contains(&"model.statistics.layer-thickness"));
    // What is plated on a foil is a row of the same layer, and lacks nothing.
    let mut b = four_layers();
    b.stackup.insert(2, copper(Layer::TOP_COPPER, 20.0));
    let s = construction(&b).stack.unwrap();
    assert_eq!(s.missing_dielectrics, 0);
    close(s.structural_mm, 1.5954);
}

/// PV-STAT-19.7: the usual 1.6 mm beside a complete stack-up is declared only when a board of that thickness can have it.
#[test]
fn the_default_beside_another_stack_is_not_declared() {
    let declared = |core: f64, masks: f64| {
        let b = Board {
            stackup: vec![
                mask(Side::Top, masks),
                copper(Layer::TOP_COPPER, 100.0),
                dielectric(CORE, core, "FR-4", ""),
                copper(Layer::BOTTOM_COPPER, 100.0),
                mask(Side::Bottom, masks),
            ],
            ..Board::new(2)
        };
        assert_eq!(b.thickness, mm(1.6));
        construction(&b)
    };
    let found = declared(1000.0, 20.0);
    assert_eq!(found.declared_mm, None);
    assert_eq!(found.declared_provenance, Provenance::Unavailable);
    assert_eq!(found.declared_to_structural, None);
    assert!(codes(&found).contains(&"model.statistics.declared-thickness"));
    // 10 % is the tolerance, with or without the masks.
    for (core, masks, is_near) in [
        (1240.0, 0.0, true),
        (1239.0, 0.0, false),
        (1200.0, 20.0, true),
        (1560.0, 20.0, true),
        (1561.0, 20.0, false),
    ] {
        let found = declared(core, masks).declared_mm;
        assert_eq!(found, is_near.then_some(1.6), "{core} {masks}");
    }
}
