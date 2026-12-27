use super::*;
use crate::board::{Net, Zone};
use crate::geometry::Point;
use crate::stackup::StackLayer;

fn row(
    material: StackMaterial,
    layer: Option<Layer>,
    thickness: Coord,
    constant: Option<f64>,
) -> StackLayer {
    StackLayer {
        was: None,
        entry: StackEntry {
            layer,
            material,
            thickness,
            dielectric_constant: constant,
            ..StackEntry::default()
        },
    }
}

fn foil(layer: Layer, thickness: Coord) -> StackLayer {
    row(StackMaterial::Copper, Some(layer), thickness, None)
}

fn laminate(thickness: Coord, constant: f64) -> StackLayer {
    row(StackMaterial::Dielectric, None, thickness, Some(constant))
}

fn stack(layers: Vec<StackLayer>) -> Stackup {
    Stackup {
        layers,
        ..Stackup::default()
    }
}

/// The complete elliptic integral of `k` over that of its complement, by the arithmetic-geometric mean.
fn elliptic_ratio(k: f64) -> f64 {
    let mean = |mut a: f64, mut b: f64| {
        for _ in 0..40 {
            (a, b) = (f64::midpoint(a, b), (a * b).sqrt());
        }
        a
    };
    mean(1.0, k) / mean(1.0, (1.0 - k * k).sqrt())
}

fn near(found: f64, wanted: f64, part: f64) {
    assert!(
        (found / wanted - 1.0).abs() < part,
        "{found} instead of {wanted}"
    );
}

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;
const INNER: Layer = Layer::Copper(1);

fn stripline(constant: f64) -> CrossSection {
    let layers = vec![
        foil(TOP, 35_000),
        laminate(200_000, constant),
        foil(INNER, 200),
        laminate(200_000, constant),
        foil(BOTTOM, 35_000),
    ];
    CrossSection::new(&stack(layers), INNER, &[TOP, BOTTOM]).unwrap()
}

fn single(width: Coord) -> Tracks {
    Tracks {
        width,
        gap: None,
        ground: None,
    }
}

fn pair(width: Coord, gap: Coord) -> Tracks {
    Tracks {
        gap: Some(gap),
        ..single(width)
    }
}

#[test]
fn a_thin_stripline_has_the_exact_impedance() {
    // PV-IMP-1.1, PV-IMP-1.5. Cohn's formulas are exact for tracks without a thickness.
    let section = stripline(4.0);
    assert!(section.is_stripline());
    for width in [100_000, 200_000, 500_000] {
        let k = (std::f64::consts::PI * width as f64 / 800_400.0).tanh();
        let exact = 30.0 * std::f64::consts::PI / 2.0 / elliptic_ratio(k);
        let found = section.impedance(&single(width)).unwrap();
        near(found.ohms, exact, 0.005);
        near(found.permittivity, 4.0, 1e-6);
        near(found.ps_per_mm, 2.0 / 0.299_792_458, 1e-6);
        for gap in [100_000, 300_000] {
            let k = std::f64::consts::PI / 800_400.0;
            let [near_tanh, far_tanh] = [width, width + gap].map(|v| (k * v as f64).tanh());
            let mode = |k: f64| 30.0 * std::f64::consts::PI / 2.0 / elliptic_ratio(k);
            let found = section.impedance(&pair(width, gap)).unwrap();
            near(found.ohms, 2.0 * mode(near_tanh / far_tanh), 0.005);
            near(
                found.common.unwrap(),
                mode(near_tanh * far_tanh) / 2.0,
                0.005,
            );
        }
    }
}

