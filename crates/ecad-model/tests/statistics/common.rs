//! What the tests of the statistics share: boards are drawn in millimetres.

use std::f64::consts::PI;

use ecad_model::Diagnostic;
use ecad_model::board::{Drill, Graphic, Hole, Pad, PadShape};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::statistics::Located;

pub const TOP: Layer = Layer::TOP_COPPER;
pub const BOTTOM: Layer = Layer::BOTTOM_COPPER;
pub const MASK: Layer = Layer::SolderMask(Side::Top);
pub const SILK: Layer = Layer::Silkscreen(Side::Top);

/// A place in millimetres.
pub fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

/// A rectangle by its lower left corner, its width and its height, millimetres.
pub fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
}

/// A filled contour, drawn without a pen.
pub fn area(layer: Layer, contour: Contour) -> Graphic {
    Graphic {
        filled: true,
        ..Graphic::new(
            layer,
            Shape::Polygon(Polygon::simple(contour)),
            Stroke {
                width: -1,
                ..Stroke::default()
            },
        )
    }
}

/// A filled circle.
pub fn dot(layer: Layer, x: f64, y: f64, diameter: f64) -> Graphic {
    let ring = Shape::Circle {
        center: at(x, y),
        radius: mm(diameter / 2.0),
    };
    Graphic {
        filled: true,
        ..Graphic::new(layer, ring, Stroke::default())
    }
}

/// The area of a circle.
pub fn disc(diameter: f64) -> f64 {
    PI * diameter * diameter / 4.0
}

/// A hole of its own.
pub fn hole(position: Point, drill: Drill) -> Hole {
    Hole {
        position,
        drill,
        ..Hole::default()
    }
}

/// A round hole of its own, millimetres.
pub fn round_hole(x: f64, y: f64, diameter: f64, plated: bool) -> Hole {
    Hole {
        position: at(x, y),
        drill: Drill {
            diameter: mm(diameter),
            plated,
            ..Drill::default()
        },
        ..Hole::default()
    }
}

pub fn span(from: Layer, to: Layer) -> LayerSpan {
    LayerSpan { from, to }
}

/// A rectangular pad on one layer.
pub fn land(x: f64, y: f64, w: f64, h: f64, layer: Layer) -> Pad {
    Pad {
        position: at(x, y),
        shape: PadShape::Rect,
        size: Size::new(mm(w), mm(h)),
        copper: Some(LayerSpan::on(layer)),
        ..Pad::default()
    }
}

/// A layer of a stack-up, millimetres.
pub fn entry(material: StackMaterial, layer: Option<Layer>, thickness: f64) -> StackEntry {
    StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    }
}

/// The codes of some notes and how often each was found.
pub fn codes(notes: &[Diagnostic]) -> Vec<(&str, Option<u32>)> {
    notes.iter().map(|n| (n.code.as_str(), n.count)).collect()
}

/// The ends of a measured value, which has to be within 0.01 of `expected`.
#[track_caller]
pub fn measured(value: Option<&Located>, expected: f64) -> [Point; 2] {
    let found = value.expect("a place");
    near(found.value, expected, 1e-2);
    [found.from, found.to]
}

/// Checks that there is a value and that it is less than `margin` from `expected`.
#[track_caller]
pub fn near(value: impl Into<Option<f64>>, expected: f64, margin: f64) {
    let value = value.into().expect("a value");
    let is_near = (value - expected).abs() < margin;
    assert!(is_near, "{value} is not {expected}");
}

/// Check the decoded figures and their serialised form independently.
#[cfg(feature = "serde")]
#[track_caller]
pub fn assert_json_round_trip<T>(value: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug + PartialEq,
{
    let json = serde_json::to_string(value).unwrap();
    let back: T = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, value);
    assert_eq!(serde_json::to_string(&back).unwrap(), json);
}

/// Codes without the shared namespace.
pub fn short_codes(notes: &[Diagnostic]) -> Vec<(&str, Option<u32>)> {
    let notes = notes.iter();
    notes
        .map(|n| {
            let code = n.code.strip_prefix("model.statistics.");
            (code.expect("a code of the statistics"), n.count)
        })
        .collect()
}
