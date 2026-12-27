//! Round-5 drawing fixes against KiCad 11 (D5-1, D5-2, D5-3, D5-8, D5-10).

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Bounds, Item, Owner, Prim};
use ecad_model::Board;
use ecad_model::board::Graphic;
use ecad_model::geometry::{
    Contour, Dash, Fill, Point, Shape, Stroke, Text, TextMetrics, TextStyle, mm,
};
use ecad_model::layer::{Layer, Side};
use ecad_model::schematic::{
    LabelKind, LabelShape, NetLabel, Pin, PinDecoration, PinElectrical, SchGraphic, SchSymbol,
    Sheet, Wire,
};

fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

fn label(kind: LabelKind, shape: LabelShape, text: &str, metrics: TextMetrics) -> NetLabel {
    NetLabel {
        kind,
        shape,
        text: Text {
            text: text.into(),
            position: p(100.0, 50.0),
            rotation: 0.0,
            style: TextStyle {
                height: mm(1.27),
                metrics,
                ..TextStyle::default()
            },
            visible: true,
        },
        graphics: Vec::new(),
        length: None,
        parameters: std::collections::BTreeMap::new(),
    }
}

fn sheet_items(sheet: &Sheet, theme: &SheetTheme) -> Vec<Item> {
    sheet_drawing(sheet, theme).layers[0].items.clone()
}

/// D5-1: a KiCad directive label is its stem and end shape (the reader's `graphics`) and its
/// fields (sheet texts): no box on the wire, no second `name: value` copy of the fields.
#[test]
fn kicad_directive_labels_draw_only_their_graphics() {
    // A label as older readers built it (`dot` read as a power circle) still draws no box.
    let mut flag = label(
        LabelKind::Directive,
        LabelShape::PowerCircle,
        "",
        TextMetrics::KiCad,
    );
    flag.length = Some(mm(2.54));
    flag.parameters.insert("Netclass".into(), "Power".into());
    flag.graphics.push(SchGraphic {
        shape: Shape::Line {
            start: p(100.0, 50.0),
            end: p(100.0, 52.54),
        },
        stroke: Stroke::default(),
        fill: Fill::None,
    });
    let sheet = Sheet {
        labels: vec![flag],
        ..Sheet::default()
    };
    let items: Vec<_> = sheet_items(&sheet, &SheetTheme::kicad())
        .into_iter()
        .filter(|i| i.owner == Some(Owner::Label(0)))
        .collect();
    assert!(
        items.iter().all(|i| !matches!(i.prim, Prim::Text { .. })),
        "{items:?}"
    );
    assert!(
        items
            .iter()
            .all(|i| !matches!(i.prim, Prim::Stroke { closed: true, .. })),
        "{items:?}"
    );
    assert_eq!(items.len(), 1, "only the stem: {items:?}");
}

fn bounds_of(items: &[Item]) -> (Bounds, Bounds) {
    let mut outline = Bounds::EMPTY;
    let mut ink = Bounds::EMPTY;
    for i in items {
        match &i.prim {
            Prim::Stroke {
                points,
                closed: true,
                ..
            } => points.iter().for_each(|q| outline.include(*q)),
            t @ Prim::Text { .. } => {
                if let Some(st) = t.stroke_text() {
                    ink.union(&st.bounds);
                }
            }
            _ => {}
        }
    }
    (outline, ink)
}

/// D5-2: a KiCad global label's flag is sized from the measured text, so wide and narrow
/// text both sit inside it with KiCad's margins, and it is `h/2 + 0.375 h + pen` half high.
#[test]
fn kicad_global_labels_fit_their_text() {
    let h = 1.27_f32;
    for (text, shape) in [
        ("WWWWWWWWWW", LabelShape::Input),
        ("iiiiiiiiii", LabelShape::Input),
        ("GND", LabelShape::Output),
        ("BIDI", LabelShape::Bidirectional),
        ("PASS", LabelShape::Passive),
    ] {
        let sheet = Sheet {
            labels: vec![label(LabelKind::Global, shape, text, TextMetrics::KiCad)],
            ..Sheet::default()
        };
        let (outline, ink) = bounds_of(&sheet_items(&sheet, &SheetTheme::kicad()));
        assert!(!outline.is_empty() && !ink.is_empty(), "{text}");
        // The flag starts at the anchor.
        assert!((outline.min[0] - 100.0).abs() < 1e-3, "{text}: {outline:?}");
        // The ink is inside the flag, and the flag ends within a text height after it.
        assert!(ink.max[0] < outline.max[0], "{text}: {ink:?} {outline:?}");
        let tail = outline.max[0] - ink.max[0];
        let nose = if matches!(shape, LabelShape::Output | LabelShape::Bidirectional) {
            h / 2.0 + 0.375 * h
        } else {
            0.0
        };
        assert!(tail - nose < h, "{text}: {tail}");
        // The default pen, which also draws the text.
        let pen = 0.1524;
        let half = (outline.max[1] - outline.min[1]) / 2.0;
        assert!(
            (half - (h / 2.0 + 0.375 * h + pen)).abs() < 1e-3,
            "{text}: {half}"
        );
    }
    // Altium-styled global labels keep their outline rule.
    let sheet = Sheet {
        labels: vec![label(
            LabelKind::Global,
            LabelShape::Input,
            "GND",
            TextMetrics::Altium,
        )],
        ..Sheet::default()
    };
    let (outline, _) = bounds_of(&sheet_items(&sheet, &SheetTheme::altium()));
    assert!(
        ((outline.max[1] - outline.min[1]) / 2.0 - 0.75 * h).abs() < 1e-3,
        "{outline:?}"
    );
}

