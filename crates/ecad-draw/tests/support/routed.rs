//! A grounded resistor connected to a via, shared by the drawing and SVG tests.

use ecad_model::Board;
use ecad_model::board::{Component, Pad, PadShape, Track, Via};
use ecad_model::geometry::{Contour, Point, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};

pub fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

pub fn board() -> Board {
    let mut b = Board::default();
    b.outlines.push(Contour::rect(p(0.0, 0.0), p(20.0, 10.0)));
    b.copper_layer_count = 2;
    let gnd = b.intern_net("GND");
    b.components.push(Component {
        designator: "R1".into(),
        position: p(5.0, 5.0),
        side: Side::Top,
        ..Component::default()
    });
    b.pads.push(Pad {
        component: Some(0),
        number: "1".into(),
        position: p(5.0, 5.0),
        shape: PadShape::Rect,
        size: Size::new(mm(1.0), mm(1.0)),
        copper: Some(LayerSpan::on(Layer::TOP_COPPER)),
        mask: [true, false],
        net: Some(gnd),
        ..Pad::default()
    });
    b.tracks.push(Track {
        net: Some(gnd),
        ..Track::new(
            Layer::TOP_COPPER,
            mm(0.25),
            Shape::Line {
                start: p(5.0, 5.0),
                end: p(15.0, 5.0),
            },
        )
    });
    b.vias.push(Via {
        net: Some(gnd),
        ..Via::new(p(15.0, 5.0), mm(0.6), mm(0.3))
    });
    b
}
