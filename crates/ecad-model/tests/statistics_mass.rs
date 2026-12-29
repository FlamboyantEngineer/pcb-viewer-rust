//! Material quantities, mass and inertia of boards small enough to work out by hand (`specs/STATISTICS-MASS.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::Board;
use ecad_model::Owner;
use ecad_model::board::{
    Drill, EdgeContour, Hole, HoleFill, Pad, PadKind, PadShape, PlatedEdge, StackRegion, Track,
    Via, ViaProtection,
};
use ecad_model::fabrication::{DiameterBasis, Evidence, HoleFunction, HoleRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::statistics::mass::{
    DensitySource, InterconnectKind, LayerMass, MassPart, MassStatistics,
};
use ecad_model::statistics::{DetailOptions, Measurements, StatisticsOptions};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
}

fn entry(material: StackMaterial, layer: Option<Layer>, thickness: f64) -> StackEntry {
    StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    }
}

/// A dielectric of 2 g/cm³ and 1 J/(g·K).
fn laminate(thickness: f64) -> StackEntry {
    let mut e = entry(StackMaterial::Dielectric, None, thickness);
    e.substance = "Stuff".to_owned();
    e.properties.density_g_cm3 = Some(2.0);
    let heat = ("SpecificHeat".to_owned(), "1000 J/kg·K".to_owned());
    e.properties.other.insert(heat.0, heat.1);
    e
}

fn foil(layer: Layer, thickness: f64) -> StackEntry {
    entry(StackMaterial::Copper, Some(layer), thickness)
}

/// A board of 20 mm by 10 mm with its corner at (10, 0): 1 mm of laminate between two foils of 0.1 mm.
fn board() -> Board {
    Board {
        outlines: vec![rect(10.0, 0.0, 20.0, 10.0)],
        stackup: vec![foil(TOP, 0.1), laminate(1.0), foil(BOTTOM, 0.1)],
        ..Board::new(2)
    }
}

fn land(x: f64, y: f64, w: f64, h: f64, layer: Layer) -> Pad {
    Pad {
        position: at(x, y),
        shape: PadShape::Rect,
        size: Size::new(mm(w), mm(h)),
        copper: Some(LayerSpan {
            from: layer,
            to: layer,
        }),
        ..Pad::default()
    }
}

fn mass(board: &Board) -> MassStatistics {
    with(board, &DetailOptions::default())
}

fn with(board: &Board, options: &DetailOptions) -> MassStatistics {
    Measurements::new(board, &StatisticsOptions::default()).mass(options)
}

fn typical() -> DetailOptions {
    let mut options = DetailOptions::default();
    options.typical_materials = true;
    options
}

fn disc(diameter: f64) -> f64 {
    PI * diameter * diameter / 4.0
}

#[track_caller]
fn close(value: impl Into<Option<f64>>, expected: f64) {
    let value = value.into().expect("a value");
    let is_near = (value - expected).abs() <= 1e-6 * expected.abs().max(1.0);
    assert!(is_near, "{value} is not {expected}");
}

fn has(mass: &MassStatistics, code: &str) -> bool {
    let code = format!("model.statistics.{code}");
    mass.notes.iter().any(|n| n.code == code)
}

fn row(mass: &MassStatistics, part: MassPart) -> &LayerMass {
    mass.layers.iter().find(|l| l.part == part).expect("a row")
}

