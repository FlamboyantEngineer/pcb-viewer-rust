//! A drawing as JSON, for a program that is not written in Rust.
#![cfg(feature = "serde")]

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::{Image, Item, Prim, Rgba};
use ecad_model::Board;
use ecad_model::board::{Component, Pad, PadShape};
use ecad_model::geometry::{Contour, Point, Size, mm};
use ecad_model::layer::LayerSpan;
use serde_json::json;

/// PV-JSON-6.1 to 6.3
#[test]
fn a_drawing_is_written_with_its_layers_items_and_targets() {
    let mut board = Board {
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
        copper_layer_count: 2,
        ..Board::default()
    };
    board.components.push(Component::default());
    board.pads.push(Pad {
        component: Some(0),
        shape: PadShape::Circle,
        size: Size::new(mm(2.0), mm(2.0)),
        position: Point::from_mm(5.0, 5.0),
        copper: Some(LayerSpan::THROUGH),
        ..Pad::default()
    });
    let mut drawing = board_drawing(&board, &BoardOptions::default());
    drawing.images.push(Image {
        mime: "image/png".into(),
        data: b"abcd".to_vec(),
    });
    let label = Prim::Circle {
        center: [1.0, 2.0],
        radius: 0.5,
        width: 0.0,
    };
    let mark = Item::new(label).color(Some(Rgba([1, 2, 255, 128])));
    drawing.layers[0].items.push(mark);
    let value = serde_json::to_value(&drawing).unwrap();
    assert_eq!(value["layers"][0]["key"], "bottom_copper");
    assert_eq!(value["layers"][0]["kind"], "copper");
    let items = value["layers"][0]["items"].as_array().unwrap();
    assert_eq!(items[0]["owner"], "pad-0");
    let last = items.last().unwrap();
    assert_eq!(last["color"], "#0102ff80");
    let circle = json!({"kind": "circle", "center": [1.0, 2.0], "radius": 0.5, "width": 0.0});
    assert_eq!(last["prim"], circle);
    assert_eq!(value["targets"]["bodies"]["component-0"]["min"][0], 4.0);
    assert_eq!(value["targets"]["members"]["pad-0"], "component-0");
    assert_eq!(value["substrate"][1], "#0b2a1aff");
    let image = json!({"mime": "image/png", "data": "YWJjZA=="});
    assert_eq!(value["images"][0], image);
    let text = |d| serde_json::to_string(d).unwrap();
    assert_eq!(text(&drawing), text(&drawing.clone()));
}
