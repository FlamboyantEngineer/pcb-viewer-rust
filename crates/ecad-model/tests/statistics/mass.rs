//! Material quantities, mass and inertia of boards small enough to work out by hand (`specs/STATISTICS-MASS.md`).

use ecad_model::Board;
use ecad_model::Owner;
use ecad_model::board::{
    BoardText, Drill, EdgeContour, Graphic, Hole, HoleFill, Net, Pad, PadKind, PlatedEdge,
    StackRegion, Track, Via, ViaMask, ViaProtection, Zone,
};
use ecad_model::fabrication::{DiameterBasis, Evidence, HoleFunction, HoleRecord};
use ecad_model::geometry::{Contour, Polygon, Shape, Text, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::stackup::{MaterialProperties, SurfaceFinish};
use ecad_model::statistics::mass::{
    DensitySource, InterconnectKind, LayerMass, MassFigure, MassPart, MassProperties,
    MassStatistics, MissingFigures,
};
use ecad_model::statistics::{DetailOptions, Measurements, Provenance, StatisticsOptions};

use crate::common::{BOTTOM, MASK, TOP, area, at, disc, entry, land, rect, round_hole};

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
    b.holes.push(round_hole(15.0, 5.0, 0.4, true));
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
    plate.properties = MaterialProperties::default();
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

/// PV-STAT-21.2: solder mask counts in the structural subtotal, and silkscreen and surface finish do not.
#[test]
fn thin_films_are_not_in_the_structural_subtotal() {
    let mut b = board();
    let mask = Layer::SolderMask(Side::Top);
    let silk = Layer::Silkscreen(Side::Top);
    b.layers = [mask, silk].map(|l| LayerInfo::new(l, l.key())).to_vec();
    b.stackup
        .insert(0, entry(StackMaterial::SolderMask, Some(mask), 0.02));
    b.stackup
        .insert(0, entry(StackMaterial::Silkscreen, Some(silk), 0.01));
    b.finish_layers[0] = Some(SurfaceFinish {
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

const INK: Layer = Layer::Silkscreen(Side::Top);

fn material(density: f64, heat: &str) -> MaterialProperties {
    MaterialProperties {
        density_g_cm3: Some(density),
        other: [("SpecificHeat".to_owned(), heat.to_owned())].into(),
        ..MaterialProperties::default()
    }
}

/// The board with thin films on one half only: a land of 2 mm by 2 mm at (25, 5) in an opening of its size, its finish
/// of 4 µm, solder mask of 20 µm, and ink of 4 mm by 2 mm by 10 µm at (13, 2).
fn coated() -> Board {
    let mut b = board();
    b.layers = [MASK, INK].map(|l| LayerInfo::new(l, l.key())).to_vec();
    let film = |of, layer, thickness, properties| StackEntry {
        properties,
        ..entry(of, Some(layer), thickness)
    };
    let mask = film(
        StackMaterial::SolderMask,
        MASK,
        0.02,
        material(1.5, "1.2 J/gK"),
    );
    let ink = film(
        StackMaterial::Silkscreen,
        INK,
        0.01,
        material(1.25, "2 J/gK"),
    );
    b.stackup.splice(0..0, [ink, mask]);
    b.finish_layers[0] = Some(SurfaceFinish {
        name: "ENIG".to_owned(),
        thickness: Some(mm(0.004)),
        ..SurfaceFinish::default()
    });
    b.fabrication.finishes[0] = material(8.0, "0.4 J/gK");
    let ink = rect(11.0, 1.0, 4.0, 2.0);
    b.zones.push(Zone {
        fill: vec![Polygon::simple(ink.clone())],
        ..Zone::new(INK, ink)
    });
    b.pads.push(Pad {
        mask: [true, false],
        ..land(25.0, 5.0, 2.0, 2.0, TOP)
    });
    b
}

/// PV-STAT-21.17: without a stated density a finish has that of its kind, which the figures tell.
#[test]
fn a_finish_without_a_stated_density_has_that_of_its_kind() {
    let stated = mass(&coated());
    let mut b = finished_via();
    b.fabrication.finishes = Default::default();
    let m = mass(&b);
    let finish = row(&m, MassPart::SurfaceFinish);
    close(finish.density_g_cm3, 8.1);
    assert_eq!(finish.density_source, Some(DensitySource::Typical));
    close(finish.mass_g, 0.016 * 8.1e-3);
    let walls = m.plated_finish.as_ref().expect("a finish");
    close(
        walls.whole.as_ref().map(|w| w.mass_g),
        film() * 1.2 * 8.1e-3,
    );
    // The finished board is whole and an estimate. The structural subtotal has no finish in it.
    assert!(m.finished.whole.is_some() && !m.is_estimated);
    assert_eq!(m.finished.provenance, Provenance::Assumed);
    assert_eq!(stated.finished.provenance, Provenance::Stated);
    // The specific heat has no such figure.
    assert!(m.finished.heat_capacity_j_k.is_none());
    assert!(
        m.missing
            .iter()
            .all(|p| p.figures == [MassFigure::SpecificHeat])
    );

    // What the source states wins.
    let m = mass(&coated());
    let finish = row(&m, MassPart::SurfaceFinish);
    close(finish.density_g_cm3, 8.0);
    assert_eq!(finish.density_source, Some(DensitySource::Stated));

    // A name alone gives no thickness, so no mass either.
    let mut b = coated();
    b.fabrication.finishes = Default::default();
    b.finish_layers = [None, None];
    b.finish = Some("ENIG".to_owned());
    let m = mass(&b);
    close(row(&m, MassPart::SurfaceFinish).density_g_cm3, 8.1);
    assert!(m.finished.whole.is_none());
    assert!(m.missing[0].figures.contains(&MassFigure::Thickness));
}

/// PV-STAT-21.17: missing ink mass does not hide that the known finish mass is an estimate.
#[test]
fn the_known_part_of_an_incomplete_mass_can_be_an_estimate() {
    let mut b = coated();
    b.stackup[0].properties.density_g_cm3 = None;
    assert!(!mass(&b).finished.known_is_estimated);
    b.fabrication.finishes = Default::default();
    let m = mass(&b);
    assert!(m.finished.known.is_some() && m.finished.known_is_estimated);
    assert!(m.finished.whole.is_none() && !m.is_estimated);
    assert_eq!(m.finished.provenance, Provenance::Unavailable);
    b.finish_layers[0].as_mut().unwrap().thickness = None;
    assert!(!mass(&b).finished.known_is_estimated);
}

/// PV-STAT-21.18: on request a finish that is known by its name only has the usual thickness, which the row tells.
#[test]
fn a_finish_has_its_usual_thickness_on_request_only() {
    let mut options = DetailOptions::default();
    options.nominal_finish_thickness = true;
    let mut b = finished_via();
    let stated = with(&b, &options);
    assert_eq!(stated, mass(&b));
    assert!(!row(&stated, MassPart::SurfaceFinish).has_nominal_thickness);

    b.finish_layers = [None, None];
    b.finish = Some("ENIG".to_owned());
    assert!(mass(&b).finished.whole.is_none());
    let m = with(&b, &options);
    let finish = row(&m, MassPart::SurfaceFinish);
    close(finish.thickness_um, 4.57);
    close(finish.volume_mm3, 4.0 * 0.004_57);
    assert!(finish.has_nominal_thickness);
    // The stated density of 8 stays, and the totals are assumed for the thickness alone.
    assert_eq!(finish.density_source, Some(DensitySource::Stated));
    for total in [
        Some(&m.finished),
        m.surface_finish.as_ref(),
        m.plated_finish.as_ref(),
    ] {
        let total = total.expect("a total");
        assert!(total.whole.is_some());
        assert_eq!(total.provenance, Provenance::Assumed);
    }
    assert!(m.missing.is_empty() && !m.is_estimated);

    // A finish that nothing is known of stays open.
    b.finish = Some("Special".to_owned());
    let m = with(&b, &options);
    assert!(m.finished.whole.is_none());
    assert!(!row(&m, MassPart::SurfaceFinish).has_nominal_thickness);
}

/// A block: its mass, centre and size.
type Block = (f64, [f64; 3], [f64; 3]);

const PLATE: Block = (0.4, [20.0, 5.0, 0.0], [20.0, 10.0, 1.0]);
const LAND: Block = (0.003_584, [25.0, 5.0, 0.55], [2.0, 2.0, 0.1]);
/// The mask of the whole face and, as a negative mass, its opening.
const COVER: Block = (0.006, [20.0, 5.0, 0.61], [20.0, 10.0, 0.02]);
const OPENING: Block = (-0.000_12, [25.0, 5.0, 0.61], [2.0, 2.0, 0.02]);
const LEGEND: Block = (0.000_1, [13.0, 2.0, 0.625], [4.0, 2.0, 0.01]);
const GOLD: Block = (0.000_128, [25.0, 5.0, 0.602], [2.0, 2.0, 0.004]);

/// The mass, the centre, and the moments and products of inertia of blocks, by the formulas for each.
fn assembled(blocks: &[Block]) -> (f64, [f64; 3], [f64; 3], [f64; 3]) {
    let mass: f64 = blocks.iter().map(|b| b.0).sum();
    let center = [0, 1, 2].map(|k| blocks.iter().map(|b| b.0 * b.1[k]).sum::<f64>() / mass);
    let sum = |of: &dyn Fn([f64; 3], [f64; 3]) -> f64| -> f64 {
        let away = |b: &Block| [0, 1, 2].map(|k| b.1[k] - center[k]);
        blocks.iter().map(|b| b.0 * of(away(b), b.2)).sum()
    };
    let moments = [(1, 2), (0, 2), (0, 1)]
        .map(|(i, k)| sum(&|d, s| d[i] * d[i] + d[k] * d[k] + (s[i] * s[i] + s[k] * s[k]) / 12.0));
    let products = [(0, 1), (0, 2), (1, 2)].map(|(i, k)| -sum(&|d, _| d[i] * d[k]));
    (mass, center, moments, products)
}

#[track_caller]
fn lies_as(found: Option<&MassProperties>, blocks: &[Block]) {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    let found = found.expect("a mass");
    let (mass, center, moments, products) = assembled(blocks);
    near(found.mass_g, mass);
    let inertia = found.inertia.expect("an inertia");
    for k in 0..3 {
        near(found.center_mm.expect("a centre")[k], center[k]);
        near(inertia.moments_g_mm2[k], moments[k]);
        near(inertia.products_g_mm2[k], products[k]);
    }
}

/// PV-STAT-21.10, 21.11: ink and finish are known apart, and the finished board has both. The other totals keep the rest.
#[test]
fn permanent_coatings_are_in_the_finished_board() {
    let m = mass(&coated());
    let near = |a: Option<f64>, b: f64| (a.expect("a value") - b).abs() < 1e-9;
    let body = [PLATE, LAND, COVER, OPENING];
    let all = [PLATE, LAND, COVER, OPENING, LEGEND, GOLD];
    assert!(near(m.volume_mm3, 204.32));
    lies_as(m.whole.as_ref(), &body);
    assert!(near(m.heat_capacity_j_k, 0.408_435_84));

    let ink = m.legend.as_ref().expect("ink");
    assert!(near(ink.volume_mm3, 0.08) && near(ink.heat_capacity_j_k, 0.000_2));
    lies_as(ink.whole.as_ref(), &[LEGEND]);
    let gold = m.surface_finish.as_ref().expect("a finish");
    assert!(near(gold.volume_mm3, 0.016) && near(gold.heat_capacity_j_k, 0.000_051_2));
    lies_as(gold.whole.as_ref(), &[GOLD]);
    let row = row(&m, MassPart::SurfaceFinish);
    assert!(near(row.mass_g, 0.000_128) && near(row.center_mm.map(|c| c[2]), 0.602));

    let finished = &m.finished;
    assert!(near(finished.volume_mm3, 204.416));
    assert!(near(finished.whole.as_ref().map(|w| w.mass_g), 0.409_692));
    assert!(near(finished.heat_capacity_j_k, 0.408_687_04));
    lies_as(finished.whole.as_ref(), &all);
    // Worked out by hand from the six blocks.
    let center = finished.whole.as_ref().and_then(|w| w.center_mm);
    let center = center.expect("a centre");
    assert!((center[0] - 20.042_129_209_259).abs() < 1e-9, "{center:?}");
    assert!((center[1] - 4.999_267_742_597).abs() < 1e-9, "{center:?}");
    assert!((center[2] - 0.013_906_925_202).abs() < 1e-9, "{center:?}");
    assert_eq!(finished.whole, finished.known);
    assert_eq!(finished.provenance, Provenance::Stated);
    assert!(
        m.missing.is_empty() && !has(&m, "coating"),
        "{:?}",
        m.missing
    );
}

fn add_bottom_mask(b: &mut Board) {
    let layer = Layer::SolderMask(Side::Bottom);
    b.layers.push(LayerInfo::new(layer, "B.Mask"));
    b.stackup
        .push(entry(StackMaterial::SolderMask, Some(layer), 0.02));
}

/// PV-STAT-21.8, 21.10: the finish of the bottom lies below the copper there.
#[test]
fn the_finish_of_the_bottom_hangs_below_it() {
    let mut b = coated();
    add_bottom_mask(&mut b);
    b.pads[0].copper = None;
    b.pads[0].mask = [true, true];
    b.finish_layers.swap(0, 1);
    b.fabrication.finishes.swap(0, 1);
    b.pads.push(land(15.0, 5.0, 2.0, 2.0, BOTTOM));
    b.pads[1].mask = [false, true];
    let m = mass(&b);
    let finish = row(&m, MassPart::SurfaceFinish);
    assert_eq!(finish.layer, Some(BOTTOM));
    let center = finish.center_mm.expect("a centre");
    assert!((center[2] + 0.602).abs() < 1e-9, "{center:?}");
}

/// PV-STAT-21.11, 21.12: a coating that lacks a figure leaves what needs it open. What is known stays.
#[test]
fn a_coating_without_a_figure_leaves_the_finished_board_open() {
    let whole = mass(&coated());
    let check = |b: &Board, part, figures: &[MassFigure]| {
        let m = mass(b);
        assert_eq!(m.missing.len(), 1, "{:?}", m.missing);
        assert_eq!(
            (m.missing[0].part, m.missing[0].figures.as_slice()),
            (part, figures)
        );
        // The structural subtotal is as before.
        assert_eq!((&m.whole, m.volume_mm3), (&whole.whole, whole.volume_mm3));
        assert_eq!(m.heat_capacity_j_k, whole.heat_capacity_j_k);
        assert!(m.finished.heat_capacity_j_k.is_none() && has(&m, "coating"));
        m
    };
    let ink = MassPart::Silkscreen;
    let gold = MassPart::SurfaceFinish;
    let unplaced = [PLATE, LAND, COVER, OPENING];

    let mut b = coated();
    b.stackup[0].properties.density_g_cm3 = None;
    let m = check(&b, ink, &[MassFigure::Density]);
    close(m.finished.volume_mm3, 204.416);
    assert!(m.finished.whole.is_none());
    assert_eq!(m.finished.provenance, Provenance::Unavailable);
    lies_as(
        m.finished.known.as_ref(),
        &[PLATE, LAND, COVER, OPENING, GOLD],
    );
    let legend = m.legend.expect("ink");
    close(legend.volume_mm3, 0.08);
    assert!(legend.whole.is_none() && legend.known.is_none());
    assert_eq!(m.surface_finish, whole.surface_finish);

    let mut b = coated();
    b.stackup[0].properties.other.clear();
    let m = check(&b, ink, &[MassFigure::SpecificHeat]);
    assert_eq!(m.finished.whole, whole.finished.whole);
    let rest = m.finished.known_heat_capacity_j_k;
    assert!((rest - 0.408_487_04).abs() < 1e-9, "{rest}");

    let mut b = coated();
    b.stackup[0].thickness = 0;
    let m = check(&b, ink, &[MassFigure::Thickness]);
    assert!(m.finished.volume_mm3.is_none() && m.finished.whole.is_none());
    assert!((m.finished.known_volume_mm3 - 204.336).abs() < 1e-9);

    let mut b = coated();
    b.fabrication.finishes = Default::default();
    b.finish_layers[0].as_mut().unwrap().name = "Special".to_owned();
    let missing = [MassFigure::Density, MassFigure::SpecificHeat];
    let m = check(&b, gold, &missing);
    assert!(m.finished.volume_mm3.is_some() && m.finished.whole.is_none());

    // Only its name is known.
    b.finish_layers = [None, None];
    b.finish = Some("Special".to_owned());
    let missing = [
        MassFigure::Thickness,
        MassFigure::Density,
        MassFigure::SpecificHeat,
    ];
    let m = check(&b, gold, &missing);
    close(m.missing[0].area_mm2, 4.0);
    assert!(m.finished.volume_mm3.is_none());

    // A text has no area until it is turned into graphics.
    let mut b = coated();
    b.texts
        .push(BoardText::new(INK, Text::new("R1", at(12.0, 8.0))));
    let m = check(&b, ink, &[MassFigure::Area]);
    assert!(m.finished.whole.is_none() && m.legend.is_some_and(|l| l.whole.is_none()));

    // Ink on a layer that the stack-up does not list.
    let mut b = coated();
    b.stackup.remove(0);
    let m = check(&b, ink, &missing);
    close(m.missing[0].area_mm2, 8.0);
    assert!(m.legend.is_some_and(|l| l.volume_mm3.is_none()));
    lies_as(
        m.finished.known.as_ref(),
        &[&unplaced[..], &[GOLD]].concat(),
    );
}

/// PV-STAT-21.11: a coating that the source does not mention, one that covers nothing and bare copper lack nothing.
#[test]
fn what_is_not_there_is_not_missing() {
    let mut b = coated();
    b.stackup.remove(0);
    b.zones.clear();
    b.finish_layers = [None, None];
    for finish in [None, Some("None"), Some("Bare copper")] {
        b.finish = finish.map(str::to_owned);
        let m = mass(&b);
        assert!(m.legend.is_none() && m.surface_finish.is_none() && m.missing.is_empty());
        assert_eq!(
            (&m.finished.whole, m.finished.volume_mm3),
            (&m.whole, m.volume_mm3)
        );
        assert!(!has(&m, "coating") && !has(&m, "thin-films"));
    }
    // A film that has no figures, on no copper: the bottom has none.
    b.finish_layers[1] = Some(SurfaceFinish::default());
    add_bottom_mask(&mut b);
    assert!(mass(&b).surface_finish.is_none());
    b.finish = Some("OSP".to_owned());
    assert!(mass(&b).surface_finish.is_some());
}

/// PV-STAT-21.11, 21.12: solder mask that the stack-up does not list, unknown laminate and typical figures.
#[test]
fn the_finished_board_needs_every_part() {
    let mut b = coated();
    b.stackup.remove(1);
    let m = mass(&b);
    assert!(m.whole.is_some() && m.finished.volume_mm3.is_none());
    assert_eq!(m.missing.len(), 1);
    assert_eq!(
        (m.missing[0].part, m.missing[0].layer),
        (MassPart::SolderMask, Some(MASK))
    );
    close(m.missing[0].area_mm2, 196.0);

    let mut b = coated();
    b.stackup[3].properties = MaterialProperties::default();
    b.stackup[3].substance = "FR4".to_owned();
    let m = mass(&b);
    assert!(m.whole.is_none() && m.finished.whole.is_none());
    let lacks = [MassFigure::Density, MassFigure::SpecificHeat];
    assert_eq!(
        (m.missing[0].stack_entry, &m.missing[0].figures[..]),
        (Some(3), &lacks[..])
    );
    let m = with(&b, &typical());
    assert_eq!(m.finished.provenance, Provenance::Assumed);
    assert_eq!(m.legend.map(|l| l.provenance), Some(Provenance::Stated));

    b = coated();
    b.vias.push(Via::new(at(15.0, 7.0), mm(0.8), mm(0.4)));
    let m = mass(&b);
    let wall = m.missing.iter().find(|p| p.figures == [MassFigure::Volume]);
    assert_eq!(wall.map(|w| w.part), Some(MassPart::Copper));

    // What the reader inferred of a hole is in the mass.
    b.plating.hole_wall = Some(mm(0.02));
    b.fabrication.holes.push(HoleRecord {
        plating: Evidence::Inferred,
        span: Evidence::Stated,
        basis: DiameterBasis::Finished,
        ..HoleRecord::new(Owner::Via(0))
    });
    let m = mass(&b);
    assert!(m.missing.is_empty() && m.finished.whole.is_some());
    assert_eq!(m.finished.provenance, Provenance::Inferred);

    b = coated();
    b.stackup.clear();
    let m = mass(&b);
    assert!(m.finished.volume_mm3.is_none() && !m.missing.is_empty());
    close(m.surface_finish.and_then(|f| f.volume_mm3), 0.016);
}

/// PV-STAT-21.8: ink over a mask of unknown thickness has no known height, and paste carries none.
#[test]
fn ink_needs_the_height_of_what_it_lies_on() {
    let mut b = coated();
    let paste = entry(StackMaterial::SolderPaste, None, 0.1);
    b.stackup.insert(1, paste);
    assert_eq!(mass(&b).finished, mass(&coated()).finished);
    b.stackup[2].thickness = 0;
    let m = mass(&b);
    assert!(row(&m, MassPart::Silkscreen).center_mm.is_none());
    let known = m.finished.known.expect("the rest");
    assert!(known.center_mm.is_none() && known.mass_g > 0.4);
    assert!(m.known.is_some_and(|k| k.center_mm.is_some()));
}

/// PV-STAT-21.10: the finish lies at the height that the copper has in each area with a stack of its own.
#[test]
fn the_finish_follows_the_stack_of_each_area() {
    let mut b = coated();
    b.stack_regions.push(StackRegion {
        name: "Tail".to_owned(),
        stack_name: "Flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(rect(25.0, 0.0, 5.0, 10.0)),
        layers: vec![
            entry(StackMaterial::SolderMask, Some(MASK), 0.02),
            foil(TOP, 0.05),
            laminate(0.2),
        ],
        materials: Vec::new(),
        top: mm(0.3),
        bottom: mm(0.05),
    });
    let m = mass(&b);
    let finish = row(&m, MassPart::SurfaceFinish);
    // Half of the land is on each side of the border.
    let height = finish.center_mm.map(|c| c[2]).expect("a height");
    assert!(
        (height - f64::midpoint(0.602, 0.302)).abs() < 1e-9,
        "{height}"
    );
}

/// PV-STAT-21.10: an area without copper on the side needs no height for the finish, when the finish ends at its border
/// at any angle.
#[test]
fn a_finish_up_to_an_area_without_copper_has_a_centre() {
    for degrees in [0.0_f64, 17.0, 30.0, 45.0, 61.0] {
        for step in 0..6 {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let ring = |corners: &[[f64; 2]]| {
                let turned = corners
                    .iter()
                    .map(|&[x, y]| at(x * cos - y * sin, x * sin + y * cos));
                Contour::from_points(&turned.collect::<Vec<_>>())
            };
            let d = 0.37 * f64::from(step);
            let land = ring(&[[5.0, 2.0 + d], [40.0, 3.0], [40.0, 20.0 - d], [5.0, 20.0]]);
            let mut b = coated();
            b.zones.clear();
            b.pads.clear();
            b.outlines = vec![ring(&[[0.0, 0.0], [50.0, 0.0], [50.0, 25.0], [0.0, 25.0]])];
            b.graphics = vec![area(TOP, land.clone()), area(MASK, land)];
            b.stack_regions.push(StackRegion {
                name: "Tail".to_owned(),
                stack_name: "Flex".to_owned(),
                is_flex: true,
                polygon: Polygon::simple(ring(&[
                    [40.0, 0.0],
                    [50.0, 0.0],
                    [50.0, 25.0],
                    [40.0, 25.0],
                ])),
                layers: vec![laminate(0.2), foil(BOTTOM, 0.1)],
                materials: Vec::new(),
                top: mm(0.3),
                bottom: mm(0.0),
            });
            let m = mass(&b);
            let finish = row(&m, MassPart::SurfaceFinish);
            assert!(finish.center_mm.is_some(), "{degrees} {step}: {finish:?}");
        }
    }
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
        span: Some(LayerSpan::on(BOTTOM)),
        ..round_hole(15.0, 5.0, 0.8, false)
    });
    assert!((volume(&b) - ring * 0.6).abs() < 1e-5);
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
        b.holes = vec![round_hole(15.0, 5.0, 0.4, plated)];
        b.fabrication.holes = vec![HoleRecord::new(Owner::Hole(0))];
        let m = mass(&b);
        assert_eq!(m.interconnects.len(), 1);
        assert!(m.interconnects[0].volume_mm3.is_none() && m.volume_mm3.is_none());
        assert!(has(&m, "hole-wall"));
        b.fabrication.holes[0].plating = Evidence::Stated;
        // The size of the barrel takes that of the finished hole or of the tool.
        assert_eq!(mass(&b).volume_mm3.is_some(), !plated);
        b.fabrication.holes[0].basis = DiameterBasis::Finished;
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
    let mut b = coated();
    b.stackup[0].thickness = 0;
    let m = mass(&b);
    let mut text = serde_json::to_value(&m).expect("JSON");
    let again: MassStatistics = serde_json::from_value(text.clone()).expect("the same");
    assert_eq!(again.layers.len(), m.layers.len());
    assert!(!again.missing.is_empty() && again.missing == m.missing);
    // As it was before the finished board had totals of its own.
    let fields = text.as_object_mut().expect("fields");
    for field in ["legend", "surface_finish", "finished", "missing"] {
        fields.remove(field).expect("a field");
    }
    let old: MassStatistics = serde_json::from_value(text).expect("the old form");
    assert!(old.missing.is_empty() && old.finished.volume_mm3.is_none());
    assert_eq!(
        (again.interconnects, again.notes),
        (m.interconnects, m.notes)
    );
}

/// PV-STAT-21.3, 13.12: the barrel is that of the drilling statistics. Two diameters that contradict each other, or one of
/// which nobody says what it is, give no wall in either.
#[test]
fn the_wall_is_that_of_the_drilling_statistics() {
    let mut b = board();
    b.plating.hole_wall = Some(mm(0.02));
    b.vias.push(Via::new(at(15.0, 5.0), 0, mm(0.4)));
    let both = |b: &Board| {
        let measured = Measurements::new(b, &StatisticsOptions::default());
        let options = DetailOptions::default();
        let drilled = measured.drilling(&options).rows[0].drilled_diameter_mm;
        let mass = measured.mass(&options);
        (drilled, mass.interconnects[0].volume_mm3)
    };
    let record = |basis| HoleRecord {
        plating: Evidence::Stated,
        span: Evidence::Stated,
        basis,
        ..HoleRecord::new(Owner::Via(0))
    };
    for (basis, outer, inner) in [
        (DiameterBasis::Finished, 0.44, 0.4),
        (DiameterBasis::Drilled, 0.4, 0.36),
    ] {
        b.fabrication.holes = vec![record(basis)];
        let (drilled, volume) = both(&b);
        close(drilled, outer);
        close(volume, (disc(outer) - disc(inner)) * 1.2);
    }
    b.fabrication.holes = vec![record(DiameterBasis::Unspecified)];
    assert_eq!(both(&b), (None, None));
    b.fabrication.holes.clear();
    b.vias.push(Via::new(at(15.0, 5.0), 0, mm(0.5)));
    assert_eq!(both(&b), (None, None));
}

/// [`coated`] with a mask and the same finish of 4 µm on both sides, and a via of 0.4 mm that the masks leave open.
fn finished_via() -> Board {
    let mut b = coated();
    let mask = Layer::SolderMask(Side::Bottom);
    b.layers.push(LayerInfo::new(mask, "B.Mask"));
    b.stackup.push(StackEntry {
        layer: Some(mask),
        ..b.stackup[1].clone()
    });
    b.finish_layers[1] = b.finish_layers[0].clone();
    b.fabrication.finishes[1] = b.fabrication.finishes[0].clone();
    b.plating.hole_wall = Some(mm(0.02));
    let open = ViaMask::Open { diameter: mm(0.5) };
    b.vias.push(Via {
        mask: [open; 2],
        ..Via::new(at(15.0, 7.0), 0, mm(0.4))
    });
    b
}

/// The finish of 4 µm on the wall of that via, for each millimetre of its depth.
fn film() -> f64 {
    disc(0.4) - disc(0.392)
}

fn near(value: impl Into<Option<f64>>, expected: f64) {
    let value = value.into().expect("a value");
    assert!(
        (value - expected).abs() <= 2e-4 * expected,
        "{value} {expected}"
    );
}

/// PV-STAT-21.14: the finish covers the wall of an open hole from face to face, and counts in the finished board.
#[test]
fn an_open_hole_has_finish_on_its_wall() {
    let b = finished_via();
    let m = mass(&b);
    let walls = m.plated_finish.as_ref().expect("a finish");
    close(walls.volume_mm3, film() * 1.2);
    let whole = walls.whole.as_ref().expect("a mass");
    let grams = film() * 1.2 * 8.0e-3;
    close(whole.mass_g, grams);
    let center = whole.center_mm.expect("a centre");
    assert!((center[0] - 15.0).abs() < 1e-6 && (center[1] - 7.0).abs() < 1e-6);
    assert!(center[2].abs() < 1e-9);
    // A thin tube: its mass times the square of its radius.
    let [_, _, about_axis] = whole.inertia.expect("an inertia").moments_g_mm2;
    near(
        about_axis,
        grams * (0.2_f64.powi(2) + 0.196_f64.powi(2)) / 2.0,
    );
    close(walls.heat_capacity_j_k, grams * 0.4);
    // The totals of the finished board are those of its parts.
    let parts = [&m.legend, &m.surface_finish, &m.plated_finish];
    let films: f64 = parts
        .map(|p| p.as_ref().unwrap().volume_mm3.unwrap())
        .iter()
        .sum();
    close(m.finished.volume_mm3, m.volume_mm3.unwrap() + films);
    assert!(m.missing.is_empty() && !has(&m, "wall-finish") && !has(&m, "coating"));
    // The row of the layer has the exposed copper only.
    close(row(&m, MassPart::SurfaceFinish).volume_mm3, 0.016);
}

/// PV-STAT-21.14: a hole that is closed has no finish inside, and one that is open at one end has that of its side.
#[test]
fn a_closed_hole_has_no_finish_inside() {
    let volume = |b: &Board| mass(b).plated_finish.map(|f| f.volume_mm3);
    let with = |change: fn(&mut Via)| {
        let mut b = finished_via();
        b.plating.cap = Some(mm(0.02));
        change(&mut b.vias[0]);
        volume(&b)
    };
    assert_eq!(with(|v| v.mask = [ViaMask::Covered; 2]), None);
    assert_eq!(with(|v| v.protection.filled = true), None);
    assert_eq!(with(|v| v.protection.capped = true), None);
    assert_eq!(with(|v| v.protection.covered = [true; 2]), None);
    assert_eq!(with(|v| v.protection.plugged = [true; 2]), None);
    // A blind via ends inside.
    let whole = with(|v| v.mask[0] = ViaMask::Covered).flatten();
    close(whole, film() * 1.2);
    let mut b = finished_via();
    b.vias[0].mask[1] = ViaMask::Covered;
    b.finish_layers[1] = None;
    close(volume(&b).flatten(), film() * 1.2);
    b.vias[0].mask.reverse();
    assert_eq!(volume(&b), None);
    // An unplated hole has no copper to finish, and bare copper is no finish.
    let mut b = finished_via();
    b.vias.clear();
    b.holes.push(round_hole(15.0, 7.0, 0.4, false));
    assert_eq!(volume(&b), None);
    let mut b = finished_via();
    b.finish_layers = [None, None];
    assert_eq!((volume(&b), has(&mass(&b), "wall-finish")), (None, false));
}

/// PV-STAT-21.14: a back drill opens the barrel that it leaves, and takes the finish of the rest away.
#[test]
fn a_back_drilled_hole_has_finish_on_what_is_left() {
    let mut b = four_layers(laminate(0.5));
    let other = finished_via();
    b.plating = other.plating;
    b.finish_layers = other.finish_layers;
    b.fabrication.finishes = other.fabrication.finishes;
    b.vias = other.vias;
    b.vias[0].mask[0] = ViaMask::Covered;
    b.layers = [Side::Top, Side::Bottom]
        .map(|s| LayerInfo::new(Layer::SolderMask(s), "Mask"))
        .to_vec();
    b.holes.push(Hole {
        position: b.vias[0].position,
        drill: Drill {
            diameter: mm(0.8),
            ..Drill::default()
        },
        span: Some(LayerSpan::on(BOTTOM)),
        ..Hole::default()
    });
    let volume = |b: &Board| mass(b).plated_finish.map(|f| f.volume_mm3);
    // From the top to the inner layer.
    close(volume(&b).flatten(), film() * 0.7);
    b.fabrication.holes = vec![HoleRecord {
        plating: Evidence::Stated,
        function: Some(HoleFunction::BackDrill),
        ..HoleRecord::new(Owner::Hole(0))
    }];
    assert_eq!(volume(&b), Some(None));
}

/// PV-STAT-21.14, 21.11, 21.12: finish that is there and not known leaves the totals of the finished board open, with the
/// reason.
#[test]
fn unknown_finish_on_a_wall_leaves_the_totals_open() {
    let check = |b: &Board| {
        let m = mass(b);
        let walls = m.plated_finish.as_ref().expect("a finish");
        assert!(walls.volume_mm3.is_none() && walls.whole.is_none());
        assert!(m.finished.volume_mm3.is_none() && m.finished.whole.is_none());
        assert!(m.finished.known.is_some(), "{:?}", m.notes);
        // A plug has an unknown volume of its own.
        assert!(m.volume_mm3.is_some() || has(&m, "plug"));
        let is_it = |p: &&MissingFigures| {
            p.part == MassPart::SurfaceFinish && p.figures.contains(&MassFigure::Volume)
        };
        assert_eq!(m.missing.iter().filter(is_it).count(), 1);
        assert!(has(&m, "wall-finish") && has(&m, "coating"));
    };
    let with = |change: fn(&mut Board)| {
        let mut b = finished_via();
        change(&mut b);
        check(&b);
    };
    // How deep a plug goes, how thick the finish is, and which of two finishes is on the wall.
    with(|b| b.vias[0].protection.plugged[0] = true);
    with(|b| {
        for finish in b.finish_layers.iter_mut().flatten() {
            finish.thickness = None;
        }
    });
    with(|b| b.finish_layers[1].as_mut().unwrap().thickness = Some(mm(0.001)));
    with(|b| b.finish_layers[1] = None);
    // Nothing tells of a mask over the hole.
    let mut b = board();
    b.plating.hole_wall = Some(mm(0.02));
    b.finish = Some("ENIG".to_owned());
    b.holes.push(round_hole(15.0, 5.0, 0.4, true));
    check(&b);
    b.fabrication.holes = vec![HoleRecord {
        plating: Evidence::Stated,
        span: Evidence::Stated,
        basis: DiameterBasis::Finished,
        tented: Some([true; 2]),
        ..HoleRecord::new(Owner::Hole(0))
    }];
    assert!(mass(&b).plated_finish.is_none());
}

/// PV-STAT-21.15: a plated edge has finish outside the outline, at the heights of the stack that it bounds.
#[test]
fn a_plated_edge_has_finish() {
    let mut b = finished_via();
    b.vias.clear();
    b.plated_edges.push(PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: None,
        net: None,
        span: LayerSpan::THROUGH,
        thickness: Some(mm(0.02)),
    });
    let m = mass(&b);
    let edge = m.plated_finish.as_ref().expect("a finish");
    // The pen is round at the corners.
    close(edge.volume_mm3, (60.0 * 0.004 + disc(0.008)) * 1.2);
    let whole = edge.whole.as_ref().expect("a mass");
    let center = whole.center_mm.expect("a centre");
    assert!((center[0] - 20.0).abs() < 1e-4 && center[2].abs() < 1e-9);
    assert!(m.finished.volume_mm3.is_some());
    // The tail of 5 mm has a stack of 0.25 mm, and 20 mm of the edge.
    b.stack_regions.push(StackRegion {
        name: "Tail".to_owned(),
        stack_name: "Flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(rect(25.0, 0.0, 5.0, 10.0)),
        layers: vec![foil(TOP, 0.05), laminate(0.15), foil(BOTTOM, 0.05)],
        materials: Vec::new(),
        top: mm(0.3),
        bottom: mm(0.05),
    });
    let split = mass(&b).plated_finish.and_then(|f| f.volume_mm3);
    near(split, 0.004 * (40.0 * 1.2 + 20.0 * 0.25));
    b.finish_layers[1] = None;
    assert_eq!(mass(&b).plated_finish.map(|f| f.volume_mm3), Some(None));
}

/// PV-STAT-21.16: copper layers with nothing between them leave the volume of the board open.
#[test]
fn a_missing_dielectric_leaves_the_board_open() {
    let mut b = four_layers(laminate(0.5));
    assert!(mass(&b).volume_mm3.is_some());
    b.stackup.remove(1);
    let m = mass(&b);
    assert!(m.volume_mm3.is_none() && m.whole.is_none() && m.finished.volume_mm3.is_none());
    assert!(
        m.known
            .as_ref()
            .is_some_and(|k| k.center_mm.is_none() && k.mass_g > 0.0)
    );
    assert!(has(&m, "missing-dielectric"));
    assert_eq!(
        (m.missing[0].part, m.missing[0].figures[0]),
        (MassPart::Dielectric, MassFigure::Thickness)
    );
}

/// PV-STAT-21.14: the finish does not depend on the order of the holes.
#[test]
fn the_finish_does_not_depend_on_the_order() {
    let mut b = finished_via();
    b.vias.push(Via {
        mask: [ViaMask::Covered, b.vias[0].mask[1]],
        ..Via::new(at(18.0, 3.0), 0, mm(0.6))
    });
    b.vias.push(Via::new(at(21.0, 3.0), 0, mm(0.5)));
    let volume = |b: &Board| mass(b).plated_finish.and_then(|f| f.volume_mm3);
    let once = volume(&b);
    close(once, (film() + disc(0.6) - disc(0.592)) * 1.2);
    b.vias.reverse();
    close(volume(&b), once.expect("a volume"));
}

/// [`finished_via`] with a hole of the board in the place of the via.
fn finished_hole(record: &HoleRecord) -> Board {
    let mut b = finished_via();
    b.vias.clear();
    b.holes.push(round_hole(15.0, 7.0, 0.4, true));
    b.fabrication.holes = vec![HoleRecord {
        basis: DiameterBasis::Finished,
        function: Some(HoleFunction::Via),
        ..record.clone()
    }];
    b
}

/// PV-STAT-21.11, 13.2: a board of two copper layers leaves no doubt on a span, and a via says itself what it is.
#[test]
fn a_span_without_a_doubt_is_stated() {
    let known = |b: &Board| {
        let m = mass(b);
        assert!(m.finished.whole.is_some(), "{:?}", m.missing);
        m.finished.provenance
    };
    let record = HoleRecord::new(Owner::Hole(0));
    let stated = HoleRecord {
        plating: Evidence::Stated,
        ..record
    };
    assert_eq!(known(&finished_hole(&stated)), Provenance::Stated);
    // The use of the hole shows its plating.
    assert_eq!(known(&finished_hole(&record)), Provenance::Inferred);
    let mut b = finished_via();
    b.fabrication.holes = vec![HoleRecord {
        basis: DiameterBasis::Finished,
        ..HoleRecord::new(Owner::Via(0))
    }];
    assert_eq!(known(&b), Provenance::Stated);
}

/// PV-STAT-21.3, 13.2: the copper of a hole whose layers are unknown is unknown, as its wall is in `drilling`.
#[test]
fn copper_of_a_hole_of_unknown_span_is_unknown() {
    let mut b = finished_hole(&HoleRecord {
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    });
    b = Board {
        outlines: b.outlines,
        plating: b.plating,
        holes: b.holes,
        fabrication: b.fabrication,
        ..Board::new(4)
    };
    b.stackup = vec![
        foil(TOP, 0.1),
        laminate(0.3),
        foil(Layer::Copper(1), 0.1),
        laminate(0.3),
        foil(Layer::Copper(2), 0.1),
        laminate(0.3),
        foil(BOTTOM, 0.1),
    ];
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let options = DetailOptions::default();
    assert_eq!(measured.drilling(&options).plated_wall_mm2, None);
    let m = measured.mass(&options);
    assert_eq!((m.copper.interconnects_mm3, m.volume_mm3), (None, None));
    assert!(has(&m, "hole-wall"));
    b.fabrication.holes[0].span = Evidence::Stated;
    close(
        mass(&b).copper.interconnects_mm3,
        (disc(0.44) - disc(0.4)) * 1.3,
    );
}

/// PV-STAT-21.10: the finish lies on copper and not over open holes, whatever the options say of the areas.
#[test]
fn the_finish_lies_on_copper_only() {
    let mut b = finished_via();
    b.pads.clear();
    b.vias[0].diameter = mm(0.8);
    b.vias[0].mask = [ViaMask::Open { diameter: mm(0.8) }; 2];
    for subtract_holes in [true, false] {
        let options = StatisticsOptions {
            subtract_holes,
            ..StatisticsOptions::default()
        };
        let m = Measurements::new(&b, &options).mass(&DetailOptions::default());
        let ring = disc(0.8) - disc(0.4);
        close(m.copper.layers_mm3, 2.0 * ring * 0.1);
        close(m.surface_finish.unwrap().volume_mm3, 2.0 * ring * 0.004);
    }
}

/// PV-STAT-21.14: without a stack-up there is finish on the wall of an open hole all the same, of an unknown volume.
#[test]
fn finish_on_a_wall_without_a_stack_is_unknown() {
    let mut b = finished_via();
    b.stackup.clear();
    b.thickness = mm(1.2);
    b.fabrication.thickness = Some(mm(1.2));
    let m = mass(&b);
    let walls = m.plated_finish.as_ref().expect("a finish");
    assert_eq!((walls.volume_mm3, &walls.whole), (None, &None));
    assert!(has(&m, "wall-finish"));
    let is_it = |p: &&MissingFigures| {
        p.part == MassPart::SurfaceFinish && p.figures == [MassFigure::Volume]
    };
    assert_eq!(m.missing.iter().filter(is_it).count(), 1);
    b.vias.clear();
    assert_eq!(mass(&b).plated_finish, None);
}

/// PV-STAT-21.11, 13.24: a depth that the thickness of the board gives is as well known as that.
#[test]
fn a_depth_from_the_thickness_of_the_board_is_inferred() {
    let mut b = finished_via();
    let core = b.stackup.iter().position(|e| e.substance == "Stuff");
    b.stackup[core.expect("a laminate")].thickness = 0;
    b.thickness = mm(1.2);
    let known = |b: &Board| {
        let walls = mass(b).plated_finish.expect("a finish");
        close(walls.volume_mm3, film() * 1.2);
        assert!(walls.whole.is_some());
        walls.provenance
    };
    assert_eq!(known(&b), Provenance::Inferred);
    b.fabrication.thickness = Some(mm(1.2));
    assert_eq!(known(&b), Provenance::Stated);
}

/// PV-STAT-8.1, 21.1: without an outline too, each place has the copper of one stack.
#[test]
fn copper_counts_once_over_areas_with_their_own_stack() {
    let mut b = board();
    b.graphics.push(area(TOP, rect(10.0, 0.0, 20.0, 10.0)));
    b.vias.push(Via::new(at(27.0, 5.0), mm(0.8), mm(0.4)));
    b.plating.hole_wall = Some(mm(0.02));
    // The two areas share 2 mm by 10 mm, which the first one has.
    for x in [25.0, 22.0] {
        b.stack_regions.push(StackRegion {
            name: format!("Tail {x}"),
            stack_name: "Flex".to_owned(),
            is_flex: true,
            polygon: Polygon::simple(rect(x, 0.0, 5.0, 10.0)),
            layers: vec![foil(TOP, 0.1), laminate(0.2), foil(BOTTOM, 0.1)],
            materials: Vec::new(),
            top: mm(0.3),
            bottom: mm(-0.1),
        });
    }
    let found = [b.outlines.clone(), Vec::new()].map(|outlines| {
        b.outlines = outlines;
        let options = StatisticsOptions::default();
        let measured = Measurements::new(&b, &options);
        let m = measured.mass(&DetailOptions::default());
        let rows = m.layers.iter();
        let rows = rows.filter(|l| l.part == MassPart::Copper && l.layer == Some(TOP));
        let areas: Vec<f64> = rows.map(|l| l.area_mm2.unwrap()).collect();
        let whole = measured.summary().copper[0].surface.unwrap().covered_mm2;
        near(areas.iter().sum::<f64>(), whole);
        (areas, m.copper)
    });
    let [(with, copper), (without, same)] = found;
    assert_eq!(with.len(), 3);
    for (a, b) in with.iter().zip(&without) {
        near(*a, *b);
    }
    near(copper.layers_mm3, same.layers_mm3.unwrap());
    near(copper.interconnects_mm3, same.interconnects_mm3.unwrap());
}

/// PV-STAT-5.6, 13.6, 21.4, 21.10, 22.5: a foil and its plating are one layer: for the depth of a hole, for the copper of its net, for
/// the finish on it and for what fills the space beside it.
#[test]
fn a_foil_and_its_plating_are_one_layer() {
    let inner = Layer::Copper(1);
    let single = vec![
        foil(TOP, 0.05),
        laminate(0.5),
        foil(inner, 0.05),
        laminate(0.5),
        foil(BOTTOM, 0.05),
    ];
    let double = vec![
        foil(TOP, 0.03),
        foil(TOP, 0.02),
        laminate(0.5),
        foil(inner, 0.03),
        foil(inner, 0.02),
        laminate(0.5),
        foil(BOTTOM, 0.02),
        foil(BOTTOM, 0.03),
    ];
    let mut b = Board {
        copper_layer_count: 3,
        ..coated()
    };
    b.plating.hole_wall = Some(mm(0.02));
    b.nets.push(Net {
        name: "A".to_owned(),
        class: None,
        classes: Vec::new(),
    });
    b.pads[0].net = Some(0);
    for layer in [TOP, inner, BOTTOM] {
        b.graphics.push(Graphic {
            net: Some(0),
            ..area(layer, rect(12.0, 2.0, 4.0, 4.0))
        });
    }
    b.graphics.push(area(
        Layer::SolderMask(Side::Bottom),
        rect(12.0, 2.0, 4.0, 4.0),
    ));
    b.finish_layers[1] = b.finish_layers[0].clone();
    let mut via = Via::new(at(14.0, 4.0), mm(0.8), mm(0.4));
    via.net = Some(0);
    b.vias.push(via);
    let found = [single, double].map(|stack| {
        b.stackup = stack;
        let options = StatisticsOptions::default();
        let measured = Measurements::new(&b, &options);
        let details = DetailOptions::default();
        let [m, d, n, c] = [
            measured.mass(&details).copper.layers_mm3,
            measured.drilling(&details).depth_mm.map(|d| d.max),
            measured.networks(&details).nets[0].layer_copper_mm3,
            measured.construction(&details).stack.unwrap().structural_mm,
        ];
        near(d, c.unwrap());
        near(n, m.unwrap());
        let m = measured.mass(&details);
        let finishes = m
            .layers
            .iter()
            .filter(|l| l.part == MassPart::SurfaceFinish);
        let heights: Vec<f64> = finishes.map(|l| l.center_mm.unwrap()[2]).collect();
        let gap = m.layers.iter().filter(|l| l.part == MassPart::GapFill);
        let gap: f64 = gap.map(|l| l.volume_mm3.unwrap()).sum();
        (heights, gap, m.volume_mm3.unwrap())
    });
    let [one, two] = found;
    assert_eq!((one.0.len(), two.0.len()), (2, 2));
    for (a, b) in one.0.iter().zip(&two.0) {
        close(*a, *b);
    }
    near(one.1, two.1);
    near(one.2, two.2);
}

/// PV-STAT-21.5: a specific heat with a separator in its number is not read as a smaller one.
#[test]
fn a_specific_heat_with_a_separator_is_unknown() {
    let heat = |value: &str| {
        let mut b = board();
        let other = &mut b.stackup[1].properties.other;
        other.insert("SpecificHeat".to_owned(), value.to_owned());
        row(&mass(&b), MassPart::Dielectric).specific_heat_j_gk
    };
    for odd in [
        "1,100 J/(kg·K)",
        "1 100 J/(kg·K)",
        "1'100 J/(kg·K)",
        "1,1 J/(g·K)",
        "~950 J/(kg·K)",
    ] {
        assert_eq!(heat(odd), None, "{odd}");
    }
    for plain in [
        "1100 J/(kg·K)",
        "1100 J kg-1 K-1",
        "1.1 J/(g·K)",
        "1.1 kJ/(kg·K)",
    ] {
        close(heat(plain), 1.1);
    }
}

/// PV-STAT-21.3: no copper in holes is 0 and not -0, which would be printed with its sign.
#[test]
fn nothing_between_the_layers_has_no_sign() {
    let copper = mass(&board()).copper;
    assert_eq!(copper.interconnects_mm3, Some(0.0));
    assert!(copper.interconnects_mm3.unwrap().is_sign_positive());
}
