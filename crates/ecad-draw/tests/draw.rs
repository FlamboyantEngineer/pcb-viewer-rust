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
        copper: Some(LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        }),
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
        mask: [ecad_model::board::ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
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
            text_height: 0,
            text_font: None,
        }),
        ..Sheet::default()
    };
    s.title_block.insert("Title".into(), "Blocks".into());
    s.texts.push(Text {
        text: "=Title".into(),
        position: p(20.0, 20.0),
        rotation: 0.0,
        // As the Altium reader stores sheet text.
        style: ecad_model::geometry::TextStyle {
            metrics: ecad_model::geometry::TextMetrics::Altium,
            ..ecad_model::geometry::TextStyle::default()
        },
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

#[test]
fn kicad_sheet_pins_and_hierarchical_labels_are_a_small_flag_and_plain_text() {
    use ecad_draw::sheet::kicad_label;
    use ecad_model::geometry::{HAlign, Text, TextStyle, VAlign};
    use ecad_model::schematic::{LabelKind, LabelShape, NetLabel};
    let label = |kind, shape, rotation| NetLabel {
        kind,
        shape,
        text: Text {
            text: "SIG".into(),
            position: p(10.0, 10.0),
            rotation,
            style: TextStyle {
                height: mm(1.0),
                ..TextStyle::default()
            },
            visible: true,
        },
        graphics: Vec::new(),
        length: None,
        parameters: std::collections::BTreeMap::new(),
    };
    // An input hierarchical label reading left: a flag one text height long, text after it.
    let (flag, text) = kicad_label(
        &label(LabelKind::Hierarchical, LabelShape::Input, 180.0),
        0.15,
    )
    .unwrap();
    assert_eq!(flag.len(), 5);
    assert!(flag.iter().all(|q| q.x <= mm(10.0) && q.x >= mm(9.0)));
    assert_eq!(flag[0], p(10.0, 10.0), "an input flag points at its wire");
    assert_eq!(text.position, p(10.0 - 1.15, 10.0));
    assert_eq!((text.rotation, text.style.h_align), (0.0, HAlign::Right));
    assert_eq!(text.style.v_align, VAlign::Middle);
    // A sheet pin uses the opposite flag: an input pin points into the sheet.
    let (pin, _) = kicad_label(&label(LabelKind::SheetPin, LabelShape::Input, 0.0), 0.15).unwrap();
    assert_eq!(pin[0], p(11.0, 10.0));
    // A local label sits just above its wire, upright.
    let (none, text) = kicad_label(&label(LabelKind::Local, LabelShape::None, 90.0), 0.2).unwrap();
    assert_eq!(none, Vec::new());
    assert_eq!((text.rotation, text.style.v_align), (90.0, VAlign::Bottom));
    assert!(text.position.x < mm(10.0) - mm(0.2));
}

/// CX18, CONTRACT D9: title blocks read the canonical keys.
#[test]
fn title_blocks_read_the_canonical_keys() {
    use ecad_model::schematic::PageFrame;
    let mut s = Sheet {
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        ..Sheet::default()
    };
    for (k, v) in [
        ("title", "T"),
        ("revision", "B"),
        ("date", "2026-01-02"),
        ("company", "Co"),
        ("comment1", "c1"),
        ("sheet_number", "2"),
        ("sheet_count", "5"),
    ] {
        s.title_block.insert(k.into(), v.into());
    }
    let t = texts(&sheet_drawing(&s, &SheetTheme::kicad()));
    for want in [
        "Title: T",
        "Rev: B",
        "Date: 2026-01-02",
        "Co",
        "c1",
        "Id: 2/5",
    ] {
        assert!(
            t.iter().any(|(s, _)| s == want),
            "kicad missing {want}: {t:?}"
        );
    }
    s.frame = Some(PageFrame {
        border: true,
        title_block: true,
        zones_x: 4,
        zones_y: 4,
        margin: mm(5.08),
        color: None,
        text_height: 0,
        text_font: None,
    });
    let t = texts(&sheet_drawing(&s, &SheetTheme::altium()));
    for want in ["T", "B", "2026-01-02", "2", "5"] {
        assert!(
            t.iter().any(|(s, _)| s == want),
            "altium missing {want}: {t:?}"
        );
    }
}

/// CX17: reference and value fields are recognised by role, not by name, and hidden fields
/// are not drawn.
#[test]
fn symbol_fields_are_picked_by_role_and_hidden_ones_are_skipped() {
    use ecad_model::geometry::Text;
    use ecad_model::schematic::{Field, FieldRole};
    let field = |name: &str, value: &str, role, visible| Field {
        name: name.into(),
        text: Text {
            text: value.into(),
            position: p(10.0, 10.0),
            rotation: 0.0,
            style: ecad_model::geometry::TextStyle::default(),
            visible,
        },
        role,
        show_name: false,
    };
    let theme = SheetTheme::kicad();
    let mut s = Sheet::default();
    s.symbols.push(SchSymbol {
        designator: "U1".into(),
        unit: 2,
        unit_count: 2,
        fields: vec![
            field("Ref", "U1", FieldRole::Reference, true),
            field("Val", "LM358", FieldRole::Value, true),
            field("Footprint", "SOIC-8", FieldRole::Footprint, false),
        ],
        ..SchSymbol::default()
    });
    let d = sheet_drawing(&s, &theme);
    let drawn: Vec<(String, Option<ecad_draw::Rgba>)> = d.layers[0]
        .items
        .iter()
        .filter_map(|i| match &i.prim {
            Prim::Text { text, .. } => Some((text.clone(), i.color)),
            _ => None,
        })
        .collect();
    assert_eq!(
        drawn,
        [
            ("U1B".to_owned(), Some(theme.reference)),
            ("LM358".to_owned(), Some(theme.value)),
        ]
    );
}

/// KS20, AS17: a sheet instance draws each symbol's own unit (body, pins, unit letter) and
/// designator there; a field that shows its name is drawn `name: value`.
#[test]
fn sheet_instances_draw_their_own_unit_and_fields_show_their_names() {
    use ecad_model::geometry::{Stroke, Text};
    use ecad_model::schematic::{Field, FieldRole, SchGraphic, UnitBody};
    let field = |name: &str, value: &str, role, show_name| Field {
        name: name.into(),
        text: Text {
            text: value.into(),
            position: p(10.0, 10.0),
            rotation: 0.0,
            style: ecad_model::geometry::TextStyle::default(),
            visible: true,
        },
        role,
        show_name,
    };
    let pin = |number: &str, x: f64| Pin {
        number: number.into(),
        position: p(x, 0.0),
        ..Pin::default()
    };
    let line = |x: f64| SchGraphic {
        shape: Shape::Line {
            start: p(x, 0.0),
            end: p(x, 5.0),
        },
        stroke: Stroke::default(),
        fill: ecad_model::geometry::Fill::None,
    };
    let mut s = Sheet::default();
    s.symbols.push(SchSymbol {
        designator: "U1".into(),
        unit: 1,
        unit_count: 2,
        graphics: vec![line(1.0)],
        pins: vec![pin("1", 0.0), pin("2", 2.0)],
        fields: vec![
            field("Reference", "U1", FieldRole::Reference, false),
            field("Tolerance", "1%", FieldRole::Other, true),
            field("", "note", FieldRole::Other, true),
        ],
        instance_units: [("/b".to_owned(), 2)].into(),
        instance_designators: [("/b".to_owned(), "U7".to_owned())].into(),
        other_units: vec![UnitBody {
            unit: 2,
            graphics: vec![line(30.0), line(31.0)],
            pins: vec![pin("5", 30.0), pin("6", 32.0), pin("7", 34.0)],
        }],
        ..SchSymbol::default()
    });
    let theme = SheetTheme::kicad();
    let texts = |d: &ecad_draw::Drawing| -> Vec<String> {
        d.layers[0]
            .items
            .iter()
            .filter_map(|i| match &i.prim {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let pins = |d: &ecad_draw::Drawing| -> std::collections::BTreeSet<usize> {
        d.layers[0]
            .items
            .iter()
            .filter_map(|i| match i.owner {
                Some(Owner::Pin { pin, .. }) => Some(pin),
                _ => None,
            })
            .collect()
    };
    let as_stored = sheet_drawing(&s, &theme);
    assert_eq!(texts(&as_stored)[..2], ["U1A", "Tolerance: 1%"]);
    assert_eq!(pins(&as_stored), [0, 1].into());
    // An unnamed field never gets a `: ` prefix.
    assert!(texts(&as_stored).contains(&"note".to_owned()));
    let a = ecad_draw::sheet::sheet_drawing_in(&s, "/a", &theme);
    assert_eq!(texts(&a), texts(&as_stored));
    let b = ecad_draw::sheet::sheet_drawing_in(&s, "/b", &theme);
    assert_eq!(texts(&b)[..2], ["U7B", "Tolerance: 1%"]);
    assert_eq!(pins(&b), [0, 1, 2].into());
    let body = |d: &ecad_draw::Drawing| -> Vec<f32> {
        d.layers[0]
            .items
            .iter()
            .filter(|i| i.owner == Some(Owner::Symbol(0)))
            .filter_map(|i| match &i.prim {
                Prim::Stroke { points, .. } => Some(points[0][0]),
                _ => None,
            })
            .collect()
    };
    assert_eq!(body(&as_stored), [1.0]);
    assert_eq!(body(&b), [30.0, 31.0]);

    let reference = &mut s.symbols[0].fields[0].text.style;
    reference.metrics = ecad_model::geometry::TextMetrics::Altium;
    reference.height = mm(1.5);
    let altium = ecad_draw::sheet::sheet_drawing_in(&s, "/b", &SheetTheme::altium());
    assert_eq!(texts(&altium)[..2], ["U1B", "(U7B)"]);
    let refs: Vec<_> = altium.layers[0]
        .items
        .iter()
        .filter_map(|i| match &i.prim {
            Prim::Text {
                position, height, ..
            } if matches!(i.owner, Some(Owner::Field { field: 0, .. })) => {
                Some((*position, *height))
            }
            _ => None,
        })
        .collect();
    assert_eq!(refs.len(), 2);
    assert!(refs[1].1 < refs[0].1 && refs[1].0[0] > refs[0].0[0]);
    s.symbols[0].fields[0].text.visible = false;
    let hidden = ecad_draw::sheet::sheet_drawing_in(&s, "/b", &SheetTheme::altium());
    assert!(!texts(&hidden).contains(&"(U7B)".to_string()));

    s.symbols[0].instance_states.insert(
        "/b".into(),
        ecad_model::schematic::PartStates {
            dnp: true,
            ..Default::default()
        },
    );
    let crosses = |path| {
        ecad_draw::sheet::sheet_drawing_in(&s, path, &theme).layers[0]
            .items
            .iter()
            .filter(|i| {
                i.owner == Some(Owner::Symbol(0))
                    && i.color == Some(ecad_draw::Rgba::hex(0xff_0000))
            })
            .count()
    };
    assert_eq!(crosses("/a"), 0);
    assert_eq!(crosses("/b"), 2);
}

#[test]
fn kicad_reused_sheet_shows_its_instance_path_and_page() {
    let mut sheet = Sheet {
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        ..Default::default()
    };
    sheet.title_block.insert("sheet_count".into(), "10".into());
    sheet.set_instance_page("/a", "/Port/PHY/".into(), Some("3".into()));
    sheet.set_instance_page("/b", "/Port1/PHY/".into(), Some("9".into()));
    for (path, name, id) in [
        ("/a", "Sheet: /Port/PHY/", "Id: 3/10"),
        ("/b", "Sheet: /Port1/PHY/", "Id: 9/10"),
    ] {
        let drawing = ecad_draw::sheet::sheet_drawing_in(&sheet, path, &SheetTheme::kicad());
        let t = texts(&drawing);
        assert!(t.iter().any(|(text, _)| text == name));
        assert!(t.iter().any(|(text, _)| text == id));
    }
}

/// DR21: how a label and a text are laid out follows their own metrics, not the theme.
#[test]
fn label_layout_follows_the_data_not_the_theme() {
    use ecad_model::geometry::{Text, TextStyle};
    use ecad_model::schematic::{LabelKind, LabelShape, NetLabel};
    let mut s = Sheet::default();
    s.labels.push(NetLabel {
        kind: LabelKind::Hierarchical,
        shape: LabelShape::Input,
        text: Text {
            text: "CLK".into(),
            position: p(10.0, 10.0),
            rotation: 180.0,
            style: TextStyle {
                height: mm(1.27),
                ..TextStyle::default()
            },
            visible: true,
        },
        graphics: Vec::new(),
        length: None,
        parameters: std::collections::BTreeMap::new(),
    });
    let placed = |theme: &SheetTheme| -> Vec<Prim> {
        sheet_drawing(&s, theme).layers[0]
            .items
            .iter()
            .map(|i| {
                let mut p = i.prim.clone();
                // The pen follows the theme's line width; geometry, anchor and font
                // follow the data.
                if let Prim::Text { thickness, .. } = &mut p {
                    *thickness = 0.0;
                }
                p
            })
            .collect()
    };
    let kicad = placed(&SheetTheme::kicad());
    let mut altium_colours = SheetTheme::altium();
    altium_colours.line = SheetTheme::kicad().line;
    assert_eq!(kicad, placed(&altium_colours));
}

/// AS6: a pin's own symbol line width draws its decoration marks; the pin line keeps the
/// theme's pen.
#[test]
fn pin_decorations_take_the_pins_symbol_line_width() {
    use ecad_model::schematic::PinDecoration;
    let theme = SheetTheme::altium();
    let widths = |decoration_width| -> Vec<f32> {
        let mut s = Sheet::default();
        s.symbols.push(SchSymbol {
            pins: vec![Pin {
                number: "1".into(),
                position: p(0.0, 0.0),
                length: mm(5.0),
                decoration: PinDecoration::Inverted,
                decoration_width,
                ..Pin::default()
            }],
            ..SchSymbol::default()
        });
        sheet_drawing(&s, &theme).layers[0]
            .items
            .iter()
            .filter_map(|i| match &i.prim {
                Prim::Circle { width, .. } | Prim::Stroke { width, .. } => Some(*width),
                _ => None,
            })
            .collect()
    };
    assert_eq!(widths(None), [theme.line, theme.line]);
    assert_eq!(widths(Some(mm(0.762))), [theme.line, 0.762]);
}

#[test]
fn altium_pin_arrows_follow_the_electrical_direction() {
    use ecad_model::schematic::PinElectrical::{Bidirectional, Input, Output, Passive};
    let arrows = |theme: SheetTheme, electrical, direction, hidden| {
        let mut s = Sheet::default();
        s.symbols.push(SchSymbol {
            pins: vec![Pin {
                position: p(0.0, 0.0),
                length: mm(5.08),
                electrical,
                direction,
                hidden,
                ..Pin::default()
            }],
            ..SchSymbol::default()
        });
        sheet_drawing(&s, &theme).layers[0]
            .items
            .iter()
            .filter_map(|i| match &i.prim {
                Prim::Stroke {
                    points,
                    closed: true,
                    ..
                } if points.len() == 3 => {
                    assert!(i.owner.is_some());
                    Some((points[0], points[1]))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let theme = SheetTheme::altium();
    let pair = arrows(theme.clone(), Bidirectional, 180.0, false);
    assert_eq!(pair.len(), 2);
    assert_eq!(pair[0].0, [-5.08, 0.0]);
    assert!(pair[0].0[0] < pair[0].1[0] && pair[1].0[0] > pair[1].1[0]);
    let input = arrows(theme.clone(), Input, 0.0, false);
    assert_eq!(input.len(), 1);
    assert!(input[0].0[0] > input[0].1[0]);
    let output = arrows(theme.clone(), Output, 90.0, false);
    assert_eq!(output.len(), 1);
    assert!(output[0].0[1] < output[0].1[1]);
    assert_eq!(arrows(theme.clone(), Passive, 0.0, false), []);
    assert_eq!(arrows(theme, Input, 0.0, true), []);
    assert_eq!(arrows(SheetTheme::kicad(), Bidirectional, 0.0, false), []);
}

#[test]
fn altium_pin_numbers_align_with_or_without_direction_symbols() {
    use ecad_model::geometry::HAlign;
    use ecad_model::schematic::PinElectrical::{Bidirectional, Passive, PowerIn};
    for (direction, expected, electrical, number) in [
        (0.0, HAlign::Right, Bidirectional, "10"),
        (180.0, HAlign::Left, Bidirectional, "15"),
        (0.0, HAlign::Right, PowerIn, "19"),
        (0.0, HAlign::Right, PowerIn, "1"),
        (180.0, HAlign::Left, PowerIn, "36"),
        (180.0, HAlign::Left, PowerIn, "5"),
        (0.0, HAlign::Right, Passive, "2"),
    ] {
        let mut sheet = Sheet::default();
        sheet.symbols.push(SchSymbol {
            pins: vec![Pin {
                position: p(0.0, 0.0),
                number: number.into(),
                number_size: mm(1.4),
                show_number: true,
                length: mm(5.08),
                direction,
                electrical,
                ..Pin::default()
            }],
            ..SchSymbol::default()
        });
        let drawing = sheet_drawing(&sheet, &SheetTheme::altium());
        let (position, anchor) = drawing.layers[0]
            .items
            .iter()
            .find_map(|i| match &i.prim {
                Prim::Text {
                    position,
                    anchor,
                    text,
                    ..
                } if text == number => Some((position, anchor)),
                _ => None,
            })
            .unwrap();
        assert_eq!(anchor.h, expected);
        assert!(position[1].abs() < 0.001);
        assert!((position[0].abs() - 3.1).abs() < 0.001);
    }
}

#[cfg(feature = "liberation-fonts")]
#[test]
fn altium_borderless_notes_keep_near_fit_lines_together() {
    use ecad_model::geometry::{Fill, Stroke, Text, TextMetrics, TextStyle, mil};
    use ecad_model::schematic::{BoxMargins, SchTextBox};
    let note = |width, margin, border| {
        let mut s = Sheet::default();
        s.text_boxes.push(SchTextBox {
            min: Point::ZERO,
            max: Point::new(mil(width), mil(300.0)),
            margins: BoxMargins::uniform(mil(margin)),
            text: Text {
                position: Point::new(mil(margin), mil(280.0)),
                text: "Decoupling capacitors for VDD1, VDD2 and VDD3.".into(),
                rotation: 0.0,
                visible: true,
                style: TextStyle {
                    metrics: TextMetrics::Altium,
                    font: Some("Times New Roman".into()),
                    height: mil(90.0 * 0.662),
                    ..Default::default()
                },
            },
            stroke: Stroke {
                width: if border { mil(2.0) } else { -1 },
                ..Default::default()
            },
            fill: Fill::None,
        });
        texts(&sheet_drawing(&s, &SheetTheme::altium())).remove(0).0
    };
    assert_eq!(
        note(1000.0, 20.0, false),
        "Decoupling capacitors for\nVDD1, VDD2 and VDD3."
    );
    for other in [
        note(990.0, 20.0, false),
        note(960.0, 0.0, false),
        note(1000.0, 20.0, true),
    ] {
        assert!(other.ends_with("\nVDD3."), "{other}");
    }
}
