//! Non-finite numbers in a model or a display list never panic the drawing (DR10, D9).

use ecad_draw::contour_pts;
use ecad_model::geometry::{Contour, PathSegment};

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::tess::Mesh2;
use ecad_draw::{Anchor, DrawLayer, Item, LayerKind, Prim, Rgba, TextFont};
use ecad_model::Board;
use ecad_model::board::{BoardText, Graphic, Pad, PadShape};
use ecad_model::geometry::{
    HAlign, Point, Shape, Size, Stroke, Text, TextMetrics, TextStyle, VAlign, mm,
};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_model::schematic::{SchGraphic, Sheet};

fn text(rotation: f64) -> Text {
    Text {
        text: "X".into(),
        position: Point::new(mm(10.0), mm(10.0)),
        rotation,
        style: TextStyle {
            height: mm(1.0),
            ..TextStyle::default()
        },
        visible: true,
    }
}

#[test]
fn non_finite_angles_in_a_board_do_not_panic() {
    let mut board = Board {
        copper_layer_count: 2,
        ..Board::default()
    };
    for (i, r) in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY]
        .into_iter()
        .enumerate()
    {
        for layer in [Layer::TOP_COPPER, Layer::Silkscreen(Side::Top)] {
            board.texts.push(BoardText {
                knockout: i == 1,
                ..BoardText::new(layer, text(r))
            });
        }
        board.graphics.push(Graphic::new(
            Layer::TOP_COPPER,
            Shape::Arc {
                center: Point::new(0, 0),
                radius: mm(1.0),
                start_angle: r,
                // An infinite sweep is left out: ecad_model's own `Shape::bbox` (used by
                // `Board::bbox` and `Sheet::page_bbox`) loops on it; reported to the model.
                sweep: f64::NAN,
            },
            Stroke {
                width: mm(0.1),
                ..Stroke::default()
            },
        ));
        board.graphics.push(Graphic {
            filled: true,
            clear: i == 2,
            ..Graphic::new(
                Layer::TOP_COPPER,
                Shape::Ellipse {
                    center: Point::new(0, 0),
                    radius_x: mm(1.0),
                    radius_y: mm(2.0),
                    rotation: r,
                },
                Stroke::default(),
            )
        });
        board.pads.push(Pad {
            shape: PadShape::RoundRect {
                corner_radius: mm(0.2),
            },
            size: Size::new(mm(1.0), mm(2.0)),
            rotation: r,
            copper: Some(LayerSpan::THROUGH),
            ..Pad::default()
        });
    }
    for side in [Side::Top, Side::Bottom] {
        let d = board_drawing(
            &board,
            &BoardOptions {
                side,
                ..BoardOptions::default()
            },
        );
        for l in &d.layers {
            let _ = Mesh2::board_layer(l);
            let mut m = Mesh2::default();
            for it in &l.items {
                m.add(&it.prim, l.color);
                let _ = it.bounds();
            }
        }
    }
}

#[test]
fn non_finite_primitives_leave_the_rest_of_a_layer_drawn() {
    let mut l = DrawLayer::new("c", "c", LayerKind::Copper, Rgba::hex(0xff_0000), true);
    l.items.push(Item::new(Prim::Fill {
        rings: vec![vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]],
    }));
    l.items.push(Item::new(Prim::Text {
        text: "AB".into(),
        position: [1.0, 1.0],
        height: 1.0,
        rotation: f32::NAN,
        anchor: Anchor {
            h: HAlign::Left,
            v: VAlign::Bottom,
        },
        mirrored: false,
        bold: false,
        italic: false,
        font: TextFont::Stroke,
        metrics: TextMetrics::KiCad,
        width: 0.0,
        thickness: 0.0,
        fit: 0.0,
        net_bars: false,
        line_spacing: 1.0,
        kicad_em: true,
    }));
    l.items.push(Item::new(Prim::Stroke {
        points: vec![[f32::NAN, 1.0], [2.0, 2.0]],
        width: 0.2,
        closed: false,
    }));
    l.items.push(Item::new(Prim::Circle {
        center: [f32::INFINITY, 0.0],
        radius: 1.0,
        width: 0.0,
    }));
    let mut clear = Item::new(Prim::Fill {
        rings: vec![vec![[f32::NAN, 0.0], [1.0, 0.0], [1.0, 1.0]]],
    });
    clear.clear = true;
    l.items.push(clear);
    let mesh = Mesh2::board_layer(&l);
    assert!(mesh.positions.iter().flatten().all(|v| v.is_finite()));
    assert!(mesh.triangle_count() >= 2, "the square is still drawn");
    let mut m = Mesh2::default();
    for it in &l.items {
        m.add(&it.prim, l.color);
    }
    assert!(m.positions.iter().flatten().all(|v| v.is_finite()));
}

/// PV-DRAW-5.3
#[test]
fn what_lies_a_light_second_away_is_left_out_and_does_not_panic() {
    let square = |x: f32, s: f32| vec![[x, 0.0], [x + s, 0.0], [x + s, s], [x, s]];
    let mut l = DrawLayer::new("c", "c", LayerKind::Copper, Rgba::hex(0xff_0000), true);
    let far = i64::MAX as f32 / 1e6;
    let prims = [
        Prim::Stroke {
            points: (0..25).map(|i| [i as f32, (i * i) as f32 * 0.1]).collect(),
            width: far,
            closed: false,
        },
        Prim::Fill {
            rings: vec![square(0.0, far), square(1.0, far / 3.0)],
        },
        Prim::Circle {
            center: [far, 0.0],
            radius: far,
            width: far / 2.0,
        },
        Prim::Fill {
            rings: vec![square(0.0, 4.0)],
        },
    ];
    l.items.extend(prims.map(Item::new));
    let mesh = Mesh2::board_layer(&l);
    assert_eq!(mesh.triangle_count(), 2, "only the square");
    let mut direct = Mesh2::default();
    for it in &l.items[1..2] {
        direct.add(&it.prim, l.color);
    }
    assert_eq!(direct.triangle_count(), 0);
}

#[test]
fn non_finite_angles_in_a_sheet_do_not_panic() {
    let mut sheet = Sheet::default();
    for r in [f64::NAN, f64::INFINITY] {
        sheet.texts.push(text(r));
        sheet.graphics.push(SchGraphic {
            shape: Shape::Arc {
                center: Point::new(0, 0),
                radius: mm(1.0),
                start_angle: r,
                // An infinite sweep is left out: ecad_model's own `Shape::bbox` (used by
                // `Board::bbox` and `Sheet::page_bbox`) loops on it; reported to the model.
                sweep: f64::NAN,
            },
            stroke: Stroke::default(),
            fill: ecad_model::geometry::Fill::Outline,
        });
    }
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    let mut m = Mesh2::default();
    for it in &d.layers[0].items {
        m.add(&it.prim, d.layers[0].color);
        let _ = it.bounds();
    }
}

#[test]
fn a_contour_arc_with_an_infinite_sweep_is_drawn_as_its_chord() {
    let c = Contour {
        start: Point::new(0, 0),
        segments: vec![
            PathSegment::Arc {
                center: Point::new(mm(1.0), 0),
                to: Point::new(mm(2.0), 0),
                sweep: f64::INFINITY,
            },
            PathSegment::Line {
                to: Point::new(mm(1.0), mm(1.0)),
            },
        ],
    };
    assert_eq!(contour_pts(&c), vec![[0.0, 0.0], [2.0, 0.0], [1.0, 1.0]]);
}
