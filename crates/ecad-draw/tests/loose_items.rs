//! What belongs to no part, pad or via can be picked too.

use ecad_draw::board::{BoardOptions, board_drawing, negative_plane};
use ecad_draw::{Owner, Prim};
use ecad_model::Board;
use ecad_model::board::{
    BoardText, Component, Drill, Graphic, Hole, TextRole, Via, ViaMask, ViaProtection,
};
use ecad_model::geometry::{Contour, HAlign, Point, Shape, Stroke, Text, TextStyle, VAlign, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};

const SILK: Layer = Layer::Silkscreen(Side::Top);

fn text(at: Point, component: Option<usize>) -> BoardText {
    BoardText {
        layer: SILK,
        text: Text {
            text: "H".into(),
            position: at,
            rotation: 0.0,
            style: TextStyle {
                height: mm(2.0),
                h_align: HAlign::Center,
                v_align: VAlign::Middle,
                ..TextStyle::default()
            },
            visible: true,
        },
        role: TextRole::Plain,
        component,
        knockout: false,
        frame: None,
        id: None,
    }
}

fn line(y: f64, component: Option<usize>) -> Graphic {
    Graphic {
        layer: SILK,
        shape: Shape::Line {
            start: Point::from_mm(0.0, y),
            end: Point::from_mm(5.0, y),
        },
        stroke: Stroke {
            width: mm(0.2),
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

/// PV-DRAW-4.8: a hole, a graphic and a text of the board are owners of their own; those of a
/// footprint belong to the part.
#[test]
fn a_loose_hole_graphic_and_text_are_picked() {
    let mut board = Board::default();
    let net = board.intern_net("GND");
    board.components.push(Component {
        position: Point::from_mm(30.0, 5.0),
        ..Component::default()
    });
    board.holes.push(Hole {
        position: Point::from_mm(10.0, 10.0),
        drill: Drill {
            diameter: mm(3.0),
            ..Drill::default()
        },
        ..Hole::default()
    });
    board.texts = vec![
        text(Point::from_mm(20.0, 10.0), None),
        text(Point::from_mm(30.0, 10.0), Some(0)),
    ];
    board.graphics = vec![line(0.0, None), line(3.0, Some(0))];
    board.graphics[0].net = Some(net);
    let d = board_drawing(&board, &BoardOptions::default());
    let first = |p| d.hit(p, 0.1, |l| l.visible).first().copied();
    assert_eq!(first([10.0, 10.0]), Some(Owner::Hole(0)));
    assert_eq!(first([20.0, 10.0]), Some(Owner::Text(0)));
    assert_eq!(first([30.0, 10.0]), Some(Owner::Component(0)));
    assert_eq!(first([2.0, 0.0]), Some(Owner::Graphic(0)));
    assert_eq!(first([2.0, 3.0]), Some(Owner::Component(0)));
    assert_eq!(Owner::Graphic(0).net(&board), Some(net));
    assert_eq!(Owner::Graphic(0).component(&board), None);
    assert_eq!(Owner::Text(1).component(&board), Some(0));
}

/// PV-DRAW-2.9: antipads keep the clearance of the board, or else 0.508 mm.
#[test]
fn antipads_keep_the_clearance_of_the_board() {
    let plane = Layer::Copper(1);
    let mut board = Board {
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
        copper_layer_count: 4,
        negative_planes: vec![plane],
        ..Board::default()
    };
    board.vias.push(Via {
        position: Point::from_mm(10.0, 5.0),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
    for (clearance, radius) in [(None, 0.658), (Some(mm(0.2)), 0.35), (Some(-mm(1.0)), 0.15)] {
        board.plane_clearance = clearance;
        let antipads = negative_plane(&board, plane).unwrap().antipads;
        assert_eq!(antipads.len(), 1);
        let width = antipads[0].bbox().width() as f64 / 1e6;
        assert!((width - 2.0 * radius).abs() < 1e-3, "{clearance:?} {width}");
        let d = board_drawing(&board, &BoardOptions::default());
        let drawn = d.layer_of(plane).unwrap().items.last().unwrap();
        assert!(drawn.clear && matches!(drawn.prim, Prim::Fill { .. }));
        assert!((f64::from(drawn.bounds().size()[0]) - width).abs() < 0.01);
    }
}
