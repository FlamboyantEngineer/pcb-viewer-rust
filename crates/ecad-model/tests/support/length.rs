//! Copper shared by the path and signal measurements.

use ecad_model::board::{Board, Component, Net, Pad, PadKind, PadShape, Track};
use ecad_model::geometry::{Point, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan};

pub(super) const TOP: Layer = Layer::TOP_COPPER;

pub(super) fn p(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

pub(super) fn base() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        nets: vec![Net::new("SIG")],
        components: ["U1", "U2", "U3", "R1"]
            .map(|d| Component {
                designator: d.into(),
                ..Default::default()
            })
            .into(),
        ..Default::default()
    }
}

pub(super) fn pad(
    b: &mut Board,
    part: usize,
    at: Point,
    layer: Layer,
    (w, h): (f64, f64),
) -> usize {
    b.pads.push(Pad {
        component: Some(part),
        number: "1".into(),
        kind: PadKind::Smd,
        position: at,
        shape: PadShape::Rect,
        size: Size::new(mm(w), mm(h)),
        copper: Some(LayerSpan::on(layer)),
        net: Some(0),
        ..Default::default()
    });
    b.pads.len() - 1
}

pub(super) fn track(b: &mut Board, layer: Layer, width: f64, shape: Shape) {
    b.tracks.push(Track {
        net: Some(0),
        ..Track::new(layer, mm(width), shape)
    });
}

pub(super) fn line(b: &mut Board, layer: Layer, width: f64, start: Point, end: Point) {
    track(b, layer, width, Shape::Line { start, end });
}

/// Pads A and B 10 mm apart, joined by one straight track.
pub(super) fn trunk(width: f64) -> Board {
    let mut b = base();
    pad(&mut b, 0, p(0.0, 0.0), TOP, (1.0, 1.0));
    pad(&mut b, 1, p(10.0, 0.0), TOP, (1.0, 1.0));
    line(&mut b, TOP, width, p(0.0, 0.0), p(10.0, 0.0));
    b
}
