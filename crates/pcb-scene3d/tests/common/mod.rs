//! A synthetic board with every construction that has plating of its own.

use ecad_model::board::{
    Board, Drill, EdgeContour, HoleFill, Net, Pad, PadKind, PadShape, PlatedEdge, Plating, Track,
    Via, ViaMask, ViaProtection, Zone,
};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};

pub const GND: usize = 0;
pub const SIG: usize = 1;
pub const VCC: usize = 2;
pub const IN1: Layer = Layer::Copper(1);

/// Height of the copper and dielectric of [`board`]: 2 × 35 µm outer copper, 2 × 17.5 µm inner
/// copper, 2 × 0.2 mm prepreg and a core of 1 mm.
pub const HEIGHT: f64 = 1.505;
/// Thickness of the copper on the walls of its holes.
pub const WALL: f64 = 0.025;
/// Thickness of the copper on its edges.
pub const EDGE: f64 = 0.03;
/// Thickness of its caps.
pub const CAP: f64 = 0.015;

pub fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Contour {
    Contour::rect(at(x0, y0), at(x1, y1))
}

pub fn zone(layer: Layer, net: usize, outline: Contour, holes: Vec<Contour>) -> Zone {
    let polygon = Polygon { outline, holes };
    Zone {
        layer,
        net: Some(net),
        outline: polygon.outline.clone(),
        holes: Vec::new(),
        fill: vec![polygon],
        priority: 0,
        keepout: None,
        component: None,
        name: None,
    }
}

pub fn track(layer: Layer, net: usize, from: Point, to: Point) -> Track {
    Track {
        layer,
        width: mm(0.2),
        shape: Shape::Line {
            start: from,
            end: to,
        },
        net: Some(net),
        component: None,
    }
}

pub fn via(net: usize, position: Point) -> Via {
    Via {
        position,
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: Some(net),
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
    }
}

/// A pad of 2 × 1.6 mm with a plated hole of 1 mm.
pub fn drilled_pad(net: usize, position: Point) -> Pad {
    Pad {
        number: "1".into(),
        kind: PadKind::ThroughHole,
        position,
        shape: PadShape::Rect,
        size: Size {
            width: mm(2.0),
            height: mm(1.6),
        },
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        net: Some(net),
        ..Pad::default()
    }
}

pub fn stackup() -> Vec<StackEntry> {
    let row = |material, layer, t| StackEntry {
        layer,
        material,
        thickness: mm(t),
        ..StackEntry::default()
    };
    let copper = |layer, t| row(StackMaterial::Copper, Some(layer), t);
    let dielectric = |t| row(StackMaterial::Dielectric, None, t);
    vec![
        copper(Layer::TOP_COPPER, 0.035),
        dielectric(0.2),
        copper(IN1, 0.0175),
        dielectric(1.0),
        copper(Layer::Copper(2), 0.0175),
        dielectric(0.2),
        copper(Layer::BOTTOM_COPPER, 0.035),
    ]
}

/// 20 × 10 mm around the origin, four copper layers:
/// - a castellated pad of SIG in the right edge at (10, 2), joined to a filled and capped via at
///   (3, 0) by a track on the top;
/// - GND plated on the lower edge from x = -6 to x = 0 and around a cut-out of 2 × 2 mm;
/// - a GND plane on the first inner layer that reaches both and keeps 0.3 mm from the via's hole;
/// - a VCC track on the bottom that ends 0.5 mm before the lower edge, below the plating.
pub fn board() -> Board {
    let mut filled = via(SIG, at(3.0, 0.0));
    filled.protection = ViaProtection {
        filled: true,
        capped: true,
        ..ViaProtection::default()
    };
    let plated = |contour, part| PlatedEdge {
        contour,
        part,
        net: Some(GND),
        span: LayerSpan::THROUGH,
        thickness: None,
    };
    Board {
        thickness: mm(HEIGHT),
        copper_layer_count: 4,
        stackup: stackup(),
        outlines: vec![rect(-10.0, -5.0, 10.0, 5.0)],
        cutouts: vec![rect(-4.0, 1.0, -2.0, 3.0)],
        nets: ["GND", "SIG", "VCC"]
            .map(|name| Net {
                name: name.into(),
                class: None,
            })
            .into(),
        pads: vec![drilled_pad(SIG, at(10.0, 2.0))],
        vias: vec![filled],
        tracks: vec![
            track(Layer::TOP_COPPER, SIG, at(3.0, 0.0), at(9.5, 2.0)),
            track(Layer::BOTTOM_COPPER, VCC, at(-3.0, -4.4), at(5.0, -4.4)),
        ],
        zones: vec![zone(
            IN1,
            GND,
            rect(-9.0, -5.0, 8.5, 4.5),
            vec![Contour::circle(at(3.0, 0.0), mm(0.45))],
        )],
        plated_edges: vec![
            plated(
                EdgeContour::Outline(0),
                Some([at(-6.0, -5.0), at(0.0, -5.0)]),
            ),
            plated(EdgeContour::Cutout(0), None),
        ],
        plating: Plating {
            hole_wall: Some(mm(WALL)),
            cap: Some(mm(CAP)),
            edge: Some(mm(EDGE)),
            fill: Some(HoleFill::Insulating),
        },
        ..Board::default()
    }
}
