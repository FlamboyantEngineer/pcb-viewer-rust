//! Small made-up boards for the round 8 tests.
#![allow(dead_code, reason = "each test file uses its own part")]

use std::collections::BTreeSet;

use ecad_model::board::{Component, Graphic, Net, Track, Via, ViaProtection, Zone};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Stroke, mm};
use ecad_model::layer::LayerSpan;
use ecad_model::{Board, Layer, Side};
use ecad_raster::FrameSpec;
use ecad_raster::checks::{ReturnPathReport, ReturnPathRequest, return_path};

/// A 40 × 20 mm two-layer board with these nets and nothing on it.
pub fn base(nets: &[&str]) -> Board {
    Board {
        copper_layer_count: 2,
        nets: nets.iter().copied().map(Net::new).collect(),
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(40.0, 20.0))],
        ..Board::default()
    }
}

/// A poured rectangle `[x0, y0, x1, y1]`.
pub fn zone(layer: Layer, net: usize, [x0, y0, x1, y1]: [f64; 4]) -> Zone {
    let c = Contour::rect(Point::from_mm(x0, y0), Point::from_mm(x1, y1));
    Zone {
        layer,
        net: Some(net),
        outline: c.clone(),
        holes: Vec::new(),
        fill: vec![Polygon::simple(c)],
        priority: 0,
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    }
}

/// A 0.2 mm track from `a` to `b`.
pub fn track(layer: Layer, net: usize, a: [f64; 2], b: [f64; 2]) -> Track {
    Track {
        layer,
        width: mm(0.2),
        shape: Shape::Line {
            start: Point::from_mm(a[0], a[1]),
            end: Point::from_mm(b[0], b[1]),
        },
        net: Some(net),
        component: None,
        id: None,
    }
}

/// A 0.6 / 0.3 mm through via.
pub fn via(x: f64, y: f64, net: usize) -> Via {
    Via {
        position: Point::from_mm(x, y),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: Some(net),
        mask: Default::default(),
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    }
}

/// A component whose courtyard is a rectangle `[x0, y0, x1, y1]`.
pub fn courtyard(b: &mut Board, [x0, y0, x1, y1]: [f64; 4]) {
    let component = Some(b.components.len());
    b.components.push(Component {
        designator: "U1".into(),
        ..Component::default()
    });
    b.graphics.push(graphic(
        Layer::Courtyard(Side::Top),
        Shape::Rect {
            min: Point::from_mm(x0, y0),
            max: Point::from_mm(x1, y1),
            corner_radius: 0,
        },
        0.05,
        component,
    ));
}

/// An unfilled graphic with a stroke of `width` millimetres.
pub fn graphic(layer: Layer, shape: Shape, width: f64, component: Option<usize>) -> Graphic {
    Graphic {
        layer,
        shape,
        stroke: Stroke {
            width: mm(width),
            ..Stroke::default()
        },
        filled: false,
        component,
        net: None,
        clear: false,
        keepout: None,
        id: None,
    }
}

/// A frame of `window`, the whole board without one.
pub fn window(window: Option<[f32; 4]>) -> FrameSpec {
    FrameSpec {
        window,
        ..FrameSpec::default()
    }
}

/// The return path of `nets` on `frame`.
pub fn check(b: &Board, nets: &[usize], frame: FrameSpec) -> ReturnPathReport {
    return_path(
        b,
        &ReturnPathRequest {
            frame,
            nets: BTreeSet::from_iter(nets.iter().copied()),
            ..ReturnPathRequest::default()
        },
    )
    .unwrap()
}