/// Hammerstad and Jensen's formula for a microstrip without a thickness, within 0.2 %.
fn hammerstad(u: f64, constant: f64) -> (f64, f64) {
    let f = 6.0 + (std::f64::consts::TAU - 6.0) * (-(30.666 / u).powf(0.7528)).exp();
    let air = 376.73 / std::f64::consts::TAU * (f / u + (1.0 + (2.0 / u).powi(2)).sqrt()).ln();
    let a = 1.0
        + ((u.powi(4) + (u / 52.0).powi(2)) / (u.powi(4) + 0.432)).ln() / 49.0
        + (1.0 + (u / 18.1).powi(3)).ln() / 18.7;
    let b = 0.564 * ((constant - 0.9) / (constant + 3.0)).powf(0.053);
    let effective =
        f64::midpoint(constant, 1.0) + (constant - 1.0) / 2.0 * (1.0 + 10.0 / u).powf(-a * b);
    (air / effective.sqrt(), effective)
}

#[test]
fn a_thin_microstrip_agrees_with_the_formula() {
    // PV-IMP-1.1
    let layers = vec![foil(TOP, 200), laminate(200_000, 4.3), foil(BOTTOM, 35_000)];
    let section = CrossSection::new(&stack(layers), TOP, &[BOTTOM]).unwrap();
    assert_eq!(section.height(), 200_000);
    for width in [100_000, 380_000, 1_000_000] {
        let (ohms, effective) = hammerstad(width as f64 / 200_000.0, 4.3);
        let found = section.impedance(&single(width)).unwrap();
        near(found.ohms, ohms, 0.008);
        near(found.permittivity, effective, 0.01);
    }
}

fn four_layers(kinds: [Option<DielectricKind>; 3]) -> Stackup {
    let mask = |side| {
        let layer = Some(Layer::SolderMask(side));
        row(StackMaterial::SolderMask, layer, 20_000, Some(3.5))
    };
    let mut layers = vec![
        mask(crate::layer::Side::Top),
        foil(TOP, 35_000),
        laminate(210_000, 4.4),
        foil(INNER, 17_500),
        laminate(1_065_000, 4.6),
        foil(Layer::Copper(2), 17_500),
        laminate(210_000, 4.4),
        foil(BOTTOM, 35_000),
        mask(crate::layer::Side::Bottom),
    ];
    for (at, kind) in [2, 4, 6].into_iter().zip(kinds) {
        layers[at].entry.kind = kind;
    }
    stack(layers)
}

#[test]
fn both_sides_of_a_symmetric_board_give_the_same() {
    // PV-IMP-1.2
    let stack = four_layers([None; 3]);
    let planes = [INNER, Layer::Copper(2)];
    let of = |layer| CrossSection::new(&stack, layer, &planes).unwrap();
    let [top, bottom] = [TOP, BOTTOM].map(of);
    assert_eq!(top.planes, [None, Some(INNER)]);
    assert_eq!(bottom.planes, [Some(Layer::Copper(2)), None]);
    let sizes = pair(200_000, 150_000);
    assert_eq!(top.impedance(&sizes), bottom.impedance(&sizes));
}

#[test]
fn mask_thickness_and_ground_beside_lower_the_impedance() {
    // PV-IMP-1.3, PV-IMP-1.4
    let planes = [INNER, Layer::Copper(2)];
    let masked = four_layers([None; 3]);
    let mut bare = masked.clone();
    bare.layers.remove(0);
    let ohms = |stack: &Stackup, tracks: &Tracks| {
        let section = CrossSection::new(stack, TOP, &planes).unwrap();
        section.impedance(tracks).unwrap().ohms
    };
    let track = single(350_000);
    let [with, without] = [&masked, &bare].map(|stack| ohms(stack, &track));
    assert!(
        with < without - 0.5 && with > without - 5.0,
        "{with} {without}"
    );
    let beside = Tracks {
        ground: Some(150_000),
        ..track
    };
    assert!(ohms(&masked, &beside) < with - 1.0);
    let far = Tracks {
        ground: Some(3_000_000),
        ..track
    };
    near(ohms(&masked, &far), with, 0.003);
}