fn symbol_with(pin: Pin) -> Sheet {
    Sheet {
        symbols: vec![SchSymbol {
            designator: "U1".into(),
            pins: vec![pin],
            ..SchSymbol::default()
        }],
        ..Sheet::default()
    }
}

fn pin_strokes(sheet: &Sheet, theme: &SheetTheme) -> Vec<Vec<[f32; 2]>> {
    sheet_items(sheet, theme)
        .into_iter()
        .filter(|i| matches!(i.owner, Some(Owner::Pin { .. })))
        .filter_map(|i| match i.prim {
            Prim::Stroke { points, .. } => Some(points),
            _ => None,
        })
        .collect()
}

/// D5-3: a KiCad no-connect pin draws an X of 15 mil half-size on its connection point and
/// none of its decoration.
#[test]
fn kicad_no_connect_pins_have_an_x() {
    let pin = Pin {
        number: "5".into(),
        position: p(10.0, 20.0),
        length: mm(2.54),
        electrical: PinElectrical::NoConnect,
        decoration: PinDecoration::Inverted,
        number_size: mm(1.27),
        name_size: mm(1.27),
        ..Pin::default()
    };
    let strokes = pin_strokes(&symbol_with(pin.clone()), &SheetTheme::kicad());
    let r = 0.381;
    for (a, b) in [
        ([10.0 - r, 20.0 - r], [10.0 + r, 20.0 + r]),
        ([10.0 + r, 20.0 - r], [10.0 - r, 20.0 + r]),
    ] {
        assert!(
            strokes.iter().any(|s| s.len() == 2
                && (s[0][0] - a[0]).abs() < 1e-4
                && (s[0][1] - a[1]).abs() < 1e-4
                && (s[1][0] - b[0]).abs() < 1e-4
                && (s[1][1] - b[1]).abs() < 1e-4),
            "{strokes:?}"
        );
    }
    let circles = sheet_items(&symbol_with(pin), &SheetTheme::kicad())
        .into_iter()
        .filter(|i| matches!(i.prim, Prim::Circle { .. }))
        .count();
    assert_eq!(circles, 0, "no inversion bubble on an NC pin");
}

/// D5-10: KiCad sizes a clock wedge by half the name size and the bubble by half the number
/// size; Altium keeps its fixed 0.635 mm marks.
#[test]
fn kicad_pin_marks_scale_with_the_pin_text() {
    let pin = |decoration| Pin {
        number: "1".into(),
        name: "CLK".into(),
        position: p(10.0, 20.0),
        length: mm(5.08),
        decoration,
        show_name: true,
        show_number: true,
        name_size: mm(2.0),
        number_size: mm(1.0),
        ..Pin::default()
    };
    let wedge_half = |theme: &SheetTheme| {
        pin_strokes(&symbol_with(pin(PinDecoration::Clock)), theme)
            .into_iter()
            .find(|s| s.len() == 3)
            .map(|s| (s[0][1] - s[2][1]).abs() / 2.0)
            .unwrap()
    };
    assert!((wedge_half(&SheetTheme::kicad()) - 1.0).abs() < 1e-4);
    assert!((wedge_half(&SheetTheme::altium()) - 0.635).abs() < 1e-4);
    let bubble = |theme: &SheetTheme| {
        sheet_items(&symbol_with(pin(PinDecoration::Inverted)), theme)
            .into_iter()
            .find_map(|i| match i.prim {
                Prim::Circle { radius, .. } => Some(radius),
                _ => None,
            })
            .unwrap()
    };
    assert!((bubble(&SheetTheme::kicad()) - 0.5).abs() < 1e-4);
    assert!((bubble(&SheetTheme::altium()) - 0.635).abs() < 1e-4);
}

/// D5-8: dashed PCB graphics and schematic buses are split into marks; their line endings
/// stay solid.
#[test]
fn dashed_board_graphics_and_buses_are_dashed() {
    let mut b = Board::default();
    b.outlines.push(Contour::rect(p(0.0, 0.0), p(30.0, 30.0)));
    b.copper_layer_count = 2;
    let silk = Layer::Silkscreen(Side::Top);
    b.graphics.push(Graphic {
        layer: silk,
        shape: Shape::Line {
            start: p(2.0, 2.0),
            end: p(22.0, 2.0),
        },
        stroke: Stroke {
            width: mm(0.15),
            dash: Dash::Dash,
            ..Stroke::default()
        },
        filled: false,
        component: None,
        net: None,
        clear: false,
        keepout: None,
        id: None,
    });
    let d = board_drawing(&b, &BoardOptions::default());
    let layer = d
        .layers
        .iter()
        .find(|l| {
            l.items
                .iter()
                .any(|i| matches!(i.prim, Prim::Stroke { .. }))
        })
        .unwrap();
    let marks = layer
        .items
        .iter()
        .filter(|i| matches!(i.prim, Prim::Stroke { .. }))
        .count();
    // 0.15 mm pen: 1.65 mm dashes every 2.25 mm over 20 mm.
    assert_eq!(marks, 9, "{:?}", layer.items);

    let sheet = Sheet {
        buses: vec![Wire {
            points: vec![p(0.0, 0.0), p(20.0, 0.0)],
            stroke: Stroke {
                width: mm(0.3),
                dash: Dash::Dot,
                ..Stroke::default()
            },
        }],
        ..Sheet::default()
    };
    let bus_marks = sheet_items(&sheet, &SheetTheme::kicad())
        .into_iter()
        .filter(|i| i.owner.is_none() && matches!(i.prim, Prim::Stroke { .. }))
        .count();
    assert!(bus_marks > 10, "{bus_marks}");
}
