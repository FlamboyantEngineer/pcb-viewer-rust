//! Corner cases of the schematic model: hierarchy paths, sheet files, label artwork and bounds.
use std::collections::BTreeMap;

use ecad_model::geometry::*;
use ecad_model::schematic::*;

fn text(s: &str, x: f64, y: f64, rotation: f64) -> Text {
    Text {
        text: s.into(),
        position: Point::from_mm(x, y),
        rotation,
        style: TextStyle::default(),
        visible: true,
    }
}

fn line(a: Point, b: Point) -> SchGraphic {
    SchGraphic {
        shape: Shape::Line { start: a, end: b },
        stroke: Stroke::default(),
        fill: Fill::None,
    }
}

fn port(kind: LabelKind, shape: LabelShape, rotation: f64) -> NetLabel {
    NetLabel {
        kind,
        shape,
        text: text("GND", 10.0, 10.0, rotation),
        graphics: vec![line(Point::ZERO, Point::new(1, 1))],
        length: Some(mil(90.0)),
        parameters: BTreeMap::new(),
    }
}

#[test]
fn an_angle_that_is_not_finite_counts_as_zero() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for (kind, shape) in [
            (LabelKind::Power, LabelShape::Ground),
            (LabelKind::Local, LabelShape::Ground),
            (LabelKind::Global, LabelShape::Input),
            (LabelKind::SheetPin, LabelShape::Input),
        ] {
            assert_eq!(
                port(kind, shape, bad).artwork_text(),
                port(kind, shape, 0.0).artwork_text(),
                "{kind:?} {bad}"
            );
        }
        let pin = |direction| Pin {
            position: Point::from_mm(50.0, 50.0),
            direction,
            length: mil(100.0),
            ..Pin::default()
        };
        assert_eq!(pin(bad).body_end(), pin(0.0).body_end());
    }
}