/// PV-STAT-21.1, 21.2, 21.6, 21.7: areas, volumes, masses, their shares, the mass over the area and the heat capacity.
#[test]
fn a_board_with_all_figures_has_a_mass() {
    let mut b = board();
    b.pads.push(land(12.5, 5.0, 5.0, 10.0, TOP));
    let m = mass(&b);
    let copper = 50.0 * 0.1 * 8.96e-3;
    let plate = 200.0 * 2.0e-3;
    assert_eq!(m.layers.len(), 3);
    close(m.layers[0].area_mm2, 50.0);
    close(m.layers[0].volume_mm3, 5.0);
    close(m.layers[0].mass_g, copper);
    close(m.layers[0].thickness_um, 100.0);
    close(m.layers[1].area_mm2, 200.0);
    close(m.layers[1].mass_g, plate);
    close(m.layers[2].area_mm2, 0.0);
    assert_eq!(m.layers[0].density_source, Some(DensitySource::Copper));
    assert_eq!(m.layers[1].density_source, Some(DensitySource::Stated));
    close(m.volume_mm3, 205.0);
    let whole = m.whole.as_ref().expect("a mass");
    close(whole.mass_g, copper + plate);
    close(whole.mass_per_area_g_cm2, f64::midpoint(copper, plate));
    close(m.copper_mass_percent, 100.0 * copper / (copper + plate));
    close(m.dielectric_mass_percent, 100.0 * plate / (copper + plate));
    close(m.heat_capacity_j_k, copper * 0.385 + plate);
    close(m.copper.mass_g, copper);
    close(m.copper.interconnects_mm3, 0.0);
    close(m.without_density.volume_mm3, 0.0);
    assert!(!m.is_estimated && m.notes.is_empty(), "{:?}", m.notes);
    let stuff = m.materials.iter().find(|r| r.substance == "Stuff");
    close(stuff.expect("a row").volume_mm3, 200.0);
}

/// PV-STAT-21.8: the centres are heights over the middle of the board, and the inertia is that of the plates.
#[test]
fn the_centre_and_the_inertia_are_those_of_the_plates() {
    let mut b = board();
    b.pads.push(land(12.5, 5.0, 5.0, 10.0, TOP));
    let m = mass(&b);
    close(m.layers[0].center_mm.map(|c| c[0]), 12.5);
    close(m.layers[0].center_mm.map(|c| c[2]), 0.55);
    close(m.layers[2].center_mm.map_or(0.0, |c| c[2]), 0.0);
    let (copper, plate) = (0.0448, 0.4);
    let whole = m.whole.expect("a mass");
    let total = copper + plate;
    let x = (copper * 12.5 + plate * 20.0) / total;
    let z = copper * 0.55 / total;
    let center = whole.center_mm.expect("a centre");
    close(center[0], x);
    close(center[1], 5.0);
    close(center[2], z);
    let shift = copper * plate / total;
    let inertia = whole.inertia.expect("an inertia");
    let (dx2, dz2) = (7.5 * 7.5, 0.55 * 0.55);
    let xx = copper * (100.0 + 0.01) / 12.0 + plate * 101.0 / 12.0 + shift * dz2;
    let yy = copper * (25.0 + 0.01) / 12.0 + plate * 401.0 / 12.0 + shift * (dx2 + dz2);
    close(inertia.moments_g_mm2[0], xx);
    close(inertia.moments_g_mm2[1], yy);
    // The copper lies to the left and above, so the product of both distances is negative.
    close(inertia.products_g_mm2[0], 0.0);
    close(inertia.products_g_mm2[1], shift * 7.5 * 0.55);
    let [a, b, c] = inertia.principal_g_mm2;
    assert!(a <= b && b <= c);
    close(a + b + c, inertia.moments_g_mm2.iter().sum::<f64>());
    // The first axis lies close to X.
    assert!(inertia.axes[0][0] > 0.999 && inertia.axes[0][2].abs() > 1e-4);
}

/// PV-STAT-21.3: a wall is copper around the finished hole, less what is in a land, and cuts the laminate. Round and
/// long holes count alike.
#[test]
fn walls_of_holes_are_copper_of_their_kind() {
    let mut b = board();
    b.plating.hole_wall = Some(mm(0.025));
    b.vias.push(Via::new(at(15.0, 5.0), mm(0.8), mm(0.3)));
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        copper: None,
        position: at(22.0, 5.0),
        drill: Some(Drill {
            diameter: mm(1.0),
            slot_length: Some(mm(3.0)),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    });
    let m = mass(&b);
    let kinds: Vec<_> = m.interconnects.iter().map(|i| (i.kind, i.count)).collect();
    assert_eq!(
        kinds,
        [
            (InterconnectKind::ThroughVia, 1),
            (InterconnectKind::ComponentHole, 1)
        ]
    );
    // The lands of the via hold its wall on both layers.
    let ring = disc(0.35) - disc(0.3);
    let via = m.interconnects[0].volume_mm3.expect("a volume");
    assert!((via - ring).abs() < 1e-5, "{via} is not {ring}");
    // The slot has no lands, so its wall runs over all 1.2 mm.
    let slot = |w: f64| disc(w) + 2.0 * w;
    let wall = (slot(1.05) - slot(1.0)) * 1.2;
    let found = m.interconnects[1].volume_mm3.expect("a volume");
    assert!((found - wall).abs() < 1e-3, "{found} is not {wall}");
    let plate = m.layers[1].area_mm2.expect("an area");
    let left = 200.0 - disc(0.35) - slot(1.05);
    assert!((plate - left).abs() < 5e-3, "{plate} is not {left}");
    let lands = 2.0 * (disc(0.8) - disc(0.3)) * 0.1;
    let copper = m.copper.volume_mm3.expect("a volume");
    assert!((copper - lands - ring - wall).abs() < 1e-3);
    assert!(m.whole.is_some());
}

