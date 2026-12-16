//! Boards and sheets become layered drawings that answer pointer queries.

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Owner, Prim};
use ecad_model::Board;
use ecad_model::board::{Component, Pad, PadShape, Track, Via};
use ecad_model::geometry::{Contour, Point, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_model::schematic::{Pin, SchSymbol, Sheet, Wire};

fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

fn board() -> Board {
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
        copper: LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        },
        mask: [true, false],
        net: Some(gnd),
        ..Pad::default()
    });
    b.tracks.push(Track {
        layer: Layer::TOP_COPPER,
        width: mm(0.25),
        shape: Shape::Line {
            start: p(5.0, 5.0),
            end: p(15.0, 5.0),
        },
        net: Some(gnd),
        component: None,
    });
    b.vias.push(Via {
        position: p(15.0, 5.0),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: Some(gnd),
        tented: [true, true],
    });
    b
}

#[test]
fn board_layers_stack_from_the_viewed_side() {
    let d = board_drawing(&board(), &BoardOptions::default());
    let keys: Vec<&str> = d.layers.iter().map(|l| l.key.as_str()).collect();
    let top = keys.iter().position(|k| *k == "top_copper").unwrap();
    let bottom = keys.iter().position(|k| *k == "bottom_copper").unwrap();
    assert!(
        bottom < top,
        "top copper drawn over bottom copper from above: {keys:?}"
    );
    assert_eq!(keys.last(), Some(&"holes"));
    assert!(!d.mirrored);
    let from_below = board_drawing(
        &board(),
        &BoardOptions {
            side: Side::Bottom,
            ..BoardOptions::default()
        },
    );
    assert!(from_below.mirrored);
    let keys: Vec<&str> = from_below.layers.iter().map(|l| l.key.as_str()).collect();
    assert!(
        keys.iter().position(|k| *k == "top_copper")
            < keys.iter().position(|k| *k == "bottom_copper")
    );
}

#[test]
fn picking_prefers_pads_over_tracks_and_finds_nets() {
    let d = board_drawing(&board(), &BoardOptions::default());
    let hits = d.hit([5.0, 5.0], 0.01, |_| true);
    assert_eq!(hits.first(), Some(&Owner::Pad(0)));
    assert!(hits.contains(&Owner::Track(0)));
    let mid = d.hit([10.0, 5.05], 0.01, |_| true);
    assert_eq!(mid.first(), Some(&Owner::Track(0)));
    assert_eq!(
        d.hit([10.0, 8.0], 0.01, |_| true),
        [] as [ecad_draw::Owner; 0]
    );
    let top = d.layer("top_copper").unwrap();
    assert!(top.items.iter().all(|i| i.net == Some(0)));
    // The mask layer holds the opening for the pad.
    assert!(
        d.layer("top_solder_mask")
            .is_some_and(|l| l.items.iter().any(|i| i.owner == Some(Owner::Pad(0))))
    );
}

#[test]
fn sheet_drawing_owns_symbols_pins_and_wires() {
    let mut s = Sheet {
        name: "root".into(),
        ..Sheet::default()
    };
    s.symbols.push(SchSymbol {
        designator: "R1".into(),
        pins: vec![Pin {
            number: "1".into(),
            position: p(0.0, 0.0),
            length: mm(2.54),
            show_number: true,
            number_size: mm(1.0),
            ..Pin::default()
        }],
        ..SchSymbol::default()
    });
    s.wires.push(Wire {
        points: vec![p(0.0, 0.0), p(-10.0, 0.0)],
        ..Wire::default()
    });
    let d = sheet_drawing(&s, &SheetTheme::default());
    assert_eq!(d.layers.len(), 1);
    let items = &d.layers[0].items;
    assert!(
        items
            .iter()
            .any(|i| i.owner == Some(Owner::Pin { symbol: 0, pin: 0 }))
    );
    assert!(
        items
            .iter()
            .any(|i| matches!(i.prim, Prim::Text { ref text, .. } if text == "1"))
    );
    let hits = d.hit([-5.0, 0.0], 0.05, |_| true);
    assert_eq!(hits.first(), Some(&Owner::Wire(0)));
}

fn texts(d: &ecad_draw::Drawing) -> Vec<(String, ecad_draw::TextFont)> {
    d.layers[0]
        .items
        .iter()
        .filter_map(|i| match &i.prim {
            Prim::Text { text, font, .. } => Some((text.clone(), *font)),
            _ => None,
        })
        .collect()
}

#[test]
fn kicad_sheet_has_kicads_drawing_sheet_and_stroke_text() {
    let mut s = Sheet {
        name: "root".into(),
        file_name: "demo.kicad_sch".into(),
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        ..Sheet::default()
    };
    s.title_block.insert("title".into(), "Demo".into());
    let d = sheet_drawing(&s, &SheetTheme::kicad());
    assert_eq!(d.background, ecad_draw::Rgba::hex(0xf5_f4ef));
    let t = texts(&d);
    for want in [
        "Title: Demo",
        "Size: A4",
        "File: demo.kicad_sch",
        "1",
        "6",
        "A",
        "D",
    ] {
        assert!(t.iter().any(|(s, _)| s == want), "missing {want}");
    }
    assert!(t.iter().all(|(_, f)| *f == ecad_draw::TextFont::Stroke));
}

#[test]
fn altium_sheet_uses_its_paper_zones_and_serif_text() {
    use ecad_model::geometry::{Color, Text};
    use ecad_model::schematic::PageFrame;
    let mut s = Sheet {
        name: "root".into(),
        file_name: "demo.SchDoc".into(),
        paper: Some(Size::new(mm(292.1), mm(193.04))),
        background: Some(Color::rgba(255, 252, 248, 255)),
        frame: Some(PageFrame {
            border: true,
            title_block: true,
            zones_x: 4,
            zones_y: 4,
            margin: mm(5.08),
            color: None,
        }),
        ..Sheet::default()
    };
    s.title_block.insert("Title".into(), "Blocks".into());
    s.texts.push(Text {
        text: "=Title".into(),
        position: p(20.0, 20.0),
        rotation: 0.0,
        style: ecad_model::geometry::TextStyle::default(),
        visible: true,
    });
    let d = sheet_drawing(&s, &SheetTheme::altium());
    let t = texts(&d);
    for want in [
        "1",
        "4",
        "A",
        "D",
        "Title",
        "Revision",
        "Blocks",
        "demo.SchDoc",
    ] {
        assert!(t.iter().any(|(s, _)| s == want), "missing {want}");
    }
    assert!(!t.iter().any(|(s, _)| s == "=Title"));
    assert!(t.iter().all(|(_, f)| *f == ecad_draw::TextFont::Serif));
}

#[test]
fn dashes_follow_kicads_proportions() {
    let marks = ecad_draw::dashed(
        &[[0.0, 0.0], [10.0, 0.0]],
        false,
        &ecad_draw::dash_pattern(ecad_model::geometry::Dash::Dash, 0.1).unwrap(),
    );
    // 1.1 mm dashes every 1.5 mm.
    assert_eq!(marks.len(), 7);
    assert!((marks[1][0][0] - 1.5).abs() < 1e-4);
}