#[test]
fn sizes_are_found_for_an_impedance() {
    // PV-IMP-2.1, PV-IMP-2.2
    let planes = [INNER, Layer::Copper(2)];
    let section = CrossSection::new(&four_layers([None; 3]), TOP, &planes).unwrap();
    let limits = [90_000, 2_000_000];
    let width = section.width_for(50.0, &single(1), limits).unwrap();
    near(section.impedance(&single(width)).unwrap().ohms, 50.0, 0.001);
    let width = section.width_for(90.0, &pair(1, 150_000), limits).unwrap();
    near(
        section.impedance(&pair(width, 150_000)).unwrap().ohms,
        90.0,
        0.001,
    );
    let gap = section.gap_for(100.0, &pair(200_000, 1), limits).unwrap();
    near(
        section.impedance(&pair(200_000, gap)).unwrap().ohms,
        100.0,
        0.001,
    );
    let Err(ImpedanceError::OutOfReach([least, most])) =
        section.width_for(300.0, &single(1), limits)
    else {
        panic!("no track of 0.09 mm has 300 ohms");
    };
    assert!(least > most && least < 30_000);
}

#[test]
fn what_is_missing_is_said() {
    // PV-IMP-1.6, PV-IMP-1.7
    let full = four_layers([None; 3]);
    let planes = [INNER];
    let section = |stack: &Stackup, layer| CrossSection::new(stack, layer, &planes);
    assert!(!section(&full, TOP).unwrap().assumed);
    let mut unknown = full.clone();
    unknown.layers[2].entry.dielectric_constant = None;
    assert!(section(&unknown, TOP).unwrap().assumed);
    assert_eq!(
        section(&full, Layer::Copper(9)),
        Err(ImpedanceError::NoLayer)
    );
    assert_eq!(
        CrossSection::new(&full, TOP, &[]),
        Err(ImpedanceError::NoPlane)
    );
    assert_eq!(
        section(&stack(vec![foil(TOP, 1), foil(INNER, 1)]), TOP),
        Err(ImpedanceError::NoDielectric)
    );
    let top = section(&full, TOP).unwrap();
    assert_eq!(top.impedance(&single(0)), Err(ImpedanceError::Size));
    assert_eq!(
        top.width_for(0.0, &single(1), [1, 2]),
        Err(ImpedanceError::Target)
    );
}

#[test]
fn prepreg_fills_the_space_beside_an_inner_track() {
    // PV-IMP-1.8
    let mut layers = four_layers([
        Some(DielectricKind::Prepreg),
        Some(DielectricKind::Core),
        None,
    ]);
    layers.layers[4].entry.dielectric_constant = Some(8.0);
    let planes = [TOP, Layer::Copper(2)];
    let section = CrossSection::new(&layers, INNER, &planes).unwrap();
    assert!((section.fill - 4.4).abs() < 1e-9);
    layers.layers[2].entry.kind = None;
    let section = CrossSection::new(&layers, INNER, &planes).unwrap();
    assert!((section.fill - 6.2).abs() < 1e-9);
}

#[test]
fn a_large_pour_makes_a_plane() {
    // PV-IMP-3.1
    let mut board = Board {
        copper_layer_count: 4,
        ..Board::default()
    };
    let area = |width: f64| Contour::rect(Point::ZERO, Point::from_mm(width, 10.0));
    board.outlines.push(area(20.0));
    board.nets.push(Net {
        name: "GND".into(),
        class: None,
    });
    let pour = |layer, width, net| Zone {
        layer,
        net,
        outline: area(width),
        holes: Vec::new(),
        fill: Vec::new(),
        priority: 0,
        keepout: None,
        component: None,
        name: None,
    };
    board.zones = vec![
        pour(INNER, 19.0, Some(0)),
        pour(TOP, 5.0, Some(0)),
        pour(BOTTOM, 19.0, None),
    ];
    board.negative_planes.push(Layer::Copper(2));
    assert_eq!(board.plane_layers(), [INNER, Layer::Copper(2)]);
}