/// PV-STAT-21.3: the plating of a hole lies inside the diameter of its tool, where that is what the source states.
#[test]
fn the_plating_lies_inside_a_drilled_diameter() {
    let mut b = board();
    b.holes.push(Hole {
        position: at(15.0, 5.0),
        drill: Drill {
            diameter: mm(0.4),
            plated: true,
            ..Drill::default()
        },
        ..Hole::default()
    });
    b.fabrication.holes.push(HoleRecord {
        basis: DiameterBasis::Drilled,
        finished: Some(mm(0.3)),
        function: Some(HoleFunction::Via),
        ..HoleRecord::new(Owner::Hole(0))
    });
    let m = mass(&b);
    assert_eq!(m.interconnects[0].kind, InterconnectKind::ThroughVia);
    let wall = m.interconnects[0].volume_mm3.expect("a volume");
    assert!((wall - (disc(0.4) - disc(0.3)) * 1.2).abs() < 1e-6);
    let plate = m.layers[1].area_mm2.expect("an area");
    assert!((plate - 200.0 + disc(0.4)).abs() < 1e-6);
    b.fabrication.holes[0].finished = None;
    let m = mass(&b);
    assert!(m.interconnects[0].volume_mm3.is_none() && has(&m, "hole-wall"));
}

/// PV-STAT-21.3, 21.6: without the thickness of the plating the copper in holes is unknown, and so is the total.
#[test]
fn an_unknown_wall_leaves_the_total_open() {
    let mut b = board();
    b.vias.push(Via::new(at(15.0, 5.0), mm(0.8), mm(0.3)));
    let m = mass(&b);
    assert!(m.volume_mm3.is_none() && m.whole.is_none() && m.copper.volume_mm3.is_none());
    assert!(m.heat_capacity_j_k.is_none() && m.interconnects[0].mass_g.is_none());
    let lands = 2.0 * (disc(0.8) - disc(0.3)) * 0.1;
    close(m.copper.layers_mm3, lands);
    close(m.known_volume_mm3, lands + 200.0 - disc(0.3));
    let known = m.known.as_ref().expect("the rest").mass_g;
    close(known, lands * 8.96e-3 + (200.0 - disc(0.3)) * 2e-3);
    let note = m
        .notes
        .iter()
        .find(|n| n.code == "model.statistics.hole-wall");
    assert_eq!(note.and_then(|n| n.count), Some(1));
}

fn four_layers(between: StackEntry) -> Board {
    let inner = Layer::Copper(1);
    let mut b = board();
    b.copper_layer_count = 3;
    b.stackup = vec![
        foil(TOP, 0.1),
        between,
        foil(inner, 0.1),
        laminate(0.5),
        foil(BOTTOM, 0.1),
    ];
    b.pads.push(land(15.0, 5.0, 10.0, 10.0, inner));
    b
}

/// PV-STAT-21.4: what fills the space beside inner copper is known by its volume, and by its mass where it is a film.
#[test]
fn the_space_beside_inner_copper_is_filled() {
    let m = mass(&four_layers(laminate(0.5)));
    let gap = row(&m, MassPart::GapFill);
    close(gap.volume_mm3, 10.0);
    assert_eq!((gap.layer, gap.mass_g), (Some(Layer::Copper(1)), None));
    close(m.volume_mm3, 220.0);
    assert!(m.whole.is_none() && has(&m, "gap-fill") && has(&m, "density"));
    close(m.without_density.volume_mm3, 10.0);
    close(m.without_density.percent, 100.0 * 10.0 / 220.0);

    let film = StackEntry {
        material: StackMaterial::Adhesive,
        ..laminate(0.5)
    };
    let m = mass(&four_layers(film));
    close(row(&m, MassPart::GapFill).mass_g, 0.02);
    close(m.whole.as_ref().map(|w| w.mass_g), 0.42 + 10.0 * 8.96e-3);

    let m = with(&four_layers(laminate(0.5)), &typical());
    let gap = row(&m, MassPart::GapFill);
    assert_eq!(gap.density_source, Some(DensitySource::Typical));
    assert!(m.is_estimated && m.whole.is_some());
}

/// PV-STAT-21.5: published densities count on request only, and are marked. A specific heat needs its unit.
#[test]
fn typical_figures_are_there_on_request_only() {
    let mut b = board();
    let plate = &mut b.stackup[1];
    plate.properties = ecad_model::stackup::MaterialProperties::default();
    plate.substance = "FR4".to_owned();
    let m = mass(&b);
    assert!(m.whole.is_none() && m.known.is_none() && !m.is_estimated);
    close(m.without_density.percent, 100.0);
    close(m.without_specific_heat.volume_mm3, 200.0);
    let m = with(&b, &typical());
    close(m.whole.as_ref().map(|w| w.mass_g), 200.0 * 1.85e-3);
    assert!(m.is_estimated && m.heat_capacity_j_k.is_none() && has(&m, "specific-heat"));

    let mut heat = |text: &str| {
        let other = &mut b.stackup[1].properties.other;
        other.insert("Material.Specific_Heat".to_owned(), text.to_owned());
        mass(&b).layers[1].specific_heat_j_gk
    };
    close(heat("0.95 J/(g·K)"), 0.95);
    close(heat("950J/kg-C"), 0.95);
    close(heat("0.95 kJ/kg °C"), 0.95);
    assert_eq!([heat("0.95"), heat("high"), heat("")], [None; 3]);
}

/// PV-STAT-21.3: fill and caps share the finished hole. The copper of a cap is not in the layer.
#[test]
fn filled_and_capped_holes_are_solid() {
    let mut b = board();
    b.plating.hole_wall = Some(mm(0.02));
    b.plating.cap = Some(mm(0.05));
    b.plating.fill = Some(HoleFill::Insulating);
    let mut via = Via::new(at(15.0, 5.0), mm(0.8), mm(0.4));
    via.protection = ViaProtection {
        filled: true,
        capped: true,
        ..ViaProtection::default()
    };
    b.vias.push(via);
    let m = mass(&b);
    let near = |a: Option<f64>, b: f64| (a.expect("a value") - b).abs() < 1e-5;
    let cap = &m.interconnects[1];
    assert_eq!((cap.kind, cap.count), (InterconnectKind::Cap, 1));
    assert!(near(cap.volume_mm3, disc(0.4) * 0.1));
    assert!(near(m.layers[0].area_mm2, disc(0.8) - disc(0.4)));
    let fill = m.materials.iter().find(|r| r.part == MassPart::HoleFill);
    let fill = fill.expect("a row");
    assert_eq!((fill.substance.as_str(), fill.mass_g), ("insulating", None));
    assert!(near(fill.volume_mm3, disc(0.4) * 1.1));
    // Nothing is open: the plate, and both lands with their caps.
    assert!(near(m.volume_mm3, 200.0 + 2.0 * disc(0.8) * 0.1));

    b.plating.cap = None;
    let m = mass(&b);
    assert!(m.volume_mm3.is_none() && has(&m, "cap") && has(&m, "fill"));
    b.vias[0].protection = ViaProtection {
        plugged: [true, false],
        ..ViaProtection::default()
    };
    let m = mass(&b);
    assert!(m.volume_mm3.is_none() && has(&m, "plug"));
}

/// PV-STAT-21.3: a hole cuts and plates only the layers that it passes.
#[test]
fn a_blind_hole_passes_its_own_layers_only() {
    let mut b = four_layers(laminate(0.5));
    b.plating.hole_wall = Some(mm(0.02));
    b.vias.push(Via {
        span: LayerSpan {
            from: TOP,
            to: Layer::Copper(1),
        },
        ..Via::new(at(15.0, 5.0), mm(0.8), mm(0.4))
    });
    let m = mass(&b);
    assert_eq!(m.interconnects[0].kind, InterconnectKind::BlindVia);
    let ring = disc(0.44) - disc(0.4);
    assert!((m.interconnects[0].volume_mm3.expect("a volume") - ring * 0.5).abs() < 1e-5);
    let plates = m.layers.iter().filter(|l| l.part == MassPart::Dielectric);
    let areas: Vec<_> = plates.filter_map(|l| l.area_mm2).collect();
    close(areas[0], 200.0 - disc(0.44));
    close(areas[1], 200.0);
    close(row(&m, MassPart::GapFill).volume_mm3, 10.0);
}

/// PV-STAT-21.3: copper on an edge lies inside the outline, over a whole contour or a part of it.
#[test]
fn plated_edges_take_the_place_of_laminate() {
    let mut b = board();
    b.plated_edges.push(PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: Some([at(30.0, 2.0), at(30.0, 8.0)]),
        net: None,
        span: LayerSpan::THROUGH,
        thickness: Some(mm(0.05)),
    });
    let volume = |m: &MassStatistics| m.interconnects[0].volume_mm3.expect("a volume");
    let m = mass(&b);
    assert_eq!(m.interconnects[0].kind, InterconnectKind::Edge);
    // The two round ends of the pen add half a disc of 0.1 mm.
    assert!((volume(&m) - (0.3 + disc(0.1) / 2.0) * 1.2).abs() < 1e-4);
    close(m.layers[1].area_mm2, 200.0 - volume(&m) / 1.2);
    // The same places the other way round run over the rest of the outline.
    b.plated_edges[0].part = Some([at(30.0, 8.0), at(30.0, 2.0)]);
    let rest = volume(&mass(&b));
    b.plated_edges[0].part = None;
    let whole = volume(&mass(&b));
    assert!((whole - (200.0 - 19.9 * 9.9) * 1.2).abs() < 1e-5, "{whole}");
    let ends = disc(0.1) * 1.2;
    assert!((rest + volume(&m) - whole - ends).abs() < 1e-4, "{rest}");
    b.plated_edges[0].thickness = None;
    assert!(has(&mass(&b), "edge-plating"));
    b.plated_edges[0].contour = EdgeContour::Cutout(9);
    assert!(mass(&b).volume_mm3.is_none());
}

/// PV-STAT-21.2: solder mask counts in the totals, and silkscreen and surface finish only in their rows.
#[test]
fn thin_films_are_in_no_total() {
    let mut b = board();
    let mask = Layer::SolderMask(Side::Top);
    let silk = Layer::Silkscreen(Side::Top);
    b.layers = [mask, silk].map(|l| LayerInfo::new(l, l.key())).to_vec();
    b.stackup
        .insert(0, entry(StackMaterial::SolderMask, Some(mask), 0.02));
    b.stackup
        .insert(0, entry(StackMaterial::Silkscreen, Some(silk), 0.01));
    b.finish_layers[0] = Some(ecad_model::stackup::SurfaceFinish {
        name: "ENIG".to_owned(),
        thickness: Some(mm(0.004)),
        ..Default::default()
    });
    let line = Shape::Line {
        start: at(12.0, 2.0),
        end: at(20.0, 2.0),
    };
    b.tracks.push(Track::new(silk, mm(0.2), line));
    b.pads.push(Pad {
        mask: [true, false],
        ..land(25.0, 5.0, 2.0, 2.0, TOP)
    });
    let m = mass(&b);
    close(row(&m, MassPart::SolderMask).volume_mm3, 196.0 * 0.02);
    let ink = row(&m, MassPart::Silkscreen).area_mm2.expect("an area");
    assert!((ink - 1.6 - disc(0.2)).abs() < 1e-3, "{ink}");
    close(row(&m, MassPart::SurfaceFinish).volume_mm3, 0.016);
    close(m.volume_mm3, 200.0 + 0.4 + 196.0 * 0.02);
    close(row(&m, MassPart::SolderMask).center_mm.map(|c| c[2]), 0.61);
    assert!(has(&m, "thin-films"));
}

/// PV-STAT-21.1: an area with a stack of its own has its own layers and heights.
#[test]
fn an_area_with_its_own_stack_counts_with_its_own_layers() {
    let mut b = board();
    b.pads.push(land(20.0, 5.0, 20.0, 10.0, TOP));
    b.stack_regions.push(StackRegion {
        name: "Tail".to_owned(),
        stack_name: "Flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(rect(25.0, 0.0, 5.0, 10.0)),
        layers: vec![foil(TOP, 0.05), laminate(0.2)],
        materials: Vec::new(),
        top: mm(0.3),
        bottom: mm(0.05),
    });
    let m = mass(&b);
    let volumes: Vec<_> = m
        .layers
        .iter()
        .map(|l| (l.stack_region, l.volume_mm3))
        .collect();
    assert_eq!(volumes.len(), 5);
    close(volumes[0].1, 15.0);
    close(volumes[1].1, 150.0);
    assert_eq!(volumes[3].0, Some(0));
    close(volumes[3].1, 2.5);
    close(volumes[4].1, 10.0);
    close(m.layers[3].center_mm.map(|c| c[2]), 0.275);
    close(m.volume_mm3, 177.5);
}

/// PV-STAT-21.9: a board without a stack-up has areas and no volumes, and missing thicknesses leave the rest.
#[test]
fn missing_data_gives_no_quantities() {
    let mut b = board();
    b.pads.push(land(12.5, 5.0, 5.0, 10.0, TOP));
    b.stackup.clear();
    let m = mass(&b);
    close(m.layers[0].area_mm2, 50.0);
    assert!(
        m.layers
            .iter()
            .all(|l| l.volume_mm3.is_none() && l.thickness_um.is_none())
    );
    assert!(m.volume_mm3.is_none() && m.known.is_none() && has(&m, "stack-up"));
    assert!(m.copper.layers_mm3.is_none() && m.copper.interconnects_mm3.is_none());

    let mut b = board();
    b.pads.push(land(12.5, 5.0, 5.0, 10.0, TOP));
    b.stackup[1].thickness = 0;
    let m = mass(&b);
    close(m.known_volume_mm3, 5.0);
    assert!(m.volume_mm3.is_none() && has(&m, "thickness"));
    let known = m.known.expect("copper");
    assert!(known.center_mm.is_none() && known.inertia.is_none());

    let mut b = board();
    b.outlines.clear();
    b.pads.push(land(12.5, 5.0, 5.0, 10.0, TOP));
    let m = mass(&b);
    close(m.copper.volume_mm3, 5.0);
    assert!(m.volume_mm3.is_none() && m.layers[1].area_mm2.is_none() && has(&m, "outline"));

    let mut b = board();
    b.stackup.pop();
    let m = mass(&b);
    assert!(m.copper.volume_mm3.is_none() && has(&m, "copper-layer"));
    let m = mass(&Board::default());
    assert!(m.whole.is_none() && m.known_volume_mm3 == 0.0);
}

/// PV-STAT-21.9: figures without a meaning are not used.
#[test]
fn damaged_figures_do_not_count() {
    let mut b = board();
    b.plating.hole_wall = Some(-5);
    b.stackup[1].properties.density_g_cm3 = Some(f64::NAN);
    b.vias.push(Via::new(at(15.0, 5.0), mm(0.8), mm(0.3)));
    b.vias.push(Via::new(at(17.0, 5.0), 0, 0));
    let m = mass(&b);
    assert!(m.layers[1].density_g_cm3.is_none() && m.interconnects[0].volume_mm3.is_none());
    assert_eq!(m.interconnects[0].count, 1);
}

/// PV-STAT-21.3: a back drill takes the wall away, up to the last copper layer that the wall still reaches.
#[test]
fn a_back_drill_takes_the_wall_away() {
    let mut b = four_layers(laminate(0.5));
    b.plating.hole_wall = Some(mm(0.02));
    b.vias.push(Via::new(at(15.0, 5.0), 0, mm(0.4)));
    let volume = |b: &Board| mass(b).interconnects[0].volume_mm3.expect("a volume");
    let ring = disc(0.44) - disc(0.4);
    // The inner layer is copper around the hole, and the outer ones have none.
    assert!((volume(&b) - ring * 1.2).abs() < 1e-5);
    b.holes.push(Hole {
        position: at(15.0, 5.0),
        drill: Drill {
            diameter: mm(0.8),
            ..Drill::default()
        },
        span: Some(only(BOTTOM)),
        ..Hole::default()
    });
    assert!((volume(&b) - ring * 0.6).abs() < 1e-5);
}

fn only(layer: Layer) -> LayerSpan {
    LayerSpan {
        from: layer,
        to: layer,
    }
}

/// PV-STAT-21.1, 21.9: a thickness that the reader filled in gives no volume, mass or height.
#[test]
fn an_assumed_thickness_is_unknown() {
    let mut b = board();
    b.plating.hole_wall = Some(mm(0.02));
    b.pads.push(land(12.5, 5.0, 5.0, 10.0, TOP));
    b.vias.push(Via::new(at(20.0, 5.0), mm(0.8), mm(0.4)));
    b.fabrication.assumed_layers = vec![1];
    let m = mass(&b);
    let plate = &m.layers[1];
    assert!(plate.thickness_um.is_none() && plate.volume_mm3.is_none() && plate.mass_g.is_none());
    assert!(m.volume_mm3.is_none() && m.whole.is_none() && has(&m, "thickness"));
    assert!(m.layers[0].volume_mm3.is_some() && m.layers[0].center_mm.is_none());
    // The wall of the via runs through that layer.
    assert!(m.interconnects[0].volume_mm3.is_none() && has(&m, "hole-wall"));
}

/// PV-STAT-21.3: the copper in a hole is unknown when nothing says whether it is plated.
#[test]
fn a_hole_of_unknown_plating_has_unknown_copper() {
    let mut b = board();
    b.plating.hole_wall = Some(mm(0.02));
    for plated in [true, false] {
        b.holes = vec![Hole {
            position: at(15.0, 5.0),
            drill: Drill {
                diameter: mm(0.4),
                plated,
                ..Drill::default()
            },
            ..Hole::default()
        }];
        b.fabrication.holes = vec![HoleRecord::new(Owner::Hole(0))];
        let m = mass(&b);
        assert_eq!(m.interconnects.len(), 1);
        assert!(m.interconnects[0].volume_mm3.is_none() && m.volume_mm3.is_none());
        assert!(has(&m, "hole-wall"));
        b.fabrication.holes[0].plating = Evidence::Stated;
        assert!(mass(&b).volume_mm3.is_some());
    }
}

/// PV-STAT-21.6: the area of a material is unknown when that of one of its layers is.
#[test]
fn the_area_of_a_material_needs_all_its_layers() {
    let mut b = board();
    b.pads.push(land(12.5, 5.0, 5.0, 10.0, TOP));
    let copper = |m: &MassStatistics| {
        let row = m.materials.iter().find(|r| r.part == MassPart::Copper);
        row.expect("a row").area_mm2
    };
    close(copper(&mass(&b)), 50.0);
    // A layer that the board does not have.
    b.stackup.insert(2, foil(Layer::Copper(5), 0.1));
    let m = mass(&b);
    assert!(copper(&m).is_none());
    close(m.layers[0].area_mm2, 50.0);
}

/// PV-STAT-6.1: the statistics are saved and read back.
#[cfg(feature = "serde")]
#[test]
fn mass_is_saved_as_json() {
    let mut b = board();
    b.pads.push(land(12.0, 5.0, 4.0, 8.0, TOP));
    let m = mass(&b);
    let text = serde_json::to_string(&m).expect("JSON");
    let again: MassStatistics = serde_json::from_str(&text).expect("the same");
    assert_eq!(again.layers.len(), m.layers.len());
    assert_eq!(
        (again.interconnects, again.notes),
        (m.interconnects, m.notes)
    );
}
